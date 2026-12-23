//! One running Claude Code: control requests and their answers, the person's messages
//! written in, and what it writes handed to the turn that listens.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::FutureExt;
use serde_json::{Value, json};
use tokio::io::{AsyncWrite, AsyncWriteExt};
use tokio::process::Child;
use tokio::sync::{mpsc, oneshot};

use super::launch::Launch;
use crate::adapters::codex::Access;
use crate::adapters::http::{MAX_LINE_BYTES, lock, reply_too_large};
use crate::adapters::local::transport::{Line, Lines, Pipes};
use crate::backend::{BackendError, with_said};
use crate::ids::{RequestId, TurnId};

/// How long a process whose input was closed has to end by itself.
const STOP_WAIT: Duration = Duration::from_millis(1500);
/// The most lines held for a turn that hasn't attached yet.
const BACKLOG: usize = 20_000;
/// The denial for a request no conversation can show.
pub const NOBODY: &str = "Nobody could answer this in Mosspit, so it was refused.";

/// Something from Claude Code for the turn that listens.
#[derive(Debug)]
pub enum Inbound {
    /// Any line that isn't a control message.
    Line(Value),
    /// Claude Code waits on the person's say.
    Ask { id: String, request: Value },
    /// Claude Code no longer waits on this request.
    Cancelled { id: String },
    /// Mosspit answered this request.
    Answered { id: String },
    /// The person answered one question of a request whose other questions are still open.
    QuestionAnswered { id: RequestId },
    /// The process is gone. `too_long` says Mosspit stopped it over a line past the limit.
    Closed { too_long: bool },
}

/// A message the person sent, by the uuid Mosspit gave it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sent {
    pub uuid: String,
    pub text: String,
}

/// What the process tells the backend outside any turn.
pub trait Listener: Send + Sync {
    fn rate_limits(&self, event: &Value);
}

/// What changes while the process runs.
#[derive(Debug)]
pub struct Live {
    pub session: Option<String>,
    pub access: Access,
    pub model: Option<String>,
    /// Messages sent into a turn that ended before reading them. Claude Code runs them next
    /// by itself, oldest first.
    pub carried: Vec<Sent>,
    /// The turn that left the carried messages.
    pub carried_from: Option<TurnId>,
    pub last_used: Instant,
}

pub struct Process {
    pub launch: Launch,
    pub live: Mutex<Live>,
    writer: tokio::sync::Mutex<Option<Box<dyn AsyncWrite + Send + Unpin>>>,
    pending: Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>,
    next: AtomicU64,
    route: Mutex<Option<(u64, mpsc::UnboundedSender<Inbound>)>>,
    next_route: AtomicU64,
    /// What arrived while no turn listened.
    backlog: Mutex<VecDeque<Inbound>>,
    closed: AtomicBool,
    failure: Mutex<Option<BackendError>>,
    child: Mutex<Option<Child>>,
    call_timeout: Duration,
}

impl Process {
    /// Takes over a started process and reads what it writes until it ends.
    pub fn start(
        pipes: Pipes,
        launch: Launch,
        call_timeout: Duration,
        listener: Arc<dyn Listener>,
    ) -> Arc<Self> {
        let process = Arc::new(Self {
            live: Mutex::new(Live {
                session: launch.resume.clone(),
                access: launch.access,
                model: launch.model.clone(),
                carried: Vec::new(),
                carried_from: None,
                last_used: Instant::now(),
            }),
            launch,
            writer: tokio::sync::Mutex::new(Some(pipes.writer)),
            pending: Mutex::new(HashMap::new()),
            next: AtomicU64::new(1),
            route: Mutex::new(None),
            next_route: AtomicU64::new(1),
            backlog: Mutex::new(VecDeque::new()),
            closed: AtomicBool::new(false),
            failure: Mutex::new(None),
            child: Mutex::new(pipes.child),
            call_timeout,
        });
        let reader = process.clone();
        let lines = Lines::new(pipes.reader, MAX_LINE_BYTES);
        tokio::spawn(async move { reader.read(lines, listener).await });
        process
    }

    /// Whether the process has ended or is being ended.
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    pub fn session(&self) -> Option<String> {
        lock(&self.live).session.clone()
    }

