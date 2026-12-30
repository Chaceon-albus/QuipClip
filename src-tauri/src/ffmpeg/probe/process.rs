//! The child process of a probe: its deadline, its cancel, its bounded reads and its end, and
//! several runs at the same time.
//!
//! Every ffprobe of the parent module and of its children runs through [`run_probe_process_with`].

use super::{ProbeEnd, ProbeError, ProbeExit, ProbeParseError, ProbeRun};
use crate::ffmpeg::capabilities::smoke::{kill_and_reap, read_capped, start_drain};
use crate::procutil::{self, command_without_console};
use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::process::{ChildStdout, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

/// The largest number of stdout bytes one probe retains.
///
/// `Command::output()` kept no bound at all here. This one exists so a child that never
/// stops writing cannot exhaust memory, and it is set far above any real answer: the JSON of
/// `-show_format -show_streams` is a few kilobytes for an ordinary file and stays well under
/// a megabyte even for a container with an unusual number of streams. A truncated answer is
/// not silently accepted -- it is invalid JSON, so it reports [`ProbeError::Parse`].
///
/// The frames of [`super::probe_audio_gaps`] are about 3 MB for each hour of audio. That read keeps
/// none of its answer, so this limit does not apply to it (ADR 096).
pub(super) const STDOUT_CAPTURE_LIMIT: usize = 16 * 1024 * 1024;

/// The largest number of stderr bytes one probe retains, matching the smoke path's cap.
///
/// This is a **head** cap: [`read_capped`] keeps the first 8 KiB. `capabilities::smoke`'s
/// `STDERR_CAPTURE_LIMIT` is the same head cap of the same size, and `ffmpeg::export::process`'s
/// is a **tail** cap. The three are separate constants on purpose: they no longer bound the same
/// end of a stream, so one shared constant would assert an equality that is not true.
const STDERR_CAPTURE_LIMIT: usize = 8 * 1024;

/// [`super::finish_probe_run`] with the parse of the answer passed in, so the probe of a source and
/// the probe of an export output share one account of the ways a run can fail.
///
/// A canceled run is not parsed, as a run killed at the deadline is not: a killed probe
/// answered nothing.
pub(super) fn finish_probe_run_with<T>(
    run: ProbeRun,
    timeout: Duration,
    parse: impl FnOnce(&[u8]) -> Result<T, ProbeParseError>,
) -> Result<T, ProbeError> {
    let stderr = answered(run.end, run.stderr, timeout)?;
    parse(&run.stdout).map_err(|source| ProbeError::Parse { source, stderr })
}

/// The stderr of a run that ended with an answer, or the failure that its end reports. A refused
/// answer is one too: what the reader returned holds the reason.
pub(in crate::ffmpeg) fn answered(
    end: ProbeEnd,
    stderr: Vec<u8>,
    timeout: Duration,
) -> Result<Vec<u8>, ProbeError> {
    match end {
        ProbeEnd::Exited(ProbeExit { success: true, .. }) | ProbeEnd::Refused => Ok(stderr),
        ProbeEnd::Exited(ProbeExit { code, .. }) => Err(ProbeError::ProcessFailed { code, stderr }),
        ProbeEnd::TimedOut => Err(ProbeError::TimedOut { timeout, stderr }),
        ProbeEnd::Canceled => Err(ProbeError::Canceled),
    }
}

/// [`run_probe_process_with`] with a capture of stdout, which is how every probe reads its answer but
/// [`super::probe_audio_gaps`] and those of [`crate::ffmpeg::pictures`].
pub(super) fn run_probe_process(
    program: &Path,
    args: &[&OsStr],
    timeout: Duration,
    poll: Duration,
    cancel: Option<&AtomicBool>,
) -> io::Result<ProbeRun> {
    let stops = cancel.as_slice();
    let run = run_probe_process_with(program, args, timeout, poll, stops, |stdout, _| {
        read_capped(stdout, STDOUT_CAPTURE_LIMIT)
    })?;
    Ok(ProbeRun {
        end: run.end,
        stdout: run.stdout.unwrap_or_default(),
        stderr: run.stderr,
    })
}

/// Run `program` with `args`, killing it if it has not finished by `timeout` after the call, read
/// its stdout with `read_stdout`, and capture its stderr.
///
/// The time counts from the call. So the start of the process is in it, and so is the wait for
/// other starts in [`procutil::spawn`]. With a count from the end of the start, a run of
/// [`super::probe_audio_gaps`] could go on after the deadline of its read. Nothing stops a start
/// that hangs.
///
/// This is `capabilities::smoke::run_with_timeout` with a reader of stdout added. That runner
/// discards stdout, and a probe's whole answer arrives on stdout, so it cannot be called
/// here as it stands; the drain discipline it documents is reproduced exactly, and its
/// `read_capped` is shared rather than copied. The two runners should become one once that
/// one grows a stdout capture of its own.
///
/// Both pipes are drained on their own threads from the moment the child spawns. That is a
/// correctness requirement, not an optimization: a child that fills either pipe's operating
/// system buffer blocks in its own write and never exits, and an undrained pipe would then
/// produce a false timeout. Killing the child closes both of its ends: `kill_and_reap` runs on
/// each exit from the polling loop that did not already collect the child's status.
///
/// A program that the child started can hold the pipes open after the child ended. So the polling
/// loop also waits for the two threads, with the same deadline and the same flags. After a kill,
/// the run waits [`READERS_WAIT`] for them. A thread that still reads then ends on its own at the
/// end of its pipe, and the run has no output of it.
///
/// A drain thread that the system does not start ends the run before the polling loop, with
/// the error of the thread. The child is killed and reaped first, as `start_drain` states. A
/// stdout drain that already started is not joined then: it ends on its own at the end of the
/// closed pipe.
///
/// The flags `stops` are read at every poll, after the exit status and before the deadline. When
/// one of them is set, it ends the child as the deadline does, and the run reports
/// [`ProbeEnd::Canceled`]. A child that exited in the same poll, with its output read, still reports
/// its exit.
///
/// `read_stdout` runs on the drain thread of stdout and must read the pipe to its end, for the
/// reason above. It gets a flag too. When it sets that flag, or panics, the run ends the child in
/// the same way and reports [`ProbeEnd::Refused`]. The run has no `stdout` after a panic.
pub(in crate::ffmpeg) fn run_probe_process_with<T: Send + 'static>(
    program: &Path,
    args: &[&OsStr],
    timeout: Duration,
    poll: Duration,
    stops: &[&AtomicBool],
    read_stdout: impl FnOnce(ChildStdout, &AtomicBool) -> T + Send + 'static,
) -> io::Result<ProbeRun<Option<T>>> {
    let deadline = Instant::now() + timeout;
    let mut child = procutil::spawn(
        command_without_console(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )?;

    let stdout = child
        .stdout
        .take()
        .expect("stdout was requested as piped above");
    let stderr = child
        .stderr
        .take()
        .expect("stderr was requested as piped above");
    // A drain thread that does not start kills and reaps the child before the error returns. A
    // stdout drain that already started then ends on its own at the end of the closed pipe.
    let refused = Arc::new(AtomicBool::new(false));
    let stdout_thread = start_drain(&mut child, "probe-stdout", {
        let refused = Arc::clone(&refused);
        move || {
            let _guard = FailOnPanic(&refused);
            read_stdout(stdout, &refused)
        }
    })?;
    let stderr_thread = start_drain(&mut child, "probe-stderr", move || {
        read_capped(stderr, STDERR_CAPTURE_LIMIT)
    })?;

    // The polling below returns its `Result` rather than using `?` in this function, so that
    // every path out of it -- the error paths included -- still ends the child before this function
    // returns. A failed `try_wait` that returned early would leave a live, unreaped `ffprobe`. On
    // Unix, dropping a `Child` neither kills nor reaps it, so nothing later would end it.
    let readers_ended = || stdout_thread.is_finished() && stderr_thread.is_finished();
    let polled = (|| -> io::Result<Result<ExitStatus, ProbeEnd>> {
        let mut exited = None;
        loop {
            if exited.is_none() {
                exited = child.try_wait()?;
            }
            if let Some(status) = exited.filter(|_| readers_ended()) {
                return Ok(Ok(status));
            }
            if stops.iter().any(|flag| flag.load(Ordering::SeqCst)) {
                return Ok(Err(ProbeEnd::Canceled));
            }
            if refused.load(Ordering::SeqCst) {
                return Ok(Err(ProbeEnd::Refused));
            }
            if Instant::now() >= deadline {
                return Ok(Err(ProbeEnd::TimedOut));
            }
            // The threads normally end some microseconds behind the child.
            thread::sleep(if exited.is_some() {
                poll.min(Duration::from_millis(1))
            } else {
                poll
            });
        }
    })();

    // Only the first arm surely has a child the polling already reaped. The deadline, the cancel, the
    // refusal and the failed-`try_wait` arms can leave a process that still runs, so each one ends it
    // here, before the wait for the threads below.
    let end = match polled {
        Ok(Ok(status)) => Ok(ProbeEnd::Exited(ProbeExit {
            code: status.code(),
            success: status.success(),
        })),
        Ok(Err(end)) => kill_and_reap(&mut child).map(|()| end),
        Err(error) => {
            // The polling failure is what this run reports, so the result of the kill has nowhere to
            // go.
            let _ = kill_and_reap(&mut child);
            Err(error)
        }
    };

    let waited = Instant::now();
    while !readers_ended() && waited.elapsed() < READERS_WAIT {
        thread::sleep(Duration::from_millis(1));
    }
    let stdout = finished(stdout_thread);
    let stderr = finished(stderr_thread).unwrap_or_default();

    Ok(ProbeRun {
        end: end?,
        stdout,
        stderr,
    })
}

/// How long a run waits for its two threads after it killed its child ([`run_probe_process_with`]).
const READERS_WAIT: Duration = Duration::from_secs(2);

/// What `thread` returned, or `None` when it panicked or still runs. It never waits.
fn finished<T>(thread: thread::JoinHandle<T>) -> Option<T> {
    thread.is_finished().then(|| thread.join().ok()).flatten()
}

/// Sets its flag when the thread that holds it unwinds, so a run that panics stops the others as
/// a failure does.
///
/// The run of [`run_probe_process_with`] uses it for the reader of stdout too, so a panic there
/// ends the run as a refusal does.
struct FailOnPanic<'a>(&'a AtomicBool);

