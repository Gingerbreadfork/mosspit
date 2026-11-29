//! Finding Codex, starting its app server, and reading what it writes a line at a time.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, BufReader};
use tokio::process::{Child, Command};

use crate::backend::BackendError;

/// The name of Codex's program.
const PROGRAM: &str = "codex";
/// The only arguments the app server is ever started with.
pub const ARGUMENTS: [&str; 1] = ["app-server"];

pub const NOT_FOUND: &str =
    "Mosspit can't find Codex on this computer. Install it, or say where it is, then try again.";

/// The two ends of a running app server.
pub struct Pipes {
    pub reader: Box<dyn AsyncRead + Send + Unpin>,
    pub writer: Box<dyn AsyncWrite + Send + Unpin>,
    /// The app server's process, when there is one. It is killed when dropped.
    pub child: Option<Child>,
}

/// Finds and starts Codex's app server.
#[async_trait]
pub trait Launcher: Send + Sync {
    /// Whether Codex can be found.
    fn found(&self) -> bool;

    async fn launch(&self) -> Result<Pipes, BackendError>;
}

/// Finds no Codex, for a core that must never start one.
pub struct NoCodex;

#[async_trait]
impl Launcher for NoCodex {
    fn found(&self) -> bool {
        false
    }

    async fn launch(&self) -> Result<Pipes, BackendError> {
        Err(BackendError::InvalidRequest(NOT_FOUND.to_owned()))
    }
}

/// Starts the real Codex as a child process.
pub struct ProcessLauncher {
    /// The path the person gave, empty when they gave none.
    given: String,
    /// Where Codex was last found, and when.
    located: Mutex<Option<(Instant, PathBuf)>>,
}

/// How long a search for Codex is trusted before looking again.
const LOCATED_FOR: Duration = Duration::from_secs(30);
/// How long one copy of Codex has to say its version.
const VERSION_WAIT: Duration = Duration::from_secs(3);

impl ProcessLauncher {
    pub fn new(given: &str) -> Self {
        Self {
            given: given.trim().to_owned(),
            located: Mutex::new(None),
        }
    }

    /// The Codex to run. With several installed and none named by the person, the newest.
    fn locate(&self) -> Option<PathBuf> {
        let mut located = self
            .located
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((at, found)) = located.as_ref()
            && at.elapsed() < LOCATED_FOR
            && is_program(found)
        {
            return Some(found.clone());
        }
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let path = std::env::var_os("PATH");
        let found = if self.given.is_empty() {
            newest_of(
                codex_candidates(path.as_deref(), home.as_deref()),
                program_version,
            )
        } else {
            find_codex(&self.given, path.as_deref(), home.as_deref())
        };
        *located = found.clone().map(|found| (Instant::now(), found));
        found
    }
}

/// The copy with the highest version, or the first when none says its version.
pub fn newest_of(
    candidates: Vec<PathBuf>,
    version: impl Fn(&Path) -> Option<Vec<u64>>,
) -> Option<PathBuf> {
    if candidates.len() < 2 {
        return candidates.into_iter().next();
    }
    let mut best: Option<(Vec<u64>, PathBuf)> = None;
    for candidate in &candidates {
        let Some(found) = version(candidate) else {
            continue;
        };
        if best.as_ref().is_none_or(|(known, _)| found > *known) {
            best = Some((found, candidate.clone()));
        }
    }
    best.map(|(_, path)| path)
        .or_else(|| candidates.into_iter().next())
}

/// The version a copy of Codex reports, such as "codex-cli 0.167.0", as numbers that sort.
fn program_version(program: &Path) -> Option<Vec<u64>> {
    let mut child = std::process::Command::new(program)
        .arg("--version")
        .env("PATH", path_with(program, std::env::var_os("PATH")))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < VERSION_WAIT => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let output = child.wait_with_output().ok()?;
    version_numbers(&String::from_utf8_lossy(&output.stdout))
}

/// The numbers of the last word of a version line.
pub fn version_numbers(line: &str) -> Option<Vec<u64>> {
    line.split_whitespace()
        .last()?
        .split('.')
        .map(|part| part.parse().ok())
        .collect()
}

