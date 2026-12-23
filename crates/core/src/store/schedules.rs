//! Schedules and the record of every time one came due.

use std::collections::HashMap;

use rusqlite::{OptionalExtension, Row, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::{
    SESSION_COLUMNS, Store, StoreError, delete_keeping_usage, enum_from_text, enum_to_text,
    insert_session, json_column, missing_parent, session_from_row,
};
use crate::cost::CostTotal;
use crate::ids::{BotId, ScheduleId, SessionId};
use crate::schedule::{CatchUp, Repeat};
use crate::store::SessionRecord;

/// A standing job given to one bot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduleRecord {
    pub id: ScheduleId,
    pub bot: BotId,
    pub name: String,
    pub message: String,
    pub repeat: Repeat,
    pub catch_up: CatchUp,
    pub paused: bool,
    /// The last run's error when the schedule paused itself. None when the person paused it.
    pub pause_reason: Option<String>,
    /// Runs in a row that ended stuck.
    pub failures: u32,
    /// When it was last saved or resumed, which every few minutes counts from.
    pub anchor_ms: i64,
    /// The next due time is the first one after this.
    pub from_ms: i64,
    /// As last worked out. None when it won't come due again.
    pub next_due_ms: Option<i64>,
    /// A once that has had its occurrence.
    pub done: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// What became of one time a schedule came due.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum RunKind {
    /// Its next due time is saved and the run is about to start.
    Claimed,
    /// It ran, in the conversation the record names.
    Ran,
    Skipped,
    Missed,
}

/// How a run's conversation last ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum RunOutcome {
    Finished,
    Stuck,
    Stopped,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunRecord {
    pub id: i64,
    pub schedule: ScheduleId,
    /// The occurrence it stands for. A run started by hand is due when it was asked for.
    pub due_ms: i64,
    pub at_ms: i64,
    pub kind: RunKind,
    pub late: bool,
    /// Started with Run now.
    pub manual: bool,
    pub session: Option<SessionId>,
    pub outcome: Option<RunOutcome>,
    /// Why it was skipped, or the error it ended stuck with.
    pub reason: String,
}

/// A new record of a time a schedule came due.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewRun {
    pub due_ms: i64,
    pub at_ms: i64,
    pub kind: RunKind,
    pub late: bool,
    pub manual: bool,
    pub reason: String,
}

/// What `Store::update_schedule` does with a schedule once it has been looked at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// Leaves it as it was.
    Keep,
    Save,
    /// Saves it with a record of a time it came due.
    Record(NewRun),
}

/// What a schedule's view needs from its runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunSummary {
    pub count: u32,
    /// The newest record of any kind.
    pub last: Option<RunRecord>,
    /// When the newest run that ran started.
    pub last_ran_ms: Option<i64>,
    /// The conversation of the newest run that has one.
    pub latest_session: Option<SessionId>,
}

const RUN_COLUMNS: &str =
    "id, schedule, due_ms, at_ms, kind, late, manual, session, outcome, reason";

const SCHEDULE_COLUMNS: &str = "id, bot, name, message, repeat, catch_up, paused, pause_reason,
    failures, anchor_ms, from_ms, next_due_ms, done, created_at_ms, updated_at_ms";

impl Store {
    /// Inserts or updates a schedule.
    pub fn save_schedule(&self, schedule: &ScheduleRecord) -> Result<(), StoreError> {
        insert_schedule(&self.conn(), schedule)
    }

