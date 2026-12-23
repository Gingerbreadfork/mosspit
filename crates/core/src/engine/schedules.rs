//! Schedules: standing jobs that send a bot a message at set times, each time in a run with a
//! conversation of its own. Mosspit does the scheduling itself, the same way for every backend.

use super::*;
use crate::schedule::{
    self, CatchUp, MAX_SCHEDULES, MESSAGE_LENGTH, NAME_LENGTH, Repeat, describe, next_after,
};
use crate::store::{Change, NewRun, RunKind, RunRecord, RunSummary, ScheduleRecord};
use crate::view::{
    LastRunView, RunEnding, RunView, SchedulePreview, ScheduleRunsView, ScheduleView,
};

/// An occurrence handled this long after it came due counts as late: Mosspit wasn't running or
/// the computer was asleep when it came due.
pub const LATE_AFTER_MS: i64 = 2 * 60_000;
/// The longest the scheduler goes without looking at the clock, so a computer that slept
/// catches up soon after it wakes.
pub const LOOK_EVERY: Duration = Duration::from_secs(30);
/// Runs in a row that end stuck before a schedule pauses itself.
pub const FAILURES_TO_PAUSE: u32 = 3;
pub const STILL_GOING: &str = "the last run was still going.";
pub const NOT_STARTED: &str = "Mosspit couldn't start it.";
const PASSED: &str = "Choose a time that hasn't passed yet.";

/// A schedule as the person fills it in.
pub struct ScheduleDraft {
    pub bot: BotId,
    pub name: String,
    pub message: String,
    pub repeat: Repeat,
    pub catch_up: CatchUp,
}

/// A draft that passed its checks.
struct Checked {
    bot: BotRecord,
    name: String,
    message: String,
    repeat: Repeat,
    catch_up: CatchUp,
}

impl Engine {
    /// Every schedule, the oldest first.
    pub fn schedules(&self) -> Result<Vec<ScheduleView>, EngineError> {
        let store = &self.inner.store;
        let records = store.schedules()?;
        if records.is_empty() {
            return Ok(Vec::new());
        }
        let summaries = store.run_summaries()?;
        let awake = store.awake_runs()?;
        let bots: HashMap<BotId, BotRecord> = store
            .bots()?
            .into_iter()
            .map(|bot| (bot.id.clone(), bot))
            .collect();
        let labels = self.backend_labels()?;
        let mut latest: HashMap<SessionId, SessionRecord> = HashMap::new();
        for summary in summaries.values() {
            if let Some(session) = &summary.latest_session
                && let Some(record) = store.session(session)?
            {
                latest.insert(session.clone(), record);
            }
        }
        let zone = self.zone();
        let words = self.words(&zone);
        let live = lock(&self.inner.live);
        Ok(records
            .into_iter()
            .map(|record| {
                let summary = summaries.get(&record.id).cloned().unwrap_or_default();
                let bot = bots.get(&record.bot);
                let row_of = |session: &SessionRecord| {
                    // The bot that ran it, which the schedule may have changed since.
                    let ran = session.bot.as_ref().and_then(|id| bots.get(id)).or(bot);
                    let (label, kind) = labels
                        .get(&session.backend)
                        .cloned()
                        .unwrap_or((String::new(), BackendKind::OpenAi));
                    run_row(
                        session,
                        ran,
                        &record.name,
                        label,
                        kind,
                        live.get(&session.id),
                    )
                };
                let latest_id = summary.latest_session.clone();
                let row = latest_id.as_ref().and_then(|id| latest.get(id)).map(row_of);
                let awake = awake
                    .iter()
                    .filter(|r| {
                        r.schedule == record.id.as_str() && Some(&r.id) != latest_id.as_ref()
                    })
                    .map(row_of)
                    .collect();
                schedule_view(&record, bot, &summary, row, awake, &zone, words)
            })
            .collect())
    }

