//! The Export Frame command (ADR 069): save one frame of a source as a PNG file.
//!
//! The interface records the facts of the action when the user starts it: the source and its
//! revision, the inferred PTS of the confirmed frame in the time base of that source, and the
//! paths of every source of the session. After the save dialog, it sends them with the output
//! path. [`export_frame`] then writes the first frame, of the video stream that an export reads,
//! whose PTS is not before that PTS, at the display size of the picture there. With a tick shorter
//! than 1 µs, that frame can also lie less than 1 µs in front of the PTS (ADR 104).
//!
//! The command reuses the parts of the export: the destination check of the plan
//! ([`check_destination`]), the revision check ([`check_source_revision`]), the re-probe, the FLV
//! input with its work directory ([`flv_input_for`]), the input seek of the plan, the process
//! guard of [`run_export_process`], the temporary file of [`PendingOutput`] and its rename.
//!
//! # Order
//!
//! 1. The refusals at once, before anything starts a process: the output path does not end in
//!    `.png`, it fails the destination check of an export, it is a source of the session by path
//!    or by the identity of its file, the source is gone, or its revision changed.
//! 2. The discovery of ffmpeg, and the probe of the source.
//! 3. The FLV input, for an FLV. When the slice does not decode as at the start of the file, the
//!    command walks the tag headers in front of it, which prove its head or not (ADR 104). When the
//!    export would fall back to the input seek, this command fails instead, so FFmpeg never reads
//!    the whole file. The input comes with the pictures of the slice when their format changes, so
//!    the size of the image is known in front of the process.
//! 4. The reservation of the temporary file beside the destination, and the FFmpeg process,
//!    killed after [`FRAME_FFMPEG_LIMIT`]. For a source that is no FLV, it makes a picture of the
//!    display size of the probe. Beside it, the read of the pictures of an export looks for a change
//!    of the picture format near the PTS ([`read_pictures`]).
//! 5. When the picture at the PTS has another display size, FFmpeg runs once more, for that size (ADR
//!    104). So a source whose picture format does not change keeps its one command, and does not wait
//!    for the read first.
//! 6. The check of the file: not empty, and one PNG picture of the planned size.
//! 7. The cancel flag, which only the exit sets (ADR 017), and then the rename.
//!
//! One command runs at a time ([`FrameExports`]), apart from the export queue. The exit cancels
//! it and waits for its slot, in the budget of ADR 017 (`lib.rs`).

use super::export::{
    check_source_revision, discover_for_export, flv_input_for, prepare_on_helper, read_pictures,
    watch_flv_read, ExpectedSourceRevisionWire, ExportCommandError, ExportSourceWire, FlvPlace,
    PictureReadRequest, PreparationLimits, PreparationStage, PreparationStageCell, SetOnDrop,
};
use super::media::map_probe_error;
use crate::app_cache;
use crate::app_cache::work::{WorkDirectory, EXPORT_WORK_DIRECTORY};
use crate::ffmpeg::export::flv_input::LocatedFlvInput;
use crate::ffmpeg::export::frame::{
    has_png_extension, image_size, plan_frame, verify_png_file, FrameExportRefusal, FrameExports,
    FramePlan, FramePlanError, FRAME_FFMPEG_LIMIT, FRAME_PUBLISH_BUDGET,
};
use crate::ffmpeg::export::plan::check_destination;
use crate::ffmpeg::export::{
    build_frame_arguments, check_command_line, inspect_path, run_export_process, ExportErrorCode,
    ExportProcessOutcome, ExportProcessRequest, ExportProcessStatus, ExportStreams, PathFacts,
    PathIdentity, PendingOutput, ProgressSnapshot, SegmentBoundary,
};
use crate::ffmpeg::preview::PreviewWindows;
use crate::ffmpeg::{self, FfmpegPaths, LocateError, MediaProbe, ProbeError};
use crate::time::Pts;
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::Manager;

