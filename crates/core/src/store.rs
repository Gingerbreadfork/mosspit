//! The SQLite database that holds everything except secrets.
//!
//! One connection sits behind a mutex, so every call runs alone. Callers pass
//! times in as Unix milliseconds; the store never reads the clock.

use std::collections::BTreeMap;
use std::num::TryFromIntError;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::adapters::local::command::ApprovedCommand;
use crate::attachment::Attachment;
use crate::backend::{Answer, BackendKind, Capabilities};
use crate::cost::{Cost, Price};
use crate::event::{BackendEvent, RequestKind, RequestOutcome, Sender, Usage};
use crate::ids::{AttachmentId, BackendId, BotId, GroupId, RequestId, SessionId, TurnId};
use crate::run_state::RunState;

/// Schema versions in order, each with the SQL that takes the previous version to it.
const MIGRATIONS: &[(i64, &str)] = &[
    (1, SCHEMA_V1),
    (2, SCHEMA_V2),
    (3, SCHEMA_V3),
    (4, SCHEMA_V4),
    (5, SCHEMA_V5),
    (6, SCHEMA_V6),
    (7, SCHEMA_V7),
    (8, SCHEMA_V8),
    (9, SCHEMA_V9),
    (10, SCHEMA_V10),
    (11, SCHEMA_V11),
    (12, SCHEMA_V12),
    (13, SCHEMA_V13),
    (14, SCHEMA_V14),
    (15, SCHEMA_V15),
];

const SCHEMA_V1: &str = "
CREATE TABLE backends (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    label TEXT NOT NULL,
    base_url TEXT NOT NULL,
    key_ref TEXT,
    capabilities TEXT
);

