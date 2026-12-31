//! What the windows that Rust builds on request share: the Settings window (`settings_window`,
//! ADR 038), the subtitle window (`subtitles_window`, ADR 091) and the AI window (`ai_window`).
//!
//! Each of them loads the page of the main window and starts hidden. The Settings window and the AI
//! window have no parent. The subtitle window has none on macOS, and on Windows the main window owns
//! it (ADR 092). This module holds three parts of such a window:
//!
//! - The step of an opening that finds the window open ([`usable_window`], [`bring_forward`]).
//! - The fallback that shows a window whose page did not show it ([`start_reveal_fallback`]).
//! - The place of a new window by the main window ([`place_by_main_window`]), with one rule for
//!   each window: [`centred_position`] and [`beside_position`].

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager, PhysicalPosition, Position, Runtime, WebviewWindow};

/// How long an opening waits for the end of a window whose destroy is under way. The destroy needs
/// one or two turns of the event loop.
const CLOSE_WAIT: Duration = Duration::from_secs(1);

/// How often the opening looks at that window.
const CLOSE_POLL_INTERVAL: Duration = Duration::from_millis(10);

/// The open window with this label, or `None` when no window is open or when its destroy is under
/// way. It must not run on the main thread, because it can wait for the event loop.
///
/// Tauri keeps the label of a destroyed window until the event of the destroy arrives, and a build
/// with that label fails until then. A read of a destroyed window fails too, because the event loop
/// takes the read after the destroy. So this waits while the label is there and the read fails, for
/// [`CLOSE_WAIT`] at most. After that, the build gives the error of Tauri.
pub(super) fn usable_window<R: Runtime>(
    app: &AppHandle<R>,
    label: &str,
) -> Option<WebviewWindow<R>> {
    let deadline = Instant::now() + CLOSE_WAIT;
    loop {
        let window = app.get_webview_window(label)?;
        if window.is_minimized().is_ok() {
            return Some(window);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(CLOSE_POLL_INTERVAL);
    }
}

/// What an opening does to a window that already exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExistingWindowStep {
    /// The window is minimized: restore it and give it the focus.
    Restore,
    /// The window shows: give it the focus.
    Raise,
    /// The window is still hidden, because its page has not rendered yet. The first render
    /// shows it and gives it the focus, and a show now would show a blank web view.
    ///
    /// On Windows, a window that the main window owns is also hidden while the main window is
    /// minimized. Windows shows it again with the main window, so there is nothing to do then.
    LeaveToPage,
}

/// The step for a window in this state. A minimized window counts first, because macOS reports
/// a minimized window as not visible.
fn step_for_existing_window(minimized: bool, visible: bool) -> ExistingWindowStep {
    if minimized {
        ExistingWindowStep::Restore
    } else if visible {
        ExistingWindowStep::Raise
    } else {
        ExistingWindowStep::LeaveToPage
    }
}

/// Brings a window that exists forward, by [`step_for_existing_window`].
///
/// Each step is best effort. A window that does not come forward is still open, and the user can
/// find it in the Window menu, in the task bar, or above the main window that owns it. A state that
/// cannot be read counts as a window that shows.
pub(super) fn bring_forward<R: Runtime>(window: &WebviewWindow<R>) {
    match step_for_existing_window(
        window.is_minimized().unwrap_or(false),
        window.is_visible().unwrap_or(true),
    ) {
        ExistingWindowStep::Restore => {
            let _ = window.unminimize();
            let _ = window.set_focus();
        }
        ExistingWindowStep::Raise => {
            let _ = window.set_focus();
        }
        ExistingWindowStep::LeaveToPage => {}
    }
}

/// Numbers the windows that the openings of one label built, so a reveal fallback acts only on
/// the window that it was started for.
#[derive(Debug, Default)]
pub(super) struct BuildCounter(Arc<AtomicU64>);

