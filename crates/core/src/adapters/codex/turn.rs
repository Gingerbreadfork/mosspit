//! One turn's messages from the app server, read into Mosspit's events.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::Value;

use super::rpc::Inbound;
use crate::adapters::http::lock;
use crate::backend::{BackendError, with_said};
use crate::event::{BackendEvent, EndReason, Envelope, RequestKind, RequestOutcome, Usage};
use crate::ids::{RequestId, ToolCallId, TurnId};

/// The most of a command's output or a change's diff a tool row keeps.
const OUTPUT_LENGTH: usize = 8_000;
const INPUT_LENGTH: usize = 200;
pub const DIED: &str =
    "Codex stopped while it was working. Mosspit starts it again with your next message.";
pub const TOO_LONG: &str = "Codex sent more at once than Mosspit reads, so Mosspit stopped it. Your next message starts it again.";

/// What each unfinished turn needs beyond its own stream, so answers, stops and messages
/// sent during the run can find it.
#[derive(Debug, Default)]
pub struct Turns {
    pub states: HashMap<TurnId, TurnState>,
}

#[derive(Debug)]
pub struct TurnState {
    pub thread: String,
    /// Requests still waiting on the person, oldest first.
    pub requests: Vec<OpenRequest>,
    /// The texts sent into the turn while it ran that it hasn't read yet, oldest first.
    pub steered: Vec<String>,
    /// How many texts sent into the turn it has read.
    pub read: usize,
    /// Answers to a request's questions so far, by the request's own id.
    pub answers: HashMap<String, serde_json::Map<String, Value>>,
}

