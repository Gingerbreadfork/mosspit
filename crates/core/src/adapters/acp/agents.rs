//! The agents Mosspit knows by name. Each is listed only because its own vendor documents
//! the command that starts it as an Agent Client Protocol server.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// The id of an agent the person names by its command line.
pub const OTHER: &str = "other";

/// One named agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Agent {
    pub id: &'static str,
    /// The name people see.
    pub name: &'static str,
    pub program: &'static str,
    /// The only arguments it is ever started with.
    pub args: &'static [&'static str],
    /// Folders under the home folder its installer uses, searched after `PATH`.
    pub places: &'static [&'static str],
    /// The command the person runs in a terminal to sign in.
    pub sign_in: &'static str,
    /// Whether a schedule may send its bots messages.
    pub schedules: bool,
}

pub const AGENTS: [Agent; 8] = [
    Agent {
        id: "copilot",
        name: "GitHub Copilot",
        program: "copilot",
        args: &["--acp", "--stdio"],
        places: &[],
        sign_in: "copilot login",
        schedules: true,
    },
    Agent {
        id: "cursor",
        name: "Cursor",
        program: "agent",
        args: &["acp"],
        places: &[],
        sign_in: "agent login",
        schedules: true,
    },
    Agent {
        id: "grok",
        name: "Grok",
        program: "grok",
        args: &["agent", "stdio"],
        places: &[".grok/bin"],
        sign_in: "grok login",
        schedules: true,
    },
    Agent {
        id: "mistral",
        name: "Mistral Vibe",
        program: "vibe-acp",
        args: &[],
        places: &[],
        sign_in: "vibe --setup",
        schedules: true,
    },
    // Google's terms allow its agent to be started for a person at the keyboard, not unattended.
    Agent {
        id: "antigravity",
        name: "Google Antigravity",
        program: "agy",
        args: &["acp"],
        places: &[],
        sign_in: "agy",
        schedules: false,
    },
    Agent {
        id: "opencode",
        name: "opencode",
        program: "opencode",
        args: &["acp"],
        places: &[".opencode/bin"],
        sign_in: "opencode auth login",
        schedules: true,
    },
    Agent {
        id: "qwen",
        name: "Qwen Code",
        program: "qwen",
        args: &["--acp"],
        places: &[],
        sign_in: "qwen",
        schedules: true,
    },
    Agent {
        id: "kiro",
        name: "Kiro",
        program: "kiro-cli",
        args: &["acp"],
        places: &[],
        sign_in: "kiro-cli login",
        schedules: true,
    },
];

/// The named agent with this id.
pub fn agent(id: &str) -> Option<&'static Agent> {
    AGENTS.iter().find(|agent| agent.id == id)
}

/// What the window shows of a named agent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentView {
    pub id: String,
    pub name: String,
    /// The program and its fixed arguments, as one line.
    pub command: String,
    pub schedules: bool,
}

pub fn agent_views() -> Vec<AgentView> {
    AGENTS
        .iter()
        .map(|agent| AgentView {
            id: agent.id.to_owned(),
            name: agent.name.to_owned(),
            command: std::iter::once(agent.program)
                .chain(agent.args.iter().copied())
                .collect::<Vec<_>>()
                .join(" "),
            schedules: agent.schedules,
        })
        .collect()
}

/// What to tell the person when the agent says it needs a sign-in.
pub fn signed_out(name: &str, agent: Option<&Agent>) -> String {
    match agent {
        Some(agent) if agent.sign_in == agent.program => format!(
            "{name} isn't signed in. Run `{}` in a terminal and sign in there, then try again.",
            agent.sign_in
        ),
        Some(agent) => format!(
            "{name} isn't signed in. Run `{}` in a terminal, then try again.",
            agent.sign_in
        ),
        None => format!("{name} isn't signed in. Sign in to it in a terminal, then try again."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_agent_has_its_own_id_and_none_is_called_other() {
        for (i, agent) in AGENTS.iter().enumerate() {
            assert_ne!(agent.id, OTHER);
            assert!(AGENTS[i + 1..].iter().all(|later| later.id != agent.id));
        }
    }

    #[test]
    fn only_google_is_kept_from_schedules() {
        let kept: Vec<&str> = AGENTS
            .iter()
            .filter(|agent| !agent.schedules)
            .map(|agent| agent.id)
            .collect();
        assert_eq!(kept, ["antigravity"]);
    }

    #[test]
    fn the_sign_in_sentence_names_the_agents_own_command() {
        assert_eq!(
            signed_out("opencode", agent("opencode")),
            "opencode isn't signed in. Run `opencode auth login` in a terminal, then try again."
        );
        assert_eq!(
            signed_out("Google Antigravity", agent("antigravity")),
            "Google Antigravity isn't signed in. Run `agy` in a terminal and sign in there, then try again."
        );
    }
}