/// How often the watch of the process reads the cancel flag and the time limit, and how often
/// the process guard looks at the child. A tenth of a second is far inside the exit budget of
/// ADR 017.
const FRAME_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The request of `export_frame`, matching `FrameExportRequest` on the frontend.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FrameExportRequestWire {
    /// The path of the source of the clip that the preview showed.
    pub source_path: String,
    /// The revision of that source that the interface recorded (ADR 024, ADR 058).
    pub source_revision: ExpectedSourceRevisionWire,
    /// The inferred PTS of the confirmed frame, in the time base of the video stream of the
    /// source, as a decimal string (ADR 002).
    pub pts: Pts,
    /// The paths of every source of the session. The output must not be one of them.
    pub session_source_paths: Vec<String>,
    /// The path of the image, which must end in `.png`.
    pub output_path: String,
}

/// The answer of `export_frame`: the path of the image that it wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameExportDone {
    pub output_path: String,
}

/// The stable codes of a failed Export Frame command (ADR 011). `src/features/frameExport/
/// types.ts` lists the same names in the same order, and its test reads this enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FrameExportErrorCode {
    /// Another Export Frame command runs.
    FrameExportRunning,
    /// The application data directory, which holds the settings file, is not known.
    AppDataUnavailable,
    /// The work directory of an FLV source could not be created (ADR 055).
    WorkDirectoryUnavailable,
    /// The output path does not end in `.png`.
    OutputNotPng,
    /// The output path is not absolute, has no file name, or is a folder (ADR 016).
    OutputPathInvalid,
    /// The folder of the output path does not exist.
    OutputDirectoryMissing,
    /// The output exists as a file that the user protected against writing.
    OutputReadOnly,
    /// The output path is a source of the session, by its path or by its file.
    OutputEqualsSource,
    /// The source file is gone, or is not a file.
    SourceNotFound,
    /// The source file is not the revision that the interface recorded.
    SourceRevisionMismatch,
    /// `ffmpeg` and `ffprobe` could not both be found.
    FfmpegPairMissing,
    /// ffprobe could not read the source.
    SourceProbeFailed,
    /// The PTS cannot be read on the timeline of the source.
    PositionInvalid,
    /// The FLV input of ADR 046 is not available for the source.
    FlvInputUnavailable,
    /// The temporary file beside the destination could not be created.
    OutputNotWritable,
    /// FFmpeg did not start.
    FfmpegSpawnFailed,
    /// FFmpeg exited with an error.
    FfmpegProcessFailed,
    /// FFmpeg ran for more than [`FRAME_FFMPEG_LIMIT`].
    FfmpegTimedOut,
    /// FFmpeg wrote nothing: the request lies behind the last frame.
    NoFrame,
    /// The file is not one PNG picture of the planned size.
    ImageCheckFailed,
    /// The rename onto the destination failed.
    OutputRenameFailed,
    /// A step before FFmpeg did not end within the time limit of the preparation of an export
    /// (ADR 050), such as a read on a share that stopped answering. The detail names the step.
    PreparationTimedOut,
    /// The exit of the application stopped the command.
    Canceled,
    /// The command failed in a way that has no code, such as a panic.
    CommandFailed,
}

/// The rejection of `export_frame`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameExportError {
    pub code: FrameExportErrorCode,
    /// An untranslated diagnostic, such as the end of the stderr of FFmpeg (ADR 011).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// The exit code of the process that failed, when there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
}

impl FrameExportError {
    fn new(code: FrameExportErrorCode) -> Self {
        Self {
            code,
            detail: None,
            exit_code: None,
        }
    }

    fn with_detail(code: FrameExportErrorCode, detail: impl Into<String>) -> Self {
        Self {
            detail: Some(detail.into()),
            ..Self::new(code)
        }
    }

    fn with_optional_detail(code: FrameExportErrorCode, detail: Option<String>) -> Self {
        Self {
            detail,
            ..Self::new(code)
        }
    }
}

/// The error of a refused start: another command runs, or the exit began. After the exit began
/// the window is hidden, and nothing will show the notice, so `canceled` says enough.
fn refusal_error(refusal: FrameExportRefusal) -> FrameExportError {
    FrameExportError::new(match refusal {
        FrameExportRefusal::Running => FrameExportErrorCode::FrameExportRunning,
        FrameExportRefusal::Closed => FrameExportErrorCode::Canceled,
    })
}

