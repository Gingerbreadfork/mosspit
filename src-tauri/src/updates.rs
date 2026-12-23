//! Finds, downloads and installs new releases for the window. An rpm install goes through dnf,
//! which applies the system's rule for downloaded packages, as plain `rpm -U` refuses one
//! without an OpenPGP signature.

use std::sync::Mutex;

use serde::Serialize;
use tauri::ipc::Channel;
use tauri::{AppHandle, State};
use ts_rs::TS;

/// A newer release than the one running.
#[derive(Clone, Debug, Serialize, TS)]
#[ts(export)]
pub struct NewRelease {
    pub version: String,
    /// The release notes, which may be empty.
    pub notes: String,
}

/// The release the last check found, and its package once downloaded.
#[derive(Default)]
pub struct Pending(Mutex<Option<Found>>);

#[cfg(desktop)]
struct Found {
    update: tauri_plugin_updater::Update,
    package: Option<Vec<u8>>,
}

#[cfg(mobile)]
struct Found;

#[cfg(desktop)]
impl Pending {
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Found>> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Looks for a newer release and keeps it for the download.
#[tauri::command]
pub async fn update_check(
    app: AppHandle,
    pending: State<'_, Pending>,
) -> Result<Option<NewRelease>, String> {
    #[cfg(desktop)]
    {
        use tauri_plugin_updater::UpdaterExt;
        let updater = app.updater().map_err(|error| error.to_string())?;
        let update = updater.check().await.map_err(|error| error.to_string())?;
        let release = update.as_ref().map(|update| NewRelease {
            version: update.version.clone(),
            notes: update.body.clone().unwrap_or_default(),
        });
        *pending.lock() = update.map(|update| Found {
            update,
            package: None,
        });
        Ok(release)
    }
    #[cfg(mobile)]
    {
        let _ = (app, pending);
        Ok(None)
    }
}

/// Downloads and verifies the package, reporting progress from 0 to 1 when its size is known.
#[tauri::command]
pub async fn update_download(
    pending: State<'_, Pending>,
    progress: Channel<f64>,
) -> Result<(), String> {
    #[cfg(desktop)]
    {
        let Some(update) = pending.lock().as_ref().map(|found| found.update.clone()) else {
            return Err("There is no update to download.".to_owned());
        };
        let mut got = 0u64;
        let package = update
            .download(
                |chunk, total| {
                    got += chunk as u64;
                    if let Some(total) = total.filter(|total| *total > 0) {
                        let _ = progress.send((got as f64 / total as f64).min(1.0));
                    }
                },
                || {
                    let _ = progress.send(1.0);
                },
            )
            .await
            .map_err(|error| error.to_string())?;
        // A check while downloading may have found another release.
        if let Some(found) = pending.lock().as_mut()
            && found.update.version == update.version
        {
            found.package = Some(package);
        }
        Ok(())
    }
    #[cfg(mobile)]
    {
        let _ = (pending, progress);
        Err("Updates come from the store.".to_owned())
    }
}

/// Installs the downloaded package. The new version runs after a restart.
#[tauri::command]
pub async fn update_install(pending: State<'_, Pending>) -> Result<(), String> {
    #[cfg(desktop)]
    {
        let found = pending
            .lock()
            .as_ref()
            .and_then(|found| Some((found.update.clone(), found.package.clone()?)));
        let Some((update, package)) = found else {
            return Err("The update has not been downloaded.".to_owned());
        };
        // The password prompt keeps this waiting as long as the person takes.
        tauri::async_runtime::spawn_blocking(move || install(&update, &package))
            .await
            .map_err(|error| error.to_string())?
    }
    #[cfg(mobile)]
    {
        let _ = pending;
        Err("Updates come from the store.".to_owned())
    }
}

/// Lets go of the release and its package.
#[tauri::command]
pub fn update_close(pending: State<'_, Pending>) {
    *pending
        .0
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
}

#[cfg(desktop)]
fn install(update: &tauri_plugin_updater::Update, package: &[u8]) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        use tauri::utils::{config::BundleType, platform::bundle_type};
        if bundle_type() == Some(BundleType::Rpm)
            && let Some(dnf) = dnf::find()
        {
            update.verify(package).map_err(|error| error.to_string())?;
            return dnf::install(dnf, package);
        }
    }
    update.install(package).map_err(|error| error.to_string())
}

#[cfg(target_os = "linux")]
mod dnf {
    use std::path::Path;
    use std::process::{Command, Stdio};

    /// The system's own dnf and pkexec. dnf runs as root, so neither is looked for on the
    /// PATH, where the person's own folders may come first.
    const DNF: &str = "/usr/bin/dnf";
    const PKEXEC: &str = "/usr/bin/pkexec";
    /// pkexec's exit code when the person closed the password prompt.
    const DISMISSED: i32 = 126;
    /// pkexec's exit code when the system did not allow it.
    const NOT_ALLOWED: i32 = 127;

    /// Where the system keeps dnf, when it has it.
    pub fn find() -> Option<&'static Path> {
        Some(Path::new(DNF)).filter(|dnf| dnf.is_file())
    }

    /// Installs a verified package through dnf as root, asking for the password with pkexec.
    pub fn install(dnf: &Path, package: &[u8]) -> Result<(), String> {
        let dir = tempfile::Builder::new()
            .prefix("mosspit-update")
            .tempdir()
            .map_err(|error| format!("Couldn't save the package: {error}"))?;
        // dnf treats an argument as a local package by its .rpm ending.
        let file = dir.path().join("mosspit.rpm");
        std::fs::write(&file, package)
            .map_err(|error| format!("Couldn't save the package: {error}"))?;
        let output = Command::new(PKEXEC)
            .arg(dnf)
            .args(["install", "-y"])
            .arg(&file)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(|error| format!("Couldn't start pkexec: {error}"))?;
        match output.status.code() {
            Some(0) => Ok(()),
            Some(DISMISSED) => Err("The password prompt was closed.".to_owned()),
            Some(NOT_ALLOWED) => Err("The system did not allow installing it.".to_owned()),
            _ => Err(failure(&String::from_utf8_lossy(&output.stderr))),
        }
    }

    /// What dnf said last, which names the reason it stopped.
    pub fn failure(stderr: &str) -> String {
        match stderr
            .lines()
            .rev()
            .map(str::trim)
            .find(|line| !line.is_empty())
        {
            Some(line) => format!("dnf stopped: {line}"),
            None => "dnf could not install it.".to_owned(),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Set for the copy of the test below that runs with a planted dnf on its PATH.
        const PLANTED: &str = "MOSSPIT_TEST_PLANTED_DNF";

        #[test]
        fn a_dnf_on_the_path_is_never_found() {
            if std::env::var_os(PLANTED).is_some() {
                assert!(find().is_none_or(|dnf| dnf == Path::new("/usr/bin/dnf")));
                return;
            }
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("dnf"), b"").unwrap();
            let run = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "updates::dnf::tests::a_dnf_on_the_path_is_never_found",
                ])
                .env("PATH", dir.path())
                .env(PLANTED, "1")
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&run.stdout);
            assert!(run.status.success() && said.contains("1 passed"), "{said}");
        }

        #[test]
        fn failure_names_dnf_last_words() {
            assert_eq!(
                failure("Updating and loading repositories:\nProblem: conflicting requests\n\n"),
                "dnf stopped: Problem: conflicting requests"
            );
            assert_eq!(failure("  \n"), "dnf could not install it.");
        }
    }
}
