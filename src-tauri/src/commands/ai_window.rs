//! The AI window, where the user turns the MCP service on and copies its token (`crate::mcp`).
//!
//! It follows the rules of the Settings window (ADR 038, `settings_window`): it loads the page of
//! the main window, there is at most one of it, it has the title bar of the system and no parent on
//! either platform, and it is not modal. It starts hidden, and the page shows it after its first
//! render. `page_window` holds the parts that these windows share.
//!
//! A close of this window does not stop the service. The window does not outlive the main window,
//! which is the only one that opens it ([`main_window_ended`]).

use super::page_window::{
    bring_forward, centred_position, place_by_main_window, start_reveal_fallback, usable_window,
    BuildCounter,
};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use tauri::{
    AppHandle, LogicalSize, Manager, Runtime, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};

/// The label of the AI window. `capabilities/ai.json` grants its permissions to this label, and no
/// configuration file names it, because Rust builds the window on request.
pub const AI_WINDOW_LABEL: &str = "ai";

/// The title until the page sets the localized one.
const INITIAL_TITLE: &str = "AI";

/// The size of the web view when the window opens, in logical pixels. All that the page shows before
/// the start of the server fits in it with no scrolling, in each language.
const INITIAL_INNER_SIZE: LogicalSize<f64> = LogicalSize {
    width: 556.0,
    height: 592.0,
};

/// The smallest size of the web view, in logical pixels.
const MIN_INNER_SIZE: LogicalSize<f64> = LogicalSize {
    width: 360.0,
    height: 300.0,
};

/// Managed state of the openings of the window.
#[derive(Debug, Default)]
pub struct AiWindowState {
    /// Held for one whole opening, so two openings at the same time build one window. The main
    /// thread never takes it, because a build waits for the event loop.
    opening: Mutex<()>,
    /// Counts the windows that an opening built, for the reveal fallback.
    builds: BuildCounter,
    /// True after the main window was destroyed. The window does not open again then.
    main_window_ended: AtomicBool,
}

impl AiWindowState {
    fn may_open(&self) -> bool {
        !self.main_window_ended.load(Ordering::SeqCst)
    }
}

/// Stable error codes of [`open_ai_window`] (ADR 011).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AiWindowErrorCode {
    /// Tauri could not build the window, or the main window is gone.
    WindowUnavailable,
}

/// The rejection of [`open_ai_window`]. `detail` is the untranslated diagnostic for the log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiWindowError {
    pub code: AiWindowErrorCode,
    pub detail: String,
}

impl AiWindowError {
    fn unavailable(detail: impl Into<String>) -> Self {
        Self {
            code: AiWindowErrorCode::WindowUnavailable,
            detail: detail.into(),
        }
    }
}

/// Opens the AI window, or brings the open one forward.
///
/// The command is `async`, because a window build on the main thread of Windows waits for the event
/// loop that a synchronous command blocks (`settings_window`).
#[tauri::command]
pub async fn open_ai_window(app: AppHandle) -> Result<(), AiWindowError> {
    open(&app)
}

fn open<R: Runtime>(app: &AppHandle<R>) -> Result<(), AiWindowError> {
    let state = app.state::<AiWindowState>();
    let _opening = state.opening.lock().unwrap_or_else(PoisonError::into_inner);
    let main_window_gone = || AiWindowError::unavailable("the main window is gone");
    if !state.may_open() {
        return Err(main_window_gone());
    }
    if let Some(window) = usable_window(app, AI_WINDOW_LABEL) {
        bring_forward(&window);
        return Ok(());
    }

    let build = state.builds.next();
    let window =
        WebviewWindowBuilder::new(app, AI_WINDOW_LABEL, WebviewUrl::App("index.html".into()))
            .title(INITIAL_TITLE)
            .inner_size(INITIAL_INNER_SIZE.width, INITIAL_INNER_SIZE.height)
            .min_inner_size(MIN_INNER_SIZE.width, MIN_INNER_SIZE.height)
            .resizable(true)
            .maximizable(false)
            // The page shows the window after its first render.
            .visible(false)
            // The page takes no file drops, as the page of the Settings window takes none.
            .disable_drag_drop_handler()
            // The fallback when the main window cannot be measured. `place_by_main_window` moves
            // the window before it shows.
            .center()
            .build()
            .map_err(|error| AiWindowError::unavailable(error.to_string()))?;
    // The main window can go during the build, and `main_window_ended` then found no window yet.
    if !state.may_open() {
        destroy(&window);
        return Err(main_window_gone());
    }
    place_by_main_window(app, &window, centred_position);
    // The window has no owner on either platform.
    start_reveal_fallback(app, AI_WINDOW_LABEL, false, build, |_, _| true);
    Ok(())
}

/// Closes the window that calls it when that window is the AI window, and does nothing for another
/// one. The page calls it for the Escape key. As for the Settings window, the command takes no label
/// and is `async` (`settings_window::close_settings_window`).
#[tauri::command]
pub async fn close_ai_window(window: WebviewWindow) {
    if is_ai_window(window.label()) {
        destroy(&window);
    }
}

/// True for the label of the AI window.
fn is_ai_window(label: &str) -> bool {
    label == AI_WINDOW_LABEL
}

/// The main window was destroyed: the AI window goes with it and does not open again. This runs on
/// the main thread, so it does not wait for an opening that is under way. [`open`] sees the change
/// at its end.
pub fn main_window_ended<R: Runtime>(app: &AppHandle<R>) {
    if let Some(state) = app.try_state::<AiWindowState>() {
        state.main_window_ended.store(true, Ordering::SeqCst);
    }
    if let Some(window) = app.get_webview_window(AI_WINDOW_LABEL) {
        destroy(&window);
    }
}

fn destroy<R: Runtime>(window: &WebviewWindow<R>) {
    if let Err(error) = window.destroy() {
        eprintln!("ai window: the window was not closed: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_ai_window_may_close_itself() {
        assert!(is_ai_window(AI_WINDOW_LABEL));
        for label in [
            crate::MAIN_WINDOW_LABEL,
            crate::SETTINGS_WINDOW_LABEL,
            crate::SUBTITLES_WINDOW_LABEL,
            "",
            "AI",
        ] {
            assert!(!is_ai_window(label), "{label:?}");
        }
    }

    #[test]
    fn the_window_opens_only_while_the_main_window_exists() {
        let state = AiWindowState::default();
        assert!(state.may_open());
        state.main_window_ended.store(true, Ordering::SeqCst);
        assert!(!state.may_open());
    }

    #[test]
    fn an_error_serializes_to_its_stable_code_and_its_detail() {
        assert_eq!(
            serde_json::to_value(AiWindowError::unavailable("no event loop"))
                .expect("an error serializes"),
            serde_json::json!({ "code": "windowUnavailable", "detail": "no event loop" })
        );
    }
}
