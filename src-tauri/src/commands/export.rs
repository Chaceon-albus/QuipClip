//! Tauri command surface for the ADR 016 export orchestrator.
//!
//! Every stage of the render pipeline lives in `ffmpeg::export` and is tested there. This
//! module is the one place that composes them in order, and it owns the two commands the
//! frontend calls -- `start_export` and `cancel_export` -- plus the single event,
//! `export:progress`, that every report of a running export crosses on. The wire shapes are
//! pinned by `src/features/export/types.ts` and parsed strictly by
//! `src/features/export/validation.ts`, so each one is held by a test here rather than left
//! to match by convention.
//!
//! # Where the parts are
//!
//! This file has the two commands, the queued run, the job that prepares and then runs an export
//! (`run_export_job_with`), and the steps between the plan and the start of ffmpeg
//! (`prepare_export_with`). The child modules have the parts:
//!
//! - `request`: the wire form of a request, and its checks.
//! - `plan_preparation`: the steps up to the plan. They use `source_probes` for the revision
//!   and the probes, `audio_copies` for the copies of a recognition, `flv_source` and
//!   `slice_checks` for the FLV inputs, `gap_reads` for the audio gaps, and `pictures` for
//!   the picture formats.
//! - `graph_support`: what the graphs need from the installed `ffmpeg`, and the graph files.
//! - `preparation_clock` and `watchdog`: the stage and the long reads of a preparation, and the
//!   watch that bounds it.
//! - `run` and `output_checks`: the process stage up to the rename, and the success checks.
//! - `events`: the payloads of the event, and the way out through the journal.
//!
//! # What is rejected, and what is reported by event
//!
//! The command decides only what it can decide at once, and rejects the promise for it: an
//! invalid preset, a missing application data directory, and an exit that began. Then it
//! answers with the run id ([`ExportSubmission`]): the run starts at once, or waits in the queue
//! of [`ExportRegistry`] until the runs before it end (ADR 049). A run reports `preparing` when it
//! takes the slot. Preparation runs after that: the discovery of ffmpeg, the revision check, the
//! re-probe, every preflight check in [`build_plan`], the option probe of ADR 055, and the output
//! reservation. A failure there
//! is a `failed` event on the run, as every later failure is. The frontend therefore holds the
//! run id for the whole run, and it names the run in every cancel.
//!
//! Preparation runs on a helper thread, and the export thread watches it
//! (`run_export_job_with`). Some of its steps wait in the file system, and a call that a share
//! holds cannot be interrupted. The watch bounds them: a cancel ends the run within
//! `PREPARATION_CANCEL_GRACE`, and a preparation that lasts longer than
//! `PREPARATION_TIMEOUT` for each source ends as `preparationTimedOut`. That bound does not count
//! a read of the audio gaps or a scan of an FLV source, up to the limit of each (`LongReadClock`,
//! ADR 096, ADR 098). In both cases the run releases the slot, and the runs in the queue go on.
//!
//! # The five obligations no type enforces
//!
//! The compose order in `prepare_plan_with`, `prepare_export_with` and `run_export_with` is
//! not free. Five of its steps are load-bearing and nothing in the type system holds them:
//!
//! 1. [`build_plan`] runs **before** [`PendingOutput::reserve`]. A destination that is a
//!    directory reserves successfully and fails only at the rename, after a whole encode;
//!    `build_plan` rejects it in preflight as `outputPathInvalid`. The test that holds the
//!    order is the one with a destination whose parent directory is missing, because that is
//!    the destination the two orders answer differently: `build_plan` reports
//!    `outputDirectoryMissing`, and a reservation attempted first fails as
//!    `outputNotWritable`. A destination the user protected against writing is the same
//!    obligation from the other side: the reservation succeeds on it too, because it only
//!    touches the parent directory, and `build_plan` rejects it as `outputReadOnly` rather than
//!    letting the rename discard a finished encode.
//! 2. [`build_arguments`] receives [`PendingOutput::path`], never the destination of the request,
//!    and so does [`build_copy_arguments`] for an export without video that copies its audio (ADR
//!    048). The plan does not hold the destination, so a builder cannot read it from there. ffmpeg
//!    writes the reservation, and the rename that publishes the destination happens after the
//!    process has exited.
//! 3. [`assign_inputs`] is called once, and its result is passed to the FLV step, to
//!    [`encoder_graph`] and [`build_arguments`], and to [`build_audio_graph`] and
//!    [`build_audio_arguments`] of the audio process (ADR 043, ADR 055). Two assignments can
//!    disagree about how many inputs the graph's labels refer to, so a mismatch produces a command
//!    ffmpeg rejects, and the slice check of an FLV source must check the slices that the commands
//!    open. A command that copies the audio (ADR 048) has no graph: it opens the one input of its
//!    one segment.
//! 4. A zero exit status is not a successful export. `reserve` creates the reserved file
//!    before ffmpeg starts, so ADR 014 requires `-y`; without it ffmpeg refuses the existing
//!    file, writes nothing, and still exits zero. `verified_frame_count` is what separates
//!    that outcome from a real one for an export with video. An export without video writes
//!    no frames to count, and `verified_audio_output` separates the two outcomes for it: it
//!    reads the finished file back through ffprobe. An export with video that copies its audio
//!    also reads its file back, for its streams (`verified_copy_streams`, ADR 048).
//! 5. The cancel flag is read once more after the process exits, after the success check, and
//!    **before** the rename. ADR 016 requires it: without that read, a cancel arriving in the
//!    last seconds of an encode still renames the output over the file the user chose while
//!    the interface says the export was cancelled.
//!
//! The `encoderUnavailable` pre-check ADR 016 describes is deliberately not implemented here.
//! It needs its own `ffmpeg -version` spawn and a capability-cache read, and it is a separate
//! unit; the error code stays reserved, as it is in `ffmpeg::export`.
//!
//! [`assign_inputs`]: crate::ffmpeg::export::assign_inputs
//! [`build_plan`]: crate::ffmpeg::export::build_plan

