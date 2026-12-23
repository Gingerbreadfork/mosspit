//! A bot on Claude Code goes through the engine's ordinary loop, with Claude Code played in
//! memory from its recordings.

use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::AtomicI64;

use serde_json::{Value, json};

use super::tests::Collector;
use super::*;
use crate::adapters::claude::Launcher;
use crate::adapters::claude::memory::{Launches, MemoryLauncher, Peer};
use crate::adapters::claude::tests::{
    FIRST, Replay, SECOND, SESSION, can_use_tool, interrupted, line_of,
};
use crate::adapters::codex::Access;
use crate::cost::{Billing, Micros};
use crate::keys::MemoryKeys;
use crate::thread::ThreadItem;

struct Rig {
    engine: Engine,
    sink: Arc<Collector>,
    launches: Launches,
    /// The path each Claude Code launcher was made for.
    given: Arc<Mutex<Vec<String>>>,
    folders: tempfile::TempDir,
    work: tempfile::TempDir,
}

fn rig_on(store: Store) -> Rig {
    let (launcher, launches) = MemoryLauncher::new();
    let given = Arc::new(Mutex::new(Vec::new()));
    let seen = given.clone();
    let folders = tempfile::tempdir().unwrap();
    let ticks = Arc::new(AtomicI64::new(1_000));
    let sink = Arc::new(Collector::default());
    let engine = Engine::new(EngineConfig {
        store,
        keys: Arc::new(MemoryKeys::new()),
        sink: sink.clone(),
        clock: Arc::new(move || ticks.fetch_add(1, Ordering::Relaxed)),
        zone: Arc::new(|| jiff::tz::TimeZone::get("Australia/Melbourne").unwrap()),
        start_gap: Duration::from_millis(1),
        connect_timeout: Duration::from_secs(2),
        call_timeout: Duration::from_secs(2),
        stop_timeout: Duration::from_secs(2),
        resume_delay: Duration::from_millis(2),
        idle_timeout: Duration::from_secs(30),
        keepalive_timeout: Duration::from_secs(30),
        interview_timeout: Duration::from_secs(5),
        codex: CodexSetup {
            folders: folders.path().to_path_buf(),
            launcher: Arc::new(|_| {
                Arc::new(crate::adapters::codex::NO_CODEX)
                    as Arc<dyn crate::adapters::codex::Launcher>
            }),
        },
        acp: AcpSetup::off(),
        claude: ClaudeSetup {
            launcher: Arc::new(move |path| {
                lock(&seen).push(path.to_owned());
                launcher.clone() as Arc<dyn Launcher>
            }),
            idle: Duration::from_secs(60),
            stop_wait: Duration::from_millis(300),
        },
    })
    .unwrap();
    Rig {
        engine,
        sink,
        launches,
        given,
        folders,
        work: tempfile::tempdir().unwrap(),
    }
}

fn rig() -> Rig {
    rig_on(Store::open_in_memory().unwrap())
}

/// The account as Claude Code reports it for a Claude Pro plan, e-mail address and all.
fn subscription() -> Value {
    json!({ "email": "person@example.com", "organization": "Example",
        "subscriptionType": "pro", "apiProvider": "firstParty" })
}

/// The account of a person who pays per token.
fn metered() -> Value {
    json!({ "email": "person@example.com", "organization": "Example",
        "apiProvider": "firstParty" })
}

/// Answers Mosspit's `initialize` with the recorded answer, holding `account`.
async fn initialize(peer: &mut Peer, account: &Value) {
    let written = peer.recv().await;
    assert_eq!(written["request"]["subtype"], "initialize", "{written}");
    let mut answer: Value = serde_json::from_str(&line_of(FIRST, 5)[2..]).unwrap();
    answer["response"]["request_id"] = written["request_id"].clone();
    answer["response"]["response"]["account"] = account.clone();
    peer.send(answer).await;
}

/// Answers the look at the account that Mosspit makes in a folder of its own.
async fn look(rig: &mut Rig, account: &Value) {
    let mut peer = rig.launches.next().await;
    assert_eq!(peer.launch.folder, rig.folders.path().join("status"));
    assert!(!peer.launch.keep);
    initialize(&mut peer, account).await;
    assert!(peer.closed().await, "the look ends by closing its input");
}

