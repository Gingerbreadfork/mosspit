//! One turn's lines from Claude Code, read into Mosspit's events.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};

use super::process::{Inbound, NOBODY, Process, Sent, deny};
use crate::adapters::http::lock;
use crate::adapters::local::transport::expand_home;
use crate::backend::{BackendError, with_said};
use crate::cost::{Billing, Cost, Micros};
use crate::event::{BackendEvent, EndReason, Envelope, RequestKind, RequestOutcome, Usage};
use crate::ids::{RequestId, ToolCallId, TurnId};

/// The most of a tool's output a row keeps.
const OUTPUT_LENGTH: usize = 8_000;
const INPUT_LENGTH: usize = 200;
/// The most links followed by hand in one path, as many as Linux follows.
const LINKS: usize = 40;
pub const DIED: &str =
    "Claude Code stopped while it was working. Mosspit starts it again with your next message.";
pub const TOO_LONG: &str = "Claude Code sent more at once than Mosspit reads, so Mosspit stopped it. Your next message starts it again.";
pub const SIGNED_OUT: &str =
    "Claude Code isn't signed in. Run claude in a terminal and sign in there, then try again.";
const COULD_NOT_FINISH: &str = "Claude Code couldn't finish the turn.";
/// What Claude Code is told when the person refuses a tool.
pub const REFUSED: &str = "The person refused this.";
/// What Claude Code is told about requests still open when the person stops the turn.
pub const STOPPED: &str = "The person stopped the turn.";

/// What each unfinished turn needs beyond its own stream, so answers, stops and messages
/// sent during the run can find it.
#[derive(Default)]
pub struct Turns {
    pub states: HashMap<TurnId, TurnState>,
}

pub struct TurnState {
    pub process: Arc<Process>,
    /// The messages that opened the turn. It ends with the result that covers the last.
    pub opening: Vec<String>,
    /// Messages sent into the turn while it ran that it hasn't read yet, oldest first.
    pub steered: Vec<Sent>,
    /// How many messages sent into the turn it has read.
    pub read: usize,
    pub requests: Vec<OpenRequest>,
    /// Answers to a question request so far, by Claude Code's request id.
    pub answers: HashMap<String, Map<String, Value>>,
    pub stopping: bool,
    /// An interview refuses every request itself, since no conversation shows them.
    pub interview: bool,
}

impl TurnState {
    pub fn new(process: Arc<Process>, opening: Vec<String>, interview: bool) -> Self {
        Self {
            process,
            opening,
            steered: Vec::new(),
            read: 0,
            requests: Vec::new(),
            answers: HashMap::new(),
            stopping: false,
            interview,
        }
    }
}

