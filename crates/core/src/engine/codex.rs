//! Backends on the person's ChatGPT subscription, through Codex: finding it and signing in,
//! the bots' folders and what they may do there, and stopping Codex when Mosspit quits.

use std::path::PathBuf;

use super::*;
use crate::adapters::codex::{
    Access, CodexConfig, CodexModel, Launcher, check_effort, check_folder,
};
use crate::adapters::local::command::ApprovedCommand;

const ONE_ONLY: &str = "Mosspit already has a ChatGPT backend, and one is all it needs.";
const BAD_ACCESS: &str = "Mosspit couldn't read what this bot may do in its folder. Choose it again in the bot's settings.";
/// The folder trials work in, beside the bots' own folders.
const TRIAL_FOLDER: &str = "trial";

/// Finds and starts Codex, given the path the person gave or an empty one.
pub type LauncherFor = Arc<dyn Fn(&str) -> Arc<dyn Launcher> + Send + Sync>;

/// How bots on Codex are started and where their folders go.
#[derive(Clone)]
pub struct CodexSetup {
    /// Where each bot's own empty folder is made, in a folder named by its id.
    pub folders: PathBuf,
    pub launcher: LauncherFor,
}

impl CodexSetup {
    /// A setup that never finds Codex, so nothing can start it.
    pub fn off() -> Self {
        Self {
            folders: std::env::temp_dir().join("mosspit-no-codex"),
            launcher: Arc::new(|_| Arc::new(crate::adapters::codex::NO_CODEX) as Arc<dyn Launcher>),
        }
    }
}

impl Engine {
    /// The adapter of a saved Codex backend, made the first time it is needed. A path the
    /// person gave runs only as the program they allowed.
    pub(super) fn codex_backend(&self, record: &BackendRecord) -> Arc<CodexBackend> {
        let mut codex = lock(&self.inner.codex);
        if let Some(kept) = codex.get(&record.id) {
            return kept.clone();
        }
        let built = match (&record.command, record.base_url.trim()) {
            (_, "") => self.new_codex(Some("")),
            (Some(command), _) => self.new_codex(command.program().to_str()),
            (None, _) => self.new_codex(None),
        };
        codex.insert(record.id.clone(), built.clone());
        built
    }

    /// An adapter for Codex at `path`, where it usually is when that is empty, or one that
    /// never finds it when there is none.
    fn new_codex(&self, path: Option<&str>) -> Arc<CodexBackend> {
        let weak = Arc::downgrade(&self.inner);
        let on_change = Arc::new(move || {
            if let Some(inner) = weak.upgrade() {
                Engine { inner }.emit_backends();
            }
        });
        let launcher = match path {
            Some(path) => (self.inner.codex_setup.launcher)(path.trim()),
            None => Arc::new(crate::adapters::codex::NO_CODEX) as Arc<dyn Launcher>,
        };
        Arc::new(CodexBackend::new(CodexConfig {
            launcher,
            call_timeout: self.inner.call_timeout,
            on_change,
        }))
    }

    /// The adapter the Backends dialog checks before saving, for the path given, with the
    /// approval that path needed. A different path starts again with its own, and a path whose
    /// program the person never allowed is refused before anything runs.
    pub(super) async fn setup_codex(
        &self,
        path: &str,
    ) -> Result<(Arc<CodexBackend>, Option<ApprovedCommand>), EngineError> {
        let path = path.trim();
        let approved = self.needed_approval(BackendKind::Codex, "", path)?;
        let mut setup = self.inner.setup_codex.lock().await;
        if let Some((kept, codex)) = setup.as_ref()
            && kept == path
        {
            return Ok((codex.clone(), approved));
        }
        if let Some((_, old)) = setup.take() {
            old.shutdown().await;
        }
        let codex = match (&approved, path) {
            (_, "") => self.new_codex(Some("")),
            (Some(command), _) => self.new_codex(command.program().to_str()),
            (None, _) => self.new_codex(None),
        };
        *setup = Some((path.to_owned(), codex.clone()));
        Ok((codex, approved))
    }

