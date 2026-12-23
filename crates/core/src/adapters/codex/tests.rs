//! The Codex adapter, driven through an app server in memory. The recorded exchange in
//! `samples.jsonl` is replayed line by line where it covers a case.

use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use futures_util::StreamExt;
use serde_json::json;

use super::memory::{Launches, MemoryLauncher, Peer};
use super::turn::{DIED, TOO_LONG};
use super::*;
use crate::adapters::http::MAX_LINE_BYTES;
use crate::adapters::local::{FOLDER_MISSING, FOLDER_NOT_ABSOLUTE, NOT_A_FOLDER};
use crate::event::{BackendEvent, EndReason, RequestKind, Usage};
use crate::ids::ToolCallId;

const SAMPLES: &str = include_str!("samples.jsonl");
const THREAD: &str = "01a2265a-7846-7852-923a-01fce1556be4";

type Item = Result<Envelope, BackendError>;

/// One recorded line: whether Mosspit sent it, and the message.
fn sample(number: usize) -> (bool, Value) {
    let line = SAMPLES
        .lines()
        .nth(number - 1)
        .expect("the line is recorded");
    let (direction, message) = line.split_at(2);
    (
        direction.starts_with('>'),
        serde_json::from_str(message).unwrap(),
    )
}

/// Plays the recording against Mosspit. Each call Mosspit made is awaited and checked for its
/// method, each line Codex sent is sent, an answer carrying the id of Mosspit's call.
struct Replay {
    peer: Peer,
    calls: HashMap<i64, Value>,
}

impl Replay {
    fn new(peer: Peer) -> Self {
        Self {
            peer,
            calls: HashMap::new(),
        }
    }

    async fn play(&mut self, lines: RangeInclusive<usize>) {
        for number in lines {
            let (sent, message) = sample(number);
            match (sent, message.get("method").and_then(Value::as_str)) {
                (true, Some(method)) => {
                    let call = self.peer.expect(method).await;
                    if let Some(id) = message.get("id").and_then(Value::as_i64) {
                        self.calls.insert(id, call);
                    }
                }
                (true, None) => assert_eq!(self.peer.recv().await, message, "line {number}"),
                (false, None) => {
                    let id = message["id"].as_i64().unwrap();
                    let mut answer = message.clone();
                    answer["id"] = self.calls[&id]["id"].clone();
                    self.peer.send(answer).await;
                }
                (false, Some(_)) => self.peer.send(message).await,
            }
        }
    }

    /// The call Mosspit made for the recorded call with this id.
    fn call(&self, id: i64) -> &Value {
        &self.calls[&id]
    }
}

struct Rig {
    backend: Arc<CodexBackend>,
    launches: Launches,
    changes: Arc<AtomicUsize>,
    folder: tempfile::TempDir,
}

fn rig() -> Rig {
    let (launcher, launches) = MemoryLauncher::new();
    let changes = Arc::new(AtomicUsize::new(0));
    let counted = changes.clone();
    let backend = Arc::new(CodexBackend::new(CodexConfig {
        launcher,
        call_timeout: Duration::from_secs(2),
        on_change: Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        }),
    }));
    Rig {
        backend,
        launches,
        changes,
        folder: tempfile::tempdir().unwrap(),
    }
}

fn run_in(folder: &Path, access: Access) -> CodexRun {
    CodexRun {
        folder: folder.to_path_buf(),
        access,
        effort: None,
        keep: true,
    }
}

fn request(text: &str, run: CodexRun) -> TurnRequest {
    let mut request = TurnRequest::new(text);
    request.codex = Some(run);
    request
}

fn reed(rig: &Rig) -> TurnRequest {
    let mut request = request(
        "Say hello in five words.",
        CodexRun {
            keep: false,
            ..run_in(rig.folder.path(), Access::Read)
        },
    );
    request.instructions = Some("Your name is Reed. Reply briefly.".into());
    request
}

fn submit(rig: &Rig, request: TurnRequest) -> tokio::task::JoinHandle<Result<Turn, BackendError>> {
    let backend = rig.backend.clone();
    tokio::spawn(async move { backend.submit(request).await })
}

async fn collect(turn: &mut Turn) -> Vec<BackendEvent> {
    let mut events = Vec::new();
    while let Some(item) = turn.events.next().await {
        events.push(item.expect("the turn reads").event);
    }
    events
}

/// The next `count` events.
async fn take(turn: &mut Turn, count: usize) -> Vec<BackendEvent> {
    let mut events = Vec::new();
    for _ in 0..count {
        let item: Item = tokio::time::timeout(Duration::from_secs(5), turn.events.next())
            .await
            .expect("an event in time")
            .expect("the turn goes on");
        events.push(item.unwrap().event);
    }
    events
}

fn text(delta: &str) -> BackendEvent {
    BackendEvent::Text {
        delta: delta.into(),
    }
}

fn texts(deltas: &[&str]) -> Vec<BackendEvent> {
    deltas.iter().map(|delta| text(delta)).collect()
}

fn usage(input: u64, output: u64, reasoning: u64, cached: u64) -> BackendEvent {
    BackendEvent::Usage(Usage {
        input_tokens: Some(input),
        output_tokens: Some(output),
        reasoning_tokens: Some(reasoning),
        cached_input_tokens: Some(cached),
    })
}

fn completed() -> BackendEvent {
    BackendEvent::TurnEnded {
        reason: EndReason::Completed,
    }
}

/// Starts the app server and a thread as the recording does, and returns the replay.
async fn started(
    rig: &mut Rig,
    request: TurnRequest,
) -> (Replay, tokio::task::JoinHandle<Result<Turn, BackendError>>) {
    let task = submit(rig, request);
    let mut replay = Replay::new(rig.launches.next().await);
    replay.play(1..=4).await;
    replay.play(12..=13).await;
    (replay, task)
}

// Start-up and the account

#[tokio::test]
async fn start_up_initializes_and_says_it_is_ready() {
    let mut rig = rig();
    let backend = rig.backend.clone();
    let status = tokio::spawn(async move { backend.status().await });
    let mut peer = rig.launches.next().await;
    let init = peer.expect("initialize").await;
    assert_eq!(init["params"]["clientInfo"]["name"], "mosspit");
    assert_eq!(init["params"]["clientInfo"]["title"], "Mosspit");
    let mut replay = Replay::new(peer);
    replay.calls.insert(1, init);
    replay.play(2..=7).await;
    let read = replay.peer.expect("account/rateLimits/read").await;
    replay.calls.insert(4, read);
    replay.play(11..=11).await;
    let status = status.await.unwrap().unwrap();
    assert_eq!(
        status,
        CodexStatus {
            found: true,
            version: Some("0.167.0".into()),
            signed_in: true,
            plan: Some("ChatGPT Plus".into()),
            signing_in: false,
            usage: vec![
                UsageWindow {
                    label: "5-hour limit".into(),
                    used_percent: 0,
                    resets_at_ms: Some(1_795_957_792_000),
                },
                UsageWindow {
                    label: "weekly limit".into(),
                    used_percent: 1,
                    resets_at_ms: Some(1_796_371_831_000),
                },
            ],
        }
    );
}

#[tokio::test]
async fn a_signed_out_account_reads_no_usage() {
    let mut rig = rig();
    let backend = rig.backend.clone();
    let status = tokio::spawn(async move { backend.status().await });
    let mut peer = rig.launches.next().await;
    peer.start().await;
    let read = peer.expect("account/read").await;
    peer.reply(
        &read,
        json!({ "account": null, "requiresOpenaiAuth": true }),
    )
    .await;
    let status = status.await.unwrap().unwrap();
    assert!(status.found);
    assert!(!status.signed_in);
    assert_eq!(status.plan, None);
    assert!(status.usage.is_empty());
    assert!(
        peer.quiet().await,
        "nothing more is asked of a signed-out account"
    );
}

#[tokio::test]
async fn codex_not_found_is_said_and_nothing_starts() {
    let (launcher, mut launches) = MemoryLauncher::new();
    launcher.set_found(false);
    let backend = CodexBackend::new(CodexConfig {
        launcher,
        call_timeout: Duration::from_secs(2),
        on_change: Arc::new(|| {}),
    });
    let status = backend.status().await.unwrap();
    assert!(!status.found);
    assert!(!status.signed_in);
    let folder = tempfile::tempdir().unwrap();
    let error = backend
        .submit(request("hello", run_in(folder.path(), Access::Read)))
        .await
        .err()
        .unwrap();
    assert_eq!(error, BackendError::InvalidRequest(NOT_FOUND.into()));
    assert!(!launches.any());
}