CREATE TABLE sessions (
    id TEXT PRIMARY KEY,
    backend TEXT NOT NULL REFERENCES backends (id),
    remote_id TEXT,
    name TEXT NOT NULL,
    title TEXT NOT NULL,
    model TEXT,
    state TEXT NOT NULL,
    density TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE INDEX sessions_by_backend ON sessions (backend);
CREATE INDEX sessions_by_updated ON sessions (updated_at_ms);

CREATE TABLE events (
    session TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    seq INTEGER NOT NULL,
    remote_seq INTEGER,
    at_ms INTEGER NOT NULL,
    event TEXT NOT NULL,
    PRIMARY KEY (session, seq)
);
CREATE UNIQUE INDEX events_by_remote_seq ON events (session, remote_seq);

CREATE TABLE requests (
    session TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    id TEXT NOT NULL,
    turn TEXT,
    kind TEXT NOT NULL,
    summary TEXT NOT NULL,
    command TEXT,
    asked_at_ms INTEGER NOT NULL,
    answer TEXT,
    answered_at_ms INTEGER,
    PRIMARY KEY (session, id)
);

CREATE TABLE usage (
    session TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    turn TEXT NOT NULL,
    model TEXT,
    usage TEXT NOT NULL,
    cost TEXT NOT NULL,
    at_ms INTEGER NOT NULL,
    PRIMARY KEY (session, turn)
);
CREATE INDEX usage_by_time ON usage (at_ms);

CREATE TABLE prices (
    model TEXT PRIMARY KEY,
    price TEXT NOT NULL
);

CREATE TABLE settings (
    name TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE drafts (
    session TEXT PRIMARY KEY REFERENCES sessions (id) ON DELETE CASCADE,
    body TEXT NOT NULL
);
";

const SCHEMA_V2: &str = "
CREATE TABLE open_turns (
    session TEXT PRIMARY KEY REFERENCES sessions (id) ON DELETE CASCADE,
    turn TEXT NOT NULL,
    cursor INTEGER
);
";

const SCHEMA_V3: &str = "
ALTER TABLE requests ADD COLUMN outcome TEXT;
ALTER TABLE requests ADD COLUMN closed_at_ms INTEGER;
";

// Existing bots keep their name as their look, so no face changes. Usage of a deleted
// trial moves to `kept_usage`, which has no session to cascade from.
const SCHEMA_V4: &str = "
ALTER TABLE sessions ADD COLUMN role TEXT NOT NULL DEFAULT '';
ALTER TABLE sessions ADD COLUMN instructions TEXT NOT NULL DEFAULT '';
ALTER TABLE sessions ADD COLUMN look TEXT NOT NULL DEFAULT '';
ALTER TABLE sessions ADD COLUMN trial INTEGER NOT NULL DEFAULT 0;
UPDATE sessions SET look = name;

CREATE TABLE kept_usage (
    session TEXT NOT NULL,
    turn TEXT NOT NULL,
    model TEXT,
    usage TEXT NOT NULL,
    cost TEXT NOT NULL,
    at_ms INTEGER NOT NULL,
    PRIMARY KEY (session, turn)
);
CREATE INDEX kept_usage_by_time ON kept_usage (at_ms);
";

// A bot becomes its own row with many conversations. Every session that is not a trial
// becomes a bot with the same id, whose current and only conversation it is.
const SCHEMA_V5: &str = "
CREATE TABLE bots (
    id TEXT PRIMARY KEY,
    backend TEXT NOT NULL REFERENCES backends (id),
    name TEXT NOT NULL,
    model TEXT,
    density TEXT NOT NULL,
    role TEXT NOT NULL,
    instructions TEXT NOT NULL,
    look TEXT NOT NULL,
    current TEXT,
    created_at_ms INTEGER NOT NULL
);
CREATE INDEX bots_by_backend ON bots (backend);

ALTER TABLE sessions ADD COLUMN bot TEXT REFERENCES bots (id) ON DELETE CASCADE;
CREATE INDEX sessions_by_bot ON sessions (bot);

INSERT INTO bots (id, backend, name, model, density, role, instructions, look, current,
    created_at_ms)
SELECT id, backend, name, model, density, role, instructions, look, id, created_at_ms
FROM sessions WHERE trial = 0;
UPDATE sessions SET bot = id WHERE trial = 0;

ALTER TABLE kept_usage ADD COLUMN bot TEXT;
";

// The person's messages sent while a bot works, kept until they reach the conversation.
const SCHEMA_V6: &str = "
CREATE TABLE waiting (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    text TEXT NOT NULL,
    stage TEXT NOT NULL,
    after_tool INTEGER NOT NULL DEFAULT 0,
    at_ms INTEGER NOT NULL
);
CREATE INDEX waiting_by_session ON waiting (session, id);
";

// Images and files attached to messages, with their bytes. `place` says whether one is in the
// draft, belongs to a message, or was attached while editing and isn't used yet.
const SCHEMA_V7: &str = "
CREATE TABLE attachments (
    id TEXT PRIMARY KEY,
    session TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    media_type TEXT NOT NULL,
    size INTEGER NOT NULL,
    width INTEGER,
    height INTEGER,
    bytes BLOB NOT NULL,
    place TEXT NOT NULL,
    position INTEGER NOT NULL DEFAULT 0,
    at_ms INTEGER NOT NULL
);
CREATE INDEX attachments_by_session ON attachments (session, place, position);

ALTER TABLE waiting ADD COLUMN attachments TEXT NOT NULL DEFAULT '[]';
";

// The Hermes bots added to each server with their own key's name, and the one each bot and
// conversation runs on. `section` marks a Hermes section conversation, `origin` its source.
const SCHEMA_V8: &str = "
CREATE TABLE hermes_bots (
    backend TEXT NOT NULL REFERENCES backends (id) ON DELETE CASCADE,
    handle TEXT NOT NULL,
    key_ref TEXT,
    added_at_ms INTEGER NOT NULL,
    PRIMARY KEY (backend, handle)
);

ALTER TABLE sessions ADD COLUMN handle TEXT NOT NULL DEFAULT '';
ALTER TABLE sessions ADD COLUMN section INTEGER NOT NULL DEFAULT 0;
ALTER TABLE sessions ADD COLUMN origin TEXT NOT NULL DEFAULT '';
ALTER TABLE bots ADD COLUMN handle TEXT NOT NULL DEFAULT '';
";

// Schedules, and a record of every time one came due. `schedule` marks the conversation of a
// schedule's run, which is listed under its schedule rather than its bot.
const SCHEMA_V9: &str = "
CREATE TABLE schedules (
    id TEXT PRIMARY KEY,
    bot TEXT NOT NULL REFERENCES bots (id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    message TEXT NOT NULL,
    repeat TEXT NOT NULL,
    catch_up TEXT NOT NULL,
    paused INTEGER NOT NULL DEFAULT 0,
    pause_reason TEXT,
    failures INTEGER NOT NULL DEFAULT 0,
    anchor_ms INTEGER NOT NULL,
    from_ms INTEGER NOT NULL,
    next_due_ms INTEGER,
    done INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE INDEX schedules_by_bot ON schedules (bot);

CREATE TABLE schedule_runs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    schedule TEXT NOT NULL REFERENCES schedules (id) ON DELETE CASCADE,
    due_ms INTEGER NOT NULL,
    at_ms INTEGER NOT NULL,
    kind TEXT NOT NULL,
    late INTEGER NOT NULL DEFAULT 0,
    manual INTEGER NOT NULL DEFAULT 0,
    session TEXT REFERENCES sessions (id) ON DELETE SET NULL,
    outcome TEXT,
    reason TEXT NOT NULL DEFAULT ''
);
CREATE INDEX schedule_runs_by_schedule ON schedule_runs (schedule, id);
CREATE INDEX schedule_runs_by_session ON schedule_runs (session);

ALTER TABLE sessions ADD COLUMN schedule TEXT NOT NULL DEFAULT '';
CREATE INDEX sessions_by_schedule ON sessions (schedule, state);
";

/// Each backend's note about Mosspit: whether it is sent, and the person's own text, where
/// none means the default for the backend's kind.
const SCHEMA_V10: &str = "
ALTER TABLE backends ADD COLUMN note_on INTEGER NOT NULL DEFAULT 1;
ALTER TABLE backends ADD COLUMN note TEXT;
";

/// Where a bot on Codex works and what it may do there: its folder, empty for its own, what
/// it may do, and its thinking effort, empty for the model's default.
const SCHEMA_V11: &str = "
ALTER TABLE bots ADD COLUMN folder TEXT NOT NULL DEFAULT '';
ALTER TABLE bots ADD COLUMN access TEXT NOT NULL DEFAULT 'read';
ALTER TABLE bots ADD COLUMN effort TEXT NOT NULL DEFAULT '';
";

/// A backend's agent and the command the person allowed for it, and a bot's chosen agent
/// options. A ChatGPT backend's own path for Codex was written by the person before such a
/// command was asked for, so it is kept as allowed.
const SCHEMA_V12: &str = "
ALTER TABLE backends ADD COLUMN agent TEXT NOT NULL DEFAULT '';
ALTER TABLE backends ADD COLUMN command TEXT;
UPDATE backends SET command = json_object('program', base_url, 'args', json_array('app-server'))
    WHERE kind = 'codex' AND base_url != '';
ALTER TABLE bots ADD COLUMN options TEXT NOT NULL DEFAULT '{}';
";

/// A conversation can hold a move to another backend, which an older Mosspit can't read, so
/// the version rises with nothing else changed.
const SCHEMA_V13: &str = "";

/// Named groups of bots in the person's order, and the group each bot is in. A deleted
/// group's bots are left in none.
const SCHEMA_V14: &str = "
CREATE TABLE groups (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    position INTEGER NOT NULL,
    created_at_ms INTEGER NOT NULL
);

ALTER TABLE bots ADD COLUMN in_group TEXT REFERENCES groups (id) ON DELETE SET NULL;
";

/// The bot that passed a waiting message on, when another bot wrote it. Conversations can
/// also hold messages passed between bots, which an older Mosspit can't read.
const SCHEMA_V15: &str = "
ALTER TABLE waiting ADD COLUMN sender TEXT;
";

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("couldn't encode or decode a stored value: {0}")]
    Json(#[from] serde_json::Error),
    #[error("a number is out of range for the database: {0}")]
    OutOfRange(#[from] TryFromIntError),
    #[error("{0} not found")]
    NotFound(String),
    #[error("{0} is still in use")]
    InUse(String),
    #[error("the request has already been answered")]
    AlreadyAnswered,
    #[error("the database is version {found}, newer than this app knows ({known})")]
    TooNew { found: i64, known: i64 },
    #[error("Mosspit couldn't make a backup of the database before upgrading it: {0}")]
    Backup(String),
}

/// How much room a session's view takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Density {
    Desk,
    Home,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackendRecord {
    pub id: BackendId,
    pub kind: BackendKind,
    pub label: String,
    pub base_url: String,
    /// Name of this backend's entry in the system key store. Never the key itself.
    pub key_ref: Option<String>,
    pub capabilities: Option<Capabilities>,
    /// Whether the note about Mosspit is sent. Saving the backend leaves it as it is.
    pub note_on: bool,
    /// The person's own note, or none for the default. Saving the backend leaves it as it is.
    pub note: Option<String>,
    /// The named agent of an agent backend, or "other". Empty for any other kind.
    pub agent: String,
    /// The program and arguments the person typed and allowed, when there are any.
    pub command: Option<ApprovedCommand>,
}

/// A bot's identity and which of its conversations is the current one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotRecord {
    pub id: BotId,
    pub backend: BackendId,
    pub name: String,
    pub model: Option<String>,
    pub density: Density,
    /// One line saying what the bot is for.
    pub role: String,
    /// How the bot should work and answer, sent to the model with every message.
    pub instructions: String,
    /// The seed the bot's face is drawn from. Empty means the name.
    pub look: String,
    /// The conversation messages go to.
    pub current: Option<SessionId>,
    pub created_at_ms: i64,
    /// The Hermes bot it runs on, empty for the server's default agent.
    pub handle: String,
    /// The folder a bot on Codex works in, empty for its own.
    pub folder: String,
    /// What a bot on Codex may do in its folder, as stored. Read with `Access::parse`, which
    /// refuses any word but the two choices.
    pub access: String,
    /// A bot on Codex's thinking effort, empty for the model's default.
    pub effort: String,
    /// A bot on an agent's chosen value for each of the agent's options, by option id.
    pub options: BTreeMap<String, String>,
    /// The group it is in, if any.
    pub group: Option<GroupId>,
}

/// One conversation. A bot's conversation takes its identity from the bot; only a trial
/// reads the identity fields here. A conversation of a Hermes section has no bot and sends
/// no identity. A schedule's run is its bot's but kept apart from the bot's own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionRecord {
    pub id: SessionId,
    pub backend: BackendId,
    /// The bot this conversation belongs to. None for a trial or a Hermes section conversation.
    pub bot: Option<BotId>,
    /// The backend's own id for the session, when it keeps sessions.
    pub remote_id: Option<String>,
    /// The trial's draft name.
    pub name: String,
    /// The task, taken from the first message.
    pub title: String,
    pub model: Option<String>,
    pub state: RunState,
    pub density: Density,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    /// One line saying what the bot is for.
    pub role: String,
    /// How the bot should work and answer, sent to the model with every message.
    pub instructions: String,
    /// The seed the bot's face is drawn from. Empty means the name.
    pub look: String,
    /// A scratch conversation for trying a draft identity. It is never listed as a bot.
    pub trial: bool,
    /// The Hermes bot the conversation talks to, empty for the server's default agent.
    pub handle: String,
    /// A conversation of the server's Hermes section rather than one of a bot's.
    pub section: bool,
    /// Where the conversation it continues came from, in the server's words. Empty when it
    /// was started here.
    pub origin: String,
    /// The schedule whose run this conversation is, empty for any other. It belongs to its bot
    /// but is not one of the bot's own conversations.
    pub schedule: String,
}

/// A turn that had not ended when it was last heard from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenTurn {
    pub turn: TurnId,
    /// The backend's number for the last event stored from it.
    pub cursor: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StoredEvent {
    /// Position in the session's log, starting at 1.
    pub seq: u64,
    pub remote_seq: Option<u64>,
    pub at_ms: i64,
    pub event: BackendEvent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestRecord {
    pub session: SessionId,
    pub turn: Option<TurnId>,
    pub id: RequestId,
    pub kind: RequestKind,
    pub summary: String,
    pub command: Option<String>,
    pub asked_at_ms: i64,
    pub answer: Option<Answer>,
    pub answered_at_ms: Option<i64>,
    /// How the request ended, once it has.
    pub outcome: Option<RequestOutcome>,
    pub closed_at_ms: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsageRecord {
    pub session: SessionId,
    pub turn: TurnId,
    pub model: Option<String>,
    pub usage: Usage,
    pub cost: Cost,
    pub at_ms: i64,
}

/// A message that has not reached the conversation yet: the person's, or one another bot
/// passed on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaitingRecord {
    pub id: i64,
    pub session: SessionId,
    pub text: String,
    pub attachments: Vec<Attachment>,
    pub stage: WaitingStage,
    /// Whether a tool call finished after the running turn took the message.
    pub after_tool: bool,
    pub at_ms: i64,
    /// The bot that passed the message on, when another bot wrote it.
    pub from: Option<Sender>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitingStage {
    /// Kept for the next turn.
    Held,
    /// To be sent to the running turn once it can be.
    Queued,
    /// Taken by the running turn, which has not read it yet.
    Sent,
    /// Sent to the running turn, which didn't say in time whether it took it. The run's end
    /// decides.
    Unknown,
}

/// Where an attachment is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttachmentPlace {
    /// In the session's draft, waiting to be sent.
    Draft,
    /// Attached while editing a message and not part of any message yet.
    Loose,
    /// Part of a message, sent or waiting.
    Kept,
}

pub struct Store {
    conn: Mutex<Connection>,
}

/// Held by the one copy of Mosspit that has a data folder's database open. The system lets go
/// of it when the process ends, however it ends.
#[derive(Debug)]
pub struct ProfileLock {
    _file: std::fs::File,
}

impl ProfileLock {
    /// Takes the lock file at `path`, or returns none when another process holds it.
    pub fn take(path: &Path) -> std::io::Result<Option<Self>> {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self { _file: file })),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(error)) => Err(error),
        }
    }
}