use crate::app_cache::work::WorkDirectory;
use crate::ffmpeg::export::faults::has_fault;
use crate::ffmpeg::export::graph_file::{
    probe_graph_file_option, GraphFile, AUDIO_GRAPH_FILE, ENCODER_GRAPH_FILE,
};
use crate::ffmpeg::export::new_graph::keeps_the_colors;
use crate::ffmpeg::export::{
    build_arguments, build_audio_arguments, build_audio_graph, build_copy_arguments,
    check_command_line, encoder_graph, probe_front_graphs, CopyOutput, ExportErrorCode, ExportPlan,
    ExportRegistry, ExportSlot, ExportStreams, PendingOutput, Submission, WaitingRun,
};
use crate::ffmpeg::preview::PreviewWindows;
use crate::ffmpeg::{
    self, AudioCheckProgress, AudioFrames, AudioGapRead, FfmpegPaths, FirstAudioPacket,
    LocateError, MediaProbe, ProbeError,
};
use crate::fsutil::new_file_destination;
use crate::settings;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;
use tauri::Manager;

mod audio_copies;
mod events;
mod flv_source;
mod gap_reads;
mod graph_support;
mod output_checks;
mod pictures;
mod plan_preparation;
mod preparation_clock;
mod request;
mod run;
mod slice_checks;
mod source_probes;
mod watchdog;

pub use self::events::{ExportEvent, ExportStart};
pub use self::request::{
    AudioStreamWire, ExpectedSourceRevisionWire, ExportPieceWire, ExportRequestWire,
    ExportSourceWire,
};

pub(super) use self::audio_copies::{AudioCopier, CopiedSource};
pub(super) use self::flv_source::{flv_input_for, watch_flv_read, FlvPlace, SetOnDrop};
pub(super) use self::graph_support::{
    probe_failure, settle_front_graphs, write_graph, FrontGraphProbe, FrontGraphStep,
    GraphFileProbe,
};
pub(super) use self::pictures::{read_pictures, PictureReadRequest};
pub(super) use self::plan_preparation::{
    prepare_plan_with, prepare_timing_with, PlanPreparation, PreparedPlan, TimingPreparation,
};
pub(super) use self::preparation_clock::{PreparationStage, PreparationStageCell};
pub(super) use self::request::{validate_request_preset, PlanScope};
pub(super) use self::source_probes::check_source_revision;
pub(super) use self::watchdog::{prepare_on_helper, PreparationLimits};

use self::events::{emit_event, emit_failed, preparation_event, start_payload};
use self::graph_support::{
    settle_changed_colors, settle_kept_silence, settle_new_graphs, FaultProbe, NewGraphStep,
};
use self::request::check_request_at_once;
use self::run::run_export_worker;
use super::export_journal::{ExportJournal, RunFacts};
use super::next_run_id;
use super::output_size::{submit_run, OutputSizeReads};

// Only the tests need these names in this module. They take them through `use super::*`.
#[cfg(test)]
use {
    self::events::{duration_microseconds, failed_event, path_to_string, progress_event},
    self::gap_reads::{gap_ranges, read_audio_gaps, GapRanges, GapReadRequest},
    self::graph_support::must_not_start,
    self::output_checks::verified_frame_count,
    self::plan_preparation::pieces_of_inputs,
    self::preparation_clock::{
        file_size, CopyProgress, LongRead, LongReadClock, LONG_READ_EXTRA_TIME,
    },
    self::request::{resolve_request, validate_adjusted_audio_gain},
    self::run::run_export_with,
    self::slice_checks::{
        audio_matches, check_slices, SliceCheck, SliceChecks, CHECKED_VIDEO_PACKETS,
    },
    self::source_probes::{map_reprobe_error, rate_readable_from_packets},
    self::watchdog::{watch_preparation, CheckReporter},
    crate::app_cache,
    crate::app_cache::work::EXPORT_WORK_DIRECTORY,
    crate::ffmpeg::audio_copy::Reached,
    crate::ffmpeg::export::faults::Fault,
    crate::ffmpeg::export::flv_input::{FlvInput, LocatedFlvInput},
    crate::ffmpeg::export::front_graph::FrontGraphSupport,
    crate::ffmpeg::export::graph_file::{GraphFileOption, GraphFileProbeError},
    crate::ffmpeg::export::new_graph::{
        new_graphs_in, pictures_in_front, NewGraph, NewGraphQuestion,
    },
    crate::ffmpeg::export::{
        run_export_process, ExportAudioMode, ExportProcessOutcome, ExportProcessStatus,
        InputAssignment, ProgressSnapshot, SegmentBoundary, MAX_EXPORT_PIECES,
    },
    crate::ffmpeg::pictures::ReadTime,
    crate::ffmpeg::{
        AudioCheck, AudioProbe, AudioReadStep, CheckedRanges, OutputAudioProbe, SourceCheck,
    },
    crate::flv::cache::Revision,
    crate::flv::growth,
    crate::settings::Preset,
    crate::time::{Pts, Rational},
    std::sync::atomic::Ordering,
    std::sync::Mutex,
    std::time::Instant,
};