impl BuildCounter {
    /// Counts one more window. An opening takes the number before the build, so the fallback of
    /// an earlier window that ends while this one is built already sees a newer number and leaves
    /// this window alone.
    pub(super) fn next(&self) -> Build {
        Build {
            number: self.0.fetch_add(1, Ordering::SeqCst) + 1,
            newest: Arc::clone(&self.0),
        }
    }
}

/// The number of one built window.
#[derive(Debug)]
pub(super) struct Build {
    number: u64,
    newest: Arc<AtomicU64>,
}

impl Build {
    /// True while no later window with the same label was built.
    fn is_current(&self) -> bool {
        self.newest.load(Ordering::SeqCst) == self.number
    }
}

/// How long a new window may stay hidden before Rust shows it. The page shows the window after
/// its first render, which takes a fraction of a second. A page that never renders, for example
/// after a script error, would otherwise leave a hidden window for good, and every later opening
/// would find it and do nothing.
const REVEAL_FALLBACK_DELAY: Duration = Duration::from_secs(5);

/// How often the fallback looks at a window that is hidden while its owner is minimized
/// ([`FallbackStep::Wait`]).
const OWNER_POLL_INTERVAL: Duration = Duration::from_secs(1);

/// What the fallback does with the window after [`REVEAL_FALLBACK_DELAY`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FallbackStep {
    /// There is nothing to do: the page showed the window, the user minimized it, or a later
    /// window has its label.
    Leave,
    /// Look again later. Windows hides an owned window while its owner is minimized, and shows it
    /// again with the owner only when it was shown before. So the fallback cannot know yet whether
    /// the page showed the window. A show now would do nothing for a window that the page showed,
    /// and the focus would go to a window that nobody can see.
    Wait,
    /// The window is still hidden, so the page did not show it: show it.
    Reveal,
}

/// The step of the fallback for a window in this state. `is_current` is false when a later window
/// with the same label was built. `owner_minimized` is true while the window has an owner and that
/// owner is minimized.
fn fallback_step(
    is_current: bool,
    visible: bool,
    minimized: bool,
    owner_minimized: bool,
) -> FallbackStep {
    if !is_current || visible || minimized {
        FallbackStep::Leave
    } else if owner_minimized {
        FallbackStep::Wait
    } else {
        FallbackStep::Reveal
    }
}

/// Shows the new window with this label after [`REVEAL_FALLBACK_DELAY`] if its page did not show
/// it. `may_show` runs just before the show and answers false when the window must stay hidden. It
/// gets the window that the fallback found, because the label can belong to a later window by then.
/// It does not run when the fallback has nothing to do.
///
/// `owned_by_main` is true for a window that the main window owns, as the subtitle window on
/// Windows (ADR 092). The fallback of such a window decides only while the main window is not
/// minimized ([`FallbackStep::Wait`]).
///
/// The fallback runs on a thread of its own, because it only waits and then makes a few window
/// calls.
pub(super) fn start_reveal_fallback<R: Runtime>(
    app: &AppHandle<R>,
    label: &'static str,
    owned_by_main: bool,
    build: Build,
    may_show: impl FnOnce(&AppHandle<R>, &WebviewWindow<R>) -> bool + Send + 'static,
) {
    let app = app.clone();
    let spawned = std::thread::Builder::new()
        .name(format!("{label}-window-reveal"))
        .spawn(move || {
            std::thread::sleep(REVEAL_FALLBACK_DELAY);
            let window = loop {
                let Some(window) = app.get_webview_window(label) else {
                    return;
                };
                let visible = window.is_visible().unwrap_or(true);
                let minimized = window.is_minimized().unwrap_or(false);
                // The read of the owner comes last. When the user minimizes the main window
                // between the reads, the window was read as it was before, or the owner is read as
                // minimized. So a window that went away with its owner never gets the focus.
                let owner_minimized = owned_by_main
                    && app
                        .get_webview_window(crate::MAIN_WINDOW_LABEL)
                        .is_some_and(|main| main.is_minimized().unwrap_or(false));
                match fallback_step(build.is_current(), visible, minimized, owner_minimized) {
                    FallbackStep::Leave => return,
                    FallbackStep::Wait => std::thread::sleep(OWNER_POLL_INTERVAL),
                    FallbackStep::Reveal => break window,
                }
            };
            if may_show(&app, &window) {
                eprintln!("{label} window: the page did not show the window; showing it");
                let _ = window.show();
                let _ = window.set_focus();
            }
        });
    if let Err(error) = spawned {
        eprintln!("{label} window: the reveal fallback did not start: {error}");
    }
}

