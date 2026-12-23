//! Backends that run a vendor's command-line agent over the Agent Client Protocol: finding the
//! agent, reading what it offers, each bot's folder and options, and stopping the agents when
//! Mosspit quits.

use std::collections::BTreeMap;
use std::path::PathBuf;

use super::*;
use crate::adapters::acp::{
    self, AcpBackend, AcpConfig, AcpStatus, AgentBackendView, AgentOption, AgentRun, AgentSettings,
};
use crate::adapters::local::check_folder;
use crate::adapters::local::command::ApprovedCommand;
use crate::adapters::local::transport::{Launcher, NoProgram};

/// The folder an agent opens a session in when Mosspit reads what it offers.
const OPTIONS_FOLDER: &str = "options";
const TRIAL_FOLDER: &str = "trial";
const MOST_OPTIONS: usize = 32;
const OPTION_LENGTH: usize = 200;
const BAD_OPTION: &str = "One of the bot's agent options can't be read. Choose it again.";

pub use crate::adapters::acp::AgentLaunch;

/// Starts an agent's program.
pub type AgentLauncherFor = Arc<dyn Fn(AgentLaunch) -> Arc<dyn Launcher> + Send + Sync>;

/// How agents are started.
#[derive(Clone)]
pub struct AcpSetup {
    pub launcher: AgentLauncherFor,
    /// How long a stopped turn has to end before Mosspit ends the agent.
    pub stop_grace: Duration,
}

impl AcpSetup {
    /// A setup that never finds an agent, so nothing can start one.
    pub fn off() -> Self {
        Self {
            launcher: Arc::new(|_| Arc::new(NoProgram(NOT_THERE)) as Arc<dyn Launcher>),
            stop_grace: Duration::from_secs(5),
        }
    }
}

const NOT_THERE: &str = "Mosspit can't find this agent on this computer.";

/// The key the Backends dialog's agent is kept under: the agent and where the person said it is.
type SetupKey = (String, String);

impl Engine {
    /// The agent's name as people see it: a named agent's own, else the backend's label.
    fn agent_display_name(agent: &str, label: &str) -> String {
        acp::agent(agent).map_or_else(|| label.to_owned(), |named| named.name.to_owned())
    }

    fn new_acp(&self, agent: &str, label: &str, launch: Option<AgentLaunch>) -> Arc<AcpBackend> {
        let weak = Arc::downgrade(&self.inner);
        let on_change = Arc::new(move || {
            if let Some(inner) = weak.upgrade() {
                Engine { inner }.emit_backends();
            }
        });
        let launcher = match launch {
            Some(launch) => (self.inner.acp_setup.launcher)(launch),
            None => Arc::new(NoProgram(NOT_THERE)) as Arc<dyn Launcher>,
        };
        Arc::new(AcpBackend::new(AcpConfig {
            launcher,
            name: Self::agent_display_name(agent, label),
            agent: acp::agent(agent),
            call_timeout: self.inner.call_timeout,
            stop_grace: self.inner.acp_setup.stop_grace,
            on_change,
        }))
    }

    /// The adapter of a saved agent backend, made the first time it is needed. A command the
    /// person typed runs only as they allowed it.
    pub(super) fn acp_backend(&self, record: &BackendRecord) -> Arc<AcpBackend> {
        let mut agents = lock(&self.inner.acp);
        if let Some(kept) = agents.get(&record.id) {
            return kept.clone();
        }
        let launch = match (&record.command, acp::agent(&record.agent)) {
            (Some(command), _) => Some(AgentLaunch::Approved(command.clone())),
            (None, Some(named)) if record.base_url.trim().is_empty() => {
                Some(AgentLaunch::Usual(named))
            }
            _ => None,
        };
        let built = self.new_acp(&record.agent, &record.label, launch);
        agents.insert(record.id.clone(), built.clone());
        built
    }

    /// The adapter the Backends dialog checks before saving. A different agent or place starts
    /// again with its own, and a typed command the person never allowed is refused before
    /// anything runs.
    async fn setup_acp(
        &self,
        agent: &str,
        given: &str,
        label: &str,
    ) -> Result<(Arc<AcpBackend>, Option<ApprovedCommand>), EngineError> {
        let given = given.trim();
        let approved = self.needed_approval(BackendKind::Acp, agent, given)?;
        let key: SetupKey = (agent.to_owned(), given.to_owned());
        let mut setup = self.inner.setup_acp.lock().await;
        if let Some((kept, backend)) = setup.as_ref()
            && *kept == key
        {
            return Ok((backend.clone(), approved));
        }
        if let Some((_, old)) = setup.take() {
            old.shutdown().await;
        }
        let launch = match (&approved, acp::agent(agent)) {
            (Some(command), _) => Some(AgentLaunch::Approved(command.clone())),
            (None, Some(named)) if given.is_empty() => Some(AgentLaunch::Usual(named)),
            _ => None,
        };
        let label = if label.trim().is_empty() {
            "The agent"
        } else {
            label.trim()
        };
        let backend = self.new_acp(agent, label, launch);
        *setup = Some((key, backend.clone()));
        Ok((backend, approved))
    }

