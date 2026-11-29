use super::*;

const WHERE: &str = "You are running in Mosspit, a desktop app where one person keeps several AI bots and talks to each in its own conversation.";

const CHAT_SENT: &str = "You are running in Mosspit, a desktop app where one person keeps several AI bots and talks to each in its own conversation.

What that means for this conversation:
- Your replies are shown as Markdown. Headings, lists, tables, task lists, links and fenced code with syntax highlighting all render. An image in a reply appears as a link, and HTML and maths notation appear as plain text.
- The person can attach images and text files. A text file arrives inside their message as \"Attached file: \" and its name, then its contents in a code fence.
- Mosspit gives you no tools on this connection. Nothing here lets you run commands, open files or browse the web for the person, so say so when a task needs that.
- The person may send more messages while you are replying. They arrive together as your next message.
- Mosspit can notify the person on their desktop when you finish, so they may be away while you write.
- The person can have Mosspit send you a message on a schedule, in its Schedules section, where each run is its own conversation. They can also start a new conversation with you or ask you to try a reply again. Those are done in Mosspit, not by you.
- Today is Sunday 29 November 2026 where the person is.";

const HERMES_SENT: &str = "You are running in Mosspit, a desktop app where one person keeps several AI bots and talks to each in its own conversation.

What that means for this conversation, which replaces any assumption that the display is plain text:
- Your replies are rendered as Markdown, so use it where it helps. Headings, lists, tables, task lists, links and fenced code with syntax highlighting all render. An image in a reply appears as a link, and HTML and maths notation appear as plain text.
- Mosspit cannot fetch files from the machine you run on. To hand one over, give its path or put its contents in your reply. A MEDIA: tag would show as plain text.
- The person sees your tool calls and their results as they happen. A command that needs approval is shown to them to allow or deny, and you are told their answer.
- The person can attach images and text files. A text file arrives inside their message as \"Attached file: \" and its name, then its contents in a code fence.
- Mosspit can notify the person on their desktop when you finish or need an answer, so they may be away while you work.
- Mosspit can send a bot a message on a schedule, in its Schedules section, where each run is its own conversation. That is separate from your own cron jobs, whose results Mosspit does not show.
- Today is Sunday 29 November 2026 where the person is.";

const LABEL: &str =
    "Instructions from the person. They come first where they differ from anything above:";

fn sunday() -> Date {
    jiff::civil::date(2026, 11, 29)
}

fn fern<'a>(role: &'a str, instructions: &'a str) -> Option<Persona<'a>> {
    Some(Persona {
        name: "Fern",
        role,
        instructions,
    })
}

fn situation<'a>(
    persona: Option<Persona<'a>>,
    note: Option<&'a str>,
    run: Option<Run<'a>>,
) -> Situation<'a> {
    Situation {
        persona,
        note,
        today: sunday(),
        run,
    }
}

fn chat() -> Option<&'static str> {
    Some(default_note(BackendKind::OpenAi))
}

fn hermes() -> Option<&'static str> {
    Some(default_note(BackendKind::Hermes))
}

fn codex() -> Option<&'static str> {
    Some(default_note(BackendKind::Codex))
}

fn claude_code() -> Option<&'static str> {
    Some(default_note(BackendKind::ClaudeCode))
}

fn at(hour: u8, minute: u8) -> TimeOfDay {
    TimeOfDay { hour, minute }
}

fn opening(due: Option<TimeOfDay>, now: TimeOfDay) -> Run<'static> {
    Run::Opening {
        schedule: "Morning build check",
        rule: "Weekdays at 9:00 AM",
        now,
        due,
        hour12: true,
    }
}

#[test]
fn a_chat_bot_gets_its_name_the_note_then_its_instructions() {
    let text = compose(&situation(
        fern("Writes release notes", "Be brief. No emoji."),
        chat(),
        None,
    ));
    assert_eq!(
        text.unwrap(),
        format!(
            "Your name is Fern. Your role: Writes release notes.\n\n{CHAT_SENT}\n\n\
             {LABEL}\nBe brief. No emoji."
        )
    );
}

#[test]
fn a_chat_bot_with_neither_role_nor_instructions_is_still_told_where_it_is() {
    let text = compose(&situation(fern("", ""), chat(), None));
    assert_eq!(text.unwrap(), format!("Your name is Fern.\n\n{CHAT_SENT}"));
}

#[test]
fn a_role_that_ends_a_sentence_keeps_its_ending() {
    let text = compose(&situation(fern("Asks why?", ""), chat(), None)).unwrap();
    assert!(text.starts_with("Your name is Fern. Your role: Asks why?\n\nYou are running"));
}

#[test]
fn a_hermes_bot() {
    let text = compose(&situation(
        fern("Reads papers", "Cite pages."),
        hermes(),
        None,
    ));
    assert_eq!(
        text.unwrap(),
        format!(
            "Your name is Fern. Your role: Reads papers.\n\n{HERMES_SENT}\n\n{LABEL}\nCite pages."
        )
    );
}

