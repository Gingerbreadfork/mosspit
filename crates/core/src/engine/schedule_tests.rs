//! Schedules: the rules of running, each through a fake server on both kinds of backend where a
//! turn is involved. The clock is set by hand and the scheduler's pass is called directly, so
//! nothing here waits for a schedule to come due.

use std::sync::atomic::{AtomicI64, AtomicU32};

use jiff::Timestamp;
use serde_json::json;

use super::conversation_tests::{bodies, created, event, hermes_run};
use super::schedules::{FAILURES_TO_PAUSE, LOOK_EVERY, NOT_STARTED, STILL_GOING, ScheduleDraft};
use super::tests::{Collector, Rig, reply};
use super::*;
use crate::cost::{Billing, Micros};
use crate::schedule::{CatchUp, Day, Repeat, TimeOfDay, next_after};
use crate::store::{Change, NewRun, RunKind};
use crate::testkit::{FakeServer, Reply, Step};
use crate::view::{RunEnding, ScheduleView};

const MESSAGE: &str = "Check the build and tell me what broke.";

/// A rig whose clock and time zone the test sets.
struct Timed {
    rig: Rig,
    now: Arc<AtomicI64>,
    zone: Arc<Mutex<String>>,
}

impl std::ops::Deref for Timed {
    type Target = Rig;

    fn deref(&self) -> &Rig {
        &self.rig
    }
}

/// An instant written with its offset, such as "2026-06-10T09:00+10:00".
fn ms(text: &str) -> i64 {
    text.parse::<Timestamp>().unwrap().as_millisecond()
}

fn timed(store: Store, start: &str) -> Timed {
    timed_with(store, start, Duration::from_millis(1), false)
}

/// As `timed`, with a gap between runs due together, and a clock that can follow real time.
fn timed_with(store: Store, start: &str, start_gap: Duration, follow: bool) -> Timed {
    let sink = Arc::new(Collector::default());
    let keys = Arc::new(crate::keys::MemoryKeys::new());
    let now = Arc::new(AtomicI64::new(ms(start)));
    let zone = Arc::new(Mutex::new("Australia/Melbourne".to_owned()));
    let begun = std::time::Instant::now();
    let clock = {
        let now = now.clone();
        move || {
            let extra = if follow {
                i64::try_from(begun.elapsed().as_millis()).unwrap_or(0)
            } else {
                0
            };
            now.load(Ordering::SeqCst) + extra
        }
    };
    let zone_of = {
        let zone = zone.clone();
        move || TimeZone::get(&lock(&zone)).unwrap()
    };
    let engine = Engine::new(EngineConfig {
        store,
        keys: keys.clone(),
        sink: sink.clone(),
        clock: Arc::new(clock),
        zone: Arc::new(zone_of),
        start_gap,
        connect_timeout: Duration::from_secs(2),
        call_timeout: Duration::from_secs(5),
        stop_timeout: Duration::from_millis(40),
        resume_delay: Duration::from_millis(2),
        idle_timeout: Duration::from_secs(2),
        keepalive_timeout: Duration::from_secs(5),
        interview_timeout: Duration::from_secs(5),
        codex: crate::engine::CodexSetup::off(),
        acp: crate::engine::AcpSetup::off(),
        claude: crate::engine::ClaudeSetup::off(),
    })
    .unwrap();
    Timed {
        rig: Rig { engine, sink, keys },
        now,
        zone,
    }
}

impl Timed {
    fn set(&self, at: &str) {
        self.now.store(ms(at), Ordering::SeqCst);
    }

    fn at(&self) -> i64 {
        self.engine.now()
    }

    fn view(&self, id: &ScheduleId) -> ScheduleView {
        self.engine
            .schedules()
            .unwrap()
            .into_iter()
            .find(|view| &view.id == id)
            .unwrap()
    }

    /// The latest run's state, or none before any run.
    fn run_state(&self, id: &ScheduleId) -> Option<RunState> {
        self.view(id).row.map(|row| row.state)
    }

    async fn wait_run(&self, id: &ScheduleId, state: RunState) {
        for _ in 0..400 {
            if self.run_state(id) == Some(state) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!(
            "the run never became {state:?}; it is {:?}",
            self.run_state(id)
        );
    }

    /// Each run, newest first: how it ended, whether it was late, and why.
    fn runs(&self, id: &ScheduleId) -> Vec<(RunEnding, bool, String)> {
        self.engine
            .schedule_runs(id, 100)
            .unwrap()
            .runs
            .into_iter()
            .map(|run| (run.ending, run.late, run.reason))
            .collect()
    }

    fn latest_session(&self, id: &ScheduleId) -> SessionId {
        self.view(id).row.unwrap().conversation
    }

    fn moments(&self) -> Vec<Moment> {
        lock(&self.sink.updates)
            .iter()
            .filter_map(|update| match update {
                ViewUpdate::Moment { moment } => Some(moment.clone()),
                _ => None,
            })
            .collect()
    }

    async fn pass(&self) {
        self.engine.schedule_pass().await.unwrap();
    }

    fn make(&self, bot: &BotId, repeat: Repeat, catch_up: CatchUp) -> ScheduleId {
        self.make_named(bot, "Morning build check", repeat, catch_up)
    }

    fn make_named(&self, bot: &BotId, name: &str, repeat: Repeat, catch_up: CatchUp) -> ScheduleId {
        self.engine
            .new_schedule(draft(bot, name, repeat, catch_up))
            .unwrap()
            .id
    }
}

fn draft(bot: &BotId, name: &str, repeat: Repeat, catch_up: CatchUp) -> ScheduleDraft {
    ScheduleDraft {
        bot: bot.clone(),
        name: name.into(),
        message: MESSAGE.into(),
        repeat,
        catch_up,
    }
}

fn daily(hour: u8, minute: u8) -> Repeat {
    Repeat::Daily {
        at: TimeOfDay { hour, minute },
    }
}

fn every(minutes: u16) -> Repeat {
    Repeat::Minutes { every: minutes }
}

/// A fake backend of either kind, with the replies a test needs.
struct Fake {
    server: FakeServer,
    kind: BackendKind,
    runs: AtomicU32,
}

impl Fake {
    async fn start(kind: BackendKind) -> Self {
        Self {
            server: FakeServer::start().await,
            kind,
            runs: AtomicU32::new(0),
        }
    }

    fn run_id(&self) -> String {
        format!("run_{}", self.runs.fetch_add(1, Ordering::Relaxed))
    }

    /// A whole turn that answers with `text`.
    fn answer(&self, text: &str) {
        match self.kind {
            BackendKind::Codex | BackendKind::ClaudeCode | BackendKind::Acp => {
                unreachable!("this fake serves HTTP backends only")
            }
            BackendKind::OpenAi => self.server.enqueue(reply(text, 1, 1)),
            BackendKind::Hermes => hermes_run(&self.server, &self.run_id(), text),
        }
    }

