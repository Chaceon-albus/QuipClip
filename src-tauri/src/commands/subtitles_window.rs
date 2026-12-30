//! The subtitle window (ADR 091, "The subtitle window"): a native window of its own that lists the
//! subtitles of the clips.
//!
//! It follows the rules of the Settings window (`settings_window`, ADR 038): there is at most one
//! of it, it has the title bar of the system, it loads the page of the main window, and it stays
//! hidden until the first render of its page. `page_window` holds the parts that the two windows
//! share. macOS and Windows have this window. On each other target, each command here gives
//! `unsupportedTarget` before it reads its arguments, so no window with this label ever exists.
//!
//! The window is above the main window. On macOS it has no parent, and Rust sets its level ("The
//! level"). On Windows the main window owns it ("The owner").
//!
//! # The messages
//!
//! The main window is the only owner of the results. It makes the list ([`list`] gives its form)
//! and sends it with [`open_subtitles_window`] and [`update_subtitles_window`]. Rust keeps the
//! newest list, and tells the page of the subtitle window with [`LIST_CHANGED_EVENT`] that it can
//! read it with [`read_subtitle_list`]. [`state`] holds the rules of the order: the revision, the
//! floor of a page load, and the end of the main window.
//!
//! The main window also decides which row is current, because it has the frame on the preview. It
//! sends the number of that row with [`set_current_subtitle`]. Rust keeps the last one beside the
//! list, and tells the page with [`CURRENT_CHANGED_EVENT`] to read it with
//! [`read_current_subtitle`]. The same message has the recognition that runs, because the page of the
//! subtitle window shows its progress in the place of an empty list (ADR 111).
//!
//! The page of the subtitle window has no permission to send an event, as the page of the Settings
//! window has none. It calls [`jump_to_subtitle`] and [`run_subtitles_shortcut`], and Rust checks
//! the input and sends [`JUMP_EVENT`] and [`SHORTCUT_EVENT`] to the main window.
//!
//! An import, an export and an edit of subtitles, and the open of the Recognize Speech dialog, need an
//! answer of the main window (ADR 094, ADR 095, ADR 111). The page of the subtitle window gets it with [`ask_main_window`]. Rust sends [`REQUEST_EVENT`] to the main window,
//! which reads the request with [`take_subtitles_request`] and answers with
//! [`answer_subtitles_request`]. [`requests`] holds the rules of these messages.
//!
//! # The threads
//!
//! - [`open_subtitles_window`] and [`close_subtitles_window`] are `async` for the reasons that
//!   `settings_window` gives: a build on the main thread can wait for the event loop that it
//!   blocks, and a destroy must not run inside the IPC callback of the web view that it destroys.
//! - [`update_subtitles_window`] and [`read_subtitle_list`] are `async`, so the main thread does
//!   not check or write a list of 100,000 rows. Two updates can therefore arrive in the other
//!   order, and the revision then keeps the newer list.
//! - [`ask_main_window`] is `async` because it waits for the main window.
//!   [`take_subtitles_request`] and [`answer_subtitles_request`] are `async`, so the main thread does
//!   not write a request of 100,000 cues. The number of a request keeps its messages together, so
//!   their threads need no order.
//! - [`set_current_subtitle`] and [`read_current_subtitle`] are synchronous, because each one has
//!   only a few short values to check or to write. The main window does not wait for the answer of an update
//!   before it sends the current row of that list. So the row can come here while another thread
//!   still checks the list. Rust stores it all the same, and the page waits for the list.
//! - [`jump_to_subtitle`] and [`run_subtitles_shortcut`] are synchronous. They run on the main
//!   thread one after the other, so the main window gets the jumps and the actions in the order in
//!   which the calls arrive.
//!
//! # The owner
//!
//! On Windows, the main window is the owner of the window (ADR 092, "The subtitle window"). Windows
//! then does these things, and Rust sets no level:
//!
//! - It keeps the window above the main window, also while the main window is maximized or in full
//!   screen. The windows of other applications can cover both.
//! - It hides the window while the main window is minimized, and shows it again with the main
//!   window. A window that the page did not show yet stays hidden. There is one exception, which
//!   comes from the page: it shows the window after its first render. When the user minimizes the
//!   main window between the click on Subtitles and that first show, the window appears alone and
//!   takes the focus.
//! - It gives the window no button in the taskbar. So the window has no minimize button either:
//!   nothing could bring it back alone.
//! - It destroys the window before the main window. So the event of the end of this window comes
//!   first, and [`main_window_ended`] then finds no window to destroy.
//! - It activates the main window when the focused window closes.
//!
//! A build needs the handle of the main window. When the main window is gone, or its destroy is
//! under way, there is none, and the opening gives `windowUnavailable`. No page is left then that
//! could read the answer.
//!
//! # The level
//!
//! Only macOS has this part ([`LEVEL_FOLLOWS_FOCUS`]). On Windows, a change from a high level to a
//! normal one would put the window above the windows of other applications (ADR 092).
//!
//! The window is above the other windows of QuipClip while a window of QuipClip has the focus, and
//! a normal window otherwise ([`level_for_focus`]). [`update_level`] applies the level after each
//! change of a focus, after each opening, before the fallback shows the window, and after the end
//! of each window. An opening applies it while the window is still hidden, so the level is right
//! when the page shows the window. That show gives the window the focus, which applies it again.
//!
//! When the focus moves between two windows of QuipClip, the loss and the gain come as two events,
//! and a level from the first event alone would drop the window and raise it again. So the level
//! does not come from the event: [`apply_level`] reads the focus that each window has at that time.
//! AppKit changes the key window in one step, and tao queues both events during that step and sends
//! them after it. At the first of the two events, the read thus finds the focus in the other window
//! already, and the level does not change.

