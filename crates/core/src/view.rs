//! What the UI draws. The engine sends these, and the UI holds no protocol logic.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::adapters::acp::{AgentBackendView, AgentSettings};
use crate::adapters::claude::ClaudeStatus;
use crate::adapters::codex::{CodexSettings, CodexStatus};
use crate::attachment::Attachment;
use crate::backend::{BackendKind, Capabilities};
use crate::cost::{Cost, Micros, Price};
use crate::event::{RequestKind, Usage};
use crate::ids::{BackendId, BotId, GroupId, RequestId, ScheduleId, SessionId};
use crate::notify::Moment;
use crate::run_state::RunState;
use crate::schedule::{CatchUp, Repeat};
use crate::store::{Density, RunKind};
use crate::thread::{LastTurn, RequestView, ThreadItem, ThreadPatch, WaitingView};

/// One bot in the list. Its title and run state are those of its current conversation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BotView {
    pub id: BotId,
    /// The current conversation, the only one that can be sent to.
    pub conversation: SessionId,
    /// How many conversations the bot has.
    pub conversations: u32,
    pub name: String,
    /// The task, taken from the first message.
    pub title: String,
    pub state: RunState,
    /// When the state last changed.
    pub state_since_ms: i64,
    /// A short fact for the row: the running tool, what a request asks, or an error.
    pub detail: Option<String>,
    /// True from a stop request until the turn ends or the stop times out.
    pub stopping: bool,
    /// True while a turn is running and its last tool call failed.
    pub strained: bool,
    /// How many tool calls of the running turn have worked so far.
    pub worked: u32,
    pub density: Density,
    pub backend: BackendId,
    pub backend_label: String,
    pub model: Option<String>,
    /// One line saying what the bot is for. Empty when it has none.
    pub role: String,
    /// The group it is in, if any.
    pub group: Option<GroupId>,
    /// The seed the bot's face is drawn from. Never empty: it falls back to the name.
    pub look: String,
    /// Whether a message sent while the bot works goes to the running turn. When false it
    /// is held and sent when the turn ends.
    pub steers: bool,
    /// Where a bot on Codex or Claude Code works and what it may do. None on other backends.
    pub codex: Option<CodexSettings>,
    /// Where a bot on an agent works and the options it chose. None on other backends.
    pub agent: Option<AgentSettings>,
    /// The thinking effort of a bot on ChatGPT, Claude Code or an OpenAI-compatible server,
    /// empty for the default. An agent keeps its own among its options.
    pub effort: String,
    /// The Hermes bot it runs on, empty for the server's default agent.
    pub handle: String,
    /// Why its backend and model can't change now, in one sentence. None when they can.
    pub unmovable: Option<String>,
}

/// One group of bots, in the order the person keeps them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct GroupView {
    pub id: GroupId,
    pub name: String,
}

/// One Hermes server's section of the rail.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HermesSectionView {
    pub backend: BackendId,
    pub label: String,
    /// The server's default agent first, then the Hermes bots added to it.
    pub agents: Vec<HermesAgentView>,
}

/// One Hermes agent: the server's default agent or a Hermes bot added to the list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HermesAgentView {
    /// The Hermes bot's handle, empty for the default agent.
    pub handle: String,
    /// The default agent is named after the server, a Hermes bot by its handle.
    pub name: String,
    pub look: String,
    /// The conversations Mosspit started or continued with this agent, newest first.
    pub conversations: Vec<HermesConversationView>,
}

/// A conversation Mosspit started or continued in a Hermes section.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HermesConversationView {
    /// The row the rest of the UI treats as a bot's. Its id is the conversation's own.
    pub row: BotView,
    /// The server's id for it, once it has one.
    pub remote_id: Option<String>,
    /// Where the conversation it continues came from, in the server's words. Empty when it
    /// was started here.
    pub continued_from: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// A conversation a Hermes server holds from elsewhere, such as its command line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RemoteConversationView {
    pub id: String,
    /// Where it came from, in the server's words, such as `cli` or `telegram`.
    pub source: String,
    /// Its title, or the start of its first message.
    pub title: String,
    pub message_count: u32,
    pub started_at_ms: i64,
    pub last_active_ms: i64,
}

/// What an agent can use: its toolsets and skills as its server lists them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AbilitiesView {
    /// False for a chat backend, which gives its bots no tools. Nothing is read then.
    pub hermes: bool,
    /// In the server's order.
    pub toolsets: Vec<ToolsetView>,
    /// Why the toolsets couldn't be read, as the sentence to show.
    pub toolsets_error: Option<String>,
    /// In the server's order.
    pub skills: Vec<SkillView>,
    /// Why the skills couldn't be read, as the sentence to show.
    pub skills_error: Option<String>,
}

