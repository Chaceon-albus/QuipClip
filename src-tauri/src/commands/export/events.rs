//! What a run reports on `export:progress`: the payloads, the values in them, and the one way out,
//! through the export journal (ADR 016, ADR 051).

use super::{ExportCommandError, PreparedExport};
use crate::commands::export_journal::{ExportJournal, SequencedEvent};
use crate::ffmpeg::export::{ExportErrorCode, ExportStreams, ProgressSnapshot};
use crate::ffmpeg::AudioCheckProgress;
use crate::time::Rational;
use serde::Serialize;
use std::path::Path;
use tauri::{Emitter, Manager};

/// The Tauri event every export run reports through.
const EVENT_NAME: &str = "export:progress";

/// `Number.MAX_SAFE_INTEGER`. `totalDurationUs` crosses as a JavaScript number, and the
/// frontend validator rejects a value above this bound outright.
const JAVASCRIPT_MAX_SAFE_INTEGER: i128 = 9_007_199_254_740_991;

/// Microseconds in one second, as the exact factor [`duration_microseconds`] multiplies by.
const MICROSECONDS_PER_SECOND: i128 = 1_000_000;

/// The facts of a prepared run.
///
/// The run builds it after preparation and keeps it for its later events. The `started` event
/// reports each fact but the preset id and the stream choice. It is not on the wire as a whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportStart {
    pub run_id: String,
    pub preset_id: String,
    /// The stream choice of the request, as the run uses it.
    pub streams: ExportStreams,
    pub output_path: String,
    pub segment_count: u32,
    pub total_duration_us: u64,
    /// Absent for an export without video, which writes no frames: its progress has no total,
    /// and the interface shows it as indeterminate (ADR 025).
    pub expected_frames: Option<u64>,
}

/// One `export:progress` event payload.
///
/// Every variant carries `runId`, so the frontend can discard an event that does not belong
/// to the run it started.
///
/// Both serde attributes below are required together, exactly as in
/// `commands::capabilities`. `rename_all` renames the variants into the `event` tag
/// value. `rename_all_fields` renames each variant's *fields*, and dropping it would ship
/// `run_id` verbatim: the frontend's strict `validateExportProgressEvent` would then reject
/// every event, and the interface would sit on "exporting" forever with no completion and no
/// failure ever arriving.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "event",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ExportEvent {
    /// The run took the export slot, and its export thread prepares it. A run that started at
    /// once and a run that waited both send it first. A run that a cancel withdrew from the
    /// queue, or whose thread the system refused, sends only `failed`.
    Preparing {
        run_id: String,
    },
    /// How much of the audio the reads of the audio gaps read, while the export thread prepares the
    /// run (ADR 097). It comes only between [`Self::Preparing`] and [`Self::Started`] or the end of
    /// the run, and only when these reads take long (`CHECK_REPORT_DELAY`).
    PreparationProgress {
        run_id: String,
        /// From 0 to `total_us`.
        read_us: u64,
        /// Above 0, and the same in each event of a run.
        total_us: u64,
    },
    Started {
        run_id: String,
        output_path: String,
        segment_count: u32,
        total_duration_us: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        expected_frames: Option<u64>,
    },
    Progress {
        run_id: String,
        frame: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        expected_frames: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        fps: Option<Rational>,
        #[serde(skip_serializing_if = "Option::is_none")]
        speed: Option<Rational>,
        #[serde(skip_serializing_if = "Option::is_none")]
        total_size: Option<u64>,
    },
    Publishing {
        run_id: String,
    },
    Finished {
        run_id: String,
        output_path: String,
        frames: u64,
    },
    Failed {
        run_id: String,
        code: ExportErrorCode,
        #[serde(skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        exit_code: Option<i32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        encoder: Option<String>,
        /// See [`ExportCommandError::measured_duration_us`].
        #[serde(skip_serializing_if = "Option::is_none")]
        measured_duration_us: Option<u64>,
        /// See [`ExportCommandError::expected_duration_us`].
        #[serde(skip_serializing_if = "Option::is_none")]
        expected_duration_us: Option<u64>,
    },
}

/// Build the facts of a prepared run, which the `started` event reports.
pub(super) fn start_payload(run_id: &str, prepared: &PreparedExport) -> ExportStart {
    ExportStart {
        run_id: run_id.to_owned(),
        preset_id: prepared.preset_id.clone(),
        streams: prepared.streams,
        output_path: path_to_string(prepared.pending.destination()),
        // The segments of the user, which `resolve_request` held between 1 and the number of
        // pieces. The pieces are not what the user counts (ADR 053).
        segment_count: prepared.segment_count,
        total_duration_us: duration_microseconds(prepared.plan.total_duration),
        expected_frames: prepared.plan.expected_frames(),
    }
}

