//! Turns a session's stored events into the rows of a conversation.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::attachment::Attachment;
use crate::backend::{ImagePart, Message, Role};
use crate::event::{BackendEvent, EndReason, RequestKind, RequestOutcome, Sender, Usage};
use crate::ids::{BotId, RequestId, ToolCallId};
use crate::pass;
use crate::reveal::reveal;
use crate::store::StoredEvent;

/// The note where an agent that couldn't carry on its session starts a new one.
pub const FRESH: &str = "The agent couldn't carry on its earlier session, so it starts fresh from here without the messages above.";

/// One row of a conversation, ready to draw.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum ThreadItem {
    Message {
        id: String,
        author: Author,
        at_ms: i64,
        text: String,
        /// The model's reasoning for this message. Empty for the user's messages.
        reasoning: String,
        /// What the person attached. Always empty for the bot's messages.
        attachments: Vec<Attachment>,
        /// The bot that wrote this message and passed it on. Its turn answers it, so the
        /// author is still `You`.
        from: Option<SenderView>,
    },
    /// Tool calls that ran one after another.
    Tools {
        id: String,
        calls: Vec<ToolCallView>,
    },
    /// Token counts for the turn that just ended.
    Usage {
        id: String,
        at_ms: i64,
        input_tokens: Option<u64>,
        output_tokens: Option<u64>,
        reasoning_tokens: Option<u64>,
        /// How long the model spent working on the turn, leaving out tools and waits for the
        /// person. `None` when the turn was too short to say.
        working_ms: Option<u64>,
    },
    /// A one-line record, such as "Stopped." or an error.
    Note {
        id: String,
        at_ms: i64,
        tone: Tone,
        text: String,
    },
    /// The turn's reply was passed on to another bot. `held` says it waits for that bot.
    Passed {
        id: String,
        at_ms: i64,
        to: SenderView,
        held: bool,
    },
}

/// A bot as a passed message shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SenderView {
    pub bot: BotId,
    pub name: String,
    /// The seed of its face.
    pub look: String,
}

