//! Drives the Claude Code adapter against a real, signed-in Claude Code. It is ignored unless
//! run by hand, since it spends the account's own usage on a handful of short turns:
//!
//! ```sh
//! MOSSPIT_LIVE_CLAUDE=1 cargo test -p mosspit-core --test live_claude -- --ignored --nocapture
//! ```

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use mosspit_core::adapters::claude::{ClaudeBackend, ClaudeConfig, ProcessLauncher};
use mosspit_core::adapters::codex::{Access, CodexRun};
use mosspit_core::backend::{Answer, Backend, Turn, TurnRequest};
use mosspit_core::event::{BackendEvent, EndReason, RequestKind};
use mosspit_core::ids::{RequestId, SessionId};

const STEP: Duration = Duration::from_secs(120);
const MOSS: &str = "Answer in one short sentence and end every reply with the word moss.";
const FERN: &str =
    "Answer in one short sentence. Your code word is fern. Give it only when asked for it.";

fn backend(own: &Path) -> ClaudeBackend {
    ClaudeBackend::new(ClaudeConfig {
        launcher: Arc::new(ProcessLauncher::new("")),
        call_timeout: Duration::from_secs(60),
        idle: Duration::from_secs(60),
        stop_wait: Duration::from_secs(8),
        folder: own.to_path_buf(),
        on_change: Arc::new(|| {}),
    })
}

fn request(
    text: &str,
    folder: &Path,
    session: Option<&SessionId>,
    instructions: &str,
) -> TurnRequest {
    let mut request = TurnRequest::new(text);
    request.session = session.cloned();
    request.model = Some("haiku".into());
    request.instructions = Some(instructions.into());
    request.codex = Some(CodexRun {
        folder: folder.to_path_buf(),
        access: Access::Read,
        effort: None,
        keep: true,
    });
    request
}

/// What one turn did, in the order it happened.
#[derive(Default)]
struct Seen {
    text: String,
    tools: Vec<String>,
    requests: Vec<(String, Option<String>, Vec<String>)>,
    read: usize,
    usage: bool,
    end: Option<EndReason>,
    error: Option<String>,
}

/// Reads a turn to its end. `on_request` answers each request, and `after_tool` runs once
/// when the first tool row opens.
async fn run(
    backend: &ClaudeBackend,
    turn: &mut Turn,
    mut on_request: impl FnMut(&RequestId, &[String]) -> Option<Answer>,
    mut after_tool: Option<&str>,
    stop_at_text: bool,
) -> Seen {
    let mut seen = Seen::default();
    let mut stopped = false;
    loop {
        let next = tokio::time::timeout(STEP, turn.events.next())
            .await
            .expect("the turn went quiet");
        let Some(item) = next else { break };
        match item.expect("the turn failed in transport").event {
            BackendEvent::Text { delta } => {
                seen.text.push_str(&delta);
                if stop_at_text && !stopped {
                    stopped = true;
                    backend.stop(&turn.id).await.expect("stop");
                }
            }
            BackendEvent::ToolStarted { name, input, .. } => {
                seen.tools.push(format!("{name}: {input}"));
                if let Some(text) = after_tool.take() {
                    backend.steer(&turn.id, text).await.expect("steer");
                }
            }
            BackendEvent::RequestOpened {
                id,
                kind,
                summary,
                command,
                choices,
                ..
            } => {
                assert_eq!(kind, RequestKind::Approval);
                seen.requests.push((summary, command, choices.clone()));
                if let Some(answer) = on_request(&id, &choices) {
                    backend.answer(&turn.id, &id, answer).await.expect("answer");
                }
            }
            BackendEvent::Read => seen.read += 1,
            BackendEvent::Usage(_) => seen.usage = true,
            BackendEvent::Error { message, .. } => {
                seen.error = Some(message);
                break;
            }
            BackendEvent::TurnEnded { reason } => {
                seen.end = Some(reason);
                break;
            }
            _ => {}
        }
    }
    seen
}

