//! The commands of the MCP service (`crate::mcp`).
//!
//! The main window and the AI window read the status. Only the AI window turns the service on or
//! off, chooses its folders, rotates the token and reads it, and only it reads and replaces the code
//! of the pairing and ends the access of a paired client: `capabilities/ai.json` alone grants those
//! commands. Only the main window takes and answers the reads and the actions of the clients, because
//! it alone holds the project.

use crate::mcp::{
    McpError, McpErrorCode, McpFolders, McpPermissions, McpService, McpStatus, PairingView,
    ProjectRequests,
};
use std::path::Path;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, Runtime, State, WebviewWindow, Window};
use tauri_plugin_dialog::{DialogExt, FilePath};
use tokio::sync::oneshot;

/// The event that tells the main window and the AI window to read the status again. Rust sends it
/// after the service started, stopped, failed or got another token. Its payload is empty, so no
/// listener learns the token from it.
///
/// `src/lib/ipc.ts` holds the same name in `BACKEND_EVENTS`.
pub const MCP_CHANGED_EVENT: &str = "mcp:changed";

/// Sends [`MCP_CHANGED_EVENT`] to the two windows. A window that is not open hears nothing, and its
/// page reads the status when it loads.
pub fn announce_change<R: Runtime>(app: &AppHandle<R>) {
    for label in [crate::MAIN_WINDOW_LABEL, crate::AI_WINDOW_LABEL] {
        if let Err(error) = app.emit_to(label, MCP_CHANGED_EVENT, ()) {
            eprintln!("mcp: the change was not sent to the {label} window: {error}");
        }
    }
}

/// The status of the service. It never holds the token.
#[tauri::command]
pub fn read_mcp_status(service: State<'_, Arc<McpService>>) -> McpStatus {
    service.status()
}

/// Starts or stops the service, and answers with the new status. After a rejection, the status
/// holds the cause. Only `folderUnavailable` is in the rejection alone.
///
/// The other flags are what a start allows the clients beside the reads of the project
/// ([`McpPermissions`]). Each one is independent, and without it the clients cannot do that. A service
/// that runs already does not change them.
///
/// `files` needs `input_folder`, and `save` and `render` need `output_folder` ([`McpFolders`]). They
/// are for this start alone, and no answer has them.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn set_mcp_enabled(
    service: State<'_, Arc<McpService>>,
    enabled: bool,
    media: Option<bool>,
    control: Option<bool>,
    edit: Option<bool>,
    export: Option<bool>,
    files: Option<bool>,
    save: Option<bool>,
    recognize: Option<bool>,
    render: Option<bool>,
    input_folder: Option<String>,
    output_folder: Option<String>,
) -> Result<McpStatus, McpError> {
    let permissions = McpPermissions {
        media: media.unwrap_or(false),
        control: control.unwrap_or(false),
        edit: edit.unwrap_or(false),
        export: export.unwrap_or(false),
        files: files.unwrap_or(false),
        save: save.unwrap_or(false),
        recognize: recognize.unwrap_or(false),
        render: render.unwrap_or(false),
    };
    let folders = McpFolders {
        input: input_folder,
        output: output_folder,
    };
    service
        .inner()
        .set_enabled_in(enabled, permissions, folders)
        .await
}

/// The function that takes the answer of the folder dialog: the chosen folder, or `None`.
type FolderAnswer = Box<dyn FnOnce(Option<FilePath>) + Send>;

/// Opens the folder dialog of the system on the AI window with the localized `title`, and answers with
/// the absolute path of the chosen folder. The answer is null when the user canceled the dialog and
/// when the window is gone. A rejection has the code `folderUnavailable`, and never a path.
///
/// The page must not use `open` of the dialog plugin for a folder: that command adds the folder with
/// each of its files to the scope of the asset protocol, and ADR 003 opens the scope to single files
/// only. The dialog of the plugin in Rust changes no scope.
///
/// `capabilities/ai.json` alone grants this command. The check of the label is a second guard: another
/// window gets null, and no dialog opens.
#[tauri::command]
pub async fn choose_mcp_folder(window: Window, title: String) -> Result<Option<String>, McpError> {
    let label = window.label().to_owned();
    chosen_folder(&label, move |answer| {
        open_folder_dialog(window, title, answer)
    })
    .await
}