/// The rule of a place: the top left corner of a new window of this size, from the frame of the
/// main window (the first argument) and the work area of its monitor (the third).
pub(super) type PlacementRule = fn(PixelRect, PixelSize, PixelRect) -> (i32, i32);

/// Moves a new window to the place that `rule` gives, on the monitor of the main window. It
/// leaves the window where the builder put it when the main window is missing or minimized, or
/// when a measurement fails.
pub(super) fn place_by_main_window<R: Runtime>(
    app: &AppHandle<R>,
    window: &WebviewWindow<R>,
    rule: PlacementRule,
) {
    let Some(main) = app.get_webview_window(crate::MAIN_WINDOW_LABEL) else {
        return;
    };
    if main.is_minimized().unwrap_or(true) {
        return;
    }
    let label = window.label();
    let placement = match measure_placement(&main, window) {
        Ok(Some(placement)) => placement,
        Ok(None) => return,
        Err(error) => {
            eprintln!("{label} window: the main window was not measured: {error}");
            return;
        }
    };
    let (x, y) = rule(placement.owner, placement.size, placement.work_area);
    if let Err(error) = window.set_position(platform_position(x, y, placement.monitor_scale)) {
        eprintln!("{label} window: the window was not moved: {error}");
    }
}

/// The height of the work area of the monitor of the main window, in logical pixels, or `None`
/// when the system does not give it.
pub(super) fn work_area_height<R: Runtime>(app: &AppHandle<R>) -> Option<f64> {
    let main = app.get_webview_window(crate::MAIN_WINDOW_LABEL)?;
    let monitor = main.current_monitor().ok()??;
    let size = monitor.work_area().size;
    Some(size.to_logical::<f64>(monitor.scale_factor()).height)
}

/// What a [`PlacementRule`] needs, in pixels of the monitor of the main window.
struct Placement {
    owner: PixelRect,
    size: PixelSize,
    work_area: PixelRect,
    monitor_scale: f64,
}

/// Measures the main window, its monitor, and the new window. Returns `None` when the main
/// window is on no monitor that the system reports.
fn measure_placement<R: Runtime>(
    main: &WebviewWindow<R>,
    window: &WebviewWindow<R>,
) -> tauri::Result<Option<Placement>> {
    let Some(monitor) = main.current_monitor()? else {
        return Ok(None);
    };
    let monitor_scale = monitor.scale_factor();
    let owner_position = main.outer_position()?;
    let owner_size = main.outer_size()?;
    // The new window can be on another monitor than the main window, with another scale. Its
    // size in pixels of the monitor of the main window is the size that it will have there.
    let size = window
        .outer_size()?
        .to_logical::<f64>(window.scale_factor()?)
        .to_physical::<u32>(monitor_scale);
    let work_area = monitor.work_area();
    Ok(Some(Placement {
        owner: PixelRect {
            x: owner_position.x,
            y: owner_position.y,
            width: owner_size.width,
            height: owner_size.height,
        },
        size: PixelSize {
            width: size.width,
            height: size.height,
        },
        work_area: PixelRect {
            x: work_area.position.x,
            y: work_area.position.y,
            width: work_area.size.width,
            height: work_area.size.height,
        },
        monitor_scale,
    }))
}