/// Write the frame of the request as a PNG file, and answer with its path (ADR 069).
///
/// The command takes the one slot of [`FrameExports`] before it answers anything else, so a
/// second command is refused at once with `frameExportRunning`. The work runs on a blocking
/// thread, and the slot moves there: it drops after every guard of the run, so the exit handler
/// sees a free slot only when the process ended and the temporary file is gone (ADR 017).
#[tauri::command]
pub async fn export_frame(
    app: tauri::AppHandle,
    frames: tauri::State<'_, Arc<FrameExports>>,
    preview_windows: tauri::State<'_, Arc<PreviewWindows>>,
    request: FrameExportRequestWire,
) -> Result<FrameExportDone, FrameExportError> {
    let slot = frames.begin().map_err(refusal_error)?;
    let app_data_directory = app
        .path()
        .app_data_dir()
        .map_err(|_| FrameExportError::new(FrameExportErrorCode::AppDataUnavailable))?;
    let cache_directory = app
        .path()
        .app_cache_dir()
        .map_err(|_| FrameExportError::new(FrameExportErrorCode::WorkDirectoryUnavailable))?;
    let preview_windows = preview_windows.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let written = export_frame_with(
            FramePreparation {
                request: &request,
                app_data_directory: &app_data_directory,
                cache_directory: &cache_directory,
                cancel: slot.cancel_flag(),
                preview_windows: &preview_windows,
                // The limit of the preparation of an export of one source (ADR 050).
                limits: PreparationLimits::PRODUCTION,
                ffmpeg_limit: FRAME_FFMPEG_LIMIT,
            },
            discover_for_export,
            ffmpeg::probe_media_until_canceled,
            |process| run_export_process(process, |_: &ProgressSnapshot| {}),
        );
        // Every guard of the run dropped inside the call, so the slot goes free last. A helper
        // of preparation that a share still holds is the exception, as for an export (ADR 050):
        // it can no longer start FFmpeg or write beside the destination.
        drop(slot);
        written.map(|output_path| FrameExportDone { output_path })
    })
    .await
    .map_err(|error| {
        FrameExportError::with_detail(FrameExportErrorCode::CommandFailed, error.to_string())
    })?
}

/// The plain data of [`export_frame_with`], apart from the three functions that it takes.
#[derive(Clone, Copy)]
struct FramePreparation<'a> {
    request: &'a FrameExportRequestWire,
    /// The directory of the settings file and of the discovery of the executables.
    app_data_directory: &'a Path,
    /// The cache directory of the application, which holds the work directories (ADR 055) and
    /// the keyframe cache of the FLV reader (ADR 057).
    cache_directory: &'a Path,
    /// The cancel flag of the slot, which only the exit sets.
    cancel: &'a AtomicBool,
    /// The open FLV sources, which the FLV input shares with the preview (ADR 046).
    preview_windows: &'a Arc<PreviewWindows>,
    /// The time limits of the steps before FFmpeg: [`PreparationLimits::PRODUCTION`], shorter in
    /// a test.
    limits: PreparationLimits,
    /// How long the FFmpeg process may run: [`FRAME_FFMPEG_LIMIT`], shorter in a test.
    ffmpeg_limit: Duration,
}

/// What the helper thread of preparation owns: a copy of the data of [`FramePreparation`], so
/// the helper can outlive the command when a step blocks (ADR 050).
struct OwnedFramePreparation {
    request: FrameExportRequestWire,
    app_data_directory: PathBuf,
    cache_directory: PathBuf,
    preview_windows: Arc<PreviewWindows>,
}

/// What preparation gives to the run: the executables, the probe of the source, the plan, the work
/// directory of an FLV source, the reservation beside the destination, and the command.
struct FramePrepared {
    executables: FfmpegPaths,
    probe: MediaProbe,
    plan: FramePlan,
    /// The work directory of an FLV source (ADR 055). It removes itself when it drops.
    work: Option<WorkDirectory>,
    /// The temporary file beside the destination. It removes itself when it drops.
    pending: PendingOutput,
    arguments: Vec<String>,
}

