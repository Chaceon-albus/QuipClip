//! The probe service of the Apple worker (ADR 085, "The engines" and "Cancel and exit").
//!
//! A probe starts `quipclip-speech-apple --probe` and reads its one line ([`super::probe`]). The
//! service holds these rules:
//!
//! - At most one process of the worker lives at a time. The probe counts as running from its
//!   reservation until its thread ends. The service knows the process from its publish, right
//!   after its start, until its reap. A process that the service killed and that has not ended
//!   yet still counts: until its reap, a request that would start a probe gets a failure
//!   ([`ProbeFailureKind::StillRunning`]) and starts no process. When the system refuses the
//!   thread that reaps a killed process, the probe thread reaps it after it gives its result. A
//!   request that would start a probe also looks at the process itself, as for a probe thread
//!   that stopped on a panic.
//! - A probe has a limit of [`PROBE_LIMIT`] from the moment that the service reserves it, so the
//!   lookup of the worker and its start count. The service accepts a result only when the worker
//!   exited and its output ended within the limit. It kills a probe that runs longer and reaps it.
//! - A request that comes while a probe runs waits for that probe and gets its result, also a
//!   request with `refresh`. Each probe has a result of its own, so a request never gets the
//!   result of a later probe.
//! - A request waits at most [`END_GRACE`] after the limit of its probe. The thread of a probe
//!   ends within that time unless the system holds it, as in the start of a process. A request
//!   that waits longer gets a failure, and the probe stays the one that runs until its thread ends.
//! - The service keeps the last result for the life of the process. A request without `refresh`
//!   gets it when no probe runs, and only the first request starts a probe.
//! - A request with `refresh` starts a new probe when no probe runs.
//! - The exit handler of ADR 017 calls [`ProbeService::close_for_exit`]. After it, the service
//!   reserves no probe, and the exit kills the process that the service knows. It waits neither
//!   for the end of the process nor for a start that is under way. The service knows a process
//!   only after its publish. The probe thread looks under the lock of the service whether the
//!   exit came, and then starts the process outside that lock. After the start, it publishes the
//!   process under that lock and looks again. When the exit came, the thread kills the process
//!   at once and the probe fails. So a probe that passed its first look before the exit can
//!   start its process after `close_for_exit` returned, and QuipClip can end before the publish.
//!   The process then outlives QuipClip. It ends by itself only when it comes to its write of the
//!   probe line: the write to the closed pipe fails with EPIPE, and it exits with 2. A process
//!   that hangs before that write, as in a call of the Speech framework that does not return,
//!   outlives QuipClip with no limit. After the exit, the service starts no probe: a request
//!   gets the last result, or a failure when there is none.
//!
//! A failed probe has a [`ProbeFailure`]: the worker could not start, the probe ran too long, the
//! exit stopped it, the worker exited with a status other than 0, its output was not one probe
//! line, or an earlier worker still lives. Each failure that the service makes writes one log line
//! with its cause and the end of the stderr of the worker, with each line break written as `\r`
//! or `\n`. The service writes the line after it gives the result to the requests that wait, so a
//! log that blocks does not hold them.
//!
//! [`ProbeService::outcome`] blocks until the probe ends, at most [`END_GRACE`] more than the
//! limit. Call it on a thread that may block, such as a blocking task of the async runtime, and
//! not on the thread of the event loop.
//!
//! The service is not specific to macOS. On another target, the command never calls it
//! ([`super::SUPPORTED`]), and on macOS the version check keeps it from starting the worker on a
//! version before 26.0 ([`super::version`]).

use super::probe::{parse_probe_output, ProbeReport, MAX_PROBE_OUTPUT};
use crate::procutil::{self, command_without_console, Child};
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{ChildStderr, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// The longest time that a probe may run (ADR 085). A probe on the test computer of ADR 085 ended
/// in well under a second.
pub const PROBE_LIMIT: Duration = Duration::from_secs(10);

/// How long a request waits for a probe after its limit. After the limit, the thread of a probe
/// needs at most [`EXIT_POLL`], [`REAP_WAIT`] and [`OUTPUT_WAIT`] to end.
pub const END_GRACE: Duration = Duration::from_secs(3);

/// How often the probe thread looks for the exit of the worker.
const EXIT_POLL: Duration = Duration::from_millis(10);

/// How long the probe thread waits for the end of a worker that it killed, before it gives the
/// worker to a thread that reaps it later.
const REAP_WAIT: Duration = Duration::from_secs(1);

/// How long the probe thread waits for the end of stderr after the end of the worker. A pipe
/// stays open longer only when a child of the worker holds it.
const OUTPUT_WAIT: Duration = Duration::from_secs(1);

/// The most bytes of the end of stderr that a failed probe keeps, as text. The bound holds
/// before the escapes of the log line: there each `\r` and `\n` takes two bytes, so the stderr
/// part of a log line can have up to twice as many bytes.
const STDERR_TAIL: usize = 4096;

/// How often a thread that reaps a killed worker later looks again.
const REAP_LATER_POLL: Duration = Duration::from_millis(50);

/// `ECHILD` on macOS and on Linux: the process is not a child that the system holds.
#[cfg(unix)]
const ECHILD: i32 = 10;

/// The names of the threads of the service. A test refuses one of them by its name.
const PROBE_THREAD: &str = "speech-apple-probe";
const STDOUT_THREAD: &str = "speech-apple-probe-out";
const STDERR_THREAD: &str = "speech-apple-probe-err";
const REAP_THREAD: &str = "speech-apple-probe-reap";

/// The result of one probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeOutcome {
    /// The worker wrote one probe line and exited with 0, within the limit.
    Report(ProbeReport),
    Failed(ProbeFailure),
}

/// Why a probe failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeFailureKind {
    /// The worker is at no place that this build looks at, or its process did not start.
    StartFailed,
    /// The probe ran longer than the limit, or a request waited longer than [`END_GRACE`] after
    /// the limit.
    TimedOut,
    /// The exit handler killed the probe, or the service had already closed.
    Closed,
    /// The worker exited with a status other than 0, or the service could not read its status.
    Exited,
    /// stdout was not one probe line, or could not be read.
    InvalidOutput,
    /// The process of an earlier probe did not end after its kill. No new probe starts until it
    /// ends.
    StillRunning,
    /// The probe stopped on an internal error of QuipClip, such as a thread that did not start.
    Internal,
}

/// A probe that failed, with the text for the log line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeFailure {
    pub kind: ProbeFailureKind,
    /// What went wrong, in English (ADR 011). It goes to the log, and the command gives it with
    /// `probeFailed`.
    pub detail: String,
    /// The end of the stderr of the worker, at most [`STDERR_TAIL`] bytes, or empty. It goes to
    /// the log only.
    pub stderr: String,
}

impl ProbeFailure {
    fn new(kind: ProbeFailureKind, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
            stderr: String::new(),
        }
    }
}

fn failed(kind: ProbeFailureKind, detail: impl Into<String>) -> ProbeOutcome {
    ProbeOutcome::Failed(ProbeFailure::new(kind, detail))
}

fn timed_out(limit: Duration) -> ProbeOutcome {
    failed(
        ProbeFailureKind::TimedOut,
        format!("the probe ran longer than {} ms", limit.as_millis()),
    )
}

/// Makes the command of one probe: the program and its arguments. The service sets the three
/// standard streams. A test gives a program of its own.
pub type Launch = Box<dyn Fn() -> io::Result<Command> + Send + Sync>;

/// Sends the kill to the process of a worker.
type Kill = Box<dyn Fn(&mut Child) -> io::Result<()> + Send + Sync>;

/// Writes one line to the log.
type Log = Box<dyn Fn(&str) + Send + Sync>;

/// Starts a thread of the service with its name: the thread of a probe, a reader of a pipe of
/// the worker, or the thread that reaps a killed worker.
type StartThread = Box<dyn Fn(&str, Box<dyn FnOnce() + Send>) -> io::Result<()> + Send + Sync>;

/// Starts a named thread of the system.
fn start_named_thread(name: &str, body: Box<dyn FnOnce() + Send>) -> io::Result<()> {
    thread::Builder::new()
        .name(name.to_owned())
        .spawn(body)
        .map(|_| ())
}

