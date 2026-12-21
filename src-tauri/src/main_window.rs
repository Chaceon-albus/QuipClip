//! The main window: its build at start, and its size at start (ADR 081).
//!
//! No configuration file lets Tauri build the main window. Each one marks it
//! `"create": false`, and [`create`] builds it in the setup hook from that configuration, with
//! two values that a configuration file cannot hold:
//!
//! - The size that fits the screen ([`startup_size`]).
//! - On macOS, the position of the window buttons that `traffic_lights` measures (ADR 020).
//!
//! # The size at start
//!
//! The shell of the frontend is one column: the title bar, the preview, the transport bar, the
//! timeline area and the status bar. Every part except the preview has a fixed height, so the
//! preview area takes the height that those parts leave. In a window that is wide and not
//! high, the preview area is much wider than 16:9, and a 16:9 picture shows with a wide empty
//! band at each side.
//!
//! The size of this module makes the content box of the preview frame 16:9, in whole logical
//! pixels. A 16:9 picture then fills the preview area, and only the padding of the preview
//! pane shows around it. The frame of the empty state is also 16:9, so it fills the area too.
//! At a scale that is not a whole number, such as 1.25, the system rounds the window to whole
//! physical pixels, and a band of less than one pixel can stay on one axis.
//!
//! For a picture of `16 × unit` by `9 × unit` logical pixels, the window is
//! `16 × unit + OUTSIDE_WIDTH` wide and `9 × unit + OUTSIDE_HEIGHT` high ([`fitted_size`]).
//! [`startup_size`] takes the smallest unit whose window shows the whole transport bar with
//! Play in the middle ([`TRANSPORT_BAR_FULL_WIDTH`], ADR 082, ADR 084). That size is the same
//! on each screen that holds it.
//!
//! # The numbers of the frontend
//!
//! The constants below repeat sizes of the frontend, in CSS pixels. A CSS pixel of the web
//! view is a logical pixel of the window. `src/components/layout/startupWindowSize.test.ts`
//! reads this file and compares each constant with its source, so a change to one side only
//! makes that test fail.
//!
//! The timeline height is a preference that the user changes with the splitter, and it lives
//! in the storage of the web view, which Rust cannot read before the page loads. The size is
//! therefore exact for the default height only. With a taller timeline, the preview area is
//! less high, and the picture shows with a band at each side again.

use tauri::utils::config::WindowConfig;
use tauri::{App, LogicalSize, Manager, Runtime, WebviewWindowBuilder};

/// The height of the title bar: `h-10` in `TitleBar.tsx`, `TITLE_BAR_HEIGHT_PX` in
/// `titleBarLayout.ts`.
const TITLE_BAR_HEIGHT: f64 = 40.0;

/// The padding of the preview pane at each of its four sides: `p-3` in `PreviewPane.tsx`.
const PREVIEW_PADDING: f64 = 12.0;

/// The border of the preview frame at each of its four sides: half of `--preview-frame-edges`
/// in `globals.css`.
const PREVIEW_FRAME_BORDER: f64 = 1.0;

/// The height of the timecode row under the preview area: `pt-2` and `h-6` in
/// `PreviewPane.tsx`.
const TIMECODE_ROW_HEIGHT: f64 = 32.0;

/// The height of the transport bar: `h-[72px]` in `TransportBar.tsx`.
const TRANSPORT_BAR_HEIGHT: f64 = 72.0;

/// The height of the timeline area on a fresh install: `DEFAULT_TIMELINE_HEIGHT_PX` in
/// `timelineHeightPreference.ts`.
const DEFAULT_TIMELINE_HEIGHT: f64 = 180.0;

/// The height of the status bar: `h-7` in `StatusBar.tsx`.
const STATUS_BAR_HEIGHT: f64 = 28.0;

/// The width of the picture that the size at start fits, in units. With
/// [`PICTURE_HEIGHT_UNITS`] it gives 16:9, which is `DEFAULT_PREVIEW_ASPECT_RATIO` in
/// `previewAspectRatio.ts`.
const PICTURE_WIDTH_UNITS: f64 = 16.0;

/// The height of that picture, in units.
const PICTURE_HEIGHT_UNITS: f64 = 9.0;

/// The width of the window that is not picture: the padding of the preview pane and the border
/// of the frame, at the left and at the right. It is 26.
const OUTSIDE_WIDTH: f64 = 2.0 * (PREVIEW_PADDING + PREVIEW_FRAME_BORDER);

