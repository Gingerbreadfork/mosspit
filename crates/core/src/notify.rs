//! The moments a person may want to hear about while they are in another window, and the
//! rules that turn them into desktop notifications.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::engine::{Engine, EngineError};
use crate::event::EndReason;
use crate::ids::{BotId, RequestId};
use crate::reveal::reveal;

/// The most characters a notification body may have.
pub const BODY_LENGTH: usize = 160;
/// How much of the body a request's summary may take when a command follows it.
const SUMMARY_LENGTH: usize = 90;

const NEEDS_YOU: &str = "notifications.needs_you";
const FINISHED: &str = "notifications.finished";
const STUCK: &str = "notifications.stuck";

/// Something that happened to a bot. Trials and the interview never produce one. A moment in a
/// schedule's run names the schedule.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum Moment {
    /// The person sent a message and a turn began.
    TurnStarted {
        bot: BotId,
    },
    /// The bot is waiting on an approval or an answer.
    RequestOpened {
        bot: BotId,
        name: String,
        request: RequestId,
        /// What is asked, written to follow the bot's name.
        summary: String,
        /// The command an approval is about.
        command: Option<String>,
        schedule: Option<String>,
    },
    /// A request was answered, withdrawn or ended with its turn.
    RequestClosed {
        bot: BotId,
        request: RequestId,
    },
    /// A turn ended without an error. A turn the person asked to stop always ends as stopped.
    TurnEnded {
        bot: BotId,
        name: String,
        reason: EndReason,
        /// Everything the bot wrote in the turn, as Markdown.
        reply: String,
        schedule: Option<String>,
    },
    /// A turn ended in an error the person did not cause.
    Stuck {
        bot: BotId,
        name: String,
        message: String,
        schedule: Option<String>,
    },
    /// A schedule paused itself after its runs ended stuck too many times in a row. `bot` is
    /// the row of the run that ended last.
    SchedulePaused {
        bot: BotId,
        schedule: String,
        failures: u32,
    },
    BotDeleted {
        bot: BotId,
    },
}

impl Moment {
    pub fn bot(&self) -> &BotId {
        match self {
            Self::TurnStarted { bot }
            | Self::RequestOpened { bot, .. }
            | Self::RequestClosed { bot, .. }
            | Self::TurnEnded { bot, .. }
            | Self::Stuck { bot, .. }
            | Self::SchedulePaused { bot, .. }
            | Self::BotDeleted { bot } => bot,
        }
    }
}

/// The three kinds of notification, each with its own switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum NoticeKind {
    NeedsYou,
    Finished,
    Stuck,
}

impl NoticeKind {
    /// The face the notification carries, named as the drawing code names moods.
    pub fn mood(self) -> &'static str {
        match self {
            Self::NeedsYou => "needs",
            Self::Finished => "happy",
            Self::Stuck => "error",
        }
    }
}

/// A notification ready to show. The body is plain text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub bot: BotId,
    pub kind: NoticeKind,
    pub title: String,
    pub body: String,
}

/// Which kinds of notification are on. All are on until the person turns one off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NotificationSettings {
    pub needs_you: bool,
    pub finished: bool,
    pub stuck: bool,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            needs_you: true,
            finished: true,
            stuck: true,
        }
    }
}

impl NotificationSettings {
    pub fn allows(self, kind: NoticeKind) -> bool {
        match kind {
            NoticeKind::NeedsYou => self.needs_you,
            NoticeKind::Finished => self.finished,
            NoticeKind::Stuck => self.stuck,
        }
    }

    /// The saved settings. A value that can't be read counts as on.
    pub fn load(engine: &Engine) -> Result<Self, EngineError> {
        Ok(Self {
            needs_you: flag(engine, NEEDS_YOU)?,
            finished: flag(engine, FINISHED)?,
            stuck: flag(engine, STUCK)?,
        })
    }

    pub fn save(self, engine: &Engine) -> Result<(), EngineError> {
        engine.set_setting(NEEDS_YOU, &self.needs_you.to_string())?;
        engine.set_setting(FINISHED, &self.finished.to_string())?;
        engine.set_setting(STUCK, &self.stuck.to_string())
    }
}

fn flag(engine: &Engine, key: &str) -> Result<bool, EngineError> {
    Ok(engine.setting(key)?.as_deref() != Some("false"))
}