    /// What Mosspit finds of an agent: the named one where it usually is or where the person
    /// said, or the command line given for another agent.
    pub async fn acp_status(
        &self,
        agent: &str,
        given: &str,
        label: &str,
    ) -> Result<AcpStatus, EngineError> {
        let (backend, _) = self.setup_acp(agent, given, label).await?;
        let folder = self.made_folder(OPTIONS_FOLDER)?;
        let (status, _) = backend.status(&folder).await?;
        log::acp_checked(
            acp::agent(agent).map_or(acp::OTHER, |named| named.id),
            status.found,
            status.signed_in,
        );
        Ok(status)
    }

    /// Saves an agent backend once its agent is found. Each named agent is kept once.
    pub(super) async fn add_acp(
        &self,
        label: &str,
        agent: &str,
        given: &str,
    ) -> Result<BackendView, EngineError> {
        let named = acp::agent(agent);
        if named.is_none() && agent != acp::OTHER {
            return Err(EngineError::Invalid(
                "Mosspit doesn't know that agent. Choose another agent.".into(),
            ));
        }
        if let Some(named) = named {
            let exists = self
                .inner
                .store
                .backends()?
                .iter()
                .any(|backend| backend.kind == BackendKind::Acp && backend.agent == agent);
            if exists {
                return Err(EngineError::Invalid(format!(
                    "Mosspit already has a backend for {}, and one is all it needs.",
                    named.name
                )));
            }
        }
        let (backend, command) = self.setup_acp(agent, given, label).await?;
        let folder = self.made_folder(OPTIONS_FOLDER)?;
        let (status, _) = backend.status(&folder).await?;
        if !status.found {
            return Err(EngineError::Invalid(format!(
                "Mosspit can't find {} on this computer. Install it, or say where it is, then try again.",
                Self::agent_display_name(agent, label)
            )));
        }
        let id = BackendId::new(self.fresh_id("b"));
        let record = BackendRecord {
            id: id.clone(),
            kind: BackendKind::Acp,
            label: label.to_owned(),
            base_url: given.trim().to_owned(),
            key_ref: None,
            capabilities: Some(backend.capabilities().clone()),
            note_on: true,
            note: None,
            agent: agent.to_owned(),
            command,
        };
        self.inner.store.save_backend(&record)?;
        // The agent the dialog started carries on as the backend's own, unless the dialog has
        // stopped it to look at another. It is only stopped under this lock.
        let mut setup = self.inner.setup_acp.lock().await;
        if setup
            .as_ref()
            .is_some_and(|(_, kept)| Arc::ptr_eq(kept, &backend))
        {
            *setup = None;
            lock(&self.inner.acp).insert(id.clone(), backend);
        }
        drop(setup);
        log::backend_added(&id, BackendKind::Acp, log::Endpoint::of(""));
        self.emit_backends();
        Ok(self.backend_view(&record))
    }

    fn acp_record(&self, id: &BackendId) -> Result<BackendRecord, EngineError> {
        let record = self.backend_record(id)?;
        if record.kind != BackendKind::Acp {
            return Err(EngineError::Invalid(
                "That backend doesn't run a command-line agent.".into(),
            ));
        }
        Ok(record)
    }

    /// Asks a saved agent again whether it is there and signed in, and returns its row.
    pub async fn acp_check(&self, id: &BackendId) -> Result<BackendView, EngineError> {
        let record = self.acp_record(id)?;
        let folder = self.made_folder(OPTIONS_FOLDER)?;
        self.acp_backend(&record).status(&folder).await?;
        Ok(self.backend_view(&record))
    }

    /// The options an agent offers its sessions, read from a session in a folder of Mosspit's
    /// own. Refused with the agent's sign-in sentence when it isn't signed in.
    pub async fn acp_options(&self, id: &BackendId) -> Result<Vec<AgentOption>, EngineError> {
        let record = self.acp_record(id)?;
        let folder = self.made_folder(OPTIONS_FOLDER)?;
        let (status, options) = self.acp_backend(&record).status(&folder).await?;
        if !status.found {
            return Err(EngineError::Invalid(format!(
                "Mosspit can't find {} on this computer. Check the backend in Backends.",
                Self::agent_display_name(&record.agent, &record.label)
            )));
        }
        if status.signed_in == Some(false) {
            return Err(EngineError::Invalid(status.sign_in));
        }
        Ok(options)
    }

