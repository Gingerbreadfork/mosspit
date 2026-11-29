//! Backends on the Claude Code the person installed and signed in to themselves: finding it,
//! what it says of the account, each turn's cost, and stopping it when Mosspit quits.

use std::path::PathBuf;

use super::*;
use crate::adapters::claude::{
    self, ClaudeBackend, ClaudeConfig, ClaudeModel, Launch, Launcher, NoClaude, find_claude,
};
use crate::adapters::codex::Access;
use crate::adapters::local::command::{ApprovedCommand, TypedCommand};

const ONE_ONLY: &str = "Mosspit already has a Claude Code backend, and one is all it needs.";
const NOT_CLAUDE: &str = "That backend doesn't run Claude Code.";
/// The folder Claude Code is started in to read the account, beside the bots' own folders.
const STATUS_FOLDER: &str = "status";

/// Finds and starts Claude Code, given the path the person gave or an empty one.
pub type ClaudeLauncherFor = Arc<dyn Fn(&str) -> Arc<dyn Launcher> + Send + Sync>;

/// How Claude Code is started and how long its processes are kept.
#[derive(Clone)]
pub struct ClaudeSetup {
    pub launcher: ClaudeLauncherFor,
    /// How long a conversation's process is kept after its last turn.
    pub idle: Duration,
    /// How long a stopped turn has to end before its process is stopped.
    pub stop_wait: Duration,
}

impl ClaudeSetup {
    /// A setup that never finds Claude Code, so nothing can start it.
    pub fn off() -> Self {
        Self {
            launcher: Arc::new(|_| Arc::new(NoClaude) as Arc<dyn Launcher>),
            idle: Duration::from_secs(600),
            stop_wait: Duration::from_secs(5),
        }
    }
}

/// The program and arguments the approval dialog shows for Claude Code at `program`. Every
/// process Mosspit starts begins with these arguments.
pub(super) fn claude_command(program: PathBuf) -> Option<TypedCommand> {
    let shown = Launch {
        folder: PathBuf::new(),
        access: Access::Read,
        model: None,
        effort: None,
        instructions: None,
        resume: None,
        keep: true,
        interview: false,
    };
    program.to_str().map(|program| TypedCommand {
        program: program.to_owned(),
        args: claude::arguments(&shown),
    })
}

/// Where Claude Code is at a path the person gave.
pub(super) fn claude_at(given: &str) -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let path = std::env::var_os("PATH");
    find_claude(given, path.as_deref(), home.as_deref())
}

impl Engine {
    /// The adapter of a saved Claude Code backend, made the first time it is needed. A path the
    /// person gave runs only as the program they allowed.
    pub(super) fn claude_backend(&self, record: &BackendRecord) -> Arc<ClaudeBackend> {
        let mut kept = lock(&self.inner.claude);
        if let Some(backend) = kept.get(&record.id) {
            return backend.clone();
        }
        let built = match (&record.command, record.base_url.trim()) {
            (_, "") => self.new_claude(Some("")),
            (Some(command), _) => self.new_claude(command.program().to_str()),
            (None, _) => self.new_claude(None),
        };
        kept.insert(record.id.clone(), built.clone());
        built
    }

    /// An adapter for Claude Code at `path`, where it usually is when that is empty, or one
    /// that never finds it when there is none.
    fn new_claude(&self, path: Option<&str>) -> Arc<ClaudeBackend> {
        let weak = Arc::downgrade(&self.inner);
        let on_change = Arc::new(move || {
            if let Some(inner) = weak.upgrade() {
                Engine { inner }.emit_backends();
            }
        });
        let setup = &self.inner.claude_setup;
        let launcher = match path {
            Some(path) => (setup.launcher)(path.trim()),
            None => Arc::new(NoClaude) as Arc<dyn Launcher>,
        };
        Arc::new(ClaudeBackend::new(ClaudeConfig {
            launcher,
            call_timeout: self.inner.call_timeout,
            idle: setup.idle,
            stop_wait: setup.stop_wait,
            folder: self.inner.codex_setup.folders.join(STATUS_FOLDER),
            on_change,
        }))
    }

    /// The adapter the Backends dialog checks before saving, for the path given, with the
    /// approval that path needed. A path whose program the person never allowed is refused
    /// before anything runs.
    pub(super) async fn setup_claude(
        &self,
        path: &str,
    ) -> Result<(Arc<ClaudeBackend>, Option<ApprovedCommand>), EngineError> {
        let path = path.trim();
        let approved = self.needed_approval(BackendKind::ClaudeCode, "", path)?;
        let mut setup = self.inner.setup_claude.lock().await;
        if let Some((kept, backend)) = setup.as_ref()
            && kept == path
        {
            return Ok((backend.clone(), approved));
        }
        if let Some((_, old)) = setup.take() {
            old.shutdown().await;
        }
        let backend = match (&approved, path) {
            (_, "") => self.new_claude(Some("")),
            (Some(command), _) => self.new_claude(command.program().to_str()),
            (None, _) => self.new_claude(None),
        };
        *setup = Some((path.to_owned(), backend.clone()));
        Ok((backend, approved))
    }