/// A group of tools an agent's server can give it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ToolsetView {
    pub name: String,
    /// The server's label in plain words.
    pub label: String,
    /// Whether the agent has it on the connection Mosspit uses.
    pub enabled: bool,
    pub configured: bool,
    pub tools: Vec<String>,
}

/// A skill an agent can load.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SkillView {
    pub name: String,
    pub description: String,
    pub category: Option<String>,
}

/// One schedule in the rail, with its latest run's row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ScheduleView {
    pub id: ScheduleId,
    pub bot: BotId,
    pub bot_name: String,
    /// The bot's face.
    pub look: String,
    pub name: String,
    /// What the bot is sent each time.
    pub message: String,
    pub repeat: Repeat,
    /// The rule in words, such as "Weekdays at 09:00".
    pub rule_text: String,
    pub catch_up: CatchUp,
    pub paused: bool,
    /// The error its last run ended with, when it paused itself after failing too often.
    pub pause_reason: Option<String>,
    /// Runs in a row that ended stuck.
    pub failures: u32,
    /// When it next comes due. None while paused or once it won't come due again.
    pub next_due_ms: Option<i64>,
    /// A once that has had its occurrence.
    pub done: bool,
    /// How many times it has come due or been run by hand, whatever became of each.
    pub runs: u32,
    /// When the newest run that ran started.
    pub last_ran_ms: Option<i64>,
    /// The newest record of any kind.
    pub last: Option<LastRunView>,
    /// The newest run's conversation, drawn like a bot's row. Its id is the conversation's own,
    /// its name and face the bot's, and its title the schedule's name.
    pub row: Option<BotView>,
    /// Older runs' rows with a turn under way, working or waiting on the person. An older
    /// run's unread result is left to the Runs tab, since the newest run supersedes it.
    pub awake: Vec<BotView>,
    pub created_at_ms: i64,
}

/// The newest time a schedule came due, in brief.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LastRunView {
    pub kind: RunKind,
    pub due_ms: i64,
    pub at_ms: i64,
    pub late: bool,
}

/// How a run ended, or where it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum RunEnding {
    Working,
    Waiting,
    Finished,
    Stuck,
    Stopped,
    Skipped,
    Missed,
}

/// One time a schedule came due or was run by hand.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RunView {
    pub id: i64,
    pub due_ms: i64,
    pub at_ms: i64,
    pub ending: RunEnding,
    /// Why it was skipped or what it got stuck on. Empty otherwise.
    pub reason: String,
    /// It ran late because Mosspit wasn't running or the computer was asleep when it came due.
    pub late: bool,
    /// Started with Run now.
    pub manual: bool,
    /// What its conversation cost. None for a run that has no conversation.
    pub spend: Option<SpendView>,
    /// Its conversation's row. None for a skipped or missed run.
    pub row: Option<BotView>,
}

/// A schedule's newest runs, the newest first, and what every run it had cost in all.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ScheduleRunsView {
    pub runs: Vec<RunView>,
    /// How many runs there have been, which can be more than are listed.
    pub count: u32,
    pub total: SpendView,
}

/// When a rule would next come due if it were saved now, and the rule in words.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SchedulePreview {
    pub next_due_ms: Option<i64>,
    pub rule_text: String,
}

/// A bot's identity, with the exact text sent to the model from it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct IdentityView {
    pub name: String,
    pub role: String,
    pub instructions: String,
    /// Never empty: it falls back to the name.
    pub look: String,
    pub model: Option<String>,
    /// What is sent ahead of the conversation, or none for a bot with no role or instructions.
    pub sent: Option<String>,
}

/// One of a bot's conversations, for the list of them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConversationView {
    pub id: SessionId,
    /// Taken from the first message. Empty until one is sent.
    pub title: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub state: RunState,
    /// True for the bot's current conversation.
    pub current: bool,
}

/// A new trial: its row, for the run state, and its empty conversation. A trial has no bot,
/// so its row's `id` holds the trial's own id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TrialView {
    pub bot: BotView,
    pub thread: ThreadView,
}

