//! Files the person copied in a file manager. This webview gives a paste only their paths,
//! so the shell reads the list from the desktop's clipboard and the files from disk.

use std::path::{Path, PathBuf};

use tauri::AppHandle;

/// The largest copied file the shell reads.
pub const MAX_BYTES: u64 = 64_000_000;

/// A copied file that can be read: its path, name and size.
pub struct Copied {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
}

/// The files on the clipboard, in order. Folders and files that can't be read are left out.
pub async fn files(app: &AppHandle) -> Vec<Copied> {
    let paths = paths(app).await;
    tauri::async_runtime::spawn_blocking(move || paths.iter().filter_map(|p| describe(p)).collect())
        .await
        .unwrap_or_default()
}

fn describe(path: &Path) -> Option<Copied> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    Some(Copied {
        path: path.to_owned(),
        name: path.file_name()?.to_string_lossy().into_owned(),
        size: meta.len(),
    })
}

/// The paths the clipboard lists as copied files.
#[cfg(target_os = "linux")]
async fn paths(app: &AppHandle) -> Vec<PathBuf> {
    use std::sync::mpsc;
    use std::time::Duration;

    /// An older format that some file managers still write.
    const COPIED_FILES: &str = "x-special/gnome-copied-files";

    let (tx, rx) = mpsc::channel();
    // The clipboard is read on the thread that runs the window.
    let asked = app.run_on_main_thread(move || {
        let clipboard = gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD);
        let mut addresses: Vec<String> = clipboard
            .wait_for_uris()
            .iter()
            .map(ToString::to_string)
            .collect();
        if addresses.is_empty()
            && let Some(data) = clipboard.wait_for_contents(&gtk::gdk::Atom::intern(COPIED_FILES))
        {
            addresses = String::from_utf8_lossy(&data.data())
                .lines()
                .map(str::to_owned)
                .collect();
        }
        let paths = addresses.iter().filter_map(|a| path_of(a)).collect();
        let _ = tx.send(paths);
    });
    if asked.is_err() {
        return Vec::new();
    }
    tauri::async_runtime::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(3)))
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default()
}

/// The path a `file://` address names. Any other line, such as "copy", names none.
#[cfg(unix)]
fn path_of(address: &str) -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let rest = address.trim().strip_prefix("file://")?;
    // An address may name this machine before the path.
    let path = rest.strip_prefix("localhost").unwrap_or(rest);
    if !path.starts_with('/') {
        return None;
    }
    let mut bytes = Vec::with_capacity(path.len());
    let mut rest = path.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        if byte == b'%' {
            let hex = std::str::from_utf8(tail.get(..2)?).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
            rest = &tail[2..];
        } else {
            bytes.push(byte);
            rest = tail;
        }
    }
    Some(PathBuf::from(OsString::from_vec(bytes)))
}

/// Other platforms hand copied files to the page themselves.
#[cfg(not(target_os = "linux"))]
async fn paths(_app: &AppHandle) -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_described_and_a_folder_or_a_missing_path_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.md");
        std::fs::write(&file, b"hello").unwrap();

        let copied = describe(&file).unwrap();
        assert_eq!(copied.name, "notes.md");
        assert_eq!(copied.size, 5);
        assert_eq!(copied.path, file);

        assert!(describe(dir.path()).is_none());
        assert!(describe(&dir.path().join("gone.txt")).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_file_address_becomes_its_path() {
        let path = |address| path_of(address).map(|p| p.to_string_lossy().into_owned());
        assert_eq!(
            path("file:///home/me/notes.md"),
            Some("/home/me/notes.md".into())
        );
        assert_eq!(
            path("file:///home/me/my%20notes%20%C3%A9.md\r"),
            Some("/home/me/my notes é.md".into())
        );
        assert_eq!(
            path("file://localhost/tmp/a.txt"),
            Some("/tmp/a.txt".into())
        );
        assert_eq!(path("copy"), None);
        assert_eq!(path("https://example.com/a.png"), None);
        assert_eq!(path("file://other-machine/tmp/a.txt"), None);
        assert_eq!(path("file:///tmp/bad%2"), None);
        assert_eq!(path("file:///tmp/bad%zz"), None);
    }
}
