//! Finding a program, starting it, and reading what it writes a line at a time.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, BufReader};
use tokio::process::{Child, Command};

use crate::backend::BackendError;

/// The two ends of a running program.
pub struct Pipes {
    pub reader: Box<dyn AsyncRead + Send + Unpin>,
    pub writer: Box<dyn AsyncWrite + Send + Unpin>,
    /// The program's process, when there is one. It is killed when dropped.
    pub child: Option<Child>,
}

/// Finds and starts a program.
#[async_trait]
pub trait Launcher: Send + Sync {
    /// Whether the program can be found.
    fn found(&self) -> bool;

    async fn launch(&self) -> Result<Pipes, BackendError>;
}

/// Finds nothing, for a core that must never start a program.
pub struct NoProgram(pub &'static str);

#[async_trait]
impl Launcher for NoProgram {
    fn found(&self) -> bool {
        false
    }

    async fn launch(&self) -> Result<Pipes, BackendError> {
        Err(BackendError::InvalidRequest(self.0.to_owned()))
    }
}

/// Where a program is looked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Locate {
    /// On `PATH`, then in `extra` and the usual places under the home folder. The newest copy
    /// wins when there are several.
    Search { name: String, extra: Vec<String> },
    /// The path the person gave. A folder is searched for `name` inside it, when there is one.
    Given { path: String, name: String },
}

/// Starts a program on this computer as a child process.
pub struct ProcessLauncher {
    locate: Locate,
    args: Vec<String>,
    /// What the program is called in a sentence, such as "Codex".
    who: String,
    not_found: String,
    /// Where the program was last found, and when.
    located: Mutex<Option<(Instant, PathBuf)>>,
}

/// How long a search for a program is trusted before looking again.
const LOCATED_FOR: Duration = Duration::from_secs(30);
/// How long one copy of a program has to say its version.
const VERSION_WAIT: Duration = Duration::from_secs(3);

impl ProcessLauncher {
    pub fn new(locate: Locate, args: Vec<String>, who: &str, not_found: &str) -> Self {
        Self {
            locate,
            args,
            who: who.to_owned(),
            not_found: not_found.to_owned(),
            located: Mutex::new(None),
        }
    }

    /// The copy to run.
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
        let found = match &self.locate {
            Locate::Search { name, extra } => newest_of(
                candidates(name, extra, path.as_deref(), home.as_deref()),
                program_version,
            ),
            Locate::Given { path, name } => find_given(path, name, home.as_deref()),
        };
        *located = found.clone().map(|found| (Instant::now(), found));
        found
    }
}

#[async_trait]
impl Launcher for ProcessLauncher {
    fn found(&self) -> bool {
        self.locate().is_some()
    }

    async fn launch(&self) -> Result<Pipes, BackendError> {
        let program = self
            .locate()
            .ok_or_else(|| BackendError::InvalidRequest(self.not_found.clone()))?;
        let mut command = Command::new(&program);
        command
            .args(&self.args)
            .env("PATH", path_with(&program, std::env::var_os("PATH")))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = command.spawn().map_err(|_| {
            BackendError::InvalidRequest(format!(
                "Mosspit found {} but couldn't start it. Check that it runs from a terminal, then try again.",
                self.who
            ))
        })?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(BackendError::Protocol(
                "the program's pipes weren't opened".to_owned(),
            ));
        };
        Ok(Pipes {
            reader: Box::new(stdout),
            writer: Box::new(stdin),
            child: Some(child),
        })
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

/// The version a copy of a program reports, such as "codex-cli 0.167.0", as numbers that sort.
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

/// `PATH` with the folder that holds `program` in front, since a program may need tools
/// installed beside it, such as its own Node.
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

/// A path the person gave, with `~/` read as the home folder.
pub fn expand_home(given: &str, home: Option<&Path>) -> PathBuf {
    match (given.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(given),
    }
}

/// The program at a path the person gave: the file itself, or `name` inside a folder. A path
/// that holds no program finds nothing, so a mistake there is never covered up by another copy.
pub fn find_given(given: &str, name: &str, home: Option<&Path>) -> Option<PathBuf> {
    let given = expand_home(given.trim(), home);
    if is_program(&given) {
        return Some(given);
    }
    if name.is_empty() {
        return None;
    }
    let inside = given.join(name);
    is_program(&inside).then_some(inside)
}

/// Every copy of `name` on `PATH`, in `extra` folders under the home folder and in the usual
/// places, in that order, each once.
pub fn candidates(
    name: &str,
    extra: &[String],
    path: Option<&OsStr>,
    home: Option<&Path>,
) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = path
        .map(|path| std::env::split_paths(path).collect())
        .unwrap_or_default();
    if let Some(home) = home {
        folders.extend(extra.iter().map(|place| home.join(place)));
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
        .map(|folder| folder.join(name))
        .filter(|candidate| is_program(candidate))
    {
        let real = std::fs::canonicalize(&candidate).unwrap_or_else(|_| candidate.clone());
        if !seen.iter().any(|(known, _)| *known == real) {
            seen.push((real, candidate));
        }
    }
    seen.into_iter().map(|(_, candidate)| candidate).collect()
}

/// The `bin` folder of every Node that nvm installed, newest first. A program lives under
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
pub fn is_program(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// One read from the program.
#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    Text(String),
    /// A line passed the limit. Nothing after it can be trusted to line up.
    TooLong,
    /// The program closed its output.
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
    fn an_agents_own_folder_comes_after_path_and_before_the_usual_places() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let usual = home.join(".local/bin/opencode");
        program(&usual);
        let own = home.join(".opencode/bin/opencode");
        program(&own);
        let on_path = dir.path().join("bin/opencode");
        program(&on_path);
        let path = OsString::from(dir.path().join("bin"));
        let found = candidates(
            "opencode",
            &[".opencode/bin".to_owned()],
            Some(&path),
            Some(&home),
        );
        assert_eq!(found[..3], [on_path, own, usual]);
    }

    #[test]
    fn a_given_program_with_no_name_is_never_looked_for_in_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        program(&dir.path().join("agent"));
        assert_eq!(find_given(dir.path().to_str().unwrap(), "", None), None);
        assert_eq!(
            find_given(dir.path().to_str().unwrap(), "agent", None),
            Some(dir.path().join("agent"))
        );
    }

    #[test]
    fn a_program_starts_with_its_folder_first_on_path() {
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
