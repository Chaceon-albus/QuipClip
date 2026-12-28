//! The command `export_piece_starts` (ADR 091, "The times of the edited video"): the start of each
//! piece of an export in the audio of that export.
//!
//! Save Subtitles moves the cues of a video to the times of the edited video with these starts.
//! The page cannot compute them: the export rounds each piece to whole samples and whole frames,
//! and only the plan has those numbers. [`export_piece_starts`] does these steps. Step 1 runs in
//! the async command, and the other steps run on one thread of the blocking pool of the async
//! runtime, never on the main thread:
//!
//! 1. It refuses each request on a target other than macOS and Windows with `unsupportedTarget`,
//!    before it reads the request.
//! 2. It decodes the request and checks its preset. A refusal is `invalidRequest`, with the fault
//!    as its diagnostic (ADR 011).
//! 3. It prepares the plan of the export as a recognition reads it ([`recognition_scope`]), on a
//!    helper thread with the time limits of ADR 050 ([`prepare_on_helper`]).
//! 4. It applies the rule "The start of each piece" of ADR 085 to the plan ([`piece_starts`]), as
//!    a recognition does for its `finished` message.
//!
//! # The steps that it leaves out
//!
//! The preparation is [`prepare_timing_with`]: the check of the request, the discovery of FFmpeg,
//! the revision check, the re-probe and the reads of the start of the audio of each source, and the
//! plan. These are the functions that the preparation of a recognition runs, in the same order. It
//! leaves out each step of that preparation that cannot change a start:
//!
//! - The option probe of ADR 055, the graph file and the command. They come after the plan, and no
//!   FFmpeg runs here.
//! - The FLV input (ADR 046) and the read of the audio gaps. The plan does not read the first, and
//!   it reads the second only for the cuts of the audio and their limit, which change no start (ADR
//!   096). That read decodes the audio of every piece, so it can take minutes.
//! - The work directory (ADR 055), which only these steps use.
//!
//! So the plan knows no gap between two audio frames. It cuts only the silence before the first
//! sample of a source, and it cannot give `audioGapTooLong`. The export of the same pieces reads
//! the gaps itself, and it can give that code.
//!
//! # Two calls, a reload and an exit
//!
//! The command follows `import_media`: one request, one answer, no job, no slot and no cancel. It
//! writes no file of its own and changes no state of the application, so nothing needs a guard:
//!
//! - Two calls at the same time, or a call during a recognition or an export, run beside each other.
//!   Each one runs its own ffprobe and gets its own answer. The page asks once for each save, so few
//!   calls run at a time.
//! - After a reload of the page, the call of the old page runs to its end, and its answer goes to
//!   no page. The time limits end a call whose file system does not answer:
//!   `preparationTimedOut`, after 180 s for each source. A thread that is blocked in such a call
//!   stays until the call returns (ADR 050).
//! - An exit of the application (ADR 017) does not wait for a call and does not stop its ffprobe, as
//!   for an import. ffprobe only reads the source, and it ends at the end of its read.

use super::audio_job::{parse_object, Places};
use super::export::{
    discover_for_export, prepare_on_helper, prepare_timing_with, validate_request_preset,
    ExportCommandError, ExportPieceWire, ExportSourceWire, PlanScope, PreparationLimits,
    TimingPreparation,
};
use super::speech_recognition::{piece_starts, recognition_scope, StartsFailure};
use crate::ffmpeg::export::{ExportErrorCode, ExportPlan};
use crate::ffmpeg::{self, FfmpegPaths, FirstAudioPacket, LocateError, MediaProbe, ProbeError};
use crate::settings::Preset;
use crate::speech;
use crate::speech::recognition::job::unlisted_code_detail;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use tauri::AppHandle;

/// The request of [`export_piece_starts`]: the fields of the request of a recognition of the whole
/// export (`StartRecognitionRequest`) that decide the plan. The kind of the sources gives the
/// streams ([`recognition_scope`]), so the request does not name them.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PieceStartsRequest {
    /// See `ExportRequestWire::sources`.
    pub sources: Vec<ExportSourceWire>,
    /// See `ExportRequestWire::pieces`. The starts of the answer come in this order.
    pub pieces: Vec<ExportPieceWire>,
    /// See `ExportRequestWire::segment_count`.
    pub segment_count: u32,
    /// The preset that the setup step of the export would use, whole. The starts depend on its
    /// frame rate and its sample rate.
    pub preset: Preset,
}

impl PieceStartsRequest {
    /// The fields of this request that decide the plan, as a recognition reads them.
    fn plan_scope(&self) -> PlanScope<'_> {
        recognition_scope(
            &self.sources,
            &self.pieces,
            self.segment_count,
            &self.preset,
        )
    }
}

/// The answer of [`export_piece_starts`].
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportPieceStarts {
    /// The start of each piece of the request in the audio of the export, in seconds, in the order
    /// of the pieces of the request, as the `finished` message of a recognition gives them. The
    /// first is 0, and no start is before the start in front of it.
    pub starts: Vec<f64>,
}