#[cfg(target_os = "macos")]
mod appkit;
pub mod list;
pub mod requests;
pub mod state;

#[cfg(test)]
mod tests;

use self::list::{check_length, SubtitleList, MAX_NAME_CHARS, MAX_ROWS, MAX_SAFE_INTEGER};
use self::requests::{MainWindow, SubtitlesRequests, TAKE_LIMIT};
use self::state::{ListWindow, SubtitlesWindowState};
use super::audio_job::parse_object;
use super::page_window::{
    self, beside_position, place_by_main_window, start_reveal_fallback, work_area_height, Build,
};
use crate::speech;
use serde::{Deserialize, Serialize, Serializer};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, Runtime, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};

/// The label of the subtitle window. `capabilities/subtitles.json` grants its permissions to this
/// label, and no configuration file names it, because Rust builds the window on request.
pub const SUBTITLES_WINDOW_LABEL: &str = "subtitles";

/// The event that tells the page of the subtitle window to read the list again. Its payload is
/// empty.
///
/// `src/lib/ipc.ts` holds the same name in `BACKEND_EVENTS.SUBTITLES_WINDOW_LIST_CHANGED`, and
/// `src/lib/ipc.test.ts` reads this line to compare the two.
pub const LIST_CHANGED_EVENT: &str = "subtitles-window:list-changed";

/// The event that tells the page of the subtitle window to read the current row again. Its payload
/// is empty. `src/lib/ipc.ts` holds the same name in
/// `BACKEND_EVENTS.SUBTITLES_WINDOW_CURRENT_CHANGED`.
pub const CURRENT_CHANGED_EVENT: &str = "subtitles-window:current-changed";

/// The event that asks the main window to go to the subtitle of a row. Its payload is
/// [`SubtitleJump`]. `src/lib/ipc.ts` holds the same name in
/// `BACKEND_EVENTS.SUBTITLES_WINDOW_JUMP`.
pub const JUMP_EVENT: &str = "subtitles-window:jump";

/// The event that asks the main window to run the action of a key press. Its payload is
/// [`SubtitlesShortcut`]. `src/lib/ipc.ts` holds the same name in
/// `BACKEND_EVENTS.SUBTITLES_WINDOW_SHORTCUT`.
pub const SHORTCUT_EVENT: &str = "subtitles-window:shortcut";

/// The event that tells the main window to take a request of the subtitle window. Its payload is
/// [`SubtitlesRequestNumber`]. `src/lib/ipc.ts` holds the same name in
/// `BACKEND_EVENTS.SUBTITLES_WINDOW_REQUEST`.
pub const REQUEST_EVENT: &str = "subtitles-window:request";

/// The title until the page sets the localized one.
const INITIAL_TITLE: &str = "Subtitles";

/// The size of the web view when the window opens, in logical pixels (ADR 091).
const INITIAL_INNER_SIZE: LogicalSize<f64> = LogicalSize {
    width: 400.0,
    height: 640.0,
};

