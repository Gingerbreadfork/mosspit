//! What sets Codex's app server apart on the shared JSON-RPC connection: threads name the
//! conversation, and the requests it may ask and how each is refused.

use serde_json::{Value, json};

pub use crate::adapters::local::rpc::{CallError, Connection, Inbound, Listener, Protocol};

/// The requests a conversation shows to the person.
pub const ASKED: [&str; 3] = [
    "item/commandExecution/requestApproval",
    "item/fileChange/requestApproval",
    "item/tool/requestUserInput",
];

/// How Mosspit speaks to Codex's app server.
pub fn protocol() -> Protocol {
    Protocol {
        who: "Codex".to_owned(),
        jsonrpc: false,
        route_key: "threadId",
        asked: &ASKED,
        refusal,
    }
}

/// The answer that grants nothing, for a request no conversation can show.
pub fn refusal(method: &str) -> Option<Value> {
    match method {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            Some(json!({ "decision": "cancel" }))
        }
        "item/tool/requestUserInput" => Some(json!({ "answers": {} })),
        "item/permissions/requestApproval" => Some(json!({ "permissions": {}, "scope": "turn" })),
        "mcpServer/elicitation/request" => Some(json!({ "action": "decline" })),
        "item/tool/call" => Some(json!({ "contentItems": [], "success": false })),
        _ => None,
    }
}