#[test]
fn a_codex_bot_gets_its_name_the_codex_note_then_its_instructions() {
    let text = compose(&situation(fern("Tidies notes", "Be brief."), codex(), None)).unwrap();
    let note = CODEX_NOTE.replace(DATE, "Sunday 29 November 2026");
    assert_eq!(
        text,
        format!("Your name is Fern. Your role: Tidies notes.\n\n{note}\n\n{LABEL}\nBe brief.")
    );
    assert!(text.contains("on the person's own computer, in your working folder"));
    assert!(text.contains("Mosspit shows the request to the person"));
}

#[test]
fn a_claude_code_bot_is_told_what_mosspit_shows_and_that_its_own_settings_apply() {
    let text = compose(&situation(
        fern("Tidies notes", "Be brief."),
        claude_code(),
        None,
    ))
    .unwrap();
    let note = CLAUDE_NOTE.replace(DATE, "Sunday 29 November 2026");
    assert_eq!(
        text,
        format!("Your name is Fern. Your role: Tidies notes.\n\n{note}\n\n{LABEL}\nBe brief.")
    );
    assert!(text.contains("allows it once, allows it for this session or denies it"));
    assert!(text.contains("Their own Claude Code settings decide what runs without asking"));
    assert!(!text.contains("sandbox"));
}

#[test]
fn a_plain_hermes_conversation_gets_the_note_alone() {
    let text = compose(&situation(None, hermes(), None));
    assert_eq!(text.unwrap(), HERMES_SENT);
}

#[test]
fn a_runs_first_turn_names_the_schedule_and_the_time() {
    let text = compose(&situation(
        fern("", "Be brief."),
        chat(),
        Some(opening(None, at(9, 0))),
    ));
    assert_eq!(
        text.unwrap(),
        format!(
            "Your name is Fern.\n\n{CHAT_SENT}\n\n\
             This message was sent by a schedule the person set up in Mosspit, called \"Morning build check\". \
             Its rule: Weekdays at 9:00 AM. It is now 9:00 AM. The person did not type it just now and may not \
             be at the screen, so make your reply complete on its own, and ask a question only if you cannot go \
             on without the answer. Each run of a schedule starts a new conversation.\n\n\
             {LABEL}\nBe brief."
        )
    );
}

#[test]
fn a_late_run_says_when_it_was_due() {
    let text = compose(&situation(
        fern("", ""),
        hermes(),
        Some(opening(Some(at(9, 0)), at(11, 42))),
    ))
    .unwrap();
    assert!(text.ends_with(
        "Its rule: Weekdays at 9:00 AM. It is now 11:42 AM. It was due at 9:00 AM. The person did not type \
         it just now and may not be at the screen, so make your reply complete on its own, and ask a question \
         only if you cannot go on without the answer. Each run of a schedule starts a new conversation."
    ));
}

#[test]
fn a_run_follows_the_24_hour_clock() {
    let run = Run::Opening {
        schedule: "Night",
        rule: "Every day at 21:05",
        now: at(23, 7),
        due: Some(at(21, 5)),
        hour12: false,
    };
    let text = compose(&situation(fern("", ""), chat(), Some(run))).unwrap();
    assert!(text.contains("Its rule: Every day at 21:05. It is now 23:07. It was due at 21:05."));
}

#[test]
fn a_later_turn_in_a_run_says_the_person_is_replying() {
    let run = Run::Reply {
        schedule: "Morning build check",
    };
    let text = compose(&situation(fern("", ""), chat(), Some(run)));
    assert_eq!(
        text.unwrap(),
        format!(
            "Your name is Fern.\n\n{CHAT_SENT}\n\n\
             This conversation was started by a schedule the person set up in Mosspit, called \
             \"Morning build check\". The person is now replying to it."
        )
    );
}

#[test]
fn a_note_of_the_persons_own_is_sent_in_its_place() {
    let text = compose(&situation(
        fern("Reviews code", "Be brief."),
        Some("  You are in Mosspit. It is {date}.\n"),
        None,
    ));
    assert_eq!(
        text.unwrap(),
        format!(
            "Your name is Fern. Your role: Reviews code.\n\n\
             You are in Mosspit. It is Sunday 29 November 2026.\n\n{LABEL}\nBe brief."
        )
    );
}

#[test]
fn a_note_without_the_date_has_no_date() {
    let text = compose(&situation(None, Some("You are in Mosspit."), None));
    assert_eq!(text.unwrap(), "You are in Mosspit.");
}

#[test]
fn every_date_in_a_note_is_filled_in() {
    let text = compose(&situation(None, Some("{date} and {date}"), None));
    assert_eq!(
        text.unwrap(),
        "Sunday 29 November 2026 and Sunday 29 November 2026"
    );
}

#[test]
fn a_note_that_is_off_or_empty_sends_only_the_identity() {
    for note in [None, Some(""), Some("  \n ")] {
        let run = Some(Run::Reply { schedule: "Check" });
        assert_eq!(
            compose(&situation(fern("Reviews code", "Be brief."), note, run)),
            identity::compose("Fern", "Reviews code", "Be brief.")
        );
        assert_eq!(compose(&situation(fern("", ""), note, None)), None);
        assert_eq!(compose(&situation(None, note, None)), None);
    }
}