    pub fn schedule(&self, id: &ScheduleId) -> Result<Option<ScheduleRecord>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {SCHEDULE_COLUMNS} FROM schedules WHERE id = ?1"
        ))?;
        let mut rows = stmt.query(params![id.as_str()])?;
        match rows.next()? {
            Some(row) => Ok(Some(schedule_from_row(row)?)),
            None => Ok(None),
        }
    }

    /// Every schedule, the oldest first.
    pub fn schedules(&self) -> Result<Vec<ScheduleRecord>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {SCHEDULE_COLUMNS} FROM schedules ORDER BY created_at_ms, id"
        ))?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(schedule_from_row(row)?);
        }
        Ok(out)
    }

    /// Deletes a schedule with its record of runs and their conversations, keeping their usage
    /// under the bot so the spend still counts.
    pub fn delete_schedule(&self, id: &ScheduleId) -> Result<(), StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let sessions: Vec<String> = {
            let mut stmt = tx.prepare("SELECT id FROM sessions WHERE schedule = ?1")?;
            stmt.query_map(params![id.as_str()], |row| row.get(0))?
                .collect::<Result<_, _>>()?
        };
        for session in sessions {
            delete_keeping_usage(&tx, &SessionId::new(session))?;
        }
        tx.execute("DELETE FROM schedules WHERE id = ?1", params![id.as_str()])?;
        tx.commit()?;
        Ok(())
    }

    /// Records a time the schedule came due and saves the schedule as it is after it, together,
    /// so the next due time is never saved without the record or the other way round.
    pub fn add_run(&self, schedule: &ScheduleRecord, run: &NewRun) -> Result<i64, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        insert_schedule(&tx, schedule)?;
        let id = insert_run(&tx, &schedule.id, run)?;
        tx.commit()?;
        Ok(id)
    }

    /// Reads a schedule, lets `change` decide what becomes of it, and saves that with any record
    /// of an occurrence, all in one transaction so no other change comes in between. Returns
    /// the schedule as it is afterwards with the new record's id, or none when it is gone.
    pub fn update_schedule(
        &self,
        id: &ScheduleId,
        change: impl FnOnce(&mut ScheduleRecord) -> Change,
    ) -> Result<Option<(ScheduleRecord, Option<i64>)>, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let found = {
            let mut stmt = tx.prepare(&format!(
                "SELECT {SCHEDULE_COLUMNS} FROM schedules WHERE id = ?1"
            ))?;
            let mut rows = stmt.query(params![id.as_str()])?;
            match rows.next()? {
                Some(row) => Some(schedule_from_row(row)?),
                None => None,
            }
        };
        let Some(mut record) = found else {
            return Ok(None);
        };
        let run = match change(&mut record) {
            Change::Keep => None,
            Change::Save => {
                insert_schedule(&tx, &record)?;
                None
            }
            Change::Record(run) => {
                insert_schedule(&tx, &record)?;
                Some(insert_run(&tx, id, &run)?)
            }
        };
        tx.commit()?;
        Ok(Some((record, run)))
    }

    /// Saves a run's new conversation and marks the run as ran, together.
    pub fn start_run(&self, run: i64, session: &SessionRecord) -> Result<(), StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        insert_session(&tx, session)?;
        let changed = tx.execute(
            "UPDATE schedule_runs SET kind = 'ran', session = ?2 WHERE id = ?1",
            params![run, session.id.as_str()],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("run {run}")));
        }
        tx.commit()?;
        Ok(())
    }

    /// Changes what became of a run that was claimed but never started.
    pub fn settle_run(&self, run: i64, kind: RunKind, reason: &str) -> Result<(), StoreError> {
        self.conn().execute(
            "UPDATE schedule_runs SET kind = ?2, reason = ?3 WHERE id = ?1",
            params![run, enum_to_text(&kind)?, reason],
        )?;
        Ok(())
    }

    /// Notes how a run's conversation ended and returns the run as it was before.
    pub fn end_run(
        &self,
        session: &SessionId,
        outcome: RunOutcome,
        reason: &str,
    ) -> Result<Option<RunRecord>, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let before = {
            let mut stmt = tx.prepare(&format!(
                "SELECT {RUN_COLUMNS} FROM schedule_runs WHERE session = ?1"
            ))?;
            let mut rows = stmt.query(params![session.as_str()])?;
            match rows.next()? {
                Some(row) => Some(run_from_row(row)?),
                None => None,
            }
        };
        tx.execute(
            "UPDATE schedule_runs SET outcome = ?2, reason = ?3 WHERE session = ?1",
            params![session.as_str(), enum_to_text(&outcome)?, reason],
        )?;
        tx.commit()?;
        Ok(before)
    }

    /// A schedule's newest runs, at most `limit` of them, the newest first.
    pub fn runs(&self, schedule: &ScheduleId, limit: usize) -> Result<Vec<RunRecord>, StoreError> {
        self.query_runs(
            &format!(
                "SELECT {RUN_COLUMNS} FROM schedule_runs WHERE schedule = ?1
                 ORDER BY id DESC LIMIT {limit}"
            ),
            schedule.as_str(),
        )
    }

    /// How many runs a schedule has had, of any kind.
    pub fn run_count(&self, schedule: &ScheduleId) -> Result<u32, StoreError> {
        let count: i64 = self.conn().query_row(
            "SELECT COUNT(*) FROM schedule_runs WHERE schedule = ?1",
            params![schedule.as_str()],
            |row| row.get(0),
        )?;
        Ok(u32::try_from(count)?)
    }

    /// What all of a schedule's runs cost together.
    pub fn runs_cost(&self, schedule: &ScheduleId) -> Result<CostTotal, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT cost FROM usage JOIN sessions ON sessions.id = usage.session
             WHERE sessions.schedule = ?1",
        )?;
        let mut rows = stmt.query(params![schedule.as_str()])?;
        let mut total = CostTotal::default();
        while let Some(row) = rows.next()? {
            total.add(json_column(row, 0)?);
        }
        Ok(total)
    }

    /// Runs that were claimed and never started.
    pub fn claimed_runs(&self) -> Result<Vec<RunRecord>, StoreError> {
        self.query_runs(
            &format!("SELECT {RUN_COLUMNS} FROM schedule_runs WHERE kind = ?1 ORDER BY id"),
            "claimed",
        )
    }

    /// Runs whose conversation was made but never sent their message, as when Mosspit closed
    /// in between.
    pub fn unsent_runs(&self) -> Result<Vec<RunRecord>, StoreError> {
        self.query_runs(
            &format!(
                "SELECT {RUN_COLUMNS} FROM schedule_runs
                 WHERE kind = ?1 AND outcome IS NULL AND session IS NOT NULL
                    AND NOT EXISTS (SELECT 1 FROM events WHERE events.session = schedule_runs.session)
                 ORDER BY id"
            ),
            "ran",
        )
    }

    /// Marks a run as late, for one that starts after Mosspit opens again.
    pub fn mark_late(&self, run: i64) -> Result<(), StoreError> {
        self.conn().execute(
            "UPDATE schedule_runs SET late = 1 WHERE id = ?1",
            params![run],
        )?;
        Ok(())
    }

    /// The conversation of a schedule's newest run that has one.
    pub fn latest_run_session(
        &self,
        schedule: &ScheduleId,
    ) -> Result<Option<SessionId>, StoreError> {
        let found: Option<String> = self
            .conn()
            .query_row(
                "SELECT session FROM schedule_runs WHERE schedule = ?1 AND session IS NOT NULL
                 ORDER BY id DESC LIMIT 1",
                params![schedule.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        Ok(found.map(SessionId::new))
    }

    /// The run a conversation belongs to.
    pub fn run_of(&self, session: &SessionId) -> Result<Option<RunRecord>, StoreError> {
        Ok(self
            .query_runs(
                &format!("SELECT {RUN_COLUMNS} FROM schedule_runs WHERE session = ?1"),
                session.as_str(),
            )?
            .pop())
    }

    /// Each schedule's count of runs, its newest run and its newest conversation.
    pub fn run_summaries(&self) -> Result<HashMap<ScheduleId, RunSummary>, StoreError> {
        let conn = self.conn();
        let mut out: HashMap<ScheduleId, RunSummary> = HashMap::new();
        let mut stmt = conn.prepare(
            "SELECT schedule, COUNT(*),
                MAX(CASE WHEN kind = 'ran' THEN at_ms END),
                (SELECT session FROM schedule_runs latest
                    WHERE latest.schedule = r.schedule AND latest.session IS NOT NULL
                    ORDER BY latest.id DESC LIMIT 1)
             FROM schedule_runs r GROUP BY schedule",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let id = ScheduleId::new(row.get::<_, String>(0)?);
            out.insert(
                id,
                RunSummary {
                    count: u32::try_from(row.get::<_, i64>(1)?)?,
                    last: None,
                    last_ran_ms: row.get(2)?,
                    latest_session: row.get::<_, Option<String>>(3)?.map(SessionId::new),
                },
            );
        }
        let mut stmt = conn.prepare(&format!(
            "SELECT {RUN_COLUMNS} FROM schedule_runs
             WHERE id IN (SELECT MAX(id) FROM schedule_runs GROUP BY schedule)"
        ))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let run = run_from_row(row)?;
            if let Some(summary) = out.get_mut(&run.schedule) {
                summary.last = Some(run);
            }
        }
        Ok(out)
    }

    /// The conversations of runs with a turn under way, working or waiting on the person.
    pub fn awake_runs(&self) -> Result<Vec<SessionRecord>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {SESSION_COLUMNS} FROM sessions
             WHERE schedule != '' AND state IN ('thinking', 'tool', 'waiting', 'stop_unconfirmed')
             ORDER BY created_at_ms DESC, id DESC"
        ))?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(session_from_row(row)?);
        }
        Ok(out)
    }

    /// The conversations of a schedule's runs.
    pub fn run_sessions(&self, schedule: &ScheduleId) -> Result<Vec<SessionRecord>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {SESSION_COLUMNS} FROM sessions WHERE schedule = ?1"
        ))?;
        let mut rows = stmt.query(params![schedule.as_str()])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(session_from_row(row)?);
        }
        Ok(out)
    }

    fn query_runs(&self, sql: &str, arg: &str) -> Result<Vec<RunRecord>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(sql)?;
        let mut rows = stmt.query(params![arg])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(run_from_row(row)?);
        }
        Ok(out)
    }

    /// A run's record by its id.
    pub fn run(&self, id: i64) -> Result<Option<RunRecord>, StoreError> {
        let conn = self.conn();
        let found = conn
            .query_row(
                &format!("SELECT {RUN_COLUMNS} FROM schedule_runs WHERE id = ?1"),
                params![id],
                |row| Ok(run_from_row(row)),
            )
            .optional()?;
        found.transpose()
    }
}

