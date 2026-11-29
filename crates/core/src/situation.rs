//! What a turn is sent ahead of the conversation: the bot's name and role, its backend's note
//! about Mosspit, the schedule a run came from, and the person's instructions.

use jiff::Timestamp;
use jiff::civil::{Date, Weekday};
use jiff::tz::TimeZone;

use crate::backend::BackendKind;
use crate::identity::{self, name_and_role};
use crate::schedule::{TimeOfDay, clock};

/// The longest note a person may write, in characters.
pub const NOTE_LENGTH: usize = 4_000;
/// Stands for today's date in a note.
pub const DATE: &str = "{date}";

const CHAT_NOTE: &str = "You are running in Mosspit, a desktop app where one person keeps several AI bots and talks to each in its own conversation.

What that means for this conversation:
- Your replies are shown as Markdown. Headings, lists, tables, task lists, links and fenced code with syntax highlighting all render. An image in a reply appears as a link, and HTML and maths notation appear as plain text.
- The person can attach images and text files. A text file arrives inside their message as \"Attached file: \" and its name, then its contents in a code fence.
- Mosspit gives you no tools on this connection. Nothing here lets you run commands, open files or browse the web for the person, so say so when a task needs that.
- The person may send more messages while you are replying. They arrive together as your next message.
- Mosspit can notify the person on their desktop when you finish, so they may be away while you write.
- The person can have Mosspit send you a message on a schedule, in its Schedules section, where each run is its own conversation. They can also start a new conversation with you or ask you to try a reply again. Those are done in Mosspit, not by you.
- Today is {date} where the person is.";

// Nothing is said about when a message sent during a run arrives, since one with an image
// waits for the next turn.
const HERMES_NOTE: &str = "You are running in Mosspit, a desktop app where one person keeps several AI bots and talks to each in its own conversation.

What that means for this conversation, which replaces any assumption that the display is plain text:
- Your replies are rendered as Markdown, so use it where it helps. Headings, lists, tables, task lists, links and fenced code with syntax highlighting all render. An image in a reply appears as a link, and HTML and maths notation appear as plain text.
- Mosspit cannot fetch files from the machine you run on. To hand one over, give its path or put its contents in your reply. A MEDIA: tag would show as plain text.
- The person sees your tool calls and their results as they happen. A command that needs approval is shown to them to allow or deny, and you are told their answer.
- The person can attach images and text files. A text file arrives inside their message as \"Attached file: \" and its name, then its contents in a code fence.
- Mosspit can notify the person on their desktop when you finish or need an answer, so they may be away while you work.
- Mosspit can send a bot a message on a schedule, in its Schedules section, where each run is its own conversation. That is separate from your own cron jobs, whose results Mosspit does not show.
- Today is {date} where the person is.";

// Nothing is said about when a message sent during a run arrives, since one with an image
// waits for the next turn.
const CODEX_NOTE: &str = "You are running in Mosspit, a desktop app where one person keeps several AI bots and talks to each in its own conversation.

What that means for this conversation, which replaces any assumption that the display is a terminal:
- Your replies are rendered as Markdown, so use it where it helps. Headings, lists, tables, task lists, links and fenced code with syntax highlighting all render. An image in a reply appears as a link, and HTML and maths notation appear as plain text.
- The commands you run and the files you change are on the person's own computer, in your working folder, inside Codex's sandbox. The person sees each command, its output and each change as it happens.
- When you need permission to run a command or change files, Mosspit shows the request to the person, who allows or denies it.
- The person can attach images and text files. A text file arrives inside their message as \"Attached file: \" and its name, then its contents in a code fence.
- Mosspit can notify the person on their desktop when you finish or need an answer, so they may be away while you work.
- Mosspit can send a bot a message on a schedule, in its Schedules section, where each run is its own conversation.
- Today is {date} where the person is.";

