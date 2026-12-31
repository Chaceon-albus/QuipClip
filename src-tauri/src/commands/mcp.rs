//! The commands of the MCP service (`crate::mcp`).
//!
//! The main window and the AI window read the status. Only the AI window turns the service on or
//! off, rotates the token and reads it: `capabilities/ai.json` alone grants those three commands.
//! Only the main window takes and answers the reads of the project, which it alone holds.

use crate::mcp::{McpError, McpService, McpStatus, ProjectRequests};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, Runtime, State, WebviewWindow};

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
/// holds the cause.
#[tauri::command]
pub async fn set_mcp_enabled(
    service: State<'_, Arc<McpService>>,
    enabled: bool,
) -> Result<McpStatus, McpError> {
    service.inner().set_enabled(enabled).await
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

/// Gives the request of the read `id` of the project to the page of the main window, once. The ID
/// came to the page as an event, which has nothing else because each window can hear it. The answer
/// is null when no such read waits, for example after its time limit.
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
    use tauri::async_runtime::block_on;
    use tokio::sync::mpsc::unbounded_channel;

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
