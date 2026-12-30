//! The newest list and the current row of the subtitle window, and the order of the messages (ADR
//! 091, "The messages").
//!
//! [`SubtitlesWindowState`] holds the newest list, the last current row, the floor of the last page
//! load of the main window, and whether the main window ended. The functions of this module apply
//! the rules of ADR 091 to that state and to the window. They see the window only through
//! [`ListWindow`], so a test can put a close, a reload or the end of the main window between two of
//! their steps, with no window at all.
//!
//! # The threads
//!
//! The openings and the updates run on the async runtime. The current rows, the events of the
//! windows and the events of the page loads run on the main thread. Two locks keep them in order:
//!
//! - `opening` is held for one whole opening, so the openings run one after the other. The main
//!   thread never waits for it, because an opening waits for the main thread.
//! - `lists` is held for one step on the list, the current row, the floor and the end, and never
//!   during a call of a window. So the check of a revision and the store of its list or of its row
//!   are one step.
//!
//! # The current row
//!
//! The current row has the revision of the list that has it. The two come on different threads, so
//! each one can be here first, and the store of one does not look at the other. The page compares
//! the two revisions. The current row goes with the list: each step that removes the list removes
//! the row too ([`Lists::clear`]). The recognition that runs is a part of the same value (ADR 111), so
//! the same rules hold for it.
//!
//! # An old call
//!
//! An old call can come after a newer one, because the IPC of Tauri sends a call whose fetch failed a
//! second time. So a current row replaces only a row whose message has a lower number
//! ([`CurrentSubtitle::sequence`]), and it does not count when its list is older than the last opening.
//! An opening builds a window only when its revision is higher than that of each opening before it.
//!
//! # An opening and a reload
//!
//! A reload of the main page writes the floor first, and destroys the open window after that. An
//! opening builds its window first, and reads the floor after that. So in each order at least one
//! of the two sees the other: the reload finds the window, or the opening finds the floor and
//! destroys its own window. The end of the main window follows the same rule. The fallback that
//! shows a window after 5 seconds reads the floor once more
//! ([`SubtitlesWindowState::may_reveal`]).

use super::list::SubtitleList;
use super::{CurrentSubtitle, SubtitlesWindowError, SubtitlesWindowErrorCode};
use crate::commands::page_window::BuildCounter;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};

/// The subtitle window, as the rules of this module see it. The application gives the window of
/// Tauri (`TauriWindow`), and a test gives a window of its own.
pub(super) trait ListWindow {
    /// What a build gives to [`ListWindow::settle`].
    type Built;

    /// True when a window is open.
    fn is_open(&self) -> bool;

    /// Brings the open window forward and answers true, or answers false when no window is open.
    /// A window whose destroy is under way is not open.
    fn bring_forward(&self) -> bool;

    /// Builds the hidden window. The error is the diagnostic (ADR 011).
    fn build(&self) -> Result<Self::Built, String>;

    /// Does what a new window needs after the opening decided to keep it. `revision` is the
    /// revision of the opening, for [`SubtitlesWindowState::may_reveal`].
    fn settle(&self, built: Self::Built, revision: u64);

    /// Tells the page of the window that there is a new list.
    fn announce_list(&self);

    /// Tells the page of the window that there is a new current row.
    fn announce_current(&self);

    /// Destroys the window, when one is open.
    fn destroy(&self);
}

/// The state behind the lock `lists`.
#[derive(Debug, Default)]
struct Lists {
    /// The main window was destroyed, so each list and each current row is refused.
    ended: bool,
    /// The time of the last page load of the main window. A list or a current row with a revision
    /// below it comes from the page before that load.
    floor: u64,
    /// The highest revision of an opening. It stays when the window closes.
    opened: Option<u64>,
    /// The list that `read_subtitle_list` returns.
    newest: Option<Arc<SubtitleList>>,
    /// The row that `read_current_subtitle` returns.
    current: Option<CurrentSubtitle>,
}

impl Lists {
    /// Accepts a revision of the page that the main window shows now.
    fn admit(&self, revision: u64) -> Result<(), SubtitlesWindowErrorCode> {
        if self.ended {
            Err(SubtitlesWindowErrorCode::Closed)
        } else if revision < self.floor {
            Err(SubtitlesWindowErrorCode::Superseded)
        } else {
            Ok(())
        }
    }