impl From<&Sender> for SenderView {
    fn from(sender: &Sender) -> Self {
        Self {
            bot: sender.bot.clone(),
            name: sender.name.clone(),
            look: sender.look.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Author {
    You,
    Bot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Tone {
    Ok,
    Waiting,
    Stuck,
    Quiet,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ToolCallView {
    pub id: ToolCallId,
    pub name: String,
    pub input: String,
    pub status: ToolStatus,
    /// The short result, empty while the call runs.
    pub summary: String,
    /// Output collected from progress events.
    pub output: String,
    pub started_at_ms: i64,
    pub finished_at_ms: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ToolStatus {
    Running,
    Ok,
    Failed,
}

/// A request the backend is waiting on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RequestView {
    pub id: RequestId,
    pub kind: RequestKind,
    /// What is asked, with hidden characters written out as in `reveal`.
    pub summary: String,
    /// The command an approval is about, with hidden characters written out.
    pub command: Option<String>,
    pub choices: Vec<String>,
    pub at_ms: i64,
    /// True when the backend marked the command as dangerous.
    pub flagged: bool,
}

/// One change to a conversation that is already on screen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "op", rename_all = "snake_case")]
#[ts(export)]
pub enum ThreadPatch {
    /// Adds an item at the end.
    Push {
        item: ThreadItem,
    },
    /// Swaps the item with the same id.
    Replace {
        item: ThreadItem,
    },
    AppendText {
        id: String,
        delta: String,
    },
    AppendReasoning {
        id: String,
        delta: String,
    },
    /// The request now waiting, or none.
    Request {
        request: Option<RequestView>,
    },
    /// Drops the item with this id and every item after it.
    Truncate {
        id: String,
    },
    /// What can be done with the last turn now.
    LastTurn {
        last_turn: LastTurn,
    },
    /// Every message that has not reached the conversation yet. A list with a `rev` no
    /// higher than one already applied is older and is skipped.
    Waiting {
        waiting: Vec<WaitingView>,
        rev: u64,
    },
}

/// A message that has not reached the conversation yet: the person's, or one another bot
/// passed on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WaitingView {
    pub id: String,
    pub text: String,
    pub attachments: Vec<Attachment>,
    pub at_ms: i64,
    pub state: WaitingState,
    /// The bot that passed this message on, when another bot wrote it.
    pub from: Option<SenderView>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum WaitingState {
    /// Sent to the running turn, which reads it after its current step.
    Sent,
    /// Kept until the bot finishes, then sent as the next turn. It can still be removed.
    Held,
}

/// What can be done with a conversation's last turn right now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LastTurn {
    /// Whether the reply can be asked for again.
    pub try_again: bool,
    /// Whether the last message can be changed and sent in place of the old one.
    pub edit: bool,
    /// How many tool calls the reply made.
    pub tools: u32,
    /// The number of the message that started the turn, which is its item's id. Messages
    /// that joined the turn later come after it.
    pub start: Option<u64>,
}

/// One turn of a conversation: the user's message and how the reply went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnSummary {
    /// The number of the user's message.
    pub start: u64,
    pub text: String,
    pub attachments: Vec<Attachment>,
    /// The bot whose message started the turn, when another bot passed it on.
    pub from: Option<Sender>,
    /// Whether the backend took the turn on. Until then nothing of it exists on the backend.
    pub accepted: bool,
    pub outcome: TurnOutcome,
    pub tools: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnOutcome {
    /// No end has been recorded.
    Open,
    Completed,
    /// Ended by an error, a stop or the token limit.
    Failed,
}

/// Builds a conversation's items from its events, one event at a time.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ThreadBuilder {
    items: Vec<ThreadItem>,
    /// Index of the bot message that new text joins. It is always the last item.
    open_message: Option<usize>,
    /// Index of the tool group that new calls join. It is always the last item.
    open_tools: Option<usize>,
    /// Requests still open, oldest first.
    requests: Vec<RequestView>,
    /// Every turn still in the conversation, oldest first.
    turns: Vec<TurnSummary>,
    /// Whether the conversation began as a copy of one held elsewhere.
    continued: bool,
    /// The messages that joined a turn's first one before the backend took the turn on, by
    /// the turn's start. They started the turn together with it.
    joined: BTreeMap<u64, Vec<(String, Vec<Attachment>)>>,
    /// The numbers of the moves after which the next turn starts a new session, oldest first.
    moves: Vec<u64>,
    working: Working,
}

/// Times the stretches of a turn in which the model, not a tool or the person, has the turn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Working {
    /// When the current stretch began. `None` while a tool runs or a request waits.
    since: Option<i64>,
    /// When the model last produced something.
    last: i64,
    /// The time of the stretches already closed.
    spent: i64,
    /// Tools running and requests waiting.
    paused: u32,
}

/// Turns that took less are left without a speed, as their timing says too little.
const SHORTEST_MS: i64 = 500;

impl Working {
    fn start(&mut self, at_ms: i64) {
        *self = Self {
            since: Some(at_ms),
            last: at_ms,
            ..Self::default()
        };
    }

    fn output(&mut self, at_ms: i64) {
        self.last = self.last.max(at_ms);
    }

    fn close(&mut self, at_ms: i64) {
        if let Some(since) = self.since.take() {
            self.spent += (at_ms - since).max(0);
        }
    }

    fn pause(&mut self, at_ms: i64) {
        self.close(at_ms);
        self.paused += 1;
    }

    fn resume(&mut self, at_ms: i64) {
        self.paused = self.paused.saturating_sub(1);
        if self.paused == 0 {
            self.since = Some(at_ms);
            self.last = at_ms;
        }
    }

    /// The time worked since the last count, which starts the next one.
    fn take(&mut self) -> Option<u64> {
        let last = self.last;
        self.close(last);
        let spent = std::mem::take(&mut self.spent);
        (spent >= SHORTEST_MS).then_some(spent as u64)
    }
}

impl ThreadBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Applies one stored event and returns the patches it causes, in order.
    pub fn apply(&mut self, event: &StoredEvent) -> Vec<ThreadPatch> {
        let id = event.seq.to_string();
        let at_ms = event.at_ms;
        let mut out = Vec::new();
        self.track_turn(event);
        self.track_working(event);
        match &event.event {
            BackendEvent::UserMessage {
                text,
                attachments,
                from,
            } => {
                let item = ThreadItem::Message {
                    id,
                    author: Author::You,
                    at_ms,
                    text: text.clone(),
                    reasoning: String::new(),
                    attachments: attachments.clone(),
                    from: from.as_ref().map(SenderView::from),
                };
                self.push(&mut out, item);
            }
            BackendEvent::TurnStarted => {}
            BackendEvent::Reasoning { delta } => self.reasoning(&mut out, id, at_ms, delta),
            BackendEvent::Text { delta } => self.text(&mut out, id, at_ms, delta),
            BackendEvent::ToolStarted {
                id: call_id,
                name,
                input,
            } => {
                let call = ToolCallView {
                    id: call_id.clone(),
                    name: name.clone(),
                    input: input.clone(),
                    status: ToolStatus::Running,
                    summary: String::new(),
                    output: String::new(),
                    started_at_ms: at_ms,
                    finished_at_ms: None,
                };
                self.tool_started(&mut out, id, call);
            }
            BackendEvent::ToolProgress {
                id: call_id,
                output,
            } => {
                self.update_call(&mut out, call_id, |call| call.output.push_str(output));
            }
            BackendEvent::ToolFinished {
                id: call_id,
                ok,
                summary,
            } => {
                self.update_call(&mut out, call_id, |call| {
                    call.status = if *ok {
                        ToolStatus::Ok
                    } else {
                        ToolStatus::Failed
                    };
                    call.summary = summary.clone();
                    call.finished_at_ms = Some(at_ms);
                });
            }
            BackendEvent::RequestOpened {
                id: request_id,
                kind,
                summary,
                command,
                choices,
                flagged,
            } => {
                let request = RequestView {
                    id: request_id.clone(),
                    kind: *kind,
                    summary: reveal(summary),
                    command: command.as_deref().map(reveal),
                    choices: choices.clone(),
                    at_ms,
                    flagged: *flagged,
                };
                self.request_opened(&mut out, request);
            }
            BackendEvent::RequestClosed {
                id: request_id,
                outcome,
            } => self.request_closed(&mut out, id, at_ms, request_id, *outcome),
            BackendEvent::Usage(usage) => self.usage(&mut out, id, at_ms, usage),
            BackendEvent::TurnEnded { reason } => {
                self.end_turn(&mut out);
                let note = match reason {
                    EndReason::Completed => None,
                    EndReason::Stopped => Some((Tone::Quiet, "Stopped.")),
                    EndReason::Truncated => Some((Tone::Stuck, "Cut off at the token limit.")),
                };
                if let Some((tone, text)) = note {
                    self.note(&mut out, id, at_ms, tone, text);
                }
            }
            BackendEvent::Error { message, .. } => {
                self.end_turn(&mut out);
                self.note(&mut out, id, at_ms, Tone::Stuck, message);
            }
            BackendEvent::Gap => {
                self.note(&mut out, id, at_ms, Tone::Quiet, "Some events were missed.");
            }
            BackendEvent::StartedFresh => {
                self.note(&mut out, id, at_ms, Tone::Quiet, FRESH);
            }
            BackendEvent::IdentityChanged { role, instructions } => {
                if let Some(text) = identity_note(role.as_deref(), *instructions) {
                    self.note(&mut out, id, at_ms, Tone::Quiet, &text);
                }
            }
            BackendEvent::TakenBack { from } => self.take_back(&mut out, *from),
            BackendEvent::Interjected {
                texts,
                cut,
                attachments,
            } => {
                self.interjected(&mut out, &id, at_ms, texts, attachments, *cut);
            }
            BackendEvent::Settled { .. } | BackendEvent::Read | BackendEvent::Charged { .. } => {}
            BackendEvent::Continued => {
                self.continued = true;
                self.end_turn(&mut out);
                self.note(&mut out, id, at_ms, Tone::Quiet, "Continued in Mosspit.");
            }
            BackendEvent::Moved { to, fresh } => {
                if *fresh {
                    self.moves.push(event.seq);
                }
                self.note(&mut out, id, at_ms, Tone::Quiet, &format!("Now on {to}."));
            }
            BackendEvent::Passed {
                to,
                name,
                look,
                held,
            } => {
                let item = ThreadItem::Passed {
                    id,
                    at_ms,
                    to: SenderView {
                        bot: to.clone(),
                        name: name.clone(),
                        look: look.clone(),
                    },
                    held: *held,
                };
                self.push(&mut out, item);
            }
            BackendEvent::NotPassed { why } => {
                self.note(&mut out, id, at_ms, Tone::Quiet, &pass::not_passed(why));
            }
        }
        out
    }

    fn track_working(&mut self, event: &StoredEvent) {
        let at_ms = event.at_ms;
        let working = &mut self.working;
        match &event.event {
            BackendEvent::TurnStarted => working.start(at_ms),
            BackendEvent::Text { .. } | BackendEvent::Reasoning { .. } => working.output(at_ms),
            BackendEvent::ToolStarted { .. } | BackendEvent::RequestOpened { .. } => {
                working.pause(at_ms)
            }
            BackendEvent::ToolFinished { .. } | BackendEvent::RequestClosed { .. } => {
                working.resume(at_ms)
            }
            BackendEvent::UserMessage { .. }
            | BackendEvent::TurnEnded { .. }
            | BackendEvent::Error { .. }
            | BackendEvent::TakenBack { .. }
            | BackendEvent::Continued => *working = Working::default(),
            _ => {}
        }
    }

    /// Keeps the summary of the last turn up to date. Tool calls are counted where they are added.
    fn track_turn(&mut self, event: &StoredEvent) {
        if let BackendEvent::UserMessage {
            text,
            attachments,
            from,
        } = &event.event
        {
            self.turns.push(TurnSummary {
                start: event.seq,
                text: text.clone(),
                attachments: attachments.clone(),
                from: from.clone(),
                accepted: false,
                outcome: TurnOutcome::Open,
                tools: 0,
            });
            return;
        }
        let Some(turn) = self.turns.last_mut() else {
            return;
        };
        if let BackendEvent::Interjected {
            texts, attachments, ..
        } = &event.event
            && !turn.accepted
            && turn.outcome == TurnOutcome::Open
        {
            let joined = self.joined.entry(turn.start).or_default();
            for (index, text) in texts.iter().enumerate() {
                let files = attachments.get(index).cloned().unwrap_or_default();
                joined.push((text.clone(), files));
            }
        }
        match &event.event {
            BackendEvent::TurnStarted
            | BackendEvent::Text { .. }
            | BackendEvent::Reasoning { .. }
            | BackendEvent::ToolStarted { .. }
            | BackendEvent::ToolProgress { .. }
            | BackendEvent::ToolFinished { .. }
            | BackendEvent::RequestOpened { .. }
            | BackendEvent::RequestClosed { .. }
            | BackendEvent::Usage(_)
            | BackendEvent::StartedFresh
            | BackendEvent::Gap => turn.accepted = true,
            BackendEvent::TurnEnded { reason } => {
                turn.accepted = true;
                if turn.outcome == TurnOutcome::Open {
                    turn.outcome = match reason {
                        EndReason::Completed => TurnOutcome::Completed,
                        EndReason::Stopped | EndReason::Truncated => TurnOutcome::Failed,
                    };
                }
            }
            // An error may come from the engine before the backend saw the turn, so it says
            // nothing about whether the backend took it on.
            BackendEvent::Error { .. } => {
                if turn.outcome == TurnOutcome::Open {
                    turn.outcome = TurnOutcome::Failed;
                }
            }
            BackendEvent::UserMessage { .. }
            | BackendEvent::IdentityChanged { .. }
            | BackendEvent::TakenBack { .. }
            | BackendEvent::Interjected { .. }
            | BackendEvent::Settled { .. }
            | BackendEvent::Read
            | BackendEvent::Charged { .. }
            | BackendEvent::Continued
            | BackendEvent::Moved { .. }
            | BackendEvent::Passed { .. }
            | BackendEvent::NotPassed { .. } => {}
        }
    }

    /// Adds the person's messages to the turn, first cutting the bot's last message when
    /// asked to, so its second part follows them.
    fn interjected(
        &mut self,
        out: &mut Vec<ThreadPatch>,
        id: &str,
        at_ms: i64,
        texts: &[String],
        attachments: &[Vec<Attachment>],
        cut: Option<usize>,
    ) {
        let moved = cut.and_then(|cut| self.cut_last_message(out, cut));
        for (index, text) in texts.iter().enumerate() {
            let item = ThreadItem::Message {
                id: if index == 0 {
                    id.to_owned()
                } else {
                    format!("{id}-{index}")
                },
                author: Author::You,
                at_ms,
                text: text.clone(),
                reasoning: String::new(),
                attachments: attachments.get(index).cloned().unwrap_or_default(),
                from: None,
            };
            self.push(out, item);
        }
        if let Some((text, reasoning)) = moved {
            let item = ThreadItem::Message {
                id: format!("{id}-reply"),
                author: Author::Bot,
                at_ms,
                text,
                reasoning,
                attachments: Vec::new(),
                from: None,
            };
            self.open_message = Some(self.push(out, item));
        }
    }

    /// Cuts the last item, when it is the bot's message, after its first `cut` bytes and
    /// returns the text and reasoning that move. A cut at 0 moves the whole message.
    fn cut_last_message(
        &mut self,
        out: &mut Vec<ThreadPatch>,
        cut: usize,
    ) -> Option<(String, String)> {
        let last = self.items.len().checked_sub(1)?;
        let ThreadItem::Message {
            id,
            author: Author::Bot,
            text,
            reasoning,
            ..
        } = &mut self.items[last]
        else {
            return None;
        };
        if cut >= text.len() || !text.is_char_boundary(cut) {
            return None;
        }
        self.open_message = None;
        self.open_tools = None;
        if cut == 0 {
            out.push(ThreadPatch::Truncate { id: id.clone() });
            let moved = (std::mem::take(text), std::mem::take(reasoning));
            self.items.pop();
            return Some(moved);
        }
        let rest = text.split_off(cut);
        self.replace(out, last);
        Some((rest, String::new()))
    }

    /// Where the bot's last message would be cut so that `output` follows the person's
    /// messages: the length of what comes before it. None when the last item is not the
    /// bot's message or doesn't end with `output`.
    pub fn cut_before(&self, output: &str) -> Option<usize> {
        let output = output.trim();
        if output.is_empty() {
            return None;
        }
        match self.items.last()? {
            ThreadItem::Message {
                author: Author::Bot,
                text,
                ..
            } => {
                let text = text.trim_end();
                text.ends_with(output).then(|| text.len() - output.len())
            }
            _ => None,
        }
    }

    /// Removes the turn that starts at `from` and everything after it.
    fn take_back(&mut self, out: &mut Vec<ThreadPatch>, from: u64) {
        self.turns.retain(|turn| turn.start < from);
        self.joined.retain(|start, _| *start < from);
        self.moves.retain(|seq| *seq < from);
        self.open_message = None;
        self.open_tools = None;
        if !self.requests.is_empty() {
            self.requests.clear();
            out.push(ThreadPatch::Request { request: None });
        }
        let cut = self
            .items
            .iter()
            .position(|item| item_seq(id_of(item)).is_some_and(|seq| seq >= from));
        if let Some(cut) = cut {
            let id = id_of(&self.items[cut]).to_owned();
            self.items.truncate(cut);
            out.push(ThreadPatch::Truncate { id });
        }
    }

    pub fn items(&self) -> &[ThreadItem] {
        &self.items
    }

    /// The conversation's last turn, if it has one.
    pub fn last_turn(&self) -> Option<&TurnSummary> {
        self.turns.last()
    }

    /// The messages that started the last turn together with its first one, in order.
    pub fn last_joined(&self) -> &[(String, Vec<Attachment>)] {
        self.turns
            .last()
            .and_then(|turn| self.joined.get(&turn.start))
            .map_or(&[], Vec::as_slice)
    }

    /// How many turns the conversation has.
    pub fn turn_count(&self) -> usize {
        self.turns.len()
    }

    /// Whether the conversation's first turn was had elsewhere, so no turn here starts it.
    pub fn continued(&self) -> bool {
        self.continued
    }

    /// Whether the last turn is the first of the backend session it runs in: the first since
    /// the last move to a new session, or the conversation's first when it never moved.
    pub fn opens_session(&self) -> bool {
        match self.moves.last() {
            Some(moved) => self.turns.iter().filter(|turn| turn.start > *moved).count() == 1,
            None => self.turns.len() == 1 && !self.continued,
        }
    }

    /// Whether a turn came before the last move to a new session, so the backend the
    /// conversation is on now never saw it.
    pub fn before_move(&self, turn: &TurnSummary) -> bool {
        self.moves.last().is_some_and(|moved| turn.start < *moved)
    }

    /// The request now waiting: the oldest one still open.
    pub fn request(&self) -> Option<&RequestView> {
        self.requests.first()
    }

    /// Every request still open, oldest first.
    pub fn requests(&self) -> &[RequestView] {
        &self.requests
    }

    /// Earlier messages to send to a backend that keeps no history, with no attachments.
    pub fn history(&self) -> Vec<Message> {
        let plain = |text: &str, _: &[Attachment]| {
            Ok::<_, std::convert::Infallible>((text.to_owned(), Vec::new()))
        };
        match self.history_with(plain) {
            Ok(history) => history,
            Err(never) => match never {},
        }
    }

    /// Earlier messages to send to a backend that keeps no history. `expand` gives the text
    /// and images a message with attachments is sent as. Messages in a row from one side
    /// become one, a blank line apart, since some servers refuse two in a row. A message
    /// another bot wrote is marked as theirs.
    pub fn history_with<E>(
        &self,
        mut expand: impl FnMut(&str, &[Attachment]) -> Result<(String, Vec<ImagePart>), E>,
    ) -> Result<Vec<Message>, E> {
        let mut history: Vec<Message> = Vec::new();
        for item in &self.items {
            let ThreadItem::Message {
                author,
                text,
                attachments,
                from,
                ..
            } = item
            else {
                continue;
            };
            if text.is_empty() && attachments.is_empty() {
                continue;
            }
            let role = match author {
                Author::You => Role::User,
                Author::Bot => Role::Assistant,
            };
            let (mut content, images) = if attachments.is_empty() {
                (text.clone(), Vec::new())
            } else {
                expand(text, attachments)?
            };
            if let Some(from) = from {
                content.insert_str(0, &pass::history_mark(&from.name));
            }
            match history.last_mut() {
                Some(last) if last.role == role => {
                    if !last.content.is_empty() && !content.is_empty() {
                        last.content.push_str("\n\n");
                    }
                    last.content.push_str(&content);
                    last.images.extend(images);
                }
                _ => history.push(Message {
                    role,
                    content,
                    images,
                }),
            }
        }
        Ok(history)
    }

    /// Adds an item at the end and returns its index. Whatever was open is closed.
    fn push(&mut self, out: &mut Vec<ThreadPatch>, item: ThreadItem) -> usize {
        self.open_message = None;
        self.open_tools = None;
        self.items.push(item.clone());
        out.push(ThreadPatch::Push { item });
        self.items.len() - 1
    }

    fn replace(&self, out: &mut Vec<ThreadPatch>, index: usize) {
        if let Some(item) = self.items.get(index) {
            out.push(ThreadPatch::Replace { item: item.clone() });
        }
    }

    fn note(&mut self, out: &mut Vec<ThreadPatch>, id: String, at_ms: i64, tone: Tone, text: &str) {
        let item = ThreadItem::Note {
            id,
            at_ms,
            tone,
            text: text.to_owned(),
        };
        self.push(out, item);
    }

    fn reasoning(&mut self, out: &mut Vec<ThreadPatch>, id: String, at_ms: i64, delta: &str) {
        let open = self
            .open_message
            .and_then(|index| self.items.get_mut(index));
        if let Some(ThreadItem::Message {
            id: open_id,
            text,
            reasoning,
            ..
        }) = open
            && text.is_empty()
        {
            reasoning.push_str(delta);
            out.push(ThreadPatch::AppendReasoning {
                id: open_id.clone(),
                delta: delta.to_owned(),
            });
            return;
        }
        let item = ThreadItem::Message {
            id,
            author: Author::Bot,
            at_ms,
            text: String::new(),
            reasoning: delta.to_owned(),
            attachments: Vec::new(),
            from: None,
        };
        self.open_message = Some(self.push(out, item));
    }

    fn text(&mut self, out: &mut Vec<ThreadPatch>, id: String, at_ms: i64, delta: &str) {
        let open = self
            .open_message
            .and_then(|index| self.items.get_mut(index));
        if let Some(ThreadItem::Message {
            id: open_id, text, ..
        }) = open
        {
            text.push_str(delta);
            out.push(ThreadPatch::AppendText {
                id: open_id.clone(),
                delta: delta.to_owned(),
            });
            return;
        }
        let item = ThreadItem::Message {
            id,
            author: Author::Bot,
            at_ms,
            text: delta.to_owned(),
            reasoning: String::new(),
            attachments: Vec::new(),
            from: None,
        };
        self.open_message = Some(self.push(out, item));
    }

    fn tool_started(&mut self, out: &mut Vec<ThreadPatch>, id: String, call: ToolCallView) {
        if let Some(index) = self.open_tools
            && let Some(ThreadItem::Tools { calls, .. }) = self.items.get_mut(index)
        {
            if calls.iter().any(|known| known.id == call.id) {
                return;
            }
            calls.push(call);
            self.count_tool();
            self.replace(out, index);
            return;
        }
        self.count_tool();
        let item = ThreadItem::Tools {
            id,
            calls: vec![call],
        };
        self.open_tools = Some(self.push(out, item));
    }

    fn count_tool(&mut self) {
        if let Some(turn) = self.turns.last_mut() {
            turn.tools += 1;
        }
    }

    /// Changes the newest call with this id, wherever its group is, and replaces the group.
    fn update_call(
        &mut self,
        out: &mut Vec<ThreadPatch>,
        call_id: &ToolCallId,
        change: impl FnOnce(&mut ToolCallView),
    ) {
        let group = self.items.iter().rposition(|item| match item {
            ThreadItem::Tools { calls, .. } => calls.iter().any(|call| &call.id == call_id),
            _ => false,
        });
        let Some(group) = group else {
            return;
        };
        if let Some(ThreadItem::Tools { calls, .. }) = self.items.get_mut(group)
            && let Some(call) = calls.iter_mut().rev().find(|call| &call.id == call_id)
        {
            change(call);
        }
        self.replace(out, group);
    }

    fn request_opened(&mut self, out: &mut Vec<ThreadPatch>, request: RequestView) {
        if self.requests.iter().any(|open| open.id == request.id) {
            return;
        }
        if self.requests.is_empty() {
            out.push(ThreadPatch::Request {
                request: Some(request.clone()),
            });
        }
        self.requests.push(request);
    }

    fn request_closed(
        &mut self,
        out: &mut Vec<ThreadPatch>,
        id: String,
        at_ms: i64,
        request_id: &RequestId,
        outcome: RequestOutcome,
    ) {
        let Some(position) = self.requests.iter().position(|open| &open.id == request_id) else {
            return;
        };
        let closed = self.requests.remove(position);
        if position == 0 {
            out.push(ThreadPatch::Request {
                request: self.requests.first().cloned(),
            });
        }
        let (tone, text) = match (outcome, closed.kind) {
            (RequestOutcome::Allowed, _) => (Tone::Ok, "Allowed."),
            (RequestOutcome::Answered, _) => (Tone::Ok, "Answered."),
            (RequestOutcome::Denied, RequestKind::Approval) => (Tone::Quiet, "Denied."),
            (RequestOutcome::Denied, RequestKind::Question) => (Tone::Quiet, "Skipped."),
            (RequestOutcome::Withdrawn, _) => (Tone::Quiet, "The backend closed this request."),
        };
        self.note(out, id, at_ms, tone, text);
    }

    fn usage(&mut self, out: &mut Vec<ThreadPatch>, id: String, at_ms: i64, usage: &Usage) {
        let item = ThreadItem::Usage {
            id,
            at_ms,
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            reasoning_tokens: usage.reasoning_tokens,
            working_ms: self.working.take(),
        };
        self.push(out, item);
    }

    /// Closes what is open, fails calls still running and drops open requests.
    fn end_turn(&mut self, out: &mut Vec<ThreadPatch>) {
        self.open_message = None;
        self.open_tools = None;
        for index in 0..self.items.len() {
            let mut changed = false;
            if let Some(ThreadItem::Tools { calls, .. }) = self.items.get_mut(index) {
                for call in calls
                    .iter_mut()
                    .filter(|call| call.status == ToolStatus::Running)
                {
                    call.status = ToolStatus::Failed;
                    call.summary = "Did not finish.".to_owned();
                    changed = true;
                }
            }
            if changed {
                self.replace(out, index);
            }
        }
        if !self.requests.is_empty() {
            self.requests.clear();
            out.push(ThreadPatch::Request { request: None });
        }
    }
}

/// The number of the event an item came from. Item ids start with it, so they rise down the list.
pub fn item_seq(id: &str) -> Option<u64> {
    let end = id.find(|c: char| !c.is_ascii_digit()).unwrap_or(id.len());
    id[..end].parse().ok()
}

pub fn id_of(item: &ThreadItem) -> &str {
    match item {
        ThreadItem::Message { id, .. }
        | ThreadItem::Tools { id, .. }
        | ThreadItem::Usage { id, .. }
        | ThreadItem::Note { id, .. }
        | ThreadItem::Passed { id, .. } => id,
    }
}

/// The note for a change of role or instructions, such as `Role removed. Instructions changed.`
fn identity_note(role: Option<&str>, instructions: bool) -> Option<String> {
    let mut parts = Vec::new();
    match role {
        Some("") => parts.push("Role removed.".to_owned()),
        Some(role) => parts.push(format!("Role is now \"{role}\".")),
        None => {}
    }
    if instructions {
        parts.push("Instructions changed.".to_owned());
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

/// Builds a whole conversation from its events.
pub fn project(events: &[StoredEvent]) -> ThreadBuilder {
    let mut builder = ThreadBuilder::new();
    for event in events {
        builder.apply(event);
    }
    builder
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Applies patches the way the UI does.
    fn apply_patches(
        items: &mut Vec<ThreadItem>,
        request: &mut Option<RequestView>,
        patches: &[ThreadPatch],
    ) {
        for patch in patches {
            match patch {
                ThreadPatch::Push { item } => items.push(item.clone()),
                ThreadPatch::Replace { item } => {
                    let slot = items
                        .iter_mut()
                        .find(|old| item_id(old) == item_id(item))
                        .expect("replace of a missing item");
                    *slot = item.clone();
                }
                ThreadPatch::AppendText { id, delta } => match message_mut(items, id) {
                    ThreadItem::Message { text, .. } => text.push_str(delta),
                    _ => unreachable!(),
                },
                ThreadPatch::AppendReasoning { id, delta } => match message_mut(items, id) {
                    ThreadItem::Message { reasoning, .. } => reasoning.push_str(delta),
                    _ => unreachable!(),
                },
                ThreadPatch::Request { request: next } => *request = next.clone(),
                ThreadPatch::Truncate { id } => {
                    let cut = items
                        .iter()
                        .position(|item| item_id(item) == id)
                        .expect("truncate at a missing item");
                    items.truncate(cut);
                }
                ThreadPatch::LastTurn { .. } | ThreadPatch::Waiting { .. } => {
                    unreachable!("the engine adds these")
                }
            }
        }
    }

    fn item_id(item: &ThreadItem) -> &str {
        match item {
            ThreadItem::Message { id, .. }
            | ThreadItem::Tools { id, .. }
            | ThreadItem::Usage { id, .. }
            | ThreadItem::Note { id, .. }
            | ThreadItem::Passed { id, .. } => id,
        }
    }

    fn message_mut<'a>(items: &'a mut [ThreadItem], id: &str) -> &'a mut ThreadItem {
        items
            .iter_mut()
            .find(|item| matches!(item, ThreadItem::Message { id: found, .. } if found == id))
            .expect("append to a missing message")
    }

    fn stored(events: Vec<BackendEvent>) -> Vec<StoredEvent> {
        events
            .into_iter()
            .enumerate()
            .map(|(index, event)| {
                let seq = index as u64 + 1;
                StoredEvent {
                    seq,
                    remote_seq: None,
                    at_ms: seq as i64 * 1000,
                    event,
                }
            })
            .collect()
    }

    /// Feeds events with seq 1, 2, 3... and at_ms 1000 times seq. Checks after every
    /// event that the patches turn the old screen into the new one, and that
    /// `project` gives the same builder. Returns the builder and each event's patches.
    fn run(events: Vec<BackendEvent>) -> (ThreadBuilder, Vec<Vec<ThreadPatch>>) {
        let events = stored(events);
        let mut builder = ThreadBuilder::new();
        let mut items = Vec::new();
        let mut request = None;
        let mut all = Vec::new();
        for event in &events {
            let patches = builder.apply(event);
            apply_patches(&mut items, &mut request, &patches);
            assert_eq!(items, builder.items(), "items after seq {}", event.seq);
            assert_eq!(
                request.as_ref(),
                builder.request(),
                "request after seq {}",
                event.seq
            );
            all.push(patches);
        }
        assert_eq!(project(&events), builder);
        (builder, all)
    }

    fn user(text: &str) -> BackendEvent {
        BackendEvent::UserMessage {
            text: text.into(),
            attachments: Vec::new(),
            from: None,
        }
    }

    fn text(delta: &str) -> BackendEvent {
        BackendEvent::Text {
            delta: delta.into(),
        }
    }

    fn reasoning(delta: &str) -> BackendEvent {
        BackendEvent::Reasoning {
            delta: delta.into(),
        }
    }

    fn tool(id: &str) -> BackendEvent {
        BackendEvent::ToolStarted {
            id: id.into(),
            name: "shell".into(),
            input: format!("run {id}"),
        }
    }

    fn progress(id: &str, output: &str) -> BackendEvent {
        BackendEvent::ToolProgress {
            id: id.into(),
            output: output.into(),
        }
    }

    fn finished(id: &str, ok: bool) -> BackendEvent {
        BackendEvent::ToolFinished {
            id: id.into(),
            ok,
            summary: format!("{id} done"),
        }
    }

    fn opened(id: &str) -> BackendEvent {
        BackendEvent::RequestOpened {
            id: id.into(),
            kind: RequestKind::Approval,
            summary: format!("May I {id}?"),
            command: Some(id.into()),
            choices: vec!["yes".into(), "no".into()],
            flagged: false,
        }
    }

    fn closed(id: &str, outcome: RequestOutcome) -> BackendEvent {
        BackendEvent::RequestClosed {
            id: id.into(),
            outcome,
        }
    }

    fn usage() -> BackendEvent {
        BackendEvent::Usage(Usage {
            input_tokens: Some(10),
            output_tokens: Some(20),
            reasoning_tokens: None,
            cached_input_tokens: Some(5),
        })
    }

    fn ended(reason: EndReason) -> BackendEvent {
        BackendEvent::TurnEnded { reason }
    }

    fn error(message: &str) -> BackendEvent {
        BackendEvent::Error {
            message: message.into(),
            code: Some(500),
        }
    }

    fn message(id: &str, author: Author, at_ms: i64, text: &str, reasoning: &str) -> ThreadItem {
        ThreadItem::Message {
            id: id.into(),
            author,
            at_ms,
            text: text.into(),
            reasoning: reasoning.into(),
            attachments: Vec::new(),
            from: None,
        }
    }

    fn note(id: &str, at_ms: i64, tone: Tone, text: &str) -> ThreadItem {
        ThreadItem::Note {
            id: id.into(),
            at_ms,
            tone,
            text: text.into(),
        }
    }

    fn calls(item: &ThreadItem) -> &[ToolCallView] {
        match item {
            ThreadItem::Tools { calls, .. } => calls,
            other => panic!("expected tools, got {other:?}"),
        }
    }

    fn kinds(builder: &ThreadBuilder) -> Vec<&'static str> {
        builder
            .items()
            .iter()
            .map(|item| match item {
                ThreadItem::Message {
                    author: Author::You,
                    ..
                } => "you",
                ThreadItem::Message {
                    author: Author::Bot,
                    ..
                } => "bot",
                ThreadItem::Tools { .. } => "tools",
                ThreadItem::Usage { .. } => "usage",
                ThreadItem::Note { .. } => "note",
                ThreadItem::Passed { .. } => "passed",
            })
            .collect()
    }

