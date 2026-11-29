//! Finding Codex and starting its app server.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

pub use crate::adapters::local::transport::{Launcher, Pipes, ProcessLauncher};
use crate::adapters::local::transport::{Locate, NoProgram, candidates, find_given};

/// The name of Codex's program.
const PROGRAM: &str = "codex";
/// The only arguments the app server is ever started with.
pub const ARGUMENTS: [&str; 1] = ["app-server"];

pub const NOT_FOUND: &str =
    "Mosspit can't find Codex on this computer. Install it, or say where it is, then try again.";

/// Finds no Codex, for a core that must never start one.
pub const NO_CODEX: NoProgram = NoProgram(NOT_FOUND);

/// Starts the real Codex: the program at `given`, or where it usually is when that is empty.
pub fn codex_launcher(given: &str) -> ProcessLauncher {
    let given = given.trim();
    let locate = if given.is_empty() {
        Locate::Search {
            name: PROGRAM.to_owned(),
            extra: Vec::new(),
        }
    } else {
        Locate::Given {
            path: given.to_owned(),
            name: PROGRAM.to_owned(),
        }
    };
    let args = ARGUMENTS.iter().map(|arg| (*arg).to_owned()).collect();
    ProcessLauncher::new(locate, args, "Codex", NOT_FOUND)
}

/// Where Codex is: the path the person gave, else on `PATH`, else in the places it is usually
/// installed under the home folder, else `/usr/local/bin`. A given path that holds no Codex
/// finds nothing, so a mistake there is never covered up by another copy.
pub fn find_codex(given: &str, path: Option<&OsStr>, home: Option<&Path>) -> Option<PathBuf> {
    let given = given.trim();
    if !given.is_empty() {
        return find_given(given, PROGRAM, home);
    }
    codex_candidates(path, home).into_iter().next()
}

/// Every copy of Codex on `PATH` and in the usual places, in that order, each once.
pub fn codex_candidates(path: Option<&OsStr>, home: Option<&Path>) -> Vec<PathBuf> {
    candidates(PROGRAM, &[], path, home)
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
}
