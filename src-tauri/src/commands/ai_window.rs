//! The AI window, where the user turns the MCP service on and copies its token (`crate::mcp`).
//!
//! It follows the rules of the Settings window (ADR 038, `settings_window`): it loads the page of
//! the main window, there is at most one of it, it has the title bar of the system and no parent on
//! either platform, and it is not modal. It starts hidden, and the page shows it after its first
//! render. `page_window` holds the parts that these windows share.
//!
//! The height of the window follows the content of the page ([`fit_ai_window`], ADR 120). The width
//! belongs to the user.
//!
//! A close of this window does not stop the service. The window does not outlive the main window,
//! which is the only one that opens it ([`main_window_ended`]).

use super::page_window::{
    bring_forward, centred_position, place_by_main_window, platform_position,
    start_reveal_fallback, usable_window, BuildCounter, PixelRect,
};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};
use tauri::{
    AppHandle, LogicalSize, Manager, PhysicalSize, Runtime, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};

/// The label of the AI window. `capabilities/ai.json` grants its permissions to this label, and no
/// configuration file names it, because Rust builds the window on request.
pub const AI_WINDOW_LABEL: &str = "ai";

/// The title until the page sets the localized one.
const INITIAL_TITLE: &str = "AI";

/// The size of the web view when the window opens, in logical pixels. The page fits the height to its
/// content before the window shows. The window keeps this height when that fit fails.
const INITIAL_INNER_SIZE: LogicalSize<f64> = LogicalSize {
    width: 556.0,
    height: 592.0,
};

/// The smallest size of the web view, in logical pixels.
const MIN_INNER_SIZE: LogicalSize<f64> = LogicalSize {
    width: 360.0,
    height: 300.0,
};

/// How long a fit waits until the window has its new height. The systems change the size of a window
/// a moment after the call.
const FIT_WAIT: Duration = Duration::from_millis(250);

/// How often the fit looks at the height.
const FIT_POLL_INTERVAL: Duration = Duration::from_millis(5);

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

/// Stable error codes of [`open_ai_window`] and [`fit_ai_window`] (ADR 011).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AiWindowErrorCode {
    /// Tauri could not build, measure or change the window, or the main window is gone.
    WindowUnavailable,
}

/// The rejection of [`open_ai_window`] and [`fit_ai_window`]. `detail` is the untranslated diagnostic
/// for the log.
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
    let builder =
        WebviewWindowBuilder::new(app, AI_WINDOW_LABEL, WebviewUrl::App("index.html".into()))
            .title(INITIAL_TITLE)
            .inner_size(INITIAL_INNER_SIZE.width, INITIAL_INNER_SIZE.height)
            .min_inner_size(MIN_INNER_SIZE.width, MIN_INNER_SIZE.height)
            .resizable(true)
            .maximizable(false)
            // The page shows the window after its first fit.
            .visible(false)
            // The page takes no file drops, as the page of the Settings window takes none.
            .disable_drag_drop_handler()
            // The fallback when the main window cannot be measured. `place_by_main_window` moves
            // the window before it shows.
            .center();
    // The default style extends the content view below the title bar, so the inner size counts the
    // title bar and the web view is lower than the height that a fit asks for. This style keeps the
    // title bar of the system above the content view, so the inner size is the size of the web view.
    #[cfg(target_os = "macos")]
    let builder = builder.title_bar_style(tauri::TitleBarStyle::Transparent);
    let window = builder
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

/// Gives the web view of the AI window that calls it the height of its content, in logical pixels
/// (ADR 120). It answers true when the window has that height, or the nearest height that the work
/// area and [`MIN_INNER_SIZE`] permit. It answers false when the window kept its height: for another
/// window, for a height that is not a positive number, and for a window that is minimized or in full
/// screen.
///
/// The page can choose only the height. The window keeps its width and its top edge, and it moves
/// only when its frame would leave the work area, also when its height is already right. It takes no
/// focus. The command is `async` because it waits for the event loop.
#[tauri::command]
pub async fn fit_ai_window(window: WebviewWindow, height: f64) -> Result<bool, AiWindowError> {
    if !is_ai_window(window.label()) || !is_fit_height(height) {
        return Ok(false);
    }
    fit(&window, height)
        .await
        .map_err(|error| AiWindowError::unavailable(error.to_string()))
}