/// Do every step of the command in the order of this module, and answer with the destination.
///
/// The steps before FFmpeg run on a helper thread under the supervisor of the preparation of an
/// export ([`prepare_on_helper`], ADR 050): a step that does not answer within the limit ends the
/// command with `preparationTimedOut`, and the exit ends it with `canceled` within the grace. A
/// helper that answers late finds its stop flag set at its next step, so it neither creates the
/// reservation nor starts FFmpeg: FFmpeg starts only on this thread, after the helper answered.
///
/// The three functions are the ones that reach outside the process: the discovery of ffmpeg, the
/// probe of the source, and the FFmpeg process. A test passes fakes.
fn export_frame_with<Discover, Probe, Process>(
    preparation: FramePreparation<'_>,
    discover: Discover,
    probe: Probe,
    mut process: Process,
) -> Result<String, FrameExportError>
where
    Discover: FnOnce(&Path) -> Result<FfmpegPaths, LocateError> + Send + 'static,
    Probe: FnOnce(&Path, &Path, &AtomicBool) -> Result<MediaProbe, ProbeError> + Send + 'static,
    Process: FnMut(ExportProcessRequest<'_>) -> io::Result<ExportProcessOutcome>,
{
    let FramePreparation {
        request,
        app_data_directory,
        cache_directory,
        cancel,
        preview_windows,
        limits,
        ffmpeg_limit,
    } = preparation;
    let canceled = || cancel.load(Ordering::SeqCst);
    let cancel_error = || FrameExportError::new(FrameExportErrorCode::Canceled);

    let owned = OwnedFramePreparation {
        request: request.clone(),
        app_data_directory: app_data_directory.to_path_buf(),
        cache_directory: cache_directory.to_path_buf(),
        preview_windows: Arc::clone(preview_windows),
    };
    let FramePrepared {
        executables,
        probe,
        mut plan,
        work,
        pending,
        arguments,
    } = prepare_on_helper(
        "frame-prepare",
        cancel,
        limits,
        // This preparation does not read the audio gaps, so it has no progress (ADR 097).
        |_| {},
        move |stop, stage| Ok(prepare_frame(&owned, discover, probe, stop, stage)),
    )
    .map_err(supervisor_error)??;

    let mut run = |arguments: &[String]| {
        let work = work.as_ref().map(WorkDirectory::path);
        let ffmpeg = &executables.ffmpeg;
        let (outcome, timed_out) =
            run_within_limit(&mut process, ffmpeg, arguments, work, cancel, ffmpeg_limit);
        written(outcome, timed_out)
    };
    let inputs = [vec![piece_at(plan.pts)?]];
    // The read takes the time of the process beside it, so a source whose picture format does not
    // change does not wait for a read first (ADR 104).
    let ((first, pictures), _) = watch_flv_read(cancel, None, |stop| {
        std::thread::scope(|scope| {
            let read = scope.spawn(|| {
                let request = PictureReadRequest {
                    executables: &executables,
                    source: &plan.source,
                    // An export skips the read for a source with a rotation, because it keeps one
                    // graph for all sizes. Each process here has a graph of its own.
                    probe: &MediaProbe {
                        rotation: 0,
                        ..probe.clone()
                    },
                    inputs: &inputs,
                    for_frame: true,
                    crops_on_the_left: &|| false,
                    cancel: stop,
                    stage: &PreparationStageCell::default(),
                };
                // Without the size of the file, the read has the shortest limit.
                read_pictures(request, |_| None).map(|found| found.formats)
            });
            let first = run(&arguments);
            if first.is_err() {
                stop.store(true, Ordering::SeqCst);
            }
            (first, read.join())
        })
    });
    let mut outcome = first?;
    if canceled() {
        return Err(cancel_error());
    }
    // A read that failed gives no parts, and its reason is in the log.
    let pictures = pictures.ok().and_then(Result::ok).unwrap_or_default();
    let size = image_size(&probe, &pictures, plan.pts);
    if let Some((width, height)) = size.filter(|size| *size != (plan.width, plan.height)) {
        plan.width = width;
        plan.height = height;
        outcome = run(&build_frame_arguments(&plan, pending.path()))?;
    }
    // Each process has ended and is reaped, so nothing holds the work directory any more.
    if let Some(work) = work {
        work.remove();
    }

    // The reservation is empty until FFmpeg writes a picture. A trim that passes no frame, past
    // the last frame of the stream, writes nothing and still exits zero.
    if matches!(
        std::fs::metadata(pending.path()).map(|metadata| metadata.len()),
        Ok(0)
    ) {
        return Err(FrameExportError::with_optional_detail(
            FrameExportErrorCode::NoFrame,
            outcome.stderr_detail(),
        ));
    }
    // The command reads the file itself: one complete PNG picture of the planned size (ADR 069).
    verify_png_file(pending.path(), plan.width, plan.height).map_err(|detail| {
        FrameExportError::with_detail(FrameExportErrorCode::ImageCheckFailed, detail)
    })?;

    // The second read of the cancel flag, as for an export (ADR 016).
    if canceled() {
        return Err(cancel_error());
    }
    // The rename waits at most `FRAME_PUBLISH_BUDGET` for another process that holds the
    // destination on Windows, so the exit wait of ADR 017 still covers it. The rule of
    // `commands::export`: keep the diagnostic only when a raw operating system code shows that
    // the operating system wrote it (ADR 011).
    let destination = pending.destination().to_string_lossy().into_owned();
    pending
        .commit_within(FRAME_PUBLISH_BUDGET)
        .map_err(|error| match error.raw_os_error() {
            Some(_) => FrameExportError::with_detail(
                FrameExportErrorCode::OutputRenameFailed,
                error.to_string(),
            ),
            None => FrameExportError::new(FrameExportErrorCode::OutputRenameFailed),
        })?;
    Ok(destination)
}

/// The outcome of an FFmpeg process that exited with 0 within its limit, or the error of the
/// command.
fn written(
    outcome: io::Result<ExportProcessOutcome>,
    timed_out: bool,
) -> Result<ExportProcessOutcome, FrameExportError> {
    let outcome = outcome.map_err(|error| {
        FrameExportError::with_detail(FrameExportErrorCode::FfmpegSpawnFailed, error.to_string())
    })?;
    // ADR 069: a process that has not ended at the limit fails the command, whatever exit status
    // it gives later. `run_within_limit` decides it in one place.
    if timed_out {
        return Err(FrameExportError::with_optional_detail(
            FrameExportErrorCode::FfmpegTimedOut,
            outcome.stderr_detail(),
        ));
    }
    match outcome.status {
        ExportProcessStatus::Canceled => Err(FrameExportError::new(FrameExportErrorCode::Canceled)),
        ExportProcessStatus::Exited {
            success: false,
            code,
        } => Err(FrameExportError {
            detail: outcome.stderr_detail(),
            exit_code: code,
            ..FrameExportError::new(FrameExportErrorCode::FfmpegProcessFailed)
        }),
        ExportProcessStatus::Exited { success: true, .. } => Ok(outcome),
    }
}

/// The error of the supervisor of preparation, in the codes of this command.
fn supervisor_error(error: ExportCommandError) -> FrameExportError {
    match error.code {
        ExportErrorCode::Canceled => FrameExportError::new(FrameExportErrorCode::Canceled),
        // The detail names the step that did not answer.
        ExportErrorCode::PreparationTimedOut => FrameExportError::with_optional_detail(
            FrameExportErrorCode::PreparationTimedOut,
            error.detail,
        ),
        // A helper that the system did not start, or that panicked.
        _ => FrameExportError::with_optional_detail(
            FrameExportErrorCode::CommandFailed,
            error.detail,
        ),
    }
}

/// The steps before FFmpeg, on the helper thread of preparation: the refusals, the discovery of
/// ffmpeg, the probe of the source, the FLV input, the plan, and the reservation.
///
/// `stop` is the stop flag of the helper. The supervisor sets it at a cancel of the exit and at
/// the time limit. It is read between the steps, and right before the reservation, the first
/// step that writes beside the destination, so a helper that a share held past the limit writes
/// nothing when it comes back. `stage` names the step that runs, for the report of a timeout.
fn prepare_frame<Discover, Probe>(
    owned: &OwnedFramePreparation,
    discover: Discover,
    probe: Probe,
    stop: &AtomicBool,
    stage: &PreparationStageCell,
) -> Result<FramePrepared, FrameExportError>
where
    Discover: FnOnce(&Path) -> Result<FfmpegPaths, LocateError>,
    Probe: FnOnce(&Path, &Path, &AtomicBool) -> Result<MediaProbe, ProbeError>,
{
    let request = &owned.request;
    let stopped = || stop.load(Ordering::SeqCst);
    let cancel_error = || FrameExportError::new(FrameExportErrorCode::Canceled);

    stage.enter(PreparationStage::RevisionCheck);
    check_request(request, inspect_path)?;
    if stopped() {
        return Err(cancel_error());
    }

    stage.enter(PreparationStage::Discovery);
    let executables = discover(&owned.app_data_directory)
        .map_err(|_| FrameExportError::new(FrameExportErrorCode::FfmpegPairMissing))?;
    if stopped() {
        return Err(cancel_error());
    }

    // ADR 014's "Other rules": the command reads the stream indices and the start time of the
    // container from a fresh probe, never from what the import read.
    stage.enter(PreparationStage::ReProbe);
    let source = PathBuf::from(&request.source_path);
    let source_probe = probe(&executables.ffprobe, &source, stop).map_err(|error| match error {
        ProbeError::Canceled => cancel_error(),
        other => {
            let mapped = map_probe_error(other);
            FrameExportError {
                detail: mapped.detail,
                exit_code: mapped.exit_code,
                ..FrameExportError::new(FrameExportErrorCode::SourceProbeFailed)
            }
        }
    })?;
    // ADR 109: an audio source has no frame.
    if source_probe.audio_only {
        return Err(FrameExportError::with_detail(
            FrameExportErrorCode::SourceProbeFailed,
            "the source has no video".to_owned(),
        ));
    }
    if stopped() {
        return Err(cancel_error());
    }

    // ADR 046: an FLV opens as its head and a slice from a keyframe, in a work directory of its
    // own (ADR 055), bound to the recorded revision (ADR 058). The directory removes itself when
    // it drops, so every early return below removes it.
    let is_flv = source_probe.format_names.iter().any(|name| name == "flv");
    let work = if is_flv {
        stage.enter(PreparationStage::WorkDirectory);
        let parent = app_cache::work_directory(&owned.cache_directory);
        Some(
            WorkDirectory::create(&parent, EXPORT_WORK_DIRECTORY).map_err(|error| {
                FrameExportError::with_detail(
                    FrameExportErrorCode::WorkDirectoryUnavailable,
                    error.to_string(),
                )
            })?,
        )
    } else {
        None
    };
    let flv = match &work {
        Some(work) => {
            stage.enter(PreparationStage::FlvInput);
            Some(locate_frame_flv_input(
                request,
                &executables.ffprobe,
                &source,
                &source_probe,
                FlvPlace {
                    cache_directory: &owned.cache_directory,
                    work_directory: work,
                    source_index: 0,
                    next_head: 1,
                    expected: Some((request.source_revision.size, request.source_revision.mtime)),
                    // The image must come from the recorded revision (ADR 069).
                    strict_revision: true,
                    scan_clock: Some(stage),
                    fits_pictures: true,
                    proves_heads: true,
                    crops_on_the_left: &|| false,
                },
                &owned.preview_windows,
                stop,
            )?)
        }
        None => None,
    };

    let (flv, pictures) = flv.map(|flv| (flv.input, flv.pictures.formats)).unzip();
    stage.enter(PreparationStage::Plan);
    let mut plan =
        plan_frame(&source, &source_probe, request.pts, flv).map_err(|error| match error {
            FramePlanError::NoSlice => {
                FrameExportError::new(FrameExportErrorCode::FlvInputUnavailable)
            }
            FramePlanError::NoPictureSize | FramePlanError::PositionInvalid => {
                FrameExportError::new(FrameExportErrorCode::PositionInvalid)
            }
        })?;
    let pictures = pictures.unwrap_or_default();
    if let Some((width, height)) = image_size(&source_probe, &pictures, plan.pts) {
        plan.width = width;
        plan.height = height;
    }

    // Before the reservation, the first step that writes beside the destination.
    if stopped() {
        return Err(cancel_error());
    }
    stage.enter(PreparationStage::Reservation);
    let destination = PathBuf::from(&request.output_path);
    let pending = PendingOutput::reserve(&destination).map_err(|error| {
        FrameExportError::with_detail(FrameExportErrorCode::OutputNotWritable, error.to_string())
    })?;
    // FFmpeg writes the reservation, never the destination (ADR 004).
    stage.enter(PreparationStage::Arguments);
    let arguments = build_frame_arguments(&plan, pending.path());
    check_command_line(&arguments).map_err(|detail| {
        FrameExportError::with_detail(FrameExportErrorCode::FfmpegSpawnFailed, detail)
    })?;
    Ok(FramePrepared {
        executables,
        probe: source_probe,
        plan,
        work,
        pending,
        arguments,
    })
}

/// The refusals that need no process, in the order of ADR 069: the extension, the destination
/// check of an export, the sources of the session, then the source and its revision.
///
/// `inspect` reads the file system for the destination check, as `build_plan` reads it through
/// [`inspect_path`]. A source of the session that is gone has no identity, and it can still not
/// be the destination by its path.
fn check_request(
    request: &FrameExportRequestWire,
    inspect: impl Fn(&Path) -> PathFacts,
) -> Result<(), FrameExportError> {
    let destination = Path::new(&request.output_path);
    if !has_png_extension(destination) {
        return Err(FrameExportError::new(FrameExportErrorCode::OutputNotPng));
    }
    let source = Path::new(&request.source_path);
    let source_paths: Vec<&Path> = request
        .session_source_paths
        .iter()
        .map(Path::new)
        .chain(std::iter::once(source))
        .collect();
    let identities: Vec<PathIdentity> = source_paths
        .iter()
        .filter_map(|path| match inspect(path) {
            PathFacts::File { identity, .. } => Some(identity),
            PathFacts::Absent | PathFacts::Directory | PathFacts::Other => None,
        })
        .collect();
    check_destination(destination, &source_paths, &identities, &inspect).map_err(|code| {
        FrameExportError::new(match code {
            ExportErrorCode::OutputDirectoryMissing => FrameExportErrorCode::OutputDirectoryMissing,
            ExportErrorCode::OutputEqualsSource => FrameExportErrorCode::OutputEqualsSource,
            ExportErrorCode::OutputReadOnly => FrameExportErrorCode::OutputReadOnly,
            // `check_destination` gives only the four codes of checks 7 to 11.
            _ => FrameExportErrorCode::OutputPathInvalid,
        })
    })?;
    if !matches!(inspect(source), PathFacts::File { .. }) {
        return Err(FrameExportError::new(FrameExportErrorCode::SourceNotFound));
    }
    check_source_revision(&ExportSourceWire {
        id: String::new(),
        path: request.source_path.clone(),
        expected_revision: Some(request.source_revision),
        audio_stream: None,
        audio_only: false,
    })
    .map_err(|_| FrameExportError::new(FrameExportErrorCode::SourceRevisionMismatch))
}

/// The FLV input of the frame: the input of an export of one piece that starts at the PTS of the
/// request (`commands::export::flv_input_for`). When the slice does not pass its check, the tags in
/// front of it must prove its head (ADR 104). A source without that input, for which an export keeps
/// the input seek, fails here with `flvInputUnavailable`. So the command never reads the whole file
/// (ADR 069). The log of `flv_input_for` names the reason.
fn locate_frame_flv_input(
    request: &FrameExportRequestWire,
    ffprobe: &Path,
    source: &Path,
    source_probe: &MediaProbe,
    place: FlvPlace<'_>,
    preview_windows: &PreviewWindows,
    cancel: &AtomicBool,
) -> Result<LocatedFlvInput, FrameExportError> {
    let piece = piece_at(request.pts)?;
    let located = flv_input_for(
        ffprobe,
        source,
        source_probe,
        &[vec![piece]],
        // The frame reads no audio, so the slice check decodes no audio.
        ExportStreams::VideoOnly,
        place,
        preview_windows,
        cancel,
    )
    .map_err(|error| match error.code {
        ExportErrorCode::Canceled => FrameExportError::new(FrameExportErrorCode::Canceled),
        // The strict locate found that the file no longer holds the recorded revision.
        ExportErrorCode::SourceRevisionMismatch => {
            FrameExportError::new(FrameExportErrorCode::SourceRevisionMismatch)
        }
        _ => FrameExportError::with_optional_detail(
            FrameExportErrorCode::FlvInputUnavailable,
            error.detail,
        ),
    })?;
    located.ok_or_else(|| FrameExportError::new(FrameExportErrorCode::FlvInputUnavailable))
}

/// The piece of an export that holds the frame at `pts` alone.
fn piece_at(pts: Pts) -> Result<SegmentBoundary, FrameExportError> {
    let end = pts.value().checked_add(1).map(Pts::new);
    Ok(SegmentBoundary {
        source: 0,
        in_pts: pts,
        out_pts: end.ok_or_else(|| FrameExportError::new(FrameExportErrorCode::PositionInvalid))?,
    })
}

/// Run `process` with a watch that stops it when the exit sets `cancel`, or when it runs for
/// longer than `limit`. Answers the outcome of the process, and whether the process had not ended
/// at the limit: the watch stopped it, or it ended after the limit. The caller then fails the
/// command as timed out, whatever the exit status is.
///
/// The process guard of [`run_export_process`] reads one flag. The watch sets that flag for both
/// reasons, and records which one it was, so a limit is not reported as a cancel.
fn run_within_limit<Process>(
    process: Process,
    ffmpeg: &Path,
    arguments: &[String],
    working_directory: Option<&Path>,
    cancel: &AtomicBool,
    limit: Duration,
) -> (io::Result<ExportProcessOutcome>, bool)
where
    Process: FnOnce(ExportProcessRequest<'_>) -> io::Result<ExportProcessOutcome>,
{
    let started = Instant::now();
    let stop = AtomicBool::new(cancel.load(Ordering::SeqCst));
    let done = AtomicBool::new(false);
    let timed_out = AtomicBool::new(false);
    let outcome = std::thread::scope(|scope| {
        scope.spawn(|| {
            let deadline = Instant::now() + limit;
            while !done.load(Ordering::SeqCst) {
                if cancel.load(Ordering::SeqCst) {
                    stop.store(true, Ordering::SeqCst);
                    return;
                }
                if Instant::now() >= deadline {
                    timed_out.store(true, Ordering::SeqCst);
                    stop.store(true, Ordering::SeqCst);
                    return;
                }
                std::thread::sleep(FRAME_POLL_INTERVAL);
            }
        });
        // The watch stops also when the process panics.
        let _done = SetOnDrop(&done);
        process(ExportProcessRequest {
            ffmpeg,
            arguments,
            audio_arguments: None,
            working_directory,
            cancel: &stop,
            poll: FRAME_POLL_INTERVAL,
        })
    });
    // The one decision of the limit (ADR 069): the watch stopped the process at the limit, or
    // the process ended only after the limit, before the watch woke up. Either way it had not
    // ended 60 seconds after it started, and its exit status does not count.
    let late = timed_out.load(Ordering::SeqCst) || started.elapsed() >= limit;
    (outcome, late)
}

#[cfg(test)]
mod tests;