/// One configured backend.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BackendView {
    pub id: BackendId,
    pub kind: BackendKind,
    pub label: String,
    pub base_url: String,
    pub has_key: bool,
    pub capabilities: Option<Capabilities>,
    /// Whether the note about Mosspit is sent with every turn.
    pub note_on: bool,
    /// The note as it is sent, the default for the kind until the person writes their own.
    pub note: String,
    pub note_default: String,
    /// What Mosspit last found of Codex and the account, for a Codex backend.
    pub codex: Option<CodexStatus>,
    /// What Mosspit last found of Claude Code and the account, for a Claude Code backend.
    pub claude: Option<ClaudeStatus>,
    /// The agent and what Mosspit last found of it, for an agent backend.
    pub acp: Option<AgentBackendView>,
}

/// A whole conversation, sent when a session is opened.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ThreadView {
    pub session: SessionId,
    pub items: Vec<ThreadItem>,
    pub request: Option<RequestView>,
    pub draft: String,
    /// The attachments in the draft, in the order they were added.
    pub draft_attachments: Vec<Attachment>,
    /// The number of the last event in `items`. Updates at or below it are already included.
    pub last_seq: u64,
    pub last_turn: LastTurn,
    /// The person's messages that have not reached the conversation yet, oldest first.
    pub waiting: Vec<WaitingView>,
    /// Rises with every change to `waiting`.
    pub waiting_rev: u64,
}

/// One entry in the price table, with its amounts already written out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PriceView {
    /// A model name, or a prefix ending in `*`.
    pub model: String,
    pub price: Price,
    /// Dollars per million input tokens, such as "$3.00".
    pub input_text: String,
    pub output_text: String,
    pub cached_input_text: Option<String>,
}

/// What one turn used and cost.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TurnUsageView {
    pub at_ms: i64,
    /// The name the price was looked up by, when there was one.
    pub model: Option<String>,
    pub usage: Usage,
    pub cost: Cost,
    /// The amount, such as "$0.07", when the cost is known.
    pub amount_text: Option<String>,
}

/// Spend over a period, of every bot or of one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SpendView {
    /// The sum of the turns whose cost is known.
    pub known: Micros,
    pub known_text: String,
    /// Turns with no price or no token counts. Their cost is not in `known`.
    pub unknown_turns: u32,
    pub subscription_turns: u32,
}

/// A request waiting on the user, with the bot that asked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PendingView {
    pub session: SessionId,
    pub bot: BotId,
    pub bot_name: String,
    pub request: RequestView,
}

/// One request in a bot's history, with how it ended already in words.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RequestLogView {
    pub id: RequestId,
    pub asked_at_ms: i64,
    pub kind: RequestKind,
    pub summary: String,
    pub command: Option<String>,
    /// Such as "Waiting on you", "Allowed once" or "Answered: blue".
    pub result_text: String,
    /// True while the request is still open.
    pub waiting: bool,
    pub closed_at_ms: Option<i64>,
}

/// A change pushed to the UI.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(export)]
pub enum ViewUpdate {
    Bots {
        bots: Vec<BotView>,
    },
    /// Every group, in the person's order.
    Groups {
        groups: Vec<GroupView>,
    },
    Backends {
        backends: Vec<BackendView>,
    },
    Thread {
        session: SessionId,
        /// The number of the event these patches come from, rising within a session.
        seq: u64,
        patches: Vec<ThreadPatch>,
    },
    /// The waiting messages of a session changed. A list with a `rev` no higher than one
    /// already applied is older and is skipped.
    Waiting {
        session: SessionId,
        waiting: Vec<WaitingView>,
        rev: u64,
    },
    /// Messages that were never sent, to put back in the composer ahead of what is there.
    /// The stored draft already has them. `attachments` is the draft's whole list after
    /// theirs went back into it.
    Returned {
        session: SessionId,
        text: String,
        attachments: Vec<Attachment>,
    },
    /// A turn's usage was recorded, so this session's costs and today's spend have changed.
    UsageChanged {
        session: SessionId,
    },
    /// Every request now waiting, across all bots, oldest first.
    Pending {
        requests: Vec<PendingView>,
    },
    /// A trial's row changed. Trials are never in the bot list.
    Trial {
        bot: Box<BotView>,
    },
    /// Every Hermes section, with Mosspit's own conversations in each.
    Hermes {
        sections: Vec<HermesSectionView>,
    },
    /// Every schedule. Sent when one changes, comes due, or a run's state changes.
    Schedules {
        schedules: Vec<ScheduleView>,
    },
    /// Something the shell may tell the person about with a notification. The UI ignores it.
    Moment {
        moment: Moment,
    },
}