/// Converts a position in pixels of the monitor of the main window into the position that
/// this platform places correctly.
///
/// Windows places a window in one space of pixels for every monitor, so the pixels go as they
/// are. macOS places it in one space of points, and tao converts a position in pixels with the
/// scale of the window that it moves, which can differ from the scale of the monitor that the
/// numbers came from. The position therefore goes as points, converted with that monitor's
/// scale.
pub(super) fn platform_position(x: i32, y: i32, monitor_scale: f64) -> Position {
    let position = PhysicalPosition::new(x, y);
    if cfg!(target_os = "macos") {
        Position::Logical(position.to_logical(monitor_scale))
    } else {
        Position::Physical(position)
    }
}

/// A rectangle in pixels of one monitor: a window frame or a work area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PixelRect {
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) width: u32,
    pub(super) height: u32,
}

/// A size in pixels of one monitor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PixelSize {
    pub(super) width: u32,
    pub(super) height: u32,
}

/// The start of a window of `length` on one axis: `wanted`, moved as little as possible to stay
/// inside the work area. A window longer than the work area starts at the start of the work area,
/// so its title bar stays on the screen.
///
/// The arithmetic is on `i64`, so no sum of an `i32` and a `u32` can overflow.
fn inside_work_area(wanted: i64, length: u32, area_start: i32, area_length: u32) -> i32 {
    let lowest = i64::from(area_start);
    let highest = lowest + i64::from(area_length) - i64::from(length);
    let placed = if highest < lowest {
        lowest
    } else {
        wanted.clamp(lowest, highest)
    };
    // The result is not below the start of the work area, which came from an i32. It can be
    // above the largest i32 only for a work area that no system reports.
    i32::try_from(placed).unwrap_or(area_start)
}

/// The top left corner of a window of `size` that is centred on `owner`, moved as little as
/// possible to stay inside `work_area` ([`inside_work_area`]).
pub(super) fn centred_position(
    owner: PixelRect,
    size: PixelSize,
    work_area: PixelRect,
) -> (i32, i32) {
    let centred = |owner_start: i32, owner_length: u32, length: u32| -> i64 {
        i64::from(owner_start) + (i64::from(owner_length) - i64::from(length)) / 2
    };
    (
        inside_work_area(
            centred(owner.x, owner.width, size.width),
            size.width,
            work_area.x,
            work_area.width,
        ),
        inside_work_area(
            centred(owner.y, owner.height, size.height),
            size.height,
            work_area.y,
            work_area.height,
        ),
    )
}

