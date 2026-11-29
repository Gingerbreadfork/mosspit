//! What a problem report needs: the facts about this copy of Mosspit and the system it runs on,
//! the window's own errors, and the block of details "Copy details" puts on the clipboard.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use mosspit_core::backend::BackendKind;
use mosspit_core::log::{
    Desktop, DisplayServer, Install, StartFacts, SystemWord, Version, os_release,
};
use mosspit_core::notify::NotificationSettings;
use mosspit_core::store::schema_version;

use crate::flatpak;

/// How many of the window's errors are written in one run of the app.
pub const WINDOW_ERRORS: u32 = 20;
/// How many lines of the log the details end with.
pub const TAIL_LINES: usize = 200;

/// The log folder and the facts found at start, held as Tauri state.
pub struct Problems {
    pub folder: PathBuf,
    pub facts: StartFacts,
    pub window_errors: WindowErrors,
}

/// Counts the window's errors, letting the first few through.
#[derive(Default)]
pub struct WindowErrors(AtomicU32);

impl WindowErrors {
    /// Whether this error may still be written.
    pub fn admit(&self) -> bool {
        self.0.fetch_add(1, Ordering::Relaxed) < WINDOW_ERRORS
    }
}

/// The facts about this copy of Mosspit and the system, read once at start.
pub fn start_facts() -> StartFacts {
    let env = |name: &str| std::env::var(name).ok();
    let (os, os_version) = operating_system();
    StartFacts {
        version: Version::parse(env!("CARGO_PKG_VERSION")),
        install: install(),
        os,
        os_version,
        desktop: Desktop::from_env(env("XDG_CURRENT_DESKTOP").as_deref()),
        display: DisplayServer::from_env(
            env("XDG_SESSION_TYPE").as_deref(),
            env("WAYLAND_DISPLAY").is_some(),
            env("DISPLAY").is_some(),
        ),
        webkit: tauri::webview_version()
            .ok()
            .and_then(|version| Version::parse(&version)),
        schema: schema_version(),
    }
}

fn install() -> Install {
    use tauri::utils::config::BundleType;

    if flatpak::app_id().is_some() {
        return Install::Flatpak;
    }
    if cfg!(debug_assertions) {
        return Install::Development;
    }
    match tauri::utils::platform::bundle_type() {
        Some(BundleType::Deb) => Install::Deb,
        Some(BundleType::Rpm) => Install::Rpm,
        Some(BundleType::AppImage) => Install::AppImage,
        _ if std::env::var_os("APPIMAGE").is_some() => Install::AppImage,
        _ => Install::Unknown,
    }
}

/// The system's own name and version. Inside a Flatpak the host's file is read, not the
/// runtime's.
fn operating_system() -> (Option<SystemWord>, Option<Version>) {
    if !cfg!(target_os = "linux") {
        return (SystemWord::parse(std::env::consts::OS), None);
    }
    let host = flatpak::app_id().map(|_| "/run/host/os-release");
    host.into_iter()
        .chain(["/etc/os-release", "/usr/lib/os-release"])
        .find_map(|path| std::fs::read_to_string(path).ok())
        .map_or((None, None), |text| os_release(&text))
}

/// What the person has, counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub hermes: usize,
    pub openai: usize,
    pub codex: usize,
    pub claude_code: usize,
    pub acp: usize,
    pub bots: usize,
    pub schedules: usize,
}

impl Counts {
    pub fn backend(&mut self, kind: BackendKind) {
        match kind {
            BackendKind::Hermes => self.hermes += 1,
            BackendKind::OpenAi => self.openai += 1,
            BackendKind::Codex => self.codex += 1,
            BackendKind::ClaudeCode => self.claude_code += 1,
            BackendKind::Acp => self.acp += 1,
        }
    }
}

/// The settings that change how Mosspit behaves. A switch the system manages is none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Switches {
    pub notifications: NotificationSettings,
    pub keep_running: Option<bool>,
    pub start_at_login: Option<bool>,
    /// Whether it checks and whether it installs. None when a store updates the app.
    pub updates: Option<(bool, bool)>,
}

/// The block "Copy details" copies: the start facts, the counts, the switches, then the end
/// of the log.
pub fn details(facts: &StartFacts, counts: Counts, switches: Switches, tail: &[String]) -> String {
    let on = |value: bool| if value { "on" } else { "off" };
    let managed = |value: Option<bool>| value.map_or("managed by the system", on);
    let mut lines = vec!["Mosspit details".to_owned(), String::new()];
    for (name, value) in facts.pairs() {
        lines.push(format!("{name}: {value}"));
    }
    lines.push(format!(
        "backends: {} hermes, {} openai, {} codex, {} claude code, {} agents",
        counts.hermes, counts.openai, counts.codex, counts.claude_code, counts.acp
    ));
    lines.push(format!("bots: {}", counts.bots));
    lines.push(format!("schedules: {}", counts.schedules));
    let notify = switches.notifications;
    lines.push(format!(
        "notifications: waiting on you {}, finished {}, stuck {}",
        on(notify.needs_you),
        on(notify.finished),
        on(notify.stuck)
    ));
    lines.push(format!("keep running: {}", managed(switches.keep_running)));
    lines.push(format!(
        "start at login: {}",
        managed(switches.start_at_login)
    ));
    lines.push(match switches.updates {
        Some((check, install)) => format!(
            "updates: check {}, install automatically {}",
            on(check),
            on(install)
        ),
        None => "updates: from the store".to_owned(),
    });
    lines.push(String::new());
    lines.push(format!("Last {} lines of the log:", tail.len()));
    lines.push("```".to_owned());
    lines.extend(tail.iter().cloned());
    lines.push("```".to_owned());
    lines.join("\n")
}

#[cfg(test)]
mod tests;