    /// A turn that starts and keeps working.
    fn hang(&self) {
        match self.kind {
            BackendKind::Codex | BackendKind::ClaudeCode | BackendKind::Acp => {
                unreachable!("this fake serves HTTP backends only")
            }
            BackendKind::OpenAi => self.server.enqueue(Reply::Sse(vec![
                Step::data(r#"{"choices":[{"delta":{"content":"Looking"}}]}"#),
                Step::Wait(Duration::from_secs(30)),
            ])),
            BackendKind::Hermes => {
                let run = self.run_id();
                self.server.enqueue(created(&run));
                self.server.enqueue(Reply::Sse(vec![
                    event(
                        &run,
                        0,
                        json!({ "event": "message.delta", "delta": "Looking" }),
                    ),
                    Step::Wait(Duration::from_secs(30)),
                ]));
            }
        }
    }

    /// A turn that ends in an error.
    fn fail(&self) {
        match self.kind {
            BackendKind::Codex | BackendKind::ClaudeCode | BackendKind::Acp => {
                unreachable!("this fake serves HTTP backends only")
            }
            BackendKind::OpenAi => self
                .server
                .enqueue(Reply::json(429, r#"{"error":{"message":"slow down"}}"#)),
            BackendKind::Hermes => {
                let run = self.run_id();
                self.server.enqueue(created(&run));
                self.server.enqueue(Reply::Sse(vec![event(
                    &run,
                    0,
                    json!({ "event": "run.failed", "error": "provider timed out", "completed": false }),
                )]));
            }
        }
    }

    /// A Hermes turn that asks for an approval and waits.
    fn ask(&self) {
        let run = self.run_id();
        self.server.enqueue(created(&run));
        self.server.enqueue(Reply::Sse(vec![
            event(
                &run,
                0,
                json!({
                    "event": "approval.request",
                    "prompt_id": "prm_1",
                    "execution_generation": 1,
                    "command": "make deploy",
                    "description": "deploy the build",
                    "choices": ["once", "deny"],
                }),
            ),
            Step::Wait(Duration::from_secs(30)),
        ]));
    }

    /// Waits until the server has taken `count` requests in all.
    async fn wait_requests(&self, count: usize) {
        for _ in 0..400 {
            if self.server.requests().len() >= count {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!(
            "the server only took {} requests",
            self.server.requests().len()
        );
    }

    /// How many requests a turn makes: a chat turn one, a Hermes run its start and its events.
    fn per_turn(&self) -> usize {
        match self.kind {
            BackendKind::Codex | BackendKind::ClaudeCode | BackendKind::Acp => {
                unreachable!("this fake serves HTTP backends only")
            }
            BackendKind::OpenAi => 1,
            BackendKind::Hermes => 2,
        }
    }

    /// The messages and identity each turn was sent with.
    fn sent(&self) -> Vec<serde_json::Value> {
        match self.kind {
            BackendKind::Codex | BackendKind::ClaudeCode | BackendKind::Acp => {
                unreachable!("this fake serves HTTP backends only")
            }
            BackendKind::OpenAi => bodies(&self.server, "/chat/completions"),
            BackendKind::Hermes => bodies(&self.server, "/v1/runs"),
        }
    }

    /// The text of the last message each turn sent.
    fn messages(&self) -> Vec<String> {
        self.sent()
            .iter()
            .map(|body| match self.kind {
                BackendKind::Codex | BackendKind::ClaudeCode | BackendKind::Acp => {
                    unreachable!("Codex has its own tests")
                }
                BackendKind::OpenAi => {
                    body["messages"].as_array().unwrap().last().unwrap()["content"]
                        .as_str()
                        .unwrap()
                        .to_owned()
                }
                BackendKind::Hermes => body["input"].as_str().unwrap().to_owned(),
            })
            .collect()
    }

    /// The instructions each turn was sent with.
    fn instructions(&self) -> Vec<String> {
        self.sent()
            .iter()
            .map(|body| match self.kind {
                BackendKind::Codex | BackendKind::ClaudeCode | BackendKind::Acp => {
                    unreachable!("Codex has its own tests")
                }
                BackendKind::OpenAi => body["messages"][0]["content"].as_str().unwrap().to_owned(),
                BackendKind::Hermes => body["instructions"].as_str().unwrap().to_owned(),
            })
            .collect()
    }
}

const REPLYING: &str = "This conversation was started by a schedule the person set up in \
    Mosspit, called \"Morning build check\". The person is now replying to it.";

/// The paragraph on a run's first turn, with the time it was due when it started late.
fn opening(rule: &str, now: &str, due: Option<&str>) -> String {
    let due = due
        .map(|due| format!(" It was due at {due}."))
        .unwrap_or_default();
    format!(
        "This message was sent by a schedule the person set up in Mosspit, called \
         \"Morning build check\". Its rule: {rule}. It is now {now}.{due} The person did not \
         type it just now and may not be at the screen, so make your reply complete on its own, \
         and ask a question only if you cannot go on without the answer. Each run of a schedule \
         starts a new conversation."
    )
}

/// What Fern is sent on a run's turn: its name, the default note on `day`, the run's
/// paragraph, then its instructions.
fn run_text(kind: BackendKind, instructions: &str, day: &str, paragraph: &str) -> String {
    let note = crate::situation::default_note(kind).replace("{date}", day);
    format!(
        "Your name is Fern.\n\n{note}\n\n{paragraph}\n\nInstructions from the person. They come \
         first where they differ from anything above:\n{instructions}"
    )
}

/// A bot named Fern on a fake backend of the given kind, with instructions "Be brief.".
async fn fern(rig: &Rig, fake: &Fake) -> BotView {
    match fake.kind {
        BackendKind::OpenAi => rig.chat_bot_with_instructions(&fake.server).await,
        BackendKind::Hermes => rig.hermes_bot_with_instructions(&fake.server).await,
        BackendKind::Codex | BackendKind::ClaudeCode | BackendKind::Acp => {
            unreachable!("schedules on Codex have their own tests")
        }
    }
}

const BOTH: [BackendKind; 2] = [BackendKind::OpenAi, BackendKind::Hermes];

// A run is a new conversation, sent with the bot as it is when the run comes due.

#[tokio::test]
async fn a_due_schedule_runs_in_a_new_conversation_with_the_bot_as_it_is_then() {
    for kind in BOTH {
        let rig = timed(Store::open_in_memory().unwrap(), "2026-06-10T08:00+10:00");
        let fake = Fake::start(kind).await;
        let bot = fern(&rig, &fake).await;
        let id = rig.make(&bot.id, daily(9, 0), CatchUp::RunLate);
        assert_eq!(
            rig.view(&id).next_due_ms,
            Some(ms("2026-06-10T09:00+10:00"))
        );
        assert_eq!(rig.run_state(&id), None);

        // The bot changes after the schedule was made.
        rig.engine
            .edit_bot(
                &bot.id,
                EditBot {
                    backend: None,
                    handle: String::new(),
                    name: "Fern".into(),
                    model: Some("new-model".into()),
                    role: String::new(),
                    instructions: "Be thorough.".into(),
                    look: String::new(),
                    codex: None,
                    agent: None,
                },
            )
            .unwrap();
        // Nothing runs before it is due.
        rig.set("2026-06-10T08:59+10:00");
        rig.pass().await;
        assert_eq!(rig.run_state(&id), None);

        fake.answer("The build is green.");
        rig.set("2026-06-10T09:00:10+10:00");
        rig.pass().await;
        rig.wait_run(&id, RunState::Done).await;

        assert_eq!(fake.messages(), [MESSAGE]);
        let opening = "This message was sent by a schedule the person set up in Mosspit, called \
            \"Morning build check\". Its rule: Every day at 09:00. It is now 09:00. The person did \
            not type it just now and may not be at the screen, so make your reply complete on its \
            own, and ask a question only if you cannot go on without the answer. Each run of a \
            schedule starts a new conversation.";
        assert_eq!(
            fake.instructions(),
            [run_text(
                kind,
                "Be thorough.",
                "Wednesday 10 June 2026",
                opening
            )]
        );
        if kind == BackendKind::OpenAi {
            assert_eq!(fake.sent()[0]["model"], "new-model");
        }
        // The run's conversation is its own: not the bot's current one, and not in its history.
        let run = rig.latest_session(&id);
        assert_ne!(run, bot.conversation);
        let history: Vec<SessionId> = rig
            .engine
            .conversations(&bot.id)
            .unwrap()
            .into_iter()
            .map(|c| c.id)
            .collect();
        assert_eq!(history, std::slice::from_ref(&bot.conversation));
        // Its row carries the bot's name and face with the schedule's name as its title.
        let row = rig.view(&id).row.unwrap();
        assert_eq!(
            (row.name.as_str(), row.title.as_str(), row.look.as_str()),
            ("Fern", "Morning build check", "Fern")
        );
        assert_eq!(rig.runs(&id), [(RunEnding::Finished, false, String::new())]);
        assert_eq!(
            rig.view(&id).next_due_ms,
            Some(ms("2026-06-11T09:00+10:00"))
        );
        // Opening it reads the result, and it can be followed up like any conversation.
        assert_eq!(
            rig.texts(&run),
            [
                format!("You: {MESSAGE}"),
                "Bot: The build is green.".to_owned(),
                "usage".to_owned()
            ]
        );
        assert_eq!(rig.run_state(&id), Some(RunState::Idle));
        fake.answer("Here is more.");
        rig.engine.send(&run, "Tell me more").await.unwrap();
        rig.wait_run(&id, RunState::Done).await;
        assert_eq!(fake.messages().last().unwrap(), "Tell me more");
        assert_eq!(
            fake.instructions().last().unwrap(),
            &run_text(kind, "Be thorough.", "Wednesday 10 June 2026", REPLYING)
        );
    }
}

// The next due time is saved before the run starts, so no occurrence runs twice.

#[tokio::test]
async fn a_restart_between_saving_the_next_due_time_and_starting_the_run_runs_it_once() {
    for kind in BOTH {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mosspit.db");
        let fake = Fake::start(kind).await;
        let first = timed(Store::open(&path).unwrap(), "2026-06-10T08:00+10:00");
        let bot = fern(&first, &fake).await;
        let late = first.make(&bot.id, daily(9, 0), CatchUp::RunLate);
        let skip = first.make_named(&bot.id, "Inbox sweep", daily(9, 0), CatchUp::Skip);

        // The pass claims both occurrences, saving their next due times, and Mosspit closes
        // before either run starts.
        first.set("2026-06-10T09:00:05+10:00");
        let now = first.at();
        for id in [&late, &skip] {
            assert!(first.engine.claim(id, now, false).await.unwrap().is_some());
        }
        assert_eq!(
            first.view(&late).next_due_ms,
            Some(ms("2026-06-11T09:00+10:00"))
        );
        drop(first);

        let second = timed(Store::open(&path).unwrap(), "2026-06-10T09:30+10:00");
        second.engine.recover().await.unwrap();
        fake.answer("Done late.");
        second.pass().await;
        second.wait_run(&late, RunState::Done).await;
        // Each occurrence happens once: late as its setting says, or recorded as missed.
        assert_eq!(
            second.runs(&late),
            [(RunEnding::Finished, true, String::new())]
        );
        assert_eq!(
            second.runs(&skip),
            [(RunEnding::Missed, false, String::new())]
        );
        second.pass().await;
        second.set("2026-06-10T12:00+10:00");
        second.pass().await;
        assert_eq!(second.runs(&late).len(), 1);
        assert_eq!(second.runs(&skip).len(), 1);
        assert_eq!(fake.messages(), [MESSAGE]);
    }
}

#[tokio::test]
async fn a_restart_after_the_run_s_conversation_was_made_sends_its_message_once() {
    for kind in BOTH {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mosspit.db");
        let fake = Fake::start(kind).await;
        let first = timed(Store::open(&path).unwrap(), "2026-06-10T08:00+10:00");
        let bot = fern(&first, &fake).await;
        let id = first.make(&bot.id, daily(9, 0), CatchUp::RunLate);
        first.set("2026-06-10T09:00:05+10:00");
        let (record, run) = first
            .engine
            .claim(&id, first.at(), false)
            .await
            .unwrap()
            .unwrap();
        let session = first.engine.open_run(&record, run).unwrap();
        drop(first);

        let second = timed(Store::open(&path).unwrap(), "2026-06-10T09:01+10:00");
        second.engine.recover().await.unwrap();
        fake.answer("Sent once.");
        second.pass().await;
        second.wait_run(&id, RunState::Done).await;
        assert_eq!(second.latest_session(&id), session);
        // A minute after its time is still on time.
        assert_eq!(
            second.runs(&id),
            [(RunEnding::Finished, false, String::new())]
        );
        second.pass().await;
        assert_eq!(fake.messages(), [MESSAGE]);
    }
}

#[tokio::test]
async fn a_restart_after_the_run_started_never_sends_it_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let fake = Fake::start(BackendKind::Hermes).await;
    let first = timed(Store::open(&path).unwrap(), "2026-06-10T08:00+10:00");
    let bot = fern(&first, &fake).await;
    let id = first.make(&bot.id, daily(9, 0), CatchUp::RunLate);
    fake.hang();
    first.set("2026-06-10T09:00:05+10:00");
    first.pass().await;
    first.wait_run(&id, RunState::Thinking).await;
    fake.wait_requests(2).await;
    drop(first);

    // Hermes replays the run after the restart, and the pass sends nothing new.
    let run = "run_0";
    fake.server.enqueue(Reply::Sse(vec![
        event(run, 0, json!({ "event": "message.delta", "delta": "Looking" })),
        event(
            run,
            1,
            json!({ "event": "run.completed", "output": "Looking", "completed": true, "interrupted": false }),
        ),
    ]));
    let second = timed(Store::open(&path).unwrap(), "2026-06-10T09:02+10:00");
    second.engine.recover().await.unwrap();
    second.pass().await;
    second.wait_run(&id, RunState::Done).await;
    assert_eq!(
        second.runs(&id),
        [(RunEnding::Finished, false, String::new())]
    );
    assert_eq!(fake.messages(), [MESSAGE]);
}

#[tokio::test]
async fn a_chat_run_cut_short_by_a_restart_ends_stuck_and_is_not_sent_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let fake = Fake::start(BackendKind::OpenAi).await;
    let first = timed(Store::open(&path).unwrap(), "2026-06-10T08:00+10:00");
    let bot = fern(&first, &fake).await;
    let id = first.make(&bot.id, daily(9, 0), CatchUp::RunLate);
    fake.hang();
    first.set("2026-06-10T09:00:05+10:00");
    first.pass().await;
    first.wait_run(&id, RunState::Thinking).await;
    fake.wait_requests(1).await;
    drop(first);

    let second = timed(Store::open(&path).unwrap(), "2026-06-10T09:02+10:00");
    second.engine.recover().await.unwrap();
    second.pass().await;
    assert_eq!(second.run_state(&id), Some(RunState::Error));
    assert_eq!(
        second.runs(&id),
        [(
            RunEnding::Stuck,
            false,
            "This turn was cut short because Mosspit closed while the bot was working.".into()
        )]
    );
    assert_eq!(fake.messages(), [MESSAGE]);
    assert!(second.moments().iter().any(|m| matches!(
        m,
        Moment::Stuck { schedule: Some(name), .. } if name == "Morning build check"
    )));
}

#[tokio::test]
async fn a_run_that_cannot_be_read_after_a_restart_ends_stuck() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let fake = Fake::start(BackendKind::OpenAi).await;
    let first = timed(Store::open(&path).unwrap(), "2026-06-10T08:00+10:00");
    let bot = fern(&first, &fake).await;
    let id = first.make(&bot.id, daily(9, 0), CatchUp::RunLate);
    fake.hang();
    first.set("2026-06-10T09:00:05+10:00");
    first.pass().await;
    first.wait_run(&id, RunState::Thinking).await;
    fake.wait_requests(1).await;
    drop(first);
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch("UPDATE events SET event = '{}'")
        .unwrap();

    let second = timed(Store::open(&path).unwrap(), "2026-06-10T09:02+10:00");
    second.engine.recover().await.unwrap();
    second.pass().await;
    assert_eq!(second.run_state(&id), Some(RunState::Error));
    assert_eq!(
        second.runs(&id),
        [(RunEnding::Stuck, false, error_detail(CUT_SHORT))]
    );
    assert_eq!(fake.messages(), [MESSAGE]);
}

/// Makes the database refuse some changes to the runs, until the trigger is dropped.
fn refuse(path: &std::path::Path, changes: &str) -> rusqlite::Connection {
    let conn = rusqlite::Connection::open(path).unwrap();
    conn.execute_batch(&format!(
        "CREATE TRIGGER refuse BEFORE UPDATE {changes}
         BEGIN SELECT RAISE(ABORT, 'refused'); END;"
    ))
    .unwrap();
    conn
}

#[tokio::test]
async fn a_left_over_run_that_fails_holds_up_no_other_and_is_tried_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let fake = Fake::start(BackendKind::OpenAi).await;
    let first = timed(Store::open(&path).unwrap(), "2026-06-10T08:00+10:00");
    let bot = fern(&first, &fake).await;
    let failing = first.make(&bot.id, daily(9, 0), CatchUp::RunLate);
    let other = first.make_named(&bot.id, "Inbox sweep", daily(9, 0), CatchUp::RunLate);
    let due = first.make_named(&bot.id, "Backup check", daily(9, 30), CatchUp::RunLate);
    first.set("2026-06-10T09:00:05+10:00");
    let (_, run) = first
        .engine
        .claim(&failing, first.at(), false)
        .await
        .unwrap()
        .unwrap();
    let claimed = first.engine.claim(&other, first.at(), false).await;
    assert!(claimed.unwrap().is_some());
    drop(first);

    let second = timed(Store::open(&path).unwrap(), "2026-06-10T09:30+10:00");
    second.engine.recover().await.unwrap();
    let database = refuse(&path, &format!("ON schedule_runs WHEN OLD.id = {run}"));
    fake.answer("Swept.");
    fake.answer("Backed up.");
    assert!(second.engine.schedule_pass().await.is_err());
    for id in [&other, &due] {
        second.wait_run(id, RunState::Done).await;
        assert_eq!(second.runs(id)[0].0, RunEnding::Finished);
    }
    assert_eq!(second.run_state(&failing), None);
    assert!(second.engine.schedule_pass().await.is_err());
    assert_eq!(fake.messages().len(), 2);

    // Once it can be settled it runs, late and only once.
    database.execute_batch("DROP TRIGGER refuse").unwrap();
    fake.answer("Built.");
    second.pass().await;
    second.wait_run(&failing, RunState::Done).await;
    second.pass().await;
    assert_eq!(
        second.runs(&failing),
        [(RunEnding::Finished, true, String::new())]
    );
    assert_eq!(second.runs(&other).len(), 1);
    assert_eq!(second.runs(&due).len(), 1);
    assert_eq!(fake.messages().len(), 3);
}

#[tokio::test]
async fn a_run_never_sent_is_recorded_once_the_record_can_be_saved() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let fake = Fake::start(BackendKind::OpenAi).await;
    let first = timed(Store::open(&path).unwrap(), "2026-06-10T08:00+10:00");
    let bot = fern(&first, &fake).await;
    let missed = first.make(&bot.id, daily(9, 0), CatchUp::Skip);
    let refused = first.make_named(&bot.id, "Inbox sweep", daily(9, 0), CatchUp::RunLate);
    first.set("2026-06-10T09:00:05+10:00");
    for id in [&missed, &refused] {
        let claimed = first.engine.claim(id, first.at(), false).await.unwrap();
        let (record, run) = claimed.unwrap();
        first.engine.open_run(&record, run).unwrap();
    }
    // The bot's backend is now one that takes no schedules, so its run is refused.
    let store = &first.engine.inner.store;
    let mut backend = store.backends().unwrap().remove(0);
    backend.kind = BackendKind::Acp;
    backend.agent = "antigravity".into();
    store.save_backend(&backend).unwrap();
    drop(first);

