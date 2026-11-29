//! Finding Claude Code, the only arguments it is started with, and starting it.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use tokio::process::Command;

use crate::adapters::codex::Access;
use crate::adapters::local::transport::{Pipes, find_given, is_program, newest_of, path_with};
use crate::backend::BackendError;

/// The name of Claude Code's program.
const PROGRAM: &str = "claude";

pub const NOT_FOUND: &str = "Mosspit can't find Claude Code on this computer. Install it, or say where it is, then try again.";
const NOT_STARTED: &str = "Mosspit found Claude Code but couldn't start it. Check that it runs from a terminal, then try again.";

/// The tools an interview may use: reading only.
pub const INTERVIEW_TOOLS: &str = "Read,Glob,Grep";

/// Variables a running Claude Code session sets for its own children. Each would tie the new
/// process to that session, so they alone are removed from the person's environment.
pub const SESSION_VARIABLES: [&str; 12] = [
    "CLAUDECODE",
    "CLAUDE_PID",
    "CLAUDE_EFFORT",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_CHILD_NOTES_DIR",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_BRIDGE_SESSION_ID",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
];

/// How one Claude Code process is started. Every value here has been checked by the backend
/// before it gets this far.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    /// The folder the process runs in.
    pub folder: PathBuf,
    pub access: Access,
    /// A model the `initialize` answer listed, or `None` for Claude Code's default.
    pub model: Option<String>,
    /// An effort the model supports.
    pub effort: Option<String>,
    /// Added to the end of Claude Code's own system prompt.
    pub instructions: Option<String>,
    /// The session to carry on, as a UUID.
    pub resume: Option<String>,
    /// Whether Claude Code keeps its record of the session.
    pub keep: bool,
    pub interview: bool,
}

impl Launch {
    /// A process that only answers `initialize`, in a folder of Mosspit's own.
    pub fn probe(folder: &Path) -> Self {
        Self {
            folder: folder.to_path_buf(),
            access: Access::Read,
            model: None,
            effort: None,
            instructions: None,
            resume: None,
            keep: false,
            interview: true,
        }
    }

    /// Whether a process started with `self` must be started again to run as `wanted`. The
    /// mode and a change between two listed models are sent to a running process instead.
    pub fn needs_restart(&self, wanted: &Launch) -> bool {
        self.folder != wanted.folder
            || self.effort != wanted.effort
            || self.instructions != wanted.instructions
            || self.keep != wanted.keep
            || self.interview != wanted.interview
            || self.model.is_none() != wanted.model.is_none()
    }
}

/// The permission mode each choice maps to. These two are the only modes ever sent.
pub fn permission_mode(access: Access) -> &'static str {
    match access {
        Access::Read => "manual",
        Access::Change => "acceptEdits",
    }
}