#[cfg(all(test, unix))]
use {
    self::flv_source::{flv_input_with, flv_scan_limit, scan_flv_heads, HeadWork},
    crate::ffmpeg::export::flv_input::{FlvInputFallback, FlvInputRequest},
    std::collections::BTreeSet,
};

/// The answer of `start_export`: the id of the run that the command accepted, and whether it
/// waits for the runs before it.
///
/// The command answers before the run prepares. Every later report of the run, a failure of
/// preparation included, is an event on `EVENT_NAME` that carries this id. A run that waits
/// reports `preparing` when it takes the slot, and `failed` with `canceled` when a cancel
/// withdraws it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportSubmission {
    pub run_id: String,
    pub queued: bool,
}

/// The command's rejection payload, and the body of every `failed` event.
///
/// One type serves both because the frontend normalizes both through the same
/// `normalizeExportError`, and because a failure that happens a millisecond before the
/// command returns and one that happens a millisecond after should not describe themselves
/// differently.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportCommandError {
    pub code: ExportErrorCode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// The encoder a failure is about. Reserved for the `encoderUnavailable` pre-check ADR
    /// 016 describes, which is a separate unit; nothing in this module sets it today. The
    /// field is carried anyway because the wire contract declares it and the frontend already
    /// reads it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encoder: Option<String>,
    /// The duration ffprobe measured on the finished file, in whole microseconds, for
    /// `audioDurationMismatch`. Absent when ffprobe reported no duration, and on every other
    /// code.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub measured_duration_us: Option<u64>,
    /// The duration the plan expected, in whole microseconds, for `audioDurationMismatch`: the
    /// planned duration of the segments, which equals `totalDurationUs` in [`ExportStart`]. A very
    /// short export without video has the least length of a file here
    /// (`PlannedAudio::expected_duration`). The graph writes the audio of every segment at its whole
    /// length, whatever part of it the source audio covers (`graph::audio_end_pad`). Absent on every
    /// other code.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_duration_us: Option<u64>,
}

impl ExportCommandError {
    /// A failure with a stable code and no diagnostic text.
    pub(super) fn new(code: ExportErrorCode) -> Self {
        Self {
            code,
            detail: None,
            exit_code: None,
            encoder: None,
            measured_duration_us: None,
            expected_duration_us: None,
        }
    }

    /// A failure carrying an untranslated diagnostic, such as an operating system message or
    /// an ffmpeg stderr tail. ADR 011 keeps the English out of `code` and puts it here.
    pub(super) fn with_detail(code: ExportErrorCode, detail: impl Into<String>) -> Self {
        Self {
            detail: Some(detail.into()),
            ..Self::new(code)
        }
    }
}

/// Everything the export needs after preparation, which resolves all of it.
#[derive(Debug)]
struct PreparedExport {
    /// The id of the preset of the request, kept in [`ExportStart`].
    preset_id: String,
    /// The stream choice of the request, kept in [`ExportStart`].
    streams: ExportStreams,
    /// The segment count of the request, kept in [`ExportStart`].
    segment_count: u32,
    plan: ExportPlan,
    /// The located `ffmpeg`.
    ffmpeg: PathBuf,
    /// The located `ffprobe`, which reads the finished file of an export without video back
    /// for its success check ([`verified_audio_output`]).
    ///
    /// [`verified_audio_output`]: output_checks::verified_audio_output
    ffprobe: PathBuf,
    /// The complete argument list, already built against [`PreparedExport::pending`]'s
    /// reserved path.
    arguments: Vec<String>,
    /// The argument list of the audio process, when the plan has one
    /// ([`ExportPlan::separate_audio_process`], ADR 043). Its stdout is the stdin of the process
    /// that [`Self::arguments`] runs.
    audio_arguments: Option<Vec<String>>,
    /// The reserved temporary output. Holding it here keeps the reservation alive for the
    /// whole run: dropping it deletes the file ffmpeg is writing.
    pending: PendingOutput,
    /// The work directory of the export, where both processes run (ADR 055).
    /// [`run_export_with`] removes it when the processes have ended, and on every other path it
    /// removes itself when it drops.
    ///
    /// [`run_export_with`]: run::run_export_with
    work: WorkDirectory,
}