impl Rig {
    /// Adds the Claude Code backend, answering its look at the account.
    async fn backend(&mut self, account: Value) -> BackendView {
        let engine = self.engine.clone();
        let added = tokio::spawn(async move {
            engine
                .add_backend(NewBackend {
                    kind: BackendKind::ClaudeCode,
                    label: "Claude Code".into(),
                    base_url: String::new(),
                    key: None,
                    agent: String::new(),
                })
                .await
        });
        look(self, &account).await;
        added.await.unwrap().unwrap()
    }

    fn bot(&self, backend: &BackendView) -> BotView {
        self.engine
            .new_bot(NewBot {
                backend: backend.id.clone(),
                handle: String::new(),
                name: "Reed".into(),
                model: Some("haiku".into()),
                density: Density::Desk,
                role: "Tidies the notes".into(),
                instructions: "Be brief.".into(),
                look: String::new(),
                codex: Some(CodexSettings {
                    folder: self.work.path().display().to_string(),
                    access: Access::Read,
                    effort: String::new(),
                }),
                agent: None,
                group: None,
            })
            .unwrap()
    }

    /// The next process Claude Code is started as, played from `file`.
    async fn process(&mut self, file: &'static str) -> Replay {
        let peer = self.launches.next().await;
        assert_eq!(peer.launch.folder, self.work.path());
        Replay::new(peer, file, self.work.path())
    }

    fn state(&self, session: &SessionId) -> RunState {
        self.engine
            .inner
            .store
            .session(session)
            .unwrap()
            .unwrap()
            .state
    }