/// Starts the folder dialog on `window`. The check of the window, its use as the parent and the start
/// are one step on the main thread, so the window cannot end between them
/// (`commands::subtitles::dialog`). Without the window, no dialog opens, and `answer` is dropped.
fn open_folder_dialog<R: Runtime>(
    window: Window<R>,
    title: String,
    answer: FolderAnswer,
) -> tauri::Result<()> {
    let parent = window.clone();
    window.run_on_main_thread(move || {
        if has_native_handle(&parent) {
            parent
                .dialog()
                .file()
                .set_title(title)
                .set_parent(&parent)
                .pick_folder(answer);
        }
    })
}

/// False after the end of `window`. Another target than macOS and Windows has no such check.
fn has_native_handle<R: Runtime>(window: &Window<R>) -> bool {
    #[cfg(target_os = "macos")]
    let has_handle = window.ns_view().is_ok();
    #[cfg(windows)]
    let has_handle = window.hwnd().is_ok();
    #[cfg(not(any(target_os = "macos", windows)))]
    let has_handle = {
        let _ = window;
        true
    };
    has_handle
}

/// The path of the folder that the dialog of `open` gives, for the window `label`. A dropped answer is
/// no path. When the AI window ends with its dialog on macOS, no answer comes. This wait then stays
/// with nothing but its channel, and the page that asked is gone.
async fn chosen_folder(
    label: &str,
    open: impl FnOnce(FolderAnswer) -> tauri::Result<()>,
) -> Result<Option<String>, McpError> {
    if label != crate::AI_WINDOW_LABEL {
        return Ok(None);
    }
    let (sender, chosen) = oneshot::channel();
    open(Box::new(move |folder| {
        let _ = sender.send(folder);
    }))
    .map_err(|error| {
        eprintln!("mcp: the folder dialog did not open: {error}");
        McpError::from(McpErrorCode::FolderUnavailable)
    })?;
    let Some(folder) = chosen.await.ok().flatten() else {
        return Ok(None);
    };
    // The page and the start of the service have the path as text, so it must be Unicode.
    folder
        .into_path()
        .ok()
        .and_then(|path| path.into_os_string().into_string().ok())
        .map(Some)
        .ok_or_else(|| McpErrorCode::FolderUnavailable.into())
}

/// Replaces the token of the service that runs, and answers with the new status.
#[tauri::command]
pub async fn rotate_mcp_token(service: State<'_, Arc<McpService>>) -> Result<McpStatus, McpError> {
    service.inner().rotate().await
}

/// The token of the service that runs. The AI window reads it only when the user presses a button
/// that copies the token or a configuration. It never displays the token.
#[tauri::command]
pub fn read_mcp_token(service: State<'_, Arc<McpService>>) -> Result<String, McpError> {
    service.token()
}

/// The code of the pairing, the rest of its time and the paired clients. The answer is null when the
/// service is off and when no client can pair. The AI window reads it again and again while the
/// service runs, because no event has a code.
///
/// The check of the label in this command and in the next three is a second guard behind
/// `capabilities/ai.json`.
#[tauri::command]
pub fn read_mcp_pairing(
    window: WebviewWindow,
    service: State<'_, Arc<McpService>>,
) -> Option<PairingView> {
    for_ai_window(window.label(), || service.pairing())
}

/// Replaces the code of the pairing by a new one with its whole time. The paired clients stay.
#[tauri::command]
pub fn refresh_mcp_code(
    window: WebviewWindow,
    service: State<'_, Arc<McpService>>,
) -> Option<PairingView> {
    for_ai_window(window.label(), || service.refresh_code())
}

/// Ends the access of the paired client `id`. The answer is false when no such client is paired, for
/// example because it left.
#[tauri::command]
pub fn revoke_mcp_connection(
    window: WebviewWindow,
    service: State<'_, Arc<McpService>>,
    id: String,
) -> bool {
    for_ai_window(window.label(), || service.revoke_connection(&id))
}

/// The absolute path of this application, which an AI client starts as its bridge
/// (`crate::mcp::bridge`). It does not need a service that runs. The answer is null when the system
/// gives no path or when the path is no Unicode text, because a configuration could not hold it.
#[tauri::command]
pub fn mcp_bridge_command(window: WebviewWindow) -> Option<String> {
    for_ai_window(window.label(), || {
        command_text(&std::env::current_exe().ok()?)
    })
}

