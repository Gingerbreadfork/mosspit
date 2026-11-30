//! Keeping Mosspit running without its window, starting it at login, and quitting.

use std::sync::atomic::{AtomicBool, Ordering};

use mosspit_core::engine::{Engine, EngineError};
use mosspit_core::run_state::RunState;
use mosspit_core::view::BotView;
use serde::Serialize;
use tauri::AppHandle;
use ts_rs::TS;

use crate::commands::flag;
use crate::flatpak;

const KEEP_RUNNING: &str = "running.keep";
const TOLD: &str = "running.told";

/// The argument the login entry starts Mosspit with.
pub const BACKGROUND_ARG: &str = "--background";
/// Set to `1` to run a copy for development beside the one already running.
const SECOND_COPY: &str = "MOSSPIT_SECOND_COPY";

pub const STILL_RUNNING_TITLE: &str = "Mosspit is still running";
pub const STILL_RUNNING_BODY: &str = "Bots keep working and schedules keep running. Open Mosspit \
    from your apps to see it again, or press Ctrl+Q in its window to quit.";

/// The run states of a turn that has started, is not waiting on the person, and has not ended.
const WORKING: [RunState; 2] = [RunState::Thinking, RunState::Tool];

/// What a close request on the main window does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnClose {
    Hide,
    End,
}

/// A quit always ends the app. Otherwise the window hides when the app is set to keep running.
pub fn on_close(keep_running: bool, quitting: bool) -> OnClose {
    if keep_running && !quitting {
        OnClose::Hide
    } else {
        OnClose::End
    }
}

/// Whether these arguments came from the login entry.
pub fn from_login<S: AsRef<str>>(args: &[S]) -> bool {
    args.iter().any(|arg| arg.as_ref() == BACKGROUND_ARG)
}

/// The window starts hidden only when the login entry started the app and it keeps running.
pub fn starts_hidden<S: AsRef<str>>(args: &[S], keep_running: bool) -> bool {
    keep_running && from_login(args)
}

/// Whether the app may decide for itself to keep running and to start at login. Under
/// Flatpak and on mobile the system decides.
pub fn switches() -> bool {
    cfg!(desktop) && flatpak::app_id().is_none()
}

/// Whether this is a development copy that runs beside the one already open.
pub fn second_copy() -> bool {
    std::env::var(SECOND_COPY).is_ok_and(|value| value == "1")
}

/// The saved running settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RunningSettings {
    pub keep_running: bool,
    /// Whether the person has been told that closing the window left the app running.
    pub told: bool,
}

impl RunningSettings {
    /// Both are off until set. A value that can't be read counts as off.
    pub fn load(engine: &Engine) -> Result<Self, EngineError> {
        Ok(Self {
            keep_running: flag(engine, KEEP_RUNNING, false)?,
            told: flag(engine, TOLD, false)?,
        })
    }

    pub fn set_keep_running(engine: &Engine, on: bool) -> Result<(), EngineError> {
        engine.set_setting(KEEP_RUNNING, &on.to_string())
    }

    pub fn set_told(engine: &Engine) -> Result<(), EngineError> {
        engine.set_setting(TOLD, "true")
    }
}

/// What the Running section of Settings shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct RunningView {
    pub keep_running: bool,
    /// Read from the system each time, so it shows what is really set.
    pub start_at_login: bool,
    /// False under Flatpak and on mobile, where the system decides when the app runs.
    pub switches: bool,
    /// False on mobile, where the system ends apps itself.
    pub can_quit: bool,
}

/// Set once a quit is asked for, so the close that follows ends the app.
#[derive(Default)]
pub struct Quitting(AtomicBool);