/// The stable codes of a failed [`export_piece_starts`] (ADR 011).
/// `src/features/speech/pieceStarts/failure.ts` lists the same names in the same order, and its test
/// reads this enum.
///
/// The codes after `NoAudio` are codes of the preparation of an export, with the meaning that
/// [`ExportErrorCode`] gives them, in the order of `PREPARATION_END_CODES` of a recognition. That
/// list has six more codes, which need a step that this command leaves out: `audioGapTooLong`,
/// `workDirectoryUnavailable`, `graphFileUnsupported`, `audioFormatChangeUnsupported`,
/// `ffmpegSpawnFailed` and `ffmpegProcessFailed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PieceStartsErrorCode {
    /// The target is neither macOS nor Windows (ADR 092, "Scope").
    UnsupportedTarget,
    /// The request has the wrong shape, or its preset fails the rules of the settings file. The
    /// diagnostic names the fault.
    InvalidRequest,
    /// No piece reads an audio stream, as for a recognition.
    NoAudio,
    AppDataUnavailable,
    FfmpegPairMissing,
    FfprobeSpawnFailed,
    FfprobeProcessFailed,
    FfprobeParseFailed,
    FfprobeTimedOut,
    PreparationTimedOut,
    NoSegments,
    TooManySegments,
    InvalidSources,
    InvalidSegmentCount,
    /// Also a plan that the starts cannot represent, as for a recognition.
    InvalidSegment,
    SourcePathInvalid,
    SourceNotFound,
    SourceNotFile,
    SourceRevisionMismatch,
    AudioStreamChanged,
    SourceKindChanged,
    SourceFrameRateUnknown,
    SourceAudioRateUnknown,
    /// The command could not complete in a way that has no code, or the preparation failed with a
    /// code that is not in this list. The diagnostic then names that code.
    CommandExecutionFailed,
    PiecesOutOfOrder,
    TooManySources,
}

impl PieceStartsErrorCode {
    /// The code of a failure of the preparation, or `None` for a code that is not in the list.
    fn of_preparation(code: ExportErrorCode) -> Option<Self> {
        Some(match code {
            ExportErrorCode::AppDataUnavailable => Self::AppDataUnavailable,
            ExportErrorCode::FfmpegPairMissing => Self::FfmpegPairMissing,
            ExportErrorCode::FfprobeSpawnFailed => Self::FfprobeSpawnFailed,
            ExportErrorCode::FfprobeProcessFailed => Self::FfprobeProcessFailed,
            ExportErrorCode::FfprobeParseFailed => Self::FfprobeParseFailed,
            ExportErrorCode::FfprobeTimedOut => Self::FfprobeTimedOut,
            ExportErrorCode::PreparationTimedOut => Self::PreparationTimedOut,
            ExportErrorCode::NoSegments => Self::NoSegments,
            ExportErrorCode::TooManySegments => Self::TooManySegments,
            ExportErrorCode::InvalidSources => Self::InvalidSources,
            ExportErrorCode::InvalidSegmentCount => Self::InvalidSegmentCount,
            ExportErrorCode::InvalidSegment => Self::InvalidSegment,
            ExportErrorCode::SourcePathInvalid => Self::SourcePathInvalid,
            ExportErrorCode::SourceNotFound => Self::SourceNotFound,
            ExportErrorCode::SourceNotFile => Self::SourceNotFile,
            ExportErrorCode::SourceRevisionMismatch => Self::SourceRevisionMismatch,
            ExportErrorCode::AudioStreamChanged => Self::AudioStreamChanged,
            ExportErrorCode::SourceKindChanged => Self::SourceKindChanged,
            ExportErrorCode::SourceFrameRateUnknown => Self::SourceFrameRateUnknown,
            ExportErrorCode::SourceAudioRateUnknown => Self::SourceAudioRateUnknown,
            // The code of an export of only audio (ADR 109). A recognition ends with `noAudio` too.
            ExportErrorCode::SourceHasNoAudio => Self::NoAudio,
            ExportErrorCode::CommandExecutionFailed => Self::CommandExecutionFailed,
            ExportErrorCode::PiecesOutOfOrder => Self::PiecesOutOfOrder,
            ExportErrorCode::TooManySources => Self::TooManySources,
            _ => return None,
        })
    }
}

/// A failed [`export_piece_starts`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PieceStartsError {
    pub code: PieceStartsErrorCode,
    /// The untranslated diagnostic (ADR 011).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

fn invalid_request(detail: Option<String>) -> PieceStartsError {
    PieceStartsError {
        code: PieceStartsErrorCode::InvalidRequest,
        detail,
    }
}

/// The error of a failure of the preparation. A code that is not in the list gives
/// `commandExecutionFailed`, with that code in the detail, as the end of a recognition does.
fn preparation_error(code: ExportErrorCode, detail: Option<String>) -> PieceStartsError {
    match PieceStartsErrorCode::of_preparation(code) {
        Some(code) => PieceStartsError { code, detail },
        None => PieceStartsError {
            code: PieceStartsErrorCode::CommandExecutionFailed,
            detail: Some(unlisted_code_detail(code, detail)),
        },
    }
}