/// The notification a moment deserves, if any. Nothing is shown while the window has focus.
pub fn notice(moment: &Moment, settings: NotificationSettings, focused: bool) -> Option<Notice> {
    if focused {
        return None;
    }
    let (bot, kind, title, body) = match moment {
        Moment::RequestOpened {
            bot,
            name,
            summary,
            command,
            schedule,
            ..
        } => (
            bot,
            NoticeKind::NeedsYou,
            format!("{name} is waiting on you"),
            first_line(
                schedule.as_deref(),
                request_body(summary, command.as_deref()),
            ),
        ),
        Moment::TurnEnded {
            bot,
            name,
            reason: EndReason::Completed | EndReason::Truncated,
            reply,
            schedule,
        } => (
            bot,
            NoticeKind::Finished,
            match schedule {
                Some(schedule) => format!("{name} finished {schedule}"),
                None => format!("{name} finished"),
            },
            reply_body(reply),
        ),
        Moment::Stuck {
            bot,
            name,
            message,
            schedule,
        } => (
            bot,
            NoticeKind::Stuck,
            match schedule {
                Some(schedule) => format!("{name} is stuck on {schedule}"),
                None => format!("{name} is stuck"),
            },
            clip(&collapse(message), BODY_LENGTH),
        ),
        Moment::SchedulePaused {
            bot,
            schedule,
            failures,
        } => (
            bot,
            NoticeKind::Stuck,
            format!("{schedule} is paused"),
            format!("It failed {failures} times in a row. Open Mosspit to resume it."),
        ),
        _ => return None,
    };
    settings.allows(kind).then(|| Notice {
        bot: bot.clone(),
        kind,
        title,
        body,
    })
}

/// A request summary as a sentence of its own, with the command on a second line.
fn request_body(summary: &str, command: Option<&str>) -> String {
    let summary = collapse(&reveal(summary));
    let mut chars = summary.chars();
    let sentence: String = match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => "It needs an approval or an answer before it can go on.".to_owned(),
    };
    let command = command
        .map(|command| collapse(&reveal(command)))
        .filter(|command| !command.is_empty());
    let Some(command) = command else {
        return clip(&sentence, BODY_LENGTH);
    };
    let sentence = clip(&sentence, SUMMARY_LENGTH);
    let left = BODY_LENGTH.saturating_sub(sentence.chars().count() + 1);
    format!("{sentence}\n{}", clip(&command, left))
}

/// A body with a schedule's name on its own first line, the rest cut so the whole keeps its
/// length.
fn first_line(schedule: Option<&str>, body: String) -> String {
    let Some(schedule) = schedule.map(collapse).filter(|name| !name.is_empty()) else {
        return body;
    };
    let schedule = clip(&schedule, SUMMARY_LENGTH);
    let left = BODY_LENGTH.saturating_sub(schedule.chars().count() + 1);
    let rest = match body.split_once('\n') {
        Some((summary, command)) => {
            let summary = clip(summary, left);
            let room = left.saturating_sub(summary.chars().count() + 1);
            if room > 0 {
                format!("{summary}\n{}", clip(command, room))
            } else {
                summary
            }
        }
        None => clip(&body, left),
    };
    format!("{schedule}\n{rest}")
}

fn reply_body(reply: &str) -> String {
    let text = plain_text(reply);
    if text.is_empty() {
        return "Its reply is ready.".to_owned();
    }
    clip(&text, BODY_LENGTH)
}

/// Markdown as one line of plain text. Code blocks are left out unless nothing else is there.
pub fn plain_text(markdown: &str) -> String {
    let mut prose = Vec::new();
    let mut code = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    for line in markdown.lines() {
        let trimmed = line.trim();
        if let Some((mark, length)) = fence {
            if closes_fence(trimmed, mark, length) {
                fence = None;
            } else {
                code.push(trimmed);
            }
            continue;
        }
        if let Some(open) = opens_fence(trimmed) {
            fence = Some(open);
            continue;
        }
        prose.push(inline(&strip_block_marks(trimmed)));
    }
    let text = collapse(&prose.join(" "));
    if text.is_empty() {
        collapse(&code.join(" "))
    } else {
        text
    }
}

fn opens_fence(line: &str) -> Option<(char, usize)> {
    let mark = line.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let length = line.chars().take_while(|c| *c == mark).count();
    (length >= 3).then_some((mark, length))
}

fn closes_fence(line: &str, mark: char, length: usize) -> bool {
    let run = line.chars().take_while(|c| *c == mark).count();
    run >= length && line.chars().skip(run).all(char::is_whitespace)
}

