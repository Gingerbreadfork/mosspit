//! An app server in memory for tests, on the shared in-memory program, answering
//! `initialize` as Codex does.

use serde_json::json;

pub use crate::adapters::local::memory::{Launches, MemoryLauncher, Peer};

impl Peer {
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
}
