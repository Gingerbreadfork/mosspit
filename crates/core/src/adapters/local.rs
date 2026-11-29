//! What the backends that run a program on this computer share: finding and starting it,
//! JSON-RPC over its pipes, a typed command and its approval, and a bot's folder.

pub mod command;
pub mod rpc;
pub mod transport;

#[cfg(any(test, feature = "testkit"))]
pub mod memory;

use std::path::Path;

pub const FOLDER_MISSING: &str =
    "The bot's folder is no longer there. Choose another folder in the bot's settings.";
pub const NOT_A_FOLDER: &str =
    "The bot's folder isn't a folder. Choose another folder in the bot's settings.";
pub const FOLDER_NOT_ABSOLUTE: &str = "Choose the bot's folder with the folder picker.";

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
