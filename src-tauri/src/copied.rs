//! Files the person copied in a file manager. This webview gives a paste only their paths,
//! so the shell reads the list from the desktop's clipboard and the files from disk.

use std::collections::VecDeque;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::Serialize;
use tauri::AppHandle;
use ts_rs::TS;

/// The largest copied file the shell reads.
const MAX_BYTES: u64 = 64_000_000;
/// How many pastes are remembered while the window reads their files.
const MAX_PASTES: usize = 8;

/// A copied file that can be read: its path, name and size.
pub struct Copied {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
}

/// A file the person copied in a file manager.
#[derive(Clone, Debug, Serialize, TS)]
#[ts(export)]
pub struct CopiedFile {
    /// What `copied_file` is asked for, once.
    pub id: u64,
    pub name: String,
    pub size: u64,
}

/// The files each recent paste listed, until the window asks for them.
#[derive(Default)]
pub struct Listed(Mutex<Pastes>);

#[derive(Default)]
struct Pastes {
    last_id: u64,
    /// Each paste's files by id, the oldest paste first.
    files: VecDeque<Vec<(u64, Copied)>>,
}

impl Listed {
    /// Remembers one paste's files, each under an id that is never used again.
    pub fn remember(&self, files: Vec<Copied>) -> Vec<CopiedFile> {
        if files.is_empty() {
            return Vec::new();
        }
        let mut pastes = self.lock();
        let mut shown = Vec::with_capacity(files.len());
        let mut paste = Vec::with_capacity(files.len());
        for file in files {
            pastes.last_id += 1;
            shown.push(CopiedFile {
                id: pastes.last_id,
                name: file.name.clone(),
                size: file.size,
            });
            paste.push((pastes.last_id, file));
        }
        if pastes.files.len() == MAX_PASTES {
            pastes.files.pop_front();
        }
        pastes.files.push_back(paste);
        shown
    }

    /// Hands over a listed file and forgets it.
    pub fn take(&self, id: u64) -> Option<Copied> {
        let mut pastes = self.lock();
        let file = pastes.files.iter_mut().find_map(|paste| {
            let at = paste.iter().position(|(listed, _)| *listed == id)?;
            Some(paste.swap_remove(at).1)
        });
        pastes.files.retain(|paste| !paste.is_empty());
        file
    }

    fn lock(&self) -> MutexGuard<'_, Pastes> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A listed file's bytes, or `None` when it is too large. The checks are made again here, as
/// the file may have changed since it was listed.
pub fn read(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    // Checked before opening, as opening a pipe waits for something to write to it.
    let Some(now) = describe(path) else {
        return Err(ErrorKind::NotFound.into());
    };
    if now.size > MAX_BYTES {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    Ok((bytes.len() as u64 <= MAX_BYTES).then_some(bytes))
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

    fn listed(name: &str) -> Copied {
        Copied {
            path: PathBuf::from("/home/me").join(name),
            name: name.to_owned(),
            size: 5,
        }
    }

    fn paste(listing: &Listed, names: &[&str]) -> Vec<u64> {
        let files = names.iter().map(|name| listed(name)).collect();
        listing.remember(files).iter().map(|file| file.id).collect()
    }

    fn name_of(listing: &Listed, id: u64) -> Option<String> {
        listing.take(id).map(|file| file.name)
    }

    #[test]
    fn a_paste_during_another_leaves_the_first_ones_files_alone() {
        let listing = Listed::default();
        let first = paste(&listing, &["a.txt", "b.txt"]);
        assert_eq!(name_of(&listing, first[0]).as_deref(), Some("a.txt"));
        let second = paste(&listing, &["c.txt", "d.txt"]);
        assert_eq!(name_of(&listing, second[0]).as_deref(), Some("c.txt"));
        assert_eq!(name_of(&listing, first[1]).as_deref(), Some("b.txt"));
        assert_eq!(name_of(&listing, second[1]).as_deref(), Some("d.txt"));
    }

    #[test]
    fn a_file_is_handed_over_once_and_its_id_is_never_used_again() {
        let listing = Listed::default();
        let first = paste(&listing, &["a.txt"]);
        assert!(listing.take(first[0]).is_some());
        assert!(listing.take(first[0]).is_none());
        assert!(listing.lock().files.is_empty());
        let second = paste(&listing, &["b.txt"]);
        assert_ne!(first, second);
        assert!(listing.take(first[0]).is_none());
    }

    #[test]
    fn pastes_that_are_never_read_do_not_pile_up() {
        let listing = Listed::default();
        let many: Vec<String> = (0..500).map(|n| format!("{n}.txt")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        let oldest = paste(&listing, &["old.txt"]);
        let large = paste(&listing, &many);
        for _ in 0..MAX_PASTES - 1 {
            paste(&listing, &["new.txt"]);
        }
        assert_eq!(listing.lock().files.len(), MAX_PASTES);
        assert!(listing.take(oldest[0]).is_none());
        assert_eq!(name_of(&listing, large[0]).as_deref(), Some("0.txt"));
        assert_eq!(name_of(&listing, large[499]).as_deref(), Some("499.txt"));
    }

    #[test]
    fn a_file_is_checked_again_when_it_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.md");
        std::fs::write(&path, b"hello").unwrap();
        assert!(describe(&path).is_some());
        assert_eq!(read(&path).unwrap().as_deref(), Some(&b"hello"[..]));

        // Grown past the limit since it was listed.
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(MAX_BYTES + 1).unwrap();
        assert!(read(&path).unwrap().is_none());
        file.set_len(MAX_BYTES).unwrap();
        assert!(read(&path).unwrap().is_some());

        // Replaced by a folder, then gone.
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(read(&path).is_err());
        std::fs::remove_dir(&path).unwrap();
        assert!(read(&path).is_err());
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