    /// Makes a schedule. Its first run is the first time the rule comes due from now.
    pub fn new_schedule(&self, draft: ScheduleDraft) -> Result<ScheduleView, EngineError> {
        if self.inner.store.schedules()?.len() >= MAX_SCHEDULES {
            return Err(EngineError::Invalid(format!(
                "Mosspit keeps at most {MAX_SCHEDULES} schedules. Delete one to make another."
            )));
        }
        let checked = self.checked(draft)?;
        let now = self.now();
        let next = next_after(&checked.repeat, now, now, &self.zone())
            .ok_or_else(|| EngineError::Invalid(PASSED.into()))?;
        let record = ScheduleRecord {
            id: ScheduleId::new(self.fresh_id("sch")),
            bot: checked.bot.id,
            name: checked.name,
            message: checked.message,
            repeat: checked.repeat,
            catch_up: checked.catch_up,
            paused: false,
            pause_reason: None,
            failures: 0,
            anchor_ms: now,
            from_ms: now,
            next_due_ms: Some(next),
            done: false,
            created_at_ms: now,
            updated_at_ms: now,
        };
        self.inner.store.save_schedule(&record)?;
        self.schedule_changed();
        self.schedule_view_of(&record.id)
    }

    /// Changes a schedule. Only future runs follow the change, and a run under way is left
    /// alone. A new rule counts from now.
    pub fn edit_schedule(
        &self,
        id: &ScheduleId,
        draft: ScheduleDraft,
    ) -> Result<ScheduleView, EngineError> {
        let checked = self.checked(draft)?;
        let now = self.now();
        let next = next_after(&checked.repeat, now, now, &self.zone());
        let mut passed = false;
        let changed = self.inner.store.update_schedule(id, |record| {
            // The timing is worked out again only when the rule changes, so a schedule renamed
            // or given a new message keeps its next run, and a once that has run stays done.
            if checked.repeat != record.repeat {
                if next.is_none() {
                    passed = true;
                    return Change::Keep;
                }
                record.repeat = checked.repeat;
                record.anchor_ms = now;
                record.from_ms = now;
                record.next_due_ms = next;
                record.done = false;
            }
            record.bot = checked.bot.id;
            record.name = checked.name;
            record.message = checked.message;
            record.catch_up = checked.catch_up;
            record.updated_at_ms = now;
            Change::Save
        })?;
        let Some((record, _)) = changed else {
            return Err(not_found("schedule", id));
        };
        if passed {
            return Err(EngineError::Invalid(PASSED.into()));
        }
        for state in lock(&self.inner.live).values_mut() {
            if let Some((schedule, name)) = &mut state.run
                && schedule == id
            {
                name.clone_from(&record.name);
            }
        }
        self.schedule_changed();
        self.schedule_view_of(id)
    }

    /// Deletes a schedule with its runs, stopping one that is under way. Their usage still
    /// counts in the spend.
    pub async fn delete_schedule(&self, id: &ScheduleId) -> Result<(), EngineError> {
        self.schedule_record(id)?;
        let _starting = self.inner.starting.lock().await;
        let sessions = self.inner.store.run_sessions(id)?;
        for record in &sessions {
            self.drop_live(record).await;
        }
        self.inner.store.delete_schedule(id)?;
        for record in &sessions {
            self.emit_moment(Moment::BotDeleted {
                bot: BotId::new(record.id.as_str()),
            });
        }
        self.schedule_changed();
        self.emit_pending();
        Ok(())
    }

    /// Stops future runs. A run under way carries on.
    pub fn pause_schedule(&self, id: &ScheduleId) -> Result<ScheduleView, EngineError> {
        let now = self.now();
        self.inner
            .store
            .update_schedule(id, |record| {
                record.paused = true;
                record.pause_reason = None;
                record.updated_at_ms = now;
                Change::Save
            })?
            .ok_or_else(|| not_found("schedule", id))?;
        self.schedule_changed();
        self.schedule_view_of(id)
    }

    /// Lets a schedule run again, from now. A once whose time went by while it was paused has
    /// to be given another time first.
    pub fn resume_schedule(&self, id: &ScheduleId) -> Result<ScheduleView, EngineError> {
        let now = self.now();
        let zone = self.zone();
        let mut passed = false;
        self.inner
            .store
            .update_schedule(id, |record| {
                if !record.paused {
                    return Change::Keep;
                }
                let next = next_after(&record.repeat, now, now, &zone);
                if next.is_none() && !record.done {
                    passed = true;
                    return Change::Keep;
                }
                record.paused = false;
                record.pause_reason = None;
                record.failures = 0;
                record.anchor_ms = now;
                record.from_ms = now;
                record.next_due_ms = next;
                record.updated_at_ms = now;
                Change::Save
            })?
            .ok_or_else(|| not_found("schedule", id))?;
        if passed {
            return Err(EngineError::Invalid(
                "Its time has passed. Edit the schedule to choose another.".into(),
            ));
        }
        self.schedule_changed();
        self.schedule_view_of(id)
    }