    let second = timed(Store::open(&path).unwrap(), "2026-06-10T09:10+10:00");
    second.engine.recover().await.unwrap();
    let database = refuse(
        &path,
        "OF kind, outcome ON schedule_runs WHEN NEW.kind = 'missed' OR NEW.outcome = 'stuck'",
    );
    assert!(second.engine.schedule_pass().await.is_err());
    database.execute_batch("DROP TRIGGER refuse").unwrap();
    second.pass().await;

    assert_eq!(second.runs(&missed)[0].0, RunEnding::Missed);
    let (ending, _, reason) = second.runs(&refused).remove(0);
    assert_eq!(ending, RunEnding::Stuck);
    assert!(reason.starts_with("Google Antigravity's terms"), "{reason}");
    assert!(fake.messages().is_empty());
}

/// A daily schedule for 09:00 whose run is claimed on time but can't start while the returned
/// connection's trigger is there. Nothing was left over when the app opened.
async fn failing_start(
    path: &std::path::Path,
    fake: &Fake,
    catch_up: CatchUp,
) -> (Timed, ScheduleId, rusqlite::Connection) {
    let rig = timed(Store::open(path).unwrap(), "2026-06-10T08:00+10:00");
    let bot = fern(&rig, fake).await;
    let id = rig.make(&bot.id, daily(9, 0), catch_up);
    rig.pass().await;
    let when = format!("NEW.kind = 'ran' AND NEW.schedule = '{id}'");
    let database = refuse(path, &format!("OF kind ON schedule_runs WHEN {when}"));
    rig.set("2026-06-10T09:00:05+10:00");
    (rig, id, database)
}

#[tokio::test]
async fn a_run_that_fails_to_start_runs_on_the_next_pass_and_is_not_late() {
    for catch_up in [CatchUp::RunLate, CatchUp::Skip] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mosspit.db");
        let fake = Fake::start(BackendKind::OpenAi).await;
        let (rig, id, database) = failing_start(&path, &fake, catch_up).await;
        let bot = rig.view(&id).bot;
        let other = rig.make_named(&bot, "Inbox sweep", daily(9, 1), CatchUp::Skip);
        rig.set("2026-06-10T09:01:10+10:00");

        // The one due after it starts in the same pass.
        fake.answer("Swept.");
        assert!(rig.engine.schedule_pass().await.is_err());
        rig.wait_run(&other, RunState::Done).await;
        assert_eq!(rig.run_state(&id), None);
        rig.engine.pause_schedule(&other).unwrap();

        database.execute_batch("DROP TRIGGER refuse").unwrap();
        fake.answer("Built.");
        rig.set("2026-06-10T09:01:40+10:00");
        rig.pass().await;
        rig.wait_run(&id, RunState::Done).await;
        rig.set("2026-06-10T09:02:10+10:00");
        rig.pass().await;
        assert_eq!(rig.runs(&id), [(RunEnding::Finished, false, String::new())]);
        assert_eq!(fake.messages().len(), 2);
    }
}

#[tokio::test]
async fn a_run_that_cannot_start_until_it_is_late_follows_the_rule_for_late_runs() {
    for (catch_up, ending, late, sent) in [
        (CatchUp::RunLate, RunEnding::Finished, true, 1),
        (CatchUp::Skip, RunEnding::Missed, false, 0),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mosspit.db");
        let fake = Fake::start(BackendKind::OpenAi).await;
        let (rig, id, database) = failing_start(&path, &fake, catch_up).await;
        assert!(rig.engine.schedule_pass().await.is_err());
        rig.set("2026-06-10T09:02+10:00");
        assert!(rig.engine.schedule_pass().await.is_err());

        database.execute_batch("DROP TRIGGER refuse").unwrap();
        if sent > 0 {
            fake.answer("Built.");
        }
        rig.set("2026-06-10T09:02:01+10:00");
        rig.pass().await;
        if sent > 0 {
            rig.wait_run(&id, RunState::Done).await;
        }
        rig.pass().await;
        assert_eq!(rig.runs(&id), [(ending, late, String::new())]);
        assert_eq!(fake.messages().len(), sent);
    }
}

#[tokio::test]
async fn a_run_that_keeps_failing_to_start_is_logged_once_when_it_does() {
    let (events, _guard) = crate::log::capture::start();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let fake = Fake::start(BackendKind::OpenAi).await;
    let (rig, id, database) = failing_start(&path, &fake, CatchUp::RunLate).await;
    let logged = || -> Vec<String> {
        let all = events.all();
        let about = all
            .iter()
            .filter(|captured| captured.field("schedule") == Some(id.as_str()));
        about.map(|captured| captured.event.clone()).collect()
    };
    let moments = rig.moments().len();

    for at in ["09:00:05", "09:00:35", "09:05:00", "09:05:30"] {
        rig.set(&format!("2026-06-10T{at}+10:00"));
        assert!(rig.engine.schedule_pass().await.is_err());
    }
    assert_eq!(logged(), Vec::<String>::new());
    assert_eq!(rig.moments().len(), moments);

    database.execute_batch("DROP TRIGGER refuse").unwrap();
    fake.answer("Built.");
    rig.pass().await;
    rig.wait_run(&id, RunState::Done).await;
    rig.pass().await;
    assert_eq!(logged(), ["run_started_late"]);
    assert_eq!(fake.messages(), [MESSAGE]);
}