#[derive(Clone, Debug)]
pub struct OpenRequest {
    pub id: RequestId,
    /// Claude Code's id for its request, which the answer carries.
    pub control: String,
    pub asked: Asked,
    /// What this client answered.
    pub answered: Option<RequestOutcome>,
    /// Whether the conversation was told it closed.
    pub closed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Asked {
    /// A tool wants to run. `session` holds the suggestions that allow it for this process
    /// alone, sent back when the person allows it for the session.
    Approval { input: Value, session: Vec<Value> },
    /// One question of an `AskUserQuestion` call, with the call's whole input.
    Question {
        question: String,
        count: usize,
        input: Value,
    },
}

/// The answer an allowed tool gets, with any suggestions that last for this process.
pub fn allow(input: &Value, session: &[Value]) -> Value {
    let mut answer = json!({ "behavior": "allow", "updatedInput": input });
    if !session.is_empty() {
        answer["updatedPermissions"] = Value::Array(session.to_vec());
    }
    answer
}

/// What "allow for this session" sends back: the rules Claude Code itself suggested for this
/// request, made to last only for this process. A rule must name what it allows, so a whole
/// tool is never opened, and nothing is ever written to the person's settings files.
pub fn session_suggestions(suggestions: Option<&Value>) -> Vec<Value> {
    let Some(suggestions) = suggestions.and_then(Value::as_array) else {
        return Vec::new();
    };
    suggestions
        .iter()
        .filter(|suggestion| {
            text_of(suggestion, "type") == "addRules" && text_of(suggestion, "behavior") == "allow"
        })
        .filter_map(|suggestion| {
            let rules: Option<Vec<Value>> = suggestion
                .get("rules")?
                .as_array()?
                .iter()
                .map(|rule| {
                    let tool = text_of(rule, "toolName");
                    let content = text_of(rule, "ruleContent");
                    (!tool.trim().is_empty() && !content.trim().is_empty())
                        .then(|| json!({ "toolName": tool, "ruleContent": content }))
                })
                .collect();
            let rules = rules.filter(|rules| !rules.is_empty())?;
            Some(json!({
                "type": "addRules",
                "rules": rules,
                "behavior": "allow",
                "destination": "session",
            }))
        })
        .collect()
}

#[derive(Default)]
struct Block {
    tool: Option<(String, String)>,
    json: String,
}

/// A tool row the turn has started.
struct Row {
    name: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Last {
    Nothing,
    /// Text, and whether it ended a line.
    Text(bool),
    Other,
}

/// What a finished turn cost, kept for the engine.
pub type Costs = Arc<Mutex<VecDeque<(TurnId, Cost)>>>;
const COSTS_KEPT: usize = 64;

/// Reads one turn's lines. Several events can come of one line.
pub struct Mapper {
    turn: TurnId,
    turns: Arc<Mutex<Turns>>,
    folder: PathBuf,
    /// Whether usage is covered by a plan.
    subscription: bool,
    costs: Costs,
    /// Whether the turn's own messages have started. Lines before that belong to a run
    /// Claude Code began by itself.
    begun: bool,
    /// The opening messages no result has covered yet.
    awaiting: HashSet<String>,
    blocks: HashMap<u64, Block>,
    /// Messages whose text or reasoning arrived in pieces.
    streamed: HashSet<String>,
    message: Option<String>,
    rows: HashMap<String, Row>,
    last: Last,
    after: String,
    usage: Option<Usage>,
    cost_usd: f64,
    /// Whether Claude Code said it isn't signed in.
    pub signed_out: bool,
    /// Lines Mosspit must write before going on.
    pub writes: VecDeque<(String, Value)>,
    /// Whether anything came of the turn. The engine takes one that ends with nothing as failed.
    replied: bool,
    /// Whether Claude Code still holds messages it would run with no turn to follow them.
    pub leftover: bool,
    pub out: VecDeque<Result<Envelope, BackendError>>,
    pub done: bool,
}

impl Mapper {
    pub fn new(
        turn: TurnId,
        turns: Arc<Mutex<Turns>>,
        folder: PathBuf,
        subscription: bool,
        costs: Costs,
    ) -> Self {
        let awaiting = lock(&turns)
            .states
            .get(&turn)
            .map(|state| state.opening.iter().cloned().collect())
            .unwrap_or_default();
        Self {
            turn,
            turns,
            folder,
            subscription,
            costs,
            begun: false,
            awaiting,
            blocks: HashMap::new(),
            streamed: HashSet::new(),
            message: None,
            rows: HashMap::new(),
            last: Last::Nothing,
            after: String::new(),
            usage: None,
            cost_usd: 0.0,
            signed_out: false,
            writes: VecDeque::new(),
            replied: false,
            leftover: false,
            out: VecDeque::new(),
            done: false,
        }
    }

    pub fn take(&mut self, inbound: Inbound) {
        if self.done {
            return;
        }
        match inbound {
            Inbound::Line(line) => self.line(&line),
            Inbound::Ask { id, request } => self.ask(id, &request),
            Inbound::Cancelled { id } => self.close(&id, true),
            Inbound::Answered { id } => self.close(&id, false),
            Inbound::QuestionAnswered { id } => self.close_question(&id),
            Inbound::Closed { too_long } => {
                let stopping = self.with_state(|state| state.stopping).unwrap_or(false);
                self.settle(false);
                if stopping {
                    self.emit(BackendEvent::TurnEnded {
                        reason: EndReason::Stopped,
                    });
                } else {
                    let message = if too_long { TOO_LONG } else { DIED };
                    self.emit(BackendEvent::Error {
                        message: message.to_owned(),
                        code: None,
                    });
                }
                self.end();
            }
        }
    }