/// The probe service. The application keeps one in an `Arc` (see the module doc).
pub struct ProbeService {
    launch: Launch,
    limit: Duration,
    grace: Duration,
    /// The application sends `Child::kill`. A test sends a kill that a process survives.
    kill: Kill,
    /// The application writes to stderr. A test keeps the lines.
    log: Log,
    /// The application starts a named thread. A test refuses a thread.
    start_thread: StartThread,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The result of the last probe that ended.
    last: Option<ProbeOutcome>,
    /// The probe that runs, from its reservation until its thread gives its result.
    current: Option<Arc<Run>>,
    /// The process of the worker, from its publish after its start until its reap.
    worker: Option<Arc<Mutex<Child>>>,
    /// Set by [`ProbeService::close_for_exit`].
    closed: bool,
}

/// One probe: its deadline and its result.
struct Run {
    deadline: Instant,
    outcome: Mutex<Option<ProbeOutcome>>,
    ended: Condvar,
    /// True once a request wrote the log line of a probe that did not end in time.
    overdue_logged: AtomicBool,
}

impl Run {
    fn new(deadline: Instant) -> Self {
        Self {
            deadline,
            outcome: Mutex::new(None),
            ended: Condvar::new(),
            overdue_logged: AtomicBool::new(false),
        }
    }

    fn finish(&self, outcome: ProbeOutcome) {
        *self.outcome.lock().unwrap_or_else(PoisonError::into_inner) = Some(outcome);
        self.ended.notify_all();
    }

