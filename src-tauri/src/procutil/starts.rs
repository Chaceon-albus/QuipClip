//! The start of a child process that is under way, and what the exit of QuipClip does with it, on
//! Windows (ADR 093).
//!
//! [`spawn`](super::spawn) creates a process suspended, puts it into its job, and lets it run. An
//! exit of QuipClip between the creation and the job would leave a process that never runs and that
//! nothing ends. So the exit refuses every later start, and waits until the start that is under way
//! is over ([`close_for_exit`]).
//!
//! Nothing here covers a crash of QuipClip, or a kill of it from outside. In the measurement of
//! ADR 093, the time from the creation to the resume was 1.2 ms in half of the cases.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};
use std::thread;
use std::time::{Duration, Instant};

/// The starts of this process.
pub(super) static STARTS: Starts = Starts::new();

/// How often [`Starts::close`] looks whether the start is over.
const POLL: Duration = Duration::from_millis(1);

/// At most one start is under way, and none begins after the close.
pub(super) struct Starts {
    /// Held for the time of one start.
    ///
    /// `std` creates one process at a time as well, behind a lock of its own. So this lock costs
    /// parallel starts almost nothing.
    under_way: Mutex<()>,
    /// Set by [`Self::close`], and never taken back.
    closed: AtomicBool,
}

impl Starts {
    const fn new() -> Self {
        Self {
            under_way: Mutex::new(()),
            closed: AtomicBool::new(false),
        }
    }

    /// Begin a start. It is over when the guard drops. After the close, this gives an error.
    pub(super) fn begin(&self) -> io::Result<MutexGuard<'_, ()>> {
        let start = self
            .under_way
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if self.closed.load(Ordering::SeqCst) {
            return Err(io::Error::other(
                "QuipClip exits, so it starts no other process",
            ));
        }
        Ok(start)
    }

    /// Refuse every later start, and wait until the start that is under way is over. False when it
    /// is not over at `deadline`.
    ///
    /// The flag comes first. With the lock alone, threads that start one process after another
    /// could keep this wait from ever getting the lock.
    fn close(&self, deadline: Instant) -> bool {
        self.closed.store(true, Ordering::SeqCst);
        while matches!(self.under_way.try_lock(), Err(TryLockError::WouldBlock)) {
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(POLL);
        }
        true
    }
}

/// Refuse every later [`spawn`](super::spawn), and wait until the start that is under way is over.
/// The exit of QuipClip calls this as its last step.
///
/// Windows then ends each child process with QuipClip, because each one is in a job. False when the
/// start is not over at `deadline`: a program on a share that does not answer can hold up its start
/// for long.
#[must_use]
pub fn close_for_exit(deadline: Instant) -> bool {
    STARTS.close(deadline)
}

/// These tests close a value of their own. A close of [`STARTS`] would refuse the starts of every
/// other test in this process.
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    const LIMIT: Duration = Duration::from_secs(10);

    #[test]
    fn a_start_after_the_close_is_refused() {
        let starts = Starts::new();
        drop(starts.begin().expect("a start before the close"));

        assert!(starts.close(Instant::now()), "no start is under way");

        assert!(starts.begin().is_err());
    }

    #[test]
    fn the_close_waits_for_the_start_that_is_under_way() {
        let starts = Starts::new();
        let start = starts.begin().unwrap();
        thread::scope(|scope| {
            let (closed, end) = mpsc::channel();
            let starts = &starts;
            scope.spawn(move || closed.send(starts.close(Instant::now() + LIMIT)));

            assert!(
                end.recv_timeout(Duration::from_millis(50)).is_err(),
                "the close did not wait for the start"
            );
            drop(start);
            assert_eq!(end.recv_timeout(LIMIT), Ok(true));
        });
    }

    #[test]
    fn the_close_gives_up_at_its_deadline_and_still_refuses_later_starts() {
        let starts = Starts::new();
        let start = starts.begin().unwrap();

        assert!(!starts.close(Instant::now() + Duration::from_millis(5)));

        drop(start);
        assert!(starts.begin().is_err());
    }
}
