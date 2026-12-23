//! The two processes of a recognition, and the threads that read their error output (ADR 085,
//! "The processes of a recognition", with the rules of control of ADR 061).
//!
//! - [`Supervised`] holds one started process. It polls the process with `try_wait` and sends
//!   the kill, each under the lock of the process for that one call: no lock is held for a start,
//!   for a wait or for a pipe. The pipes are taken out of the process before it goes into its
//!   lock.
//! - [`Probe`] lets another thread poll the process once, under the same lock for that one call,
//!   and decides an end as [`Supervised::poll`] does. The pump uses it ([`Supervised::probe`]).
//! - A process is released only when the system confirms its end: an exit status, or `ECHILD`
//!   for a process that the system holds no more ([`is_gone`]). When a [`Supervised`] drops
//!   before that, as on an early return, a failure, a cancel or a panic, it kills the process
//!   and gives it to a thread that kills and reaps it ([`reap`]). When the system refuses that
//!   thread, the process goes to the list [`Unreaped`], and the job thread reaps it after it sent
//!   the end of the job.
//! - [`Tail`] keeps the end of the error output of a process: at most [`STDERR_TAIL`] bytes, as
//!   text, which start at a character.

use crate::ffmpeg::waveform::registry::JobHandle;
use crate::procutil::{self, Child};
use std::io::{self, Read};
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

/// The most bytes of the end of the error output of a process that a failure keeps, as text
/// (ADR 085, "The processes of a recognition"). The bound holds after the conversion to UTF-8.
pub const STDERR_TAIL: usize = 64 * 1024;

/// The bytes of one read of the error output.
const STDERR_CHUNK: usize = 8 * 1024;

/// How often a thread that reaps a killed process sends the kill again and polls it.
pub const REAP_POLL: Duration = Duration::from_millis(50);

/// The name of the thread that reaps a killed process.
pub const REAP_THREAD: &str = "speech-recognition-reap";

/// `ECHILD` on macOS and on Linux: the process is not a child that the system holds.
#[cfg(unix)]
const ECHILD: i32 = 10;

/// Sends the kill to a process. The application sends `Child::kill`, and a test sends a kill
/// that a process survives.
pub type Kill = dyn Fn(&mut Child) -> io::Result<()> + Send + Sync;

/// Starts a named thread. The application starts a thread of the system, and a test refuses one
/// by its name.
pub type StartThread = dyn Fn(&str, Box<dyn FnOnce() + Send>) -> io::Result<()> + Send + Sync;

/// Starts a process. The application calls `procutil::spawn`, and a test also cancels the job or
/// takes a lock during the start.
pub type Spawn = dyn Fn(&mut Command) -> io::Result<Child> + Send + Sync;

/// The calls of the system that a test changes.
pub struct Hooks {
    pub kill: Box<Kill>,
    pub start_thread: Box<StartThread>,
    pub spawn: Box<Spawn>,
}

impl Hooks {
    /// The calls of the system itself.
    #[must_use]
    pub fn system() -> Arc<Self> {
        Arc::new(Self {
            kill: Box::new(Child::kill),
            start_thread: Box::new(start_named_thread),
            spawn: Box::new(procutil::spawn),
        })
    }
}

/// Starts a named thread of the system.
pub fn start_named_thread(name: &str, body: Box<dyn FnOnce() + Send>) -> io::Result<()> {
    thread::Builder::new()
        .name(name.to_owned())
        .spawn(body)
        .map(|_| ())
}

/// The killed processes that no thread reaps, because the system refused that thread. The job
/// thread reaps them after it sent the end of the job ([`reap_each`]).
pub type Unreaped = Arc<Mutex<Vec<Arc<Mutex<Child>>>>>;

/// What a poll of a process found.
#[derive(Debug)]
pub enum Polled {
    Running,
    /// The process exited with this status, and the system reaped it.
    Exited(ExitStatus),
    /// The system holds no such child (`ECHILD`), so the process ended and its status is lost.
    Gone,
    /// The status could not be read, with the error of the system. The process can still live.
    Unknown(String),
}

/// One process of a recognition, from its start until the system confirms its end. See the
/// module doc.
pub struct Supervised<'a> {
    child: Arc<Mutex<Child>>,
    handle: &'a JobHandle,
    hooks: &'a Arc<Hooks>,
    unreaped: &'a Unreaped,
    /// True once a poll found that the system holds the process no more.
    ended: bool,
}