/// The answer for the AI window. Another window gets the empty one, and `answer` does not run.
fn for_ai_window<T: Default>(label: &str, answer: impl FnOnce() -> T) -> T {
    if label == crate::AI_WINDOW_LABEL {
        answer()
    } else {
        T::default()
    }
}

/// `executable` as a client can start it. The system can give a path that is relative or has a `.`,
/// for example after a start from a shell. This resolves no link, because the target of a link can
/// change with an update. On Windows, a path in the verbatim form `\\?\C:\` loses its prefix, which
/// some clients cannot start.
fn command_text(executable: &Path) -> Option<String> {
    let path = std::path::absolute(executable).ok()?;
    let path = path.into_os_string().into_string().ok()?;
    Some(if cfg!(windows) {
        without_verbatim_prefix(path)
    } else {
        path
    })
}

/// `path` without the prefix `\\?\`, when a drive letter comes after it.
fn without_verbatim_prefix(path: String) -> String {
    match path.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.to_owned(),
        _ => path,
    }
}

/// Gives the request of the read `id` of the project to the page of the main window, once. The ID
/// came to the page as an event, which has nothing else because each window can hear it. The answer
/// is null when no such read waits, for example after its time limit.
///
/// An action of a client comes the same way. The answer is also null when the access or the connection
/// of its client has ended. The page can act on a request that it got, but only one time.
///
/// `capabilities/default.json` alone grants this command. The check of the label is a second guard:
/// another window gets null, and the request still waits.
#[tauri::command]
pub async fn take_mcp_read(
    app: AppHandle,
    window: WebviewWindow,
    id: String,
) -> Option<serde_json::Value> {
    take_from(window.label(), &app.state::<ProjectRequests>(), &id)
}

fn take_from(label: &str, requests: &ProjectRequests, id: &str) -> Option<serde_json::Value> {
    if label != crate::MAIN_WINDOW_LABEL {
        return None;
    }
    requests.take(id)
}

/// Gives the result of the page of the main window to the read `id` of the project, which the page
/// took with [`take_mcp_read`]. The answer is false when that read does not wait any more, for
/// example after its time limit, and when the page did not take it.
///
/// `capabilities/default.json` alone grants this command. The check of the label is a second guard:
/// a result from another window changes nothing.
#[tauri::command]
pub async fn answer_mcp_read(
    app: AppHandle,
    window: WebviewWindow,
    id: String,
    result: serde_json::Value,
) -> bool {
    answer_from(window.label(), &app.state::<ProjectRequests>(), &id, result)
}