/// Start one export, or put it in the queue, and report it through `EVENT_NAME`.
///
/// The command hands the run to the registry ([`ExportRegistry::submit`]). The registry starts
/// it at once when the slot is free, and otherwise when the runs before it have released the
/// slot. Either way the run gets its slot through `QueuedExport`, which moves it to the export
/// thread, because a run outlives the command that started it and Tauri lends managed state
/// only for the length of the command.
///
/// The command answers with the run id at once, and the run prepares on its thread
/// (`run_export_job`). The frontend can therefore name the run in a cancel from the moment it
/// waits, through preparation, which can last minutes, to its end. Preparation is bounded by
/// `PREPARATION_TIMEOUT` and the limits of the reads of the audio gaps and of the scans of the
/// FLV sources (`LongReadClock`), and a cancel ends it within `PREPARATION_CANCEL_GRACE`, also
/// while a step waits in the file system.
#[tauri::command]
pub async fn start_export(
    app: tauri::AppHandle,
    registry: tauri::State<'_, Arc<ExportRegistry>>,
    preview_windows: tauri::State<'_, Arc<PreviewWindows>>,
    size_reads: tauri::State<'_, Arc<OutputSizeReads>>,
    journal: tauri::State<'_, ExportJournal>,
    request: ExportRequestWire,
) -> Result<ExportSubmission, ExportCommandError> {
    // First, before any check that can refuse the request: the interface starts its new batch
    // also when this start is refused, so the journal must drop the ended runs too.
    if request.new_batch {
        journal.begin_batch();
    }
    // Checked before the slot is claimed, so a request with an invalid preset or an invalid
    // adjusted gain is refused at once and holds no slot.
    check_request_at_once(&request)?;

    let app_data_directory = app
        .path()
        .app_data_dir()
        .map_err(|_| ExportCommandError::new(ExportErrorCode::AppDataUnavailable))?;
    let cache_directory = app
        .path()
        .app_cache_dir()
        .map_err(|_| ExportCommandError::new(ExportErrorCode::WorkDirectoryUnavailable))?;

    let run_id = next_run_id();
    let facts = run_facts(&request);
    let waiting = Box::new(QueuedExport {
        app,
        run_id: run_id.clone(),
        job: ExportJob {
            request,
            app_data_directory,
            cache_directory,
            preview_windows: preview_windows.inner().clone(),
        },
    });
    // Recorded before the submit. A run that starts at once sends `preparing` during the
    // submit, and the journal must know the run then.
    journal.record_submission(&run_id, facts);
    // One run holds the slot at a time (ADR 016). A run that comes while another holds it
    // waits, and the registry starts it when the runs before it have released the slot.
    match submit_run(&registry, &size_reads, &run_id, waiting) {
        Submission::Started => Ok(ExportSubmission {
            run_id,
            queued: false,
        }),
        Submission::Queued => Ok(ExportSubmission {
            run_id,
            queued: true,
        }),
        Submission::Closed => {
            journal.forget(&run_id);
            Err(ExportCommandError::new(ExportErrorCode::ExportQueueClosed))
        }
    }
}

/// The facts of a request that the export journal keeps for the run.
fn run_facts(request: &ExportRequestWire) -> RunFacts {
    RunFacts {
        output_path: request.output_path.clone(),
        preset_name: request.preset.name.clone(),
        segment_count: request.segment_count,
        streams: request.streams,
    }
}

/// Ask the run named by `runId` to stop, and report whether the request reached it: the run
/// that holds the export slot, or a run that waits in the queue. A run that waits leaves the
/// queue and reports `failed` with `canceled`.
///
/// `false` means the named run neither runs nor waits. It does not mean no export is running,
/// and the frontend must not render it that way.
///
/// This sets a flag and returns. The worker notices on its next poll, kills its child, and
/// discards the temporary file. A cancel that lands after the worker's last read of the flag
/// still publishes the output; ADR 016 accepts that window, because a rename cannot be undone.
#[tauri::command]
pub async fn cancel_export(
    registry: tauri::State<'_, Arc<ExportRegistry>>,
    run_id: String,
) -> Result<bool, ExportCommandError> {
    Ok(registry.cancel(&run_id))
}

/// Resolve the ffmpeg executable pair for an export: the configured path from settings, if
/// any, ahead of `PATH` and the application data directory, per ADR 005's resolution order.
///
/// This mirrors `commands::capabilities::discover_for_probe`. It is the one read of the
/// settings file in an export: the request carries its preset (ADR 049), and the configured
/// path of ffmpeg is part of the machine, so the run reads it when it starts.
pub(super) fn discover_for_export(app_data_directory: &Path) -> Result<FfmpegPaths, LocateError> {
    let configured = settings::configured_ffmpeg_path(app_data_directory);
    ffmpeg::discover(configured.as_deref(), app_data_directory)
}

/// The plain data [`prepare_export_with`] needs, grouped apart from the five functions it also
/// takes, and the three probes of `ffmpeg`.
///
/// `clippy`'s `too-many-arguments` lint (see `clippy.toml`) counts each injected function as one
/// argument. `ffmpeg::capabilities::ProbeRequest` gives the reason to group the data rather than
/// to raise the threshold. The option probe of ADR 055, the probe of the graphs in front of ADR 098
/// and the probe of ADR 102 are three more functions, so they ride here as references,
/// [`Self::graph_file`], [`Self::front_graph`] and [`Self::fault`], rather than as arguments that
/// would trip the lint.
#[derive(Clone, Copy)]
struct PrepareRequest<'a> {
    /// The export the interface asked for.
    request: &'a ExportRequestWire,
    /// The directory of the settings file and of the discovery of the executables.
    app_data_directory: &'a Path,
    /// The cache directory of the application, which holds the work directories (ADR 055) in its
    /// directory `work`, and the keyframe cache of the FLV reader (ADR 057).
    cache_directory: &'a Path,
    /// The stop flag of preparation, read between the steps. In a run this is the flag of the
    /// helper thread of [`run_export_job_with`]. It starts as the cancel flag of the run, and the
    /// watchdog sets it on a later cancel of the run and at [`PREPARATION_TIMEOUT`].
    cancel: &'a AtomicBool,
    /// The open FLV sources, which the FLV input shares with the preview (ADR 046).
    preview_windows: &'a PreviewWindows,
    /// The stage that runs now. Preparation sets it at the start of each step, and the watchdog
    /// names it in the report of a timeout.
    stage: &'a PreparationStageCell,
    /// The option probe of ADR 055, which finds how `ffmpeg` reads a graph file. Injected so the
    /// tests of preparation need no `ffmpeg`.
    graph_file: &'a GraphFileProbe<'a>,
    /// The probe of ADR 098, which finds whether `ffmpeg` can run graphs in front of its inputs.
    /// It runs only when a command needs them. Injected as [`Self::graph_file`] is.
    front_graph: &'a FrontGraphProbe<'a>,
    /// The probe of ADR 102, which finds whether `ffmpeg` has a fault with which an export never ends.
    /// It runs only for an export that can meet the fault. Injected as [`Self::graph_file`] is.
    fault: &'a FaultProbe<'a>,
}