    /// Starts a run at once, leaving the next due time where it is. Refused while the last run
    /// is still going. A run that fails to start is recorded as skipped and never tried again.
    pub async fn run_schedule_now(&self, id: &ScheduleId) -> Result<(), EngineError> {
        let _starting = self.inner.starting.lock().await;
        let record = self.schedule_record(id)?;
        if self.last_run_going(id)? {
            return Err(EngineError::Occupied(format!(
                "The last run of {} is still going. Run it again once it finishes.",
                record.name
            )));
        }
        let now = self.now();
        let run = NewRun {
            due_ms: now,
            at_ms: now,
            kind: RunKind::Claimed,
            late: false,
            manual: true,
            reason: String::new(),
        };
        let Some((record, Some(run))) = self
            .inner
            .store
            .update_schedule(id, |_| Change::Record(run))?
        else {
            return Err(not_found("schedule", &record.id));
        };
        let started = self.start_run(&record, run).await;
        if started.is_err() {
            lock(&self.inner.given_up).insert(run);
            if self.give_up(run).is_err() {
                // The next pass records it.
                self.inner.passed.store(false, Ordering::SeqCst);
            }
        }
        started
    }

    /// A schedule's newest runs, at most `limit` of them, the newest first, with what each
    /// cost, how many there have been and what they all cost. Each run is drawn as the bot
    /// that ran it.
    pub fn schedule_runs(
        &self,
        id: &ScheduleId,
        limit: usize,
    ) -> Result<ScheduleRunsView, EngineError> {
        let record = self.schedule_record(id)?;
        let store = &self.inner.store;
        let bots: HashMap<BotId, BotRecord> = store
            .bots()?
            .into_iter()
            .map(|bot| (bot.id.clone(), bot))
            .collect();
        let labels = self.backend_labels()?;
        let mut runs = Vec::new();
        for run in store.runs(id, limit)? {
            let session = match &run.session {
                Some(session) => store.session(session)?,
                None => None,
            };
            let spent = match &session {
                Some(session) => store.usage_for(&session.id)?,
                None => Vec::new(),
            };
            let row = session.as_ref().map(|session| {
                let ran_by = session.bot.as_ref().and_then(|bot| bots.get(bot));
                let (label, kind) = labels
                    .get(&session.backend)
                    .cloned()
                    .unwrap_or((String::new(), BackendKind::OpenAi));
                let live = lock(&self.inner.live);
                run_row(
                    session,
                    ran_by.or_else(|| bots.get(&record.bot)),
                    &record.name,
                    label,
                    kind,
                    live.get(&session.id),
                )
            });
            runs.push(RunView {
                ending: ending_of(&run, row.as_ref()),
                spend: session.as_ref().map(|_| spend_view(&spent)),
                id: run.id,
                due_ms: run.due_ms,
                at_ms: run.at_ms,
                reason: run.reason,
                late: run.late,
                manual: run.manual,
                row,
            });
        }
        Ok(ScheduleRunsView {
            runs,
            count: store.run_count(id)?,
            total: spend_of(store.runs_cost(id)?),
        })
    }

    /// When a rule would first come due if it were saved now, and the rule in words. A rule
    /// that can't be used is refused with a sentence saying what to change.
    pub fn schedule_preview(&self, repeat: Repeat) -> Result<SchedulePreview, EngineError> {
        let repeat = repeat.tidy();
        repeat.check().map_err(EngineError::Invalid)?;
        let now = self.now();
        let zone = self.zone();
        let (hour12, year) = self.words(&zone);
        Ok(SchedulePreview {
            next_due_ms: next_after(&repeat, now, now, &zone),
            rule_text: describe(&repeat, hour12, year),
        })
    }