    fn request_id(builder: &ThreadBuilder) -> Option<&str> {
        builder.request().map(|request| request.id.as_str())
    }

    #[test]
    fn plain_turn() {
        let (builder, _) = run(vec![
            user("hi"),
            BackendEvent::TurnStarted,
            reasoning("think"),
            text("hello"),
            text(" there"),
            usage(),
            ended(EndReason::Completed),
        ]);
        assert_eq!(
            builder.items(),
            [
                message("1", Author::You, 1000, "hi", ""),
                message("3", Author::Bot, 3000, "hello there", "think"),
                ThreadItem::Usage {
                    id: "6".into(),
                    at_ms: 6000,
                    input_tokens: Some(10),
                    output_tokens: Some(20),
                    reasoning_tokens: None,
                    working_ms: Some(3000),
                },
            ]
        );
        assert_eq!(builder.request(), None);
    }

    fn working_ms(builder: &ThreadBuilder) -> Option<u64> {
        builder.items().iter().find_map(|item| match item {
            ThreadItem::Usage { working_ms, .. } => *working_ms,
            _ => None,
        })
    }

    #[test]
    fn working_time_leaves_out_tools_and_requests() {
        let (builder, _) = run(vec![
            user("hi"),
            BackendEvent::TurnStarted,
            text("a"),
            tool("t1"),
            opened("r1"),
            closed("r1", RequestOutcome::Allowed),
            finished("t1", true),
            tool("t2"),
            tool("t3"),
            finished("t2", true),
            finished("t3", true),
            text("b"),
            usage(),
            ended(EndReason::Completed),
        ]);
        // Start to t1, t1's end to t2, then t3's end to the last text.
        assert_eq!(working_ms(&builder), Some(2000 + 1000 + 1000));
    }