/// The room for the title bar of the system in [`initial_height`], in logical pixels. It is more
/// than the height of that title bar on each version of macOS that QuipClip runs on. On Windows it
/// is more than the title bar and the borders above and below the web view: Windows 10 gives them
/// 39 pixels at a scale of 100 %, and fewer logical pixels at each larger scale.
const TITLE_BAR_ROOM: f64 = 40.0;

/// The smallest size of the web view, in logical pixels (ADR 091).
const MIN_INNER_SIZE: LogicalSize<f64> = LogicalSize {
    width: 280.0,
    height: 240.0,
};

/// How long an opening waits for the end of a window whose destroy is under way. The destroy needs
/// one or two turns of the event loop.
const CLOSE_WAIT: Duration = Duration::from_secs(1);

/// How often the opening looks at that window.
const CLOSE_POLL_INTERVAL: Duration = Duration::from_millis(10);

/// The stable codes of a refusal of the commands of this module (ADR 011).
/// `src/features/speech/subtitlesWindow/types.ts` lists the same names in the same order, and its
/// test reads this enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SubtitlesWindowErrorCode {
    /// The target is neither macOS nor Windows (ADR 092, "Scope").
    UnsupportedTarget,
    /// The arguments have the wrong shape, pass a limit of ADR 091, or name an unknown action. The
    /// diagnostic names the fault.
    InvalidRequest,
    /// The list or the current row comes from a page of the main window before its last load. Or that
    /// page loaded again while a request waited for its answer.
    Superseded,
    /// The main window was destroyed.
    Closed,
    /// Tauri could not build the window.
    WindowUnavailable,
    /// The main window did not take the request in [`TAKE_LIMIT`]. Or the event of the request could
    /// not be sent, and the diagnostic then has the error.
    NoAnswer,
}

/// A refusal of a command of this module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtitlesWindowError {
    pub code: SubtitlesWindowErrorCode,
    /// The untranslated diagnostic (ADR 011).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl From<SubtitlesWindowErrorCode> for SubtitlesWindowError {
    fn from(code: SubtitlesWindowErrorCode) -> Self {
        Self { code, detail: None }
    }
}

fn invalid_request(detail: String) -> SubtitlesWindowError {
    SubtitlesWindowError {
        code: SubtitlesWindowErrorCode::InvalidRequest,
        detail: Some(detail),
    }
}

/// `unsupportedTarget` when `supported` is false: on each target other than macOS and Windows.
fn check_target(supported: bool) -> Result<(), SubtitlesWindowError> {
    if supported {
        Ok(())
    } else {
        Err(SubtitlesWindowErrorCode::UnsupportedTarget.into())
    }
}

/// Decodes a list and checks its limits.
fn read_list(list: Option<serde_json::Value>) -> Result<SubtitleList, SubtitlesWindowError> {
    let list: SubtitleList = parse_object(list).map_err(invalid_request)?;
    list.check().map_err(invalid_request)?;
    Ok(list)
}

/// The argument of [`jump_to_subtitle`], and the payload of [`JUMP_EVENT`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubtitleJump {
    /// The revision of the list that shows the row. The main window accepts only the revision of
    /// its last list.
    pub revision: u64,
    /// The number of the row, as [`list`] counts it.
    pub row: usize,
}

impl SubtitleJump {
    /// Accepts a revision and a row that a list can have. The main window knows whether its last
    /// list has the row.
    fn check(self) -> Result<(), String> {
        check_place(self.revision, Some(self.row))
    }
}

/// The argument of [`set_current_subtitle`], and the answer of [`read_current_subtitle`]: the row
/// of the subtitle at the frame on the preview (ADR 091, "The current subtitle"), and the recognition
/// that runs (ADR 111, "The progress goes with the current row").
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CurrentSubtitle {
    /// The revision of the list that has the row. The page marks the row only while it shows that
    /// list.
    pub revision: u64,
    /// The number of the row, as [`list`] counts it, or `None` with no current subtitle.
    pub row: Option<usize>,
    /// The recognition that runs, or `None` with none.
    pub recognition: Option<SubtitlesRecognition>,
    /// The number of the message, which rises with each one. See [`state`], "The current row".
    pub sequence: u64,
}

impl CurrentSubtitle {
    /// Accepts a revision and a row that a list can have, and a recognition within its limits. The
    /// list of that revision can come later, so this does not look for the row in it.
    fn check(&self) -> Result<(), String> {
        check_place(self.revision, self.row)?;
        self.recognition
            .as_ref()
            .map_or(Ok(()), SubtitlesRecognition::check)
    }
}