/// The connection while an event is written. Dropping it makes later writes wait for the disk
/// again.
struct EventConn<'a> {
    conn: MutexGuard<'a, Connection>,
    streamed: bool,
}

impl Drop for EventConn<'_> {
    fn drop(&mut self) {
        if self.streamed {
            // SQLite refuses this only inside a transaction, and the write's has ended by now.
            let _ = self.conn.pragma_update(None, "synchronous", "FULL");
        }
    }
}

impl Store {
    /// Opens or creates the database file and brings its schema up to date.
    /// A file made by a newer version of the app is refused and left untouched. Before an
    /// older file is upgraded, a copy of it is written beside it, named `<file>.before-v<N>`.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        // Check before anything else, because switching to WAL writes to the file.
        let found = check_version(&conn).inspect_err(|error| {
            if let StoreError::TooNew { found, known } = error {
                crate::log::database_too_new(*found, *known);
            }
        })?;
        if found > 0 && found < known_version() {
            back_up(&conn, path, found)
                .inspect_err(|_| crate::log::database_backup_failed(found))?;
            crate::log::database_backed_up(found);
        }
        conn.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get::<_, String>(0))?;
        Self::start(conn)
    }

    pub fn open_in_memory() -> Result<Self, StoreError> {
        Self::start(Connection::open_in_memory()?)
    }

    fn start(mut conn: Connection) -> Result<Self, StoreError> {
        conn.pragma_update(None, "foreign_keys", true)?;
        migrate(&mut conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        // A panic while holding the lock leaves no half-done write: an open
        // transaction rolls back when it is dropped during the unwind.
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The connection for writing `event`. A streamed piece can be lost in a power cut without
    /// harm, so it doesn't wait for the disk. The next write that does wait takes it along.
    fn conn_for(&self, event: &BackendEvent) -> Result<EventConn<'_>, StoreError> {
        let streamed = matches!(
            event,
            BackendEvent::Text { .. }
                | BackendEvent::Reasoning { .. }
                | BackendEvent::ToolProgress { .. }
        );
        let held = EventConn {
            conn: self.conn(),
            streamed,
        };
        if streamed {
            held.conn.pragma_update(None, "synchronous", "NORMAL")?;
        }
        Ok(held)
    }

    // Backends

    pub fn save_backend(&self, backend: &BackendRecord) -> Result<(), StoreError> {
        let capabilities = backend
            .capabilities
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        self.conn().execute(
            "INSERT INTO backends (id, kind, label, base_url, key_ref, capabilities, agent, command)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT (id) DO UPDATE SET
                kind = excluded.kind,
                label = excluded.label,
                base_url = excluded.base_url,
                key_ref = excluded.key_ref,
                capabilities = excluded.capabilities,
                agent = excluded.agent,
                command = excluded.command",
            params![
                backend.id.as_str(),
                enum_to_text(&backend.kind)?,
                backend.label,
                backend.base_url,
                backend.key_ref,
                capabilities,
                backend.agent,
                backend.command.as_ref().map(ApprovedCommand::stored),
            ],
        )?;
        Ok(())
    }

    /// All backends, ordered by label.
    pub fn backends(&self) -> Result<Vec<BackendRecord>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, kind, label, base_url, key_ref, capabilities, note_on, note, agent, command
             FROM backends ORDER BY label, id",
        )?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(backend_from_row(row)?);
        }
        Ok(out)
    }

    /// Sets whether a backend's note is sent, and its text, where none means the default.
    pub fn set_backend_note(
        &self,
        id: &BackendId,
        on: bool,
        note: Option<&str>,
    ) -> Result<(), StoreError> {
        let changed = self.conn().execute(
            "UPDATE backends SET note_on = ?2, note = ?3 WHERE id = ?1",
            params![id.as_str(), on, note],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("backend {id}")));
        }
        Ok(())
    }

    /// Sets a backend's name, address and key reference.
    pub fn update_backend(
        &self,
        id: &BackendId,
        label: &str,
        base_url: &str,
        key_ref: Option<&str>,
    ) -> Result<(), StoreError> {
        let changed = self.conn().execute(
            "UPDATE backends SET label = ?2, base_url = ?3, key_ref = ?4 WHERE id = ?1",
            params![id.as_str(), label, base_url, key_ref],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("backend {id}")));
        }
        Ok(())
    }

    /// Deletes a backend. Refused with `InUse` while any bot or session uses it.
    pub fn delete_backend(&self, id: &BackendId) -> Result<(), StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let sessions: i64 = tx.query_row(
            "SELECT (SELECT COUNT(*) FROM sessions WHERE backend = ?1)
                + (SELECT COUNT(*) FROM bots WHERE backend = ?1)",
            params![id.as_str()],
            |row| row.get(0),
        )?;
        if sessions > 0 {
            return Err(StoreError::InUse(format!("backend {id}")));
        }
        tx.execute("DELETE FROM backends WHERE id = ?1", params![id.as_str()])?;
        tx.commit()?;
        Ok(())
    }

    // Sessions

    /// Inserts or updates a session. An update keeps the stored `created_at_ms` and bot.
    pub fn save_session(&self, session: &SessionRecord) -> Result<(), StoreError> {
        insert_session(&self.conn(), session)
    }

    pub fn session(&self, id: &SessionId) -> Result<Option<SessionRecord>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {SESSION_COLUMNS} FROM sessions WHERE id = ?1"
        ))?;
        let mut rows = stmt.query(params![id.as_str()])?;
        match rows.next()? {
            Some(row) => Ok(Some(session_from_row(row)?)),
            None => Ok(None),
        }
    }

    /// All sessions, most recently updated first.
    pub fn sessions(&self) -> Result<Vec<SessionRecord>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {SESSION_COLUMNS} FROM sessions ORDER BY updated_at_ms DESC, id"
        ))?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(session_from_row(row)?);
        }
        Ok(out)
    }

    /// Sets a session's name, model, role, instructions and look from `session`,
    /// leaving its state and times alone.
    pub fn edit_session(&self, session: &SessionRecord) -> Result<(), StoreError> {
        let id = &session.id;
        let changed = self.conn().execute(
            "UPDATE sessions SET name = ?1, model = ?2, role = ?3, instructions = ?4, look = ?5
             WHERE id = ?6",
            params![
                session.name,
                session.model,
                session.role,
                session.instructions,
                session.look,
                id.as_str()
            ],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("session {id}")));
        }
        Ok(())
    }

    /// Sets a session's run state and moves its `updated_at_ms` to `at_ms`.
    pub fn set_session_state(
        &self,
        id: &SessionId,
        state: RunState,
        at_ms: i64,
    ) -> Result<(), StoreError> {
        let changed = self.conn().execute(
            "UPDATE sessions SET state = ?1, updated_at_ms = ?2 WHERE id = ?3",
            params![enum_to_text(&state)?, at_ms, id.as_str()],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("session {id}")));
        }
        Ok(())
    }

    /// Sets a session whose result has been read to idle. Reading is not activity, so its
    /// `updated_at_ms` stays.
    pub fn mark_read(&self, id: &SessionId) -> Result<(), StoreError> {
        self.conn().execute(
            "UPDATE sessions SET state = ?1 WHERE id = ?2 AND state = ?3",
            params![
                enum_to_text(&RunState::Idle)?,
                id.as_str(),
                enum_to_text(&RunState::Done)?
            ],
        )?;
        Ok(())
    }

    /// Deletes a session with its events, requests, usage and draft.
    pub fn delete_session(&self, id: &SessionId) -> Result<(), StoreError> {
        // The other tables follow through ON DELETE CASCADE.
        self.conn()
            .execute("DELETE FROM sessions WHERE id = ?1", params![id.as_str()])?;
        Ok(())
    }

    /// Deletes a trial session as `delete_session` does, but keeps its usage so the spend
    /// still counts. A session that is not a trial is left alone.
    pub fn delete_trial(&self, id: &SessionId) -> Result<(), StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let trial: Option<bool> = tx
            .query_row(
                "SELECT trial FROM sessions WHERE id = ?1",
                params![id.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        if trial == Some(true) {
            delete_keeping_usage(&tx, id)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Deletes one of a bot's conversations as `delete_session` does, but keeps its usage
    /// under the bot so the spend still counts.
    pub fn delete_conversation(&self, id: &SessionId) -> Result<(), StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        delete_keeping_usage(&tx, id)?;
        tx.commit()?;
        Ok(())
    }

    /// The ids of every trial session.
    pub fn trials(&self) -> Result<Vec<SessionId>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT id FROM sessions WHERE trial = 1 ORDER BY id")?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(SessionId::new(row.get::<_, String>(0)?));
        }
        Ok(out)
    }

    // Bots

    /// Saves a new bot together with its first conversation, which becomes its current one.
    pub fn create_bot(&self, bot: &BotRecord, first: &SessionRecord) -> Result<(), StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        insert_bot(&tx, bot)?;
        insert_session(&tx, first)?;
        tx.execute(
            "UPDATE bots SET current = ?1 WHERE id = ?2",
            params![first.id.as_str(), bot.id.as_str()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Inserts or updates a bot. An update keeps the stored current conversation, group and
    /// `created_at_ms`; `set_current` and `set_bot_group` change those.
    pub fn save_bot(&self, bot: &BotRecord) -> Result<(), StoreError> {
        insert_bot(&self.conn(), bot)
    }

    pub fn bot(&self, id: &BotId) -> Result<Option<BotRecord>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!("SELECT {BOT_COLUMNS} FROM bots WHERE id = ?1"))?;
        let mut rows = stmt.query(params![id.as_str()])?;
        match rows.next()? {
            Some(row) => Ok(Some(bot_from_row(row)?)),
            None => Ok(None),
        }
    }

    /// All bots, the one with the most recent activity in any conversation first.
    pub fn bots(&self) -> Result<Vec<BotRecord>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {BOT_COLUMNS} FROM bots
             ORDER BY COALESCE(
                (SELECT MAX(updated_at_ms) FROM sessions
                    WHERE sessions.bot = bots.id AND sessions.schedule = ''),
                created_at_ms) DESC, id"
        ))?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(bot_from_row(row)?);
        }
        Ok(out)
    }

    /// Makes a conversation its bot's current one.
    pub fn set_current(&self, bot: &BotId, session: &SessionId) -> Result<(), StoreError> {
        let changed = self.conn().execute(
            "UPDATE bots SET current = ?1
             WHERE id = ?2 AND EXISTS (
                SELECT 1 FROM sessions WHERE id = ?1 AND bot = ?2 AND schedule = '')",
            params![session.as_str(), bot.as_str()],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!(
                "conversation {session} of bot {bot}"
            )));
        }
        Ok(())
    }

    /// A bot's own conversations, the most recently active first. Its schedules' runs are not
    /// among them.
    pub fn conversations(&self, bot: &BotId) -> Result<Vec<SessionRecord>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {SESSION_COLUMNS} FROM sessions WHERE bot = ?1 AND schedule = ''
             ORDER BY updated_at_ms DESC, created_at_ms DESC, id DESC"
        ))?;
        let mut rows = stmt.query(params![bot.as_str()])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(session_from_row(row)?);
        }
        Ok(out)
    }

    /// Deletes a bot with all its conversations, the usage kept from deleted ones, and its
    /// schedules with their runs. A run another bot made keeps its usage under that bot.
    /// Returns the conversations deleted.
    pub fn delete_bot(&self, id: &BotId) -> Result<Vec<SessionRecord>, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut deleted = Vec::new();
        {
            let mut stmt = tx.prepare(&format!(
                "SELECT {SESSION_COLUMNS} FROM sessions WHERE bot = ?1
                    OR schedule IN (SELECT id FROM schedules WHERE bot = ?1)"
            ))?;
            let mut rows = stmt.query(params![id.as_str()])?;
            while let Some(row) = rows.next()? {
                deleted.push(session_from_row(row)?);
            }
        }
        for session in deleted.iter().filter(|s| s.bot.as_ref() != Some(id)) {
            delete_keeping_usage(&tx, &session.id)?;
        }
        // Its own conversations follow through ON DELETE CASCADE.
        tx.execute("DELETE FROM bots WHERE id = ?1", params![id.as_str()])?;
        tx.execute(
            "DELETE FROM kept_usage WHERE bot = ?1",
            params![id.as_str()],
        )?;
        tx.commit()?;
        Ok(deleted)
    }

    // Hermes bots

    /// The handles of the Hermes bots added to a server, in the order they were added.
    pub fn hermes_bots(&self, backend: &BackendId) -> Result<Vec<String>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT handle FROM hermes_bots WHERE backend = ?1 ORDER BY added_at_ms, handle",
        )?;
        let mut rows = stmt.query(params![backend.as_str()])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(row.get(0)?);
        }
        Ok(out)
    }

    /// Adds a Hermes bot to a server's list, with the name of its own key when it has one.
    /// Adding one already there only sets its key and keeps its place.
    pub fn add_hermes_bot(
        &self,
        backend: &BackendId,
        handle: &str,
        key_ref: Option<&str>,
        at_ms: i64,
    ) -> Result<(), StoreError> {
        self.conn()
            .execute(
                "INSERT INTO hermes_bots (backend, handle, key_ref, added_at_ms)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (backend, handle) DO UPDATE SET key_ref = excluded.key_ref",
                params![backend.as_str(), handle, key_ref, at_ms],
            )
            .map_err(|e| missing_parent(e, format!("backend {backend}")))?;
        Ok(())
    }

    /// The name of a Hermes bot's own key in the system key store, when it has one.
    pub fn hermes_bot_key(
        &self,
        backend: &BackendId,
        handle: &str,
    ) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT key_ref FROM hermes_bots WHERE backend = ?1 AND handle = ?2",
                params![backend.as_str(), handle],
                |row| row.get(0),
            )
            .optional()?
            .flatten())
    }

    pub fn remove_hermes_bot(&self, backend: &BackendId, handle: &str) -> Result<(), StoreError> {
        self.conn().execute(
            "DELETE FROM hermes_bots WHERE backend = ?1 AND handle = ?2",
            params![backend.as_str(), handle],
        )?;
        Ok(())
    }

    // Events

    /// Appends an event and returns its sequence number. An event whose
    /// `remote_seq` is already stored is not added again; the stored one's
    /// sequence number is returned instead.
    pub fn append_event(
        &self,
        session: &SessionId,
        remote_seq: Option<u64>,
        event: &BackendEvent,
        at_ms: i64,
    ) -> Result<u64, StoreError> {
        let mut held = self.conn_for(event)?;
        let tx = held
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let seq = append(&tx, session, remote_seq, event, at_ms)?;
        tx.commit()?;
        Ok(seq)
    }

    /// Appends an event of the session's open turn and moves the turn's cursor to it,
    /// together, so a restart never resumes from before an event it already has.
    pub fn append_turn_event(
        &self,
        session: &SessionId,
        event: &BackendEvent,
        at_ms: i64,
        cursor: u64,
    ) -> Result<u64, StoreError> {
        let cursor = i64::try_from(cursor)?;
        let mut held = self.conn_for(event)?;
        let tx = held
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let seq = append(&tx, session, None, event, at_ms)?;
        tx.execute(
            "UPDATE open_turns SET cursor = ?2 WHERE session = ?1",
            params![session.as_str(), cursor],
        )?;
        tx.commit()?;
        Ok(seq)
    }

    /// Records the turn a session is running. It replaces any turn recorded before.
    pub fn open_turn(&self, session: &SessionId, turn: &TurnId) -> Result<(), StoreError> {
        self.conn()
            .execute(
                "INSERT INTO open_turns (session, turn, cursor) VALUES (?1, ?2, NULL)
                 ON CONFLICT (session) DO UPDATE SET turn = excluded.turn, cursor = NULL",
                params![session.as_str(), turn.as_str()],
            )
            .map_err(|e| missing_parent(e, format!("session {session}")))?;
        Ok(())
    }

    /// Forgets the session's open turn, once it has ended.
    pub fn close_turn(&self, session: &SessionId) -> Result<(), StoreError> {
        self.conn().execute(
            "DELETE FROM open_turns WHERE session = ?1",
            params![session.as_str()],
        )?;
        Ok(())
    }

    pub fn open_turn_of(&self, session: &SessionId) -> Result<Option<OpenTurn>, StoreError> {
        let found: Option<(String, Option<i64>)> = self
            .conn()
            .query_row(
                "SELECT turn, cursor FROM open_turns WHERE session = ?1",
                params![session.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        found
            .map(|(turn, cursor)| {
                Ok(OpenTurn {
                    turn: TurnId::new(turn),
                    cursor: cursor.map(u64::try_from).transpose()?,
                })
            })
            .transpose()
    }

    /// Up to `limit` events with a sequence number above `after_seq`, oldest first.
    pub fn events_after(
        &self,
        session: &SessionId,
        after_seq: u64,
        limit: usize,
    ) -> Result<Vec<StoredEvent>, StoreError> {
        let after_seq = i64::try_from(after_seq)?;
        // A limit beyond what SQLite can count means no limit.
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT seq, remote_seq, at_ms, event FROM events
             WHERE session = ?1 AND seq > ?2
             ORDER BY seq LIMIT ?3",
        )?;
        let mut rows = stmt.query(params![session.as_str(), after_seq, limit])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(event_from_row(row)?);
        }
        Ok(out)
    }

    /// The highest backend sequence number stored for a session.
    pub fn last_remote_seq(&self, session: &SessionId) -> Result<Option<u64>, StoreError> {
        let seq: Option<i64> = self.conn().query_row(
            "SELECT MAX(remote_seq) FROM events WHERE session = ?1",
            params![session.as_str()],
            |row| row.get(0),
        )?;
        Ok(seq.map(u64::try_from).transpose()?)
    }

    /// Removes a session's events. Its requests and usage stay, and the next
    /// event is numbered 1 again.
    pub fn clear_events(&self, session: &SessionId) -> Result<(), StoreError> {
        self.conn().execute(
            "DELETE FROM events WHERE session = ?1",
            params![session.as_str()],
        )?;
        Ok(())
    }

    // Requests

    /// Records a request. A request already stored for the same session and id is left as it is.
    pub fn record_request(&self, request: &RequestRecord) -> Result<(), StoreError> {
        let answer = request
            .answer
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let outcome = request.outcome.as_ref().map(enum_to_text).transpose()?;
        self.conn()
            .execute(
                "INSERT INTO requests (session, id, turn, kind, summary, command,
                    asked_at_ms, answer, answered_at_ms, outcome, closed_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT (session, id) DO NOTHING",
                params![
                    request.session.as_str(),
                    request.id.as_str(),
                    request.turn.as_ref().map(TurnId::as_str),
                    enum_to_text(&request.kind)?,
                    request.summary,
                    request.command,
                    request.asked_at_ms,
                    answer,
                    request.answered_at_ms,
                    outcome,
                    request.closed_at_ms,
                ],
            )
            .map_err(|e| missing_parent(e, format!("session {}", request.session)))?;
        Ok(())
    }

    /// Stores the answer to a request. A request can be answered only once.
    pub fn record_answer(
        &self,
        session: &SessionId,
        id: &RequestId,
        answer: &Answer,
        at_ms: i64,
    ) -> Result<(), StoreError> {
        let json = serde_json::to_string(answer)?;
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let stored: Option<Option<String>> = tx
            .query_row(
                "SELECT answer FROM requests WHERE session = ?1 AND id = ?2",
                params![session.as_str(), id.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        match stored {
            None => return Err(StoreError::NotFound(format!("request {id}"))),
            Some(Some(_)) => return Err(StoreError::AlreadyAnswered),
            Some(None) => {}
        }
        tx.execute(
            "UPDATE requests SET answer = ?1, answered_at_ms = ?2
             WHERE session = ?3 AND id = ?4",
            params![json, at_ms, session.as_str(), id.as_str()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Records how a request ended. A request that is already closed keeps its first outcome.
    pub fn record_outcome(
        &self,
        session: &SessionId,
        id: &RequestId,
        outcome: RequestOutcome,
        at_ms: i64,
    ) -> Result<(), StoreError> {
        self.conn().execute(
            "UPDATE requests SET outcome = ?1, closed_at_ms = ?2
             WHERE session = ?3 AND id = ?4 AND closed_at_ms IS NULL",
            params![
                enum_to_text(&outcome)?,
                at_ms,
                session.as_str(),
                id.as_str()
            ],
        )?;
        Ok(())
    }

    /// Closes every request of a session that is still open, as when its turn ends.
    pub fn close_open_requests(
        &self,
        session: &SessionId,
        outcome: RequestOutcome,
        at_ms: i64,
    ) -> Result<(), StoreError> {
        self.conn().execute(
            "UPDATE requests SET outcome = ?1, closed_at_ms = ?2
             WHERE session = ?3 AND closed_at_ms IS NULL",
            params![enum_to_text(&outcome)?, at_ms, session.as_str()],
        )?;
        Ok(())
    }

    /// A session's requests, most recently asked first.
    pub fn requests(&self, session: &SessionId) -> Result<Vec<RequestRecord>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT session, id, turn, kind, summary, command, asked_at_ms, answer,
                answered_at_ms, outcome, closed_at_ms
             FROM requests WHERE session = ?1
             ORDER BY asked_at_ms DESC, rowid DESC",
        )?;
        let mut rows = stmt.query(params![session.as_str()])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(request_from_row(row)?);
        }
        Ok(out)
    }

    // Usage

    /// Records a turn's usage. A second record for the same turn replaces the first.
    pub fn record_usage(&self, usage: &UsageRecord) -> Result<(), StoreError> {
        self.conn()
            .execute(
                "INSERT INTO usage (session, turn, model, usage, cost, at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (session, turn) DO UPDATE SET
                    model = excluded.model,
                    usage = excluded.usage,
                    cost = excluded.cost,
                    at_ms = excluded.at_ms",
                params![
                    usage.session.as_str(),
                    usage.turn.as_str(),
                    usage.model,
                    serde_json::to_string(&usage.usage)?,
                    serde_json::to_string(&usage.cost)?,
                    usage.at_ms,
                ],
            )
            .map_err(|e| missing_parent(e, format!("session {}", usage.session)))?;
        Ok(())
    }

    /// Records usage that belongs to no session. A second record for the same turn replaces
    /// the first.
    pub fn record_kept_usage(&self, usage: &UsageRecord) -> Result<(), StoreError> {
        self.conn().execute(
            "INSERT OR REPLACE INTO kept_usage (session, turn, model, usage, cost, at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                usage.session.as_str(),
                usage.turn.as_str(),
                usage.model,
                serde_json::to_string(&usage.usage)?,
                serde_json::to_string(&usage.cost)?,
                usage.at_ms,
            ],
        )?;
        Ok(())
    }

    /// A session's usage, oldest first.
    pub fn usage_for(&self, session: &SessionId) -> Result<Vec<UsageRecord>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT session, turn, model, usage, cost, at_ms FROM usage
             WHERE session = ?1 ORDER BY at_ms, turn",
        )?;
        let mut rows = stmt.query(params![session.as_str()])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(usage_from_row(row)?);
        }
        Ok(out)
    }

    /// The usage of every conversation of a bot, including deleted ones, oldest first.
    pub fn usage_for_bot(&self, bot: &BotId) -> Result<Vec<UsageRecord>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT usage.session, turn, usage.model, usage, cost, at_ms FROM usage
                JOIN sessions ON sessions.id = usage.session WHERE sessions.bot = ?1
             UNION ALL
             SELECT session, turn, model, usage, cost, at_ms FROM kept_usage WHERE bot = ?1
             ORDER BY at_ms, session, turn",
        )?;
        let mut rows = stmt.query(params![bot.as_str()])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(usage_from_row(row)?);
        }
        Ok(out)
    }

    /// Usage of every session at or after `since_ms`, oldest first. It includes the usage
    /// kept from deleted trials and conversations.
    pub fn usage_since(&self, since_ms: i64) -> Result<Vec<UsageRecord>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT session, turn, model, usage, cost, at_ms FROM usage WHERE at_ms >= ?1
             UNION ALL
             SELECT session, turn, model, usage, cost, at_ms FROM kept_usage WHERE at_ms >= ?1
             ORDER BY at_ms, session, turn",
        )?;
        let mut rows = stmt.query(params![since_ms])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(usage_from_row(row)?);
        }
        Ok(out)
    }

    /// Sets the cost of a turn already recorded, whether its session is live or deleted.
    pub fn set_usage_cost(
        &self,
        session: &SessionId,
        turn: &TurnId,
        cost: &Cost,
    ) -> Result<(), StoreError> {
        let cost = serde_json::to_string(cost)?;
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for table in ["usage", "kept_usage"] {
            tx.execute(
                &format!("UPDATE {table} SET cost = ?1 WHERE session = ?2 AND turn = ?3"),
                params![cost, session.as_str(), turn.as_str()],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    // Prices

    pub fn save_price(&self, model: &str, price: &Price) -> Result<(), StoreError> {
        self.conn().execute(
            "INSERT INTO prices (model, price) VALUES (?1, ?2)
             ON CONFLICT (model) DO UPDATE SET price = excluded.price",
            params![model, serde_json::to_string(price)?],
        )?;
        Ok(())
    }

    /// All prices, ordered by model.
    pub fn prices(&self) -> Result<Vec<(String, Price)>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT model, price FROM prices ORDER BY model")?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let model: String = row.get(0)?;
            let price: String = row.get(1)?;
            out.push((model, serde_json::from_str(&price)?));
        }
        Ok(out)
    }

    pub fn delete_price(&self, model: &str) -> Result<(), StoreError> {
        self.conn()
            .execute("DELETE FROM prices WHERE model = ?1", params![model])?;
        Ok(())
    }

    // Settings and drafts

    pub fn setting(&self, key: &str) -> Result<Option<String>, StoreError> {
        let value = self
            .conn()
            .query_row(
                "SELECT value FROM settings WHERE name = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()?;
        Ok(value)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), StoreError> {
        self.conn().execute(
            "INSERT INTO settings (name, value) VALUES (?1, ?2)
             ON CONFLICT (name) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    // Waiting messages

    /// Keeps a message sent while the bot works and returns its id.
    pub fn add_waiting(
        &self,
        session: &SessionId,
        text: &str,
        stage: WaitingStage,
        at_ms: i64,
    ) -> Result<i64, StoreError> {
        self.add_waiting_with(session, text, &[], stage, at_ms)
    }

    /// As `add_waiting`, for a message with attachments, which then belong to it.
    pub fn add_waiting_with(
        &self,
        session: &SessionId,
        text: &str,
        attachments: &[Attachment],
        stage: WaitingStage,
        at_ms: i64,
    ) -> Result<i64, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO waiting (session, text, stage, at_ms, attachments)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                session.as_str(),
                text,
                enum_to_text(&stage)?,
                at_ms,
                serde_json::to_string(attachments)?
            ],
        )
        .map_err(|e| missing_parent(e, format!("session {session}")))?;
        let id = tx.last_insert_rowid();
        let ids: Vec<&AttachmentId> = attachments.iter().map(|a| &a.id).collect();
        set_place(&tx, &ids, AttachmentPlace::Kept)?;
        tx.commit()?;
        Ok(id)
    }

    /// Keeps a message another bot passed on, to be sent when the bot it went to is free.
    /// Returns its id.
    pub fn add_passed(
        &self,
        session: &SessionId,
        text: &str,
        from: &Sender,
        at_ms: i64,
    ) -> Result<i64, StoreError> {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO waiting (session, text, stage, at_ms, sender)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                session.as_str(),
                text,
                enum_to_text(&WaitingStage::Held)?,
                at_ms,
                serde_json::to_string(from)?
            ],
        )
        .map_err(|e| missing_parent(e, format!("session {session}")))?;
        Ok(conn.last_insert_rowid())
    }

    /// A session's waiting messages, oldest first.
    pub fn waiting(&self, session: &SessionId) -> Result<Vec<WaitingRecord>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, session, text, stage, after_tool, at_ms, attachments, sender FROM waiting
             WHERE session = ?1 ORDER BY id",
        )?;
        let mut rows = stmt.query(params![session.as_str()])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(WaitingRecord {
                id: row.get(0)?,
                session: SessionId::new(row.get::<_, String>(1)?),
                text: row.get(2)?,
                stage: enum_from_text(row.get(3)?)?,
                after_tool: row.get(4)?,
                at_ms: row.get(5)?,
                attachments: json_column(row, 6)?,
                from: optional_json_column(row, 7)?,
            });
        }
        Ok(out)
    }

    pub fn set_waiting_stage(&self, ids: &[i64], stage: WaitingStage) -> Result<(), StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let stage = enum_to_text(&stage)?;
        for id in ids {
            tx.execute(
                "UPDATE waiting SET stage = ?2 WHERE id = ?1",
                params![id, stage],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Notes that a tool call finished after the running turn took these messages.
    pub fn mark_after_tool(&self, ids: &[i64]) -> Result<(), StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for id in ids {
            tx.execute(
                "UPDATE waiting SET after_tool = 1 WHERE id = ?1",
                params![id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn remove_waiting(&self, ids: &[i64]) -> Result<(), StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        remove_waiting(&tx, ids)?;
        tx.commit()?;
        Ok(())
    }

    /// Appends an event that brings waiting messages into the conversation, and lets go of
    /// them, together. Returns the event's sequence number.
    pub fn append_landing(
        &self,
        session: &SessionId,
        event: &BackendEvent,
        at_ms: i64,
        landed: &[i64],
    ) -> Result<u64, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let seq = append(&tx, session, None, event, at_ms)?;
        remove_waiting(&tx, landed)?;
        tx.commit()?;
        Ok(seq)
    }

    /// Lets go of waiting messages and saves the draft they were put back into, together.
    pub fn return_waiting(
        &self,
        session: &SessionId,
        ids: &[i64],
        draft: &str,
    ) -> Result<(), StoreError> {
        self.return_waiting_with(session, ids, draft, &[])
    }

    /// As `return_waiting`, also putting the messages' attachments back in the draft, ahead
    /// of those already there.
    pub fn return_waiting_with(
        &self,
        session: &SessionId,
        ids: &[i64],
        draft: &str,
        attachments: &[&AttachmentId],
    ) -> Result<(), StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        remove_waiting(&tx, ids)?;
        let first: i64 = tx.query_row(
            "SELECT COALESCE(MIN(position), 0) FROM attachments
             WHERE session = ?1 AND place = 'draft'",
            params![session.as_str()],
            |row| row.get(0),
        )?;
        let start = first - i64::try_from(attachments.len())?;
        for (offset, id) in (0_i64..).zip(attachments) {
            tx.execute(
                "UPDATE attachments SET place = 'draft', position = ?2 WHERE id = ?1",
                params![id.as_str(), start + offset],
            )?;
        }
        tx.execute(
            "INSERT INTO drafts (session, body) VALUES (?1, ?2)
             ON CONFLICT (session) DO UPDATE SET body = excluded.body",
            params![session.as_str(), draft],
        )
        .map_err(|e| missing_parent(e, format!("session {session}")))?;
        tx.commit()?;
        Ok(())
    }

    // Attachments

    /// Stores an attachment with its bytes. One put in the draft goes after those there.
    pub fn add_attachment(
        &self,
        session: &SessionId,
        attachment: &Attachment,
        bytes: &[u8],
        place: AttachmentPlace,
        at_ms: i64,
    ) -> Result<(), StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let position: i64 = tx.query_row(
            "SELECT COALESCE(MAX(position), 0) + 1 FROM attachments
             WHERE session = ?1 AND place = 'draft'",
            params![session.as_str()],
            |row| row.get(0),
        )?;
        tx.execute(
            "INSERT INTO attachments (id, session, kind, name, media_type, size, width, height,
                bytes, place, position, at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                attachment.id.as_str(),
                session.as_str(),
                enum_to_text(&attachment.kind)?,
                attachment.name,
                attachment.media_type,
                i64::try_from(attachment.size)?,
                attachment.width,
                attachment.height,
                bytes,
                enum_to_text(&place)?,
                position,
                at_ms,
            ],
        )
        .map_err(|e| missing_parent(e, format!("session {session}")))?;
        tx.commit()?;
        Ok(())
    }

    /// The attachments in a session's draft, in the order they were added.
    pub fn draft_attachments(&self, session: &SessionId) -> Result<Vec<Attachment>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {ATTACHMENT_COLUMNS} FROM attachments
             WHERE session = ?1 AND place = 'draft' ORDER BY position, at_ms, id"
        ))?;
        let mut rows = stmt.query(params![session.as_str()])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(attachment_from_row(row)?);
        }
        Ok(out)
    }

    /// An attachment with the session it belongs to and where it is.
    pub fn attachment(
        &self,
        id: &AttachmentId,
    ) -> Result<Option<(SessionId, Attachment, AttachmentPlace)>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {ATTACHMENT_COLUMNS}, session, place FROM attachments WHERE id = ?1"
        ))?;
        let mut rows = stmt.query(params![id.as_str()])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let session = SessionId::new(row.get::<_, String>(8)?);
        let place = enum_from_text(row.get(9)?)?;
        Ok(Some((session, attachment_from_row(row)?, place)))
    }

    pub fn attachment_bytes(&self, id: &AttachmentId) -> Result<Option<Vec<u8>>, StoreError> {
        let bytes = self
            .conn()
            .query_row(
                "SELECT bytes FROM attachments WHERE id = ?1",
                params![id.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        Ok(bytes)
    }

    pub fn set_attachment_place(
        &self,
        ids: &[&AttachmentId],
        place: AttachmentPlace,
    ) -> Result<(), StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        set_place(&tx, ids, place)?;
        tx.commit()?;
        Ok(())
    }

    pub fn delete_attachments(&self, ids: &[&AttachmentId]) -> Result<(), StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for id in ids {
            tx.execute(
                "DELETE FROM attachments WHERE id = ?1",
                params![id.as_str()],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Deletes the attachments added while editing that no message took.
    pub fn delete_loose_attachments(&self) -> Result<(), StoreError> {
        self.conn()
            .execute("DELETE FROM attachments WHERE place = 'loose'", [])?;
        Ok(())
    }

    /// How many attachments a session has stored, wherever they are.
    pub fn attachment_count(&self, session: &SessionId) -> Result<u64, StoreError> {
        let count: i64 = self.conn().query_row(
            "SELECT COUNT(*) FROM attachments WHERE session = ?1",
            params![session.as_str()],
            |row| row.get(0),
        )?;
        Ok(u64::try_from(count)?)
    }

    pub fn draft(&self, session: &SessionId) -> Result<Option<String>, StoreError> {
        let body = self
            .conn()
            .query_row(
                "SELECT body FROM drafts WHERE session = ?1",
                params![session.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        Ok(body)
    }

    /// Saves the unsent text for a session. Empty text removes the draft.
    pub fn set_draft(&self, session: &SessionId, text: &str) -> Result<(), StoreError> {
        let conn = self.conn();
        if text.is_empty() {
            conn.execute(
                "DELETE FROM drafts WHERE session = ?1",
                params![session.as_str()],
            )?;
            return Ok(());
        }
        conn.execute(
            "INSERT INTO drafts (session, body) VALUES (?1, ?2)
             ON CONFLICT (session) DO UPDATE SET body = excluded.body",
            params![session.as_str(), text],
        )
        .map_err(|e| missing_parent(e, format!("session {session}")))?;
        Ok(())
    }
}

const SESSION_COLUMNS: &str = "id, backend, remote_id, name, title, model, state, density,
    created_at_ms, updated_at_ms, role, instructions, look, trial, bot, handle, section, origin,
    schedule";

const ATTACHMENT_COLUMNS: &str = "id, kind, name, media_type, size, width, height, at_ms";

fn attachment_from_row(row: &Row) -> Result<Attachment, StoreError> {
    Ok(Attachment {
        id: AttachmentId::new(row.get::<_, String>(0)?),
        kind: enum_from_text(row.get(1)?)?,
        name: row.get(2)?,
        media_type: row.get(3)?,
        size: u64::try_from(row.get::<_, i64>(4)?)?,
        width: row.get(5)?,
        height: row.get(6)?,
    })
}

fn set_place(
    tx: &rusqlite::Transaction<'_>,
    ids: &[&AttachmentId],
    place: AttachmentPlace,
) -> Result<(), StoreError> {
    let place = enum_to_text(&place)?;
    for id in ids {
        tx.execute(
            "UPDATE attachments SET place = ?2 WHERE id = ?1",
            params![id.as_str(), place],
        )?;
    }
    Ok(())
}

const BOT_COLUMNS: &str = "id, backend, name, model, density, role, instructions, look, current,
    created_at_ms, handle, folder, access, effort, options, in_group";

fn insert_session(conn: &Connection, session: &SessionRecord) -> Result<(), StoreError> {
    conn.execute(
        "INSERT INTO sessions (id, backend, remote_id, name, title, model, state,
            density, created_at_ms, updated_at_ms, role, instructions, look, trial, bot, handle,
            section, origin, schedule)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18,
            ?19)
         ON CONFLICT (id) DO UPDATE SET
            backend = excluded.backend,
            remote_id = excluded.remote_id,
            name = excluded.name,
            title = excluded.title,
            model = excluded.model,
            state = excluded.state,
            density = excluded.density,
            updated_at_ms = excluded.updated_at_ms,
            role = excluded.role,
            instructions = excluded.instructions,
            look = excluded.look,
            trial = excluded.trial,
            handle = excluded.handle,
            section = excluded.section,
            origin = excluded.origin,
            schedule = excluded.schedule",
        params![
            session.id.as_str(),
            session.backend.as_str(),
            session.remote_id,
            session.name,
            session.title,
            session.model,
            enum_to_text(&session.state)?,
            enum_to_text(&session.density)?,
            session.created_at_ms,
            session.updated_at_ms,
            session.role,
            session.instructions,
            session.look,
            session.trial,
            session.bot.as_ref().map(BotId::as_str),
            session.handle,
            session.section,
            session.origin,
            session.schedule,
        ],
    )
    .map_err(|e| {
        let parent = match &session.bot {
            Some(bot) => format!("backend {} or bot {bot}", session.backend),
            None => format!("backend {}", session.backend),
        };
        missing_parent(e, parent)
    })?;
    Ok(())
}

fn insert_bot(conn: &Connection, bot: &BotRecord) -> Result<(), StoreError> {
    conn.execute(
        "INSERT INTO bots (id, backend, name, model, density, role, instructions, look,
            current, created_at_ms, handle, folder, access, effort, options, in_group)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
         ON CONFLICT (id) DO UPDATE SET
            backend = excluded.backend,
            name = excluded.name,
            model = excluded.model,
            density = excluded.density,
            role = excluded.role,
            instructions = excluded.instructions,
            look = excluded.look,
            handle = excluded.handle,
            folder = excluded.folder,
            access = excluded.access,
            effort = excluded.effort,
            options = excluded.options",
        params![
            bot.id.as_str(),
            bot.backend.as_str(),
            bot.name,
            bot.model,
            enum_to_text(&bot.density)?,
            bot.role,
            bot.instructions,
            bot.look,
            bot.current.as_ref().map(SessionId::as_str),
            bot.created_at_ms,
            bot.handle,
            bot.folder,
            bot.access,
            bot.effort,
            serde_json::to_string(&bot.options)?,
            bot.group.as_ref().map(GroupId::as_str),
        ],
    )
    .map_err(|e| {
        let parent = match &bot.group {
            Some(group) => format!("backend {} or group {group}", bot.backend),
            None => format!("backend {}", bot.backend),
        };
        missing_parent(e, parent)
    })?;
    Ok(())
}

/// Deletes a session inside a transaction, moving its usage to `kept_usage` first.
fn delete_keeping_usage(tx: &rusqlite::Transaction<'_>, id: &SessionId) -> Result<(), StoreError> {
    tx.execute(
        "INSERT OR REPLACE INTO kept_usage (session, turn, model, usage, cost, at_ms, bot)
         SELECT usage.session, turn, usage.model, usage, cost, at_ms, sessions.bot
         FROM usage JOIN sessions ON sessions.id = usage.session WHERE usage.session = ?1",
        params![id.as_str()],
    )?;
    tx.execute("DELETE FROM sessions WHERE id = ?1", params![id.as_str()])?;
    Ok(())
}

fn remove_waiting(tx: &rusqlite::Transaction<'_>, ids: &[i64]) -> Result<(), StoreError> {
    for id in ids {
        tx.execute("DELETE FROM waiting WHERE id = ?1", params![id])?;
    }
    Ok(())
}

/// The schema version this build of Mosspit brings every database to.
pub fn schema_version() -> i64 {
    known_version()
}

fn known_version() -> i64 {
    MIGRATIONS.last().map_or(0, |(version, _)| *version)
}

/// Appends an event inside a transaction and returns its sequence number.
fn append(
    tx: &rusqlite::Transaction<'_>,
    session: &SessionId,
    remote_seq: Option<u64>,
    event: &BackendEvent,
    at_ms: i64,
) -> Result<u64, StoreError> {
    let remote_seq = remote_seq.map(i64::try_from).transpose()?;
    let json = serde_json::to_string(event)?;
    if let Some(remote_seq) = remote_seq {
        let stored: Option<i64> = tx
            .query_row(
                "SELECT seq FROM events WHERE session = ?1 AND remote_seq = ?2",
                params![session.as_str(), remote_seq],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(seq) = stored {
            return Ok(u64::try_from(seq)?);
        }
    }
    let seq: i64 = tx.query_row(
        "SELECT COALESCE(MAX(seq), 0) + 1 FROM events WHERE session = ?1",
        params![session.as_str()],
        |row| row.get(0),
    )?;
    tx.execute(
        "INSERT INTO events (session, seq, remote_seq, at_ms, event)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![session.as_str(), seq, remote_seq, at_ms, json],
    )
    .map_err(|e| missing_parent(e, format!("session {session}")))?;
    Ok(u64::try_from(seq)?)
}

/// Writes a consistent copy of the database beside it before an upgrade from `version`.
/// It is written under a temporary name first, so an older copy is only replaced by a whole one.
fn back_up(conn: &Connection, path: &Path, version: i64) -> Result<(), StoreError> {
    let failed = |error: &dyn std::fmt::Display| StoreError::Backup(error.to_string());
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".before-v{version}"));
    let target = std::path::PathBuf::from(name);
    let mut partial = target.clone().into_os_string();
    partial.push(".partial");
    let partial = std::path::PathBuf::from(partial);
    let partial_text = partial
        .to_str()
        .ok_or_else(|| StoreError::Backup("the file's path isn't valid text".into()))?;
    match std::fs::remove_file(&partial) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(failed(&error)),
    }
    conn.execute("VACUUM INTO ?1", params![partial_text])
        .map_err(|error| failed(&error))?;
    std::fs::rename(&partial, &target).map_err(|error| {
        let _ = std::fs::remove_file(&partial);
        failed(&error)
    })
}

