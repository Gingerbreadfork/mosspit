use std::sync::Arc;
use std::time::Duration;

use mosspit_core::backend::{BackendError, BackendKind};
use mosspit_core::engine::EngineError;
use mosspit_core::ids::{BackendId, ScheduleId, SessionId};
use mosspit_core::log::{
    self, Desktop, DisplayServer, Endpoint, ErrorKind, Failure, Install, NotificationKind,
    RunStart, StartFacts, UpdateNote, Version, WindowError,
};
use mosspit_core::notify::NoticeKind;

use super::*;

/// The panic hook is shared by the whole process, so tests that swap it take turns.
static HOOK: Mutex<()> = Mutex::new(());

/// Runs `body` with this thread's events going to a log in `dir`, and returns the log's text.
fn logged_in(dir: &Path, body: impl FnOnce()) -> String {
    let file = Arc::new(LogFile::open(dir, LIMIT).unwrap());
    let writer = file.clone();
    let subscriber = LineSubscriber::new(move |line: &str| writer.write_line(line));
    mosspit_core::log::ask_every_subscriber();
    tracing::subscriber::with_default(subscriber, body);
    std::fs::read_to_string(dir.join(FILE)).unwrap()
}

#[test]
fn the_log_is_set_aside_at_its_limit_and_only_two_old_files_are_kept() {
    let dir = tempfile::tempdir().unwrap();
    let log = LogFile::open(dir.path(), 100).unwrap();
    for n in 0..20 {
        log.write_line(&format!("line {n:02} of the log, padded out"));
    }
    let read = |name: &str| std::fs::read_to_string(dir.path().join(name)).unwrap();
    let current = read("mosspit.log");
    let first = read("mosspit.log.1");
    let second = read("mosspit.log.2");
    assert!(!dir.path().join("mosspit.log.3").exists());
    for text in [&current, &first, &second] {
        assert!(text.len() <= 100, "{text}");
    }
    assert!(current.ends_with("line 19 of the log, padded out\n"));
    let last_of = |text: &str| text.lines().last().unwrap()[5..7].parse::<u32>().unwrap();
    let first_of = |text: &str| text.lines().next().unwrap()[5..7].parse::<u32>().unwrap();
    assert_eq!(last_of(&second) + 1, first_of(&first));
    assert_eq!(last_of(&first) + 1, first_of(&current));
}

#[test]
fn a_reopened_log_carries_on_from_its_size() {
    let dir = tempfile::tempdir().unwrap();
    LogFile::open(dir.path(), 60)
        .unwrap()
        .write_line(&"a".repeat(40));
    let log = LogFile::open(dir.path(), 60).unwrap();
    log.write_line(&"b".repeat(40));
    let current = std::fs::read_to_string(dir.path().join(FILE)).unwrap();
    assert_eq!(current, format!("{}\n", "b".repeat(40)));
    assert!(dir.path().join("mosspit.log.1").exists());
}

#[test]
fn the_tail_reaches_into_the_previous_file() {
    let dir = tempfile::tempdir().unwrap();
    let log = LogFile::open(dir.path(), 2_000).unwrap();
    for n in 0..250 {
        log.write_line(&format!("event {n:03}"));
    }
    assert!(dir.path().join("mosspit.log.1").exists());
    let lines = tail(dir.path(), 200);
    assert_eq!(lines.len(), 200);
    assert_eq!(lines[0], "event 050");
    assert_eq!(lines[199], "event 249");
    assert!(tail(&dir.path().join("missing"), 200).is_empty());
}

const KEY: &str = "sk-live-4f9a8b7c6d5e4f3a2b1c";
const HOST: &str = "hermes-box.example.com";
const ADDRESS: &str = "http://hermes-box.example.com:8642/v1";
const MESSAGE: &str = "please summarise my divorce papers";
const BOT: &str = "Fern the Gardener";
const FILE_NAME: &str = "tax-return-2026.pdf";
const SERVER_SAID: &str = "upstream provider exploded";

/// A value that carries every kind of private thing at once.
fn hostile() -> String {
    format!("{MESSAGE} {BOT} {FILE_NAME} {KEY} {ADDRESS} {SERVER_SAID} 'quoted {BOT}'")
}