// A Run now that fails to start is over, since the person saw the error and may press it again.

#[tokio::test]
async fn a_run_now_that_fails_to_start_never_starts_by_itself() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let fake = Fake::start(BackendKind::OpenAi).await;
    let first = timed(Store::open(&path).unwrap(), "2026-06-10T08:00+10:00");
    let bot = fern(&first, &fake).await;
    let id = first.make(&bot.id, daily(9, 0), CatchUp::Skip);
    first.pass().await;

    let database = refuse(&path, "OF kind ON schedule_runs WHEN NEW.kind = 'ran'");
    assert!(first.engine.run_schedule_now(&id).await.is_err());
    database.execute_batch("DROP TRIGGER refuse").unwrap();
    let skipped = (RunEnding::Skipped, false, NOT_STARTED.to_owned());
    assert_eq!(first.runs(&id), std::slice::from_ref(&skipped));
    let view = first.view(&id);
    assert_eq!((view.failures, view.last_ran_ms), (0, None));

    // Pressed again, it runs once.
    fake.answer("Built.");
    first.engine.run_schedule_now(&id).await.unwrap();
    first.wait_run(&id, RunState::Done).await;
    drop(first);
    let second = timed(Store::open(&path).unwrap(), "2026-06-10T08:10+10:00");
    second.engine.recover().await.unwrap();
    second.pass().await;
    assert_eq!(
        second.runs(&id),
        [(RunEnding::Finished, false, String::new()), skipped]
    );
    assert_eq!(fake.messages(), [MESSAGE]);
}

#[tokio::test]
async fn a_failed_run_now_that_cannot_be_recorded_at_first_still_never_starts() {
    // One fails before its conversation is made, the other before its message is sent.
    for changes in [
        "ON schedule_runs",
        "OF kind, outcome ON schedule_runs WHEN OLD.kind = 'ran'",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mosspit.db");
        let fake = Fake::start(BackendKind::OpenAi).await;
        let rig = timed(Store::open(&path).unwrap(), "2026-06-10T08:00+10:00");
        let bot = fern(&rig, &fake).await;
        let id = rig.make(&bot.id, daily(9, 0), CatchUp::RunLate);
        rig.pass().await;
        let store = &rig.engine.inner.store;
        let takes_schedules = store.backends().unwrap().remove(0);
        let mut takes_none = takes_schedules.clone();
        takes_none.kind = BackendKind::Acp;
        takes_none.agent = "antigravity".into();
        store.save_backend(&takes_none).unwrap();

        let database = refuse(&path, changes);
        assert!(rig.engine.run_schedule_now(&id).await.is_err());
        store.save_backend(&takes_schedules).unwrap();
        assert!(rig.engine.schedule_pass().await.is_err());

        database.execute_batch("DROP TRIGGER refuse").unwrap();
        rig.pass().await;
        assert_eq!(
            rig.runs(&id),
            [(RunEnding::Skipped, false, NOT_STARTED.to_owned())]
        );
        assert_eq!(rig.view(&id).failures, 0);
        assert!(store.run_sessions(&id).unwrap().is_empty());
        assert!(fake.messages().is_empty());
    }
}

// A schedule that comes due while Mosspit quits is left as if Mosspit had already closed.

#[tokio::test]
async fn a_schedule_that_comes_due_while_mosspit_quits_is_left_for_the_next_launch() {
    for (catch_up, ending, late, sent) in [
        (CatchUp::RunLate, RunEnding::Finished, true, 1),
        (CatchUp::Skip, RunEnding::Missed, false, 0),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mosspit.db");
        let fake = Fake::start(BackendKind::OpenAi).await;
        let first = timed(Store::open(&path).unwrap(), "2026-06-10T08:00+10:00");
        let bot = fern(&first, &fake).await;
        let id = first.make(&bot.id, daily(9, 0), catch_up);
        first.pass().await;
        let moments = first.moments().len();
        first.engine.shutdown().await;
        first.set("2026-06-10T09:00:05+10:00");
        first.pass().await;
        assert!(first.runs(&id).is_empty());
        let view = first.view(&id);
        assert_eq!(view.next_due_ms, Some(ms("2026-06-10T09:00+10:00")));
        assert_eq!((view.failures, view.paused), (0, false));
        assert_eq!(first.moments().len(), moments);
        drop(first);

        let second = timed(Store::open(&path).unwrap(), "2026-06-10T09:10+10:00");
        second.engine.recover().await.unwrap();
        if sent > 0 {
            fake.answer("Built.");
        }
        second.pass().await;
        if sent > 0 {
            second.wait_run(&id, RunState::Done).await;
        }
        assert_eq!(second.runs(&id), [(ending, late, String::new())]);
        assert_eq!(fake.messages().len(), sent);
    }
}

#[tokio::test]
async fn a_schedule_waiting_its_turn_when_mosspit_quits_is_not_claimed() {
    let rig = timed_with(
        Store::open_in_memory().unwrap(),
        "2026-06-10T08:00+10:00",
        Duration::from_millis(500),
        false,
    );
    let fake = Fake::start(BackendKind::OpenAi).await;
    let bot = fern(&rig, &fake).await;
    rig.make(&bot.id, daily(9, 0), CatchUp::RunLate);
    let second = rig.make_named(&bot.id, "Inbox sweep", daily(9, 0), CatchUp::RunLate);
    fake.answer("Built.");
    rig.set("2026-06-10T09:00:05+10:00");
    let engine = rig.engine.clone();
    let pass = tokio::spawn(async move { engine.schedule_pass().await });
    fake.wait_requests(1).await;
    rig.engine.shutdown().await;
    pass.await.unwrap().unwrap();
    assert!(rig.runs(&second).is_empty());
    assert_eq!(
        rig.view(&second).next_due_ms,
        Some(ms("2026-06-10T09:00+10:00"))
    );
    assert_eq!(fake.messages().len(), 1);
}

#[tokio::test]
async fn a_run_refused_because_mosspit_quits_is_not_counted_as_stuck() {
    let rig = timed(Store::open_in_memory().unwrap(), "2026-06-10T08:00+10:00");
    let fake = Fake::start(BackendKind::OpenAi).await;
    let bot = fern(&rig, &fake).await;
    let id = rig.make(&bot.id, daily(9, 0), CatchUp::RunLate);
    rig.engine.shutdown().await;
    let refused = rig.engine.run_schedule_now(&id).await.unwrap_err();
    assert_eq!(refused.to_string(), CLOSING);
    assert_eq!(rig.view(&id).failures, 0);
    assert_eq!(
        rig.runs(&id),
        [(RunEnding::Skipped, false, NOT_STARTED.to_owned())]
    );
    assert!(fake.messages().is_empty());
}

#[tokio::test]
async fn a_schedule_that_pauses_itself_as_mosspit_quits_does_so_quietly() {
    let rig = timed(Store::open_in_memory().unwrap(), "2026-06-10T08:00+10:00");
    let fake = Fake::start(BackendKind::OpenAi).await;
    let bot = fern(&rig, &fake).await;
    let id = rig.make(&bot.id, daily(9, 0), CatchUp::RunLate);
    for _ in 1..FAILURES_TO_PAUSE {
        fake.fail();
        rig.engine.run_schedule_now(&id).await.unwrap();
        rig.wait_run(&id, RunState::Error).await;
        // Opened, so the next run's state is its own.
        rig.engine.open(&rig.latest_session(&id)).unwrap();
    }
    let told = || {
        let failed = |moment: &Moment| {
            matches!(moment, Moment::Stuck { .. } | Moment::SchedulePaused { .. })
        };
        rig.moments().iter().filter(|moment| failed(moment)).count()
    };
    let before = told();
    rig.engine.run_schedule_now(&id).await.unwrap();
    rig.engine.shutdown().await;
    rig.wait_run(&id, RunState::Error).await;
    assert!(rig.view(&id).paused);
    assert_eq!(told(), before);
}

// An occurrence is skipped while the last run is still going.

#[tokio::test]
async fn an_occurrence_is_skipped_while_the_last_run_is_still_working_or_waiting() {
    for kind in BOTH {
        let rig = timed(Store::open_in_memory().unwrap(), "2026-06-10T08:00+10:00");
        let fake = Fake::start(kind).await;
        let bot = fern(&rig, &fake).await;
        let id = rig.make(&bot.id, every(5), CatchUp::RunLate);
        let waits = kind == BackendKind::Hermes;
        if waits {
            fake.ask();
        } else {
            fake.hang();
        }
        rig.set("2026-06-10T08:05+10:00");
        rig.pass().await;
        let state = if waits {
            RunState::Waiting
        } else {
            RunState::Thinking
        };
        rig.wait_run(&id, state).await;
        fake.wait_requests(fake.per_turn()).await;

        rig.set("2026-06-10T08:10+10:00");
        rig.pass().await;
        let ending = if waits {
            RunEnding::Waiting
        } else {
            RunEnding::Working
        };
        assert_eq!(
            rig.runs(&id),
            [
                (RunEnding::Skipped, false, STILL_GOING.into()),
                (ending, false, String::new())
            ]
        );
        assert_eq!(
            rig.view(&id).next_due_ms,
            Some(ms("2026-06-10T08:15+10:00"))
        );
        assert_eq!(fake.messages().len(), 1);
    }
}

// Runs don't wait for or disturb the bot's open conversation, and run alongside each other.

#[tokio::test]
async fn runs_leave_the_bot_s_conversation_alone_and_two_schedules_of_one_bot_run_at_once() {
    for kind in BOTH {
        let rig = timed(Store::open_in_memory().unwrap(), "2026-06-10T08:00+10:00");
        let fake = Fake::start(kind).await;
        let bot = fern(&rig, &fake).await;
        let first = rig.make(&bot.id, daily(9, 0), CatchUp::RunLate);
        let second = rig.make_named(&bot.id, "Inbox sweep", daily(9, 0), CatchUp::RunLate);

        // The bot is busy in its own conversation.
        fake.hang();
        rig.engine
            .send(&bot.conversation, "Long job")
            .await
            .unwrap();
        rig.wait_for(&bot.conversation, RunState::Thinking).await;

        fake.hang();
        fake.hang();
        rig.set("2026-06-10T09:00+10:00");
        rig.pass().await;
        rig.wait_run(&first, RunState::Thinking).await;
        rig.wait_run(&second, RunState::Thinking).await;
        fake.wait_requests(3 * fake.per_turn()).await;
        assert_eq!(rig.state(&bot.conversation), RunState::Thinking);
        assert_ne!(rig.latest_session(&first), rig.latest_session(&second));
        assert_eq!(
            rig.engine.bot_view_of(&bot.id).unwrap().conversation,
            bot.conversation
        );
        assert_eq!(fake.messages().len(), 3);
    }
}

