use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::*;

/// Runs `body` with a line subscriber and returns the lines it wrote.
fn lines_of(body: impl FnOnce()) -> Vec<String> {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    let subscriber =
        LineSubscriber::new(move |line: &str| sink.lock().unwrap().push(line.to_owned()));
    ask_every_subscriber();
    tracing::subscriber::with_default(subscriber, body);
    lines.lock().unwrap().clone()
}

#[test]
fn versions_must_look_like_versions() {
    assert_eq!(Version::parse("0.23.4").unwrap().as_str(), "0.23.4");
    assert_eq!(
        Version::parse(" v1.2.3-rc.1+build ").unwrap().as_str(),
        "1.2.3-rc.1+build"
    );
    assert_eq!(Version::parse("2.48.1").unwrap().as_str(), "2.48.1");
    for bad in [
        "",
        "latest",
        "1.0 beta",
        "1.0/secret",
        "Moss",
        "http://10.0.0.5:8642",
        "1.2.3-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "4f9a8b7c6d5e",
        "1.2-",
        "1..2",
    ] {
        assert_eq!(Version::parse(bad), None, "{bad}");
    }
}

#[test]
fn os_release_gives_the_id_and_version_only() {
    let text = "NAME=\"Debian GNU/Linux\"\nVERSION=\"13 (trixie)\"\nID=debian\nVERSION_ID=\"13\"\nPRETTY_NAME=\"Debian GNU/Linux 13 (trixie)\"\n";
    let (os, version) = os_release(text);
    assert_eq!(os.unwrap().as_str(), "debian");
    assert_eq!(version.unwrap().as_str(), "13");
    let (os, version) = os_release("ID=\"Some Name\"\nVERSION_ID=\"24.04\"");
    assert_eq!(os, None);
    assert_eq!(version.unwrap().as_str(), "24.04");
}

#[test]
fn desktops_come_from_a_fixed_list() {
    assert_eq!(Desktop::from_env(Some("ubuntu:GNOME")).name(), "gnome");
    assert_eq!(Desktop::from_env(Some("KDE")).name(), "kde");
    assert_eq!(Desktop::from_env(Some("X-Cinnamon")).name(), "cinnamon");
    assert_eq!(Desktop::from_env(Some("Hyprland")).name(), "hyprland");
    assert_eq!(Desktop::from_env(Some("Moss's own shell")).name(), "other");
    assert_eq!(Desktop::from_env(None).name(), "unknown");
}

#[test]
fn the_display_server_follows_the_session_type_first() {
    assert_eq!(
        DisplayServer::from_env(Some("wayland"), false, true),
        DisplayServer::Wayland
    );
    assert_eq!(
        DisplayServer::from_env(Some("x11"), true, true),
        DisplayServer::X11
    );
    assert_eq!(
        DisplayServer::from_env(None, true, true),
        DisplayServer::Wayland
    );
    assert_eq!(
        DisplayServer::from_env(Some("tty"), false, true),
        DisplayServer::X11
    );
    assert_eq!(
        DisplayServer::from_env(None, false, false),
        DisplayServer::Unknown
    );
}

#[test]
fn an_address_becomes_its_scheme_port_and_reach() {
    let cases = [
        (
            "http://localhost:8642",
            "http",
            Some(8642),
            Reach::ThisComputer,
        ),
        (
            "http://127.0.0.1:11434/v1",
            "http",
            Some(11434),
            Reach::ThisComputer,
        ),
        ("http://[::1]:8000", "http", Some(8000), Reach::ThisComputer),
        (
            "http://192.168.1.20:8642",
            "http",
            Some(8642),
            Reach::PrivateNetwork,
        ),
        ("http://10.0.0.5", "http", Some(80), Reach::PrivateNetwork),
        (
            "http://172.20.1.1:1",
            "http",
            Some(1),
            Reach::PrivateNetwork,
        ),
        (
            "http://100.101.1.2:8642",
            "http",
            Some(8642),
            Reach::PrivateNetwork,
        ),
        (
            "http://[fd12::5]:8642",
            "http",
            Some(8642),
            Reach::PrivateNetwork,
        ),
        (
            "http://hermes-box:8642",
            "http",
            Some(8642),
            Reach::PrivateNetwork,
        ),
        (
            "http://hermes.local:8642",
            "http",
            Some(8642),
            Reach::PrivateNetwork,
        ),
        (
            "https://api.openai.com/v1",
            "https",
            Some(443),
            Reach::Public,
        ),
        ("https://8.8.8.8", "https", Some(443), Reach::Public),
        ("ftp://example.com", "unknown", None, Reach::Unknown),
        ("not an address", "unknown", None, Reach::Unknown),
    ];
    for (address, scheme, port, reach) in cases {
        let at = Endpoint::of(address);
        assert_eq!(
            (at.scheme, at.port, at.reach),
            (scheme, port, reach),
            "{address}"
        );
    }
}