#[test]
fn nothing_private_reaches_the_file_whatever_the_logging_functions_are_given() {
    let dir = tempfile::tempdir().unwrap();
    let hostile = hostile();
    let address = format!("http://admin:{KEY}@{HOST}:8642/v1/{FILE_NAME}?key={KEY}#{BOT}");
    let text = logged_in(dir.path(), || {
        let (os, os_version) = log::os_release(&format!("ID={hostile}\nVERSION_ID={KEY}"));
        let facts = StartFacts {
            version: Version::parse(&hostile),
            install: Install::Development,
            os,
            os_version,
            desktop: Desktop::from_env(Some(&hostile)),
            display: DisplayServer::from_env(Some(&hostile), false, false),
            webkit: Version::parse(ADDRESS),
            schema: 10,
        };
        log::started(&facts);
        log::stopped();
        log::database_migrated(9, 10);
        log::database_backed_up(9);
        log::database_backup_failed(9);
        log::database_too_new(11, 10);

        let backend = BackendId::new(hostile.clone());
        let at = Endpoint::of(&address);
        log::backend_added(&backend, BackendKind::Hermes, at);
        log::backend_added(
            &BackendId::new(BOT),
            BackendKind::OpenAi,
            Endpoint::of(&hostile),
        );
        log::backend_removed(&backend, BackendKind::Hermes);
        let reported = Version::parse(&hostile);
        log::backend_tested(BackendKind::Hermes, at, Ok(reported.as_ref()));
        let status = BackendError::Status {
            code: 502,
            message: hostile.clone(),
            retry_after: Some(Duration::from_secs(5)),
        };
        let errors = [
            EngineError::Backend(status.clone()),
            EngineError::Backend(BackendError::Unreachable(address.clone())),
            EngineError::Backend(BackendError::Protocol(hostile.clone())),
            EngineError::Backend(BackendError::InvalidRequest(hostile.clone())),
            EngineError::Failed(hostile.clone()),
            EngineError::Invalid(hostile.clone()),
            EngineError::NotFound(hostile.clone()),
            EngineError::Rejected(hostile.clone()),
        ];
        for error in &errors {
            log::backend_tested(BackendKind::OpenAi, at, Err(Failure::of_engine(error)));
        }

        let session = SessionId::new(hostile.clone());
        log::turn_stuck(&session, BackendKind::OpenAi, Failure::of(&status));
        log::turn_stuck(
            &session,
            BackendKind::Hermes,
            Failure::kind(ErrorKind::CutShort),
        );
        log::recovered(3, 1);

        let schedule = ScheduleId::new(hostile.clone());
        for start in [RunStart::OnTime, RunStart::Late, RunStart::ByHand] {
            log::run_started(&schedule, start);
        }
        log::run_skipped(&schedule);
        log::run_missed(&schedule);
        log::schedule_paused(&schedule, 3);

        let version = hostile.clone();
        for note in [
            UpdateNote::Current,
            UpdateNote::Available {
                version: version.clone(),
            },
            UpdateNote::CheckFailed,
            UpdateNote::Downloaded {
                version: version.clone(),
            },
            UpdateNote::DownloadFailed {
                version: version.clone(),
            },
            UpdateNote::Installing {
                version: version.clone(),
            },
            UpdateNote::InstallFailed {
                version: version.clone(),
            },
            UpdateNote::Refused { version },
        ] {
            log::update(&note);
        }

        for what in [
            NotificationKind::Bot(NoticeKind::NeedsYou),
            NotificationKind::Bot(NoticeKind::Finished),
            NotificationKind::Bot(NoticeKind::Stuck),
            NotificationKind::Test,
            NotificationKind::App,
        ] {
            log::notification_not_sent(what, true);
        }

        let _hook = HOOK.lock().unwrap_or_else(PoisonError::into_inner);
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(log::panicked));
        let formatted = hostile.clone();
        let _ = std::panic::catch_unwind(move || panic!("{formatted}"));
        let _ = std::panic::catch_unwind(|| {
            std::hint::black_box(Err::<(), String>(hostile.clone()))
                .expect("the backend's reply couldn't be read")
        });
        std::panic::set_hook(previous);

        log::window_error(&WindowError::new(&hostile, &address, 1, 1));
        log::window_error(&WindowError::new(
            &format!(
                "SyntaxError: JSON Parse error: Unexpected token, \"{MESSAGE}\" is not valid JSON"
            ),
            "tauri://localhost/_app/immutable/chunks/app.js",
            10,
            4,
        ));
    });

    assert!(text.lines().count() > 40, "{text}");
    for private in [
        KEY,
        HOST,
        "hermes-box",
        ADDRESS,
        MESSAGE,
        "divorce",
        BOT,
        "Fern",
        FILE_NAME,
        "tax-return",
        SERVER_SAID,
        "exploded",
        "admin",
    ] {
        assert!(
            !text.contains(private),
            "{private} reached the log:\n{text}"
        );
    }
    // What is written instead is still useful.
    assert!(text.contains("reach=public"), "{text}");
    assert!(text.contains("port=8642"), "{text}");
    assert!(text.contains("error=status status=502"), "{text}");
    assert!(text.contains("a message built at run time"), "{text}");
    assert!(
        text.contains("at=/_app/immutable/chunks/app.js:10:4"),
        "{text}"
    );
}

#[test]
fn an_event_from_another_crate_is_not_written() {
    let dir = tempfile::tempdir().unwrap();
    let text = logged_in(dir.path(), || {
        tracing::info!(target: "reqwest::connect", url = ADDRESS, "starting a new connection");
        tracing::error!(target: "hyper_util::client", header = KEY, "request failed");
        tracing::warn!(target: "mosspit_core_lookalike", "not ours");
        log::recovered(0, 0);
    });
    assert_eq!(text.lines().count(), 1, "{text}");
    assert!(text.contains("recovery recovered picked_up=0 cut_short=0"));
}

#[test]
fn a_panic_writes_its_message_and_where_it_happened() {
    let dir = tempfile::tempdir().unwrap();
    let text = logged_in(dir.path(), || {
        let _hook = HOOK.lock().unwrap_or_else(PoisonError::into_inner);
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(log::panicked));
        let _ = std::panic::catch_unwind(|| panic!("the store lock was lost"));
        let _ = std::panic::catch_unwind(|| std::hint::black_box(None::<u8>).unwrap());
        std::panic::set_hook(previous);
    });
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "{text}");
    assert!(
        lines[0].contains(
            "ERROR panic panicked text=\"the store lock was lost\" at=src/logfile/tests.rs:"
        ),
        "{text}"
    );
    assert!(
        lines[1].contains(
            "text=\"called `Option::unwrap()` on a `None` value\" at=src/logfile/tests.rs:"
        ),
        "{text}"
    );
}