// After a gap each schedule catches up once or records one missed, and the next due
// time is the first one after now.

#[tokio::test]
async fn after_a_gap_each_schedule_runs_once_late_or_records_one_missed() {
    for kind in BOTH {
        let rig = timed(Store::open_in_memory().unwrap(), "2026-06-10T08:00+10:00");
        let fake = Fake::start(kind).await;
        let bot = fern(&rig, &fake).await;
        let late = rig.make(&bot.id, daily(9, 0), CatchUp::RunLate);
        let skip = rig.make_named(&bot.id, "Inbox sweep", every(30), CatchUp::Skip);

        // Three days pass without Mosspit running, or with the computer asleep.
        rig.set("2026-06-13T12:10+10:00");
        fake.answer("Caught up.");
        rig.pass().await;
        rig.wait_run(&late, RunState::Done).await;
        assert_eq!(
            rig.runs(&late),
            [(RunEnding::Finished, true, String::new())]
        );
        assert_eq!(rig.runs(&skip), [(RunEnding::Missed, false, String::new())]);
        let first = rig.engine.schedule_runs(&late, 1).unwrap().runs.remove(0);
        assert_eq!(first.due_ms, ms("2026-06-10T09:00+10:00"));
        // Missed occurrences never queue up.
        assert_eq!(
            rig.view(&late).next_due_ms,
            Some(ms("2026-06-14T09:00+10:00"))
        );
        assert_eq!(
            rig.view(&skip).next_due_ms,
            Some(ms("2026-06-13T12:30+10:00"))
        );
        rig.pass().await;
        assert_eq!(rig.runs(&late).len(), 1);
        assert_eq!(rig.runs(&skip).len(), 1);
        assert_eq!(fake.messages().len(), 1);

        // A run on time is not late.
        fake.answer("On time.");
        rig.set("2026-06-13T12:30:20+10:00");
        rig.pass().await;
        rig.wait_run(&skip, RunState::Done).await;
        assert_eq!(
            rig.runs(&skip)[0],
            (RunEnding::Finished, false, String::new())
        );
    }
}

// Three stuck runs in a row pause the schedule.

#[tokio::test]
async fn three_stuck_runs_in_a_row_pause_the_schedule_and_only_finishing_resets_the_count() {
    for kind in BOTH {
        let rig = timed(Store::open_in_memory().unwrap(), "2026-06-10T08:00+10:00");
        let fake = Fake::start(kind).await;
        let bot = fern(&rig, &fake).await;
        let id = rig.make(&bot.id, daily(9, 0), CatchUp::Skip);
        let run_now = async |rig: &Timed, state: RunState| {
            rig.engine.run_schedule_now(&id).await.unwrap();
            rig.wait_run(&id, state).await;
            // Opened, so the next run's state is its own.
            rig.engine.open(&rig.latest_session(&id)).unwrap();
        };

        fake.fail();
        run_now(&rig, RunState::Error).await;
        fake.fail();
        run_now(&rig, RunState::Error).await;
        assert_eq!(rig.view(&id).failures, 2);
        fake.answer("Fine this time.");
        run_now(&rig, RunState::Done).await;
        assert_eq!(rig.view(&id).failures, 0);

        fake.fail();
        run_now(&rig, RunState::Error).await;
        fake.fail();
        run_now(&rig, RunState::Error).await;
        // A stopped run neither counts nor resets, and neither does a missed one.
        match kind {
            BackendKind::Codex | BackendKind::ClaudeCode | BackendKind::Acp => {
                unreachable!("Codex has its own tests")
            }
            BackendKind::OpenAi => {
                fake.hang();
                rig.engine.run_schedule_now(&id).await.unwrap();
                rig.wait_run(&id, RunState::Thinking).await;
                rig.engine.stop(&rig.latest_session(&id)).await.unwrap();
                rig.wait_run(&id, RunState::Idle).await;
            }
            BackendKind::Hermes => {
                let run = fake.run_id();
                fake.server.enqueue(created(&run));
                fake.server.enqueue(Reply::Sse(vec![
                    event(&run, 0, json!({ "event": "message.delta", "delta": "Half" })),
                    event(&run, 1, json!({ "event": "run.cancelled", "completed": false, "interrupted": true })),
                ]));
                rig.engine.run_schedule_now(&id).await.unwrap();
                rig.wait_run(&id, RunState::Idle).await;
            }
        }
        rig.set("2026-06-12T12:00+10:00");
        rig.pass().await;
        assert_eq!(rig.runs(&id)[0].0, RunEnding::Missed);
        assert_eq!(rig.runs(&id)[1].0, RunEnding::Stopped);
        assert_eq!(rig.view(&id).failures, 2);
        assert!(!rig.view(&id).paused);

        fake.fail();
        rig.engine.run_schedule_now(&id).await.unwrap();
        rig.wait_run(&id, RunState::Error).await;
        let view = rig.view(&id);
        assert!(view.paused);
        assert_eq!(view.failures, FAILURES_TO_PAUSE);
        // The reason kept is what the last run got stuck on.
        let last = rig.runs(&id).remove(0);
        assert_eq!(last.0, RunEnding::Stuck);
        assert!(!last.2.is_empty());
        assert_eq!(view.pause_reason, Some(last.2));
        assert_eq!(view.next_due_ms, None);
        let paused: Vec<Moment> = rig
            .moments()
            .into_iter()
            .filter(|m| matches!(m, Moment::SchedulePaused { .. }))
            .collect();
        assert_eq!(
            paused,
            [Moment::SchedulePaused {
                bot: BotId::new(rig.latest_session(&id).as_str()),
                schedule: "Morning build check".into(),
                failures: 3,
            }]
        );
        // Paused, nothing more runs.
        rig.set("2026-06-15T09:00+10:00");
        rig.pass().await;
        assert_eq!(rig.runs(&id).len(), 8);
    }
}

// A once runs once and is then done; a missed once follows its setting.

#[tokio::test]
async fn a_once_runs_once_and_a_missed_once_follows_its_setting() {
    for kind in BOTH {
        let rig = timed(Store::open_in_memory().unwrap(), "2026-12-01T08:00+11:00");
        let fake = Fake::start(kind).await;
        let bot = fern(&rig, &fake).await;
        let on = |day| Repeat::Once {
            on: Day {
                year: 2026,
                month: 12,
                day,
            },
            at: TimeOfDay {
                hour: 14,
                minute: 0,
            },
        };
        let once = rig.make(&bot.id, on(3), CatchUp::Skip);
        let missed = rig.make_named(&bot.id, "Missed once", on(2), CatchUp::Skip);
        let caught = rig.make_named(&bot.id, "Caught once", on(2), CatchUp::RunLate);

        // Mosspit was closed when two of them came due.
        rig.set("2026-12-03T09:00+11:00");
        fake.answer("Caught up.");
        rig.pass().await;
        rig.wait_run(&caught, RunState::Done).await;
        assert_eq!(
            rig.runs(&missed),
            [(RunEnding::Missed, false, String::new())]
        );
        assert_eq!(
            rig.runs(&caught),
            [(RunEnding::Finished, true, String::new())]
        );
        for id in [&missed, &caught] {
            assert!(rig.view(id).done);
            assert_eq!(rig.view(id).next_due_ms, None);
        }

        fake.answer("Reminder sent.");
        rig.set("2026-12-03T14:00:05+11:00");
        rig.pass().await;
        rig.wait_run(&once, RunState::Done).await;
        assert!(rig.view(&once).done);
        rig.set("2027-12-03T14:00:05+11:00");
        rig.pass().await;
        assert_eq!(rig.runs(&once).len(), 1);
        assert_eq!(fake.messages().len(), 2);
        // A time that has passed can't be chosen.
        let refused = rig
            .engine
            .new_schedule(draft(&bot.id, "Too late", on(1), CatchUp::Skip))
            .unwrap_err();
        assert_eq!(refused.to_string(), "Choose a time that hasn't passed yet.");
    }
}

// Times follow the system's zone, read each time.

#[tokio::test]
async fn a_schedule_follows_the_person_when_the_zone_changes() {
    let rig = timed(Store::open_in_memory().unwrap(), "2026-06-10T07:00+10:00");
    let fake = Fake::start(BackendKind::OpenAi).await;
    let bot = fern(&rig, &fake).await;
    let id = rig.make(&bot.id, daily(9, 0), CatchUp::RunLate);
    assert_eq!(
        rig.view(&id).next_due_ms,
        Some(ms("2026-06-10T09:00+10:00"))
    );

    *lock(&rig.zone) = "America/New_York".into();
    assert_eq!(
        rig.view(&id).next_due_ms,
        Some(ms("2026-06-10T09:00-04:00"))
    );
    // Melbourne's nine o'clock does not count once the zone has moved.
    rig.set("2026-06-10T09:00+10:00");
    rig.pass().await;
    assert!(rig.runs(&id).is_empty());
    fake.answer("Morning in New York.");
    rig.set("2026-06-10T09:00:10-04:00");
    rig.pass().await;
    rig.wait_run(&id, RunState::Done).await;
    assert_eq!(rig.runs(&id), [(RunEnding::Finished, false, String::new())]);
}

// Every few minutes counts from when it was saved or resumed.

