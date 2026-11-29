//! The log file in the data folder. The core says what happened; this writes it down.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use mosspit_core::log::LineSubscriber;

/// The folder inside the data folder that holds the log.
pub const FOLDER: &str = "logs";
const FILE: &str = "mosspit.log";
/// The size at which the log is set aside and a new one begun.
pub const LIMIT: u64 = 1024 * 1024;

/// The log folder for a data folder.
pub fn folder(data_dir: &Path) -> PathBuf {
    data_dir.join(FOLDER)
}

/// The open log, which keeps `mosspit.log` and two older files beside it.
pub struct LogFile {
    dir: PathBuf,
    limit: u64,
    open: Mutex<Option<Open>>,
}

struct Open {
    file: File,
    size: u64,
}

impl LogFile {
    /// Opens the log in `dir`, creating the folder, and appends to what is there.
    pub fn open(dir: &Path, limit: u64) -> io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let open = open_current(dir)?;
        Ok(Self {
            dir: dir.to_owned(),
            limit,
            open: Mutex::new(Some(open)),
        })
    }

    /// Writes one line straight to the file, so it is there even if the process ends next.
    /// A log that can't be written is given up on quietly.
    pub fn write_line(&self, line: &str) {
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        let length = line.len() as u64 + 1;
        let full = open
            .as_ref()
            .is_some_and(|current| current.size > 0 && current.size + length > self.limit);
        if full {
            *open = None;
            *open = self.rotate().ok();
        }
        let Some(current) = open.as_mut() else {
            return;
        };
        let mut bytes = Vec::with_capacity(line.len() + 1);
        bytes.extend_from_slice(line.as_bytes());
        bytes.push(b'\n');
        if current.file.write_all(&bytes).is_ok() {
            current.size += length;
        }
    }

    /// Renames the log to `.1` and the old `.1` to `.2`, drops anything older, and begins anew.
    fn rotate(&self) -> io::Result<Open> {
        let path = |n: u8| numbered(&self.dir, n);
        let _ = std::fs::remove_file(path(2));
        let _ = std::fs::rename(path(1), path(2));
        let _ = std::fs::rename(self.dir.join(FILE), path(1));
        open_current(&self.dir)
    }
}

fn open_current(dir: &Path) -> io::Result<Open> {
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(FILE))?;
    let size = file.metadata()?.len();
    Ok(Open { file, size })
}

fn numbered(dir: &Path, n: u8) -> PathBuf {
    dir.join(format!("{FILE}.{n}"))
}

/// Opens the log and sends every event of Mosspit's to it from now on, panics included.
pub fn install(dir: &Path) -> io::Result<()> {
    let log = Arc::new(LogFile::open(dir, LIMIT)?);
    let writer = log.clone();
    let subscriber = LineSubscriber::new(move |line: &str| writer.write_line(line));
    if tracing::subscriber::set_global_default(subscriber).is_err() {
        return Err(io::Error::other("a log was already installed"));
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        mosspit_core::log::panicked(info);
        previous(info);
    }));
    Ok(())
}

/// The last `count` lines of the log, reaching into the previous file when the current one is
/// short. Oldest first.
pub fn tail(dir: &Path, count: usize) -> Vec<String> {
    let mut lines = read_lines(&dir.join(FILE));
    if lines.len() < count {
        let mut older = read_lines(&numbered(dir, 1));
        older.append(&mut lines);
        lines = older;
    }
    let skip = lines.len().saturating_sub(count);
    lines.split_off(skip)
}

fn read_lines(path: &Path) -> Vec<String> {
    let Ok(file) = File::open(path) else {
        return Vec::new();
    };
    BufReader::new(file)
        .split(b'\n')
        .map_while(Result::ok)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .collect()
}

#[cfg(test)]
mod tests;
