//! The agent adapter, driven through an agent in memory. The two recorded exchanges in
//! `samples.jsonl` and `samples-2.jsonl` are replayed line by line where they cover a case.

use std::collections::HashMap;
use std::ops::RangeInclusive;

use futures_util::StreamExt;
use serde_json::json;

use super::memory::{Launches, MemoryLauncher, Peer, options};
use super::*;
use crate::adapters::http::MAX_LINE_BYTES;
use crate::cost::Micros;
use crate::event::{EndReason, RequestKind, Usage};
use crate::ids::ToolCallId;

const FIRST: &str = include_str!("samples.jsonl");
const SECOND: &str = include_str!("samples-2.jsonl");
/// The folder the recordings were made in, which each test swaps for its own.
const RECORDED_FOLDER: &str = "/tmp/mosspit-test/work";
const FIRST_SESSION: &str = "ses_dd986e789ffeHh7aKELlrEqXQo";
const SECOND_SESSION: &str = "ses_dd95f57d4ffeb3kh8p6up3cn4I";

type Item = Result<Envelope, BackendError>;

/// Plays a recording against Mosspit. Each message Mosspit sent is awaited and checked, and
/// each line the agent sent is sent, an answer carrying the id of Mosspit's own call.
struct Replay {
    lines: Vec<(bool, Value)>,
    /// The recorded id of each of Mosspit's calls, mapped to the id it used this time.
    ids: HashMap<String, Value>,
}

impl Replay {
    fn new(recording: &str, folder: &std::path::Path) -> Self {
        let folder = folder.to_str().unwrap();
        let lines = recording
            .lines()
            .map(|line| {
                let (direction, message) = line.split_at(2);
                let message = message.replace(RECORDED_FOLDER, folder);
                (
                    direction.starts_with('>'),
                    serde_json::from_str(&message).unwrap(),
                )
            })
            .collect();
        Self {
            lines,
            ids: HashMap::new(),
        }
    }

    fn line(&self, number: usize) -> &Value {
        &self.lines[number - 1].1
    }

    /// Plays the lines in `range`, returning what Mosspit sent.
    async fn play(&mut self, peer: &mut Peer, range: RangeInclusive<usize>) -> Vec<Value> {
        let mut sent = Vec::new();
        for number in range {
            let (ours, recorded) = self.lines[number - 1].clone();
            if ours {
                let message = peer.recv().await;
                assert_eq!(message["jsonrpc"], "2.0", "line {number}: {message}");
                match recorded.get("method") {
                    Some(method) => {
                        assert_eq!(message["method"], *method, "line {number}: {message}");
                        if let Some(id) = recorded.get("id") {
                            self.ids.insert(id.to_string(), message["id"].clone());
                        }
                    }
                    None => {
                        assert_eq!(message["id"], recorded["id"], "line {number}");
                        assert_eq!(message["result"], recorded["result"], "line {number}");
                    }
                }
                sent.push(message);
            } else {
                let mut message = recorded;
                if message.get("method").is_none() {
                    let id = message["id"].to_string();
                    message["id"] = self.ids.get(&id).cloned().expect("a call to answer");
                }
                peer.send(message).await;
            }
        }
        sent
    }
}

fn backend(launcher: Arc<MemoryLauncher>) -> AcpBackend {
    AcpBackend::new(AcpConfig {
        launcher,
        name: "opencode".into(),
        agent: agent("opencode"),
        call_timeout: Duration::from_secs(5),
        stop_grace: Duration::from_millis(300),
        on_change: Arc::new(|| {}),
    })
}

fn request(text: &str, session: Option<&str>, folder: &std::path::Path) -> TurnRequest {
    let mut request = TurnRequest::new(text);
    request.session = session.map(SessionId::new);
    request.agent = Some(AgentRun {
        folder: folder.to_path_buf(),
        options: BTreeMap::new(),
    });
    request
}

struct Rig {
    backend: Arc<AcpBackend>,
    launches: Launches,
    folder: tempfile::TempDir,
}

fn rig() -> Rig {
    let (launcher, launches) = MemoryLauncher::new();
    Rig {
        backend: Arc::new(backend(launcher)),
        launches,
        folder: tempfile::tempdir().unwrap(),
    }
}

impl Rig {
    fn submit(&self, request: TurnRequest) -> tokio::task::JoinHandle<Result<Turn, BackendError>> {
        let backend = self.backend.clone();
        tokio::spawn(async move { backend.submit(request).await })
    }
}

/// Reads events until one matches, returning everything read.
async fn until(turn: &mut Turn, done: impl Fn(&BackendEvent) -> bool) -> Vec<BackendEvent> {
    let mut seen = Vec::new();
    loop {
        let item: Item = tokio::time::timeout(Duration::from_secs(5), turn.events.next())
            .await
            .expect("an event in time")
            .expect("the stream goes on");
        let event = item.unwrap().event;
        let last = done(&event);
        seen.push(event);
        if last {
            return seen;
        }
    }
}

