//! A bot on the person's ChatGPT subscription goes through the engine's ordinary loop, with
//! Codex's app server played in memory.

use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::AtomicI64;

use serde_json::{Value, json};

use super::tests::{Collector, noted};
use super::*;
use crate::adapters::codex::memory::{Launches, MemoryLauncher, Peer};
use crate::adapters::codex::{Access, Launcher};
use crate::adapters::local::command::ApprovedCommand;
use crate::keys::MemoryKeys;
use crate::schedule::{CatchUp, Repeat, TimeOfDay};
use crate::thread::ThreadItem;

struct Rig {
    engine: Engine,
    launcher: Arc<MemoryLauncher>,
    launches: Launches,
    folders: tempfile::TempDir,
}

fn config(store: Store, folders: &tempfile::TempDir, launcher: Arc<dyn Launcher>) -> EngineConfig {
    let ticks = Arc::new(AtomicI64::new(1_000));
    EngineConfig {
        store,
        keys: Arc::new(MemoryKeys::new()),
        sink: Arc::new(Collector::default()),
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
            launcher: Arc::new(move |_| launcher.clone()),
        },
        acp: crate::engine::AcpSetup::off(),
        claude: crate::engine::ClaudeSetup::off(),
    }
}

fn rig_on(store: Store, folders: tempfile::TempDir) -> Rig {
    let (launcher, launches) = MemoryLauncher::new();
    let engine = Engine::new(config(store, &folders, launcher.clone())).unwrap();
    Rig {
        engine,
        launcher,
        launches,
        folders,
    }
}

fn rig() -> Rig {
    rig_on(
        Store::open_in_memory().unwrap(),
        tempfile::tempdir().unwrap(),
    )
}

/// Answers the checks a new app server is put through until the account is known.
async fn signed_in(peer: &mut Peer) {
    peer.start().await;
    let read = peer.expect("account/read").await;
    peer.reply(&read, json!({ "account": { "type": "chatgpt", "email": "person@example.com", "planType": "plus" } }))
        .await;
    let limits = peer.expect("account/rateLimits/read").await;
    peer.reply(
        &limits,
        json!({ "rateLimits": { "primary": { "usedPercent": 12, "windowDurationMins": 300 },
            "secondary": { "usedPercent": 3, "windowDurationMins": 10080 } } }),
    )
    .await;
}

impl Rig {
    /// Adds the ChatGPT backend and returns it with the app server the dialog started.
    async fn backend(&mut self) -> (BackendView, Peer) {
        let engine = self.engine.clone();
        let added = tokio::spawn(async move {
            engine
                .add_backend(NewBackend {
                    kind: BackendKind::Codex,
                    label: "ChatGPT".into(),
                    base_url: String::new(),
                    key: None,
                    agent: String::new(),
                })
                .await
        });
        let mut peer = self.launches.next().await;
        signed_in(&mut peer).await;
        (added.await.unwrap().unwrap(), peer)
    }

    fn bot(&self, backend: &BackendView, settings: CodexSettings) -> BotView {
        self.engine
            .new_bot(NewBot {
                backend: backend.id.clone(),
                handle: String::new(),
                name: "Reed".into(),
                model: Some("gpt-6.2-sol".into()),
                density: Density::Desk,
                role: "Tidies the notes".into(),
                instructions: "Be brief.".into(),
                look: String::new(),
                codex: Some(settings),
                agent: None,
                group: None,
            })
            .unwrap()
    }