    /// Sets whether times in words use a 12-hour clock, as the system does.
    pub fn set_hour12(&self, hour12: bool) {
        if self.inner.hour12.swap(hour12, Ordering::Relaxed) != hour12 {
            self.emit_schedules();
        }
    }

    // The scheduler

    /// Handles everything due at this instant: each schedule whose time has come runs, is
    /// skipped or is recorded as missed, and its next due time is saved first. Schedules due
    /// together start a gap apart. The first pass after the app starts also settles runs
    /// left half started when it last closed, and the pass after one that failed tries again
    /// what it couldn't start.
    pub async fn schedule_pass(&self) -> Result<(), EngineError> {
        let mut settled = Ok(());
        if !self.inner.passed.load(Ordering::SeqCst) {
            settled = self.settle_left_over().await;
            self.inner.passed.store(settled.is_ok(), Ordering::SeqCst);
        }
        let now = self.now();
        let zone = self.zone();
        let mut changed = false;
        let mut due = Vec::new();
        for record in self.inner.store.schedules()? {
            if record.paused || record.done {
                continue;
            }
            // Worked out again each pass, so a schedule follows the zone if it changes.
            let next = next_after(&record.repeat, record.from_ms, record.anchor_ms, &zone);
            if next != record.next_due_ms {
                self.inner.store.update_schedule(&record.id, |stored| {
                    if stored.from_ms != record.from_ms || stored.anchor_ms != record.anchor_ms {
                        return Change::Keep;
                    }
                    stored.next_due_ms = next;
                    Change::Save
                })?;
                changed = true;
            }
            if let Some(at) = next.filter(|at| *at <= now) {
                due.push((at, record.created_at_ms, record.id));
            }
        }
        due.sort();
        let mut started = 0;
        for (_, _, id) in due {
            changed = true;
            match self.fire(&id, now, started > 0).await {
                Ok(true) => started += 1,
                Ok(false) => {}
                Err(error) => {
                    self.inner.passed.store(false, Ordering::SeqCst);
                    settled = Err(error);
                }
            }
        }
        if changed {
            self.emit_schedules();
        }
        settled
    }

    /// How long the scheduler may wait before its next pass: until the next due time, and
    /// never longer than `LOOK_EVERY`.
    pub fn scheduler_wait(&self) -> Duration {
        let now = self.now();
        let soonest = self
            .inner
            .store
            .schedules()
            .unwrap_or_default()
            .into_iter()
            .filter(|record| !record.paused && !record.done)
            .filter_map(|record| record.next_due_ms)
            .min();
        let Some(at) = soonest else {
            return LOOK_EVERY;
        };
        // A little past the due time, so the pass finds it due.
        let wait = u64::try_from((at - now).max(0)).unwrap_or(0) + 20;
        Duration::from_millis(wait).min(LOOK_EVERY)
    }