#[tokio::test]
async fn signing_in_opens_a_page_and_moves_on_when_it_completes() {
    let mut rig = rig();
    let backend = rig.backend.clone();
    let sign_in = tokio::spawn(async move { backend.sign_in().await });
    let mut peer = rig.launches.next().await;
    peer.start().await;
    let start = peer.expect("account/login/start").await;
    assert_eq!(start["params"], json!({ "type": "chatgpt" }));
    peer.reply(
        &start,
        json!({ "type": "chatgpt", "authUrl": "https://auth.example.com/sign-in", "loginId": "login-1" }),
    )
    .await;
    assert_eq!(
        sign_in.await.unwrap().unwrap(),
        "https://auth.example.com/sign-in"
    );
    assert!(rig.backend.known().signing_in);

    let before = rig.changes.load(Ordering::SeqCst);
    peer.notify(
        "account/login/completed",
        json!({ "loginId": "login-1", "success": true, "error": null }),
    )
    .await;
    peer.notify(
        "account/updated",
        json!({ "authMode": "chatgpt", "planType": "pro" }),
    )
    .await;
    tokio::time::timeout(Duration::from_secs(2), async {
        while rig.changes.load(Ordering::SeqCst) < before + 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the change is told");
    let known = rig.backend.known();
    assert!(!known.signing_in);
    assert!(known.signed_in);
    assert_eq!(known.plan, Some("ChatGPT Pro".into()));
}

#[tokio::test]
async fn a_sign_in_can_be_cancelled() {
    let mut rig = rig();
    let backend = rig.backend.clone();
    let sign_in = tokio::spawn(async move { backend.sign_in().await });
    let mut peer = rig.launches.next().await;
    peer.start().await;
    let start = peer.expect("account/login/start").await;
    peer.reply(
        &start,
        json!({ "type": "chatgpt", "authUrl": "https://auth.example.com/x", "loginId": "login-2" }),
    )
    .await;
    sign_in.await.unwrap().unwrap();

    let backend = rig.backend.clone();
    let cancel = tokio::spawn(async move { backend.cancel_sign_in().await });
    let call = peer.expect("account/login/cancel").await;
    assert_eq!(call["params"], json!({ "loginId": "login-2" }));
    peer.reply(&call, json!({ "status": "canceled" })).await;
    cancel.await.unwrap().unwrap();
    assert!(!rig.backend.known().signing_in);
}

#[tokio::test]
async fn a_sign_in_page_that_is_not_https_is_refused() {
    let mut rig = rig();
    let backend = rig.backend.clone();
    let sign_in = tokio::spawn(async move { backend.sign_in().await });
    let mut peer = rig.launches.next().await;
    peer.start().await;
    let start = peer.expect("account/login/start").await;
    peer.reply(
        &start,
        json!({ "type": "chatgpt", "authUrl": "file:///etc/passwd", "loginId": "x" }),
    )
    .await;
    assert!(sign_in.await.unwrap().is_err());
    assert!(!rig.backend.known().signing_in);
}

#[tokio::test]
async fn models_come_default_first_without_hidden_ones() {
    let mut rig = rig();
    let backend = rig.backend.clone();
    let models = tokio::spawn(async move { backend.models().await });
    let mut replay = Replay::new(rig.launches.next().await);
    replay.play(1..=4).await;
    let list = replay.peer.expect("model/list").await;
    let mut page = sample(9).1["result"].clone();
    page["data"].as_array_mut().unwrap().reverse();
    page["data"][0]["hidden"] = json!(true);
    page["nextCursor"] = json!("page-2");
    replay.peer.reply(&list, page).await;
    let next = replay.peer.expect("model/list").await;
    assert_eq!(next["params"], json!({ "cursor": "page-2" }));
    replay
        .peer
        .reply(
            &next,
            json!({ "data": [{ "id": "extra", "displayName": "", "hidden": false, "isDefault": false,
                "supportedReasoningEfforts": [], "defaultReasoningEffort": "low", "inputModalities": ["text"] }],
                "nextCursor": null }),
        )
        .await;
    let models = models.await.unwrap().unwrap();
    assert_eq!(models[0].id, "gpt-6.2-sol");
    assert_eq!(models[0].name, "GPT-6.2-Sol");
    assert_eq!(models[0].default_effort.as_deref(), Some("low"));
    assert_eq!(
        models[0].efforts,
        ["low", "medium", "high", "xhigh", "max", "ultra"].map(String::from)
    );
    assert!(models[0].images);
    assert!(
        !models.iter().any(|model| model.id == "gpt-5.6-luna"),
        "hidden ones are left out"
    );
    let extra = models.iter().find(|model| model.id == "extra").unwrap();
    assert_eq!(extra.name, "extra");
    assert!(!extra.images);
}

// Turns

#[tokio::test]
async fn the_recorded_plain_turn_maps_exactly() {
    let mut rig = rig();
    let request = reed(&rig);
    let (mut replay, task) = started(&mut rig, request).await;
    let start = replay.call(5).clone();
    assert_eq!(start["params"]["sandbox"], "read-only");
    assert_eq!(start["params"]["approvalPolicy"], "untrusted");
    assert_eq!(start["params"]["ephemeral"], true);
    assert_eq!(
        start["params"]["developerInstructions"],
        "Your name is Reed. Reply briefly."
    );
    assert_eq!(start["params"]["cwd"], json!(rig.folder.path()));
    replay.play(14..=14).await;
    let turn_call = replay.call(6).clone();
    assert_eq!(turn_call["params"]["threadId"], THREAD);
    assert_eq!(
        turn_call["params"]["input"],
        json!([{ "type": "text", "text": "Say hello in five words." }])
    );
    replay.play(15..=43).await;
    let mut turn = task.await.unwrap().unwrap();
    assert_eq!(turn.id.as_str(), "01a2265a-7887-7622-9600-4b835e912111");
    assert_eq!(turn.session.as_ref().unwrap().as_str(), THREAD);
    let mut expected = texts(&[
        "Hello", ",", " I", "’m", " Reed", ".", " Welcome", " aboard", "!",
    ]);
    expected.push(usage(18_859, 46, 31, 7_168));
    expected.push(completed());
    assert_eq!(collect(&mut turn).await, expected);
}

#[tokio::test]
async fn the_recorded_command_turn_asks_and_is_allowed_once() {
    let mut rig = rig();
    let request = reed(&rig);
    let (mut replay, task) = started(&mut rig, request).await;
    replay.play(14..=43).await;
    let mut first = task.await.unwrap().unwrap();
    collect(&mut first).await;

    let task = submit(&rig, request_for_command(&rig));
    replay.play(44..=61).await;
    let mut turn = task.await.unwrap().unwrap();
    let mut expected = texts(&["I", "’ll", " check", " the", " current", " folder", ".\n"]);
    expected.push(BackendEvent::ToolStarted {
        id: ToolCallId::new("exec-f7b9d81d-b0cc-4c10-abe9-ced5f2740791"),
        name: "shell".into(),
        input: "ls -la".into(),
    });
    expected.push(BackendEvent::RequestOpened {
        id: RequestId::new("codex-01a2265a-9114-7442-8a7f-fae249346be5-0"),
        kind: RequestKind::Approval,
        summary: "wants to run a command in /tmp/mosspit-test/work.".into(),
        command: Some("/bin/bash -lc 'ls -la'".into()),
        choices: vec!["once".into(), "deny".into()],
        flagged: false,
    });
    assert_eq!(take(&mut turn, expected.len()).await, expected);

    rig.backend
        .answer(
            &turn.id,
            &RequestId::new("codex-01a2265a-9114-7442-8a7f-fae249346be5-0"),
            Answer::AllowOnce,
        )
        .await
        .unwrap();
    replay.play(62..=90).await;
    let mut expected = vec![
        BackendEvent::RequestClosed {
            id: RequestId::new("codex-01a2265a-9114-7442-8a7f-fae249346be5-0"),
            outcome: RequestOutcome::Allowed,
        },
        BackendEvent::ToolProgress {
            id: ToolCallId::new("exec-f7b9d81d-b0cc-4c10-abe9-ced5f2740791"),
            output: "total 4\ndrwxr-xr-x. 2 me me  60 Nov 29 19:09 .\ndrwxr-xr-x. 4 me me 160 Nov 29 19:09 ..\n-rw-r--r--. 1 me me  27 Nov 29 19:09 notes.txt".into(),
        },
        BackendEvent::ToolFinished {
            id: ToolCallId::new("exec-f7b9d81d-b0cc-4c10-abe9-ced5f2740791"),
            ok: true,
            summary: "exit 0".into(),
        },
    ];
    expected.extend(texts(&[
        "The",
        " current",
        " folder",
        " contains",
        " one",
        " file",
        ",",
        " `",
        "notes",
        ".txt",
        "`,",
        " which",
        " is",
        " ",
        "27",
        " bytes",
        ".",
    ]));
    expected.push(usage(18_933 + 19_088, 49 + 21, 0, 18_688 + 18_816));
    expected.push(completed());
    assert_eq!(collect(&mut turn).await, expected);
}

fn request_for_command(rig: &Rig) -> TurnRequest {
    let mut request = reed(rig);
    request.session = Some(SessionId::new(THREAD));
    request.text =
        "Run the command `ls -la` in the current folder and tell me in one sentence what is there."
            .into();
    request
}

#[tokio::test]
async fn the_recorded_steer_lands_in_the_same_turn() {
    let mut rig = rig();
    let request = reed(&rig);
    let (mut replay, task) = started(&mut rig, request).await;
    replay.play(14..=43).await;
    collect(&mut task.await.unwrap().unwrap()).await;

    let mut request = reed(&rig);
    request.session = Some(SessionId::new(THREAD));
    request.text = "Count from 1 to 40, one number per line, nothing else.".into();
    let task = submit(&rig, request);
    replay.play(91..=111).await;
    let mut turn = task.await.unwrap().unwrap();
    let counted = texts(&[
        "1", "\n", "2", "\n", "3", "\n", "4", "\n", "5", "\n", "6", "\n", "7", "\n",
    ]);
    assert_eq!(take(&mut turn, counted.len()).await, counted);

    let backend = rig.backend.clone();
    let id = turn.id.clone();
    let steer = tokio::spawn(async move {
        backend
            .steer(
                &id,
                "Stop counting now and reply with only the word walnut.",
            )
            .await
    });
    replay.play(112..=112).await;
    let call = replay.call(9).clone();
    assert_eq!(call["params"]["expectedTurnId"], turn.id.as_str());
    assert_eq!(call["params"]["threadId"], THREAD);
    replay.play(113..=125).await;
    steer.await.unwrap().unwrap();
    let mut expected = vec![BackendEvent::Read];
    expected.extend(texts(&["wal", "nut"]));
    expected.push(BackendEvent::Settled {
        output: Some("walnut".into()),
        unread: None,
    });
    expected.push(usage(19_131 + 19_146, 17 + 6, 0, 7_168 + 18_944));
    expected.push(completed());
    assert_eq!(collect(&mut turn).await, expected);
}

/// A turn begun on a thread the app server already has, with its first messages played.
async fn turn_on(rig: &mut Rig, access: Access) -> (Peer, Turn) {
    let task = submit(rig, request("Go on.", run_in(rig.folder.path(), access)));
    let mut peer = rig.launches.next().await;
    peer.start().await;
    let start = peer.expect("thread/start").await;
    peer.reply(&start, json!({ "thread": { "id": "thread-1" } }))
        .await;
    let turn = peer.expect("turn/start").await;
    peer.reply(
        &turn,
        json!({ "turn": { "id": "turn-1", "status": "inProgress", "items": [] } }),
    )
    .await;
    (peer, task.await.unwrap().unwrap())
}

fn item(kind: &str, extra: Value) -> Value {
    let mut item = json!({ "type": kind, "id": format!("{kind}-1") });
    for (key, value) in extra.as_object().unwrap() {
        item[key] = value.clone();
    }
    item
}

async fn started_item(peer: &mut Peer, item: Value) {
    peer.notify(
        "item/started",
        json!({ "threadId": "thread-1", "turnId": "turn-1", "item": item }),
    )
    .await;
}

async fn completed_item(peer: &mut Peer, item: Value) {
    peer.notify(
        "item/completed",
        json!({ "threadId": "thread-1", "turnId": "turn-1", "item": item }),
    )
    .await;
}

async fn end_turn(peer: &mut Peer, status: &str, error: Value) {
    peer.notify(
        "turn/completed",
        json!({ "threadId": "thread-1", "turn": { "id": "turn-1", "status": status, "error": error, "items": [] } }),
    )
    .await;
}

#[tokio::test]
async fn reasoning_summaries_are_reasoning() {
    let mut rig = rig();
    let (mut peer, mut turn) = turn_on(&mut rig, Access::Read).await;
    let params = |delta: &str, index: i64| json!({ "threadId": "thread-1", "turnId": "turn-1", "itemId": "rs-1", "delta": delta, "summaryIndex": index });
    peer.notify("item/reasoning/summaryTextDelta", params("Looking at", 0))
        .await;
    peer.notify("item/reasoning/summaryTextDelta", params(" the folder.", 0))
        .await;
    peer.notify("item/reasoning/summaryPartAdded", params("", 1))
        .await;
    peer.notify(
        "item/reasoning/summaryTextDelta",
        params("Then the notes.", 1),
    )
    .await;
    completed_item(&mut peer, json!({ "type": "reasoning", "id": "rs-1", "summary": ["Looking at the folder.", "Then the notes."], "content": [] })).await;
    completed_item(
        &mut peer,
        json!({ "type": "reasoning", "id": "rs-2", "summary": ["Unstreamed."], "content": [] }),
    )
    .await;
    completed_item(
        &mut peer,
        json!({ "type": "agentMessage", "id": "m-1", "text": "Done.", "phase": "final_answer" }),
    )
    .await;
    end_turn(&mut peer, "completed", Value::Null).await;
    let reasoning = |delta: &str| BackendEvent::Reasoning {
        delta: delta.into(),
    };
    assert_eq!(
        collect(&mut turn).await,
        vec![
            reasoning("Looking at"),
            reasoning(" the folder."),
            reasoning("\n\n"),
            reasoning("Then the notes."),
            reasoning("Unstreamed."),
            text("Done."),
            completed(),
        ]
    );
}

#[tokio::test]
async fn each_kind_of_item_is_its_own_row() {
    let mut rig = rig();
    let (mut peer, mut turn) = turn_on(&mut rig, Access::Change).await;
    let diff = "@@ -1,2 +1,3 @@\n-old\n+new\n+more\n kept\n";
    let change = json!([{ "path": "notes.txt", "kind": { "type": "update", "move_path": null }, "diff": diff }]);
    started_item(
        &mut peer,
        item(
            "fileChange",
            json!({ "changes": change, "status": "inProgress" }),
        ),
    )
    .await;
    completed_item(
        &mut peer,
        item(
            "fileChange",
            json!({ "changes": change, "status": "completed" }),
        ),
    )
    .await;
    let mcp = json!({ "server": "files", "tool": "read", "arguments": { "path": "a.md" }, "status": "inProgress" });
    started_item(&mut peer, item("mcpToolCall", mcp.clone())).await;
    let mut done = mcp.clone();
    done["status"] = json!("completed");
    done["result"] = json!({ "content": [{ "type": "text", "text": "# A" }] });
    completed_item(&mut peer, item("mcpToolCall", done)).await;
    started_item(&mut peer, item("webSearch", json!({ "query": "" }))).await;
    completed_item(
        &mut peer,
        item("webSearch", json!({ "query": "moss balls" })),
    )
    .await;
    let failing =
        json!({ "command": "/bin/bash -lc 'cargo test'", "cwd": "/w", "status": "inProgress" });
    started_item(&mut peer, item("commandExecution", failing)).await;
    peer.notify(
        "item/commandExecution/outputDelta",
        json!({ "threadId": "thread-1", "turnId": "turn-1", "itemId": "commandExecution-1", "delta": "1 failed\n" }),
    )
    .await;
    completed_item(
        &mut peer,
        item("commandExecution", json!({ "command": "/bin/bash -lc 'cargo test'", "status": "failed", "exitCode": 101, "aggregatedOutput": null })),
    )
    .await;
    completed_item(
        &mut peer,
        json!({ "type": "plan", "id": "p-1", "text": "1. Look" }),
    )
    .await;
    end_turn(&mut peer, "completed", Value::Null).await;

    let id = |kind: &str| ToolCallId::new(format!("{kind}-1"));
    assert_eq!(
        collect(&mut turn).await,
        vec![
            BackendEvent::ToolStarted {
                id: id("fileChange"),
                name: "edit".into(),
                input: "notes.txt".into()
            },
            BackendEvent::ToolProgress {
                id: id("fileChange"),
                output: format!("notes.txt\n{}", diff.trim_end())
            },
            BackendEvent::ToolFinished {
                id: id("fileChange"),
                ok: true,
                summary: "+2 \u{2212}1".into()
            },
            BackendEvent::ToolStarted {
                id: id("mcpToolCall"),
                name: "mcp_files_read".into(),
                input: "{\"path\":\"a.md\"}".into()
            },
            BackendEvent::ToolProgress {
                id: id("mcpToolCall"),
                output: "# A".into()
            },
            BackendEvent::ToolFinished {
                id: id("mcpToolCall"),
                ok: true,
                summary: String::new()
            },
            BackendEvent::ToolStarted {
                id: id("webSearch"),
                name: "search".into(),
                input: "moss balls".into()
            },
            BackendEvent::ToolFinished {
                id: id("webSearch"),
                ok: true,
                summary: String::new()
            },
            BackendEvent::ToolStarted {
                id: id("commandExecution"),
                name: "shell".into(),
                input: "cargo test".into()
            },
            BackendEvent::ToolProgress {
                id: id("commandExecution"),
                output: "1 failed".into()
            },
            BackendEvent::ToolFinished {
                id: id("commandExecution"),
                ok: false,
                summary: "exit 101".into()
            },
            completed(),
        ]
    );
}

#[test]
fn only_a_simple_shell_wrapper_is_taken_off_a_command() {
    assert_eq!(turn::shown_command("/bin/bash -lc 'ls -la'"), "ls -la");
    assert_eq!(turn::shown_command("bash -lc 'echo hi'"), "echo hi");
    assert_eq!(
        turn::shown_command("/bin/bash -lc 'echo '\\''x'\\'''"),
        "/bin/bash -lc 'echo '\\''x'\\'''"
    );
    assert_eq!(turn::shown_command("python3 run.py"), "python3 run.py");
}

/// Opens a command approval with the given choices and returns the turn.
async fn asked(rig: &mut Rig, decisions: Option<Value>) -> (Peer, Turn) {
    let (mut peer, mut turn) = turn_on(rig, Access::Read).await;
    let mut params = json!({
        "threadId": "thread-1", "turnId": "turn-1", "itemId": "exec-1", "startedAtMs": 1,
        "command": "rm -rf build", "cwd": "/work", "reason": "clean the build",
    });
    if let Some(decisions) = decisions {
        params["availableDecisions"] = decisions;
    }
    peer.send(
        json!({ "id": 7, "method": "item/commandExecution/requestApproval", "params": params }),
    )
    .await;
    let opened = take(&mut turn, 1).await;
    let BackendEvent::RequestOpened {
        summary, command, ..
    } = &opened[0]
    else {
        panic!("{opened:?}");
    };
    assert_eq!(summary, "wants to run a command in /work. Clean the build.");
    assert_eq!(command.as_deref(), Some("rm -rf build"));
    (peer, turn)
}

#[tokio::test]
async fn a_command_in_the_bots_folder_says_so_without_the_path() {
    let mut rig = rig();
    let (mut peer, mut turn) = turn_on(&mut rig, Access::Read).await;
    peer.send(
        json!({ "id": 7, "method": "item/commandExecution/requestApproval", "params": {
            "threadId": "thread-1", "turnId": "turn-1", "itemId": "exec-1", "startedAtMs": 1,
            "command": "ls", "cwd": rig.folder.path(),
        } }),
    )
    .await;
    let opened = take(&mut turn, 1).await;
    let BackendEvent::RequestOpened { summary, .. } = &opened[0] else {
        panic!("{opened:?}");
    };
    assert_eq!(summary, "wants to run a command in its folder.");
}

#[tokio::test]
async fn a_message_codex_reworded_is_still_the_oldest_one_sent() {
    let mut rig = rig();
    let (mut peer, mut turn) = turn_on(&mut rig, Access::Read).await;
    let item = |id: &str, text: &str| {
        json!({ "method": "item/started", "params": { "threadId": "thread-1", "turnId": "turn-1",
            "item": { "type": "userMessage", "id": id, "content": [{ "type": "text", "text": text }] } } })
    };
    // The message that opened the turn is no message sent into it.
    peer.send(item("u-1", "anything")).await;
    let backend = rig.backend.clone();
    let id = turn.id.clone();
    let steer = tokio::spawn(async move { backend.steer(&id, "Use  two   spaces.").await });
    let call = peer.expect("turn/steer").await;
    peer.reply(&call, json!({ "turnId": "turn-1" })).await;
    steer.await.unwrap().unwrap();
    peer.send(item("u-2", "Use two spaces.")).await;
    assert_eq!(take(&mut turn, 1).await, vec![BackendEvent::Read]);
}

#[tokio::test]
async fn a_command_approval_is_answered_each_way() {
    let all = Some(json!(["accept", "acceptForSession", "decline", "cancel"]));
    for (answer, decision, outcome) in [
        (Answer::AllowOnce, "accept", RequestOutcome::Allowed),
        (
            Answer::Text {
                value: "session".into(),
            },
            "acceptForSession",
            RequestOutcome::Allowed,
        ),
        (Answer::Deny, "decline", RequestOutcome::Denied),
    ] {
        let mut rig = rig();
        let (mut peer, mut turn) = asked(&mut rig, all.clone()).await;
        rig.backend
            .answer(&turn.id, &RequestId::new("codex-turn-1-7"), answer)
            .await
            .unwrap();
        assert_eq!(
            peer.recv().await,
            json!({ "id": 7, "result": { "decision": decision } })
        );
        peer.notify(
            "serverRequest/resolved",
            json!({ "threadId": "thread-1", "requestId": 7 }),
        )
        .await;
        let closed = take(&mut turn, 1).await;
        assert_eq!(
            closed,
            vec![BackendEvent::RequestClosed {
                id: RequestId::new("codex-turn-1-7"),
                outcome
            }]
        );
    }
}

#[tokio::test]
async fn a_denial_stops_the_turn_when_the_server_offers_no_other_way() {
    let mut rig = rig();
    let (mut peer, turn) = asked(&mut rig, Some(json!(["accept", "cancel"]))).await;
    rig.backend
        .answer(&turn.id, &RequestId::new("codex-turn-1-7"), Answer::Deny)
        .await
        .unwrap();
    assert_eq!(
        peer.recv().await,
        json!({ "id": 7, "result": { "decision": "cancel" } })
    );
}

#[tokio::test]
async fn answers_codex_does_not_offer_are_refused() {
    let mut rig = rig();
    let (mut peer, turn) = asked(&mut rig, Some(json!(["accept", "decline"]))).await;
    let id = RequestId::new("codex-turn-1-7");
    for answer in [
        Answer::AllowAlways,
        Answer::Text {
            value: "session".into(),
        },
        Answer::Text {
            value: "acceptWithExecpolicyAmendment".into(),
        },
    ] {
        let refused = rig.backend.answer(&turn.id, &id, answer.clone()).await;
        assert!(
            matches!(refused, Err(BackendError::InvalidRequest(_))),
            "{answer:?}"
        );
    }
    assert!(peer.quiet().await, "nothing is sent for a refused answer");
    let unknown = rig
        .backend
        .answer(
            &turn.id,
            &RequestId::new("codex-turn-1-99"),
            Answer::AllowOnce,
        )
        .await;
    assert!(unknown.is_err());
}

async fn files_asked(rig: &mut Rig) -> (Peer, Turn) {
    let (mut peer, mut turn) = turn_on(rig, Access::Change).await;
    let changes = json!([
        { "path": "src/a.rs", "kind": { "type": "update", "move_path": null }, "diff": "-a\n+b\n+c\n" },
        { "path": "src/new.rs", "kind": { "type": "add" }, "diff": "one\ntwo\n" },
    ]);
    started_item(
        &mut peer,
        json!({ "type": "fileChange", "id": "fc-1", "changes": changes, "status": "inProgress" }),
    )
    .await;
    let params =
        json!({ "threadId": "thread-1", "turnId": "turn-1", "itemId": "fc-1", "startedAtMs": 1 });
    peer.send(
        json!({ "id": "req-3", "method": "item/fileChange/requestApproval", "params": params }),
    )
    .await;
    take(&mut turn, 2).await;
    (peer, turn)
}

#[tokio::test]
async fn a_file_change_approval_shows_the_paths_and_counts() {
    let mut rig = rig();
    let (mut peer, mut turn) = turn_on(&mut rig, Access::Change).await;
    let changes = json!([
        { "path": "src/a.rs", "kind": { "type": "update", "move_path": null }, "diff": "-a\n+b\n+c\n" },
        { "path": "src/new.rs", "kind": { "type": "add" }, "diff": "one\ntwo\n" },
    ]);
    started_item(
        &mut peer,
        json!({ "type": "fileChange", "id": "fc-1", "changes": changes, "status": "inProgress" }),
    )
    .await;
    peer.send(json!({ "id": "req-3", "method": "item/fileChange/requestApproval",
        "params": { "threadId": "thread-1", "turnId": "turn-1", "itemId": "fc-1", "startedAtMs": 1 } }))
        .await;
    let events = take(&mut turn, 2).await;
    assert_eq!(
        events[1],
        BackendEvent::RequestOpened {
            id: RequestId::new("codex-turn-1-req-3"),
            kind: RequestKind::Approval,
            summary: "wants to change 2 files.".into(),
            command: Some("src/a.rs  +2 \u{2212}1\nsrc/new.rs (new)  +2 \u{2212}0".into()),
            choices: vec!["once".into(), "session".into(), "deny".into()],
            flagged: false,
        }
    );
    drop(peer);
}

#[tokio::test]
async fn a_file_change_approval_is_answered_each_way() {
    for (answer, decision) in [
        (Answer::AllowOnce, "accept"),
        (
            Answer::Text {
                value: "session".into(),
            },
            "acceptForSession",
        ),
        (Answer::Deny, "decline"),
    ] {
        let mut rig = rig();
        let (mut peer, turn) = files_asked(&mut rig).await;
        rig.backend
            .answer(&turn.id, &RequestId::new("codex-turn-1-req-3"), answer)
            .await
            .unwrap();
        assert_eq!(
            peer.recv().await,
            json!({ "id": "req-3", "result": { "decision": decision } })
        );
    }
}

#[tokio::test]
async fn a_wider_root_is_never_allowed_for_the_session() {
    let mut rig = rig();
    let (mut peer, mut turn2) = turn_on(&mut rig, Access::Change).await;
    peer.send(json!({ "id": 4, "method": "item/fileChange/requestApproval",
        "params": { "threadId": "thread-1", "turnId": "turn-1", "itemId": "fc-9", "startedAtMs": 1, "grantRoot": "/home" } }))
        .await;
    let opened = take(&mut turn2, 1).await;
    let BackendEvent::RequestOpened {
        summary, choices, ..
    } = &opened[0]
    else {
        panic!("{opened:?}");
    };
    assert_eq!(
        summary,
        "wants to change files. It also asks to write anywhere under /home."
    );
    assert_eq!(choices, &vec!["once".to_owned(), "deny".to_owned()]);
    let refused = rig
        .backend
        .answer(
            &turn2.id,
            &RequestId::new("codex-turn-1-4"),
            Answer::Text {
                value: "session".into(),
            },
        )
        .await;
    assert!(refused.is_err());
}

#[tokio::test]
async fn questions_are_asked_one_by_one_and_answered_together() {
    let mut rig = rig();
    let (mut peer, mut turn) = turn_on(&mut rig, Access::Read).await;
    peer.send(
        json!({ "id": 11, "method": "item/tool/requestUserInput", "params": {
        "threadId": "thread-1", "turnId": "turn-1", "itemId": "q", "isBlocking": true,
        "questions": [
            { "id": "lang", "header": "Language", "question": "Which language?", "options": [
                { "label": "Rust", "description": "" }, { "label": "Go", "description": "" } ] },
            { "id": "why", "header": "Why", "question": "Why now?", "options": null },
        ] } }),
    )
    .await;
    let opened = take(&mut turn, 2).await;
    assert_eq!(
        opened,
        vec![
            BackendEvent::RequestOpened {
                id: RequestId::new("codex-turn-1-11-lang"),
                kind: RequestKind::Question,
                summary: "asks: Which language?".into(),
                command: None,
                choices: vec!["Rust".into(), "Go".into()],
                flagged: false,
            },
            BackendEvent::RequestOpened {
                id: RequestId::new("codex-turn-1-11-why"),
                kind: RequestKind::Question,
                summary: "asks: Why now?".into(),
                command: None,
                choices: Vec::new(),
                flagged: false,
            },
        ]
    );
    rig.backend
        .answer(
            &turn.id,
            &RequestId::new("codex-turn-1-11-lang"),
            Answer::Text {
                value: "Rust".into(),
            },
        )
        .await
        .unwrap();
    assert!(
        peer.quiet().await,
        "the answer waits for the other question"
    );
    assert_eq!(
        take(&mut turn, 1).await,
        vec![BackendEvent::RequestClosed {
            id: RequestId::new("codex-turn-1-11-lang"),
            outcome: RequestOutcome::Answered,
        }],
        "so the conversation moves on to the other question"
    );
    rig.backend
        .answer(
            &turn.id,
            &RequestId::new("codex-turn-1-11-why"),
            Answer::Deny,
        )
        .await
        .unwrap();
    assert_eq!(
        peer.recv().await,
        json!({ "id": 11, "result": { "answers": {
            "lang": { "answers": ["Rust"] }, "why": { "answers": [] } } } })
    );
    assert_eq!(
        take(&mut turn, 1).await,
        vec![BackendEvent::RequestClosed {
            id: RequestId::new("codex-turn-1-11-why"),
            outcome: RequestOutcome::Denied,
        }]
    );
    let refused = rig
        .backend
        .answer(
            &turn.id,
            &RequestId::new("codex-turn-1-11-why"),
            Answer::AllowOnce,
        )
        .await;
    assert!(refused.is_err());
}

#[tokio::test]
async fn a_last_answer_codex_never_got_leaves_its_question_open() {
    let mut rig = rig();
    let (mut peer, mut turn) = turn_on(&mut rig, Access::Read).await;
    peer.send(
        json!({ "id": 11, "method": "item/tool/requestUserInput", "params": {
        "threadId": "thread-1", "turnId": "turn-1", "itemId": "q", "isBlocking": true,
        "questions": [{ "id": "lang", "question": "Which language?" },
            { "id": "why", "question": "Why now?" }] } }),
    )
    .await;
    take(&mut turn, 2).await;
    let written = |value: &str| Answer::Text {
        value: value.into(),
    };
    let (first, last) = (
        RequestId::new("codex-turn-1-11-lang"),
        RequestId::new("codex-turn-1-11-why"),
    );
    // Codex stops reading, so nothing written from here on arrives.
    let backend = rig.backend.clone();
    let id = turn.id.clone();
    let stuck = tokio::spawn(async move { backend.steer(&id, &"x".repeat(2 << 20)).await });
    tokio::time::sleep(Duration::from_millis(50)).await;
    rig.backend
        .answer(&turn.id, &first, written("Rust"))
        .await
        .unwrap();
    let backend = rig.backend.clone();
    let (id, asked) = (turn.id.clone(), last.clone());
    let answered = tokio::spawn(async move { backend.answer(&id, &asked, written("Now")).await });
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        take(&mut turn, 1).await,
        vec![BackendEvent::RequestClosed {
            id: first,
            outcome: RequestOutcome::Answered,
        }]
    );
    assert!(stuck.await.unwrap().is_err());
    assert!(answered.await.unwrap().is_err());
    assert_eq!(
        collect(&mut turn).await,
        vec![BackendEvent::Error {
            message: DIED.into(),
            code: None
        }],
        "the last question was never said to be answered"
    );
}

#[tokio::test]
async fn stopping_cancels_what_waits_then_interrupts() {
    let mut rig = rig();
    let (mut peer, mut turn) = asked(&mut rig, None).await;
    let backend = rig.backend.clone();
    let id = turn.id.clone();
    let stop = tokio::spawn(async move { backend.stop(&id).await });
    assert_eq!(
        peer.recv().await,
        json!({ "id": 7, "result": { "decision": "cancel" } })
    );
    let interrupt = peer.expect("turn/interrupt").await;
    assert_eq!(
        interrupt["params"],
        json!({ "threadId": "thread-1", "turnId": "turn-1" })
    );
    peer.reply(&interrupt, json!({})).await;
    assert_eq!(stop.await.unwrap().unwrap(), StopOutcome::Requested);
    peer.notify(
        "serverRequest/resolved",
        json!({ "threadId": "thread-1", "requestId": 7 }),
    )
    .await;
    end_turn(&mut peer, "interrupted", Value::Null).await;
    assert_eq!(
        collect(&mut turn).await,
        vec![
            BackendEvent::RequestClosed {
                id: RequestId::new("codex-turn-1-7"),
                outcome: RequestOutcome::Withdrawn
            },
            BackendEvent::TurnEnded {
                reason: EndReason::Stopped
            },
        ]
    );
    let late = rig
        .backend
        .answer(
            &turn.id,
            &RequestId::new("codex-turn-1-7"),
            Answer::AllowOnce,
        )
        .await;
    assert!(
        late.is_err(),
        "an approval is never answered after its turn"
    );
}

#[tokio::test]
async fn a_stop_for_a_turn_it_does_not_know_is_unknown() {
    let rig = rig();
    let stopped = rig.backend.stop(&TurnId::new("nobody")).await;
    assert_eq!(stopped, Err(BackendError::UnknownTurn));
}

#[tokio::test]
async fn a_failed_turn_says_what_happened() {
    for (error, message) in [
        (
            json!({ "message": "boom", "codexErrorInfo": "other" }),
            "Codex couldn't finish the turn. It said: boom.",
        ),
        (
            json!({ "message": "limit", "codexErrorInfo": "usageLimitExceeded" }),
            "Your ChatGPT plan's usage limit is used up for now. Try again once it resets.",
        ),
        (
            json!({ "message": "too long", "codexErrorInfo": "contextWindowExceeded" }),
            "This conversation is too long for the model. Start a new conversation to carry on.",
        ),
        (
            json!({ "message": r#"{"type":"error","status":400,"error":{"type":"invalid_request_error","message":"The 'old-model' model is not supported when using Codex with a ChatGPT account.","code":"model_not_found"}}"#, "codexErrorInfo": "other" }),
            "Your ChatGPT plan can't use this model through Codex. Choose another model for this bot, or update Codex.",
        ),
        (
            json!({ "message": r#"{"type":"error","status":500,"error":{"type":"server_error","message":"Something went wrong","code":"internal"}}"#, "codexErrorInfo": "other" }),
            "Codex couldn't finish the turn. It said: Something went wrong.",
        ),
    ] {
        let mut rig = rig();
        let (mut peer, mut turn) = turn_on(&mut rig, Access::Read).await;
        end_turn(&mut peer, "failed", error).await;
        assert_eq!(
            collect(&mut turn).await,
            vec![BackendEvent::Error {
                message: message.into(),
                code: None
            }]
        );
    }
}

#[tokio::test]
async fn usage_updates_merge_and_are_told() {
    let mut rig = rig();
    let (mut peer, _turn) = turn_on(&mut rig, Access::Read).await;
    lock(&rig.backend.account).signed_in = Some(true);
    let before = rig.changes.load(Ordering::SeqCst);
    peer.notify(
        "account/rateLimits/updated",
        json!({ "rateLimits": {
        "primary": { "usedPercent": 92, "windowDurationMins": 300, "resetsAt": null },
        "secondary": null } }),
    )
    .await;
    tokio::time::timeout(Duration::from_secs(2), async {
        while rig.changes.load(Ordering::SeqCst) == before {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let usage = rig.backend.known().usage;
    assert_eq!(usage.len(), 1);
    assert_eq!(usage[0].label, "5-hour limit");
    assert_eq!(usage[0].used_percent, 92);
}

#[tokio::test]
async fn a_conversation_carries_on_in_its_thread_after_a_restart() {
    let mut rig = rig();
    let mut request = request("Where were we?", run_in(rig.folder.path(), Access::Change));
    request.session = Some(SessionId::new("thread-old"));
    request.instructions = Some("Your name is Reed.".into());
    request.model = Some("gpt-6.2-sol".into());
    let task = submit(&rig, request.clone());
    let mut peer = rig.launches.next().await;
    peer.start().await;
    let resume = peer.expect("thread/resume").await;
    assert_eq!(resume["params"]["threadId"], "thread-old");
    assert_eq!(resume["params"]["sandbox"], "workspace-write");
    assert_eq!(resume["params"]["approvalPolicy"], "on-request");
    assert_eq!(resume["params"]["cwd"], json!(rig.folder.path()));
    assert_eq!(
        resume["params"]["developerInstructions"],
        "Your name is Reed."
    );
    assert!(resume["params"].get("ephemeral").is_none());
    assert!(resume["params"].get("config").is_none());
    peer.reply(&resume, json!({ "thread": { "id": "thread-old" } }))
        .await;
    // Codex keeps to what the thread began with, so the instructions go in again.
    let told = peer.expect("thread/inject_items").await;
    assert_eq!(
        told["params"],
        json!({ "threadId": "thread-old", "items": [{ "type": "message", "role": "developer",
            "content": [{ "type": "input_text",
                "text": "These are your current instructions. They replace any earlier ones:\n\nYour name is Reed." }] }] })
    );
    peer.reply(&told, json!({})).await;
    let start = peer.expect("turn/start").await;
    assert_eq!(start["params"]["threadId"], "thread-old");
    peer.reply(&start, json!({ "turn": { "id": "t-2" } })).await;
    task.await.unwrap().unwrap();

    let task = submit(&rig, request);
    let start = peer.expect("turn/start").await;
    assert_eq!(
        start["params"]["threadId"], "thread-old",
        "a loaded thread isn't resumed again"
    );
    peer.reply(&start, json!({ "turn": { "id": "t-3" } })).await;
    task.await.unwrap().unwrap();
}

/// Answers the next turn's start and lets the turn finish, returning its params.
async fn next_turn(
    peer: &mut Peer,
    task: tokio::task::JoinHandle<Result<Turn, BackendError>>,
) -> Value {
    let call = peer.expect("turn/start").await;
    peer.reply(&call, json!({ "turn": { "id": "turn-n" } }))
        .await;
    task.await.unwrap().unwrap();
    call["params"].clone()
}

/// Starts a new thread for a request and runs its first turn, returning the turn's params.
async fn first_turn(rig: &mut Rig, request: &TurnRequest) -> (Peer, Value) {
    let task = submit(rig, request.clone());
    let mut peer = rig.launches.next().await;
    peer.start().await;
    let start = peer.expect("thread/start").await;
    peer.reply(
        &start,
        json!({ "thread": { "id": "thread-1" }, "model": "gpt-6-astra", "reasoningEffort": "high" }),
    )
    .await;
    let params = next_turn(&mut peer, task).await;
    (peer, params)
}

/// Resumes a thread for a request with the model and effort Codex says it is on.
async fn resumed(
    rig: &mut Rig,
    request: &TurnRequest,
    model: &str,
    effort: &str,
) -> (Peer, tokio::task::JoinHandle<Result<Turn, BackendError>>) {
    let task = submit(rig, request.clone());
    let mut peer = rig.launches.next().await;
    peer.start().await;
    let resume = peer.expect("thread/resume").await;
    peer.reply(
        &resume,
        json!({ "thread": { "id": "thread-1" }, "model": model, "reasoningEffort": effort }),
    )
    .await;
    let told = peer.expect("thread/inject_items").await;
    peer.reply(&told, json!({})).await;
    (peer, task)
}

/// Answers a read of the person's own Codex configuration.
async fn configured(peer: &mut Peer, folder: &Path, model: Value, effort: Value) {
    let read = peer.expect("config/read").await;
    assert_eq!(read["params"], json!({ "cwd": folder }));
    peer.reply(
        &read,
        json!({ "config": { "model": model, "model_reasoning_effort": effort }, "origins": {} }),
    )
    .await;
}

async fn listed(peer: &mut Peer) {
    let list = peer.expect("model/list").await;
    peer.reply(
        &list,
        json!({ "data": [
            { "id": "gpt-6-astra", "isDefault": false, "defaultReasoningEffort": "medium" },
            { "id": "gpt-6.2-sol", "isDefault": true, "defaultReasoningEffort": "low" },
        ] }),
    )
    .await;
}

fn in_thread(rig: &Rig, model: Option<&str>, effort: Option<&str>) -> TurnRequest {
    let mut request = request("Go on.", run_in(rig.folder.path(), Access::Read));
    request.session = Some(SessionId::new("thread-1"));
    request.model = model.map(str::to_owned);
    request.codex.as_mut().unwrap().effort = effort.map(str::to_owned);
    request
}

#[tokio::test]
async fn changed_instructions_go_into_the_thread_ahead_of_the_next_turn() {
    let mut rig = rig();
    let mut request = in_thread(&rig, None, None);
    request.instructions = Some("Be brief.".into());
    let new = TurnRequest {
        session: None,
        ..request.clone()
    };
    let (mut peer, _) = first_turn(&mut rig, &new).await;

    let task = submit(&rig, request.clone());
    next_turn(&mut peer, task).await;

    request.instructions = Some("Answer in French.".into());
    let task = submit(&rig, request.clone());
    let told = peer.expect("thread/inject_items").await;
    let text = |told: &Value| told["params"]["items"][0]["content"][0]["text"].clone();
    assert_eq!(
        text(&told),
        "These are your current instructions. They replace any earlier ones:\n\nAnswer in French."
    );
    // The turn runs without them when Codex refuses, and the next one tries again.
    peer.refuse(&told, "unknown method").await;
    next_turn(&mut peer, task).await;
    let task = submit(&rig, request.clone());
    let again = peer.expect("thread/inject_items").await;
    assert_eq!(again["params"], told["params"]);
    peer.reply(&again, json!({})).await;
    next_turn(&mut peer, task).await;
    let task = submit(&rig, request.clone());
    next_turn(&mut peer, task).await;

    request.instructions = None;
    let task = submit(&rig, request.clone());
    let told = peer.expect("thread/inject_items").await;
    assert_eq!(
        text(&told),
        "You have no instructions now. Any earlier ones no longer apply."
    );
    peer.reply(&told, json!({})).await;
    next_turn(&mut peer, task).await;
    let task = submit(&rig, request);
    next_turn(&mut peer, task).await;
}

#[tokio::test]
async fn a_bot_back_on_the_default_model_and_effort_puts_its_thread_back_on_them() {
    let mut rig = rig();
    let new = TurnRequest {
        session: None,
        ..in_thread(&rig, Some("gpt-6-astra"), Some("xhigh"))
    };
    let (mut peer, first) = first_turn(&mut rig, &new).await;
    assert_eq!(first["model"], "gpt-6-astra");
    assert_eq!(first["effort"], "xhigh");

    // The configuration names neither, so both come from the list of models.
    let default = in_thread(&rig, None, None);
    let task = submit(&rig, default.clone());
    configured(&mut peer, rig.folder.path(), Value::Null, Value::Null).await;
    listed(&mut peer).await;
    let turn = next_turn(&mut peer, task).await;
    assert_eq!(turn["model"], "gpt-6.2-sol");
    assert_eq!(turn["effort"], "low");

    // Once it is on them nothing more is asked or sent.
    let task = submit(&rig, default);
    let turn = next_turn(&mut peer, task).await;
    assert_eq!((turn.get("model"), turn.get("effort")), (None, None));

    // The effort was the default of the other model, so it is looked up for this one.
    let task = submit(&rig, in_thread(&rig, Some("gpt-6-astra"), None));
    configured(&mut peer, rig.folder.path(), Value::Null, Value::Null).await;
    listed(&mut peer).await;
    let turn = next_turn(&mut peer, task).await;
    assert_eq!(turn["model"], "gpt-6-astra");
    assert_eq!(turn["effort"], "medium");
}

#[tokio::test]
async fn the_persons_own_codex_configuration_names_the_default_ahead_of_the_model_list() {
    let mut rig = rig();
    let new = TurnRequest {
        session: None,
        ..in_thread(&rig, Some("gpt-6.2-sol"), Some("xhigh"))
    };
    let (mut peer, _) = first_turn(&mut rig, &new).await;

    // The configured effort is the default of a model the bot names itself too.
    let task = submit(&rig, in_thread(&rig, Some("gpt-6.2-sol"), None));
    let folder = rig.folder.path().to_path_buf();
    configured(&mut peer, &folder, json!("gpt-6-astra"), json!("high")).await;
    let turn = next_turn(&mut peer, task).await;
    assert_eq!(turn["model"], "gpt-6.2-sol");
    assert_eq!(turn["effort"], "high");

    let task = submit(&rig, in_thread(&rig, None, None));
    configured(&mut peer, &folder, json!("gpt-6-astra"), json!("high")).await;
    let turn = next_turn(&mut peer, task).await;
    assert_eq!(turn["model"], "gpt-6-astra");
    assert_eq!(turn.get("effort"), None, "it is on that effort already");
}

#[tokio::test]
async fn a_loaded_thread_is_put_on_the_default_only_when_it_is_on_something_else() {
    for (model, effort) in [("gpt-6-astra", "high"), ("gpt-6.2-sol", "xhigh")] {
        let mut rig = rig();
        let default = in_thread(&rig, None, None);
        let (mut peer, task) = resumed(&mut rig, &default, model, effort).await;
        let folder = rig.folder.path().to_path_buf();
        configured(&mut peer, &folder, json!("gpt-6-astra"), json!("high")).await;
        let turn = next_turn(&mut peer, task).await;
        if model == "gpt-6-astra" {
            assert_eq!((turn.get("model"), turn.get("effort")), (None, None));
        } else {
            assert_eq!(turn["model"], "gpt-6-astra");
            assert_eq!(turn["effort"], "high");
        }
        let task = submit(&rig, default);
        next_turn(&mut peer, task).await;
    }
}

#[tokio::test]
async fn a_turn_runs_as_it_is_when_codex_will_not_say_its_default() {
    let mut rig = rig();
    let default = in_thread(&rig, None, None);
    let (mut peer, task) = resumed(&mut rig, &default, "gpt-6.2-sol", "xhigh").await;
    let read = peer.expect("config/read").await;
    peer.refuse(&read, "unknown method").await;
    let turn = next_turn(&mut peer, task).await;
    assert_eq!((turn.get("model"), turn.get("effort")), (None, None));

    let task = submit(&rig, default);
    let folder = rig.folder.path().to_path_buf();
    configured(&mut peer, &folder, json!("gpt-6-astra"), json!("high")).await;
    let turn = next_turn(&mut peer, task).await;
    assert_eq!(turn["model"], "gpt-6-astra");
    assert_eq!(turn["effort"], "high");
}

#[tokio::test]
async fn choosing_another_model_or_an_effort_asks_codex_nothing_more() {
    let mut rig = rig();
    let new = TurnRequest {
        session: None,
        ..in_thread(&rig, None, None)
    };
    let (mut peer, first) = first_turn(&mut rig, &new).await;
    assert_eq!((first.get("model"), first.get("effort")), (None, None));
    for (model, effort) in [
        (None, Some("high")),
        (Some("gpt-6.2-sol"), Some("high")),
        (Some("gpt-6-astra"), Some("low")),
    ] {
        let task = submit(&rig, in_thread(&rig, model, effort));
        let turn = next_turn(&mut peer, task).await;
        assert_eq!(turn.get("model"), model.map(|m| json!(m)).as_ref());
        assert_eq!(turn["effort"], json!(effort));
    }
}

#[tokio::test]
async fn a_thread_codex_no_longer_has_is_said_plainly() {
    let mut rig = rig();
    let mut request = request("Hello?", run_in(rig.folder.path(), Access::Read));
    request.session = Some(SessionId::new("thread-gone"));
    let task = submit(&rig, request);
    let mut peer = rig.launches.next().await;
    peer.start().await;
    let resume = peer.expect("thread/resume").await;
    peer.refuse(&resume, "no rollout found").await;
    let error = task.await.unwrap().err().unwrap();
    assert_eq!(error, BackendError::InvalidRequest(THREAD_GONE.into()));
}

#[tokio::test]
async fn codex_dying_mid_turn_ends_it_and_the_next_turn_starts_it_again() {
    let mut rig = rig();
    let (peer, mut turn) = turn_on(&mut rig, Access::Read).await;
    peer.die();
    assert_eq!(
        collect(&mut turn).await,
        vec![BackendEvent::Error {
            message: DIED.into(),
            code: None
        }]
    );
    let task = submit(
        &rig,
        request("Again.", run_in(rig.folder.path(), Access::Read)),
    );
    let mut peer = rig.launches.next().await;
    peer.start().await;
    let start = peer.expect("thread/start").await;
    peer.reply(&start, json!({ "thread": { "id": "thread-2" } }))
        .await;
    let call = peer.expect("turn/start").await;
    peer.reply(&call, json!({ "turn": { "id": "turn-2" } }))
        .await;
    assert_eq!(task.await.unwrap().unwrap().id.as_str(), "turn-2");
}

#[tokio::test]
async fn stopping_codex_for_good_ends_one_that_is_still_starting() {
    let mut rig = rig();
    let backend = rig.backend.clone();
    let status = tokio::spawn(async move { backend.status().await });
    let mut peer = rig.launches.next().await;
    peer.expect("initialize").await;
    tokio::time::timeout(Duration::from_secs(1), rig.backend.shutdown())
        .await
        .expect("it doesn't wait for Codex to start");
    assert!(peer.ended().await);
    assert_eq!(status.await.unwrap(), Err(BackendError::Dropped));
    assert_eq!(rig.backend.status().await, Err(BackendError::Dropped));
    assert!(!rig.launches.any(), "nothing starts it again");
}

#[tokio::test]
async fn a_line_over_the_limit_stops_codex_and_says_so() {
    let mut rig = rig();
    let (mut peer, mut turn) = turn_on(&mut rig, Access::Read).await;
    let writer = tokio::spawn(async move {
        let chunk = vec![b'x'; 1 << 20];
        for _ in 0..=(MAX_LINE_BYTES >> 20) + 1 {
            peer.send_raw(&chunk).await;
        }
        peer
    });
    assert_eq!(
        collect(&mut turn).await,
        vec![BackendEvent::Error {
            message: TOO_LONG.into(),
            code: None
        }]
    );
    drop(writer);
}

#[tokio::test]
async fn each_choice_starts_its_thread_and_turns_with_its_one_policy() {
    for (access, sandbox, approval, policy) in [
        (
            Access::Read,
            "read-only",
            "untrusted",
            json!({ "type": "readOnly" }),
        ),
        (
            Access::Change,
            "workspace-write",
            "on-request",
            json!({ "type": "workspaceWrite" }),
        ),
    ] {
        let mut rig = rig();
        let mut request = request("Hi.", run_in(rig.folder.path(), access));
        request.codex.as_mut().unwrap().effort = Some("high".into());
        let task = submit(&rig, request);
        let mut peer = rig.launches.next().await;
        peer.start().await;
        let start = peer.expect("thread/start").await;
        assert_eq!(start["params"]["sandbox"], sandbox);
        assert_eq!(start["params"]["approvalPolicy"], approval);
        assert_eq!(start["params"]["ephemeral"], false);
        let keys: Vec<&String> = start["params"].as_object().unwrap().keys().collect();
        assert_eq!(keys, ["approvalPolicy", "cwd", "ephemeral", "sandbox"]);
        peer.reply(&start, json!({ "thread": { "id": "t" } })).await;
        let turn = peer.expect("turn/start").await;
        assert_eq!(turn["params"]["approvalPolicy"], approval);
        assert_eq!(turn["params"]["sandboxPolicy"], policy);
        assert_eq!(turn["params"]["effort"], "high");
        assert_eq!(turn["params"]["cwd"], json!(rig.folder.path()));
        let text = turn.to_string() + &start.to_string();
        for never in [
            "danger-full-access",
            "dangerFullAccess",
            "\"never\"",
            "writableRoots",
            "config",
        ] {
            assert!(!text.contains(never), "{never}");
        }
        peer.reply(&turn, json!({ "turn": { "id": "u" } })).await;
        task.await.unwrap().unwrap();
    }
}

#[tokio::test]
async fn a_folder_that_is_missing_not_a_folder_or_not_whole_is_refused_before_codex_starts() {
    let mut rig = rig();
    let file = rig.folder.path().join("file.txt");
    std::fs::write(&file, "").unwrap();
    for (folder, message) in [
        (rig.folder.path().join("gone"), FOLDER_MISSING),
        (file, NOT_A_FOLDER),
        (Path::new("relative").to_path_buf(), FOLDER_NOT_ABSOLUTE),
    ] {
        let error = rig
            .backend
            .submit(request("Hi.", run_in(&folder, Access::Read)))
            .await
            .err()
            .unwrap();
        assert_eq!(error, BackendError::InvalidRequest(message.into()));
    }
    let mut no_run = TurnRequest::new("Hi.");
    no_run.codex = None;
    assert!(rig.backend.submit(no_run).await.is_err());
    let mut bad_effort = request("Hi.", run_in(rig.folder.path(), Access::Read));
    bad_effort.codex.as_mut().unwrap().effort = Some("high --dangerously".into());
    assert!(rig.backend.submit(bad_effort).await.is_err());
    assert!(!rig.launches.any());
}

#[tokio::test]
async fn images_go_as_images() {
    let mut rig = rig();
    let mut request = request("What is this?", run_in(rig.folder.path(), Access::Read));
    request.images.push(crate::backend::ImagePart {
        media_type: "image/png".into(),
        bytes: vec![1, 2, 3],
    });
    let task = submit(&rig, request);
    let mut peer = rig.launches.next().await;
    peer.start().await;
    let start = peer.expect("thread/start").await;
    peer.reply(&start, json!({ "thread": { "id": "t" } })).await;
    let turn = peer.expect("turn/start").await;
    assert_eq!(
        turn["params"]["input"],
        json!([
            { "type": "text", "text": "What is this?" },
            { "type": "image", "url": "data:image/png;base64,AQID" },
        ])
    );
    peer.reply(&turn, json!({ "turn": { "id": "u" } })).await;
    task.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_request_no_conversation_shows_is_refused_and_never_granted() {
    let mut rig = rig();
    let (mut peer, _turn) = turn_on(&mut rig, Access::Read).await;
    peer.send(
        json!({ "id": 21, "method": "item/permissions/requestApproval",
        "params": { "threadId": "thread-1", "turnId": "turn-1" } }),
    )
    .await;
    assert_eq!(
        peer.recv().await,
        json!({ "id": 21, "result": { "permissions": {}, "scope": "turn" } })
    );
    peer.send(
        json!({ "id": 22, "method": "item/commandExecution/requestApproval",
        "params": { "threadId": "another", "turnId": "x", "itemId": "i", "command": "ls" } }),
    )
    .await;
    assert_eq!(
        peer.recv().await,
        json!({ "id": 22, "result": { "decision": "cancel" } })
    );
    peer.send(json!({ "id": 23, "method": "something/new", "params": {} }))
        .await;
    let refused = peer.recv().await;
    assert_eq!(refused["id"], 23);
    assert!(refused.get("error").is_some());
}

#[tokio::test]
async fn no_email_account_id_or_path_reaches_the_log_or_a_view() {
    let lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let sink = lines.clone();
    let subscriber = crate::log::LineSubscriber::new(move |line: &str| {
        sink.lock().unwrap().push(line.to_owned())
    });
    crate::log::ask_every_subscriber();
    let _guard = tracing::subscriber::set_default(subscriber);

    let mut rig = rig();
    let backend = rig.backend.clone();
    let status = tokio::spawn(async move { backend.status().await });
    let mut replay = Replay::new(rig.launches.next().await);
    replay.play(1..=7).await;
    let read = replay.peer.expect("account/rateLimits/read").await;
    replay.calls.insert(4, read);
    replay.play(11..=11).await;
    let status = status.await.unwrap().unwrap();
    rig.backend.shutdown().await;
    tokio::task::yield_now().await;

    let view = serde_json::to_string(&status).unwrap()
        + &serde_json::to_string(&rig.backend.known()).unwrap();
    let log = lines.lock().unwrap().join("\n");
    assert!(log.contains("app_server_started"), "{log}");
    assert!(log.contains("checked"), "{log}");
    for secret in [
        "person@example.com",
        "00000000-0000-0000-0000-000000000000",
        "/home/me",
        "chatgpt.com",
        rig.folder.path().to_str().unwrap(),
    ] {
        assert!(!view.contains(secret), "the view holds {secret}");
        assert!(!log.contains(secret), "the log holds {secret}");
    }
}

#[test]
fn codex_starts_with_one_fixed_argument() {
    assert_eq!(transport::ARGUMENTS, ["app-server"]);
}

/// A small stand-in for Codex, written as a shell script, proves the real launcher starts a
/// process with the fixed arguments and the program's folder first on `PATH`.
#[tokio::test]
async fn the_process_launcher_starts_a_program_with_the_fixed_arguments() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let seen = dir.path().join("seen");
    let program = dir.path().join("fake-app-server");
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$*\" > '{seen}'\nprintf '%s\\n' \"$PATH\" >> '{seen}'\nread line\nprintf '%s\\n' '{{\"id\":1,\"result\":{{\"userAgent\":\"mosspit/9.9.9 (test)\"}}}}'\nread line\nread line\nprintf '%s\\n' '{{\"id\":2,\"result\":{{\"account\":null}}}}'\nread line\n",
        seen = seen.display()
    );
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let backend = CodexBackend::new(CodexConfig {
        launcher: Arc::new(codex_launcher(program.to_str().unwrap())),
        call_timeout: Duration::from_secs(5),
        on_change: Arc::new(|| {}),
    });
    let status = backend.status().await.unwrap();
    assert!(status.found);
    assert_eq!(status.version.as_deref(), Some("9.9.9"));
    assert!(!status.signed_in);
    backend.shutdown().await;
    let seen = std::fs::read_to_string(&seen).unwrap();
    let mut lines = seen.lines();
    assert_eq!(lines.next(), Some("app-server"));
    let path = lines.next().unwrap();
    assert!(
        path.starts_with(&format!("{}:", dir.path().display())),
        "{path}"
    );
}
