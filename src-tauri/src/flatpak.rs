//! Running inside a Flatpak, where updates come from the store it was installed from.

/// The app ID, when running as a Flatpak.
pub fn app_id() -> Option<String> {
    std::env::var("FLATPAK_ID").ok().filter(|id| !id.is_empty())
}