#[async_trait]
impl Launcher for ProcessLauncher {
    fn found(&self) -> bool {
        self.locate().is_some()
    }

    async fn launch(&self) -> Result<Pipes, BackendError> {
        let program = self
            .locate()
            .ok_or_else(|| BackendError::InvalidRequest(NOT_FOUND.to_owned()))?;
        let mut command = Command::new(&program);
        command
            .args(ARGUMENTS)
            .env("PATH", path_with(&program, std::env::var_os("PATH")))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = command.spawn().map_err(|_| {
            BackendError::InvalidRequest(
                "Mosspit found Codex but couldn't start it. Check that it runs from a terminal, then try again.".to_owned(),
            )
        })?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(BackendError::Protocol(
                "the app server's pipes weren't opened".to_owned(),
            ));
        };
        Ok(Pipes {
            reader: Box::new(stdout),
            writer: Box::new(stdin),
            child: Some(child),
        })
    }
}

/// `PATH` with the folder that holds `program` in front, since Codex may need the Node
/// installed beside it.
pub fn path_with(program: &Path, path: Option<OsString>) -> OsString {
    let mut folders: Vec<PathBuf> = program
        .parent()
        .map(Path::to_path_buf)
        .into_iter()
        .collect();
    if let Some(path) = &path {
        folders.extend(std::env::split_paths(path));
    }
    std::env::join_paths(folders).unwrap_or_else(|_| path.unwrap_or_default())
}

/// Where Codex is: the path the person gave, else on `PATH`, else in the places it is usually
/// installed under the home folder, else `/usr/local/bin`. A given path that holds no Codex
/// finds nothing, so a mistake there is never covered up by another copy.
pub fn find_codex(given: &str, path: Option<&OsStr>, home: Option<&Path>) -> Option<PathBuf> {
    let given = given.trim();
    if !given.is_empty() {
        let given = match (given.strip_prefix("~/"), home) {
            (Some(rest), Some(home)) => home.join(rest),
            _ => PathBuf::from(given),
        };
        if is_program(&given) {
            return Some(given);
        }
        let inside = given.join(PROGRAM);
        return is_program(&inside).then_some(inside);
    }
    codex_candidates(path, home).into_iter().next()
}

/// Every copy of Codex on `PATH` and in the usual places, in that order, each once.
pub fn codex_candidates(path: Option<&OsStr>, home: Option<&Path>) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = path
        .map(|path| std::env::split_paths(path).collect())
        .unwrap_or_default();
    if let Some(home) = home {
        folders.push(home.join(".local/bin"));
        folders.push(home.join(".npm-global/bin"));
        folders.extend(nvm_nodes(home));
        folders.push(home.join(".bun/bin"));
        folders.push(home.join(".volta/bin"));
        folders.push(home.join(".local/share/pnpm"));
    }
    folders.push(PathBuf::from("/usr/local/bin"));
    let mut seen = Vec::new();
    for candidate in folders
        .into_iter()
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join(PROGRAM))
        .filter(|candidate| is_program(candidate))
    {
        let real = std::fs::canonicalize(&candidate).unwrap_or_else(|_| candidate.clone());
        if !seen.iter().any(|(known, _)| *known == real) {
            seen.push((real, candidate));
        }
    }
    seen.into_iter().map(|(_, candidate)| candidate).collect()
}

/// The `bin` folder of every Node that nvm installed, newest first. Codex lives under
/// whichever Node it was installed with, which need not be the newest.
fn nvm_nodes(home: &Path) -> Vec<PathBuf> {
    let Ok(versions) = std::fs::read_dir(home.join(".nvm/versions/node")) else {
        return Vec::new();
    };
    let mut nodes: Vec<(Vec<u64>, PathBuf)> = versions
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            Some((node_version(&name)?, entry.path().join("bin")))
        })
        .collect();
    nodes.sort_by(|a, b| b.0.cmp(&a.0));
    nodes.into_iter().map(|(_, bin)| bin).collect()
}

