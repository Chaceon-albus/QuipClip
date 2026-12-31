//! One run of FFmpeg, whose stdout is the answer.
//!
//! The run ends at the cancel, at the time limit and at the size limit, and the process is killed and
//! reaped on each path out of it. The threads of the two pipes are not joined. When FFmpeg is a launcher
//! on macOS, a kill can leave the program behind it with the pipes open (ADR 093), and a join would wait
//! for that program. Each thread ends when its pipe closes.
//!
//! The thread of a run can be gone before its next look at the cancel, because the exit of QuipClip
//! does not wait for it. Windows ends the process with QuipClip, but macOS and Linux let it run on
//! (ADR 093). So the process is in a [`ProcessSlot`], and the exit itself sends the kill.

use super::Failure;
use crate::ffmpeg::capabilities::smoke::kill_and_reap;
use crate::procutil::{self, command_without_console, Child};
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{ChildStdin, ChildStdout, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// How often a run looks at the cancel and at the time.
pub(super) const POLL: Duration = Duration::from_millis(20);

/// How long the exit waits for a start that is under way. A start takes some milliseconds, but one of
/// a program on a share that does not answer can hang.
const START_WAIT: Duration = Duration::from_millis(500);

/// The process of the decoder, for the exit of QuipClip. The decoder does one request at a time, and
/// a request has one process at a time, so there is one place.
///
/// The lock is never held during a start or during a wait for the end of a process, so the exit gets
/// it at once.
#[derive(Default)]
pub(in crate::mcp) struct ProcessSlot {
    state: Mutex<SlotState>,
    /// Notified at the end of each start.
    started: Condvar,
}

#[derive(Default)]
struct SlotState {
    /// Set by [`ProcessSlot::close`], and never taken back.
    closed: bool,
    /// True while a process starts that is not in `child` yet.
    starting: bool,
    child: Option<Child>,
}

impl ProcessSlot {
    /// Kill the process and refuse each later one. This does not wait for the end of the process.
    ///
    /// The first call waits for a start that is under way, for [`START_WAIT`] at most. When the start
    /// takes longer, its process gets the kill at the end of the start, if QuipClip still runs then.
    pub(in crate::mcp) fn close(&self) {
        self.close_within(START_WAIT);
    }

    fn close_within(&self, start_wait: Duration) {
        let mut state = self.lock();
        let was_closed = std::mem::replace(&mut state.closed, true);
        if !was_closed {
            state = self
                .started
                .wait_timeout_while(state, start_wait, |state| state.starting)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        if let Some(child) = &mut state.child {
            let _ = child.kill();
        }
    }

    fn is_closed(&self) -> bool {
        self.lock().closed
    }

    /// Start a process with `spawn` and keep it here until the drop of the [`Running`]. A close during
    /// the start leaves a process that is killed already.
    fn start(&self, spawn: impl FnOnce() -> io::Result<Child>) -> Result<Running<'_>, Failure> {
        {
            let mut state = self.lock();
            if state.closed {
                return Err(Failure::Canceled);
            }
            state.starting = true;
        }
        let spawned = spawn();
        let mut state = self.lock();
        state.starting = false;
        // The close goes on only after this function gave the lock back.
        self.started.notify_all();
        let mut child = spawned.map_err(|_| Failure::Unavailable)?;
        if state.closed {
            let _ = child.kill();
        }
        let (stdin, stdout) = (child.stdin.take(), child.stdout.take());
        state.child = Some(child);
        drop(state);
        Ok(Running {
            slot: self,
            stdin,
            stdout,
        })
    }

    /// Locks the state. A panic cannot leave it half changed, so a poisoned lock is still good.
    fn lock(&self) -> MutexGuard<'_, SlotState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What ends the work of a request early.
pub(super) struct Stop<'a> {
    cancel: &'a AtomicBool,
    deadline: Instant,
    slot: Arc<ProcessSlot>,
}

impl<'a> Stop<'a> {
    /// The processes get a slot of their own, which nothing closes.
    pub(super) fn new(cancel: &'a AtomicBool, limit: Duration) -> Self {
        Self {
            cancel,
            deadline: Instant::now() + limit,
            slot: Arc::default(),
        }
    }

    /// The close of `slot` also ends the work.
    pub(super) fn with_slot(self, slot: Arc<ProcessSlot>) -> Self {
        Self { slot, ..self }
    }

    pub(super) fn check(&self) -> Result<(), Failure> {
        self.check_canceled()?;
        if Instant::now() >= self.deadline {
            Err(Failure::Timeout)
        } else {
            Ok(())
        }
    }

    /// [`Self::check`] without the time limit, for the steps that a request does also after its time.
    pub(super) fn check_canceled(&self) -> Result<(), Failure> {
        if self.cancel.load(Ordering::SeqCst) || self.slot.is_closed() {
            Err(Failure::Canceled)
        } else {
            Ok(())
        }
    }
}

/// What a run gets on stdin: `head`, and then `length` bytes of `file` from its position on.
pub(super) struct Feed {
    pub(super) head: Vec<u8>,
    pub(super) file: File,
    pub(super) length: u64,
}

impl Feed {
    fn write_to(self, mut stdin: impl Write) -> io::Result<()> {
        stdin.write_all(&self.head)?;
        io::copy(&mut self.file.take(self.length), &mut stdin)?;
        Ok(())
    }
}

/// The process in the slot, with its pipes. The process ends with this value.
struct Running<'a> {
    slot: &'a ProcessSlot,
    stdin: Option<ChildStdin>,
    stdout: Option<ChildStdout>,
}

