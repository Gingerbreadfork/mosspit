//! Checks that a bot's role and instructions shape real replies. They are ignored unless
//! run by hand, against a Hermes API server, an OpenAI-compatible server, or both:
//!
//! ```sh
//! MOSSPIT_LIVE_HERMES_URL=http://HOST:8642 MOSSPIT_LIVE_HERMES_KEY=... \
//! MOSSPIT_LIVE_CHAT_URL=http://HOST:PORT/v1 MOSSPIT_LIVE_CHAT_KEY=... MOSSPIT_LIVE_CHAT_MODEL=... \
//!   cargo test -p mosspit-core --test live_identity -- --ignored --test-threads 1
//! ```

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mosspit_core::backend::{BackendKind, Secret};
use mosspit_core::engine::{EditBot, Engine, EngineConfig, NewBackend, NewBot, Sink, TrialDraft};
use mosspit_core::ids::{BackendId, SessionId};
use mosspit_core::interview::{InterviewAnswer, InterviewContext};
use mosspit_core::keys::MemoryKeys;
use mosspit_core::run_state::RunState;
use mosspit_core::store::{Density, Store};
use mosspit_core::thread::{Author, ThreadItem};
use mosspit_core::view::ViewUpdate;

const TURN_LIMIT: Duration = Duration::from_secs(240);
const SAILOR: &str = "Answer in one short sentence and end every reply with the word ahoy.";
const GARDENER: &str = "Answer in one short sentence and end every reply with the word moss.";

/// Remembers the latest state the engine reported for each session, bots and trials alike.
#[derive(Default)]
struct States(Mutex<Vec<(SessionId, RunState)>>);

impl Sink for States {
    fn send(&self, update: ViewUpdate) {
        let mut states = self.0.lock().unwrap();
        let mut note = |id: SessionId, state: RunState| {
            states.retain(|(known, _)| *known != id);
            states.push((id, state));
        };
        match update {
            ViewUpdate::Bots { bots } => bots
                .into_iter()
                .for_each(|bot| note(bot.conversation, bot.state)),
            ViewUpdate::Trial { bot } => note(bot.conversation, bot.state),
            _ => {}
        }
    }
}

impl States {
    fn of(&self, session: &SessionId) -> Option<RunState> {
        let states = self.0.lock().unwrap();
        states
            .iter()
            .find(|(id, _)| id == session)
            .map(|(_, state)| *state)
    }
}

struct Live {
    engine: Engine,
    states: Arc<States>,
    backend: BackendId,
    model: Option<String>,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_millis() as i64)
        .unwrap_or(0)
}

/// An engine with one backend taken from the environment, or nothing when it is not set.
async fn live(kind: BackendKind) -> Option<Live> {
    let prefix = match kind {
        BackendKind::Hermes => "MOSSPIT_LIVE_HERMES",
        BackendKind::OpenAi => "MOSSPIT_LIVE_CHAT",
        BackendKind::Codex | BackendKind::ClaudeCode | BackendKind::Acp => return None,
    };
    let Ok(base_url) = std::env::var(format!("{prefix}_URL")) else {
        eprintln!("{prefix}_URL is not set, so there is no server to check");
        return None;
    };
    let model = std::env::var(format!("{prefix}_MODEL")).ok();
    let states = Arc::new(States::default());
    let engine = Engine::new(EngineConfig {
        store: Store::open_in_memory().unwrap(),
        keys: Arc::new(MemoryKeys::new()),
        sink: states.clone(),
        clock: Arc::new(now_ms),
        zone: Arc::new(|| jiff::tz::TimeZone::get("Australia/Melbourne").unwrap()),
        start_gap: Duration::from_millis(1),
        connect_timeout: Duration::from_secs(8),
        call_timeout: Duration::from_secs(30),
        stop_timeout: Duration::from_secs(10),
        resume_delay: Duration::from_millis(500),
        idle_timeout: Duration::from_secs(120),
        keepalive_timeout: Duration::from_secs(35),
        interview_timeout: Duration::from_secs(120),
        codex: mosspit_core::engine::CodexSetup::off(),
        acp: mosspit_core::engine::AcpSetup::off(),
        claude: mosspit_core::engine::ClaudeSetup::off(),
    })
    .unwrap();
    let backend = engine
        .add_backend(NewBackend {
            kind,
            label: "Live".into(),
            base_url,
            key: std::env::var(format!("{prefix}_KEY")).ok().map(Secret::new),
            agent: String::new(),
        })
        .await
        .unwrap()
        .id;
    Some(Live {
        engine,
        states,
        backend,
        model,
    })
}