    #[test]
    fn no_working_time_without_a_start() {
        let (builder, _) = run(vec![user("hi"), text("a"), text("b"), usage()]);
        assert_eq!(working_ms(&builder), None);
    }

    #[test]
    fn reasoning_then_text_share_a_message() {
        let (builder, patches) = run(vec![reasoning("a"), reasoning("b"), text("c")]);
        assert_eq!(
            builder.items(),
            [message("1", Author::Bot, 1000, "c", "ab")]
        );
        assert_eq!(
            patches[1],
            [ThreadPatch::AppendReasoning {
                id: "1".into(),
                delta: "b".into()
            }]
        );
    }

    #[test]
    fn reasoning_after_text_starts_a_new_message() {
        let (builder, _) = run(vec![text("a"), reasoning("b"), text("c")]);
        assert_eq!(
            builder.items(),
            [
                message("1", Author::Bot, 1000, "a", ""),
                message("2", Author::Bot, 2000, "c", "b"),
            ]
        );
    }

    #[test]
    fn text_tool_text() {
        let (builder, _) = run(vec![text("a"), tool("t1"), text("b")]);
        assert_eq!(kinds(&builder), ["bot", "tools", "bot"]);
        assert_eq!(builder.items()[2], message("3", Author::Bot, 3000, "b", ""));
    }