impl Running<'_> {
    /// The exit status, or `None` while the process runs.
    fn try_wait(&self) -> io::Result<Option<ExitStatus>> {
        let mut state = self.slot.lock();
        state.child.as_mut().map_or(Ok(None), Child::try_wait)
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        // The process leaves the slot only after the kill, so the exit misses none that runs.
        let child = {
            let mut state = self.slot.lock();
            if let Some(child) = &mut state.child {
                let _ = child.kill();
            }
            state.child.take()
        };
        // The wait for its end can take long, so it has no lock.
        if let Some(mut child) = child {
            let _ = kill_and_reap(&mut child);
        }
    }
}

fn start(name: &str, body: impl FnOnce() + Send + 'static) -> Result<(), Failure> {
    thread::Builder::new()
        .name(name.to_owned())
        .spawn(body)
        .map(drop)
        .map_err(|_| Failure::Unavailable)
}

/// Run `ffmpeg` with `arguments` and give what it writes to stdout, with `limit` bytes at most.
///
/// Its messages can hold the path of the source, so nothing reads its stderr, and it cannot write a
/// report.
pub(super) fn run(
    ffmpeg: &Path,
    arguments: &[String],
    feed: Option<Feed>,
    limit: u64,
    stop: &Stop<'_>,
) -> Result<Vec<u8>, Failure> {
    stop.check()?;
    let mut command = command_without_console(ffmpeg);
    command
        .args(arguments)
        .env_remove("FFREPORT")
        .stdin(if feed.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut running = stop.slot.start(|| procutil::spawn(&mut command))?;

    if let (Some(feed), Some(stdin)) = (feed, running.stdin.take()) {
        start("mcp-decode-stdin", move || {
            // FFmpeg closes the pipe when it has enough, so an error here says nothing.
            let _ = feed.write_to(stdin);
        })?;
    }
    let stdout = running.stdout.take().ok_or(Failure::DecodeFailed)?;
    let (sender, receiver) = mpsc::channel();
    start("mcp-decode-stdout", move || {
        let mut bytes = Vec::new();
        let read = stdout.take(limit.saturating_add(1)).read_to_end(&mut bytes);
        let _ = sender.send(read.map(|_| bytes));
    })?;

    let bytes = loop {
        match receiver.recv_timeout(POLL) {
            Ok(read) => break read.map_err(|_| Failure::DecodeFailed)?,
            Err(RecvTimeoutError::Timeout) => stop.check()?,
            Err(RecvTimeoutError::Disconnected) => return Err(Failure::DecodeFailed),
        }
    };
    if bytes.len() as u64 > limit {
        return Err(Failure::TooLarge);
    }
    // FFmpeg closed its stdout, so it is about to end.
    let status = loop {
        match running.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                stop.check()?;
                thread::sleep(Duration::from_millis(2));
            }
            Err(_) => return Err(Failure::DecodeFailed),
        }
    };
    if status.success() {
        Ok(bytes)
    } else if stop.slot.is_closed() {
        // The kill of the exit, and not a fault of the source that another try could avoid.
        Err(Failure::Canceled)
    } else {
        Err(Failure::DecodeFailed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: Duration = Duration::from_secs(10);

    /// A program with arguments that writes nothing and runs for longer than a test.
    fn hanging() -> (&'static Path, [String; 2]) {
        let (program, arguments) = if cfg!(windows) {
            ("cmd", ["/c", "ping -n 30 127.0.0.1 >NUL"])
        } else {
            ("/bin/sh", ["-c", "exec sleep 30"])
        };
        (Path::new(program), arguments.map(str::to_owned))
    }

    fn spawn_hanging() -> io::Result<Child> {
        let (program, arguments) = hanging();
        let mut command = command_without_console(program);
        command
            .args(arguments)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        procutil::spawn(&mut command)
    }

    /// Check that something else than `running` killed its process.
    fn assert_killed(running: &Running<'_>) {
        let started = Instant::now();
        let status = loop {
            if let Some(status) = running.try_wait().unwrap() {
                break status;
            }
            assert!(started.elapsed() < LIMIT, "the process still runs");
            thread::sleep(Duration::from_millis(2));
        };
        assert!(!status.success());
    }

    #[test]
    fn the_exit_kills_a_process_that_hangs_before_its_first_output() {
        let slot = ProcessSlot::default();
        let running = slot.start(spawn_hanging).unwrap();
        assert!(running.try_wait().unwrap().is_none());
        // No run looks at the slot here, so only the close can send the kill.
        slot.close();
        assert_killed(&running);
        // An exit passes through more than one handler.
        slot.close();
    }

    #[test]
    fn the_exit_cancels_a_run_and_no_later_process_starts() {
        let slot: Arc<ProcessSlot> = Arc::default();
        let cancel = AtomicBool::new(false);
        let stop = Stop::new(&cancel, LIMIT).with_slot(Arc::clone(&slot));
        let (program, arguments) = hanging();
        let decode = || run(program, &arguments, None, 10, &stop);
        let output = thread::scope(|scope| {
            let worker = scope.spawn(decode);
            let started = Instant::now();
            while slot.lock().child.is_none() && started.elapsed() < LIMIT {
                thread::sleep(Duration::from_millis(1));
            }
            slot.close();
            worker.join().unwrap()
        });
        assert_eq!(output, Err(Failure::Canceled));
        assert!(slot.lock().child.is_none());

        assert_eq!(decode(), Err(Failure::Canceled));
        let later = slot.start(|| panic!("a process started after the exit"));
        assert_eq!(later.err(), Some(Failure::Canceled));
    }

    #[test]
    fn the_exit_waits_for_a_start_that_is_under_way() {
        let slot = &ProcessSlot::default();
        let began = Instant::now();
        thread::scope(|scope| {
            let running = slot.start(|| {
                let closing = scope.spawn(move || slot.close_within(LIMIT));
                while !slot.is_closed() {
                    thread::sleep(Duration::from_millis(1));
                }
                assert!(!closing.is_finished(), "the close did not wait");
                spawn_hanging()
            });
            assert_killed(&running.unwrap());
        });
        assert!(began.elapsed() < LIMIT, "the start did not end the wait");
    }

    #[test]
    fn a_start_that_ends_after_the_wait_of_the_exit_leaves_no_process() {
        let slot = ProcessSlot::default();
        let running = slot.start(|| {
            slot.close_within(Duration::ZERO);
            spawn_hanging()
        });
        assert_killed(&running.unwrap());
    }

    #[test]
    fn a_process_leaves_the_slot_at_the_end_of_its_run() {
        let slot = ProcessSlot::default();
        drop(slot.start(spawn_hanging).unwrap());
        assert!(slot.lock().child.is_none());
        // A start that fails leaves nothing that a close waits for.
        let failed = slot.start(|| Err(io::Error::other("no program")));
        assert_eq!(failed.err(), Some(Failure::Unavailable));
        assert!(!slot.lock().starting);
        assert!(slot.start(spawn_hanging).is_ok());
    }
}
