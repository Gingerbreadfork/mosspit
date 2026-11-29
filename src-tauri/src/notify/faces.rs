//! The bots' faces as SVG files a notification can point at.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use mosspit_core::ids::BotId;
use serde::Deserialize;
use ts_rs::TS;

/// A face larger than this is not written.
const MAX_FACE_BYTES: usize = 512 * 1024;

/// One bot's three notification faces as standalone SVG text, drawn by the UI.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, TS)]
#[ts(export)]
pub struct BotFaces {
    pub bot: BotId,
    pub needs: String,
    pub happy: String,
    pub error: String,
}

/// The folder the face files live in. Every `.svg` file in it belongs to this module.
pub struct Faces {
    dir: Option<PathBuf>,
}

impl Faces {
    /// Faces kept in `dir`. With no folder there are no faces.
    pub fn new(dir: Option<PathBuf>) -> Self {
        Self { dir }
    }

    /// The face file for a bot and mood, if one has been written.
    pub fn path(&self, bot: &BotId, mood: &str) -> Option<PathBuf> {
        let path = self.dir.as_ref()?.join(file_name(bot, mood)?);
        path.is_file().then_some(path)
    }

    /// Writes the full set of faces, rewriting only files whose text changed and removing
    /// the files of bots that are gone.
    pub fn write(&self, set: &[BotFaces]) -> io::Result<()> {
        let Some(dir) = &self.dir else {
            return Ok(());
        };
        fs::create_dir_all(dir)?;
        let mut kept = HashSet::new();
        for faces in set {
            for (mood, svg) in [
                ("needs", &faces.needs),
                ("happy", &faces.happy),
                ("error", &faces.error),
            ] {
                let Some(name) = file_name(&faces.bot, mood) else {
                    continue;
                };
                if svg.len() > MAX_FACE_BYTES {
                    continue;
                }
                write_if_changed(&dir.join(&name), svg)?;
                kept.insert(name);
            }
        }
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            let stale = path.extension().is_some_and(|ext| ext == "svg")
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_none_or(|name| !kept.contains(name));
            if stale {
                fs::remove_file(&path)?;
            }
        }
        Ok(())
    }
}

fn write_if_changed(path: &Path, text: &str) -> io::Result<()> {
    if fs::read(path).is_ok_and(|old| old == text.as_bytes()) {
        return Ok(());
    }
    fs::write(path, text)
}

/// A face's file name, from the bot id reduced to `[A-Za-z0-9_-]`. None when nothing is left.
pub fn file_name(bot: &BotId, mood: &str) -> Option<String> {
    let safe: String = bot
        .as_str()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    (!safe.is_empty()).then(|| format!("{safe}.{mood}.svg"))
}