fn answer_from(
    label: &str,
    requests: &ProjectRequests,
    id: &str,
    result: serde_json::Value,
) -> bool {
    label == crate::MAIN_WINDOW_LABEL && requests.answer(id, result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;
    use tauri::async_runtime::block_on;
    use tokio::sync::mpsc::unbounded_channel;

    /// The answer to the AI window when its dialog gives `folder`.
    fn chosen(folder: Option<FilePath>) -> Result<Option<String>, McpError> {
        block_on(chosen_folder(crate::AI_WINDOW_LABEL, |answer| {
            // The dialog answers from a thread of its own, after the start.
            std::thread::spawn(move || answer(folder));
            Ok(())
        }))
    }

    #[test]
    fn the_folder_dialog_gives_the_path_as_it_is_or_none() {
        for path in ["/Users/a/My Clips ", r"C:\素材", r"\\server\share"] {
            assert_eq!(
                chosen(Some(FilePath::Path(PathBuf::from(path)))),
                Ok(Some(path.to_owned()))
            );
        }
        assert_eq!(chosen(None), Ok(None));
        // The step found no window, so it dropped the answer.
        let dropped = chosen_folder(crate::AI_WINDOW_LABEL, |answer| {
            drop(answer);
            Ok(())
        });
        assert_eq!(block_on(dropped), Ok(None));
    }

    #[test]
    fn only_the_ai_window_opens_the_folder_dialog() {
        for label in [
            crate::MAIN_WINDOW_LABEL,
            crate::SETTINGS_WINDOW_LABEL,
            crate::SUBTITLES_WINDOW_LABEL,
            "",
            "AI",
        ] {
            let refused = chosen_folder(label, |_| panic!("{label:?} opened the dialog"));
            assert_eq!(block_on(refused), Ok(None), "{label:?}");
        }
    }

    #[test]
    fn a_dialog_that_does_not_open_or_gives_no_usable_path_is_a_rejection() {
        let unavailable: Result<Option<String>, McpError> =
            Err(McpErrorCode::FolderUnavailable.into());
        let closed = chosen_folder(crate::AI_WINDOW_LABEL, |_| {
            Err(std::io::Error::other("the event loop is closed").into())
        });
        assert_eq!(block_on(closed), unavailable);
        let address = FilePath::Url("https://example.com/a".parse().unwrap());
        assert_eq!(chosen(Some(address)), unavailable);
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            let name = std::ffi::OsString::from_vec(b"/a/\xFF".to_vec());
            assert_eq!(chosen(Some(FilePath::Path(name.into()))), unavailable);
        }
    }

    #[test]
    fn only_the_ai_window_gets_an_answer_about_the_pairing() {
        for label in [
            crate::MAIN_WINDOW_LABEL,
            crate::SETTINGS_WINDOW_LABEL,
            crate::SUBTITLES_WINDOW_LABEL,
            "",
            "AI",
        ] {
            let refused = |_: &str| -> bool { panic!("{label:?} reached the service") };
            assert!(!for_ai_window(label, || refused("a revoke")));
            assert_eq!(
                for_ai_window(label, || Some(refused("a read"))),
                None,
                "{label:?}"
            );
        }
        assert!(for_ai_window(crate::AI_WINDOW_LABEL, || true));
        assert_eq!(for_ai_window(crate::AI_WINDOW_LABEL, || Some(1)), Some(1));
    }

    #[test]
    fn the_command_of_the_bridge_is_the_absolute_path_of_this_program() {
        let own = std::env::current_exe().expect("the test binary has a path");
        let command = command_text(&own).expect("the path is text");
        assert!(Path::new(&command).is_absolute());
        assert!(Path::new(&command).is_file());

        let relative = command_text(Path::new("./quipclip")).expect("the path is text");
        assert!(Path::new(&relative).is_absolute());
        assert!(relative.ends_with("quipclip") && !relative.contains("./"));
    }

    #[test]
    fn a_verbatim_path_loses_its_prefix_only_before_a_drive() {
        for (path, plain) in [
            (r"\\?\C:\Apps\QuipClip.exe", r"C:\Apps\QuipClip.exe"),
            (r"C:\Apps\QuipClip.exe", r"C:\Apps\QuipClip.exe"),
            (
                r"\\?\UNC\server\share\QuipClip.exe",
                r"\\?\UNC\server\share\QuipClip.exe",
            ),
            (
                r"\\server\share\QuipClip.exe",
                r"\\server\share\QuipClip.exe",
            ),
        ] {
            assert_eq!(without_verbatim_prefix(path.to_owned()), plain);
        }
    }

    #[test]
    fn only_the_main_window_takes_and_answers_a_read_and_only_once() {
        block_on(async {
            let (sender, mut heard) = unbounded_channel();
            let requests = ProjectRequests::new(move |event| sender.send(event.id).is_ok());
            let result = json!({ "ok": true, "value": { "projectId": "one", "revision": 1 } });
            let (grant, ()) = tokio::join!(requests.grant(), async {
                let id = heard.recv().await.expect("the main window hears a read");
                let take = |label| take_from(label, &requests, &id);
                let answer = |label| answer_from(label, &requests, &id, result.clone());
                let others = [
                    crate::AI_WINDOW_LABEL,
                    crate::SETTINGS_WINDOW_LABEL,
                    crate::SUBTITLES_WINDOW_LABEL,
                ];
                for label in others {
                    assert_eq!(take(label), None, "{label}");
                }
                // The page gets the request itself.
                assert_eq!(
                    take(crate::MAIN_WINDOW_LABEL),
                    Some(json!({ "tool": "current_project" }))
                );
                assert_eq!(take(crate::MAIN_WINDOW_LABEL), None);
                for label in others {
                    assert!(!answer(label), "{label}");
                }
                assert!(answer(crate::MAIN_WINDOW_LABEL));
                assert!(!answer(crate::MAIN_WINDOW_LABEL));
            });
            assert!(grant.is_ok());
        });
    }
}
