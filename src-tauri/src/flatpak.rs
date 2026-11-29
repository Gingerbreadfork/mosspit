//! Running inside a Flatpak, where updates come from the store it was installed from.

/// Why a ChatGPT backend isn't offered under Flatpak.
pub const NO_CODEX: &str =
    "A ChatGPT backend needs Mosspit to start Codex, which a sandboxed copy of Mosspit can't do.";

/// The app ID, when running as a Flatpak.
pub fn app_id() -> Option<String> {
    std::env::var("FLATPAK_ID").ok().filter(|id| !id.is_empty())
}
