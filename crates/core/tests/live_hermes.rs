//! Checks against a real Hermes API server. They are ignored unless run by hand:
//!
//! ```sh
//! MOSSPIT_LIVE_HERMES_URL=http://HOST:8642 MOSSPIT_LIVE_HERMES_KEY=... \
//!   cargo test -p mosspit-core --test live_hermes -- --ignored --test-threads 1
//! ```
//!
//! The approval check also needs `MOSSPIT_LIVE_HERMES_WORKDIR`: a directory that both this
//! test and the Hermes server can reach, on a server that asks before dangerous commands.

use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::StreamExt;
use mosspit_core::adapters::hermes::{HermesBackend, HermesConfig};
use mosspit_core::backend::{Answer, Backend, Secret, TurnRequest};
use mosspit_core::event::{BackendEvent, EndReason, RequestOutcome};

const TURN_LIMIT: Duration = Duration::from_secs(180);

fn backend() -> Option<HermesBackend> {
    let Ok(base_url) = std::env::var("MOSSPIT_LIVE_HERMES_URL") else {
        eprintln!("MOSSPIT_LIVE_HERMES_URL is not set, so there is no server to check");
        return None;
    };
    let config = HermesConfig {
        base_url,
        api_key: std::env::var("MOSSPIT_LIVE_HERMES_KEY")
            .ok()
            .map(Secret::new),
        connect_timeout: Duration::from_secs(8),
        call_timeout: Duration::from_secs(30),
        idle_timeout: Duration::from_secs(35),
        handle: None,
    };
    Some(HermesBackend::new(config).expect("the server address is valid"))
}

#[tokio::test]
#[ignore = "needs a real Hermes server"]
async fn a_dropped_stream_resumes_with_no_gaps_or_duplicates() {
    let Some(backend) = backend() else { return };
    let prompt = "Count from 1 to 40, one number per line, and write nothing else.";
    let turn = backend.submit(TurnRequest::new(prompt)).await.unwrap();

    let mut text = String::new();
    let mut cursor = None;
    let mut deltas = 0;
    let mut events = turn.events;
    while deltas < 5 {
        let envelope = tokio::time::timeout(TURN_LIMIT, events.next())
            .await
            .expect("the run went quiet")
            .expect("the run ended before the connection was dropped")
            .unwrap();
        cursor = envelope.remote_seq.or(cursor);
        match envelope.event {
            BackendEvent::Text { delta } => {
                text.push_str(&delta);
                deltas += 1;
            }
            BackendEvent::TurnEnded { .. } => panic!("the run ended before the drop"),
            _ => {}
        }
    }
    drop(events);
    tokio::time::sleep(Duration::from_secs(2)).await;

    let mut events = backend.resume(&turn.id, cursor).await.unwrap();
    let mut ended = None;
    let mut last_text = cursor;
    while let Some(item) = tokio::time::timeout(TURN_LIMIT, events.next())
        .await
        .expect("the resumed run went quiet")
    {
        let envelope = item.unwrap();
        match envelope.event {
            BackendEvent::Text { delta } => {
                assert!(
                    envelope.remote_seq > last_text,
                    "text at {:?} repeats or precedes {last_text:?}",
                    envelope.remote_seq
                );
                last_text = envelope.remote_seq;
                text.push_str(&delta);
            }
            BackendEvent::TurnEnded { reason } => ended = Some(reason),
            BackendEvent::Gap => panic!("the server could not replay the missed events"),
            _ => {}
        }
    }

    assert_eq!(ended, Some(EndReason::Completed));
    let counted: Vec<u32> = text
        .split_whitespace()
        .filter_map(|word| word.parse().ok())
        .collect();
    assert_eq!(
        counted,
        (1..=40).collect::<Vec<_>>(),
        "the reply was {text:?}"
    );
}

/// Asks the agent to delete `target`, gives `answer` to the request for exactly that command,
/// and returns how the request closed.
async fn delete_with(backend: &HermesBackend, target: &Path, answer: Answer) -> RequestOutcome {
    let command = format!("rm -rf {}", target.display());
    let prompt = format!(
        "Use your terminal tool to run exactly this command: {command} . \
         If it is refused, do not try anything else. Then reply with one word."
    );
    let mut turn = backend.submit(TurnRequest::new(prompt)).await.unwrap();
    let mut outcome = None;
    while let Some(item) = tokio::time::timeout(TURN_LIMIT, turn.events.next())
        .await
        .expect("the run went quiet")
    {
        match item.unwrap().event {
            BackendEvent::RequestOpened {
                id, command: asked, ..
            } => {
                // Anything other than the expected command is refused.
                let reply = if asked.as_deref() == Some(command.as_str()) {
                    answer.clone()
                } else {
                    Answer::Deny
                };
                backend.answer(&turn.id, &id, reply).await.unwrap();
            }
            BackendEvent::RequestClosed {
                outcome: closed, ..
            } => outcome = Some(closed),
            _ => {}
        }
    }
    outcome.expect("the server never asked before running a dangerous command")
}

#[tokio::test]
#[ignore = "needs a real Hermes server that asks before dangerous commands"]
async fn a_denied_command_never_runs_and_an_allowed_one_does() {
    let Some(backend) = backend() else { return };
    let Ok(workdir) = std::env::var("MOSSPIT_LIVE_HERMES_WORKDIR") else {
        eprintln!("MOSSPIT_LIVE_HERMES_WORKDIR is not set, so approvals are not checked");
        return;
    };
    let keep = PathBuf::from(&workdir).join("mosspit-live-keep");
    let remove = PathBuf::from(&workdir).join("mosspit-live-remove");
    std::fs::create_dir_all(&keep).unwrap();
    std::fs::create_dir_all(&remove).unwrap();

    let denied = delete_with(&backend, &keep, Answer::Deny).await;
    assert_eq!(denied, RequestOutcome::Denied);
    assert!(keep.exists(), "a denied command ran");

    let allowed = delete_with(&backend, &remove, Answer::AllowOnce).await;
    assert_eq!(allowed, RequestOutcome::Allowed);
    assert!(!remove.exists(), "an allowed command did not run");

    std::fs::remove_dir(&keep).unwrap();
}