/// Do every fallible step an export needs before ffmpeg starts, in ADR 016's order.
///
/// [`prepare_plan_with`] does the steps up to the plan, with the destination of the request. This
/// function then does the steps of the output: the option probe of ADR 055, the graphs in front of
/// the audio inputs ([`settle_front_graphs`]), the graph at a change of the pictures
/// ([`settle_new_graphs`]), the reservation of the output file, the graph files, and the commands.
/// The option probe, which asks `ffmpeg` how it reads a graph file, rides in
/// [`PrepareRequest::graph_file`]. It runs before the reservation, only for an export whose
/// commands carry a graph, and each graph is then written into its file in the work directory.
///
/// See this module's documentation for the five ordering obligations that the two functions
/// carry. [`prepare_plan_with`] states the injected functions, the stop flag `cancel`, and the
/// watchdog that `stage` informs.
fn prepare_export_with<Discover, Probe, FirstPacket, RateAt, Gaps>(
    prepare: PrepareRequest<'_>,
    discover: Discover,
    probe: Probe,
    first_audio_packet: FirstPacket,
    audio_sample_rate_at: RateAt,
    audio_gaps: Gaps,
) -> Result<PreparedExport, ExportCommandError>
where
    Discover: FnOnce(&Path) -> Result<FfmpegPaths, LocateError>,
    Probe: FnMut(&Path, &Path, &AtomicBool) -> Result<MediaProbe, ProbeError>,
    FirstPacket:
        FnMut(&Path, &Path, u32, &AtomicBool) -> Result<Option<FirstAudioPacket>, ProbeError>,
    RateAt: FnMut(&Path, &Path, u64, u32, &AtomicBool) -> Result<Option<u32>, ProbeError>,
    Gaps: FnMut(&Path, &Path, &AudioGapRead<'_>, &AtomicBool) -> Result<AudioFrames, ProbeError>,
{
    let PrepareRequest {
        request,
        app_data_directory,
        cache_directory,
        cancel,
        preview_windows,
        stage,
        graph_file,
        front_graph,
        fault,
    } = prepare;
    // Read the same way `ExportSlot::is_canceled` reads it, so the ordering pairs with
    // `ExportRegistry::cancel`'s store.
    let canceled = || cancel.load(std::sync::atomic::Ordering::SeqCst);

    let destination = PathBuf::from(&request.output_path);
    if request.create_only {
        // Ahead of the plan, which can read the sources for minutes. The run can have waited in the
        // queue since the path was checked.
        check_new_destination(&destination)?;
    }
    let PreparedPlan {
        mut plan,
        inputs,
        format_changes,
        across_colors,
        probes,
        executables,
        copies: _,
        work,
    } = prepare_plan_with(
        PlanPreparation {
            scope: request.plan_scope(),
            destination: Some(&destination),
            reads_pictures: true,
            copy_audio: None,
            app_data_directory,
            cache_directory,
            cancel,
            preview_windows,
            stage,
        },
        discover,
        probe,
        first_audio_packet,
        audio_sample_rate_at,
        audio_gaps,
    )?;

    // A copy that the plan refused is no error: the export encodes the audio, or writes none
    // (ADR 048).
    if let Some(refusal) = plan.audio_copy_refusal {
        eprintln!("export: the audio is not copied: {refusal:?}");
    }

    // An export without video that copies its audio has no graph: one command copies the packets
    // into the reservation (ADR 048). Every other export carries a graph, which it reads from a
    // file, so it first asks `ffmpeg` which option reads one (ADR 055). The probe runs before the
    // reservation, so a slow probe leaves no empty file in the folder of the user.
    let copies_audio_only = plan.video.is_none() && plan.copied_audio.is_some();
    let graph_option = if copies_audio_only {
        None
    } else {
        // Before the option probe of ADR 055. The probe gives the answer that it keeps for this
        // binary with no process, or runs at most two attempts, each with the time limit
        // `PROBE_TIMEOUT` of 10 s. The probe of ADR 098 behind it runs at most one more, and the
        // probe of ADR 102 two of at most 2 s.
        if canceled() {
            return Err(ExportCommandError::new(ExportErrorCode::Canceled));
        }
        stage.enter(PreparationStage::GraphFile);
        let option = graph_file(&executables.ffmpeg, &work, cancel).map_err(probe_failure)?;
        settle_front_graphs(
            FrontGraphStep {
                probe: front_graph,
                ffmpeg: &executables.ffmpeg,
                option,
                work: &work,
                inputs: &inputs,
                format_changes,
                cancel,
            },
            &mut plan,
        )?;
        settle_kept_silence(fault, &executables.ffmpeg, &work, cancel, &mut plan)?;
        settle_new_graphs(
            NewGraphStep {
                fault,
                ffmpeg: &executables.ffmpeg,
                work: &work,
                inputs: &inputs,
                probes: &probes,
                cancel,
                stage,
            },
            &mut plan,
        )?;
        settle_changed_colors(
            &across_colors,
            &inputs,
            &probes,
            || keeps_the_colors(&executables.ffmpeg, cancel),
            &mut plan,
        );
        Some(option)
    };

    // Before the reservation, which is the first step here that writes to the user's disk. A
    // cancel read after it would have to delete the file it created; read here, there is
    // nothing to undo.
    if canceled() {
        return Err(ExportCommandError::new(ExportErrorCode::Canceled));
    }

    // This mapping keeps its diagnostic, and that is deliberate. Do not extend the raw
    // operating-system-code guard from the `commit` mapping in `run_export_with` to here. ADR 011
    // decides the question by the condition, not by the origin of the string: `reserve` creates a
    // temporary file next to the destination, and that can fail in ways not worth a code each and
    // not predictable in advance -- no space, a quota, a name the filesystem refuses, 100
    // consecutive name collisions, a generated name past the platform's limit. `outputNotWritable`
    // alone cannot tell two of those apart in a bug report. `commit`'s guard is the other case in
    // the same record: a refusal QuipClip decides for itself about an enumerable condition, where
    // the code is the whole account and a Rust-authored sentence adds nothing.
    stage.enter(PreparationStage::Reservation);
    let reserved = if request.create_only {
        // Once more behind the plan. This saves the encode for a name that was taken in the
        // meantime, or for a directory that changed. The publication tests both again.
        check_new_destination(&destination)?;
        PendingOutput::reserve_new(&destination)
    } else {
        PendingOutput::reserve(&destination)
    };
    let pending = reserved.map_err(|error| {
        ExportCommandError::with_detail(ExportErrorCode::OutputNotWritable, error.to_string())
    })?;

    stage.enter(PreparationStage::Arguments);

    // Obligations 2 and 3: ffmpeg writes the reservation, not the destination, and the one
    // assignment of the inputs serves the graph and the arguments of each process. Each graph goes
    // into its file in the work directory, and the command names the file (ADR 055).
    let arguments = match graph_option {
        None => build_copy_arguments(&plan, CopyOutput::File(pending.path()))
            .expect("a plan without video that copies its audio has a copy command"),
        Some(option) => {
            write_graph(&work, ENCODER_GRAPH_FILE, &encoder_graph(&plan, &inputs))?;
            let file = GraphFile {
                option,
                name: ENCODER_GRAPH_FILE,
            };
            build_arguments(&plan, &inputs, file, pending.path())
        }
    };
    // A plan with an audio process has video, so the probe ran for it.
    let audio_arguments = match graph_option {
        Some(option) if plan.separate_audio_process() => {
            write_graph(&work, AUDIO_GRAPH_FILE, &build_audio_graph(&plan, &inputs))?;
            let file = GraphFile {
                option,
                name: AUDIO_GRAPH_FILE,
            };
            Some(build_audio_arguments(&plan, &inputs, file))
        }
        _ if plan.separate_copy_process() => build_copy_arguments(&plan, CopyOutput::Pipe),
        _ => None,
    };
    // ADR 055: a command longer than the budget of the platform does not start. The plan avoids this
    // for usual paths ([`check_command_line`]), and the check gives the other cases a cause.
    for command in std::iter::once(&arguments).chain(audio_arguments.as_ref()) {
        check_command_line(command).map_err(|detail| {
            ExportCommandError::with_detail(ExportErrorCode::FfmpegSpawnFailed, detail)
        })?;
    }

    Ok(PreparedExport {
        preset_id: request.preset.id.clone(),
        streams: request.streams,
        segment_count: request.segment_count,
        plan,
        ffmpeg: executables.ffmpeg,
        ffprobe: executables.ffprobe,
        arguments,
        audio_arguments,
        pending,
        work,
    })
}

/// Refuse a destination that exists, or whose directory is not canonical, for an export that must
/// create its file ([`ExportRequestWire::create_only`]).
///
/// The caller checked the directory when it accepted the export. A link that took its place since then
/// would lead the export to another directory ([`new_file_destination`]).
///
/// Every entry counts, and a symbolic link is not followed, so a link with no target is refused too.
/// A name that cannot be read is left to the plan and to the publication. The detail is a diagnostic
/// beside the code (ADR 011), because `outputPathInvalid` has other causes too.
fn check_new_destination(destination: &Path) -> Result<(), ExportCommandError> {
    let destination = new_file_destination(destination).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => {
            ExportCommandError::new(ExportErrorCode::OutputDirectoryMissing)
        }
        _ => ExportCommandError::with_detail(ExportErrorCode::OutputPathInvalid, error.to_string()),
    })?;
    match std::fs::symlink_metadata(destination) {
        Ok(_) => Err(ExportCommandError::with_detail(
            ExportErrorCode::OutputPathInvalid,
            "the destination already exists",
        )),
        Err(_) => Ok(()),
    }
}