/// True for a height that a page can have. The work area limits a large one ([`fitted_frame`]).
fn is_fit_height(height: f64) -> bool {
    height.is_finite() && height > 0.0
}

async fn fit<R: Runtime>(window: &WebviewWindow<R>, height: f64) -> tauri::Result<bool> {
    // The frame of a minimized window is not its frame on the screen.
    if window.is_minimized()? || window.is_fullscreen()? {
        return Ok(false);
    }
    // A system can report no monitor for a window that is still hidden. The window opens on the
    // monitor of the main window.
    let monitor = match window.current_monitor()? {
        Some(monitor) => Some(monitor),
        None => match window
            .app_handle()
            .get_webview_window(crate::MAIN_WINDOW_LABEL)
        {
            Some(main) => main.current_monitor()?,
            None => None,
        },
    };
    let Some(monitor) = monitor else {
        return Ok(false);
    };
    let scale = window.scale_factor()?;
    let position = window.outer_position()?;
    let inner = window.inner_size()?;
    let area = monitor.work_area();
    let frame = VerticalFrame {
        top: position.y,
        outer_height: window.outer_size()?.height,
        inner_height: inner.height,
    };
    let fitted = fitted_frame(
        frame,
        physical_height(height, scale),
        physical_height(MIN_INNER_SIZE.height, scale),
        area_in_window_pixels(
            PixelRect {
                x: area.position.x,
                y: area.position.y,
                width: area.size.width,
                height: area.size.height,
            },
            monitor.scale_factor(),
            scale,
        ),
    );
    let change = frame_change(frame, fitted);
    if change.size {
        window.set_size(PhysicalSize::new(inner.width, fitted.inner_height))?;
    }
    if change.position {
        // The new size can bring the window onto a monitor of another scale. The numbers have the
        // scale from before it.
        window.set_position(platform_position(position.x, fitted.top, scale))?;
    }
    if !change.size {
        return Ok(true);
    }
    // The next fit measures the window, so it must not start before the end of this one. A system
    // can round the height by one pixel.
    let deadline = Instant::now() + FIT_WAIT;
    while window.inner_size()?.height.abs_diff(fitted.inner_height) > 1 {
        if Instant::now() >= deadline {
            return Ok(false);
        }
        tokio::time::sleep(FIT_POLL_INTERVAL).await;
    }
    Ok(true)
}

/// The parts of the frame that a fit sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FrameChange {
    size: bool,
    position: bool,
}

/// What a fit sets to bring the window from `frame` to `fitted`. The two are independent: a window
/// that already has its height can still be partly outside the work area, because the user moved it.
///
/// On macOS, the origin of a window is its bottom left corner, so a change of the height can move
/// the top edge. A new size sets the position again there, also when it is the old one.
fn frame_change(frame: VerticalFrame, fitted: VerticalFrame) -> FrameChange {
    let size = fitted.inner_height != frame.inner_height;
    FrameChange {
        size,
        position: fitted.top != frame.top || (size && cfg!(target_os = "macos")),
    }
}

/// A height in pixels of the window. It rounds up, so no part of the content is cut.
fn physical_height(height: f64, scale: f64) -> u32 {
    (height * scale).ceil() as u32
}

/// Converts a work area from pixels of its monitor to the pixels that the position of the window
/// uses. Windows has one space of pixels for every monitor. macOS has one space of points, and tao
/// converts the points of a window with the scale of that window
/// (`page_window::platform_position`).
fn area_in_window_pixels(area: PixelRect, monitor_scale: f64, window_scale: f64) -> PixelRect {
    if !cfg!(target_os = "macos") || monitor_scale == window_scale {
        return area;
    }
    let factor = window_scale / monitor_scale;
    PixelRect {
        x: (f64::from(area.x) * factor).round() as i32,
        y: (f64::from(area.y) * factor).round() as i32,
        width: (f64::from(area.width) * factor).round() as u32,
        height: (f64::from(area.height) * factor).round() as u32,
    }
}

