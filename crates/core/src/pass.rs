//! What a bot is told when it may pass its work to other bots, or is sent another bot's
//! reply, and the notes for a reply that wasn't passed on.

use crate::event::NotPassed;

/// How many times work may be passed between bots, counted from the person's message.
pub const MAX_PASSES: u32 = 8;

/// A bot that work may be passed to, as it is listed for the model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Peer<'a> {
    pub name: &'a str,
    pub role: &'a str,
}

/// The note added after the person's message when it tagged other bots.
pub fn tagged_note(peers: &[Peer<'_>]) -> String {
    let (whom, tag) = if peers.len() == 1 {
        ("another bot", "the bot's tag")
    } else {
        ("other bots", "a bot's tag")
    };
    format!(
        "[Mosspit: the person tagged {whom}. To pass your work on, start a new line of your reply with {tag} and say what you want from it. That bot is then sent your whole reply, and it can't see anything else in this conversation. You can pass to a bot once for this request, so ask for its work back if you need it.\n{}]",
        list(peers)
    )
}

/// What the bot called `me` is sent for another bot's reply: who it is from, the reply, how
/// to answer when it `can_answer`, then the other bots it may pass to, if any.
pub fn from_bot(
    sender: Peer<'_>,
    me: &str,
    reply: &str,
    can_answer: bool,
    others: &[Peer<'_>],
) -> String {
    let name = sender.name;
    let role = if sender.role.trim().is_empty() {
        String::new()
    } else {
        format!(" {name}'s role: {}", sentence(sender.role))
    };
    let answer = if can_answer {
        format!(
            "{name} sees your reply only if you start a line of it with @{name}. Do that when {name} asked for your work back or needs it to carry on, and not only to thank it or to confirm."
        )
    } else {
        format!("{name} won't see your reply.")
    };
    let mut text = format!(
        "[Mosspit: the message below is from {name}, another bot here, not from the person.{role} {name} wrote it while working on a request from the person, and where it says @{me} it is speaking to you. Do what it asks of you. Your reply is shown to the person.]\n\n{reply}\n\n[Mosspit: that is the end of {name}'s message. {answer}]"
    );
    if !others.is_empty() {
        text.push_str(&format!(
            "\n\n[You can also pass your work on to:\n{}]",
            list(others)
        ));
    }
    text
}

/// What marks an earlier message from another bot in the history a chat backend is sent.
pub fn history_mark(name: &str) -> String {
    format!("[From {name}, another bot] ")
}

/// The note in the sender's conversation for a reply that wasn't passed on.
pub fn not_passed(why: &NotPassed) -> String {
    match why {
        NotPassed::Limit { passes } => {
            format!("Mosspit stopped here: this has been passed between bots {passes} times.")
        }
        NotPassed::Gone { name } => format!("{name} is gone, so this wasn't passed on."),
        NotPassed::Failed { name, reason } => format!("{name} couldn't be passed this: {reason}"),
    }
}

/// One line per bot: its tag, and its role when it has one.
fn list(peers: &[Peer<'_>]) -> String {
    peers
        .iter()
        .map(|peer| {
            if peer.role.trim().is_empty() {
                format!("@{}", peer.name)
            } else {
                format!("@{}: {}", peer.name, sentence(peer.role))
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A role as a sentence, with a full stop when it has no ending of its own.
fn sentence(role: &str) -> String {
    let role = role.trim();
    if role.ends_with(['.', '!', '?']) {
        role.to_owned()
    } else {
        format!("{role}.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FERN: Peer<'static> = Peer {
        name: "Fern",
        role: "Writes release notes",
    };
    const WREN: Peer<'static> = Peer {
        name: "Wren",
        role: "Summarises meetings.",
    };
    const REED: Peer<'static> = Peer {
        name: "Reed",
        role: "Fixes flaky tests",
    };

    #[test]
    fn one_tagged_bot_is_another_bot() {
        assert_eq!(
            tagged_note(&[FERN]),
            "[Mosspit: the person tagged another bot. To pass your work on, start a new line of your reply with the bot's tag and say what you want from it. That bot is then sent your whole reply, and it can't see anything else in this conversation. You can pass to a bot once for this request, so ask for its work back if you need it.\n@Fern: Writes release notes.]"
        );
    }

    #[test]
    fn more_tagged_bots_are_other_bots_each_on_a_line() {
        assert_eq!(
            tagged_note(&[FERN, WREN]),
            "[Mosspit: the person tagged other bots. To pass your work on, start a new line of your reply with a bot's tag and say what you want from it. That bot is then sent your whole reply, and it can't see anything else in this conversation. You can pass to a bot once for this request, so ask for its work back if you need it.\n@Fern: Writes release notes.\n@Wren: Summarises meetings.]"
        );
    }

    #[test]
    fn a_bot_with_no_role_is_listed_by_its_tag_alone() {
        let plain = Peer {
            name: "Fern",
            role: " ",
        };
        assert!(tagged_note(&[plain]).ends_with("need it.\n@Fern]"));
    }

    #[test]
    fn a_reply_from_a_bot_says_who_it_is_from_and_how_to_answer() {
        assert_eq!(
            from_bot(REED, "Fern", "Here is the poem.", true, &[]),
            "[Mosspit: the message below is from Reed, another bot here, not from the person. Reed's role: Fixes flaky tests. Reed wrote it while working on a request from the person, and where it says @Fern it is speaking to you. Do what it asks of you. Your reply is shown to the person.]\n\nHere is the poem.\n\n[Mosspit: that is the end of Reed's message. Reed sees your reply only if you start a line of it with @Reed. Do that when Reed asked for your work back or needs it to carry on, and not only to thank it or to confirm.]"
        );
    }

    #[test]
    fn a_reply_that_cannot_be_answered_says_so() {
        assert!(from_bot(REED, "Fern", "Hi", false, &[]).ends_with(
            "\n\nHi\n\n[Mosspit: that is the end of Reed's message. Reed won't see your reply.]"
        ));
    }

    #[test]
    fn a_sender_with_no_role_has_no_role_sentence() {
        let plain = Peer {
            name: "Reed",
            role: "",
        };
        assert_eq!(
            from_bot(plain, "Fern", "Hi", false, &[]),
            "[Mosspit: the message below is from Reed, another bot here, not from the person. Reed wrote it while working on a request from the person, and where it says @Fern it is speaking to you. Do what it asks of you. Your reply is shown to the person.]\n\nHi\n\n[Mosspit: that is the end of Reed's message. Reed won't see your reply.]"
        );
    }

    #[test]
    fn the_other_bots_follow_the_reply() {
        assert!(from_bot(REED, "Sage", "Hi", false, &[FERN, WREN]).ends_with(
            "Reed won't see your reply.]\n\n[You can also pass your work on to:\n@Fern: Writes release notes.\n@Wren: Summarises meetings.]"
        ));
    }

    #[test]
    fn an_earlier_message_from_a_bot_is_marked_in_the_history() {
        assert_eq!(history_mark("Reed"), "[From Reed, another bot] ");
    }

    #[test]
    fn notes_say_why_nothing_was_passed() {
        assert_eq!(
            not_passed(&NotPassed::Limit { passes: MAX_PASSES }),
            "Mosspit stopped here: this has been passed between bots 8 times."
        );
        assert_eq!(
            not_passed(&NotPassed::Gone {
                name: "Fern".into()
            }),
            "Fern is gone, so this wasn't passed on."
        );
        assert_eq!(
            not_passed(&NotPassed::Failed {
                name: "Fern".into(),
                reason: "The bot is still working on the last message.".into()
            }),
            "Fern couldn't be passed this: The bot is still working on the last message."
        );
    }
}