/// What the export thread needs to prepare and run one export.
struct ExportJob {
    /// The export the interface asked for.
    request: ExportRequestWire,
    /// The directory of the settings file and of the discovery of the executables.
    app_data_directory: PathBuf,
    /// The cache directory of the application, which holds the work directories (ADR 055) in its
    /// directory `work`, and the keyframe cache of the FLV reader (ADR 057).
    cache_directory: PathBuf,
    /// The open FLV sources, which the FLV input shares with the preview (ADR 046).
    preview_windows: Arc<PreviewWindows>,
}

/// An export that waits for the slot, as the registry holds it (ADR 049).
struct QueuedExport {
    app: tauri::AppHandle,
    run_id: String,
    job: ExportJob,
}

impl WaitingRun for QueuedExport {
    /// Move the run and its slot to an export thread of its own.
    ///
    /// A thread that the operating system refuses is reported as a `failed` event, before the
    /// slot is released. The release then hands the slot to the next waiting run, and the
    /// order of the events stays the order of the runs.
    fn start(self: Box<Self>, slot: ExportSlot) {
        let QueuedExport { app, run_id, job } = *self;
        if let Err(refused) = spawn_export_job(app.clone(), slot, job) {
            let (slot, error) = *refused;
            emit_failed(&app, &run_id, error);
            drop(slot);
        }
    }