#[test]
fn backend_errors_have_mosspits_own_names() {
    let status = BackendError::Status {
        code: 503,
        message: "the server's own words".into(),
        retry_after: Some(Duration::from_secs(3)),
    };
    assert_eq!(
        Failure::of(&status),
        Failure {
            kind: ErrorKind::Status,
            status: Some(503)
        }
    );
    assert_eq!(
        Failure::of(&BackendError::Unreachable("10.0.0.5:8642".into())),
        Failure::kind(ErrorKind::Unreachable)
    );
    assert_eq!(
        Failure::of_engine(&EngineError::Backend(status)).status,
        Some(503)
    );
    assert_eq!(
        Failure::of_engine(&EngineError::Failed("model crashed".into())).kind,
        ErrorKind::Reported
    );
}

#[test]
fn free_text_keeps_only_the_wording_of_errors() {
    let cleaned = clean(
        "TypeError: Cannot read properties of undefined (reading 'secret plan') at http://10.0.0.5:8642/v1 for moss@example.com in /home/me/notes.md",
        WINDOW_ERROR_LENGTH,
    );
    assert_eq!(
        cleaned,
        "TypeError: Cannot read properties of undefined (reading … at … for … in …"
    );
    assert_eq!(
        clean("Can't find variable: Fern", 300),
        "Can't find variable: …"
    );
    assert_eq!(
        clean("Can\u{2019}t find \"Fern\"", 300),
        "Can\u{2019}t find …"
    );
    assert_eq!(clean("a “quoted” word", 300), "a …");
    assert_eq!(clean("Unexpected 'tail of a message", 300), "Unexpected …");
    assert_eq!(clean("please summarise my divorce papers", 300), "…");
    assert_eq!(
        clean("Maximum call stack size exceeded.", 300),
        "Maximum call stack size exceeded."
    );
    assert_eq!(
        clean("index 12 out of range 8642", 300),
        "index 12 out of range …"
    );
    let long = "error ".repeat(100);
    let cut = clean(&long, WINDOW_ERROR_LENGTH);
    assert_eq!(cut.chars().count(), WINDOW_ERROR_LENGTH);
    assert!(cut.ends_with('…'));
}

#[test]
fn a_window_error_keeps_only_the_apps_own_script_paths() {
    let error = WindowError::new(
        "boom",
        "tauri://localhost/_app/immutable/chunks/a1.js",
        3,
        9,
    );
    assert_eq!(error.at, "/_app/immutable/chunks/a1.js:3:9");
    let error = WindowError::new("boom", "http://tauri.localhost/_app/x.js?k=1", 1, 2);
    assert_eq!(error.at, "/_app/x.js:1:2");
    let error = WindowError::new("boom", "https://evil.example.com/steal.js", 1, 2);
    assert_eq!(error.at, "elsewhere:1:2");
    let error = WindowError::new("boom", "", 0, 0);
    assert_eq!(error.at, "unknown:0:0");
}

#[test]
fn ids_that_are_not_plain_are_not_written() {
    assert_eq!(safe_id("b-19a2f-3"), "b-19a2f-3");
    assert_eq!(safe_id("Moss the bot"), "unreadable");
    assert_eq!(safe_id(""), "unreadable");
}