impl Quitting {
    pub fn set(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn get(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// Every bot, Hermes section conversation and schedule run under way, as the engine reports
/// them.
pub fn rows(engine: &Engine) -> Result<Vec<BotView>, EngineError> {
    let mut rows = engine.bots()?;
    for section in engine.hermes_sections()? {
        for agent in section.agents {
            rows.extend(agent.conversations.into_iter().map(|view| view.row));
        }
    }
    for schedule in engine.schedules()? {
        rows.extend(schedule.row.into_iter().chain(schedule.awake));
    }
    Ok(rows)
}

/// The names of the rows in the middle of a turn, split by what they are doing.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct MidTurn<'a> {
    pub working: Vec<&'a str>,
    pub waiting: Vec<&'a str>,
}

/// The rows in the middle of a turn: those working and those waiting on the person.
pub fn mid_turn(rows: &[BotView]) -> MidTurn<'_> {
    let names = |keep: &dyn Fn(RunState) -> bool| {
        rows.iter()
            .filter(|row| keep(row.state))
            .map(|row| row.name.as_str())
            .collect()
    };
    MidTurn {
        working: names(&|state| WORKING.contains(&state)),
        waiting: names(&|state| state == RunState::Waiting),
    }
}

/// The question to ask before quitting, or none when no turn is under way. It names one bot,
/// and otherwise counts them.
pub fn quit_question(mid: &MidTurn) -> Option<String> {
    let sentence = match (mid.working.as_slice(), mid.waiting.as_slice()) {
        ([], []) => return None,
        ([name], []) => format!("{name} is still working."),
        ([], [name]) => format!("{name} is waiting on you."),
        (working, []) => format!("{} bots are still working.", working.len()),
        ([], waiting) => format!("{} bots are waiting on you.", waiting.len()),
        (working, waiting) => {
            let (w, n) = (working.len(), waiting.len());
            let bots = if w == 1 {
                "1 bot is".to_string()
            } else {
                format!("{w} bots are")
            };
            let are = if n == 1 { "is" } else { "are" };
            format!("{bots} working and {n} {are} waiting on you.")
        }
    };
    Some(format!("{sentence} Quit anyway?"))
}

/// Whether the login entry is there. None when this build has no login entry to manage.
#[cfg(desktop)]
pub fn login_entry(app: &AppHandle) -> Option<Result<bool, String>> {
    use tauri::Manager;
    use tauri_plugin_autostart::AutoLaunchManager;

    let manager = app.try_state::<AutoLaunchManager>()?;
    Some(manager.is_enabled().map_err(|error| error.to_string()))
}

/// Adds or removes the login entry and returns whether it is there afterwards.
#[cfg(desktop)]
pub fn set_login_entry(app: &AppHandle, on: bool) -> Option<Result<bool, String>> {
    use tauri::Manager;
    use tauri_plugin_autostart::AutoLaunchManager;

    let manager = app.try_state::<AutoLaunchManager>()?;
    let changed = if on {
        manager.enable()
    } else {
        manager.disable()
    };
    Some(
        changed
            .and_then(|()| manager.is_enabled())
            .map_err(|error| error.to_string()),
    )
}

#[cfg(mobile)]
pub fn login_entry(_: &AppHandle) -> Option<Result<bool, String>> {
    None
}

#[cfg(mobile)]
pub fn set_login_entry(_: &AppHandle, _: bool) -> Option<Result<bool, String>> {
    None
}

#[cfg(test)]
mod tests {
    use mosspit_core::backend::{BackendKind, Secret};
    use mosspit_core::engine::{NewBackend, NewBot, ScheduleDraft};
    use mosspit_core::ids::{BackendId, BotId, SessionId};
    use mosspit_core::schedule::{CatchUp, Repeat, TimeOfDay};
    use mosspit_core::store::Density;

    use super::*;
    use crate::commands::tests::engine;

    #[test]
    fn closing_hides_only_when_keeping_running_and_no_quit_was_asked_for() {
        assert_eq!(on_close(false, false), OnClose::End);
        assert_eq!(on_close(false, true), OnClose::End);
        assert_eq!(on_close(true, false), OnClose::Hide);
        assert_eq!(on_close(true, true), OnClose::End);
    }

    #[test]
    fn the_window_starts_hidden_only_from_the_login_entry_when_keeping_running() {
        let login = ["mosspit", BACKGROUND_ARG];
        let by_hand = ["mosspit"];
        assert!(starts_hidden(&login, true));
        assert!(!starts_hidden(&login, false));
        assert!(!starts_hidden(&by_hand, true));
        assert!(!starts_hidden(&by_hand, false));
        assert!(from_login(&login));
        assert!(!from_login(&by_hand));
    }

    #[test]
    fn running_settings_default_to_off() {
        assert_eq!(
            RunningSettings::load(&engine()).unwrap(),
            RunningSettings {
                keep_running: false,
                told: false,
            }
        );
    }

    #[test]
    fn running_settings_are_saved_and_read_back() {
        let engine = engine();
        RunningSettings::set_keep_running(&engine, true).unwrap();
        assert_eq!(
            RunningSettings::load(&engine).unwrap(),
            RunningSettings {
                keep_running: true,
                told: false,
            }
        );
        RunningSettings::set_told(&engine).unwrap();
        RunningSettings::set_keep_running(&engine, false).unwrap();
        assert_eq!(
            RunningSettings::load(&engine).unwrap(),
            RunningSettings {
                keep_running: false,
                told: true,
            }
        );
    }

    #[test]
    fn an_unreadable_running_setting_counts_as_off() {
        let engine = engine();
        engine.set_setting(KEEP_RUNNING, "yes").unwrap();
        engine.set_setting(TOLD, "").unwrap();
        assert_eq!(
            RunningSettings::load(&engine).unwrap(),
            RunningSettings::default()
        );
    }