/// The vertical part of the frame of the window, in its pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct VerticalFrame {
    top: i32,
    /// The height with the title bar and the borders.
    outer_height: u32,
    /// The height of the web view.
    inner_height: u32,
}

/// The frame for a web view of the height `wanted`. The outer frame stays inside `area`, so the
/// title bar and the borders count. The web view is never lower than `lowest`, which is also the
/// smallest height that the system permits.
///
/// The top edge stays in its place. It moves as little as possible when the window would leave
/// `area`. A window higher than `area` starts at its top, so the title bar stays on the screen.
fn fitted_frame(frame: VerticalFrame, wanted: u32, lowest: u32, area: PixelRect) -> VerticalFrame {
    let decoration = frame.outer_height.saturating_sub(frame.inner_height);
    let inner_height = wanted
        .min(area.height.saturating_sub(decoration))
        .max(lowest);
    let outer_height = inner_height.saturating_add(decoration);
    // The arithmetic is on `i64`, so no sum of an `i32` and a `u32` can overflow.
    let area_top = i64::from(area.y);
    let lowest_top = (area_top + i64::from(area.height) - i64::from(outer_height)).max(area_top);
    let top = i64::from(frame.top).clamp(area_top, lowest_top);
    VerticalFrame {
        top: i32::try_from(top).unwrap_or(area.y),
        outer_height,
        inner_height,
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

    /// A monitor of 1920 by 1080 with a menu bar of 25.
    const AREA: PixelRect = PixelRect {
        x: 0,
        y: 25,
        width: 1920,
        height: 1055,
    };

    const LOWEST: u32 = 300;

    /// A frame with a title bar of 28.
    fn frame(top: i32, inner_height: u32) -> VerticalFrame {
        VerticalFrame {
            top,
            outer_height: inner_height + 28,
            inner_height,
        }
    }

    #[test]
    fn the_window_grows_and_shrinks_below_a_top_edge_that_stays() {
        let opened = frame(200, 592);
        let compact = fitted_frame(opened, 410, LOWEST, AREA);
        assert_eq!(compact, frame(200, 410));
        let expanded = fitted_frame(compact, 720, LOWEST, AREA);
        assert_eq!(expanded, frame(200, 720));
        assert_eq!(fitted_frame(expanded, 410, LOWEST, AREA), compact);
    }

    #[test]
    fn a_low_window_moves_up_just_enough() {
        // The bottom edge of the outer frame ends at the bottom edge of the work area.
        let fitted = fitted_frame(frame(600, 410), 720, LOWEST, AREA);
        assert_eq!(fitted, frame(25 + 1055 - 748, 720));
        // The same height again moves nothing.
        assert_eq!(fitted_frame(fitted, 720, LOWEST, AREA), fitted);
        // A window that just fits keeps its top edge.
        assert_eq!(
            fitted_frame(frame(332, 410), 720, LOWEST, AREA),
            frame(332, 720)
        );
    }

    #[test]
    fn content_higher_than_the_work_area_gets_all_of_it() {
        let fitted = fitted_frame(frame(200, 410), 5000, LOWEST, AREA);
        assert_eq!(fitted, frame(25, 1055 - 28));
        assert_eq!(fitted_frame(fitted, 5001, LOWEST, AREA), fitted);
    }

    #[test]
    fn a_capped_window_that_was_moved_off_the_work_area_only_moves_back() {
        let capped = fitted_frame(frame(200, 410), 2000, LOWEST, AREA);
        // The user moves the window down, and then its content grows again.
        let moved = VerticalFrame { top: 400, ..capped };
        let fitted = fitted_frame(moved, 5000, LOWEST, AREA);
        assert_eq!(fitted, capped);
        assert_eq!(
            frame_change(moved, fitted),
            FrameChange {
                size: false,
                position: true,
            }
        );
    }

    #[test]
    fn a_fit_sets_only_what_changes() {
        let unchanged = FrameChange {
            size: false,
            position: false,
        };
        // The window has its height already, inside the work area and at its edge.
        for kept in [frame(200, 410), frame(25, 1055 - 28)] {
            let fitted = fitted_frame(kept, kept.inner_height, LOWEST, AREA);
            assert_eq!(frame_change(kept, fitted), unchanged);
        }
        // A new height below the same top edge sets the position again only on macOS.
        let opened = frame(200, 410);
        assert_eq!(
            frame_change(opened, fitted_frame(opened, 720, LOWEST, AREA)),
            FrameChange {
                size: true,
                position: cfg!(target_os = "macos"),
            }
        );
        // A low window grows and moves up on each system.
        let low = frame(600, 410);
        assert_eq!(
            frame_change(low, fitted_frame(low, 720, LOWEST, AREA)),
            FrameChange {
                size: true,
                position: true,
            }
        );
    }

    #[test]
    fn the_window_keeps_its_smallest_height() {
        assert_eq!(
            fitted_frame(frame(200, 410), 80, LOWEST, AREA),
            frame(200, LOWEST)
        );
        // The work area is too low for it. The title bar stays on the screen.
        let area = PixelRect {
            height: 200,
            ..AREA
        };
        assert_eq!(
            fitted_frame(frame(100, 410), 720, LOWEST, area),
            frame(25, LOWEST)
        );
    }

    #[test]
    fn a_work_area_above_the_primary_monitor_is_respected() {
        let area = PixelRect {
            x: -2560,
            y: -1440,
            width: 2560,
            height: 1400,
        };
        assert_eq!(
            fitted_frame(frame(-1000, 410), 720, LOWEST, area),
            frame(-1000, 720)
        );
        assert_eq!(
            fitted_frame(frame(-500, 410), 720, LOWEST, area),
            frame(-1440 + 1400 - 748, 720)
        );
    }

    #[test]
    fn extreme_frames_do_not_overflow() {
        let area = PixelRect {
            x: 0,
            y: i32::MIN,
            width: 10,
            height: u32::MAX,
        };
        let highest = VerticalFrame {
            top: i32::MAX,
            outer_height: u32::MAX,
            inner_height: 0,
        };
        assert_eq!(
            fitted_frame(highest, u32::MAX, LOWEST, area),
            VerticalFrame {
                top: i32::MIN,
                outer_height: u32::MAX,
                inner_height: LOWEST,
            }
        );
    }

    #[test]
    fn a_height_becomes_pixels_with_no_cut() {
        assert_eq!(physical_height(410.0, 1.0), 410);
        assert_eq!(physical_height(410.0, 2.0), 820);
        // 512.5 pixels.
        assert_eq!(physical_height(410.0, 1.25), 513);
        assert_eq!(physical_height(f64::MAX, 2.0), u32::MAX);
    }

    #[test]
    fn a_fit_takes_only_a_positive_number() {
        assert!(is_fit_height(410.0));
        for height in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert!(!is_fit_height(height), "{height}");
        }
    }

    #[test]
    fn a_work_area_of_another_scale_is_converted_only_on_macos() {
        assert_eq!(area_in_window_pixels(AREA, 2.0, 2.0), AREA);
        let area = PixelRect {
            x: -200,
            y: -100,
            width: 1000,
            height: 800,
        };
        let expected = if cfg!(target_os = "macos") {
            PixelRect {
                x: -400,
                y: -200,
                width: 2000,
                height: 1600,
            }
        } else {
            area
        };
        assert_eq!(area_in_window_pixels(area, 1.0, 2.0), expected);
    }

    #[test]
    fn only_the_ai_window_may_close_or_fit_itself() {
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