    /// Runs passes for as long as the app runs. Call it once, after recovery, and only in the
    /// copy of the app that holds the scheduler lock.
    pub async fn run_scheduler(self) {
        let mut printed = None;
        loop {
            // An error that comes back on every pass is printed once.
            let error = self.schedule_pass().await.err().map(|e| e.to_string());
            if let Some(error) = &error
                && printed.as_ref() != Some(error)
            {
                eprintln!("couldn't run the schedules: {error}");
            }
            printed = error;
            let wait = self.scheduler_wait();
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = self.inner.wake.notified() => {}
            }
        }
    }

    /// Handles one schedule that is due: records it as missed or skipped, or claims the
    /// occurrence and starts its run. Says whether a run started.
    async fn fire(&self, id: &ScheduleId, now: i64, wait: bool) -> Result<bool, EngineError> {
        let _starting = self.inner.starting.lock().await;
        let Some((record, run)) = self.claim(id, now, wait).await? else {
            return Ok(false);
        };
        self.start_run(&record, run).await?;
        Ok(true)
    }

    /// Saves the schedule's next due time together with a record of this occurrence. One
    /// that can't run is recorded as missed or skipped. One that can is claimed, after
    /// waiting the gap first when `wait` is set, and returned to be started.
    pub(super) async fn claim(
        &self,
        id: &ScheduleId,
        now: i64,
        wait: bool,
    ) -> Result<Option<(ScheduleRecord, i64)>, EngineError> {
        let going = self.last_run_going(id)?;
        if wait && let Some(record) = self.inner.store.schedule(id)? {
            let missed = record.catch_up == CatchUp::Skip
                && record
                    .next_due_ms
                    .is_some_and(|due| now - due > LATE_AFTER_MS);
            if !going && !missed {
                tokio::time::sleep(self.inner.start_gap).await;
            }
        }
        let zone = self.zone();
        let at_ms = self.now();
        let mut claimed = false;
        let mut noted = None;
        // Decided against the schedule as stored, so a change made a moment ago counts.
        let updated = self.inner.store.update_schedule(id, |record| {
            // One that comes due while Mosspit quits is left for when it is next opened.
            if record.paused || record.done || self.closing() {
                return Change::Keep;
            }
            let Some(due) = next_after(&record.repeat, record.from_ms, record.anchor_ms, &zone)
                .filter(|at| *at <= now)
            else {
                return Change::Keep;
            };
            let late = now - due > LATE_AFTER_MS;
            // However many came due meanwhile, the next is the first one after now.
            record.from_ms = now;
            record.next_due_ms = if record.repeat.is_once() {
                None
            } else {
                next_after(&record.repeat, now, record.anchor_ms, &zone)
            };
            record.done = record.repeat.is_once();
            let (kind, reason) = if late && record.catch_up == CatchUp::Skip {
                (RunKind::Missed, "")
            } else if going {
                (RunKind::Skipped, STILL_GOING)
            } else {
                claimed = true;
                (RunKind::Claimed, "")
            };
            noted = Some(kind);
            Change::Record(NewRun {
                due_ms: due,
                at_ms: if claimed { at_ms } else { now },
                kind,
                late: claimed && late,
                manual: false,
                reason: reason.to_owned(),
            })
        })?;
        if let (Some((_, Some(_))), Some(kind)) = (&updated, noted) {
            match kind {
                RunKind::Missed => log::run_missed(id),
                RunKind::Skipped => log::run_skipped(id),
                RunKind::Claimed | RunKind::Ran => {}
            }
        }
        Ok(match updated {
            Some((record, Some(run))) if claimed => Some((record, run)),
            _ => None,
        })
    }

    /// Makes a run's conversation and sends the schedule's message in it, with the bot's
    /// identity, backend and model as they are now.
    async fn start_run(&self, schedule: &ScheduleRecord, run: i64) -> Result<(), EngineError> {
        let session = self.open_run(schedule, run)?;
        self.send_run(&session, &schedule.message).await?;
        self.log_started(run);
        Ok(())
    }

    /// Tells the log how a run started, once it has.
    fn log_started(&self, run: i64) {
        let Ok(Some(run)) = self.inner.store.run(run) else {
            return;
        };
        let start = match (run.late, run.manual) {
            (true, _) => log::RunStart::Late,
            (false, true) => log::RunStart::ByHand,
            (false, false) => log::RunStart::OnTime,
        };
        log::run_started(&run.schedule, start);
    }

    /// Makes a claimed run's conversation, which belongs to the schedule's bot.
    pub(super) fn open_run(
        &self,
        schedule: &ScheduleRecord,
        run: i64,
    ) -> Result<SessionId, EngineError> {
        let bot = self.bot_record(&schedule.bot)?;
        let mut session = self.conversation_record(&bot);
        session.schedule = schedule.id.as_str().to_owned();
        session.title.clone_from(&schedule.name);
        self.inner.store.start_run(run, &session)?;
        self.emit_schedules();
        Ok(session.id)
    }

    /// Sends a run's message. A send refused outright ends the run stuck with the reason, which
    /// is saved first: a run with nothing in its conversation is tried again.
    async fn send_run(&self, session: &SessionId, message: &str) -> Result<(), EngineError> {
        let record = self.session_record(session)?;
        let refused = match self.no_schedules(&record.backend)? {
            Some(reason) => Err(EngineError::Invalid(reason)),
            None => Ok(()),
        };
        if let Err(error) = refused {
            let reason = error.to_string();
            self.run_ended(session, RunOutcome::Stuck, &error_detail(&reason))?;
            self.fail_turn(session, &reason, Failure::of_engine(&error));
            return Ok(());
        }
        if let Err(error) = self.send(session, message).await {
            // Refused because Mosspit quits, which is no failure of the run's.
            if self.closing() {
                return Err(error);
            }
            let reason = error.to_string();
            self.run_ended(session, RunOutcome::Stuck, &error_detail(&reason))?;
            self.fail_turn(session, &reason, Failure::of_engine(&error));
        }
        Ok(())
    }

    /// Settles runs left half started, when the app last closed or by a failure since: claimed
    /// ones, and ones whose message was never sent. Each runs now, or is recorded as missed when
    /// it is late and its schedule skips late runs. One that fails holds up no other, and the
    /// error is returned at the end.
    async fn settle_left_over(&self) -> Result<(), EngineError> {
        let _starting = self.inner.starting.lock().await;
        let store = &self.inner.store;
        let mut settled = Ok(());
        for run in store.claimed_runs()? {
            if let Err(error) = self.settle_claimed(&run).await {
                settled = Err(error);
            }
        }
        for run in store.unsent_runs()? {
            if let Err(error) = self.settle_unsent(&run).await {
                settled = Err(error);
            }
        }
        settled
    }

    async fn settle_claimed(&self, run: &RunRecord) -> Result<(), EngineError> {
        let store = &self.inner.store;
        if lock(&self.inner.given_up).contains(&run.id) {
            return self.give_up(run.id);
        }
        let Some(record) = self.runnable(run)? else {
            store.settle_run(run.id, RunKind::Missed, "")?;
            log::run_missed(&run.schedule);
            return Ok(());
        };
        self.start_run(&record, run.id).await
    }

    async fn settle_unsent(&self, run: &RunRecord) -> Result<(), EngineError> {
        if lock(&self.inner.given_up).contains(&run.id) {
            return self.give_up(run.id);
        }
        let Some(session) = &run.session else {
            return Ok(());
        };
        match self.runnable(run)? {
            Some(record) => {
                self.send_run(session, &record.message).await?;
                self.log_started(run.id);
            }
            None => {
                self.never_sent(run.id, session, RunKind::Missed, "")?;
                log::run_missed(&run.schedule);
            }
        }
        Ok(())
    }

    /// Records a run that failed to start as skipped. One that ended meanwhile stays as it is.
    fn give_up(&self, run: i64) -> Result<(), EngineError> {
        let store = &self.inner.store;
        let Some(record) = store.run(run)?.filter(|run| run.outcome.is_none()) else {
            return Ok(());
        };
        match &record.session {
            Some(session) => self.never_sent(run, session, RunKind::Skipped, NOT_STARTED)?,
            None => store.settle_run(run, RunKind::Skipped, NOT_STARTED)?,
        }
        self.emit_schedules();
        Ok(())
    }

    /// Records what became of a run whose message was never sent, and deletes its conversation.
    fn never_sent(
        &self,
        run: i64,
        session: &SessionId,
        kind: RunKind,
        reason: &str,
    ) -> Result<(), EngineError> {
        // Recorded first, since the run is no longer found once its conversation is gone.
        self.inner.store.settle_run(run, kind, reason)?;
        lock(&self.inner.live).remove(session);
        self.inner.store.delete_conversation(session)?;
        Ok(())
    }

    /// The schedule of a half-started run when that run should still happen. The run is marked
    /// late if by now it is.
    fn runnable(&self, run: &RunRecord) -> Result<Option<ScheduleRecord>, EngineError> {
        let Some(record) = self.inner.store.schedule(&run.schedule)? else {
            return Ok(None);
        };
        let late = self.now() - run.due_ms > LATE_AFTER_MS;
        let wanted = run.manual || !late || record.catch_up == CatchUp::RunLate;
        if !wanted || record.paused || self.last_run_going(&record.id)? {
            return Ok(None);
        }
        if late {
            self.inner.store.mark_late(run.id)?;
        }
        Ok(Some(record))
    }

    /// Whether a schedule's newest run is working or waiting on the person.
    fn last_run_going(&self, id: &ScheduleId) -> Result<bool, EngineError> {
        let Some(session) = self.inner.store.latest_run_session(id)? else {
            return Ok(false);
        };
        Ok(lock(&self.inner.live)
            .get(&session)
            .is_some_and(|state| state.tracker.active() || state.carry))
    }

    /// Notes how a run's turn ended. The run's own first turn counts towards pausing the
    /// schedule: three stuck in a row pause it, a finished one starts the count again, and a
    /// stopped one does neither.
    pub(super) fn run_ended(
        &self,
        session: &SessionId,
        outcome: RunOutcome,
        reason: &str,
    ) -> Result<(), EngineError> {
        let Some(before) = self.inner.store.end_run(session, outcome, reason)? else {
            return Ok(());
        };
        if before.outcome.is_some() {
            self.emit_schedules();
            return Ok(());
        }
        let mut pause = false;
        let updated = self
            .inner
            .store
            .update_schedule(&before.schedule, |record| {
                match outcome {
                    RunOutcome::Finished => record.failures = 0,
                    RunOutcome::Stuck => record.failures += 1,
                    RunOutcome::Stopped => return Change::Keep,
                }
                pause = outcome == RunOutcome::Stuck
                    && record.failures >= FAILURES_TO_PAUSE
                    && !record.paused;
                if pause {
                    record.paused = true;
                    record.pause_reason = Some(reason.to_owned());
                }
                Change::Save
            })?;
        if pause && let Some((record, _)) = updated {
            log::schedule_paused(&record.id, record.failures);
            self.emit_moment(Moment::SchedulePaused {
                bot: BotId::new(session.as_str()),
                schedule: record.name,
                failures: record.failures,
            });
        }
        self.emit_schedules();
        Ok(())
    }

    /// The schedule a conversation is a run of, with the schedule's name.
    pub(super) fn run_info(&self, record: &SessionRecord) -> Option<(ScheduleId, String)> {
        if record.schedule.is_empty() {
            return None;
        }
        let id = ScheduleId::new(record.schedule.as_str());
        let name = self
            .inner
            .store
            .schedule(&id)
            .ok()
            .flatten()
            .map(|schedule| schedule.name)
            .unwrap_or_default();
        Some((id, name))
    }

    pub(super) fn emit_schedules(&self) {
        if let Ok(schedules) = self.schedules() {
            self.inner.sink.send(ViewUpdate::Schedules { schedules });
        }
    }

    /// Tells the UI and wakes the scheduler, whose next due time may have moved.
    fn schedule_changed(&self) {
        self.emit_schedules();
        self.inner.wake.notify_one();
    }

    fn checked(&self, draft: ScheduleDraft) -> Result<Checked, EngineError> {
        let bot = self
            .inner
            .store
            .bot(&draft.bot)?
            .ok_or_else(|| EngineError::Invalid("Choose a bot.".into()))?;
        let name = draft.name.trim();
        if name.is_empty() {
            return Err(EngineError::Invalid("Give the schedule a name.".into()));
        }
        if name.chars().count() > NAME_LENGTH {
            return Err(EngineError::Invalid(format!(
                "A schedule's name can be at most {NAME_LENGTH} characters."
            )));
        }
        let message = draft.message.trim();
        if message.is_empty() {
            return Err(EngineError::Invalid("Write the message to send.".into()));
        }
        if message.chars().count() > MESSAGE_LENGTH {
            return Err(EngineError::Invalid(
                "A message can be at most 20,000 characters.".into(),
            ));
        }
        if let Some(reason) = self.no_schedules(&bot.backend)? {
            return Err(EngineError::Invalid(reason));
        }
        let repeat = draft.repeat.tidy();
        repeat.check().map_err(EngineError::Invalid)?;
        Ok(Checked {
            bot,
            name: name.to_owned(),
            message: message.to_owned(),
            repeat,
            catch_up: draft.catch_up,
        })
    }

    fn schedule_record(&self, id: &ScheduleId) -> Result<ScheduleRecord, EngineError> {
        self.inner
            .store
            .schedule(id)?
            .ok_or_else(|| not_found("schedule", id))
    }

    fn schedule_view_of(&self, id: &ScheduleId) -> Result<ScheduleView, EngineError> {
        self.schedules()?
            .into_iter()
            .find(|view| &view.id == id)
            .ok_or_else(|| not_found("schedule", id))
    }

    pub(super) fn zone(&self) -> TimeZone {
        (self.inner.zone)()
    }

    /// How times are written: on a 12-hour clock or not, and the year a date needn't name.
    pub(super) fn words(&self, zone: &TimeZone) -> (bool, i16) {
        (
            self.inner.hour12.load(Ordering::Relaxed),
            schedule::year_at(self.now(), zone),
        )
    }
}