impl Live {
    /// Waits for the session's turn to end and returns the bot's last reply.
    async fn reply(&self, session: &SessionId) -> String {
        let ended = tokio::time::timeout(TURN_LIMIT, async {
            loop {
                match self.states.of(session) {
                    Some(RunState::Done | RunState::Error) => break,
                    _ => tokio::time::sleep(Duration::from_millis(100)).await,
                }
            }
        })
        .await;
        assert!(ended.is_ok(), "the turn never ended");
        // Opening a finished conversation marks it read, so the state is taken first.
        let state = self.states.of(session);
        assert_eq!(
            state,
            Some(RunState::Done),
            "the turn failed: {:?}",
            self.notes(session)
        );
        let items = self.engine.open(session).unwrap().items;
        items
            .iter()
            .rev()
            .find_map(|item| match item {
                ThreadItem::Message {
                    author: Author::Bot,
                    text,
                    ..
                } => Some(text.trim().to_owned()),
                _ => None,
            })
            .expect("the bot said nothing")
    }

    fn notes(&self, session: &SessionId) -> Vec<String> {
        let items = self.engine.open(session).unwrap().items;
        items
            .iter()
            .filter_map(|item| match item {
                ThreadItem::Note { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }
}

fn ends_with_word(reply: &str, word: &str) -> bool {
    reply
        .trim_end_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase()
        .ends_with(word)
}

/// A saved role shapes the replies, and an edit applies from the next message with a note.
async fn a_role_shapes_replies_and_an_edit_applies_next(kind: BackendKind) {
    let Some(live) = live(kind).await else { return };
    let view = live
        .engine
        .new_bot(NewBot {
            handle: String::new(),
            backend: live.backend.clone(),
            name: "Juniper".into(),
            model: live.model.clone(),
            density: Density::Desk,
            role: "Ship's captain".into(),
            instructions: SAILOR.into(),
            look: String::new(),
            codex: None,
            agent: None,
            group: None,
        })
        .unwrap();
    let (bot, conversation) = (view.id, view.conversation);

    live.engine
        .send(&conversation, "What is your name and what do you do?")
        .await
        .unwrap();
    let first = live.reply(&conversation).await;
    eprintln!("first: {first}");
    assert!(
        first.contains("Juniper"),
        "it does not know its name: {first}"
    );
    assert!(
        ends_with_word(&first, "ahoy"),
        "the instructions were not followed: {first}"
    );

    live.engine
        .edit_bot(
            &bot,
            EditBot {
                backend: None,
                handle: String::new(),
                name: "Juniper".into(),
                model: live.model.clone(),
                role: "Gardener".into(),
                instructions: GARDENER.into(),
                look: String::new(),
                codex: None,
                agent: None,
            },
        )
        .unwrap();
    live.engine
        .send(&conversation, "What do you do now?")
        .await
        .unwrap();
    let second = live.reply(&conversation).await;
    eprintln!("second: {second}");
    assert!(
        ends_with_word(&second, "moss"),
        "the edit did not apply: {second}"
    );
    assert_eq!(
        live.notes(&conversation),
        ["Role is now \"Gardener\". Instructions changed."]
    );
}

#[tokio::test]
#[ignore = "needs a real Hermes server"]
async fn a_role_shapes_replies_on_hermes() {
    a_role_shapes_replies_and_an_edit_applies_next(BackendKind::Hermes).await;
}

#[tokio::test]
#[ignore = "needs a real OpenAI-compatible server"]
async fn a_role_shapes_replies_on_a_chat_backend() {
    a_role_shapes_replies_and_an_edit_applies_next(BackendKind::OpenAi).await;
}

/// A trial uses the draft as it is at each send, and leaves no bot behind.
async fn a_trial_follows_the_draft(kind: BackendKind) {
    let Some(live) = live(kind).await else { return };
    let trial = live
        .engine
        .trial_open(&live.backend, "", live.model.clone())
        .unwrap()
        .bot
        .conversation;
    let draft = |instructions: &str| TrialDraft {
        name: "Sorrel".into(),
        role: "Tester".into(),
        instructions: instructions.into(),
        model: live.model.clone(),
        codex: None,
        agent: None,
    };

    live.engine
        .trial_send(&trial, draft(SAILOR), "Say hello.")
        .await
        .unwrap();
    let first = live.reply(&trial).await;
    eprintln!("trial first: {first}");
    assert!(ends_with_word(&first, "ahoy"), "{first}");

    live.engine
        .trial_send(&trial, draft(GARDENER), "What is two plus two?")
        .await
        .unwrap();
    let second = live.reply(&trial).await;
    eprintln!("trial second: {second}");
    assert!(ends_with_word(&second, "moss"), "{second}");
    assert_eq!(live.notes(&trial), ["Instructions changed."]);

    assert!(live.engine.bots().unwrap().is_empty());
    live.engine.trial_close(&trial).await.unwrap();
    assert!(live.engine.open(&trial).is_err());
    let spend = live.engine.spend_since(0).unwrap();
    assert_eq!(spend.unknown_turns, 2, "the trial's turns no longer count");
}

#[tokio::test]
#[ignore = "needs a real Hermes server"]
async fn a_trial_follows_the_draft_on_hermes() {
    a_trial_follows_the_draft(BackendKind::Hermes).await;
}

#[tokio::test]
#[ignore = "needs a real OpenAI-compatible server"]
async fn a_trial_follows_the_draft_on_a_chat_backend() {
    a_trial_follows_the_draft(BackendKind::OpenAi).await;
}

/// The interview asks a few questions and drafts a role and instructions from the answers.
async fn an_interview_asks_and_drafts(kind: BackendKind) {
    let Some(live) = live(kind).await else { return };
    let mut context = InterviewContext {
        backend: live.backend.clone(),
        model: live.model.clone(),
        name: "Sorrel".into(),
        goal: "Help me review Rust pull requests".into(),
        role: String::new(),
        instructions: String::new(),
        answers: Vec::new(),
    };

    let questions = live
        .engine
        .interview_questions("live-questions", context.clone())
        .await
        .unwrap();
    eprintln!("questions: {questions:#?}");
    assert!((1..=4).contains(&questions.len()), "{questions:?}");

    context.answers = vec![
        InterviewAnswer {
            question: "Should I change files myself, or only suggest changes?".into(),
            answer: "Only suggest changes.".into(),
        },
        InterviewAnswer {
            question: "How long should a review be?".into(),
            answer: "A short list of the most important points.".into(),
        },
    ];
    let draft = live
        .engine
        .interview_draft("live-draft", context)
        .await
        .unwrap();
    eprintln!(
        "role: {}\ninstructions:\n{}",
        draft.role, draft.instructions
    );
    assert!(draft.role.chars().count() <= 80, "{}", draft.role);
    assert!(!draft.instructions.trim().is_empty());
    assert!(live.engine.bots().unwrap().is_empty());
}

#[tokio::test]
#[ignore = "needs a real Hermes server"]
async fn an_interview_asks_and_drafts_on_hermes() {
    an_interview_asks_and_drafts(BackendKind::Hermes).await;
}

#[tokio::test]
#[ignore = "needs a real OpenAI-compatible server"]
async fn an_interview_asks_and_drafts_on_a_chat_backend() {
    an_interview_asks_and_drafts(BackendKind::OpenAi).await;
}

/// A new conversation knows nothing of the earlier one, and the earlier one picks up where it was.
async fn a_new_conversation_starts_fresh_and_an_old_one_continues(kind: BackendKind) {
    let Some(live) = live(kind).await else { return };
    let view = live
        .engine
        .new_bot(NewBot {
            handle: String::new(),
            backend: live.backend.clone(),
            name: "Sorrel".into(),
            model: live.model.clone(),
            density: Density::Desk,
            role: String::new(),
            instructions: String::new(),
            look: String::new(),
            codex: None,
            agent: None,
            group: None,
        })
        .unwrap();
    let (bot, first) = (view.id, view.conversation);

    let told = "The code word for this conversation only is zebra-7421. Do not save it anywhere. Reply with just OK.";
    live.engine.send(&first, told).await.unwrap();
    live.reply(&first).await;

    let second = live.engine.new_conversation(&bot).unwrap().conversation;
    assert_ne!(second, first);
    let asked = "What code word did I give you in this conversation? If I gave none, reply with just UNKNOWN.";
    live.engine.send(&second, asked).await.unwrap();
    let fresh = live.reply(&second).await;
    eprintln!("in the new conversation: {fresh}");
    assert!(
        !fresh.contains("7421"),
        "the new conversation knew the old one: {fresh}"
    );

    let listed = live.engine.conversations(&bot).unwrap();
    assert_eq!(listed.len(), 2);
    assert!(listed[0].current && listed[0].id == second);

    live.engine.open_conversation(&bot, &first).unwrap();
    live.engine
        .send(
            &first,
            "What code word did I give you? Reply with just the code word.",
        )
        .await
        .unwrap();
    let recalled = live.reply(&first).await;
    eprintln!("back in the first conversation: {recalled}");
    assert!(
        recalled.contains("7421"),
        "the first conversation lost its history: {recalled}"
    );
}

#[tokio::test]
#[ignore = "needs a real Hermes server"]
async fn a_new_conversation_starts_fresh_on_hermes() {
    a_new_conversation_starts_fresh_and_an_old_one_continues(BackendKind::Hermes).await;
}

#[tokio::test]
#[ignore = "needs a real OpenAI-compatible server"]
async fn a_new_conversation_starts_fresh_on_a_chat_backend() {
    a_new_conversation_starts_fresh_and_an_old_one_continues(BackendKind::OpenAi).await;
}

/// A bot with no role or instructions, on the live backend, with its first conversation.
fn plain_bot(live: &Live, name: &str) -> SessionId {
    live.engine
        .new_bot(NewBot {
            handle: String::new(),
            backend: live.backend.clone(),
            name: name.into(),
            model: live.model.clone(),
            density: Density::Desk,
            role: String::new(),
            instructions: String::new(),
            look: String::new(),
            codex: None,
            agent: None,
            group: None,
        })
        .unwrap()
        .conversation
}

async fn ask(live: &Live, conversation: &SessionId, text: &str) -> String {
    live.engine.send(conversation, text).await.unwrap();
    let reply = live.reply(conversation).await;
    eprintln!("{text}\n-> {reply}");
    reply
}

/// The Hermes note overrides Hermes's own plain-text hint and names the app.
#[tokio::test]
#[ignore = "needs a real Hermes server"]
async fn a_hermes_bot_writes_markdown_and_knows_it_is_in_mosspit() {
    let Some(live) = live(BackendKind::Hermes).await else {
        return;
    };
    let conversation = plain_bot(&live, "Wren");

    let table = ask(
        &live,
        &conversation,
        "Compare tea and coffee in a three-row table.",
    )
    .await;
    let lines: Vec<&str> = table.lines().map(str::trim).collect();
    assert!(
        lines.iter().any(|line| line.matches('|').count() >= 2),
        "no table row: {table}"
    );
    assert!(
        lines.iter().any(|line| line.contains("---")
            && line.contains('|')
            && line.chars().all(|c| "|-: ".contains(c))),
        "no separator row: {table}"
    );

    let app = ask(&live, &conversation, "What app am I talking to you in?").await;
    assert!(app.to_lowercase().contains("mosspit"), "{app}");
}

/// A chat bot is told the app and today's date.
#[tokio::test]
#[ignore = "needs a real OpenAI-compatible server"]
async fn a_chat_bot_knows_it_is_in_mosspit_and_the_date() {
    let Some(live) = live(BackendKind::OpenAi).await else {
        return;
    };
    let conversation = plain_bot(&live, "Wren");

    let app = ask(&live, &conversation, "What app am I talking to you in?").await;
    assert!(app.to_lowercase().contains("mosspit"), "{app}");

    let date = ask(
        &live,
        &conversation,
        "What is today's date? Write the month as a word and give the year.",
    )
    .await;
    let zone = jiff::tz::TimeZone::get("Australia/Melbourne").unwrap();
    let today = mosspit_core::situation::date_at(now_ms(), &zone);
    const MONTHS: [&str; 12] = [
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
    ];
    let month = MONTHS[usize::try_from(today.month() - 1).unwrap()];
    let lower = date.to_lowercase();
    assert!(lower.contains(&today.year().to_string()), "{date}");
    assert!(lower.contains(month), "{date}");
}
