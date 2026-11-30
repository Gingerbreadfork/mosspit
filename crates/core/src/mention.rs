//! Finding bots tagged in text, such as `@Fern`, and the bots a reply is addressed to.
//!
//! A tag is `@` and a bot's whole name, matched without regard to case. The `@` starts the
//! text or follows a character that is not a letter, digit or `@`, and the name ends the text
//! or is followed by a character that is not a letter or digit.

use std::ops::Range;

use crate::ids::BotId;

/// Every bot tagged in `text`, in order of first appearance, each once.
pub fn tagged(text: &str, bots: &[(BotId, String)]) -> Vec<BotId> {
    unique(spans(text, bots).into_iter().map(|(_, bot)| bot))
}

/// The bots a reply is addressed to: those tagged at the start of a line. Markdown that may
/// come before the tag on its line is passed over: spaces, `>`, `-`, `*`, `_`, `#`.
pub fn addressed(text: &str, bots: &[(BotId, String)]) -> Vec<BotId> {
    let mut found = Vec::new();
    let mut fenced = false;
    for line in text.split('\n') {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        let rest = line.trim_start_matches([' ', '>', '-', '*', '_', '#']);
        if !rest.starts_with('@') {
            continue;
        }
        if let Some(bot) = tag_at(rest, 0, bots) {
            found.push(bot.1);
        }
    }
    unique(found.into_iter())
}

/// The byte ranges of every tag in `text` with its bot, for callers that draw them.
pub fn spans(text: &str, bots: &[(BotId, String)]) -> Vec<(Range<usize>, BotId)> {
    let mut out = Vec::new();
    let mut previous: Option<char> = None;
    let mut skip_to = 0;
    for (at, c) in text.char_indices() {
        let after_tag = at < skip_to;
        let starts = c == '@' && !after_tag && previous.is_none_or(|p| !joins(p) && p != '@');
        previous = Some(c);
        if !starts {
            continue;
        }
        if let Some((end, bot)) = tag_at(text, at, bots) {
            out.push((at..end, bot));
            skip_to = end;
        }
    }
    out
}

/// The tag whose `@` is at byte `at`, as its end and its bot. The longest name wins, and of
/// names that match alike, the first given.
fn tag_at(text: &str, at: usize, bots: &[(BotId, String)]) -> Option<(usize, BotId)> {
    let after = &text[at + 1..];
    let mut best: Option<(usize, &BotId)> = None;
    for (bot, name) in bots {
        let Some(length) = name_length(after, name) else {
            continue;
        };
        if best.is_none_or(|(longest, _)| length > longest) {
            best = Some((length, bot));
        }
    }
    best.map(|(length, bot)| (at + 1 + length, bot.clone()))
}

/// How many bytes of `text` the name takes when `text` starts with it and nothing joins on
/// after it.
fn name_length(text: &str, name: &str) -> Option<usize> {
    if name.is_empty() {
        return None;
    }
    let mut chars = text.char_indices();
    for wanted in name.chars() {
        let (_, found) = chars.next()?;
        if !found.to_lowercase().eq(wanted.to_lowercase()) {
            return None;
        }
    }
    match chars.next() {
        None => Some(text.len()),
        Some((end, next)) if !joins(next) => Some(end),
        Some(_) => None,
    }
}

fn joins(c: char) -> bool {
    c.is_alphanumeric()
}