/// The error of a plan that gives no starts.
fn starts_error(failure: StartsFailure) -> PieceStartsError {
    match failure {
        StartsFailure::NoAudio(detail) => PieceStartsError {
            code: PieceStartsErrorCode::NoAudio,
            detail: Some(detail),
        },
        StartsFailure::Preparation(code, detail) => preparation_error(code, Some(detail)),
    }
}

/// `unsupportedTarget` when `supported` is false: on each target other than macOS and Windows.
fn check_target(supported: bool) -> Result<(), PieceStartsError> {
    if supported {
        Ok(())
    } else {
        Err(PieceStartsError {
            code: PieceStartsErrorCode::UnsupportedTarget,
            detail: None,
        })
    }
}

/// Give the start of each piece of the request in the audio of the export. See the module comment
/// for the steps.
///
/// # Errors
///
/// The codes of [`PieceStartsErrorCode`].
#[tauri::command]
pub async fn export_piece_starts(
    app: AppHandle,
    request: Option<serde_json::Value>,
) -> Result<ExportPieceStarts, PieceStartsError> {
    check_target(speech::SUPPORTED)?;
    tauri::async_runtime::spawn_blocking(move || {
        export_piece_starts_with(
            request,
            Places::of(&app).app_data,
            PreparationLimits::PRODUCTION,
            discover_for_export,
            ffmpeg::probe_media_until_canceled,
            ffmpeg::probe_first_audio_packet,
            ffmpeg::probe_audio_sample_rate_at,
        )
    })
    .await
    .map_err(|error| PieceStartsError {
        code: PieceStartsErrorCode::CommandExecutionFailed,
        detail: Some(error.to_string()),
    })?
}

/// Steps 2 to 4 of the module comment. `limits` are the limits of a preparation of one source. The
/// four functions are the ones that [`prepare_timing_with`] takes.
fn export_piece_starts_with<Discover, Probe, FirstPacket, RateAt>(
    request: Option<serde_json::Value>,
    app_data: Result<PathBuf, ExportErrorCode>,
    limits: PreparationLimits,
    discover: Discover,
    probe: Probe,
    first_audio_packet: FirstPacket,
    audio_sample_rate_at: RateAt,
) -> Result<ExportPieceStarts, PieceStartsError>
where
    Discover: FnOnce(&Path) -> Result<FfmpegPaths, LocateError> + Send + 'static,
    Probe: FnMut(&Path, &Path, &AtomicBool) -> Result<MediaProbe, ProbeError> + Send + 'static,
    FirstPacket: FnMut(&Path, &Path, u32, &AtomicBool) -> Result<Option<FirstAudioPacket>, ProbeError>
        + Send
        + 'static,
    RateAt: FnMut(&Path, &Path, u64, u32, &AtomicBool) -> Result<Option<u32>, ProbeError>
        + Send
        + 'static,
{
    let request = parse_request(request)?;
    let pieces = request.pieces.len();
    let limits = limits.for_sources(request.sources.len());
    // No one cancels a call. The helper has a stop flag of its own, which the time limit sets.
    let never_canceled = AtomicBool::new(false);
    let plan = prepare_on_helper(
        "piece-starts-prepare",
        &never_canceled,
        limits,
        // This preparation does not read the audio gaps, so it has no progress (ADR 097).
        |_| {},
        move |stop, stage| {
            let app_data = app_data.map_err(ExportCommandError::new)?;
            prepare_timing_with(
                TimingPreparation {
                    scope: request.plan_scope(),
                    app_data_directory: &app_data,
                    cancel: stop,
                    stage,
                },
                discover,
                probe,
                first_audio_packet,
                audio_sample_rate_at,
            )
        },
    )
    .map_err(|error| preparation_error(error.code, error.detail))?;
    starts_of(&plan, pieces).map_err(starts_error)
}

/// Decode the request ([`parse_object`]) and check its preset with the check of a recognition
/// ([`validate_request_preset`]). The preparation checks the sources and the pieces.
fn parse_request(value: Option<serde_json::Value>) -> Result<PieceStartsRequest, PieceStartsError> {
    let request: PieceStartsRequest =
        parse_object(value).map_err(|detail| invalid_request(Some(detail)))?;
    validate_request_preset(&request.preset).map_err(|error| invalid_request(error.detail))?;
    Ok(request)
}

/// The starts of the `pieces` pieces of `plan`. A plan in which no piece reads an audio stream is
/// `noAudio`, as for a recognition. Such a plan has video, and one of two causes. No piece has an
/// audio stream, and the export then has no audio. Or no audio stream has a packet, and the audio of
/// the export is all silence.
fn starts_of(plan: &ExportPlan, pieces: usize) -> Result<ExportPieceStarts, StartsFailure> {
    if !plan.reads_audio_stream() {
        return Err(StartsFailure::no_audio_stream());
    }
    Ok(ExportPieceStarts {
        starts: piece_starts(plan, pieces)?.start_seconds(),
    })
}

#[cfg(test)]
mod tests;
