//! The watch over a preparation: the helper thread that runs it, the limits that end it, and the
//! reports of the check of the audio (ADR 050, ADR 097).

use super::preparation_clock::PreparationStageCell;
use super::{ExportCommandError, PREPARATION_CANCEL_GRACE, PREPARATION_POLL, PREPARATION_TIMEOUT};
use crate::ffmpeg::export::ExportErrorCode;
use crate::ffmpeg::AudioCheckProgress;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The time that the reads of the audio gaps of a preparation take together before the export thread
/// sends the first report of the check of the audio. So a short preparation sends none (ADR 097).
const CHECK_REPORT_DELAY: Duration = Duration::from_secs(1);

/// The least time between two reports of the check of the audio, as for the progress of the
/// measurement of loudness (ADR 061). So at most 4 reports go out each second, with one exception:
/// the last report of a preparation that succeeds does not wait, and it can go out at once after
/// another one (ADR 097).
const CHECK_REPORT_INTERVAL: Duration = Duration::from_millis(250);

/// The time limits of the watchdog of [`run_export_job_with`], and the times of its reports.
/// Production uses [`PreparationLimits::PRODUCTION`]. The tests use times of milliseconds.
///
/// [`run_export_job_with`]: super::run_export_job_with
#[derive(Debug, Clone, Copy)]
pub(in crate::commands) struct PreparationLimits {
    /// See [`PREPARATION_TIMEOUT`].
    pub(super) timeout: Duration,
    /// See [`PREPARATION_CANCEL_GRACE`].
    pub(super) grace: Duration,
    /// See [`PREPARATION_POLL`].
    pub(super) poll: Duration,
    /// See [`CHECK_REPORT_DELAY`].
    pub(super) report_delay: Duration,
    /// See [`CHECK_REPORT_INTERVAL`].
    pub(super) report_interval: Duration,
}

impl PreparationLimits {
    pub(in crate::commands) const PRODUCTION: Self = Self {
        timeout: PREPARATION_TIMEOUT,
        grace: PREPARATION_CANCEL_GRACE,
        poll: PREPARATION_POLL,
        report_delay: CHECK_REPORT_DELAY,
        report_interval: CHECK_REPORT_INTERVAL,
    };

    /// Limits of a test of another command that runs [`prepare_on_helper`], such as Export Frame
    /// (ADR 069).
    #[cfg(test)]
    pub(in crate::commands) const fn for_test(
        timeout: Duration,
        grace: Duration,
        poll: Duration,
    ) -> Self {
        Self {
            timeout,
            grace,
            poll,
            ..Self::PRODUCTION
        }
    }

    /// These limits for a preparation of `sources` sources: the timeout multiplied by their
    /// number, at least one. Preparation runs its bounded steps once for each source (ADR 050,
    /// ADR 053), so one limit covers the whole preparation without the reads that
    /// [`LongReadClock`] times.
    ///
    /// [`LongReadClock`]: super::preparation_clock::LongReadClock
    pub(in crate::commands) fn for_sources(self, sources: usize) -> Self {
        let factor = u32::try_from(sources.max(1)).unwrap_or(u32::MAX);
        Self {
            timeout: self.timeout.saturating_mul(factor),
            ..self
        }
    }
}