fn user_version(conn: &Connection) -> Result<i64, StoreError> {
    Ok(conn.pragma_query_value(None, "user_version", |row| row.get(0))?)
}

fn check_version(conn: &Connection) -> Result<i64, StoreError> {
    let found = user_version(conn)?;
    let known = known_version();
    if found > known {
        return Err(StoreError::TooNew { found, known });
    }
    Ok(found)
}

/// Runs the migrations the database hasn't had yet, all in one transaction.
fn migrate(conn: &mut Connection) -> Result<(), StoreError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let current = check_version(&tx)?;
    if current == known_version() {
        return Ok(());
    }
    for &(version, sql) in MIGRATIONS {
        if version > current {
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", version)?;
        }
    }
    tx.commit()?;
    crate::log::database_migrated(current, known_version());
    Ok(())
}

/// Turns a foreign key failure into `NotFound` for the missing parent row.
fn missing_parent(err: rusqlite::Error, parent: String) -> StoreError {
    if err.sqlite_extended_error_code() == Some(rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY) {
        StoreError::NotFound(parent)
    } else {
        StoreError::Sqlite(err)
    }
}

/// The serde name of a unit enum variant, such as "open_ai".
fn enum_to_text<T: Serialize>(value: &T) -> Result<String, StoreError> {
    match serde_json::to_value(value)? {
        serde_json::Value::String(text) => Ok(text),
        _ => Err(
            <serde_json::Error as serde::ser::Error>::custom("expected a unit enum variant").into(),
        ),
    }
}

