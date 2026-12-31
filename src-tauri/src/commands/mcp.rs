//! The commands of the MCP service (`crate::mcp`).
//!
//! The main window and the AI window read the status. Only the AI window turns the service on or
//! off, rotates the token and reads it: `capabilities/ai.json` alone grants those three commands.

use crate::mcp::{McpError, McpService, McpStatus};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Runtime, State};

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
