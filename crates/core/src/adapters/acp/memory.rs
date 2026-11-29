//! An agent in memory for tests, on the shared in-memory program, answering as the agent in
//! the recordings did.

use serde_json::{Value, json};

pub use crate::adapters::local::memory::{Launches, MemoryLauncher, Peer};

impl Peer {
    /// Answers `initialize` as the recorded agent did, saying whether it loads sessions.
    pub async fn start_agent(&mut self, load: bool) -> Value {
        let call = self.expect("initialize").await;
        self.reply(
            &call,
            json!({
                "protocolVersion": 1,
                "agentCapabilities": {
                    "loadSession": load,
                    "promptCapabilities": { "embeddedContext": true, "image": true },
                },
                "authMethods": [],
                "agentInfo": { "name": "OpenCode", "version": "2.3.2" },
            }),
        )
        .await;
        call
    }

    /// Answers `session/new` with a session and the recorded agent's three options.
    pub async fn new_session(&mut self, session: &str) -> Value {
        let call = self.expect("session/new").await;
        self.reply(
            &call,
            json!({ "sessionId": session, "configOptions": options("opencode/big-pickle") }),
        )
        .await;
        call
    }

    /// Sends one `session/update`.
    pub async fn update(&mut self, session: &str, update: Value) {
        self.send(json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": { "sessionId": session, "update": update },
        }))
        .await;
    }

    /// Sends a piece of the reply.
    pub async fn say(&mut self, session: &str, text: &str) {
        self.update(
            session,
            json!({
                "sessionUpdate": "agent_message_chunk",
                "messageId": "m1",
                "content": { "type": "text", "text": text },
            }),
        )
        .await;
    }

    /// Ends a prompt with a reason.
    pub async fn end_turn(&mut self, call: &Value, reason: &str) {
        self.reply(
            call,
            json!({ "stopReason": reason, "usage": { "inputTokens": 10, "outputTokens": 2, "totalTokens": 12 } }),
        )
        .await;
    }
}

/// The recorded agent's options with the model set to `model`.
pub fn options(model: &str) -> Value {
    json!([
        { "id": "model", "name": "Model", "category": "model", "type": "select",
          "currentValue": model,
          "options": [
            { "value": "opencode/big-pickle", "name": "opencode/Big Pickle" },
            { "value": "opencode/seaglass-alpha-free", "name": "opencode/Seaglass Alpha Free" }
          ] },
        { "id": "effort", "name": "Thinking", "category": "thought_level", "type": "select",
          "currentValue": "default",
          "options": [
            { "value": "default", "name": "Default" },
            { "value": "high", "name": "High" }
          ] },
        { "id": "mode", "name": "Session Mode", "category": "mode", "type": "select",
          "currentValue": "build",
          "options": [
            { "value": "build", "name": "Build" },
            { "value": "plan", "name": "Plan" }
          ] }
    ])
}