#[tokio::test]
async fn every_few_minutes_counts_from_when_it_was_saved_or_resumed() {
    let rig = timed(Store::open_in_memory().unwrap(), "2026-06-10T08:03+10:00");
    let fake = Fake::start(BackendKind::OpenAi).await;
    let bot = fern(&rig, &fake).await;
    let id = rig.make(&bot.id, every(30), CatchUp::RunLate);
    assert_eq!(
        rig.view(&id).next_due_ms,
        Some(ms("2026-06-10T08:33+10:00"))
    );
    rig.engine.pause_schedule(&id).unwrap();
    rig.set("2026-06-10T08:20+10:00");
    rig.engine.resume_schedule(&id).unwrap();
    assert_eq!(
        rig.view(&id).next_due_ms,
        Some(ms("2026-06-10T08:50+10:00"))
    );
    rig.set("2026-06-10T08:25+10:00");
    rig.engine
        .edit_schedule(&id, draft(&bot.id, "Sweep", every(10), CatchUp::RunLate))
        .unwrap();
    assert_eq!(
        rig.view(&id).next_due_ms,
        Some(ms("2026-06-10T08:35+10:00"))
    );
    // Every few hours counts from midnight instead.
    rig.engine
        .edit_schedule(
            &id,
            draft(
                &bot.id,
                "Sweep",
                Repeat::Hours {
                    every: 6,
                    minute: 5,
                },
                CatchUp::RunLate,
            ),
        )
        .unwrap();
    assert_eq!(
        rig.view(&id).next_due_ms,
        Some(ms("2026-06-10T12:05+10:00"))
    );
}

// Schedules due together start a gap apart.

#[tokio::test]
async fn schedules_due_together_start_one_gap_apart_in_order() {
    let gap = Duration::from_millis(60);
    let rig = timed_with(
        Store::open_in_memory().unwrap(),
        "2026-06-10T08:00+10:00",
        gap,
        true,
    );
    let fake = Fake::start(BackendKind::OpenAi).await;
    let bot = fern(&rig, &fake).await;
    let ids: Vec<ScheduleId> = ["First", "Second", "Third"]
        .into_iter()
        .map(|name| rig.make_named(&bot.id, name, daily(9, 0), CatchUp::RunLate))
        .collect();
    for _ in &ids {
        fake.answer("Done.");
    }
    rig.set("2026-06-10T09:00+10:00");
    rig.pass().await;
    let started: Vec<i64> = ids
        .iter()
        .map(|id| rig.engine.inner.store.run_sessions(id).unwrap()[0].created_at_ms)
        .collect();
    for pair in started.windows(2) {
        assert!(
            pair[1] - pair[0] >= 60,
            "runs started {} ms apart",
            pair[1] - pair[0]
        );
    }
}

// Run now starts at once, leaves the next due time, and is refused while a run is going.

#[tokio::test]
async fn run_now_starts_at_once_without_moving_the_next_due_time() {
    for kind in BOTH {
        let rig = timed(Store::open_in_memory().unwrap(), "2026-06-10T08:00+10:00");
        let fake = Fake::start(kind).await;
        let bot = fern(&rig, &fake).await;
        let id = rig.make(&bot.id, daily(9, 0), CatchUp::RunLate);
        fake.hang();
        rig.engine.run_schedule_now(&id).await.unwrap();
        rig.wait_run(&id, RunState::Thinking).await;
        fake.wait_requests(fake.per_turn()).await;
        assert_eq!(
            rig.view(&id).next_due_ms,
            Some(ms("2026-06-10T09:00+10:00"))
        );
        let refused = rig.engine.run_schedule_now(&id).await.unwrap_err();
        assert_eq!(
            refused.to_string(),
            "The last run of Morning build check is still going. Run it again once it finishes."
        );
        let run = rig.engine.schedule_runs(&id, 1).unwrap().runs.remove(0);
        assert!(run.manual);
        assert_eq!(run.ending, RunEnding::Working);
        assert_eq!(fake.messages().len(), 1);
    }
}

// Pausing leaves a run alone; resuming counts from now.