    async fn wait_for(&self, session: &SessionId, state: RunState) {
        for _ in 0..400 {
            if self.state(session) == state {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!(
            "state never became {state:?}; it is {:?}",
            self.state(session)
        );
    }

    async fn wait_until(&self, what: &str, done: impl Fn(&Self) -> bool) {
        for _ in 0..400 {
            if done(self) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("{what} never happened");
    }

    /// How many times the person was told that a bot is stuck.
    fn stuck_moments(&self) -> usize {
        lock(&self.sink.updates)
            .iter()
            .filter(|update| {
                matches!(
                    update,
                    ViewUpdate::Moment {
                        moment: Moment::Stuck { .. }
                    }
                )
            })
            .count()
    }

    fn texts(&self, session: &SessionId) -> Vec<String> {
        let events = self
            .engine
            .inner
            .store
            .events_after(session, 0, usize::MAX)
            .unwrap();
        project(&events)
            .items()
            .iter()
            .map(|item| match item {
                ThreadItem::Message { author, text, .. } => format!("{author:?}: {text}"),
                ThreadItem::Tools { calls, .. } => format!(
                    "tools: {}",
                    calls
                        .iter()
                        .map(|call| format!("{} {}", call.name, call.input))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                ThreadItem::Usage { .. } => "usage".to_owned(),
                ThreadItem::Note { tone, text, .. } => format!("{tone:?} note: {text}"),
                ThreadItem::Passed { to, held, .. } => format!("passed to {} held {held}", to.name),
            })
            .collect()
    }
}

#[tokio::test]
async fn a_bot_on_claude_code_asks_and_is_allowed_once_then_refused() {
    let mut rig = rig();
    let backend = rig.backend(subscription()).await;
    assert_eq!(backend.kind, BackendKind::ClaudeCode);
    let status = backend.claude.clone().unwrap();
    assert_eq!(status.plan.as_deref(), Some("Claude Pro"));
    assert_eq!(status.version.as_deref(), Some("2.1.332"));
    let bot = rig.bot(&backend);
    let session = bot.conversation.clone();
    assert!(bot.steers);

    rig.engine
        .send(&session, "Say hello in five words.")
        .await
        .unwrap();
    let mut replay = rig.process(FIRST).await;
    let sent = rig.engine.identity(&bot.id).unwrap().sent;
    assert_eq!(replay.peer.launch.instructions, sent);
    assert_eq!(replay.peer.launch.model.as_deref(), Some("haiku"));
    assert!(replay.peer.launch.keep);
    replay.play(2..=23).await;
    rig.wait_for(&session, RunState::Done).await;
    let record = rig.engine.inner.store.session(&session).unwrap().unwrap();
    assert_eq!(record.remote_id.as_deref(), Some(SESSION));
    assert_eq!(
        rig.engine.usage(&session).unwrap()[0].cost,
        Cost::Subscription
    );

    // A command that asks first, allowed once.
    rig.engine
        .send(
            &session,
            "Run the command `mkdir moss` in the current folder, then tell me in one sentence that it is done.",
        )
        .await
        .unwrap();
    replay.play(24..=42).await;
    rig.wait_for(&session, RunState::Waiting).await;
    let pending = rig.engine.pending();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].request.choices, ["once", "session", "deny"]);
    assert_eq!(pending[0].request.command.as_deref(), Some("mkdir moss"));
    rig.engine
        .answer(&session, &pending[0].request.id, Answer::AllowOnce)
        .await
        .unwrap();
    replay.play(43..=59).await;
    rig.wait_for(&session, RunState::Done).await;

    // A file that asks first, refused. Claude Code offered nothing for the session.
    rig.engine
        .send(
            &session,
            "Create a file named note.txt containing only the word moss. If you are not allowed, say so in one sentence and stop.",
        )
        .await
        .unwrap();
    replay.play(60..=98).await;
    rig.wait_for(&session, RunState::Waiting).await;
    let pending = rig.engine.pending();
    assert_eq!(pending[0].request.choices, ["once", "deny"]);
    rig.engine
        .answer(&session, &pending[0].request.id, Answer::Deny)
        .await
        .unwrap();
    replay.play(99..=118).await;
    rig.wait_for(&session, RunState::Done).await;

    let log = rig.engine.request_log(&session).unwrap();
    let results: Vec<&str> = log.iter().map(|entry| entry.result_text.as_str()).collect();
    assert_eq!(results, ["Denied", "Allowed once"]);
    let texts = rig.texts(&session);
    assert_eq!(texts[0], "You: Say hello in five words.");
    assert!(
        texts.contains(&"tools: shell mkdir moss".to_owned()),
        "{texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|text| text.starts_with("Bot: I'm not allowed")),
        "{texts:?}"
    );
    assert!(replay.peer.quiet().await, "nothing else was written");
}

#[tokio::test]
async fn allowing_for_the_session_sends_back_only_what_claude_code_offered_for_it() {
    let mut rig = rig();
    let backend = rig.backend(subscription()).await;
    let bot = rig.bot(&backend);
    let session = bot.conversation.clone();
    rig.engine
        .send(&session, "Say hello in five words.")
        .await
        .unwrap();
    let mut replay = rig.process(FIRST).await;
    replay.play(2..=11).await;
    let input = json!({ "command": "mkdir moss" });
    let suggestions = json!([
        { "type": "addRules", "rules": [{ "toolName": "Bash", "ruleContent": "mkdir moss *" }],
          "behavior": "allow", "destination": "localSettings" },
        { "type": "setMode", "mode": "acceptEdits", "destination": "session" },
    ]);
    replay
        .peer
        .send(can_use_tool("r1", "Bash", input.clone(), suggestions))
        .await;
    rig.wait_for(&session, RunState::Waiting).await;
    let pending = rig.engine.pending();
    assert_eq!(pending[0].request.choices, ["once", "session", "deny"]);
    let refused = rig
        .engine
        .answer(&session, &pending[0].request.id, Answer::AllowAlways)
        .await;
    assert!(refused.is_err(), "nothing is always allowed on Claude Code");
    rig.engine
        .answer(
            &session,
            &pending[0].request.id,
            Answer::Text {
                value: "session".into(),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        replay.peer.recv().await,
        json!({ "type": "control_response", "response": { "subtype": "success",
            "request_id": "r1", "response": { "behavior": "allow", "updatedInput": input,
            "updatedPermissions": [{ "type": "addRules",
                "rules": [{ "toolName": "Bash", "ruleContent": "mkdir moss *" }],
                "behavior": "allow", "destination": "session" }] } } })
    );
    rig.wait_until("the request closing", |rig| rig.engine.pending().is_empty())
        .await;
    let log = rig.engine.request_log(&session).unwrap();
    assert_eq!(log[0].result_text, "Allowed for this session");
}

/// The second recording through the engine: a message sent while a command runs joins the
/// turn, and one sent while a reply is written becomes the next turn without being written
/// to Claude Code a second time.
#[tokio::test]
async fn a_message_sent_while_it_works_reaches_the_bot_exactly_once_either_way() {
    let mut rig = rig();
    let backend = rig.backend(subscription()).await;
    let bot = rig.bot(&backend);
    let session = bot.conversation.clone();
    rig.engine
        .send(
            &session,
            "Run the command `sleep 8` and when it finishes reply with only the word done.",
        )
        .await
        .unwrap();
    let mut replay = rig.process(SECOND).await;
    replay.play(2..=26).await;
    rig.engine
        .send(&session, "Also add the word walnut to your reply.")
        .await
        .unwrap();
    replay.play(27..=44).await;
    rig.wait_for(&session, RunState::Done).await;
    assert_eq!(
        rig.texts(&session),
        [
            "You: Run the command `sleep 8` and when it finishes reply with only the word done.",
            "tools: shell sleep 8",
            "You: Also add the word walnut to your reply.",
            "Bot: done, walnut",
            "usage",
        ]
    );

    // Sent while the reply is written, it waits and becomes the next turn.
    rig.engine
        .send(&session, "Write about moss in exactly 400 words.")
        .await
        .unwrap();
    replay.play(45..=55).await;
    let late = "Stop writing and reply with only the word walnut.";
    rig.engine.send(&session, late).await.unwrap();
    replay.play(56..=194).await;
    rig.wait_until("the carried turn ending", |rig| {
        rig.texts(&session).iter().filter(|t| *t == "usage").count() == 3
    })
    .await;
    rig.wait_for(&session, RunState::Done).await;
    assert!(
        replay.peer.quiet().await,
        "the carried message is never written again"
    );
    let texts = rig.texts(&session);
    let late_line = format!("You: {late}");
    assert_eq!(
        texts.iter().filter(|text| **text == late_line).count(),
        1,
        "{texts:?}"
    );
    let at = texts.iter().position(|text| *text == late_line).unwrap();
    assert!(
        texts[at - 2].starts_with("Bot: Moss is one of the oldest"),
        "{texts:?}"
    );
    assert_eq!(texts[at + 1..], ["Bot: walnut", "usage"]);
}

/// Once stopped, a message Claude Code hadn't read goes back to the composer, and nothing
/// runs it.
#[tokio::test]
async fn a_message_waiting_when_the_person_stops_goes_back_and_never_runs() {
    let mut rig = rig();
    let backend = rig.backend(subscription()).await;
    let bot = rig.bot(&backend);
    let session = bot.conversation.clone();
    rig.engine
        .send(&session, "Say hello in five words.")
        .await
        .unwrap();
    let mut replay = rig.process(FIRST).await;
    replay.play(2..=11).await;
    rig.wait_for(&session, RunState::Thinking).await;
    rig.engine.send(&session, "And wave.").await.unwrap();
    assert_eq!(replay.peer.recv().await["type"], "user");
    let engine = rig.engine.clone();
    let stopped = session.clone();
    let stopping = tokio::spawn(async move { engine.stop(&stopped).await });
    let uuid = replay.uuid("d80c592b-46d1-4017-867c-0475a1bb762f");
    interrupted(&mut replay.peer, &uuid).await;
    stopping.await.unwrap().unwrap();
    rig.wait_for(&session, RunState::Idle).await;
    assert_eq!(rig.engine.open(&session).unwrap().draft, "And wave.");
    assert!(replay.peer.closed().await, "the process is ended");

    rig.engine.send(&session, "And wave.").await.unwrap();
    let mut next = rig.process(FIRST).await;
    assert_eq!(next.peer.launch.resume.as_deref(), Some(SESSION));
    next.initialize().await;
    let message = next.peer.recv().await;
    assert_eq!(message["message"]["content"][0]["text"], "And wave.");
}

/// The bot's folder is gone when the turn ends, so the message can't start the next one.
#[tokio::test]
async fn a_message_that_cannot_start_the_next_turn_goes_back_and_never_runs() {
    let mut rig = rig();
    let backend = rig.backend(subscription()).await;
    let bot = rig.bot(&backend);
    let session = bot.conversation.clone();
    rig.engine
        .send(&session, "Say hello in five words.")
        .await
        .unwrap();
    let mut replay = rig.process(FIRST).await;
    replay.play(2..=11).await;
    rig.wait_for(&session, RunState::Thinking).await;
    rig.engine.send(&session, "And wave.").await.unwrap();
    assert_eq!(replay.peer.recv().await["type"], "user");
    std::fs::remove_dir(rig.work.path()).unwrap();
    replay.play(12..=23).await;
    assert!(replay.peer.closed().await, "the process is ended");
    rig.wait_for(&session, RunState::Done).await;
    assert_eq!(rig.engine.open(&session).unwrap().draft, "And wave.");
}

#[tokio::test]
async fn a_message_waiting_when_a_turn_ends_without_a_reply_goes_back_and_never_runs() {
    let mut rig = rig();
    let backend = rig.backend(subscription()).await;
    let bot = rig.bot(&backend);
    let session = bot.conversation.clone();
    rig.engine
        .send(&session, "Say hello in five words.")
        .await
        .unwrap();
    let mut replay = rig.process(FIRST).await;
    replay.play(2..=11).await;
    rig.wait_for(&session, RunState::Thinking).await;
    rig.engine.send(&session, "And wave.").await.unwrap();
    assert_eq!(replay.peer.recv().await["type"], "user");
    replay.play(23..=23).await;
    rig.wait_for(&session, RunState::Error).await;
    assert_eq!(rig.engine.open(&session).unwrap().draft, "And wave.");
    assert!(replay.peer.closed().await, "the process is ended");
}

/// Claude Code keeps no record of a trial, so the person is pointed to the button that starts
/// it over.
#[tokio::test]
async fn a_trial_claude_code_cannot_carry_on_says_to_start_over() {
    let mut rig = rig();
    let backend = rig.backend(subscription()).await;
    let trial = rig.engine.trial_open(&backend.id, "", None).unwrap();
    let id = trial.bot.conversation.clone();
    let send = |instructions: &str| {
        let draft = TrialDraft {
            name: "Reed".into(),
            role: String::new(),
            instructions: instructions.to_owned(),
            model: Some("haiku".into()),
            codex: None,
            agent: None,
        };
        let (engine, id) = (rig.engine.clone(), id.clone());
        async move {
            engine
                .trial_send(&id, draft, "Say hello in five words.")
                .await
                .unwrap();
        }
    };
    send("Be brief.").await;
    let peer = rig.launches.next().await;
    let mut replay = Replay::new(peer, FIRST, &rig.folders.path().join("trial"));
    replay.play(2..=23).await;
    rig.wait_for(&id, RunState::Done).await;

    send("Be kind.").await;
    rig.wait_for(&id, RunState::Error).await;
    let changed =
        "Claude Code can't use the changed settings in this conversation. Start over to try them.";
    assert_eq!(
        rig.texts(&id).last().unwrap(),
        &format!("Stuck note: {changed}")
    );

    replay.peer.die();
    let claude = lock(&rig.engine.inner.claude)[&backend.id].clone();
    claude.shutdown().await;
    send("Be brief.").await;
    rig.wait_until("the second refusal", |rig| {
        rig.texts(&id).last().is_some_and(|text| {
            text == "Stuck note: Claude Code no longer has this conversation. Start over to try again."
        })
    })
    .await;
}

#[tokio::test]
async fn a_metered_account_records_the_price_claude_code_reported() {
    let mut rig = rig();
    let backend = rig.backend(metered()).await;
    let status = backend.claude.clone().unwrap();
    assert!(status.signed_in);
    assert_eq!(status.plan, None);
    assert!(status.usage.is_empty());
    let bot = rig.bot(&backend);
    let session = bot.conversation.clone();
    rig.engine
        .send(&session, "Say hello in five words.")
        .await
        .unwrap();
    let mut replay = rig.process(FIRST).await;
    replay.play(2..=4).await;
    let mut answer: Value = serde_json::from_str(&line_of(FIRST, 5)[2..]).unwrap();
    answer["response"]["response"]["account"] = metered();
    replay.peer.send(answer).await;
    replay.play(6..=23).await;
    rig.wait_for(&session, RunState::Done).await;
    let usage = rig.engine.usage(&session).unwrap();
    assert_eq!(
        usage[0].cost,
        Cost::Known {
            micros: Micros(6_080),
            billing: Billing::Metered,
        }
    );
}

#[tokio::test]
async fn an_interview_on_claude_code_reads_only_and_refuses_what_it_is_asked() {
    let mut rig = rig();
    let backend = rig.backend(subscription()).await;
    let engine = rig.engine.clone();
    let id = backend.id.clone();
    let asked = tokio::spawn(async move {
        engine
            .interview_questions(
                "i-1",
                crate::interview::InterviewContext {
                    backend: id,
                    model: Some("haiku".into()),
                    name: "Reed".into(),
                    role: "Tidies notes".into(),
                    instructions: String::new(),
                    goal: "Tidy my notes folder.".into(),
                    answers: Vec::new(),
                },
            )
            .await
    });
    let peer = rig.launches.next().await;
    assert!(peer.launch.interview);
    assert!(!peer.launch.keep);
    assert_eq!(peer.launch.access, Access::Read);
    assert_eq!(peer.launch.folder, rig.folders.path().join("interview"));
    let mut replay = Replay::new(peer, FIRST, rig.work.path());
    replay.initialize().await;
    let prompt = replay.peer.recv().await;
    assert_eq!(prompt["type"], "user");
    replay.play(7..=11).await;
    replay
        .peer
        .send(can_use_tool(
            "r2",
            "Read",
            json!({ "file_path": "/etc/passwd" }),
            json!([]),
        ))
        .await;
    let answer = replay.peer.recv().await;
    assert_eq!(answer["response"]["request_id"], "r2");
    assert_eq!(answer["response"]["response"]["behavior"], "deny");
    assert!(rig.engine.pending().is_empty());
    replay.peer.die();
    assert!(asked.await.unwrap().is_err());
}

#[tokio::test]
async fn a_second_claude_code_backend_is_refused() {
    let mut rig = rig();
    rig.backend(subscription()).await;
    let refused = rig
        .engine
        .add_backend(NewBackend {
            kind: BackendKind::ClaudeCode,
            label: "Another".into(),
            base_url: String::new(),
            key: None,
            agent: String::new(),
        })
        .await;
    assert!(
        matches!(refused, Err(EngineError::Invalid(message)) if message.contains("one is all it needs"))
    );
    assert!(!rig.launches.any());
    assert_eq!(rig.engine.backends().unwrap().len(), 1);
}

#[tokio::test]
async fn a_typed_path_runs_only_once_the_person_allowed_it() {
    let mut rig = rig();
    let program = rig.work.path().join("bin/claude");
    std::fs::create_dir_all(program.parent().unwrap()).unwrap();
    std::fs::write(&program, "").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = program.display().to_string();
    let typed_path = path.clone();
    let new = move || NewBackend {
        kind: BackendKind::ClaudeCode,
        label: "Claude Code".into(),
        base_url: typed_path.clone(),
        key: None,
        agent: String::new(),
    };

    let refused = rig.engine.add_backend(new()).await;
    assert!(matches!(refused, Err(EngineError::Invalid(message)) if message == NOT_APPROVED));
    let status = rig.engine.claude_status(&path).await;
    assert!(matches!(status, Err(EngineError::Invalid(message)) if message == NOT_APPROVED));
    assert!(rig.engine.backends().unwrap().is_empty());
    assert!(lock(&rig.given).is_empty(), "nothing was made to run it");
    assert!(!rig.launches.any());

    let typed = rig
        .engine
        .command_to_approve(BackendKind::ClaudeCode, "", &path)
        .unwrap()
        .expect("a typed path needs allowing");
    assert_eq!(typed.program, path);
    assert_eq!(typed.args[..3], ["-p", "--output-format", "stream-json"]);
    assert!(
        rig.engine
            .command_to_approve(BackendKind::ClaudeCode, "", "")
            .unwrap()
            .is_none()
    );
    rig.engine
        .approve(ApprovedCommand::allowed_by_person(typed.clone()));
    let engine = rig.engine.clone();
    let added = tokio::spawn(async move { engine.add_backend(new()).await });
    look(&mut rig, &subscription()).await;
    added.await.unwrap().unwrap();
    assert_eq!(*lock(&rig.given), [path]);
    let saved = rig.engine.inner.store.backends().unwrap();
    assert_eq!(saved[0].command.as_ref().map(|c| c.typed()), Some(&typed));
}

#[tokio::test]
async fn no_view_or_log_line_holds_the_accounts_email_or_organisation() {
    let (events, _guard) = crate::log::capture::start();
    let mut rig = rig();
    let backend = rig.backend(subscription()).await;
    let engine = rig.engine.clone();
    let id = backend.id.clone();
    let checked = tokio::spawn(async move { engine.claude_check(&id).await });
    look(&mut rig, &subscription()).await;
    let row = checked.await.unwrap().unwrap();
    let views = serde_json::to_string(&row).unwrap()
        + &serde_json::to_string(&rig.engine.backends().unwrap()).unwrap()
        + &serde_json::to_string(&rig.engine.claude_models(&backend.id).await.unwrap()).unwrap();
    let logged = format!("{:?}", events.all());
    for secret in ["person@example.com", "Example", "firstParty"] {
        assert!(!views.contains(secret), "a view holds {secret}");
        assert!(!logged.contains(secret), "the log holds {secret}");
    }
    let checks = events.named("backend", "checked");
    let check = checks
        .iter()
        .find(|event| event.field("kind") == Some("claude_code"))
        .expect("the check is logged");
    assert_eq!(check.field("claude_code_version"), Some("2.1.332"));
    assert_eq!(check.field("signed_in"), Some("true"));
    assert_eq!(check.field("plan"), Some("pro"));
}

#[tokio::test]
async fn the_models_come_with_claude_codes_default_first() {
    let mut rig = rig();
    let backend = rig.backend(subscription()).await;
    let models = rig.engine.claude_models(&backend.id).await.unwrap();
    assert_eq!(models[0].id, "default");
    let haiku = models.iter().find(|model| model.id == "haiku").unwrap();
    assert_eq!(haiku.name, "Haiku 5.5");
    assert_eq!(haiku.efforts, ["low", "medium", "high", "xhigh", "max"]);
    assert!(
        !rig.launches.any(),
        "the models known from the look are used"
    );
}

#[tokio::test]
async fn a_turn_cut_off_by_a_restart_is_cut_short_and_the_conversation_carries_on() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let mut first = rig_on(Store::open(&path).unwrap());
    let backend = first.backend(subscription()).await;
    let bot = first.bot(&backend);
    let session = bot.conversation.clone();
    first
        .engine
        .send(&session, "Say hello in five words.")
        .await
        .unwrap();
    let mut replay = first.process(FIRST).await;
    replay.play(2..=11).await;
    first.wait_for(&session, RunState::Thinking).await;

    let mut second = rig_on(Store::open(&path).unwrap());
    second.work = tempfile::tempdir().unwrap();
    second.engine.recover().await.unwrap();
    second.wait_for(&session, RunState::Error).await;
    assert_eq!(
        second.texts(&session).last().map(String::as_str),
        Some(format!("Stuck note: {CUT_SHORT}").as_str())
    );

    second.engine.send(&session, "Go on.").await.unwrap();
    look(&mut second, &subscription()).await;
    let mut peer = second.launches.next().await;
    assert_eq!(peer.launch.resume.as_deref(), Some(SESSION));
    initialize(&mut peer, &subscription()).await;
    let message = peer.recv().await;
    assert_eq!(message["session_id"], SESSION);
    assert_eq!(message["message"]["content"][0]["text"], "Go on.");
    drop(first);
}

#[tokio::test]
async fn nothing_starts_claude_code_once_mosspit_quits() {
    let mut rig = rig();
    let backend = rig.backend(subscription()).await;
    let bot = rig.bot(&backend);
    let session = bot.conversation.clone();
    rig.engine.set_draft(&session, "Hello").unwrap();

    rig.engine.shutdown().await;
    let refused = rig.engine.send(&session, "Hello").await.unwrap_err();
    assert_eq!(refused.to_string(), CLOSING);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!rig.launches.any());
    assert!(rig.texts(&session).is_empty());
    assert_eq!(rig.engine.open(&session).unwrap().draft, "Hello");
}

#[tokio::test]
async fn a_turn_begun_just_before_mosspit_quits_is_cut_short_and_starts_nothing() {
    let mut rig = rig();
    let backend = rig.backend(subscription()).await;
    let bot = rig.bot(&backend);
    let session = bot.conversation.clone();

    // Nothing yields in between, so the turn has not reached Claude Code yet.
    rig.engine.send(&session, "Hello").await.unwrap();
    rig.engine.shutdown().await;
    rig.wait_for(&session, RunState::Error).await;
    assert!(!rig.launches.any());
    assert_eq!(
        rig.texts(&session),
        ["You: Hello".to_owned(), format!("Stuck note: {CUT_SHORT}")]
    );
    assert_eq!(rig.stuck_moments(), 0);
}

#[tokio::test]
async fn a_bots_message_waiting_when_mosspit_quits_starts_its_turn_when_it_is_next_opened() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let mut first = rig_on(Store::open(&path).unwrap());
    let backend = first.backend(subscription()).await;
    let bot = first.bot(&backend);
    let session = bot.conversation.clone();
    first
        .engine
        .send(&session, "Say hello in five words.")
        .await
        .unwrap();
    let mut replay = first.process(FIRST).await;
    replay.play(2..=11).await;
    first.wait_for(&session, RunState::Thinking).await;
    let from = Sender {
        bot: BotId::new("moss"),
        name: "Moss".into(),
        look: "moss".into(),
        passes: 1,
        may_pass_to: Vec::new(),
        passed: Vec::new(),
    };
    let held = first
        .engine
        .begin_turn(&session, Outgoing::Passed("Check the notes.", &from));
    assert!(matches!(held, Ok(Begun::Waiting { flush: false })));