    /// Sends a control request and waits for its answer.
    pub async fn control(&self, request: Value) -> Result<Value, BackendError> {
        if self.is_closed() {
            return Err(self.failure());
        }
        let id = format!("mosspit-{}", self.next.fetch_add(1, Ordering::Relaxed));
        let (sender, receiver) = oneshot::channel();
        lock(&self.pending).insert(id.clone(), sender);
        let message = json!({ "type": "control_request", "request_id": id, "request": request });
        if let Err(error) = self.write(&message).await {
            lock(&self.pending).remove(&id);
            return Err(error);
        }
        match tokio::time::timeout(self.call_timeout, receiver).await {
            Ok(Ok(Ok(answer))) => Ok(answer),
            Ok(Ok(Err(said))) => Err(BackendError::InvalidRequest(with_said(
                "Claude Code refused the request.",
                &said,
            ))),
            Ok(Err(_)) => Err(self.failure()),
            Err(_) => {
                lock(&self.pending).remove(&id);
                Err(BackendError::TimedOut)
            }
        }
    }

    /// Sends a control request without waiting for its answer.
    pub async fn control_unanswered(&self, request: Value) -> Result<(), BackendError> {
        let id = format!("mosspit-{}", self.next.fetch_add(1, Ordering::Relaxed));
        let message = json!({ "type": "control_request", "request_id": id, "request": request });
        self.write(&message).await
    }

    /// Answers one of Claude Code's control requests.
    pub async fn respond(&self, id: &str, response: Value) -> Result<(), BackendError> {
        let message = json!({ "type": "control_response", "response": {
            "subtype": "success", "request_id": id, "response": response } });
        self.write(&message).await
    }

    async fn respond_error(&self, id: &str, error: &str) {
        let message = json!({ "type": "control_response", "response": {
            "subtype": "error", "request_id": id, "error": error } });
        let _ = self.write(&message).await;
    }

    /// Writes one of the person's messages.
    pub async fn send_user(&self, uuid: &str, content: Value) -> Result<(), BackendError> {
        let session = self.session().unwrap_or_default();
        let message = json!({
            "type": "user",
            "message": { "role": "user", "content": content },
            "parent_tool_use_id": null,
            "session_id": session,
            "uuid": uuid,
        });
        self.write(&message).await
    }

    pub async fn write(&self, message: &Value) -> Result<(), BackendError> {
        let mut line = serde_json::to_vec(message).map_err(|error| {
            BackendError::Protocol(format!("a message couldn't be written: {error}"))
        })?;
        line.push(b'\n');
        let write = async {
            let mut writer = self.writer.lock().await;
            let Some(writer) = writer.as_mut().filter(|_| !self.is_closed()) else {
                return Err(self.failure());
            };
            // Given up halfway, it leaves half a line that nothing can follow.
            let unfinished = Unfinished::new(self);
            let written = async {
                writer.write_all(&line).await?;
                writer.flush().await
            };
            let written = written.await;
            unfinished.done();
            written.map_err(|_| BackendError::Dropped)
        };
        tokio::time::timeout(self.call_timeout, write)
            .await
            .unwrap_or(Err(BackendError::TimedOut))
    }

    /// Sends what arrives to `sender` until the returned number is let go of. With `keep`,
    /// what arrived while nobody listened is handed over first, else it is dropped. Also
    /// returns the dropped requests, which Claude Code still waits on.
    pub fn route(&self, sender: mpsc::UnboundedSender<Inbound>, keep: bool) -> (u64, Vec<String>) {
        let number = self.next_route.fetch_add(1, Ordering::Relaxed);
        let mut route = lock(&self.route);
        let held: Vec<Inbound> = lock(&self.backlog).drain(..).collect();
        let mut dropped = Vec::new();
        for inbound in held {
            match inbound {
                inbound if keep => {
                    let _ = sender.send(inbound);
                }
                Inbound::Ask { id, .. } => dropped.push(id),
                Inbound::Cancelled { id } => dropped.retain(|asked| *asked != id),
                _ => {}
            }
        }
        if self.is_closed() {
            let _ = sender.send(Inbound::Closed { too_long: false });
        }
        *route = Some((number, sender));
        (number, dropped)
    }

    /// Stops routing, unless a newer listener took over.
    pub fn unroute(&self, number: u64) {
        let mut route = lock(&self.route);
        if route.as_ref().is_some_and(|(held, _)| *held == number) {
            *route = None;
            lock(&self.live).last_used = Instant::now();
        }
    }