#[test]
fn an_event_is_one_line_with_its_area_name_and_facts() {
    let lines = lines_of(|| {
        backend_added(
            &BackendId::new("b-1"),
            BackendKind::Hermes,
            Endpoint::of("http://192.168.1.20:8642"),
        );
        turn_stuck(
            &SessionId::new("s-2"),
            BackendKind::OpenAi,
            Failure {
                kind: ErrorKind::Status,
                status: Some(500),
            },
        );
    });
    assert_eq!(lines.len(), 2);
    let first = &lines[0];
    let (time, rest) = first.split_once(' ').unwrap();
    assert!(
        time.ends_with('Z') && time.parse::<jiff::Timestamp>().is_ok(),
        "{time}"
    );
    // Every line's time has the same width, whatever the milliseconds are.
    assert_eq!(time.len(), "2026-11-29T04:00:23.540Z".len(), "{time}");
    assert_eq!(
        rest,
        "INFO  backend added backend=b-1 kind=hermes scheme=http port=8642 reach=\"private network\""
    );
    assert!(
        lines[1].ends_with("WARN  turn stuck session=s-2 backend=openai error=status status=500"),
        "{}",
        lines[1]
    );
}

#[test]
fn a_value_with_a_newline_stays_on_one_line() {
    let lines = lines_of(|| {
        window_error(&WindowError {
            message: "first\nsecond".into(),
            at: "app:1:1".into(),
        });
    });
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains(r#"text="first\nsecond""#), "{}", lines[0]);
}

#[test]
fn events_from_other_crates_and_below_info_are_dropped() {
    let lines = lines_of(|| {
        tracing::info!(target: "reqwest::connect", url = "http://10.0.0.5:8642", "connecting");
        tracing::warn!(target: "hyper", header = "Bearer sk-secret", "header");
        tracing::debug!(target: "mosspit::backend", "chatty");
        stopped();
    });
    assert_eq!(lines.len(), 1);
    assert!(lines[0].ends_with("INFO  app stopped"), "{}", lines[0]);
}

#[test]
fn an_update_with_an_odd_version_writes_no_version() {
    let lines = lines_of(|| {
        update(&UpdateNote::Available {
            version: "1.2.0".into(),
        });
        update(&UpdateNote::Refused {
            version: "see http://10.0.0.5/x".into(),
        });
    });
    assert!(
        lines[0].ends_with("updates checked outcome=available version=1.2.0"),
        "{}",
        lines[0]
    );
    assert!(lines[1].ends_with("updates refused"), "{}", lines[1]);
}

#[test]
fn the_capture_sees_events_by_area_and_name() {
    let (events, _guard) = capture::start();
    recovered(2, 1);
    let found = events.named("recovery", "recovered");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].field("picked_up"), Some("2"));
    assert_eq!(found[0].field("cut_short"), Some("1"));
}

#[test]
fn update_notes_use_the_shape_the_window_sends() {
    let note: UpdateNote = serde_json::from_value(
        serde_json::json!({ "type": "download_failed", "version": "1.0.1" }),
    )
    .unwrap();
    assert_eq!(
        note,
        UpdateNote::DownloadFailed {
            version: "1.0.1".into()
        }
    );
    let note: UpdateNote =
        serde_json::from_value(serde_json::json!({ "type": "current" })).unwrap();
    assert_eq!(note, UpdateNote::Current);
}

#[test]
fn claude_code_is_logged_with_its_version_and_a_fixed_plan_word() {
    let lines = lines_of(|| {
        claude_checked(
            true,
            Version::parse("2.1.332").as_ref(),
            Some(true),
            Some("max"),
        );
        claude_checked(false, None, None, None);
    });
    assert!(
        lines[0].ends_with(
            "backend checked kind=claude_code found=true claude_code_version=2.1.332 signed_in=true plan=max"
        ),
        "{}",
        lines[0]
    );
    assert!(
        lines[1].ends_with("backend checked kind=claude_code found=false"),
        "{}",
        lines[1]
    );
}
