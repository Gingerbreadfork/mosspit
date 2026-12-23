mod approve;
mod commands;
mod copied;
mod engine;
mod error;
mod flatpak;
mod folder;
mod logfile;
mod notify;
mod problems;
mod running;
mod updates;

#[cfg(test)]
mod allow_tests;

use mosspit_core::log::NotificationKind;
use mosspit_core::notify::NotificationSettings;
use mosspit_core::schedule::SchedulerLock;
use tauri::{AppHandle, CloseRequestApi, Emitter, Manager, WebviewWindow, Window, WindowEvent};

use crate::notify::{NotificationOpened, Notifications, Opened};
use crate::problems::Problems;
use crate::running::{OnClose, Quitting, RunningSettings};

/// The event the UI hears when the person opens Mosspit from a notification.
const OPENED_EVENT: &str = "notification-opened";
pub(crate) const MAIN_WINDOW: &str = "main";

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = with_desktop_plugins(tauri::Builder::default())
        .plugin(tauri_plugin_opener::init())
        .manage(Quitting::default())
        .manage(updates::Pending::default())
        .manage(copied::Listed::default())
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?;
            let faces_dir = app.path().app_cache_dir().ok().map(|dir| dir.join("faces"));
            let handle = app.handle().clone();
            let notifications =
                Notifications::start(notify::platform_notifier, faces_dir, move |opened| {
                    open_from_notification(&handle, opened);
                });
            let lock_path = data_dir.join(engine::SCHEDULER_LOCK);
            let problems = Problems {
                folder: logfile::folder(&data_dir),
                facts: problems::start_facts(),
                window_errors: Default::default(),
            };
            let started = || start_log(&problems);
            let core = match engine::Core::start(data_dir, notifications.clone(), started) {
                Ok(core) => core,
                Err(engine::StartError::Busy) => {
                    eprintln!("Mosspit is already running on this data folder.");
                    std::process::exit(1);
                }
                Err(engine::StartError::Failed(error)) => return Err(error.into()),
            };
            match NotificationSettings::load(&core.engine) {
                Ok(settings) => notifications.settings(settings),
                Err(error) => eprintln!("couldn't read the notification settings: {error}"),
            }
            // Turns that were running when the app last closed are picked up in the background,
            // and then the schedules start running.
            let engine = core.engine.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(error) = engine.recover().await {
                    eprintln!("couldn't pick up the turns left running: {error}");
                }
                run_schedules(engine, &lock_path).await;
            });
            let settings = RunningSettings::load(&core.engine).unwrap_or_else(|error| {
                eprintln!("couldn't read the running settings: {error}");
                RunningSettings::default()
            });
            app.manage(core);
            app.manage(notifications);
            app.manage(problems);
            let args: Vec<String> = std::env::args_os()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect();
            let hidden =
                running::switches() && running::starts_hidden(&args, settings.keep_running);
            if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
                let to = if hidden {
                    Place::Hidden
                } else {
                    Place::Front {
                        activation_token: None,
                    }
                };
                place(&window, to);
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() != MAIN_WINDOW {
                return;
            }
            match event {
                WindowEvent::Focused(focused) => {
                    if let Some(notifications) = window.try_state::<Notifications>() {
                        notifications.focus(*focused);
                    }
                }
                WindowEvent::CloseRequested { api, .. } => close_requested(window, api),
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::subscribe,
            commands::test_backend,
            commands::add_backend,
            commands::update_backend,
            commands::remove_backend,
            commands::set_backend_note,
            commands::models,
            commands::new_bot,
            commands::edit_bot,
            commands::move_bot,
            commands::set_effort,
            commands::delete_bot,
            commands::new_group,
            commands::rename_group,
            commands::delete_group,
            commands::order_groups,
            commands::set_bot_group,
            commands::new_conversation,
            commands::conversations,
            commands::open_conversation,
            commands::delete_conversation,
            commands::identity,
            commands::compose_identity,
            commands::trial_open,
            commands::trial_send,
            commands::trial_close,
            commands::interview_questions,
            commands::interview_draft,
            commands::interview_cancel,
            commands::hermes_list,
            commands::agent_abilities,
            commands::hermes_read,
            commands::hermes_continue,
            commands::hermes_new,
            commands::hermes_remove,
            commands::hermes_add_bot,
            commands::hermes_remove_bot,
            commands::new_schedule,
            commands::edit_schedule,
            commands::delete_schedule,
            commands::pause_schedule,
            commands::resume_schedule,
            commands::run_schedule_now,
            commands::schedule_runs,
            commands::schedule_preview,
            commands::set_hour12,
            commands::open_session,
            commands::send,
            commands::redo,
            commands::attach,
            commands::remove_attachment,
            commands::attachment,
            commands::copied_files,
            commands::copied_file,
            commands::remove_waiting,
            commands::stop,
            commands::answer,
            commands::request_log,
            commands::set_draft,
            commands::prices,
            commands::set_price,
            commands::delete_price,
            commands::usage,
            commands::session_spend,
            commands::bot_spend,
            commands::spend_since,
            commands::app_info,
            commands::update_settings,
            commands::set_update_settings,
            commands::notification_settings,
            commands::set_notification_settings,
            commands::set_faces,
            commands::set_bot_on_screen,
            commands::test_notification,
            commands::running_settings,
            commands::set_keep_running,
            commands::set_start_at_login,
            commands::quit,
            commands::problem_details,
            commands::open_log_folder,
            commands::report_window_error,
            commands::note_update,
            updates::update_check,
            updates::update_download,
            updates::update_install,
            updates::update_close,
            commands::codex_status,
            commands::codex_sign_in,
            commands::codex_cancel_sign_in,
            commands::codex_check,
            commands::codex_models,
            commands::claude_status,
            commands::claude_check,
            commands::claude_models,
            commands::acp_status,
            commands::acp_check,
            commands::acp_options,
            commands::choose_folder,
        ])
        .build(tauri::generate_context!());
    let app = match app {
        Ok(app) => app,
        Err(error) => {
            eprintln!("Mosspit couldn't start: {error}");
            std::process::exit(1);
        }
    };
    app.run(|app, event| {
        if let tauri::RunEvent::Exit = event {
            // Codex's app servers run commands for the bots, so none outlives Mosspit.
            if let Some(core) = app.try_state::<engine::Core>() {
                tauri::async_runtime::block_on(core.engine.shutdown());
            }
            mosspit_core::log::stopped();
        }
        // On macOS, opening the app again from the Dock reaches the running one this way.
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Reopen { .. } = event {
            show_main(app, None);
        }
        #[cfg(not(target_os = "macos"))]
        let _ = app;
    });
}