    /// The result of this probe, or `None` when it has not come by `bound`.
    fn wait_until(&self, bound: Instant) -> Option<ProbeOutcome> {
        let mut outcome = self.outcome.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(outcome) = outcome.as_ref() {
                return Some(outcome.clone());
            }
            let now = Instant::now();
            if now >= bound {
                return None;
            }
            outcome = self
                .ended
                .wait_timeout(outcome, bound - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

impl ProbeService {
    /// A service that starts each probe with `launch`, and kills a probe after `limit`.
    #[must_use]
    pub fn new(launch: Launch, limit: Duration) -> Self {
        Self {
            launch,
            limit,
            grace: END_GRACE,
            kill: Box::new(Child::kill),
            log: Box::new(|line| {
                // A log line that cannot be written is lost. It must not stop the service.
                let _ = writeln!(io::stderr().lock(), "{line}");
            }),
            start_thread: Box::new(start_named_thread),
            state: Mutex::new(State::default()),
        }
    }

    /// The service of the application: `quipclip-speech-apple --probe` at the place that
    /// [`super::worker_path`] finds, with the limit [`PROBE_LIMIT`].
    #[must_use]
    pub fn for_worker() -> Self {
        Self::new(
            Box::new(|| super::worker_path().map(|worker| probe_command(&worker))),
            PROBE_LIMIT,
        )
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The result of a probe (see the module doc). When a probe runs, it is the result of that
    /// probe, also without `refresh`. When no probe runs, it is the last result when one exists
    /// and `refresh` is false, and otherwise the result of a new probe. This blocks until the
    /// probe ends, at most [`END_GRACE`] after its limit.
    pub fn outcome(self: &Arc<Self>, refresh: bool) -> ProbeOutcome {
        let mut state = self.lock();
        let run = if let Some(run) = &state.current {
            Arc::clone(run)
        } else {
            if state.closed {
                if let Some(last) = &state.last {
                    return last.clone();
                }
                drop(state);
                return self.logged(failed(
                    ProbeFailureKind::Closed,
                    "the application is closing, and no probe ran",
                ));
            }
            if !refresh {
                if let Some(last) = &state.last {
                    return last.clone();
                }
            }
            if let Some(worker) = &state.worker {
                // The thread that reaps the process may not have started, so look at it here too.
                if self.killed_worker_is_gone(worker) {
                    state.worker = None;
                } else {
                    drop(state);
                    return self.logged(failed(
                        ProbeFailureKind::StillRunning,
                        "the worker of an earlier probe did not end after its kill",
                    ));
                }
            }
            // The limit counts from here: the lookup of the worker and its start are part of it.
            let run = Arc::new(Run::new(Instant::now() + self.limit));
            let service = Arc::clone(self);
            let probe = Arc::clone(&run);
            if let Err(error) =
                (self.start_thread)(PROBE_THREAD, Box::new(move || service.run(&probe)))
            {
                let outcome = failed(
                    ProbeFailureKind::Internal,
                    format!("the thread of the probe did not start: {error}"),
                );
                state.last = Some(outcome.clone());
                drop(state);
                return self.logged(outcome);
            }
            state.current = Some(Arc::clone(&run));
            run
        };
        drop(state);
        if let Some(outcome) = run.wait_until(run.deadline + self.grace) {
            return outcome;
        }
        let outcome = failed(
            ProbeFailureKind::TimedOut,
            format!(
                "the probe did not end within {} ms after its limit",
                self.grace.as_millis()
            ),
        );
        if run.overdue_logged.swap(true, Ordering::SeqCst) {
            outcome
        } else {
            self.logged(outcome)
        }
    }

    /// The result of the last probe that ended, or `None` when no probe ended yet. This starts no
    /// probe and waits for none: a probe that runs now gives its result to a later call. A
    /// recognition reads it before it starts the Apple worker (ADR 085, "The commands").
    pub fn last_outcome(&self) -> Option<ProbeOutcome> {
        self.lock().last.clone()
    }

    /// The exit of the application (ADR 017, ADR 085): reserve no probe after this, and kill the
    /// process of the worker that the service knows. The service knows a process only after its
    /// publish. A probe that passed its look at the exit before this call can start its process
    /// after this returns, and its thread kills the process at the publish (see the module doc
    /// for the gap before that). This waits neither for the end of the process nor for a start
    /// of the process that is under way. The state lock and the lock of the process are held
    /// only for steps in memory and for calls of the system that return at once, and never for a
    /// start or for a wait.
    pub fn close_for_exit(&self) {
        let mut state = self.lock();
        state.closed = true;
        if let Some(worker) = &state.worker {
            self.send_kill(worker);
        }
    }

    /// Writes the log line of `outcome` when it is a failure, and returns it. The line breaks of
    /// the cause and of stderr are written as `\r` and `\n`, so that the failure is one line.
    /// These escapes come after the bound [`STDERR_TAIL`], so they can make the line longer.
    fn logged(&self, outcome: ProbeOutcome) -> ProbeOutcome {
        if let ProbeOutcome::Failed(failure) = &outcome {
            let stderr = failure.stderr.trim();
            (self.log)(&format!(
                "speech: the probe of the Apple worker failed ({:?}): {}{}{}",
                failure.kind,
                one_line(&failure.detail),
                if stderr.is_empty() { "" } else { "; stderr: " },
                one_line(stderr)
            ));
        }
        outcome
    }

    fn send_kill(&self, worker: &Mutex<Child>) {
        let mut child = worker.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = (self.kill)(&mut child);
    }

    /// True when the system holds a killed `worker` no more ([`is_gone`]). While the process
    /// lives, this sends the kill again.
    fn killed_worker_is_gone(&self, worker: &Mutex<Child>) -> bool {
        let mut child = worker.lock().unwrap_or_else(PoisonError::into_inner);
        let polled = child.try_wait();
        if matches!(polled, Ok(None)) {
            let _ = (self.kill)(&mut child);
        }
        is_gone(&polled)
    }

    /// The service no longer knows `worker` as the process of the worker: it was reaped.
    fn forget_worker(&self, worker: &Arc<Mutex<Child>>) {
        let mut state = self.lock();
        if state
            .worker
            .as_ref()
            .is_some_and(|known| Arc::ptr_eq(known, worker))
        {
            state.worker = None;
        }
    }

    /// The thread of one probe. It gives the result to the requests that wait, also when the
    /// probe panics. When the system refused the thread that reaps a killed worker, this thread
    /// then reaps the worker itself, so that the worker is reaped when it ends also when no
    /// request comes. A panic skips that step, and a request that would start a probe looks at
    /// the worker instead ([`Self::outcome`]).
    fn run(self: &Arc<Self>, run: &Arc<Run>) {
        let mut unreaped = None;
        {
            let mut end = ProbeEnd {
                service: self,
                run,
                outcome: None,
            };
            end.outcome = Some(self.probe(run.deadline, &mut unreaped));
        }
        if let Some(worker) = unreaped {
            self.reap(&worker);
        }
    }

    /// Start the worker, wait for its exit until `deadline`, and read its output. A killed
    /// worker that no thread reaps goes to `unreaped`.
    fn probe(
        self: &Arc<Self>,
        deadline: Instant,
        unreaped: &mut Option<Arc<Mutex<Child>>>,
    ) -> ProbeOutcome {
        let mut command = match (self.launch)() {
            Ok(command) => command,
            Err(error) => {
                return failed(
                    ProbeFailureKind::StartFailed,
                    format!("the worker cannot start: {error}"),
                )
            }
        };
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        {
            // The exit takes this lock. A probe that sees the exit here starts no process. A
            // probe that passed this check can start its process after the exit returned: the
            // check after the start below kills it.
            let state = self.lock();
            if state.closed {
                return failed(
                    ProbeFailureKind::Closed,
                    "the exit of the application came before the start of the worker",
                );
            }
            if Instant::now() >= deadline {
                return timed_out(self.limit);
            }
        }
        // The start runs outside the lock, so that neither a request nor the exit waits for it.
        // The run stays the current probe, so no other probe starts meanwhile.
        let mut child = match procutil::spawn(&mut command) {
            Ok(child) => child,
            Err(error) => {
                return failed(
                    ProbeFailureKind::StartFailed,
                    format!("the worker did not start: {error}"),
                )
            }
        };
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let child = Arc::new(Mutex::new(child));
        let closed = {
            // The publish: from here, the service knows the process. Under the lock of the
            // exit, either the exit comes after this and finds the process, or it came before
            // and the probe thread sees it here.
            let mut state = self.lock();
            state.worker = Some(Arc::clone(&child));
            state.closed
        };
        let mut guard = WorkerGuard {
            service: self,
            child,
            reaped: false,
            unreaped,
        };
        if closed {
            // The exit came before the publish and did not see the process: kill it now.
            guard.wait_for_exit(Instant::now());
            return failed(
                ProbeFailureKind::Closed,
                "the exit of the application came during the start of the worker",
            );
        }

        let (output, tail) = match self.start_readers(stdout, stderr) {
            Ok(readers) => readers,
            Err(error) => {
                // A pipe that no thread reads must not hold the worker, so it must not run on.
                guard.wait_for_exit(Instant::now());
                return failed(ProbeFailureKind::Internal, error);
            }
        };

        let exit = guard.wait_for_exit(deadline);
        let closed = self.lock().closed;
        let outcome = match exit {
            Exit::TimedOut => timed_out(self.limit),
            Exit::Unknown(error) => failed(
                ProbeFailureKind::Exited,
                format!("the status of the worker cannot be read: {error}"),
            ),
            Exit::Status(status) if !status.success() => {
                if closed {
                    failed(
                        ProbeFailureKind::Closed,
                        "the exit of the application stopped the probe",
                    )
                } else {
                    failed(
                        ProbeFailureKind::Exited,
                        format!("the worker exited with {status}"),
                    )
                }
            }
            Exit::Status(_) => self.read_output(&output, deadline),
        };
        match outcome {
            ProbeOutcome::Failed(mut failure) => {
                failure.stderr = tail.recv_timeout(OUTPUT_WAIT).unwrap_or_default();
                ProbeOutcome::Failed(failure)
            }
            report => report,
        }
    }

    /// Start a thread that reads stdout, and one that reads the end of stderr. The error says
    /// which thread did not start, with the error of the system.
    fn start_readers(
        &self,
        stdout: Option<ChildStdout>,
        stderr: Option<ChildStderr>,
    ) -> Result<(mpsc::Receiver<io::Result<Vec<u8>>>, mpsc::Receiver<String>), String> {
        let stdout = stdout.ok_or("the worker has no pipe for stdout")?;
        let stderr = stderr.ok_or("the worker has no pipe for stderr")?;
        let output = self
            .spawn_reader(STDOUT_THREAD, move || {
                let mut bytes = Vec::new();
                // One byte more than the limit, so that the parse refuses a longer output. The
                // pipe closes when this thread ends, and a worker that writes more gets an error.
                stdout
                    .take(MAX_PROBE_OUTPUT as u64 + 1)
                    .read_to_end(&mut bytes)
                    .map(|_| bytes)
            })
            .map_err(|error| format!("the reader of stdout did not start: {error}"))?;
        let tail = self
            .spawn_reader(STDERR_THREAD, move || read_tail(stderr))
            .map_err(|error| format!("the reader of stderr did not start: {error}"))?;
        Ok((output, tail))
    }

    /// Run `read` on a thread of its own, and give its result through the receiver. When the
    /// thread does not start, `read` drops with the pipe that it would read.
    fn spawn_reader<T: Send + 'static>(
        &self,
        name: &str,
        read: impl FnOnce() -> T + Send + 'static,
    ) -> io::Result<mpsc::Receiver<T>> {
        let (sender, receiver) = mpsc::channel();
        (self.start_thread)(
            name,
            Box::new(move || {
                let _ = sender.send(read());
            }),
        )?;
        Ok(receiver)
    }

    /// The report of the output of a worker that exited with 0, when the output ended before
    /// `deadline`.
    fn read_output(
        &self,
        output: &mpsc::Receiver<io::Result<Vec<u8>>>,
        deadline: Instant,
    ) -> ProbeOutcome {
        let received = output.recv_timeout(deadline.saturating_duration_since(Instant::now()));
        // The limit holds for the whole probe: an output that ended after it is not accepted.
        if Instant::now() > deadline {
            return timed_out(self.limit);
        }
        match received {
            Ok(Ok(bytes)) => match parse_probe_output(&bytes) {
                Ok(report) => ProbeOutcome::Report(report),
                Err(error) => failed(ProbeFailureKind::InvalidOutput, error),
            },
            Ok(Err(error)) => failed(
                ProbeFailureKind::InvalidOutput,
                format!("the output cannot be read: {error}"),
            ),
            Err(RecvTimeoutError::Timeout) => timed_out(self.limit),
            Err(RecvTimeoutError::Disconnected) => failed(
                ProbeFailureKind::Internal,
                "the reader of the output stopped with no result",
            ),
        }
    }

    /// Reap a killed `worker` on a thread of its own ([`Self::reap`]). False when the system
    /// refuses the thread: the probe thread then reaps the worker after it gives its result
    /// ([`Self::run`]). Until the reap, the service keeps the process as the one that lives.
    fn reap_later(self: &Arc<Self>, worker: Arc<Mutex<Child>>) -> bool {
        let service = Arc::clone(self);
        (self.start_thread)(REAP_THREAD, Box::new(move || service.reap(&worker))).is_ok()
    }

    /// Poll a killed `worker` and send the kill again until the system holds it no more, and
    /// then forget it.
    fn reap(&self, worker: &Arc<Mutex<Child>>) {
        while !self.killed_worker_is_gone(worker) {
            thread::sleep(REAP_LATER_POLL);
        }
        self.forget_worker(worker);
    }
}

/// True when a poll of the status of a killed process shows that the system holds it no more:
/// the process exited and is reaped, or the system knows no such child (`ECHILD`). Any other
/// error can pass, so the process stays known and the poll comes again.
fn is_gone(polled: &io::Result<Option<ExitStatus>>) -> bool {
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

/// `text` with each `\r` and `\n` written as those two characters.
fn one_line(text: &str) -> String {
    text.replace('\r', "\\r").replace('\n', "\\n")
}

/// Gives the result of a probe to the service and to the requests that wait when the thread of
/// the probe ends, also on a panic, and then writes the log line.
struct ProbeEnd<'a> {
    service: &'a Arc<ProbeService>,
    run: &'a Arc<Run>,
    outcome: Option<ProbeOutcome>,
}

impl Drop for ProbeEnd<'_> {
    fn drop(&mut self) {
        let outcome = self.outcome.take().unwrap_or_else(|| {
            failed(
                ProbeFailureKind::Internal,
                "the probe stopped on an internal error",
            )
        });
        {
            let mut state = self.service.lock();
            state.last = Some(outcome.clone());
            if state
                .current
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, self.run))
            {
                state.current = None;
            }
        }
        self.run.finish(outcome.clone());
        // Last: a log write that blocks must not hold the result back.
        let _ = self.service.logged(outcome);
    }
}

/// The process of a probe. The service knows it as the process of the worker until its reap. When
/// the guard drops before the reap, as on an early return, a process that outlived its kill, or a
/// panic, it kills the process and gives it to [`ProbeService::reap_later`]. When the system
/// refuses that thread, the guard puts the process in `unreaped`, for the probe thread.
struct WorkerGuard<'a> {
    service: &'a Arc<ProbeService>,
    child: Arc<Mutex<Child>>,
    reaped: bool,
    unreaped: &'a mut Option<Arc<Mutex<Child>>>,
}

/// How the process of a probe ended.
enum Exit {
    /// It exited within the limit, and it is reaped.
    Status(ExitStatus),
    /// It ran past the deadline, or its exit was seen after it. It got the kill only when a poll
    /// at or after the deadline found it still running.
    TimedOut,
    /// Its status could not be read.
    Unknown(String),
}