/// A run's conversation drawn as a row: the bot's name and face, the schedule's name as its
/// title, keyed by the conversation's own id.
fn run_row(
    session: &SessionRecord,
    bot: Option<&BotRecord>,
    schedule: &str,
    label: String,
    kind: BackendKind,
    live: Option<&Live>,
) -> BotView {
    let row = BotRecord {
        id: BotId::new(session.id.as_str()),
        backend: session.backend.clone(),
        name: bot.map(|b| b.name.clone()).unwrap_or_default(),
        model: bot.and_then(|b| b.model.clone()),
        density: session.density,
        role: String::new(),
        instructions: String::new(),
        look: bot.map(|b| look_of(&b.look, &b.name)).unwrap_or_default(),
        current: Some(session.id.clone()),
        created_at_ms: session.created_at_ms,
        handle: session.handle.clone(),
        folder: bot.map(|b| b.folder.clone()).unwrap_or_default(),
        access: bot.map(|b| b.access.clone()).unwrap_or_default(),
        effort: bot.map(|b| b.effort.clone()).unwrap_or_default(),
        options: bot.map(|b| b.options.clone()).unwrap_or_default(),
        group: None,
    };
    let mut titled = session.clone();
    titled.title = schedule.to_owned();
    bot_view(row, &titled, 1, label, live_view(live, kind))
}