fn unique(bots: impl Iterator<Item = BotId>) -> Vec<BotId> {
    let mut out: Vec<BotId> = Vec::new();
    for bot in bots {
        if !out.contains(&bot) {
            out.push(bot);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A text, then the names `tagged`, `addressed` and `spans` give for it, a span as its
    /// text.
    type Case = (
        &'static str,
        &'static [&'static str],
        &'static [&'static str],
        &'static [&'static str],
    );

    /// What each function finds. Names are matched against `BOTS`.
    const CASES: &[Case] = &[
        // Plain tags.
        ("@Fern", &["Fern"], &["Fern"], &["@Fern"]),
        ("hi @Fern", &["Fern"], &[], &["@Fern"]),
        ("@fern please", &["Fern"], &["Fern"], &["@fern"]),
        ("@FERN", &["Fern"], &["Fern"], &["@FERN"]),
        ("no tags here", &[], &[], &[]),
        ("@", &[], &[], &[]),
        ("@ Fern", &[], &[], &[]),
        // What may come before the @.
        ("a@Fern", &[], &[], &[]),
        ("reed@fern.example", &[], &[], &[]),
        ("1@Fern", &[], &[], &[]),
        ("@@Fern", &[], &[], &[]),
        ("(@Fern)", &["Fern"], &[], &["@Fern"]),
        ("ask:@Fern", &["Fern"], &[], &["@Fern"]),
        ("é@Fern", &[], &[], &[]),
        // What may come after the name.
        ("@Fern,", &["Fern"], &["Fern"], &["@Fern"]),
        ("@Fern's poem", &["Fern"], &["Fern"], &["@Fern"]),
        ("@Fern.", &["Fern"], &["Fern"], &["@Fern"]),
        ("@Ferns", &[], &[], &[]),
        ("@Fern2", &[], &[], &[]),
        ("@Fern_", &["Fern"], &["Fern"], &["@Fern"]),
        ("@Ferné", &[], &[], &[]),
        // The longest name wins.
        (
            "@Fern Green, look",
            &["Fern Green"],
            &["Fern Green"],
            &["@Fern Green"],
        ),
        ("@Fern Gree", &["Fern"], &["Fern"], &["@Fern"]),
        (
            "@fern green",
            &["Fern Green"],
            &["Fern Green"],
            &["@fern green"],
        ),
        // Order of first appearance, each once.
        (
            "@Wren and @Fern and @Wren",
            &["Wren", "Fern"],
            &["Wren"],
            &["@Wren", "@Fern", "@Wren"],
        ),
        // Non-ASCII names.
        ("@Zoë, read this", &["Zoë"], &["Zoë"], &["@Zoë"]),
        ("@ZOË", &["Zoë"], &["Zoë"], &["@ZOË"]),
        ("@Zoëy", &[], &[], &[]),
        ("@Ærlig svar", &["Ærlig"], &["Ærlig"], &["@Ærlig"]),
        ("@ærlig", &["Ærlig"], &["Ærlig"], &["@ærlig"]),
        ("@小明 你好", &["小明"], &["小明"], &["@小明"]),
        ("@小明你好", &[], &[], &[]),
        // Line starts, with Markdown before the tag.
        ("Done.\n@Fern please edit", &["Fern"], &["Fern"], &["@Fern"]),
        ("Done.\n  @Fern please", &["Fern"], &["Fern"], &["@Fern"]),
        ("> @Fern quoted", &["Fern"], &["Fern"], &["@Fern"]),
        ("- @Fern listed", &["Fern"], &["Fern"], &["@Fern"]),
        ("* @Fern listed", &["Fern"], &["Fern"], &["@Fern"]),
        ("**@Fern** bold", &["Fern"], &["Fern"], &["@Fern"]),
        ("_@Fern_ leaning", &["Fern"], &["Fern"], &["@Fern"]),
        ("## @Fern heading", &["Fern"], &["Fern"], &["@Fern"]),
        ("1. @Fern numbered", &["Fern"], &[], &["@Fern"]),
        ("\t@Fern tabbed", &["Fern"], &[], &["@Fern"]),
        (
            "Thanks @Fern\nand @Wren too",
            &["Fern", "Wren"],
            &[],
            &["@Fern", "@Wren"],
        ),
        (
            "@Fern @Wren both",
            &["Fern", "Wren"],
            &["Fern"],
            &["@Fern", "@Wren"],
        ),
        ("Line\r\n@Fern windows", &["Fern"], &["Fern"], &["@Fern"]),
        // Fenced code is never an address, but its tags are still tags.
        ("```\n@Fern\n```", &["Fern"], &[], &["@Fern"]),
        (
            "```rust\n@Fern\n```\n@Wren",
            &["Fern", "Wren"],
            &["Wren"],
            &["@Fern", "@Wren"],
        ),
        (
            "  ```\n@Fern\n  ```\n@Wren",
            &["Fern", "Wren"],
            &["Wren"],
            &["@Fern", "@Wren"],
        ),
        ("```\n@Fern", &["Fern"], &[], &["@Fern"]),
        // A name nobody has.
        ("@Nobody", &[], &[], &[]),
        // Two bots called Twin: the first listed wins.
        ("@twin", &["Twin"], &["Twin"], &["@twin"]),
    ];

    /// The bots the cases are matched against, in order. Two share the name Twin.
    const BOTS: &[(&str, &str)] = &[
        ("fern", "Fern"),
        ("fern-green", "Fern Green"),
        ("wren", "Wren"),
        ("zoe", "Zoë"),
        ("aerlig", "Ærlig"),
        ("xiaoming", "小明"),
        ("twin-1", "Twin"),
        ("twin-2", "twin"),
        ("blank", ""),
    ];

    fn bots() -> Vec<(BotId, String)> {
        BOTS.iter()
            .map(|(id, name)| (BotId::new(*id), (*name).to_owned()))
            .collect()
    }

    /// The name of a bot by id, as `BOTS` gives it, with Twin's first spelling.
    fn name(bot: &BotId) -> &'static str {
        BOTS.iter()
            .find(|(id, _)| *id == bot.as_str())
            .map(|(_, name)| *name)
            .unwrap()
    }

    #[test]
    fn every_case_is_found_as_written() {
        let bots = bots();
        for (text, tags, addresses, drawn) in CASES {
            let found: Vec<&str> = tagged(text, &bots).iter().map(name).collect();
            assert_eq!(&found, tags, "tagged in {text:?}");
            let found: Vec<&str> = addressed(text, &bots).iter().map(name).collect();
            assert_eq!(&found, addresses, "addressed in {text:?}");
            let found: Vec<&str> = spans(text, &bots)
                .into_iter()
                .map(|(range, _)| &text[range])
                .collect();
            assert_eq!(&found, drawn, "spans in {text:?}");
        }
    }

    #[test]
    fn the_first_of_two_bots_with_one_name_wins() {
        let bots = bots();
        assert_eq!(tagged("@Twin", &bots), [BotId::new("twin-1")]);
        let reversed: Vec<(BotId, String)> = bots.into_iter().rev().collect();
        assert_eq!(tagged("@Twin", &reversed), [BotId::new("twin-2")]);
    }

    #[test]
    fn spans_give_byte_ranges_and_bots() {
        let bots = bots();
        let text = "Hi @Zoë and @Fern Green.";
        assert_eq!(
            spans(text, &bots),
            [
                (3..8, BotId::new("zoe")),
                (13..24, BotId::new("fern-green"))
            ]
        );
    }

    #[test]
    fn nothing_is_found_with_no_bots() {
        assert!(tagged("@Fern", &[]).is_empty());
        assert!(addressed("@Fern", &[]).is_empty());
        assert!(spans("@Fern", &[]).is_empty());
    }
}
