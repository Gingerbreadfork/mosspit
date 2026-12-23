//! Each backend's note about Mosspit: what it sends, and how the person changes it. The
//! schedule's part is tested with the schedules.

use serde_json::{Value, json};

use super::conversation_tests::{bodies, hermes_run};
use super::tests::{Rig, TEST_DAY, noted, reply, rig, rig_with};
use super::*;
use crate::testkit::FakeServer;

/// The system message of each chat request the server took.
fn systems(server: &FakeServer) -> Vec<Value> {
    bodies(server, "/chat/completions")
        .into_iter()
        .map(|body| body["messages"][0].clone())
        .collect()
}

fn system(content: &str) -> Value {
    json!({ "role": "system", "content": content })
}

/// The instructions of each Hermes run the server took.
fn instructions(server: &FakeServer) -> Vec<Value> {
    bodies(server, "/v1/runs")
        .into_iter()
        .map(|body| body["instructions"].clone())
        .collect()
}

impl Rig {
    fn backend_of(&self, bot: &BotView) -> BackendView {
        self.engine
            .backends()
            .unwrap()
            .into_iter()
            .find(|backend| backend.id == bot.backend)
            .unwrap()
    }

    async fn hermes_turn(&self, server: &FakeServer, session: &SessionId, run: &str) {
        hermes_run(server, run, "Done.");
        self.engine.send(session, "Go").await.unwrap();
        self.wait_for(session, RunState::Done).await;
    }
}

const FERN: &str = "Your name is Fern.";
const BRIEF: &str = "Be brief.";

#[tokio::test]
async fn two_chat_backends_each_send_their_own_note() {
    let (one, two, three) = (
        FakeServer::start().await,
        FakeServer::start().await,
        FakeServer::start().await,
    );
    let rig = rig();
    let first = rig.chat_bot_with_instructions(&one).await;
    let second = rig.chat_bot_with_instructions(&two).await;
    let third = rig.chat_bot_with_instructions(&three).await;
    rig.engine
        .set_backend_note(&second.backend, true, "Mosspit on {date}.")
        .unwrap();
    rig.engine
        .set_backend_note(&third.backend, false, "Mosspit on {date}.")
        .unwrap();

    rig.chat(&one, &first.conversation, "Hi", "One").await;
    rig.chat(&two, &second.conversation, "Hi", "Two").await;
    rig.chat(&three, &third.conversation, "Hi", "Three").await;

    assert_eq!(
        systems(&one),
        [system(&noted(BackendKind::OpenAi, FERN, BRIEF))]
    );
    assert_eq!(
        systems(&two),
        [system(&format!(
            "{FERN}\n\nMosspit on {TEST_DAY}.\n\nInstructions from the person. They come first \
             where they differ from anything above:\n{BRIEF}"
        ))]
    );
    assert_eq!(systems(&three), [system("Your name is Fern.\n\nBe brief.")]);
}

#[tokio::test]
async fn two_hermes_backends_each_send_their_own_note() {
    let (one, two) = (FakeServer::start().await, FakeServer::start().await);
    let rig = rig();
    let first = rig.hermes_bot_with_instructions(&one).await;
    let second = rig.hermes_bot_with_instructions(&two).await;
    rig.engine
        .set_backend_note(&second.backend, false, "")
        .unwrap();

    rig.hermes_turn(&one, &first.conversation, "run_1").await;
    rig.hermes_turn(&two, &second.conversation, "run_2").await;

    assert_eq!(
        instructions(&one),
        [json!(noted(BackendKind::Hermes, FERN, BRIEF))]
    );
    assert_eq!(
        instructions(&two),
        [json!("Your name is Fern.\n\nBe brief.")]
    );
}