/// Run `prepare` on a helper thread named `name`, and watch it from this thread within `limits`.
///
/// `cancel` is the cancel flag of the caller: the slot of an export run, or the job of a
/// measurement of loudness (ADR 061). The rules are those of [`run_export_job_with`]: a cancel
/// before the call starts no helper, a cancel or the timeout ends the wait after the grace, an
/// abandoned helper drops its late answer on its own thread, and a cancel that comes after an
/// answer drops that answer. Every failure is the error that the caller reports.
///
/// `report` gets the progress of the check of the audio on this thread, while `prepare` runs
/// ([`CheckReporter`], ADR 097). A preparation that reads no audio gaps never calls it.
///
/// [`run_export_job_with`]: super::run_export_job_with
pub(in crate::commands) fn prepare_on_helper<T, Report, Prepare>(
    name: &str,
    cancel: &AtomicBool,
    limits: PreparationLimits,
    report: Report,
    prepare: Prepare,
) -> Result<T, ExportCommandError>
where
    T: Send + 'static,
    Report: FnMut(AudioCheckProgress),
    Prepare: FnOnce(&AtomicBool, &PreparationStageCell) -> Result<T, ExportCommandError>
        + Send
        + 'static,
{
    // Before the spawn: a run that a Stop reached before it started does not touch the file
    // system at all.
    if cancel.load(Ordering::SeqCst) {
        return Err(ExportCommandError::new(ExportErrorCode::Canceled));
    }
    let stop = Arc::new(AtomicBool::new(cancel.load(Ordering::SeqCst)));
    let stage = Arc::new(PreparationStageCell::default());
    // A rendezvous channel. A send completes only when this thread receives the answer, so no
    // answer waits in a buffer after this thread stopped waiting. The send of an abandoned
    // helper fails, and the answer drops on the helper thread.
    let (sender, receiver) = std::sync::mpsc::sync_channel::<Result<T, ExportCommandError>>(0);
    let spawned = {
        let stop = Arc::clone(&stop);
        let stage = Arc::clone(&stage);
        std::thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    prepare(&stop, &stage)
                }))
                .unwrap_or_else(|payload| Err(panic_error(payload.as_ref())));
                // A failed send means that the watching thread stopped waiting. The answer then
                // drops here, on this thread.
                let _ = sender.send(answer);
            })
    };
    if let Err(error) = spawned {
        return Err(ExportCommandError::with_detail(
            ExportErrorCode::CommandExecutionFailed,
            error.to_string(),
        ));
    }
    let reporter = CheckReporter::new(limits, report);
    let answer = watch_preparation(&receiver, cancel, &stop, &stage, limits, reporter);
    // Before the report, so the send of an abandoned helper fails from now on.
    drop(receiver);
    let prepared = answer?;
    if cancel.load(Ordering::SeqCst) {
        drop(prepared);
        return Err(ExportCommandError::new(ExportErrorCode::Canceled));
    }
    Ok(prepared)
}

/// Sends the progress of the check of the audio from the thread that watches the preparation (ADR
/// 097). The threads that read the audio only store it, so a slow page never holds a read.
///
/// - The first report goes when the copies of the audio (ADR 112) and the reads of the audio gaps took
///   [`PreparationLimits::report_delay`] together, also when their value is 0.
/// - After it, a report goes when the value changed, and at least
///   [`PreparationLimits::report_interval`] after the last one.
/// - When the preparation succeeds after a first report, the last report has the total. It goes at
///   once and only when no report had the total before.
///
/// `report` does not hold the watch. `AppHandle::emit` and a Tauri channel only put the message in
/// the queue of the main thread, and they do not wait for the page ([`ExportJournal`], "The lock").
/// The watching thread looks for a Stop in front of each report. A report that is on its way when the
/// Stop comes can still arrive.
///
/// [`ExportJournal`]: crate::commands::export_journal::ExportJournal
pub(super) struct CheckReporter<Report> {
    limits: PreparationLimits,
    report: Report,
    /// The last report, and the time after it was sent.
    last: Option<(AudioCheckProgress, Instant)>,
}

impl<Report: FnMut(AudioCheckProgress)> CheckReporter<Report> {
    pub(super) fn new(limits: PreparationLimits, report: Report) -> Self {
        Self {
            limits,
            report,
            last: None,
        }
    }

    /// Send the progress in `stage` when a report is due.
    pub(super) fn poll(&mut self, stage: &PreparationStageCell) {
        let Some(progress) = stage.check_progress() else {
            return;
        };
        let due = match &self.last {
            None => stage.reported_read_time() >= self.limits.report_delay,
            Some((sent, at)) => *sent != progress && at.elapsed() >= self.limits.report_interval,
        };
        if due {
            self.send(progress);
        }
    }

