use std::sync::Arc;

use mosspit_core::log::{LineSubscriber, WindowError, window_error};

use super::*;
use crate::logfile::{LIMIT, LogFile};

fn facts() -> StartFacts {
    let (os, os_version) = os_release("ID=debian\nVERSION_ID=13\n");
    StartFacts {
        version: Version::parse("0.1.0"),
        install: Install::Deb,
        os,
        os_version,
        desktop: Desktop::from_env(Some("GNOME")),
        display: DisplayServer::Wayland,
        webkit: Version::parse("2.48.1"),
        schema: 10,
    }
}

#[test]
fn the_details_are_the_facts_counts_switches_and_the_end_of_the_log() {
    let counts = Counts {
        hermes: 1,
        openai: 2,
        codex: 1,
        claude_code: 1,
        acp: 2,
        bots: 3,
        schedules: 4,
    };
    let switches = Switches {
        notifications: NotificationSettings {
            needs_you: true,
            finished: false,
            stuck: true,
        },
        keep_running: Some(true),
        start_at_login: Some(false),
        updates: Some((true, false)),
    };
    let tail = [
        "2026-11-29T10:00:00.000Z INFO  app started version=0.1.0".to_owned(),
        "2026-11-29T10:00:01.000Z INFO  app stopped".to_owned(),
    ];
    assert_eq!(
        details(&facts(), counts, switches, &tail),
        "Mosspit details

version: 0.1.0
install: deb
os: debian
os_version: 13
desktop: gnome
display: wayland
webkit: 2.48.1
schema: 10
backends: 1 hermes, 2 openai, 1 codex, 1 claude code, 2 agents
bots: 3
schedules: 4
notifications: waiting on you on, finished off, stuck on
keep running: on
start at login: off
updates: check on, install automatically off

Last 2 lines of the log:
```
2026-11-29T10:00:00.000Z INFO  app started version=0.1.0
2026-11-29T10:00:01.000Z INFO  app stopped
```"
    );
}

#[test]
fn switches_the_system_manages_say_so() {
    let switches = Switches {
        notifications: NotificationSettings::default(),
        keep_running: None,
        start_at_login: None,
        updates: None,
    };
    let text = details(&facts(), Counts::default(), switches, &[]);
    assert!(text.contains("keep running: managed by the system\n"));
    assert!(text.contains("start at login: managed by the system\n"));
    assert!(text.contains("updates: from the store\n"));
    assert!(text.contains("Last 0 lines of the log:\n```\n```"));
}

#[test]
fn only_the_first_twenty_window_errors_are_written() {
    let dir = tempfile::tempdir().unwrap();
    let file = Arc::new(LogFile::open(dir.path(), LIMIT).unwrap());
    let writer = file.clone();
    let subscriber = LineSubscriber::new(move |line: &str| writer.write_line(line));
    let errors = WindowErrors::default();
    mosspit_core::log::ask_every_subscriber();
    tracing::subscriber::with_default(subscriber, || {
        for n in 0..25 {
            if errors.admit() {
                window_error(&WindowError::new(&format!("error {n}"), "", 1, 1));
            }
        }
    });
    let text = std::fs::read_to_string(dir.path().join("mosspit.log")).unwrap();
    assert_eq!(text.lines().count(), WINDOW_ERRORS as usize);
    assert!(text.contains("text=\"error 19\""));
    assert!(!text.contains("text=\"error 20\""));
}

#[test]
fn a_long_window_error_is_cut() {
    let dir = tempfile::tempdir().unwrap();
    let file = Arc::new(LogFile::open(dir.path(), LIMIT).unwrap());
    let writer = file.clone();
    let subscriber = LineSubscriber::new(move |line: &str| writer.write_line(line));
    mosspit_core::log::ask_every_subscriber();
    tracing::subscriber::with_default(subscriber, || {
        window_error(&WindowError::new(&"error ".repeat(200), "", 1, 1));
    });
    let text = std::fs::read_to_string(dir.path().join("mosspit.log")).unwrap();
    let message = text
        .split("text=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    assert_eq!(message.chars().count(), 300);
}
