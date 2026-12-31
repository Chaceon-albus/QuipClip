//! The run of a prepared export: the process stage, the success check, the last look at the cancel
//! flag, and the publication (ADR 016).

use super::events::{emit_event, emit_failed, progress_event, ExportEvent, ExportStart};
use super::output_checks::{verified_audio_output, verified_copy_streams, verified_frame_count};
use super::{ExportCommandError, PreparedExport};
use crate::commands::export_output::PublishedExports;
use crate::ffmpeg::export::{
    run_export_process, ExportErrorCode, ExportProcessOutcome, ExportProcessRequest,
    ExportProcessStatus, ExportSlot, PendingOutput, ProgressSnapshot,
};
use crate::ffmpeg::{self, OutputAudioProbe, ProbeError};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use tauri::Manager;

/// How long the process supervisor sleeps between two looks at the child and the cancel flag.
///
/// This is the whole latency budget of a cancel request and of a progress snapshot reaching
/// the frontend, so it is the caller's choice rather than a constant inside
/// `ffmpeg::export::process`. A tenth of a second is faster than a person perceives a button
/// as unresponsive, and far slower than the rate at which the supervision loop costs anything.
const PROGRESS_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Report one export from its first event to its last.
///
/// `slot` is owned here and dropped when this returns, which releases the export slot on
/// every exit path, an unwind included.
pub(super) fn run_export_worker(
    app: &tauri::AppHandle,
    slot: ExportSlot,
    prepared: PreparedExport,
    start: &ExportStart,
) {
    let run_id = start.run_id.clone();
    emit_event(
        app,
        ExportEvent::Started {
            run_id: run_id.clone(),
            output_path: start.output_path.clone(),
            segment_count: start.segment_count,
            total_duration_us: start.total_duration_us,
            expected_frames: start.expected_frames,
        },
    );

    let output_path = start.output_path.clone();
    // The published path, as a path. `output_path` is its lossy string form for the event, and
    // the show command must name the file that the rename wrote.
    let destination = prepared.pending.destination().to_path_buf();
    // A panic inside the run has to be turned back into a report. A lost report cannot be
    // tolerated -- the interface sits on "exporting" forever, with no timeout, and
    // `cancel_export` answers `false` because the slot is already free -- so the run needs the
    // protection that [`run_export_job_with`] gives preparation. It is reachable by
    // the mechanism this module already names: `run_export_process` calls
    // `std::thread::spawn` twice, and that panics rather than returning an error when the
    // operating system refuses a thread.
    //
    // Every guard has already run by the time the panic arm below is reached. The unwind
    // passes `ChildGuard`, which kills and reaps ffmpeg, `PendingOutput`, which deletes the
    // reservation, and `WorkDirectory`, which removes the work directory of ADR 055. `slot`
    // is released by the drop at the end of this function. So this
    // arm cleans nothing up. It only supplies the report that would otherwise never come.
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run_export(app, &slot, prepared, &run_id)
    }));
    match outcome {
        Ok(Ok(frames)) => {
            // Recorded before the event, so a show request that follows the event finds the
            // file. The command takes the path from this record and never from the web view
            // (`commands::export_output`).
            if let Some(published) = app.try_state::<PublishedExports>() {
                published.record(&run_id, destination);
            }
            emit_event(
                app,
                ExportEvent::Finished {
                    run_id,
                    output_path,
                    frames,
                },
            );
        }
        Ok(Err(error)) => emit_failed(app, &run_id, error),
        Err(_) => emit_failed(
            app,
            &run_id,
            ExportCommandError::new(ExportErrorCode::CommandExecutionFailed),
        ),
    }
}