/// Opens the log in the data folder and writes the start event. Without a log the app still
/// runs.
fn start_log(problems: &Problems) {
    match logfile::install(&problems.folder) {
        Ok(()) => mosspit_core::log::started(&problems.facts),
        Err(error) => eprintln!(
            "couldn't open the log in {}: {error}",
            problems.folder.display()
        ),
    }
}

/// Runs the schedules for as long as the app runs, unless another copy of Mosspit on the same
/// data folder already does. The lock is held until the process ends.
async fn run_schedules(engine: mosspit_core::engine::Engine, lock_path: &std::path::Path) {
    match SchedulerLock::take(lock_path) {
        Ok(Some(_held)) => engine.run_scheduler().await,
        Ok(None) => eprintln!(
            "another copy of Mosspit runs the schedules for this data folder, so this one won't"
        ),
        Err(error) => {
            eprintln!("couldn't take the scheduler lock, so schedules won't run: {error}")
        }
    }
}

/// Brings the main window forward and tells the UI which bot the notification was about.
fn open_from_notification(app: &AppHandle, opened: Opened) {
    let main = app.clone();
    let result = app.run_on_main_thread(move || {
        if let Some(window) = main.get_webview_window(MAIN_WINDOW) {
            place(
                &window,
                Place::Front {
                    activation_token: opened.activation_token,
                },
            );
        }
        // The test notification only brings the window forward.
        let Some((bot, kind)) = opened.about else {
            return;
        };
        if let Err(error) = main.emit(OPENED_EVENT, NotificationOpened { bot, kind }) {
            eprintln!("couldn't tell the window about a notification click: {error}");
        }
    });
    if let Err(error) = result {
        eprintln!("couldn't open the window from a notification: {error}");
    }
}

/// Shows the main window from any thread.
#[cfg(desktop)]
fn show_main(app: &AppHandle, activation_token: Option<String>) {
    let main = app.clone();
    let result = app.run_on_main_thread(move || {
        if let Some(window) = main.get_webview_window(MAIN_WINDOW) {
            place(&window, Place::Front { activation_token });
        }
    });
    if let Err(error) = result {
        eprintln!("couldn't show the window: {error}");
    }
}