/// The recognition that runs, as the subtitle window shows it (ADR 111).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubtitlesRecognition {
    /// The name of the file.
    pub name: String,
    pub step: SubtitlesRecognitionStep,
    /// The whole percent of the step, or `None` for a step with no percent.
    pub percent: Option<u8>,
}

impl SubtitlesRecognition {
    /// Accepts a name of the length that a list permits, and a percent up to 100.
    fn check(&self) -> Result<(), String> {
        check_length(&self.name, MAX_NAME_CHARS)
            .map_err(|fault| format!("the name of the file of the recognition {fault}"))?;
        match self.percent {
            Some(percent) if percent > 100 => Err(format!("the recognition has {percent} percent")),
            _ => Ok(()),
        }
    }
}

/// The step of a recognition that runs. `src/features/speech/subtitlesWindow/types.ts` lists the same
/// names in the same order, and its test reads this enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SubtitlesRecognitionStep {
    Starting,
    ReadingAudio,
    CheckingAudio,
    Recognizing,
    Canceling,
}

/// Accepts a revision and a row that a list can have.
fn check_place(revision: u64, row: Option<usize>) -> Result<(), String> {
    if revision > MAX_SAFE_INTEGER {
        return Err(format!("the revision is more than {MAX_SAFE_INTEGER}"));
    }
    match row {
        Some(row) if row >= MAX_ROWS => Err(format!("a list has no row {row}")),
        _ => Ok(()),
    }
}

/// The actions that the subtitle window can send (ADR 091, "The keys of the main window"). Each
/// name is the name of the action in `src/components/layout/shortcutBindings.ts`.
/// `src/features/speech/subtitlesWindow/types.ts` lists the same names in the same order, and its
/// test reads this enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SubtitlesShortcutAction {
    TogglePlayback,
    MarkIn,
    MarkOut,
    Undo,
    Redo,
    StepOrJumpBack,
    StepOrJumpForward,
    StepBackOneFrame,
    StepForwardOneFrame,
    StepBackTenFrames,
    StepForwardTenFrames,
    JumpBackOneSecond,
    JumpForwardOneSecond,
    JumpBackThirtySeconds,
    JumpForwardThirtySeconds,
}

/// The argument of [`run_subtitles_shortcut`], and the payload of [`SHORTCUT_EVENT`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubtitlesShortcut {
    pub action: SubtitlesShortcutAction,
    /// True when the key press repeats a held key.
    pub repeat: bool,
}

/// The payload of [`REQUEST_EVENT`], and the argument of [`take_subtitles_request`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubtitlesRequestNumber {
    /// The number of the request. No two requests of one run of the application have the same number.
    pub number: u64,
}

/// The argument of [`answer_subtitles_request`].
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubtitlesRequestAnswer {
    /// The number of the request.
    pub number: u64,
    /// The answer, which Rust does not read. It is a JSON object.
    pub answer: serde_json::Map<String, serde_json::Value>,
}

/// The answer of [`take_subtitles_request`]: the stored request, written with no copy of its cues.
#[derive(Debug, Clone, PartialEq)]
pub struct TakenRequest(Arc<serde_json::Value>);

