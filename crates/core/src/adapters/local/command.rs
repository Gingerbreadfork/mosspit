//! A program the person named themselves, and the approval it needs before it may run.
//!
//! A typed command could come from a compromised window as easily as from the person, so it
//! only runs once the person allows it in a dialog the shell draws outside the window.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// A program and its arguments as they would run, before anyone has allowed them.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TypedCommand {
    /// The full path of the program.
    pub program: String,
    pub args: Vec<String>,
}

/// A typed command the person allowed in the shell's own dialog. It can't be deserialized, so
/// nothing the window sends can become one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ApprovedCommand(TypedCommand);

impl ApprovedCommand {
    /// Only shell code calls this, after the person pressed Allow in its native dialog.
    pub fn allowed_by_person(command: TypedCommand) -> Self {
        Self(command)
    }

    /// One the store kept, which only an approved command was ever written as.
    pub(crate) fn from_store(text: &str) -> Option<Self> {
        serde_json::from_str::<TypedCommand>(text).ok().map(Self)
    }

    pub fn typed(&self) -> &TypedCommand {
        &self.0
    }

    pub fn program(&self) -> &Path {
        Path::new(&self.0.program)
    }

    pub fn args(&self) -> &[String] {
        &self.0.args
    }

    /// The command as the store keeps it.
    pub(crate) fn stored(&self) -> String {
        serde_json::to_string(&self.0).unwrap_or_default()
    }
}

pub const UNCLOSED_QUOTE: &str =
    "The command has a quote that isn't closed. Close it, then try again.";
pub const EMPTY_COMMAND: &str = "Write the command that starts the agent.";

/// Splits a command line into its words. Quotes group words and a backslash keeps the next
/// character as it is. Nothing else is read, since the line never reaches a shell.
pub fn split_command_line(line: &str) -> Result<Vec<String>, &'static str> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut chars = line.trim().chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(c) => word.push(c),
                        None => return Err(UNCLOSED_QUOTE),
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(c @ ('"' | '\\')) => word.push(c),
                            Some(c) => {
                                word.push('\\');
                                word.push(c);
                            }
                            None => return Err(UNCLOSED_QUOTE),
                        },
                        Some(c) => word.push(c),
                        None => return Err(UNCLOSED_QUOTE),
                    }
                }
            }
            '\\' => {
                in_word = true;
                if let Some(c) = chars.next() {
                    word.push(c);
                }
            }
            c if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            c => {
                in_word = true;
                word.push(c);
            }
        }
    }
    if in_word {
        words.push(word);
    }
    if words.is_empty() {
        return Err(EMPTY_COMMAND);
    }
    Ok(words)
}

/// The program a command line names: a path, read from the home folder after `~/`, or a bare
/// name looked for on `PATH` and in the usual places.
pub fn locate_program(
    word: &str,
    path: Option<&std::ffi::OsStr>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    use super::transport::{candidates, expand_home, is_program};
    if word.contains('/') {
        let given = expand_home(word, home);
        return (given.is_absolute() && is_program(&given)).then_some(given);
    }
    candidates(word, &[], path, home).into_iter().next()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_line_splits_into_its_words() {
        assert_eq!(
            split_command_line("/usr/local/bin/some-agent acp").unwrap(),
            ["/usr/local/bin/some-agent", "acp"]
        );
        assert_eq!(
            split_command_line("  agent   --flag  'two words' \"say \\\"hi\\\"\" a\\ b ").unwrap(),
            ["agent", "--flag", "two words", "say \"hi\"", "a b"]
        );
        assert_eq!(split_command_line("x ''").unwrap(), ["x", ""]);
    }

    #[test]
    fn shell_words_stay_plain_text() {
        assert_eq!(
            split_command_line("agent; rm -rf ~ && $(boom) | tee `x`").unwrap(),
            [
                "agent;", "rm", "-rf", "~", "&&", "$(boom)", "|", "tee", "`x`"
            ]
        );
    }

    #[test]
    fn a_broken_or_empty_line_is_refused() {
        assert_eq!(split_command_line("agent 'acp"), Err(UNCLOSED_QUOTE));
        assert_eq!(split_command_line("agent \"acp"), Err(UNCLOSED_QUOTE));
        assert_eq!(split_command_line("   "), Err(EMPTY_COMMAND));
    }

    #[test]
    fn only_an_approved_command_reads_back_from_the_store() {
        let approved = ApprovedCommand::allowed_by_person(TypedCommand {
            program: "/opt/agent".into(),
            args: vec!["acp".into()],
        });
        let again = ApprovedCommand::from_store(&approved.stored()).unwrap();
        assert_eq!(again, approved);
        assert_eq!(ApprovedCommand::from_store("not json"), None);
    }

    #[test]
    fn a_relative_path_names_no_program() {
        assert_eq!(locate_program("./agent", None, None), None);
        assert_eq!(locate_program("bin/agent", None, None), None);
    }
}