fn ended(event: &BackendEvent) -> bool {
    matches!(
        event,
        BackendEvent::TurnEnded { .. } | BackendEvent::Error { .. }
    )
}

fn text(events: &[BackendEvent]) -> String {
    events
        .iter()
        .filter_map(|event| match event {
            BackendEvent::Text { delta } => Some(delta.as_str()),
            _ => None,
        })
        .collect()
}

fn reasoning(events: &[BackendEvent]) -> String {
    events
        .iter()
        .filter_map(|event| match event {
            BackendEvent::Reasoning { delta } => Some(delta.as_str()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_plain_turn_streams_its_thoughts_and_reply_and_reports_its_tokens() {
    let mut rig = rig();
    let mut replay = Replay::new(FIRST, rig.folder.path());
    let submitted = rig.submit(request("Say hello in five words.", None, rig.folder.path()));
    let mut peer = rig.launches.next().await;
    let sent = replay.play(&mut peer, 1..=5).await;

    // Mosspit offers no file system and no terminal, and never adds an MCP server.
    assert_eq!(sent[0]["params"]["protocolVersion"], 1);
    assert_eq!(
        sent[0]["params"]["clientCapabilities"],
        json!({ "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false })
    );
    assert_eq!(sent[1]["params"]["mcpServers"], json!([]));
    assert_eq!(sent[1]["params"]["cwd"], json!(rig.folder.path()));
    assert_eq!(
        sent[2]["params"]["prompt"],
        json!([{ "type": "text", "text": "Say hello in five words." }])
    );

    let mut turn = submitted.await.unwrap().unwrap();
    assert_eq!(turn.session, Some(SessionId::new(FIRST_SESSION)));
    replay.play(&mut peer, 6..=12).await;
    let events = until(&mut turn, ended).await;
    assert_eq!(
        reasoning(&events),
        "The user wants me to say hello in five words. Simple task."
    );
    assert_eq!(text(&events), "Hello there, lovely to meet!");
    assert!(events.contains(&BackendEvent::Charged { micros: Micros(0) }));
    assert!(events.contains(&BackendEvent::Usage(Usage {
        input_tokens: Some(25406 + 2048),
        output_tokens: Some(12 + 22),
        reasoning_tokens: Some(22),
        cached_input_tokens: Some(2048),
    })));
    assert_eq!(
        events.last(),
        Some(&BackendEvent::TurnEnded {
            reason: EndReason::Completed
        })
    );
}

#[tokio::test]
async fn a_command_run_without_asking_shows_once_as_a_shell_row() {
    let mut rig = rig();
    let mut replay = Replay::new(FIRST, rig.folder.path());
    let first = rig.submit(request("hello", None, rig.folder.path()));
    let mut peer = rig.launches.next().await;
    replay.play(&mut peer, 1..=12).await;
    let mut turn = first.await.unwrap().unwrap();
    until(&mut turn, ended).await;

    let second = rig.submit(request("ls", Some(FIRST_SESSION), rig.folder.path()));
    replay.play(&mut peer, 13..=13).await;
    let mut turn = second.await.unwrap().unwrap();
    replay.play(&mut peer, 14..=23).await;
    let events = until(&mut turn, ended).await;
    let tools: Vec<&BackendEvent> = events
        .iter()
        .filter(|event| {
            matches!(
                event,
                BackendEvent::ToolStarted { .. }
                    | BackendEvent::ToolProgress { .. }
                    | BackendEvent::ToolFinished { .. }
            )
        })
        .collect();
    let id = ToolCallId::new("call_34db00823edb476caa31e2d1");
    assert_eq!(
        tools[0],
        &BackendEvent::ToolStarted {
            id: id.clone(),
            name: "shell".into(),
            input: "ls -la".into(),
        }
    );
    assert!(
        matches!(tools[1], BackendEvent::ToolProgress { output, .. } if output.contains("notes.txt"))
    );
    assert_eq!(
        tools[2],
        &BackendEvent::ToolFinished {
            id,
            ok: true,
            summary: "exit 0".into(),
        }
    );
    assert_eq!(tools.len(), 3);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, BackendEvent::RequestOpened { .. }))
    );
    assert_eq!(
        text(&events),
        "The folder contains just one file, `notes.txt`, a small 27-byte text file."
    );
}

#[tokio::test]
async fn stop_sends_cancel_and_the_turn_ends_as_stopped() {
    let mut rig = rig();
    let mut replay = Replay::new(FIRST, rig.folder.path());
    let first = rig.submit(request("hello", None, rig.folder.path()));
    let mut peer = rig.launches.next().await;
    replay.play(&mut peer, 1..=12).await;
    until(&mut first.await.unwrap().unwrap(), ended).await;
    let second = rig.submit(request("ls", Some(FIRST_SESSION), rig.folder.path()));
    replay.play(&mut peer, 13..=23).await;
    until(&mut second.await.unwrap().unwrap(), ended).await;

    let third = rig.submit(request("count", Some(FIRST_SESSION), rig.folder.path()));
    replay.play(&mut peer, 24..=24).await;
    let mut turn = third.await.unwrap().unwrap();
    replay.play(&mut peer, 25..=50).await;
    until(
        &mut turn,
        |event| matches!(event, BackendEvent::Text { delta } if delta.ends_with("16")),
    )
    .await;
    assert_eq!(
        rig.backend.stop(&turn.id).await.unwrap(),
        StopOutcome::Requested
    );
    let sent = replay.play(&mut peer, 51..=52).await;
    assert_eq!(sent[0]["params"], json!({ "sessionId": FIRST_SESSION }));
    assert!(sent[0].get("id").is_none());
    let events = until(&mut turn, ended).await;
    assert_eq!(
        events.last(),
        Some(&BackendEvent::TurnEnded {
            reason: EndReason::Stopped
        })
    );
}

/// A request from a bot with its own choice of options.
fn choosing(
    text: &str,
    session: Option<&str>,
    folder: &std::path::Path,
    options: &[(&str, &str)],
) -> TurnRequest {
    let mut request = request(text, session, folder);
    request.agent.as_mut().unwrap().options = options
        .iter()
        .map(|(id, value)| ((*id).to_owned(), (*value).to_owned()))
        .collect();
    request
}

/// What the bot in the second recording chose. The agent offers no such effort, so that is
/// never sent.
const SECOND_CHOICE: &[(&str, &str)] = &[
    ("model", "opencode/seaglass-alpha-free"),
    ("effort", "turbo"),
];

/// Plays the second recording through its first turn, with the agent's model first set to
/// another so Mosspit has to set the bot's.
async fn second_through_first_turn(rig: &mut Rig, replay: &mut Replay) -> Peer {
    let submitted = rig.submit(choosing(
        "Run the command `ls -la` in the current folder and tell me in one sentence what is there.",
        None,
        rig.folder.path(),
        SECOND_CHOICE,
    ));
    let mut peer = rig.launches.next().await;
    replay.play(&mut peer, 1..=3).await;
    let mut answer = replay.line(4).clone();
    answer["result"]["configOptions"][0]["currentValue"] = json!("opencode/big-pickle");
    answer["id"] = replay.ids["2"].clone();
    peer.send(answer).await;
    let sent = replay.play(&mut peer, 5..=8).await;
    assert_eq!(
        sent[0]["params"],
        json!({ "sessionId": SECOND_SESSION, "configId": "model", "value": "opencode/seaglass-alpha-free" })
    );
    let mut turn = submitted.await.unwrap().unwrap();

    replay.play(&mut peer, 9..=13).await;
    let events = until(&mut turn, |event| {
        matches!(event, BackendEvent::RequestOpened { .. })
    })
    .await;
    let Some(BackendEvent::RequestOpened {
        id,
        kind,
        summary,
        command,
        choices,
        flagged,
    }) = events.last().cloned()
    else {
        unreachable!()
    };
    assert_eq!(kind, RequestKind::Approval);
    assert!(!flagged);
    assert_eq!(summary, "wants to run a command in its folder.");
    assert_eq!(command.as_deref(), Some("ls -la"));
    assert_eq!(choices, ["once", "always", "deny"]);
    // The row shows before the request, with the command it asks about.
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::ToolStarted { name, input, .. } if name == "shell" && input == "ls -la"
    )));

    rig.backend
        .answer(&turn.id, &id, Answer::AllowOnce)
        .await
        .unwrap();
    replay.play(&mut peer, 14..=26).await;
    let events = until(&mut turn, ended).await;
    assert_eq!(
        events[0],
        BackendEvent::RequestClosed {
            id,
            outcome: RequestOutcome::Allowed
        }
    );
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::ToolFinished { ok: true, summary, .. } if summary == "exit 0"
    )));
    assert_eq!(
        events.last(),
        Some(&BackendEvent::TurnEnded {
            reason: EndReason::Completed
        })
    );
    peer
}