    /// Stores `list` when it is newer than the stored list, and answers whether it did.
    fn store_newer(&mut self, list: SubtitleList) -> bool {
        let newer = self
            .newest
            .as_ref()
            .is_none_or(|newest| list.revision > newest.revision);
        if newer {
            self.newest = Some(Arc::new(list));
        }
        newer
    }

    /// Stores `current` when its message is newer than that of the stored row and its list is not older
    /// than the last opening. It answers whether it did.
    fn store_newer_current(&mut self, current: CurrentSubtitle) -> bool {
        let newer = self.opened.is_none_or(|opened| current.revision >= opened)
            && self
                .current
                .as_ref()
                .is_none_or(|stored| current.sequence > stored.sequence);
        if newer {
            self.current = Some(current);
        }
        newer
    }

    /// Removes the list and the current row.
    fn clear(&mut self) {
        self.newest = None;
        self.current = None;
    }
}

/// Managed state of the subtitle window. See the module comment.
#[derive(Debug, Default)]
pub struct SubtitlesWindowState {
    lists: Mutex<Lists>,
    opening: Mutex<()>,
    /// Counts the windows that an opening built, for their reveal fallbacks.
    pub(super) builds: BuildCounter,
}

impl SubtitlesWindowState {
    /// Locks the lists. A panic of a thread that held the lock changes nothing here, because no
    /// step on the lists can stop half way.
    fn lists(&self) -> MutexGuard<'_, Lists> {
        self.lists.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The newest list, or `None` when there is none.
    pub(super) fn newest(&self) -> Option<Arc<SubtitleList>> {
        self.lists().newest.clone()
    }

    /// The last current row, or `None` when there is none.
    pub(super) fn current(&self) -> Option<CurrentSubtitle> {
        self.lists().current.clone()
    }

    /// Waits for the opening that runs, then checks the revision of `list`, and stores the list
    /// when this opening is the newest one. The check comes after the wait, so an opening that
    /// waited during a reload is refused.
    fn begin_opening(&self, list: SubtitleList) -> Result<Opening<'_>, SubtitlesWindowErrorCode> {
        let one_at_a_time = self.opening.lock().unwrap_or_else(PoisonError::into_inner);
        let revision = list.revision;
        let mut lists = self.lists();
        lists.admit(revision)?;
        // Two openings of one page can arrive in the other order, and one can arrive twice. The later
        // one then keeps the newer list and still brings the window forward.
        let is_newest = lists.opened.is_none_or(|opened| revision > opened);
        if is_newest {
            lists.opened = Some(revision);
            lists.store_newer(list);
            // The end of the window before can come during this opening, and it then clears nothing. A new
            // window must not start with the row of that window. The main window sends the row again after
            // each opening.
            lists.current.take_if(|current| current.revision < revision);
        }
        drop(lists);
        Ok(Opening {
            state: self,
            revision,
            is_newest,
            _one_at_a_time: one_at_a_time,
        })
    }

    /// The subtitle window was destroyed. Its list and its current row go, so the text of a long
    /// video does not stay in memory for a window that is gone.
    pub(super) fn window_closed(&self) {
        self.clear_up_to(u64::MAX);
    }

    /// Clears the stored list and the current row, when no list with a revision above `revision` is
    /// stored.
    ///
    /// The two stay while an opening runs, because that opening can build the window that shows
    /// it. The main thread calls this, so it does not wait for that opening.
    pub(super) fn clear_up_to(&self, revision: u64) {
        let _no_opening = match self.opening.try_lock() {
            Ok(guard) => guard,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => return,
        };
        let mut lists = self.lists();
        if lists
            .newest
            .as_ref()
            .is_none_or(|newest| newest.revision <= revision)
        {
            lists.clear();
        }
    }

    /// Whether the fallback may show the window that the opening with this revision built. After a
    /// reload or the end of the main window it may not, and the fallback destroys that window.
    pub(super) fn may_reveal(&self, revision: u64) -> bool {
        self.lists().admit(revision).is_ok()
    }
}

/// One opening that runs. It holds the lock `opening`.
struct Opening<'a> {
    state: &'a SubtitlesWindowState,
    revision: u64,
    /// False when an opening with this revision or a higher one came before.
    is_newest: bool,
    _one_at_a_time: MutexGuard<'a, ()>,
}