/// A folder name such as "v22.11.0" as numbers that sort by age.
fn node_version(name: &str) -> Option<Vec<u64>> {
    name.strip_prefix('v')?
        .split('.')
        .map(|part| part.parse().ok())
        .collect()
}

/// A file anyone may run.
fn is_program(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// One read from the app server.
#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    Text(String),
    /// A line passed the limit. Nothing after it can be trusted to line up.
    TooLong,
    /// The app server closed its output.
    End,
}

/// Reads lines of at most `limit` bytes.
pub struct Lines {
    reader: BufReader<Box<dyn AsyncRead + Send + Unpin>>,
    limit: usize,
}

impl Lines {
    pub fn new(reader: Box<dyn AsyncRead + Send + Unpin>, limit: usize) -> Self {
        Self {
            reader: BufReader::new(reader),
            limit,
        }
    }

    pub async fn next(&mut self) -> Line {
        let mut line = Vec::new();
        loop {
            let buffer = match self.reader.fill_buf().await {
                Ok(buffer) => buffer,
                Err(_) => return Line::End,
            };
            if buffer.is_empty() {
                return Line::End;
            }
            let (taken, ended) = match buffer.iter().position(|&b| b == b'\n') {
                Some(at) => (at + 1, true),
                None => (buffer.len(), false),
            };
            line.extend_from_slice(&buffer[..taken]);
            self.reader.consume(taken);
            if line.len() > self.limit + 1 {
                return Line::TooLong;
            }
            if ended {
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                return Line::Text(String::from_utf8_lossy(&line).into_owned());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use tokio::io::AsyncWriteExt;

    fn program(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn a_given_file_or_folder_is_used_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let elsewhere = dir.path().join("elsewhere/codex");
        program(&elsewhere);
        let on_path = dir.path().join("bin/codex");
        program(&on_path);
        let path = OsString::from(dir.path().join("bin"));

        let found = find_codex(elsewhere.to_str().unwrap(), Some(&path), None);
        assert_eq!(found, Some(elsewhere.clone()));
        let folder = dir.path().join("elsewhere");
        let found = find_codex(folder.to_str().unwrap(), Some(&path), None);
        assert_eq!(found, Some(elsewhere));
        let wrong = dir.path().join("nothing-here");
        assert_eq!(find_codex(wrong.to_str().unwrap(), Some(&path), None), None);
    }

    #[test]
    fn a_given_path_may_start_at_home() {
        let home = tempfile::tempdir().unwrap();
        let tool = home.path().join("tools/codex");
        program(&tool);
        assert_eq!(
            find_codex("~/tools/codex", None, Some(home.path())),
            Some(tool)
        );
    }

    #[test]
    fn path_comes_before_the_usual_places() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        program(&home.join(".local/bin/codex"));
        let on_path = dir.path().join("bin/codex");
        program(&on_path);
        let path = OsString::from(dir.path().join("bin"));
        assert_eq!(find_codex("", Some(&path), Some(&home)), Some(on_path));
    }

    #[test]
    fn with_several_copies_the_newest_is_run() {
        let old = PathBuf::from("/usr/local/bin/codex");
        let new = PathBuf::from("/home/me/.nvm/versions/node/v24.1.0/bin/codex");
        let versions = |path: &Path| {
            Some(if path.starts_with("/usr") {
                vec![0, 125, 0]
            } else {
                vec![0, 167, 0]
            })
        };
        assert_eq!(
            newest_of(vec![old.clone(), new.clone()], versions),
            Some(new.clone())
        );
        assert_eq!(newest_of(vec![new.clone(), old], versions), Some(new));
    }

    #[test]
    fn a_copy_that_gives_no_version_loses_to_one_that_does() {
        let silent = PathBuf::from("/usr/local/bin/codex");
        let known = PathBuf::from("/home/me/.local/bin/codex");
        let versions = |path: &Path| path.starts_with("/home").then(|| vec![0, 1, 0]);
        assert_eq!(
            newest_of(vec![silent.clone(), known.clone()], versions),
            Some(known)
        );
        assert_eq!(
            newest_of(vec![silent.clone()], |_| None),
            Some(silent.clone())
        );
        let other = PathBuf::from("/opt/codex");
        assert_eq!(
            newest_of(vec![silent.clone(), other], |_| None),
            Some(silent)
        );
    }

    #[test]
    fn a_version_line_reads_as_numbers() {
        assert_eq!(
            version_numbers("codex-cli 0.167.0\n"),
            Some(vec![0, 167, 0])
        );
        assert_eq!(version_numbers("0.9"), Some(vec![0, 9]));
        assert_eq!(version_numbers("codex-cli unknown"), None);
        assert_eq!(version_numbers(""), None);
    }

    #[test]
    fn every_copy_is_listed_once_in_search_order() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let local = home.join(".local/bin/codex");
        program(&local);
        let on_path = dir.path().join("bin/codex");
        program(&on_path);
        let path = std::env::join_paths([dir.path().join("bin"), dir.path().join("bin")]).unwrap();
        // A copy in the system's own folder may follow on a machine that has one.
        let found = codex_candidates(Some(&path), Some(&home));
        assert_eq!(found[..2], [on_path.clone(), local]);
        assert_eq!(found.iter().filter(|copy| **copy == on_path).count(), 1);
    }

    #[test]
    fn the_newest_nvm_node_is_searched() {
        let home = tempfile::tempdir().unwrap();
        let old = home.path().join(".nvm/versions/node/v9.11.2/bin/codex");
        let new = home.path().join(".nvm/versions/node/v22.4.0/bin/codex");
        program(&old);
        program(&new);
        assert_eq!(find_codex("", None, Some(home.path())), Some(new));
    }

    #[test]
    fn a_copy_under_an_older_nvm_node_is_found() {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(home.path().join(".nvm/versions/node/v26.1.0/bin")).unwrap();
        let older = home.path().join(".nvm/versions/node/v20.11.0/bin/codex");
        program(&older);
        assert!(codex_candidates(None, Some(home.path())).contains(&older));
    }

    #[test]
    fn each_usual_place_is_searched() {
        for place in [
            ".local/bin",
            ".npm-global/bin",
            ".bun/bin",
            ".volta/bin",
            ".local/share/pnpm",
        ] {
            let home = tempfile::tempdir().unwrap();
            let tool = home.path().join(place).join("codex");
            program(&tool);
            assert_eq!(
                find_codex("", None, Some(home.path())),
                Some(tool),
                "{place}"
            );
        }
    }

    #[test]
    fn a_file_that_cannot_run_is_not_codex() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("codex");
        std::fs::write(&file, "").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(find_codex(file.to_str().unwrap(), None, None), None);
    }