impl TurnState {
    pub fn new(thread: &str) -> Self {
        Self {
            thread: thread.to_owned(),
            requests: Vec::new(),
            steered: Vec::new(),
            read: 0,
            answers: HashMap::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct OpenRequest {
    pub id: RequestId,
    /// The id the server gave its request, which the answer carries.
    pub rpc: Value,
    pub asked: Asked,
    pub choices: Vec<String>,
    /// What this client answered, which the server's resolution doesn't say.
    pub answered: Option<RequestOutcome>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asked {
    /// A command or a file change. `decline` says whether the server offers to go on
    /// without it, which a denial uses before falling back to stopping the turn.
    Approval { decline: bool },
    /// One question of a request, by its id, with the ids of all the request's questions.
    Question { question: String, all: Vec<String> },
}

/// The key a request's answers are gathered under.
pub fn rpc_key(rpc: &Value) -> String {
    match rpc {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

#[derive(Default)]
struct Item {
    /// Whether any of its text or reasoning arrived in pieces.
    streamed: bool,
    /// Whether its tool row has started.
    started: bool,
    output: String,
    changes: Vec<Change>,
}

#[derive(Clone, Debug)]
struct Change {
    path: String,
    kind: String,
    added: usize,
    removed: usize,
    diff: String,
}

/// What was last shown, which decides whether a new message needs a break before it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Last {
    Nothing,
    /// Text, and whether it ended a line.
    Text(bool),
    Other,
}

/// Reads one turn's messages. Several events can come of one message.
pub struct Mapper {
    turn: TurnId,
    turns: Arc<Mutex<Turns>>,
    /// The folder the turn runs in.
    folder: PathBuf,
    items: HashMap<String, Item>,
    last: Last,
    /// The reply's text since the last message the run read or the last tool row.
    after: String,
    /// How many of the person's messages the run has shown so far. The first opens the turn.
    shown: usize,
    usage: Option<Usage>,
    error: Option<String>,
    pub out: VecDeque<Result<Envelope, BackendError>>,
    pub done: bool,
}

impl Mapper {
    pub fn new(turn: TurnId, turns: Arc<Mutex<Turns>>, folder: PathBuf) -> Self {
        Self {
            turn,
            turns,
            folder,
            items: HashMap::new(),
            last: Last::Nothing,
            after: String::new(),
            shown: 0,
            usage: None,
            error: None,
            out: VecDeque::new(),
            done: false,
        }
    }

    pub fn take(&mut self, inbound: Inbound) {
        if self.done {
            return;
        }
        match inbound {
            Inbound::Notification { method, params } => {
                if self.belongs(&params) {
                    self.notification(&method, &params);
                }
            }
            Inbound::Request { id, method, params } => {
                if self.belongs(&params) {
                    self.request(id, &method, &params);
                }
            }
            Inbound::Answered { id } => {
                self.close(|request| id.as_str() == Some(request.id.as_str()));
            }
            Inbound::Closed { too_long } => {
                let message = if too_long { TOO_LONG } else { DIED };
                self.emit(BackendEvent::Error {
                    message: message.to_owned(),
                    code: None,
                });
                self.end();
            }
        }
    }

    /// Whether a message is this turn's. One that names no turn belongs to the thread's
    /// current one.
    fn belongs(&self, params: &Value) -> bool {
        let named = params
            .get("turnId")
            .and_then(Value::as_str)
            .or_else(|| params.pointer("/turn/id").and_then(Value::as_str));
        named.is_none_or(|turn| turn == self.turn.as_str())
    }

    fn notification(&mut self, method: &str, params: &Value) {
        match method {
            "item/started" => {
                if let Some(item) = params.get("item") {
                    self.item_started(item);
                }
            }
            "item/completed" => {
                if let Some(item) = params.get("item") {
                    self.item_completed(item);
                }
            }
            "item/agentMessage/delta" => {
                let id = text_of(params, "itemId");
                let delta = text_of(params, "delta");
                if !delta.is_empty() {
                    let item = self.items.entry(id).or_default();
                    let first = !item.streamed;
                    item.streamed = true;
                    self.text(&delta, first);
                }
            }
            "item/reasoning/summaryTextDelta" => {
                let delta = text_of(params, "delta");
                if !delta.is_empty() {
                    self.items
                        .entry(text_of(params, "itemId"))
                        .or_default()
                        .streamed = true;
                    self.emit(BackendEvent::Reasoning { delta });
                }
            }
            "item/reasoning/summaryPartAdded" => {
                let later = params
                    .get("summaryIndex")
                    .and_then(Value::as_i64)
                    .unwrap_or(0)
                    > 0;
                if later {
                    self.emit(BackendEvent::Reasoning {
                        delta: "\n\n".to_owned(),
                    });
                }
            }
            "item/commandExecution/outputDelta" => {
                let item = self.items.entry(text_of(params, "itemId")).or_default();
                if item.output.len() < OUTPUT_LENGTH {
                    item.output.push_str(&text_of(params, "delta"));
                }
            }
            "thread/tokenUsage/updated" => {
                if let Some(last) = params.pointer("/tokenUsage/last") {
                    let usage = self.usage.get_or_insert(Usage {
                        input_tokens: Some(0),
                        output_tokens: Some(0),
                        reasoning_tokens: Some(0),
                        cached_input_tokens: Some(0),
                    });
                    add(&mut usage.input_tokens, last.get("inputTokens"));
                    add(&mut usage.output_tokens, last.get("outputTokens"));
                    add(
                        &mut usage.reasoning_tokens,
                        last.get("reasoningOutputTokens"),
                    );
                    add(
                        &mut usage.cached_input_tokens,
                        last.get("cachedInputTokens"),
                    );
                }
            }
            "error" => {
                let retrying = params.get("willRetry").and_then(Value::as_bool) == Some(true);
                if !retrying && let Some(error) = params.get("error") {
                    self.error = Some(failure_text(error));
                }
            }
            "serverRequest/resolved" => {
                if let Some(rpc) = params.get("requestId") {
                    self.resolved(rpc);
                }
            }
            "turn/completed" => {
                if let Some(turn) = params.get("turn") {
                    self.completed(turn);
                }
            }
            _ => {}
        }
    }

    fn item_started(&mut self, item: &Value) {
        let id = text_of(item, "id");
        match item.get("type").and_then(Value::as_str) {
            Some("commandExecution") => {
                let input = shown_command(&text_of(item, "command"));
                self.tool_started(&id, "shell", input);
            }
            Some("fileChange") => {
                let changes = changes_of(item);
                let input = paths_text(&changes);
                self.items.entry(id.clone()).or_default().changes = changes;
                self.tool_started(&id, "edit", input);
            }
            Some("mcpToolCall") => {
                let (name, input) = mcp_row(item);
                self.tool_started(&id, &name, input);
            }
            Some("webSearch") => {
                let query = text_of(item, "query");
                if !query.trim().is_empty() {
                    self.tool_started(&id, "search", query);
                }
            }
            Some("userMessage") => self.user_message(item),
            _ => {}
        }
    }

    fn item_completed(&mut self, item: &Value) {
        let id = text_of(item, "id");
        match item.get("type").and_then(Value::as_str) {
            Some("agentMessage") => {
                let streamed = self.items.get(&id).is_some_and(|item| item.streamed);
                let text = text_of(item, "text");
                if !streamed && !text.is_empty() {
                    self.items.entry(id).or_default().streamed = true;
                    self.text(&text, true);
                }
            }
            Some("reasoning") => {
                let streamed = self.items.get(&id).is_some_and(|item| item.streamed);
                let summary: Vec<&str> = item
                    .get("summary")
                    .and_then(Value::as_array)
                    .map(|parts| parts.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default();
                let summary = summary.join("\n\n");
                if !streamed && !summary.trim().is_empty() {
                    self.emit(BackendEvent::Reasoning { delta: summary });
                }
            }
            Some("commandExecution") => {
                if !self.started(&id) {
                    self.tool_started(&id, "shell", shown_command(&text_of(item, "command")));
                }
                let collected = self
                    .items
                    .get(&id)
                    .map(|item| item.output.clone())
                    .unwrap_or_default();
                let output = item
                    .get("aggregatedOutput")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or(collected);
                let status = text_of(item, "status");
                let code = item.get("exitCode").and_then(Value::as_i64);
                let ok = status == "completed" && code.is_none_or(|code| code == 0);
                let summary = match (status.as_str(), code) {
                    ("declined", _) => "Not run".to_owned(),
                    (_, Some(code)) => format!("exit {code}"),
                    ("failed", None) => "Failed".to_owned(),
                    _ => String::new(),
                };
                self.tool_finished(&id, ok, summary, &output);
            }
            Some("fileChange") => {
                let changes = changes_of(item);
                if !self.started(&id) {
                    self.tool_started(&id, "edit", paths_text(&changes));
                }
                let changes = if changes.is_empty() {
                    self.items
                        .get(&id)
                        .map(|item| item.changes.clone())
                        .unwrap_or_default()
                } else {
                    changes
                };
                let status = text_of(item, "status");
                let summary = if status == "declined" {
                    "Not made".to_owned()
                } else {
                    counts_text(&changes)
                };
                let diff = changes
                    .iter()
                    .map(|change| format!("{}\n{}", change.path, change.diff.trim_end()))
                    .collect::<Vec<_>>()
                    .join("\n\n");
                self.tool_finished(&id, status == "completed", summary, &diff);
            }
            Some("mcpToolCall") => {
                if !self.started(&id) {
                    let (name, input) = mcp_row(item);
                    self.tool_started(&id, &name, input);
                }
                let error = item
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .map(|message| clip(message, INPUT_LENGTH));
                let output = item
                    .pointer("/result/content")
                    .and_then(Value::as_array)
                    .map(|parts| {
                        parts
                            .iter()
                            .filter_map(|part| part.get("text").and_then(Value::as_str))
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_default();
                let ok = error.is_none() && text_of(item, "status") != "failed";
                self.tool_finished(&id, ok, error.unwrap_or_default(), &output);
            }
            Some("webSearch") => {
                if !self.started(&id) {
                    self.tool_started(&id, "search", text_of(item, "query"));
                }
                self.tool_finished(&id, true, String::new(), "");
            }
            _ => {}
        }
    }

    /// A message the person sent into the running turn arrived in it.
    fn user_message(&mut self, item: &Value) {
        let text: String = item
            .get("content")
            .and_then(Value::as_array)
            .map(|parts| {
                parts
                    .iter()
                    .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
                    .filter_map(|part| part.get("text").and_then(Value::as_str))
                    .collect()
            })
            .unwrap_or_default();
        let opening = self.shown == 0;
        self.shown += 1;
        // Codex reads messages in the order they were sent, so one whose text it changed is
        // still the oldest it was given.
        let read = self.with_state(|state| {
            let at = state
                .steered
                .iter()
                .position(|sent| sent.trim() == text.trim())
                .or_else(|| (!opening && !state.steered.is_empty()).then_some(0))?;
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

    fn request(&mut self, rpc: Value, method: &str, params: &Value) {
        // Codex numbers its requests from the start again each time it starts.
        let key = format!("{}-{}", self.turn, rpc_key(&rpc));
        match method {
            "item/commandExecution/requestApproval" => {
                let (session, decline) = offered(params.get("availableDecisions"));
                let cwd = text_of(params, "cwd");
                let mut summary = if cwd.is_empty() {
                    "wants to run a command.".to_owned()
                } else if Path::new(&cwd) == self.folder {
                    "wants to run a command in its folder.".to_owned()
                } else {
                    format!("wants to run a command in {cwd}.")
                };
                add_reason(&mut summary, params);
                let command = params
                    .get("command")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let id = RequestId::new(format!("codex-{key}"));
                self.open(
                    id,
                    rpc,
                    Asked::Approval { decline },
                    summary,
                    command,
                    choices(session),
                );
            }
            "item/fileChange/requestApproval" => {
                let changes = self
                    .items
                    .get(&text_of(params, "itemId"))
                    .map(|item| item.changes.clone())
                    .unwrap_or_default();
                let mut summary = match changes.as_slice() {
                    [] => "wants to change files.".to_owned(),
                    [one] => format!("wants to change {}.", one.path),
                    many => format!("wants to change {} files.", many.len()),
                };
                add_reason(&mut summary, params);
                // Allowing a wider root for the session would add to what the sandbox allows.
                let root = text_of(params, "grantRoot");
                if !root.is_empty() {
                    summary.push_str(&format!(" It also asks to write anywhere under {root}."));
                }
                let listing = changes
                    .iter()
                    .map(|change| {
                        let kind = match change.kind.as_str() {
                            "add" => " (new)",
                            "delete" => " (deleted)",
                            _ => "",
                        };
                        format!(
                            "{}{kind}  +{} \u{2212}{}",
                            change.path, change.added, change.removed
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                let command = (!listing.is_empty()).then_some(listing);
                let id = RequestId::new(format!("codex-{key}"));
                let asked = Asked::Approval { decline: true };
                self.open(id, rpc, asked, summary, command, choices(root.is_empty()));
            }
            "item/tool/requestUserInput" => {
                let questions: Vec<&Value> = params
                    .get("questions")
                    .and_then(Value::as_array)
                    .map(|questions| questions.iter().collect())
                    .unwrap_or_default();
                let all: Vec<String> = questions.iter().map(|q| text_of(q, "id")).collect();
                for question in questions {
                    let qid = text_of(question, "id");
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
                    let id = RequestId::new(format!("codex-{key}-{qid}"));
                    let asked = Asked::Question {
                        question: qid,
                        all: all.clone(),
                    };
                    self.open(id, rpc.clone(), asked, summary, None, options);
                }
            }
            _ => {}
        }
    }

    fn open(
        &mut self,
        id: RequestId,
        rpc: Value,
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
                rpc,
                asked,
                choices: choices.clone(),
                answered: None,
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

    /// Closes the requests the server says are settled, with what this client answered.
    fn resolved(&mut self, rpc: &Value) {
        self.with_state(|state| state.answers.remove(&rpc_key(rpc)));
        self.close(|request| request.rpc == *rpc);
    }

    fn close(&mut self, closes: impl Fn(&OpenRequest) -> bool) {
        let closed: Vec<OpenRequest> = self
            .with_state(|state| {
                let (closed, open) = std::mem::take(&mut state.requests)
                    .into_iter()
                    .partition(closes);
                state.requests = open;
                closed
            })
            .unwrap_or_default();
        for request in closed {
            let outcome = request.answered.unwrap_or(RequestOutcome::Withdrawn);
            self.emit(BackendEvent::RequestClosed {
                id: request.id,
                outcome,
            });
        }
    }

    fn completed(&mut self, turn: &Value) {
        let status = text_of(turn, "status");
        self.settle(status == "completed");
        if let Some(usage) = self.usage.take() {
            self.emit(BackendEvent::Usage(usage));
        }
        match status.as_str() {
            "completed" => self.emit(BackendEvent::TurnEnded {
                reason: EndReason::Completed,
            }),
            "interrupted" => self.emit(BackendEvent::TurnEnded {
                reason: EndReason::Stopped,
            }),
            _ => {
                let message = turn
                    .get("error")
                    .filter(|error| error.is_object())
                    .map(failure_text)
                    .or_else(|| self.error.take())
                    .unwrap_or_else(|| "Codex couldn't finish the turn.".to_owned());
                self.emit(BackendEvent::Error {
                    message,
                    code: None,
                });
            }
        }
        self.end();
    }

    /// Says what became of the messages sent into the run, ahead of its last events.
    fn settle(&mut self, completed: bool) {
        let Some((read, unread)) = self.with_state(|state| {
            (
                std::mem::take(&mut state.read),
                std::mem::take(&mut state.steered),
            )
        }) else {
            return;
        };
        if read == 0 && unread.is_empty() {
            return;
        }
        let output = (completed && !self.after.trim().is_empty()).then(|| self.after.clone());
        let unread = (!unread.is_empty()).then(|| unread.join("\n"));
        self.emit(BackendEvent::Settled { output, unread });
    }

    fn text(&mut self, text: &str, first: bool) {
        if first {
            let gap = match self.last {
                Last::Text(true) => Some("\n"),
                Last::Text(false) => Some("\n\n"),
                _ => None,
            };
            if let Some(gap) = gap {
                self.emit(BackendEvent::Text {
                    delta: gap.to_owned(),
                });
                self.after.push_str(gap);
            }
        }
        self.after.push_str(text);
        self.last = Last::Text(text.ends_with('\n'));
        self.emit(BackendEvent::Text {
            delta: text.to_owned(),
        });
    }

    fn started(&self, id: &str) -> bool {
        self.items.get(id).is_some_and(|item| item.started)
    }

    fn tool_started(&mut self, id: &str, name: &str, input: String) {
        self.items.entry(id.to_owned()).or_default().started = true;
        self.after.clear();
        self.last = Last::Other;
        self.emit(BackendEvent::ToolStarted {
            id: ToolCallId::new(id),
            name: name.to_owned(),
            input: clip(&input, INPUT_LENGTH),
        });
    }

    fn tool_finished(&mut self, id: &str, ok: bool, summary: String, output: &str) {
        if !output.trim().is_empty() {
            self.emit(BackendEvent::ToolProgress {
                id: ToolCallId::new(id),
                output: clip(output.trim_end(), OUTPUT_LENGTH),
            });
        }
        self.emit(BackendEvent::ToolFinished {
            id: ToolCallId::new(id),
            ok,
            summary,
        });
    }

    fn emit(&mut self, event: BackendEvent) {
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

/// Whether a command's request offers allowing it for the session, and declining it
/// without stopping the turn. A request that doesn't list its choices offers both.
fn offered(decisions: Option<&Value>) -> (bool, bool) {
    let Some(decisions) = decisions.and_then(Value::as_array) else {
        return (true, true);
    };
    let has = |word: &str| {
        decisions
            .iter()
            .any(|decision| decision.as_str() == Some(word))
    };
    (has("acceptForSession"), has("decline"))
}

fn add_reason(summary: &mut String, params: &Value) {
    let reason = text_of(params, "reason");
    let reason = reason.trim();
    if !reason.is_empty() {
        summary.push(' ');
        summary.push_str(&ended(&capitalised(reason)));
    }
}

/// What a failed turn says, in a sentence for the person.
fn failure_text(error: &Value) -> String {
    let said = text_of(error, "message");
    let info = error
        .get("codexErrorInfo")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match info {
        "usageLimitExceeded" => {
            "Your ChatGPT plan's usage limit is used up for now. Try again once it resets."
                .to_owned()
        }
        "contextWindowExceeded" => {
            "This conversation is too long for the model. Start a new conversation to carry on."
                .to_owned()
        }
        "unauthorized" => {
            "Codex is no longer signed in to ChatGPT. Sign in again in Backends.".to_owned()
        }
        "serverOverloaded" => "ChatGPT is busy right now. Try again in a moment.".to_owned(),
        _ => match passed_on(&said) {
            Some((code, _)) if code == "model_not_found" => {
                "Your ChatGPT plan can't use this model through Codex. Choose another model for this bot, or update Codex."
                    .to_owned()
            }
            Some((_, message)) => with_said("Codex couldn't finish the turn.", &message),
            None => with_said("Codex couldn't finish the turn.", &said),
        },
    }
}

/// The code and message inside an error Codex passes on whole as JSON.
fn passed_on(said: &str) -> Option<(String, String)> {
    let value: Value = serde_json::from_str(said.trim()).ok()?;
    let error = value.get("error")?;
    let message = error.get("message")?.as_str()?.to_owned();
    let code = error
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    Some((code, message))
}

/// A command as a row shows it: the script inside the shell Codex wraps it in, when it is
/// one simple quoted script.
pub fn shown_command(command: &str) -> String {
    let command = command.trim();
    for shell in [
        "/bin/bash -lc ",
        "bash -lc ",
        "/bin/zsh -lc ",
        "zsh -lc ",
        "/bin/sh -c ",
        "sh -c ",
    ] {
        if let Some(rest) = command.strip_prefix(shell)
            && let Some(inner) = rest
                .strip_prefix('\'')
                .and_then(|rest| rest.strip_suffix('\''))
            && !inner.contains('\'')
        {
            return inner.to_owned();
        }
    }
    command.to_owned()
}

fn changes_of(item: &Value) -> Vec<Change> {
    let Some(changes) = item.get("changes").and_then(Value::as_array) else {
        return Vec::new();
    };
    changes
        .iter()
        .map(|change| {
            let diff = text_of(change, "diff");
            let kind = change
                .pointer("/kind/type")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let (mut added, removed) = line_counts(&diff);
            if kind == "add" && added == 0 {
                added = diff.lines().count();
            }
            Change {
                path: text_of(change, "path"),
                kind,
                added,
                removed,
                diff,
            }
        })
        .collect()
}

/// Lines added and removed in a unified diff.
fn line_counts(diff: &str) -> (usize, usize) {
    diff.lines().fold((0, 0), |(added, removed), line| {
        if line.starts_with('+') && !line.starts_with("+++") {
            (added + 1, removed)
        } else if line.starts_with('-') && !line.starts_with("---") {
            (added, removed + 1)
        } else {
            (added, removed)
        }
    })
}

fn paths_text(changes: &[Change]) -> String {
    match changes {
        [] => String::new(),
        [one] => one.path.clone(),
        [first, rest @ ..] => format!("{} and {} more", first.path, rest.len()),
    }
}

fn counts_text(changes: &[Change]) -> String {
    let (added, removed) = changes.iter().fold((0, 0), |(a, r), change| {
        (a + change.added, r + change.removed)
    });
    format!("+{added} \u{2212}{removed}")
}

fn mcp_row(item: &Value) -> (String, String) {
    let name = format!("mcp_{}_{}", text_of(item, "server"), text_of(item, "tool"));
    let input = match item.get("arguments") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(arguments) => arguments.to_string(),
    };
    (name, input)
}

fn add(total: &mut Option<u64>, value: Option<&Value>) {
    if let (Some(total), Some(value)) = (total.as_mut(), value.and_then(Value::as_u64)) {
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
