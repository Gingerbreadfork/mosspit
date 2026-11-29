//! An app server in memory for tests. Each launch hands the test a `Peer`, which reads what
//! Mosspit wrote and answers as Codex would, following the test's script.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, WriteHalf};
use tokio::sync::mpsc;

use super::transport::{Launcher, Line, Lines, NOT_FOUND, Pipes};
use crate::backend::BackendError;

const BUFFER: usize = 1 << 20;
const WAIT: Duration = Duration::from_secs(5);

/// Starts app servers in memory.
pub struct MemoryLauncher {
    found: AtomicBool,
    launches: Mutex<Option<mpsc::UnboundedSender<Peer>>>,
}

/// The app servers a `MemoryLauncher` started, in order.
pub struct Launches(mpsc::UnboundedReceiver<Peer>);

impl Launches {
    /// The next app server started, waiting for it.
    pub async fn next(&mut self) -> Peer {
        tokio::time::timeout(WAIT, self.0.recv())
            .await
            .expect("Codex was started in time")
            .expect("the launcher is still there")
    }

    /// Whether an app server was started that the test hasn't taken.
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

    /// A launcher for a computer without Codex.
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
            return Err(BackendError::InvalidRequest(NOT_FOUND.to_owned()));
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

/// The app server's side of one launch.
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
        self.send(json!({ "id": call["id"], "error": { "code": -32600, "message": message } }))
            .await;
    }

    /// Sends a notification.
    pub async fn notify(&mut self, method: &str, params: Value) {
        self.send(json!({ "method": method, "params": params }))
            .await;
    }

    /// Answers `initialize` as Codex 0.167.0 does and takes `initialized`.
    pub async fn start(&mut self) {
        let call = self.expect("initialize").await;
        self.reply(
            &call,
            json!({
                "userAgent": "mosspit/0.167.0 (Linux 1.0; x86_64) xterm (mosspit; 0.1.0)",
                "codexHome": "/home/me/.codex",
                "platformFamily": "unix",
                "platformOs": "linux",
            }),
        )
        .await;
        self.expect("initialized").await;
    }

    /// Ends the app server, as if its process died.
    pub fn die(self) {}
}