#[tokio::test]
async fn options_are_set_to_the_bots_and_an_allowed_command_runs() {
    let mut rig = rig();
    let mut replay = Replay::new(SECOND, rig.folder.path());
    let mut peer = second_through_first_turn(&mut rig, &mut replay).await;
    assert!(peer.quiet().await);
}

#[tokio::test]
async fn a_refused_edit_shows_its_diff_and_is_not_made() {
    let mut rig = rig();
    let mut replay = Replay::new(SECOND, rig.folder.path());
    let mut peer = second_through_first_turn(&mut rig, &mut replay).await;

    let edit = rig.submit(choosing(
        "note",
        Some(SECOND_SESSION),
        rig.folder.path(),
        SECOND_CHOICE,
    ));
    replay.play(&mut peer, 27..=27).await;
    let mut turn = edit.await.unwrap().unwrap();
    replay.play(&mut peer, 28..=57).await;
    let events = until(&mut turn, |event| {
        matches!(event, BackendEvent::RequestOpened { .. })
    })
    .await;
    let Some(BackendEvent::RequestOpened {
        id,
        summary,
        command,
        ..
    }) = events.last().cloned()
    else {
        unreachable!()
    };
    assert_eq!(summary, "wants to change note.txt.");
    let path = rig.folder.path().join("note.txt");
    assert_eq!(
        command,
        Some(format!("{} (new)  +1 \u{2212}0", path.display()))
    );
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::ToolStarted { name, input, .. } if name == "edit" && *input == path.display().to_string()
    )));

    rig.backend
        .answer(&turn.id, &id, Answer::Deny)
        .await
        .unwrap();
    replay.play(&mut peer, 58..=61).await;
    let events = until(&mut turn, ended).await;
    assert_eq!(
        events[0],
        BackendEvent::RequestClosed {
            id,
            outcome: RequestOutcome::Denied
        }
    );
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::ToolFinished { ok: false, summary, .. } if summary == "Not made"
    )));
    assert_eq!(
        events.last(),
        Some(&BackendEvent::TurnEnded {
            reason: EndReason::Stopped
        })
    );
}