    fn line(&mut self, line: &Value) {
        let kind = line.get("type").and_then(Value::as_str).unwrap_or_default();
        if !self.begun {
            if self.opens(line) {
                self.begun = true;
            } else {
                return;
            }
        }
        // A subagent's own messages stay inside its tool row.
        if !line.get("parent_tool_use_id").is_none_or(Value::is_null) {
            return;
        }
        match kind {
            "stream_event" => {
                if let Some(event) = line.get("event") {
                    self.stream_event(event);
                }
            }
            "assistant" => self.assistant(line),
            "user" => self.user(line),
            "system" => self.system(line),
            "result" => self.result(line),
            _ => {}
        }
    }

    /// Whether a line shows one of the turn's opening messages starting.
    fn opens(&self, line: &Value) -> bool {
        let uuid = match line.get("type").and_then(Value::as_str) {
            Some("command_lifecycle") if text_of(line, "state") == "started" => {
                text_of(line, "command_uuid")
            }
            Some("user") if line.get("isReplay").and_then(Value::as_bool) == Some(true) => {
                text_of(line, "uuid")
            }
            _ => return false,
        };
        self.awaiting.contains(&uuid)
    }

    fn stream_event(&mut self, event: &Value) {
        let index = event.get("index").and_then(Value::as_u64).unwrap_or(0);
        match event.get("type").and_then(Value::as_str) {
            Some("message_start") => {
                self.message = event
                    .pointer("/message/id")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
            }
            Some("content_block_start") => {
                let block = event.get("content_block").cloned().unwrap_or(Value::Null);
                let mut held = Block::default();
                match text_of(&block, "type").as_str() {
                    "text" => {
                        self.mark_streamed();
                        self.text_start();
                    }
                    "thinking" => self.mark_streamed(),
                    "tool_use" => {
                        held.tool = Some((text_of(&block, "id"), text_of(&block, "name")));
                    }
                    _ => {}
                }
                self.blocks.insert(index, held);
            }
            Some("content_block_delta") => {
                let delta = event.get("delta").cloned().unwrap_or(Value::Null);
                match text_of(&delta, "type").as_str() {
                    "text_delta" => {
                        let text = text_of(&delta, "text");
                        if !text.is_empty() {
                            self.text(&text);
                        }
                    }
                    "thinking_delta" => {
                        let thinking = text_of(&delta, "thinking");
                        if !thinking.is_empty() {
                            self.emit(BackendEvent::Reasoning { delta: thinking });
                        }
                    }
                    "input_json_delta" => {
                        if let Some(block) = self.blocks.get_mut(&index) {
                            block.json.push_str(&text_of(&delta, "partial_json"));
                        }
                    }
                    _ => {}
                }
            }
            Some("content_block_stop") => {
                if let Some(Block {
                    tool: Some((id, name)),
                    json,
                }) = self.blocks.remove(&index)
                {
                    let input = serde_json::from_str(&json).unwrap_or(Value::Null);
                    self.tool_started(&id, &name, &input);
                }
            }
            _ => {}
        }
    }

    fn mark_streamed(&mut self) {
        if let Some(message) = &self.message {
            self.streamed.insert(message.clone());
        }
    }

    /// A whole message repeats each finished block. Only what never arrived in pieces is
    /// shown from it.
    fn assistant(&mut self, line: &Value) {
        let Some(message) = line.get("message") else {
            return;
        };
        let id = text_of(message, "id");
        let streamed = self.streamed.contains(&id);
        let Some(content) = message.get("content").and_then(Value::as_array) else {
            return;
        };
        for block in content {
            match text_of(block, "type").as_str() {
                "text" if !streamed => {
                    let text = text_of(block, "text");
                    if !text.is_empty() {
                        self.text_start();
                        self.text(&text);
                    }
                }
                "thinking" if !streamed => {
                    let thinking = text_of(block, "thinking");
                    if !thinking.trim().is_empty() {
                        self.emit(BackendEvent::Reasoning { delta: thinking });
                    }
                }
                "tool_use" => {
                    let input = block.get("input").cloned().unwrap_or(Value::Null);
                    self.tool_started(&text_of(block, "id"), &text_of(block, "name"), &input);
                }
                _ => {}
            }
        }
    }