fn schedule_view(
    record: &ScheduleRecord,
    bot: Option<&BotRecord>,
    summary: &RunSummary,
    row: Option<BotView>,
    awake: Vec<BotView>,
    zone: &TimeZone,
    (hour12, year): (bool, i16),
) -> ScheduleView {
    let next_due_ms = if record.paused || record.done {
        None
    } else {
        next_after(&record.repeat, record.from_ms, record.anchor_ms, zone)
    };
    ScheduleView {
        id: record.id.clone(),
        bot: record.bot.clone(),
        bot_name: bot.map(|b| b.name.clone()).unwrap_or_default(),
        look: bot.map(|b| look_of(&b.look, &b.name)).unwrap_or_default(),
        name: record.name.clone(),
        message: record.message.clone(),
        rule_text: describe(&record.repeat, hour12, year),
        repeat: record.repeat.clone(),
        catch_up: record.catch_up,
        paused: record.paused,
        pause_reason: record.pause_reason.clone(),
        failures: record.failures,
        next_due_ms,
        done: record.done,
        runs: summary.count,
        last_ran_ms: summary.last_ran_ms,
        last: summary.last.as_ref().map(|run| LastRunView {
            kind: run.kind,
            due_ms: run.due_ms,
            at_ms: run.at_ms,
            late: run.late,
        }),
        row,
        awake,
        created_at_ms: record.created_at_ms,
    }
}

/// How a run ended, or where it is while its conversation is under way.
fn ending_of(run: &RunRecord, row: Option<&BotView>) -> RunEnding {
    match run.kind {
        RunKind::Skipped => return RunEnding::Skipped,
        RunKind::Missed => return RunEnding::Missed,
        RunKind::Claimed | RunKind::Ran => {}
    }
    match row.map(|row| row.state) {
        Some(RunState::Waiting) => return RunEnding::Waiting,
        Some(RunState::Thinking | RunState::Tool | RunState::StopUnconfirmed) => {
            return RunEnding::Working;
        }
        _ => {}
    }
    match run.outcome {
        Some(RunOutcome::Finished) => RunEnding::Finished,
        Some(RunOutcome::Stuck) => RunEnding::Stuck,
        Some(RunOutcome::Stopped) => RunEnding::Stopped,
        None => RunEnding::Working,
    }
}