#[tokio::test]
async fn a_second_prompt_is_never_sent_and_a_restart_loads_the_session() {
    let mut rig = rig();
    let mut replay = Replay::new(SECOND, rig.folder.path());
    let mut peer = second_through_first_turn(&mut rig, &mut replay).await;
    let edit = rig.submit(choosing(
        "note",
        Some(SECOND_SESSION),
        rig.folder.path(),
        SECOND_CHOICE,
    ));
    replay.play(&mut peer, 27..=57).await;
    let mut turn = edit.await.unwrap().unwrap();
    let opened = until(&mut turn, |event| {
        matches!(event, BackendEvent::RequestOpened { .. })
    })
    .await;
    let Some(BackendEvent::RequestOpened { id, .. }) = opened.last().cloned() else {
        unreachable!()
    };
    rig.backend
        .answer(&turn.id, &id, Answer::Deny)
        .await
        .unwrap();
    replay.play(&mut peer, 58..=61).await;
    until(&mut turn, ended).await;

    let counting = rig.submit(choosing(
        "count",
        Some(SECOND_SESSION),
        rig.folder.path(),
        SECOND_CHOICE,
    ));
    replay.play(&mut peer, 62..=62).await;
    let mut turn = counting.await.unwrap().unwrap();
    replay.play(&mut peer, 63..=75).await;
    // The agent refuses a second prompt while one runs, so Mosspit never sends it.
    let refused = rig
        .backend
        .submit(request("walnut", Some(SECOND_SESSION), rig.folder.path()))
        .await;
    assert!(
        matches!(refused, Err(BackendError::InvalidRequest(message)) if message.contains("still working"))
    );
    assert!(peer.quiet().await);
    replay.play(&mut peer, 78..=109).await;
    until(&mut turn, ended).await;

    // The agent ends, and the next message starts it again and loads the session.
    peer.die();
    let after = rig.submit(request(
        "Which command did I ask you to run at the start? Reply with the command only.",
        Some(SECOND_SESSION),
        rig.folder.path(),
    ));
    let mut peer = rig.launches.next().await;
    let mut replay = Replay {
        ids: HashMap::new(),
        ..replay
    };
    let sent = replay.play(&mut peer, 110..=128).await;
    assert_eq!(
        sent[1]["params"],
        json!({ "sessionId": SECOND_SESSION, "cwd": rig.folder.path(), "mcpServers": [] })
    );
    let mut turn = after.await.unwrap().unwrap();
    replay.play(&mut peer, 129..=132).await;
    let events = until(&mut turn, ended).await;
    // Nothing the agent played back while it loaded reaches the turn.
    assert!(!events.iter().any(|event| matches!(
        event,
        BackendEvent::ToolStarted { .. } | BackendEvent::StartedFresh
    )));
    assert_eq!(text(&events), "ls -la");
}

#[tokio::test]
async fn an_agent_that_needs_a_sign_in_says_so_with_its_own_command() {
    let mut rig = rig();
    let submitted = rig.submit(request("hello", None, rig.folder.path()));
    let mut peer = rig.launches.next().await;
    peer.start_agent(true).await;
    let call = peer.expect("session/new").await;
    peer.refuse_with(&call, AUTH_REQUIRED, "Authentication required")
        .await;
    let error = submitted.await.unwrap().err().unwrap();
    assert_eq!(
        error.to_string(),
        "opencode isn't signed in. Run `opencode auth login` in a terminal, then try again."
    );
    assert_eq!(rig.backend.known().signed_in, Some(false));
}