impl<'a> Supervised<'a> {
    /// Hold `child`, which `handle` adopts, so a cancel and the exit of the application kill it.
    /// A process that starts after a cancel gets the kill at once.
    pub fn adopt(
        child: Child,
        handle: &'a JobHandle,
        hooks: &'a Arc<Hooks>,
        unreaped: &'a Unreaped,
    ) -> Self {
        let child = Arc::new(Mutex::new(child));
        handle.adopt(Arc::clone(&child));
        Self {
            child,
            handle,
            hooks,
            unreaped,
            ended: false,
        }
    }

    /// Poll the process once, without waiting. After an end, this gives [`Polled::Gone`].
    pub fn poll(&mut self) -> Polled {
        if self.ended {
            return Polled::Gone;
        }
        let polled = self
            .child
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .try_wait();
        if is_gone(&polled) {
            self.ended = true;
            self.handle.release(&self.child);
        }
        match polled {
            Ok(Some(status)) => Polled::Exited(status),
            Ok(None) => Polled::Running,
            Err(error) if is_no_child(&error) => Polled::Gone,
            Err(error) => Polled::Unknown(error.to_string()),
        }
    }

    /// Send the kill to the process when it has not ended, without waiting.
    pub fn kill(&mut self) {
        if self.ended {
            return;
        }
        let mut child = self.child.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = (self.hooks.kill)(&mut child);
    }

    /// A [`Probe`] of this process, for another thread.
    pub fn probe(&self) -> Probe {
        Probe(Arc::clone(&self.child))
    }
}

/// A look at the end of a process from another thread than its supervisor: the pump uses it
/// (`super::pump`).
pub struct Probe(Arc<Mutex<Child>>);

impl Probe {
    /// True when the system holds the process no more ([`is_gone`]), as [`Supervised::poll`]
    /// decides it. This takes the lock of the process for one `try_wait` only. The probe agrees
    /// with a later poll of the supervisor: `try_wait` keeps an exit status that it read, so that
    /// poll gives the same exit, and a process that the system knows no more gives `ECHILD` to
    /// each poll. A status that cannot be read is no end, as for that poll.
    pub fn ended(&self) -> bool {
        is_gone(
            &self
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .try_wait(),
        )
    }
}

impl Drop for Supervised<'_> {
    /// Kill a process that has not ended, and reap it if it ended. One that the system still
    /// holds goes to a thread that reaps it, or to [`Unreaped`] when the system refuses that
    /// thread. The handle forgets the process, which no longer holds the job.
    fn drop(&mut self) {
        if !self.ended {
            self.kill();
            let _ = self.poll();
        }
        if self.ended {
            return;
        }
        self.handle.release(&self.child);
        let child = Arc::clone(&self.child);
        let hooks = Arc::clone(self.hooks);
        let started =
            (self.hooks.start_thread)(REAP_THREAD, Box::new(move || reap(&child, &hooks.kill)));
        if started.is_err() {
            self.unreaped
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(Arc::clone(&self.child));
        }
    }
}

/// Send the kill to `child` and poll it until the system holds it no more ([`is_gone`]). This
/// ends only then: a process that survives each kill keeps the thread.
pub fn reap(child: &Mutex<Child>, kill: &Kill) {
    loop {
        {
            let mut locked = child.lock().unwrap_or_else(PoisonError::into_inner);
            let polled = locked.try_wait();
            if is_gone(&polled) {
                return;
            }
            let _ = kill(&mut locked);
        }
        thread::sleep(REAP_POLL);
    }
}

/// Reap the processes of `unreaped`. The job thread calls it after it sent the end of the job.
///
/// Each pass polls every process that is left, sends the kill again to each one that runs, and
/// removes only a process whose end the system confirms ([`is_gone`]). So a process that survives
/// each kill keeps the thread, and does not keep another process of the list unreaped. The lock of
/// the list is held only to take the list.
pub fn reap_each(unreaped: &Unreaped, kill: &Kill) {
    let mut children =
        std::mem::take(&mut *unreaped.lock().unwrap_or_else(PoisonError::into_inner));
    loop {
        children.retain(|child| {
            let mut locked = child.lock().unwrap_or_else(PoisonError::into_inner);
            if is_gone(&locked.try_wait()) {
                return false;
            }
            let _ = kill(&mut locked);
            true
        });
        if children.is_empty() {
            return;
        }
        thread::sleep(REAP_POLL);
    }
}

