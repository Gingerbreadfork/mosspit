//! A program in memory for tests. Each launch hands the test a `Peer`, which reads what
//! Mosspit wrote and answers as the program would, following the test's script.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, WriteHalf};
use tokio::sync::mpsc;

use super::transport::{Launcher, Line, Lines, Pipes};
use crate::backend::BackendError;

const BUFFER: usize = 1 << 20;
const WAIT: Duration = Duration::from_secs(5);

/// Starts programs in memory.
pub struct MemoryLauncher {
    found: AtomicBool,
    launches: Mutex<Option<mpsc::UnboundedSender<Peer>>>,
}

/// The programs a `MemoryLauncher` started, in order.
pub struct Launches(mpsc::UnboundedReceiver<Peer>);

impl Launches {
    /// The next program started, waiting for it.
    pub async fn next(&mut self) -> Peer {
        tokio::time::timeout(WAIT, self.0.recv())
            .await
            .expect("the program was started in time")
            .expect("the launcher is still there")
    }

    /// Whether a program was started that the test hasn't taken.
    pub fn any(&mut self) -> bool {
        !self.0.is_empty()
    }
}

impl MemoryLauncher {
    pub fn new() -> (Arc<Self>, Launches) {
        let (sender, receiver) = mpsc::unbounded_channel();
        let launcher = Arc::new(Self {
            found: AtomicBool::new(true),
            launches: Mutex::new(Some(sender)),
        });
        (launcher, Launches(receiver))
    }

    /// A launcher for a computer without the program.
    pub fn missing() -> Arc<Self> {
        let (launcher, _) = Self::new();
        launcher.found.store(false, Ordering::SeqCst);
        launcher
    }

    pub fn set_found(&self, found: bool) {
        self.found.store(found, Ordering::SeqCst);
    }
}

#[async_trait]
impl Launcher for MemoryLauncher {
    fn found(&self) -> bool {
        self.found.load(Ordering::SeqCst)
    }

    async fn launch(&self) -> Result<Pipes, BackendError> {
        if !self.found() {
            return Err(BackendError::InvalidRequest(
                "The program isn't on this computer.".to_owned(),
            ));
        }
        let (ours, theirs) = tokio::io::duplex(BUFFER);
        let (reader, writer) = tokio::io::split(ours);
        let (their_reader, their_writer) = tokio::io::split(theirs);
        let peer = Peer {
            lines: Lines::new(Box::new(their_reader), usize::MAX / 2),
            writer: their_writer,
        };
        let sender = self.launches.lock().unwrap().clone();
        if let Some(sender) = sender {
            let _ = sender.send(peer);
        }
        Ok(Pipes {
            reader: Box::new(reader),
            writer: Box::new(writer),
            child: None,
        })
    }
}

/// The program's side of one launch.
pub struct Peer {
    lines: Lines,
    writer: WriteHalf<tokio::io::DuplexStream>,
}

impl Peer {
    /// The next message Mosspit wrote.
    pub async fn recv(&mut self) -> Value {
        let line = tokio::time::timeout(WAIT, self.lines.next())
            .await
            .expect("Mosspit wrote in time");
        match line {
            Line::Text(text) => serde_json::from_str(&text).expect("Mosspit writes JSON"),
            other => panic!("Mosspit's output ended: {other:?}"),
        }
    }

    /// The next message, which must be a call or notification of `method`.
    pub async fn expect(&mut self, method: &str) -> Value {
        let message = self.recv().await;
        assert_eq!(message["method"], method, "{message}");
        message
    }

    /// Whether Mosspit writes nothing for a short while.
    pub async fn quiet(&mut self) -> bool {
        tokio::time::timeout(Duration::from_millis(150), self.lines.next())
            .await
            .is_err()
    }

    /// Whether Mosspit has let go of the program, waiting for it.
    pub async fn ended(&mut self) -> bool {
        let line = tokio::time::timeout(WAIT, self.lines.next()).await;
        matches!(line, Ok(Line::End))
    }

    pub async fn send(&mut self, message: Value) {
        let mut line = serde_json::to_vec(&message).unwrap();
        line.push(b'\n');
        self.send_raw(&line).await;
    }

    pub async fn send_raw(&mut self, bytes: &[u8]) {
        self.writer
            .write_all(bytes)
            .await
            .expect("Mosspit is reading");
        self.writer.flush().await.unwrap();
    }

    /// Answers a call.
    pub async fn reply(&mut self, call: &Value, result: Value) {
        self.send(json!({ "id": call["id"], "result": result }))
            .await;
    }

    /// Refuses a call.
    pub async fn refuse(&mut self, call: &Value, message: &str) {
        self.refuse_with(call, -32600, message).await;
    }

    /// Refuses a call with the given error code.
    pub async fn refuse_with(&mut self, call: &Value, code: i64, message: &str) {
        self.send(json!({ "id": call["id"], "error": { "code": code, "message": message } }))
            .await;
    }

    /// Sends a notification.
    pub async fn notify(&mut self, method: &str, params: Value) {
        self.send(json!({ "method": method, "params": params }))
            .await;
    }

    /// Ends the program, as if its process died.
    pub fn die(self) {}
}