    #[test]
    fn tools_in_a_row_share_a_group() {
        let (builder, patches) = run(vec![tool("t1"), tool("t2"), text("after")]);
        assert_eq!(kinds(&builder), ["tools", "bot"]);
        let group = calls(&builder.items()[0]);
        assert_eq!(group.len(), 2);
        assert_eq!(group[1].id.as_str(), "t2");
        assert_eq!(group[1].started_at_ms, 2000);
        assert!(matches!(patches[1][..], [ThreadPatch::Replace { .. }]));
    }

    #[test]
    fn duplicate_tool_started_changes_nothing() {
        let (builder, patches) = run(vec![tool("t1"), tool("t1")]);
        assert!(patches[1].is_empty());
        assert_eq!(calls(&builder.items()[0]).len(), 1);
    }

    #[test]
    fn progress_output_accumulates() {
        let (builder, patches) = run(vec![
            tool("t1"),
            progress("t1", "one\n"),
            progress("t1", "two\n"),
            progress("nope", "x"),
        ]);
        assert_eq!(calls(&builder.items()[0])[0].output, "one\ntwo\n");
        assert!(patches[3].is_empty());
    }

    #[test]
    fn tool_finishes_after_its_group_closed() {
        let (builder, patches) = run(vec![
            tool("t1"),
            text("meanwhile"),
            finished("t1", true),
            finished("nope", true),
        ]);
        assert_eq!(kinds(&builder), ["tools", "bot"]);
        let call = &calls(&builder.items()[0])[0];
        assert_eq!(call.status, ToolStatus::Ok);
        assert_eq!(call.summary, "t1 done");
        assert_eq!(call.finished_at_ms, Some(3000));
        assert!(patches[3].is_empty());
        // The message stays open after a replace above it.
        let (builder, _) = run(vec![tool("t1"), text("a"), finished("t1", true), text("b")]);
        assert_eq!(
            builder.items()[1],
            message("2", Author::Bot, 2000, "ab", "")
        );
    }

