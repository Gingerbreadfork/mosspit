use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::engine::{EngineConfig, Sink};
use crate::keys::MemoryKeys;
use crate::store::Store;
use crate::view::ViewUpdate;

fn bot() -> BotId {
    BotId::new("bot-1")
}

fn asked(summary: &str) -> Moment {
    Moment::RequestOpened {
        bot: bot(),
        name: "Fern".into(),
        request: RequestId::new("req-1"),
        summary: summary.into(),
        command: None,
        schedule: None,
    }
}

fn ended(reason: EndReason, reply: &str) -> Moment {
    Moment::TurnEnded {
        bot: bot(),
        name: "Fern".into(),
        reason,
        reply: reply.into(),
        schedule: None,
    }
}

fn stuck(message: &str) -> Moment {
    Moment::Stuck {
        bot: bot(),
        name: "Fern".into(),
        message: message.into(),
        schedule: None,
    }
}

const ALL_ON: NotificationSettings = NotificationSettings {
    needs_you: true,
    finished: true,
    stuck: true,
};

fn shown(moment: &Moment) -> Notice {
    notice(moment, ALL_ON, false).expect("a notice")
}

#[test]
fn an_approval_shows_its_command_on_a_second_line() {
    let with_command = |summary: &str, command: &str| Moment::RequestOpened {
        bot: bot(),
        name: "Fern".into(),
        request: RequestId::new("req-1"),
        summary: summary.into(),
        command: Some(command.into()),
        schedule: None,
    };
    assert_eq!(
        shown(&with_command(
            "wants to run a command Hermes flagged: delete in root path.",
            "rm -rf  /srv/build\n",
        ))
        .body,
        "Wants to run a command Hermes flagged: delete in root path.\nrm -rf /srv/build"
    );
    // A blank command adds no line.
    assert_eq!(
        shown(&with_command("wants to run a command.", "  ")).body,
        "Wants to run a command."
    );
    // Both parts are cut so the body keeps its length.
    let long = shown(&with_command(&"reason ".repeat(40), &"word ".repeat(60))).body;
    let (summary, command) = long.split_once('\n').unwrap();
    assert!(summary.ends_with('…') && command.ends_with('…'));
    assert!(summary.chars().count() <= 90);
    assert!(long.chars().count() <= BODY_LENGTH);
}

#[test]
fn an_approval_s_hidden_characters_are_written_out_in_the_notification() {
    let moment = Moment::RequestOpened {
        bot: bot(),
        name: "Fern".into(),
        request: RequestId::new("req-1"),
        summary: "wants to run\u{200B} a command.".into(),
        command: Some("echo ok #\u{202E}fr- mr\u{00A0}~".into()),
        schedule: None,
    };
    assert_eq!(
        shown(&moment).body,
        "Wants to run<U+200B> a command.\necho ok #<U+202E>fr- mr<U+00A0>~"
    );
}

#[test]
fn a_request_says_the_bot_is_waiting_and_what_it_asks() {
    let approval = shown(&asked(
        "wants to run a command Hermes flagged: rm -rf build",
    ));
    assert_eq!(
        approval,
        Notice {
            bot: bot(),
            kind: NoticeKind::NeedsYou,
            title: "Fern is waiting on you".into(),
            body: "Wants to run a command Hermes flagged: rm -rf build".into(),
        }
    );
    assert_eq!(
        shown(&asked("asks: Which colour?")).body,
        "Asks: Which colour?"
    );
    assert_eq!(shown(&asked("  écrit\n vite ")).body, "Écrit vite");
    assert_eq!(
        shown(&asked("")).body,
        "It needs an approval or an answer before it can go on."
    );
}

#[test]
fn a_finished_turn_shows_the_start_of_the_reply() {
    let notice = shown(&ended(
        EndReason::Completed,
        "## Done\n\nThe **tests** pass.",
    ));
    assert_eq!(notice.kind, NoticeKind::Finished);
    assert_eq!(notice.title, "Fern finished");
    assert_eq!(notice.body, "Done The tests pass.");
}