/// The height of the window that is not picture, at the default timeline height: every fixed
/// part of the column, and the padding and the border above and below the picture. It is 378.
const OUTSIDE_HEIGHT: f64 = TITLE_BAR_HEIGHT
    + 2.0 * (PREVIEW_PADDING + PREVIEW_FRAME_BORDER)
    + TIMECODE_ROW_HEIGHT
    + TRANSPORT_BAR_HEIGHT
    + DEFAULT_TIMELINE_HEIGHT
    + STATUS_BAR_HEIGHT;

/// The width of the window, in logical pixels, at which each control of the transport bar and
/// the duration of the segment (`SegmentDurationReadout.tsx`) stay inside their column of the
/// bar (ADR 082). The minimum width of the main window in each configuration file is this value
/// (ADR 084).
///
/// Play is alone in the centre column of the bar, and the two outer columns always have the same
/// width, so Play is in the middle at each width. The left column starts with the duration after
/// a Mark In (ADR 091), and it needs the most room. A measurement of each segment number from 1
/// to 99999 in a browser on macOS found the widest readout up to segment 9999: "Segment 2000
/// duration" in English. That readout needed a bar of 1235 pixels at the end of the right column
/// (ADR 084). In the left column, it needs a bar of 1228 pixels. The value stays 1235, which
/// leaves 3.5 pixels free in the left column. A number of five digits needs a bar of up to
/// 1243. The two columns give up the missing width in equal parts, so such a readout goes past
/// its column by up to 4 pixels at the minimum width, into the padding of 16 pixels at the start
/// of the bar, and it still shows in full. These widths are text widths, so no test can compare
/// this constant with a source. A change to the controls of the bar needs a new measurement.
const TRANSPORT_BAR_FULL_WIDTH: f64 = 1235.0;

/// Returns the size of the window whose preview frame holds a picture of `16 × unit` by
/// `9 × unit` logical pixels, with no band at any side.
fn fitted_size(unit: f64) -> LogicalSize<f64> {
    LogicalSize::new(
        PICTURE_WIDTH_UNITS * unit + OUTSIDE_WIDTH,
        PICTURE_HEIGHT_UNITS * unit + OUTSIDE_HEIGHT,
    )
}

/// Returns the smallest whole unit whose fitted size is not smaller than the given size. It is
/// at least 1.
fn smallest_unit_for(width: f64, height: f64) -> f64 {
    ((width - OUTSIDE_WIDTH) / PICTURE_WIDTH_UNITS)
        .max((height - OUTSIDE_HEIGHT) / PICTURE_HEIGHT_UNITS)
        .ceil()
        .max(1.0)
}

/// Returns the size of the main window at start, in logical pixels, or `None` when the work
/// area is not a size: an axis that is not finite or is less than one pixel.
///
/// The result is the fitted size ([`fitted_size`]) of the smallest unit whose window is not
/// narrower than [`TRANSPORT_BAR_FULL_WIDTH`] and not smaller than the minimum size. A larger
/// screen gets no larger window: the size at start is a size to begin with, and the user makes
/// the window larger when the work needs it.
///
/// Each axis of that size is cut to the work area and then raised to the minimum size. A
/// screen that holds the fitted size keeps it whole. A window with a cut height and the full
/// width shows the picture with a band at each side.
///
/// The width and the height of the result are whole numbers when those of the minimum size
/// are.
///
/// # Arguments
///
/// * `work_area` - The size of the screen less the areas that the system keeps, such as the
///   menu bar, the Dock and the task bar, in logical pixels.
/// * `minimum` - The minimum size of the window, in logical pixels. A value that is not a
///   positive finite number reads as no minimum on that axis.
pub(crate) fn startup_size(
    work_area: LogicalSize<f64>,
    minimum: LogicalSize<f64>,
) -> Option<LogicalSize<f64>> {
    let is_length = |value: f64| value.is_finite() && value > 0.0;
    // An axis below one pixel is no screen. It would also cut the window to nothing when the
    // configuration has no minimum size.
    let holds_a_pixel = |value: f64| value.is_finite() && value >= 1.0;
    if !holds_a_pixel(work_area.width) || !holds_a_pixel(work_area.height) {
        return None;
    }
    let minimum_width = if is_length(minimum.width) {
        minimum.width
    } else {
        0.0
    };
    let minimum_height = if is_length(minimum.height) {
        minimum.height
    } else {
        0.0
    };

    let fitted = fitted_size(smallest_unit_for(
        minimum_width.max(TRANSPORT_BAR_FULL_WIDTH),
        minimum_height,
    ));
    Some(LogicalSize::new(
        fitted.width.min(work_area.width.floor()).max(minimum_width),
        fitted
            .height
            .min(work_area.height.floor())
            .max(minimum_height),
    ))
}