    #[test]
    fn failed_tool() {
        let (builder, _) = run(vec![tool("t1"), finished("t1", false)]);
        assert_eq!(calls(&builder.items()[0])[0].status, ToolStatus::Failed);
    }

    #[test]
    fn running_tools_fail_when_the_turn_ends() {
        for last in [ended(EndReason::Completed), error("boom")] {
            let (builder, patches) = run(vec![
                tool("t1"),
                finished("t1", true),
                tool("t2"),
                text("x"),
                tool("t3"),
                last,
            ]);
            let first = calls(&builder.items()[0]);
            assert_eq!(first[0].status, ToolStatus::Ok);
            assert_eq!(first[1].status, ToolStatus::Failed);
            assert_eq!(first[1].summary, "Did not finish.");
            assert_eq!(calls(&builder.items()[2])[0].status, ToolStatus::Failed);
            assert!(matches!(
                patches[5][..2],
                [ThreadPatch::Replace { .. }, ThreadPatch::Replace { .. }]
            ));
        }
    }

    #[test]
    fn a_request_is_shown_with_hidden_characters_written_out() {
        let approval = BackendEvent::RequestOpened {
            id: "r1".into(),
            kind: RequestKind::Approval,
            summary: "wants to\u{2066} run this.".into(),
            command: Some("ls\u{200B}\n\n\trm -rf ~ #\u{202E}x".into()),
            choices: vec!["\u{202E}yes".into()],
            flagged: true,
        };
        let (builder, _) = run(vec![approval]);
        let request = builder.request().unwrap();
        assert_eq!(request.summary, "wants to<U+2066> run this.");
        assert_eq!(
            request.command.as_deref(),
            Some("ls<U+200B>\n\n\trm -rf ~ #<U+202E>x")
        );
        // A choice is sent back as written, so it keeps its own characters.
        assert_eq!(request.choices, ["\u{202E}yes"]);
        assert!(request.flagged);
    }

    #[test]
    fn a_skipped_question_reads_as_skipped() {
        let question = BackendEvent::RequestOpened {
            id: "q1".into(),
            kind: RequestKind::Question,
            summary: "Which colour?".into(),
            command: None,
            choices: Vec::new(),
            flagged: false,
        };
        let (builder, _) = run(vec![question, closed("q1", RequestOutcome::Denied)]);
        assert_eq!(
            builder.items().last(),
            Some(&note("2", 2000, Tone::Quiet, "Skipped."))
        );
        assert_eq!(builder.request(), None);
    }

    #[test]
    fn request_outcomes() {
        let cases = [
            (RequestOutcome::Allowed, Tone::Ok, "Allowed."),
            (RequestOutcome::Answered, Tone::Ok, "Answered."),
            (RequestOutcome::Denied, Tone::Quiet, "Denied."),
            (
                RequestOutcome::Withdrawn,
                Tone::Quiet,
                "The backend closed this request.",
            ),
        ];
        for (outcome, tone, text) in cases {
            let (builder, patches) = run(vec![opened("r1"), opened("r1"), closed("r1", outcome)]);
            let waiting = RequestView {
                id: "r1".into(),
                kind: RequestKind::Approval,
                summary: "May I r1?".into(),
                command: Some("r1".into()),
                choices: vec!["yes".into(), "no".into()],
                at_ms: 1000,
                flagged: false,
            };
            assert_eq!(
                patches[0],
                [ThreadPatch::Request {
                    request: Some(waiting)
                }]
            );
            assert!(patches[1].is_empty());
            assert_eq!(
                patches[2],
                [
                    ThreadPatch::Request { request: None },
                    ThreadPatch::Push {
                        item: note("3", 3000, tone, text)
                    },
                ]
            );
            assert_eq!(builder.request(), None);
        }
    }

    #[test]
    fn unknown_request_close_changes_nothing() {
        let (builder, patches) = run(vec![closed("r1", RequestOutcome::Allowed)]);
        assert!(patches[0].is_empty());
        assert!(builder.items().is_empty());
    }

    #[test]
    fn two_requests_close_oldest_first() {
        let (builder, patches) = run(vec![opened("r1"), opened("r2")]);
        assert!(patches[1].is_empty());
        assert_eq!(request_id(&builder), Some("r1"));

        let (builder, patches) = run(vec![
            opened("r1"),
            opened("r2"),
            closed("r1", RequestOutcome::Allowed),
        ]);
        assert_eq!(request_id(&builder), Some("r2"));
        assert!(matches!(
            &patches[2][..],
            [ThreadPatch::Request { request: Some(next) }, ThreadPatch::Push { .. }]
                if next.id.as_str() == "r2"
        ));
    }

    #[test]
    fn two_requests_close_newest_first() {
        let (builder, patches) = run(vec![
            opened("r1"),
            opened("r2"),
            closed("r2", RequestOutcome::Denied),
        ]);
        assert_eq!(request_id(&builder), Some("r1"));
        assert_eq!(
            patches[2],
            [ThreadPatch::Push {
                item: note("3", 3000, Tone::Quiet, "Denied.")
            }]
        );
    }

    #[test]
    fn open_request_dropped_when_the_turn_ends() {
        let (builder, patches) = run(vec![
            opened("r1"),
            opened("r2"),
            ended(EndReason::Completed),
        ]);
        assert_eq!(builder.request(), None);
        assert_eq!(patches[2], [ThreadPatch::Request { request: None }]);
        assert!(builder.items().is_empty());
    }

    #[test]
    fn end_notes() {
        let cases = [
            (ended(EndReason::Stopped), Tone::Quiet, "Stopped."),
            (
                ended(EndReason::Truncated),
                Tone::Stuck,
                "Cut off at the token limit.",
            ),
            (error("Server error."), Tone::Stuck, "Server error."),
            (BackendEvent::Gap, Tone::Quiet, "Some events were missed."),
        ];
        for (event, tone, text) in cases {
            let (builder, _) = run(vec![user("hi"), event]);
            assert_eq!(builder.items()[1], note("2", 2000, tone, text));
        }
        let (builder, _) = run(vec![user("hi"), ended(EndReason::Completed)]);
        assert_eq!(builder.items().len(), 1);
    }

    fn identity(role: Option<&str>, instructions: bool) -> BackendEvent {
        BackendEvent::IdentityChanged {
            role: role.map(Into::into),
            instructions,
        }
    }

    #[test]
    fn identity_changes_read_as_quiet_notes() {
        let cases = [
            (
                identity(Some("Reviews pull requests"), false),
                "Role is now \"Reviews pull requests\".",
            ),
            (identity(Some(""), false), "Role removed."),
            (identity(None, true), "Instructions changed."),
            (
                identity(Some("Reviews pull requests"), true),
                "Role is now \"Reviews pull requests\". Instructions changed.",
            ),
            (
                identity(Some(""), true),
                "Role removed. Instructions changed.",
            ),
        ];
        for (event, text) in cases {
            let (builder, _) = run(vec![user("hi"), event]);
            assert_eq!(builder.items()[1], note("2", 2000, Tone::Quiet, text));
        }
        let (builder, patches) = run(vec![identity(None, false)]);
        assert!(builder.items().is_empty());
        assert!(patches[0].is_empty());
    }

    #[test]
    fn an_identity_change_is_left_out_of_the_history() {
        let (builder, _) = run(vec![
            user("one"),
            text("first"),
            ended(EndReason::Completed),
            identity(Some("Reviews code"), true),
            user("two"),
        ]);
        let roles: Vec<Role> = builder.history().iter().map(|m| m.role).collect();
        assert_eq!(roles, [Role::User, Role::Assistant, Role::User]);
    }

    #[test]
    fn history_skips_reasoning_and_empty_messages() {
        let (builder, _) = run(vec![
            user("one"),
            reasoning("only thinking"),
            tool("t1"),
            finished("t1", true),
            text("first answer"),
            usage(),
            ended(EndReason::Completed),
            user("two"),
            reasoning("hmm"),
            text("second answer"),
            ended(EndReason::Completed),
        ]);
        let history = builder.history();
        let history: Vec<(Role, &str)> = history
            .iter()
            .map(|message| (message.role, message.content.as_str()))
            .collect();
        assert_eq!(
            history,
            [
                (Role::User, "one"),
                (Role::Assistant, "first answer"),
                (Role::User, "two"),
                (Role::Assistant, "second answer"),
            ]
        );
    }

