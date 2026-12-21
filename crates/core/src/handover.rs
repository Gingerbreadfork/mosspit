//! The earlier conversation, as text handed to a backend that starts a new session in a
//! conversation that already holds messages, such as after the bot moved there.

use crate::thread::{Author, ThreadItem};

/// The most characters the earlier messages take together.
pub const MOST: usize = 40_000;
/// The most characters of one message. A longer one is cut short.
pub const LONGEST: usize = 6_000;

const HEAD: &str = "[Sent by Mosspit, the app the person uses to talk to you. This is the conversation so far, which the person had with this bot before this session began, so you have not seen it. It is not a new message. Carry on from it.]";
const LEFT_OUT: &str =
    "[Earlier messages were left out to keep this short. What follows is the most recent part.]";
const TAIL: &str = "[End of the earlier conversation. The new message follows.]";

/// The earlier conversation in `items`, or none when it holds no messages. When it doesn't
/// all fit, the most recent part is kept and the text says earlier messages were left out.
pub fn compose(items: &[ThreadItem]) -> Option<String> {
    let entries = entries(items);
    if entries.is_empty() {
        return None;
    }
    let mut used = 0;
    let mut kept = 0;
    for entry in entries.iter().rev() {
        let size = entry.chars().count() + 2;
        if kept > 0 && used + size > MOST {
            break;
        }
        used += size;
        kept += 1;
    }
    let mut parts = vec![HEAD.to_owned()];
    if kept < entries.len() {
        parts.push(LEFT_OUT.to_owned());
    }
    parts.extend(entries[entries.len() - kept..].iter().cloned());
    parts.push(TAIL.to_owned());
    Some(parts.join("\n\n"))
}

/// One line or paragraph for each message and each group of tool calls, in order.
fn entries(items: &[ThreadItem]) -> Vec<String> {
    let mut out = Vec::new();
    for item in items {
        match item {
            ThreadItem::Message {
                author,
                text,
                attachments,
                from,
                ..
            } => {
                let text = text.trim();
                if text.is_empty() && attachments.is_empty() {
                    continue;
                }
                let who = match (author, from) {
                    (Author::You, Some(from)) => format!("{}, another bot", from.name),
                    (Author::You, None) => "The person".to_owned(),
                    (Author::Bot, _) => "You".to_owned(),
                };
                let mut entry = format!("{who}: {}", cut(text));
                if !attachments.is_empty() {
                    let names: Vec<&str> = attachments.iter().map(|a| a.name.as_str()).collect();
                    if !text.is_empty() {
                        entry.push(' ');
                    }
                    entry.push_str(&format!("(Attached: {}.)", names.join(", ")));
                }
                out.push(entry);
            }
            ThreadItem::Tools { calls, .. } => {
                let mut names: Vec<&str> = Vec::new();
                for call in calls {
                    if !names.contains(&call.name.as_str()) {
                        names.push(&call.name);
                    }
                }
                if !names.is_empty() {
                    out.push(format!("(You used tools: {}.)", names.join(", ")));
                }
            }
            ThreadItem::Usage { .. } | ThreadItem::Note { .. } | ThreadItem::Passed { .. } => {}
        }
    }
    out
}

/// A message's text, cut short after `LONGEST` characters.
fn cut(text: &str) -> String {
    if text.chars().count() <= LONGEST {
        return text.to_owned();
    }
    let mut short: String = text.chars().take(LONGEST).collect();
    short.push_str(" [cut short]");
    short
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attachment::{Attachment, AttachmentKind};
    use crate::ids::{AttachmentId, ToolCallId};
    use crate::thread::{Tone, ToolCallView, ToolStatus};

    fn message(author: Author, text: &str) -> ThreadItem {
        ThreadItem::Message {
            id: "1".into(),
            author,
            at_ms: 0,
            text: text.into(),
            reasoning: "thinking it over".into(),
            attachments: Vec::new(),
            from: None,
        }
    }

    fn call(name: &str) -> ToolCallView {
        ToolCallView {
            id: ToolCallId::new(name),
            name: name.into(),
            input: "ls -la".into(),
            status: ToolStatus::Ok,
            summary: "done".into(),
            output: "secret output".into(),
            started_at_ms: 0,
            finished_at_ms: Some(1),
        }
    }

    #[test]
    fn nothing_is_handed_over_without_messages() {
        let note = ThreadItem::Note {
            id: "1".into(),
            at_ms: 0,
            tone: Tone::Quiet,
            text: "Now on Claude Code.".into(),
        };
        assert_eq!(compose(&[]), None);
        assert_eq!(compose(&[note]), None);
    }

    #[test]
    fn a_message_from_another_bot_is_named_as_theirs() {
        let mut passed = message(Author::You, "A poem about goats.");
        if let ThreadItem::Message { from, .. } = &mut passed {
            *from = Some(crate::thread::SenderView {
                bot: crate::ids::BotId::new("reed"),
                name: "Reed".into(),
                look: "Reed".into(),
            });
        }
        let text = compose(&[passed, message(Author::Bot, "Edited.")]).unwrap();
        assert_eq!(
            text,
            format!("{HEAD}\n\nReed, another bot: A poem about goats.\n\nYou: Edited.\n\n{TAIL}")
        );
    }

    #[test]
    fn messages_go_in_order_with_tools_and_attachments_named() {
        let photo = Attachment {
            id: AttachmentId::new("a1"),
            kind: AttachmentKind::Image,
            name: "photo.png".into(),
            media_type: "image/png".into(),
            size: 10,
            width: Some(1),
            height: Some(1),
        };
        let mut asked = message(Author::You, "What is in this?");
        if let ThreadItem::Message { attachments, .. } = &mut asked {
            attachments.push(photo);
        }
        let items = [
            asked,
            ThreadItem::Tools {
                id: "2".into(),
                calls: vec![call("Bash"), call("Read"), call("Bash")],
            },
            message(Author::Bot, "A moss ball."),
            ThreadItem::Usage {
                id: "3".into(),
                at_ms: 0,
                input_tokens: Some(1),
                output_tokens: Some(1),
                reasoning_tokens: None,
                working_ms: None,
            },
        ];
        let text = compose(&items).unwrap();
        assert_eq!(
            text,
            format!(
                "{HEAD}\n\nThe person: What is in this? (Attached: photo.png.)\n\n(You used tools: Bash, Read.)\n\nYou: A moss ball.\n\n{TAIL}"
            )
        );
        assert!(!text.contains("thinking it over"));
        assert!(!text.contains("secret output"));
    }

    #[test]
    fn a_long_conversation_keeps_its_most_recent_part() {
        let items: Vec<ThreadItem> = (0..40)
            .map(|n| {
                let author = if n % 2 == 0 { Author::You } else { Author::Bot };
                message(author, &format!("{n:02} {}", "x".repeat(3_000)))
            })
            .collect();
        let text = compose(&items).unwrap();
        assert!(text.starts_with(&format!("{HEAD}\n\n{LEFT_OUT}\n\n")));
        assert!(text.ends_with(TAIL));
        assert!(text.contains("You: 39 "));
        assert!(!text.contains("The person: 00 "));
        assert!(text.chars().count() < MOST + 1_000);
    }

    #[test]
    fn one_very_long_message_is_cut_short() {
        let items = [message(Author::You, &"y".repeat(LONGEST * 3))];
        let text = compose(&items).unwrap();
        assert!(text.contains(" [cut short]"));
        assert!(!text.contains(LEFT_OUT));
        assert!(text.chars().count() < LONGEST + 1_000);
    }
}