impl Serialize for TakenRequest {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// The answer of [`read_subtitle_list`]: the stored list, written with no copy of its rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredList(Arc<SubtitleList>);

impl Serialize for StoredList {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// The height of the web view of a new window: the height of [`INITIAL_INNER_SIZE`], or less when
/// a work area of this height has no room for it and the title bar. The last rows of the list would
/// otherwise be below the work area.
fn initial_height(work_area_height: Option<f64>) -> f64 {
    let room = work_area_height.map_or(INITIAL_INNER_SIZE.height, |height| height - TITLE_BAR_ROOM);
    INITIAL_INNER_SIZE
        .height
        .min(room)
        .max(MIN_INNER_SIZE.height)
}

/// True for the label of the subtitle window.
fn is_subtitles_window(label: &str) -> bool {
    label == SUBTITLES_WINDOW_LABEL
}

/// Stores the list, and opens the subtitle window or brings the open one forward.
///
/// # Errors
///
/// `unsupportedTarget`, `invalidRequest`, `superseded`, `closed` and `windowUnavailable`, as
/// [`SubtitlesWindowErrorCode`] describes them.
#[tauri::command]
pub async fn open_subtitles_window(
    app: AppHandle,
    list: Option<serde_json::Value>,
) -> Result<(), SubtitlesWindowError> {
    check_target(speech::SUPPORTED)?;
    let list = read_list(list)?;
    state::open(
        &app.state::<SubtitlesWindowState>(),
        &TauriWindow { app: &app },
        list,
    )
}

/// Stores a new list and tells the page of the subtitle window. It returns false when no window is
/// open.
///
/// # Errors
///
/// `unsupportedTarget`, `invalidRequest`, `superseded` and `closed`.
#[tauri::command]
pub async fn update_subtitles_window(
    app: AppHandle,
    list: Option<serde_json::Value>,
) -> Result<bool, SubtitlesWindowError> {
    check_target(speech::SUPPORTED)?;
    let list = read_list(list)?;
    state::update(
        &app.state::<SubtitlesWindowState>(),
        &TauriWindow { app: &app },
        list,
    )
}

/// Stores the current row with the recognition that runs, and tells the page of the subtitle window. It
/// returns false when no window is open. See the module comment for the thread.
///
/// # Errors
///
/// `unsupportedTarget`, `invalidRequest`, `superseded` and `closed`.
#[tauri::command]
pub fn set_current_subtitle(
    app: AppHandle,
    current: Option<serde_json::Value>,
) -> Result<bool, SubtitlesWindowError> {
    check_target(speech::SUPPORTED)?;
    let current: CurrentSubtitle = parse_object(current).map_err(invalid_request)?;
    current.check().map_err(invalid_request)?;
    state::set_current(
        &app.state::<SubtitlesWindowState>(),
        &TauriWindow { app: &app },
        current,
    )
}

/// Returns the stored list, or null when there is none. Only the page of the subtitle window reads
/// the list, so a call from another window gets null.
///
/// # Errors
///
/// `unsupportedTarget`.
#[tauri::command]
pub async fn read_subtitle_list(
    app: AppHandle,
    window: WebviewWindow,
) -> Result<Option<StoredList>, SubtitlesWindowError> {
    check_target(speech::SUPPORTED)?;
    if !is_subtitles_window(window.label()) {
        return Ok(None);
    }
    Ok(app.state::<SubtitlesWindowState>().newest().map(StoredList))
}

/// Returns the stored current row with the revision of its list, or null when there is none. Only
/// the page of the subtitle window reads it, so a call from another window gets null. See the
/// module comment for the thread.
///
/// # Errors
///
/// `unsupportedTarget`.
#[tauri::command]
pub fn read_current_subtitle(
    app: AppHandle,
    window: WebviewWindow,
) -> Result<Option<CurrentSubtitle>, SubtitlesWindowError> {
    check_target(speech::SUPPORTED)?;
    if !is_subtitles_window(window.label()) {
        return Ok(None);
    }
    Ok(app.state::<SubtitlesWindowState>().current())
}

/// Sends the revision and the number of a row to the main window. Only the page of the subtitle
/// window asks for a jump, so a call from another window sends nothing. See the module comment for
/// the thread.
///
/// # Errors
///
/// `unsupportedTarget` and `invalidRequest`.
#[tauri::command]
pub fn jump_to_subtitle(
    app: AppHandle,
    window: WebviewWindow,
    jump: Option<serde_json::Value>,
) -> Result<(), SubtitlesWindowError> {
    check_target(speech::SUPPORTED)?;
    let jump: SubtitleJump = parse_object(jump).map_err(invalid_request)?;
    jump.check().map_err(invalid_request)?;
    if is_subtitles_window(window.label()) {
        send_to_main_window(&app, JUMP_EVENT, jump);
    }
    Ok(())
}

/// Sends one action and its repeat flag to the main window. Only the page of the subtitle window
/// sends an action, so a call from another window sends nothing. See the module comment for the
/// thread.
///
/// # Errors
///
/// `unsupportedTarget`, and `invalidRequest`, also for an action that [`SubtitlesShortcutAction`]
/// does not name.
#[tauri::command]
pub fn run_subtitles_shortcut(
    app: AppHandle,
    window: WebviewWindow,
    shortcut: Option<serde_json::Value>,
) -> Result<(), SubtitlesWindowError> {
    check_target(speech::SUPPORTED)?;
    let shortcut: SubtitlesShortcut = parse_object(shortcut).map_err(invalid_request)?;
    if is_subtitles_window(window.label()) {
        send_to_main_window(&app, SHORTCUT_EVENT, shortcut);
    }
    Ok(())
}

/// Sends a request to the main window, and returns the answer of its page. The request and the answer
/// are JSON objects, which Rust does not read. Only the page of the subtitle window asks, so a call
/// from another window is refused. See [`requests`] for the end of a request.
///
/// # Errors
///
/// `unsupportedTarget`, `invalidRequest`, `superseded`, `closed` and `noAnswer`.
#[tauri::command]
pub async fn ask_main_window(
    app: AppHandle,
    window: WebviewWindow,
    request: Option<serde_json::Value>,
) -> Result<serde_json::Value, SubtitlesWindowError> {
    check_target(speech::SUPPORTED)?;
    let request: serde_json::Map<String, serde_json::Value> =
        parse_object(request).map_err(invalid_request)?;
    if !is_subtitles_window(window.label()) {
        return Err(invalid_request(
            "the window is not the subtitle window".to_owned(),
        ));
    }
    requests::ask(
        &app.state::<SubtitlesRequests>(),
        &TauriMainWindow { app: &app },
        request.into(),
    )
    .await
}

/// Returns the request with this number, and the same one again until the request ends. It then
/// returns null. Only the page of the main window takes a request, so a call from another window gets
/// null.
///
/// # Errors
///
/// `unsupportedTarget` and `invalidRequest`.
#[tauri::command]
pub async fn take_subtitles_request(
    app: AppHandle,
    window: WebviewWindow,
    request: Option<serde_json::Value>,
) -> Result<Option<TakenRequest>, SubtitlesWindowError> {
    check_target(speech::SUPPORTED)?;
    let SubtitlesRequestNumber { number } = parse_object(request).map_err(invalid_request)?;
    if window.label() != crate::MAIN_WINDOW_LABEL {
        return Ok(None);
    }
    Ok(app
        .state::<SubtitlesRequests>()
        .take(number)
        .map(TakenRequest))
}

/// Gives the answer of the main window to the request with this number. It returns false when no
/// such request waits. Only the page of the main window answers, so a call from another window
/// changes nothing and gets false. An answer of the wrong shape is refused, and the request still
/// waits.
///
/// # Errors
///
/// `unsupportedTarget` and `invalidRequest`.
#[tauri::command]
pub async fn answer_subtitles_request(
    app: AppHandle,
    window: WebviewWindow,
    answer: Option<serde_json::Value>,
) -> Result<bool, SubtitlesWindowError> {
    check_target(speech::SUPPORTED)?;
    let SubtitlesRequestAnswer { number, answer } =
        parse_object(answer).map_err(invalid_request)?;
    if window.label() != crate::MAIN_WINDOW_LABEL {
        return Ok(false);
    }
    Ok(app
        .state::<SubtitlesRequests>()
        .answer(number, answer.into()))
}

/// Closes the window that calls it, when that window is the subtitle window, and does nothing for
/// any other window. It takes no label, so no page can name the main window here, as
/// `close_settings_window` explains.
///
/// # Errors
///
/// `unsupportedTarget`.
#[tauri::command]
pub async fn close_subtitles_window(window: WebviewWindow) -> Result<(), SubtitlesWindowError> {
    check_target(speech::SUPPORTED)?;
    if is_subtitles_window(window.label()) {
        destroy_window(&window);
    }
    Ok(())
}

/// Sends an event to the main window. A failure loses one click or one key press. The user can do
/// it again, so the failure goes to the log only.
fn send_to_main_window<R: Runtime, P: Serialize + Clone>(
    app: &AppHandle<R>,
    event: &str,
    payload: P,
) {
    if let Err(error) = app.emit_to(crate::MAIN_WINDOW_LABEL, event, payload) {
        eprintln!("subtitles window: {event} was not sent: {error}");
    }
}

/// Destroys the window with no close request. Tauri sends the destroy to the event loop, so this
/// returns before the window is gone.
fn destroy_window<R: Runtime>(window: &WebviewWindow<R>) {
    if let Err(error) = window.destroy() {
        eprintln!("subtitles window: the window was not closed: {error}");
    }
}

/// The page of the main window loads again, at the time `floor` ([`state::main_page_loaded`],
/// [`SubtitlesRequests::main_page_loaded`]).
pub fn main_page_loaded<R: Runtime>(app: &AppHandle<R>, floor: u64) {
    if let Some(requests) = app.try_state::<SubtitlesRequests>() {
        requests.main_page_loaded();
    }
    if let Some(state) = app.try_state::<SubtitlesWindowState>() {
        state::main_page_loaded(&state, &TauriWindow { app }, floor);
    }
}

/// The main window was destroyed ([`state::main_window_ended`],
/// [`SubtitlesRequests::main_window_ended`]).
pub fn main_window_ended<R: Runtime>(app: &AppHandle<R>) {
    if let Some(requests) = app.try_state::<SubtitlesRequests>() {
        requests.main_window_ended();
    }
    if let Some(state) = app.try_state::<SubtitlesWindowState>() {
        state::main_window_ended(&state, &TauriWindow { app });
    }
}

/// The subtitle window was destroyed ([`SubtitlesWindowState::window_closed`]). Its requests to the
/// main window stay ([`requests`]).
pub fn window_closed<R: Runtime>(app: &AppHandle<R>) {
    if let Some(state) = app.try_state::<SubtitlesWindowState>() {
        state.window_closed();
    }
}

/// The main window of Tauri, for [`requests::ask`].
struct TauriMainWindow<'a, R: Runtime> {
    app: &'a AppHandle<R>,
}

impl<R: Runtime> MainWindow for TauriMainWindow<'_, R> {
    /// The limit runs on a thread of its own, because it only waits and then does one short step, as
    /// the fallback of `page_window` does.
    fn start_limit(&self, number: u64) -> Result<(), String> {
        let app = self.app.clone();
        std::thread::Builder::new()
            .name("subtitles-request-limit".to_owned())
            .spawn(move || {
                std::thread::sleep(TAKE_LIMIT);
                app.state::<SubtitlesRequests>().expire(number);
            })
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    fn announce(&self, number: u64) -> Result<(), String> {
        self.app
            .emit_to(
                crate::MAIN_WINDOW_LABEL,
                REQUEST_EVENT,
                SubtitlesRequestNumber { number },
            )
            .map_err(|error| error.to_string())
    }
}

/// The subtitle window of Tauri.
struct TauriWindow<'a, R: Runtime> {
    app: &'a AppHandle<R>,
}

