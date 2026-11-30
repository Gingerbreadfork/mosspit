//! Measures a long conversation in the core: reading its events, building its rows and what
//! the window is sent when it opens. Run by hand, in release:
//!
//! ```sh
//! cargo test --release -p mosspit-core --test long_conversation -- --ignored --nocapture
//! ```
//!
//! `MOSSPIT_LONG_TURNS` sets the number of turns.

use std::sync::Arc;
use std::time::{Duration, Instant};

use mosspit_core::backend::BackendKind;
use mosspit_core::engine::{Engine, EngineConfig, Sink};
use mosspit_core::event::{BackendEvent, EndReason, Usage};
use mosspit_core::ids::{BackendId, SessionId, ToolCallId};
use mosspit_core::keys::MemoryKeys;
use mosspit_core::run_state::RunState;
use mosspit_core::store::{BackendRecord, Density, SessionRecord, Store};
use mosspit_core::thread;
use mosspit_core::view::ViewUpdate;
use rusqlite::{Connection, params};

/// Streamed text arrives about a token at a time, and each piece is stored as its own event.
const PIECE: usize = 4;
const RUNS: usize = 5;

struct Nowhere;

impl Sink for Nowhere {
    fn send(&self, _: ViewUpdate) {}
}

const SENTENCES: [&str; 6] = [
    "The slow part is the first query, which reads every row before it filters. ",
    "Nothing else calls this function, so changing its signature is safe. ",
    "The retry waits a fixed second, which is why a burst of failures piles up. ",
    "Two workers can pick up the same job when the lock expires during a long step. ",
    "Most of the time goes to parsing the response, not waiting on the network. ",
    "A smaller batch size keeps memory flat without making the run much longer. ",
];

/// A reply of a few paragraphs, with a list, and a code block of thirty lines in one of five.
fn reply(turn: usize) -> String {
    let mut text = String::new();
    for p in 0..2 + turn % 3 {
        for s in 0..3 {
            text.push_str(SENTENCES[(turn + p + s) % SENTENCES.len()]);
        }
        text.push_str("\n\n");
    }
    if turn.is_multiple_of(3) {
        text.push_str(
            "- Read the config once\n- Drop the second retry loop\n- Log the request id\n\n",
        );
    }
    if turn % 5 == 2 {
        text.push_str("```rust\n");
        for line in 0..30 {
            text.push_str(&format!(
                "    done += retry(|| send(&ids[{line}..]), limit, Duration::from_millis({}))?;\n",
                100 + line * 25
            ));
        }
        text.push_str("```\n");
    }
    text
}

/// The events of `turns` turns, as the engine stores them.
fn events(turns: usize) -> Vec<BackendEvent> {
    let mut out = Vec::new();
    for turn in 0..turns {
        out.push(BackendEvent::UserMessage {
            text: format!("Can you look into the upload worker again? This is message {turn}."),
            attachments: Vec::new(),
            from: None,
        });
        out.push(BackendEvent::TurnStarted);
        if turn % 3 == 1 {
            for piece in pieces("Start with the worker, since that is where the trouble shows. ") {
                out.push(BackendEvent::Reasoning { delta: piece });
            }
        }
        if turn % 6 == 3 {
            for call in 0..3 {
                let id = ToolCallId::new(format!("call-{turn}-{call}"));
                out.push(BackendEvent::ToolStarted {
                    id: id.clone(),
                    name: "terminal".into(),
                    input: "rg -n \"retry\" src".into(),
                });
                out.push(BackendEvent::ToolProgress {
                    id: id.clone(),
                    output: "src/worker.ts:41: retry(send)\nsrc/worker.ts:88: retry(flush)\n"
                        .into(),
                });
                out.push(BackendEvent::ToolFinished {
                    id,
                    ok: true,
                    summary: "2 matches".into(),
                });
            }
        }
        for piece in pieces(&reply(turn)) {
            out.push(BackendEvent::Text { delta: piece });
        }
        out.push(BackendEvent::Usage(Usage {
            input_tokens: Some(2_000 + turn as u64 * 40),
            output_tokens: Some(400),
            reasoning_tokens: None,
            cached_input_tokens: None,
        }));
        out.push(BackendEvent::TurnEnded {
            reason: EndReason::Completed,
        });
    }
    out
}

fn pieces(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    chars.chunks(PIECE).map(|c| c.iter().collect()).collect()
}