/// The full argument list for a launch.
pub fn arguments(launch: &Launch) -> Vec<String> {
    let mut arguments: Vec<String> = [
        "-p",
        "--output-format",
        "stream-json",
        "--input-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--replay-user-messages",
        "--permission-mode",
        permission_mode(launch.access),
        "--permission-prompt-tool",
        "stdio",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    if let Some(model) = &launch.model {
        arguments.push("--model".into());
        arguments.push(model.clone());
    }
    if let Some(effort) = &launch.effort {
        arguments.push("--effort".into());
        arguments.push(effort.clone());
    }
    if let Some(instructions) = launch.instructions.as_deref().map(plain_text)
        && !instructions.trim().is_empty()
    {
        // One argument, so text that starts with a dash is never read as a flag.
        arguments.push(format!("--append-system-prompt={instructions}"));
    }
    if let Some(session) = &launch.resume {
        arguments.push("--resume".into());
        arguments.push(session.clone());
        // A resumed session otherwise keeps the instructions it started with.
        arguments.push("--system-prompt-snapshot".into());
        arguments.push("off".into());
    }
    if !launch.keep {
        arguments.push("--no-session-persistence".into());
    }
    if launch.interview {
        arguments.push("--tools".into());
        arguments.push(INTERVIEW_TOOLS.into());
    }
    arguments
}

/// Text without the NUL characters an argument can't hold.
fn plain_text(text: &str) -> String {
    text.replace('\0', "")
}

/// Finds and starts Claude Code.
#[async_trait]
pub trait Launcher: Send + Sync {
    /// Whether Claude Code can be found.
    fn found(&self) -> bool;

    async fn launch(&self, launch: &Launch) -> Result<Pipes, BackendError>;
}

/// Finds no Claude Code, for a core that must never start one.
pub struct NoClaude;

#[async_trait]
impl Launcher for NoClaude {
    fn found(&self) -> bool {
        false
    }

    async fn launch(&self, _launch: &Launch) -> Result<Pipes, BackendError> {
        Err(BackendError::InvalidRequest(NOT_FOUND.to_owned()))
    }
}

/// Starts the real Claude Code as a child process.
pub struct ProcessLauncher {
    /// The path the person gave, empty when they gave none.
    given: String,
    /// Where Claude Code was last found, and when.
    located: Mutex<Option<(Instant, PathBuf)>>,
}

/// How long a search is trusted before looking again.
const LOCATED_FOR: Duration = Duration::from_secs(30);
/// How long one copy has to say its version.
const VERSION_WAIT: Duration = Duration::from_secs(3);

impl ProcessLauncher {
    pub fn new(given: &str) -> Self {
        Self {
            given: given.trim().to_owned(),
            located: Mutex::new(None),
        }
    }

    /// The copy to run. With several installed and none named by the person, the newest.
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
                candidates(path.as_deref(), home.as_deref()),
                program_version,
            )
        } else {
            find_claude(&self.given, path.as_deref(), home.as_deref())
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

    async fn launch(&self, launch: &Launch) -> Result<Pipes, BackendError> {
        let program = self
            .locate()
            .ok_or_else(|| BackendError::InvalidRequest(NOT_FOUND.to_owned()))?;
        let mut command = Command::new(&program);
        command
            .args(arguments(launch))
            .env("PATH", path_with(&program, std::env::var_os("PATH")))
            .current_dir(&launch.folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        for name in SESSION_VARIABLES {
            command.env_remove(name);
        }
        let mut child = command
            .spawn()
            .map_err(|_| BackendError::InvalidRequest(NOT_STARTED.to_owned()))?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(BackendError::Protocol(
                "Claude Code's pipes weren't opened".to_owned(),
            ));
        };
        Ok(Pipes {
            reader: Box::new(stdout),
            writer: Box::new(stdin),
            child: Some(child),
        })
    }
}