    fn row(name: &str, state: RunState) -> BotView {
        BotView {
            id: BotId::new(format!("bot-{name}")),
            conversation: SessionId::new(format!("s-{name}")),
            conversations: 1,
            name: name.into(),
            title: String::new(),
            state,
            state_since_ms: 0,
            detail: None,
            stopping: false,
            strained: false,
            worked: 0,
            density: Density::Desk,
            backend: BackendId::new("b1"),
            backend_label: String::new(),
            model: None,
            role: String::new(),
            group: None,
            look: name.into(),
            steers: false,
            codex: None,
            agent: None,
            effort: String::new(),
            handle: String::new(),
            unmovable: None,
        }
    }

    #[test]
    fn a_turn_is_working_or_waiting_from_its_start_until_it_ends() {
        let rows = [
            row("Idle", RunState::Idle),
            row("Thinking", RunState::Thinking),
            row("Tool", RunState::Tool),
            row("Waiting", RunState::Waiting),
            row("Done", RunState::Done),
            row("Error", RunState::Error),
            row("Stopping", RunState::StopUnconfirmed),
        ];
        assert_eq!(
            mid_turn(&rows),
            MidTurn {
                working: vec!["Thinking", "Tool"],
                waiting: vec!["Waiting"],
            }
        );
    }

    #[test]
    fn the_quit_question_names_one_bot_and_counts_several_as_the_status_bar_does() {
        let ask = |working: &[&str], waiting: &[&str]| {
            quit_question(&MidTurn {
                working: working.to_vec(),
                waiting: waiting.to_vec(),
            })
        };
        assert_eq!(ask(&[], &[]), None);
        assert_eq!(
            ask(&["Sedge"], &[]).as_deref(),
            Some("Sedge is still working. Quit anyway?")
        );
        assert_eq!(
            ask(&[], &["Reed"]).as_deref(),
            Some("Reed is waiting on you. Quit anyway?")
        );
        assert_eq!(
            ask(&["Reed", "Fern", "Moss"], &[]).as_deref(),
            Some("3 bots are still working. Quit anyway?")
        );
        assert_eq!(
            ask(&[], &["Reed", "Fern", "Heath", "Moss"]).as_deref(),
            Some("4 bots are waiting on you. Quit anyway?")
        );
        assert_eq!(
            ask(&["Sedge"], &["Reed", "Fern", "Heath", "Moss"]).as_deref(),
            Some("1 bot is working and 4 are waiting on you. Quit anyway?")
        );
        assert_eq!(
            ask(&["Sedge", "Wren"], &["Reed"]).as_deref(),
            Some("2 bots are working and 1 is waiting on you. Quit anyway?")
        );
    }

    #[test]
    fn the_running_view_uses_the_field_names_the_ui_reads() {
        let view = RunningView {
            keep_running: true,
            start_at_login: false,
            switches: true,
            can_quit: true,
        };
        assert_eq!(
            serde_json::to_value(view).unwrap(),
            serde_json::json!({
                "keep_running": true,
                "start_at_login": false,
                "switches": true,
                "can_quit": true,
            })
        );
    }

    /// Quit asks first while a schedule's run is working, though that run is not its bot's
    /// current conversation.
    #[test]
    fn quitting_asks_first_while_a_schedule_s_run_is_working() {
        // Takes the connection and never answers, so the run stays at its start.
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", silent.local_addr().unwrap());
        let engine = engine();
        tauri::async_runtime::block_on(async {
            let backend = engine
                .add_backend(NewBackend {
                    kind: BackendKind::Hermes,
                    label: "Home".into(),
                    base_url: url,
                    key: Some(Secret::new("hk-test")),
                    agent: String::new(),
                })
                .await
                .unwrap();
            let bot = engine
                .new_bot(NewBot {
                    backend: backend.id,
                    handle: String::new(),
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
            let schedule = engine
                .new_schedule(ScheduleDraft {
                    bot: bot.id,
                    name: "Nightly check".into(),
                    message: "Check the build.".into(),
                    repeat: Repeat::Daily {
                        at: TimeOfDay { hour: 9, minute: 0 },
                    },
                    catch_up: CatchUp::RunLate,
                })
                .unwrap();
            engine.run_schedule_now(&schedule.id).await.unwrap();
        });

        let run = engine.schedules().unwrap()[0].row.clone().unwrap();
        assert_eq!(run.state, RunState::Thinking);
        let rows = rows(&engine).unwrap();
        assert_eq!(
            quit_question(&mid_turn(&rows)).as_deref(),
            Some("Reed is still working. Quit anyway?")
        );
    }
}