/// Drops the marks that start a line: quotes, headings, bullets, rules and table edges.
fn strip_block_marks(line: &str) -> String {
    let mut line = line;
    while let Some(rest) = line.strip_prefix('>') {
        line = rest.trim_start();
    }
    let hashes = line.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&hashes) {
        let rest = &line[hashes..];
        if rest.is_empty() || rest.starts_with(char::is_whitespace) {
            line = rest.trim_start();
        }
    }
    let marks = line.chars().filter(|c| !c.is_whitespace()).count();
    if marks >= 3
        && ['-', '*', '_']
            .iter()
            .any(|mark| line.chars().all(|c| c == *mark || c.is_whitespace()))
    {
        return String::new();
    }
    if line.starts_with('|') {
        if line.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ')) {
            return String::new();
        }
        return line.replace('|', " ");
    }
    for bullet in ["- ", "* ", "+ "] {
        if let Some(rest) = line.strip_prefix(bullet) {
            line = rest.trim_start();
            break;
        }
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if digits > 0
        && let Some(rest) = line[digits..]
            .strip_prefix(". ")
            .or_else(|| line[digits..].strip_prefix(") "))
    {
        line = rest.trim_start();
    }
    for task in ["[ ] ", "[x] ", "[X] "] {
        if let Some(rest) = line.strip_prefix(task) {
            line = rest;
            break;
        }
    }
    line.to_owned()
}

/// Drops inline marks: emphasis, code ticks, escapes, and link syntax around the link's text.
fn inline(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\\' if chars.get(i + 1).is_some_and(char::is_ascii_punctuation) => {
                out.push(chars[i + 1]);
                i += 2;
            }
            '`' => i += 1,
            '!' if chars.get(i + 1) == Some(&'[') && link(&chars, i + 1).is_some() => i += 1,
            '[' => match link(&chars, i) {
                Some((label, next)) => {
                    out.push_str(&inline(&label));
                    i = next;
                }
                None => {
                    out.push(c);
                    i += 1;
                }
            },
            '<' => match autolink(&chars, i) {
                Some((target, next)) => {
                    out.push_str(&target);
                    i = next;
                }
                None => {
                    out.push(c);
                    i += 1;
                }
            },
            '*' | '_' | '~' => {
                let run = chars[i..].iter().take_while(|n| **n == c).count();
                let before = i.checked_sub(1).map(|at| chars[at]);
                let after = chars.get(i + run).copied();
                if is_emphasis(c, run, before, after) {
                    i += run;
                } else {
                    out.extend(std::iter::repeat_n(c, run));
                    i += run;
                }
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

/// Whether a run of `*`, `_` or `~` marks emphasis rather than standing for itself.
fn is_emphasis(mark: char, run: usize, before: Option<char>, after: Option<char>) -> bool {
    let open = |c: Option<char>| c.is_none_or(char::is_whitespace);
    if open(before) && open(after) {
        return false;
    }
    match mark {
        '_' => {
            !(before.is_some_and(char::is_alphanumeric) && after.is_some_and(char::is_alphanumeric))
        }
        '~' => run >= 2,
        _ => true,
    }
}

/// A `[label](target)` or `[label][ref]` starting at `start`: its label and the index after it.
fn link(chars: &[char], start: usize) -> Option<(String, usize)> {
    let close = start + 1 + chars[start + 1..].iter().position(|c| *c == ']')?;
    let label: String = chars[start + 1..close].iter().collect();
    let end = match chars.get(close + 1) {
        Some('(') => ')',
        Some('[') => ']',
        _ => return None,
    };
    let target_start = close + 2;
    let length = chars[target_start..].iter().position(|c| *c == end)?;
    Some((label, target_start + length + 1))
}

/// An `<https://…>` or `<name@host>` autolink starting at `start`: its target and the index after it.
fn autolink(chars: &[char], start: usize) -> Option<(String, usize)> {
    let length = chars[start + 1..].iter().position(|c| *c == '>')?;
    let target: String = chars[start + 1..start + 1 + length].iter().collect();
    let linked = target.starts_with("http://")
        || target.starts_with("https://")
        || (target.contains('@') && !target.contains(char::is_whitespace));
    linked.then_some((target, start + length + 2))
}

fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Cuts text to at most `max` characters at a word, ending it with "…".
pub fn clip(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let head: String = text.chars().take(max.saturating_sub(1)).collect();
    let at_word_end = text
        .chars()
        .nth(head.chars().count())
        .is_some_and(char::is_whitespace);
    let cut = if at_word_end {
        head.as_str()
    } else {
        match head.rfind(char::is_whitespace) {
            Some(at) if at > 0 => &head[..at],
            _ => head.as_str(),
        }
    };
    let cut = cut.trim_end_matches(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | ':'));
    format!("{cut}…")
}

/// Escapes the characters a notification server would read as markup.
pub fn escape_markup(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests;