fn allow_once(_: &RequestId, _: &[String]) -> Option<Answer> {
    Some(Answer::AllowOnce)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs a real Claude Code on the account it is signed in to"]
async fn a_real_claude_code_goes_through_the_things_a_bot_does() {
    if std::env::var_os("MOSSPIT_LIVE_CLAUDE").is_none() {
        eprintln!("skipped: set MOSSPIT_LIVE_CLAUDE=1 to run");
        return;
    }
    let own = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let folder = work.path();
    eprintln!("folders {} {}", own.path().display(), folder.display());

    let claude = backend(own.path());
    let status = claude.status().await.expect("status");
    eprintln!(
        "found {} version {:?} signed in {} models {} windows {}",
        status.found,
        status.version,
        status.signed_in,
        status.models.len(),
        status.usage.len()
    );
    assert!(status.found && status.signed_in);
    assert!(status.plan.is_some());
    assert!(status.models.iter().any(|model| model.id == "haiku"));
    assert!(!format!("{status:?}").contains('@'));

    eprintln!("== a plain turn that follows its instructions");
    let mut turn = claude
        .submit(request("Say hello.", folder, None, MOSS))
        .await
        .expect("submit");
    let session = turn.session.clone().expect("a session");
    let seen = run(&claude, &mut turn, allow_once, None, false).await;
    eprintln!(
        "   {:?} | {:?} | error {:?}",
        seen.text, seen.end, seen.error
    );
    assert_eq!(seen.end, Some(EndReason::Completed));
    assert!(seen.usage);
    assert!(seen.text.to_lowercase().contains("moss"));

    eprintln!("== a command that asks first");
    let mut turn = claude
        .submit(request(
            "Run the command `mkdir moss` in the current folder, then say it is done.",
            folder,
            Some(&session),
            MOSS,
        ))
        .await
        .expect("submit");
    let seen = run(&claude, &mut turn, allow_once, None, false).await;
    eprintln!("   requests {:?}", seen.requests);
    eprintln!(
        "   tools {:?} | {:?} | error {:?}",
        seen.tools, seen.end, seen.error
    );
    assert_eq!(seen.end, Some(EndReason::Completed));
    assert_eq!(seen.requests.len(), 1);
    assert_eq!(seen.requests[0].1.as_deref(), Some("mkdir moss"));
    assert!(seen.requests[0].0.contains("in its folder"));
    assert!(folder.join("moss").is_dir());

    eprintln!("== a refused file");
    let mut turn = claude
        .submit(request(
            "Create a file named note.txt holding the word moss. If you are not allowed, say so.",
            folder,
            Some(&session),
            MOSS,
        ))
        .await
        .expect("submit");
    let seen = run(&claude, &mut turn, |_, _| Some(Answer::Deny), None, false).await;
    eprintln!("   requests {:?}", seen.requests);
    eprintln!(
        "   {:?} | {:?} | error {:?}",
        seen.text, seen.end, seen.error
    );
    assert_eq!(seen.end, Some(EndReason::Completed));
    assert!(!folder.join("note.txt").exists());

    eprintln!("== a message sent while a command runs");
    let mut turn = claude
        .submit(request(
            "Run the command `sleep 6`, then reply with only the word done.",
            folder,
            Some(&session),
            MOSS,
        ))
        .await
        .expect("submit");
    let seen = run(
        &claude,
        &mut turn,
        allow_once,
        Some("Also put the word walnut in your reply."),
        false,
    )
    .await;
    eprintln!(
        "   read {} | {:?} | {:?} | error {:?}",
        seen.read, seen.text, seen.end, seen.error
    );
    assert_eq!(seen.end, Some(EndReason::Completed));
    assert_eq!(seen.read, 1);
    assert!(seen.text.to_lowercase().contains("walnut"));

    eprintln!("== allowed for the session, then asked for the same again");
    let mut turn = claude
        .submit(request(
            "Run the command `mkdir -p fern` twice, as two separate commands, then say done.",
            folder,
            Some(&session),
            MOSS,
        ))
        .await
        .expect("submit");
    let seen = run(
        &claude,
        &mut turn,
        |_, choices| {
            Some(if choices.iter().any(|choice| choice == "session") {
                Answer::Text {
                    value: "session".into(),
                }
            } else {
                Answer::AllowOnce
            })
        },
        None,
        false,
    )
    .await;
    eprintln!(
        "   requests {} with choices {:?} | tools {:?} | {:?} | error {:?}",
        seen.requests.len(),
        seen.requests.first().map(|request| request.2.clone()),
        seen.tools,
        seen.end,
        seen.error
    );
    assert_eq!(seen.end, Some(EndReason::Completed));

    eprintln!("== a turn the person stops");
    let mut turn = claude
        .submit(request(
            "Count from 1 to 400, one number per line, nothing else.",
            folder,
            Some(&session),
            MOSS,
        ))
        .await
        .expect("submit");
    let seen = run(&claude, &mut turn, allow_once, None, true).await;
    eprintln!("   {:?} | error {:?}", seen.end, seen.error);
    assert_eq!(seen.end, Some(EndReason::Stopped));

    eprintln!("== a new process carries the conversation on, with changed instructions");
    claude.shutdown().await;
    drop(claude);
    let claude = backend(own.path());
    let mut turn = claude
        .submit(request(
            "Which command did I first ask you to run, and what is your code word?",
            folder,
            Some(&session),
            FERN,
        ))
        .await
        .expect("submit");
    let seen = run(&claude, &mut turn, allow_once, None, false).await;
    eprintln!(
        "   {:?} | {:?} | error {:?}",
        seen.text, seen.end, seen.error
    );
    assert_eq!(seen.end, Some(EndReason::Completed));
    assert!(seen.text.contains("mkdir"));
    assert!(seen.text.to_lowercase().contains("fern"));
    claude.shutdown().await;
}
