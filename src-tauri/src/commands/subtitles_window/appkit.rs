//! The AppKit part of the subtitle window: how it takes part in the spaces of macOS (ADR 091, "The
//! subtitle window"). Tauri has no setter for it.

use objc2_app_kit::{NSWindow, NSWindowCollectionBehavior};
use tauri::{AppHandle, Runtime, WebviewWindow};

/// The collection behaviour of the subtitle window. AppKit takes at most one value of each group:
///
/// - Full screen: `FullScreenAuxiliary`. The window can show on the space of a main window in full
///   screen, and it does not become a full screen window itself.
/// - Tiles: `FullScreenDisallowsTiling`. Without it, a window that can change its size can become
///   the second half of a full screen space.
/// - Spaces: `Managed`, and the window cycle: `ParticipatesInCycle`. AppKit gives both to a window
///   of the normal level, and the opposite to a window of a higher level: Mission Control hides
///   such a window, and the key that goes to the next window leaves it out. The level of this
///   window changes with the focus, so the two values are set here and stay the same.
fn collection_behaviour() -> NSWindowCollectionBehavior {
    NSWindowCollectionBehavior::FullScreenAuxiliary
        | NSWindowCollectionBehavior::FullScreenDisallowsTiling
        | NSWindowCollectionBehavior::Managed
        | NSWindowCollectionBehavior::ParticipatesInCycle
}

/// Sets [`collection_behaviour`] on the main thread, which AppKit requires. It does not wait for
/// it. A failure leaves the window in the space where it opened, so it goes to the log only.
pub(super) fn set_collection_behaviour<R: Runtime>(app: &AppHandle<R>, window: &WebviewWindow<R>) {
    let window = window.clone();
    let queued = app.run_on_main_thread(move || {
        let pointer = match window.ns_window() {
            Ok(pointer) => pointer.cast::<NSWindow>(),
            Err(error) => {
                eprintln!("subtitles window: the AppKit window was not found: {error}");
                return;
            }
        };
        // SAFETY: Tauri gives a valid pointer to the NSWindow of this window, and the autorelease
        // pool of the event loop keeps the window alive until after this function. This runs on the
        // main thread, which AppKit requires.
        if let Some(ns_window) = unsafe { pointer.as_ref() } {
            ns_window.setCollectionBehavior(collection_behaviour());
        }
    });
    if let Err(error) = queued {
        eprintln!("subtitles window: the collection behaviour was not set: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_shows_beside_a_full_screen_window_and_has_no_full_screen_mode() {
        let behaviour = collection_behaviour();
        assert!(behaviour.contains(NSWindowCollectionBehavior::FullScreenAuxiliary));
        // AppKit takes at most one of the three.
        assert!(!behaviour.intersects(
            NSWindowCollectionBehavior::FullScreenPrimary
                | NSWindowCollectionBehavior::FullScreenNone
        ));
        // AppKit raises an exception for both values of the tiles.
        assert!(behaviour.contains(NSWindowCollectionBehavior::FullScreenDisallowsTiling));
        assert!(!behaviour.contains(NSWindowCollectionBehavior::FullScreenAllowsTiling));
    }

    #[test]
    fn a_change_of_the_level_does_not_take_the_window_out_of_mission_control_or_the_cycle() {
        let behaviour = collection_behaviour();
        assert!(behaviour.contains(NSWindowCollectionBehavior::Managed));
        assert!(!behaviour.intersects(
            NSWindowCollectionBehavior::Transient | NSWindowCollectionBehavior::Stationary
        ));
        assert!(behaviour.contains(NSWindowCollectionBehavior::ParticipatesInCycle));
        assert!(!behaviour.contains(NSWindowCollectionBehavior::IgnoresCycle));
    }
}