fn session() -> SessionRecord {
    SessionRecord {
        id: SessionId::new("long"),
        backend: BackendId::new("b1"),
        bot: None,
        remote_id: None,
        name: "Wren".into(),
        title: "A long conversation".into(),
        model: Some("model".into()),
        state: RunState::Idle,
        density: Density::Desk,
        created_at_ms: 1,
        updated_at_ms: 1,
        role: String::new(),
        instructions: String::new(),
        look: "Wren".into(),
        trial: false,
        handle: String::new(),
        section: false,
        origin: String::new(),
        schedule: String::new(),
    }
}

fn engine(store: Store) -> Engine {
    Engine::new(EngineConfig {
        store,
        keys: Arc::new(MemoryKeys::new()),
        sink: Arc::new(Nowhere),
        clock: Arc::new(|| 1_800_000_000_000),
        zone: Arc::new(jiff::tz::TimeZone::system),
        start_gap: Duration::from_millis(1),
        connect_timeout: Duration::from_secs(2),
        call_timeout: Duration::from_secs(2),
        stop_timeout: Duration::from_secs(2),
        resume_delay: Duration::from_millis(2),
        idle_timeout: Duration::from_secs(2),
        keepalive_timeout: Duration::from_secs(5),
        interview_timeout: Duration::from_secs(5),
        codex: mosspit_core::engine::CodexSetup::off(),
        acp: mosspit_core::engine::AcpSetup::off(),
        claude: mosspit_core::engine::ClaudeSetup::off(),
    })
    .unwrap()
}

fn median(mut times: Vec<Duration>) -> String {
    times.sort();
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    format!(
        "median {:.1} ms (from {:.1} to {:.1})",
        ms(times[times.len() / 2]),
        ms(times[0]),
        ms(times[times.len() - 1])
    )
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement, run by hand"]
async fn measures_a_long_conversation() {
    let turns: usize = std::env::var("MOSSPIT_LONG_TURNS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(3000);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let id = SessionId::new("long");
    {
        let store = Store::open(&path).unwrap();
        store
            .save_backend(&BackendRecord {
                id: BackendId::new("b1"),
                kind: BackendKind::OpenAi,
                label: "Local".into(),
                base_url: "http://localhost:8080/v1".into(),
                key_ref: None,
                capabilities: None,
                note_on: true,
                note: None,
                agent: String::new(),
                command: None,
            })
            .unwrap();
        store.save_session(&session()).unwrap();
    }
    let all = events(turns);
    {
        // One transaction for every insert, since a commit per event is slow.
        let mut conn = Connection::open(&path).unwrap();
        let tx = conn.transaction().unwrap();
        for (i, event) in all.iter().enumerate() {
            tx.execute(
                "INSERT INTO events (session, seq, remote_seq, at_ms, event) VALUES (?1, ?2, NULL, ?3, ?4)",
                params![id.as_str(), i as i64 + 1, 1_700_000_000_000_i64 + i as i64, serde_json::to_string(event).unwrap()],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }
    let bytes_on_disk = std::fs::metadata(&path).unwrap().len();

    let mut read = Vec::new();
    let mut build = Vec::new();
    let mut first_open = Vec::new();
    let mut reopen = Vec::new();
    let mut to_json = Vec::new();
    let mut sent = 0;
    let mut rows = 0;
    for _ in 0..RUNS {
        let store = Store::open(&path).unwrap();
        let started = Instant::now();
        let events = store.events_after(&id, 0, usize::MAX).unwrap();
        read.push(started.elapsed());
        assert_eq!(events.len(), all.len());

        let started = Instant::now();
        let built = thread::project(&events);
        build.push(started.elapsed());
        rows = built.items().len();
        drop(store);

        let engine = engine(Store::open(&path).unwrap());
        let started = Instant::now();
        let view = engine.open(&id).unwrap();
        first_open.push(started.elapsed());
        let started = Instant::now();
        let view_again = engine.open(&id).unwrap();
        reopen.push(started.elapsed());
        assert_eq!(view.items.len(), view_again.items.len());

        let started = Instant::now();
        let json = serde_json::to_vec(&view).unwrap();
        to_json.push(started.elapsed());
        sent = json.len();
    }

    println!("{turns} turns, {} stored events, {rows} rows", all.len());
    println!("database file: {:.1} MB", bytes_on_disk as f64 / 1e6);
    println!("read the events: {}", median(read));
    println!("build the rows: {}", median(build));
    println!(
        "open, first time (read, build, copy): {}",
        median(first_open)
    );
    println!("open again (copy only): {}", median(reopen));
    println!("write the view as JSON: {}", median(to_json));
    println!("sent to the window on open: {:.2} MB", sent as f64 / 1e6);
}