/// Convert an exact duration in seconds into whole microseconds, rounding half away from zero.
///
/// The multiplication is exact, in `i128`, and the division rounds once at the end. Going
/// through `f64` instead would lose the exactness ADR 002 protects, and it would do so
/// silently: a `Rational` of `1/3` seconds is representable here to the microsecond, and is
/// not representable in binary floating point at all.
///
/// The result is clamped into the non-negative JavaScript safe-integer range the wire
/// contract requires. A negative total duration is not reachable -- `build_plan` rejects a
/// segment whose `in_pts` is not strictly before its `out_pts` -- and the upper clamp stands
/// at roughly 285 years of output.
pub(super) fn duration_microseconds(seconds: Rational) -> u64 {
    let numerator = i128::from(seconds.num()) * MICROSECONDS_PER_SECOND;
    let denominator = i128::from(seconds.den());
    // `Rational::new` guarantees a positive denominator, so the sign of the rounding offset
    // follows the numerator alone.
    let offset = if numerator < 0 {
        -denominator / 2
    } else {
        denominator / 2
    };
    let microseconds = (numerator + offset) / denominator;
    u64::try_from(microseconds.clamp(0, JAVASCRIPT_MAX_SAFE_INTEGER)).unwrap_or(0)
}

/// Turn one progress snapshot into the event the frontend accepts, or into nothing.
///
/// A snapshot with no `frame` produces no event at all. `frame` is required on the wire, and
/// the frontend's strict validator drops a whole event that is missing it, so emitting one
/// would cost a progress update and gain nothing. Every snapshot of an export without video is
/// such a snapshot (see [`ProgressSnapshot::frame`]), so that export sends no progress event,
/// and the interface shows its `running` phase as indeterminate.
///
/// `fps` and `speed` are filtered the same way and for the same reason. The validator accepts
/// only a strictly positive `fps` and a non-negative `speed`, and ffmpeg really does write
/// `fps=0.00` in the first blocks of a run, before it has a rate to report. Passing that
/// value on would make the frontend reject the entire event, and the progress bar would stall
/// exactly at the start, where a user is most likely to be watching it.
pub(super) fn progress_event(
    run_id: &str,
    snapshot: &ProgressSnapshot,
    expected_frames: Option<u64>,
) -> Option<ExportEvent> {
    let frame = snapshot.frame?;
    Some(ExportEvent::Progress {
        run_id: run_id.to_owned(),
        frame,
        expected_frames,
        fps: snapshot.fps.filter(|rate| rate.num() > 0),
        speed: snapshot.speed.filter(|rate| rate.num() >= 0),
        total_size: snapshot.total_size,
    })
}

/// The event that reports `progress`, the progress of the check of the audio, for the run `run_id`
/// (ADR 097).
pub(super) fn preparation_event(run_id: &str, progress: AudioCheckProgress) -> ExportEvent {
    ExportEvent::PreparationProgress {
        run_id: run_id.to_owned(),
        read_us: progress.read_us,
        total_us: progress.total_us,
    }
}

pub(super) fn emit_failed(app: &tauri::AppHandle, run_id: &str, error: ExportCommandError) {
    emit_event(app, failed_event(run_id, error));
}

/// The `failed` event that reports `error`, field for field.
pub(super) fn failed_event(run_id: &str, error: ExportCommandError) -> ExportEvent {
    ExportEvent::Failed {
        run_id: run_id.to_owned(),
        code: error.code,
        detail: error.detail,
        exit_code: error.exit_code,
        encoder: error.encoder,
        measured_duration_us: error.measured_duration_us,
        expected_duration_us: error.expected_duration_us,
    }
}

/// Send `event` through the export journal, which gives it its sequence number and applies it to
/// its run (`commands::export_journal`). Every export event goes out here.
///
/// The journal calls `app.emit` while it holds its lock. This is safe because no export event
/// comes from the main thread: see [`ExportJournal`].
pub(super) fn emit_event(app: &tauri::AppHandle, event: ExportEvent) {
    // A failed emit means nobody is listening, for example because the window closed during
    // the encode. It must never propagate: this is called from the progress callback, which
    // runs inside `run_export_process`'s supervision loop, and a panic there unwinds straight
    // out of that function and loses the whole outcome -- no status, no stderr, no frame
    // count -- leaving the caller with nothing to report but the panic.
    match app.try_state::<ExportJournal>() {
        Some(journal) => journal.emit(event, |seq, event| {
            let _ = app.emit(EVENT_NAME, SequencedEvent { seq, event });
        }),
        None => {
            // `lib.rs` manages the journal, so this is a fault of the program. The event still
            // goes out, without a number, so that the interface does not wait for it forever.
            debug_assert!(false, "the export journal is not managed state");
            let _ = app.emit(EVENT_NAME, event);
        }
    }
}

pub(super) fn path_to_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}