    /// Report the run that left the queue without starting as `canceled`.
    fn withdraw(self: Box<Self>) {
        emit_failed(
            &self.app,
            &self.run_id,
            ExportCommandError::new(ExportErrorCode::Canceled),
        );
    }
}

/// Start the dedicated thread that prepares and runs one export to completion.
///
/// This is an OS thread of its own, not the tokio blocking pool: an export runs for minutes,
/// and that pool is sized and scheduled for short work. Preparation runs short child
/// processes one after the other and waits on the file system, which the thread can afford.
///
/// The slot reaches the thread through a channel after the thread runs. A thread that the
/// operating system refuses therefore gives the slot back with the error, and the caller
/// reports the failure before it releases the slot.
fn spawn_export_job(
    app: tauri::AppHandle,
    slot: ExportSlot,
    job: ExportJob,
) -> Result<(), Box<(ExportSlot, ExportCommandError)>> {
    let (sender, receiver) = std::sync::mpsc::sync_channel::<(ExportSlot, ExportJob)>(1);
    let spawned = std::thread::Builder::new()
        .name("export".to_owned())
        .spawn(move || {
            // The sender gives the run at once. A closed channel means the caller kept it.
            if let Ok((slot, job)) = receiver.recv() {
                run_export_job(&app, slot, job);
            }
        });
    match spawned {
        Ok(_) => sender
            .send((slot, job))
            .map_err(|std::sync::mpsc::SendError((slot, _))| {
                Box::new((
                    slot,
                    ExportCommandError::new(ExportErrorCode::CommandExecutionFailed),
                ))
            }),
        Err(error) => Err(Box::new((
            slot,
            ExportCommandError::with_detail(
                ExportErrorCode::CommandExecutionFailed,
                error.to_string(),
            ),
        ))),
    }
}

/// How long preparation, without the reads of the audio gaps and the scans of the FLV sources, can
/// last for each source before the export thread stops waiting for it.
///
/// Preparation runs its bounded steps once for each source of the pieces, so the limit of a run
/// is this value multiplied by the number of its sources ([`PreparationLimits::for_sources`], ADR
/// 050, ADR 053).
///
/// Preparation runs up to three reads of FFprobe that each have
/// [`crate::ffmpeg::probe::PROBE_TIMEOUT`] (the re-probe and the two reads of the audio, ADR 016).
/// The checks of the slices of an FLV source share that bound once more ([`SliceChecks`]), and the
/// walks behind the starts of its slices have [`crate::flv::SLICE_WALKS_TIME`] together (ADR 098).
/// Once for each export, the option probe of ADR 055 runs `ffmpeg` up to twice for at most
/// [`crate::ffmpeg::export::graph_file::PROBE_TIMEOUT`] each, and the probe of the graphs in front
/// runs it once more for at most that time (ADR 098). The probe of ADR 102 runs it up to twice for at
/// most [`crate::ffmpeg::export::faults::PROBE_TIMEOUT`] each. Six times the bound of a read of
/// FFprobe covers all of them with a margin. The read of the audio gaps and the scan of an FLV
/// source each have a limit of their own, and their time does not count here up to that limit
/// ([`LongReadClock`], ADR 096, ADR 098). The bound is for the steps that have none: a stat, a
/// canonicalization or a read in the file system that waits on a share that stopped answering. Such
/// a call cannot be interrupted, so at this deadline the export thread abandons the helper thread
/// and reports `preparationTimedOut`.
///
/// [`LongReadClock`]: preparation_clock::LongReadClock
/// [`SliceChecks`]: slice_checks::SliceChecks
pub(crate) const PREPARATION_TIMEOUT: Duration =
    Duration::from_secs(6 * crate::ffmpeg::probe::PROBE_TIMEOUT.as_secs());

/// How long the export thread waits for the answer of the helper thread after it set the stop
/// flag of preparation.
///
/// A step that stops on the flag, such as the re-probe, answers within a poll of its own. A step
/// that is blocked in the file system does not answer, and the export thread reports without it.
/// The sum of this grace and [`PREPARATION_POLL`] must stay well below `EXIT_CANCEL_BUDGET` in
/// `lib.rs`, so that a quit during a blocked preparation still finds the slot free. A test in
/// `lib.rs` holds that rule.
pub(crate) const PREPARATION_CANCEL_GRACE: Duration = Duration::from_secs(2);

/// How often the export thread reads the cancel flag of the run and the clock while preparation
/// runs. An answer of the helper thread ends the wait at once, so this adds no delay to a
/// preparation that ends.
pub(crate) const PREPARATION_POLL: Duration = Duration::from_millis(50);

/// The answer of preparation, as the helper thread sends it to the export thread.
type PreparationAnswer = Result<PreparedExport, ExportCommandError>;

// The helper thread of preparation sends the prepared export to the export thread, so it must be
// `Send`. A future field that is not thread-safe then fails here, next to the type, and not in
// the spawn of the helper.
const _: () = {
    const fn assert_send<T: Send>() {}
    assert_send::<PreparedExport>();
};

