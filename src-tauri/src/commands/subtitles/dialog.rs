//! The open and the save dialog of the system on the window that calls a command of the subtitle files
//! (ADR 094).
//!
//! The subtitle window can close at any time, also between the call and the dialog. The dialog plugin
//! does not handle that. Its `set_parent` takes no parent from a window that is gone, and says nothing.
//! On macOS the dialog then opens on another window of the application. And the parent that it does take
//! is a raw handle, which is not valid after the end of the window. So [`choose_path`] does not use the
//! blocking calls of the plugin. It runs one step on the main thread, and that step does three things:
//!
//! 1. It checks that the window still has its native handle. With no handle, no dialog opens, and the
//!    answer is no path.
//! 2. It sets the parent of the dialog.
//! 3. It starts the dialog with the call of the plugin that does not block.
//!
//! The thread that calls [`choose_path`] waits for the answer of the dialog on a channel, as the
//! blocking calls of the plugin do ([`wait_for_answer`]). So it must not be the main thread, which has
//! to run the step.
//!
//! # The end of the window while the dialog shows
//!
//! The wait also ends when the window ends, because the answer can then never come. A test on macOS 27.3
//! closed the window of an `NSSavePanel` and of an `NSOpenPanel` that showed as its sheet. The panel went
//! away with the window, and AppKit never called the completion handler. A reload of the main page while
//! the subtitle window shows a panel does this, because it destroys that window. A wait with no other end
//! would keep the slot of the saves (`SaveSlot`), and each later save would give `busy`.
//!
//! So after each [`WINDOW_CHECK_INTERVAL`] with no answer, the wait checks that the window still has its
//! native handle. With no handle, it waits one interval more, and then the answer is no path. The user
//! can choose a path just before the end of the window, and that path goes through a thread of the
//! plugin before it comes here. The last interval is for that path.
//!
//! The check works on the thread that waits, because `tauri-runtime-wry` reads the handle on the main
//! thread and sends it back. It finds the window by the number of the window, not by its label. The
//! runtime gives each window a new number, so a new subtitle window does not count as the old one.
//!
//! The thread of the plugin that waits for such a panel stays until the end of the application, and so do
//! the panel and the window that it holds. No other call needs them.
//!
//! # Why the step is one step
//!
//! A window of Tauri ends on the main thread only, and its native handle goes there too
//! (`on_window_close` of `tauri-runtime-wry`). So the window cannot end while the step runs. The plugin
//! starts a dialog through `run_on_main_thread`, and the check asks the main thread for the handle.
//! Neither one leaves the step: on the main thread, `tauri-runtime-wry` runs such a call at once and
//! puts nothing into the queue of the event loop (`Context::send_user_message`). This is the same code
//! on macOS and on Windows.
//!
//! What the start does is not the same on the two targets (`rfd`):
//!
//! - On macOS, the start takes a reference to the window and shows the panel as its sheet, before it
//!   returns. The step uses no raw handle after that.
//! - On Windows, the start gives the handle to a thread of its own, and that thread opens the dialog. So
//!   the window can still end between the step and the dialog. The handle is a number, and not a pointer
//!   to memory. It then names a window that is about to end or no window, and Windows can also give the
//!   number to a later window. `rfd` gives each error of the dialog as no path.

use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;
use tauri::{Runtime, Window};
use tauri_plugin_dialog::{FileDialogBuilder, FilePath};

/// The time between two checks that the window of an open dialog is still there.
const WINDOW_CHECK_INTERVAL: Duration = Duration::from_secs(1);

/// The function that takes the answer of a dialog: the chosen path, or `None`.
pub(super) type Answer = Box<dyn FnOnce(Option<FilePath>) + Send>;

