//! The quit confirmation of ADR 027.
//!
//! The frontend owns the decision whether a quit loses work, because only the frontend holds
//! the segments, the export status and the preset draft. Rust owns one bit: whether the user
//! confirmed the quit. The exit handler in `lib.rs` reads that bit through
//! [`should_prevent_exit`], and [`confirm_quit`] is the one place that sets it.
//!
//! The sequence is:
//!
//! 1. An application exit arrives as `RunEvent::ExitRequested` while the main window is open and
//!    the quit is not confirmed. On macOS, `Cmd+Q` and the menu Quit raise it through the Quit
//!    item of `menu`. The handler calls `prevent_exit` and emits [`QUIT_REQUESTED_EVENT`] to the
//!    main window.
//! 2. The frontend decides. When nothing would be lost, or when the user confirms its dialog,
//!    it calls [`confirm_quit`].
//! 3. [`confirm_quit`] sets the bit and calls `exit(0)`. That raises `ExitRequested` again. The
//!    quit is now confirmed, so the handler does not prevent it and runs the ADR 017 export
//!    cancel.
//!
//! A second exit request that arrives while the frontend shows its dialog emits the event
//! again. The frontend ignores a quit request while its quit dialog is open, so the event does
//! not stack a second dialog. Rust does not suppress the second event, because it cannot know
//! when the user cancels the dialog: a suppression would need a second command to clear it,
//! and a missed clear would refuse every later quit with no dialog at all.
//!
//! Only the main window runs the decision. The Settings window has no quit guard: its close
//! closes that window alone, and the main window stays open, so the application does not exit.
//! The Settings window reports the name of an unsaved preset draft to the main window, which
//! names it in its dialog (`commands::settings_window::DRAFT_EVENT`).

use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, State};

/// The event that asks the frontend to run the quit decision. Its payload is empty.
///
/// `src/lib/ipc.ts` holds the same name in `BACKEND_EVENTS.QUIT_REQUESTED`, and
/// `src/lib/ipc.test.ts` reads this line to compare the two.
pub const QUIT_REQUESTED_EVENT: &str = "app:quit-requested";

/// Managed state: whether the user confirmed the quit, or the frontend found nothing to lose.
///
/// The bit only goes from false to true. Once it is set the application is exiting, and no
/// path clears it.
#[derive(Debug, Default)]
pub struct QuitGate {
    confirmed: AtomicBool,
}

impl QuitGate {
    /// Marks the quit as confirmed.
    pub fn confirm(&self) {
        self.confirmed.store(true, Ordering::SeqCst);
    }

    /// True after [`QuitGate::confirm`].
    #[must_use]
    pub fn is_confirmed(&self) -> bool {
        self.confirmed.load(Ordering::SeqCst)
    }
}

/// Whether the exit handler must prevent an exit and ask the frontend first.
///
/// It prevents the exit only when the quit is not confirmed and the main window is open. Only
/// the main window answers the question, so with no main window a prevented exit would never
/// continue. That is the case when the main window closed without the frontend listening, for
/// example because its page never loaded, and the Settings window is still open: the exit
/// must go on although a window is open.
#[must_use]
pub fn should_prevent_exit(confirmed: bool, main_window_open: bool) -> bool {
    !confirmed && main_window_open
}

/// Confirms the quit and ends the application.
///
/// The frontend calls this when its quit decision allows the quit. `exit` only queues the
/// exit request for the event loop and returns, so the promise of the caller can resolve
/// before the application ends. The exit then raises `RunEvent::ExitRequested`, and the
/// handler in `lib.rs` cancels a running export and waits its bounded time (ADR 017).
///
/// `token` is the token of the recovery session of the page (ADR 073). With the token of the
/// session, the recovery of the session ends first, and `current.json` of the session goes.
/// `discardAutosaves` names the autosave entries that the quit removes in the same step
/// (ADR 089): an array of identifiers. That step returns within `recovery::END_BUDGET`, also
/// when a file stays, so it holds the main thread for one second at most. With no token or
/// another token, it removes nothing, and the quit is as before.
///
/// `discardAutosaves` is read as plain JSON, and an item that is not an identifier names no
/// entry: a wrong item must not make the call fail, because the quit would then not happen.
#[tauri::command]
pub fn confirm_quit(
    app: AppHandle,
    gate: State<'_, QuitGate>,
    token: Option<String>,
    discard_autosaves: Option<serde_json::Value>,
) {
    let discard = super::recovery::discard_ids(discard_autosaves.as_ref());
    super::recovery::end_recovery(&app, token.as_deref(), &discard);
    // The bit is set before the exit request, so the `ExitRequested` that the request raises
    // on the event loop thread always reads it as set.
    gate.confirm();
    app.exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unconfirmed_exit_with_the_main_window_open_is_prevented() {
        assert!(should_prevent_exit(false, true));
    }

    #[test]
    fn a_confirmed_exit_is_never_prevented() {
        assert!(!should_prevent_exit(true, true));
        assert!(!should_prevent_exit(true, false));
    }

    #[test]
    fn an_exit_with_no_main_window_is_never_prevented() {
        // Only the main window could answer the question, so a prevented exit would never
        // continue, also while the Settings window is still open.
        assert!(!should_prevent_exit(false, false));
    }

    #[test]
    fn the_gate_starts_unconfirmed_and_stays_confirmed() {
        let gate = QuitGate::default();
        assert!(!gate.is_confirmed());

        gate.confirm();
        assert!(gate.is_confirmed());

        // A second confirmation, for example from a second dialog answer, changes nothing.
        gate.confirm();
        assert!(gate.is_confirmed());
    }
}