impl Drop for FailOnPanic<'_> {
    fn drop(&mut self) {
        if thread::panicking() {
            self.0.store(true, Ordering::SeqCst);
        }
    }
}

/// Run `run` on each of `jobs` with at most `workers` runs at the same time, and return the answers
/// in the order of `jobs`.
///
/// After an `Err`, a panic of a run or a set `cancel`, no new run starts, and each job that did not
/// start answers `None`. A run that works already ends as `run` decides: a probe run reads
/// `cancel` too. `run` also gets a flag that is set after an `Err` or a panic, and a probe run ends
/// at once then. A panic of a run reaches the caller when every worker has stopped.
pub(in crate::ffmpeg) fn run_in_order<J: Sync, T: Send, E: Send>(
    jobs: &[J],
    workers: usize,
    cancel: &AtomicBool,
    run: impl Fn(&J, &AtomicBool) -> Result<T, E> + Sync,
) -> Vec<Option<Result<T, E>>> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let failed = AtomicBool::new(false);
    let answers: Vec<std::sync::Mutex<Option<Result<T, E>>>> =
        jobs.iter().map(|_| std::sync::Mutex::new(None)).collect();
    thread::scope(|scope| {
        for _ in 0..workers.clamp(1, jobs.len().max(1)) {
            scope.spawn(|| {
                let _guard = FailOnPanic(&failed);
                loop {
                    let index = next.fetch_add(1, Ordering::SeqCst);
                    let Some(job) = jobs.get(index) else {
                        break;
                    };
                    if failed.load(Ordering::SeqCst) || cancel.load(Ordering::SeqCst) {
                        break;
                    }
                    let answer = run(job, &failed);
                    if answer.is_err() {
                        failed.store(true, Ordering::SeqCst);
                    }
                    *answers[index]
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(answer);
                }
            });
        }
    });
    answers
        .into_iter()
        .map(|answer| {
            answer
                .into_inner()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        })
        .collect()
}