impl<R: Runtime> TauriWindow<'_, R> {
    /// Sends an event with no payload to the page of the window. A page that still loads hears
    /// nothing, and reads the list and the current row when it mounts instead.
    fn announce(&self, event: &str) {
        if let Err(error) = self.app.emit_to(SUBTITLES_WINDOW_LABEL, event, ()) {
            eprintln!("subtitles window: {event} was not sent: {error}");
        }
    }

    /// The open window, or `None` when no window is open or when its destroy is under way.
    ///
    /// Tauri keeps the label of a destroyed window until the event of the destroy arrives, and a
    /// build with that label fails until then. A read of a destroyed window fails too, because the
    /// event loop takes the read after the destroy. So this waits while the label is there and the
    /// read fails, for [`CLOSE_WAIT`] at most. After that, the build gives the error of Tauri.
    fn usable(&self) -> Option<WebviewWindow<R>> {
        let deadline = Instant::now() + CLOSE_WAIT;
        loop {
            let window = self.app.get_webview_window(SUBTITLES_WINDOW_LABEL)?;
            if window.is_minimized().is_ok() {
                return Some(window);
            }
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(CLOSE_POLL_INTERVAL);
        }
    }
}

impl<R: Runtime> ListWindow for TauriWindow<'_, R> {
    type Built = (WebviewWindow<R>, Build);

    fn is_open(&self) -> bool {
        self.app
            .get_webview_window(SUBTITLES_WINDOW_LABEL)
            .is_some()
    }

    fn bring_forward(&self) -> bool {
        let Some(window) = self.usable() else {
            return false;
        };
        page_window::bring_forward(&window);
        update_level(self.app);
        true
    }

    fn build(&self) -> Result<Self::Built, String> {
        let build = self.app.state::<SubtitlesWindowState>().builds.next();
        let builder = WebviewWindowBuilder::new(
            self.app,
            SUBTITLES_WINDOW_LABEL,
            WebviewUrl::App("index.html".into()),
        )
        .title(INITIAL_TITLE)
        .inner_size(
            INITIAL_INNER_SIZE.width,
            initial_height(work_area_height(self.app)),
        )
        .min_inner_size(MIN_INNER_SIZE.width, MIN_INNER_SIZE.height)
        .resizable(true)
        .maximizable(false)
        // The page shows the window after its first render.
        .visible(false)
        // The page takes no file drops, as the page of the Settings window takes none.
        .disable_drag_drop_handler()
        // The fallback when the main window cannot be measured. `place_by_main_window` moves the
        // window before it shows.
        .center();
        #[cfg(windows)]
        let builder = owned_by_main_window(self.app, builder)?;
        let window = builder.build().map_err(|error| error.to_string())?;
        Ok((window, build))
    }

    fn settle(&self, (window, build): Self::Built, revision: u64) {
        #[cfg(target_os = "macos")]
        appkit::set_collection_behaviour(self.app, &window);
        place_by_main_window(self.app, &window, beside_position);
        update_level(self.app);
        start_reveal_fallback(
            self.app,
            SUBTITLES_WINDOW_LABEL,
            // The main window owns this window on Windows only (see the module comment).
            cfg!(windows),
            build,
            move |app, window| {
                let wanted = app.state::<SubtitlesWindowState>().may_reveal(revision);
                if wanted {
                    update_level(app);
                } else {
                    destroy_window(window);
                }
                wanted
            },
        );
    }

    fn announce_list(&self) {
        self.announce(LIST_CHANGED_EVENT);
    }

    fn announce_current(&self) {
        self.announce(CURRENT_CHANGED_EVENT);
    }

    fn destroy(&self) {
        if let Some(window) = self.app.get_webview_window(SUBTITLES_WINDOW_LABEL) {
            destroy_window(&window);
        }
    }
}