    let engine = first.engine.clone();
    let quitting = tokio::spawn(async move { engine.shutdown().await });
    assert!(replay.peer.closed().await, "its input is closed");
    // Claude Code ends once its input is closed.
    drop(replay);
    quitting.await.unwrap();
    first.wait_for(&session, RunState::Error).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!first.launches.any(), "Claude Code was started again");
    assert_eq!(first.stuck_moments(), 0);
    let waiting = first.engine.inner.store.waiting(&session).unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].from, Some(from));

    let mut second = rig_on(Store::open(&path).unwrap());
    second.engine.recover().await.unwrap();
    second.engine.open(&session).unwrap();
    look(&mut second, &subscription()).await;
    let mut peer = second.launches.next().await;
    assert_eq!(peer.launch.resume.as_deref(), Some(SESSION));
    initialize(&mut peer, &subscription()).await;
    let message = peer.recv().await["message"]["content"][0]["text"].to_string();
    assert!(message.contains("Check the notes."), "{message}");
    drop(first);
}

#[tokio::test]
async fn try_again_follows_claude_code_keeping_its_record() {
    let mut rig = rig();
    let backend = rig.backend(subscription()).await;
    let bot = rig.bot(&backend);
    let session = bot.conversation.clone();
    rig.engine
        .send(&session, "Say hello in five words.")
        .await
        .unwrap();
    let mut replay = rig.process(FIRST).await;
    replay.play(2..=23).await;
    rig.wait_for(&session, RunState::Done).await;
    rig.engine
        .send(
            &session,
            "Run the command `mkdir moss` in the current folder, then tell me in one sentence that it is done.",
        )
        .await
        .unwrap();
    replay.play(24..=42).await;
    rig.wait_for(&session, RunState::Waiting).await;
    let id = rig.engine.pending()[0].request.id.clone();
    rig.engine
        .answer(&session, &id, Answer::AllowOnce)
        .await
        .unwrap();
    replay.play(43..=59).await;
    rig.wait_for(&session, RunState::Done).await;
    let refused = rig.engine.redo(&session, None).await;
    assert!(matches!(refused, Err(EngineError::Invalid(message)) if message == CLAUDE_KEEPS));
}