impl WorkerGuard<'_> {
    /// Wait for the exit of the process until `deadline`, then kill it and wait up to
    /// [`REAP_WAIT`] for its end.
    ///
    /// Short polls, not a blocking wait, so that [`ProbeService::close_for_exit`] can lock the
    /// process to kill it.
    fn wait_for_exit(&mut self, deadline: Instant) -> Exit {
        let mut killed_at: Option<Instant> = None;
        loop {
            let polled = self
                .child
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .try_wait();
            let now = Instant::now();
            match polled {
                Ok(Some(status)) => {
                    self.reaped = true;
                    self.service.forget_worker(&self.child);
                    // The exit happened before `now`. One seen after the deadline can have come
                    // after it, so it is not accepted.
                    return if killed_at.is_none() && now <= deadline {
                        Exit::Status(status)
                    } else {
                        Exit::TimedOut
                    };
                }
                Ok(None) => {}
                // The drop of the guard kills the process and reaps it later.
                Err(error) => return Exit::Unknown(error.to_string()),
            }
            match killed_at {
                None if now >= deadline => {
                    self.service.send_kill(&self.child);
                    killed_at = Some(now);
                }
                // The drop of the guard gives the process to the thread that reaps it later.
                Some(at) if now.duration_since(at) >= REAP_WAIT => return Exit::TimedOut,
                _ => thread::sleep(EXIT_POLL),
            }
        }
    }
}

impl Drop for WorkerGuard<'_> {
    fn drop(&mut self) {
        if !self.reaped {
            self.service.send_kill(&self.child);
            if !self.service.reap_later(Arc::clone(&self.child)) {
                *self.unreaped = Some(Arc::clone(&self.child));
            }
        }
    }
}

/// The command of a probe of the worker at `worker`.
fn probe_command(worker: &Path) -> Command {
    let mut command = command_without_console(worker);
    command.arg("--probe");
    command
}