/// Opens `dialog` on `window`, and waits for the answer: the chosen path, or `None` when the user
/// canceled the dialog, when the system could not show it, or when the window is gone, also when it ends
/// while the dialog shows. `start` starts the dialog with the call of the plugin that does not block,
/// such as `save_file`. The function blocks the thread that calls it, which must not be the main thread.
/// See the module comment.
///
/// # Errors
///
/// The diagnostic, when the step could not go to the main thread, or when the dialog gave an answer that
/// is not a file path.
pub(super) fn choose_path<R: Runtime>(
    window: &Window<R>,
    dialog: FileDialogBuilder<R>,
    start: impl FnOnce(FileDialogBuilder<R>, Answer) + Send + 'static,
) -> Result<Option<PathBuf>, String> {
    let parent = window.clone();
    wait_for_answer(
        |step| {
            window
                .run_on_main_thread(step)
                .map_err(|error| error.to_string())
        },
        move |answer| {
            // The end of the step without a dialog drops `answer`, which is no path.
            if has_native_handle(&parent) {
                start(dialog.set_parent(&parent), answer);
            }
        },
        || has_native_handle(window),
        WINDOW_CHECK_INTERVAL,
    )
}

/// True while `window` has its native handle. It is false after the end of the window, and on a target
/// other than macOS and Windows, where the commands refuse each call before a dialog. On the main thread,
/// the answer stays true until the caller returns to the event loop. On another thread, the call waits
/// for the main thread, and the window can end after the answer.
fn has_native_handle<R: Runtime>(window: &Window<R>) -> bool {
    #[cfg(target_os = "macos")]
    let has_handle = window.ns_view().is_ok();
    #[cfg(windows)]
    let has_handle = window.hwnd().is_ok();
    #[cfg(not(any(target_os = "macos", windows)))]
    let has_handle = {
        let _ = window;
        false
    };
    has_handle
}