#[test]
fn a_turn_cut_off_at_the_token_limit_still_counts_as_finished() {
    let notice = shown(&ended(EndReason::Truncated, "Half of it"));
    assert_eq!(notice.kind, NoticeKind::Finished);
    assert_eq!(notice.body, "Half of it");
}

#[test]
fn a_finished_turn_with_no_text_says_the_reply_is_ready() {
    assert_eq!(
        shown(&ended(EndReason::Completed, "  \n")).body,
        "Its reply is ready."
    );
}

#[test]
fn a_stuck_bot_shows_the_error_the_app_shows() {
    let notice = shown(&stuck(
        "The backend is limiting requests.\nTry again in a moment.",
    ));
    assert_eq!(notice.kind, NoticeKind::Stuck);
    assert_eq!(notice.title, "Fern is stuck");
    assert_eq!(
        notice.body,
        "The backend is limiting requests. Try again in a moment."
    );
}

#[test]
fn nothing_is_shown_while_the_window_has_focus() {
    for moment in [
        asked("asks: Which colour?"),
        ended(EndReason::Completed, "Done."),
        stuck("The run failed."),
    ] {
        assert_eq!(notice(&moment, ALL_ON, true), None);
    }
}

#[test]
fn nothing_is_shown_for_a_stopped_turn() {
    assert_eq!(
        notice(&ended(EndReason::Stopped, "Part"), ALL_ON, false),
        None
    );
}

#[test]
fn moments_that_only_close_notifications_show_nothing() {
    for moment in [
        Moment::TurnStarted { bot: bot() },
        Moment::RequestClosed {
            bot: bot(),
            request: RequestId::new("req-1"),
        },
        Moment::BotDeleted { bot: bot() },
    ] {
        assert_eq!(notice(&moment, ALL_ON, false), None);
    }
}

#[test]
fn each_kind_has_its_own_switch() {
    let cases = [
        (asked("asks: Which colour?"), NoticeKind::NeedsYou),
        (ended(EndReason::Completed, "Done."), NoticeKind::Finished),
        (stuck("The run failed."), NoticeKind::Stuck),
    ];
    for (moment, kind) in &cases {
        let only_this = NotificationSettings {
            needs_you: *kind == NoticeKind::NeedsYou,
            finished: *kind == NoticeKind::Finished,
            stuck: *kind == NoticeKind::Stuck,
        };
        for (other, other_kind) in &cases {
            let shown = notice(other, only_this, false).map(|notice| notice.kind);
            assert_eq!(shown, (other_kind == kind).then_some(*kind));
        }
        let all_but_this = NotificationSettings {
            needs_you: !only_this.needs_you,
            finished: !only_this.finished,
            stuck: !only_this.stuck,
        };
        assert_eq!(notice(moment, all_but_this, false), None);
    }
}

#[test]
fn each_kind_carries_its_own_face() {
    assert_eq!(NoticeKind::NeedsYou.mood(), "needs");
    assert_eq!(NoticeKind::Finished.mood(), "happy");
    assert_eq!(NoticeKind::Stuck.mood(), "error");
}

// Text shaping

#[test]
fn markdown_marks_are_dropped() {
    let cases = [
        ("# Title", "Title"),
        ("### Smaller title ###", "Smaller title ###"),
        ("#hashtag stays", "#hashtag stays"),
        (
            "Some *emphasis*, **bold**, _this_ and __that__.",
            "Some emphasis, bold, this and that.",
        ),
        ("~~struck~~ but ~5 minutes", "struck but ~5 minutes"),
        ("Run `cargo test` now", "Run cargo test now"),
        ("- one\n- two\n* three\n+ four", "one two three four"),
        ("1. first\n2) second", "first second"),
        ("- [ ] todo\n- [x] done", "todo done"),
        ("> quoted\n>> twice", "quoted twice"),
        (
            "See [the docs](https://example.com/a_b) here",
            "See the docs here",
        ),
        ("See [the *docs*][ref] here", "See the docs here"),
        ("![a chart](chart.png)", "a chart"),
        (
            "Mail <me@example.com> or <https://example.com>",
            "Mail me@example.com or https://example.com",
        ),
        ("Keep snake_case and 2 * 3", "Keep snake_case and 2 * 3"),
        ("An escaped \\*star\\*", "An escaped *star*"),
        ("Above\n\n---\n\nBelow", "Above Below"),
        ("| a | b |\n|---|:-:|\n| 1 | 2 |", "a b 1 2"),
        ("[not a link] and [x]", "[not a link] and [x]"),
        ("Wow![x] stays", "Wow![x] stays"),
    ];
    for (markdown, plain) in cases {
        assert_eq!(plain_text(markdown), plain, "for {markdown:?}");
    }
}