#[tokio::test]
async fn mosspits_note_goes_in_front_of_the_first_prompt_and_again_only_when_it_changes() {
    let mut rig = rig();
    let mut told = request("one", None, rig.folder.path());
    told.instructions = Some("From Mosspit".into());
    let first = rig.submit(told.clone());
    let mut peer = rig.launches.next().await;
    peer.start_agent(true).await;
    peer.new_session("s1").await;
    let call = peer.expect("session/prompt").await;
    assert_eq!(
        call["params"]["prompt"],
        json!([{ "type": "text", "text": "From Mosspit" }, { "type": "text", "text": "one" }])
    );
    let mut turn = first.await.unwrap().unwrap();
    peer.say("s1", "hi").await;
    peer.end_turn(&call, "end_turn").await;
    until(&mut turn, ended).await;

    told.session = Some(SessionId::new("s1"));
    told.text = "two".into();
    let second = rig.submit(told.clone());
    let call = peer.expect("session/prompt").await;
    assert_eq!(
        call["params"]["prompt"],
        json!([{ "type": "text", "text": "two" }])
    );
    let mut turn = second.await.unwrap().unwrap();
    peer.end_turn(&call, "end_turn").await;
    until(&mut turn, ended).await;

    told.instructions = Some("From Mosspit, changed".into());
    told.text = "three".into();
    let third = rig.submit(told);
    let call = peer.expect("session/prompt").await;
    assert_eq!(
        call["params"]["prompt"],
        json!([{ "type": "text", "text": "From Mosspit, changed" }, { "type": "text", "text": "three" }])
    );
    let mut turn = third.await.unwrap().unwrap();
    peer.end_turn(&call, "end_turn").await;
    until(&mut turn, ended).await;
}

#[tokio::test]
async fn an_agent_that_cannot_load_starts_fresh_and_says_so() {
    let mut rig = rig();
    let submitted = rig.submit(request("again", Some("old"), rig.folder.path()));
    let mut peer = rig.launches.next().await;
    peer.start_agent(false).await;
    peer.new_session("s2").await;
    let call = peer.expect("session/prompt").await;
    let mut turn = submitted.await.unwrap().unwrap();
    assert_eq!(turn.session, Some(SessionId::new("s2")));
    peer.end_turn(&call, "end_turn").await;
    let events = until(&mut turn, ended).await;
    assert_eq!(events[0], BackendEvent::StartedFresh);
}

/// Ends the prompt the agent is sent next, returning the turn's session and its events.
async fn next_turn(
    peer: &mut Peer,
    submitted: tokio::task::JoinHandle<Result<Turn, BackendError>>,
) -> (SessionId, Vec<BackendEvent>) {
    let call = peer.expect("session/prompt").await;
    let mut turn = submitted.await.unwrap().unwrap();
    peer.end_turn(&call, "end_turn").await;
    let events = until(&mut turn, ended).await;
    (turn.session.unwrap(), events)
}

#[tokio::test]
async fn a_changed_folder_opens_the_session_again_in_the_new_one() {
    let mut rig = rig();
    let folder = tempfile::tempdir().unwrap();
    let first = rig.submit(request("one", None, rig.folder.path()));
    let mut peer = rig.launches.next().await;
    peer.start_agent(true).await;
    peer.new_session("s1").await;
    next_turn(&mut peer, first).await;

    let moved = rig.submit(request("two", Some("s1"), folder.path()));
    let load = peer.expect("session/load").await;
    assert_eq!(
        load["params"],
        json!({ "sessionId": "s1", "cwd": folder.path(), "mcpServers": [] })
    );
    peer.say("s1", "played back").await;
    peer.reply(
        &load,
        json!({ "configOptions": options("opencode/big-pickle") }),
    )
    .await;
    let (session, events) = next_turn(&mut peer, moved).await;
    assert_eq!(session, SessionId::new("s1"));
    assert_eq!(text(&events), "");
    assert!(!events.contains(&BackendEvent::StartedFresh));

    let same = rig.submit(request("three", Some("s1"), folder.path()));
    next_turn(&mut peer, same).await;
}

#[tokio::test]
async fn a_changed_folder_starts_fresh_with_an_agent_that_cannot_load() {
    let mut rig = rig();
    let folder = tempfile::tempdir().unwrap();
    let first = rig.submit(request("one", None, rig.folder.path()));
    let mut peer = rig.launches.next().await;
    peer.start_agent(false).await;
    peer.new_session("s1").await;
    next_turn(&mut peer, first).await;

    let moved = rig.submit(request("two", Some("s1"), folder.path()));
    let call = peer.new_session("s2").await;
    assert_eq!(call["params"]["cwd"], json!(folder.path()));
    let (session, events) = next_turn(&mut peer, moved).await;
    assert_eq!(session, SessionId::new("s2"));
    assert_eq!(events[0], BackendEvent::StartedFresh);
}