    /// Stops routing to a turn that has ended and holds what it never read, in order, for
    /// the run Claude Code starts next. Returns the requests nobody can show.
    pub fn release(
        &self,
        number: u64,
        receiver: &mut mpsc::UnboundedReceiver<Inbound>,
    ) -> Vec<String> {
        let mut route = lock(&self.route);
        if route.as_ref().is_some_and(|(held, _)| *held == number) {
            *route = None;
            lock(&self.live).last_used = Instant::now();
        }
        let carried = !lock(&self.live).carried.is_empty();
        let mut backlog = lock(&self.backlog);
        let mut refused = Vec::new();
        while let Ok(inbound) = receiver.try_recv() {
            match inbound {
                Inbound::Ask { id, .. } if !carried => refused.push(id),
                Inbound::Closed { .. } => {}
                inbound => {
                    if backlog.len() >= BACKLOG {
                        backlog.pop_front();
                    }
                    backlog.push_back(inbound);
                }
            }
        }
        refused
    }

    /// Whether a turn listens now.
    pub fn busy(&self) -> bool {
        lock(&self.route).is_some()
    }

    /// Hands something to the listening turn, or holds it when none listens. Returns it
    /// when it could be neither.
    pub fn deliver(&self, inbound: Inbound) -> Option<Inbound> {
        let route = lock(&self.route);
        let inbound = match route.as_ref() {
            Some((_, sender)) => match sender.send(inbound) {
                Ok(()) => return None,
                Err(mpsc::error::SendError(inbound)) => inbound,
            },
            None => inbound,
        };
        let hold = match &inbound {
            Inbound::Ask { .. } => !lock(&self.live).carried.is_empty(),
            _ => true,
        };
        if !hold {
            return Some(inbound);
        }
        let mut backlog = lock(&self.backlog);
        if backlog.len() >= BACKLOG {
            backlog.pop_front();
        }
        backlog.push_back(inbound);
        None
    }

    /// Stops the process. Closing its input lets it end by itself, and one that is still
    /// there after a moment is killed.
    pub async fn stop(&self) {
        self.closed.store(true, Ordering::SeqCst);
        let mut child = lock(&self.child).take();
        let ended = async {
            self.close_input().await;
            if let Some(child) = &mut child {
                let _ = child.wait().await;
            }
        };
        if tokio::time::timeout(STOP_WAIT, ended).await.is_err()
            && let Some(mut child) = child
        {
            let _ = child.start_kill();
        }
    }

    async fn close_input(&self) {
        if let Some(mut writer) = self.writer.lock().await.take() {
            let _ = writer.shutdown().await;
        }
    }

    /// Kills the process at once.
    pub async fn kill(&self) {
        self.end();
        // A write that is still stuck holds the input.
        let _ = tokio::time::timeout(STOP_WAIT, self.close_input()).await;
    }

    /// Kills the process without waiting for anything. A write under way keeps the input open.
    fn end(&self) {
        self.closed.store(true, Ordering::SeqCst);
        if let Some(mut child) = lock(&self.child).take() {
            let _ = child.start_kill();
        }
        let _ = self.close_input().now_or_never();
    }

    fn failure(&self) -> BackendError {
        lock(&self.failure).clone().unwrap_or(BackendError::Dropped)
    }

    async fn read(self: Arc<Self>, mut lines: Lines, listener: Arc<dyn Listener>) {
        let failure = loop {
            match lines.next().await {
                Line::Text(text) => self.take(&text, listener.as_ref()).await,
                Line::TooLong => break reply_too_large(),
                Line::End => break BackendError::Dropped,
            }
        };
        let too_long = failure != BackendError::Dropped;
        *lock(&self.failure) = Some(failure.clone());
        self.closed.store(true, Ordering::SeqCst);
        // Dropping the waiting answers makes each call fail with why the process ended.
        lock(&self.pending).clear();
        if let Some((_, sender)) = lock(&self.route).as_ref() {
            let _ = sender.send(Inbound::Closed { too_long });
        }
        // A line past the limit leaves the rest unreadable, so the process is stopped.
        if too_long {
            self.stop().await;
        } else if let Some(mut child) = lock(&self.child).take() {
            let _ = child.start_kill();
        }
    }