#[tokio::test]
async fn a_move_made_from_any_thread_lets_the_process_go() {
    let mut rig = rig();
    let backend = rig.backend(subscription()).await;
    let bot = rig.bot(&backend);
    let session = bot.conversation.clone();
    let chat = BackendId::new("chat");
    rig.engine
        .inner
        .store
        .save_backend(&BackendRecord {
            id: chat.clone(),
            kind: BackendKind::OpenAi,
            label: "Chat".into(),
            base_url: "http://127.0.0.1:1".into(),
            key_ref: None,
            capabilities: None,
            note_on: true,
            note: None,
            agent: String::new(),
            command: None,
        })
        .unwrap();
    rig.engine
        .send(&session, "Say hello in five words.")
        .await
        .unwrap();
    let mut replay = rig.process(FIRST).await;
    replay.play(2..=23).await;
    rig.wait_for(&session, RunState::Done).await;

    std::thread::scope(|scope| {
        scope.spawn(|| {
            rig.engine
                .move_bot(
                    &bot.id,
                    MoveBot {
                        backend: chat,
                        handle: None,
                        model: Some("test-model".into()),
                        options: None,
                    },
                )
                .unwrap()
        });
    });
    let closed = tokio::time::timeout(Duration::from_secs(2), replay.peer.closed()).await;
    assert_eq!(closed, Ok(true), "the process is stopped");
}