/// Makes the main window the owner of the window that `builder` builds, with no minimize button
/// (see the module comment). It fails when the main window is gone, or when its destroy is under
/// way.
#[cfg(windows)]
fn owned_by_main_window<'a, R: Runtime>(
    app: &'a AppHandle<R>,
    builder: WebviewWindowBuilder<'a, R, AppHandle<R>>,
) -> Result<WebviewWindowBuilder<'a, R, AppHandle<R>>, String> {
    let main = app
        .get_webview_window(crate::MAIN_WINDOW_LABEL)
        .ok_or_else(|| "there is no main window to own the window".to_owned())?;
    builder
        .owner(&main)
        .map(|builder| builder.minimizable(false))
        .map_err(|error| format!("the main window cannot own the window: {error}"))
}

/// True on the target where the level of the window follows the focus: macOS. On Windows the main
/// window owns the window instead (ADR 092).
const LEVEL_FOLLOWS_FOCUS: bool = cfg!(target_os = "macos");

/// The level of the subtitle window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowLevel {
    /// A normal window, which the windows of another application can cover.
    Normal,
    /// Above the normal windows.
    Floating,
}

/// The level for the focus of each window of QuipClip, the subtitle window included: above the
/// other windows while one of them has the focus, and normal otherwise. So the list does not cover
/// another application after the user leaves QuipClip.
fn level_for_focus(focused: impl IntoIterator<Item = bool>) -> WindowLevel {
    if focused.into_iter().any(|has_focus| has_focus) {
        WindowLevel::Floating
    } else {
        WindowLevel::Normal
    }
}

