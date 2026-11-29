//! The system's folder picker, for choosing where a bot on Codex works.

use tauri::AppHandle;

/// Shows the folder picker over the main window and waits for the person. Returns the folder
/// chosen, or none when they cancelled.
#[cfg(target_os = "linux")]
pub async fn choose(app: &AppHandle) -> Result<Option<String>, String> {
    use gtk::prelude::*;
    use tauri::Manager;

    let failed = || "The folder picker couldn't be opened. Try again.".to_owned();
    let (sender, receiver) = std::sync::mpsc::channel::<Option<std::path::PathBuf>>();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let parent = handle
            .get_webview_window(crate::MAIN_WINDOW)
            .and_then(|window| window.gtk_window().ok());
        let dialog = gtk::FileChooserDialog::with_buttons(
            Some("Choose a folder"),
            parent.as_ref(),
            gtk::FileChooserAction::SelectFolder,
            &[
                ("Cancel", gtk::ResponseType::Cancel),
                ("Choose", gtk::ResponseType::Accept),
            ],
        );
        dialog.set_modal(true);
        dialog.connect_response(move |dialog, response| {
            let chosen = (response == gtk::ResponseType::Accept)
                .then(|| dialog.filename())
                .flatten();
            let _ = sender.send(chosen);
            dialog.close();
        });
        dialog.show();
    })
    .map_err(|_| failed())?;
    let chosen = tauri::async_runtime::spawn_blocking(move || receiver.recv().ok().flatten())
        .await
        .map_err(|_| failed())?;
    match chosen {
        None => Ok(None),
        Some(path) => path
            .to_str()
            .map(|path| Some(path.to_owned()))
            .ok_or_else(|| {
                "Mosspit can't use a folder whose name isn't valid text. Choose another.".to_owned()
            }),
    }
}

#[cfg(not(target_os = "linux"))]
pub async fn choose(_app: &AppHandle) -> Result<Option<String>, String> {
    Err("Choosing a folder isn't available on this system yet.".to_owned())
}