/// Prepare one export on a helper thread that the export thread watches, then run it on the
/// export thread.
///
/// The thin shell of [`run_export_job_with`], which holds the order and is what the tests call.
fn run_export_job(app: &tauri::AppHandle, slot: ExportSlot, job: ExportJob) {
    let run_id = slot.run_id().to_owned();
    // The first event of every run whose thread runs, so the interface learns that a run that
    // waited now holds the slot.
    emit_event(
        app,
        ExportEvent::Preparing {
            run_id: run_id.clone(),
        },
    );
    run_export_job_with(
        slot,
        PreparationLimits::PRODUCTION.for_sources(job.request.sources.len()),
        |progress| emit_event(app, preparation_event(&run_id, progress)),
        move |cancel, stage| {
            // This runs on the helper thread, which owns the job. `cancel` is the stop flag of
            // the helper, which the watchdog sets on a cancel of the run and at the deadline. The
            // flag is read between the steps, and the re-probe, the reads of the audio and the
            // FLV locate also stop on it while they run. A step that is blocked in the file
            // system does not see it, and the watchdog ends the run without that step.
            prepare_export_with(
                PrepareRequest {
                    request: &job.request,
                    app_data_directory: &job.app_data_directory,
                    cache_directory: &job.cache_directory,
                    cancel,
                    preview_windows: &job.preview_windows,
                    stage,
                    graph_file: &probe_graph_file_option,
                    front_graph: &probe_front_graphs,
                    fault: &has_fault,
                },
                discover_for_export,
                ffmpeg::probe_media_until_canceled,
                ffmpeg::probe_first_audio_packet,
                ffmpeg::probe_audio_sample_rate_at,
                ffmpeg::probe_audio_gaps,
            )
        },
        |slot, prepared| {
            // `start_payload` only copies and converts, and cannot panic. `run_export_worker`
            // turns a panic of the run itself into a report, so the run still sends exactly
            // one terminal event.
            let start = start_payload(&run_id, &prepared);
            run_export_worker(app, slot, prepared, &start);
        },
        |error| emit_failed(app, &run_id, error),
    );
}

/// Prepare one export with `prepare` on a helper thread, and hand the result to `run`, or report
/// the failure through `fail`.
///
/// A step of preparation can block in the file system, and such a call cannot be interrupted.
/// So `prepare` runs on a helper thread that owns everything it needs, with a stop flag of its
/// own, and this thread watches it (`limits`):
///
/// - A run that was canceled before this call reports `canceled` at once, and no helper thread
///   starts. The stop flag of the helper starts as the cancel flag of the run, so a cancel that
///   came before the spawn also reaches the first step.
/// - An answer ends the wait at once. A failure is reported, and the run ends. A failure that
///   comes while the run is canceled is reported as `canceled`, because the stop caused it or
///   raced it. A panic in
///   preparation is reported as `commandExecutionFailed` with its message, because the command
///   answered already and no other report would come.
/// - A cancel of the run sets the stop flag of the helper and waits up to the grace for its
///   answer. The run reports `canceled`, whatever the helper answers: a cancel wins over the
///   error it caused, and a prepared export that comes in the grace is dropped here.
/// - At the timeout, the run sets the stop flag of the helper, waits the grace in the same way,
///   and reports `preparationTimedOut` with the name of the stage that was running. A cancel
///   that came during that grace wins, and the run reports `canceled`. The timeout does not count
///   the time of the reads of the audio gaps and of the scans of the FLV sources, which have limits
///   of their own ([`LongReadClock`]).
/// - A helper that does not answer in the grace is abandoned. When its blocked call returns, it
///   reads its stop flag at the next step, and its send fails because this thread dropped the
///   receiver. Its answer then drops on the helper thread, and the guards of a late prepared
///   export delete the temporary file and remove the work directory there (ADR 055).
/// - A helper thread that the operating system refuses is reported as `commandExecutionFailed`
///   with the error of the system.
/// - The cancel flag is read once more after preparation passed its own checks. A cancel there
///   drops the prepared export, whose guards delete the temporary file and remove the work
///   directory, and then reports `canceled`.
/// - `report` gets the progress of the check of the audio while preparation runs, on this thread
///   ([`CheckReporter`], ADR 097). It gets nothing after a cancel, a failure or the timeout, and
///   nothing after `run` or `fail` is called.
/// - Every report comes before the slot is released, because the slot is dropped when this
///   function returns. A free slot therefore means that the guards of the run have finished,
///   which the wait at an application quit relies on (ADR 017). An abandoned helper is the
///   exception: its late answer drops on its own thread, after the release.
///
/// [`CheckReporter`]: watchdog::CheckReporter
/// [`LongReadClock`]: preparation_clock::LongReadClock
fn run_export_job_with<Report, Prepare, Run, Fail>(
    slot: ExportSlot,
    limits: PreparationLimits,
    report: Report,
    prepare: Prepare,
    run: Run,
    fail: Fail,
) where
    Report: FnMut(AudioCheckProgress),
    Prepare: FnOnce(&AtomicBool, &PreparationStageCell) -> PreparationAnswer + Send + 'static,
    Run: FnOnce(ExportSlot, PreparedExport),
    Fail: FnOnce(ExportCommandError),
{
    let cancel = slot.cancel_flag();
    match prepare_on_helper("export-prepare", &cancel, limits, report, prepare) {
        Ok(prepared) => run(slot, prepared),
        Err(error) => fail(error),
    }
}

#[cfg(test)]
pub(crate) mod tests;
