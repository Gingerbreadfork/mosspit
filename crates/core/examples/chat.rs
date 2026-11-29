//! Streams one chat turn from an OpenAI-compatible server through the core:
//! adapter, run state, cost and the event log.
//!
//! ```sh
//! MOSSPIT_API_KEY=... cargo run -p mosspit-core --example chat -- \
//!   --base-url http://localhost:8000/v1 --model llama3.2 "Say hi"
//! ```
//!
//! Options: `--kind openai|hermes`, `--effort low|medium|high|xhigh`, `--max-tokens N`,
//! `--stop-after-ms N`. With `--kind hermes` the base URL is the server's root and `--model`
//! is not needed.

use std::io::Write;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::StreamExt;
use mosspit_core::adapters::hermes::{HermesBackend, HermesConfig};
use mosspit_core::adapters::openai::{OpenAiBackend, OpenAiConfig};
use mosspit_core::backend::{
    Backend, BackendKind, ReasoningEffort, Secret, StopOutcome, TurnRequest,
};
use mosspit_core::cost::{CostTotal, PriceTable, format_usd};
use mosspit_core::event::BackendEvent;
use mosspit_core::ids::{BackendId, SessionId};
use mosspit_core::run_state::{Input, RunState, RunTracker};
use mosspit_core::store::{BackendRecord, Density, SessionRecord, Store, UsageRecord};

struct Args {
    hermes: bool,
    base_url: String,
    model: String,
    prompt: String,
    effort: Option<ReasoningEffort>,
    max_tokens: Option<u32>,
    stop_after: Option<Duration>,
}

