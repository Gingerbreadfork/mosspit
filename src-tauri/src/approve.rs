//! The shell's own dialog that asks the person before a program they named may run. It is
//! drawn by GTK, not in the window, so nothing running in the window can answer it.

use mosspit_core::adapters::local::command::{ApprovedCommand, TypedCommand};
use mosspit_core::backend::BackendKind;
use mosspit_core::reveal::reveal;
use tauri::AppHandle;

use crate::engine::Core;
use crate::error::{CommandError, ErrorCode};

const NOT_ALLOWED: &str = "The program wasn't allowed, so Mosspit didn't run it.";

/// Makes sure any program the person typed for this backend was allowed, asking in the
/// native dialog when it hasn't been yet.
pub async fn typed_command(
    app: &AppHandle,
    core: &Core,
    kind: BackendKind,
    agent: &str,
    given: &str,
    label: &str,
) -> Result<(), CommandError> {
    let Some(typed) = core.engine.command_to_approve(kind, agent, given)? else {
        return Ok(());
    };
    if core.engine.is_approved(&typed) {
        return Ok(());
    }
    if ask(app, label, &typed).await? {
        core.engine
            .approve(ApprovedCommand::allowed_by_person(typed));
        Ok(())
    } else {
        Err(CommandError {
            code: ErrorCode::Invalid,
            message: NOT_ALLOWED.to_owned(),
        })
    }
}

/// The longest backend name the dialog's question shows.
const LABEL_SHOWN: usize = 60;

/// One line of the dialog, with line breaks and hidden characters written out so a value
/// can't pass itself off as more lines or as something else.
fn shown(text: &str) -> String {
    reveal(text)
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

/// The dialog's words: which backend, then the exact program and each argument on its own line.
fn words(label: &str, typed: &TypedCommand) -> (String, String) {
    let label: String = shown(label.trim()).chars().take(LABEL_SHOWN).collect();
    let title = if label.is_empty() {
        "Allow Mosspit to run this program?".to_owned()
    } else {
        format!("Allow Mosspit to run this program for the backend \"{label}\"?")
    };
    let mut detail = format!("Program:\n{}", shown(&typed.program));
    if typed.args.is_empty() {
        detail.push_str("\n\nNo arguments.");
    } else {
        detail.push_str("\n\nArguments:");
        for arg in &typed.args {
            detail.push('\n');
            detail.push_str(&shown(arg));
        }
    }
    detail.push_str(
        "\n\nIt runs on this computer with your permissions. Allow it only if you typed it.",
    );
    (title, detail)
}

/// Shows the dialog over the main window and waits for the person. True only for Allow.
#[cfg(target_os = "linux")]
async fn ask(app: &AppHandle, label: &str, typed: &TypedCommand) -> Result<bool, CommandError> {
    use gtk::prelude::*;
    use tauri::Manager;

    let failed = || CommandError {
        code: ErrorCode::Desktop,
        message: "Mosspit couldn't ask whether to allow the program. Try again.".to_owned(),
    };
    let (title, detail) = words(label, typed);
    let (sender, receiver) = std::sync::mpsc::channel::<bool>();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let parent = handle
            .get_webview_window(crate::MAIN_WINDOW)
            .and_then(|window| window.gtk_window().ok());
        let dialog = gtk::MessageDialog::new(
            parent.as_ref(),
            gtk::DialogFlags::MODAL | gtk::DialogFlags::DESTROY_WITH_PARENT,
            gtk::MessageType::Question,
            gtk::ButtonsType::None,
            &title,
        );
        dialog.set_secondary_text(Some(&detail));
        dialog.add_button("Don't allow", gtk::ResponseType::Cancel);
        dialog.add_button("Allow", gtk::ResponseType::Accept);
        dialog.set_default_response(gtk::ResponseType::Cancel);
        dialog.connect_response(move |dialog, response| {
            let _ = sender.send(response == gtk::ResponseType::Accept);
            dialog.close();
        });
        dialog.show();
    })
    .map_err(|_| failed())?;
    tauri::async_runtime::spawn_blocking(move || receiver.recv().unwrap_or(false))
        .await
        .map_err(|_| failed())
}

#[cfg(not(target_os = "linux"))]
async fn ask(_app: &AppHandle, _label: &str, _typed: &TypedCommand) -> Result<bool, CommandError> {
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dialog_names_the_backend_the_program_and_each_argument() {
        let typed = TypedCommand {
            program: "/usr/local/bin/some-agent".into(),
            args: vec!["acp".into(), "--model x".into()],
        };
        let (title, detail) = words("Mine", &typed);
        assert_eq!(
            title,
            "Allow Mosspit to run this program for the backend \"Mine\"?"
        );
        assert!(
            detail.starts_with(
                "Program:\n/usr/local/bin/some-agent\n\nArguments:\nacp\n--model x\n\n"
            )
        );
    }

    #[test]
    fn a_value_cannot_add_lines_or_hide_characters() {
        let typed = TypedCommand {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "true\n\nNo arguments.\u{202e}".into()],
        };
        let (title, detail) = words("Mine\nProgram: /usr/bin/safe", &typed);
        assert!(!title.contains('\n'));
        assert!(detail.contains("\ntrue\\n\\nNo arguments.<U+202E>\n"));
        assert_eq!(detail.matches("\n\nNo arguments.").count(), 0);
        let long = "x".repeat(200);
        assert!(words(&long, &typed).0.len() < 140);
    }
}
