//! A bot on a command-line agent goes through the engine's ordinary loop, with the agent
//! played in memory, and a command the person typed runs only once they allow it.

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::AtomicI64;

use serde_json::{Value, json};

use super::tests::Collector;
use super::*;
use crate::adapters::acp::memory::{Launches, MemoryLauncher, Peer};
use crate::adapters::acp::{AgentSettings, OTHER};
use crate::adapters::local::command::{ApprovedCommand, TypedCommand};
use crate::adapters::local::transport::Launcher;
use crate::keys::MemoryKeys;
use crate::schedule::{CatchUp, Repeat, TimeOfDay};

struct Rig {
    engine: Engine,
    launches: Launches,
    /// What each start was asked for: "usual" or the allowed program's path.
    started: Arc<Mutex<Vec<String>>>,
    _folders: tempfile::TempDir,
    work: tempfile::TempDir,
}

fn rig() -> Rig {
    let (launcher, launches) = MemoryLauncher::new();
    let started = Arc::new(Mutex::new(Vec::new()));
    let seen = started.clone();
    let folders = tempfile::tempdir().unwrap();
    let ticks = Arc::new(AtomicI64::new(1_000));
    let engine = Engine::new(EngineConfig {
        store: Store::open_in_memory().unwrap(),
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
            launcher: Arc::new(|_| MemoryLauncher::missing() as Arc<dyn Launcher>),
        },
        acp: AcpSetup {
            launcher: Arc::new(move |launch| {
                lock(&seen).push(match launch {
                    AgentLaunch::Usual(agent) => format!("usual {}", agent.id),
                    AgentLaunch::Approved(command) => command.typed().program.clone(),
                });
                launcher.clone() as Arc<dyn Launcher>
            }),
            stop_grace: Duration::from_millis(300),
        },
        claude: ClaudeSetup::off(),
    })
    .unwrap();
    Rig {
        engine,
        launches,
        started,
        _folders: folders,
        work: tempfile::tempdir().unwrap(),
    }
}

/// A file anyone may run, standing in for an agent's program. It is never started.
fn program(dir: &std::path::Path, name: &str) -> String {
    let path = dir.join(name);
    std::fs::write(&path, "#!/bin/sh\nexit 1\n").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path.to_str().unwrap().to_owned()
}

fn new_backend(agent: &str, given: &str) -> NewBackend {
    NewBackend {
        kind: BackendKind::Acp,
        label: "Some agent".into(),
        base_url: given.into(),
        key: None,
        agent: agent.into(),
    }
}

impl Rig {
    /// Adds a backend for opencode where it usually is, answering the check it is put through.
    async fn opencode(&mut self) -> (BackendView, Peer) {
        let engine = self.engine.clone();
        let added =
            tokio::spawn(async move { engine.add_backend(new_backend("opencode", "")).await });
        let mut peer = self.launches.next().await;
        peer.start_agent(true).await;
        peer.new_session("check").await;
        (added.await.unwrap().unwrap(), peer)
    }

    fn bot(&self, backend: &BackendView, settings: AgentSettings) -> BotView {
        self.engine
            .new_bot(NewBot {
                backend: backend.id.clone(),
                handle: String::new(),
                name: "Reed".into(),
                model: Some("opencode/big-pickle".into()),
                density: Density::Desk,
                role: "Tidies the notes".into(),
                instructions: "Be brief.".into(),
                look: String::new(),
                codex: None,
                agent: Some(settings),
                group: None,
            })
            .unwrap()
    }