// The person's own Claude Code settings decide what runs without asking, so nothing here
// promises that a request comes first.
const CLAUDE_NOTE: &str = "You are running in Mosspit, a desktop app where one person keeps several AI bots and talks to each in its own conversation. Mosspit starts the Claude Code the person installed and talks to it for them.

What that means for this conversation, which replaces any assumption that the display is a terminal:
- Your replies are rendered as Markdown, so use it where it helps. Headings, lists, tables, task lists, links and fenced code with syntax highlighting all render. An image in a reply appears as a link, and HTML and maths notation appear as plain text.
- The commands you run and the files you change are on the person's own computer, in your working folder. The person sees each command, its output and each change as it happens.
- When you need permission to run a command or change files, Mosspit shows the request to the person, who allows it once, allows it for this session or denies it. Their own Claude Code settings decide what runs without asking.
- A question you ask with your question tool is shown to the person, who answers it in Mosspit.
- The person can attach images and text files. A text file arrives inside their message as \"Attached file: \" and its name, then its contents in a code fence.
- Mosspit can notify the person on their desktop when you finish or need an answer, so they may be away while you work.
- Mosspit can send a bot a message on a schedule, in its Schedules section, where each run is its own conversation.
- Today is {date} where the person is.";

// An agent decides for itself when to ask first, so nothing here promises that it will.
const AGENT_NOTE: &str = "You are running in Mosspit, a desktop app where one person keeps several AI bots and talks to each in its own conversation. Mosspit starts you as an agent over the Agent Client Protocol.

What that means for this conversation, which replaces any assumption that the display is a terminal:
- Your replies are rendered as Markdown, so use it where it helps. Headings, lists, tables, task lists, links and fenced code with syntax highlighting all render. An image in a reply appears as a link, and HTML and maths notation appear as plain text.
- The commands you run and the files you change are on the person's own computer, in your working folder. The person sees each command, its output and each change as it happens.
- Any request you make for permission is shown to the person, who answers it. Your own settings decide when you ask.
- The person can attach images and text files. A text file arrives inside their message as \"Attached file: \" and its name, then its contents in a code fence.
- A message the person sends while you work reaches you once your reply is done.
- Mosspit can notify the person on their desktop when you finish or need an answer, so they may be away while you work.
- Today is {date} where the person is.";

/// What heads the text Mosspit adds to an agent's prompt, so the agent never takes it for
/// the person's own words.
pub const FROM_MOSSPIT: &str = "[Sent by Mosspit, the app the person uses to talk to you, on their behalf. This is not a message from the person. Their message follows separately.]";

const INSTRUCTIONS: &str =
    "Instructions from the person. They come first where they differ from anything above:";

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// The note a backend of this kind sends until the person writes their own.
pub fn default_note(kind: BackendKind) -> &'static str {
    match kind {
        BackendKind::OpenAi => CHAT_NOTE,
        BackendKind::Hermes => HERMES_NOTE,
        BackendKind::Codex => CODEX_NOTE,
        BackendKind::ClaudeCode => CLAUDE_NOTE,
        BackendKind::Acp => AGENT_NOTE,
    }
}

/// The text Mosspit sends ahead of a turn as an agent receives it: in the prompt itself,
/// marked as Mosspit's.
pub fn for_agent(text: &str) -> String {
    format!("{FROM_MOSSPIT}\n\n{text}")
}

/// A note as it is kept: trimmed, and `None` when it is the default for the kind. Refused
/// with a sentence when it is too long.
pub fn checked_note(kind: BackendKind, text: &str) -> Result<Option<String>, String> {
    let text = text.trim();
    if text.chars().count() > NOTE_LENGTH {
        return Err("Keep the note to 4,000 characters or fewer.".to_owned());
    }
    Ok((text != default_note(kind)).then(|| text.to_owned()))
}

/// The bot a conversation runs as. A plain Hermes conversation has none.
#[derive(Clone, Copy, Debug)]
pub struct Persona<'a> {
    pub name: &'a str,
    pub role: &'a str,
    pub instructions: &'a str,
}