#[tokio::test]
async fn a_note_changed_between_turns_is_sent_from_the_next_turn() {
    let server = FakeServer::start().await;
    let rig = rig();
    let bot = rig.chat_bot_with_instructions(&server).await;
    let session = bot.conversation.clone();
    rig.chat(&server, &session, "First", "One").await;
    rig.engine
        .set_backend_note(&bot.backend, true, "Shorter note.")
        .unwrap();
    rig.chat(&server, &session, "Second", "Two").await;
    rig.engine
        .set_backend_note(&bot.backend, false, "Shorter note.")
        .unwrap();
    rig.chat(&server, &session, "Third", "Three").await;

    assert_eq!(
        systems(&server),
        [
            system(&noted(BackendKind::OpenAi, FERN, BRIEF)),
            system(&format!(
                "{FERN}\n\nShorter note.\n\nInstructions from the person. They come first where \
                 they differ from anything above:\n{BRIEF}"
            )),
            system("Your name is Fern.\n\nBe brief."),
        ]
    );
}

#[tokio::test]
async fn a_hermes_note_changed_between_runs_is_sent_from_the_next_run() {
    let server = FakeServer::start().await;
    let rig = rig();
    let bot = rig.hermes_bot_with_instructions(&server).await;
    rig.hermes_turn(&server, &bot.conversation, "run_1").await;
    rig.engine
        .set_backend_note(&bot.backend, false, "")
        .unwrap();
    rig.hermes_turn(&server, &bot.conversation, "run_1").await;

    assert_eq!(
        instructions(&server),
        [
            json!(noted(BackendKind::Hermes, FERN, BRIEF)),
            json!("Your name is Fern.\n\nBe brief."),
        ]
    );
}

#[tokio::test]
async fn a_try_out_is_sent_its_backends_note_with_the_draft() {
    for kind in [BackendKind::OpenAi, BackendKind::Hermes] {
        let server = FakeServer::start().await;
        let rig = rig();
        let bot = match kind {
            BackendKind::Codex | BackendKind::ClaudeCode | BackendKind::Acp => {
                unreachable!("Codex and the agents have their own tests")
            }
            BackendKind::OpenAi => rig.chat_bot_with_instructions(&server).await,
            BackendKind::Hermes => rig.hermes_bot_with_instructions(&server).await,
        };
        let model = (kind == BackendKind::OpenAi).then(|| "test-model".to_owned());
        let trial = rig
            .engine
            .trial_open(&bot.backend, "", model.clone())
            .unwrap()
            .bot
            .conversation;
        let draft = TrialDraft {
            name: "Reed".into(),
            role: "Greets people".into(),
            instructions: "Answer in French.".into(),
            model,
            codex: None,
            agent: None,
        };
        match kind {
            BackendKind::Codex | BackendKind::ClaudeCode | BackendKind::Acp => {
                unreachable!("Codex and the agents have their own tests")
            }
            BackendKind::OpenAi => server.enqueue(reply("Bonjour", 1, 1)),
            BackendKind::Hermes => hermes_run(&server, "run_t", "Bonjour"),
        }
        rig.engine.trial_send(&trial, draft, "Hello").await.unwrap();
        rig.wait_for_trial(&trial, RunState::Done).await;

        let expected = noted(
            kind,
            "Your name is Reed. Your role: Greets people.",
            "Answer in French.",
        );
        let sent = match kind {
            BackendKind::Codex | BackendKind::ClaudeCode | BackendKind::Acp => {
                unreachable!("Codex and the agents have their own tests")
            }
            BackendKind::OpenAi => systems(&server).remove(0),
            BackendKind::Hermes => instructions(&server).remove(0),
        };
        let sent = sent.get("content").unwrap_or(&sent).clone();
        assert_eq!(sent, json!(expected), "{kind:?}");
        // The editor shows the same text before the try-out is sent.
        assert_eq!(
            rig.engine
                .compose_identity(
                    "Reed",
                    "Greets people",
                    "Answer in French.",
                    Some(&bot.backend)
                )
                .unwrap(),
            Some(expected)
        );
    }
}