/// True when a poll of the status of a process shows that the system holds it no more: the
/// process exited and is reaped, or the system knows no such child (`ECHILD`). Any other error
/// can pass, so the process stays held and the poll comes again.
pub fn is_gone(polled: &io::Result<Option<ExitStatus>>) -> bool {
    match polled {
        Ok(status) => status.is_some(),
        Err(error) => is_no_child(error),
    }
}

#[cfg(unix)]
fn is_no_child(error: &io::Error) -> bool {
    error.raw_os_error() == Some(ECHILD)
}

/// Windows has no `ECHILD`: the handle of the process stays valid until the drop of the child.
#[cfg(not(unix))]
fn is_no_child(_: &io::Error) -> bool {
    false
}

/// The end of the error output of one process, which a reader thread fills as it reads.
#[derive(Default)]
pub struct Tail {
    /// The last bytes of the output: at most [`STDERR_TAIL`].
    bytes: Mutex<Vec<u8>>,
    /// True once the read ended.
    ended: AtomicBool,
}

impl Tail {
    /// Read `stderr` to its end, and keep its last [`STDERR_TAIL`] bytes as it reads. The lock is
    /// held only to keep the bytes of one read, never during a read.
    pub fn read(&self, mut stderr: impl Read) {
        let mut buffer = [0u8; STDERR_CHUNK];
        loop {
            let count = match stderr.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            let mut bytes = self.bytes.lock().unwrap_or_else(PoisonError::into_inner);
            bytes.extend_from_slice(&buffer[..count]);
            if bytes.len() > STDERR_TAIL {
                let excess = bytes.len() - STDERR_TAIL;
                bytes.drain(..excess);
            }
        }
        self.ended.store(true, Ordering::SeqCst);
    }

    /// True once the read of the error output ended.
    pub fn ended(&self) -> bool {
        self.ended.load(Ordering::SeqCst)
    }

    /// The bytes kept so far, as text: at most [`STDERR_TAIL`] bytes, which start at a character.
    pub fn text(&self) -> String {
        let bytes = self
            .bytes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        tail_text(&bytes)
    }
}

/// The end of `bytes` as text: at most [`STDERR_TAIL`] bytes, which start at a character.
///
/// The cut of the bytes can split a character, and the conversion writes each sequence that is
/// not UTF-8 as one U+FFFD of 3 bytes, which can be longer than that sequence. So the bound comes
/// after the conversion.
pub fn tail_text(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut start = text.len().saturating_sub(STDERR_TAIL);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    text[start..].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tail_keeps_the_end_and_its_bound_holds_after_the_conversion() {
        let tail = Tail::default();
        let mut output = vec![b'x'; 10];
        output.extend(std::iter::repeat_n(b'a', STDERR_TAIL));
        tail.read(&output[..]);
        assert_eq!(tail.text(), "a".repeat(STDERR_TAIL));

        // Bytes that are not UTF-8 grow in the conversion: each one becomes U+FFFD of 3 bytes.
        let tail = Tail::default();
        tail.read(&vec![0xff; STDERR_TAIL][..]);
        let text = tail.text();
        assert!(text.len() <= STDERR_TAIL, "{}", text.len());
        assert!(text.chars().all(|ch| ch == '\u{fffd}'));
        assert_eq!(text.len(), STDERR_TAIL / 3 * 3);

        // A cut inside a character starts the text at the next character.
        let mut split = vec![0xa0];
        split.extend("é".repeat(STDERR_TAIL / 2 - 1).bytes());
        split.push(b'z');
        let text = tail_text(&split);
        assert!(text.len() <= STDERR_TAIL);
        assert!(text.ends_with('z'));
    }

    #[cfg(unix)]
    #[test]
    fn echild_and_an_exit_status_are_an_end_and_other_errors_are_not() {
        use std::os::unix::process::ExitStatusExt;
        assert!(is_gone(&Ok(Some(ExitStatus::from_raw(0)))));
        assert!(!is_gone(&Ok(None)));
        assert!(is_gone(&Err(io::Error::from_raw_os_error(ECHILD))));
        assert!(!is_gone(&Err(io::Error::from_raw_os_error(4))));
        assert!(!is_gone(&Err(io::Error::other("unknown"))));
    }
}