/// Answers the option set next, checking which it is, with `model` as the session's model.
async fn option_set(peer: &mut Peer, id: &str, value: &str, model: &str, effort: &str) {
    let call = peer.expect("session/set_config_option").await;
    assert_eq!(
        call["params"],
        json!({ "sessionId": "s1", "configId": id, "value": value })
    );
    let mut options = options(model);
    options[1]["currentValue"] = json!(effort);
    peer.reply(&call, json!({ "configOptions": options })).await;
}

#[tokio::test]
async fn an_option_the_bot_no_longer_chooses_goes_back_to_what_a_new_session_had() {
    let (pickle, seaglass) = ("opencode/big-pickle", "opencode/seaglass-alpha-free");
    let mut rig = rig();
    let both = [("effort", "high"), ("model", seaglass)];
    let first = rig.submit(choosing("one", None, rig.folder.path(), &both));
    let mut peer = rig.launches.next().await;
    peer.start_agent(true).await;
    peer.new_session("s1").await;
    option_set(&mut peer, "effort", "high", pickle, "high").await;
    option_set(&mut peer, "model", seaglass, seaglass, "high").await;
    next_turn(&mut peer, first).await;

    let effort_only = rig.submit(choosing("two", Some("s1"), rig.folder.path(), &both[..1]));
    option_set(&mut peer, "model", pickle, pickle, "high").await;
    next_turn(&mut peer, effort_only).await;

    let neither = rig.submit(request("three", Some("s1"), rig.folder.path()));
    option_set(&mut peer, "effort", "default", pickle, "default").await;
    next_turn(&mut peer, neither).await;

    let settled = rig.submit(request("four", Some("s1"), rig.folder.path()));
    next_turn(&mut peer, settled).await;
}

#[tokio::test]
async fn an_option_whose_first_value_is_not_known_is_left_alone() {
    let mut rig = rig();
    let choice = [("effort", "high")];
    let first = rig.submit(choosing("one", Some("s1"), rig.folder.path(), &choice));
    let mut peer = rig.launches.next().await;
    peer.start_agent(true).await;
    let model = "opencode/big-pickle";
    let load = peer.expect("session/load").await;
    peer.reply(&load, json!({ "configOptions": options(model) }))
        .await;
    option_set(&mut peer, "effort", "high", model, "high").await;
    next_turn(&mut peer, first).await;

    let neither = rig.submit(request("two", Some("s1"), rig.folder.path()));
    next_turn(&mut peer, neither).await;
}

#[tokio::test]
async fn a_request_id_is_not_used_again_once_the_agent_restarts() {
    let mut rig = rig();
    let ask = json!({ "jsonrpc": "2.0", "id": 0, "method": "session/request_permission",
        "params": { "sessionId": "s1", "toolCall": { "toolCallId": "t1" },
            "options": [{ "optionId": "yes", "kind": "allow_once", "name": "Yes" }] } });
    let mut ids = Vec::new();
    for session in [None, Some("s1")] {
        let submitted = rig.submit(request("go", session, rig.folder.path()));
        let mut peer = rig.launches.next().await;
        peer.start_agent(true).await;
        if session.is_none() {
            peer.new_session("s1").await;
        } else {
            let load = peer.expect("session/load").await;
            peer.reply(&load, json!({})).await;
        }
        peer.expect("session/prompt").await;
        let mut turn = submitted.await.unwrap().unwrap();
        peer.send(ask.clone()).await;
        let events = until(&mut turn, |event| {
            matches!(event, BackendEvent::RequestOpened { .. })
        })
        .await;
        let Some(BackendEvent::RequestOpened { id, .. }) = events.last().cloned() else {
            unreachable!()
        };
        rig.backend
            .answer(&turn.id, &id, Answer::AllowOnce)
            .await
            .unwrap();
        assert_eq!(peer.recv().await["id"], 0);
        ids.push(id);
        peer.die();
        until(&mut turn, ended).await;
    }
    assert_ne!(ids[0], ids[1]);
}

#[tokio::test]
async fn stopping_the_agent_for_good_ends_one_that_is_still_starting() {
    let mut rig = rig();
    let submitted = rig.submit(request("hello", None, rig.folder.path()));
    let mut peer = rig.launches.next().await;
    peer.expect("initialize").await;
    tokio::time::timeout(Duration::from_secs(1), rig.backend.shutdown())
        .await
        .expect("it doesn't wait for the agent to start");
    assert!(peer.ended().await);
    let refused = submitted.await.unwrap().err();
    assert_eq!(refused, Some(BackendError::Dropped));
    let again = rig.submit(request("hello", None, rig.folder.path()));
    assert_eq!(again.await.unwrap().err(), Some(BackendError::Dropped));
    assert!(!rig.launches.any(), "nothing starts it again");
}