    fn user(&mut self, line: &Value) {
        if line.get("isReplay").and_then(Value::as_bool) == Some(true) {
            self.replayed(&text_of(line, "uuid"));
            return;
        }
        let Some(content) = line.pointer("/message/content").and_then(Value::as_array) else {
            return;
        };
        let refused: HashSet<String> = line
            .get("tool_result_meta")
            .and_then(Value::as_array)
            .map(|metas| {
                metas
                    .iter()
                    .filter(|meta| {
                        meta.pointer("/permission_decision/decision")
                            .and_then(Value::as_str)
                            == Some("reject")
                    })
                    .map(|meta| text_of(meta, "id"))
                    .collect()
            })
            .unwrap_or_default();
        for part in content {
            if text_of(part, "type") != "tool_result" {
                continue;
            }
            let id = text_of(part, "tool_use_id");
            let failed = part.get("is_error").and_then(Value::as_bool) == Some(true);
            let output = result_text(part.get("content"));
            self.tool_finished(&id, !failed, refused.contains(&id), &output);
        }
    }

    /// A message the person sent arrived in the run. One sent into it is now read.
    fn replayed(&mut self, uuid: &str) {
        let read = self.with_state(|state| {
            let at = state.steered.iter().position(|sent| sent.uuid == uuid)?;
            state.steered.remove(at);
            state.read += 1;
            Some(())
        });
        if read.flatten().is_some() {
            self.after.clear();
            self.last = Last::Other;
            self.emit(BackendEvent::Read);
        }
    }

    /// Puts Claude Code back in the bot's mode if anything moved it.
    fn system(&mut self, line: &Value) {
        if text_of(line, "subtype") != "init" {
            return;
        }
        let Some(process) = self.with_state(|state| state.process.clone()) else {
            return;
        };
        let access = lock(&process.live).access;
        let expected = match access {
            crate::adapters::codex::Access::Read => "default",
            crate::adapters::codex::Access::Change => "acceptEdits",
        };
        let mode = text_of(line, "permissionMode");
        if !mode.is_empty() && mode != expected {
            let request = json!({ "subtype": "set_permission_mode",
                "mode": super::launch::permission_mode(access) });
            self.writes.push_back((String::new(), request));
        }
    }

    fn ask(&mut self, control: String, request: &Value) {
        let interview = self.with_state(|state| state.interview).unwrap_or(true);
        if interview {
            self.writes.push_back((control, deny(NOBODY)));
            return;
        }
        let tool = text_of(request, "tool_name");
        let input = request.get("input").cloned().unwrap_or(Value::Null);
        if tool == "AskUserQuestion" {
            self.questions(control, input);
            return;
        }
        let (summary, command) = approval_text(&tool, request, &self.folder);
        let session = session_suggestions(request.get("permission_suggestions"));
        let choices = choices(!session.is_empty());
        let id = RequestId::new(format!("claude-{control}"));
        self.open(
            id,
            control,
            Asked::Approval { input, session },
            summary,
            command,
            choices,
        );
    }