    /// What Mosspit finds of Codex at `path`, or where it usually is when `path` is empty.
    pub async fn codex_status(&self, path: &str) -> Result<CodexStatus, EngineError> {
        Ok(self.setup_codex(path).await?.0.status().await?)
    }

    /// Starts signing in to ChatGPT through Codex and returns the page to open in the browser.
    pub async fn codex_sign_in(&self, path: &str) -> Result<String, EngineError> {
        Ok(self.setup_codex(path).await?.0.sign_in().await?)
    }

    pub async fn codex_cancel_sign_in(&self, path: &str) -> Result<(), EngineError> {
        Ok(self.setup_codex(path).await?.0.cancel_sign_in().await?)
    }

    /// Reads a saved Codex backend's account and usage again, and returns its row.
    pub async fn codex_check(&self, id: &BackendId) -> Result<BackendView, EngineError> {
        let record = self.backend_record(id)?;
        if record.kind != BackendKind::Codex {
            return Err(EngineError::Invalid(
                "That backend isn't a ChatGPT one.".into(),
            ));
        }
        self.codex_backend(&record).status().await?;
        Ok(self.backend_view(&record))
    }

    /// The models a Codex backend's subscription offers, the default first.
    pub async fn codex_models(&self, id: &BackendId) -> Result<Vec<CodexModel>, EngineError> {
        let record = self.backend_record(id)?;
        if record.kind != BackendKind::Codex {
            return Err(EngineError::Invalid(
                "That backend isn't a ChatGPT one.".into(),
            ));
        }
        Ok(self.codex_backend(&record).models().await?)
    }

    /// Saves a Codex backend. Only one is kept, and Codex must be found first.
    pub(super) async fn add_codex(
        &self,
        label: &str,
        path: &str,
    ) -> Result<BackendView, EngineError> {
        let exists = self
            .inner
            .store
            .backends()?
            .iter()
            .any(|backend| backend.kind == BackendKind::Codex);
        if exists {
            return Err(EngineError::Invalid(ONE_ONLY.into()));
        }
        let (codex, command) = self.setup_codex(path).await?;
        let status = codex.status().await?;
        if !status.found {
            return Err(EngineError::Invalid(
                crate::adapters::codex::NOT_FOUND.into(),
            ));
        }
        let id = BackendId::new(self.fresh_id("b"));
        let record = BackendRecord {
            id: id.clone(),
            kind: BackendKind::Codex,
            label: label.to_owned(),
            base_url: path.trim().to_owned(),
            key_ref: None,
            capabilities: Some(codex.capabilities().clone()),
            note_on: true,
            note: None,
            agent: String::new(),
            command,
        };
        self.inner.store.save_backend(&record)?;
        // The app server the dialog started carries on as the backend's own, unless the dialog
        // has stopped it to look at another path. It is only stopped under this lock.
        let mut setup = self.inner.setup_codex.lock().await;
        if setup
            .as_ref()
            .is_some_and(|(_, kept)| Arc::ptr_eq(kept, &codex))
        {
            *setup = None;
            lock(&self.inner.codex).insert(id.clone(), codex);
        }
        drop(setup);
        log::backend_added(&id, BackendKind::Codex, log::Endpoint::of(""));
        self.emit_backends();
        Ok(self.backend_view(&record))
    }

    /// A backend's row, with what is known of the program and the account for a backend that
    /// runs one.
    pub(super) fn backend_view(&self, record: &BackendRecord) -> BackendView {
        let codex = (record.kind == BackendKind::Codex).then(|| {
            lock(&self.inner.codex)
                .get(&record.id)
                .map(|codex| codex.known())
                .unwrap_or_default()
        });
        let claude = (record.kind == BackendKind::ClaudeCode).then(|| self.claude_view(record));
        let acp = (record.kind == BackendKind::Acp).then(|| self.agent_view(record));
        backend_view(record, codex, claude, acp)
    }

