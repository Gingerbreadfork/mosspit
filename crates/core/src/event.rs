//! The shared events every adapter translates its backend's messages into.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::attachment::Attachment;
use crate::ids::{BotId, RequestId, ToolCallId};

/// Something that happened during a turn.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BackendEvent {
    /// The user's message that starts a turn. Written by the engine, never by an adapter.
    UserMessage {
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<Attachment>,
        /// The bot that passed this message on, when another bot wrote it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<Sender>,
    },
    TurnStarted,
    /// A piece of the reply.
    Text {
        delta: String,
    },
    /// A piece of the model's reasoning.
    Reasoning {
        delta: String,
    },
    ToolStarted {
        id: ToolCallId,
        name: String,
        /// The command or arguments, short enough for one row.
        input: String,
    },
    ToolProgress {
        id: ToolCallId,
        output: String,
    },
    ToolFinished {
        id: ToolCallId,
        ok: bool,
        /// A short result such as "12 matches" or "3 of 20 failed".
        summary: String,
    },
    /// The backend is waiting on the user.
    RequestOpened {
        id: RequestId,
        kind: RequestKind,
        /// What is being asked, in one sentence.
        summary: String,
        /// The exact command or action, when there is one.
        command: Option<String>,
        /// The answers the backend accepts, in its own words.
        choices: Vec<String>,
        /// True when the backend marked the command as dangerous.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        flagged: bool,
    },
    /// A request was answered, withdrawn or timed out.
    RequestClosed {
        id: RequestId,
        outcome: RequestOutcome,
    },
    Usage(Usage),
    TurnEnded {
        reason: EndReason,
    },
    /// The backend reported a failure. The turn is over.
    Error {
        message: String,
        code: Option<u16>,
    },
    /// Events were missed and can't be replayed.
    Gap,
    /// The user changed the bot's role or instructions. Written by the engine, never by an adapter.
    IdentityChanged {
        /// The new role when it changed, empty when it was removed.
        role: Option<String>,
        instructions: bool,
    },
    /// Takes the user's message numbered `from` and everything after it out of the
    /// conversation. Written by the engine, never by an adapter.
    TakenBack {
        from: u64,
    },
    /// The person's messages that join the turn under way, in order. With `cut`, the bot's
    /// last message keeps its first `cut` bytes and the rest follows the messages as a new
    /// message. Written by the engine, never by an adapter.
    Interjected {
        texts: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cut: Option<usize>,
        /// Each message's attachments, in the order of `texts`.
        #[serde(default, skip_serializing_if = "no_attachments")]
        attachments: Vec<Vec<Attachment>>,
    },
    /// Everything before this was copied from a conversation held elsewhere when it was
    /// continued here. Written by the engine, never by an adapter.
    Continued,
    /// How a run that was given messages while it ran came to its end. It comes just before
    /// the run's last events and is never stored.
    Settled {
        /// The text of the run's last reply.
        output: Option<String>,
        /// The messages the run never read, oldest first, joined by newlines.
        unread: Option<String>,
    },
    /// The run read the oldest message it was sent while it ran. It is never stored.
    Read,
    /// What the backend says the turn cost. It comes just before the turn's usage and is
    /// never stored.
    Charged {
        micros: crate::cost::Micros,
    },
    /// The backend couldn't carry on the conversation's session, so it starts a new one
    /// without the earlier messages.
    StartedFresh,
    /// The bot now runs on `to`, a backend and model in words. With `fresh` its next turn
    /// starts a new session there. Written by the engine, never by an adapter.
    Moved {
        to: String,
        fresh: bool,
    },
    /// The turn's reply was passed on to another bot. `held` says it waits for that bot to
    /// finish what it is doing. Written by the engine, never by an adapter.
    Passed {
        to: BotId,
        name: String,
        look: String,
        held: bool,
    },
    /// The turn's reply was addressed to another bot but not passed on. Written by the
    /// engine, never by an adapter.
    NotPassed {
        why: NotPassed,
    },
}

/// The bot a passed message came from, as it was when it was passed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sender {
    pub bot: BotId,
    pub name: String,
    /// The seed of its face, never empty.
    pub look: String,
    /// How many passes between bots led to this message.
    pub passes: u32,
    /// The bots the sending turn could pass to, so the receiving turn's can be worked out.
    pub may_pass_to: Vec<BotId>,
    /// Every pass made for the person's request so far, as the bot that passed and the bot
    /// it passed to. A bot passes to another only once for a request.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub passed: Vec<(BotId, BotId)>,
}

/// Why a reply addressed to another bot wasn't passed on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NotPassed {
    /// It has been passed between bots as many times as Mosspit allows.
    Limit { passes: u32 },
    /// The bot was deleted.
    Gone { name: String },
    /// Delivering it failed.
    Failed { name: String, reason: String },
}

fn no_attachments(attachments: &[Vec<Attachment>]) -> bool {
    attachments.iter().all(Vec::is_empty)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum RequestKind {
    Approval,
    Question,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestOutcome {
    Allowed,
    Denied,
    Answered,
    Withdrawn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum EndReason {
    Completed,
    /// The user or the client stopped it.
    Stopped,
    /// The reply hit the token limit.
    Truncated,
}

/// Token counts for a turn. A count the backend didn't report is `None`, never zero.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Usage {
    pub input_tokens: Option<u64>,
    /// Includes reasoning tokens.
    pub output_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
    /// The part of `input_tokens` served from the provider's cache.
    pub cached_input_tokens: Option<u64>,
}

/// An event with the backend's own sequence number, when it has one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    pub remote_seq: Option<u64>,
    pub event: BackendEvent,
}

impl Envelope {
    pub fn new(event: BackendEvent) -> Self {
        Self {
            remote_seq: None,
            event,
        }
    }

    pub fn sequenced(remote_seq: u64, event: BackendEvent) -> Self {
        Self {
            remote_seq: Some(remote_seq),
            event,
        }
    }
}