fn enum_from_text<T: DeserializeOwned>(text: String) -> Result<T, StoreError> {
    Ok(serde_json::from_value(serde_json::Value::String(text))?)
}

fn json_column<T: DeserializeOwned>(row: &Row, index: usize) -> Result<T, StoreError> {
    let text: String = row.get(index)?;
    Ok(serde_json::from_str(&text)?)
}

fn optional_json_column<T: DeserializeOwned>(
    row: &Row,
    index: usize,
) -> Result<Option<T>, StoreError> {
    let text: Option<String> = row.get(index)?;
    Ok(text.as_deref().map(serde_json::from_str).transpose()?)
}

fn backend_from_row(row: &Row) -> Result<BackendRecord, StoreError> {
    Ok(BackendRecord {
        id: BackendId::new(row.get::<_, String>(0)?),
        kind: enum_from_text(row.get(1)?)?,
        label: row.get(2)?,
        base_url: row.get(3)?,
        key_ref: row.get(4)?,
        capabilities: optional_json_column(row, 5)?,
        note_on: row.get(6)?,
        note: row.get(7)?,
        agent: row.get(8)?,
        command: row
            .get::<_, Option<String>>(9)?
            .as_deref()
            .and_then(ApprovedCommand::from_store),
    })
}

fn session_from_row(row: &Row) -> Result<SessionRecord, StoreError> {
    Ok(SessionRecord {
        id: SessionId::new(row.get::<_, String>(0)?),
        backend: BackendId::new(row.get::<_, String>(1)?),
        remote_id: row.get(2)?,
        name: row.get(3)?,
        title: row.get(4)?,
        model: row.get(5)?,
        state: enum_from_text(row.get(6)?)?,
        density: enum_from_text(row.get(7)?)?,
        created_at_ms: row.get(8)?,
        updated_at_ms: row.get(9)?,
        role: row.get(10)?,
        instructions: row.get(11)?,
        look: row.get(12)?,
        trial: row.get(13)?,
        bot: row.get::<_, Option<String>>(14)?.map(BotId::new),
        handle: row.get(15)?,
        section: row.get(16)?,
        origin: row.get(17)?,
        schedule: row.get(18)?,
    })
}