    /// Checks settings the person chose for a bot on Codex.
    pub(super) fn check_codex_settings(&self, settings: &CodexSettings) -> Result<(), EngineError> {
        let folder = settings.folder.trim();
        if !folder.is_empty() {
            check_folder(&PathBuf::from(folder))
                .map_err(|message| EngineError::Invalid(message.into()))?;
        }
        check_effort(&settings.effort).map_err(|message| EngineError::Invalid(message.into()))?;
        Ok(())
    }

    /// Checks and keeps a bot's settings on Codex, making its own folder when it has no other.
    pub(super) fn set_codex_settings(
        &self,
        bot: &mut BotRecord,
        settings: CodexSettings,
    ) -> Result<(), EngineError> {
        self.check_codex_settings(&settings)?;
        bot.folder = settings.folder.trim().to_owned();
        bot.access = settings.access.word().to_owned();
        bot.effort = settings.effort.trim().to_owned();
        if bot.folder.is_empty() {
            self.own_folder(&bot.id)?;
        }
        Ok(())
    }

    /// How a conversation's next turn runs on Codex or Claude Code, or `None` on any other
    /// backend. A stored choice that isn't one of the two is refused.
    pub(super) fn codex_run(
        &self,
        record: &SessionRecord,
    ) -> Result<Option<CodexRun>, EngineError> {
        let kind = self.backend_record(&record.backend)?.kind;
        if !matches!(kind, BackendKind::Codex | BackendKind::ClaudeCode) {
            return Ok(None);
        }
        let Some(bot) = &record.bot else {
            let settings = lock(&self.inner.trial_codex)
                .get(&record.id)
                .cloned()
                .unwrap_or_default();
            let folder = match settings.folder.trim() {
                "" => self.made_folder(TRIAL_FOLDER)?,
                folder => PathBuf::from(folder),
            };
            check_folder(&folder).map_err(|message| EngineError::Invalid(message.into()))?;
            let effort = check_effort(&settings.effort)
                .map_err(|message| EngineError::Invalid(message.into()))?;
            return Ok(Some(CodexRun {
                folder,
                access: settings.access,
                effort,
                keep: !record.trial,
            }));
        };
        let bot = self.bot_record(bot)?;
        let access =
            Access::parse(&bot.access).ok_or_else(|| EngineError::Invalid(BAD_ACCESS.into()))?;
        let folder = match bot.folder.as_str() {
            "" => self.own_folder(&bot.id)?,
            folder => PathBuf::from(folder),
        };
        check_folder(&folder).map_err(|message| EngineError::Invalid(message.into()))?;
        let effort =
            check_effort(&bot.effort).map_err(|message| EngineError::Invalid(message.into()))?;
        Ok(Some(CodexRun {
            folder,
            access,
            effort,
            keep: true,
        }))
    }

    /// A run for a call that is no bot's, such as an interview: in a folder of its own,
    /// reading only, and not kept.
    pub(super) fn scratch_run(&self, name: &str) -> Result<CodexRun, EngineError> {
        Ok(CodexRun {
            folder: self.made_folder(name)?,
            access: Access::Read,
            effort: None,
            keep: false,
        })
    }

    /// Stops every Codex app server, every agent and every Claude Code process, and lets no
    /// turn or schedule start any more. Call when Mosspit quits.
    pub async fn shutdown(&self) {
        self.inner.closing.store(true, Ordering::SeqCst);
        // All at once and within a limit, so one that never ends holds up neither the others
        // nor quitting.
        let stopping = async {
            tokio::join!(
                self.shutdown_codex(),
                self.shutdown_agents(),
                self.shutdown_claude()
            )
        };
        let _ = tokio::time::timeout(self.inner.stop_timeout, stopping).await;
    }

    async fn shutdown_codex(&self) {
        let running: Vec<Arc<CodexBackend>> = lock(&self.inner.codex).values().cloned().collect();
        for codex in running {
            codex.shutdown().await;
        }
        if let Some((_, codex)) = self.inner.setup_codex.lock().await.take() {
            codex.shutdown().await;
        }
    }
}