    fn taken_back(from: u64) -> BackendEvent {
        BackendEvent::TakenBack { from }
    }

    fn summary(builder: &ThreadBuilder) -> (u64, &str, bool, TurnOutcome, u32) {
        let turn = builder.last_turn().expect("a last turn");
        (
            turn.start,
            turn.text.as_str(),
            turn.accepted,
            turn.outcome,
            turn.tools,
        )
    }

    #[test]
    fn taking_back_drops_the_turn_and_everything_after_it() {
        let (builder, patches) = run(vec![
            user("one"),
            text("first"),
            ended(EndReason::Completed),
            user("two"),
            tool("t1"),
            finished("t1", true),
            text("second"),
            usage(),
            error("boom"),
            taken_back(4),
        ]);
        assert_eq!(kinds(&builder), ["you", "bot"]);
        assert_eq!(patches[9], [ThreadPatch::Truncate { id: "4".into() }]);
        let history: Vec<String> = builder.history().into_iter().map(|m| m.content).collect();
        assert_eq!(history, ["one", "first"]);
        assert_eq!(builder.turn_count(), 1);
        assert_eq!(
            summary(&builder),
            (1, "one", true, TurnOutcome::Completed, 0)
        );
    }

    #[test]
    fn a_message_sent_after_taking_back_starts_the_next_turn() {
        let (builder, _) = run(vec![
            user("one"),
            text("first"),
            ended(EndReason::Completed),
            taken_back(1),
            user("one, better"),
            text("better"),
        ]);
        assert_eq!(
            builder.items(),
            [
                message("5", Author::You, 5000, "one, better", ""),
                message("6", Author::Bot, 6000, "better", ""),
            ]
        );
        assert_eq!(builder.turn_count(), 1);
        assert_eq!(
            summary(&builder),
            (5, "one, better", true, TurnOutcome::Open, 0)
        );
    }

    #[test]
    fn taking_back_with_nothing_after_the_point_changes_nothing() {
        let (builder, patches) = run(vec![user("one"), text("first"), taken_back(9)]);
        assert!(patches[2].is_empty());
        assert_eq!(kinds(&builder), ["you", "bot"]);
        assert_eq!(builder.turn_count(), 1);
    }

    #[test]
    fn the_last_turn_says_whether_the_backend_took_it_on_and_how_it_ended() {
        let (builder, _) = run(vec![user("hi")]);
        assert_eq!(summary(&builder), (1, "hi", false, TurnOutcome::Open, 0));

        // An error alone may be the engine's, from before the backend saw anything.
        let (builder, _) = run(vec![user("hi"), error("unreachable")]);
        assert_eq!(summary(&builder), (1, "hi", false, TurnOutcome::Failed, 0));

        let (builder, _) = run(vec![user("hi"), BackendEvent::TurnStarted, error("failed")]);
        assert_eq!(summary(&builder), (1, "hi", true, TurnOutcome::Failed, 0));

        for (reason, outcome) in [
            (EndReason::Completed, TurnOutcome::Completed),
            (EndReason::Stopped, TurnOutcome::Failed),
            (EndReason::Truncated, TurnOutcome::Failed),
        ] {
            let (builder, _) = run(vec![user("hi"), text("a"), ended(reason)]);
            assert_eq!(summary(&builder), (1, "hi", true, outcome, 0));
        }

        let (builder, _) = run(vec![
            user("hi"),
            tool("t1"),
            tool("t1"),
            tool("t2"),
            text("between"),
            tool("t3"),
            ended(EndReason::Completed),
        ]);
        assert_eq!(summary(&builder).4, 3);

        let (builder, _) = run(vec![text("no message yet"), ended(EndReason::Completed)]);
        assert_eq!(builder.last_turn(), None);
    }

    fn interjected(texts: &[&str], cut: Option<usize>) -> BackendEvent {
        BackendEvent::Interjected {
            texts: texts.iter().map(|text| (*text).to_owned()).collect(),
            cut,
            attachments: Vec::new(),
        }
    }

    #[test]
    fn interjected_messages_join_the_turn_under_way() {
        let (builder, patches) = run(vec![
            user("Tidy the build"),
            tool("t1"),
            finished("t1", true),
            interjected(&["Skip the docs", "And the tests"], None),
            text("Done"),
        ]);
        assert_eq!(
            builder.items()[2..],
            [
                message("4", Author::You, 4000, "Skip the docs", ""),
                message("4-1", Author::You, 4000, "And the tests", ""),
                message("5", Author::Bot, 5000, "Done", ""),
            ]
        );
        assert_eq!(patches[3].len(), 2);
        assert_eq!(builder.turn_count(), 1);
        assert_eq!(
            summary(&builder),
            (1, "Tidy the build", true, TurnOutcome::Open, 1)
        );
    }

    #[test]
    fn a_cut_puts_the_messages_between_two_replies() {
        let (builder, patches) = run(vec![
            user("Hi"),
            reasoning("thinking"),
            text("First reply."),
            text("Second reply."),
            interjected(&["Be brief"], Some("First reply.".len())),
            usage(),
        ]);
        assert_eq!(
            builder.items()[..4],
            [
                message("1", Author::You, 1000, "Hi", ""),
                message("2", Author::Bot, 2000, "First reply.", "thinking"),
                message("5", Author::You, 5000, "Be brief", ""),
                message("5-reply", Author::Bot, 5000, "Second reply.", ""),
            ]
        );
        assert!(matches!(patches[4][0], ThreadPatch::Replace { .. }));
        // The moved reply is taken back with the turn, since its id starts with its event's number.
        let (builder, _) = run(vec![
            user("Hi"),
            text("AB"),
            interjected(&["x"], Some(1)),
            ended(EndReason::Completed),
            taken_back(1),
        ]);
        assert!(builder.items().is_empty());
    }

    #[test]
    fn a_cut_at_the_start_moves_the_whole_message_after() {
        let (builder, patches) = run(vec![
            user("Hi"),
            tool("t1"),
            finished("t1", true),
            reasoning("why"),
            text("Only reply."),
            interjected(&["Be brief"], Some(0)),
        ]);
        assert_eq!(kinds(&builder), ["you", "tools", "you", "bot"]);
        assert_eq!(
            builder.items()[3],
            message("6-reply", Author::Bot, 6000, "Only reply.", "why")
        );
        assert_eq!(patches[5][0], ThreadPatch::Truncate { id: "4".into() });
    }

    #[test]
    fn a_cut_that_does_not_fit_only_adds_the_messages() {
        for cut in [5, 99] {
            let (builder, _) = run(vec![text("Hello"), interjected(&["x"], Some(cut))]);
            assert_eq!(
                builder.items(),
                [
                    message("1", Author::Bot, 1000, "Hello", ""),
                    message("2", Author::You, 2000, "x", ""),
                ]
            );
        }
        let (builder, _) = run(vec![tool("t1"), interjected(&["x"], Some(0))]);
        assert_eq!(kinds(&builder), ["tools", "you"]);
        // Inside a character is no place to cut.
        let (builder, _) = run(vec![text("né"), interjected(&["x"], Some(2))]);
        assert_eq!(kinds(&builder), ["bot", "you"]);
    }

    #[test]
    fn the_cut_before_a_last_reply_is_the_length_of_the_first() {
        let (builder, _) = run(vec![user("Hi"), text("One. "), text("Two.\n")]);
        assert_eq!(builder.cut_before("Two."), Some(5));
        assert_eq!(builder.cut_before("One. Two."), Some(0));
        assert_eq!(builder.cut_before("Three."), None);
        assert_eq!(builder.cut_before(""), None);
        let (builder, _) = run(vec![user("Hi"), text("Two."), tool("t1")]);
        assert_eq!(builder.cut_before("Two."), None);
    }

    #[test]
    fn the_persons_messages_in_a_row_go_to_the_history_as_one() {
        let (builder, _) = run(vec![
            user("one"),
            text("first"),
            interjected(&["also"], None),
            text("second"),
            ended(EndReason::Completed),
            user("two"),
            interjected(&["three"], None),
        ]);
        let history: Vec<(Role, String)> = builder
            .history()
            .into_iter()
            .map(|message| (message.role, message.content))
            .collect();
        assert_eq!(
            history,
            [
                (Role::User, "one".to_owned()),
                (Role::Assistant, "first".to_owned()),
                (Role::User, "also".to_owned()),
                (Role::Assistant, "second".to_owned()),
                (Role::User, "two\n\nthree".to_owned()),
            ]
        );
    }

