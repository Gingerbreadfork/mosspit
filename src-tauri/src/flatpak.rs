//! Running inside a Flatpak, where updates come from the store it was installed from.

/// Why a ChatGPT backend isn't offered under Flatpak.
pub const NO_CODEX: &str =
    "A ChatGPT backend needs Mosspit to start Codex, which a sandboxed copy of Mosspit can't do.";

/// Why a Claude Code backend isn't offered under Flatpak.
pub const NO_CLAUDE: &str = "A Claude Code backend needs Mosspit to start Claude Code, which a sandboxed copy of Mosspit can't do.";

/// Why no command-line agent is offered under Flatpak.
pub const NO_AGENTS: &str = "A backend on a command-line agent needs Mosspit to start the agent, which a sandboxed copy of Mosspit can't do.";

/// The app ID, when running as a Flatpak.
pub fn app_id() -> Option<String> {
    std::env::var("FLATPAK_ID").ok().filter(|id| !id.is_empty())
}