    fn state(&self, session: &SessionId) -> RunState {
        let bots = self.engine.bots().unwrap();
        match bots.iter().find(|bot| &bot.conversation == session) {
            Some(bot) => bot.state,
            None => {
                self.engine
                    .inner
                    .store
                    .session(session)
                    .unwrap()
                    .unwrap()
                    .state
            }
        }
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
                        .map(|call| format!("{} {} {}", call.name, call.input, call.summary))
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

/// Answers a thread's start and its first turn's start, returning both calls.
async fn begin(peer: &mut Peer, thread: &str, turn: &str) -> (Value, Value) {
    let start = peer.expect("thread/start").await;
    peer.reply(&start, json!({ "thread": { "id": thread } }))
        .await;
    let call = peer.expect("turn/start").await;
    peer.reply(
        &call,
        json!({ "turn": { "id": turn, "status": "inProgress" } }),
    )
    .await;
    (start, call)
}

async fn note(peer: &mut Peer, method: &str, thread: &str, turn: &str, mut params: Value) {
    params["threadId"] = json!(thread);
    params["turnId"] = json!(turn);
    peer.notify(method, params).await;
}

async fn say(peer: &mut Peer, thread: &str, turn: &str, item: &str, text: &str) {
    note(
        peer,
        "item/agentMessage/delta",
        thread,
        turn,
        json!({ "itemId": item, "delta": text }),
    )
    .await;
}

async fn finish(peer: &mut Peer, thread: &str, turn: &str, status: &str) {
    note(
        peer,
        "thread/tokenUsage/updated",
        thread,
        turn,
        json!({ "tokenUsage": { "last": { "inputTokens": 100, "outputTokens": 10, "reasoningOutputTokens": 2, "cachedInputTokens": 40 } } }),
    )
    .await;
    peer.notify(
        "turn/completed",
        json!({ "threadId": thread, "turn": { "id": turn, "status": status, "error": null, "items": [] } }),
    )
    .await;
}

#[tokio::test]
async fn a_bot_on_codex_goes_through_a_turn_in_its_own_folder() {
    let mut rig = rig();
    let (backend, mut peer) = rig.backend().await;
    assert_eq!(backend.kind, BackendKind::Codex);
    let codex = backend.codex.clone().unwrap();
    assert_eq!(codex.plan.as_deref(), Some("ChatGPT Plus"));
    assert_eq!(codex.usage.len(), 2);
    let bot = rig.bot(&backend, CodexSettings::default());
    let own = rig.folders.path().join(bot.id.as_str());
    assert!(own.is_dir(), "the bot's own folder is made with it");
    assert_eq!(bot.codex, Some(CodexSettings::default()));

    let session = bot.conversation.clone();
    rig.engine.send(&session, "Tidy the notes.").await.unwrap();
    let (start, turn) = begin(&mut peer, "thread-1", "turn-1").await;
    let sent = rig.engine.identity(&bot.id).unwrap().sent.unwrap();
    assert_eq!(
        sent,
        noted(
            BackendKind::Codex,
            "Your name is Reed. Your role: Tidies the notes.",
            "Be brief."
        )
    );
    assert_eq!(
        start["params"],
        json!({
            "cwd": own,
            "sandbox": "read-only",
            "approvalPolicy": "untrusted",
            "developerInstructions": sent,
            "model": "gpt-6.2-sol",
            "ephemeral": false,
        })
    );
    assert_eq!(
        turn["params"]["input"],
        json!([{ "type": "text", "text": "Tidy the notes." }])
    );
    assert_eq!(
        turn["params"]["sandboxPolicy"],
        json!({ "type": "readOnly" })
    );
    rig.wait_for(&session, RunState::Thinking).await;

    say(&mut peer, "thread-1", "turn-1", "m-1", "Tidied.").await;
    finish(&mut peer, "thread-1", "turn-1", "completed").await;
    rig.wait_for(&session, RunState::Done).await;
    assert_eq!(
        rig.texts(&session),
        ["You: Tidy the notes.", "Bot: Tidied.", "usage"]
    );
    let record = rig.engine.inner.store.session(&session).unwrap().unwrap();
    assert_eq!(record.remote_id.as_deref(), Some("thread-1"));
    let usage = rig.engine.usage(&session).unwrap();
    assert_eq!(usage[0].cost, Cost::Subscription);
    assert_eq!(usage[0].usage.input_tokens, Some(100));
}

#[tokio::test]
async fn a_message_sent_while_it_works_goes_into_the_running_turn() {
    let mut rig = rig();
    let (backend, mut peer) = rig.backend().await;
    let bot = rig.bot(&backend, CodexSettings::default());
    assert!(bot.steers);
    let session = bot.conversation.clone();
    rig.engine.send(&session, "Count to forty.").await.unwrap();
    begin(&mut peer, "thread-1", "turn-1").await;
    say(&mut peer, "thread-1", "turn-1", "m-1", "1\n2\n").await;
    rig.wait_for(&session, RunState::Thinking).await;

    rig.engine
        .send(&session, "Say walnut instead.")
        .await
        .unwrap();
    let steer = peer.expect("turn/steer").await;
    assert_eq!(steer["params"]["expectedTurnId"], "turn-1");
    assert_eq!(
        steer["params"]["input"],
        json!([{ "type": "text", "text": "Say walnut instead." }])
    );
    peer.reply(&steer, json!({ "turnId": "turn-1" })).await;
    note(
        &mut peer,
        "item/started",
        "thread-1",
        "turn-1",
        json!({ "item": { "type": "userMessage", "id": "u-2", "content": [{ "type": "text", "text": "Say walnut instead." }] } }),
    )
    .await;
    say(&mut peer, "thread-1", "turn-1", "m-2", "walnut").await;
    finish(&mut peer, "thread-1", "turn-1", "completed").await;
    rig.wait_for(&session, RunState::Done).await;
    assert_eq!(
        rig.texts(&session),
        [
            "You: Count to forty.",
            "Bot: 1\n2\n",
            "You: Say walnut instead.",
            "Bot: walnut",
            "usage"
        ]
    );
}

#[tokio::test]
async fn a_message_lands_where_codex_read_it_and_not_after_the_tool_that_followed() {
    let mut rig = rig();
    let (backend, mut peer) = rig.backend().await;
    let bot = rig.bot(&backend, CodexSettings::default());
    let session = bot.conversation.clone();
    rig.engine.send(&session, "Say hello.").await.unwrap();
    begin(&mut peer, "thread-1", "turn-1").await;
    say(&mut peer, "thread-1", "turn-1", "m-1", "Hello.").await;
    rig.wait_for(&session, RunState::Thinking).await;

    rig.engine.send(&session, "List the folder.").await.unwrap();
    let steer = peer.expect("turn/steer").await;
    peer.reply(&steer, json!({ "turnId": "turn-1" })).await;
    note(
        &mut peer,
        "item/started",
        "thread-1",
        "turn-1",
        json!({ "item": { "type": "userMessage", "id": "u-2", "content": [{ "type": "text", "text": "List the folder." }] } }),
    )
    .await;
    say(&mut peer, "thread-1", "turn-1", "m-2", "I'll list it.").await;
    note(
        &mut peer,
        "item/started",
        "thread-1",
        "turn-1",
        json!({ "item": { "type": "commandExecution", "id": "exec-1", "command": "/bin/bash -lc 'ls'", "status": "inProgress" } }),
    )
    .await;
    peer.send(
        json!({ "id": 3, "method": "item/commandExecution/requestApproval", "params": {
        "threadId": "thread-1", "turnId": "turn-1", "itemId": "exec-1", "startedAtMs": 1,
        "command": "/bin/bash -lc 'ls'", "cwd": "/work/site",
        "availableDecisions": ["accept", "cancel"] } }),
    )
    .await;
    rig.wait_for(&session, RunState::Waiting).await;
    let texts = rig.texts(&session);
    assert_eq!(
        texts[..4],
        [
            "You: Say hello.",
            "Bot: Hello.",
            "You: List the folder.",
            "Bot: I'll list it."
        ]
    );
    assert!(rig.engine.inner.store.waiting(&session).unwrap().is_empty());
}

/// A bot whose turn is waiting on a command approval.
async fn waiting_on_approval(rig: &mut Rig) -> (BotView, Peer) {
    let (backend, mut peer) = rig.backend().await;
    let bot = rig.bot(&backend, CodexSettings::default());
    let session = bot.conversation.clone();
    rig.engine.send(&session, "Clean the build.").await.unwrap();
    begin(&mut peer, "thread-1", "turn-1").await;
    note(
        &mut peer,
        "item/started",
        "thread-1",
        "turn-1",
        json!({ "item": { "type": "commandExecution", "id": "exec-1", "command": "/bin/bash -lc 'rm -rf build'", "status": "inProgress" } }),
    )
    .await;
    peer.send(
        json!({ "id": 3, "method": "item/commandExecution/requestApproval", "params": {
        "threadId": "thread-1", "turnId": "turn-1", "itemId": "exec-1", "startedAtMs": 1,
        "command": "/bin/bash -lc 'rm -rf build'", "cwd": "/work/site",
        "availableDecisions": ["accept", "acceptForSession", "decline", "cancel"] } }),
    )
    .await;
    rig.wait_for(&session, RunState::Waiting).await;
    (bot, peer)
}

#[tokio::test]
async fn a_request_is_shown_and_answered() {
    let mut rig = rig();
    let (bot, mut peer) = waiting_on_approval(&mut rig).await;
    let session = bot.conversation.clone();
    let pending = rig.engine.pending();
    assert_eq!(pending.len(), 1);
    assert_eq!(
        pending[0].request.summary,
        "wants to run a command in /work/site."
    );
    assert_eq!(
        pending[0].request.command.as_deref(),
        Some("/bin/bash -lc 'rm -rf build'")
    );
    assert_eq!(pending[0].request.choices, ["once", "session", "deny"]);

    let id = pending[0].request.id.clone();
    rig.engine
        .answer(
            &session,
            &id,
            Answer::Text {
                value: "session".into(),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        peer.recv().await,
        json!({ "id": 3, "result": { "decision": "acceptForSession" } })
    );
    peer.notify(
        "serverRequest/resolved",
        json!({ "threadId": "thread-1", "requestId": 3 }),
    )
    .await;
    note(
        &mut peer,
        "item/completed",
        "thread-1",
        "turn-1",
        json!({ "item": { "type": "commandExecution", "id": "exec-1", "command": "rm -rf build", "status": "completed", "exitCode": 0, "aggregatedOutput": "" } }),
    )
    .await;
    say(&mut peer, "thread-1", "turn-1", "m-1", "Cleaned.").await;
    finish(&mut peer, "thread-1", "turn-1", "completed").await;
    rig.wait_for(&session, RunState::Done).await;
    assert!(rig.engine.pending().is_empty());
    let log = rig.engine.request_log(&session).unwrap();
    assert_eq!(log[0].result_text, "Allowed for this session");
    assert_eq!(
        rig.texts(&session),
        [
            "You: Clean the build.",
            "tools: shell rm -rf build exit 0",
            "Ok note: Allowed.",
            "Bot: Cleaned.",
            "usage"
        ]
    );
}

#[tokio::test]
async fn stopping_cancels_a_waiting_approval_and_interrupts_the_turn() {
    let mut rig = rig();
    let (bot, mut peer) = waiting_on_approval(&mut rig).await;
    let session = bot.conversation.clone();
    let engine = rig.engine.clone();
    let stopping = session.clone();
    let stop = tokio::spawn(async move { engine.stop(&stopping).await });
    assert_eq!(
        peer.recv().await,
        json!({ "id": 3, "result": { "decision": "cancel" } })
    );
    let interrupt = peer.expect("turn/interrupt").await;
    peer.reply(&interrupt, json!({})).await;
    stop.await.unwrap().unwrap();
    peer.notify(
        "turn/completed",
        json!({ "threadId": "thread-1", "turn": { "id": "turn-1", "status": "interrupted", "items": [] } }),
    )
    .await;
    rig.wait_for(&session, RunState::Idle).await;
}

#[tokio::test]
async fn deleting_a_bot_cancels_its_waiting_approval() {
    let mut rig = rig();
    let (bot, mut peer) = waiting_on_approval(&mut rig).await;
    let engine = rig.engine.clone();
    let id = bot.id.clone();
    let deleted = tokio::spawn(async move { engine.delete_bot(&id).await });
    assert_eq!(
        peer.recv().await,
        json!({ "id": 3, "result": { "decision": "cancel" } })
    );
    let interrupt = peer.expect("turn/interrupt").await;
    peer.reply(&interrupt, json!({})).await;
    deleted.await.unwrap().unwrap();
    assert!(rig.engine.bots().unwrap().is_empty());
}

#[tokio::test]
async fn a_schedules_run_goes_through_codex() {
    let mut rig = rig();
    let (backend, mut peer) = rig.backend().await;
    let bot = rig.bot(
        &backend,
        CodexSettings {
            folder: String::new(),
            access: Access::Change,
            effort: "high".into(),
        },
    );
    let schedule = rig
        .engine
        .new_schedule(ScheduleDraft {
            bot: bot.id.clone(),
            name: "Morning notes".into(),
            message: "Tidy the notes.".into(),
            repeat: Repeat::Daily {
                at: TimeOfDay { hour: 9, minute: 0 },
            },
            catch_up: CatchUp::Skip,
        })
        .unwrap();
    rig.engine.run_schedule_now(&schedule.id).await.unwrap();
    let (start, turn) = begin(&mut peer, "thread-run", "turn-run").await;
    assert_eq!(start["params"]["sandbox"], "workspace-write");
    assert_eq!(start["params"]["approvalPolicy"], "on-request");
    assert_eq!(turn["params"]["effort"], "high");
    let instructions = start["params"]["developerInstructions"].as_str().unwrap();
    assert!(
        instructions.contains("called \"Morning notes\""),
        "{instructions}"
    );
    assert!(
        instructions.contains("inside Codex's sandbox"),
        "{instructions}"
    );

    let run = rig
        .engine
        .inner
        .store
        .sessions()
        .unwrap()
        .into_iter()
        .find(|session| !session.schedule.is_empty())
        .unwrap()
        .id;
    say(&mut peer, "thread-run", "turn-run", "m-1", "Tidied.").await;
    finish(&mut peer, "thread-run", "turn-run", "completed").await;
    rig.wait_for(&run, RunState::Done).await;
    assert_eq!(
        rig.texts(&run),
        ["You: Tidy the notes.", "Bot: Tidied.", "usage"]
    );
}

#[tokio::test]
async fn the_note_for_codex_is_its_own_default_and_says_what_is_true() {
    let mut rig = rig();
    let (backend, _peer) = rig.backend().await;
    let note = situation::default_note(BackendKind::Codex);
    assert_eq!(backend.note_default, note);
    assert_ne!(note, situation::default_note(BackendKind::Hermes));
    for said in [
        "You are running in Mosspit",
        "rendered as Markdown",
        "HTML and maths notation appear as plain text",
        "on the person's own computer, in your working folder",
        "Mosspit shows the request to the person",
        "\"Attached file: \"",
        "notify the person",
        "Schedules section",
        "Today is {date} where the person is.",
    ] {
        assert!(note.contains(said), "{said}");
    }
    let composed = rig
        .engine
        .compose_identity("Reed", "", "Be brief.", Some(&backend.id))
        .unwrap()
        .unwrap();
    assert_eq!(
        composed,
        noted(BackendKind::Codex, "Your name is Reed.", "Be brief.")
    );
}

#[tokio::test]
async fn a_stored_choice_that_is_not_one_of_the_two_is_refused() {
    let mut rig = rig();
    let (backend, mut peer) = rig.backend().await;
    let bot = rig.bot(&backend, CodexSettings::default());
    for word in ["danger-full-access", "never", "full", ""] {
        let mut record = rig.engine.inner.store.bot(&bot.id).unwrap().unwrap();
        record.access = word.into();
        rig.engine.inner.store.save_bot(&record).unwrap();
        let refused = rig.engine.send(&bot.conversation, "Go.").await;
        assert!(
            matches!(&refused, Err(EngineError::Invalid(message)) if message.contains("couldn't read what this bot may do")),
            "{word}: {refused:?}"
        );
    }
    assert!(
        peer.quiet().await,
        "Codex was never asked to start a thread"
    );
    assert!(
        rig.texts(&bot.conversation).is_empty(),
        "nothing was stored"
    );
}

#[tokio::test]
async fn a_bots_folder_must_exist_and_be_a_folder() {
    let mut rig = rig();
    let (backend, mut peer) = rig.backend().await;
    let place = tempfile::tempdir().unwrap();
    let file = place.path().join("notes.txt");
    std::fs::write(&file, "").unwrap();
    for folder in [place.path().join("gone"), file] {
        let refused = rig.engine.new_bot(NewBot {
            backend: backend.id.clone(),
            handle: String::new(),
            name: "Reed".into(),
            model: None,
            density: Density::Desk,
            role: String::new(),
            instructions: String::new(),
            look: String::new(),
            codex: Some(CodexSettings {
                folder: folder.display().to_string(),
                access: Access::Read,
                effort: String::new(),
            }),
            agent: None,
            group: None,
        });
        assert!(
            matches!(refused, Err(EngineError::Invalid(_))),
            "{folder:?}"
        );
    }

    let chosen = place.path().join("site");
    std::fs::create_dir(&chosen).unwrap();
    let bot = rig.bot(
        &backend,
        CodexSettings {
            folder: chosen.display().to_string(),
            access: Access::Change,
            effort: String::new(),
        },
    );
    assert!(
        !rig.folders.path().join(bot.id.as_str()).exists(),
        "no folder is made for a bot with its own"
    );
    std::fs::remove_dir(&chosen).unwrap();
    let refused = rig.engine.send(&bot.conversation, "Go.").await;
    assert!(
        matches!(refused, Err(EngineError::Invalid(message)) if message.contains("no longer there"))
    );
    assert!(peer.quiet().await);
}

#[tokio::test]
async fn a_second_chatgpt_backend_is_refused() {
    let mut rig = rig();
    rig.backend().await;
    let refused = rig
        .engine
        .add_backend(NewBackend {
            kind: BackendKind::Codex,
            label: "Another".into(),
            base_url: String::new(),
            key: None,
            agent: String::new(),
        })
        .await;
    assert!(
        matches!(refused, Err(EngineError::Invalid(message)) if message.contains("one is all it needs"))
    );
}

#[tokio::test]
async fn a_backend_is_not_saved_when_codex_cannot_be_found() {
    let mut rig = rig();
    rig.launcher.set_found(false);
    let status = rig.engine.codex_status("").await.unwrap();
    assert!(!status.found);
    let refused = rig
        .engine
        .add_backend(NewBackend {
            kind: BackendKind::Codex,
            label: "ChatGPT".into(),
            base_url: String::new(),
            key: None,
            agent: String::new(),
        })
        .await;
    assert!(
        matches!(refused, Err(EngineError::Invalid(message)) if message == crate::adapters::codex::NOT_FOUND)
    );
    assert!(rig.engine.backends().unwrap().is_empty());
    assert!(!rig.launches.any());
}

/// Allows a copy of Codex in `dir`, which is never started, and returns its path.
fn another_codex(engine: &Engine, dir: &std::path::Path) -> String {
    let path = dir.join("codex");
    std::fs::write(&path, "#!/bin/sh\nexit 1\n").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = path.to_str().unwrap().to_owned();
    let typed = engine
        .command_to_approve(BackendKind::Codex, "", &path)
        .unwrap()
        .unwrap();
    engine.approve(ApprovedCommand::allowed_by_person(typed));
    path
}

#[tokio::test]
async fn a_codex_the_dialog_stopped_while_it_was_being_saved_is_started_again_when_needed() {
    let mut rig = rig();
    let engine = rig.engine.clone();
    let added = tokio::spawn(async move {
        engine
            .add_backend(NewBackend {
                kind: BackendKind::Codex,
                label: "ChatGPT".into(),
                base_url: String::new(),
                key: None,
                agent: String::new(),
            })
            .await
    });
    let mut stopped = rig.launches.next().await;
    stopped.start().await;
    let read = stopped.expect("account/read").await;
    stopped
        .reply(&read, json!({ "account": { "type": "chatgpt" } }))
        .await;
    stopped.expect("account/rateLimits/read").await;

    // The person types another path before the save is through.
    let elsewhere = tempfile::tempdir().unwrap();
    let path = another_codex(&rig.engine, elsewhere.path());
    let check = |path: String| {
        let engine = rig.engine.clone();
        tokio::spawn(async move { engine.codex_status(&path).await })
    };
    let looked = check(path.clone());
    let mut other = rig.launches.next().await;
    signed_in(&mut other).await;
    assert!(looked.await.unwrap().unwrap().signed_in);
    assert!(stopped.ended().await);
    let backend = added.await.unwrap().unwrap();

    let bot = rig.bot(&backend, CodexSettings::default());
    rig.engine.send(&bot.conversation, "Go.").await.unwrap();
    let mut peer = rig.launches.next().await;
    peer.start().await;
    begin(&mut peer, "thread-1", "turn-1").await;

    // The Codex at the other path is still the dialog's.
    let looked = check(path);
    let read = other.expect("account/read").await;
    other.reply(&read, json!({ "account": null })).await;
    assert!(looked.await.unwrap().unwrap().found);
}

#[tokio::test]
async fn try_again_follows_codex_keeping_its_record() {
    let mut rig = rig();
    let (backend, mut peer) = rig.backend().await;
    let bot = rig.bot(&backend, CodexSettings::default());
    let session = bot.conversation.clone();
    rig.engine.send(&session, "First.").await.unwrap();
    begin(&mut peer, "thread-1", "turn-1").await;
    say(&mut peer, "thread-1", "turn-1", "m-1", "One.").await;
    finish(&mut peer, "thread-1", "turn-1", "completed").await;
    rig.wait_for(&session, RunState::Done).await;

    // The first message can be sent again, in a new thread.
    rig.engine.redo(&session, None).await.unwrap();
    let start = peer.expect("thread/start").await;
    peer.reply(&start, json!({ "thread": { "id": "thread-2" } }))
        .await;
    let call = peer.expect("turn/start").await;
    peer.reply(&call, json!({ "turn": { "id": "turn-2" } }))
        .await;
    say(&mut peer, "thread-2", "turn-2", "m-2", "One again.").await;
    finish(&mut peer, "thread-2", "turn-2", "completed").await;
    rig.wait_for(&session, RunState::Done).await;

    rig.engine.send(&session, "Second.").await.unwrap();
    let call = peer.expect("turn/start").await;
    assert_eq!(call["params"]["threadId"], "thread-2");
    peer.reply(&call, json!({ "turn": { "id": "turn-3" } }))
        .await;
    say(&mut peer, "thread-2", "turn-3", "m-3", "Two.").await;
    finish(&mut peer, "thread-2", "turn-3", "completed").await;
    rig.wait_for(&session, RunState::Done).await;
    let refused = rig.engine.redo(&session, None).await;
    assert!(matches!(refused, Err(EngineError::Invalid(message)) if message == CODEX_KEEPS));
}

#[tokio::test]
async fn a_turn_cut_off_by_a_restart_is_cut_short_and_the_conversation_carries_on_in_its_thread() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let mut first = rig_on(Store::open(&path).unwrap(), tempfile::tempdir().unwrap());
    let (backend, mut peer) = first.backend().await;
    let bot = first.bot(&backend, CodexSettings::default());
    let session = bot.conversation.clone();
    first.engine.send(&session, "Go.").await.unwrap();
    begin(&mut peer, "thread-1", "turn-1").await;
    say(&mut peer, "thread-1", "turn-1", "m-1", "Half").await;
    for _ in 0..400 {
        if first.texts(&session).len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    let mut second = rig_on(Store::open(&path).unwrap(), tempfile::tempdir().unwrap());
    second.engine.recover().await.unwrap();
    second.wait_for(&session, RunState::Error).await;
    assert_eq!(
        second.texts(&session),
        ["You: Go.", "Bot: Half", &format!("Stuck note: {CUT_SHORT}")]
    );

    second.engine.send(&session, "Carry on.").await.unwrap();
    let mut peer = second.launches.next().await;
    peer.start().await;
    let resume = peer.expect("thread/resume").await;
    assert_eq!(resume["params"]["threadId"], "thread-1");
    assert_eq!(resume["params"]["sandbox"], "read-only");
    peer.reply(&resume, json!({ "thread": { "id": "thread-1" } }))
        .await;
    let told = peer.expect("thread/inject_items").await;
    peer.reply(&told, json!({})).await;
    let call = peer.expect("turn/start").await;
    assert_eq!(call["params"]["threadId"], "thread-1");
    peer.reply(&call, json!({ "turn": { "id": "turn-2" } }))
        .await;
    say(&mut peer, "thread-1", "turn-2", "m-2", "Carried on.").await;
    finish(&mut peer, "thread-1", "turn-2", "completed").await;
    second.wait_for(&session, RunState::Done).await;
    drop(first);
}

#[tokio::test]
async fn a_trial_runs_in_a_thread_codex_does_not_keep() {
    let mut rig = rig();
    let (backend, mut peer) = rig.backend().await;
    let trial = rig.engine.trial_open(&backend.id, "", None).unwrap();
    let id = trial.bot.conversation.clone();
    rig.engine
        .trial_send(
            &id,
            TrialDraft {
                name: "Reed".into(),
                role: String::new(),
                instructions: String::new(),
                model: None,
                codex: None,
                agent: None,
            },
            "Hello.",
        )
        .await
        .unwrap();
    let (start, _) = begin(&mut peer, "thread-t", "turn-t").await;
    assert_eq!(start["params"]["ephemeral"], true);
    assert_eq!(start["params"]["sandbox"], "read-only");
    assert_eq!(
        start["params"]["cwd"],
        json!(rig.folders.path().join("trial"))
    );
    assert!(start["params"].get("model").is_none());
}

#[tokio::test]
async fn an_interview_on_codex_reads_only_and_refuses_what_it_is_asked() {
    let mut rig = rig();
    let (backend, mut peer) = rig.backend().await;
    let engine = rig.engine.clone();
    let id = backend.id.clone();
    let asked = tokio::spawn(async move {
        engine
            .interview_questions(
                "i-1",
                crate::interview::InterviewContext {
                    backend: id,
                    model: None,
                    name: "Reed".into(),
                    role: "Tidies notes".into(),
                    instructions: String::new(),
                    goal: "Tidy my notes folder.".into(),
                    answers: Vec::new(),
                },
            )
            .await
    });
    let (start, _) = begin(&mut peer, "thread-i", "turn-i").await;
    assert_eq!(start["params"]["ephemeral"], true);
    assert_eq!(start["params"]["sandbox"], "read-only");
    assert_eq!(start["params"]["approvalPolicy"], "untrusted");
    assert_eq!(
        start["params"]["cwd"],
        json!(rig.folders.path().join("interview"))
    );
    peer.send(json!({ "id": 5, "method": "item/commandExecution/requestApproval", "params": {
        "threadId": "thread-i", "turnId": "turn-i", "itemId": "x", "startedAtMs": 1, "command": "ls" } }))
        .await;
    assert_eq!(
        peer.recv().await,
        json!({ "id": 5, "result": { "decision": "decline" } })
    );
    asked.abort();
}

/// Answers one `model/list` with a model that offers two efforts.
async fn list_models(peer: &mut Peer) {
    let list = peer.expect("model/list").await;
    peer.reply(
        &list,
        json!({ "data": [{ "id": "gpt-6.2-sol", "displayName": "GPT-6.2 Sol", "isDefault": true,
            "supportedReasoningEfforts": [{ "reasoningEffort": "low" }, { "reasoningEffort": "high" }],
            "defaultReasoningEffort": "low" }] }),
    )
    .await;
}

#[tokio::test]
async fn an_effort_set_alone_reaches_codex_with_the_next_turn_and_only_one_the_model_offers() {
    let mut rig = rig();
    let (backend, mut peer) = rig.backend().await;
    let bot = rig.bot(&backend, CodexSettings::default());

    let engine = rig.engine.clone();
    let id = bot.id.clone();
    let refused = tokio::spawn(async move { engine.set_effort(&id, "xhigh").await });
    list_models(&mut peer).await;
    assert!(matches!(
        refused.await.unwrap(),
        Err(EngineError::Invalid(message))
            if message == "That thinking effort isn't one this model offers. Choose another."
    ));

    let engine = rig.engine.clone();
    let id = bot.id.clone();
    let set = tokio::spawn(async move { engine.set_effort(&id, "high").await });
    list_models(&mut peer).await;
    let view = set.await.unwrap().unwrap();
    assert_eq!(view.effort, "high");
    assert_eq!(
        view.codex.unwrap().effort,
        "high",
        "the editor sees the same"
    );

    let session = bot.conversation.clone();
    rig.engine.send(&session, "Tidy the notes.").await.unwrap();
    let (_, turn) = begin(&mut peer, "thread-1", "turn-1").await;
    assert_eq!(turn["params"]["effort"], "high");
}

#[tokio::test]
async fn a_chatgpt_backend_takes_a_new_name_and_nothing_else() {
    let mut rig = rig();
    let (backend, mut peer) = rig.backend().await;

    let changed = rig
        .engine
        .update_backend(
            &backend.id,
            BackendChange {
                label: "Work ChatGPT".into(),
                base_url: "http://elsewhere".into(),
                key: Some(Secret::new("sk-ignored")),
                forget_key: true,
            },
        )
        .await
        .unwrap();

    assert_eq!(changed.label, "Work ChatGPT");
    assert_eq!(changed.base_url, backend.base_url);
    assert!(!changed.has_key);
    assert!(peer.quiet().await);
}

#[tokio::test]
async fn an_edit_to_a_bot_reaches_codex_with_the_next_message() {
    let mut rig = rig();
    let (backend, mut peer) = rig.backend().await;
    let settings = CodexSettings {
        effort: "high".into(),
        ..CodexSettings::default()
    };
    let bot = rig.bot(&backend, settings);
    let session = bot.conversation.clone();
    rig.engine.send(&session, "One").await.unwrap();
    let (_, first) = begin(&mut peer, "thread-1", "turn-1").await;
    assert_eq!(first["params"]["model"], "gpt-6.2-sol");
    assert_eq!(first["params"]["effort"], "high");
    say(&mut peer, "thread-1", "turn-1", "m-1", "Ok").await;
    finish(&mut peer, "thread-1", "turn-1", "completed").await;
    rig.wait_for(&session, RunState::Done).await;

    rig.engine
        .edit_bot(
            &bot.id,
            EditBot {
                backend: None,
                handle: String::new(),
                name: "Reed".into(),
                model: None,
                role: "Tidies the notes".into(),
                instructions: "Answer in French.".into(),
                look: String::new(),
                codex: Some(CodexSettings::default()),
                agent: None,
            },
        )
        .unwrap();
    rig.engine.send(&session, "Two").await.unwrap();
    let told = peer.expect("thread/inject_items").await;
    let text = told["params"]["items"][0]["content"][0]["text"].as_str();
    assert!(text.unwrap().ends_with("Answer in French."));
    peer.reply(&told, json!({})).await;
    let read = peer.expect("config/read").await;
    peer.reply(
        &read,
        json!({ "config": { "model": "gpt-6-astra", "model_reasoning_effort": "low" } }),
    )
    .await;
    let second = peer.expect("turn/start").await;
    assert_eq!(second["params"]["model"], "gpt-6-astra");
    assert_eq!(second["params"]["effort"], "low");
}

#[tokio::test]
async fn a_request_after_codex_restarts_is_a_new_one_with_its_own_answer() {
    let mut rig = rig();
    let (bot, mut peer) = waiting_on_approval(&mut rig).await;
    let session = bot.conversation.clone();
    let first = rig.engine.pending()[0].request.id.clone();
    rig.engine
        .answer(&session, &first, Answer::Deny)
        .await
        .unwrap();
    peer.recv().await;
    peer.notify(
        "serverRequest/resolved",
        json!({ "threadId": "thread-1", "requestId": 3 }),
    )
    .await;
    peer.die();
    rig.wait_for(&session, RunState::Error).await;

    rig.engine.send(&session, "Again.").await.unwrap();
    let mut peer = rig.launches.next().await;
    peer.start().await;
    let resume = peer.expect("thread/resume").await;
    peer.reply(&resume, json!({ "thread": { "id": "thread-1" } }))
        .await;
    let told = peer.expect("thread/inject_items").await;
    peer.reply(&told, json!({})).await;
    let call = peer.expect("turn/start").await;
    peer.reply(&call, json!({ "turn": { "id": "turn-2" } }))
        .await;
    // The new Codex counts its requests from the start, so it comes to the same number.
    peer.send(
        json!({ "id": 3, "method": "item/commandExecution/requestApproval", "params": {
        "threadId": "thread-1", "turnId": "turn-2", "itemId": "exec-2",
        "command": "make deploy", "cwd": "/work/site",
        "availableDecisions": ["accept", "cancel"] } }),
    )
    .await;
    rig.wait_for(&session, RunState::Waiting).await;
    let second = rig.engine.pending()[0].request.id.clone();
    rig.engine
        .answer(&session, &second, Answer::AllowOnce)
        .await
        .unwrap();
    assert_eq!(
        peer.recv().await,
        json!({ "id": 3, "result": { "decision": "accept" } })
    );
    let log = rig.engine.request_log(&session).unwrap();
    let mut commands: Vec<_> = log.iter().filter_map(|r| r.command.as_deref()).collect();
    commands.sort_unstable();
    assert_eq!(
        commands,
        ["/bin/bash -lc 'rm -rf build'", "make deploy"],
        "each request keeps its own place in the log"
    );
}

#[tokio::test]
async fn questions_asked_together_show_one_after_another() {
    let mut rig = rig();
    let (backend, mut peer) = rig.backend().await;
    let bot = rig.bot(&backend, CodexSettings::default());
    let session = bot.conversation.clone();
    rig.engine.send(&session, "Start it.").await.unwrap();
    begin(&mut peer, "thread-1", "turn-1").await;
    peer.send(
        json!({ "id": 11, "method": "item/tool/requestUserInput", "params": {
        "threadId": "thread-1", "turnId": "turn-1", "itemId": "q", "isBlocking": true,
        "questions": [{ "id": "lang", "question": "Which language?" },
            { "id": "why", "question": "Why now?" }] } }),
    )
    .await;
    rig.wait_for(&session, RunState::Waiting).await;
    let mut asked = Vec::new();
    for value in ["Rust", "It is time"] {
        for _ in 0..400 {
            if rig.engine.pending().len() == 2 - asked.len() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let events = rig
            .engine
            .inner
            .store
            .events_after(&session, 0, usize::MAX)
            .unwrap();
        let shown = project(&events).request().cloned().unwrap();
        rig.engine
            .answer(
                &session,
                &shown.id,
                Answer::Text {
                    value: value.into(),
                },
            )
            .await
            .unwrap();
        asked.push(shown.summary);
    }
    assert_eq!(asked, ["asks: Which language?", "asks: Why now?"]);
    assert_eq!(
        peer.recv().await["result"]["answers"],
        json!({ "lang": { "answers": ["Rust"] }, "why": { "answers": ["It is time"] } })
    );
}

#[tokio::test]
async fn quitting_ends_a_codex_that_is_still_starting() {
    let mut rig = rig();
    let engine = rig.engine.clone();
    let status = tokio::spawn(async move { engine.codex_status("").await });
    let mut peer = rig.launches.next().await;
    peer.expect("initialize").await;
    tokio::time::timeout(Duration::from_secs(1), rig.engine.shutdown())
        .await
        .expect("it doesn't wait for Codex to start");
    assert!(peer.ended().await);
    assert!(status.await.unwrap().is_err());
}

/// A Codex that never finishes being started.
struct NeverStarts;

#[async_trait::async_trait]
impl Launcher for NeverStarts {
    fn found(&self) -> bool {
        true
    }

    async fn launch(&self) -> Result<crate::adapters::local::transport::Pipes, BackendError> {
        std::future::pending().await
    }
}

#[tokio::test]
async fn quitting_goes_ahead_when_an_adapter_never_lets_go() {
    let folders = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let engine = Engine::new(EngineConfig {
        stop_timeout: Duration::from_millis(100),
        ..config(store, &folders, Arc::new(NeverStarts))
    })
    .unwrap();
    let asking = engine.clone();
    let status = tokio::spawn(async move { asking.codex_status("").await });
    tokio::time::sleep(Duration::from_millis(50)).await;
    tokio::time::timeout(Duration::from_secs(1), engine.shutdown())
        .await
        .expect("it gives up on Codex in time");
    status.abort();
}