/// The top left corner of a window of `size` at the right side of `owner`: its left edge touches
/// the right edge of `owner`, and the two top edges are on one line. The window then moves as
/// little as possible to stay inside `work_area` ([`inside_work_area`]). So it covers the right
/// part of `owner` when the space at the right of `owner` is too narrow for it.
pub(super) fn beside_position(
    owner: PixelRect,
    size: PixelSize,
    work_area: PixelRect,
) -> (i32, i32) {
    (
        inside_work_area(
            i64::from(owner.x) + i64::from(owner.width),
            size.width,
            work_area.x,
            work_area.width,
        ),
        inside_work_area(
            i64::from(owner.y),
            size.height,
            work_area.y,
            work_area.height,
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK_AREA: PixelRect = PixelRect {
        x: 0,
        y: 25,
        width: 1920,
        height: 1055,
    };

    const SETTINGS_SIZE: PixelSize = PixelSize {
        width: 760,
        height: 668,
    };

    /// The frame of the subtitle window: 400 by 640, with a title bar of 28.
    const SUBTITLES_SIZE: PixelSize = PixelSize {
        width: 400,
        height: 668,
    };

    #[test]
    fn an_opening_restores_a_minimized_window_and_raises_a_shown_one() {
        assert_eq!(
            step_for_existing_window(true, false),
            ExistingWindowStep::Restore
        );
        assert_eq!(
            step_for_existing_window(true, true),
            ExistingWindowStep::Restore
        );
        assert_eq!(
            step_for_existing_window(false, true),
            ExistingWindowStep::Raise
        );
    }

    #[test]
    fn an_opening_leaves_a_window_whose_page_has_not_rendered_to_that_page() {
        // A show now would show a blank web view. The first render shows and focuses it.
        assert_eq!(
            step_for_existing_window(false, false),
            ExistingWindowStep::LeaveToPage
        );
    }

    #[test]
    fn the_fallback_shows_only_a_window_that_is_still_hidden() {
        assert_eq!(
            fallback_step(true, false, false, false),
            FallbackStep::Reveal
        );
        // The page showed it, or the user minimized it.
        assert_eq!(fallback_step(true, true, false, false), FallbackStep::Leave);
        assert_eq!(fallback_step(true, false, true, false), FallbackStep::Leave);
    }

    #[test]
    fn the_fallback_waits_while_the_owner_of_a_hidden_window_is_minimized() {
        // Windows hides an owned window with its owner, also a window that the page showed.
        assert_eq!(fallback_step(true, false, false, true), FallbackStep::Wait);
        // The owner is back and the window with it: the page showed the window.
        assert_eq!(fallback_step(true, true, false, false), FallbackStep::Leave);
        // The owner is back and the window is still hidden: the page did not show it.
        assert_eq!(
            fallback_step(true, false, false, false),
            FallbackStep::Reveal
        );
        // The wait ends when a later window has the label, or when the window shows on its own.
        assert_eq!(
            fallback_step(false, false, false, true),
            FallbackStep::Leave
        );
        assert_eq!(fallback_step(true, true, false, true), FallbackStep::Leave);
    }

    #[test]
    fn the_fallback_leaves_a_later_window_alone() {
        // The window was closed and opened again within the delay. The new window has a
        // fallback of its own.
        let builds = BuildCounter::default();
        let first = builds.next();
        assert!(first.is_current());
        let second = builds.next();
        assert!(!first.is_current());
        assert!(second.is_current());
        assert_eq!(
            fallback_step(first.is_current(), false, false, false),
            FallbackStep::Leave
        );
    }

    #[test]
    fn each_label_counts_its_own_windows() {
        let settings = BuildCounter::default();
        let subtitles = BuildCounter::default();
        let build = settings.next();
        subtitles.next();
        subtitles.next();
        assert!(build.is_current());
    }

    #[test]
    fn the_window_centres_on_the_main_window() {
        let owner = PixelRect {
            x: 200,
            y: 100,
            width: 1440,
            height: 900,
        };
        // (1440 - 760) / 2 = 340, and (900 - 668) / 2 = 116.
        assert_eq!(
            centred_position(owner, SETTINGS_SIZE, WORK_AREA),
            (540, 216)
        );
    }

    #[test]
    fn a_window_that_would_leave_the_work_area_moves_back_inside_it() {
        // The main window hangs over the right and the bottom edges.
        let owner = PixelRect {
            x: 1500,
            y: 800,
            width: 1440,
            height: 900,
        };
        assert_eq!(
            centred_position(owner, SETTINGS_SIZE, WORK_AREA),
            (1920 - 760, 25 + 1055 - 668)
        );

        // The main window hangs over the left edge and above the work area, for example
        // under the macOS menu bar.
        let owner = PixelRect {
            x: -1300,
            y: -500,
            width: 1440,
            height: 900,
        };
        assert_eq!(centred_position(owner, SETTINGS_SIZE, WORK_AREA), (0, 25));
    }

    #[test]
    fn a_small_main_window_still_gets_the_centred_settings_window() {
        // The settings window is larger than the main window, so it centres around it.
        let owner = PixelRect {
            x: 600,
            y: 300,
            width: 400,
            height: 300,
        };
        assert_eq!(
            centred_position(owner, SETTINGS_SIZE, WORK_AREA),
            (600 - 180, 300 - 184)
        );
    }

    #[test]
    fn a_window_larger_than_the_work_area_keeps_its_top_left_corner_inside() {
        let owner = PixelRect {
            x: 0,
            y: 0,
            width: 800,
            height: 600,
        };
        let work_area = PixelRect {
            x: 1920,
            y: 0,
            width: 700,
            height: 500,
        };
        assert_eq!(centred_position(owner, SETTINGS_SIZE, work_area), (1920, 0));
        // The subtitle window is only too high for it.
        assert_eq!(beside_position(owner, SUBTITLES_SIZE, work_area), (1920, 0));
    }

    #[test]
    fn a_work_area_on_a_monitor_left_of_the_primary_one_is_respected() {
        // A monitor at negative coordinates, as Windows places a monitor left of the primary.
        let work_area = PixelRect {
            x: -2560,
            y: 0,
            width: 2560,
            height: 1400,
        };
        let owner = PixelRect {
            x: -2400,
            y: 100,
            width: 1440,
            height: 900,
        };
        assert_eq!(
            centred_position(owner, SETTINGS_SIZE, work_area),
            (-2060, 216)
        );
        // The space at the right of the main window is 960 wide.
        assert_eq!(
            beside_position(owner, SUBTITLES_SIZE, work_area),
            (-960, 100)
        );

        // The main window hangs over the left edge of that monitor.
        let owner = PixelRect { x: -3000, ..owner };
        assert_eq!(
            centred_position(owner, SETTINGS_SIZE, work_area),
            (-2560, 216)
        );
    }

    #[test]
    fn the_window_opens_at_the_right_side_of_the_main_window() {
        let owner = PixelRect {
            x: 100,
            y: 60,
            width: 1242,
            height: 960,
        };
        assert_eq!(
            beside_position(owner, SUBTITLES_SIZE, WORK_AREA),
            (1342, 60)
        );
    }

    #[test]
    fn a_window_with_no_room_at_the_right_side_covers_the_right_part_of_the_main_window() {
        // 1512 by 982 points, less a menu bar of 33. The main window is centred in it, so 135
        // points stay at its right side.
        let work_area = PixelRect {
            x: 0,
            y: 33,
            width: 1512,
            height: 949,
        };
        let owner = PixelRect {
            x: 135,
            y: 33,
            width: 1242,
            height: 949,
        };
        assert_eq!(
            beside_position(owner, SUBTITLES_SIZE, work_area),
            (1512 - 400, 33)
        );
        // A main window that fills the screen, as in full screen: its top is above the work area.
        let owner = PixelRect {
            x: 0,
            y: 0,
            width: 1512,
            height: 982,
        };
        assert_eq!(
            beside_position(owner, SUBTITLES_SIZE, work_area),
            (1512 - 400, 33)
        );
    }

    #[test]
    fn a_window_beside_a_low_main_window_moves_up_into_the_work_area() {
        let owner = PixelRect {
            x: 100,
            y: 700,
            width: 1242,
            height: 960,
        };
        assert_eq!(
            beside_position(owner, SUBTITLES_SIZE, WORK_AREA),
            (1342, 25 + 1055 - 668)
        );
    }

    #[test]
    fn extreme_values_do_not_overflow() {
        let owner = PixelRect {
            x: i32::MAX,
            y: i32::MIN,
            width: u32::MAX,
            height: u32::MAX,
        };
        let work_area = PixelRect {
            x: i32::MAX - 100,
            y: i32::MIN,
            width: u32::MAX,
            height: 10,
        };
        for rule in [centred_position, beside_position] {
            let (x, y) = rule(owner, SETTINGS_SIZE, work_area);
            assert!(x >= i32::MAX - 100);
            assert_eq!(y, i32::MIN);
        }
    }

    #[test]
    fn a_position_goes_to_macos_as_points_and_to_windows_as_pixels() {
        let position = platform_position(1000, 500, 2.0);
        if cfg!(target_os = "macos") {
            assert_eq!(
                position,
                Position::Logical(tauri::LogicalPosition::new(500.0, 250.0))
            );
        } else {
            assert_eq!(
                position,
                Position::Physical(PhysicalPosition::new(1000, 500))
            );
        }
    }
}
