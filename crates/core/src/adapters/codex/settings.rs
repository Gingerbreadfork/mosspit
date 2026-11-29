//! What a bot on Codex may do on the person's computer, and the only values that reach Codex.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use ts_rs::TS;

/// What a bot may do in its folder. These two are the only choices, and each maps to one
/// fixed sandbox and approval policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Access {
    /// Read. It asks before running or changing anything.
    Read,
    /// Read and change files. It asks before anything beyond that.
    Change,
}

impl Access {
    /// The stored word for a choice.
    pub fn word(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Change => "change",
        }
    }

    /// The choice a stored word names. Any other word is refused.
    pub fn parse(word: &str) -> Option<Self> {
        match word {
            "read" => Some(Self::Read),
            "change" => Some(Self::Change),
            _ => None,
        }
    }

    pub fn sandbox_mode(self) -> &'static str {
        match self {
            Self::Read => "read-only",
            Self::Change => "workspace-write",
        }
    }

    pub fn approval_policy(self) -> &'static str {
        match self {
            Self::Read => "untrusted",
            Self::Change => "on-request",
        }
    }

    /// The sandbox for one turn, with nothing added to what the mode allows.
    pub fn sandbox_policy(self) -> Value {
        match self {
            Self::Read => json!({ "type": "readOnly" }),
            Self::Change => json!({ "type": "workspaceWrite" }),
        }
    }
}

/// Where a bot on Codex works and what it may do, as the person chose.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CodexSettings {
    /// The folder the bot works in, empty for its own empty folder.
    pub folder: String,
    pub access: Access,
    /// The thinking effort, empty for the model's default.
    pub effort: String,
}

impl Default for CodexSettings {
    fn default() -> Self {
        Self {
            folder: String::new(),
            access: Access::Read,
            effort: String::new(),
        }
    }
}

/// How one turn on Codex runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodexRun {
    /// The folder the bot works in. It must exist and be a folder.
    pub folder: PathBuf,
    pub access: Access,
    /// The thinking effort, or `None` for the model's default.
    pub effort: Option<String>,
    /// Whether Codex keeps its own record of the thread.
    pub keep: bool,
}

pub const FOLDER_MISSING: &str =
    "The bot's folder is no longer there. Choose another folder in the bot's settings.";
pub const NOT_A_FOLDER: &str =
    "The bot's folder isn't a folder. Choose another folder in the bot's settings.";
pub const FOLDER_NOT_ABSOLUTE: &str = "Choose the bot's folder with the folder picker.";
pub const BAD_EFFORT: &str = "That thinking effort isn't one Codex offers.";

/// Checks a bot's folder: a full path to a folder that exists.
pub fn check_folder(folder: &Path) -> Result<(), &'static str> {
    if !folder.is_absolute() {
        return Err(FOLDER_NOT_ABSOLUTE);
    }
    match std::fs::metadata(folder) {
        Ok(meta) if meta.is_dir() => Ok(()),
        Ok(_) => Err(NOT_A_FOLDER),
        Err(_) => Err(FOLDER_MISSING),
    }
}

/// A thinking effort as Codex names one: a short lowercase word, or none.
pub fn check_effort(effort: &str) -> Result<Option<String>, &'static str> {
    let effort = effort.trim();
    if effort.is_empty() {
        return Ok(None);
    }
    let plain = effort.len() <= 16 && effort.bytes().all(|b| b.is_ascii_lowercase());
    if plain {
        Ok(Some(effort.to_owned()))
    } else {
        Err(BAD_EFFORT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_choice_maps_to_its_one_policy() {
        assert_eq!(Access::Read.sandbox_mode(), "read-only");
        assert_eq!(Access::Read.approval_policy(), "untrusted");
        assert_eq!(Access::Read.sandbox_policy(), json!({ "type": "readOnly" }));
        assert_eq!(Access::Change.sandbox_mode(), "workspace-write");
        assert_eq!(Access::Change.approval_policy(), "on-request");
        assert_eq!(
            Access::Change.sandbox_policy(),
            json!({ "type": "workspaceWrite" })
        );
    }

    #[test]
    fn only_the_two_words_are_choices() {
        assert_eq!(Access::parse("read"), Some(Access::Read));
        assert_eq!(Access::parse("change"), Some(Access::Change));
        for word in [
            "",
            "Read",
            "danger-full-access",
            "workspace-write",
            "read-only",
            "never",
            "full",
            " read",
        ] {
            assert_eq!(Access::parse(word), None, "{word:?}");
        }
    }

    #[test]
    fn only_the_two_words_deserialize() {
        let read: Access = serde_json::from_value(json!("read")).unwrap();
        assert_eq!(read, Access::Read);
        for word in [
            "danger-full-access",
            "never",
            "full_access",
            "workspace-write",
        ] {
            assert!(
                serde_json::from_value::<Access>(json!(word)).is_err(),
                "{word}"
            );
        }
    }

    #[test]
    fn a_folder_must_exist_be_a_folder_and_be_whole() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(check_folder(dir.path()), Ok(()));
        assert_eq!(check_folder(&dir.path().join("gone")), Err(FOLDER_MISSING));
        let file = dir.path().join("file");
        std::fs::write(&file, "").unwrap();
        assert_eq!(check_folder(&file), Err(NOT_A_FOLDER));
        assert_eq!(
            check_folder(Path::new("relative/folder")),
            Err(FOLDER_NOT_ABSOLUTE)
        );
    }

    #[test]
    fn an_effort_is_a_plain_word() {
        assert_eq!(check_effort(""), Ok(None));
        assert_eq!(check_effort(" high "), Ok(Some("high".into())));
        assert_eq!(check_effort("high; rm"), Err(BAD_EFFORT));
        assert_eq!(check_effort("--yolo"), Err(BAD_EFFORT));
    }
}