/// Gives `open` to `run`, which runs it on the main thread, and waits for the answer that `open` gets
/// through its argument. The error of `run` is the diagnostic. The answer is `None` in these cases too:
///
/// - The argument was dropped with no answer: `open` opened no dialog, the dialog ended with no answer,
///   or `run` dropped `open`.
/// - `has_window` was false, and no answer came in one more `interval`. The wait asks it after each
///   `interval` with no answer.
fn wait_for_answer(
    run: impl FnOnce(Box<dyn FnOnce() + Send>) -> Result<(), String>,
    open: impl FnOnce(Answer) + Send + 'static,
    has_window: impl Fn() -> bool,
    interval: Duration,
) -> Result<Option<PathBuf>, String> {
    let (sender, answer) = mpsc::channel();
    run(Box::new(move || {
        open(Box::new(move |chosen| {
            // Nobody waits for an answer that comes after the end of the window.
            let _ = sender.send(chosen);
        }));
    }))?;
    let chosen = loop {
        match answer.recv_timeout(interval) {
            Ok(chosen) => break chosen,
            Err(RecvTimeoutError::Disconnected) => break None,
            Err(RecvTimeoutError::Timeout) if has_window() => {}
            // An answer from before the end of the window can still be on its way.
            Err(RecvTimeoutError::Timeout) => {
                break answer.recv_timeout(interval).unwrap_or(None);
            }
        }
    };
    chosen
        .map(|chosen| {
            chosen
                .into_path()
                .map_err(|error| format!("the dialog gave no file path: {error}"))
        })
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::thread;

    type Step = Box<dyn FnOnce() + Send>;

    /// A short interval for the tests of the check of the window.
    const SHORT: Duration = Duration::from_millis(5);

    /// The wait for a dialog on a window that does not end.
    fn waited(
        run: impl FnOnce(Step) -> Result<(), String>,
        open: impl FnOnce(Answer) + Send + 'static,
    ) -> Result<Option<PathBuf>, String> {
        wait_for_answer(run, open, || true, SHORT)
    }

    /// Runs the step on a thread of its own, as the main thread is another thread than the one that
    /// waits.
    fn on_another_thread(step: Step) -> Result<(), String> {
        thread::spawn(step);
        Ok(())
    }

    fn path(path: &str) -> FilePath {
        FilePath::Path(PathBuf::from(path))
    }

    #[test]
    fn the_wait_gives_the_path_of_the_dialog() {
        let chosen = waited(on_another_thread, |answer| answer(Some(path("/a/b.srt"))));
        assert_eq!(chosen, Ok(Some(PathBuf::from("/a/b.srt"))));
    }

    #[test]
    fn the_wait_lasts_until_the_answer_and_not_only_until_the_end_of_the_step() {
        // The dialog answers from a thread of its own, after the step.
        let chosen = waited(on_another_thread, |answer| {
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(50));
                answer(Some(path("/a/late.srt")));
            });
        });
        assert_eq!(chosen, Ok(Some(PathBuf::from("/a/late.srt"))));
    }

    #[test]
    fn a_canceled_dialog_gives_no_path() {
        assert_eq!(waited(on_another_thread, |answer| answer(None)), Ok(None));
    }

    #[test]
    fn a_step_that_opens_no_dialog_gives_no_path() {
        // This is the step for a window that is gone.
        assert_eq!(waited(on_another_thread, drop), Ok(None));
    }

    #[test]
    fn a_dialog_that_ends_with_no_answer_gives_no_path() {
        let chosen = waited(on_another_thread, |answer| {
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(50));
                drop(answer);
            });
        });
        assert_eq!(chosen, Ok(None));
    }

    #[test]
    fn a_step_that_the_main_thread_drops_gives_no_path() {
        let dropped = |step: Step| {
            drop(step);
            Ok(())
        };
        assert_eq!(
            waited(dropped, |answer| answer(Some(path("/a/b.srt")))),
            Ok(None)
        );
    }

    #[test]
    fn a_step_that_cannot_go_to_the_main_thread_is_an_error_and_opens_no_dialog() {
        let refused = |_step: Step| Err("the event loop is closed".to_owned());
        assert_eq!(
            waited(refused, |_answer| panic!("the step must not run")),
            Err("the event loop is closed".to_owned())
        );
    }

    #[test]
    fn an_answer_that_is_not_a_file_path_is_an_error() {
        let address = "https://example.com/a.srt";
        let chosen = waited(on_another_thread, move |answer| {
            answer(Some(FilePath::Url(address.parse().unwrap())));
        });
        assert!(chosen
            .unwrap_err()
            .starts_with("the dialog gave no file path: "));
    }

    #[test]
    fn a_window_that_ends_while_the_dialog_never_answers_gives_no_path() {
        // The dialog keeps the way to its answer, and it does not use it.
        let (keep, kept) = mpsc::channel();
        let checks = Cell::new(0);
        let chosen = wait_for_answer(
            on_another_thread,
            move |answer| keep.send(answer).unwrap(),
            || {
                checks.set(checks.get() + 1);
                checks.get() < 3
            },
            SHORT,
        );
        assert_eq!(chosen, Ok(None));
        assert_eq!(checks.get(), 3);
        // The way to the answer was there until now.
        assert!(kept.recv().is_ok());
    }

    #[test]
    fn a_window_that_stays_lets_the_wait_go_on_until_the_answer() {
        let (keep, kept) = mpsc::channel::<Answer>();
        let checks = Cell::new(0);
        let chosen = wait_for_answer(
            on_another_thread,
            move |answer| keep.send(answer).unwrap(),
            || {
                checks.set(checks.get() + 1);
                if checks.get() == 3 {
                    kept.recv().unwrap()(Some(path("/a/late.srt")));
                }
                true
            },
            SHORT,
        );
        assert_eq!(chosen, Ok(Some(PathBuf::from("/a/late.srt"))));
        assert_eq!(checks.get(), 3);
    }

    #[test]
    fn an_answer_that_is_on_its_way_at_the_end_of_the_window_is_kept() {
        let (keep, kept) = mpsc::channel::<Answer>();
        let checks = Cell::new(0);
        let chosen = wait_for_answer(
            on_another_thread,
            move |answer| keep.send(answer).unwrap(),
            || {
                checks.set(checks.get() + 1);
                // The user chose a path, and then the window ended. The path comes after the check.
                let answer = kept.recv().unwrap();
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(20));
                    answer(Some(path("/a/b.srt")));
                });
                false
            },
            // Long enough for the answer on a busy computer.
            Duration::from_secs(1),
        );
        assert_eq!(chosen, Ok(Some(PathBuf::from("/a/b.srt"))));
        assert_eq!(checks.get(), 1);
    }
}