    /// What a backend's row shows of its agent.
    pub(super) fn agent_view(&self, record: &BackendRecord) -> AgentBackendView {
        let named = acp::agent(&record.agent);
        let status = lock(&self.inner.acp)
            .get(&record.id)
            .map(|backend| backend.known())
            .unwrap_or_else(|| AcpStatus {
                found: true,
                sign_in: acp::signed_out(
                    &Self::agent_display_name(&record.agent, &record.label),
                    named,
                ),
                ..AcpStatus::default()
            });
        AgentBackendView {
            agent: record.agent.clone(),
            name: Self::agent_display_name(&record.agent, &record.label),
            schedules: named.is_none_or(|named| named.schedules),
            command: record
                .command
                .as_ref()
                .map(|command| command.typed().clone()),
            status,
        }
    }

    /// Why a bot on this backend can't be given a schedule, when it can't.
    pub(super) fn no_schedules(&self, backend: &BackendId) -> Result<Option<String>, EngineError> {
        let record = self.backend_record(backend)?;
        if record.kind != BackendKind::Acp {
            return Ok(None);
        }
        Ok(acp::agent(&record.agent)
            .filter(|named| !named.schedules)
            .map(|named| {
                format!(
                    "{}'s terms allow it to run only for a person at the keyboard, so its bots can't be given a schedule.",
                    named.name
                )
            }))
    }

    /// Checks settings the person chose for a bot on an agent.
    pub(super) fn check_agent_settings(&self, settings: &AgentSettings) -> Result<(), EngineError> {
        let folder = settings.folder.trim();
        if !folder.is_empty() {
            check_folder(&PathBuf::from(folder))
                .map_err(|message| EngineError::Invalid(message.into()))?;
        }
        let plain = |text: &str| {
            !text.is_empty()
                && text.chars().count() <= OPTION_LENGTH
                && !text.chars().any(char::is_control)
        };
        let fits = settings.options.len() <= MOST_OPTIONS
            && settings
                .options
                .iter()
                .all(|(id, value)| plain(id) && plain(value));
        if !fits {
            return Err(EngineError::Invalid(BAD_OPTION.into()));
        }
        Ok(())
    }

    /// Checks and keeps a bot's settings on an agent, making its own folder when it has no other.
    pub(super) fn set_agent_settings(
        &self,
        bot: &mut BotRecord,
        settings: AgentSettings,
    ) -> Result<(), EngineError> {
        self.check_agent_settings(&settings)?;
        bot.folder = settings.folder.trim().to_owned();
        bot.options = settings.options;
        if bot.folder.is_empty() {
            self.own_folder(&bot.id)?;
        }
        Ok(())
    }

    /// How a conversation's next turn runs on an agent, or `None` on any other backend.
    pub(super) fn agent_run(
        &self,
        record: &SessionRecord,
    ) -> Result<Option<AgentRun>, EngineError> {
        if self.backend_record(&record.backend)?.kind != BackendKind::Acp {
            return Ok(None);
        }
        let (folder, options) = match &record.bot {
            Some(bot) => {
                let bot = self.bot_record(bot)?;
                let folder = match bot.folder.as_str() {
                    "" => self.own_folder(&bot.id)?,
                    folder => PathBuf::from(folder),
                };
                (folder, bot.options)
            }
            None => {
                let settings = lock(&self.inner.trial_agent)
                    .get(&record.id)
                    .cloned()
                    .unwrap_or_default();
                let folder = match settings.folder.trim() {
                    "" => self.made_folder(TRIAL_FOLDER)?,
                    folder => PathBuf::from(folder),
                };
                (folder, settings.options)
            }
        };
        check_folder(&folder).map_err(|message| EngineError::Invalid(message.into()))?;
        Ok(Some(AgentRun { folder, options }))
    }

    /// A run for a call that is no bot's, such as an interview, in a folder of its own.
    pub(super) fn scratch_agent_run(&self, name: &str) -> Result<AgentRun, EngineError> {
        Ok(AgentRun {
            folder: self.made_folder(name)?,
            options: BTreeMap::new(),
        })
    }

    pub(super) async fn forget_acp(&self, id: &BackendId) {
        let backend = lock(&self.inner.acp).remove(id);
        if let Some(backend) = backend {
            backend.shutdown().await;
        }
    }

    /// Stops every agent.
    pub(super) async fn shutdown_agents(&self) {
        let running: Vec<Arc<AcpBackend>> = lock(&self.inner.acp).values().cloned().collect();
        for backend in running {
            backend.shutdown().await;
        }
        if let Some((_, backend)) = self.inner.setup_acp.lock().await.take() {
            backend.shutdown().await;
        }
    }
}