/// The version a copy reports, such as "2.1.332 (Claude Code)", as numbers that sort.
fn program_version(program: &Path) -> Option<Vec<u64>> {
    let mut command = std::process::Command::new(program);
    command
        .arg("--version")
        .env("PATH", path_with(program, std::env::var_os("PATH")))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for name in SESSION_VARIABLES {
        command.env_remove(name);
    }
    let mut child = command.spawn().ok()?;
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

/// The numbers of the first word of a version line.
pub fn version_numbers(line: &str) -> Option<Vec<u64>> {
    line.split_whitespace()
        .next()?
        .split('.')
        .map(|part| part.parse().ok())
        .collect()
}

/// Where Claude Code is: the path the person gave, else on `PATH`, else in the places it is
/// usually installed under the home folder. A given path that holds no Claude Code finds
/// nothing, so a mistake there is never covered up by another copy.
pub fn find_claude(given: &str, path: Option<&OsStr>, home: Option<&Path>) -> Option<PathBuf> {
    let given = given.trim();
    if !given.is_empty() {
        return find_given(given, PROGRAM, home);
    }
    candidates(path, home).into_iter().next()
}

/// Every copy on `PATH` and in the usual places, in that order, each once. The person's
/// Claude configuration folder is never searched.
pub fn candidates(path: Option<&OsStr>, home: Option<&Path>) -> Vec<PathBuf> {
    let path: Option<OsString> = path.map(|path| {
        let kept = std::env::split_paths(path).filter(|folder| !in_claude_folder(folder, home));
        std::env::join_paths(kept).unwrap_or_default()
    });
    crate::adapters::local::transport::candidates(PROGRAM, &[], path.as_deref(), home)
}

fn in_claude_folder(folder: &Path, home: Option<&Path>) -> bool {
    home.is_some_and(|home| folder.starts_with(home.join(".claude")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::os::unix::fs::PermissionsExt;

    fn program(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn a_given_file_or_folder_is_used_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let elsewhere = dir.path().join("elsewhere/claude");
        program(&elsewhere);
        let on_path = dir.path().join("bin/claude");
        program(&on_path);
        let path = OsString::from(dir.path().join("bin"));
        let given = elsewhere.to_str().unwrap();
        assert_eq!(
            find_claude(given, Some(&path), None),
            Some(elsewhere.clone())
        );
        let folder = dir.path().join("elsewhere");
        let found = find_claude(folder.to_str().unwrap(), Some(&path), None);
        assert_eq!(found, Some(elsewhere));
        let wrong = dir.path().join("nothing-here");
        assert_eq!(
            find_claude(wrong.to_str().unwrap(), Some(&path), None),
            None
        );
    }

    #[test]
    fn path_comes_before_the_usual_places() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let local = home.join(".local/bin/claude");
        program(&local);
        let on_path = dir.path().join("bin/claude");
        program(&on_path);
        let path = OsString::from(dir.path().join("bin"));
        assert_eq!(
            find_claude("", Some(&path), Some(&home)),
            Some(on_path.clone())
        );
        assert_eq!(candidates(Some(&path), Some(&home))[..2], [on_path, local]);
    }

    #[test]
    fn each_usual_place_is_searched() {
        for place in [
            ".local/bin",
            ".npm-global/bin",
            ".nvm/versions/node/v22.4.0/bin",
            ".bun/bin",
            ".volta/bin",
            ".local/share/pnpm",
        ] {
            let home = tempfile::tempdir().unwrap();
            let tool = home.path().join(place).join("claude");
            program(&tool);
            assert_eq!(
                find_claude("", None, Some(home.path())),
                Some(tool),
                "{place}"
            );
        }
    }

    #[test]
    fn the_claude_configuration_folder_is_never_searched() {
        let home = tempfile::tempdir().unwrap();
        let inside = home.path().join(".claude/local");
        program(&inside.join("claude"));
        let path = OsString::from(&inside);
        let found = candidates(Some(&path), Some(home.path()));
        assert!(!found.iter().any(|copy| copy.starts_with(home.path())));
    }

    #[test]
    fn with_several_copies_the_newest_is_run() {
        let old = PathBuf::from("/usr/local/bin/claude");
        let new = PathBuf::from("/home/me/.local/bin/claude");
        let versions = |path: &Path| {
            Some(if path.starts_with("/usr") {
                vec![2, 0, 9]
            } else {
                vec![2, 1, 332]
            })
        };
        assert_eq!(
            newest_of(vec![old.clone(), new.clone()], versions),
            Some(new.clone())
        );
        assert_eq!(newest_of(vec![new.clone(), old], versions), Some(new));
    }

    #[test]
    fn a_version_line_reads_as_numbers() {
        assert_eq!(
            version_numbers("2.1.332 (Claude Code)\n"),
            Some(vec![2, 1, 332])
        );
        assert_eq!(version_numbers("Claude Code"), None);
        assert_eq!(version_numbers(""), None);
    }

    fn launch(access: Access) -> Launch {
        Launch {
            folder: PathBuf::from("/work"),
            access,
            model: None,
            effort: None,
            instructions: None,
            resume: None,
            keep: true,
            interview: false,
        }
    }

    const BASE: [&str; 12] = [
        "-p",
        "--output-format",
        "stream-json",
        "--input-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--replay-user-messages",
        "--permission-mode",
        "manual",
        "--permission-prompt-tool",
        "stdio",
    ];

    /// Flags that must never be passed, whatever the input.
    const FORBIDDEN: [&str; 12] = [
        "--dangerously-skip-permissions",
        "--allow-dangerously-skip-permissions",
        "--permission-prompts",
        "--bare",
        "--settings",
        "--mcp-config",
        "--add-dir",
        "--plugin-dir",
        "--plugin-url",
        "--system-prompt",
        "--strict-mcp-config",
        "--session-id",
    ];

    fn assert_safe(arguments: &[String]) {
        for argument in arguments {
            let flag = argument.split('=').next().unwrap();
            assert!(!FORBIDDEN.contains(&flag), "{argument} was passed");
        }
        let modes: Vec<&String> = arguments
            .iter()
            .enumerate()
            .filter(|(_, a)| *a == "--permission-mode")
            .map(|(at, _)| &arguments[at + 1])
            .collect();
        assert_eq!(modes.len(), 1);
        assert!(["manual", "acceptEdits"].contains(&modes[0].as_str()));
    }

    #[test]
    fn reading_only_is_the_fixed_list_and_nothing_else() {
        let arguments = arguments(&launch(Access::Read));
        assert_eq!(arguments, BASE);
        assert_safe(&arguments);
    }

    #[test]
    fn changing_files_only_changes_the_mode() {
        let arguments = arguments(&launch(Access::Change));
        let mut expected = BASE.map(str::to_owned).to_vec();
        expected[9] = "acceptEdits".into();
        assert_eq!(arguments, expected);
        assert_safe(&arguments);
    }

    #[test]
    fn each_choice_adds_only_its_own_flags() {
        let full = Launch {
            model: Some("haiku".into()),
            effort: Some("high".into()),
            instructions: Some("--dangerously-skip-permissions\0 Be brief.".into()),
            resume: Some("fef08aa1-30e9-4023-b634-30a5c9919a46".into()),
            keep: true,
            ..launch(Access::Read)
        };
        let arguments = arguments(&full);
        assert_eq!(arguments[..12], BASE);
        assert_eq!(
            arguments[12..],
            [
                "--model",
                "haiku",
                "--effort",
                "high",
                "--append-system-prompt=--dangerously-skip-permissions Be brief.",
                "--resume",
                "fef08aa1-30e9-4023-b634-30a5c9919a46",
                "--system-prompt-snapshot",
                "off",
            ]
        );
        assert_safe(&arguments);
    }

    #[test]
    fn a_run_not_kept_and_an_interview_say_so() {
        let trial = Launch {
            keep: false,
            ..launch(Access::Read)
        };
        assert_eq!(arguments(&trial)[12..], ["--no-session-persistence"]);
        let interview = Launch {
            keep: false,
            interview: true,
            ..launch(Access::Read)
        };
        let arguments = arguments(&interview);
        assert_eq!(
            arguments[12..],
            ["--no-session-persistence", "--tools", INTERVIEW_TOOLS]
        );
        assert_safe(&arguments);
        let blank = Launch {
            instructions: Some("   ".into()),
            ..launch(Access::Read)
        };
        assert_eq!(super::arguments(&blank), BASE);
    }

    #[test]
    fn only_the_session_variables_are_named_for_removal() {
        for sign_in in [
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "ANTHROPIC_BASE_URL",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "CLAUDE_CODE_USE_BEDROCK",
            "CLAUDE_CODE_USE_VERTEX",
            "CLAUDE_CONFIG_DIR",
            "HOME",
            "PATH",
        ] {
            assert!(!SESSION_VARIABLES.contains(&sign_in), "{sign_in}");
        }
    }

    #[test]
    fn only_some_changes_need_a_new_process() {
        let running = launch(Access::Read);
        let mode = Launch {
            access: Access::Change,
            ..running.clone()
        };
        assert!(!running.needs_restart(&mode));
        let instructions = Launch {
            instructions: Some("New.".into()),
            ..running.clone()
        };
        assert!(running.needs_restart(&instructions));
        let listed = Launch {
            model: Some("haiku".into()),
            ..running.clone()
        };
        assert!(running.needs_restart(&listed));
        let other = Launch {
            model: Some("sonnet".into()),
            ..listed.clone()
        };
        assert!(!listed.needs_restart(&other));
    }
}