#[tokio::test]
async fn an_effort_set_while_claude_code_works_starts_it_again_for_the_next_turn() {
    let mut rig = rig();
    let backend = rig.backend(subscription()).await;
    let bot = rig.bot(&backend);
    let session = bot.conversation.clone();
    rig.engine
        .send(&session, "Say hello in five words.")
        .await
        .unwrap();
    let mut replay = rig.process(FIRST).await;
    assert_eq!(replay.peer.launch.effort, None);
    replay.play(2..=11).await;

    let refused = rig.engine.set_effort(&bot.id, "ultra").await;
    assert!(matches!(
        refused,
        Err(EngineError::Invalid(message))
            if message == "That thinking effort isn't one this model offers. Choose another."
    ));
    let view = rig.engine.set_effort(&bot.id, "high").await.unwrap();
    assert_eq!(view.effort, "high");
    assert!(!rig.launches.any(), "the running turn keeps its process");
    replay.play(12..=23).await;
    rig.wait_for(&session, RunState::Done).await;

    rig.engine.send(&session, "And again.").await.unwrap();
    assert!(replay.peer.closed().await, "the old process is stopped");
    let next = rig.launches.next().await;
    assert_eq!(next.launch.effort.as_deref(), Some("high"));
    assert_eq!(next.launch.resume.as_deref(), Some(SESSION));
}
