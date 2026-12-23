//! The Claude Code adapter, driven through a process in memory. The two recorded exchanges
//! are replayed line by line.

use std::ops::RangeInclusive;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use futures_util::StreamExt;

use super::memory::{Launches, MemoryLauncher, Peer};
use super::*;
use crate::adapters::codex::{Access, CodexRun, UsageWindow};
use crate::adapters::local::transport::Pipes;
use crate::event::{BackendEvent, EndReason, RequestKind, Usage};
use crate::ids::ToolCallId;

pub(crate) const FIRST: &str = include_str!("samples.jsonl");
pub(crate) const SECOND: &str = include_str!("samples-2.jsonl");
/// The folder the recordings ran in, swapped for the test's own.
const RECORDED_FOLDER: &str = "/tmp/mosspit-test/work";
pub(crate) const SESSION: &str = "fef08aa1-30e9-4023-b634-30a5c9919a46";
pub(crate) const SESSION_2: &str = "80efb41b-8955-4b1d-9aaa-1829ff5a2da9";
const INSTRUCTIONS: &str = "This is a short protocol test. Keep every reply to one short sentence.";

pub(crate) fn line_of(file: &'static str, number: usize) -> &'static str {
    file.lines().nth(number - 1).expect("the line is recorded")
}

/// Plays a recording against Mosspit. Each line Mosspit wrote is awaited and checked, each
/// line Claude Code wrote is sent, with the ids Mosspit made and the folder swapped in.
pub(crate) struct Replay {
    pub(crate) peer: Peer,
    file: &'static str,
    swaps: Vec<(String, String)>,
}

impl Replay {
    pub(crate) fn new(peer: Peer, file: &'static str, folder: &Path) -> Self {
        Self {
            peer,
            file,
            swaps: vec![(RECORDED_FOLDER.to_owned(), folder.display().to_string())],
        }
    }

    fn swapped(&self, text: &str) -> String {
        self.swaps
            .iter()
            .fold(text.to_owned(), |text, (from, to)| text.replace(from, to))
    }

    pub(crate) async fn play(&mut self, lines: RangeInclusive<usize>) {
        for number in lines {
            let line = line_of(self.file, number);
            if line.starts_with('#') {
                continue;
            }
            let (direction, body) = line.split_at(2);
            if direction.starts_with('<') {
                let text = self.swapped(body);
                self.peer.send_raw(&text).await;
                continue;
            }
            let recorded: Value = serde_json::from_str(&self.swapped(body)).unwrap();
            let written = self.peer.recv().await;
            self.check(number, &recorded, &written);
        }
    }

    /// Checks a line Mosspit wrote against the recording and learns the ids it made.
    fn check(&mut self, number: usize, recorded: &Value, written: &Value) {
        assert_eq!(
            written["type"], recorded["type"],
            "line {number}: {written}"
        );
        match recorded["type"].as_str() {
            Some("user") => {
                assert_eq!(written["message"], recorded["message"], "line {number}");
                assert_eq!(written["parent_tool_use_id"], Value::Null);
                let uuid = written["uuid"].as_str().unwrap();
                assert!(process::is_uuid(uuid));
                self.swaps.push((
                    recorded["uuid"].as_str().unwrap().to_owned(),
                    uuid.to_owned(),
                ));
            }
            Some("control_request") => {
                assert_eq!(written["request"], recorded["request"], "line {number}");
                self.swaps.push((
                    recorded["request_id"].as_str().unwrap().to_owned(),
                    written["request_id"].as_str().unwrap().to_owned(),
                ));
            }
            _ => assert_eq!(written, recorded, "line {number}"),
        }
    }

    /// The uuid Mosspit gave the recorded message with this uuid.
    pub(crate) fn uuid(&self, recorded: &str) -> String {
        self.swapped(recorded)
    }

    /// Answers Mosspit's `initialize` with the recorded answer.
    pub(crate) async fn initialize(&mut self) {
        let written = self.peer.recv().await;
        assert_eq!(written["request"]["subtype"], "initialize", "{written}");
        let mut answer: Value = serde_json::from_str(&line_of(FIRST, 5)[2..]).unwrap();
        answer["response"]["request_id"] = written["request_id"].clone();
        self.peer.send(answer).await;
    }
}

struct Rig {
    backend: Arc<ClaudeBackend>,
    launches: Launches,
    launcher: Arc<MemoryLauncher>,
    changes: Arc<AtomicUsize>,
    folder: tempfile::TempDir,
    own: tempfile::TempDir,
}

fn rig() -> Rig {
    rig_with(Duration::from_secs(2))
}

fn rig_with(call_timeout: Duration) -> Rig {
    rig_kept_for(Duration::from_secs(60), call_timeout)
}

fn rig_kept_for(idle: Duration, call_timeout: Duration) -> Rig {
    let (launcher, launches) = MemoryLauncher::new();
    let changes = Arc::new(AtomicUsize::new(0));
    let counted = changes.clone();
    let own = tempfile::tempdir().unwrap();
    let backend = Arc::new(ClaudeBackend::new(ClaudeConfig {
        launcher: launcher.clone(),
        call_timeout,
        idle,
        stop_wait: Duration::from_millis(300),
        folder: own.path().join("claude"),
        on_change: Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        }),
    }));
    Rig {
        backend,
        launches,
        launcher,
        changes,
        folder: tempfile::tempdir().unwrap(),
        own,
    }
}

fn request(rig: &Rig, text: &str, access: Access, keep: bool) -> TurnRequest {
    let mut request = TurnRequest::new(text);
    request.codex = Some(CodexRun {
        folder: rig.folder.path().to_path_buf(),
        access,
        effort: None,
        keep,
    });
    request.model = Some("haiku".into());
    request.instructions = Some(INSTRUCTIONS.into());
    request
}

fn submit(rig: &Rig, request: TurnRequest) -> tokio::task::JoinHandle<Result<Turn, BackendError>> {
    let backend = rig.backend.clone();
    tokio::spawn(async move { backend.submit(request).await })
}

/// Answers the first look at the account, which Mosspit makes in its own folder.
async fn probe(rig: &mut Rig) {
    let peer = rig.launches.next().await;
    assert_eq!(peer.launch.folder, rig.own.path().join("claude"));
    assert!(!peer.launch.keep);
    let mut replay = Replay::new(peer, FIRST, rig.folder.path());
    replay.play(2..=5).await;
    assert!(
        replay.peer.closed().await,
        "the look ends by closing its input"
    );
}

async fn collect(turn: &mut Turn) -> Vec<BackendEvent> {
    let mut events = Vec::new();
    while let Some(item) = tokio::time::timeout(Duration::from_secs(5), turn.events.next())
        .await
        .expect("the turn went on")
    {
        events.push(item.unwrap().event);
    }
    events
}

async fn take(turn: &mut Turn, count: usize) -> Vec<BackendEvent> {
    let mut events = Vec::new();
    for _ in 0..count {
        let item = tokio::time::timeout(Duration::from_secs(5), turn.events.next())
            .await
            .expect("the turn went on")
            .expect("the turn has more");
        events.push(item.unwrap().event);
    }
    events
}

fn texts(deltas: &[&str]) -> Vec<BackendEvent> {
    deltas
        .iter()
        .map(|delta| BackendEvent::Text {
            delta: (*delta).to_owned(),
        })
        .collect()
}

fn usage(input: u64, output: u64, reasoning: u64, cached: u64) -> BackendEvent {
    BackendEvent::Usage(Usage {
        input_tokens: Some(input),
        output_tokens: Some(output),
        reasoning_tokens: Some(reasoning),
        cached_input_tokens: Some(cached),
    })
}

fn ended(reason: EndReason) -> BackendEvent {
    BackendEvent::TurnEnded { reason }
}

/// The recorded start-up arguments, less the flag Mosspit leaves out.
fn recorded_arguments(file: &'static str, number: usize) -> Vec<String> {
    let line = line_of(file, number);
    let listed: Vec<String> = serde_json::from_str(line.trim_start_matches("# start ")).unwrap();
    listed
        .into_iter()
        .skip(1)
        .filter(|argument| argument != "--strict-mcp-config")
        .collect()
}

/// Mosspit's arguments with the instructions written as two words, as the recording has them.
fn spread(arguments: &[String]) -> Vec<String> {
    arguments
        .iter()
        .flat_map(|argument| match argument.split_once('=') {
            Some((flag, text)) if flag == "--append-system-prompt" => {
                vec![flag.to_owned(), text.to_owned()]
            }
            _ => vec![argument.clone()],
        })
        .collect()
}

#[tokio::test]
async fn initialize_reads_into_a_status_without_the_email() {
    let mut rig = rig();
    let backend = rig.backend.clone();
    let status = tokio::spawn(async move { backend.status().await });
    probe(&mut rig).await;
    let status = status.await.unwrap().unwrap();
    assert!(status.found);
    assert!(status.signed_in);
    assert_eq!(status.version.as_deref(), Some("2.1.332"));
    assert_eq!(status.plan.as_deref(), Some("Claude Pro"));
    let haiku = status
        .models
        .iter()
        .find(|model| model.id == "haiku")
        .unwrap();
    assert_eq!(haiku.name, "Haiku 5.5");
    let default = &status.models[0];
    assert_eq!(default.id, "default");
    assert_eq!(default.efforts, ["low", "medium", "high", "xhigh", "max"]);
    assert!(status.usage.is_empty());
    assert!(rig.changes.load(Ordering::SeqCst) > 0);

    let view = serde_json::to_string(&status).unwrap()
        + &serde_json::to_string(&rig.backend.known()).unwrap();
    for secret in [
        "person@example.com",
        "Example",
        "/home/me",
        "firstParty",
        "44b9ba5f",
        "SessionStart",
        "4242",
    ] {
        assert!(!view.contains(secret), "the view holds {secret}");
    }
}

