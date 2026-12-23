//! One turn's messages from an agent, read into Mosspit's events.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::Value;

use super::{AUTH_REQUIRED, Running};
use crate::adapters::http::lock;
use crate::adapters::local::rpc::{Answer, CallError, Inbound};
use crate::backend::{BackendError, with_said};
use crate::cost::Micros;
use crate::event::{BackendEvent, EndReason, Envelope, RequestKind, RequestOutcome, Usage};
use crate::ids::{RequestId, ToolCallId, TurnId};

/// The most of a command's output or a change's diff a tool row keeps.
const OUTPUT_LENGTH: usize = 8_000;
const INPUT_LENGTH: usize = 200;
/// The longest file, in lines, whose change is worked out line by line.
const DIFF_LINES: usize = 2_000;

/// What each unfinished turn needs beyond its own stream, so answers and stops can find it.
#[derive(Default)]
pub struct Turns {
    pub states: HashMap<TurnId, TurnState>,
}

pub struct TurnState {
    pub session: String,
    /// Requests the turn has shown, oldest first.
    pub requests: Vec<OpenRequest>,
    /// Set once the person asked to stop.
    pub stopping: bool,
}

impl TurnState {
    pub fn new(session: &str) -> Self {
        Self {
            session: session.to_owned(),
            requests: Vec::new(),
            stopping: false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct OpenRequest {
    pub id: RequestId,
    /// The id the agent gave its request, which the answer carries.
    pub rpc: Value,
    /// Each option the agent offered, as its kind and its id.
    pub options: Vec<(String, String)>,
    pub tool: String,
    /// What Mosspit answered, once it has.
    pub answered: Option<RequestOutcome>,
}

#[derive(Default)]
struct Tool {
    kind: String,
    title: String,
    name: String,
    input: Value,
    locations: Vec<String>,
    output: String,
    diffs: Vec<Diff>,
    exit: Option<i64>,
    started: bool,
    finished: bool,
    /// Whether the person turned down its request.
    refused: bool,
}

#[derive(Clone, Debug)]
struct Diff {
    path: String,
    old: Option<String>,
    new: String,
}

/// What was last shown, which decides whether a new message needs a break before it.
#[derive(Clone, PartialEq, Eq)]
enum Last {
    Nothing,
    /// Text of a message, and whether it ended a line.
    Text(String, bool),
    Thought(String),
    Other,
}

/// Reads one turn's messages. Several events can come of one message.
pub struct Mapper {
    turn: TurnId,
    turns: Arc<Mutex<Turns>>,
    running: Arc<Running>,
    session: String,
    folder: PathBuf,
    name: String,
    signed_out: String,
    tools: HashMap<String, Tool>,
    last: Last,
    /// The session's whole cost as the agent last reported it in this turn, in dollars.
    cost: Option<f64>,
    pub out: VecDeque<Result<Envelope, BackendError>>,
    pub done: bool,
}

impl Mapper {
    pub fn new(
        turn: TurnId,
        turns: Arc<Mutex<Turns>>,
        running: Arc<Running>,
        session: String,
        folder: PathBuf,
        name: String,
        signed_out: String,
    ) -> Self {
        Self {
            turn,
            turns,
            running,
            session,
            folder,
            name,
            signed_out,
            tools: HashMap::new(),
            last: Last::Nothing,
            cost: None,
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
                if method == "session/update"
                    && let Some(update) = params.get("update")
                {
                    self.update(update);
                }
            }
            Inbound::Request { id, method, params } => {
                if method == "session/request_permission" {
                    self.request(id, &params);
                }
            }
            Inbound::Answered { id } => self.answered_request(&id),
            Inbound::Closed { too_long } => {
                if self.stopping() {
                    self.close_requests();
                    self.emit(BackendEvent::TurnEnded {
                        reason: EndReason::Stopped,
                    });
                } else {
                    let message = if too_long {
                        format!(
                            "{} sent more at once than Mosspit reads, so Mosspit stopped it. Your next message starts it again.",
                            self.name
                        )
                    } else {
                        format!(
                            "{} stopped while it was working. Mosspit starts it again with your next message.",
                            self.name
                        )
                    };
                    self.close_requests();
                    self.emit(BackendEvent::Error {
                        message,
                        code: None,
                    });
                }
                self.end();
            }
        }
    }

    fn update(&mut self, update: &Value) {
        let kind = text_of(update, "sessionUpdate");
        match kind.as_str() {
            "agent_message_chunk" => {
                let id = text_of(update, "messageId");
                if let Some(text) = chunk_text(update) {
                    self.text(&id, &text);
                }
            }
            "agent_thought_chunk" => {
                let id = text_of(update, "messageId");
                if let Some(text) = chunk_text(update) {
                    if matches!(&self.last, Last::Thought(known) if *known != id) {
                        self.emit(BackendEvent::Reasoning {
                            delta: "\n\n".to_owned(),
                        });
                    }
                    self.last = Last::Thought(id);
                    self.emit(BackendEvent::Reasoning { delta: text });
                }
            }
            "tool_call" | "tool_call_update" => {
                let id = text_of(update, "toolCallId");
                if id.is_empty() {
                    return;
                }
                self.merge(&id, update);
                let status = text_of(update, "status");
                if status == "completed" || status == "failed" {
                    self.finish(&id, status == "completed");
                } else if self.ready(&id) {
                    self.start(&id);
                }
            }
            "usage_update" => {
                let usd = update
                    .pointer("/cost/currency")
                    .and_then(Value::as_str)
                    .is_some_and(|currency| currency.eq_ignore_ascii_case("USD"));
                if let Some(amount) = update.pointer("/cost/amount").and_then(Value::as_f64)
                    && usd
                    && amount.is_finite()
                    && amount >= 0.0
                {
                    self.cost = Some(amount);
                }
            }
            _ => {}
        }
    }

    /// Takes what an update says of a tool call into what is known of it.
    fn merge(&mut self, id: &str, update: &Value) {
        let tool = self.tools.entry(id.to_owned()).or_default();
        for (key, field) in [
            ("kind", &mut tool.kind),
            ("title", &mut tool.title),
            ("name", &mut tool.name),
        ] {
            let value = text_of(update, key);
            if !value.is_empty() {
                *field = value;
            }
        }
        if let Some(input) = update.get("rawInput")
            && input.as_object().is_some_and(|fields| !fields.is_empty())
        {
            tool.input = input.clone();
        }
        if let Some(locations) = update.get("locations").and_then(Value::as_array)
            && !locations.is_empty()
        {
            tool.locations = locations
                .iter()
                .map(|location| text_of(location, "path"))
                .filter(|path| !path.is_empty())
                .collect();
        }
        if let Some(content) = update.get("content").and_then(Value::as_array) {
            let mut output = String::new();
            let mut diffs = Vec::new();
            for part in content {
                match part.get("type").and_then(Value::as_str) {
                    Some("diff") => diffs.push(Diff {
                        path: text_of(part, "path"),
                        old: part
                            .get("oldText")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        new: text_of(part, "newText"),
                    }),
                    Some("content") => {
                        if let Some(text) = part.pointer("/content/text").and_then(Value::as_str) {
                            if !output.is_empty() {
                                output.push('\n');
                            }
                            output.push_str(text);
                        }
                    }
                    _ => {}
                }
            }
            if !diffs.is_empty() {
                tool.diffs = diffs;
            }
            if !output.is_empty() {
                tool.output = clip(&output, OUTPUT_LENGTH);
            }
        }
        let exit = update
            .pointer("/rawOutput/metadata/exit")
            .or_else(|| update.pointer("/rawOutput/exitCode"))
            .or_else(|| update.pointer("/rawOutput/exit_code"))
            .and_then(Value::as_i64);
        if exit.is_some() {
            tool.exit = exit;
        }
    }

    /// Whether a tool call is known well enough for its row: a command once it has one, a
    /// file once it names one, anything else at once.
    fn ready(&self, id: &str) -> bool {
        let Some(tool) = self.tools.get(id) else {
            return false;
        };
        if tool.started || tool.finished {
            return false;
        }
        match tool.kind.as_str() {
            "execute" => !command_of(tool).is_empty(),
            "edit" | "read" | "delete" | "move" => !paths_of(tool).is_empty(),
            _ => true,
        }
    }

    fn start(&mut self, id: &str) {
        let Some(tool) = self.tools.get_mut(id) else {
            return;
        };
        if tool.started {
            return;
        }
        tool.started = true;
        let (name, input) = row(tool);
        self.last = Last::Other;
        self.emit(BackendEvent::ToolStarted {
            id: ToolCallId::new(id),
            name,
            input: clip(&input, INPUT_LENGTH),
        });
    }

    fn finish(&mut self, id: &str, ok: bool) {
        self.start(id);
        let Some(tool) = self.tools.get_mut(id) else {
            return;
        };
        if tool.finished {
            return;
        }
        tool.finished = true;
        let (summary, output) = match tool.kind.as_str() {
            "edit" | "delete" | "move" if !tool.diffs.is_empty() || tool.refused => {
                let summary = if tool.refused && !ok {
                    "Not made".to_owned()
                } else {
                    counts_text(&tool.diffs)
                };
                (summary, diff_text(&tool.diffs))
            }
            "execute" => {
                let summary = match (tool.exit, tool.refused && !ok) {
                    (_, true) => "Not run".to_owned(),
                    (Some(code), _) => format!("exit {code}"),
                    (None, _) if !ok => "Failed".to_owned(),
                    _ => String::new(),
                };
                (summary, tool.output.clone())
            }
            _ => {
                let summary = if ok {
                    String::new()
                } else {
                    "Failed".to_owned()
                };
                (summary, tool.output.clone())
            }
        };
        let ok = ok && tool.exit.is_none_or(|code| code == 0);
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

    fn request(&mut self, rpc: Value, params: &Value) {
        let call = params.get("toolCall").cloned().unwrap_or(Value::Null);
        let tool_id = text_of(&call, "toolCallId");
        if !tool_id.is_empty() {
            self.merge(&tool_id, &call);
            self.start(&tool_id);
        }
        let options: Vec<(String, String)> = params
            .get("options")
            .and_then(Value::as_array)
            .map(|options| {
                options
                    .iter()
                    .map(|option| (text_of(option, "kind"), text_of(option, "optionId")))
                    .filter(|(kind, id)| !kind.is_empty() && !id.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let offers = |kind: &str| options.iter().any(|(known, _)| known == kind);
        let mut choices = Vec::new();
        for (kind, choice) in [
            ("allow_once", "once"),
            ("allow_always", "always"),
            ("reject_once", "deny"),
            ("reject_always", "deny_always"),
        ] {
            if offers(kind) {
                choices.push(choice.to_owned());
            }
        }
        let empty = Tool::default();
        let tool = self.tools.get(&tool_id).unwrap_or(&empty);
        let (summary, command) = asked(tool, &self.folder);
        // The agent numbers its requests from the start again each time it starts.
        let id = RequestId::new(format!("{}-{}", self.turn, rpc_key(&rpc)));
        self.with_state(|state| {
            state.requests.retain(|known| known.id != id);
            state.requests.push(OpenRequest {
                id: id.clone(),
                rpc,
                options,
                tool: tool_id,
                answered: None,
            });
        });
        self.last = Last::Other;
        self.emit(BackendEvent::RequestOpened {
            id,
            kind: RequestKind::Approval,
            summary,
            command,
            choices,
            flagged: false,
        });
    }

    /// A request Mosspit answered is closed with that answer.
    fn answered_request(&mut self, rpc: &Value) {
        let closed: Vec<OpenRequest> = self
            .with_state(|state| {
                let (closed, open) = std::mem::take(&mut state.requests)
                    .into_iter()
                    .partition(|request| request.rpc == *rpc && request.answered.is_some());
                state.requests = open;
                closed
            })
            .unwrap_or_default();
        for request in closed {
            let outcome = request.answered.unwrap_or(RequestOutcome::Withdrawn);
            if outcome == RequestOutcome::Denied
                && let Some(tool) = self.tools.get_mut(&request.tool)
            {
                tool.refused = true;
            }
            self.emit(BackendEvent::RequestClosed {
                id: request.id,
                outcome,
            });
        }
    }

    /// The prompt's answer ends the turn.
    pub fn answered(&mut self, answer: Answer) {
        if self.done {
            return;
        }
        let ended = match answer {
            Ok(result) => {
                if let Some(usage) = result.get("usage") {
                    self.usage(usage);
                }
                match text_of(&result, "stopReason").as_str() {
                    "cancelled" => Ok(EndReason::Stopped),
                    "max_tokens" => Ok(EndReason::Truncated),
                    "max_turn_requests" => Err(format!(
                        "{} stopped after the most steps it takes in one turn. Send a message to let it carry on.",
                        self.name
                    )),
                    "refusal" => Err(format!("{} refused to carry on with this.", self.name)),
                    _ => Ok(EndReason::Completed),
                }
            }
            Err(CallError::Refused(error)) if error.code == AUTH_REQUIRED => {
                Err(self.signed_out.clone())
            }
            Err(CallError::Refused(error)) => Err(with_said(
                &format!("{} couldn't finish the turn.", self.name),
                &error.message,
            )),
            Err(CallError::Failed(_)) => {
                self.take(Inbound::Closed { too_long: false });
                return;
            }
        };
        self.close_requests();
        match ended {
            Ok(reason) => self.emit(BackendEvent::TurnEnded { reason }),
            Err(message) => self.emit(BackendEvent::Error {
                message,
                code: None,
            }),
        }
        self.end();
    }

    fn usage(&mut self, usage: &Value) {
        let count = |key: &str| usage.get(key).and_then(Value::as_u64);
        let charged = self.running.charge(&self.session, self.cost.take());
        if let Some(dollars) = charged {
            let micros = (dollars * 1_000_000.0).round();
            if micros.is_finite() && micros >= 0.0 && micros < u64::MAX as f64 {
                self.emit(BackendEvent::Charged {
                    micros: Micros(micros as u64),
                });
            }
        }
        let cached = count("cachedReadTokens");
        let input = count("inputTokens").map(|input| input + cached.unwrap_or(0));
        let thought = count("thoughtTokens");
        let output = count("outputTokens").map(|output| output + thought.unwrap_or(0));
        self.emit(BackendEvent::Usage(Usage {
            input_tokens: input,
            output_tokens: output,
            reasoning_tokens: thought,
            cached_input_tokens: cached,
        }));
    }

    /// Answers anything still open as cancelled, so no request outlives its turn.
    fn close_requests(&mut self) {
        let open: Vec<OpenRequest> = self
            .with_state(|state| std::mem::take(&mut state.requests))
            .unwrap_or_default();
        for request in open {
            if request.answered.is_none() {
                let connection = self.running.connection.clone();
                let rpc = request.rpc.clone();
                tokio::spawn(async move {
                    let _ = connection.respond(&rpc, super::cancelled()).await;
                });
            }
            self.emit(BackendEvent::RequestClosed {
                id: request.id,
                outcome: request.answered.unwrap_or(RequestOutcome::Withdrawn),
            });
        }
    }

    /// The ids of the requests a stream let go of early left unanswered, and the turn's end.
    pub fn abandon(&mut self) -> Vec<Value> {
        if self.done {
            return Vec::new();
        }
        let open = self
            .with_state(|state| std::mem::take(&mut state.requests))
            .unwrap_or_default();
        self.end();
        open.into_iter()
            .filter(|request| request.answered.is_none())
            .map(|request| request.rpc)
            .collect()
    }

    fn text(&mut self, message: &str, text: &str) {
        let gap = match &self.last {
            Last::Text(known, ended) if known != message => {
                Some(if *ended { "\n" } else { "\n\n" })
            }
            _ => None,
        };
        if let Some(gap) = gap {
            self.emit(BackendEvent::Text {
                delta: gap.to_owned(),
            });
        }
        self.last = Last::Text(message.to_owned(), text.ends_with('\n'));
        self.emit(BackendEvent::Text {
            delta: text.to_owned(),
        });
    }

    fn stopping(&self) -> bool {
        self.with_state(|state| state.stopping).unwrap_or(false)
    }

    fn emit(&mut self, event: BackendEvent) {
        self.out.push_back(Ok(Envelope::new(event)));
    }

    fn end(&mut self) {
        lock(&self.turns).states.remove(&self.turn);
        self.running.rest(&self.session);
        self.done = true;
    }

    fn with_state<R>(&self, f: impl FnOnce(&mut TurnState) -> R) -> Option<R> {
        lock(&self.turns).states.get_mut(&self.turn).map(f)
    }
}

/// The key a request's id is known by.
fn rpc_key(rpc: &Value) -> String {
    match rpc {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn chunk_text(update: &Value) -> Option<String> {
    let content = update.get("content")?;
    if content.get("type").and_then(Value::as_str) != Some("text") {
        return None;
    }
    content
        .get("text")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// The command a tool call runs, from its input.
fn command_of(tool: &Tool) -> String {
    match tool.input.get("command") {
        Some(Value::String(command)) => command.trim().to_owned(),
        Some(Value::Array(words)) => words
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" "),
        _ => String::new(),
    }
}

/// The files a tool call touches: its diffs, else its locations, else a path in its input.
fn paths_of(tool: &Tool) -> Vec<String> {
    if !tool.diffs.is_empty() {
        return tool.diffs.iter().map(|diff| diff.path.clone()).collect();
    }
    if !tool.locations.is_empty() {
        return tool.locations.clone();
    }
    ["path", "filePath", "file_path"]
        .iter()
        .find_map(|key| tool.input.get(*key).and_then(Value::as_str))
        .map(|path| vec![path.to_owned()])
        .unwrap_or_default()
}

fn paths_text(paths: &[String]) -> String {
    match paths {
        [] => String::new(),
        [one] => one.clone(),
        [first, rest @ ..] => format!("{first} and {} more", rest.len()),
    }
}

/// A tool call as a row names it.
fn row(tool: &Tool) -> (String, String) {
    let title = tool.title.trim().to_owned();
    match tool.kind.as_str() {
        "execute" => {
            let command = command_of(tool);
            (
                "shell".to_owned(),
                if command.is_empty() { title } else { command },
            )
        }
        "edit" | "read" | "delete" | "move" => {
            let paths = paths_of(tool);
            let input = if paths.is_empty() {
                title
            } else {
                paths_text(&paths)
            };
            (tool.kind.clone(), input)
        }
        "" | "other" => {
            let name = if tool.name.is_empty() {
                "tool"
            } else {
                &tool.name
            };
            (name.to_owned(), title)
        }
        kind => (kind.to_owned(), title),
    }
}

/// What a request asks, in a sentence, and the exact command or files.
fn asked(tool: &Tool, folder: &Path) -> (String, Option<String>) {
    let paths = paths_of(tool);
    match tool.kind.as_str() {
        "execute" => {
            let cwd = tool
                .input
                .get("cwd")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| tool.locations.first().cloned())
                .unwrap_or_default();
            let summary = if cwd.is_empty() {
                "wants to run a command.".to_owned()
            } else if Path::new(&cwd) == folder {
                "wants to run a command in its folder.".to_owned()
            } else {
                format!("wants to run a command in {cwd}.")
            };
            let command = command_of(tool);
            let command = if command.is_empty() {
                tool.title.trim().to_owned()
            } else {
                command
            };
            (summary, (!command.is_empty()).then_some(command))
        }
        "edit" => {
            let summary = match paths.as_slice() {
                [] => "wants to change files.".to_owned(),
                [one] => format!("wants to change {}.", shown_path(one, folder)),
                many => format!("wants to change {} files.", many.len()),
            };
            let listing = if tool.diffs.is_empty() {
                paths.join("\n")
            } else {
                tool.diffs
                    .iter()
                    .map(|diff| {
                        let (added, removed) = line_counts(diff);
                        let new = if diff.old.is_none() { " (new)" } else { "" };
                        format!("{}{new}  +{added} \u{2212}{removed}", diff.path)
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            (summary, (!listing.is_empty()).then_some(listing))
        }
        "delete" => (
            match paths.as_slice() {
                [one] => format!("wants to delete {}.", shown_path(one, folder)),
                _ => "wants to delete files.".to_owned(),
            },
            (!paths.is_empty()).then(|| paths.join("\n")),
        ),
        "move" => (
            "wants to move files.".to_owned(),
            (!paths.is_empty()).then(|| paths.join("\n")),
        ),
        "read" => (
            match paths.as_slice() {
                [one] => format!("wants to read {}.", shown_path(one, folder)),
                _ => "wants to read files.".to_owned(),
            },
            (!paths.is_empty()).then(|| paths.join("\n")),
        ),
        _ => {
            let title = tool.title.trim();
            let summary = if title.is_empty() {
                "wants to use a tool.".to_owned()
            } else {
                format!("wants to use {title}.")
            };
            let input = match &tool.input {
                Value::Null => None,
                Value::Object(fields) if fields.is_empty() => None,
                input => Some(clip(&input.to_string(), OUTPUT_LENGTH)),
            };
            (summary, input)
        }
    }
}

/// A path as a request names it: inside the bot's folder, from there.
fn shown_path(path: &str, folder: &Path) -> String {
    match Path::new(path).strip_prefix(folder) {
        Ok(inside) if !inside.as_os_str().is_empty() => inside.display().to_string(),
        _ => path.to_owned(),
    }
}

/// Lines added and removed by one change.
fn line_counts(diff: &Diff) -> (usize, usize) {
    let old: Vec<&str> = diff
        .old
        .as_deref()
        .map_or_else(Vec::new, |old| old.lines().collect());
    let new: Vec<&str> = diff.new.lines().collect();
    let kept = common_lines(&old, &new).len();
    (new.len() - kept, old.len() - kept)
}

fn counts_text(diffs: &[Diff]) -> String {
    let (added, removed) = diffs.iter().fold((0, 0), |(a, r), diff| {
        let (added, removed) = line_counts(diff);
        (a + added, r + removed)
    });
    format!("+{added} \u{2212}{removed}")
}

/// Each change as its path and its lines, those removed marked `-` and those added `+`.
fn diff_text(diffs: &[Diff]) -> String {
    diffs
        .iter()
        .map(|diff| {
            let old: Vec<&str> = diff
                .old
                .as_deref()
                .map_or_else(Vec::new, |old| old.lines().collect());
            let new: Vec<&str> = diff.new.lines().collect();
            let kept = common_lines(&old, &new);
            let mut lines = vec![diff.path.clone()];
            let (mut i, mut j) = (0, 0);
            for (at_old, at_new) in kept.into_iter().chain([(old.len(), new.len())]) {
                lines.extend(old[i..at_old].iter().map(|line| format!("-{line}")));
                lines.extend(new[j..at_new].iter().map(|line| format!("+{line}")));
                if at_old < old.len() {
                    lines.push(format!(" {}", old[at_old]));
                }
                i = at_old + 1;
                j = at_new + 1;
            }
            lines.join("\n")
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// The lines two texts share, in order, as pairs of positions. A file too long to compare
/// line by line counts as replaced whole.
fn common_lines(old: &[&str], new: &[&str]) -> Vec<(usize, usize)> {
    if old.is_empty() || new.is_empty() || old.len() > DIFF_LINES || new.len() > DIFF_LINES {
        return Vec::new();
    }
    let mut table = vec![vec![0u32; new.len() + 1]; old.len() + 1];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            table[i][j] = if old[i] == new[j] {
                table[i + 1][j + 1] + 1
            } else {
                table[i + 1][j].max(table[i][j + 1])
            };
        }
    }
    let (mut i, mut j, mut pairs) = (0, 0, Vec::new());
    while i < old.len() && j < new.len() {
        if old[i] == new[j] {
            pairs.push((i, j));
            i += 1;
            j += 1;
        } else if table[i + 1][j] >= table[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    pairs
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

#[cfg(test)]
mod tests {
    use super::*;

    fn diff(old: Option<&str>, new: &str) -> Diff {
        Diff {
            path: "/w/a.txt".into(),
            old: old.map(str::to_owned),
            new: new.into(),
        }
    }

    #[test]
    fn a_change_counts_and_shows_only_the_lines_it_touches() {
        let change = diff(Some("one\ntwo\nthree\n"), "one\n2\nthree\nfour\n");
        assert_eq!(line_counts(&change), (2, 1));
        assert_eq!(
            diff_text(&[change]),
            "/w/a.txt\n one\n-two\n+2\n three\n+four"
        );
    }

    #[test]
    fn a_new_file_is_all_added() {
        let change = diff(None, "moss");
        assert_eq!(line_counts(&change), (1, 0));
        assert_eq!(counts_text(std::slice::from_ref(&change)), "+1 \u{2212}0");
        assert_eq!(diff_text(&[change]), "/w/a.txt\n+moss");
    }

    #[test]
    fn a_path_in_the_bots_folder_is_named_from_there() {
        assert_eq!(shown_path("/w/notes/a.txt", Path::new("/w")), "notes/a.txt");
        assert_eq!(
            shown_path("/elsewhere/a.txt", Path::new("/w")),
            "/elsewhere/a.txt"
        );
    }
}