/// What a schedule's run adds.
#[derive(Clone, Debug)]
pub enum Run<'a> {
    /// The turn the schedule sent, which starts the run.
    Opening {
        schedule: &'a str,
        /// The schedule's rule in words.
        rule: &'a str,
        now: TimeOfDay,
        /// When the run was due, for a run that started late.
        due: Option<TimeOfDay>,
        hour12: bool,
    },
    /// A turn after the first, once the person has replied.
    Reply { schedule: &'a str },
}

/// Everything a turn's text is made from, gathered by the engine.
#[derive(Clone, Debug)]
pub struct Situation<'a> {
    pub persona: Option<Persona<'a>>,
    /// The backend's note, or `None` when it is off.
    pub note: Option<&'a str>,
    pub today: Date,
    pub run: Option<Run<'a>>,
}

/// The text sent ahead of the conversation. With no note it is the identity alone, and
/// nothing for a conversation without one.
pub fn compose(situation: &Situation<'_>) -> Option<String> {
    let note = situation
        .note
        .map(str::trim)
        .filter(|note| !note.is_empty());
    let Some(note) = note else {
        return situation
            .persona
            .and_then(|p| identity::compose(p.name, p.role, p.instructions));
    };
    let mut parts = Vec::new();
    if let Some(persona) = situation.persona {
        parts.push(name_and_role(persona.name, persona.role));
    }
    parts.push(note.replace(DATE, &day_in_words(situation.today)));
    if let Some(run) = &situation.run {
        parts.push(run_paragraph(run));
    }
    if let Some(persona) = situation.persona
        && !persona.instructions.is_empty()
    {
        parts.push(format!("{INSTRUCTIONS}\n{}", persona.instructions));
    }
    Some(parts.join("\n\n"))
}

fn run_paragraph(run: &Run<'_>) -> String {
    match run {
        Run::Opening {
            schedule,
            rule,
            now,
            due,
            hour12,
        } => {
            let mut text = format!(
                "This message was sent by a schedule the person set up in Mosspit, called \"{schedule}\". Its rule: {rule}. It is now {}.",
                clock(*now, *hour12)
            );
            if let Some(due) = due {
                text.push_str(&format!(" It was due at {}.", clock(*due, *hour12)));
            }
            text.push_str(" The person did not type it just now and may not be at the screen, so make your reply complete on its own, and ask a question only if you cannot go on without the answer. Each run of a schedule starts a new conversation.");
            text
        }
        Run::Reply { schedule } => format!(
            "This conversation was started by a schedule the person set up in Mosspit, called \"{schedule}\". The person is now replying to it."
        ),
    }
}

/// A date as "Sunday 29 November 2026".
pub fn day_in_words(date: Date) -> String {
    let weekday = match date.weekday() {
        Weekday::Monday => "Monday",
        Weekday::Tuesday => "Tuesday",
        Weekday::Wednesday => "Wednesday",
        Weekday::Thursday => "Thursday",
        Weekday::Friday => "Friday",
        Weekday::Saturday => "Saturday",
        Weekday::Sunday => "Sunday",
    };
    let month = MONTHS[usize::from(date.month().unsigned_abs()) - 1];
    format!("{weekday} {} {month} {}", date.day(), date.year())
}

/// The local date at an instant.
pub fn date_at(ms: i64, zone: &TimeZone) -> Date {
    local(ms, zone).date()
}

/// The local time of day at an instant, to the minute.
pub fn time_at(ms: i64, zone: &TimeZone) -> TimeOfDay {
    let time = local(ms, zone).time();
    TimeOfDay {
        hour: time.hour().unsigned_abs(),
        minute: time.minute().unsigned_abs(),
    }
}

fn local(ms: i64, zone: &TimeZone) -> jiff::civil::DateTime {
    let at = Timestamp::from_millisecond(ms).unwrap_or(Timestamp::UNIX_EPOCH);
    zone.to_datetime(at)
}

#[cfg(test)]
mod tests;