#[tokio::test]
async fn pausing_leaves_a_running_run_alone_and_stops_future_ones() {
    for kind in BOTH {
        let rig = timed(Store::open_in_memory().unwrap(), "2026-06-10T08:00+10:00");
        let fake = Fake::start(kind).await;
        let bot = fern(&rig, &fake).await;
        let id = rig.make(&bot.id, every(5), CatchUp::RunLate);
        let session = match kind {
            BackendKind::Codex | BackendKind::ClaudeCode | BackendKind::Acp => {
                unreachable!("Codex has its own tests")
            }
            BackendKind::OpenAi => {
                fake.server.enqueue(Reply::Sse(vec![
                    Step::data(r#"{"choices":[{"delta":{"content":"Still "}}]}"#),
                    Step::Wait(Duration::from_millis(150)),
                    Step::data(
                        r#"{"choices":[{"delta":{"content":"here"},"finish_reason":"stop"}]}"#,
                    ),
                    Step::done(),
                ]));
                rig.set("2026-06-10T08:05+10:00");
                rig.pass().await;
                rig.latest_session(&id)
            }
            BackendKind::Hermes => {
                let run = fake.run_id();
                fake.server.enqueue(created(&run));
                fake.server.enqueue(Reply::Sse(vec![
                    event(&run, 0, json!({ "event": "message.delta", "delta": "Still here" })),
                    Step::Wait(Duration::from_millis(150)),
                    event(&run, 1, json!({ "event": "run.completed", "output": "Still here", "completed": true, "interrupted": false })),
                ]));
                rig.set("2026-06-10T08:05+10:00");
                rig.pass().await;
                rig.latest_session(&id)
            }
        };
        rig.engine.pause_schedule(&id).unwrap();
        assert!(rig.view(&id).paused);
        assert_eq!(rig.view(&id).next_due_ms, None);
        rig.wait_run(&id, RunState::Done).await;
        assert_eq!(rig.texts(&session)[1], "Bot: Still here");

        rig.set("2026-06-10T08:30+10:00");
        rig.pass().await;
        assert_eq!(rig.runs(&id).len(), 1);
        rig.engine.resume_schedule(&id).unwrap();
        assert_eq!(
            rig.view(&id).next_due_ms,
            Some(ms("2026-06-10T08:35+10:00"))
        );
        rig.pass().await;
        assert_eq!(rig.runs(&id).len(), 1);
    }
}

// Editing changes future runs only; deleting stops and removes; a deleted bot takes its
// schedules with it.

#[tokio::test]
async fn editing_changes_only_future_runs_and_deleting_stops_the_run_and_removes_it() {
    for kind in BOTH {
        let rig = timed(Store::open_in_memory().unwrap(), "2026-06-10T08:00+10:00");
        let fake = Fake::start(kind).await;
        let bot = fern(&rig, &fake).await;
        let id = rig.make(&bot.id, every(5), CatchUp::RunLate);
        fake.answer("First.");
        rig.set("2026-06-10T08:05+10:00");
        rig.pass().await;
        rig.wait_run(&id, RunState::Done).await;
        let first = rig.latest_session(&id);

        let mut changed = draft(&bot.id, "Evening check", every(5), CatchUp::RunLate);
        changed.message = "Check it again.".into();
        rig.engine.edit_schedule(&id, changed).unwrap();
        // The run already made keeps what it was sent.
        assert_eq!(rig.texts(&first)[0], format!("You: {MESSAGE}"));
        fake.hang();
        rig.set("2026-06-10T08:10+10:00");
        rig.pass().await;
        rig.wait_run(&id, RunState::Thinking).await;
        fake.wait_requests(2 * fake.per_turn()).await;
        assert_eq!(fake.messages(), [MESSAGE, "Check it again."]);
        assert_eq!(rig.view(&id).row.unwrap().title, "Evening check");

        let running = rig.latest_session(&id);
        if kind == BackendKind::Hermes {
            fake.server
                .enqueue(Reply::json(200, r#"{"status":"stopping"}"#));
        }
        rig.engine.delete_schedule(&id).await.unwrap();
        assert!(rig.engine.schedules().unwrap().is_empty());
        assert!(rig.engine.inner.store.session(&running).unwrap().is_none());
        assert!(rig.engine.inner.store.session(&first).unwrap().is_none());
        assert!(!lock(&rig.engine.inner.live).contains_key(&running));
        assert!(rig.moments().contains(&Moment::BotDeleted {
            bot: BotId::new(running.as_str())
        }));
        if kind == BackendKind::Hermes {
            assert!(
                fake.server
                    .requests()
                    .iter()
                    .any(|r| r.path.ends_with("/stop"))
            );
        }
        // The spend of the deleted runs still counts.
        assert!(
            !rig.engine
                .inner
                .store
                .usage_for_bot(&bot.id)
                .unwrap()
                .is_empty()
        );
    }
}

#[tokio::test]
async fn a_run_keeps_the_name_and_face_of_the_bot_that_ran_it() {
    let rig = timed(Store::open_in_memory().unwrap(), "2026-06-10T08:00+10:00");
    let fake = Fake::start(BackendKind::OpenAi).await;
    let fern = fern(&rig, &fake).await;
    let moss = rig
        .engine
        .new_bot(NewBot {
            handle: String::new(),
            backend: fern.backend.clone(),
            name: "Moss".into(),
            model: Some("test-model".into()),
            density: Density::Desk,
            role: String::new(),
            instructions: String::new(),
            look: String::new(),
            codex: None,
            agent: None,
            group: None,
        })
        .unwrap();
    let id = rig.make(&fern.id, every(5), CatchUp::RunLate);
    fake.answer("First.");
    rig.set("2026-06-10T08:05+10:00");
    rig.pass().await;
    rig.wait_run(&id, RunState::Done).await;

    let moved = draft(&moss.id, "Build check", every(5), CatchUp::RunLate);
    let view = rig.engine.edit_schedule(&id, moved).unwrap();

    assert_eq!(
        (view.bot_name.as_str(), view.look.as_str()),
        ("Moss", "Moss")
    );
    let row = view.row.unwrap();
    assert_eq!((row.name, row.look), (fern.name, fern.look));
}

#[tokio::test]
async fn deleting_a_bot_or_its_backend_removes_its_schedules() {
    let rig = timed(Store::open_in_memory().unwrap(), "2026-06-10T08:00+10:00");
    let fake = Fake::start(BackendKind::OpenAi).await;
    let bot = fern(&rig, &fake).await;
    let id = rig.make(&bot.id, daily(9, 0), CatchUp::RunLate);
    fake.answer("Done.");
    rig.engine.run_schedule_now(&id).await.unwrap();
    rig.wait_run(&id, RunState::Done).await;
    let run = rig.latest_session(&id);

    rig.engine.delete_bot(&bot.id).await.unwrap();
    assert!(rig.engine.schedules().unwrap().is_empty());
    assert!(rig.engine.inner.store.session(&run).unwrap().is_none());
    assert!(rig.moments().contains(&Moment::BotDeleted {
        bot: BotId::new(run.as_str())
    }));
    rig.engine.remove_backend(&bot.backend).await.unwrap();
    rig.set("2026-06-11T09:00+10:00");
    rig.pass().await;
}

/// The schedule was Fern's before it was Reed's, so Fern ran some of its runs.
#[tokio::test]
async fn deleting_a_bot_takes_the_runs_another_bot_made_for_its_schedule() {
    let rig = timed(Store::open_in_memory().unwrap(), "2026-06-10T08:00+10:00");
    let fake = Fake::start(BackendKind::Hermes).await;
    let bot = fern(&rig, &fake).await;
    let reed = rig
        .engine
        .new_bot(NewBot {
            handle: String::new(),
            backend: bot.backend.clone(),
            name: "Reed".into(),
            model: None,
            density: Density::Desk,
            role: String::new(),
            instructions: String::new(),
            look: String::new(),
            codex: None,
            agent: None,
            group: None,
        })
        .unwrap();
    let id = rig.make(&bot.id, daily(9, 0), CatchUp::RunLate);
    fake.answer("Done.");
    rig.engine.run_schedule_now(&id).await.unwrap();
    rig.wait_run(&id, RunState::Done).await;
    fake.hang();
    rig.engine.run_schedule_now(&id).await.unwrap();
    let running = rig.latest_session(&id);
    rig.wait_for_text(&running, "Bot: Looking").await;
    let changed = draft(
        &reed.id,
        "Morning build check",
        daily(9, 0),
        CatchUp::RunLate,
    );
    rig.engine.edit_schedule(&id, changed).unwrap();
    let store = &rig.engine.inner.store;
    let spent = store.usage_for_bot(&bot.id).unwrap();
    assert_eq!(spent.len(), 1);

    fake.server
        .enqueue(Reply::json(200, r#"{"status":"stopping"}"#));
    rig.engine.delete_bot(&reed.id).await.unwrap();
    assert!(rig.engine.schedules().unwrap().is_empty());
    assert!(store.run_sessions(&id).unwrap().is_empty());
    assert!(!lock(&rig.engine.inner.live).contains_key(&running));
    let requests = fake.server.requests();
    assert!(requests.iter().any(|r| r.path.ends_with("/stop")));
    assert!(rig.moments().contains(&Moment::BotDeleted {
        bot: BotId::new(running.as_str())
    }));
    // Fern keeps its own conversation and what its runs cost.
    assert!(store.session(&bot.conversation).unwrap().is_some());
    assert_eq!(store.usage_for_bot(&bot.id).unwrap(), spent);
}

#[tokio::test]
async fn a_schedule_due_while_its_bot_is_deleted_leaves_no_run_working() {
    let rig = timed(Store::open_in_memory().unwrap(), "2026-06-10T08:00+10:00");
    let fake = Fake::start(BackendKind::Hermes).await;
    let bot = fern(&rig, &fake).await;
    rig.make(&bot.id, every(5), CatchUp::RunLate);
    let stopping = || Reply::json(200, r#"{"status":"stopping"}"#);
    fake.server.enqueue_for(
        "/v1/runs/run_0/stop",
        Reply::Later(Duration::from_millis(400), Box::new(stopping())),
    );
    fake.server.enqueue_for("/v1/runs/run_1/stop", stopping());
    fake.hang();
    rig.engine.send(&bot.conversation, "Go").await.unwrap();
    rig.wait_for_text(&bot.conversation, "Bot: Looking").await;

    // The schedule comes due while the server is still stopping the bot's turn.
    fake.hang();
    rig.set("2026-06-10T08:05+10:00");
    let deleting = {
        let (engine, id) = (rig.engine.clone(), bot.id.clone());
        tokio::spawn(async move { engine.delete_bot(&id).await })
    };
    fake.wait_requests(3).await;
    rig.pass().await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    deleting.await.unwrap().unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;

    let asked = |end: &str| {
        let requests = fake.server.requests();
        requests.iter().filter(|r| r.path.ends_with(end)).count()
    };
    assert_eq!(asked("/v1/runs"), asked("/stop"), "a run was never stopped");
    assert!(lock(&rig.engine.inner.live).is_empty());
}

// The scheduler looks at the clock at least every thirty seconds.

#[tokio::test]
async fn the_scheduler_never_waits_longer_than_thirty_seconds() {
    let rig = timed(Store::open_in_memory().unwrap(), "2026-06-10T08:00+10:00");
    assert_eq!(LOOK_EVERY, Duration::from_secs(30));
    assert_eq!(rig.engine.scheduler_wait(), LOOK_EVERY);
    let fake = Fake::start(BackendKind::OpenAi).await;
    let bot = fern(&rig, &fake).await;
    let id = rig.make(&bot.id, daily(9, 0), CatchUp::RunLate);
    assert_eq!(rig.engine.scheduler_wait(), LOOK_EVERY);
    rig.set("2026-06-10T08:59:50+10:00");
    assert_eq!(rig.engine.scheduler_wait(), Duration::from_millis(10_020));
    // A clock that jumped past the due time is looked at again at once.
    rig.set("2026-06-10T10:00+10:00");
    assert_eq!(rig.engine.scheduler_wait(), Duration::from_millis(20));
    rig.engine.pause_schedule(&id).unwrap();
    assert_eq!(rig.engine.scheduler_wait(), LOOK_EVERY);
}

// Limits on how many, and how long a name and a message may be.

#[tokio::test]
async fn names_messages_and_the_number_of_schedules_have_limits() {
    let rig = timed(Store::open_in_memory().unwrap(), "2026-06-10T08:00+10:00");
    let fake = Fake::start(BackendKind::OpenAi).await;
    let bot = fern(&rig, &fake).await;
    let refused = |draft: ScheduleDraft| rig.engine.new_schedule(draft).unwrap_err().to_string();

    let mut long_name = draft(&bot.id, &"n".repeat(61), daily(9, 0), CatchUp::RunLate);
    assert_eq!(
        refused(long_name),
        "A schedule's name can be at most 60 characters."
    );
    long_name = draft(&bot.id, &"n".repeat(60), daily(9, 0), CatchUp::RunLate);
    long_name.message = "m".repeat(20_001);
    assert_eq!(
        refused(long_name),
        "A message can be at most 20,000 characters."
    );
    let mut blank = draft(&bot.id, "  ", daily(9, 0), CatchUp::RunLate);
    assert_eq!(refused(blank), "Give the schedule a name.");
    blank = draft(&bot.id, "Name", daily(9, 0), CatchUp::RunLate);
    blank.message = " \n ".into();
    assert_eq!(refused(blank), "Write the message to send.");
    assert_eq!(
        refused(draft(
            &BotId::new("gone"),
            "Name",
            daily(9, 0),
            CatchUp::RunLate
        )),
        "Choose a bot."
    );
    assert_eq!(
        refused(draft(&bot.id, "Name", every(4), CatchUp::RunLate)),
        "The shortest is 5 minutes."
    );

    let mut longest = draft(&bot.id, &"n".repeat(60), daily(9, 0), CatchUp::RunLate);
    longest.message = "m".repeat(20_000);
    rig.engine.new_schedule(longest).unwrap();
    for i in 1..50 {
        rig.make_named(&bot.id, &format!("Job {i}"), daily(9, 0), CatchUp::RunLate);
    }
    assert_eq!(
        refused(draft(&bot.id, "One more", daily(9, 0), CatchUp::RunLate)),
        "Mosspit keeps at most 50 schedules. Delete one to make another."
    );
}

// Notifications, views and the preview.

#[tokio::test]
async fn a_run_s_moments_name_its_schedule() {
    let rig = timed(Store::open_in_memory().unwrap(), "2026-06-10T08:00+10:00");
    let fake = Fake::start(BackendKind::Hermes).await;
    let bot = fern(&rig, &fake).await;
    let id = rig.make(&bot.id, daily(9, 0), CatchUp::RunLate);
    fake.ask();
    rig.engine.run_schedule_now(&id).await.unwrap();
    rig.wait_run(&id, RunState::Waiting).await;
    let row = BotId::new(rig.latest_session(&id).as_str());
    assert!(rig.moments().iter().any(|m| matches!(
        m,
        Moment::RequestOpened { bot, name, schedule: Some(schedule), .. }
            if bot == &row && name == "Fern" && schedule == "Morning build check"
    )));
    // The request waits in the inbox under the run's own row.
    let pending = rig.engine.pending();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].bot, row);
    assert_eq!(pending[0].bot_name, "Fern");
}

#[tokio::test]
async fn as_many_runs_are_listed_as_asked_for_while_the_count_and_cost_cover_them_all() {
    let rig = timed(Store::open_in_memory().unwrap(), "2026-06-10T08:00+10:00");
    let fake = Fake::start(BackendKind::OpenAi).await;
    let bot = fern(&rig, &fake).await;
    let id = rig.make(&bot.id, daily(9, 0), CatchUp::RunLate);
    let store = &rig.engine.inner.store;
    for n in 0..5 {
        let claimed = NewRun {
            due_ms: n,
            at_ms: n,
            kind: RunKind::Claimed,
            late: false,
            manual: false,
            reason: String::new(),
        };
        let record = |_: &mut _| Change::Record(claimed.clone());
        let (schedule, run) = store.update_schedule(&id, record).unwrap().unwrap();
        let session = rig.engine.open_run(&schedule, run.unwrap()).unwrap();
        store
            .record_usage(&UsageRecord {
                session,
                turn: TurnId::new("t1"),
                model: None,
                usage: Usage::default(),
                cost: Cost::Known {
                    micros: Micros(10_000),
                    billing: Billing::Metered,
                },
                at_ms: n,
            })
            .unwrap();
    }

    for (limit, newest) in [(2, vec![4, 3]), (4, vec![4, 3, 2, 1])] {
        let view = rig.engine.schedule_runs(&id, limit).unwrap();
        let listed: Vec<i64> = view.runs.iter().map(|run| run.due_ms).collect();
        assert_eq!(listed, newest);
        assert_eq!(view.count, 5);
        assert_eq!(view.total.known, Micros(50_000));
        let first = view.runs[0].spend.as_ref().unwrap();
        assert_eq!(first.known, Micros(10_000));
    }
}

#[tokio::test]
async fn a_run_keeps_the_face_of_the_bot_that_ran_it_when_the_schedule_changes_bots() {
    let rig = timed(Store::open_in_memory().unwrap(), "2026-06-10T08:00+10:00");
    let fake = Fake::start(BackendKind::OpenAi).await;
    let bot = fern(&rig, &fake).await;
    let other = rig
        .engine
        .new_bot(NewBot {
            handle: String::new(),
            backend: bot.backend.clone(),
            name: "Reed".into(),
            model: Some("test-model".into()),
            density: Density::Desk,
            role: String::new(),
            instructions: String::new(),
            look: "reed-look".into(),
            codex: None,
            agent: None,
            group: None,
        })
        .unwrap();
    let id = rig.make(&bot.id, daily(9, 0), CatchUp::RunLate);
    for bot in [&bot.id, &other.id] {
        let changed = draft(bot, "Morning build check", daily(9, 0), CatchUp::RunLate);
        rig.engine.edit_schedule(&id, changed).unwrap();
        fake.answer("Done.");
        rig.engine.run_schedule_now(&id).await.unwrap();
        rig.wait_run(&id, RunState::Done).await;
    }

    let runs = rig.engine.schedule_runs(&id, 2).unwrap().runs;
    let faces: Vec<(String, String)> = runs
        .into_iter()
        .map(|run| run.row.unwrap())
        .map(|row| (row.name, row.look))
        .collect();
    assert_eq!(
        faces,
        [
            ("Reed".to_owned(), "reed-look".to_owned()),
            ("Fern".to_owned(), "Fern".to_owned()),
        ]
    );
}

#[tokio::test]
async fn the_preview_says_when_a_rule_would_next_run_and_the_rule_in_words() {
    let rig = timed(Store::open_in_memory().unwrap(), "2026-06-10T08:00+10:00");
    let preview = rig
        .engine
        .schedule_preview(Repeat::Weekdays {
            at: TimeOfDay { hour: 9, minute: 0 },
        })
        .unwrap();
    assert_eq!(preview.next_due_ms, Some(ms("2026-06-10T09:00+10:00")));
    assert_eq!(preview.rule_text, "Weekdays at 09:00");
    rig.engine.set_hour12(true);
    assert_eq!(
        rig.engine
            .schedule_preview(Repeat::Weekdays {
                at: TimeOfDay { hour: 9, minute: 0 }
            })
            .unwrap()
            .rule_text,
        "Weekdays at 9:00 AM"
    );
    assert_eq!(
        rig.engine
            .schedule_preview(Repeat::Days {
                days: vec![],
                at: TimeOfDay { hour: 9, minute: 0 }
            })
            .unwrap_err()
            .to_string(),
        "Choose at least one day."
    );
}

#[tokio::test]
async fn a_claim_saves_the_next_due_time_with_the_record_of_the_occurrence() {
    let rig = timed(Store::open_in_memory().unwrap(), "2026-06-10T08:00+10:00");
    let fake = Fake::start(BackendKind::OpenAi).await;
    let bot = fern(&rig, &fake).await;
    let id = rig.make(&bot.id, daily(9, 0), CatchUp::RunLate);
    rig.set("2026-06-10T09:00:30+10:00");
    let (record, run) = rig
        .engine
        .claim(&id, rig.at(), false)
        .await
        .unwrap()
        .unwrap();
    let stored = rig.engine.inner.store.schedule(&id).unwrap().unwrap();
    assert_eq!(stored, record);
    assert_eq!(stored.next_due_ms, Some(ms("2026-06-11T09:00+10:00")));
    let claimed = rig.engine.inner.store.run(run).unwrap().unwrap();
    assert_eq!(claimed.kind, RunKind::Claimed);
    assert_eq!(claimed.due_ms, ms("2026-06-10T09:00+10:00"));
    // Claimed again at the same instant, nothing is due.
    assert!(
        rig.engine
            .claim(&id, rig.at(), false)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        next_after(
            &daily(9, 0),
            stored.from_ms,
            stored.anchor_ms,
            &TimeZone::get("Australia/Melbourne").unwrap()
        ),
        stored.next_due_ms
    );
}

#[tokio::test]
async fn renaming_a_schedule_keeps_its_next_run() {
    let rig = timed(Store::open_in_memory().unwrap(), "2026-06-10T08:03+10:00");
    let fake = Fake::start(BackendKind::OpenAi).await;
    let bot = fern(&rig, &fake).await;
    let id = rig.make(&bot.id, every(30), CatchUp::RunLate);
    rig.set("2026-06-10T08:20+10:00");
    rig.engine
        .edit_schedule(&id, draft(&bot.id, "Inbox sweep", every(30), CatchUp::Skip))
        .unwrap();
    let view = rig.view(&id);
    assert_eq!(view.name, "Inbox sweep");
    assert_eq!(view.catch_up, CatchUp::Skip);
    assert_eq!(view.next_due_ms, Some(ms("2026-06-10T08:33+10:00")));
}

// The note on a schedule's run.

#[tokio::test]
async fn a_late_run_says_when_it_was_due_on_the_clock_the_person_uses() {
    for kind in BOTH {
        let rig = timed(Store::open_in_memory().unwrap(), "2026-06-10T08:00+10:00");
        rig.engine.set_hour12(true);
        let fake = Fake::start(kind).await;
        let bot = fern(&rig, &fake).await;
        let id = rig.make(&bot.id, daily(9, 0), CatchUp::RunLate);

        rig.set("2026-06-10T11:42:30+10:00");
        fake.answer("Caught up.");
        rig.pass().await;
        rig.wait_run(&id, RunState::Done).await;

        assert_eq!(rig.runs(&id), [(RunEnding::Finished, true, String::new())]);
        let paragraph = opening("Every day at 9:00 AM", "11:42 AM", Some("9:00 AM"));
        assert_eq!(
            fake.instructions(),
            [run_text(
                kind,
                "Be brief.",
                "Wednesday 10 June 2026",
                &paragraph
            )]
        );
    }
}

#[tokio::test]
async fn a_run_started_by_run_now_is_told_the_same() {
    for kind in BOTH {
        let rig = timed(Store::open_in_memory().unwrap(), "2026-06-10T08:15+10:00");
        let fake = Fake::start(kind).await;
        let bot = fern(&rig, &fake).await;
        let id = rig.make(&bot.id, daily(9, 0), CatchUp::RunLate);
        fake.answer("Done.");
        rig.engine.run_schedule_now(&id).await.unwrap();
        rig.wait_run(&id, RunState::Done).await;

        let paragraph = opening("Every day at 09:00", "08:15", None);
        assert_eq!(
            fake.instructions(),
            [run_text(
                kind,
                "Be brief.",
                "Wednesday 10 June 2026",
                &paragraph
            )]
        );
    }
}

#[tokio::test]
async fn a_run_dates_its_note_in_the_persons_zone() {
    // 23:30 in UTC is already the next morning in Melbourne.
    let rig = timed(Store::open_in_memory().unwrap(), "2026-06-10T23:30Z");
    let fake = Fake::start(BackendKind::OpenAi).await;
    let bot = fern(&rig, &fake).await;
    let id = rig.make(&bot.id, daily(9, 0), CatchUp::RunLate);
    fake.answer("Done.");
    rig.engine.run_schedule_now(&id).await.unwrap();
    rig.wait_run(&id, RunState::Done).await;

    let paragraph = opening("Every day at 09:00", "09:30", None);
    assert_eq!(
        fake.instructions(),
        [run_text(
            BackendKind::OpenAi,
            "Be brief.",
            "Thursday 11 June 2026",
            &paragraph
        )]
    );
}

#[tokio::test]
async fn a_run_on_a_backend_whose_note_is_off_gets_only_the_identity() {
    for kind in BOTH {
        let rig = timed(Store::open_in_memory().unwrap(), "2026-06-10T08:00+10:00");
        let fake = Fake::start(kind).await;
        let bot = fern(&rig, &fake).await;
        rig.engine
            .set_backend_note(&bot.backend, false, "")
            .unwrap();
        let id = rig.make(&bot.id, daily(9, 0), CatchUp::RunLate);
        fake.answer("Done.");
        rig.engine.run_schedule_now(&id).await.unwrap();
        rig.wait_run(&id, RunState::Done).await;
        let run = rig.latest_session(&id);
        fake.answer("More.");
        rig.engine.send(&run, "Tell me more").await.unwrap();
        rig.wait_run(&id, RunState::Done).await;
        fake.wait_requests(2 * fake.per_turn()).await;

        assert_eq!(
            fake.instructions(),
            [
                "Your name is Fern.\n\nBe brief.",
                "Your name is Fern.\n\nBe brief."
            ]
        );
    }
}

// What the log hears

#[tokio::test]
async fn the_scheduler_logs_runs_started_late_on_time_by_hand_missed_skipped_and_a_pause() {
    let (events, _guard) = crate::log::capture::start();
    let rig = timed(Store::open_in_memory().unwrap(), "2026-06-10T08:00+10:00");
    let fake = Fake::start(BackendKind::OpenAi).await;
    let bot = fern(&rig, &fake).await;
    let late = rig.make(&bot.id, daily(9, 0), CatchUp::RunLate);
    let skip = rig.make_named(&bot.id, "Inbox sweep", every(30), CatchUp::Skip);
    let nightly = rig.make_named(&bot.id, "Nightly", daily(23, 0), CatchUp::Skip);
    let with = |area: &str, name: &str, id: &ScheduleId| {
        events
            .named(area, name)
            .into_iter()
            .filter(|captured| captured.field("schedule") == Some(id.as_str()))
            .count()
    };

    rig.set("2026-06-13T12:10+10:00");
    fake.answer("Caught up.");
    rig.pass().await;
    rig.wait_run(&late, RunState::Done).await;
    assert_eq!(with("scheduler", "run_started_late", &late), 1);
    assert_eq!(with("scheduler", "run_missed", &skip), 1);

    fake.hang();
    rig.set("2026-06-13T12:30:20+10:00");
    rig.pass().await;
    rig.wait_run(&skip, RunState::Thinking).await;
    assert_eq!(with("scheduler", "run_started", &skip), 1);

    rig.set("2026-06-13T13:00:20+10:00");
    rig.pass().await;
    assert_eq!(with("scheduler", "run_skipped", &skip), 1);

    for _ in 0..FAILURES_TO_PAUSE {
        fake.fail();
        rig.engine.run_schedule_now(&nightly).await.unwrap();
        rig.wait_run(&nightly, RunState::Error).await;
        rig.engine.open(&rig.latest_session(&nightly)).unwrap();
    }
    assert_eq!(with("scheduler", "run_started_by_hand", &nightly), 3);
    let paused = events.named("scheduler", "paused_itself");
    assert_eq!(paused.len(), 1);
    assert_eq!(paused[0].field("schedule"), Some(nightly.as_str()));
    assert_eq!(paused[0].field("failures"), Some("3"));

    let written: String = events
        .all()
        .iter()
        .flat_map(|captured| captured.fields.iter().map(|(_, value)| value.clone()))
        .collect::<Vec<_>>()
        .join(" ");
    for private in [
        "Morning",
        "Inbox",
        "Nightly",
        "Fern",
        "Check the build",
        "slow down",
    ] {
        assert!(
            !written.contains(private),
            "{private} reached the log: {written}"
        );
    }
}