fn parse_args() -> Result<Args, String> {
    let mut hermes = false;
    let mut base_url = None;
    let mut model = None;
    let mut effort = None;
    let mut max_tokens = None;
    let mut stop_after = None;
    let mut prompt = Vec::new();

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = |name: &str| args.next().ok_or(format!("{name} needs a value"));
        match arg.as_str() {
            "--kind" => hermes = value("--kind")? == "hermes",
            "--base-url" => base_url = Some(value("--base-url")?),
            "--model" => model = Some(value("--model")?),
            "--effort" => {
                effort = Some(match value("--effort")?.as_str() {
                    "low" => ReasoningEffort::Low,
                    "medium" => ReasoningEffort::Medium,
                    "high" => ReasoningEffort::High,
                    "xhigh" => ReasoningEffort::Xhigh,
                    other => return Err(format!("unknown effort {other}")),
                });
            }
            "--max-tokens" => {
                max_tokens = Some(
                    value("--max-tokens")?
                        .parse()
                        .map_err(|_| "--max-tokens must be a number")?,
                );
            }
            "--stop-after-ms" => {
                let ms: u64 = value("--stop-after-ms")?
                    .parse()
                    .map_err(|_| "--stop-after-ms must be a number")?;
                stop_after = Some(Duration::from_millis(ms));
            }
            other if other.starts_with("--") => return Err(format!("unknown option {other}")),
            _ => prompt.push(arg),
        }
    }

    Ok(Args {
        base_url: base_url.ok_or("--base-url is required")?,
        model: match model {
            Some(model) => model,
            None if hermes => "hermes-agent".to_owned(),
            None => return Err("--model is required".into()),
        },
        hermes,
        prompt: if prompt.is_empty() {
            return Err("give a prompt".into());
        } else {
            prompt.join(" ")
        },
        effort,
        max_tokens,
        stop_after,
    })
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn note_state(before: RunState, after: RunState) {
    if before != after {
        eprintln!("\n[state] {before:?} -> {after:?}");
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), String> {
    let args = parse_args()?;
    let key = std::env::var("MOSSPIT_API_KEY").ok().map(Secret::new);

    let backend: Arc<dyn Backend> = if args.hermes {
        Arc::new(
            HermesBackend::new(HermesConfig {
                base_url: args.base_url.clone(),
                api_key: key,
                connect_timeout: Duration::from_secs(5),
                call_timeout: Duration::from_secs(30),
                idle_timeout: Duration::from_secs(35),
                handle: None,
            })
            .map_err(|e| e.to_string())?,
        )
    } else {
        Arc::new(
            OpenAiBackend::new(OpenAiConfig {
                base_url: args.base_url.clone(),
                api_key: key,
                default_model: Some(args.model.clone()),
                connect_timeout: Duration::from_secs(5),
                call_timeout: Duration::from_secs(30),
                idle_timeout: Duration::from_secs(120),
            })
            .map_err(|e| e.to_string())?,
        )
    };

    let probe = backend.probe().await.map_err(|e| e.to_string())?;
    eprintln!(
        "[probe] {} models on offer, version {:?}",
        probe.models.len(),
        probe.version
    );

    let store = Store::open_in_memory().map_err(|e| e.to_string())?;
    let backend_id = BackendId::new("example");
    let session_id = SessionId::new("example-session");
    store
        .save_backend(&BackendRecord {
            id: backend_id.clone(),
            kind: if args.hermes {
                BackendKind::Hermes
            } else {
                BackendKind::OpenAi
            },
            label: "Example".into(),
            base_url: args.base_url.clone(),
            key_ref: None,
            capabilities: Some(backend.capabilities().clone()),
            note_on: true,
            note: None,
            agent: String::new(),
            command: None,
        })
        .map_err(|e| e.to_string())?;
    store
        .save_session(&SessionRecord {
            id: session_id.clone(),
            backend: backend_id,
            bot: None,
            remote_id: None,
            name: "Example".into(),
            title: args.prompt.clone(),
            model: Some(args.model.clone()),
            state: RunState::Idle,
            density: Density::Desk,
            created_at_ms: now_ms(),
            updated_at_ms: now_ms(),
            role: String::new(),
            instructions: String::new(),
            look: String::new(),
            trial: false,
            handle: String::new(),
            section: false,
            origin: String::new(),
            schedule: String::new(),
        })
        .map_err(|e| e.to_string())?;

    let prices = PriceTable::new();
    let mut total = CostTotal::default();
    let mut tracker = RunTracker::new();

    let mut request = TurnRequest::new(args.prompt.clone());
    request.reasoning_effort = args.effort;
    request.max_output_tokens = args.max_tokens;

    let before = tracker.state();
    note_state(before, tracker.apply(Input::Submitted));
    let mut turn = backend.submit(request).await.map_err(|e| e.to_string())?;

    let mut stop_timer = args
        .stop_after
        .map(|after| Box::pin(tokio::time::sleep(after)));
    let mut reasoning_shown = false;

    loop {
        let item = match stop_timer.as_mut() {
            Some(timer) => tokio::select! {
                item = turn.events.next() => item,
                () = timer => {
                    stop_timer = None;
                    tracker.apply(Input::StopRequested);
                    let outcome = backend.stop(&turn.id).await.map_err(|e| e.to_string())?;
                    let how = match outcome {
                        StopOutcome::Confirmed => "the backend confirmed it",
                        StopOutcome::Requested => "the backend accepted the request",
                        StopOutcome::Dropped => "the connection was closed",
                    };
                    eprintln!("\n[stop] {how}");
                    continue;
                }
            },
            None => turn.events.next().await,
        };
        let Some(item) = item else { break };

        let envelope = match item {
            Ok(envelope) => envelope,
            Err(error) => {
                let before = tracker.state();
                note_state(before, tracker.apply(Input::ConnectionLost));
                return Err(error.to_string());
            }
        };

        store
            .append_event(&session_id, envelope.remote_seq, &envelope.event, now_ms())
            .map_err(|e| e.to_string())?;
        let before = tracker.state();
        let after = tracker.apply(Input::Event(&envelope.event));

        match &envelope.event {
            BackendEvent::Reasoning { delta } => {
                if !reasoning_shown {
                    eprint!("[reasoning] ");
                    reasoning_shown = true;
                }
                eprint!("{delta}");
            }
            BackendEvent::Text { delta } => {
                print!("{delta}");
                std::io::stdout().flush().ok();
            }
            BackendEvent::Usage(usage) => {
                let cost = prices.cost(&args.model, usage);
                total.add(cost);
                store
                    .record_usage(&UsageRecord {
                        session: session_id.clone(),
                        turn: turn.id.clone(),
                        model: Some(args.model.clone()),
                        usage: *usage,
                        cost,
                        at_ms: now_ms(),
                    })
                    .map_err(|e| e.to_string())?;
                eprintln!(
                    "\n[usage] in {:?}, out {:?}, reasoning {:?}",
                    usage.input_tokens, usage.output_tokens, usage.reasoning_tokens
                );
            }
            BackendEvent::ToolStarted { name, input, .. } => {
                eprintln!("\n[tool] {name}: {input}");
            }
            BackendEvent::ToolFinished { ok, summary, .. } => {
                eprintln!("[tool done] ok={ok} {summary}");
            }
            BackendEvent::RequestOpened {
                summary, choices, ..
            } => {
                eprintln!("\n[request] {summary} {choices:?}");
            }
            BackendEvent::Error { message, code } => {
                eprintln!("\n[backend error] {message} ({code:?})");
            }
            _ => {}
        }
        note_state(before, after);
    }

    let stored = store
        .events_after(&session_id, 0, usize::MAX)
        .map_err(|e| e.to_string())?;
    println!();
    eprintln!(
        "[done] state {:?}, {} events stored, cost {} known, {} turn(s) with no price",
        tracker.state(),
        stored.len(),
        format_usd(total.known),
        total.unknown_turns
    );
    Ok(())
}
