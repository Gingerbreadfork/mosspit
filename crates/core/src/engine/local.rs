//! What the backends that run a program on this computer share: the commands the person
//! typed and allowed, and the bots' folders.

use std::path::PathBuf;

use super::*;
use crate::adapters::acp;
use crate::adapters::codex::{self, find_codex};
use crate::adapters::local::command::{
    ApprovedCommand, TypedCommand, locate_program, split_command_line,
};
use crate::adapters::local::transport::find_given;

pub const NOT_APPROVED: &str = "Mosspit runs a program you name only once you allow it in the window Mosspit shows for it. Try again and press Allow.";
const NO_FOLDER: &str =
    "Mosspit couldn't make the bot's folder. Check that its data folder can be written to.";
const UNKNOWN_AGENT: &str = "Mosspit doesn't know that agent. Choose another agent.";

impl Engine {
    /// The command a backend of this kind would start that the person typed, which must be
    /// allowed before it runs. None when nothing typed would run: a named program found where
    /// it usually is, or a typed path that holds no program.
    pub fn command_to_approve(
        &self,
        kind: BackendKind,
        agent: &str,
        given: &str,
    ) -> Result<Option<TypedCommand>, EngineError> {
        let given = given.trim();
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let path = std::env::var_os("PATH");
        let typed = |program: PathBuf, args: &[&str]| {
            program.to_str().map(|program| TypedCommand {
                program: program.to_owned(),
                args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            })
        };
        match kind {
            BackendKind::Codex if given.is_empty() => Ok(None),
            BackendKind::Codex => Ok(find_codex(given, path.as_deref(), home.as_deref())
                .and_then(|program| typed(program, &codex::ARGUMENTS))),
            BackendKind::Acp if agent == acp::OTHER => {
                let words =
                    split_command_line(given).map_err(|m| EngineError::Invalid(m.into()))?;
                let Some(program) = locate_program(&words[0], path.as_deref(), home.as_deref())
                else {
                    return Ok(None);
                };
                Ok(program.to_str().map(|program| TypedCommand {
                    program: program.to_owned(),
                    args: words[1..].to_vec(),
                }))
            }
            BackendKind::Acp => {
                let named =
                    acp::agent(agent).ok_or_else(|| EngineError::Invalid(UNKNOWN_AGENT.into()))?;
                if given.is_empty() {
                    return Ok(None);
                }
                Ok(find_given(given, named.program, home.as_deref())
                    .and_then(|program| typed(program, named.args)))
            }
            BackendKind::ClaudeCode if given.is_empty() => Ok(None),
            BackendKind::ClaudeCode => {
                Ok(super::claude::claude_at(given).and_then(super::claude::claude_command))
            }
            BackendKind::Hermes | BackendKind::OpenAi => Ok(None),
        }
    }

    /// Keeps a command the person allowed in the shell's own dialog, for as long as the app runs.
    pub fn approve(&self, command: ApprovedCommand) {
        let mut approved = lock(&self.inner.approved);
        if !approved.contains(&command) {
            approved.push(command);
        }
    }

    /// Whether the person allowed this command since the app started.
    pub fn is_approved(&self, typed: &TypedCommand) -> bool {
        self.approval(typed).is_some()
    }

    pub(super) fn approval(&self, typed: &TypedCommand) -> Option<ApprovedCommand> {
        lock(&self.inner.approved)
            .iter()
            .find(|approved| approved.typed() == typed)
            .cloned()
    }

    /// The approval for what a backend of this kind would start, or none when nothing typed
    /// would run. Refused when a typed command was never allowed.
    pub(super) fn needed_approval(
        &self,
        kind: BackendKind,
        agent: &str,
        given: &str,
    ) -> Result<Option<ApprovedCommand>, EngineError> {
        match self.command_to_approve(kind, agent, given)? {
            None => Ok(None),
            Some(typed) => self
                .approval(&typed)
                .map(Some)
                .ok_or_else(|| EngineError::Invalid(NOT_APPROVED.into())),
        }
    }

    /// A bot's own empty folder, made when it isn't there.
    pub(super) fn own_folder(&self, bot: &BotId) -> Result<PathBuf, EngineError> {
        self.made_folder(bot.as_str())
    }

    /// A folder of Mosspit's own beside the bots' folders, made when it isn't there.
    pub(super) fn made_folder(&self, name: &str) -> Result<PathBuf, EngineError> {
        let folder = self.inner.codex_setup.folders.join(name);
        std::fs::create_dir_all(&folder).map_err(|_| EngineError::Invalid(NO_FOLDER.into()))?;
        Ok(folder)
    }
}