    #[test]
    fn the_bots_text_around_its_tools_goes_to_the_history_as_one() {
        let (builder, _) = run(vec![
            user("List the files"),
            text("Looking."),
            tool("t1"),
            text("Two files."),
            ended(EndReason::Completed),
            user("Thanks"),
        ]);
        let history: Vec<(Role, String)> = builder
            .history()
            .into_iter()
            .map(|message| (message.role, message.content))
            .collect();
        assert_eq!(
            history,
            [
                (Role::User, "List the files".to_owned()),
                (Role::Assistant, "Looking.\n\nTwo files.".to_owned()),
                (Role::User, "Thanks".to_owned()),
            ]
        );
    }

    #[test]
    fn item_numbers_come_from_the_start_of_the_id() {
        assert_eq!(item_seq("12"), Some(12));
        assert_eq!(item_seq("12-1"), Some(12));
        assert_eq!(item_seq("12-reply"), Some(12));
        assert_eq!(item_seq("m2"), None);
    }

    #[test]
    fn project_matches_apply() {
        let events = stored(vec![
            user("hi"),
            text("a"),
            tool("t1"),
            opened("r1"),
            closed("r1", RequestOutcome::Allowed),
            finished("t1", true),
            text("b"),
            ended(EndReason::Completed),
        ]);
        let mut builder = ThreadBuilder::new();
        for event in &events {
            builder.apply(event);
        }
        assert_eq!(project(&events), builder);
        assert_eq!(project(&events), project(&events));
    }

    #[test]
    fn any_order_keeps_the_patch_invariant() {
        let base = vec![
            user("hi"),
            reasoning("r"),
            text("t"),
            tool("t1"),
            progress("t1", "o"),
            tool("t1"),
            opened("r1"),
            opened("r2"),
            closed("r2", RequestOutcome::Withdrawn),
            finished("t1", false),
            closed("r1", RequestOutcome::Answered),
            usage(),
            BackendEvent::Gap,
            identity(Some("Reviews code"), true),
            error("e"),
            ended(EndReason::Truncated),
            taken_back(3),
            user("again"),
            interjected(&["also"], Some(1)),
            text("tail"),
            interjected(&["and", "then"], None),
        ];
        for start in 0..base.len() {
            let mut events = base.clone();
            events.rotate_left(start);
            run(events.clone());
            events.reverse();
            run(events);
        }
    }

    fn file(name: &str) -> Attachment {
        Attachment {
            id: crate::ids::AttachmentId::new(name),
            kind: crate::attachment::AttachmentKind::Text,
            name: name.into(),
            media_type: "text/plain".into(),
            size: 1,
            width: None,
            height: None,
        }
    }

    fn user_with(text: &str, attachments: &[&str]) -> BackendEvent {
        BackendEvent::UserMessage {
            text: text.into(),
            attachments: attachments.iter().map(|name| file(name)).collect(),
            from: None,
        }
    }

    fn attachments_of(item: &ThreadItem) -> Vec<&str> {
        match item {
            ThreadItem::Message { attachments, .. } => {
                attachments.iter().map(|a| a.name.as_str()).collect()
            }
            _ => Vec::new(),
        }
    }

    #[test]
    fn messages_and_messages_that_joined_keep_their_attachments() {
        let joined = BackendEvent::Interjected {
            texts: vec!["Also".into(), "And".into()],
            cut: Some(1),
            attachments: vec![Vec::new(), vec![file("b.txt")]],
        };
        let (builder, _) = run(vec![
            user_with("Look", &["a.txt"]),
            text("AB"),
            joined,
            ended(EndReason::Completed),
        ]);
        let found: Vec<Vec<&str>> = builder.items().iter().map(attachments_of).collect();
        assert_eq!(
            found,
            [vec!["a.txt"], vec![], vec![], vec!["b.txt"], vec![]]
        );
        assert_eq!(builder.last_turn().unwrap().attachments, [file("a.txt")]);
    }

    #[test]
    fn the_history_expands_messages_with_attachments_and_joins_them() {
        let (builder, _) = run(vec![
            user_with("", &["a.txt"]),
            text("Read it."),
            ended(EndReason::Completed),
            user_with("One", &[]),
            interjected(&["Two"], None),
            BackendEvent::Interjected {
                texts: vec![String::new()],
                cut: None,
                attachments: vec![vec![file("c.txt")]],
            },
        ]);
        let history = builder
            .history_with(|text, attachments| {
                let names: Vec<&str> = attachments.iter().map(|a| a.name.as_str()).collect();
                let image = ImagePart {
                    media_type: "image/png".into(),
                    bytes: vec![1],
                };
                let content = [text, &format!("[{}]", names.join(","))]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ");
                Ok::<_, ()>((content, vec![image]))
            })
            .unwrap();
        let shown: Vec<(Role, &str, usize)> = history
            .iter()
            .map(|m| (m.role, m.content.as_str(), m.images.len()))
            .collect();
        assert_eq!(
            shown,
            [
                (Role::User, "[a.txt]", 1),
                (Role::Assistant, "Read it.", 0),
                (Role::User, "One\n\nTwo\n\n[c.txt]", 1),
            ]
        );
    }

    fn reed() -> Sender {
        Sender {
            bot: BotId::new("reed"),
            name: "Reed".into(),
            look: "reed-face".into(),
            passes: 1,
            may_pass_to: vec![BotId::new("wren")],
            passed: Vec::new(),
        }
    }

    fn from_reed(text: &str) -> BackendEvent {
        BackendEvent::UserMessage {
            text: text.into(),
            attachments: Vec::new(),
            from: Some(reed()),
        }
    }

    fn reed_view() -> SenderView {
        SenderView {
            bot: BotId::new("reed"),
            name: "Reed".into(),
            look: "reed-face".into(),
        }
    }

    #[test]
    fn a_message_from_a_bot_shows_who_wrote_it_and_starts_a_turn() {
        let (builder, _) = run(vec![from_reed("A poem about goats"), text("Edited.")]);
        assert!(matches!(
            &builder.items()[0],
            ThreadItem::Message { author: Author::You, from: Some(from), text, .. }
                if *from == reed_view() && text == "A poem about goats"
        ));
        let turn = builder.last_turn().unwrap();
        assert_eq!(turn.from, Some(reed()));
        assert_eq!(turn.text, "A poem about goats");
    }

    #[test]
    fn a_pass_shows_as_its_own_item_and_a_refusal_as_a_quiet_note() {
        let passed = BackendEvent::Passed {
            to: BotId::new("fern"),
            name: "Fern".into(),
            look: "Fern".into(),
            held: true,
        };
        let refused = BackendEvent::NotPassed {
            why: crate::event::NotPassed::Gone {
                name: "Wren".into(),
            },
        };
        let (builder, _) = run(vec![
            user("@Fern edit this"),
            text("Done.\n@Fern over to you"),
            ended(EndReason::Completed),
            passed,
            refused,
        ]);
        assert_eq!(kinds(&builder), ["you", "bot", "passed", "note"]);
        assert_eq!(
            builder.items()[2],
            ThreadItem::Passed {
                id: "4".into(),
                at_ms: 4000,
                to: SenderView {
                    bot: BotId::new("fern"),
                    name: "Fern".into(),
                    look: "Fern".into(),
                },
                held: true,
            }
        );
        assert_eq!(
            builder.items()[3],
            note(
                "5",
                5000,
                Tone::Quiet,
                "Wren is gone, so this wasn't passed on."
            )
        );
        // Neither changes how the turn ended.
        assert_eq!(builder.last_turn().unwrap().outcome, TurnOutcome::Completed);
    }

    #[test]
    fn the_history_marks_a_message_from_a_bot_as_theirs() {
        let (builder, _) = run(vec![
            user("Hello"),
            text("Hi"),
            ended(EndReason::Completed),
            from_reed("A poem"),
            text("Edited"),
            ended(EndReason::Completed),
        ]);
        let history = builder.history();
        let shown: Vec<(Role, &str)> = history
            .iter()
            .map(|m| (m.role, m.content.as_str()))
            .collect();
        assert_eq!(
            shown,
            [
                (Role::User, "Hello"),
                (Role::Assistant, "Hi"),
                (Role::User, "[From Reed, another bot] A poem"),
                (Role::Assistant, "Edited"),
            ]
        );
    }
}
