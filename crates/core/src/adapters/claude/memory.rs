//! Claude Code in memory for tests. Each launch hands the test a `Peer` with the launch it
//! was started for, which reads what Mosspit wrote and answers as Claude Code would.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;
use tokio::io::{AsyncWriteExt, WriteHalf};
use tokio::sync::mpsc;

use super::launch::{Launch, Launcher, NOT_FOUND};
use crate::adapters::local::transport::{Line, Lines, Pipes};
use crate::backend::BackendError;

const BUFFER: usize = 1 << 20;
const WAIT: Duration = Duration::from_secs(5);

pub struct MemoryLauncher {
    found: AtomicBool,
    launches: Mutex<mpsc::UnboundedSender<Peer>>,
}

/// The processes a `MemoryLauncher` started, in order.
pub struct Launches(mpsc::UnboundedReceiver<Peer>);

impl Launches {
    pub async fn next(&mut self) -> Peer {
        tokio::time::timeout(WAIT, self.0.recv())
            .await
            .expect("Claude Code was started in time")
            .expect("the launcher is still there")
    }

    /// Whether a process was started that the test hasn't taken.
    pub fn any(&mut self) -> bool {
        !self.0.is_empty()
    }
}

impl MemoryLauncher {
    pub fn new() -> (Arc<Self>, Launches) {
        let (sender, receiver) = mpsc::unbounded_channel();
        let launcher = Arc::new(Self {
            found: AtomicBool::new(true),
            launches: Mutex::new(sender),
        });
        (launcher, Launches(receiver))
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

    async fn launch(&self, launch: &Launch) -> Result<Pipes, BackendError> {
        if !self.found() {
            return Err(BackendError::InvalidRequest(NOT_FOUND.to_owned()));
        }
        let (ours, theirs) = tokio::io::duplex(BUFFER);
        let (reader, writer) = tokio::io::split(ours);
        let (their_reader, their_writer) = tokio::io::split(theirs);
        let peer = Peer {
            launch: launch.clone(),
            lines: Lines::new(Box::new(their_reader), usize::MAX / 2),
            writer: their_writer,
        };
        let _ = self.launches.lock().unwrap().send(peer);
        Ok(Pipes {
            reader: Box::new(reader),
            writer: Box::new(writer),
            child: None,
        })
    }
}

/// Claude Code's side of one launch.
pub struct Peer {
    pub launch: Launch,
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

    /// Whether Mosspit writes nothing for a short while.
    pub async fn quiet(&mut self) -> bool {
        tokio::time::timeout(Duration::from_millis(150), self.lines.next())
            .await
            .is_err()
    }

    /// Whether Mosspit closed its input, waiting for it.
    pub async fn closed(&mut self) -> bool {
        matches!(
            tokio::time::timeout(WAIT, self.lines.next()).await,
            Ok(Line::End)
        )
    }

    pub async fn send_raw(&mut self, line: &str) {
        self.writer
            .write_all(format!("{line}\n").as_bytes())
            .await
            .expect("Mosspit is reading");
        self.writer.flush().await.unwrap();
    }

    pub async fn send(&mut self, message: Value) {
        self.send_raw(&message.to_string()).await;
    }

    /// Ends the process, as if it died.
    pub fn die(self) {}
}