#[tokio::test]
async fn the_interview_keeps_its_own_text_whatever_the_note() {
    let server = FakeServer::start().await;
    let rig = rig();
    let bot = rig.chat_bot_with_instructions(&server).await;
    rig.engine
        .set_backend_note(&bot.backend, true, "Mine.")
        .unwrap();
    server.enqueue(reply(r#"{"questions":[]}"#, 1, 1));
    let _ = rig
        .engine
        .interview_questions(
            "i1",
            crate::interview::InterviewContext {
                backend: bot.backend.clone(),
                model: Some("test-model".into()),
                name: "Fern".into(),
                goal: "Review my code.".into(),
                role: String::new(),
                instructions: String::new(),
                answers: Vec::new(),
            },
        )
        .await;
    let sent = systems(&server);
    assert!(!sent.is_empty());
    for message in sent {
        let text = message["content"].as_str().unwrap();
        assert!(!text.contains("Mosspit"), "{text}");
        assert!(!text.contains("Mine."), "{text}");
    }
}

#[tokio::test]
async fn a_note_is_kept_as_the_default_until_it_differs_and_has_a_limit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let server = FakeServer::start().await;
    let backend = {
        let rig = rig_with(Store::open(&path).unwrap());
        let bot = rig.chat_bot_with_instructions(&server).await;
        let stored = |rig: &Rig| rig.engine.inner.store.backends().unwrap().remove(0);

        let view = rig.backend_of(&bot);
        assert!(view.note_on);
        assert_eq!(view.note, view.note_default);
        assert_eq!(view.note, situation::default_note(BackendKind::OpenAi));

        // The default, even with space around it, is kept as no text of its own.
        let padded = format!("\n{}  ", view.note_default);
        let view = rig
            .engine
            .set_backend_note(&bot.backend, true, &padded)
            .unwrap();
        assert_eq!(stored(&rig).note, None);
        assert_eq!(view.note, view.note_default);

        let refused = rig
            .engine
            .set_backend_note(&bot.backend, true, &"a".repeat(4_001))
            .unwrap_err();
        assert_eq!(
            refused.to_string(),
            "Keep the note to 4,000 characters or fewer."
        );
        assert_eq!(stored(&rig).note, None);

        let view = rig
            .engine
            .set_backend_note(&bot.backend, false, " Mine on {date}. ")
            .unwrap();
        assert_eq!(
            (view.note_on, view.note.as_str()),
            (false, "Mine on {date}.")
        );
        assert!(matches!(
            rig.engine
                .set_backend_note(&BackendId::new("nope"), true, ""),
            Err(EngineError::NotFound(_))
        ));
        bot.backend
    };

    let rig = rig_with(Store::open(&path).unwrap());
    let view = rig.engine.backends().unwrap().remove(0);
    assert_eq!(view.id, backend);
    assert_eq!(
        (view.note_on, view.note.as_str()),
        (false, "Mine on {date}.")
    );
    let sent = |rig: &Rig| {
        rig.engine
            .compose_identity("Fern", "", "Be brief.", Some(&backend))
            .unwrap()
    };
    assert_eq!(
        sent(&rig).as_deref(),
        Some("Your name is Fern.\n\nBe brief.")
    );
    rig.engine
        .set_backend_note(&backend, true, "Mine on {date}.")
        .unwrap();
    assert_eq!(
        sent(&rig).unwrap(),
        format!(
            "{FERN}\n\nMine on {TEST_DAY}.\n\nInstructions from the person. They come first where \
             they differ from anything above:\n{BRIEF}"
        )
    );
}

#[tokio::test]
async fn a_bots_identity_view_shows_what_its_backend_sends() {
    let server = FakeServer::start().await;
    let rig = rig();
    let bot = rig.hermes_bot_with_instructions(&server).await;
    assert_eq!(
        rig.engine.identity(&bot.id).unwrap().sent,
        Some(noted(BackendKind::Hermes, FERN, BRIEF))
    );
    rig.engine
        .set_backend_note(&bot.backend, false, "")
        .unwrap();
    assert_eq!(
        rig.engine.identity(&bot.id).unwrap().sent.as_deref(),
        Some("Your name is Fern.\n\nBe brief.")
    );
}
