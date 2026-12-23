//! Starts the session engine and carries its updates to the webview.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mosspit_core::adapters::acp::agent_launcher;
use mosspit_core::adapters::claude::{self, NoClaude};
use mosspit_core::adapters::codex::{Launcher, NO_CODEX, codex_launcher};
use mosspit_core::adapters::local::transport::NoProgram;
use mosspit_core::engine::{
    AcpSetup, AgentLaunch, ClaudeSetup, CodexSetup, Engine, EngineConfig, Sink,
};
use mosspit_core::keys::SystemKeys;
use mosspit_core::schedule::system_zone;
use mosspit_core::store::{ProfileLock, Store};
use mosspit_core::view::ViewUpdate;
use tauri::ipc::Channel;

use crate::notify::{Notifications, NotifySink};

/// Groups this app's entries in the system key store.
const KEY_SERVICE: &str = "app.mosspit.client";
const DATABASE_FILE: &str = "mosspit.db";
/// Beside the database. Only the copy of Mosspit holding it runs schedules.
pub const SCHEDULER_LOCK: &str = "mosspit.db.schedules.lock";
/// Beside the database. Only the copy of Mosspit holding it opens the database.
const PROFILE_LOCK: &str = "mosspit.db.lock";
/// Beside the database. Each bot on Codex or Claude Code without a folder of its own gets one
/// in here.
const BOT_FOLDERS: &str = "folders";

/// The engine and the sink it reports to, held as Tauri state.
pub struct Core {
    pub engine: Engine,
    pub sink: Arc<ChannelSink>,
    _profile: ProfileLock,
}

/// Why the core didn't start.
#[derive(Debug)]
pub enum StartError {
    /// Another copy of Mosspit has this data folder open.
    Busy,
    Failed(String),
}

impl Core {
    /// Opens the database in `data_dir`, creating the directory if needed, once no other copy
    /// of Mosspit has it open. `locked` runs as soon as the folder is this copy's, before the
    /// database opens. Moments go to `notifications` as well as to the UI.
    pub fn start(
        data_dir: PathBuf,
        notifications: Notifications,
        locked: impl FnOnce(),
    ) -> Result<Self, StartError> {
        std::fs::create_dir_all(&data_dir).map_err(|error| {
            StartError::Failed(format!(
                "couldn't create the data folder {}: {error}",
                data_dir.display()
            ))
        })?;
        let profile = match ProfileLock::take(&data_dir.join(PROFILE_LOCK)) {
            Ok(Some(profile)) => profile,
            Ok(None) => return Err(StartError::Busy),
            Err(error) => {
                return Err(StartError::Failed(format!(
                    "couldn't lock the data folder {}: {error}",
                    data_dir.display()
                )));
            }
        };
        locked();
        let path = data_dir.join(DATABASE_FILE);
        let store = Store::open(&path).map_err(|error| {
            StartError::Failed(format!(
                "couldn't open the database {}: {error}",
                path.display()
            ))
        })?;

        let sink = Arc::new(ChannelSink::default());
        let codex = CodexSetup {
            folders: data_dir.join(BOT_FOLDERS),
            launcher: Arc::new(launcher),
        };
        // The engine keeps the runtime it is made on, and the app starts outside it.
        let runtime = tauri::async_runtime::handle();
        let _entered = runtime.inner().enter();
        let engine = Engine::new(EngineConfig {
            store,
            keys: Arc::new(SystemKeys::new(KEY_SERVICE)),
            sink: Arc::new(NotifySink::new(sink.clone(), notifications)),
            clock: Arc::new(unix_millis),
            zone: Arc::new(system_zone),
            start_gap: Duration::from_secs(1),
            connect_timeout: Duration::from_secs(8),
            call_timeout: Duration::from_secs(30),
            stop_timeout: Duration::from_secs(10),
            resume_delay: Duration::from_millis(500),
            idle_timeout: Duration::from_secs(120),
            keepalive_timeout: Duration::from_secs(35),
            interview_timeout: Duration::from_secs(120),
            codex,
            acp: AcpSetup {
                launcher: Arc::new(agent),
                stop_grace: Duration::from_secs(5),
            },
            claude: ClaudeSetup {
                launcher: Arc::new(claude_code),
                idle: Duration::from_secs(10 * 60),
                stop_wait: Duration::from_secs(5),
            },
        })
        .map_err(|error| {
            StartError::Failed(format!("couldn't start the session engine: {error}"))
        })?;
        Ok(Self {
            engine,
            sink,
            _profile: profile,
        })
    }
}

/// Sends engine updates to the channel the UI subscribed with, once there is one.
#[derive(Default)]
pub struct ChannelSink {
    channel: Mutex<Option<Channel<ViewUpdate>>>,
}

impl ChannelSink {
    /// Replaces the channel. Only the latest subscriber receives updates.
    pub fn set(&self, channel: Channel<ViewUpdate>) {
        *self.channel() = Some(channel);
    }

    fn channel(&self) -> MutexGuard<'_, Option<Channel<ViewUpdate>>> {
        // The guarded value is a plain replace, so a panic can't leave it half written.
        self.channel.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Sink for ChannelSink {
    fn send(&self, update: ViewUpdate) {
        if let Some(channel) = self.channel().as_ref() {
            // A closed webview is not the engine's problem.
            let _ = channel.send(update);
        }
    }
}

/// Finds Codex where the person said, or where it usually is. A sandboxed copy of Mosspit
/// never finds it, since it couldn't start it.
fn launcher(given: &str) -> Arc<dyn Launcher> {
    if crate::flatpak::app_id().is_some() {
        Arc::new(NO_CODEX)
    } else {
        Arc::new(codex_launcher(given))
    }
}

/// Starts an agent: a named one where it usually is, or the command the person allowed. A
/// sandboxed copy of Mosspit never finds one.
fn agent(launch: AgentLaunch) -> Arc<dyn Launcher> {
    if crate::flatpak::app_id().is_some() {
        Arc::new(NoProgram(crate::flatpak::NO_AGENTS))
    } else {
        Arc::new(agent_launcher(launch))
    }
}

/// Finds Claude Code where the person said, or where it usually is. A sandboxed copy of
/// Mosspit never finds it.
fn claude_code(given: &str) -> Arc<dyn claude::Launcher> {
    if crate::flatpak::app_id().is_some() {
        Arc::new(NoClaude)
    } else {
        Arc::new(claude::ProcessLauncher::new(given))
    }
}

fn unix_millis() -> i64 {
    let since_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    i64::try_from(since_epoch.as_millis()).unwrap_or(i64::MAX)
}