fn insert_run(
    conn: &rusqlite::Connection,
    schedule: &ScheduleId,
    run: &NewRun,
) -> Result<i64, StoreError> {
    conn.execute(
        "INSERT INTO schedule_runs (schedule, due_ms, at_ms, kind, late, manual, reason)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            schedule.as_str(),
            run.due_ms,
            run.at_ms,
            enum_to_text(&run.kind)?,
            run.late,
            run.manual,
            run.reason,
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

fn insert_schedule(conn: &rusqlite::Connection, s: &ScheduleRecord) -> Result<(), StoreError> {
    conn.execute(
        "INSERT INTO schedules (id, bot, name, message, repeat, catch_up, paused, pause_reason,
            failures, anchor_ms, from_ms, next_due_ms, done, created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
         ON CONFLICT (id) DO UPDATE SET
            bot = excluded.bot,
            name = excluded.name,
            message = excluded.message,
            repeat = excluded.repeat,
            catch_up = excluded.catch_up,
            paused = excluded.paused,
            pause_reason = excluded.pause_reason,
            failures = excluded.failures,
            anchor_ms = excluded.anchor_ms,
            from_ms = excluded.from_ms,
            next_due_ms = excluded.next_due_ms,
            done = excluded.done,
            updated_at_ms = excluded.updated_at_ms",
        params![
            s.id.as_str(),
            s.bot.as_str(),
            s.name,
            s.message,
            serde_json::to_string(&s.repeat)?,
            enum_to_text(&s.catch_up)?,
            s.paused,
            s.pause_reason,
            s.failures,
            s.anchor_ms,
            s.from_ms,
            s.next_due_ms,
            s.done,
            s.created_at_ms,
            s.updated_at_ms,
        ],
    )
    .map_err(|e| missing_parent(e, format!("bot {}", s.bot)))?;
    Ok(())
}

fn schedule_from_row(row: &Row) -> Result<ScheduleRecord, StoreError> {
    Ok(ScheduleRecord {
        id: ScheduleId::new(row.get::<_, String>(0)?),
        bot: BotId::new(row.get::<_, String>(1)?),
        name: row.get(2)?,
        message: row.get(3)?,
        repeat: json_column(row, 4)?,
        catch_up: enum_from_text(row.get(5)?)?,
        paused: row.get(6)?,
        pause_reason: row.get(7)?,
        failures: row.get(8)?,
        anchor_ms: row.get(9)?,
        from_ms: row.get(10)?,
        next_due_ms: row.get(11)?,
        done: row.get(12)?,
        created_at_ms: row.get(13)?,
        updated_at_ms: row.get(14)?,
    })
}

fn run_from_row(row: &Row) -> Result<RunRecord, StoreError> {
    Ok(RunRecord {
        id: row.get(0)?,
        schedule: ScheduleId::new(row.get::<_, String>(1)?),
        due_ms: row.get(2)?,
        at_ms: row.get(3)?,
        kind: enum_from_text(row.get(4)?)?,
        late: row.get(5)?,
        manual: row.get(6)?,
        session: row.get::<_, Option<String>>(7)?.map(SessionId::new),
        outcome: row
            .get::<_, Option<String>>(8)?
            .map(enum_from_text)
            .transpose()?,
        reason: row.get(9)?,
    })
}