/// Applies the level on the main thread. On the main thread it runs at once, and from another
/// thread the event loop runs it. So two applications of the level never mix, and the last one
/// reads the newest focus. It does nothing on a target other than macOS ([`LEVEL_FOLLOWS_FOCUS`]).
pub fn update_level<R: Runtime>(app: &AppHandle<R>) {
    if !LEVEL_FOLLOWS_FOCUS {
        return;
    }
    let handle = app.clone();
    if let Err(error) = app.run_on_main_thread(move || apply_level(&handle)) {
        eprintln!("subtitles window: the level was not set: {error}");
    }
}

/// Reads the focus of each window and sets the level of the subtitle window, when one is open. See
/// the module comment for the read. A focus that cannot be read counts as no focus.
///
/// A level that is right already is not set again. A measurement on macOS 27 with the windows of
/// two processes found that a window that goes back to the normal level goes behind the front
/// window of the other process and stays in front of the other windows of its own process. So the
/// change needs no other step to keep the window off the application that the user goes to.
fn apply_level<R: Runtime>(app: &AppHandle<R>) {
    let Some(window) = app.get_webview_window(SUBTITLES_WINDOW_LABEL) else {
        return;
    };
    let windows = app.webview_windows();
    let level = level_for_focus(
        windows
            .values()
            .map(|window| window.is_focused().unwrap_or(false)),
    );
    let floating = level == WindowLevel::Floating;
    if window.is_always_on_top().is_ok_and(|now| now == floating) {
        return;
    }
    if let Err(error) = window.set_always_on_top(floating) {
        eprintln!("subtitles window: the level was not set: {error}");
    }
}