#[tokio::test]
async fn claude_code_not_found_is_said_and_nothing_starts() {
    let mut rig = rig();
    rig.launcher.set_found(false);
    let status = rig.backend.status().await.unwrap();
    assert!(!status.found);
    let probed = rig.backend.probe().await;
    assert_eq!(
        probed,
        Err(BackendError::InvalidRequest(NOT_FOUND.to_owned()))
    );
    let refused = rig
        .backend
        .submit(request(&rig, "Hi", Access::Read, true))
        .await;
    assert!(refused.is_err());
    assert!(!rig.launches.any());
}

/// Every turn of the first recording, in order, on one process and then a resumed one.
#[tokio::test]
async fn the_first_recording_replays_turn_by_turn() {
    let mut rig = rig();
    let folder = rig.folder.path().to_path_buf();

    // A plain turn.
    let pending = submit(
        &rig,
        request(&rig, "Say hello in five words.", Access::Read, true),
    );
    probe(&mut rig).await;
    let peer = rig.launches.next().await;
    assert_eq!(peer.launch.folder, folder);
    assert_eq!(
        spread(&arguments(&peer.launch)),
        recorded_arguments(FIRST, 1)
    );
    let mut replay = Replay::new(peer, FIRST, &folder);
    replay.play(2..=6).await;
    let mut turn = pending.await.unwrap().unwrap();
    assert_eq!(turn.session, Some(SessionId::new(SESSION)));
    assert_eq!(
        turn.id.as_str(),
        replay.uuid("d80c592b-46d1-4017-867c-0475a1bb762f")
    );
    replay.play(7..=23).await;
    let mut expected = texts(&["Hello there", ", fri", "endly ass", "istant!"]);
    expected.push(usage(30_364, 14, 0, 0));
    expected.push(ended(EndReason::Completed));
    assert_eq!(collect(&mut turn).await, expected);
    assert_eq!(rig.backend.cost(&turn.id), Some(Cost::Subscription));
    drop(turn);

    // The usage windows the plain turn reported.
    assert_eq!(
        rig.backend.known().usage,
        vec![UsageWindow {
            label: "weekly limit".into(),
            used_percent: 12,
            resets_at_ms: Some(1_796_292_000_000),
        }]
    );

    // A command that asks first and is allowed once.
    let mut next = request(
        &rig,
        "Run the command `mkdir moss` in the current folder, then tell me in one sentence that it is done.",
        Access::Read,
        true,
    );
    next.session = Some(SessionId::new(SESSION));
    let pending = submit(&rig, next);
    replay.play(24..=24).await;
    let mut turn = pending.await.unwrap().unwrap();
    replay.play(25..=42).await;
    let tool = ToolCallId::new("toolu_01W3QBteqgETCebF2vhnHtpc");
    let request_id = RequestId::new("claude-6065a034-a1d3-4954-8aad-fbc1726ab100");
    assert_eq!(
        take(&mut turn, 2).await,
        vec![
            BackendEvent::ToolStarted {
                id: tool.clone(),
                name: "shell".into(),
                input: "mkdir moss".into(),
            },
            BackendEvent::RequestOpened {
                id: request_id.clone(),
                kind: RequestKind::Approval,
                summary: "wants to run a command in its folder. Create the moss directory in the current folder.".into(),
                command: Some("mkdir moss".into()),
                choices: vec!["once".into(), "session".into(), "deny".into()],
                flagged: false,
            },
        ]
    );
    rig.backend
        .answer(&turn.id, &request_id, Answer::AllowOnce)
        .await
        .unwrap();
    replay.play(43..=59).await;
    let mut expected = vec![
        BackendEvent::RequestClosed {
            id: request_id.clone(),
            outcome: RequestOutcome::Allowed,
        },
        BackendEvent::ToolProgress {
            id: tool.clone(),
            output: "(Bash completed with no output)".into(),
        },
        BackendEvent::ToolFinished {
            id: tool,
            ok: true,
            summary: String::new(),
        },
    ];
    expected.extend(texts(&[
        "Done: the `moss` fol",
        "der has",
        " been created in the current direct",
        "ory.",
    ]));
    expected.push(usage(60_995, 105, 0, 49_430));
    expected.push(ended(EndReason::Completed));
    assert_eq!(collect(&mut turn).await, expected);
    drop(turn);

    // A file that asks first and is refused.
    let mut next = request(
        &rig,
        "Create a file named note.txt containing only the word moss. If you are not allowed, say so in one sentence and stop.",
        Access::Read,
        true,
    );
    next.session = Some(SessionId::new(SESSION));
    let pending = submit(&rig, next);
    replay.play(60..=60).await;
    let mut turn = pending.await.unwrap().unwrap();
    replay.play(61..=98).await;
    let tool = ToolCallId::new("toolu_01KDyTaqzDxFGffhytckNcUx");
    let request_id = RequestId::new("claude-dd371281-85a0-42aa-b9c3-65f1453654ed");
    let path = folder.join("note.txt").display().to_string();
    assert_eq!(
        take(&mut turn, 2).await,
        vec![
            BackendEvent::ToolStarted {
                id: tool.clone(),
                name: "edit".into(),
                input: "note.txt".into(),
            },
            BackendEvent::RequestOpened {
                id: request_id.clone(),
                kind: RequestKind::Approval,
                summary: "wants to change note.txt in its folder.".into(),
                command: Some(path),
                choices: vec!["once".into(), "deny".into()],
                flagged: false,
            },
        ]
    );
    rig.backend
        .answer(&turn.id, &request_id, Answer::Deny)
        .await
        .unwrap();
    replay.play(99..=118).await;
    let mut expected = vec![
        BackendEvent::RequestClosed {
            id: request_id,
            outcome: RequestOutcome::Denied,
        },
        BackendEvent::ToolFinished {
            id: tool,
            ok: false,
            summary: "Not made".into(),
        },
    ];
    expected.extend(texts(&[
        "I",
        "'m not allowed to create",
        " note",
        ".txt,",
        " because",
        " the write was",
        " refused.",
    ]));
    expected.push(usage(61_552, 248, 83, 61_198));
    expected.push(ended(EndReason::Completed));
    assert_eq!(collect(&mut turn).await, expected);
    drop(turn);

    // The bot may now change files: the running process is told, not restarted.
    let mut next = request(
        &rig,
        "Count from 1 to 150, one number per line, nothing else.",
        Access::Change,
        true,
    );
    next.session = Some(SessionId::new(SESSION));
    let pending = submit(&rig, next);
    replay.play(119..=121).await;
    replay.play(128..=128).await;
    let mut turn = pending.await.unwrap().unwrap();
    replay.play(129..=130).await;
    let init = line_of(FIRST, 131).replace(
        "\"permissionMode\":\"default\"",
        "\"permissionMode\":\"acceptEdits\"",
    );
    replay.peer.send_raw(&init[2..]).await;
    replay.play(132..=187).await;
    let events = collect(&mut turn).await;
    assert_eq!(events.last(), Some(&ended(EndReason::Completed)));
    let written: String = events
        .iter()
        .filter_map(|event| match event {
            BackendEvent::Text { delta } => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        written,
        (1..=150)
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert!(replay.peer.quiet().await, "the mode was already right");
    drop(turn);

    // Back to reading only, and a turn the person stops.
    let mut next = request(
        &rig,
        "Count from 1 to 400, one number per line, nothing else.",
        Access::Read,
        true,
    );
    next.session = Some(SessionId::new(SESSION));
    let pending = submit(&rig, next);
    replay.play(122..=125).await;
    replay.play(188..=188).await;
    let mut turn = pending.await.unwrap().unwrap();
    replay.play(189..=234).await;
    let backend = rig.backend.clone();
    let id = turn.id.clone();
    let stopping = tokio::spawn(async move { backend.stop(&id).await });
    replay.play(235..=243).await;
    assert_eq!(stopping.await.unwrap(), Ok(StopOutcome::Requested));
    let events = collect(&mut turn).await;
    assert_eq!(
        events[events.len() - 2..],
        [usage(31_392, 310, 0, 30_977), ended(EndReason::Stopped)]
    );
    drop(turn);

    // Mosspit quits, and the conversation carries on in a new process.
    rig.backend.shutdown().await;
    assert!(replay.peer.closed().await);
    let mut next = request(
        &rig,
        "Which command did I ask you to run earlier? Reply with the command only.",
        Access::Read,
        true,
    );
    next.session = Some(SessionId::new(SESSION));
    let pending = submit(&rig, next);
    let peer = rig.launches.next().await;
    assert_eq!(
        spread(&arguments(&peer.launch)),
        [
            recorded_arguments(FIRST, 244),
            vec!["--system-prompt-snapshot".into(), "off".into()]
        ]
        .concat()
    );
    let mut resumed = Replay::new(peer, FIRST, &folder);
    resumed.initialize().await;
    resumed.play(245..=245).await;
    let mut turn = pending.await.unwrap().unwrap();
    assert_eq!(turn.session, Some(SessionId::new(SESSION)));
    resumed.play(246..=263).await;
    let mut expected = texts(&["m", "kdir moss"]);
    expected.push(usage(31_749, 8, 0, 31_390));
    expected.push(ended(EndReason::Completed));
    assert_eq!(collect(&mut turn).await, expected);
}

/// The second recording: a message sent while a command runs joins the turn, and one sent
/// while a reply is written ends up as the next turn. Each reaches the bot exactly once.
#[tokio::test]
async fn a_second_message_reaches_the_bot_exactly_once_either_way() {
    let mut rig = rig();
    let folder = rig.folder.path().to_path_buf();
    let pending = submit(
        &rig,
        request(
            &rig,
            "Run the command `sleep 8` and when it finishes reply with only the word done.",
            Access::Read,
            false,
        ),
    );
    probe(&mut rig).await;
    let peer = rig.launches.next().await;
    assert_eq!(
        spread(&arguments(&peer.launch)),
        recorded_arguments(SECOND, 1)
    );
    let mut replay = Replay::new(peer, SECOND, &folder);
    replay.play(2..=6).await;
    let mut turn = pending.await.unwrap().unwrap();
    assert_eq!(turn.session, Some(SessionId::new(SESSION_2)));
    replay.play(7..=26).await;
    rig.backend
        .steer(&turn.id, "Also add the word walnut to your reply.")
        .await
        .unwrap();
    replay.play(27..=44).await;
    let events = collect(&mut turn).await;
    let tool = ToolCallId::new("toolu_015qnCecMggmyuEqP3ekiLdz");
    let mut expected = vec![
        BackendEvent::ToolStarted {
            id: tool.clone(),
            name: "shell".into(),
            input: "sleep 8".into(),
        },
        BackendEvent::ToolProgress {
            id: tool.clone(),
            output: "(Bash completed with no output)".into(),
        },
        BackendEvent::ToolFinished {
            id: tool,
            ok: true,
            summary: String::new(),
        },
        BackendEvent::Read,
    ];
    let reply: Vec<BackendEvent> = events
        .iter()
        .filter(|event| matches!(event, BackendEvent::Text { .. }))
        .cloned()
        .collect();
    expected.extend(reply);
    expected.push(BackendEvent::Settled {
        output: Some("done, walnut".into()),
        unread: None,
    });
    expected.push(usage(60_898, 88, 0, 43_708));
    expected.push(ended(EndReason::Completed));
    assert_eq!(events, expected);
    drop(turn);

    // Sent while the reply is written, it doesn't join.
    let mut next = request(
        &rig,
        "Write about moss in exactly 400 words.",
        Access::Read,
        false,
    );
    next.session = Some(SessionId::new(SESSION_2));
    let pending = submit(&rig, next);
    replay.play(45..=45).await;
    let mut turn = pending.await.unwrap().unwrap();
    replay.play(46..=55).await;
    let late = "Stop writing and reply with only the word walnut.";
    rig.backend.steer(&turn.id, late).await.unwrap();
    replay.play(56..=180).await;
    let events = collect(&mut turn).await;
    assert!(!events.contains(&BackendEvent::Read));
    let settled = events
        .iter()
        .find_map(|event| match event {
            BackendEvent::Settled { output, unread } => Some((output.clone(), unread.clone())),
            _ => None,
        })
        .expect("the turn says what became of the message");
    assert!(settled.0.unwrap().starts_with("Moss is one of the oldest"));
    assert_eq!(settled.1.as_deref(), Some(late));
    assert_eq!(events.last(), Some(&ended(EndReason::Completed)));

    // Claude Code starts the message by itself, part of it before the engine sends it again.
    replay.play(181..=185).await;
    drop(turn);
    let mut again = request(&rig, late, Access::Read, false);
    again.session = Some(SessionId::new(SESSION_2));
    let mut turn = rig.backend.submit(again).await.unwrap();
    assert!(replay.peer.quiet().await, "the message isn't written again");
    assert_eq!(
        turn.id.as_str(),
        replay.uuid("84c3a7b6-9912-4230-a896-6a05a987f8c1")
    );
    replay.play(186..=194).await;
    let events = collect(&mut turn).await;
    let written: String = events
        .iter()
        .filter_map(|event| match event {
            BackendEvent::Text { delta } => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(written, "walnut");
    assert_eq!(
        events[events.len() - 2..],
        [usage(34_497, 5, 0, 30_602), ended(EndReason::Completed)]
    );
}

#[tokio::test]
async fn a_slow_start_holds_up_no_other_conversation_and_ends_when_mosspit_quits() {
    let mut rig = rig_with(Duration::from_secs(60));
    let (mut replay, mut turn) = turn_on(&mut rig, Access::Read).await;
    replay.play(12..=23).await;
    collect(&mut turn).await;
    drop(turn);
    let slow = submit(&rig, request(&rig, "Hi", Access::Read, true));
    let mut starting = rig.launches.next().await;
    assert_eq!(starting.recv().await["request"]["subtype"], "initialize");

    let soon = Duration::from_secs(5);
    let status = tokio::time::timeout(soon, rig.backend.status()).await;
    assert!(status.expect("the account is known").unwrap().signed_in);
    let mut next = request(&rig, "Hi again.", Access::Read, true);
    next.session = Some(SessionId::new(SESSION));
    let turn = tokio::time::timeout(soon, rig.backend.submit(next)).await;
    drop(turn.expect("the other conversation goes on").unwrap());
    assert_eq!(replay.peer.recv().await["type"], "user");
    let let_go = tokio::time::timeout(soon, rig.backend.let_go(SESSION)).await;
    assert!(let_go.is_ok());
    assert!(replay.peer.closed().await);

    let quit = tokio::time::timeout(soon, rig.backend.shutdown()).await;
    assert!(quit.is_ok(), "quitting waits for no start");
    assert!(starting.closed().await, "the starting process is ended");
    starting.die();
    assert!(slow.await.unwrap().is_err());
}

#[tokio::test]
async fn letting_go_leaves_a_process_a_turn_is_starting_in() {
    let mut rig = rig();
    let (mut replay, mut turn) = turn_on(&mut rig, Access::Read).await;
    replay.play(12..=23).await;
    collect(&mut turn).await;
    drop(turn);
    let mut next = request(&rig, "Hi again.", Access::Change, true);
    next.session = Some(SessionId::new(SESSION));
    let pending = submit(&rig, next);
    let asked = replay.peer.recv().await;
    assert_eq!(asked["request"]["subtype"], "set_permission_mode");
    rig.backend.let_go(SESSION).await;
    replay
        .peer
        .send(
            json!({ "type": "control_response", "response": { "subtype": "success",
            "request_id": asked["request_id"], "response": {} } }),
        )
        .await;
    assert_eq!(replay.peer.recv().await["type"], "user");
    pending.await.unwrap().unwrap();
}

#[tokio::test]
async fn letting_go_ends_a_process_that_runs_a_message_left_queued() {
    let dir = tempfile::tempdir().unwrap();
    let rig = rig();
    let program = unreading_program(dir.path());
    let backend = ClaudeBackend::new(ClaudeConfig {
        launcher: Arc::new(ProcessLauncher::new(&program)),
        call_timeout: Duration::from_secs(60),
        idle: Duration::from_secs(60),
        stop_wait: Duration::from_millis(300),
        folder: dir.path().join("status"),
        on_change: Arc::new(|| {}),
    });
    let mut first = request(&rig, "Hi", Access::Read, true);
    first.model = None;
    drop(backend.submit(first).await.unwrap());
    let process = lock(&backend.processes).kept[SESSION].clone();
    lock(&process.live).carried = vec![Sent {
        uuid: new_uuid(),
        text: "And wave.".into(),
    }];
    let started = std::time::Instant::now();
    backend.let_go(SESSION).await;
    assert!(started.elapsed() < Duration::from_secs(1), "it ran on");
}

#[tokio::test]
async fn two_turns_at_once_for_one_conversation_start_one_process() {
    let mut rig = rig();
    let (mut replay, mut turn) = turn_on(&mut rig, Access::Read).await;
    replay.play(12..=23).await;
    collect(&mut turn).await;
    drop(turn);
    rig.backend.shutdown().await;
    let resume = |text: &str| {
        let mut next = request(&rig, text, Access::Read, true);
        next.session = Some(SessionId::new(SESSION));
        submit(&rig, next)
    };
    let (one, two) = (resume("One."), resume("Two."));
    let peer = rig.launches.next().await;
    let mut resumed = Replay::new(peer, FIRST, rig.folder.path());
    resumed.initialize().await;
    resumed.peer.recv().await;
    let turns = [one.await.unwrap(), two.await.unwrap()];
    let busy = BackendError::InvalidRequest(BUSY.to_owned());
    let refused = |turn: &&Result<Turn, BackendError>| turn.as_ref().err() == Some(&busy);
    assert_eq!(turns.iter().filter(refused).count(), 1);
    assert_eq!(turns.iter().filter(|turn| turn.is_ok()).count(), 1);
    assert!(!rig.launches.any());
}

/// A launcher that takes until `go` to start a process.
struct Slow {
    launcher: Arc<MemoryLauncher>,
    launching: tokio::sync::Notify,
    go: tokio::sync::Notify,
}

#[async_trait]
impl Launcher for Slow {
    fn found(&self) -> bool {
        true
    }

    async fn launch(&self, launch: &Launch) -> Result<Pipes, BackendError> {
        self.launching.notify_one();
        self.go.notified().await;
        self.launcher.launch(launch).await
    }
}

#[tokio::test]
async fn a_process_launched_as_mosspit_quits_is_ended() {
    let (launcher, mut launches) = MemoryLauncher::new();
    let slow = Arc::new(Slow {
        launcher,
        launching: tokio::sync::Notify::new(),
        go: tokio::sync::Notify::new(),
    });
    let own = tempfile::tempdir().unwrap();
    let backend = Arc::new(ClaudeBackend::new(ClaudeConfig {
        launcher: slow.clone(),
        call_timeout: Duration::from_secs(2),
        idle: Duration::from_secs(60),
        stop_wait: Duration::from_millis(300),
        folder: own.path().to_path_buf(),
        on_change: Arc::new(|| {}),
    }));
    let asking = backend.clone();
    let status = tokio::spawn(async move { asking.status().await });
    slow.launching.notified().await;
    backend.shutdown().await;
    slow.go.notify_one();
    assert!(launches.next().await.closed().await);
    assert!(status.await.unwrap().is_err());
}

/// Plays the second recording up to Claude Code starting, by itself, the message it was sent
/// while it wrote the reply. Returns the replay and the message.
async fn carried(rig: &mut Rig) -> (Replay, &'static str) {
    let pending = submit(
        rig,
        request(
            rig,
            "Run the command `sleep 8` and when it finishes reply with only the word done.",
            Access::Read,
            false,
        ),
    );
    probe(rig).await;
    let peer = rig.launches.next().await;
    let mut replay = Replay::new(peer, SECOND, rig.folder.path());
    replay.play(2..=6).await;
    let mut turn = pending.await.unwrap().unwrap();
    replay.play(7..=26).await;
    rig.backend
        .steer(&turn.id, "Also add the word walnut to your reply.")
        .await
        .unwrap();
    replay.play(27..=44).await;
    collect(&mut turn).await;
    drop(turn);
    let mut next = request(
        rig,
        "Write about moss in exactly 400 words.",
        Access::Read,
        false,
    );
    next.session = Some(SessionId::new(SESSION_2));
    let pending = submit(rig, next);
    replay.play(45..=45).await;
    let mut turn = pending.await.unwrap().unwrap();
    replay.play(46..=55).await;
    let late = "Stop writing and reply with only the word walnut.";
    rig.backend.steer(&turn.id, late).await.unwrap();
    replay.play(56..=180).await;
    collect(&mut turn).await;
    replay.play(181..=185).await;
    (replay, late)
}

#[tokio::test]
async fn a_turn_that_goes_on_past_the_carried_message_writes_only_the_rest() {
    let mut rig = rig();
    let (mut replay, late) = carried(&mut rig).await;
    let mut again = request(
        &rig,
        &format!("{late}\n\nThen say thanks."),
        Access::Read,
        false,
    );
    again.session = Some(SessionId::new(SESSION_2));
    let turn = rig.backend.submit(again).await.unwrap();
    let written = replay.peer.recv().await;
    assert_eq!(
        written["message"]["content"],
        json!([{ "type": "text", "text": "Then say thanks." }])
    );
    assert!(replay.peer.quiet().await, "only the rest is written");
    assert_eq!(
        turn.id.as_str(),
        replay.uuid("84c3a7b6-9912-4230-a896-6a05a987f8c1")
    );
}

#[tokio::test]
async fn a_turn_that_is_not_the_carried_message_is_written_whole() {
    let mut rig = rig();
    let (mut replay, _) = carried(&mut rig).await;
    let mut other = request(&rig, "Something else.", Access::Read, false);
    other.session = Some(SessionId::new(SESSION_2));
    rig.backend.submit(other).await.unwrap();
    let written = replay.peer.recv().await;
    assert_eq!(
        written["message"]["content"],
        json!([{ "type": "text", "text": "Something else." }])
    );
}

#[tokio::test]
async fn what_a_carried_run_asked_is_refused_when_another_turn_starts() {
    let mut rig = rig();
    let (mut replay, _) = carried(&mut rig).await;
    let ask = json!({ "command": "ls" });
    for id in ["r1", "r2"] {
        replay
            .peer
            .send(can_use_tool(id, "Bash", ask.clone(), json!([])))
            .await;
    }
    replay
        .peer
        .send(json!({ "type": "control_cancel_request", "request_id": "r2" }))
        .await;
    // Refused by itself, which shows that everything before it was taken in.
    replay
        .peer
        .send(json!({ "type": "control_request", "request_id": "h1",
            "request": { "subtype": "hook_callback", "callback_id": "x" } }))
        .await;
    assert_eq!(replay.peer.recv().await["response"]["request_id"], "h1");
    let mut other = request(&rig, "Something else.", Access::Read, false);
    other.session = Some(SessionId::new(SESSION_2));
    rig.backend.submit(other).await.unwrap();
    assert_eq!(
        replay.peer.recv().await,
        json!({ "type": "control_response", "response": { "subtype": "success",
            "request_id": "r1", "response": { "behavior": "deny", "message": process::NOBODY } } })
    );
    let written = replay.peer.recv().await;
    assert_eq!(written["message"]["content"][0]["text"], "Something else.");
}

/// Answers Mosspit's interrupt as recorded, then ends the run of the message with `uuid`.
pub(crate) async fn interrupted(peer: &mut Peer, uuid: &str) {
    let written = peer.recv().await;
    assert_eq!(written["request"], json!({ "subtype": "interrupt" }));
    let mut answer: Value = serde_json::from_str(&line_of(FIRST, 236)[2..]).unwrap();
    answer["response"]["request_id"] = written["request_id"].clone();
    peer.send(answer).await;
    let mut result: Value = serde_json::from_str(&line_of(FIRST, 242)[2..]).unwrap();
    result["user_message_uuid"] = json!(uuid);
    result["user_message_uuids"] = json!([uuid]);
    peer.send(result).await;
}

fn settled(unread: &str) -> BackendEvent {
    BackendEvent::Settled {
        output: None,
        unread: Some(unread.to_owned()),
    }
}

#[tokio::test]
async fn a_message_still_queued_when_the_person_stops_never_runs() {
    let mut rig = rig();
    let (mut replay, mut turn) = turn_on(&mut rig, Access::Read).await;
    rig.backend.steer(&turn.id, "And wave.").await.unwrap();
    replay.peer.recv().await;
    let backend = rig.backend.clone();
    let id = turn.id.clone();
    let stopping = tokio::spawn(async move { backend.stop(&id).await });
    interrupted(&mut replay.peer, turn.id.as_str()).await;
    assert_eq!(stopping.await.unwrap(), Ok(StopOutcome::Requested));
    let events = collect(&mut turn).await;
    assert_eq!(events.first(), Some(&settled("And wave.")));
    assert_eq!(events.last(), Some(&ended(EndReason::Stopped)));
    drop(turn);
    assert!(replay.peer.closed().await, "the process is ended");

    // The session is carried on in a new process, with the message written again.
    let mut again = request(&rig, "And wave.", Access::Read, true);
    again.session = Some(SessionId::new(SESSION));
    let pending = submit(&rig, again);
    let peer = rig.launches.next().await;
    assert_eq!(peer.launch.resume.as_deref(), Some(SESSION));
    let mut resumed = Replay::new(peer, FIRST, rig.folder.path());
    resumed.initialize().await;
    let message = resumed.peer.recv().await;
    assert_eq!(message["message"]["content"][0]["text"], "And wave.");
    pending.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_message_still_queued_never_runs_when_the_turn_finishes_despite_the_stop() {
    let mut rig = rig();
    let (mut replay, mut turn) = turn_on(&mut rig, Access::Read).await;
    rig.backend.steer(&turn.id, "And wave.").await.unwrap();
    replay.peer.recv().await;
    let backend = rig.backend.clone();
    let id = turn.id.clone();
    tokio::spawn(async move { backend.stop(&id).await });
    let interrupt = replay.peer.recv().await;
    assert_eq!(interrupt["request"], json!({ "subtype": "interrupt" }));
    replay.play(12..=23).await;
    let events = collect(&mut turn).await;
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Settled { unread: Some(unread), .. } if unread == "And wave."
    )));
    assert!(replay.peer.closed().await, "the process is ended");
}

#[tokio::test]
async fn a_message_still_queued_when_a_turn_fails_never_runs() {
    let mut rig = rig();
    let (mut replay, mut turn) = turn_on(&mut rig, Access::Read).await;
    rig.backend.steer(&turn.id, "And wave.").await.unwrap();
    replay.peer.recv().await;
    replay
        .peer
        .send(
            json!({ "type": "result", "subtype": "success", "is_error": true,
            "api_error_status": 529, "result": "Overloaded",
            "user_message_uuids": [turn.id], "session_id": SESSION }),
        )
        .await;
    let events = collect(&mut turn).await;
    assert_eq!(events.first(), Some(&settled("And wave.")));
    assert!(matches!(events.last(), Some(BackendEvent::Error { .. })));
    assert!(replay.peer.closed().await, "the process is ended");
}

/// The engine takes a turn that ends without a reply as failed.
#[tokio::test]
async fn a_message_still_queued_when_a_turn_ends_without_a_reply_never_runs() {
    let mut rig = rig();
    let (mut replay, mut turn) = turn_on(&mut rig, Access::Read).await;
    rig.backend.steer(&turn.id, "And wave.").await.unwrap();
    replay.peer.recv().await;
    replay.play(23..=23).await;
    let events = collect(&mut turn).await;
    assert_eq!(events.first(), Some(&settled("And wave.")));
    assert_eq!(events.last(), Some(&ended(EndReason::Completed)));
    assert!(replay.peer.closed().await, "the process is ended");
}

/// The first of the turn's messages is cut short by the stop, or finishes just ahead of it.
#[tokio::test]
async fn stopping_a_turn_of_several_messages_ends_those_still_to_run() {
    for finishes in [false, true] {
        let mut rig = rig();
        let (mut replay, late) = carried(&mut rig).await;
        let both = format!("{late}\n\nThen say thanks.");
        let mut both = request(&rig, &both, Access::Read, false);
        both.session = Some(SessionId::new(SESSION_2));
        let mut turn = rig.backend.submit(both).await.unwrap();
        replay.peer.recv().await;
        let backend = rig.backend.clone();
        let id = turn.id.clone();
        tokio::spawn(async move { backend.stop(&id).await });
        if finishes {
            let interrupt = replay.peer.recv().await;
            assert_eq!(interrupt["request"], json!({ "subtype": "interrupt" }));
            replay.play(186..=194).await;
        } else {
            interrupted(&mut replay.peer, turn.id.as_str()).await;
        }
        let events = collect(&mut turn).await;
        assert_eq!(events.last(), Some(&ended(EndReason::Stopped)));
        assert!(replay.peer.closed().await, "the process is ended");
    }
}

/// The turn ends as the person stops it, so the stop comes for a turn that is over.
#[tokio::test]
async fn a_stop_that_comes_just_after_the_end_ends_what_the_turn_left_queued() {
    let mut rig = rig();
    let (mut replay, mut turn) = turn_on(&mut rig, Access::Read).await;
    rig.backend.steer(&turn.id, "And wave.").await.unwrap();
    replay.peer.recv().await;
    replay.play(12..=23).await;
    collect(&mut turn).await;
    let stopped = rig.backend.stop(&turn.id).await;
    assert_eq!(stopped, Err(BackendError::UnknownTurn));
    assert!(replay.peer.closed().await, "the process is ended");
}

#[tokio::test]
async fn a_message_claude_code_died_before_reading_is_said_to_be_unread() {
    let mut rig = rig();
    let (mut replay, mut turn) = turn_on(&mut rig, Access::Read).await;
    rig.backend.steer(&turn.id, "And wave.").await.unwrap();
    replay.peer.recv().await;
    replay.peer.die();
    let events = collect(&mut turn).await;
    assert_eq!(events.first(), Some(&settled("And wave.")));
}

#[test]
fn allowing_for_the_session_keeps_only_named_rules_and_only_for_the_process() {
    let suggestions = json!([
        { "type": "addRules", "rules": [{ "toolName": "Bash", "ruleContent": "ls *" }],
          "behavior": "allow", "destination": "localSettings" },
        { "type": "addRules", "rules": [{ "toolName": "Bash" }],
          "behavior": "allow", "destination": "session" },
        { "type": "addRules", "rules": [{ "toolName": "Bash", "ruleContent": "rm *" }],
          "behavior": "deny", "destination": "session" },
        { "type": "addRules", "rules": [], "behavior": "allow", "destination": "session" },
        { "type": "addDirectories", "directories": ["/work/sub"], "destination": "session" },
        { "type": "setMode", "mode": "acceptEdits", "destination": "session" },
        { "type": "setMode", "mode": "bypassPermissions", "destination": "session" },
        { "type": "addRules", "behavior": "allow", "destination": "userSettings" },
    ]);
    assert_eq!(
        turn::session_suggestions(Some(&suggestions)),
        vec![json!({ "type": "addRules",
            "rules": [{ "toolName": "Bash", "ruleContent": "ls *" }],
            "behavior": "allow", "destination": "session" })]
    );
    assert!(turn::session_suggestions(None).is_empty());
}

/// Starts a turn on a fresh process and plays up to Claude Code taking the message.
async fn turn_on(rig: &mut Rig, access: Access) -> (Replay, Turn) {
    let pending = submit(rig, request(rig, "Say hello in five words.", access, true));
    probe(rig).await;
    let peer = rig.launches.next().await;
    let mut replay = Replay::new(peer, FIRST, rig.folder.path());
    replay.play(2..=6).await;
    let turn = pending.await.unwrap().unwrap();
    replay.play(7..=11).await;
    (replay, turn)
}

pub(crate) fn can_use_tool(id: &str, tool: &str, input: Value, suggestions: Value) -> Value {
    json!({ "type": "control_request", "request_id": id, "request": {
        "subtype": "can_use_tool", "tool_name": tool, "display_name": tool, "input": input,
        "permission_suggestions": suggestions, "tool_use_id": "toolu_x" } })
}

#[tokio::test]
async fn allowing_for_the_session_sends_back_only_the_session_suggestions() {
    let mut rig = rig();
    let (mut replay, mut turn) = turn_on(&mut rig, Access::Read).await;
    let folder = rig.folder.path().display().to_string();
    let suggestions = json!([
        { "type": "addRules", "rules": [{ "toolName": "Bash", "ruleContent": "mkdir moss *" }],
          "behavior": "allow", "destination": "localSettings" },
        { "type": "addDirectories", "directories": [folder], "destination": "session" },
        { "type": "setMode", "mode": "acceptEdits", "destination": "session" },
    ]);
    let input = json!({ "command": "mkdir moss" });
    replay
        .peer
        .send(can_use_tool(
            "r1",
            "Bash",
            input.clone(),
            suggestions.clone(),
        ))
        .await;
    let opened = take(&mut turn, 1).await;
    let BackendEvent::RequestOpened { id, choices, .. } = &opened[0] else {
        panic!("{opened:?}");
    };
    assert_eq!(choices, &["once", "session", "deny"]);
    let refused = rig.backend.answer(&turn.id, id, Answer::AllowAlways).await;
    assert!(refused.is_err());
    rig.backend
        .answer(
            &turn.id,
            id,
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
    assert_eq!(
        take(&mut turn, 1).await,
        vec![BackendEvent::RequestClosed {
            id: id.clone(),
            outcome: RequestOutcome::Allowed,
        }]
    );
}

#[tokio::test]
async fn questions_are_asked_one_by_one_and_answered_together() {
    let mut rig = rig();
    let (mut replay, mut turn) = turn_on(&mut rig, Access::Read).await;
    let input = json!({ "questions": [
        { "question": "Which language?", "header": "Language", "multiSelect": false,
          "options": [{ "label": "Rust", "description": "" }, { "label": "Go", "description": "" }] },
        { "question": "Why now?", "header": "Why", "multiSelect": false,
          "options": [{ "label": "Soon", "description": "" }, { "label": "Later", "description": "" }] },
    ] });
    replay
        .peer
        .send(can_use_tool(
            "q1",
            "AskUserQuestion",
            input.clone(),
            json!([]),
        ))
        .await;
    assert_eq!(
        take(&mut turn, 2).await,
        vec![
            BackendEvent::RequestOpened {
                id: RequestId::new("claude-q1-0"),
                kind: RequestKind::Question,
                summary: "asks: Which language?".into(),
                command: None,
                choices: vec!["Rust".into(), "Go".into()],
                flagged: false,
            },
            BackendEvent::RequestOpened {
                id: RequestId::new("claude-q1-1"),
                kind: RequestKind::Question,
                summary: "asks: Why now?".into(),
                command: None,
                choices: vec!["Soon".into(), "Later".into()],
                flagged: false,
            },
        ]
    );
    rig.backend
        .answer(
            &turn.id,
            &RequestId::new("claude-q1-0"),
            Answer::Text {
                value: "Rust".into(),
            },
        )
        .await
        .unwrap();
    let closed = |id: &str| BackendEvent::RequestClosed {
        id: RequestId::new(id),
        outcome: RequestOutcome::Answered,
    };
    assert_eq!(take(&mut turn, 1).await, [closed("claude-q1-0")]);
    assert!(
        replay.peer.quiet().await,
        "the answer waits for the other question"
    );
    rig.backend
        .answer(
            &turn.id,
            &RequestId::new("claude-q1-1"),
            Answer::Text {
                value: "my own words".into(),
            },
        )
        .await
        .unwrap();
    let mut answered = input.clone();
    answered["answers"] = json!({ "Which language?": "Rust", "Why now?": "my own words" });
    assert_eq!(
        replay.peer.recv().await,
        json!({ "type": "control_response", "response": { "subtype": "success",
            "request_id": "q1", "response": { "behavior": "allow", "updatedInput": answered } } })
    );
    assert_eq!(take(&mut turn, 1).await, [closed("claude-q1-1")]);
}

#[tokio::test]
async fn an_answer_that_never_reaches_claude_code_is_not_said_to_be_answered() {
    let mut rig = rig();
    let (mut replay, mut turn) = turn_on(&mut rig, Access::Read).await;
    let input = json!({ "questions": [{ "question": "One?" }, { "question": "Two?" }] });
    replay
        .peer
        .send(can_use_tool("q1", "AskUserQuestion", input, json!([])))
        .await;
    take(&mut turn, 2).await;
    replay.peer.die();
    let answer = |id: &'static str| {
        let backend = rig.backend.clone();
        let turn = turn.id.clone();
        async move {
            let value = "Yes".to_owned();
            backend
                .answer(&turn, &RequestId::new(id), Answer::Text { value })
                .await
        }
    };
    assert_eq!(answer("claude-q1-0").await, Ok(()));
    // Only the question whose answer was lost can be answered again.
    for _ in 0..2 {
        assert_eq!(answer("claude-q1-1").await, Err(BackendError::Dropped));
    }
    let closed = BackendError::InvalidRequest("That request is no longer open.".into());
    assert_eq!(answer("claude-q1-0").await, Err(closed));
    let events = collect(&mut turn).await;
    assert!(
        !events.iter().any(|event| matches!(
            event,
            BackendEvent::RequestClosed { id, outcome: RequestOutcome::Answered }
                if id.as_str() == "claude-q1-1"
        )),
        "{events:?}"
    );
}

#[tokio::test]
async fn stopping_refuses_what_waits_then_interrupts_and_ends_a_turn_that_hangs() {
    let mut rig = rig();
    let (mut replay, mut turn) = turn_on(&mut rig, Access::Read).await;
    replay
        .peer
        .send(can_use_tool(
            "r9",
            "Bash",
            json!({ "command": "rm -r x" }),
            json!([]),
        ))
        .await;
    let opened = take(&mut turn, 1).await;
    assert!(matches!(opened[0], BackendEvent::RequestOpened { .. }));
    let backend = rig.backend.clone();
    let id = turn.id.clone();
    let stopping = tokio::spawn(async move { backend.stop(&id).await });
    assert_eq!(
        replay.peer.recv().await,
        json!({ "type": "control_response", "response": { "subtype": "success",
            "request_id": "r9", "response": { "behavior": "deny", "message": turn::STOPPED } } })
    );
    let interrupt = replay.peer.recv().await;
    assert_eq!(interrupt["request"], json!({ "subtype": "interrupt" }));
    replay
        .peer
        .send(
            json!({ "type": "control_response", "response": { "subtype": "success",
            "request_id": interrupt["request_id"], "response": { "still_queued": [] } } }),
        )
        .await;
    assert_eq!(stopping.await.unwrap(), Ok(StopOutcome::Requested));
    // Claude Code never ends the turn, so its process is stopped.
    assert!(replay.peer.closed().await, "the process is stopped");
    replay.peer.die();
    assert_eq!(
        collect(&mut turn).await,
        vec![
            BackendEvent::RequestClosed {
                id: RequestId::new("claude-r9"),
                outcome: RequestOutcome::Withdrawn,
            },
            ended(EndReason::Stopped),
        ]
    );
}

/// Writes a program for a test to start. Another process writes it, since Linux won't run a
/// file that a child of some other test still holds open for writing.
fn write_program(program: &Path, script: &str) {
    let source = program.with_extension("sh");
    std::fs::write(&source, script).unwrap();
    let installed = std::process::Command::new("install")
        .args(["-m", "755"])
        .args([source.as_path(), program])
        .status();
    assert!(installed.unwrap().success());
}

/// Writes a stand-in for Claude Code that takes one message, asks about it and then never
/// reads again.
fn unreading_program(dir: &Path) -> String {
    let program = dir.join("claude");
    let quoted = |text: &str| text.replace('\'', "'\\''");
    let said = json!({ "type": "system", "subtype": "status", "session_id": SESSION });
    let ask = can_use_tool("r1", "Bash", json!({ "command": "ls" }), json!([]));
    let script = format!(
        "#!/bin/sh\nread line\nprintf '%s\\n' '{}'\nread line || exit 0\nprintf '%s\\n' '{}' '{}'\nexec sleep 30\n",
        quoted(&line_of(FIRST, 5)[2..]),
        quoted(&said.to_string()),
        quoted(&ask.to_string()),
    );
    write_program(&program, &script);
    program.display().to_string()
}

/// A turn on that program, up to what it asks.
async fn unreading_turn() -> (Arc<ClaudeBackend>, Turn, [tempfile::TempDir; 2]) {
    let dir = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let backend = Arc::new(ClaudeBackend::new(ClaudeConfig {
        launcher: Arc::new(ProcessLauncher::new(&unreading_program(dir.path()))),
        call_timeout: Duration::from_secs(60),
        idle: Duration::from_secs(60),
        stop_wait: Duration::from_millis(300),
        folder: dir.path().join("status"),
        on_change: Arc::new(|| {}),
    }));
    let mut first = TurnRequest::new("Hi");
    first.codex = Some(CodexRun {
        folder: folder.path().to_path_buf(),
        access: Access::Read,
        effort: None,
        keep: true,
    });
    let mut turn = backend.submit(first).await.unwrap();
    let opened = take(&mut turn, 1).await;
    assert!(matches!(opened[0], BackendEvent::RequestOpened { .. }));
    (backend, turn, [dir, folder])
}

#[tokio::test]
async fn stopping_ends_a_turn_whose_process_no_longer_reads() {
    let (backend, mut turn, _dirs) = unreading_turn().await;
    let sending = backend.clone();
    let id = turn.id.clone();
    let sent = tokio::spawn(async move { sending.steer(&id, &"x".repeat(200_000)).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!sent.is_finished(), "the message fitted in the pipe");
    let stopping = tokio::time::timeout(Duration::from_secs(5), backend.stop(&turn.id));
    stopping.await.expect("the stop returns").ok();
    let events = collect(&mut turn).await;
    assert_eq!(events.last(), Some(&ended(EndReason::Stopped)));
}

/// The engine gives up on a message Claude Code never takes in, halfway through writing it.
#[tokio::test]
async fn a_message_given_up_halfway_ends_the_turn_and_is_said_to_be_unread() {
    let (backend, mut turn, _dirs) = unreading_turn().await;
    let sending = backend.clone();
    let id = turn.id.clone();
    let big = "x".repeat(200_000);
    let text = big.clone();
    let sent = tokio::spawn(async move { sending.steer(&id, &text).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    sent.abort();
    let events = collect(&mut turn).await;
    assert_eq!(events.first(), Some(&settled(&big)));
    assert!(matches!(events.last(), Some(BackendEvent::Error { .. })));
}

#[tokio::test]
async fn claude_code_dying_mid_turn_ends_it_and_the_next_turn_resumes() {
    let mut rig = rig();
    let (replay, mut turn) = turn_on(&mut rig, Access::Read).await;
    replay.peer.die();
    assert_eq!(
        collect(&mut turn).await,
        vec![BackendEvent::Error {
            message: turn::DIED.into(),
            code: None,
        }]
    );
    drop(turn);
    let mut next = request(&rig, "Go on.", Access::Read, true);
    next.session = Some(SessionId::new(SESSION));
    let pending = submit(&rig, next);
    let peer = rig.launches.next().await;
    assert_eq!(peer.launch.resume.as_deref(), Some(SESSION));
    let mut replay = Replay::new(peer, FIRST, rig.folder.path());
    replay.initialize().await;
    let message = replay.peer.recv().await;
    assert_eq!(message["session_id"], SESSION);
    assert_eq!(message["message"]["content"][0]["text"], "Go on.");
    let turn = pending.await.unwrap().unwrap();
    assert_eq!(turn.session, Some(SessionId::new(SESSION)));
}

#[tokio::test]
async fn new_instructions_start_the_process_again_with_resume() {
    let mut rig = rig();
    let (mut replay, mut turn) = turn_on(&mut rig, Access::Read).await;
    replay.play(12..=23).await;
    collect(&mut turn).await;
    drop(turn);
    let mut next = request(&rig, "Hi again.", Access::Read, true);
    next.session = Some(SessionId::new(SESSION));
    next.instructions = Some("Your name is Reed.".into());
    let pending = submit(&rig, next);
    assert!(replay.peer.closed().await, "the old process is stopped");
    let peer = rig.launches.next().await;
    assert_eq!(peer.launch.resume.as_deref(), Some(SESSION));
    assert_eq!(
        peer.launch.instructions.as_deref(),
        Some("Your name is Reed.")
    );
    let mut replay = Replay::new(peer, FIRST, rig.folder.path());
    replay.initialize().await;
    replay.peer.recv().await;
    pending.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_model_or_effort_claude_code_does_not_offer_is_refused_before_anything_runs() {
    let mut rig = rig();
    let backend = rig.backend.clone();
    let status = tokio::spawn(async move { backend.status().await });
    probe(&mut rig).await;
    status.await.unwrap().unwrap();
    let mut wrong = request(&rig, "Hi", Access::Read, true);
    wrong.model = Some("--dangerously-skip-permissions".into());
    assert!(rig.backend.submit(wrong).await.is_err());
    let mut effort = request(&rig, "Hi", Access::Read, true);
    effort.codex.as_mut().unwrap().effort = Some("ultracode".into());
    assert!(rig.backend.submit(effort).await.is_err());
    let mut session = request(&rig, "Hi", Access::Read, true);
    session.session = Some(SessionId::new("not-a-uuid --bare"));
    assert!(rig.backend.submit(session).await.is_err());
    let mut gone = request(&rig, "Hi", Access::Read, true);
    gone.codex.as_mut().unwrap().folder = rig.folder.path().join("gone");
    assert!(rig.backend.submit(gone).await.is_err());
    assert!(!rig.launches.any());
}

#[tokio::test]
async fn a_supported_effort_and_the_default_model_reach_the_arguments() {
    let mut rig = rig();
    let mut wanted = request(&rig, "Hi", Access::Change, false);
    wanted.model = Some("default".into());
    wanted.codex.as_mut().unwrap().effort = Some("high".into());
    let pending = submit(&rig, wanted);
    probe(&mut rig).await;
    let peer = rig.launches.next().await;
    assert_eq!(peer.launch.model, None);
    assert_eq!(peer.launch.effort.as_deref(), Some("high"));
    assert_eq!(peer.launch.access, Access::Change);
    let mut replay = Replay::new(peer, FIRST, rig.folder.path());
    replay.initialize().await;
    replay.peer.recv().await;
    replay.play(7..=7).await;
    pending.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_request_no_turn_can_show_is_refused_and_never_granted() {
    let mut rig = rig();
    let (mut replay, mut turn) = turn_on(&mut rig, Access::Read).await;
    replay.play(12..=23).await;
    collect(&mut turn).await;
    drop(turn);
    replay
        .peer
        .send(can_use_tool(
            "r5",
            "Bash",
            json!({ "command": "ls" }),
            json!([]),
        ))
        .await;
    assert_eq!(
        replay.peer.recv().await,
        json!({ "type": "control_response", "response": { "subtype": "success",
            "request_id": "r5", "response": { "behavior": "deny", "message": process::NOBODY } } })
    );
    replay
        .peer
        .send(json!({ "type": "control_request", "request_id": "h1",
            "request": { "subtype": "hook_callback", "callback_id": "x" } }))
        .await;
    let refused = replay.peer.recv().await;
    assert_eq!(refused["response"]["subtype"], "error");
}

#[tokio::test]
async fn an_interview_reads_only_and_refuses_what_it_is_asked() {
    let mut rig = rig();
    let backend = rig.backend.clone();
    let asked = request(&rig, "Ask me about the bot.", Access::Read, false);
    let pending = tokio::spawn(async move { backend.submit_with(asked, true).await });
    probe(&mut rig).await;
    let peer = rig.launches.next().await;
    let arguments = arguments(&peer.launch);
    assert!(arguments.ends_with(&[
        "--no-session-persistence".to_owned(),
        "--tools".to_owned(),
        INTERVIEW_TOOLS.to_owned(),
    ]));
    let mut replay = Replay::new(peer, FIRST, rig.folder.path());
    replay.initialize().await;
    replay.peer.recv().await;
    replay.play(7..=7).await;
    let mut turn = pending.await.unwrap().unwrap();
    let events = tokio::spawn(async move { collect(&mut turn).await });
    replay.play(8..=11).await;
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
    assert_eq!(answer["response"]["response"]["behavior"], "deny");
    replay.peer.die();
    let events = events.await.unwrap();
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, BackendEvent::RequestOpened { .. })),
        "{events:?}"
    );
}

/// An interview given up while Claude Code still starts, and one given up once its message was
/// written.
#[tokio::test]
async fn an_interview_given_up_before_its_turn_begins_leaves_no_process() {
    for written in [false, true] {
        let mut rig = rig_with(Duration::from_secs(60));
        let asked = request(&rig, "Hi", Access::Read, false);
        let backend = rig.backend.clone();
        let interview = tokio::spawn(async move { backend.submit_with(asked, true).await });
        probe(&mut rig).await;
        let peer = rig.launches.next().await;
        let mut replay = Replay::new(peer, FIRST, rig.folder.path());
        if written {
            replay.initialize().await;
            assert_eq!(replay.peer.recv().await["type"], "user");
        } else {
            let first = replay.peer.recv().await;
            assert_eq!(first["request"]["subtype"], "initialize");
        }
        interview.abort();
        assert!(replay.peer.closed().await, "the process still runs");
    }
}

#[tokio::test]
async fn a_process_that_never_finishes_starting_is_stopped_once_idle() {
    let mut rig = rig_kept_for(Duration::from_millis(200), Duration::from_secs(60));
    let backend = rig.backend.clone();
    let _status = tokio::spawn(async move { backend.status().await });
    let mut peer = rig.launches.next().await;
    assert_eq!(peer.recv().await["request"]["subtype"], "initialize");
    assert!(peer.closed().await, "the process still runs");
}

#[tokio::test]
async fn a_signed_out_result_says_so_and_marks_the_account() {
    let mut rig = rig();
    let (mut replay, mut turn) = turn_on(&mut rig, Access::Read).await;
    let id = replay.uuid("d80c592b-46d1-4017-867c-0475a1bb762f");
    replay
        .peer
        .send(
            json!({ "type": "result", "subtype": "success", "is_error": true,
            "result": "Not logged in · Please run /login", "user_message_uuids": [id],
            "session_id": SESSION }),
        )
        .await;
    let events = collect(&mut turn).await;
    assert_eq!(
        events.last(),
        Some(&BackendEvent::Error {
            message: SIGNED_OUT.into(),
            code: None,
        })
    );
    assert!(!rig.backend.known().signed_in);
    drop(turn);

    assert!(replay.peer.closed().await, "the process is ended");

    // The person signs in from a terminal and sends the message again.
    let mut again = request(&rig, "Say hello in five words.", Access::Read, true);
    again.session = Some(SessionId::new(SESSION));
    let pending = submit(&rig, again);
    probe(&mut rig).await;
    let peer = rig.launches.next().await;
    assert_eq!(peer.launch.resume.as_deref(), Some(SESSION));
    let mut resumed = Replay::new(peer, FIRST, rig.folder.path());
    resumed.initialize().await;
    assert_eq!(resumed.peer.recv().await["type"], "user");
    pending.await.unwrap().unwrap();
    assert!(rig.backend.known().signed_in);
}

/// Nothing could carry a trial on in a new process, so it goes on in the one it has.
#[tokio::test]
async fn a_signed_out_trial_keeps_its_process() {
    let mut rig = rig();
    let trial = request(&rig, "Say hello in five words.", Access::Read, false);
    let pending = submit(&rig, trial);
    probe(&mut rig).await;
    let peer = rig.launches.next().await;
    let mut replay = Replay::new(peer, FIRST, rig.folder.path());
    replay.play(2..=6).await;
    let mut turn = pending.await.unwrap().unwrap();
    replay.play(7..=11).await;
    replay
        .peer
        .send(
            json!({ "type": "result", "subtype": "success", "is_error": true,
            "result": "Not logged in · Please run /login", "user_message_uuids": [turn.id],
            "session_id": SESSION }),
        )
        .await;
    collect(&mut turn).await;
    drop(turn);
    let mut again = request(&rig, "Say hello in five words.", Access::Read, false);
    again.session = Some(SessionId::new(SESSION));
    let pending = submit(&rig, again);
    probe(&mut rig).await;
    assert_eq!(replay.peer.recv().await["type"], "user");
    pending.await.unwrap().unwrap();
}

#[tokio::test]
async fn an_idle_process_is_stopped_by_closing_its_input() {
    let (launcher, mut launches) = MemoryLauncher::new();
    let own = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let backend = Arc::new(ClaudeBackend::new(ClaudeConfig {
        launcher,
        call_timeout: Duration::from_secs(2),
        idle: Duration::from_millis(100),
        stop_wait: Duration::from_millis(300),
        folder: own.path().to_path_buf(),
        on_change: Arc::new(|| {}),
    }));
    let mut first = TurnRequest::new("Say hello in five words.");
    first.codex = Some(CodexRun {
        folder: folder.path().to_path_buf(),
        access: Access::Read,
        effort: None,
        keep: true,
    });
    let submitting = backend.clone();
    let pending = tokio::spawn(async move { submitting.submit(first).await });
    let mut probe = Replay::new(launches.next().await, FIRST, folder.path());
    probe.play(2..=5).await;
    let mut replay = Replay::new(launches.next().await, FIRST, folder.path());
    replay.initialize().await;
    replay.play(6..=7).await;
    let mut turn = pending.await.unwrap().unwrap();
    replay.play(8..=23).await;
    collect(&mut turn).await;
    drop(turn);
    assert!(replay.peer.closed().await, "the idle process is stopped");
}

/// A small stand-in for Claude Code, written as a shell script, proves the real launcher
/// starts a process in the bot's folder with the fixed arguments and without the session
/// variables, and passes everything else through.
#[tokio::test]
async fn the_process_launcher_starts_a_program_with_the_fixed_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let seen = dir.path().join("seen");
    let program = dir.path().join("claude");
    let answer = line_of(FIRST, 5)[2..].replace('\'', "'\\''");
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{seen}.args'\npwd > '{seen}.pwd'\nenv > '{seen}.env'\nread line\nprintf '%s\\n' '{answer}'\nread line\n",
        seen = seen.display()
    );
    write_program(&program, &script);
    let launcher = ProcessLauncher::new(program.to_str().unwrap());
    assert!(launcher.found());
    let launch = Launch {
        folder: folder.path().to_path_buf(),
        access: Access::Read,
        model: Some("haiku".into()),
        effort: None,
        instructions: Some("Be brief.".into()),
        resume: None,
        keep: true,
        interview: false,
    };
    let pipes = launcher.launch(&launch).await.unwrap();
    struct Quiet;
    impl Listener for Quiet {
        fn rate_limits(&self, _: &Value) {}
    }
    let process = Process::start(
        pipes,
        launch.clone(),
        Duration::from_secs(5),
        Arc::new(Quiet),
    );
    let answer = process
        .control(json!({ "subtype": "initialize" }))
        .await
        .unwrap();
    assert_eq!(answer["claude_code_version"], "2.1.332");
    process.stop().await;

    let read =
        |suffix: &str| std::fs::read_to_string(format!("{}.{suffix}", seen.display())).unwrap();
    let given: Vec<String> = read("args").lines().map(str::to_owned).collect();
    assert_eq!(given, arguments(&launch));
    assert_eq!(
        Path::new(read("pwd").trim()).canonicalize().unwrap(),
        folder.path().canonicalize().unwrap()
    );
    let env = read("env");
    for name in SESSION_VARIABLES {
        assert!(
            !env.lines()
                .any(|line| line.starts_with(&format!("{name}="))),
            "{name}"
        );
    }
    assert!(env.lines().any(|line| line.starts_with("HOME=")));
    assert!(env.lines().any(|line| line.starts_with("PATH=")));
}

#[tokio::test]
async fn another_listed_model_is_sent_to_the_running_process() {
    let mut rig = rig();
    let (mut replay, mut turn) = turn_on(&mut rig, Access::Read).await;
    replay.play(12..=23).await;
    collect(&mut turn).await;
    drop(turn);
    let mut next = request(&rig, "Hi again.", Access::Read, true);
    next.session = Some(SessionId::new(SESSION));
    next.model = Some("sonnet".into());
    let pending = submit(&rig, next);
    let asked = replay.peer.recv().await;
    assert_eq!(
        asked["request"],
        json!({ "subtype": "set_model", "model": "sonnet" })
    );
    replay
        .peer
        .send(
            json!({ "type": "control_response", "response": { "subtype": "success",
            "request_id": asked["request_id"], "response": { "model": "claude-sonnet-5-5" } } }),
        )
        .await;
    let message = replay.peer.recv().await;
    assert_eq!(message["type"], "user");
    pending.await.unwrap().unwrap();
    assert!(!rig.launches.any(), "no new process was started");
}

#[tokio::test]
async fn thinking_and_text_stream_once_without_the_whole_message_doubling_them() {
    let mut rig = rig();
    let (mut replay, mut turn) = turn_on(&mut rig, Access::Read).await;
    for line in [
        json!({ "type": "stream_event", "parent_tool_use_id": null, "event": {
            "type": "message_start", "message": { "id": "m1" } } }),
        json!({ "type": "stream_event", "parent_tool_use_id": null, "event": {
            "type": "content_block_start", "index": 0, "content_block": { "type": "thinking", "thinking": "" } } }),
        json!({ "type": "stream_event", "parent_tool_use_id": null, "event": {
            "type": "content_block_delta", "index": 0, "delta": { "type": "thinking_delta", "thinking": "Hmm." } } }),
        json!({ "type": "assistant", "parent_tool_use_id": null, "message": { "id": "m1",
            "content": [{ "type": "thinking", "thinking": "Hmm." }] } }),
        json!({ "type": "stream_event", "parent_tool_use_id": null, "event": {
            "type": "content_block_start", "index": 1, "content_block": { "type": "text", "text": "" } } }),
        json!({ "type": "stream_event", "parent_tool_use_id": null, "event": {
            "type": "content_block_delta", "index": 1, "delta": { "type": "text_delta", "text": "Hi." } } }),
        json!({ "type": "assistant", "parent_tool_use_id": null, "message": { "id": "m1",
            "content": [{ "type": "text", "text": "Hi." }] } }),
        json!({ "type": "assistant", "parent_tool_use_id": "toolu_sub", "message": { "id": "m2",
            "content": [{ "type": "text", "text": "A subagent's words." }] } }),
        json!({ "type": "assistant", "parent_tool_use_id": null, "message": { "id": "m3",
            "content": [{ "type": "text", "text": "Not streamed." }] } }),
    ] {
        replay.peer.send(line).await;
    }
    assert_eq!(
        take(&mut turn, 4).await,
        vec![
            BackendEvent::Reasoning {
                delta: "Hmm.".into()
            },
            BackendEvent::Text {
                delta: "Hi.".into()
            },
            BackendEvent::Text {
                delta: "\n\n".into()
            },
            BackendEvent::Text {
                delta: "Not streamed.".into()
            },
        ]
    );
}

#[test]
fn tools_are_named_as_the_app_names_them() {
    let folder = Path::new("/work");
    let row = |tool: &str, input: Value| turn::tool_row(tool, &input, folder);
    assert_eq!(
        row("Bash", json!({ "command": "ls -la" })),
        ("shell".into(), "ls -la".into())
    );
    for tool in ["Edit", "Write", "MultiEdit"] {
        assert_eq!(
            row(tool, json!({ "file_path": "/work/src/a.rs" })),
            ("edit".into(), "src/a.rs".into())
        );
    }
    assert_eq!(
        row(
            "NotebookEdit",
            json!({ "notebook_path": "/elsewhere/n.ipynb" })
        ),
        ("edit".into(), "/elsewhere/n.ipynb".into())
    );
    assert_eq!(
        row("Read", json!({ "file_path": "/work/a.txt" })),
        ("read".into(), "a.txt".into())
    );
    assert_eq!(
        row("Grep", json!({ "pattern": "fn main", "path": "/work/src" })),
        ("search".into(), "fn main in src".into())
    );
    assert_eq!(
        row("Glob", json!({ "pattern": "**/*.rs" })),
        ("search".into(), "**/*.rs".into())
    );
    assert_eq!(
        row("mcp__notes__find", json!({ "q": "moss" })),
        ("mcp_notes_find".into(), "{\"q\":\"moss\"}".into())
    );
    assert_eq!(
        row("WebFetch", json!({ "url": "https://example.org" })),
        (
            "WebFetch".into(),
            "{\"url\":\"https://example.org\"}".into()
        )
    );
}

#[test]
fn a_request_outside_the_folder_says_where() {
    let folder = Path::new("/work");
    let ask = |tool: &str, input: Value| {
        turn::approval_text(tool, &json!({ "tool_name": tool, "input": input }), folder)
    };
    assert_eq!(
        ask("Read", json!({ "file_path": "/etc/hosts" })),
        (
            "wants to read /etc/hosts, outside its folder.".into(),
            Some("/etc/hosts".into())
        )
    );
    assert_eq!(
        ask("Write", json!({ "file_path": "/work/a.txt" })),
        (
            "wants to change a.txt in its folder.".into(),
            Some("/work/a.txt".into())
        )
    );
    for (given, said) in [
        ("a.txt", "wants to change a.txt in its folder."),
        ("./src/../a.txt", "wants to change a.txt in its folder."),
        (
            "/work/../work/a.txt",
            "wants to change a.txt in its folder.",
        ),
        ("../a.txt", "wants to change /a.txt, outside its folder."),
        (
            "/work/../etc/hosts",
            "wants to change /etc/hosts, outside its folder.",
        ),
        (
            "src/../../work-2/a.txt",
            "wants to change /work-2/a.txt, outside its folder.",
        ),
        (
            "/../../etc/hosts",
            "wants to change /etc/hosts, outside its folder.",
        ),
    ] {
        let (summary, command) = ask("Edit", json!({ "file_path": given }));
        assert_eq!(summary, said);
        assert_eq!(command.as_deref(), Some(given));
    }
    let input = json!({ "input": { "file_path": "/work/a.txt" } });
    assert_eq!(
        turn::approval_text("Edit", &input, Path::new("/tmp/../work")).0,
        "wants to change a.txt in its folder."
    );
    let home = ask("Read", json!({ "file_path": "~/.ssh/config" })).0;
    assert!(home.ends_with("outside its folder."), "{home}");
    assert_eq!(
        ask("mcp__notes__find", json!({ "q": "moss" })).0,
        "wants to use the find tool from notes."
    );
}

#[test]
fn a_request_through_a_link_says_where_it_leads() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path().canonicalize().unwrap();
    let work = dir.join("work");
    std::fs::create_dir_all(work.join("src")).unwrap();
    std::fs::create_dir_all(dir.join("outside/deep")).unwrap();
    std::fs::write(dir.join("outside/hosts"), "").unwrap();
    for (link, target) in [
        ("work/out", "../outside"),
        ("work/deep", "../outside/deep"),
        ("work/one", "two"),
        ("work/two", "../outside/new"),
        ("work/round", "round"),
        ("work/in", "src"),
        ("back", "work/src"),
        ("alias", "work"),
    ] {
        std::os::unix::fs::symlink(target, dir.join(link)).unwrap();
    }
    let said = |path: &str, folder: &Path| {
        let request = json!({ "input": { "file_path": path } });
        turn::approval_text("Edit", &request, folder).0
    };
    for (path, place) in [
        ("out/hosts", "outside/hosts"),
        ("out/new/a.txt", "outside/new/a.txt"),
        ("one", "outside/new"),
        ("deep/../hosts", "outside/hosts"),
        ("new/../out/hosts", "outside/hosts"),
        ("../back/../a.txt", "a.txt"),
    ] {
        let place = dir.join(place).display().to_string();
        assert_eq!(
            said(path, &work),
            format!("wants to change {place}, outside its folder."),
            "{path}"
        );
    }
    for (path, place) in [
        ("in/a.txt", "src/a.txt"),
        ("new/a.txt", "new/a.txt"),
        ("round", "round"),
    ] {
        let expected = format!("wants to change {place} in its folder.");
        assert_eq!(said(path, &work), expected, "{path}");
    }
    // A folder reached through a link, with a file named either way.
    let alias = dir.join("alias");
    for folder in [&work, &alias] {
        for file in [&work, &alias] {
            let path = file.join("a.txt").display().to_string();
            assert_eq!(said(&path, folder), "wants to change a.txt in its folder.");
        }
    }
}

#[tokio::test]
async fn claude_code_ending_at_start_is_said_plainly() {
    let mut rig = rig();
    let backend = rig.backend.clone();
    let status = tokio::spawn(async move { backend.status().await });
    let mut peer = rig.launches.next().await;
    peer.recv().await;
    peer.die();
    assert_eq!(
        status.await.unwrap(),
        Err(BackendError::InvalidRequest(ENDED_AT_START.to_owned()))
    );
}