#[test]
fn whitespace_collapses_to_single_spaces() {
    assert_eq!(
        plain_text("  One\tline\n\n\ntwo   lines \r\n"),
        "One line two lines"
    );
}

#[test]
fn code_blocks_are_skipped_unless_nothing_else_is_there() {
    let mixed = "Here is the fix:\n\n```rust\nfn main() {}\n```\n\nIt builds.";
    assert_eq!(plain_text(mixed), "Here is the fix: It builds.");
    let tilde = "Before\n~~~~\nhidden\n~~~\nstill hidden\n~~~~\nAfter";
    assert_eq!(plain_text(tilde), "Before After");
    assert_eq!(plain_text("```sh\nls  -la\n```"), "ls -la");
    assert_eq!(plain_text("```\nunclosed\ncode"), "unclosed code");
}

#[test]
fn long_text_is_cut_at_a_word() {
    let words = "word ".repeat(60);
    let cut = clip(&words, BODY_LENGTH);
    assert!(
        cut.chars().count() <= BODY_LENGTH,
        "{} chars",
        cut.chars().count()
    );
    assert!(cut.ends_with("word…"), "{cut:?}");

    assert_eq!(clip("one two three", 9), "one two…");
    assert_eq!(clip("one two, three", 10), "one two…");
    assert_eq!(clip("one two three", 13), "one two three");
    // A cut that falls just before a space keeps the whole word.
    assert_eq!(clip("abcd efgh", 5), "abcd…");
}

#[test]
fn a_single_long_word_is_cut_where_it_must_be() {
    let cut = clip(&"x".repeat(200), BODY_LENGTH);
    assert_eq!(cut.chars().count(), BODY_LENGTH);
    assert!(cut.ends_with("x…"));
}

#[test]
fn clipping_counts_characters_not_bytes() {
    let text = "é".repeat(170);
    assert_eq!(clip(&text, BODY_LENGTH).chars().count(), BODY_LENGTH);
}

#[test]
fn every_body_fits_the_limit() {
    let long = "A sentence that goes on. ".repeat(20);
    for moment in [
        asked(&long),
        ended(EndReason::Completed, &long),
        stuck(&long),
    ] {
        let body = shown(&moment).body;
        assert!(body.chars().count() <= BODY_LENGTH);
        assert!(body.ends_with('…'));
    }
}

#[test]
fn markup_characters_are_escaped() {
    assert_eq!(
        escape_markup("a < b && c > d <b>"),
        "a &lt; b &amp;&amp; c &gt; d &lt;b&gt;"
    );
    assert_eq!(escape_markup("plain"), "plain");
}

// Settings

struct Nowhere;

impl Sink for Nowhere {
    fn send(&self, _update: ViewUpdate) {}
}

fn engine() -> Engine {
    Engine::new(EngineConfig {
        store: Store::open_in_memory().unwrap(),
        keys: Arc::new(MemoryKeys::new()),
        sink: Arc::new(Nowhere),
        clock: Arc::new(|| 0),
        zone: Arc::new(|| jiff::tz::TimeZone::get("Australia/Melbourne").unwrap()),
        start_gap: Duration::from_millis(1),
        connect_timeout: Duration::from_secs(1),
        call_timeout: Duration::from_secs(5),
        stop_timeout: Duration::from_secs(1),
        resume_delay: Duration::from_millis(10),
        idle_timeout: Duration::from_secs(1),
        keepalive_timeout: Duration::from_secs(1),
        interview_timeout: Duration::from_secs(1),
        codex: crate::engine::CodexSetup::off(),
        acp: crate::engine::AcpSetup::off(),
        claude: crate::engine::ClaudeSetup::off(),
    })
    .unwrap()
}