/// Run the process stage, verify what it produced, and publish the output.
///
/// This is the thin shell `commands::capabilities::run_probe_worker` is: it closes over the
/// [`tauri::AppHandle`] and hands [`run_export_with`] a plain event sink. Everything worth a
/// test is in that function, because this crate does not enable tauri's `test` feature and
/// nothing that takes an `AppHandle` can be called from a test at all.
fn run_export(
    app: &tauri::AppHandle,
    slot: &ExportSlot,
    prepared: PreparedExport,
    run_id: &str,
) -> Result<u64, ExportCommandError> {
    run_export_with(
        slot,
        prepared,
        run_id,
        |event| emit_event(app, event),
        |request, on_progress| run_export_process(request, on_progress),
        ffmpeg::probe_output_audio,
    )
}

/// Run the process stage, verify what it produced, and publish the output, reporting through
/// `emit`, running the child through `process`, and reading a finished file back through
/// `probe_output`: the file of an export without video, and the file of an export with video that
/// copies its audio.
///
/// The three checks between the process exiting and the rename are obligations 4 and 5 of
/// the documentation of [`super`], in the order ADR 016 requires them: the success check, then
/// the cancel flag, then the publication. The success check is the frame count for a plan
/// with video, followed by [`verified_copy_streams`] when that plan copies its audio (ADR 048),
/// and [`verified_audio_output`] for a plan without video. A failed check returns
/// before the cancel flag is read and before `publishing` is emitted, and the early return
/// drops the reservation, whose guard deletes the temporary file as on every other failure.
///
/// `emit`, `process`, and `probe_output` are parameters for the same reason: this order is the
/// whole point of the function, and a test has to be able to observe it. `process` lets a test
/// return a chosen outcome, and set the cancel flag from inside the call, without an ffmpeg;
/// `probe_output` lets it choose what ffprobe reports about the finished file, without an
/// ffprobe, and receives the run's cancel flag, so a test can stop a slow probe; `emit` lets it
/// assert which events the order did and did not produce.
pub(super) fn run_export_with<Emit, Process, ProbeOutput>(
    slot: &ExportSlot,
    prepared: PreparedExport,
    run_id: &str,
    emit: Emit,
    process: Process,
    probe_output: ProbeOutput,
) -> Result<u64, ExportCommandError>
where
    Emit: Fn(ExportEvent),
    Process: FnOnce(
        ExportProcessRequest<'_>,
        &mut dyn FnMut(&ProgressSnapshot),
    ) -> std::io::Result<ExportProcessOutcome>,
    ProbeOutput: FnOnce(&Path, &Path, &AtomicBool) -> Result<OutputAudioProbe, ProbeError>,
{
    let PreparedExport {
        plan,
        ffmpeg,
        ffprobe,
        arguments,
        audio_arguments,
        pending,
        work,
        ..
    } = prepared;
    let expected_frames = plan.expected_frames();
    let cancel = slot.cancel_flag();

    // `ffmpeg` runs with `-y`, so it would write over another file that has the reserved name.
    check_reservation(&pending)?;
    let outcome = process(
        ExportProcessRequest {
            ffmpeg: &ffmpeg,
            arguments: &arguments,
            audio_arguments: audio_arguments.as_deref(),
            // Every export runs in its work directory, whose files its commands name by their
            // names alone (ADR 055).
            working_directory: Some(work.path()),
            cancel: cancel.as_ref(),
            poll: PROGRESS_POLL_INTERVAL,
        },
        &mut |snapshot| {
            if let Some(event) = progress_event(run_id, snapshot, expected_frames) {
                emit(event);
            }
        },
    );
    // Both processes have ended and are reaped, so nothing holds the directory any more. It is
    // removed before the checks and the rename (ADR 055). A process that did not start leaves
    // it too.
    work.remove();
    let outcome = outcome.map_err(|error| {
        ExportCommandError::with_detail(ExportErrorCode::FfmpegSpawnFailed, error.to_string())
    })?;

    match outcome.status {
        ExportProcessStatus::Canceled => {
            return Err(ExportCommandError::new(ExportErrorCode::Canceled));
        }
        ExportProcessStatus::Exited {
            success: false,
            code,
        } => {
            return Err(ExportCommandError {
                detail: outcome.stderr_detail(),
                exit_code: code,
                ..ExportCommandError::new(ExportErrorCode::FfmpegProcessFailed)
            });
        }
        ExportProcessStatus::Exited { success: true, .. } => {}
    }

    // The checks below can read the file back, and it must be the one that `ffmpeg` got.
    check_reservation(&pending)?;

    // The success check. A plan with video counts its frames. A plan without video writes no
    // frames, and its progress cannot stand in for them: an audio-only block carries no `frame`
    // key, and `out_time_us` is wrong under `-copyts` (ADR 014 measurement 12). So the check
    // reads the finished file back instead, and an export without video reports no frames.
    let frames = if plan.video.is_some() {
        let frames = verified_frame_count(
            expected_frames,
            outcome.last_progress.as_ref(),
            outcome.stderr_detail(),
        )?;
        // The frame count says nothing about audio that the export copies, so the file is read
        // back for its streams too (ADR 048).
        if plan.copied_audio.is_some() {
            verified_copy_streams(outcome.stderr_detail(), || {
                probe_output(&ffprobe, pending.path(), cancel.as_ref())
            })?;
        }
        frames
    } else {
        // A plan without video encodes its audio or copies it (ADR 048). The copy has no
        // `PlannedAudio`, and its expected duration is the total duration, as for the encode. Its
        // check adds the start of the audio, which a copy keeps.
        let expected = plan
            .audio
            .as_ref()
            .map_or(plan.total_duration, |audio| audio.expected_duration);
        verified_audio_output(
            expected,
            plan.copied_audio.is_some(),
            outcome.last_progress.as_ref(),
            outcome.stderr_detail(),
            || probe_output(&ffprobe, pending.path(), cancel.as_ref()),
        )?;
        0
    };

    // ADR 016's second cancel test. Without it a cancel that arrives during the last seconds
    // of the encode still renames the output over the file the user chose. It runs after the
    // success check, so it also covers a cancel that arrives just after ffprobe read the output;
    // one that arrives while ffprobe runs stops the probe itself (`ProbeError::Canceled`).
    if slot.is_canceled() {
        return Err(ExportCommandError::new(ExportErrorCode::Canceled));
    }

    emit(ExportEvent::Publishing {
        run_id: run_id.to_owned(),
    });
    // `commit` is `commit_within(EXPORT_PUBLISH_BUDGET)`. Naming the budget here as well would
    // put one policy in two places, and `output.rs` states that `commit` is its only caller.
    // Keep the diagnostic only when a raw operating-system code proves the operating system
    // wrote it. `fsutil` manufactures more than one error on this path: the Unix refusal to
    // overwrite a read-only destination, where no system call ran, and on Windows an
    // `InvalidInput` from the path resolution above the retry loop. Every one of them carries a
    // Rust-authored English message, which ADR 011 keeps out of the interface, and none carries a
    // raw code, so this one guard covers them all. `outputRenameFailed` is the whole account of
    // those cases on its own. `commands/settings.rs`'s `map_io_error` and `commands/project.rs`
    // apply the same guard.
    pending
        .commit()
        .map_err(|error| output_error(ExportErrorCode::OutputRenameFailed, &error))?;

    Ok(frames)
}

/// Refuse a reservation whose path does not lead to the reserved file any more. Only an export that
/// must create its file can fail here ([`PendingOutput::check_reservation`]).
fn check_reservation(pending: &PendingOutput) -> Result<(), ExportCommandError> {
    pending
        .check_reservation()
        .map_err(|error| output_error(ExportErrorCode::OutputNotWritable, &error))
}

/// `code` for a fault of the output file, with a diagnostic only when the operating system wrote it
/// (ADR 011).
fn output_error(code: ExportErrorCode, error: &std::io::Error) -> ExportCommandError {
    match error.raw_os_error() {
        Some(_) => ExportCommandError::with_detail(code, error.to_string()),
        None => ExportCommandError::new(code),
    }
}