    fn questions(&mut self, control: String, input: Value) {
        let questions: Vec<Value> = input
            .get("questions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if questions.is_empty() {
            self.writes.push_back((control, deny(NOBODY)));
            return;
        }
        let count = questions.len();
        for (at, question) in questions.iter().enumerate() {
            let words = text_of(question, "question");
            let summary = if words.trim().is_empty() {
                "has a question.".to_owned()
            } else {
                format!("asks: {}", words.trim())
            };
            let options = question
                .get("options")
                .and_then(Value::as_array)
                .map(|options| {
                    options
                        .iter()
                        .filter_map(|option| option.get("label").and_then(Value::as_str))
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            let id = RequestId::new(format!("claude-{control}-{at}"));
            let asked = Asked::Question {
                question: words,
                count,
                input: input.clone(),
            };
            self.open(id, control.clone(), asked, summary, None, options);
        }
    }

    fn open(
        &mut self,
        id: RequestId,
        control: String,
        asked: Asked,
        summary: String,
        command: Option<String>,
        choices: Vec<String>,
    ) {
        let kind = match asked {
            Asked::Approval { .. } => RequestKind::Approval,
            Asked::Question { .. } => RequestKind::Question,
        };
        self.with_state(|state| {
            state.requests.retain(|known| known.id != id);
            state.requests.push(OpenRequest {
                id: id.clone(),
                control,
                asked,
                answered: None,
                closed: false,
            });
        });
        self.after.clear();
        self.last = Last::Other;
        self.emit(BackendEvent::RequestOpened {
            id,
            kind,
            summary,
            command,
            choices,
            flagged: false,
        });
    }

    /// Closes a request's rows once it is settled, with what this client answered.
    fn close(&mut self, control: &str, cancelled: bool) {
        let closed: Vec<OpenRequest> = self
            .with_state(|state| {
                let (closed, open) = std::mem::take(&mut state.requests)
                    .into_iter()
                    .partition(|request| request.control == control);
                state.requests = open;
                state.answers.remove(control);
                closed
            })
            .unwrap_or_default();
        for request in closed.into_iter().filter(|request| !request.closed) {
            let outcome = match request.answered {
                Some(outcome) if !cancelled => outcome,
                _ => RequestOutcome::Withdrawn,
            };
            self.emit(BackendEvent::RequestClosed {
                id: request.id,
                outcome,
            });
        }
    }

    /// Closes one answered question while others of its request are still open.
    fn close_question(&mut self, id: &RequestId) {
        let outcome = self.with_state(|state| {
            let request = state
                .requests
                .iter_mut()
                .find(|request| request.id == *id && !request.closed)?;
            request.closed = true;
            request.answered
        });
        if let Some(outcome) = outcome.flatten() {
            self.emit(BackendEvent::RequestClosed {
                id: id.clone(),
                outcome,
            });
        }
    }

    fn result(&mut self, line: &Value) {
        let covered: Vec<String> = line
            .get("user_message_uuids")
            .and_then(Value::as_array)
            .map(|uuids| {
                uuids
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_else(|| vec![text_of(line, "user_message_uuid")]);
        let ours = covered.iter().any(|uuid| self.awaiting.contains(uuid));
        if !ours && !self.awaiting.is_empty() {
            return;
        }
        for uuid in &covered {
            self.awaiting.remove(uuid);
        }
        self.add_usage(line);
        let stopping = self.with_state(|state| state.stopping).unwrap_or(false);
        if !self.awaiting.is_empty() {
            if !stopping {
                // Claude Code ran one of several opening messages; the next follows on its own.
                self.last = Last::Other;
                return;
            }
            self.leftover = true;
        }
        let subtype = text_of(line, "subtype");
        let is_error = line.get("is_error").and_then(Value::as_bool) == Some(true);
        let aborted = text_of(line, "terminal_reason").starts_with("aborted");
        let said = text_of(line, "result");
        let outcome = if self.leftover || (aborted || stopping) && subtype != "success" {
            Ok(EndReason::Stopped)
        } else if !is_error && subtype == "success" {
            if text_of(line, "stop_reason") == "max_tokens" {
                Ok(EndReason::Truncated)
            } else {
                Ok(EndReason::Completed)
            }
        } else {
            Err(self.failure_text(line, &said))
        };
        self.settle(matches!(outcome, Ok(EndReason::Completed)) && self.replied);
        if let Some(usage) = self.usage.take() {
            self.emit(BackendEvent::Usage(usage));
        }
        self.record_cost();
        match outcome {
            Ok(reason) => self.emit(BackendEvent::TurnEnded { reason }),
            Err(message) => self.emit(BackendEvent::Error {
                message,
                code: None,
            }),
        }
        self.end();
    }

    fn failure_text(&mut self, line: &Value, said: &str) -> String {
        let status = line.get("api_error_status").and_then(Value::as_u64);
        let lower = said.to_lowercase();
        if status == Some(401)
            || lower.contains("not logged in")
            || lower.contains("/login")
            || lower.contains("invalid api key")
        {
            self.signed_out = true;
            return SIGNED_OUT.to_owned();
        }
        match (status, text_of(line, "subtype").as_str()) {
            (Some(429), _) => {
                "Your Claude plan's usage limit is used up for now. Try again once it resets."
                    .to_owned()
            }
            (Some(529), _) => "Claude is busy right now. Try again in a moment.".to_owned(),
            (_, "error_max_turns") => {
                "Claude Code stopped after the most steps it takes in one turn.".to_owned()
            }
            (_, "error_max_budget_usd") => {
                "Claude Code stopped at the spending limit set for it.".to_owned()
            }
            _ => with_said(COULD_NOT_FINISH, said),
        }
    }

    /// The turn's own tokens. Claude Code counts the messages since its last result apart
    /// from its running totals, and that count stays true when a turn is cut short.
    fn add_usage(&mut self, line: &Value) {
        let usage = self.usage.get_or_insert(Usage {
            input_tokens: Some(0),
            output_tokens: Some(0),
            reasoning_tokens: Some(0),
            cached_input_tokens: Some(0),
        });
        if let Some(models) = line
            .get("model_usage_since_last_result")
            .and_then(Value::as_object)
        {
            for model in models.values() {
                let number = |key: &str| model.get(key).and_then(Value::as_u64).unwrap_or(0);
                let fresh = number("inputTokens");
                let read = number("cacheReadInputTokens");
                let written = number("cacheCreationInputTokens");
                add(&mut usage.input_tokens, fresh + read + written);
                add(&mut usage.cached_input_tokens, read);
                add(&mut usage.output_tokens, number("outputTokens"));
                add(&mut usage.reasoning_tokens, number("thinkingTokens"));
                self.cost_usd += model.get("costUSD").and_then(Value::as_f64).unwrap_or(0.0);
            }
        } else if let Some(totals) = line.get("usage") {
            let number = |key: &str| totals.get(key).and_then(Value::as_u64).unwrap_or(0);
            let read = number("cache_read_input_tokens");
            add(
                &mut usage.input_tokens,
                number("input_tokens") + read + number("cache_creation_input_tokens"),
            );
            add(&mut usage.cached_input_tokens, read);
            add(&mut usage.output_tokens, number("output_tokens"));
            usage.reasoning_tokens = totals
                .pointer("/output_tokens_details/thinking_tokens")
                .and_then(Value::as_u64)
                .map(|tokens| usage.reasoning_tokens.unwrap_or(0) + tokens);
        }
    }

    fn record_cost(&mut self) {
        let cost = if self.subscription {
            Cost::Subscription
        } else {
            let micros = (self.cost_usd.max(0.0) * 1_000_000.0).round() as u64;
            Cost::Known {
                micros: Micros(micros),
                billing: Billing::Metered,
            }
        };
        let mut costs = lock(&self.costs);
        if costs.len() >= COSTS_KEPT {
            costs.pop_front();
        }
        costs.push_back((self.turn.clone(), cost));
    }

    /// Says what became of the messages sent into the run, ahead of its last events. After a
    /// normal end those it never read are carried: Claude Code runs them next by itself, and
    /// the next turn follows. No turn follows any other end, so there they must not run.
    fn settle(&mut self, completed: bool) {
        let Some((read, unread, stopping, process)) = self.with_state(|state| {
            (
                std::mem::take(&mut state.read),
                std::mem::take(&mut state.steered),
                state.stopping,
                state.process.clone(),
            )
        }) else {
            return;
        };
        if read == 0 && unread.is_empty() {
            return;
        }
        let output = (completed && !self.after.trim().is_empty()).then(|| self.after.clone());
        let joined = (!unread.is_empty()).then(|| {
            unread
                .iter()
                .map(|sent| sent.text.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        });
        if completed && !stopping {
            let mut live = lock(&process.live);
            live.carried = unread;
            live.carried_from = Some(self.turn.clone());
        } else if !unread.is_empty() {
            self.leftover = true;
        }
        self.emit(BackendEvent::Settled {
            output,
            unread: joined,
        });
    }

    /// A new block of text starts, and needs a break after what came before.
    fn text_start(&mut self) {
        let gap = match self.last {
            Last::Text(true) => Some("\n"),
            Last::Text(false) => Some("\n\n"),
            _ => None,
        };
        if let Some(gap) = gap {
            self.after.push_str(gap);
            self.emit(BackendEvent::Text {
                delta: gap.to_owned(),
            });
        }
        self.last = Last::Nothing;
    }

    fn text(&mut self, text: &str) {
        self.after.push_str(text);
        self.last = Last::Text(text.ends_with('\n'));
        self.emit(BackendEvent::Text {
            delta: text.to_owned(),
        });
    }

    fn tool_started(&mut self, id: &str, tool: &str, input: &Value) {
        if id.is_empty() || self.rows.contains_key(id) {
            return;
        }
        let (name, shown) = tool_row(tool, input, &self.folder);
        self.rows.insert(id.to_owned(), Row { name: name.clone() });
        self.after.clear();
        self.last = Last::Other;
        self.emit(BackendEvent::ToolStarted {
            id: ToolCallId::new(id),
            name,
            input: clip(&shown, INPUT_LENGTH),
        });
    }

    fn tool_finished(&mut self, id: &str, ok: bool, refused: bool, output: &str) {
        let Some(row) = self.rows.remove(id) else {
            return;
        };
        let summary = match (refused, row.name.as_str()) {
            (true, "edit") => "Not made".to_owned(),
            (true, _) => "Not run".to_owned(),
            (false, _) if !ok => "Failed".to_owned(),
            _ => String::new(),
        };
        if !refused && !output.trim().is_empty() {
            self.emit(BackendEvent::ToolProgress {
                id: ToolCallId::new(id),
                output: clip(output.trim_end(), OUTPUT_LENGTH),
            });
        }
        self.emit(BackendEvent::ToolFinished {
            id: ToolCallId::new(id),
            ok: ok && !refused,
            summary,
        });
    }

    fn emit(&mut self, event: BackendEvent) {
        self.replied |= matches!(
            event,
            BackendEvent::Text { .. }
                | BackendEvent::ToolStarted { .. }
                | BackendEvent::RequestOpened { .. }
        );
        self.out.push_back(Ok(Envelope::new(event)));
    }

    fn end(&mut self) {
        lock(&self.turns).states.remove(&self.turn);
        self.done = true;
    }

    fn with_state<R>(&self, f: impl FnOnce(&mut TurnState) -> R) -> Option<R> {
        lock(&self.turns).states.get_mut(&self.turn).map(f)
    }
}

/// The approval choices: once, for this session when offered, and deny.
fn choices(session: bool) -> Vec<String> {
    let mut choices = vec!["once".to_owned()];
    if session {
        choices.push("session".to_owned());
    }
    choices.push("deny".to_owned());
    choices
}

/// A tool row's name and input, as the app names them.
pub fn tool_row(tool: &str, input: &Value, folder: &Path) -> (String, String) {
    let path = |key: &str| shown_path(&text_of(input, key), folder);
    match tool {
        "Bash" => ("shell".to_owned(), text_of(input, "command")),
        "Edit" | "Write" | "MultiEdit" => ("edit".to_owned(), path("file_path")),
        "NotebookEdit" => ("edit".to_owned(), path("notebook_path")),
        "Read" => ("read".to_owned(), path("file_path")),
        "Grep" | "Glob" => {
            let pattern = text_of(input, "pattern");
            let place = text_of(input, "path");
            let shown = if place.is_empty() {
                pattern
            } else {
                format!("{pattern} in {}", shown_path(&place, folder))
            };
            ("search".to_owned(), shown)
        }
        _ => match mcp_parts(tool) {
            Some((server, name)) => (format!("mcp_{server}_{name}"), compact(input)),
            None => {
                let description = text_of(input, "description");
                let shown = if description.is_empty() {
                    compact(input)
                } else {
                    description
                };
                (tool.to_owned(), shown)
            }
        },
    }
}

/// The server and tool of an `mcp__server__tool` name.
fn mcp_parts(tool: &str) -> Option<(&str, &str)> {
    let rest = tool.strip_prefix("mcp__")?;
    let (server, name) = rest.split_once("__")?;
    (!server.is_empty() && !name.is_empty()).then_some((server, name))
}

/// What a request says, and the exact command or path it is about.
pub fn approval_text(tool: &str, request: &Value, folder: &Path) -> (String, Option<String>) {
    let input = request.get("input").cloned().unwrap_or(Value::Null);
    let reason = text_of(request, "description");
    let (mut summary, command) = match tool {
        "Bash" => (
            "wants to run a command in its folder.".to_owned(),
            Some(text_of(&input, "command")),
        ),
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => {
            let key = if tool == "NotebookEdit" {
                "notebook_path"
            } else {
                "file_path"
            };
            let path = text_of(&input, key);
            (place_text("change", &path, folder), Some(path))
        }
        "Read" | "Grep" | "Glob" => {
            let path = [
                text_of(request, "blocked_path"),
                text_of(&input, "file_path"),
                text_of(&input, "path"),
            ]
            .into_iter()
            .find(|path| !path.is_empty())
            .unwrap_or_default();
            if path.is_empty() {
                (
                    "wants to search files.".to_owned(),
                    Some(text_of(&input, "pattern")),
                )
            } else {
                (place_text("read", &path, folder), Some(path))
            }
        }
        "WebFetch" => (
            "wants to fetch a web page.".to_owned(),
            Some(text_of(&input, "url")),
        ),
        "WebSearch" => (
            "wants to search the web.".to_owned(),
            Some(text_of(&input, "query")),
        ),
        _ => match mcp_parts(tool) {
            Some((server, name)) => (
                format!("wants to use the {name} tool from {server}."),
                Some(clip(&compact(&input), OUTPUT_LENGTH)),
            ),
            None => {
                let name = text_of(request, "display_name");
                let name = if name.is_empty() {
                    tool.to_owned()
                } else {
                    name
                };
                (
                    format!("wants to use {name}."),
                    Some(clip(&compact(&input), OUTPUT_LENGTH)),
                )
            }
        },
    };
    let reason = reason.trim();
    if tool == "Bash" && !reason.is_empty() && command.as_deref() != Some(reason) {
        summary.push(' ');
        summary.push_str(&ended(&capitalised(reason)));
    }
    (summary, command.filter(|command| !command.is_empty()))
}

fn place_text(verb: &str, path: &str, folder: &Path) -> String {
    if path.is_empty() {
        return format!("wants to {verb} files.");
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let given = folder.join(expand_home(path, home.as_deref()));
    let folder = followed(folder, LINKS);
    // A tool may drop `..` before it follows links or after, so both places must be inside.
    let places = [&given, &by_names(&given)].map(|path| followed(path, LINKS));
    match places.iter().find(|place| !place.starts_with(&folder)) {
        Some(outside) => format!("wants to {verb} {}, outside its folder.", outside.display()),
        None => format!(
            "wants to {verb} {} in its folder.",
            shown_path(&places[0].display().to_string(), &folder)
        ),
    }
}

/// Where a path leads once its links are followed, at most `links` of them by hand. What
/// doesn't exist yet stays as named, under the nearest parent that does.
fn followed(path: &Path, links: usize) -> PathBuf {
    for parent in path.ancestors() {
        let rest = path.strip_prefix(parent).unwrap_or(path);
        if let Ok(real) = parent.canonicalize() {
            return by_names(&real.join(rest));
        }
        // A link to something that doesn't exist yet still says where a new file would go.
        if links > 0
            && let Ok(target) = parent.read_link()
        {
            let beside = parent.parent().unwrap_or(parent);
            let next: PathBuf = beside.join(target).join(rest).components().collect();
            return followed(&next, links - 1);
        }
    }
    by_names(path)
}

/// A path with `.` and `..` resolved by their names alone.
fn by_names(path: &Path) -> PathBuf {
    let mut place = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                place.pop();
            }
            part => place.push(part),
        }
    }
    place
}

/// A path inside the folder as a path from the folder, and any other path whole.
fn shown_path(path: &str, folder: &Path) -> String {
    match Path::new(path).strip_prefix(folder) {
        Ok(inside) if !inside.as_os_str().is_empty() => inside.display().to_string(),
        _ => path.to_owned(),
    }
}

/// The text of a tool result's content, which is a string or a list of parts.
fn result_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn compact(input: &Value) -> String {
    match input {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn add(total: &mut Option<u64>, value: u64) {
    if let Some(total) = total.as_mut() {
        *total = total.saturating_add(value);
    }
}

fn text_of(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut short: String = text.chars().take(max.saturating_sub(1)).collect();
    short.push('…');
    short
}

fn ended(text: &str) -> String {
    if text.ends_with(['.', '!', '?']) {
        text.to_owned()
    } else {
        format!("{text}.")
    }
}

fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}