    async fn take(&self, text: &str, listener: &dyn Listener) {
        let Ok(message) = serde_json::from_str::<Value>(text) else {
            return;
        };
        if let Some(session) = message
            .get("session_id")
            .and_then(Value::as_str)
            .filter(|session| !session.is_empty())
        {
            let mut live = lock(&self.live);
            if live.session.is_none() {
                live.session = Some(session.to_owned());
            }
        }
        match message.get("type").and_then(Value::as_str) {
            Some("control_response") => self.answered(&message),
            Some("control_request") => self.asked(message).await,
            Some("control_cancel_request") => {
                if let Some(id) = message.get("request_id").and_then(Value::as_str) {
                    let _ = self.deliver(Inbound::Cancelled { id: id.to_owned() });
                }
            }
            Some("rate_limit_event") => listener.rate_limits(&message),
            Some("command_lifecycle") => {
                // A carried message Claude Code dropped will never run, so it is sent again.
                if message.get("state").and_then(Value::as_str) == Some("cancelled")
                    && let Some(uuid) = message.get("command_uuid").and_then(Value::as_str)
                {
                    lock(&self.live).carried.retain(|sent| sent.uuid != uuid);
                }
                let _ = self.deliver(Inbound::Line(message));
            }
            _ => {
                let _ = self.deliver(Inbound::Line(message));
            }
        }
    }

    /// An answer to one of Mosspit's requests. Claude Code also repeats Mosspit's own answers
    /// to its requests, which match nothing here and are dropped.
    fn answered(&self, message: &Value) {
        let Some(response) = message.get("response") else {
            return;
        };
        let Some(id) = response.get("request_id").and_then(Value::as_str) else {
            return;
        };
        let Some(sender) = lock(&self.pending).remove(id) else {
            return;
        };
        let answer = match response.get("subtype").and_then(Value::as_str) {
            Some("success") => Ok(response.get("response").cloned().unwrap_or(Value::Null)),
            _ => Err(response
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()),
        };
        let _ = sender.send(answer);
    }

    /// A tool's request goes to the conversation. Any other request is refused, so nothing is
    /// ever granted without the person.
    async fn asked(&self, message: Value) {
        let Some(id) = message.get("request_id").and_then(Value::as_str) else {
            return;
        };
        let id = id.to_owned();
        let request = message.get("request").cloned().unwrap_or(Value::Null);
        if request.get("subtype").and_then(Value::as_str) != Some("can_use_tool") {
            self.respond_error(&id, "Mosspit doesn't handle this request.")
                .await;
            return;
        }
        if self
            .deliver(Inbound::Ask {
                id: id.clone(),
                request,
            })
            .is_some()
        {
            let _ = self.respond(&id, deny(NOBODY)).await;
        }
    }
}

/// A step under way that a process can't go on without. Given up before it is done, it ends
/// the process.
pub struct Unfinished<'a>(Option<&'a Process>);

impl<'a> Unfinished<'a> {
    pub fn new(process: &'a Process) -> Self {
        Self(Some(process))
    }

    pub fn done(mut self) {
        self.0 = None;
    }
}

impl Drop for Unfinished<'_> {
    fn drop(&mut self) {
        if let Some(process) = self.0 {
            process.end();
        }
    }
}

/// The answer that refuses a tool.
pub fn deny(message: &str) -> Value {
    json!({ "behavior": "deny", "message": message })
}