#[test]
fn every_kind_is_on_until_turned_off() {
    assert_eq!(NotificationSettings::load(&engine()).unwrap(), ALL_ON);
    assert_eq!(NotificationSettings::default(), ALL_ON);
}

#[test]
fn settings_are_saved_and_read_back() {
    let engine = engine();
    for (needs_you, finished, stuck) in [
        (false, true, true),
        (true, false, true),
        (true, true, false),
        (false, false, false),
        (true, true, true),
    ] {
        let settings = NotificationSettings {
            needs_you,
            finished,
            stuck,
        };
        settings.save(&engine).unwrap();
        assert_eq!(NotificationSettings::load(&engine).unwrap(), settings);
    }
}

#[test]
fn an_unreadable_setting_counts_as_on() {
    let engine = engine();
    engine.set_setting(NEEDS_YOU, "maybe").unwrap();
    engine.set_setting(FINISHED, "").unwrap();
    engine.set_setting(STUCK, "false").unwrap();
    let settings = NotificationSettings::load(&engine).unwrap();
    assert!(settings.needs_you);
    assert!(settings.finished);
    assert!(!settings.stuck);
}

#[test]
fn settings_use_the_field_names_the_ui_sends() {
    let settings: NotificationSettings = serde_json::from_value(serde_json::json!({
        "needs_you": false, "finished": true, "stuck": false
    }))
    .unwrap();
    assert_eq!(
        settings,
        NotificationSettings {
            needs_you: false,
            finished: true,
            stuck: false,
        }
    );
}

#[test]
fn a_schedule_s_run_is_named_in_its_notifications() {
    let schedule = Some("Morning build check".to_owned());
    let finished = Moment::TurnEnded {
        bot: bot(),
        name: "Reed".into(),
        reason: EndReason::Completed,
        reply: "The build is green.".into(),
        schedule: schedule.clone(),
    };
    let notice = shown(&finished);
    assert_eq!(notice.title, "Reed finished Morning build check");
    assert_eq!(notice.body, "The build is green.");
    assert_eq!(notice.kind, NoticeKind::Finished);

    let stuck = Moment::Stuck {
        bot: bot(),
        name: "Reed".into(),
        message: "The backend is limiting requests.".into(),
        schedule: schedule.clone(),
    };
    assert_eq!(shown(&stuck).title, "Reed is stuck on Morning build check");

    let waiting = Moment::RequestOpened {
        bot: bot(),
        name: "Reed".into(),
        request: RequestId::new("req-1"),
        summary: "wants to run a command.".into(),
        command: Some("make deploy".into()),
        schedule,
    };
    let notice = shown(&waiting);
    assert_eq!(notice.title, "Reed is waiting on you");
    assert_eq!(
        notice.body,
        "Morning build check\nWants to run a command.\nmake deploy"
    );
    // A long name and summary still leave the body in length.
    let long = Moment::RequestOpened {
        bot: bot(),
        name: "Reed".into(),
        request: RequestId::new("req-1"),
        summary: "word ".repeat(60),
        command: Some("cmd ".repeat(60)),
        schedule: Some("name ".repeat(30)),
    };
    let body = shown(&long).body;
    assert!(body.chars().count() <= BODY_LENGTH);
    assert!(body.starts_with("name name"));
}

#[test]
fn a_schedule_that_pauses_itself_says_so_under_the_stuck_switch() {
    let paused = Moment::SchedulePaused {
        bot: bot(),
        schedule: "Morning build check".into(),
        failures: 3,
    };
    let shown = shown(&paused);
    assert_eq!(shown.title, "Morning build check is paused");
    assert_eq!(
        shown.body,
        "It failed 3 times in a row. Open Mosspit to resume it."
    );
    assert_eq!(shown.kind, NoticeKind::Stuck);
    let stuck_off = NotificationSettings {
        stuck: false,
        ..ALL_ON
    };
    assert_eq!(notice(&paused, stuck_off, false), None);
    assert_eq!(notice(&paused, ALL_ON, true), None);
}