#[tokio::test]
async fn a_request_no_conversation_shows_is_cancelled_and_others_are_refused() {
    let mut rig = rig();
    let submitted = rig.submit(request("hello", None, rig.folder.path()));
    let mut peer = rig.launches.next().await;
    peer.start_agent(true).await;
    peer.new_session("s1").await;
    peer.expect("session/prompt").await;
    let _turn = submitted.await.unwrap().unwrap();
    peer.send(
        json!({ "jsonrpc": "2.0", "id": 40, "method": "session/request_permission",
        "params": { "sessionId": "elsewhere", "toolCall": { "toolCallId": "t" },
            "options": [{ "optionId": "once", "kind": "allow_once", "name": "Allow once" }] } }),
    )
    .await;
    let answer = peer.recv().await;
    assert_eq!(answer["id"], 40);
    assert_eq!(
        answer["result"],
        json!({ "outcome": { "outcome": "cancelled" } })
    );
    peer.send(
        json!({ "jsonrpc": "2.0", "id": 41, "method": "fs/read_text_file",
        "params": { "sessionId": "s1", "path": "/etc/hostname" } }),
    )
    .await;
    let answer = peer.recv().await;
    assert_eq!(answer["id"], 41);
    assert_eq!(answer["error"]["code"], -32601);
}

#[tokio::test]
async fn stopping_answers_a_waiting_request_as_cancelled_before_it_cancels_the_turn() {
    let mut rig = rig();
    let submitted = rig.submit(request("hello", None, rig.folder.path()));
    let mut peer = rig.launches.next().await;
    peer.start_agent(true).await;
    peer.new_session("s1").await;
    let call = peer.expect("session/prompt").await;
    let mut turn = submitted.await.unwrap().unwrap();
    peer.send(
        json!({ "jsonrpc": "2.0", "id": 7, "method": "session/request_permission",
        "params": { "sessionId": "s1",
            "toolCall": { "toolCallId": "t1", "kind": "execute", "title": "rm -rf build",
                "rawInput": { "command": "rm -rf build" } },
            "options": [{ "optionId": "yes", "kind": "allow_once", "name": "Yes" },
                        { "optionId": "never", "kind": "reject_always", "name": "Never" }] } }),
    )
    .await;
    let events = until(&mut turn, |event| {
        matches!(event, BackendEvent::RequestOpened { .. })
    })
    .await;
    // Only what the agent offered: no plain deny here, but its always-refuse.
    assert!(matches!(
        events.last(),
        Some(BackendEvent::RequestOpened { choices, .. }) if *choices == ["once", "deny_always"]
    ));
    rig.backend.stop(&turn.id).await.unwrap();
    let answer = peer.recv().await;
    assert_eq!(answer["id"], 7);
    assert_eq!(
        answer["result"],
        json!({ "outcome": { "outcome": "cancelled" } })
    );
    peer.expect("session/cancel").await;
    peer.end_turn(&call, "cancelled").await;
    let events = until(&mut turn, ended).await;
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::RequestClosed {
            outcome: RequestOutcome::Withdrawn,
            ..
        }
    )));
    assert_eq!(
        events.last(),
        Some(&BackendEvent::TurnEnded {
            reason: EndReason::Stopped
        })
    );
}

#[tokio::test]
async fn a_turn_the_agent_never_ends_after_a_stop_is_ended_with_the_agent() {
    let mut rig = rig();
    let submitted = rig.submit(request("hello", None, rig.folder.path()));
    let mut peer = rig.launches.next().await;
    peer.start_agent(true).await;
    peer.new_session("s1").await;
    peer.expect("session/prompt").await;
    let mut turn = submitted.await.unwrap().unwrap();
    rig.backend.stop(&turn.id).await.unwrap();
    peer.expect("session/cancel").await;
    let events = until(&mut turn, ended).await;
    assert_eq!(
        events.last(),
        Some(&BackendEvent::TurnEnded {
            reason: EndReason::Stopped
        })
    );
    // The next message starts the agent again.
    let again = rig.submit(request("hi", Some("s1"), rig.folder.path()));
    let mut peer = rig.launches.next().await;
    peer.start_agent(true).await;
    peer.expect("session/load").await;
    drop(again);
}

#[tokio::test]
async fn a_line_past_the_limit_stops_the_agent() {
    let mut rig = rig();
    let submitted = rig.submit(request("hello", None, rig.folder.path()));
    let mut peer = rig.launches.next().await;
    peer.start_agent(true).await;
    peer.new_session("s1").await;
    peer.expect("session/prompt").await;
    let mut turn = submitted.await.unwrap().unwrap();
    let mut long = vec![b'x'; MAX_LINE_BYTES + 10];
    long.push(b'\n');
    peer.send_raw(&long).await;
    let events = until(&mut turn, ended).await;
    assert!(matches!(
        events.last(),
        Some(BackendEvent::Error { message, .. }) if message.starts_with("opencode sent more at once")
    ));
}