/// A new random UUID, the form Claude Code takes for a message's id.
pub fn new_uuid() -> String {
    let mut bytes = [0u8; 16];
    let filled = std::fs::File::open("/dev/urandom")
        .and_then(|mut file| std::io::Read::read_exact(&mut file, &mut bytes))
        .is_ok();
    if !filled {
        use std::hash::{BuildHasher, Hasher};
        static COUNT: AtomicU64 = AtomicU64::new(0);
        for half in bytes.chunks_mut(8) {
            let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
            hasher.write_u64(COUNT.fetch_add(1, Ordering::Relaxed));
            hasher.write_u128(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|elapsed| elapsed.as_nanos())
                    .unwrap_or_default(),
            );
            half.copy_from_slice(&hasher.finish().to_le_bytes());
        }
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

/// Whether text is a UUID in its usual written form.
pub fn is_uuid(text: &str) -> bool {
    text.len() == 36
        && text.char_indices().all(|(at, c)| match at {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;

    const SOON: Duration = Duration::from_secs(5);

    struct Quiet;
    impl Listener for Quiet {
        fn rate_limits(&self, _: &Value) {}
    }

    /// A real program that runs on and never reads its input, with its process id.
    fn unreading(call_timeout: Duration) -> (Arc<Process>, u32) {
        let mut child = tokio::process::Command::new("sleep")
            .arg("30")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let id = child.id().unwrap();
        let pipes = Pipes {
            reader: Box::new(child.stdout.take().unwrap()),
            writer: Box::new(child.stdin.take().unwrap()),
            child: Some(child),
        };
        let launch = Launch::probe(std::path::Path::new("/"));
        let process = Process::start(pipes, launch, call_timeout, Arc::new(Quiet));
        (process, id)
    }

    /// Starts writing a message larger than a pipe holds, as one with an image is.
    async fn write_too_much(
        process: &Arc<Process>,
    ) -> tokio::task::JoinHandle<Result<(), BackendError>> {
        let writing = process.clone();
        let write = tokio::spawn(async move {
            let content = json!("x".repeat(200_000));
            writing.send_user(&new_uuid(), content).await
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!write.is_finished(), "the message fitted in the pipe");
        write
    }

    /// Waits for the program itself to be gone.
    async fn gone(id: u32) {
        let running = || {
            std::fs::read_to_string(format!("/proc/{id}/stat"))
                .is_ok_and(|stat| !stat.contains(") Z "))
        };
        let started = Instant::now();
        while running() {
            assert!(started.elapsed() < SOON, "the program still runs");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn a_write_nothing_reads_is_given_up_and_ends_the_process() {
        let (process, id) = unreading(Duration::from_millis(300));
        let write = write_too_much(&process).await;
        let written = tokio::time::timeout(SOON, write).await.unwrap().unwrap();
        assert_eq!(written, Err(BackendError::TimedOut));
        gone(id).await;
    }

    #[tokio::test]
    async fn a_write_its_caller_gives_up_on_ends_the_process() {
        let (process, id) = unreading(Duration::from_secs(60));
        let write = write_too_much(&process).await;
        write.abort();
        gone(id).await;
    }

    #[tokio::test]
    async fn nothing_is_written_after_half_a_line() {
        let (ours, mut theirs) = tokio::io::duplex(1_000);
        let (reader, writer) = tokio::io::split(ours);
        let pipes = Pipes {
            reader: Box::new(reader),
            writer: Box::new(writer),
            child: None,
        };
        let launch = Launch::probe(std::path::Path::new("/"));
        let process = Process::start(pipes, launch, SOON, Arc::new(Quiet));
        let write = write_too_much(&process).await;
        write.abort();
        assert!(write.await.is_err());
        // It reads again, too late for the rest of the line.
        let reading =
            tokio::spawn(async move { tokio::io::copy(&mut theirs, &mut tokio::io::sink()).await });
        let after = process.write(&json!({})).await;
        assert_eq!(after, Err(BackendError::Dropped));
        reading.abort();
    }

    #[tokio::test]
    async fn a_process_counts_as_closed_from_the_start_of_its_stop() {
        let (process, id) = unreading(Duration::from_secs(60));
        let stopped = process.clone();
        let stopping = tokio::spawn(async move { stopped.stop().await });
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(process.is_closed(), "a new turn would take it");
        assert!(!stopping.is_finished());
        stopping.await.unwrap();
        gone(id).await;
    }

    #[tokio::test]
    async fn stopping_and_killing_end_a_process_whose_write_is_stuck() {
        for kill in [false, true] {
            let (process, id) = unreading(Duration::from_secs(60));
            let write = write_too_much(&process).await;
            let end = async {
                if kill {
                    process.kill().await;
                } else {
                    process.stop().await;
                }
            };
            tokio::time::timeout(SOON, end).await.expect("it returns");
            let written = tokio::time::timeout(SOON, write).await.unwrap().unwrap();
            assert_eq!(written, Err(BackendError::Dropped));
            gone(id).await;
        }
    }

    #[test]
    fn new_uuids_are_uuids_and_differ() {
        let one = new_uuid();
        let two = new_uuid();
        assert!(is_uuid(&one), "{one}");
        assert_ne!(one, two);
        assert_eq!(&one[14..15], "4");
    }

    #[test]
    fn only_a_uuid_is_a_uuid() {
        assert!(is_uuid("fef08aa1-30e9-4023-b634-30a5c9919a46"));
        for text in [
            "",
            "fef08aa1-30e9-4023-b634-30a5c9919a4",
            "fef08aa1-30e9-4023-b634-30a5c9919a46 ",
            "--dangerously-skip-permissions-xxxxx",
            "fef08aa1_30e9_4023_b634_30a5c9919a46",
            "zef08aa1-30e9-4023-b634-30a5c9919a46",
        ] {
            assert!(!is_uuid(text), "{text:?}");
        }
    }
}