    fn state(&self, session: &SessionId) -> RunState {
        let bots = self.engine.bots().unwrap();
        bots.iter()
            .find(|bot| &bot.conversation == session)
            .map(|bot| bot.state)
            .unwrap()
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

async fn update(peer: &mut Peer, session: &str, update: Value) {
    peer.update(session, update).await;
}

#[tokio::test]
async fn a_typed_command_that_was_not_allowed_is_refused_and_never_started() {
    let mut rig = rig();
    let line = format!("{} acp --flag", program(rig.work.path(), "some-agent"));
    let refused = rig.engine.add_backend(new_backend(OTHER, &line)).await;
    assert!(matches!(refused, Err(EngineError::Invalid(message)) if message == NOT_APPROVED));
    let refused = rig.engine.acp_status(OTHER, &line, "Mine").await;
    assert!(matches!(refused, Err(EngineError::Invalid(message)) if message == NOT_APPROVED));
    assert!(!rig.launches.any());
    assert!(lock(&rig.started).is_empty());

    // Allowing a different command allows nothing here.
    let typed = rig
        .engine
        .command_to_approve(BackendKind::Acp, OTHER, &line)
        .unwrap()
        .unwrap();
    assert_eq!(typed.args, ["acp", "--flag"]);
    rig.engine
        .approve(ApprovedCommand::allowed_by_person(TypedCommand {
            args: vec!["acp".into()],
            ..typed.clone()
        }));
    assert!(
        rig.engine
            .add_backend(new_backend(OTHER, &line))
            .await
            .is_err()
    );
    assert!(!rig.launches.any());

    rig.engine
        .approve(ApprovedCommand::allowed_by_person(typed.clone()));
    let engine = rig.engine.clone();
    let added = tokio::spawn(async move { engine.add_backend(new_backend(OTHER, &line)).await });
    let mut peer = rig.launches.next().await;
    peer.start_agent(true).await;
    peer.new_session("check").await;
    let view = added.await.unwrap().unwrap();
    assert_eq!(*lock(&rig.started), vec![typed.program.clone()]);
    let agent = view.acp.unwrap();
    assert_eq!(agent.command, Some(typed));
    assert_eq!(agent.name, "Some agent");
    assert!(agent.schedules);
}

#[tokio::test]
async fn a_named_agent_where_the_person_said_needs_allowing_and_one_found_as_usual_does_not() {
    let mut rig = rig();
    let given = program(rig.work.path(), "opencode");
    let refused = rig.engine.acp_status("opencode", &given, "").await;
    assert!(matches!(refused, Err(EngineError::Invalid(message)) if message == NOT_APPROVED));
    let typed = rig
        .engine
        .command_to_approve(
            BackendKind::Acp,
            "opencode",
            rig.work.path().to_str().unwrap(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        (typed.program.as_str(), typed.args.as_slice()),
        (given.as_str(), ["acp".to_owned()].as_slice())
    );

    assert_eq!(
        rig.engine
            .command_to_approve(BackendKind::Acp, "opencode", "")
            .unwrap(),
        None
    );
    let (view, _peer) = rig.opencode().await;
    assert_eq!(lock(&rig.started).as_slice(), ["usual opencode"]);
    assert_eq!(view.acp.unwrap().status.version.as_deref(), Some("2.3.2"));

    let again = rig.engine.add_backend(new_backend("opencode", "")).await;
    assert!(
        matches!(again, Err(EngineError::Invalid(message)) if message.contains("one is all it needs"))
    );
}

#[tokio::test]
async fn an_agent_the_dialog_stopped_while_it_was_being_saved_is_started_again_when_needed() {
    let mut rig = rig();
    let engine = rig.engine.clone();
    let added = tokio::spawn(async move { engine.add_backend(new_backend("opencode", "")).await });
    let mut stopped = rig.launches.next().await;
    let call = stopped.expect("initialize").await;
    stopped
        .reply(
            &call,
            json!({ "protocolVersion": 1,
                "agentCapabilities": { "sessionCapabilities": { "delete": {} } } }),
        )
        .await;
    stopped.new_session("check").await;
    stopped.expect("session/delete").await;

    // The person looks at another agent before the save is through.
    let check = || {
        let engine = rig.engine.clone();
        tokio::spawn(async move { engine.acp_status("qwen", "", "").await })
    };
    let looked = check();
    let mut other = rig.launches.next().await;
    other.start_agent(true).await;
    other.new_session("look").await;
    looked.await.unwrap().unwrap();
    assert!(stopped.ended().await);
    let backend = added.await.unwrap().unwrap();

    let bot = rig.bot(&backend, AgentSettings::default());
    rig.engine.send(&bot.conversation, "Go.").await.unwrap();
    let mut peer = rig.launches.next().await;
    peer.start_agent(true).await;
    peer.new_session("s1").await;
    peer.expect("session/prompt").await;
    assert_eq!(
        *lock(&rig.started),
        ["usual opencode", "usual qwen", "usual opencode"]
    );

    // The other agent is still the dialog's.
    let looked = check();
    other.new_session("look again").await;
    looked.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_path_for_codex_the_person_typed_runs_only_once_allowed() {
    let rig = rig();
    let given = program(rig.work.path(), "codex");
    let refused = rig.engine.codex_status(&given).await;
    assert!(matches!(refused, Err(EngineError::Invalid(message)) if message == NOT_APPROVED));
    let typed = rig
        .engine
        .command_to_approve(BackendKind::Codex, "", &given)
        .unwrap()
        .unwrap();
    assert_eq!(typed.args, ["app-server"]);
    rig.engine
        .approve(ApprovedCommand::allowed_by_person(typed));
    // The launcher in this rig finds no Codex, so allowing it only lets the check go ahead.
    assert!(!rig.engine.codex_status(&given).await.unwrap().found);
}

#[tokio::test]
async fn a_bot_on_an_agent_is_told_by_mosspit_asks_and_reports_its_price() {
    let mut rig = rig();
    let (backend, mut peer) = rig.opencode().await;
    let settings = AgentSettings {
        folder: rig.work.path().to_str().unwrap().to_owned(),
        options: BTreeMap::from([(
            "model".to_owned(),
            "opencode/seaglass-alpha-free".to_owned(),
        )]),
    };
    let bot = rig.bot(&backend, settings.clone());
    assert_eq!(bot.agent, Some(settings));
    assert!(!bot.steers);
    let session = bot.conversation.clone();
    rig.engine.send(&session, "Tidy the notes.").await.unwrap();

    let new = peer.new_session("s1").await;
    assert_eq!(new["params"]["cwd"], json!(rig.work.path()));
    let set = peer.expect("session/set_config_option").await;
    assert_eq!(set["params"]["value"], "opencode/seaglass-alpha-free");
    peer.reply(&set, json!({ "configOptions": crate::adapters::acp::memory::options("opencode/seaglass-alpha-free") }))
        .await;
    let prompt = peer.expect("session/prompt").await;
    let sent = rig.engine.identity(&bot.id).unwrap().sent.unwrap();
    assert!(sent.starts_with(situation::FROM_MOSSPIT));
    assert_eq!(
        prompt["params"]["prompt"],
        json!([{ "type": "text", "text": sent }, { "type": "text", "text": "Tidy the notes." }])
    );
    rig.wait_for(&session, RunState::Thinking).await;

    peer.send(
        json!({ "jsonrpc": "2.0", "id": 0, "method": "session/request_permission",
        "params": { "sessionId": "s1",
            "toolCall": { "toolCallId": "t1", "kind": "execute", "title": "ls",
                "rawInput": { "command": "ls", "cwd": rig.work.path() } },
            "options": [{ "optionId": "once", "kind": "allow_once", "name": "Allow once" },
                        { "optionId": "reject", "kind": "reject_once", "name": "Reject" }] } }),
    )
    .await;
    rig.wait_for(&session, RunState::Waiting).await;
    let pending = rig.engine.pending();
    assert_eq!(pending.len(), 1);
    assert_eq!(
        pending[0].request.summary,
        "wants to run a command in its folder."
    );
    assert_eq!(pending[0].request.command.as_deref(), Some("ls"));
    // A message sent while it works waits for the reply to finish.
    rig.engine.send(&session, "And the drafts.").await.unwrap();
    assert!(peer.quiet().await);

    rig.engine
        .answer(&session, &pending[0].request.id, Answer::AllowOnce)
        .await
        .unwrap();
    let answer = peer.recv().await;
    assert_eq!(
        answer["result"],
        json!({ "outcome": { "outcome": "selected", "optionId": "once" } })
    );
    update(&mut peer, "s1", json!({ "sessionUpdate": "tool_call_update", "toolCallId": "t1",
        "status": "completed", "content": [{ "type": "content", "content": { "type": "text", "text": "notes.txt" } }],
        "rawOutput": { "metadata": { "exit": 0 } } }))
        .await;
    peer.say("s1", "Tidied.").await;
    update(
        &mut peer,
        "s1",
        json!({ "sessionUpdate": "usage_update", "used": 1, "size": 10,
        "cost": { "amount": 0.0125, "currency": "USD" } }),
    )
    .await;
    peer.end_turn(&prompt, "end_turn").await;

    // The held message goes next, without Mosspit's note, which hasn't changed.
    let next = peer.expect("session/prompt").await;
    assert_eq!(
        next["params"]["prompt"],
        json!([{ "type": "text", "text": "And the drafts." }])
    );
    update(
        &mut peer,
        "s1",
        json!({ "sessionUpdate": "usage_update", "used": 1, "size": 10,
        "cost": { "amount": 0.0125, "currency": "USD" } }),
    )
    .await;
    peer.say("s1", "Done.").await;
    peer.end_turn(&next, "end_turn").await;
    rig.wait_for(&session, RunState::Done).await;

    assert_eq!(
        rig.texts(&session),
        [
            "You: Tidy the notes.",
            "tools: shell ls exit 0",
            "Ok note: Allowed.",
            "Bot: Tidied.",
            "usage",
            "You: And the drafts.",
            "Bot: Done.",
            "usage"
        ]
    );
    // The newest turn comes first, and it added nothing to what the session had cost.
    let costs: Vec<Cost> = rig
        .engine
        .usage(&session)
        .unwrap()
        .iter()
        .map(|turn| turn.cost)
        .collect();
    let metered = |micros| Cost::Known {
        micros: crate::cost::Micros(micros),
        billing: crate::cost::Billing::Metered,
    };
    assert_eq!(costs, [metered(0), metered(12_500)]);
}

#[tokio::test]
async fn a_turn_whose_agent_reports_no_price_is_covered_by_its_plan() {
    let mut rig = rig();
    let (backend, mut peer) = rig.opencode().await;
    let bot = rig.bot(&backend, AgentSettings::default());
    let session = bot.conversation.clone();
    rig.engine.send(&session, "Hi").await.unwrap();
    peer.new_session("s1").await;
    let prompt = peer.expect("session/prompt").await;
    peer.say("s1", "Hello.").await;
    peer.end_turn(&prompt, "end_turn").await;
    rig.wait_for(&session, RunState::Done).await;
    assert_eq!(
        rig.engine.usage(&session).unwrap()[0].cost,
        Cost::Subscription
    );
}

#[tokio::test]
async fn a_bot_on_google_antigravity_cannot_be_given_a_schedule() {
    let mut rig = rig();
    let engine = rig.engine.clone();
    let added =
        tokio::spawn(async move { engine.add_backend(new_backend("antigravity", "")).await });
    let mut peer = rig.launches.next().await;
    peer.start_agent(true).await;
    peer.new_session("check").await;
    let backend = added.await.unwrap().unwrap();
    assert!(!backend.acp.as_ref().unwrap().schedules);
    let bot = rig.bot(&backend, AgentSettings::default());
    let refused = rig.engine.new_schedule(ScheduleDraft {
        bot: bot.id.clone(),
        name: "Morning".into(),
        message: "Check the build.".into(),
        repeat: Repeat::Daily {
            at: TimeOfDay { hour: 9, minute: 0 },
        },
        catch_up: CatchUp::Skip,
    });
    assert!(matches!(
        refused,
        Err(EngineError::Invalid(message)) if message == "Google Antigravity's terms allow it to run only for a person at the keyboard, so its bots can't be given a schedule."
    ));
}

#[tokio::test]
async fn an_effort_set_alone_is_the_agents_own_option_set_before_the_next_prompt() {
    let mut rig = rig();
    let (backend, mut peer) = rig.opencode().await;
    let settings = AgentSettings {
        folder: rig.work.path().to_str().unwrap().to_owned(),
        options: BTreeMap::new(),
    };
    let bot = rig.bot(&backend, settings);

    let engine = rig.engine.clone();
    let id = bot.id.clone();
    let refused = tokio::spawn(async move { engine.set_effort(&id, "ultra").await });
    peer.new_session("look-1").await;
    assert!(matches!(
        refused.await.unwrap(),
        Err(EngineError::Invalid(message)) if message.ends_with("offers. Choose another.")
    ));

    let engine = rig.engine.clone();
    let id = bot.id.clone();
    let set = tokio::spawn(async move { engine.set_effort(&id, "high").await });
    peer.new_session("look-2").await;
    let view = set.await.unwrap().unwrap();
    assert_eq!(
        view.agent.unwrap().options,
        BTreeMap::from([("effort".to_owned(), "high".to_owned())])
    );
    assert_eq!(view.effort, "", "an agent keeps it among its options");

    rig.engine
        .send(&bot.conversation, "Tidy the notes.")
        .await
        .unwrap();
    peer.new_session("s1").await;
    let set = peer.expect("session/set_config_option").await;
    assert_eq!(set["params"]["configId"], "effort");
    assert_eq!(set["params"]["value"], "high");
}