/// Read `stderr` to its end, and keep its end as text: at most [`STDERR_TAIL`] bytes, which start
/// at a character.
fn read_tail(mut stderr: impl Read) -> String {
    let mut tail = Vec::new();
    let mut buffer = [0u8; 1024];
    loop {
        match stderr.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                tail.extend_from_slice(&buffer[..count]);
                if tail.len() > STDERR_TAIL {
                    tail.drain(..tail.len() - STDERR_TAIL);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    // The cut of the bytes can split a character. The conversion writes each sequence that is not
    // UTF-8 as one U+FFFD of 3 bytes, which can be longer than that sequence. So the bound comes
    // after the conversion.
    let text = String::from_utf8_lossy(&tail);
    let mut start = text.len().saturating_sub(STDERR_TAIL);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    text[start..].to_owned()
}

/// What a test changes in a service.
#[cfg(test)]
impl ProbeService {
    fn with_grace(mut self, grace: Duration) -> Self {
        self.grace = grace;
        self
    }

    fn with_log(mut self, log: impl Fn(&str) + Send + Sync + 'static) -> Self {
        self.log = Box::new(log);
        self
    }

    /// A service that refuses the threads with the name `refused`, with the error "no thread".
    fn refusing_thread(mut self, refused: &'static str) -> Self {
        self.start_thread = Box::new(move |name, body| {
            if name == refused {
                Err(io::Error::other("no thread"))
            } else {
                start_named_thread(name, body)
            }
        });
        self
    }
}

/// Wait until `condition` holds, at most 10 s.
#[cfg(test)]
fn wait_for(what: &str, condition: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !condition() {
        assert!(Instant::now() < deadline, "{what} did not happen");
        thread::sleep(Duration::from_millis(5));
    }
}

/// What a test that starts a process changes in a service.
#[cfg(all(test, unix))]
impl ProbeService {
    fn with_kill(
        mut self,
        kill: impl Fn(&mut Child) -> io::Result<()> + Send + Sync + 'static,
    ) -> Self {
        self.kill = Box::new(kill);
        self
    }
}

/// A log for a test that keeps its lines.
#[cfg(test)]
fn kept_log() -> (
    Arc<Mutex<Vec<String>>>,
    impl Fn(&str) + Send + Sync + 'static,
) {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let kept = Arc::clone(&lines);
    (lines, move |line: &str| {
        kept.lock().unwrap().push(line.to_owned());
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// A launch that fails each time, and counts its calls.
    fn failing_launch(calls: Arc<AtomicUsize>) -> Launch {
        Box::new(move || {
            calls.fetch_add(1, Ordering::SeqCst);
            Err(io::Error::new(io::ErrorKind::NotFound, "no worker"))
        })
    }

    fn kind(outcome: &ProbeOutcome) -> Option<ProbeFailureKind> {
        match outcome {
            ProbeOutcome::Failed(failure) => Some(failure.kind),
            ProbeOutcome::Report(_) => None,
        }
    }

    #[test]
    fn the_command_of_a_probe_runs_the_worker_with_probe() {
        let worker = Path::new("Contents")
            .join("MacOS")
            .join("quipclip-speech-apple");
        let command = probe_command(&worker);
        assert_eq!(command.get_program(), worker.as_os_str());
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            vec![std::ffi::OsStr::new("--probe")]
        );
    }

    #[test]
    fn the_limit_of_a_probe_is_ten_seconds() {
        // ADR 085. The test of the kill uses a shorter limit so that it runs fast.
        assert_eq!(PROBE_LIMIT, Duration::from_secs(10));
        // The thread of a probe ends within the grace after the limit.
        assert!(EXIT_POLL + REAP_WAIT + OUTPUT_WAIT < END_GRACE);
    }

    #[test]
    fn a_worker_that_does_not_start_fails_the_probe_and_the_failure_is_kept() {
        let calls = Arc::new(AtomicUsize::new(0));
        let (lines, log) = kept_log();
        let service = Arc::new(
            ProbeService::new(failing_launch(Arc::clone(&calls)), PROBE_LIMIT).with_log(log),
        );
        let first = service.outcome(false);
        assert_eq!(kind(&first), Some(ProbeFailureKind::StartFailed));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        // Kept for the life of the process: a request without refresh starts no probe.
        assert_eq!(service.outcome(false), first);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        // A refresh starts one.
        assert_eq!(
            kind(&service.outcome(true)),
            Some(ProbeFailureKind::StartFailed)
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        // One line for each probe, with its cause. The kept result writes none. The probe thread
        // writes the line after it gives the result, so wait for it.
        wait_for("the log line of each probe", || {
            lines.lock().unwrap().len() >= 2
        });
        assert_eq!(
            *lines.lock().unwrap(),
            vec![
                "speech: the probe of the Apple worker failed (StartFailed): the worker cannot \
                 start: no worker"
                    .to_owned();
                2
            ]
        );
    }

    #[test]
    fn the_last_outcome_starts_no_probe_and_gives_the_result_of_the_last_one() {
        let calls = Arc::new(AtomicUsize::new(0));
        let (_, log) = kept_log();
        let service = Arc::new(
            ProbeService::new(failing_launch(Arc::clone(&calls)), PROBE_LIMIT).with_log(log),
        );
        // No probe ended yet, and the read starts none.
        assert_eq!(service.last_outcome(), None);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        let first = service.outcome(false);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(service.last_outcome(), Some(first));
        assert_eq!(service.last_outcome(), service.last_outcome());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_probe_thread_that_does_not_start_fails_the_request_and_is_logged() {
        let calls = Arc::new(AtomicUsize::new(0));
        let (lines, log) = kept_log();
        let service = Arc::new(
            ProbeService::new(failing_launch(Arc::clone(&calls)), PROBE_LIMIT)
                .with_log(log)
                .refusing_thread(PROBE_THREAD),
        );
        let outcome = service.outcome(false);
        assert_eq!(kind(&outcome), Some(ProbeFailureKind::Internal));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        // The failure is kept, and no probe runs.
        assert_eq!(service.outcome(false), outcome);
        assert!(service.lock().current.is_none());
        assert_eq!(
            *lines.lock().unwrap(),
            vec![
                "speech: the probe of the Apple worker failed (Internal): the thread of the probe \
                 did not start: no thread"
                    .to_owned()
            ]
        );
    }

    #[test]
    fn a_closed_service_starts_no_probe() {
        let calls = Arc::new(AtomicUsize::new(0));
        let (lines, log) = kept_log();
        let service = Arc::new(
            ProbeService::new(failing_launch(Arc::clone(&calls)), PROBE_LIMIT).with_log(log),
        );
        service.close_for_exit();
        assert_eq!(
            kind(&service.outcome(false)),
            Some(ProbeFailureKind::Closed)
        );
        assert_eq!(kind(&service.outcome(true)), Some(ProbeFailureKind::Closed));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(lines.lock().unwrap().len(), 2);
        assert!(lines.lock().unwrap()[0].contains("(Closed): the application is closing"));
    }

    #[test]
    fn a_closed_service_keeps_giving_the_last_result() {
        let calls = Arc::new(AtomicUsize::new(0));
        let service = Arc::new(ProbeService::new(
            failing_launch(Arc::clone(&calls)),
            PROBE_LIMIT,
        ));
        let last = service.outcome(false);
        service.close_for_exit();
        assert_eq!(service.outcome(true), last);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_request_waits_at_most_the_grace_after_the_limit() {
        // The lookup of the worker hangs, as on a volume that does not answer.
        let calls = Arc::new(AtomicUsize::new(0));
        let release = Arc::new(AtomicBool::new(false));
        let launch: Launch = {
            let calls = Arc::clone(&calls);
            let release = Arc::clone(&release);
            Box::new(move || {
                calls.fetch_add(1, Ordering::SeqCst);
                let start = Instant::now();
                while !release.load(Ordering::SeqCst) && start.elapsed() < Duration::from_secs(20) {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(io::Error::new(io::ErrorKind::NotFound, "no worker"))
            })
        };
        let (lines, log) = kept_log();
        let limit = Duration::from_millis(100);
        let grace = Duration::from_millis(200);
        let service = Arc::new(
            ProbeService::new(launch, limit)
                .with_grace(grace)
                .with_log(log),
        );

        let start = Instant::now();
        let (sender, receiver) = mpsc::channel();
        {
            let service = Arc::clone(&service);
            thread::spawn(move || {
                let _ = sender.send(service.outcome(false));
            });
        }
        let outcome = receiver.recv_timeout(Duration::from_secs(5));
        let elapsed = start.elapsed();
        if outcome.is_err() {
            release.store(true, Ordering::SeqCst);
        }
        let outcome = outcome.expect("the request waited past the limit and the grace");
        assert_eq!(kind(&outcome), Some(ProbeFailureKind::TimedOut));
        assert!(elapsed >= limit + grace, "{elapsed:?}");

        // The probe still runs until its thread ends: a request gets the same failure at once
        // and starts no second probe, and the log has one line for both.
        assert!(service.lock().current.is_some());
        let again = Instant::now();
        assert_eq!(
            kind(&service.outcome(true)),
            Some(ProbeFailureKind::TimedOut)
        );
        assert!(
            again.elapsed() < Duration::from_secs(1),
            "{:?}",
            again.elapsed()
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        release.store(true, Ordering::SeqCst);
        let deadline = Instant::now() + Duration::from_secs(5);
        while service.lock().current.is_some() {
            assert!(Instant::now() < deadline, "the probe did not end");
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let lines = lines.lock().unwrap().clone();
        assert_eq!(
            lines
                .iter()
                .filter(|line| line.contains("did not end within 200 ms after its limit"))
                .count(),
            1,
            "{lines:?}"
        );
    }

    #[test]
    fn the_tail_of_stderr_keeps_the_last_bytes() {
        let mut text = vec![b'a'; STDERR_TAIL];
        text.extend_from_slice(b"the end");
        let tail = read_tail(text.as_slice());
        assert_eq!(tail.len(), STDERR_TAIL);
        assert!(tail.ends_with("the end"));
        assert_eq!(read_tail(&b"short"[..]), "short");
    }

    #[test]
    fn the_tail_of_stderr_starts_at_a_character_within_the_bound() {
        // The cut of the bytes falls in the middle of a character of 3 bytes ("あ"), and the
        // bytes of that character that stay are not UTF-8 alone.
        let mut text = "あ".repeat(STDERR_TAIL / 3 + 1).into_bytes();
        text.extend_from_slice(b"end");
        assert_ne!((text.len() - STDERR_TAIL) % 3, 0);
        let tail = read_tail(text.as_slice());
        assert!(tail.len() <= STDERR_TAIL, "{}", tail.len());
        assert!(tail.ends_with("end"));
        assert!(tail.trim_end_matches("end").chars().all(|c| c == 'あ'));
        // Bytes that are not UTF-8 become U+FFFD, and the bound still holds.
        let tail = read_tail(vec![0xFF; STDERR_TAIL + 10].as_slice());
        assert!(tail.len() <= STDERR_TAIL, "{}", tail.len());
        assert!(tail.chars().all(|c| c == char::REPLACEMENT_CHARACTER));
    }

    #[test]
    fn a_failure_is_one_log_line() {
        let (lines, log) = kept_log();
        let service = ProbeService::new(failing_launch(Arc::default()), PROBE_LIMIT).with_log(log);
        let _ = service.logged(ProbeOutcome::Failed(ProbeFailure {
            kind: ProbeFailureKind::Exited,
            detail: "the worker\r\nexited".to_owned(),
            stderr: "first\nsecond\r\n".to_owned(),
        }));
        assert_eq!(
            *lines.lock().unwrap(),
            vec![
                "speech: the probe of the Apple worker failed (Exited): the worker\\r\\nexited; \
                 stderr: first\\nsecond"
                    .to_owned()
            ]
        );
    }

    #[test]
    fn a_killed_process_is_released_only_when_the_system_holds_it_no_more() {
        assert!(!is_gone(&Ok(None)));
        // ECHILD on a Unix target: the system knows no such child.
        assert_eq!(is_gone(&Err(io::Error::from_raw_os_error(10))), cfg!(unix));
        // Any other error can pass, so the poll comes again.
        assert!(!is_gone(&Err(io::Error::from_raw_os_error(4))));
        assert!(!is_gone(&Err(io::Error::other("a test error"))));
    }
}

/// The tests that start a process: a script of `/bin/sh` stands for the worker.
#[cfg(all(test, unix))]
mod process_tests {
    use super::*;
    use crate::flv::test_support::TestDirectory;
    use crate::speech::apple::probe::LocaleState;
    use std::sync::atomic::AtomicUsize;

    /// The probe line of the header of the worker.
    const LINE: &str = concat!(
        r#"{"kind":"probe","available":true,"locales":["#,
        r#"{"locale":"zh-CN","supported":true,"installed":true},"#,
        r#"{"locale":"en-US","supported":true,"installed":false},"#,
        r#"{"locale":"ja-JP","supported":false,"installed":false}]}"#
    );

    fn report() -> ProbeReport {
        ProbeReport {
            available: true,
            locales: [
                LocaleState {
                    supported: true,
                    installed: true,
                },
                LocaleState {
                    supported: true,
                    installed: false,
                },
                LocaleState {
                    supported: false,
                    installed: false,
                },
            ],
        }
    }

    /// The command `/bin/sh -c <text> probe <call>`.
    fn shell(text: &str, call: usize) -> Command {
        let mut command = command_without_console("/bin/sh");
        command
            .arg("-c")
            .arg(text)
            .arg("probe")
            .arg(call.to_string());
        command
    }

    /// A launch of `/bin/sh -c <script>`, which counts its calls. The script gets the number of
    /// the call, from 1, as `$1`.
    fn script(text: &str, calls: &Arc<AtomicUsize>) -> Launch {
        let text = text.to_owned();
        let calls = Arc::clone(calls);
        Box::new(move || {
            let call = calls.fetch_add(1, Ordering::SeqCst) + 1;
            Ok(shell(&text, call))
        })
    }

    fn quoted(path: &Path) -> String {
        let text = path.to_str().expect("a test path is UTF-8");
        assert!(!text.contains('\''), "{text}");
        format!("'{text}'")
    }

    fn wait_for_file(path: &Path) {
        wait_for(&path.display().to_string(), || path.exists());
    }

    fn failure(outcome: &ProbeOutcome) -> &ProbeFailure {
        match outcome {
            ProbeOutcome::Failed(failure) => failure,
            ProbeOutcome::Report(report) => panic!("the probe gave {report:?}"),
        }
    }

    fn requested(service: &Arc<ProbeService>, refresh: bool) -> thread::JoinHandle<ProbeOutcome> {
        let service = Arc::clone(service);
        thread::spawn(move || service.outcome(refresh))
    }

    #[test]
    fn a_probe_line_gives_the_report() {
        let calls = Arc::new(AtomicUsize::new(0));
        let service = Arc::new(ProbeService::new(
            script(&format!("printf '%s\\n' '{LINE}'"), &calls),
            PROBE_LIMIT,
        ));
        assert_eq!(service.outcome(false), ProbeOutcome::Report(report()));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        // The process is reaped and forgotten.
        assert!(service.lock().worker.is_none());
    }

    #[test]
    fn a_request_during_a_probe_gets_the_result_of_that_probe() {
        let directory = TestDirectory::new();
        let started = directory.path.join("started");
        let release = directory.path.join("release");
        // The first probe writes the line of the header. A later probe would say that the
        // transcriber is not available, so a request that started one would see it.
        let text = format!(
            "touch {started}; while [ ! -e {release} ]; do sleep 0.01; done; \
             if [ \"$1\" = 1 ]; then printf '%s\\n' '{LINE}'; \
             else printf '%s\\n' '{later}'; fi",
            started = quoted(&started),
            release = quoted(&release),
            later = LINE.replace(r#""available":true"#, r#""available":false"#),
        );
        let calls = Arc::new(AtomicUsize::new(0));
        let service = Arc::new(ProbeService::new(script(&text, &calls), PROBE_LIMIT));

        let first = requested(&service, false);
        wait_for_file(&started);
        let plain = requested(&service, false);
        // The probe ends when the file appears, after the two requests below wait for it.
        let releaser = {
            let release = release.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(300));
                std::fs::write(release, b"").unwrap();
            })
        };
        let refreshed = service.outcome(true);
        releaser.join().unwrap();

        assert_eq!(refreshed, ProbeOutcome::Report(report()));
        assert_eq!(first.join().unwrap(), ProbeOutcome::Report(report()));
        assert_eq!(plain.join().unwrap(), ProbeOutcome::Report(report()));
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // The result is kept: a request without refresh starts nothing.
        assert_eq!(service.outcome(false), ProbeOutcome::Report(report()));
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // A refresh with no probe running starts a new one, and its result is kept.
        let later = service.outcome(true);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        match &later {
            ProbeOutcome::Report(report) => assert!(!report.available),
            ProbeOutcome::Failed(failure) => panic!("{failure:?}"),
        }
        assert_eq!(service.outcome(false), later);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_request_gets_the_result_of_its_probe_and_not_of_a_later_one() {
        let directory = TestDirectory::new();
        let started = directory.path.join("started");
        let release = directory.path.join("release");
        let calls = Arc::new(AtomicUsize::new(0));
        // The first probe gives the line of the header. The second fails at once.
        let launch: Launch = {
            let calls = Arc::clone(&calls);
            let text = format!(
                "touch {}; while [ ! -e {} ]; do sleep 0.01; done; printf '%s\\n' '{LINE}'",
                quoted(&started),
                quoted(&release),
            );
            Box::new(move || match calls.fetch_add(1, Ordering::SeqCst) + 1 {
                1 => Ok(shell(&text, 1)),
                _ => Err(io::Error::new(io::ErrorKind::NotFound, "no worker")),
            })
        };
        let service = Arc::new(ProbeService::new(launch, PROBE_LIMIT));

        let waiter = requested(&service, false);
        wait_for_file(&started);
        let first = service
            .lock()
            .current
            .clone()
            .expect("the first probe runs");
        wait_for("the wait of the request", || Arc::strong_count(&first) >= 4);
        // Hold the result of the first probe back from its request: its thread can give the
        // result to the service, and not yet to the request.
        let held = first.outcome.lock().unwrap();
        std::fs::write(&release, b"").unwrap();
        wait_for("the end of the first probe", || {
            service.lock().current.is_none()
        });
        // A refresh starts the second probe, which fails at once and becomes the last result.
        let second = service.outcome(true);
        assert_eq!(failure(&second).kind, ProbeFailureKind::StartFailed);
        assert_eq!(service.lock().last, Some(second));
        drop(held);

        assert_eq!(waiter.join().unwrap(), ProbeOutcome::Report(report()));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_probe_that_runs_past_the_limit_is_killed() {
        let calls = Arc::new(AtomicUsize::new(0));
        let limit = Duration::from_millis(300);
        let service = Arc::new(ProbeService::new(
            script("echo waiting >&2; exec sleep 30", &calls),
            limit,
        ));
        let start = Instant::now();
        let outcome = service.outcome(false);
        let elapsed = start.elapsed();
        let failure = failure(&outcome);
        assert_eq!(failure.kind, ProbeFailureKind::TimedOut);
        assert_eq!(failure.detail, "the probe ran longer than 300 ms");
        assert_eq!(failure.stderr, "waiting\n");
        assert!(elapsed >= limit, "{elapsed:?}");
        assert!(elapsed < limit + Duration::from_secs(5), "{elapsed:?}");
        assert!(service.lock().worker.is_none());
        // A later probe starts again.
        let _ = service.outcome(true);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn the_limit_counts_from_the_reservation_of_the_probe() {
        // The lookup of the worker takes longer than the limit. The worker would then write a
        // valid line at once.
        let directory = TestDirectory::new();
        let ran = directory.path.join("ran");
        let calls = Arc::new(AtomicUsize::new(0));
        let launch: Launch = {
            let calls = Arc::clone(&calls);
            let text = format!("touch {}; printf '%s\\n' '{LINE}'", quoted(&ran));
            Box::new(move || {
                let call = calls.fetch_add(1, Ordering::SeqCst) + 1;
                thread::sleep(Duration::from_millis(400));
                Ok(shell(&text, call))
            })
        };
        let limit = Duration::from_millis(200);
        let service = Arc::new(ProbeService::new(launch, limit));
        let start = Instant::now();
        let outcome = service.outcome(false);
        assert_eq!(failure(&outcome).kind, ProbeFailureKind::TimedOut);
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "{:?}",
            start.elapsed()
        );
        // The worker did not start after the limit.
        assert!(!ran.exists());
        assert!(service.lock().worker.is_none());
    }

    #[test]
    fn an_exit_seen_after_the_limit_is_not_accepted() {
        // The worker writes a valid line and exits after the limit. The test holds the process,
        // so the probe thread sees the exit only later, as a thread that the system delays.
        let directory = TestDirectory::new();
        let started = directory.path.join("started");
        let calls = Arc::new(AtomicUsize::new(0));
        let limit = Duration::from_millis(300);
        let service = Arc::new(ProbeService::new(
            script(
                &format!(
                    "touch {}; sleep 0.5; printf '%s\\n' '{LINE}'",
                    quoted(&started)
                ),
                &calls,
            ),
            limit,
        ));
        let start = Instant::now();
        let request = requested(&service, false);
        wait_for_file(&started);
        let worker = service.lock().worker.clone().expect("the worker runs");
        let held = worker.lock().unwrap();
        // The worker exits at some 500 ms.
        thread::sleep(Duration::from_millis(900).saturating_sub(start.elapsed()));
        drop(held);
        let outcome = request.join().unwrap();
        assert_eq!(failure(&outcome).kind, ProbeFailureKind::TimedOut);
        assert!(service.lock().worker.is_none());
    }

    #[test]
    fn a_log_that_blocks_does_not_hold_the_result_back() {
        let calls = Arc::new(AtomicUsize::new(0));
        let release = Arc::new(AtomicBool::new(false));
        let log = {
            let release = Arc::clone(&release);
            move |_: &str| {
                let start = Instant::now();
                while !release.load(Ordering::SeqCst) && start.elapsed() < Duration::from_secs(20) {
                    thread::sleep(Duration::from_millis(5));
                }
            }
        };
        let service =
            Arc::new(ProbeService::new(script("exit 3", &calls), PROBE_LIMIT).with_log(log));
        let (sender, receiver) = mpsc::channel();
        {
            let service = Arc::clone(&service);
            thread::spawn(move || {
                let _ = sender.send(service.outcome(false));
            });
        }
        let outcome = receiver.recv_timeout(Duration::from_secs(5));
        release.store(true, Ordering::SeqCst);
        let outcome = outcome.expect("the log held the result back");
        assert_eq!(failure(&outcome).kind, ProbeFailureKind::Exited);
    }

    #[test]
    fn a_worker_that_outlives_its_kill_blocks_a_new_probe_until_its_reap() {
        // A kill that the process survives, until the test lets it through.
        let deliver = Arc::new(AtomicBool::new(false));
        let kill = {
            let deliver = Arc::clone(&deliver);
            move |child: &mut Child| {
                if deliver.load(Ordering::SeqCst) {
                    child.kill()
                } else {
                    Ok(())
                }
            }
        };
        let calls = Arc::new(AtomicUsize::new(0));
        let (lines, log) = kept_log();
        let service = Arc::new(
            ProbeService::new(
                script(
                    &format!("if [ \"$1\" = 1 ]; then exec sleep 30; fi; printf '%s\\n' '{LINE}'"),
                    &calls,
                ),
                Duration::from_millis(300),
            )
            .with_kill(kill)
            .with_log(log),
        );
        let first = service.outcome(false);
        assert_eq!(failure(&first).kind, ProbeFailureKind::TimedOut);
        assert!(service.lock().worker.is_some());

        // The process still lives: a refresh starts no second process.
        let refused = service.outcome(true);
        assert_eq!(failure(&refused).kind, ProbeFailureKind::StillRunning);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(lines
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.contains("(StillRunning)")));
        // A request without refresh still gets the last result.
        assert_eq!(service.outcome(false), first);

        // Once the process ends and the thread that reaps it reaps it, a probe can start.
        deliver.store(true, Ordering::SeqCst);
        wait_for("the reap of the first worker", || {
            service.lock().worker.is_none()
        });
        assert_eq!(service.outcome(true), ProbeOutcome::Report(report()));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_panic_after_the_start_kills_and_reaps_the_worker() {
        // The first kill panics, inside the probe thread, after the start of the worker.
        let panicked = Arc::new(AtomicBool::new(false));
        let kill = {
            let panicked = Arc::clone(&panicked);
            move |child: &mut Child| {
                if !panicked.swap(true, Ordering::SeqCst) {
                    panic!("a test panic in the kill");
                }
                child.kill()
            }
        };
        let calls = Arc::new(AtomicUsize::new(0));
        let service = Arc::new(
            ProbeService::new(
                script(
                    &format!("if [ \"$1\" = 1 ]; then exec sleep 30; fi; printf '%s\\n' '{LINE}'"),
                    &calls,
                ),
                Duration::from_millis(200),
            )
            .with_kill(kill),
        );
        let outcome = service.outcome(false);
        let failure = failure(&outcome);
        assert_eq!(failure.kind, ProbeFailureKind::Internal);
        assert_eq!(failure.detail, "the probe stopped on an internal error");
        wait_for("the reap of the worker", || service.lock().worker.is_none());
        assert_eq!(service.outcome(true), ProbeOutcome::Report(report()));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn the_exit_kills_the_probe_without_waiting_and_refuses_new_probes() {
        let directory = TestDirectory::new();
        let started = directory.path.join("started");
        let calls = Arc::new(AtomicUsize::new(0));
        let service = Arc::new(ProbeService::new(
            script(
                &format!("touch {}; exec sleep 30", quoted(&started)),
                &calls,
            ),
            PROBE_LIMIT,
        ));
        let request = {
            let service = Arc::clone(&service);
            thread::spawn(move || {
                let start = Instant::now();
                (service.outcome(false), start.elapsed())
            })
        };
        wait_for_file(&started);
        // The script writes the file before `exec`. Give the shell time to become `sleep`.
        thread::sleep(Duration::from_millis(50));

        let close = Instant::now();
        service.close_for_exit();
        assert!(
            close.elapsed() < Duration::from_millis(100),
            "{:?}",
            close.elapsed()
        );

        let (outcome, elapsed) = request.join().unwrap();
        assert_eq!(failure(&outcome).kind, ProbeFailureKind::Closed);
        // Far less than the limit of 10 s.
        assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");

        // No new probe after the exit, with or without refresh.
        assert_eq!(service.outcome(true), outcome);
        assert_eq!(service.outcome(false), outcome);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    /// A start of the worker that hangs until the test releases it. The child of the `fork`
    /// writes one byte to the pipe `started`, and then reads one byte from the pipe `release`
    /// before its `exec`. `spawn` returns only after the `exec`.
    struct HangingStart {
        started: Mutex<io::PipeReader>,
        started_writer: io::PipeWriter,
        release: Mutex<io::PipeWriter>,
        release_reader: io::PipeReader,
    }

    impl HangingStart {
        fn new() -> Arc<Self> {
            let (started, started_writer) = io::pipe().unwrap();
            let (release_reader, release) = io::pipe().unwrap();
            Arc::new(Self {
                started: Mutex::new(started),
                started_writer,
                release: Mutex::new(release),
                release_reader,
            })
        }

        /// A launch of `/bin/sh -c <text>` whose start hangs.
        fn launch(self: &Arc<Self>, text: &str) -> Launch {
            use std::os::fd::{AsRawFd, FromRawFd};
            use std::os::unix::process::CommandExt;

            let gate = Arc::clone(self);
            let text = text.to_owned();
            Box::new(move || {
                let started = gate.started_writer.as_raw_fd();
                let release = gate.release_reader.as_raw_fd();
                let hang = move || -> io::Result<()> {
                    // SAFETY: the test keeps both pipes open until the start returns, so the
                    // child holds both descriptors. `ManuallyDrop` keeps it from closing them.
                    let (mut started, mut release) = unsafe {
                        (
                            std::mem::ManuallyDrop::new(std::fs::File::from_raw_fd(started)),
                            std::mem::ManuallyDrop::new(std::fs::File::from_raw_fd(release)),
                        )
                    };
                    started.write_all(&[1])?;
                    release.read_exact(&mut [0])
                };
                let mut command = shell(&text, 1);
                // SAFETY: the closure runs in the child between `fork` and `exec`. It allocates
                // nothing, and it calls only `write` and `read`, which are async-signal-safe.
                unsafe {
                    command.pre_exec(hang);
                }
                Ok(command)
            })
        }

        /// Wait until the child of the start writes its byte, at most 10 s.
        fn wait_until_started(self: &Arc<Self>) {
            let gate = Arc::clone(self);
            let (sender, receiver) = mpsc::channel();
            thread::spawn(move || {
                let _ = sender.send(gate.started.lock().unwrap().read_exact(&mut [0]));
            });
            receiver
                .recv_timeout(Duration::from_secs(10))
                .expect("the start of the worker did not begin")
                .unwrap();
        }

        /// Let the child of the start go on to its `exec`.
        fn release(&self) {
            self.release.lock().unwrap().write_all(&[1]).unwrap();
        }
    }

    /// Run `call` on a thread, and give its result and its time, or `None` after `bound`.
    fn timed<T: Send + 'static>(
        bound: Duration,
        call: impl FnOnce() -> T + Send + 'static,
    ) -> Option<(T, Duration)> {
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let start = Instant::now();
            let result = call();
            let _ = sender.send((result, start.elapsed()));
        });
        receiver.recv_timeout(bound).ok()
    }

    #[test]
    fn a_request_and_the_exit_do_not_wait_for_a_start_of_the_worker_that_hangs() {
        let gate = HangingStart::new();
        let limit = Duration::from_millis(300);
        let grace = Duration::from_millis(300);
        let service =
            Arc::new(ProbeService::new(gate.launch("exec sleep 30"), limit).with_grace(grace));
        let first = requested(&service, false);
        gate.wait_until_started();

        // A request of a second window waits for the probe at most the limit and the grace.
        let second = {
            let service = Arc::clone(&service);
            timed(Duration::from_secs(3), move || service.outcome(true))
        };
        // The exit returns at once.
        let close = {
            let service = Arc::clone(&service);
            timed(Duration::from_secs(1), move || service.close_for_exit())
        };
        // Release the start also when a call above waits for it, so that no process stays.
        gate.release();
        let (second, _) = second.expect("a request waited for the start of the worker");
        assert_eq!(failure(&second).kind, ProbeFailureKind::TimedOut);
        let ((), close) = close.expect("the exit waited for the start of the worker");
        assert!(close < Duration::from_millis(100), "{close:?}");
        assert_eq!(
            failure(&first.join().unwrap()).kind,
            ProbeFailureKind::TimedOut
        );

        // Once the start returns, the probe thread sees the exit, kills the worker and reaps it.
        wait_for("the end of the probe", || {
            let state = service.lock();
            state.current.is_none() && state.worker.is_none()
        });
        let last = service.lock().last.clone().expect("the probe ended");
        assert_eq!(
            failure(&last).detail,
            "the exit of the application came during the start of the worker"
        );
    }

    #[test]
    fn the_exit_during_the_start_of_the_worker_kills_it_once_it_is_known() {
        let gate = HangingStart::new();
        let kills = Arc::new(AtomicUsize::new(0));
        let kill = {
            let kills = Arc::clone(&kills);
            move |child: &mut Child| {
                kills.fetch_add(1, Ordering::SeqCst);
                child.kill()
            }
        };
        let service =
            Arc::new(ProbeService::new(gate.launch("exec sleep 30"), PROBE_LIMIT).with_kill(kill));
        let request = {
            let service = Arc::clone(&service);
            thread::spawn(move || {
                let start = Instant::now();
                (service.outcome(false), start.elapsed())
            })
        };
        gate.wait_until_started();
        let close = {
            let service = Arc::clone(&service);
            timed(Duration::from_secs(1), move || service.close_for_exit())
        };
        // The exit did not see the process: it was not known yet.
        let kills_before_release = kills.load(Ordering::SeqCst);
        // Release the start also when the exit waits for it, so that no process stays.
        gate.release();
        close.expect("the exit waited for the start of the worker");
        assert_eq!(kills_before_release, 0);

        let (outcome, elapsed) = request.join().unwrap();
        let failure = failure(&outcome);
        assert_eq!(failure.kind, ProbeFailureKind::Closed);
        assert_eq!(
            failure.detail,
            "the exit of the application came during the start of the worker"
        );
        // Far less than the limit of 10 s.
        assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
        assert!(kills.load(Ordering::SeqCst) >= 1);
        assert!(service.lock().worker.is_none());
    }

    #[test]
    fn a_reader_that_does_not_start_fails_the_probe_and_ends_the_worker() {
        for (thread_name, pipe) in [(STDOUT_THREAD, "stdout"), (STDERR_THREAD, "stderr")] {
            let calls = Arc::new(AtomicUsize::new(0));
            let (lines, log) = kept_log();
            let service = Arc::new(
                ProbeService::new(script("exec sleep 30", &calls), PROBE_LIMIT)
                    .with_log(log)
                    .refusing_thread(thread_name),
            );
            let start = Instant::now();
            let outcome = service.outcome(false);
            let failure = failure(&outcome);
            assert_eq!(failure.kind, ProbeFailureKind::Internal);
            // The error of the system is kept (ADR 011).
            assert_eq!(
                failure.detail,
                format!("the reader of {pipe} did not start: no thread")
            );
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "{:?}",
                start.elapsed()
            );
            assert!(service.lock().worker.is_none());
            wait_for("the log line", || !lines.lock().unwrap().is_empty());
            assert!(lines.lock().unwrap()[0].contains("(Internal): the reader of"));
        }
    }

    #[test]
    fn the_probe_thread_reaps_a_killed_worker_whose_reaper_did_not_start() {
        // A kill that the process survives, until the test lets it through.
        let deliver = Arc::new(AtomicBool::new(false));
        let kill = {
            let deliver = Arc::clone(&deliver);
            move |child: &mut Child| {
                if deliver.load(Ordering::SeqCst) {
                    child.kill()
                } else {
                    Ok(())
                }
            }
        };
        let calls = Arc::new(AtomicUsize::new(0));
        let service = Arc::new(
            ProbeService::new(
                script(
                    &format!("if [ \"$1\" = 1 ]; then exec sleep 30; fi; printf '%s\\n' '{LINE}'"),
                    &calls,
                ),
                Duration::from_millis(300),
            )
            .with_kill(kill)
            .refusing_thread(REAP_THREAD),
        );
        let first = service.outcome(false);
        assert_eq!(failure(&first).kind, ProbeFailureKind::TimedOut);
        assert!(service.lock().worker.is_some());
        // A request without refresh gets the last result and does not look at the process.
        assert_eq!(service.outcome(false), first);
        assert!(service.lock().worker.is_some());

        // The process ends. The probe thread, which gave its result, reaps it with no request.
        deliver.store(true, Ordering::SeqCst);
        wait_for("the reap by the probe thread", || {
            service.lock().worker.is_none()
        });
        assert_eq!(service.outcome(true), ProbeOutcome::Report(report()));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_later_request_releases_a_killed_worker_that_no_thread_reaps() {
        // The first kill panics in the probe thread. The drop of the guard then kills the worker,
        // the reaper does not start, and the panic ends the probe thread: no thread reaps.
        let panicked = Arc::new(AtomicBool::new(false));
        let kill = {
            let panicked = Arc::clone(&panicked);
            move |child: &mut Child| {
                if !panicked.swap(true, Ordering::SeqCst) {
                    panic!("a test panic in the kill");
                }
                child.kill()
            }
        };
        let calls = Arc::new(AtomicUsize::new(0));
        let service = Arc::new(
            ProbeService::new(
                script(
                    &format!("if [ \"$1\" = 1 ]; then exec sleep 30; fi; printf '%s\\n' '{LINE}'"),
                    &calls,
                ),
                Duration::from_millis(200),
            )
            .with_kill(kill)
            .refusing_thread(REAP_THREAD),
        );
        assert_eq!(
            failure(&service.outcome(false)).kind,
            ProbeFailureKind::Internal
        );
        wait_for("the end of the probe thread", || {
            service.lock().current.is_none()
        });
        assert!(service.lock().worker.is_some());

        // A request looks at the process, and starts a probe once the process is gone.
        let deadline = Instant::now() + Duration::from_secs(10);
        let outcome = loop {
            let outcome = service.outcome(true);
            if !matches!(&outcome, ProbeOutcome::Failed(failure) if failure.kind == ProbeFailureKind::StillRunning)
            {
                break outcome;
            }
            assert!(Instant::now() < deadline, "the worker was not released");
            thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(outcome, ProbeOutcome::Report(report()));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn each_output_that_is_not_one_probe_line_fails_the_probe() {
        for (text, expected) in [
            // A status other than 0, also with a valid line.
            (
                format!("printf '%s\\n' '{LINE}'; echo broken >&2; exit 1"),
                ProbeFailureKind::Exited,
            ),
            // A second line.
            (
                format!("printf '%s\\n%s\\n' '{LINE}' '{LINE}'"),
                ProbeFailureKind::InvalidOutput,
            ),
            // A wrong field.
            (
                format!(
                    "printf '%s\\n' '{}'",
                    LINE.replace(r#""available":true"#, r#""available":true,"x":1"#)
                ),
                ProbeFailureKind::InvalidOutput,
            ),
            // A missing locale.
            (
                format!(
                    "printf '%s\\n' '{}'",
                    LINE.replace(
                        r#",{"locale":"ja-JP","supported":false,"installed":false}"#,
                        ""
                    )
                ),
                ProbeFailureKind::InvalidOutput,
            ),
            // No output.
            ("exit 0".to_owned(), ProbeFailureKind::InvalidOutput),
            // An output longer than the bound, which the worker cannot finish writing.
            // The pipe closes after the bound, so `tr` fails, and the script still exits with 0.
            (
                "head -c 100000 /dev/zero | tr '\\0' 'a'; exit 0".to_owned(),
                ProbeFailureKind::InvalidOutput,
            ),
        ] {
            let calls = Arc::new(AtomicUsize::new(0));
            let service = Arc::new(ProbeService::new(script(&text, &calls), PROBE_LIMIT));
            let outcome = service.outcome(false);
            assert_eq!(failure(&outcome).kind, expected, "{text}: {outcome:?}");
        }
    }

    #[test]
    fn a_failed_probe_keeps_the_end_of_stderr_for_the_log() {
        let calls = Arc::new(AtomicUsize::new(0));
        let (lines, log) = kept_log();
        let service = Arc::new(
            ProbeService::new(
                script("echo 'the framework failed' >&2; exit 3", &calls),
                PROBE_LIMIT,
            )
            .with_log(log),
        );
        let outcome = service.outcome(false);
        let failure = failure(&outcome);
        assert_eq!(failure.kind, ProbeFailureKind::Exited);
        assert!(failure.detail.contains('3'), "{}", failure.detail);
        assert_eq!(failure.stderr, "the framework failed\n");
        wait_for("the log line", || !lines.lock().unwrap().is_empty());
        let lines = lines.lock().unwrap().clone();
        assert_eq!(lines.len(), 1);
        assert!(
            lines[0].starts_with("speech: the probe of the Apple worker failed (Exited): ")
                && lines[0].ends_with("; stderr: the framework failed"),
            "{lines:?}"
        );
    }

    #[test]
    fn a_program_that_does_not_exist_fails_to_start() {
        let directory = TestDirectory::new();
        let missing = directory.path.join("quipclip-speech-apple");
        let service = Arc::new(ProbeService::new(
            Box::new(move || Ok(probe_command(&missing))),
            PROBE_LIMIT,
        ));
        let outcome = service.outcome(false);
        let failure = failure(&outcome);
        assert_eq!(failure.kind, ProbeFailureKind::StartFailed);
        // The diagnostic of the system is kept (ADR 011).
        assert!(
            failure.detail.starts_with("the worker did not start: "),
            "{}",
            failure.detail
        );
        assert!(failure.detail.len() > "the worker did not start: ".len());
    }
}