    #[test]
    fn codex_starts_with_its_folder_first_on_path() {
        let path = path_with(
            Path::new("/opt/node/bin/codex"),
            Some(OsString::from("/usr/bin:/bin")),
        );
        assert_eq!(path, OsString::from("/opt/node/bin:/usr/bin:/bin"));
    }

    #[tokio::test]
    async fn lines_are_read_whole_and_a_long_one_is_refused() {
        let (mut ours, theirs) = tokio::io::duplex(64);
        let mut lines = Lines::new(Box::new(theirs), 16);
        let writer = tokio::spawn(async move {
            ours.write_all(b"{\"a\":1}\r\nshort\n").await.unwrap();
            ours.write_all(&[b'x'; 40]).await.unwrap();
            ours.write_all(b"\n").await.unwrap();
        });
        assert_eq!(lines.next().await, Line::Text("{\"a\":1}".into()));
        assert_eq!(lines.next().await, Line::Text("short".into()));
        assert_eq!(lines.next().await, Line::TooLong);
        writer.await.unwrap();
    }

    #[tokio::test]
    async fn a_closed_pipe_ends_the_lines() {
        let (ours, theirs) = tokio::io::duplex(64);
        drop(ours);
        let mut lines = Lines::new(Box::new(theirs), 16);
        assert_eq!(lines.next().await, Line::End);
    }
}