/// Where the main window goes.
enum Place {
    /// Shown, un-minimised and focused. On Wayland focus needs the desktop's activation token.
    Front {
        activation_token: Option<String>,
    },
    Hidden,
}

/// Shows or hides the main window. Every show and hide goes through here.
fn place(window: &WebviewWindow, to: Place) {
    let activation_token = match to {
        Place::Front { activation_token } => activation_token,
        Place::Hidden => {
            let _ = window.hide();
            // A hidden window may never report losing focus, and notifications wait for that.
            if let Some(notifications) = window.try_state::<Notifications>() {
                notifications.focus(false);
            }
            return;
        }
    };
    let _ = window.unminimize();
    let _ = window.show();
    #[cfg(target_os = "linux")]
    if let Some(token) = activation_token
        && let Ok(gtk_window) = window.gtk_window()
    {
        use gtk::prelude::GtkWindowExt;
        gtk_window.set_startup_id(&token);
        gtk_window.present();
        return;
    }
    #[cfg(not(target_os = "linux"))]
    let _ = activation_token;
    let _ = window.set_focus();
}

/// Hides the window instead of closing it when the app keeps running.
fn close_requested(window: &Window, api: &CloseRequestApi) {
    if running::on_close(keeps_running(window), quitting(window)) == OnClose::End {
        return;
    }
    api.prevent_close();
    if let Some(main) = window.get_webview_window(MAIN_WINDOW) {
        place(&main, Place::Hidden);
    }
    tell_still_running(window);
}

/// Whether closing the window should leave the app running. Unreadable settings say no.
fn keeps_running(window: &Window) -> bool {
    if !running::switches() {
        return false;
    }
    let Some(core) = window.try_state::<engine::Core>() else {
        return false;
    };
    match RunningSettings::load(&core.engine) {
        Ok(settings) => settings.keep_running,
        Err(error) => {
            eprintln!("couldn't read the running settings: {error}");
            false
        }
    }
}

fn quitting(window: &Window) -> bool {
    window
        .try_state::<Quitting>()
        .is_some_and(|quitting| quitting.get())
}

/// Says once per profile that closing the window left the app running. It counts as said
/// only when the desktop took the notification.
fn tell_still_running(window: &Window) {
    let (Some(core), Some(notifications)) = (
        window.try_state::<engine::Core>(),
        window.try_state::<Notifications>(),
    ) else {
        return;
    };
    let engine = core.engine.clone();
    if RunningSettings::load(&engine).is_ok_and(|settings| settings.told) {
        return;
    }
    let answer = notifications.announce(running::STILL_RUNNING_TITLE, running::STILL_RUNNING_BODY);
    tauri::async_runtime::spawn_blocking(move || match answer.recv() {
        Ok(Ok(())) => {
            if let Err(error) = RunningSettings::set_told(&engine) {
                eprintln!("couldn't save that the app said it keeps running: {error}");
            }
        }
        Ok(Err(error)) => {
            let supported = error != notify::UNSUPPORTED;
            mosspit_core::log::notification_not_sent(NotificationKind::App, supported);
            eprintln!("couldn't say the app keeps running: {error}");
        }
        Err(_) => {}
    });
}

/// A second launch shows the running app's window. One from the login entry leaves it be.
#[cfg(desktop)]
fn on_second_launch(app: &AppHandle, args: &[String]) {
    if !running::from_login(args) {
        show_main(app, None);
    }
}

/// Adds the desktop-only plugins: one running copy, starting at login, and self-updates.
#[cfg(desktop)]
fn with_desktop_plugins(builder: tauri::Builder<tauri::Wry>) -> tauri::Builder<tauri::Wry> {
    // First, so a second launch hands over before anything else starts.
    let builder = if running::second_copy() {
        builder
    } else {
        builder.plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            on_second_launch(app, &args);
        }))
    };
    let builder = builder.plugin(tauri_plugin_process::init());
    // Under Flatpak the store updates the app and the system decides when it runs.
    if flatpak::app_id().is_some() {
        return builder;
    }
    builder
        .plugin(
            tauri_plugin_autostart::Builder::new()
                .arg(running::BACKGROUND_ARG)
                .build(),
        )
        .plugin(tauri_plugin_updater::Builder::new().build())
}

/// Mobile apps are updated by their store, and the system decides when they run.
#[cfg(mobile)]
fn with_desktop_plugins(builder: tauri::Builder<tauri::Wry>) -> tauri::Builder<tauri::Wry> {
    builder
}