impl Opening<'_> {
    /// Checks the revision of this opening again.
    fn check(&self) -> Result<(), SubtitlesWindowErrorCode> {
        self.state.lists().admit(self.revision)
    }

    /// Clears the stored list, after a build that failed.
    fn clear_list(&self) {
        self.state.lists().clear();
    }
}

/// Stores the list and brings the open window forward, or builds the window: the body of
/// `open_subtitles_window`. It must not run on the main thread.
///
/// The page of the window that it brings forward gets the message of a new list. A new window needs
/// none, because its page reads the list when it mounts.
pub(super) fn open<W: ListWindow>(
    state: &SubtitlesWindowState,
    window: &W,
    list: SubtitleList,
) -> Result<(), SubtitlesWindowError> {
    let opening = state.begin_opening(list)?;
    // The user can close the window while it comes forward. This opening then builds a new one.
    if window.bring_forward() && window.is_open() {
        window.announce_list();
        return Ok(());
    }
    // After a reload or the end of the main window, this opening needs no build.
    opening.check()?;
    // The user closed the window of the newer opening.
    if !opening.is_newest {
        return Err(SubtitlesWindowErrorCode::Superseded.into());
    }
    let built = window.build().map_err(|detail| {
        opening.clear_list();
        SubtitlesWindowError {
            code: SubtitlesWindowErrorCode::WindowUnavailable,
            detail: Some(detail),
        }
    })?;
    // A reload during the build can have found no window to destroy (see the module comment).
    if let Err(code) = opening.check() {
        window.destroy();
        return Err(code.into());
    }
    window.settle(built, opening.revision);
    Ok(())
}

/// Stores a new list and tells the page of the window: the body of `update_subtitles_window`. It
/// answers false when no window is open, and then keeps no list. A list that is not newer than the
/// stored list changes nothing, and the page gets no message.
pub(super) fn update<W: ListWindow>(
    state: &SubtitlesWindowState,
    window: &W,
    list: SubtitleList,
) -> Result<bool, SubtitlesWindowError> {
    let revision = list.revision;
    let store = |lists: &mut Lists| lists.store_newer(list);
    store_for_page(state, window, revision, store, W::announce_list)
}

/// Stores the current row and tells the page of the window: the body of `set_current_subtitle`. It
/// answers false when no window is open, and then keeps no row. A message that is not newer than the
/// stored one changes nothing, and the page gets no message.
pub(super) fn set_current<W: ListWindow>(
    state: &SubtitlesWindowState,
    window: &W,
    current: CurrentSubtitle,
) -> Result<bool, SubtitlesWindowError> {
    let revision = current.revision;
    let store = |lists: &mut Lists| lists.store_newer_current(current);
    store_for_page(state, window, revision, store, W::announce_current)
}

/// Stores a value with the revision `revision` for the page of the open window, and announces it
/// when `store` answers true. It answers whether a window is open, and stores nothing when none is.
fn store_for_page<W: ListWindow>(
    state: &SubtitlesWindowState,
    window: &W,
    revision: u64,
    store: impl FnOnce(&mut Lists) -> bool,
    announce: impl FnOnce(&W),
) -> Result<bool, SubtitlesWindowError> {
    let window_open = window.is_open();
    let stored = {
        let mut lists = state.lists();
        lists.admit(revision)?;
        window_open && store(&mut lists)
    };
    if !stored {
        return Ok(window_open);
    }
    // The window can close between the first look and the store. Its end then cleared what was
    // there before, so this value goes the same way. A newer list belongs to a later opening.
    if !window.is_open() {
        state.clear_up_to(revision);
        return Ok(false);
    }
    announce(window);
    Ok(true)
}

/// The page of the main window loads again, and `floor` is the time of the load. Each later list
/// and current row of the page before it is refused, the stored ones go, and the window is
/// destroyed.
pub(super) fn main_page_loaded<W: ListWindow>(
    state: &SubtitlesWindowState,
    window: &W,
    floor: u64,
) {
    {
        let mut lists = state.lists();
        lists.floor = lists.floor.max(floor);
        lists.clear();
    }
    window.destroy();
}

/// The main window was destroyed. Each later list and current row is refused, the stored ones go,
/// and the window is destroyed.
pub(super) fn main_window_ended<W: ListWindow>(state: &SubtitlesWindowState, window: &W) {
    {
        let mut lists = state.lists();
        lists.ended = true;
        lists.clear();
    }
    window.destroy();
}