#[test]
fn a_note_is_kept_trimmed_and_the_default_as_none() {
    for kind in [BackendKind::OpenAi, BackendKind::Hermes, BackendKind::Codex] {
        let default = default_note(kind);
        assert_eq!(checked_note(kind, default), Ok(None));
        assert_eq!(checked_note(kind, &format!("\n{default}  ")), Ok(None));
        assert_eq!(checked_note(kind, " Mine. "), Ok(Some("Mine.".to_owned())));
        assert_eq!(checked_note(kind, "  "), Ok(Some(String::new())));
    }
    // Each kind's default is the other kind's custom text.
    assert_eq!(
        checked_note(BackendKind::Hermes, CHAT_NOTE),
        Ok(Some(CHAT_NOTE.to_owned()))
    );
}

#[test]
fn a_note_over_the_limit_is_refused() {
    let at_limit = "é".repeat(NOTE_LENGTH);
    assert_eq!(
        checked_note(BackendKind::OpenAi, &at_limit),
        Ok(Some(at_limit.clone()))
    );
    assert_eq!(
        checked_note(BackendKind::OpenAi, &format!("{at_limit}x")),
        Err("Keep the note to 4,000 characters or fewer.".to_owned())
    );
}

#[test]
fn the_defaults_fit_the_limit_and_name_the_date() {
    for kind in [BackendKind::OpenAi, BackendKind::Hermes, BackendKind::Codex] {
        let note = default_note(kind);
        assert!(note.chars().count() <= NOTE_LENGTH);
        assert!(note.starts_with(WHERE));
        assert_eq!(note.matches(DATE).count(), 1);
        assert_eq!(note, note.trim());
    }
}

#[test]
fn the_date_is_the_one_in_the_persons_zone() {
    // 23:30 on a Sunday in UTC is already Monday afternoon in Auckland.
    let ms = "2026-11-29T23:30:00Z"
        .parse::<Timestamp>()
        .unwrap()
        .as_millisecond();
    let auckland = TimeZone::get("Pacific/Auckland").unwrap();
    assert_eq!(
        day_in_words(date_at(ms, &TimeZone::UTC)),
        "Sunday 29 November 2026"
    );
    assert_eq!(
        day_in_words(date_at(ms, &auckland)),
        "Monday 30 November 2026"
    );
    assert_eq!(time_at(ms, &auckland), at(12, 30));
    let text = compose(&Situation {
        persona: fern("", ""),
        note: chat(),
        today: date_at(ms, &auckland),
        run: None,
    })
    .unwrap();
    assert!(text.contains("- Today is Monday 30 November 2026 where the person is."));
}

#[test]
fn every_month_and_weekday_has_its_name() {
    assert_eq!(
        day_in_words(jiff::civil::date(2027, 1, 1)),
        "Friday 1 January 2027"
    );
    assert_eq!(
        day_in_words(jiff::civil::date(2026, 12, 31)),
        "Thursday 31 December 2026"
    );
}

#[test]
fn nothing_private_or_out_of_place_is_ever_in_the_text() {
    let personas = [None, fern("", ""), fern("Reviews code", "Be brief.")];
    let runs = [
        None,
        Some(opening(None, at(9, 0))),
        Some(opening(Some(at(9, 0)), at(11, 42))),
        Some(Run::Reply { schedule: "Check" }),
    ];
    for note in [chat(), hermes(), codex(), claude_code(), None, Some("")] {
        for persona in personas {
            for run in &runs {
                let Some(text) = compose(&situation(persona, note, run.clone())) else {
                    continue;
                };
                for zone in ["Australia", "Melbourne", "Pacific", "Auckland", "UTC", DATE] {
                    assert!(!text.contains(zone), "{text}");
                }
                if persona.is_none() {
                    assert!(!text.contains("Your name is"), "{text}");
                    assert!(!text.contains("Your role"), "{text}");
                    // Only Hermes has conversations with no persona.
                    if note == hermes() {
                        assert!(!text.contains("send you a message"), "{text}");
                    }
                    assert!(!text.contains(LABEL), "{text}");
                }
                assert!(!text.contains('\u{2014}'), "{text}");
            }
        }
    }
}

/// Writes the default notes beside the generated types, so the browser demo sends the same text.
#[test]
fn export_bindings_default_notes() {
    let Some(dir) = std::env::var_os("TS_RS_EXPORT_DIR") else {
        return;
    };
    let text = |kind| serde_json::to_string(default_note(kind)).unwrap();
    let file = format!(
        "// Written by `pnpm types` from the core's default notes. Do not edit this file.\n\n\
         export const DEFAULT_NOTES = {{\n\thermes: {},\n\topen_ai: {},\n\tcodex: {},\n\tclaude_code: {},\n\tacp: {}\n}} as const;\n",
        text(BackendKind::Hermes),
        text(BackendKind::OpenAi),
        text(BackendKind::Codex),
        text(BackendKind::ClaudeCode),
        text(BackendKind::Acp)
    );
    let dir = std::path::Path::new(&dir);
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("DefaultNotes.ts"), file).unwrap();
}