#[tokio::test]
async fn options_read_from_a_session_lay_out_each_select() {
    let read = read_options(&json!({ "configOptions": options("opencode/big-pickle") }));
    assert_eq!(read.len(), 3);
    assert_eq!(read[0].id, "model");
    assert_eq!(read[0].category.as_deref(), Some("model"));
    assert_eq!(read[0].current, "opencode/big-pickle");
    assert_eq!(read[0].choices[1].name, "opencode/Seaglass Alpha Free");
    let grouped = read_options(&json!({ "configOptions": [
        { "id": "model", "name": "Model", "type": "select", "currentValue": "a",
          "options": [{ "group": "g", "name": "Group", "options": [{ "value": "a", "name": "A" }] }] },
        { "id": "fast", "name": "Fast", "type": "boolean", "currentValue": true }
    ] }));
    assert_eq!(grouped.len(), 1);
    assert_eq!(
        grouped[0].choices,
        [AgentChoice {
            value: "a".into(),
            name: "A".into()
        }]
    );
}

#[tokio::test]
async fn the_agent_starts_with_its_fixed_arguments_and_its_folder_first_on_path() {
    use crate::adapters::local::transport::{Locate, ProcessLauncher};
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let seen = dir.path().join("seen");
    let program = dir.path().join("fake-agent");
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$*\" > '{seen}'\nprintf '%s\\n' \"$PATH\" >> '{seen}'\nread line\nprintf '%s\\n' '{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{{\"protocolVersion\":1,\"agentInfo\":{{\"name\":\"fake\",\"version\":\"1.2.3\"}}}}}}'\nread line\n",
        seen = seen.display()
    );
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let launcher = ProcessLauncher::new(
        Locate::Given {
            path: program.to_str().unwrap().to_owned(),
            name: String::new(),
        },
        vec!["acp".into(), "--flag".into()],
        "fake",
        "not found",
    );
    let backend = AcpBackend::new(AcpConfig {
        launcher: Arc::new(launcher),
        name: "fake".into(),
        agent: None,
        call_timeout: Duration::from_secs(5),
        stop_grace: Duration::from_secs(1),
        on_change: Arc::new(|| {}),
    });
    let probe = backend.probe().await.unwrap();
    assert_eq!(probe.version.as_deref(), Some("1.2.3"));
    backend.shutdown().await;
    let seen = std::fs::read_to_string(&seen).unwrap();
    let mut lines = seen.lines();
    assert_eq!(lines.next(), Some("acp --flag"));
    assert!(
        lines
            .next()
            .unwrap()
            .starts_with(dir.path().to_str().unwrap())
    );
}

/// Reads the options with an agent that offers `sessions`, and returns the call that let go
/// of the session when one is `expected`.
async fn options_read_with(sessions: Value, expected: bool) -> Option<Value> {
    let mut rig = rig();
    let backend = rig.backend.clone();
    let folder = rig.folder.path().to_path_buf();
    let status = tokio::spawn(async move { backend.status(&folder).await });
    let mut peer = rig.launches.next().await;
    let call = peer.expect("initialize").await;
    peer.reply(
        &call,
        json!({
            "protocolVersion": 1,
            "agentCapabilities": { "loadSession": true, "sessionCapabilities": sessions },
            "authMethods": [],
            "agentInfo": { "name": "OpenCode", "version": "2.3.2" },
        }),
    )
    .await;
    peer.new_session("ses_options").await;
    let mut discarded = None;
    if expected {
        let call = peer.recv().await;
        peer.reply(&call, json!({})).await;
        discarded = Some(call);
    } else {
        assert!(peer.quiet().await, "nothing more was sent");
    }
    let (found, options) = status.await.unwrap().unwrap();
    assert_eq!(found.signed_in, Some(true));
    assert_eq!(options.len(), 3);
    discarded
}

#[tokio::test]
async fn the_session_that_read_the_options_is_removed_or_closed_when_the_agent_can() {
    let deleted = options_read_with(json!({ "delete": {}, "close": {} }), true)
        .await
        .expect("the session was let go of");
    assert_eq!(deleted["method"], "session/delete");
    assert_eq!(deleted["params"], json!({ "sessionId": "ses_options" }));

    let closed = options_read_with(json!({ "close": {} }), true)
        .await
        .expect("the session was let go of");
    assert_eq!(closed["method"], "session/close");
    assert_eq!(closed["params"], json!({ "sessionId": "ses_options" }));

    assert_eq!(options_read_with(json!({}), false).await, None);
    assert_eq!(
        options_read_with(json!({ "delete": null }), false).await,
        None
    );
}