    /// Send the last report of a preparation that succeeded.
    fn succeeded(&mut self) {
        if let Some((sent, _)) = self.last {
            if sent.read_us < sent.total_us {
                self.send(AudioCheckProgress {
                    read_us: sent.total_us,
                    ..sent
                });
            }
        }
    }

    fn send(&mut self, progress: AudioCheckProgress) {
        (self.report)(progress);
        self.last = Some((progress, Instant::now()));
    }
}

/// Wait for the answer of the helper thread of preparation, within `limits`, and send the progress
/// of the check of the audio through `reporter` meanwhile. See [`run_export_job_with`] for the
/// rules.
///
/// [`run_export_job_with`]: super::run_export_job_with
pub(super) fn watch_preparation<T, Report: FnMut(AudioCheckProgress)>(
    receiver: &std::sync::mpsc::Receiver<Result<T, ExportCommandError>>,
    cancel: &AtomicBool,
    stop: &AtomicBool,
    stage: &PreparationStageCell,
    limits: PreparationLimits,
    mut reporter: CheckReporter<Report>,
) -> Result<T, ExportCommandError> {
    use std::sync::mpsc::RecvTimeoutError;

    let started = Instant::now();
    loop {
        match receiver.recv_timeout(limits.poll) {
            // A cancel wins over the failure that it caused or raced. A prepared export goes on
            // to the cancel check of `run_export_job_with`, which drops it.
            Ok(Err(_)) if cancel.load(Ordering::SeqCst) => {
                return Err(ExportCommandError::new(ExportErrorCode::Canceled))
            }
            Ok(answer) => {
                // No report after a cancel, also when it comes in the poll of the answer.
                if answer.is_ok() && !cancel.load(Ordering::SeqCst) {
                    reporter.succeeded();
                }
                return answer;
            }
            // The helper always sends before it ends, so this means that it ended without an
            // answer. It is reported, as a panic is.
            Err(RecvTimeoutError::Disconnected) => {
                return Err(ExportCommandError::new(
                    ExportErrorCode::CommandExecutionFailed,
                ))
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
        if cancel.load(Ordering::SeqCst) {
            stop_preparation(receiver, stop, limits.grace);
            return Err(ExportCommandError::new(ExportErrorCode::Canceled));
        }
        let counted = started.elapsed().saturating_sub(stage.long_read_time());
        if counted >= limits.timeout {
            // Read before the stop, which can move the helper to its next step.
            let running = stage.detail();
            stop_preparation(receiver, stop, limits.grace);
            if cancel.load(Ordering::SeqCst) {
                return Err(ExportCommandError::new(ExportErrorCode::Canceled));
            }
            return Err(ExportCommandError::with_detail(
                ExportErrorCode::PreparationTimedOut,
                running,
            ));
        }
        // After the cancel and the limit, so neither gets a report behind it.
        reporter.poll(stage);
    }
}

/// Set the stop flag of the helper thread, and wait up to `grace` for its answer.
///
/// The caller reports the end of the run itself, so the answer only matters for its cleanup. A
/// prepared export that comes in the grace drops here, and its reservation guard deletes the
/// temporary file before the report. A prepared measurement removes its work directory in the
/// same way.
fn stop_preparation<T>(
    receiver: &std::sync::mpsc::Receiver<Result<T, ExportCommandError>>,
    stop: &AtomicBool,
    grace: Duration,
) {
    stop.store(true, Ordering::SeqCst);
    if let Ok(Ok(prepared)) = receiver.recv_timeout(grace) {
        drop(prepared);
    }
}

/// The report of a panic in preparation. A panic is not an enumerable condition, so ADR 011 keeps
/// its message as the detail, when the payload is text.
fn panic_error(payload: &(dyn std::any::Any + Send)) -> ExportCommandError {
    let message = payload
        .downcast_ref::<&str>()
        .map(|text| (*text).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned());
    match message {
        Some(message) => {
            ExportCommandError::with_detail(ExportErrorCode::CommandExecutionFailed, message)
        }
        None => ExportCommandError::new(ExportErrorCode::CommandExecutionFailed),
    }
}