    /// What Mosspit finds of Claude Code at `path`, or where it usually is when `path` is empty.
    pub async fn claude_status(&self, path: &str) -> Result<ClaudeStatus, EngineError> {
        Ok(self.setup_claude(path).await?.0.status().await?)
    }

    fn claude_record(&self, id: &BackendId) -> Result<BackendRecord, EngineError> {
        let record = self.backend_record(id)?;
        if record.kind != BackendKind::ClaudeCode {
            return Err(EngineError::Invalid(NOT_CLAUDE.into()));
        }
        Ok(record)
    }

    /// Reads a saved Claude Code backend's account again, and returns its row.
    pub async fn claude_check(&self, id: &BackendId) -> Result<BackendView, EngineError> {
        let record = self.claude_record(id)?;
        self.claude_backend(&record).status().await?;
        Ok(self.backend_view(&record))
    }

    /// The models Claude Code offers, its default first.
    pub async fn claude_models(&self, id: &BackendId) -> Result<Vec<ClaudeModel>, EngineError> {
        let record = self.claude_record(id)?;
        let backend = self.claude_backend(&record);
        let known = backend.known();
        let status = if known.signed_in && !known.models.is_empty() {
            known
        } else {
            backend.status().await?
        };
        if !status.found {
            return Err(EngineError::Invalid(claude::NOT_FOUND.into()));
        }
        if !status.signed_in {
            return Err(EngineError::Invalid(claude::SIGNED_OUT.into()));
        }
        let mut models = status.models;
        models.sort_by_key(|model| model.id != "default");
        Ok(models)
    }

    /// Saves a Claude Code backend. Only one is kept, and Claude Code must be found first.
    pub(super) async fn add_claude(
        &self,
        label: &str,
        path: &str,
    ) -> Result<BackendView, EngineError> {
        let exists = self
            .inner
            .store
            .backends()?
            .iter()
            .any(|backend| backend.kind == BackendKind::ClaudeCode);
        if exists {
            return Err(EngineError::Invalid(ONE_ONLY.into()));
        }
        let (backend, command) = self.setup_claude(path).await?;
        let status = backend.status().await?;
        if !status.found {
            return Err(EngineError::Invalid(claude::NOT_FOUND.into()));
        }
        let id = BackendId::new(self.fresh_id("b"));
        let record = BackendRecord {
            id: id.clone(),
            kind: BackendKind::ClaudeCode,
            label: label.to_owned(),
            base_url: path.trim().to_owned(),
            key_ref: None,
            capabilities: Some(backend.capabilities().clone()),
            note_on: true,
            note: None,
            agent: String::new(),
            command,
        };
        self.inner.store.save_backend(&record)?;
        // The adapter the dialog checked carries on as the backend's own.
        *self.inner.setup_claude.lock().await = None;
        lock(&self.inner.claude).insert(id.clone(), backend);
        log::backend_added(&id, BackendKind::ClaudeCode, log::Endpoint::of(""));
        self.emit_backends();
        Ok(self.backend_view(&record))
    }

    /// What is known of Claude Code for a backend's row, without starting anything.
    pub(super) fn claude_view(&self, record: &BackendRecord) -> ClaudeStatus {
        lock(&self.inner.claude)
            .get(&record.id)
            .map(|backend| backend.known())
            .unwrap_or_else(|| ClaudeStatus {
                found: true,
                ..ClaudeStatus::default()
            })
    }

    /// What a finished turn on a Claude Code backend cost, as Claude Code's adapter kept it.
    pub(super) fn claude_cost(&self, backend: &BackendId, turn: Option<&TurnId>) -> Cost {
        let kept = lock(&self.inner.claude).get(backend).cloned();
        match (kept, turn) {
            (Some(adapter), Some(turn)) => adapter.cost(turn).unwrap_or(Cost::Unknown),
            _ => Cost::Unknown,
        }
    }

    /// The adapter a backend's interview goes through, when it is a Claude Code backend.
    pub(super) fn interviewing_claude(
        &self,
        backend: &BackendId,
    ) -> Result<Option<Arc<ClaudeBackend>>, EngineError> {
        let record = self.backend_record(backend)?;
        Ok((record.kind == BackendKind::ClaudeCode).then(|| self.claude_backend(&record)))
    }

    pub(super) async fn forget_claude(&self, id: &BackendId) {
        let backend = lock(&self.inner.claude).remove(id);
        if let Some(backend) = backend {
            backend.shutdown().await;
        }
    }

    /// Stops every Claude Code process.
    pub(super) async fn shutdown_claude(&self) {
        let running: Vec<Arc<ClaudeBackend>> = lock(&self.inner.claude).values().cloned().collect();
        for backend in running {
            backend.shutdown().await;
        }
        if let Some((_, backend)) = self.inner.setup_claude.lock().await.take() {
            backend.shutdown().await;
        }
    }
}