fn bot_from_row(row: &Row) -> Result<BotRecord, StoreError> {
    Ok(BotRecord {
        id: BotId::new(row.get::<_, String>(0)?),
        backend: BackendId::new(row.get::<_, String>(1)?),
        name: row.get(2)?,
        model: row.get(3)?,
        density: enum_from_text(row.get(4)?)?,
        role: row.get(5)?,
        instructions: row.get(6)?,
        look: row.get(7)?,
        current: row.get::<_, Option<String>>(8)?.map(SessionId::new),
        created_at_ms: row.get(9)?,
        handle: row.get(10)?,
        folder: row.get(11)?,
        access: row.get(12)?,
        effort: row.get(13)?,
        options: json_column(row, 14)?,
        group: row.get::<_, Option<String>>(15)?.map(GroupId::new),
    })
}

fn event_from_row(row: &Row) -> Result<StoredEvent, StoreError> {
    let remote_seq: Option<i64> = row.get(1)?;
    Ok(StoredEvent {
        seq: u64::try_from(row.get::<_, i64>(0)?)?,
        remote_seq: remote_seq.map(u64::try_from).transpose()?,
        at_ms: row.get(2)?,
        event: json_column(row, 3)?,
    })
}

fn request_from_row(row: &Row) -> Result<RequestRecord, StoreError> {
    Ok(RequestRecord {
        session: SessionId::new(row.get::<_, String>(0)?),
        id: RequestId::new(row.get::<_, String>(1)?),
        turn: row.get::<_, Option<String>>(2)?.map(TurnId::new),
        kind: enum_from_text(row.get(3)?)?,
        summary: row.get(4)?,
        command: row.get(5)?,
        asked_at_ms: row.get(6)?,
        answer: optional_json_column(row, 7)?,
        answered_at_ms: row.get(8)?,
        outcome: row
            .get::<_, Option<String>>(9)?
            .map(enum_from_text)
            .transpose()?,
        closed_at_ms: row.get(10)?,
    })
}

fn usage_from_row(row: &Row) -> Result<UsageRecord, StoreError> {
    Ok(UsageRecord {
        session: SessionId::new(row.get::<_, String>(0)?),
        turn: TurnId::new(row.get::<_, String>(1)?),
        model: row.get(2)?,
        usage: json_column(row, 3)?,
        cost: json_column(row, 4)?,
        at_ms: row.get(5)?,
    })
}

mod groups;
mod schedules;

pub use groups::GroupRecord;
pub use schedules::{Change, NewRun, RunKind, RunOutcome, RunRecord, RunSummary, ScheduleRecord};

#[cfg(test)]
mod tests;