/// Returns the minimum size of a window configuration, in logical pixels. An axis with no
/// configured minimum reads as 0.
fn minimum_size(config: &WindowConfig) -> LogicalSize<f64> {
    LogicalSize::new(
        config.min_width.unwrap_or(0.0),
        config.min_height.unwrap_or(0.0),
    )
}

/// Returns the work area of the primary monitor in logical pixels, or `None` when the system
/// reports no primary monitor or a scale that is not a positive finite number.
///
/// The configuration of the main window has `center` and no position. Tauri centres such a
/// window in the work area of the primary monitor, so this is the monitor that the window
/// opens on.
fn primary_work_area<R: Runtime>(app: &App<R>) -> Option<LogicalSize<f64>> {
    let monitor = app.primary_monitor().ok().flatten()?;
    let scale = monitor.scale_factor();
    // The conversion panics for a scale that is not a positive normal number.
    if !scale.is_normal() || scale <= 0.0 {
        return None;
    }
    Some(monitor.work_area().size.to_logical::<f64>(scale))
}

/// Builds the main window from its configuration, at the size that fits the screen
/// ([`startup_size`]), and on macOS with the position of the window buttons that
/// `traffic_lights` measures for this macOS version.
///
/// The configured width and height stay the fallback. The window uses them when the system
/// reports no primary monitor.
///
/// The configuration marks the window `"create": false`, so Tauri does not build it first. If a
/// window with the label exists anyway, because a later change removed that flag, this function
/// leaves it as it is. A second build would fail and stop the application.
pub fn create<R: Runtime>(app: &App<R>) -> tauri::Result<()> {
    if app.get_webview_window(crate::MAIN_WINDOW_LABEL).is_some() {
        return Ok(());
    }
    let Some(config) = app
        .config()
        .app
        .windows
        .iter()
        .find(|window| window.label == crate::MAIN_WINDOW_LABEL)
    else {
        eprintln!("window: no configuration names the main window");
        return Ok(());
    };
    let mut config = config.clone();
    if let Some(size) =
        primary_work_area(app).and_then(|work_area| startup_size(work_area, minimum_size(&config)))
    {
        config.width = size.width;
        config.height = size.height;
    }
    #[cfg(target_os = "macos")]
    crate::traffic_lights::apply_measured_position(&mut config);
    WebviewWindowBuilder::from_config(app.handle(), &config)?.build()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The minimum size of the main window in every configuration file. The width is the full
    /// width of the transport bar (ADR 084).
    const MINIMUM: LogicalSize<f64> = LogicalSize {
        width: TRANSPORT_BAR_FULL_WIDTH,
        height: 640.0,
    };

    const CONFIGURATIONS: [&str; 3] = [
        include_str!("../tauri.conf.json"),
        include_str!("../tauri.macos.conf.json"),
        include_str!("../tauri.windows.conf.json"),
    ];

    fn size(width: f64, height: f64) -> LogicalSize<f64> {
        LogicalSize::new(width, height)
    }

    fn startup(width: f64, height: f64) -> LogicalSize<f64> {
        startup_size(size(width, height), MINIMUM).expect("the work area is a size")
    }

    /// The configuration of the main window in a configuration file.
    fn main_window_config(source: &str) -> serde_json::Value {
        let config: serde_json::Value =
            serde_json::from_str(source).expect("the configuration is JSON");
        config["app"]["windows"]
            .as_array()
            .and_then(|windows| {
                windows
                    .iter()
                    .find(|window| window["label"] == crate::MAIN_WINDOW_LABEL)
            })
            .cloned()
            .expect("the configuration names the main window")
    }

    /// The unit of a fitted size, or `None` when the size is not a fitted size of a whole unit.
    fn unit_of(window: LogicalSize<f64>) -> Option<f64> {
        let unit = (window.width - OUTSIDE_WIDTH) / PICTURE_WIDTH_UNITS;
        (unit >= 1.0 && unit.fract() == 0.0 && fitted_size(unit) == window).then_some(unit)
    }

    /// The size at start on each screen that holds it: unit 76.
    const STARTUP: LogicalSize<f64> = LogicalSize {
        width: 1242.0,
        height: 1062.0,
    };

    #[test]
    fn the_window_holds_26_by_378_pixels_that_are_not_picture() {
        assert_eq!(OUTSIDE_WIDTH, 26.0);
        assert_eq!(OUTSIDE_HEIGHT, 378.0);
        assert_eq!(fitted_size(76.0), STARTUP);
    }

    #[test]
    fn the_size_at_start_is_the_narrowest_fitted_size_that_shows_the_transport_bar() {
        // Unit 75 is 1226 wide. The widest duration readout up to segment 9999 needs a bar of
        // 1228, so its start would go past its column when Play is in the middle.
        assert!(fitted_size(75.0).width < TRANSPORT_BAR_FULL_WIDTH);
        assert!(fitted_size(76.0).width >= TRANSPORT_BAR_FULL_WIDTH);
        assert_eq!(unit_of(startup(1920.0, 1200.0)), Some(76.0));
    }

    #[test]
    fn a_larger_minimum_height_raises_the_unit() {
        // (1100 - 378) / 9 = 80.2, so the minimum height needs unit 81.
        let minimum = size(MINIMUM.width, 1100.0);
        assert_eq!(
            startup_size(size(1920.0, 1200.0), minimum),
            Some(fitted_size(81.0))
        );
        assert_eq!(fitted_size(81.0), size(1322.0, 1107.0));
    }

    #[test]
    fn a_screen_of_1920_by_1200_gets_a_window_that_a_16_9_picture_fills() {
        // 1920 by 1200 at a scale of 1, less a task bar of 48.
        let window = startup(1920.0, 1152.0);
        assert_eq!(window, STARTUP);
        // The content box of the frame: the preview area less the border of the frame.
        let picture_width = window.width - OUTSIDE_WIDTH;
        let picture_height = window.height - OUTSIDE_HEIGHT;
        assert_eq!((picture_width, picture_height), (1216.0, 684.0));
        assert_eq!(picture_width * 9.0, picture_height * 16.0);
    }

    #[test]
    fn a_full_hd_screen_cuts_the_height_to_its_work_area() {
        // 1920 by 1080 at a scale of 1, less a task bar of 48 on Windows, or less a menu bar of
        // 25 on macOS. The window keeps the width of the transport bar, and the picture shows
        // with a band at each side.
        assert_eq!(startup(1920.0, 1032.0), size(1242.0, 1032.0));
        assert_eq!(startup(1920.0, 1055.0), size(1242.0, 1055.0));
    }

    #[test]
    fn a_large_screen_gets_the_same_size() {
        assert_eq!(startup(2560.0, 1392.0), STARTUP);
        assert_eq!(startup(5120.0, 2880.0), STARTUP);
    }

    #[test]
    fn a_screen_that_holds_the_size_only_with_no_margin_gets_it() {
        assert_eq!(startup(1242.0, 1062.0), STARTUP);
        assert_eq!(startup(1242.4, 1062.9), STARTUP);
    }

    #[test]
    fn a_narrow_screen_cuts_the_width_to_its_work_area() {
        // A work area between the minimum width and the width at start.
        assert_eq!(startup(1240.0, 1200.0), size(1240.0, 1062.0));
    }

    #[test]
    fn a_fraction_of_a_pixel_in_the_work_area_gives_whole_pixels() {
        // 1920 by 1032 physical pixels at a scale of 1.25.
        let window = startup(1536.0, 825.6);
        assert_eq!(window, size(1242.0, 825.0));
    }

    #[test]
    fn a_low_screen_keeps_the_width_at_the_height_of_its_work_area() {
        // A notebook screen of 1512 by 982 with the menu bar and the Dock.
        assert_eq!(startup(1512.0, 870.0), size(1242.0, 870.0));
        assert_eq!(startup(1512.0, 944.0), size(1242.0, 944.0));
        // A work area one pixel lower than the size at start.
        assert_eq!(startup(1920.0, 1061.0), size(1242.0, 1061.0));
    }

    #[test]
    fn a_screen_below_the_minimum_size_gets_the_minimum_size() {
        assert_eq!(startup(1280.0, 600.0), size(1242.0, 640.0));
        assert_eq!(startup(1000.0, 700.0), size(1235.0, 700.0));
        assert_eq!(startup(800.0, 500.0), size(1235.0, 640.0));
        // A portrait screen of 1080 by 1920 gets a window wider than its work area.
        assert_eq!(startup(1080.0, 1872.0), size(1235.0, 1062.0));
    }

    #[test]
    fn a_work_area_that_is_not_a_size_gives_no_value() {
        let cases = [
            (0.0, 900.0),
            (1440.0, 0.0),
            (0.5, 900.0),
            (1440.0, 0.5),
            (-1440.0, 900.0),
            (1440.0, -900.0),
            (f64::NAN, 900.0),
            (1440.0, f64::NAN),
            (f64::INFINITY, 900.0),
            (1440.0, f64::INFINITY),
        ];
        for (width, height) in cases {
            assert_eq!(
                startup_size(size(width, height), MINIMUM),
                None,
                "width {width}, height {height}"
            );
        }
    }

    #[test]
    fn a_minimum_that_is_not_a_size_reads_as_no_minimum() {
        for minimum in [
            size(0.0, 0.0),
            size(-1024.0, -640.0),
            size(f64::NAN, f64::INFINITY),
        ] {
            // The width of the transport bar still sets the unit.
            assert_eq!(
                startup_size(size(1920.0, 1152.0), minimum),
                Some(STARTUP),
                "minimum {minimum:?}"
            );
            // A small screen cuts each axis to its work area, and nothing raises it again.
            assert_eq!(
                startup_size(size(700.0, 700.0), minimum),
                Some(size(700.0, 700.0)),
                "minimum {minimum:?}"
            );
            // A screen below one unit still gets a window of one pixel or more.
            assert_eq!(
                startup_size(size(1.5, 1.5), minimum),
                Some(size(1.0, 1.0)),
                "minimum {minimum:?}"
            );
        }
    }

    #[test]
    fn every_screen_gets_a_window_of_whole_pixels_in_its_limits() {
        // A sweep of work areas, with a fraction as a scale of 1.25 or 1.5 gives.
        let mut width = 640.0;
        while width <= 4000.0 {
            let mut height = 480.0;
            while height <= 2400.0 {
                let window = startup(width, height);
                let label = format!("work area {width} by {height}: {window:?}");
                assert_eq!(window.width.fract(), 0.0, "{label}");
                assert_eq!(window.height.fract(), 0.0, "{label}");
                assert!(window.width >= MINIMUM.width, "{label}");
                assert!(window.height >= MINIMUM.height, "{label}");
                // The window is in the work area on each axis where the minimum size is.
                if width >= MINIMUM.width {
                    assert!(window.width <= width, "{label}");
                }
                if height >= MINIMUM.height {
                    assert!(window.height <= height, "{label}");
                }
                // Only a screen too small for the size at start gets another size.
                if window != STARTUP {
                    assert!(width < STARTUP.width || height < STARTUP.height, "{label}");
                }
                height += 37.4;
            }
            width += 53.6;
        }
    }

    #[test]
    fn a_platform_configuration_repeats_every_property_of_the_base_window() {
        // Tauri merges a platform file over the base file, and the merge replaces the whole
        // `windows` list (ADR 020). A property that only the base file holds therefore does not
        // reach macOS or Windows, and nothing reports it.
        let [base, platforms @ ..] = CONFIGURATIONS;
        let base = main_window_config(base);
        let base = base.as_object().expect("the window is an object");
        assert!(!base.is_empty());
        for source in platforms {
            let platform = main_window_config(source);
            for (property, value) in base {
                assert_eq!(platform.get(property), Some(value), "property {property}");
            }
        }
    }

    #[test]
    fn every_configuration_keeps_the_page_running_while_the_window_is_minimized() {
        // On macOS 14 and later, a web view that is not on screen stops with the default
        // policy, and the Dock progress of an export stops with it (ADR 049). The setting was
        // in the base file only, so macOS did not get it.
        for source in CONFIGURATIONS {
            assert_eq!(
                main_window_config(source)["backgroundThrottling"],
                "throttle"
            );
        }
    }

    #[test]
    fn tauri_builds_the_main_window_on_no_platform() {
        // `create` builds it at the size that fits the screen. If Tauri built it too, the
        // second build would fail.
        for source in CONFIGURATIONS {
            assert_eq!(main_window_config(source)["create"], false);
        }
    }

    #[test]
    fn every_configuration_has_the_minimum_size_of_these_tests() {
        // The minimum width is the full width of the transport bar. It keeps each duration
        // readout up to segment 9999, at the start of the left column, inside its column
        // (ADR 084, ADR 091).
        assert_eq!(MINIMUM.width, TRANSPORT_BAR_FULL_WIDTH);
        for source in CONFIGURATIONS {
            let window = main_window_config(source);
            assert_eq!(window["minWidth"].as_f64(), Some(MINIMUM.width));
            assert_eq!(window["minHeight"].as_f64(), Some(MINIMUM.height));
        }
    }

    #[test]
    fn the_configured_size_is_the_size_at_start() {
        // The fallback is the size at start, so a start with no monitor report shows the same
        // layout on a screen that holds it.
        for source in CONFIGURATIONS {
            let window = main_window_config(source);
            let configured = size(
                window["width"].as_f64().expect("a configured width"),
                window["height"].as_f64().expect("a configured height"),
            );
            assert_eq!(configured, STARTUP);
            assert!(configured.width >= MINIMUM.width);
            assert!(configured.height >= MINIMUM.height);
        }
    }
}
