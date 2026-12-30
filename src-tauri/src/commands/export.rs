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
//! ([`run_export_job_with`]). Some of its steps wait in the file system, and a call that a share
//! holds cannot be interrupted. The watch bounds them: a cancel ends the run within
//! [`PREPARATION_CANCEL_GRACE`], and a preparation that lasts longer than
//! [`PREPARATION_TIMEOUT`] for each source ends as `preparationTimedOut`. That bound does not count
//! a read of the audio gaps or a scan of an FLV source, up to the limit of each ([`LongReadClock`],
//! ADR 096, ADR 098). In both cases the run releases the slot, and the runs in the queue go on.
//!
//! # The five obligations no type enforces
//!
//! The compose order in [`prepare_plan_with`], [`prepare_export_with`] and [`run_export_with`] is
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
//!    file, writes nothing, and still exits zero. [`verified_frame_count`] is what separates
//!    that outcome from a real one for an export with video. An export without video writes
//!    no frames to count, and [`verified_audio_output`] separates the two outcomes for it: it
//!    reads the finished file back through ffprobe. An export with video that copies its audio
//!    also reads its file back, for its streams ([`verified_copy_streams`], ADR 048).
//! 5. The cancel flag is read once more after the process exits, after the success check, and
//!    **before** the rename. ADR 016 requires it: without that read, a cancel arriving in the
//!    last seconds of an encode still renames the output over the file the user chose while
//!    the interface says the export was cancelled.
//!
//! The `encoderUnavailable` pre-check ADR 016 describes is deliberately not implemented here.
//! It needs its own `ffmpeg -version` spawn and a capability-cache read, and it is a separate
//! unit; the error code stays reserved, as it is in `ffmpeg::export`.

use crate::app_cache;
use crate::app_cache::work::{remove_stale_work_directories, WorkDirectory, EXPORT_WORK_DIRECTORY};
use crate::ffmpeg::audio_copy::{self, AudioCopy, CopyFailure, CopyRequest, Reached};
use crate::ffmpeg::export::faults::{has_fault, Fault};
use crate::ffmpeg::export::flv_input::{
    locate_flv_input, FlvInput, FlvInputFallback, FlvInputRequest, InputSlice, LocatedFlvInput,
};
use crate::ffmpeg::export::front_graph::{format_changes_in_inputs, FrontGraphSupport};
use crate::ffmpeg::export::graph::waits_for_a_frame;
use crate::ffmpeg::export::graph_file::{
    probe_graph_file_option, GraphFile, GraphFileOption, GraphFileProbeError, AUDIO_GRAPH_FILE,
    ENCODER_GRAPH_FILE,
};
use crate::ffmpeg::export::inputs::check_runs;
use crate::ffmpeg::export::new_graph::{
    self, end_at_the_out, inputs_behind_ended_inputs, keeps_the_colors, new_graphs_in,
    pictures_in_front, NewGraph, NewGraphQuestion, PICTURES_AHEAD, PICTURES_OF_A_SHORT_INPUT,
};
use crate::ffmpeg::export::plan::source_path_is_valid;
use crate::ffmpeg::export::{
    assign_inputs, build_arguments, build_audio_arguments, build_audio_graph, build_copy_arguments,
    build_plan, check_command_line, encoder_graph, front_graphs, input_seek_seconds, inspect_path,
    probe_front_graphs, run_export_process, verify_audio_output, verify_copied_audio_output,
    verify_copy_streams, AudioOutputMismatch, CopyOutput, ExportAudioMode, ExportErrorCode,
    ExportPlan, ExportProcessOutcome, ExportProcessRequest, ExportProcessStatus, ExportRegistry,
    ExportSlot, ExportStreams, InputAssignment, PendingOutput, PlanRequest, PlanSource,
    ProgressSnapshot, SegmentBoundary, SourceFit, Submission, WaitingRun,
    AUDIO_FILL_MIN_GAP_MILLISECONDS, FORMAT_MARGIN_SECONDS, MAX_EXPORT_INPUTS, MAX_EXPORT_PIECES,
    SEEK_MARGIN_SECONDS,
};
use crate::ffmpeg::pictures::{colors_change_inside, ColorRun, PictureRun, Pictures, ReadTime};
use crate::ffmpeg::preview::PreviewWindows;
use crate::ffmpeg::{
    self, AudioCheck, AudioCheckProgress, AudioFrames, AudioGapRead, AudioProbe, AudioReadStep,
    CheckedRanges, FfmpegPaths, FirstAudioPacket, LocateError, MediaProbe, OutputAudioProbe,
    ProbeError, SourceCheck,
};
use crate::flv::cache::Revision;
use crate::flv::growth::{self, Verdict};
use crate::settings::{self, Preset};
use crate::time::{pts_seconds, Pts, Rational};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};
use tauri::{Emitter, Manager};

mod pictures;

use self::pictures::{fit_flv_pictures, takes_the_shown_width, FlvPictures};
pub(super) use self::pictures::{read_pictures, PictureReadRequest};
use super::export_journal::{ExportJournal, RunFacts, SequencedEvent};
use super::export_output::PublishedExports;
use super::media::{map_probe_error, ImportMediaErrorCode};
use super::next_run_id;
use super::output_size::{submit_run, OutputSizeReads};

/// The Tauri event every export run reports through.
const EVENT_NAME: &str = "export:progress";

/// How long the process supervisor sleeps between two looks at the child and the cancel flag.
///
/// This is the whole latency budget of a cancel request and of a progress snapshot reaching
/// the frontend, so it is the caller's choice rather than a constant inside
/// `ffmpeg::export::process`. A tenth of a second is faster than a person perceives a button
/// as unresponsive, and far slower than the rate at which the supervision loop costs anything.
const PROGRESS_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// `Number.MAX_SAFE_INTEGER`. `totalDurationUs` crosses as a JavaScript number, and the
/// frontend validator rejects a value above this bound outright.
const JAVASCRIPT_MAX_SAFE_INTEGER: i128 = 9_007_199_254_740_991;

/// Microseconds in one second, as the exact factor [`duration_microseconds`] multiplies by.
const MICROSECONDS_PER_SECOND: i128 = 1_000_000;

/// One source of an export request, as the frontend spells it (ADR 053).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExportSourceWire {
    /// The id the pieces name the source by. Not empty, and unique in the request.
    pub id: String,
    /// The path of the media file.
    pub path: String,
    /// The revision of the source that the segments were marked against, or `None` when the
    /// user chose to export a changed file anyway (ADR 024). Preparation compares it with the
    /// file at `path` when it starts, and refuses a file whose size or whole-second
    /// modification time differs with `sourceRevisionMismatch`, whose detail names this id.
    /// [`check_source_revision`] states what the comparison cannot see. `None` checks nothing.
    #[serde(default)]
    pub expected_revision: Option<ExpectedSourceRevisionWire>,
    /// The audio stream that the user chose for this source (ADR 070), or `None` when the source
    /// has no override and the export reads its preferred stream. A request that writes audio
    /// takes this stream after its own probe, and refuses with `audioStreamChanged` when the file
    /// has no stream with this index, or when its codec, its sample rate or its channel count
    /// differs ([`take_requested_audio_stream`]). A request that writes no audio does not check
    /// it.
    ///
    /// Only an absent key means no override. A present key must hold the object: `null` is
    /// refused, so a page that sent a broken value does not export the preferred stream in
    /// silence.
    #[serde(default, deserialize_with = "present_audio_stream")]
    pub audio_stream: Option<AudioStreamWire>,
    /// Whether the import found an audio source (ADR 109). The pieces of this source then count the
    /// ticks of its audio stream, and those of a video source count the ticks of its video stream. An
    /// absent key means a video source.
    ///
    /// A request that writes video from an audio source is refused with `invalidSources`. Preparation
    /// compares the kind with its own probe, and refuses a file of the other kind with
    /// `sourceKindChanged`.
    #[serde(default)]
    pub audio_only: bool,
}

/// The audio stream that the user chose for a source (ADR 070), with the facts of the probe of
/// its import. Each key is required. The codec, the sample rate and the channel count are `null`
/// where that probe reported none, as `ListedAudioStream` gives them to the page.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AudioStreamWire {
    /// The absolute stream index, as ffprobe reported it.
    pub index: u32,
    #[serde(deserialize_with = "required_nullable")]
    pub codec: Option<String>,
    #[serde(deserialize_with = "required_nullable")]
    pub sample_rate: Option<u32>,
    #[serde(deserialize_with = "required_nullable")]
    pub channels: Option<u32>,
}

/// Deserialize an `audioStream` key that is present as an object. `null` is refused.
/// `#[serde(default)]` gives `None` to an absent key.
fn present_audio_stream<'de, D>(deserializer: D) -> Result<Option<AudioStreamWire>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    AudioStreamWire::deserialize(deserializer).map(Some)
}

/// Deserialize a key that must be present and can be `null`. A field with `deserialize_with` and
/// no default is required, so an absent key is refused.
fn required_nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

/// Make the audio stream that `wire` names the stream that every later step of preparation reads
/// (ADR 070): the first packet, the gaps, the plan, the copy of the audio and its tags, and the
/// map. The caller calls this only for a request that writes audio, after its own probe of the
/// source, and also after "Export anyway" (ADR 024).
///
/// A source with no override keeps its preferred stream. A source with an override takes the
/// full probe of the stream with that absolute index, or refuses with `audioStreamChanged` when the
/// file is an FLV, which holds no override, when it has no such stream, or when its codec, its
/// sample rate or its channel count differs from the request. It never takes another stream in its place, also when the chosen stream holds no
/// packets: the plan then refuses an export with no video with `sourceHasNoAudio`, and an export
/// with video writes silence for it, as for a preferred stream (ADR 036, ADR 053).
fn take_requested_audio_stream(
    probe: &mut MediaProbe,
    wire: &ExportSourceWire,
) -> Result<(), ExportCommandError> {
    let Some(requested) = wire.audio_stream.as_ref() else {
        return Ok(());
    };
    let changed = |detail: String| {
        Err(ExportCommandError::with_detail(
            ExportErrorCode::AudioStreamChanged,
            format!("{}: {detail}", wire.id),
        ))
    };
    // An FLV has one audio stream for QuipClip, and its inputs map it as `0:a:0`, so it holds no
    // override. The page sets none for an FLV, so a request with one names a file that is now an
    // FLV, as after "Export anyway". The test is the one of `flv_input_for`.
    if probe.format_names.iter().any(|name| name == "flv") {
        return changed("the file is an FLV, which holds no audio stream override".to_owned());
    }
    let Some(found) = probe.take_audio_stream(requested.index) else {
        return changed(format!("no audio stream {}", requested.index));
    };
    if found.codec != requested.codec {
        return changed(format!(
            "audio stream {} has codec {:?}, the request names {:?}",
            requested.index, found.codec, requested.codec
        ));
    }
    if found.sample_rate != requested.sample_rate {
        return changed(format!(
            "audio stream {} has sample rate {:?}, the request names {:?}",
            requested.index, found.sample_rate, requested.sample_rate
        ));
    }
    if found.channels != requested.channels {
        return changed(format!(
            "audio stream {} has {:?} channels, the request names {:?}",
            requested.index, found.channels, requested.channels
        ));
    }
    Ok(())
}

/// One piece of an export request: one interval of one source, as the frontend spells it (ADR
/// 052, ADR 053).
///
/// `ffmpeg::export::SegmentBoundary` carries no serde derives on purpose -- it is a planning
/// type, not a wire type -- so this is the wire form and [`resolve_request`] converts it.
/// Both PTS fields are [`Pts`], which crosses as a canonical decimal **string**: ADR 002 keeps a
/// timestamp exact, and a JavaScript number cannot hold every `i64` a container can report.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExportPieceWire {
    /// The id of the source in [`ExportRequestWire::sources`].
    pub source_id: String,
    pub in_pts: Pts,
    pub out_pts: Pts,
}

/// The request payload `start_export` accepts, matching `ExportRequest` on the frontend.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExportRequestWire {
    /// The sources that the pieces name. Each one has at least one piece.
    pub sources: Vec<ExportSourceWire>,
    /// The pieces, in export order: each segment in array order, and the pieces of one segment
    /// in sequence order (ADR 052). The backend does not know about clips or segments.
    pub pieces: Vec<ExportPieceWire>,
    /// The number of the user's segments that the pieces come from, from 1 to the number of
    /// pieces. The run reports it as its segment count ([`ExportStart::segment_count`] and the
    /// journal); nothing else reads it.
    pub segment_count: u32,
    pub output_path: String,
    /// The preset to render with, whole, as the setup step showed it when the user confirmed
    /// the export (ADR 049). **Required**, with no default. The command checks it with
    /// [`settings::validate_preset`] before it accepts the run, and the run never reads the
    /// presets of the settings file. A later edit of the preset in the settings therefore does
    /// not change an export that the command accepted.
    pub preset: Preset,
    /// Which streams of the source the export writes. **Required**, with no default: an
    /// absent value would have to stand for one of the three choices, and a frontend that
    /// forgot to send the user's choice would then export a file the user did not ask for and
    /// report a success.
    pub streams: ExportStreams,
    /// Whether the export copies the audio of the source or encodes it (ADR 048). **Required**,
    /// with no default, for the reason of [`Self::streams`]. The plan copies only where
    /// [`crate::ffmpeg::export::copy::decide`] agrees, and otherwise writes the audio as for an
    /// encode, or writes none for a choice of the video only. The value is therefore a request,
    /// and no report of the run repeats it.
    pub audio_mode: ExportAudioMode,
    /// Whether the interface starts a new batch with this run. The export journal then removes
    /// the runs of the earlier batch that ended (`commands::export_journal`). Absent means
    /// `false`: the run joins the batch that the interface shows.
    #[serde(default)]
    pub new_batch: bool,
    /// The gain in tenths of a decibel that the user adjusted in the setup step (ADR 061), which
    /// replaces the gain of [`Self::preset`] for this export. Absent while the Adjust switch is
    /// off: the export then applies the gain of the preset (ADR 054). The preset itself stays
    /// the preset of the settings file (ADR 049).
    ///
    /// [`start_export`] refuses a value outside the range of the gain of a preset, and a value
    /// with a copy of the audio, with `invalidAudioGain` ([`validate_adjusted_audio_gain`]).
    ///
    /// Only an absent key means no gain. A present key must hold a whole number: `null` is
    /// refused, as every other value that is not a gain, so a frontend that sent a broken value
    /// does not export with the gain of the preset in silence.
    #[serde(default, deserialize_with = "present_gain")]
    pub adjusted_audio_gain_tenths_db: Option<i32>,
}

/// Deserialize a key that is present as a whole number of tenths of a decibel. `null` and every
/// other value that is not an `i32` are refused. `#[serde(default)]` gives `None` to an absent key.
fn present_gain<'de, D>(deserializer: D) -> Result<Option<i32>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    i32::deserialize(deserializer).map(Some)
}

impl ExportRequestWire {
    /// The fields of this request that decide the plan.
    fn plan_scope(&self) -> PlanScope<'_> {
        PlanScope {
            sources: &self.sources,
            pieces: &self.pieces,
            segment_count: self.segment_count,
            preset: &self.preset,
            streams: self.streams,
            audio_mode: self.audio_mode,
            adjusted_audio_gain_tenths_db: self.adjusted_audio_gain_tenths_db,
        }
    }
}

/// The fields of a request that decide what the plan reads and writes. An export and a
/// measurement of its audio (ADR 061) share them. The fields of an export that only the run reads,
/// such as its output path, are not here.
#[derive(Debug, Clone, Copy)]
pub(super) struct PlanScope<'a> {
    /// See [`ExportRequestWire::sources`].
    pub(super) sources: &'a [ExportSourceWire],
    /// See [`ExportRequestWire::pieces`].
    pub(super) pieces: &'a [ExportPieceWire],
    /// See [`ExportRequestWire::segment_count`].
    pub(super) segment_count: u32,
    /// See [`ExportRequestWire::preset`].
    pub(super) preset: &'a Preset,
    /// See [`ExportRequestWire::streams`].
    pub(super) streams: ExportStreams,
    /// See [`ExportRequestWire::audio_mode`].
    pub(super) audio_mode: ExportAudioMode,
    /// The gain that replaces the gain of the preset in the plan, or `None` for the gain of the
    /// preset ([`PlanRequest::audio_gain_tenths_db`]). See
    /// [`ExportRequestWire::adjusted_audio_gain_tenths_db`].
    pub(super) adjusted_audio_gain_tenths_db: Option<i32>,
}

/// A request whose sources and pieces [`resolve_request`] checked.
#[derive(Debug)]
struct ResolvedRequest<'a> {
    /// The sources of the request, in the order of their first piece.
    sources: Vec<&'a ExportSourceWire>,
    /// The pieces, in export order, each naming its source by its index in [`Self::sources`].
    pieces: Vec<SegmentBoundary>,
}

/// Check the sources and the pieces of the request in `scope`, and order the sources by their
/// first piece.
///
/// The checks run in this order, and the first failure wins:
///
/// 1. No piece -- `noSegments`.
/// 2. More pieces than [`MAX_EXPORT_PIECES`] -- `tooManySegments` (ADR 053: the limit counts
///    pieces; ADR 055 sets it).
/// 3. No source, an empty id, an id that appears twice, an audio source in a request that writes
///    video (ADR 109), a piece that names an id the list does not hold, or a source that no piece
///    names -- `invalidSources`, with the fault and the id in the detail (ADR 011: a diagnostic, not
///    a sentence for the user).
/// 4. More sources than [`MAX_EXPORT_INPUTS`] -- `tooManySources` (ADR 055: each source needs one
///    input).
/// 5. A `segmentCount` of 0, or larger than the number of pieces -- `invalidSegmentCount`.
/// 6. A piece whose In point is not before its Out point -- `invalidSegment`.
/// 7. Pieces that need more runs in source order than [`MAX_EXPORT_INPUTS`] -- `piecesOutOfOrder`
///    ([`check_runs`], ADR 055). The count of runs needs valid source ids and In points before Out
///    points, so it comes last.
///
/// [`build_plan`] checks 1 to 4, 6 and 7 again for any other caller. The order of the sources is the
/// order of their first piece, so preparation runs once for each source in that order, and the
/// plan breaks a tie of the canvas in favour of the earlier piece (ADR 053).
fn resolve_request(scope: PlanScope<'_>) -> Result<ResolvedRequest<'_>, ExportCommandError> {
    let invalid = |detail: String| {
        Err(ExportCommandError::with_detail(
            ExportErrorCode::InvalidSources,
            detail,
        ))
    };
    if scope.pieces.is_empty() {
        return Err(ExportCommandError::new(ExportErrorCode::NoSegments));
    }
    if scope.pieces.len() > MAX_EXPORT_PIECES {
        return Err(ExportCommandError::new(ExportErrorCode::TooManySegments));
    }
    if scope.sources.is_empty() {
        return invalid("no source".to_owned());
    }
    for (index, source) in scope.sources.iter().enumerate() {
        if source.id.is_empty() {
            return invalid("empty source id".to_owned());
        }
        if scope.sources[..index]
            .iter()
            .any(|earlier| earlier.id == source.id)
        {
            return invalid(format!("duplicate source id: {}", source.id));
        }
        if source.audio_only && scope.streams.writes_video() {
            return invalid(format!("no video in the audio source: {}", source.id));
        }
    }
    let mut sources: Vec<&ExportSourceWire> = Vec::with_capacity(scope.sources.len());
    let mut pieces = Vec::with_capacity(scope.pieces.len());
    for piece in scope.pieces {
        let Some(wire) = scope
            .sources
            .iter()
            .find(|source| source.id == piece.source_id)
        else {
            return invalid(format!("unknown source id: {}", piece.source_id));
        };
        let index = match sources.iter().position(|known| known.id == wire.id) {
            Some(index) => index,
            None => {
                sources.push(wire);
                sources.len() - 1
            }
        };
        pieces.push(SegmentBoundary {
            source: index,
            in_pts: piece.in_pts,
            out_pts: piece.out_pts,
        });
    }
    if let Some(unused) = scope
        .sources
        .iter()
        .find(|source| !sources.iter().any(|used| used.id == source.id))
    {
        return invalid(format!("unused source id: {}", unused.id));
    }
    if sources.len() > MAX_EXPORT_INPUTS {
        return Err(ExportCommandError::new(ExportErrorCode::TooManySources));
    }
    let segment_count = usize::try_from(scope.segment_count).unwrap_or(usize::MAX);
    if segment_count == 0 || segment_count > pieces.len() {
        return Err(ExportCommandError::new(
            ExportErrorCode::InvalidSegmentCount,
        ));
    }
    if pieces.iter().any(|piece| piece.in_pts >= piece.out_pts) {
        return Err(ExportCommandError::new(ExportErrorCode::InvalidSegment));
    }
    check_runs(&pieces).map_err(ExportCommandError::new)?;
    Ok(ResolvedRequest { sources, pieces })
}

/// The size and the modification time of a source file, in the form of the revision that
/// `import_media` and `read_source_revision` report (ADR 010).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExpectedSourceRevisionWire {
    pub size: u64,
    /// Seconds since the Unix epoch, as `commands::media` rounds them.
    pub mtime: i64,
}

/// The answer of `start_export`: the id of the run that the command accepted, and whether it
/// waits for the runs before it.
///
/// The command answers before the run prepares. Every later report of the run, a failure of
/// preparation included, is an event on [`EVENT_NAME`] that carries this id. A run that waits
/// reports `preparing` when it takes the slot, and `failed` with `canceled` when a cancel
/// withdraws it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportSubmission {
    pub run_id: String,
    pub queued: bool,
}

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
    /// the run, and only when these reads take long ([`CHECK_REPORT_DELAY`]).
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
    work: WorkDirectory,
}

/// Start one export, or put it in the queue, and report it through [`EVENT_NAME`].
///
/// The command hands the run to the registry ([`ExportRegistry::submit`]). The registry starts
/// it at once when the slot is free, and otherwise when the runs before it have released the
/// slot. Either way the run gets its slot through [`QueuedExport`], which moves it to the export
/// thread, because a run outlives the command that started it and Tauri lends managed state
/// only for the length of the command.
///
/// The command answers with the run id at once, and the run prepares on its thread
/// ([`run_export_job`]). The frontend can therefore name the run in a cancel from the moment it
/// waits, through preparation, which can last minutes, to its end. Preparation is bounded by
/// [`PREPARATION_TIMEOUT`] and the limits of the reads of the audio gaps and of the scans of the
/// FLV sources ([`LongReadClock`]), and a cancel ends it within [`PREPARATION_CANCEL_GRACE`], also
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

/// The option probe of ADR 055 as [`prepare_export_with`] runs it: the path of `ffmpeg`, the work
/// directory, and the stop flag of preparation. Production passes
/// [`probe_graph_file_option`].
pub(super) type GraphFileProbe<'a> =
    dyn Fn(&Path, &WorkDirectory, &AtomicBool) -> Result<GraphFileOption, GraphFileProbeError> + 'a;

/// The probe of the graphs in front as [`settle_front_graphs`] runs it (ADR 098): the path of
/// `ffmpeg`, the option that reads a graph file, the work directory, and the stop flag of
/// preparation. Production passes [`probe_front_graphs`].
pub(super) type FrontGraphProbe<'a> = dyn Fn(
        &Path,
        GraphFileOption,
        &WorkDirectory,
        &AtomicBool,
    ) -> Result<FrontGraphSupport, GraphFileProbeError>
    + 'a;

/// The probe of ADR 102 as [`settle_kept_silence`] and [`settle_new_graphs`] run it: the fault, the path of
/// `ffmpeg`, the work directory, and the stop flag of preparation. Production passes [`has_fault`].
type FaultProbe<'a> =
    dyn Fn(Fault, &Path, &WorkDirectory, &AtomicBool) -> Result<bool, GraphFileProbeError> + 'a;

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

/// The plain data [`prepare_plan_with`] needs, grouped for the reason of [`PrepareRequest`]. The
/// fields after [`Self::destination`] mean what the fields of [`PrepareRequest`] with the same
/// names mean.
#[derive(Clone, Copy)]
pub(super) struct PlanPreparation<'a> {
    /// The fields of the request that decide the plan.
    pub(super) scope: PlanScope<'a>,
    /// The output path of an export, which the plan checks (checks 7 to 11 of [`build_plan`]).
    /// `None` for a request that writes no file, such as the measurement of ADR 061. The plan
    /// then skips those checks.
    pub(super) destination: Option<&'a Path>,
    /// True when the plan of a request with video needs the sizes of the pictures ([`read_pictures`],
    /// ADR 101): for an export, and for the read of its output size (ADR 104). A measurement of the
    /// loudness and a recognition write no picture, so they do not wait for that read.
    pub(super) reads_pictures: bool,
    /// Copies the audio of each source that allows it into the work directory, for a recognition of
    /// speech (ADR 112). `None` for each other job, which reads the sources themselves.
    pub(super) copy_audio: Option<&'a AudioCopier<'a>>,
    pub(super) app_data_directory: &'a Path,
    pub(super) cache_directory: &'a Path,
    pub(super) cancel: &'a AtomicBool,
    pub(super) preview_windows: &'a PreviewWindows,
    pub(super) stage: &'a PreparationStageCell,
}

/// Makes the copy of the audio of one source: [`audio_copy::copy_audio`], or a function of a test.
pub(super) type AudioCopier<'a> =
    dyn Fn(&CopyRequest<'_>) -> Result<AudioCopy, CopyFailure> + Sync + 'a;

/// A source whose audio the job reads from a copy in its work directory (ADR 112).
#[derive(Debug)]
pub(super) struct CopiedSource {
    /// The path in the request.
    pub(super) path: String,
    /// See [`ExportSourceWire::expected_revision`].
    pub(super) expected_revision: Option<ExpectedSourceRevisionWire>,
    /// The probe of the source itself.
    pub(super) probe: MediaProbe,
    /// The copy of its audio.
    pub(super) copy: PathBuf,
    /// The absolute index of the audio stream in the copy.
    pub(super) copy_stream: u32,
}

/// What [`prepare_plan_with`] gives: the plan and what each later step of preparation reads.
#[derive(Debug)]
pub(super) struct PreparedPlan {
    /// The plan, with the FLV input of each source attached.
    pub(super) plan: ExportPlan,
    /// The one assignment of the inputs (obligation 3 of this module), which the graphs and the
    /// commands must read.
    pub(super) inputs: InputAssignment,
    /// Whether the audio of the command that filters it is wrong without the graphs in front of its
    /// inputs ([`format_changes_in_inputs`]). [`settle_front_graphs`] reads it.
    pub(super) format_changes: bool,
    /// The inputs, by their number, with a piece across a change of the colors
    /// ([`inputs_across_colors`]). [`settle_changed_colors`] reads it.
    across_colors: BTreeSet<usize>,
    /// The probe of each source. [`settle_new_graphs`] and [`settle_changed_colors`] read it.
    probes: Vec<MediaProbe>,
    /// The located `ffmpeg` and `ffprobe`.
    pub(super) executables: FfmpegPaths,
    /// The sources whose audio the plan reads from a copy in [`Self::work`].
    pub(super) copies: Vec<CopiedSource>,
    /// The work directory (ADR 055). It holds the FLV heads of the plan and the copies of the audio,
    /// and it removes itself when it drops.
    pub(super) work: WorkDirectory,
}

/// Do the steps of preparation that an export and a measurement of its audio share (ADR 061), in
/// ADR 016's order:
///
/// 1. The check of the request ([`resolve_request`]), the discovery of ffmpeg, and the work
///    directory.
/// 2. A first pass over the sources, in the order of their first piece: the revision check, the
///    re-probe, and the two reads of [`correct_audio_probe`].
/// 3. The assignment of the inputs ([`assign_inputs`]), which needs the time base of each source
///    from its re-probe. For a recognition of speech, the copy of the audio of each source follows
///    ([`copy_audio_of_sources`], ADR 112), and the later steps read the copy.
/// 4. A second pass over the sources: the FLV input of each source ([`flv_input_for`]).
/// 5. The ranges that the read of the audio gaps of each source reads ([`gap_ranges`]), which need
///    to know which source has an FLV input. They give `stage` the total of the check of the audio
///    (ADR 097).
/// 6. A third pass over the sources: the read of [`read_audio_gaps`], which reads an FLV source
///    through the slices of its FLV input.
/// 7. For an export that writes video and for a read of its size, a fourth pass over the sources: the
///    read of [`read_pictures`] (ADR 101, ADR 104).
/// 8. The plan, and the FLV input of each source attached to it.
///
/// [`prepare_export_with`] runs this function with the destination of its request. A request with
/// no destination ([`PlanPreparation::destination`]) gets a plan that skipped the checks of the
/// output path. These steps write nothing into the folder of the user. They write only into the
/// cache directory of the application: the work directory (ADR 055), which removes itself when
/// [`PreparedPlan::work`] drops, and, for an FLV source, the keyframe cache that the preview and
/// every export share (ADR 057).
///
/// The five injected functions reach outside the process: executable discovery, the ffprobe
/// re-probe, the two reads of [`correct_audio_probe`], and the read of [`read_audio_gaps`]. The FLV
/// input and [`read_pictures`] run the executables of that discovery themselves.
///
/// ADR 014's "Other rules" requires that re-probe -- the
/// renderer reads the container start time and the selected stream indices from a fresh probe,
/// never from stale project metadata.
///
/// `cancel` is the stop flag of preparation, read between the steps. The re-probe and the reads
/// of the audio stop on the flag. Reading the flag between the steps does not shorten an
/// in-process step that has already started, such as a stat on a share that stopped answering,
/// but it stops the caller from working through every remaining step after the answer is no
/// longer wanted.
///
/// A step in the file system has no time bound here. The caller bounds it. For an export,
/// the run already holds the export slot, and [`run_export_job_with`] runs the preparation on a
/// helper thread and watches it from the export thread: a cancel of the run, or
/// [`PREPARATION_TIMEOUT`], ends the run even while a step is blocked. `stage` tells that watchdog
/// which step runs ([`PreparationStage`]). A measurement has a slot of its own (ADR 061), and its
/// caller must bound these steps in the same way.
///
/// The start of each piece needs only the plan. So [`prepare_timing_with`] gives it with three of the
/// functions that run here: [`resolve_and_discover`], [`probe_sources`] and [`plan_request`].
pub(super) fn prepare_plan_with<Discover, Probe, FirstPacket, RateAt, Gaps>(
    preparation: PlanPreparation<'_>,
    discover: Discover,
    probe: Probe,
    first_audio_packet: FirstPacket,
    audio_sample_rate_at: RateAt,
    mut audio_gaps: Gaps,
) -> Result<PreparedPlan, ExportCommandError>
where
    Discover: FnOnce(&Path) -> Result<FfmpegPaths, LocateError>,
    Probe: FnMut(&Path, &Path, &AtomicBool) -> Result<MediaProbe, ProbeError>,
    FirstPacket:
        FnMut(&Path, &Path, u32, &AtomicBool) -> Result<Option<FirstAudioPacket>, ProbeError>,
    RateAt: FnMut(&Path, &Path, u64, u32, &AtomicBool) -> Result<Option<u32>, ProbeError>,
    Gaps: FnMut(&Path, &Path, &AudioGapRead<'_>, &AtomicBool) -> Result<AudioFrames, ProbeError>,
{
    let PlanPreparation {
        scope,
        destination,
        reads_pictures,
        copy_audio,
        app_data_directory,
        cache_directory,
        cancel,
        preview_windows,
        stage,
    } = preparation;
    // Read the same way `ExportSlot::is_canceled` reads it, so the ordering pairs with
    // `ExportRegistry::cancel`'s store.
    let canceled = || cancel.load(std::sync::atomic::Ordering::SeqCst);

    let (resolved, executables) =
        resolve_and_discover(scope, app_data_directory, cancel, stage, discover)?;

    // ADR 055: the work directory, before the first source, whose FLV heads it receives. The
    // sweep first removes what earlier exports left. The guard removes the directory when it
    // drops, so a `?` below, a panic, and an abandoned preparation all remove it.
    stage.enter(PreparationStage::WorkDirectory);
    let work_parent = app_cache::work_directory(cache_directory);
    remove_stale_work_directories(&work_parent, EXPORT_WORK_DIRECTORY);
    let work = WorkDirectory::create(&work_parent, EXPORT_WORK_DIRECTORY).map_err(|error| {
        ExportCommandError::with_detail(
            ExportErrorCode::WorkDirectoryUnavailable,
            error.to_string(),
        )
    })?;

    // The bounded steps run once for each source, in the order of its first piece (ADR 053), in
    // four passes. The first pass checks the revision, re-probes, and corrects the audio of each
    // source. The inputs of the export come next: they need the time base of each source from its
    // re-probe, and the second and the third pass need them. The second one locates the FLV input
    // of each source, with one slice for each input. The third one reads the gaps and the formats
    // of the audio of each source, near its inputs (ADR 055, ADR 098). The fourth one reads where
    // the picture format of each source changes (ADR 101). `run_export_job` multiplies
    // the time limit of preparation by the number of sources (ADR 050).
    let mut probed = probe_sources(
        scope,
        &resolved,
        &executables.ffprobe,
        cancel,
        stage,
        probe,
        first_audio_packet,
        audio_sample_rate_at,
    )?;

    // ADR 055: the inputs of every process, from the pieces and the time base of each source. The
    // request passed the count of runs (`resolve_request`), so this does not refuse it. The graphs,
    // the commands and the FLV step below all read this one assignment.
    let time_bases: Vec<Rational> = probed
        .probes
        .iter()
        .map(|probe| probe.video_time_base)
        .collect();
    let inputs = assign_inputs(&resolved.pieces, &time_bases).map_err(ExportCommandError::new)?;

    let source_inputs: Vec<Vec<Vec<SegmentBoundary>>> = (0..resolved.sources.len())
        .map(|index| pieces_of_inputs(&inputs, &resolved.pieces, index))
        .collect();

    // ADR 112: from here on, the path and the probe of a copied source are those of its copy.
    let copies = match copy_audio {
        Some(copy) => copy_audio_of_sources(
            copy,
            &executables,
            &resolved,
            &source_inputs,
            &mut probed,
            &work,
            cancel,
            stage,
        )?,
        None => Vec::new(),
    };
    let is_copied = |source: &Path| copies.iter().any(|copied| copied.copy == source);

    let writes_pictures = reads_pictures && scope.streams.writes_video();
    // The first read that needs the answer asks for it, and all later ones take it.
    let answer = std::cell::OnceCell::new();
    let crops_on_the_left =
        || *answer.get_or_init(|| new_graph::crops_on_the_left(&executables.ffmpeg, cancel));

    // The second pass.
    let mut flv_inputs: Vec<Option<LocatedFlvInput>> = Vec::with_capacity(resolved.sources.len());
    // ADR 098: the earliest slice of each source has the index of the source as the number of its
    // head. The other heads of the export take the numbers behind those.
    let mut next_head = resolved.sources.len();
    for (index, (source, source_probe)) in probed.paths.iter().zip(&probed.probes).enumerate() {
        // After the reads of the first pass or the FLV input of the source before, which can each
        // spend tens of seconds.
        if canceled() {
            return Err(ExportCommandError::new(ExportErrorCode::Canceled));
        }
        // The copy of an FLV holds no keyframe, and none of its inputs needs a seek (ADR 112).
        if is_copied(source) {
            flv_inputs.push(None);
            continue;
        }
        // ADR 046: an FLV source opens each input as a head and a slice from a keyframe, so the
        // reads of the export, the read of the audio gaps included, do not read it from its start.
        // The heads go into the work directory. The one of the earliest slice is `h<index>.flv`,
        // where `index` is the index of the source in the order of its first piece, which is its
        // index in the plan (ADR 055).
        stage.enter_for(PreparationStage::FlvInput, Some(index));
        let flv_input = flv_input_for(
            &executables.ffprobe,
            source,
            source_probe,
            &source_inputs[index],
            scope.streams,
            FlvPlace {
                cache_directory,
                work_directory: &work,
                source_index: index,
                next_head,
                expected: resolved.sources[index]
                    .expected_revision
                    .map(|revision| (revision.size, revision.mtime)),
                // A video export takes a changed file as it is now, as before (ADR 058).
                strict_revision: false,
                scan_clock: Some(stage),
                fits_pictures: writes_pictures,
                proves_heads: false,
                crops_on_the_left: &crops_on_the_left,
            },
            preview_windows,
            cancel,
        )?;
        next_head += flv_input
            .as_ref()
            .map_or(0, |flv| flv.input.further_heads());
        flv_inputs.push(flv_input);
    }

    // ADR 097: the ranges of all sources, before the first read. The total of the check of the
    // audio comes from the ranges that the reads get, and it does not change after this.
    let gap_ranges: Vec<Option<GapRanges>> = probed
        .probes
        .iter()
        .zip(&source_inputs)
        .zip(&flv_inputs)
        .map(|((probe, inputs), flv)| gap_ranges(probe, inputs, flv.is_some(), scope.streams))
        .collect();
    let check = AudioCheck::new(
        gap_ranges
            .iter()
            .map(|ranges| ranges.as_ref().map(GapRanges::checked)),
    );
    stage.start_check(Arc::clone(&check));

    // The third pass. The search for the slices of an FLV source reports no progress, so none runs
    // between two of these reads (ADR 097).
    let mut frames: Vec<AudioFrames> = Vec::with_capacity(resolved.sources.len());
    for (index, (source, ranges)) in probed.paths.iter().zip(&gap_ranges).enumerate() {
        // After the FLV input of the last source or the read of the source before.
        if canceled() {
            return Err(ExportCommandError::new(ExportErrorCode::Canceled));
        }
        stage.enter_for(PreparationStage::AudioReads, Some(index));
        frames.push(match ranges {
            Some(ranges) => read_audio_gaps(
                GapReadRequest {
                    ffprobe: &executables.ffprobe,
                    source,
                    ranges,
                    flv: flv_inputs[index]
                        .as_ref()
                        .map(|flv| (&flv.input, work.path())),
                    cancel,
                    stage,
                    check: &check.source(index),
                },
                file_size,
                &mut audio_gaps,
            )?,
            None => AudioFrames::default(),
        });
    }
    // After the reads of the audio, which can each spend tens of seconds. A cancel that arrives as
    // the last one ends must not reach the plan, which can refuse what these reads found with a
    // code of its own, such as `sourceHasNoAudio`.
    if canceled() {
        return Err(ExportCommandError::new(ExportErrorCode::Canceled));
    }

    // The fourth pass. It comes behind the reads of the audio, because those read a part of the same
    // bytes and show their progress (ADR 097). The pictures of the slices of an FLV are known since
    // the second pass, because they decide whether the source keeps its slices.
    let mut pictures: Vec<Pictures> = Vec::with_capacity(resolved.sources.len());
    if writes_pictures {
        for (index, (source, probe)) in probed.paths.iter().zip(&probed.probes).enumerate() {
            stage.enter_for(PreparationStage::PictureReads, Some(index));
            pictures.push(match &mut flv_inputs[index] {
                Some(flv) => std::mem::take(&mut flv.pictures),
                None => read_pictures(
                    PictureReadRequest {
                        executables: &executables,
                        source,
                        probe,
                        inputs: &source_inputs[index],
                        for_frame: false,
                        crops_on_the_left: &crops_on_the_left,
                        cancel,
                        stage,
                    },
                    file_size,
                )?,
            });
        }
        // A cancel that arrives as the last read ends must not reach the plan either.
        if canceled() {
            return Err(ExportCommandError::new(ExportErrorCode::Canceled));
        }
    }

    // ADR 105: the plan gets only the formats. So a change of the colors gives no canvas and no fit step.
    let lists = pictures.into_iter();
    let (pictures, colors): (Vec<_>, Vec<_>) =
        lists.map(|found| (found.formats, found.colors)).unzip();
    let across_colors = inputs_across_colors(&inputs, &resolved.pieces, &colors);

    let flv_inputs: Vec<Option<FlvInput>> = flv_inputs
        .into_iter()
        .map(|located| located.map(|located| located.input))
        .collect();
    let plan_sources = probed.plan_sources(&frames, &flv_inputs, &pictures);

    // Obligation 1: planning runs before the reservation. A destination that is a directory
    // reserves successfully and fails only at the rename, after the whole encode.
    let mut plan = plan_request(scope, destination, &resolved, &plan_sources, stage)?;
    for (index, flv_input) in flv_inputs.into_iter().enumerate() {
        plan.sources[index].flv_input = flv_input;
    }
    // Behind the FLV inputs, because the start of an input can be the one of its slice.
    let format_changes = format_changes_in_inputs(&plan, &inputs, &plan_sources);
    Ok(PreparedPlan {
        plan,
        inputs,
        format_changes,
        across_colors,
        probes: probed.probes,
        executables,
        copies,
        work,
    })
}

/// Copy the audio of each source that allows it into `work` (ADR 112), and put the path and the probe of
/// the copy in the place of those of the source in `probed`. The answer names the copied sources.
///
/// A source without a copy keeps its place in `probed`, and the job reads it as each other job does. So a
/// copy that fails never fails the job, and the reason goes to the log. A cancel ends the job as canceled.
///
/// The clock of `stage` runs during a copy, so the limit of preparation does not count it. The copy has the
/// time of a read of the audio gaps ([`LongReadClock::limit`]), and that time starts again each time the
/// copy gets further.
///
/// The later steps write their files into `work` too. A file of [`WORK_RESERVE_BYTES`] keeps their space while
/// the copies run, so copies that fill the disk do not fail these steps.
#[allow(clippy::too_many_arguments)]
fn copy_audio_of_sources(
    copy: &AudioCopier<'_>,
    executables: &FfmpegPaths,
    resolved: &ResolvedRequest<'_>,
    source_inputs: &[Vec<Vec<SegmentBoundary>>],
    probed: &mut ProbedSources,
    work: &WorkDirectory,
    cancel: &AtomicBool,
    stage: &PreparationStageCell,
) -> Result<Vec<CopiedSource>, ExportCommandError> {
    let canceled = || cancel.load(Ordering::SeqCst);
    let mut copies = Vec::new();
    let mut has_reserve = false;
    for (index, wire) in resolved.sources.iter().enumerate() {
        let (source, probe) = (&probed.paths[index], &probed.probes[index]);
        if !audio_copy::can_copy(probe) || copy_needs_a_seek(probe, &source_inputs[index]) {
            continue;
        }
        // The plan refuses such a path, and it does not see the path of a copied source.
        if !source_path_is_valid(source) {
            continue;
        }
        if canceled() {
            return Err(ExportCommandError::new(ExportErrorCode::Canceled));
        }
        stage.enter_for(PreparationStage::AudioCopy, Some(index));
        if !has_reserve {
            if let Err(error) = work.write(WORK_RESERVE_FILE, &vec![1; WORK_RESERVE_BYTES]) {
                eprintln!(
                    "speech: the work directory has no space for a copy of the audio: {error}"
                );
                break;
            }
            has_reserve = true;
        }
        let size_now = file_size(source);
        let time_limit = stage.long_reads().most();
        let started = Instant::now();
        let running = stage.start_audio_copy(size_now, probe);
        let answer = copy(&CopyRequest {
            ffmpeg: &executables.ffmpeg,
            ffprobe: &executables.ffprobe,
            source,
            probe,
            size: wire.expected_revision.map(|revision| revision.size),
            target: &work.file_path(&format!("audio-{index}")),
            idle_limit: running.limit,
            time_limit,
            started,
            cancel,
            reached: &|reached| running.reached(reached),
        });
        drop(running);
        match answer {
            _ if canceled() => return Err(ExportCommandError::new(ExportErrorCode::Canceled)),
            Err(CopyFailure::Canceled) => {
                return Err(ExportCommandError::new(ExportErrorCode::Canceled))
            }
            Err(CopyFailure::Refused(reason)) => eprintln!(
                "speech: the audio of a source has no copy, so the source is read again: {reason}"
            ),
            Ok(copied) => {
                // The probe of a copy always has the audio that `copy_audio` checked.
                let Some(copy_stream) = copied.probe.audio.as_ref().map(|audio| audio.index) else {
                    continue;
                };
                probed.paths[index].clone_from(&copied.path);
                copies.push(CopiedSource {
                    path: wire.path.clone(),
                    expected_revision: wire.expected_revision,
                    probe: std::mem::replace(&mut probed.probes[index], copied.probe),
                    copy: copied.path,
                    copy_stream,
                });
            }
        }
    }
    // Also after a write that failed, because it can leave a part of the file.
    let _ = std::fs::remove_file(work.file_path(WORK_RESERVE_FILE));
    Ok(copies)
}

/// The file in the work directory that keeps space for the later steps ([`copy_audio_of_sources`]).
const WORK_RESERVE_FILE: &str = "reserve";
/// The size of [`WORK_RESERVE_FILE`]. The filter graphs are much smaller.
const WORK_RESERVE_BYTES: usize = 1024 * 1024;

/// True when the copy of the audio of an FLV would open an input with a seek (ADR 112). FFmpeg reads such a
/// copy up to the seek point and loses each configuration in front of it. The slice of the source itself has
/// a head with the right configuration (ADR 098). `inputs` holds the pieces of each input of the source.
///
/// The copy never starts before its source, so an input that needs no seek in the source needs none there.
fn copy_needs_a_seek(probe: &MediaProbe, inputs: &[Vec<SegmentBoundary>]) -> bool {
    if !probe.format_names.iter().any(|name| name == "flv") {
        return false;
    }
    let container_start = probe.format_start_time.or(Rational::new(0, 1));
    !inputs.iter().flatten().all(|piece| {
        pts_seconds(piece.in_pts, probe.video_time_base)
            .zip(container_start)
            .and_then(|(start, container_start)| input_seek_seconds(start, container_start))
            == Some(None)
    })
}

/// The first steps of preparation, before any step writes: the check of the request
/// ([`resolve_request`]) and the discovery of ffmpeg. [`prepare_plan_with`] and
/// [`prepare_timing_with`] share them.
fn resolve_and_discover<'a, Discover>(
    scope: PlanScope<'a>,
    app_data_directory: &Path,
    cancel: &AtomicBool,
    stage: &PreparationStageCell,
    discover: Discover,
) -> Result<(ResolvedRequest<'a>, FfmpegPaths), ExportCommandError>
where
    Discover: FnOnce(&Path) -> Result<FfmpegPaths, LocateError>,
{
    let canceled = || cancel.load(std::sync::atomic::Ordering::SeqCst);

    // Before the first step, which already reaches outside the process: `discover` walks `PATH`
    // and inspects each candidate, and an entry on a share that has stopped answering holds
    // that inspection for as long as the operating system lets it. `run_export_job_with` does
    // not start preparation for a run that was canceled already, and copies the cancel flag of
    // the run into the stop flag. This read covers a direct caller and a stop that came between
    // the spawn of the helper and its first step.
    if canceled() {
        return Err(ExportCommandError::new(ExportErrorCode::Canceled));
    }

    // The sources and the pieces, checked before any step reaches outside the process: a request
    // that does not hold together is a fault of the frontend, and no read can change that.
    let resolved = resolve_request(scope)?;

    stage.enter(PreparationStage::Discovery);
    let executables = discover(app_data_directory)
        .map_err(|_| ExportCommandError::new(ExportErrorCode::FfmpegPairMissing))?;

    // Discovery can block on a share for many seconds (ADR 050). An abandoned helper must stop at
    // its next check, so it neither sweeps nor creates a directory after a Stop.
    if canceled() {
        return Err(ExportCommandError::new(ExportErrorCode::Canceled));
    }
    Ok((resolved, executables))
}

/// What the first pass over the sources gives ([`probe_sources`]): the path and the corrected
/// probe of each source, in the order of its first piece.
struct ProbedSources {
    paths: Vec<PathBuf>,
    probes: Vec<MediaProbe>,
}

impl ProbedSources {
    /// The sources of the plan, each with its audio frames of `frames`, which has one entry for
    /// each source in the same order. `flv_inputs` and `pictures` are in that order too. The first
    /// one can be empty for a caller that found no FLV input, which then copies no audio either. The
    /// second one can be empty for a caller that read no pictures.
    fn plan_sources<'a>(
        &'a self,
        frames: &'a [AudioFrames],
        flv_inputs: &[Option<FlvInput>],
        pictures: &'a [Vec<PictureRun>],
    ) -> Vec<PlanSource<'a>> {
        self.paths
            .iter()
            .zip(&self.probes)
            .zip(frames)
            .enumerate()
            .map(|(index, ((path, probe), audio_frames))| PlanSource {
                path,
                probe,
                audio_frames,
                other_audio_config: matches!(
                    flv_inputs.get(index),
                    Some(Some(flv)) if flv.other_audio_config()
                ),
                pictures: pictures.get(index).map_or(&[], Vec::as_slice),
            })
            .collect()
    }
}

/// The first pass of preparation over the sources of `resolved`, in the order of their first
/// piece: the revision check, the re-probe, the check of the kind (ADR 109), the audio stream that
/// the user chose (ADR 070), and the two reads of [`correct_audio_probe`]. [`prepare_plan_with`] and
/// [`prepare_timing_with`] share it.
fn probe_sources<Probe, FirstPacket, RateAt>(
    scope: PlanScope<'_>,
    resolved: &ResolvedRequest<'_>,
    ffprobe: &Path,
    cancel: &AtomicBool,
    stage: &PreparationStageCell,
    mut probe: Probe,
    mut first_audio_packet: FirstPacket,
    mut audio_sample_rate_at: RateAt,
) -> Result<ProbedSources, ExportCommandError>
where
    Probe: FnMut(&Path, &Path, &AtomicBool) -> Result<MediaProbe, ProbeError>,
    FirstPacket:
        FnMut(&Path, &Path, u32, &AtomicBool) -> Result<Option<FirstAudioPacket>, ProbeError>,
    RateAt: FnMut(&Path, &Path, u64, u32, &AtomicBool) -> Result<Option<u32>, ProbeError>,
{
    let canceled = || cancel.load(std::sync::atomic::Ordering::SeqCst);
    let mut paths: Vec<PathBuf> = Vec::with_capacity(resolved.sources.len());
    let mut probes: Vec<MediaProbe> = Vec::with_capacity(resolved.sources.len());
    for (index, wire) in resolved.sources.iter().enumerate() {
        let source = PathBuf::from(&wire.path);

        // Before the re-probe, the first of the steps here that can spend tens of seconds.
        if canceled() {
            return Err(ExportCommandError::new(ExportErrorCode::Canceled));
        }
        stage.enter_for(PreparationStage::RevisionCheck, Some(index));
        // A cancel that arrives during the read of the revision wins over a mismatch.
        check_source_revision(wire).map_err(|error| {
            if canceled() {
                ExportCommandError::new(ExportErrorCode::Canceled)
            } else {
                error
            }
        })?;
        // After the read of the revision, which can block on a share. A helper that the watchdog
        // abandoned during that read must not start ffprobe when the read returns.
        if canceled() {
            return Err(ExportCommandError::new(ExportErrorCode::Canceled));
        }
        // The re-probe stops on the flag, so a cancel does not wait for `PROBE_TIMEOUT` on a
        // share that stopped answering.
        stage.enter(PreparationStage::ReProbe);
        let mut source_probe = probe(ffprobe, &source, cancel).map_err(|error| match error {
            ProbeError::Canceled => ExportCommandError::new(ExportErrorCode::Canceled),
            other => map_reprobe_error(other),
        })?;
        // ADR 109: the pieces count the ticks of the video, or of the audio of an audio source. So a
        // file of the other kind gives them another meaning, also after "Export anyway".
        if source_probe.audio_only != wire.audio_only {
            let now = if source_probe.audio_only {
                "the file has no video any more"
            } else {
                "the file has a video now"
            };
            return Err(ExportCommandError::with_detail(
                ExportErrorCode::SourceKindChanged,
                format!("{}: {now}", wire.id),
            ));
        }
        // ADR 070: the stream that the user chose replaces the preferred one before any read of
        // the audio, so each later step reads it. A request that writes no audio reads no stream,
        // so it does not check the one that it names.
        if scope.streams.writes_audio() {
            take_requested_audio_stream(&mut source_probe, wire)?;
        }
        let rate_readable = rate_readable_from_packets(&source_probe.format_names);
        if let Some(audio) = source_probe.audio.as_mut().filter(|audio| {
            scope.streams.writes_audio() && (audio.sample_rate.is_some() || rate_readable)
        }) {
            stage.enter(PreparationStage::AudioReads);
            correct_audio_probe(
                ffprobe,
                &source,
                audio,
                cancel,
                &mut first_audio_packet,
                &mut audio_sample_rate_at,
            )?;
        }
        paths.push(source);
        probes.push(source_probe);
    }
    Ok(ProbedSources { paths, probes })
}

/// The plan of the request in `scope`, from its checked pieces and its probed sources.
/// [`prepare_plan_with`] and [`prepare_timing_with`] share it. The preset is the preset of the
/// request, which the command checked. The settings file is not read here, so an edit of the preset
/// after the command accepted the request changes nothing.
fn plan_request(
    scope: PlanScope<'_>,
    destination: Option<&Path>,
    resolved: &ResolvedRequest<'_>,
    sources: &[PlanSource<'_>],
    stage: &PreparationStageCell,
) -> Result<ExportPlan, ExportCommandError> {
    stage.enter_for(PreparationStage::Plan, None);
    build_plan(
        &PlanRequest {
            sources,
            destination,
            segments: &resolved.pieces,
            preset: scope.preset,
            streams: scope.streams,
            audio_mode: scope.audio_mode,
            audio_gain_tenths_db: scope.adjusted_audio_gain_tenths_db,
        },
        inspect_path,
    )
    .map_err(ExportCommandError::new)
}

/// The plain data [`prepare_timing_with`] needs. The fields mean what the fields of
/// [`PrepareRequest`] with the same names mean.
#[derive(Clone, Copy)]
pub(super) struct TimingPreparation<'a> {
    /// The fields of the request that decide the plan. The scope asks for an encode of the audio
    /// ([`ExportAudioMode::Encode`]): the decision on a copy reads the frames that this
    /// preparation does not read.
    pub(super) scope: PlanScope<'a>,
    pub(super) app_data_directory: &'a Path,
    pub(super) cancel: &'a AtomicBool,
    pub(super) stage: &'a PreparationStageCell,
}

/// Prepare the plan of a request for the timing of its pieces alone (ADR 091): their ticks, their
/// frame counts, and the output rates.
///
/// This runs three functions of [`prepare_plan_with`], with no destination:
/// [`resolve_and_discover`], [`probe_sources`] and [`plan_request`]. It leaves out the assignment of
/// the inputs (ADR 055), the FLV input of each source (ADR 046), and the ranges and the read of the
/// audio gaps ([`read_audio_gaps`]). None of them changes the timing. The inputs and the FLV inputs
/// are for the commands, and [`build_plan`] reads the gaps only for the cuts of the audio and their
/// limit (its check 15) and for the decision on a copy of the audio. Without these steps, nothing
/// needs a work directory, so this creates none, and it writes no file. The read of the gaps is also
/// the slow part of preparation: it decodes the audio of every piece.
///
/// So this gives the plan that [`prepare_plan_with`] gives for the same scope, with two
/// differences:
///
/// - No source has its FLV input, so no graph and no command may be built from this plan.
/// - The plan knows only the start of each audio stream, from the first pass. So it cuts only the
///   silence before the first sample of a stream (ADR 096), and it cannot give `audioGapTooLong`,
///   which [`prepare_plan_with`] can give for the same scope.
///
/// [`prepare_plan_with`] states the injected functions and the stop flag `cancel`. The caller
/// bounds the steps that have no time limit ([`prepare_on_helper`]).
pub(super) fn prepare_timing_with<Discover, Probe, FirstPacket, RateAt>(
    preparation: TimingPreparation<'_>,
    discover: Discover,
    probe: Probe,
    first_audio_packet: FirstPacket,
    audio_sample_rate_at: RateAt,
) -> Result<ExportPlan, ExportCommandError>
where
    Discover: FnOnce(&Path) -> Result<FfmpegPaths, LocateError>,
    Probe: FnMut(&Path, &Path, &AtomicBool) -> Result<MediaProbe, ProbeError>,
    FirstPacket:
        FnMut(&Path, &Path, u32, &AtomicBool) -> Result<Option<FirstAudioPacket>, ProbeError>,
    RateAt: FnMut(&Path, &Path, u64, u32, &AtomicBool) -> Result<Option<u32>, ProbeError>,
{
    let TimingPreparation {
        scope,
        app_data_directory,
        cancel,
        stage,
    } = preparation;
    debug_assert_eq!(scope.audio_mode, ExportAudioMode::Encode);
    let (resolved, executables) =
        resolve_and_discover(scope, app_data_directory, cancel, stage, discover)?;
    let probed = probe_sources(
        scope,
        &resolved,
        &executables.ffprobe,
        cancel,
        stage,
        probe,
        first_audio_packet,
        audio_sample_rate_at,
    )?;
    // After the reads of the audio, as in `prepare_plan_with`.
    if cancel.load(Ordering::SeqCst) {
        return Err(ExportCommandError::new(ExportErrorCode::Canceled));
    }
    let frames = vec![AudioFrames::default(); probed.paths.len()];
    let sources = probed.plan_sources(&frames, &[], &[]);
    plan_request(scope, None, &resolved, &sources, stage)
}

/// The plain data [`settle_front_graphs`] needs, grouped for the reason of [`PrepareRequest`].
#[derive(Clone, Copy)]
pub(super) struct FrontGraphStep<'a> {
    pub(super) probe: &'a FrontGraphProbe<'a>,
    pub(super) ffmpeg: &'a Path,
    /// The option that reads a graph file, from the option probe of ADR 055.
    pub(super) option: GraphFileOption,
    pub(super) work: &'a WorkDirectory,
    pub(super) inputs: &'a InputAssignment,
    /// [`PreparedPlan::format_changes`].
    pub(super) format_changes: bool,
    pub(super) cancel: &'a AtomicBool,
}

/// Prepare the graphs in front of the audio inputs of a job (ADR 098), before its commands are
/// built.
///
/// A plan that needs no such graph and no option against calculated times stays as it is, and no
/// process runs. For each other plan, the probe asks `ffmpeg` whether it can run them:
///
/// - It can: this writes each graph into its file in the work directory.
/// - It cannot, and FFmpeg would read a change of the format after it wrote audio: the job fails
///   with `audioFormatChangeUnsupported`, because its audio would be wrong.
/// - It cannot, and there is no such change: the plan loses the graphs and the option
///   ([`ExportPlan::leave_out_front_graphs`]), and the job runs without them. The cuts of the plan
///   stay, because their places change no sample.
pub(super) fn settle_front_graphs(
    step: FrontGraphStep<'_>,
    plan: &mut ExportPlan,
) -> Result<(), ExportCommandError> {
    if !plan.needs_front_graphs() {
        return Ok(());
    }
    let answer = (step.probe)(step.ffmpeg, step.option, step.work, step.cancel);
    let detail = match answer.map_err(probe_failure)? {
        FrontGraphSupport::Supported => {
            for (name, graph) in front_graphs(plan, step.inputs) {
                write_graph(step.work, &name, &graph)?;
            }
            return Ok(());
        }
        FrontGraphSupport::Unsupported(detail) => detail,
    };
    if step.format_changes {
        return Err(probe_failure(GraphFileProbeError {
            code: ExportErrorCode::AudioFormatChangeUnsupported,
            detail,
        }));
    }
    plan.leave_out_front_graphs();
    Ok(())
}

/// Ask `ffmpeg` whether it would wait for ever at silence that `concat` keeps, when the plan has a piece
/// with such silence ([`ExportPlan::kept_silence_waits`], ADR 102). The encoder of an `ffmpeg` without the
/// fault keeps its command and its graph.
fn settle_kept_silence(
    fault: &FaultProbe<'_>,
    ffmpeg: &Path,
    work: &WorkDirectory,
    cancel: &AtomicBool,
    plan: &mut ExportPlan,
) -> Result<(), ExportCommandError> {
    if waits_for_a_frame(plan) {
        let found = fault(Fault::KeptSilence, ffmpeg, work, cancel);
        plan.kept_silence_waits = found.map_err(probe_failure)?;
    }
    Ok(())
}

/// The plain data [`settle_new_graphs`] needs, grouped for the reason of [`PrepareRequest`].
#[derive(Clone, Copy)]
struct NewGraphStep<'a> {
    fault: &'a FaultProbe<'a>,
    ffmpeg: &'a Path,
    work: &'a WorkDirectory,
    inputs: &'a InputAssignment,
    probes: &'a [MediaProbe],
    cancel: &'a AtomicBool,
    /// The cell whose clock times the read.
    stage: &'a PreparationStageCell,
}

/// Prepare the encoder for an `ffmpeg` that would never end when it builds its graph again behind the
/// end of an input (ADR 102). An export with one input, or with an `ffmpeg` that has no such fault,
/// stays as it is.
///
/// An input can meet the fault when another input can end in front of its change
/// ([`inputs_behind_ended_inputs`], [`pictures_in_front`]). For each of these, this asks
/// `ffmpeg` whether it builds a new graph there:
///
/// - It builds none: the input stays as it is.
/// - The other inputs that can end in front of the change end with their files ([`end_at_the_out`]): the
///   input stays as it is too, because FFmpeg remembers these ends.
/// - The size of the pictures stays: the encoder keeps its graph at a change in this input.
/// - The size changes, or FFmpeg turns the pictures of the source: the encoder cannot keep its graph. A
///   kept graph would stretch pictures of another size, and it would turn a picture in another pixel
///   format as one in the first format. The job fails with `pictureFormatChangeUnsupported` when the
///   export can wait for ever ([`must_not_start`]). If not, the input stays as it is. ADR 101 mostly
///   knows a change of the size, and the source then keeps the graph already.
///
/// Each read has a time limit of its own ([`ask_about_inputs`]).
fn settle_new_graphs(
    step: NewGraphStep<'_>,
    plan: &mut ExportPlan,
) -> Result<(), ExportCommandError> {
    let inputs = step.inputs;
    let each_fits =
        |source: usize| matches!(plan.sources[source].fit, Some(SourceFit::EachPicture(_)));
    let mut asked: Vec<_> = (0..inputs.inputs().len()).collect();
    asked.retain(|&number| !each_fits(inputs.inputs()[number].source));
    if plan.video.is_none() || inputs.inputs().len() < 2 || asked.is_empty() {
        return Ok(());
    }
    let found = (step.fault)(Fault::EndedInput, step.ffmpeg, step.work, step.cancel);
    if !found.map_err(probe_failure)? {
        return Ok(());
    }
    let mut numbers = inputs_behind_ended_inputs(inputs, &vec![true; inputs.inputs().len()]);
    numbers.retain(|number| asked.contains(number));
    let (mut ends, mut pictures) = (None, None);
    // The other inputs come behind the first piece, and one with few pictures can still end in front of a
    // change in the input of that piece.
    if asked.contains(&0) && !numbers.contains(&0) {
        let found = asked_once(&mut pictures, step, plan, pictures_in_front)?;
        if found[1..].iter().any(|&count| count < PICTURES_AHEAD) {
            numbers.push(0);
        }
    }
    for source in 0..plan.sources.len() {
        let mut numbers = numbers.clone();
        numbers.retain(|&number| inputs.inputs()[number].source == source);
        if numbers.is_empty() {
            continue;
        }
        let ask = |question: NewGraphQuestion<'_>| new_graphs_in(question, &numbers);
        let answers = ask_about_inputs(step, plan, source, ask)?;
        for (&number, answer) in numbers.iter().zip(answers) {
            let is_late = match answer {
                NewGraph::No => continue,
                NewGraph::SameSize { is_late } | NewGraph::OtherSize { is_late } => is_late,
            };
            let can_keep = matches!(answer, NewGraph::SameSize { .. })
                && !step.probes[source].has_display_matrix;
            // An end without an answer can get the option, because the export ends well with it. But it
            // gives no error, because the export can also end well without the option.
            let ends = asked_once(&mut ends, step, plan, end_at_the_out)?;
            let ends: Vec<_> = ends.iter().map(|end| end.unwrap_or(can_keep)).collect();
            if !inputs_behind_ended_inputs(inputs, &ends).contains(&number) {
                let pictures = asked_once(&mut pictures, step, plan, pictures_in_front)?;
                let can_end = |at: usize| ends[at] && pictures[at] < PICTURES_AHEAD;
                if !(0..ends.len()).any(|at| at != number && can_end(at)) {
                    continue;
                }
            }
            if can_keep {
                for &piece in &inputs.inputs()[number].pieces {
                    plan.segments[piece].keeps_graph = true;
                }
                continue;
            }
            let pictures = asked_once(&mut pictures, step, plan, pictures_in_front)?;
            if must_not_start(is_late, number, &ends, pictures, inputs, plan) {
                eprintln!(
                    "export: the input {number} changes, and this ffmpeg can wait for ever at that"
                );
                let code = ExportErrorCode::PictureFormatChangeUnsupported;
                return Err(ExportCommandError::new(code));
            }
            eprintln!("export: the input {number} changes, and this ffmpeg can lose its pictures");
        }
    }
    step.stage.enter_for(PreparationStage::GraphFile, None);
    Ok(())
}

/// The inputs of `inputs`, by their number, with a piece of `pieces` across a change of the colors
/// ([`colors_change_inside`], ADR 105). `colors` has the parts of each source.
fn inputs_across_colors(
    inputs: &InputAssignment,
    pieces: &[SegmentBoundary],
    colors: &[Vec<ColorRun>],
) -> BTreeSet<usize> {
    let is_across = |piece: usize| {
        let SegmentBoundary {
            source,
            in_pts,
            out_pts,
        } = pieces[piece];
        let runs = colors.get(source);
        runs.is_some_and(|runs| colors_change_inside(runs, in_pts, out_pts))
    };
    let across = (0..pieces.len()).filter(|&piece| is_across(piece));
    across.map(|piece| inputs.input_of(piece)).collect()
}

/// Let the encoder keep its graph in each of the inputs `across`, which have a piece across a change of
/// the colors (ADR 105). Without that, FFmpeg builds a new graph at the change, and the piece loses its
/// pictures. The size of the pictures stays there, or the source keeps its graph already (ADR 101).
///
/// The plan stays as it is with an `ffmpeg` that is not known to convert each picture right
/// ([`keeps_the_colors`]). It also stays for a source with a display matrix: FFmpeg puts a filter that turns
/// the pictures in front of the chain, and this one takes the pixel format of the first picture alone.
///
/// `is_known` asks the `ffmpeg` for its version. An export without such an input does not call it, so no
/// process starts for it.
fn settle_changed_colors(
    across: &BTreeSet<usize>,
    inputs: &InputAssignment,
    probes: &[MediaProbe],
    is_known: impl FnOnce() -> bool,
    plan: &mut ExportPlan,
) {
    let across = across.iter().map(|&number| &inputs.inputs()[number]);
    let across: Vec<_> = across
        .filter(|input| !probes[input.source].has_display_matrix)
        .collect();
    if across.is_empty() || !is_known() {
        return;
    }
    for &piece in across.iter().flat_map(|input| &input.pieces) {
        plan.segments[piece].keeps_graph = true;
    }
}

/// Whether an `ffmpeg` with the fault can wait for ever when it builds a new graph in the input `number`
/// (ADR 102 measurements 15, 16 and 18). `ends` tells which inputs end at their Out point, and `pictures`
/// is the answer of [`pictures_in_front`] for each input.
///
/// An input that ended in front of the change gives nothing to the new graph, and FFmpeg waits for its
/// end as long as another input has a piece behind it. That one can also have few pictures, because
/// FFmpeg can still need them. These inputs can end in front of the change:
///
/// - With `is_late`, FFmpeg reads the change when it makes the output. So each input that ends at its Out
///   point ended before, when all its pieces are in front of the input with the change.
/// - FFmpeg reads the start of each input before it makes the output. So an input that ends at its Out
///   point and has less than [`PICTURES_OF_A_SHORT_INPUT`] pictures can end before each change.
///
/// Without a piece behind the ended input, FFmpeg ends by itself. The planned pictures of that input can
/// be lost, and the check of the finished file counts them.
fn must_not_start(
    is_late: bool,
    number: usize,
    ends: &[bool],
    pictures: &[u32],
    inputs: &InputAssignment,
    plan: &ExportPlan,
) -> bool {
    let first = inputs.inputs()[number].pieces.first();
    let mut others = inputs.inputs().iter().zip(ends);
    if is_late && others.any(|(input, &ends)| ends && input.pieces.last() < first) {
        return true;
    }
    let mut ended = None;
    for piece in 0..plan.segments.len() {
        let input = inputs.input_of(piece);
        if ended.is_some_and(|one| one != input) {
            return true;
        }
        if input != number && ends[input] && pictures[input] < PICTURES_OF_A_SHORT_INPUT {
            ended = Some(input);
        }
    }
    false
}

/// The answer of `ask` for each input ([`of_each_input`]), which only the first call asks for.
fn asked_once<'a, T: Copy + Default>(
    known: &'a mut Option<Vec<T>>,
    step: NewGraphStep<'_>,
    plan: &ExportPlan,
    ask: fn(NewGraphQuestion<'_>, &[usize]) -> Vec<T>,
) -> Result<&'a [T], ExportCommandError> {
    if known.is_none() {
        *known = Some(of_each_input(step, plan, ask)?);
    }
    Ok(known.as_deref().unwrap_or_default())
}

/// The answer of `ask` for each input ([`pictures_in_front`], [`end_at_the_out`]).
fn of_each_input<T: Copy + Default>(
    step: NewGraphStep<'_>,
    plan: &ExportPlan,
    ask: fn(NewGraphQuestion<'_>, &[usize]) -> Vec<T>,
) -> Result<Vec<T>, ExportCommandError> {
    let inputs = step.inputs.inputs();
    let mut all = vec![T::default(); inputs.len()];
    for source in 0..plan.sources.len() {
        let mut numbers: Vec<_> = (0..inputs.len()).collect();
        numbers.retain(|&number| inputs[number].source == source);
        let ask = |question: NewGraphQuestion<'_>| ask(question, &numbers);
        let answers = ask_about_inputs(step, plan, source, ask)?;
        for (&number, answer) in numbers.iter().zip(answers) {
            all[number] = answer;
        }
    }
    Ok(all)
}

/// The answer of `ask` about inputs of `source`, in the stage of a read of pictures. A Stop gives
/// [`ExportErrorCode::Canceled`] in its place.
///
/// The time limit is the one of that read, and also the time that all inputs of the source play, each one
/// from its first In point to its last Out point. The answer can need a decode of each picture there, also
/// between two pieces, and a long source can have few bytes.
fn ask_about_inputs<T>(
    step: NewGraphStep<'_>,
    plan: &ExportPlan,
    source: usize,
    ask: impl FnOnce(NewGraphQuestion<'_>) -> T,
) -> Result<T, ExportCommandError> {
    let stage = step.stage;
    stage.enter_for(PreparationStage::PictureReads, Some(source));
    let size = file_size(&plan.sources[source].path);
    let time_base = step.probes[source].video_time_base;
    let inputs = step.inputs.inputs().iter();
    let ticks = inputs.filter(|input| input.source == source).map(|input| {
        let pieces = input.pieces.iter().map(|&piece| &plan.segments[piece]);
        let start = pieces.clone().map(|piece| piece.in_pts.value()).min();
        let end = pieces.map(|piece| piece.out_pts.value()).max();
        i128::from(end.unwrap_or(0)) - i128::from(start.unwrap_or(0))
    });
    let played = ticks.sum::<i128>() * i128::from(time_base.num()) / i128::from(time_base.den());
    let played = Duration::from_secs(u64::try_from(played).unwrap_or(0));
    let limit = stage.long_reads().limit_of_a_decode(size, played);
    let running = stage.start_picture_read(limit);
    let answer = ask(NewGraphQuestion {
        ffmpeg: step.ffmpeg,
        plan,
        inputs: step.inputs,
        codec: &step.probes[source].video_codec,
        time_base,
        work: step.work,
        time: ReadTime::starting(running.limit),
        stop: step.cancel,
    });
    drop(running);
    if step.cancel.load(std::sync::atomic::Ordering::SeqCst) {
        return Err(ExportCommandError::new(ExportErrorCode::Canceled));
    }
    Ok(answer)
}

/// The error of a preparation that ends with the answer of a probe of `ffmpeg`.
pub(super) fn probe_failure(error: GraphFileProbeError) -> ExportCommandError {
    match error.detail {
        Some(detail) => ExportCommandError::with_detail(error.code, detail),
        None => ExportCommandError::new(error.code),
    }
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
    let pending = PendingOutput::reserve(&destination).map_err(|error| {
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

/// Write `graph` as the file `name` of the work directory: the exact bytes of the builder, ASCII,
/// with no byte order mark and no line end (ADR 055). A failed write gives
/// `workDirectoryUnavailable`, with the error as its detail.
pub(super) fn write_graph(
    work: &WorkDirectory,
    name: &str,
    graph: &str,
) -> Result<(), ExportCommandError> {
    work.write(name, graph.as_bytes()).map_err(|error| {
        ExportCommandError::with_detail(
            ExportErrorCode::WorkDirectoryUnavailable,
            error.to_string(),
        )
    })
}

/// Whether the demuxer of `format_names` gives a stream an id that [`correct_audio_probe`] can read
/// a sample rate the re-probe missed by: `mpegts` and `mpeg`, the two that ADR 014 measurement 25
/// measured.
///
/// The plan refuses audio without a sample rate whatever its start. In any other container, the
/// reads of [`correct_audio_probe`] cannot give that rate, so a stream without one is not read: the
/// first read alone can spend up to [`crate::ffmpeg::probe::PROBE_TIMEOUT`] before the same
/// refusal.
fn rate_readable_from_packets(format_names: &[String]) -> bool {
    format_names
        .iter()
        .any(|name| name == "mpegts" || name == "mpeg")
}

/// Correct what the re-probe reports about the audio stream of an export that writes audio, from
/// the first packet of the stream.
///
/// The re-probe analyzes about the first 5 s of the file. In a Matroska, MPEG-TS or MPEG-PS
/// source whose audio starts later, it reports the start of the container as the start of the
/// audio, and in MPEG-TS and MPEG-PS a sample rate of 0 (ADR 014 measurements 22, 24 and 25). The
/// plan reads the start for the cut of the silence in front of the audio, when the read of the gaps
/// failed or found no frame (ADR 096). It refuses audio without a sample rate with
/// `sourceAudioRateUnknown`.
///
/// 1. `first_audio_packet` reads the first packet of the stream. When it finds none and reports no
///    error, [`crate::ffmpeg::AudioProbe::take_no_packet`] marks the stream as one that holds no
///    audio, unless the container counts packets or records a duration for it. The plan then
///    generates silence instead of reading the stream (ADR 014 measurement 26). The other steps do
///    not run.
/// 2. Only when the re-probe reported no sample rate, and the packet has a position and the stream
///    an id, `audio_sample_rate_at` reads the rate again from the position of that packet.
/// 3. [`crate::ffmpeg::AudioProbe::take_first_packet`] corrects the start, and the length with
///    it, from the time of the packet.
///
/// These reads only add accuracy, so they never fail the export. A read that cannot start, exits
/// unsuccessfully, writes an answer that does not parse, or times out leaves the values of the
/// re-probe, as they were before these reads existed. So does a read that finds no packet but
/// reports an error, which [`crate::ffmpeg::probe_first_audio_packet`] returns as a failure. A
/// cancel that stops a read ends the run as canceled. The flag is also read before each one, so
/// a cancel that came during the re-probe starts no read, and each read can spend up to
/// [`crate::ffmpeg::probe::PROBE_TIMEOUT`]. The caller reads it once more after the last one.
fn correct_audio_probe<FirstPacket, RateAt>(
    ffprobe: &Path,
    source: &Path,
    audio: &mut AudioProbe,
    cancel: &AtomicBool,
    first_audio_packet: FirstPacket,
    audio_sample_rate_at: RateAt,
) -> Result<(), ExportCommandError>
where
    FirstPacket:
        FnOnce(&Path, &Path, u32, &AtomicBool) -> Result<Option<FirstAudioPacket>, ProbeError>,
    RateAt: FnOnce(&Path, &Path, u64, u32, &AtomicBool) -> Result<Option<u32>, ProbeError>,
{
    let canceled = || {
        cancel
            .load(std::sync::atomic::Ordering::SeqCst)
            .then(|| ExportCommandError::new(ExportErrorCode::Canceled))
    };
    if let Some(error) = canceled() {
        return Err(error);
    }
    let packet = match first_audio_packet(ffprobe, source, audio.index, cancel) {
        Ok(Some(packet)) => packet,
        Err(ProbeError::Canceled) => {
            return Err(ExportCommandError::new(ExportErrorCode::Canceled))
        }
        // The read found no packet of the stream and reported no error. The container can still
        // show that the stream holds audio, and then the values of the re-probe stand.
        Ok(None) => {
            audio.take_no_packet();
            return Ok(());
        }
        // A read that failed: the values of the re-probe stand.
        Err(_) => return Ok(()),
    };
    if audio.sample_rate.is_none() {
        if let Some((position, stream_id)) = packet.position.zip(packet.stream_id) {
            if let Some(error) = canceled() {
                return Err(error);
            }
            match audio_sample_rate_at(ffprobe, source, position, stream_id, cancel) {
                Ok(rate) => audio.sample_rate = rate,
                Err(ProbeError::Canceled) => {
                    return Err(ExportCommandError::new(ExportErrorCode::Canceled));
                }
                // The rate stays unknown, and the plan refuses the audio as before.
                Err(_) => {}
            }
        }
    }
    if let Some(time) = packet.time {
        audio.take_first_packet(time);
    }
    Ok(())
}

/// The plain data [`read_audio_gaps`] needs, grouped for the reason of [`PrepareRequest`].
#[derive(Clone, Copy)]
struct GapReadRequest<'a> {
    ffprobe: &'a Path,
    source: &'a Path,
    /// The stream and the ranges of the read.
    ranges: &'a GapRanges,
    /// The FLV input of the source and the work directory that holds its heads.
    flv: Option<(&'a FlvInput, &'a Path)>,
    cancel: &'a AtomicBool,
    /// The cell that gives the read its time and that the watchdog reads it from.
    stage: &'a PreparationStageCell,
    /// Where the read stores how far it came (ADR 097).
    check: &'a SourceCheck,
}

/// What the read of the audio gaps of one source reads ([`gap_ranges`]).
#[derive(Debug, PartialEq, Eq)]
struct GapRanges {
    /// The absolute index of the audio stream.
    stream_index: u32,
    sample_rate: u32,
    /// One range for each input of the source, in the order of the inputs, or one range for all of
    /// them ([`seek_reads_from_the_start`]). They are in seconds on the timeline of the container,
    /// as [`AudioGapRead::ranges`] takes them.
    ranges: Vec<(Option<Rational>, Rational)>,
    /// One range for each piece of the source, in the same form, as [`AudioGapRead::counted`] takes
    /// them.
    counted: Vec<(Option<Rational>, Rational)>,
    /// The last Out point of each input of the source, as [`AudioGapRead::input_ends`] takes them.
    input_ends: Vec<Rational>,
    /// The start of the container, as the plan reads it.
    container_start: Rational,
}

impl GapRanges {
    /// The ranges as the check of the audio counts them (ADR 097).
    fn checked(&self) -> CheckedRanges<'_> {
        CheckedRanges {
            ranges: &self.ranges,
            container_start: self.container_start,
        }
    }
}

/// The size of `path` in bytes, or `None` when the file system does not give it.
fn file_size(path: &Path) -> Option<u64> {
    std::fs::metadata(path).ok().map(|metadata| metadata.len())
}

/// The ranges of one source of an export that [`read_audio_gaps`] reads, or `None` when the export
/// reads no gaps of that source. `inputs` holds the pieces of each input of the source
/// ([`pieces_of_inputs`]), in the units of `probe`. `has_slices` tells whether these inputs open
/// the slices of an FLV input.
///
/// The read runs when the export writes audio from a stream that holds packets and has a sample
/// rate. Otherwise no chain reads the stream, or the plan refuses the audio. There is no read as well
/// when the plan refuses the segments: none, more than [`MAX_EXPORT_PIECES`], a boundary that is not
/// a time, or an In point that is not before its Out point.
///
/// The ranges are in seconds on the timeline of the container, which is the timeline of `-copyts`.
///
/// [`GapRanges::counted`] holds each segment and the [`SEEK_MARGIN_SECONDS`] in front of it, where
/// the input seek of a segment starts too. The export gives an input no seek when the margin
/// reaches the start of the container ([`input_seek_seconds`]), and the range then has no start.
///
/// [`GapRanges::ranges`] goes from [`FORMAT_MARGIN_SECONDS`] in front of the point of the input
/// seek up to the same time behind the last segment of the input. It has no start when the input
/// has no seek, and when the time in front of the seek reaches the start of the container. A seek
/// there can give a frame that the export does not decode, such as the priming frame of AAC in
/// Matroska. The slice of an FLV input starts at a keyframe in front of the seek point, and the
/// read starts there too, because no seek can go in front of it. So with `has_slices`, the range
/// starts at the seek point.
///
/// When a seek in the audio reads the file from its start ([`seek_reads_from_the_start`]), a run of
/// ffprobe for each input would read the same part of the file again. So all inputs then have one
/// range, from the earliest start to the latest end, and the read decodes the audio between them
/// too. [`GapRanges::counted`] stays as it is, so the gaps do not change.
///
/// The Matroska demuxer leaves out the audio frame that holds the seek point, and a decoder can
/// drop its first frame after a seek. With the times in front, that frame lies in front of the
/// segment (ADR 096).
fn gap_ranges(
    probe: &MediaProbe,
    inputs: &[Vec<SegmentBoundary>],
    has_slices: bool,
    streams: ExportStreams,
) -> Option<GapRanges> {
    let audio = probe
        .audio
        .as_ref()
        .filter(|audio| streams.writes_audio() && !audio.holds_no_packets)?;
    let sample_rate = audio.sample_rate?;
    let count: usize = inputs.iter().map(Vec::len).sum();
    if count == 0 || count > MAX_EXPORT_PIECES {
        return None;
    }
    // As the plan reads a container without a start time.
    let container_start = probe
        .format_start_time
        .unwrap_or_else(|| Rational::new(0, 1).expect("0/1 always reduces to a valid Rational"));
    let margin = Rational::new(FORMAT_MARGIN_SECONDS, 1)
        .expect("FORMAT_MARGIN_SECONDS/1 always reduces to a valid Rational");
    let mut ranges = Vec::with_capacity(inputs.len());
    let mut counted = Vec::with_capacity(count);
    let mut input_ends = Vec::with_capacity(inputs.len());
    for pieces in inputs {
        let mut of_input = Vec::with_capacity(pieces.len());
        for piece in pieces {
            let start = pts_seconds(piece.in_pts, probe.video_time_base)?;
            let end = pts_seconds(piece.out_pts, probe.video_time_base)?;
            if start >= end {
                return None;
            }
            let seek = match input_seek_seconds(start, container_start)? {
                Some(seek) => Some(seek.add(container_start)?),
                None => None,
            };
            of_input.push((seek, end));
        }
        // A range without a start is less than each other one.
        let seek = of_input.iter().map(|(seek, _)| *seek).min()?;
        let end = of_input.iter().map(|(_, end)| *end).max()?;
        let start = match seek {
            Some(seek) if !has_slices => {
                Some(seek.sub(margin)?).filter(|start| *start > container_start)
            }
            seek => seek,
        };
        ranges.push((start, end.add(margin)?));
        input_ends.push(end);
        counted.append(&mut of_input);
    }
    if seek_reads_from_the_start(probe, has_slices) {
        let start = ranges.iter().map(|(start, _)| *start).min()?;
        let end = ranges.iter().map(|(_, end)| *end).max()?;
        ranges = vec![(start, end)];
    }
    Some(GapRanges {
        stream_index: audio.index,
        sample_rate,
        ranges,
        counted,
        input_ends,
        container_start,
    })
}

/// Whether a seek of ffprobe in the audio of the source reads the file from its start (ADR 098
/// measurement 15). `has_slices` tells whether the read opens the slices of an FLV input, which
/// need no seek.
///
/// An FLV has no index for its audio, also when it has a keyframe index. A Matroska file with
/// pictures usually has none either. One without pictures can have an index, but this does not look
/// for it.
fn seek_reads_from_the_start(probe: &MediaProbe, has_slices: bool) -> bool {
    let has_format = |wanted: &str| probe.format_names.iter().any(|name| name == wanted);
    has_format("matroska") || (has_format("flv") && !has_slices)
}

/// Read the gaps inside the audio stream of one source of an export inside its pieces, for the
/// cuts of the plan and its bound on the long gaps that get no cut (ADR 014 measurement 28, ADR
/// 096), and the formats of the audio near the pieces (ADR 098). [`gap_ranges`] gives the ranges of
/// the read.
///
/// The read decodes the audio of its ranges, which can be the whole file, so its time grows with
/// the size of the file ([`LongReadClock::limit`], ADR 096). The size is that of the slices when
/// the read opens the slices of an FLV input, because they stop there also when the file grows (ADR
/// 058), and `size_of` gives it for each other source. While the read runs, the clock of
/// [`GapReadRequest::stage`] runs, so the limit of preparation does not count that time.
///
/// While the read runs, it stores in [`GapReadRequest::check`] how far it came. When it ended, also
/// with a failure, the check counts all of its ranges as read (ADR 097).
///
/// A failure of the read does not fail the export. A read that cannot start, exits unsuccessfully,
/// writes an answer that does not parse, or times out gives no gaps, and the reason goes to the
/// log. The plan then knows only the start of the stream, and the fill of a chain holds the silence
/// of each other gap in memory. A cancel that stops the read ends the run as canceled. The flag is
/// also read before the look at the size, and again behind it, because that look can block on a
/// share.
///
/// The answer also tells where the frames start and end, and the shorter gaps between them, which
/// the decision on a copy of the audio reads (ADR 048). A read that failed tells nothing. The plan
/// then encodes the audio, and it takes the layout that the probe reports.
fn read_audio_gaps<Size, Gaps>(
    request: GapReadRequest<'_>,
    size_of: Size,
    audio_gaps: Gaps,
) -> Result<AudioFrames, ExportCommandError>
where
    Size: FnOnce(&Path) -> Option<u64>,
    Gaps: FnOnce(&Path, &Path, &AudioGapRead<'_>, &AtomicBool) -> Result<AudioFrames, ProbeError>,
{
    let GapReadRequest {
        ffprobe,
        source,
        ranges,
        flv,
        cancel,
        stage,
        check,
    } = request;
    let canceled = || cancel.load(std::sync::atomic::Ordering::SeqCst);
    if canceled() {
        return Err(ExportCommandError::new(ExportErrorCode::Canceled));
    }
    let mut read = AudioGapRead {
        stream_index: ranges.stream_index,
        sample_rate: ranges.sample_rate,
        ranges: &ranges.ranges,
        counted: &ranges.counted,
        input_ends: &ranges.input_ends,
        min_gap: Rational::new(AUDIO_FILL_MIN_GAP_MILLISECONDS, 1000)
            .expect("AUDIO_FILL_MIN_GAP_MILLISECONDS/1000 always reduces to a valid Rational"),
        flv,
        timeout: ffmpeg::PROBE_TIMEOUT,
        check,
    };
    let size = match flv {
        Some((flv, _)) => Some(flv.source_size),
        None => size_of(source),
    };
    if canceled() {
        return Err(ExportCommandError::new(ExportErrorCode::Canceled));
    }
    let answer = {
        let running = stage.start_gap_read(stage.long_read_limit(size));
        read.timeout = running.limit;
        audio_gaps(ffprobe, source, &read, cancel)
    };
    check.end();
    match answer {
        Ok(frames) => Ok(frames),
        Err(ProbeError::Canceled) => Err(ExportCommandError::new(ExportErrorCode::Canceled)),
        // The process can fail in the poll in which the flag comes. That is a cancel too.
        Err(_) if canceled() => Err(ExportCommandError::new(ExportErrorCode::Canceled)),
        // A read that failed: the plan bounds no gap inside the stream.
        Err(error) => {
            eprintln!("export: the gaps of the audio of a source are not known: {error}");
            Ok(AudioFrames::default())
        }
    }
}

/// The FLV input of `source` in an export (ADR 046), or `None` when the source keeps the input
/// seek of ADR 014. `inputs` holds the pieces of each input of that source ([`pieces_of_inputs`]).
/// The seek position of an input is the In point of its earliest piece less
/// [`SEEK_MARGIN_SECONDS`], as the input seek would use it.
///
/// The locate reads the file, which on a share that stopped answering can hold a read, so a
/// watcher copies the cancel flag of the run into the flag of the reader, which stops between two
/// reads ([`watch_flv_read`]). A cancel ends the run as canceled. Every other reason to keep the
/// input seek is not an error: the export runs with it, and the reason goes to the log.
///
/// Each slice has the head with the configurations that the reader knows at its start. The reader
/// does not know a change that no read passed. So these steps follow (ADR 098):
///
/// 1. ffprobe decodes the start of each slice ([`check_slices`] with [`SliceChecks::first`]). When
///    all of them pass, the input is ready.
/// 2. When a slice fails, the reader scans the tag headers in front of all slices, and the heads
///    are written again ([`scan_flv_heads`]). Without [`FlvPlace::scan_clock`], or without time for
///    the second check, the source keeps the input seek instead. It also keeps it when the check
///    gave no answer or the scan did not end. With [`FlvPlace::proves_heads`], a walk that proves
///    the heads takes the place of the scan (ADR 104).
/// 3. ffprobe looks at the slices that the first check did not accept, and at those whose head
///    changed ([`SliceChecks::second`]). When one of them fails, the source keeps the input seek.
/// 4. With [`FlvPlace::fits_pictures`], the reader looks for a change of the picture format near the
///    pieces, and it proves the heads when it finds one ([`fit_flv_pictures`], ADR 101).
pub(super) fn flv_input_for(
    ffprobe: &Path,
    source: &Path,
    probe: &MediaProbe,
    inputs: &[Vec<SegmentBoundary>],
    streams: ExportStreams,
    place: FlvPlace<'_>,
    preview_windows: &PreviewWindows,
    cancel: &AtomicBool,
) -> Result<Option<LocatedFlvInput>, ExportCommandError> {
    let scan = place.scan_clock.map(|stage| {
        move |located: &mut LocatedFlvInput, request: &FlvInputRequest<'_>| {
            let (limit, work) = if place.proves_heads {
                (FRAME_PROOF_LIMIT, HeadWork::Proof)
            } else {
                (flv_scan_limit(stage, located), HeadWork::Scan)
            };
            scan_flv_heads(located, request, stage, limit, work, cancel)
        }
    });
    flv_input_with(
        SliceChecks {
            ffprobe,
            work_directory: place.work_directory.path(),
            source,
            probe,
            // An export that writes no audio, or an audio stream with no packets, needs no check of
            // the audio. The read of the audio gaps leaves these out too (`gap_ranges`). It also
            // leaves out a stream whose sample rate is not known, but such a stream gets this
            // check.
            audio: probe
                .audio
                .as_ref()
                .filter(|audio| streams.writes_audio() && !audio.holds_no_packets)
                .map(|audio| audio.index),
            any_size_after_scan: place.fits_pictures,
            has_other_size: false,
            crops_on_the_left: place.crops_on_the_left,
            cancel,
            left: ffmpeg::PROBE_TIMEOUT,
        },
        inputs,
        place,
        preview_windows,
        scan,
    )
}

/// [`flv_input_for`] with its checks and its scan supplied, so a test can give the checks a short
/// limit and take the place of the scan.
fn flv_input_with<Scan>(
    mut checks: SliceChecks<'_>,
    inputs: &[Vec<SegmentBoundary>],
    place: FlvPlace<'_>,
    preview_windows: &PreviewWindows,
    scan: Option<Scan>,
) -> Result<Option<LocatedFlvInput>, ExportCommandError>
where
    Scan: FnOnce(
        &mut LocatedFlvInput,
        &FlvInputRequest<'_>,
    ) -> Result<BTreeSet<u64>, FlvInputFallback>,
{
    let SliceChecks {
        ffprobe,
        source,
        probe,
        cancel,
        ..
    } = checks;
    // The assignment refuses a request with too many inputs, so the locates of such a request would
    // be wasted.
    if !probe.format_names.iter().any(|name| name == "flv")
        || inputs.is_empty()
        || inputs.len() > MAX_EXPORT_INPUTS
    {
        return Ok(None);
    }
    let margin = Rational::new(SEEK_MARGIN_SECONDS, 1)
        .expect("SEEK_MARGIN_SECONDS/1 always reduces to a valid Rational");
    let positions: Option<Vec<Rational>> = inputs
        .iter()
        .map(|pieces| {
            let earliest = pieces.iter().map(|piece| piece.in_pts).min()?;
            pts_seconds(earliest, probe.video_time_base)?.sub(margin)
        })
        .collect();
    let Some(positions) = positions else {
        return Ok(None);
    };
    let canceled = || ExportCommandError::new(ExportErrorCode::Canceled);
    let keeps_the_input_seek = |reason: &str| {
        eprintln!("export: the FLV source keeps the input seek: {reason}");
        Ok(None)
    };
    let request = FlvInputRequest {
        source,
        probe,
        seek_positions: &positions,
        cache_root: place.cache_directory,
        work_directory: place.work_directory,
        source_index: place.source_index,
        next_head: place.next_head,
        windows: preview_windows,
        // Each read gets the flag of its own watcher.
        cancel: None,
        expected: place.expected,
        strict_revision: place.strict_revision,
    };
    let (located, _) = watch_flv_read(cancel, None, |stop| {
        locate_flv_input(&FlvInputRequest {
            cancel: Some(Arc::clone(stop)),
            ..request.clone()
        })
    });
    let mut located = match located {
        // A locate that the table answers reads nothing, so it does not see a cancel.
        Ok(_) if cancel.load(Ordering::SeqCst) => return Err(canceled()),
        Ok(located) => located,
        Err(FlvInputFallback::Canceled) => return Err(canceled()),
        // Only a strict request gets this answer (`FlvPlace::strict_revision`).
        Err(FlvInputFallback::RevisionChanged) => {
            return Err(ExportCommandError::new(
                ExportErrorCode::SourceRevisionMismatch,
            ))
        }
        Err(reason) => return keeps_the_input_seek(&format!("{reason:?}")),
    };
    // Each slice once, in the order of the offsets.
    let every_slice = |input: &FlvInput| -> BTreeSet<InputSlice> {
        let slices = input.slices.iter();
        slices.cloned().collect()
    };
    let slices = every_slice(&located.input);
    let refusal = match check_slices(&located.input, &slices, |input, slice| {
        checks.first(input, slice)
    }) {
        Ok(()) => None,
        Err(SliceCheck::Canceled) => return Err(canceled()),
        Err(SliceCheck::NoAnswer(reason)) => return keeps_the_input_seek(&reason),
        Err(SliceCheck::Refused { offset, reason }) => {
            // Without time for the second check, a scan is of no use.
            let Some(scan) = scan.filter(|_| !checks.left.is_zero()) else {
                return keeps_the_input_seek(&reason);
            };
            eprintln!("export: the reader scans the FLV source for its configurations: {reason}");
            Some((offset, scan))
        }
    };
    let scanned = refusal.is_some();
    if let Some((refused, scan)) = refusal {
        let changed = match scan(&mut located, &request) {
            Ok(changed) => changed,
            Err(FlvInputFallback::Canceled) => return Err(canceled()),
            Err(reason) => return keeps_the_input_seek(&format!("{reason:?}")),
        };
        let mut again = every_slice(&located.input);
        // The first check looked at the slices in the order of their offsets, up to the refused one.
        again.retain(|slice| slice.offset >= refused || changed.contains(&slice.offset));
        match check_slices(&located.input, &again, |input, slice| {
            checks.second(input, slice)
        }) {
            Ok(()) => {}
            Err(SliceCheck::Canceled) => return Err(canceled()),
            Err(SliceCheck::NoAnswer(reason) | SliceCheck::Refused { reason, .. }) => {
                return keeps_the_input_seek(&reason)
            }
        }
    }
    let Some(stage) = place.scan_clock.filter(|_| place.fits_pictures) else {
        return Ok(Some(located));
    };
    let limit = if place.proves_heads {
        FRAME_PROOF_LIMIT
    } else {
        stage.long_read_limit(Some(located.revision_size()))
    };
    fit_flv_pictures(
        located,
        FlvPictures {
            ffprobe,
            request: &request,
            inputs,
            has_other_size: checks.has_other_size,
            scanned,
            for_frame: place.proves_heads,
            crops_on_the_left: place.crops_on_the_left,
            limit,
            cancel,
            stage,
        },
    )
}

/// The limit of the scan of `located`: the one of a read of the audio gaps of a file with the size
/// of the revision ([`LongReadClock::limit`], ADR 098). The scan reads no byte behind that size.
fn flv_scan_limit(stage: &PreparationStageCell, located: &LocatedFlvInput) -> Duration {
    stage.long_read_limit(Some(located.revision_size()))
}

/// How long the walk that proves the head of the slice of Export Frame can take (ADR 104), and then
/// the read of its pictures. It is the time that the command gives its FFmpeg process.
const FRAME_PROOF_LIMIT: Duration = crate::ffmpeg::export::frame::FRAME_FFMPEG_LIMIT;

/// How [`scan_flv_heads`] finds the heads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeadWork {
    /// From the last configurations that the reader knows in front of the slices (ADR 098).
    Scan,
    /// From all tags in front of the slices, which must prove the heads
    /// ([`LocatedFlvInput::proven_heads`], ADR 101).
    Proof,
}

/// Scan the tag headers in front of the slices of `located`, and write their heads again from the
/// configurations that the reader then knows (ADR 098), or from those that the walk of
/// [`HeadWork::Proof`] proves. The answer holds the offsets of the slices whose head changed.
///
/// The scan can read the whole file, so it has `limit`, which is that of [`flv_scan_limit`] in an
/// export. The clock of `stage` runs until the heads are written, so the limit of preparation does
/// not count this time. A scan that finishes just behind `limit` is taken, because its heads are
/// complete: the limit is there to end a scan that does not finish.
///
/// # Errors
///
/// [`FlvInputFallback::Canceled`] when a Stop ended the scan, and
/// [`FlvInputFallback::ScanTimedOut`] when the limit did. [`FlvInputFallback::HeadsNotProven`] when
/// the walk of [`HeadWork::Proof`] proves nothing. Each other failure is the one of the reader.
fn scan_flv_heads(
    located: &mut LocatedFlvInput,
    request: &FlvInputRequest<'_>,
    stage: &PreparationStageCell,
    limit: Duration,
    work: HeadWork,
    cancel: &AtomicBool,
) -> Result<BTreeSet<u64>, FlvInputFallback> {
    let running = stage.start_flv_scan(limit);
    let (answer, late) = watch_flv_read(cancel, Some(running.limit), |stop| {
        let request = FlvInputRequest {
            cancel: Some(Arc::clone(stop)),
            ..request.clone()
        };
        match work {
            HeadWork::Scan => {
                located.scan(stop)?;
                located.make_heads_again(&request)
            }
            HeadWork::Proof => {
                let heads = located.proven_heads(stop)?;
                located.write_heads(&request, heads.ok_or(FlvInputFallback::HeadsNotProven)?)
            }
        }
    });
    match answer {
        // The reader has one flag for the Stop and for the limit.
        Err(FlvInputFallback::Canceled) if late => Err(FlvInputFallback::ScanTimedOut(limit)),
        answer => answer,
    }
}

/// Run `read`, which reads an FLV source, with a flag that stops it at its next block read. A
/// watcher sets the flag when `cancel` is set, or when `read` runs for longer than `limit`. The
/// answer is the one of `read`, and whether the limit was the first of the two.
pub(super) fn watch_flv_read<T>(
    cancel: &AtomicBool,
    limit: Option<Duration>,
    read: impl FnOnce(&Arc<AtomicBool>) -> T,
) -> (T, bool) {
    let started = Instant::now();
    let late = AtomicBool::new(false);
    // True when the read must stop.
    let look = || {
        if cancel.load(Ordering::SeqCst) {
            return true;
        }
        let over = limit.is_some_and(|limit| started.elapsed() >= limit);
        late.fetch_or(over, Ordering::SeqCst);
        over
    };
    // A cancel that came first stops the first read, before the watcher looks.
    let stop = Arc::new(AtomicBool::new(look()));
    let done = AtomicBool::new(false);
    let answer = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::SeqCst) {
                if look() {
                    stop.store(true, Ordering::SeqCst);
                    return;
                }
                std::thread::sleep(FLV_CANCEL_POLL);
            }
        });
        // The watcher stops also when the read panics.
        let _done = SetOnDrop(&done);
        read(&stop)
    });
    (answer, late.load(Ordering::SeqCst))
}

/// The pieces of each input of the source `source` in `inputs`, in the order of the inputs.
fn pieces_of_inputs(
    inputs: &InputAssignment,
    pieces: &[SegmentBoundary],
    source: usize,
) -> Vec<Vec<SegmentBoundary>> {
    let of_source = inputs
        .inputs()
        .iter()
        .filter(|input| input.source == source);
    of_source
        .map(|input| input.pieces.iter().map(|&piece| pieces[piece]).collect())
        .collect()
}

/// Where the FLV input of a source keeps its files: the reader keeps its keyframe table in the
/// application cache directory (ADR 046, ADR 057), and the export writes the heads into its work
/// directory (ADR 055).
#[derive(Clone, Copy)]
pub(super) struct FlvPlace<'a> {
    /// The application cache directory, which holds the cache of the FLV reader.
    pub(super) cache_directory: &'a Path,
    /// The work directory of the export, which receives the heads.
    pub(super) work_directory: &'a WorkDirectory,
    /// The index of the source in the plan, which names the head of its earliest slice.
    pub(super) source_index: usize,
    /// The number of the first head of the source behind that one ([`FlvInputRequest::next_head`]).
    pub(super) next_head: usize,
    /// The size and the modification time of the revision that the pieces were marked against,
    /// when the request names one (ADR 058).
    pub(super) expected: Option<(u64, i64)>,
    /// True to end the run with `sourceRevisionMismatch` when the file no longer holds
    /// [`Self::expected`] at the locate, instead of taking the file as it is now. The Export Frame
    /// command sets it (ADR 069). A video export does not.
    pub(super) strict_revision: bool,
    /// The clock of the preparation, which times the scan of the source when a slice does not pass
    /// its check, or `None` for a caller that scans no file.
    pub(super) scan_clock: Option<&'a PreparationStageCell>,
    /// True for an export that writes video, which fits each picture of a source whose picture size
    /// changes (ADR 101), and for the Export Frame command. It needs [`Self::scan_clock`].
    pub(super) fits_pictures: bool,
    /// True for the Export Frame command (ADR 104). When its slice does not pass the first check, the
    /// scan must prove the head ([`HeadWork::Proof`]). The read of the pictures must give an answer. It
    /// needs [`Self::fits_pictures`].
    pub(super) proves_heads: bool,
    /// The question of [`takes_the_shown_width`] for the checks of the slices and for the read of their
    /// pictures. The Export Frame command answers no, because its image has a size of its own.
    pub(super) crops_on_the_left: &'a dyn Fn() -> bool,
}

/// Sets its flag when it drops, also during the unwind of a panic.
pub(super) struct SetOnDrop<'a>(pub(super) &'a AtomicBool);

impl Drop for SetOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Why [`check_slices`] did not accept each slice.
#[derive(Debug)]
enum SliceCheck {
    Canceled,
    /// ffprobe gave no answer on a slice: it did not start, or the time of the checks is over. That
    /// says nothing about the slice.
    NoAnswer(String),
    /// The slice at `offset` does not decode as it must. The slices in front of it passed.
    Refused {
        offset: u64,
        reason: String,
    },
}

/// The packets of all streams that [`SliceChecks::first`] decodes from the start of each slice when
/// it checks the audio: enough for the first video frame and for about 15 to 40 audio frames of a
/// recording.
const CHECKED_PACKETS: u32 = 64;

/// The video packets that [`SliceChecks`] decodes from the start of each slice when it does not
/// decode the audio.
const CHECKED_VIDEO_PACKETS: u32 = 8;

/// The fewest steps between two audio frames that [`audio_matches`] needs to compare.
const CHECKED_AUDIO_STEPS: usize = 4;

/// A step between two audio frames longer than this many times the time of the samples of the
/// first frame is a gap in the audio, which the export fills, and [`audio_matches`] skips it.
const AUDIO_GAP_FACTOR: f64 = 1.5;

/// The difference that [`audio_matches`] accepts between the time that the compared steps span
/// and the time of their samples at the rate of the slice: this share of that time, and at least
/// [`AUDIO_TIMING_TOLERANCE_SECONDS`]. FLV timestamps are whole milliseconds, and some encoders
/// give the audio a few milliseconds of jitter. A change from 44100 Hz to 48000 Hz moves the
/// timestamps by 8 %.
const AUDIO_TIMING_TOLERANCE_SHARE: f64 = 0.02;

/// See [`AUDIO_TIMING_TOLERANCE_SHARE`].
const AUDIO_TIMING_TOLERANCE_SECONDS: f64 = 0.003;

/// Look at each of `slices` of `input` with `look`, one of the two checks of [`SliceChecks`], in
/// the order of their offsets, up to the first one that fails.
///
/// The slice from the first frame of the file needs no check: its head holds the configurations of
/// the start of the file, and the first frame of a recording that starts in the middle of a GOP
/// does not decode on its own.
///
/// A check is a heuristic. A frame can decode at the right size with no error and still use a wrong
/// parameter of the head. A slice that fails costs a scan of the file, or the slices. The input
/// seek that then opens the source reads more, and it decodes a part behind a change with the
/// configurations of the file start, as an FFmpeg without slices does.
fn check_slices(
    input: &FlvInput,
    slices: &BTreeSet<InputSlice>,
    mut look: impl FnMut(&FlvInput, &InputSlice) -> Result<(), SliceCheck>,
) -> Result<(), SliceCheck> {
    slices
        .iter()
        .filter(|slice| slice.offset != input.first_frame_offset)
        .try_for_each(|slice| look(input, slice))
}

/// The two checks of the slices of one FLV source, which share one limit (ADR 046, ADR 098).
///
/// ffprobe keeps the working directory of this process, so the inputs name the head by its full
/// path in [`Self::work_directory`].
struct SliceChecks<'a> {
    ffprobe: &'a Path,
    /// The work directory of the export, which holds the heads.
    work_directory: &'a Path,
    source: &'a Path,
    probe: &'a MediaProbe,
    /// The index of the audio stream when the job reads the audio of the source.
    audio: Option<u32>,
    /// True when the first picture of a slice can have another size than the probe in the second
    /// check, because the caller reads the sizes behind these checks ([`FlvPlace::fits_pictures`]).
    any_size_after_scan: bool,
    /// True when the second check accepted a slice with another size.
    has_other_size: bool,
    /// The question of [`takes_the_shown_width`].
    crops_on_the_left: &'a dyn Fn() -> bool,
    cancel: &'a AtomicBool,
    /// The time that is left for the runs of ffprobe of both checks. Only those runs take from it,
    /// so the time of a scan between the checks does not count.
    left: Duration,
}

impl SliceChecks<'_> {
    /// Decode the start of `slice` with one run of ffprobe. The first video frame must decode with
    /// no error at the picture size of the probe. When the job reads the audio, the audio frames must
    /// also fit the sample rate that ffprobe reports for the slice ([`audio_matches`]): a raw AAC
    /// frame does not carry its rate, so audio behind a change of the rate that no read has seen
    /// decodes with no error at the rate of the head.
    ///
    /// The size of the head proves nothing here either. When the reader knows one change and not a
    /// later one, the pictures can decode with no error at the size of the known one: two sizes that
    /// differ only in the rows that the decoder cuts off have the same coded pictures. So another
    /// size than the one of the probe asks for a scan.
    fn first(&mut self, input: &FlvInput, slice: &InputSlice) -> Result<(), SliceCheck> {
        let packets = match self.audio {
            Some(_) => CHECKED_PACKETS,
            None => CHECKED_VIDEO_PACKETS,
        };
        let start = self.decode(input, slice, self.audio, packets)?;
        let picture = start.clean && start.picture == Some(self.probed_size());
        let sound = self.audio.is_none() || audio_matches(&start.audio, start.audio_rate);
        if picture && sound {
            return Ok(());
        }
        Err(SliceCheck::Refused {
            offset: slice.offset,
            reason: format!(
                "the slice at byte {} does not decode as it must (picture {picture}, audio \
                 {sound}): {start:?}",
                slice.offset
            ),
        })
    }

    /// Look at `slice` with a head from a complete scan. That head holds the configurations in
    /// force at the slice, so this check asks only what a command needs from it. The first video
    /// frame must decode, at the picture size of the probe unless [`Self::any_size_after_scan`] is
    /// set. When the job reads the audio, the slice must have an audio stream at the index of the
    /// probe. An irregular time of the audio, or an error that ffprobe reports, no longer refuses the
    /// slice. Such an error can come from a damaged audio packet, also in the run that asks for the
    /// video alone.
    fn second(&mut self, input: &FlvInput, slice: &InputSlice) -> Result<(), SliceCheck> {
        let offset = slice.offset;
        let start = self.decode(input, slice, None, CHECKED_VIDEO_PACKETS)?;
        let size = self.probed_size();
        let matches = |picture| self.any_size_after_scan || picture == size;
        self.has_other_size |= start.picture.is_some_and(|picture| picture != size);
        if !start.picture.is_some_and(matches) {
            return Err(SliceCheck::Refused {
                offset,
                reason: format!(
                    "the first picture of the slice at byte {offset} does not decode as it must \
                     with the head of the scan: {start:?}"
                ),
            });
        }
        let Some(index) = self.audio else {
            return Ok(());
        };
        let has_stream = self.run(input, slice, |checks, url, left| {
            ffmpeg::probe_has_audio_stream(checks.ffprobe, url, index, left, checks.cancel)
        })?;
        if has_stream {
            return Ok(());
        }
        Err(SliceCheck::Refused {
            offset,
            reason: format!("the slice at byte {offset} has no audio stream {index}"),
        })
    }

    fn probed_size(&self) -> (u32, u32) {
        (self.probe.width, self.probe.height)
    }

    fn decode(
        &mut self,
        input: &FlvInput,
        slice: &InputSlice,
        audio: Option<u32>,
        packets: u32,
    ) -> Result<ffmpeg::SliceStart, SliceCheck> {
        let unaligned = takes_the_shown_width(self.probe, self.crops_on_the_left);
        self.run(input, slice, |checks, url, left| {
            ffmpeg::probe_slice_start(
                checks.ffprobe,
                url,
                checks.probe.video_stream_index,
                audio,
                packets,
                unaligned,
                left,
                checks.cancel,
            )
        })
    }

    /// Run `probe` on `slice`, within the time that is left, and take the time of the run from it.
    fn run<T>(
        &mut self,
        input: &FlvInput,
        slice: &InputSlice,
        probe: impl FnOnce(&Self, &std::ffi::OsStr, Duration) -> Result<T, ProbeError>,
    ) -> Result<T, SliceCheck> {
        if self.cancel.load(Ordering::SeqCst) {
            return Err(SliceCheck::Canceled);
        }
        let url = input.preparation_url(slice, self.work_directory, self.source);
        if self.left.is_zero() {
            return Err(SliceCheck::NoAnswer(
                "the check of the slices timed out".to_owned(),
            ));
        }
        let started = Instant::now();
        let answer = probe(self, std::ffi::OsStr::new(&url), self.left);
        self.left = self.left.saturating_sub(started.elapsed());
        // A run that ended by itself can give an answer after a Stop.
        if self.cancel.load(Ordering::SeqCst) {
            return Err(SliceCheck::Canceled);
        }
        answer.map_err(|error| {
            let offset = slice.offset;
            let reason = format!("the slice at byte {offset} was not read: {error:?}");
            match error {
                ProbeError::Canceled => SliceCheck::Canceled,
                ProbeError::TimedOut { .. } | ProbeError::Spawn { .. } => {
                    SliceCheck::NoAnswer(reason)
                }
                ProbeError::ProcessFailed { .. } | ProbeError::Parse { .. } => {
                    SliceCheck::Refused { offset, reason }
                }
            }
        })
    }
}

/// True when the audio frames at the start of a slice fit `rate`, the sample rate that ffprobe
/// reports for the slice: each has a time, and their samples at that rate fill the steps between
/// them. The rule skips the steps of gaps ([`AUDIO_GAP_FACTOR`]), and it needs
/// [`CHECKED_AUDIO_STEPS`] others. Without a rate, it compares no steps.
fn audio_matches(frames: &[ffmpeg::DecodedAudioFrame], rate: Option<u32>) -> bool {
    let mut times = Vec::with_capacity(frames.len());
    for frame in frames {
        let Some(pts) = frame.pts else {
            return false;
        };
        times.push(pts.num() as f64 / pts.den() as f64);
    }
    if times.len() < 2 {
        return false;
    }
    let Some(rate) = rate else {
        return true;
    };
    let mut spanned = 0.0;
    let mut expected = 0.0;
    let mut steps = 0;
    for (index, pair) in times.windows(2).enumerate() {
        let step = pair[1] - pair[0];
        let samples = f64::from(frames[index].nb_samples) / f64::from(rate);
        if step <= 0.0 {
            return false;
        }
        if step > samples * AUDIO_GAP_FACTOR {
            continue;
        }
        spanned += step;
        expected += samples;
        steps += 1;
    }
    let tolerance = (expected * AUDIO_TIMING_TOLERANCE_SHARE).max(AUDIO_TIMING_TOLERANCE_SECONDS);
    steps >= CHECKED_AUDIO_STEPS && (spanned - expected).abs() <= tolerance
}

/// How often the watcher of [`watch_flv_read`] looks at the cancel flag of the run and at the limit
/// of the read.
const FLV_CANCEL_POLL: std::time::Duration = std::time::Duration::from_millis(20);

/// Refuse a source file whose revision differs from the one the request expects.
///
/// The segments name frames of the revision that the user marked them against. An export that
/// waited in the queue can find another file at the path, and its cut would then name other
/// frames. The file is read the way `import_media` read it, so the two revisions compare as
/// equals when the file did not change. Preparation checks each source of the pieces, and the
/// detail of a mismatch is the id of the source (ADR 053).
///
/// The comparison has the limits of the revision of ADR 010. It does not see a replacement of
/// the same size inside the same second of modification time, a copy that keeps the
/// modification time, or a change after this one read. The read has no time bound of its own,
/// as the read of discovery has none. The watchdog of [`run_export_job_with`] bounds both.
///
/// A read that fails is not a mismatch. The re-probe and [`build_plan`] report a file that is
/// gone, or that is no longer a regular file, with codes of their own. The frontend check of
/// ADR 024 follows the same rule.
///
/// An FLV that a recorder still writes holds its revision in its first `size` bytes, as its
/// fingerprint shows, and the FLV input of the source stops at that size (ADR 058).
pub(super) fn check_source_revision(source: &ExportSourceWire) -> Result<(), ExportCommandError> {
    let Some(expected) = source.expected_revision else {
        return Ok(());
    };
    let Ok(actual) = crate::commands::media::validate_media(&source.path) else {
        return Ok(());
    };
    let revision = Revision {
        path: actual.path_text.clone(),
        size: expected.size,
        mtime: expected.mtime,
    };
    match growth::verdict(&revision, &actual.path, actual.size, actual.mtime) {
        Verdict::Same | Verdict::Grown => Ok(()),
        Verdict::Changed => Err(ExportCommandError::with_detail(
            ExportErrorCode::SourceRevisionMismatch,
            source.id.clone(),
        )),
    }
}

/// Check the preset of a request by the rules of the settings document
/// ([`settings::validate_preset`]), and report `invalidPreset` with the reason when it fails.
///
/// The frontend sends a preset of the settings that this backend loaded or saved, and both
/// validate, so this fails only for a fault in the frontend. The reason is a diagnostic for a
/// bug report, so it goes in the detail (ADR 011).
pub(super) fn validate_request_preset(preset: &Preset) -> Result<(), ExportCommandError> {
    settings::validate_preset(preset).map_err(|error| {
        ExportCommandError::with_detail(ExportErrorCode::InvalidPreset, error.to_string())
    })
}

/// The checks that [`start_export`] makes before it changes any state: before it records the run
/// in the journal and before it submits the run to the registry. A request that fails one is
/// refused at once, and holds no slot and no place in the queue.
fn check_request_at_once(request: &ExportRequestWire) -> Result<(), ExportCommandError> {
    validate_request_preset(&request.preset)?;
    validate_adjusted_audio_gain(request)
}

/// Check the gain that the setup step adjusted (ADR 061), when the request has one.
///
/// The value must be in the range of the gain of a preset (ADR 054), the range that the setup
/// step checks too. A request that asks for a copy of the audio must not carry one: a copy applies
/// no gain, and the setup step offers no copy while Adjust is on, so such a request is a fault of
/// the frontend. The plan can still refuse the copy and encode (ADR 048), but the request is
/// refused whatever the plan would do.
///
/// Each refusal is `invalidAudioGain`, with no detail. QuipClip decides the refusal itself, so the
/// code is the whole account (ADR 011).
fn validate_adjusted_audio_gain(request: &ExportRequestWire) -> Result<(), ExportCommandError> {
    let Some(gain) = request.adjusted_audio_gain_tenths_db else {
        return Ok(());
    };
    let in_range =
        (settings::MIN_AUDIO_GAIN_TENTHS_DB..=settings::MAX_AUDIO_GAIN_TENTHS_DB).contains(&gain);
    if !in_range || request.audio_mode == ExportAudioMode::Copy {
        return Err(ExportCommandError::new(ExportErrorCode::InvalidAudioGain));
    }
    Ok(())
}

/// Build the facts of a prepared run, which the `started` event reports.
fn start_payload(run_id: &str, prepared: &PreparedExport) -> ExportStart {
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
fn duration_microseconds(seconds: Rational) -> u64 {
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
#[derive(Debug, Clone, Copy)]
pub(super) struct PreparationLimits {
    /// See [`PREPARATION_TIMEOUT`].
    timeout: Duration,
    /// See [`PREPARATION_CANCEL_GRACE`].
    grace: Duration,
    /// See [`PREPARATION_POLL`].
    poll: Duration,
    /// See [`CHECK_REPORT_DELAY`].
    report_delay: Duration,
    /// See [`CHECK_REPORT_INTERVAL`].
    report_interval: Duration,
}

impl PreparationLimits {
    pub(super) const PRODUCTION: Self = Self {
        timeout: PREPARATION_TIMEOUT,
        grace: PREPARATION_CANCEL_GRACE,
        poll: PREPARATION_POLL,
        report_delay: CHECK_REPORT_DELAY,
        report_interval: CHECK_REPORT_INTERVAL,
    };

    /// Limits of a test of another command that runs [`prepare_on_helper`], such as Export Frame
    /// (ADR 069).
    #[cfg(test)]
    pub(super) const fn for_test(timeout: Duration, grace: Duration, poll: Duration) -> Self {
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
    pub(super) fn for_sources(self, sources: usize) -> Self {
        let factor = u32::try_from(sources.max(1)).unwrap_or(u32::MAX);
        Self {
            timeout: self.timeout.saturating_mul(factor),
            ..self
        }
    }
}

/// The steps of [`prepare_export_with`], as the report of a timeout names them.
///
/// The list is short on purpose. It names the step that waits, not each call inside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum PreparationStage {
    /// The discovery of ffmpeg and ffprobe, with the read of the settings file.
    Discovery = 0,
    /// The read of the revision of the source ([`check_source_revision`]).
    RevisionCheck = 1,
    /// The re-probe of the source, with the correction of an FLV file that follows it.
    ReProbe = 2,
    /// The reads of the audio: the first packet and the sample rate before the FLV input of any
    /// source ([`correct_audio_probe`]), and the audio gaps after the FLV input of every source
    /// ([`read_audio_gaps`]).
    AudioReads = 3,
    /// The FLV input: the locate of the slices, the write of the heads, the checks of the slices,
    /// and the scan between the checks ([`flv_input_for`]).
    FlvInput = 4,
    /// The plan and its preflight checks of the paths ([`build_plan`]).
    Plan = 5,
    /// The reservation of the temporary output ([`PendingOutput::reserve`]).
    Reservation = 6,
    /// The graphs and the argument lists.
    Arguments = 7,
    /// The sweep of the work directories that earlier exports left, and the creation of the
    /// work directory of this export (ADR 055).
    WorkDirectory = 8,
    /// The option probe of ADR 055, which finds how `ffmpeg` reads a graph file
    /// ([`probe_graph_file_option`]), the graphs in front of the audio inputs with their probe
    /// ([`settle_front_graphs`]), and the probe of ADR 102 ([`settle_kept_silence`],
    /// [`settle_new_graphs`]).
    GraphFile = 9,
    /// The read of the pictures of an export with video ([`read_pictures`], ADR 101), and the one of
    /// [`settle_new_graphs`].
    PictureReads = 10,
    /// The copy of the audio of a source for a recognition of speech ([`copy_audio_of_sources`]).
    AudioCopy = 11,
}

impl PreparationStage {
    /// Every stage, in the order of its number.
    const ALL: [Self; 12] = [
        Self::Discovery,
        Self::RevisionCheck,
        Self::ReProbe,
        Self::AudioReads,
        Self::FlvInput,
        Self::Plan,
        Self::Reservation,
        Self::Arguments,
        Self::WorkDirectory,
        Self::GraphFile,
        Self::PictureReads,
        Self::AudioCopy,
    ];

    /// The name of the stage in the detail of `preparationTimedOut`. It is a diagnostic for a
    /// bug report (ADR 011), and the interface does not translate it.
    fn name(self) -> &'static str {
        match self {
            Self::Discovery => "discovery",
            Self::RevisionCheck => "revisionCheck",
            Self::ReProbe => "reProbe",
            Self::AudioReads => "audioReads",
            Self::FlvInput => "flvInput",
            Self::Plan => "plan",
            Self::Reservation => "reservation",
            Self::Arguments => "arguments",
            Self::WorkDirectory => "workDirectory",
            Self::GraphFile => "graphFile",
            Self::PictureReads => "pictureReads",
            Self::AudioCopy => "audioCopy",
        }
    }
}

/// The bytes of a file for which a long read ([`LongRead`]) has one second more than
/// [`crate::ffmpeg::probe::PROBE_TIMEOUT`].
///
/// A network of 100 Mbit/s carries about 12 MB in a second, so the read has the time to carry the
/// file once (ADR 096).
const LONG_READ_BYTES_PER_SECOND: u64 = 10_000_000;

/// The most time above [`crate::ffmpeg::probe::PROBE_TIMEOUT`] that all long reads of one
/// preparation ([`LongRead`]) can take together.
///
/// With it, a preparation of the most sources ends after less than 21 hours: each source adds
/// [`PREPARATION_TIMEOUT`], and the first 30 s of its read of the audio gaps, of its scan (ADR 098),
/// of its read of the pictures (ADR 101) and of the three reads of ADR 102. A recognition of speech has
/// the copy of the audio (ADR 112) and no read of the pictures. Another QuipClip process removes a work
/// directory after 24 hours ([`remove_stale_work_directories`]).
const LONG_READ_EXTRA_TIME: Duration = Duration::from_secs(12 * 60 * 60);

/// A read of preparation that can read a whole file, so its limit grows with the size of the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LongRead {
    /// A read of the audio gaps ([`read_audio_gaps`], ADR 096).
    AudioGaps,
    /// A scan of an FLV source for its configurations ([`scan_flv_heads`], ADR 098).
    FlvScan,
    /// A read of the pictures ([`read_pictures`], ADR 101, and [`settle_new_graphs`], ADR 102).
    Pictures,
    /// A copy of the audio ([`copy_audio_of_sources`], ADR 112).
    AudioCopy,
}

/// The time of the long reads of one preparation ([`LongRead`]): what each read can take, and what
/// the reads took, which the limit of preparation does not count (ADR 096, ADR 098, ADR 101).
///
/// A read counts for at most its own limit. A call that blocks past that limit runs into the limit
/// of preparation, as a call of each other step does.
#[derive(Debug, Default)]
struct LongReadClock {
    /// The time of the reads of the audio gaps that ended.
    gap_reads: Duration,
    /// The time of the scans that ended.
    scans: Duration,
    /// The time of the reads of the pictures that ended.
    picture_reads: Duration,
    /// The time of the copies of the audio that ended.
    copies: Duration,
    /// What the long reads that ended took of [`LONG_READ_EXTRA_TIME`].
    extra: Duration,
    /// The kind, the start and the limit of the read that runs.
    running: Option<(LongRead, Instant, Duration)>,
}

impl LongReadClock {
    /// The limit of the next long read, of a file with `size` bytes. A read of a file whose size is
    /// not known has no more than [`crate::ffmpeg::probe::PROBE_TIMEOUT`].
    fn limit(&self, size: Option<u64>) -> Duration {
        self.limit_of_a_decode(size, Duration::ZERO)
    }

    /// The limit of the next long read when it also decodes pictures that play for `played`
    /// ([`settle_new_graphs`], ADR 102).
    fn limit_of_a_decode(&self, size: Option<u64>, played: Duration) -> Duration {
        let seconds = size.unwrap_or(0).div_ceil(LONG_READ_BYTES_PER_SECOND);
        let left = LONG_READ_EXTRA_TIME.saturating_sub(self.extra);
        ffmpeg::PROBE_TIMEOUT
            + Duration::from_secs(seconds)
                .saturating_add(played)
                .min(left)
    }

    /// The time of all long reads up to `now`.
    fn time(&self, now: Instant) -> Duration {
        self.gap_reads + self.scans + self.picture_reads + self.copies + self.running_time(now)
    }

    /// The time of the reads that report progress up to `now`: the copies of the audio and the reads of
    /// the audio gaps.
    fn reported_read_time(&self, now: Instant) -> Duration {
        let ended = self.copies + self.gap_reads;
        match self.running {
            Some((LongRead::AudioCopy | LongRead::AudioGaps, ..)) => ended + self.running_time(now),
            _ => ended,
        }
    }

    /// The most time of the next long read, whatever it reads.
    fn most(&self) -> Duration {
        ffmpeg::PROBE_TIMEOUT + LONG_READ_EXTRA_TIME.saturating_sub(self.extra)
    }

    /// The copy that runs got further at `now`, so it has `idle_limit` more from here. All long reads
    /// together stay within [`LONG_READ_EXTRA_TIME`].
    fn extend(&mut self, now: Instant, idle_limit: Duration) {
        let most = self.most();
        if let Some((_, start, limit)) = &mut self.running {
            *limit = (now.saturating_duration_since(*start) + idle_limit).min(most);
        }
    }

    fn running_time(&self, now: Instant) -> Duration {
        self.running.map_or(Duration::ZERO, |(_, start, limit)| {
            now.saturating_duration_since(start).min(limit)
        })
    }

    /// The read that runs ends at `now`.
    fn end(&mut self, now: Instant) {
        let time = self.running_time(now);
        match self.running.take() {
            Some((LongRead::AudioGaps, ..)) => self.gap_reads += time,
            Some((LongRead::FlvScan, ..)) => self.scans += time,
            Some((LongRead::Pictures, ..)) => self.picture_reads += time,
            Some((LongRead::AudioCopy, ..)) => self.copies += time,
            None => {}
        }
        self.extra += time.saturating_sub(ffmpeg::PROBE_TIMEOUT);
    }
}

/// A long read that runs, from [`PreparationStageCell::start_gap_read`],
/// [`PreparationStageCell::start_flv_scan`], [`PreparationStageCell::start_picture_read`] or
/// [`PreparationStageCell::start_audio_copy`] to its drop.
struct RunningLongRead<'a> {
    stage: &'a PreparationStageCell,
    limit: Duration,
}

impl RunningLongRead<'_> {
    /// Record how far the copy of the audio came. Each call gives the copy its limit again.
    fn reached(&self, reached: Reached) {
        self.stage.long_reads().extend(Instant::now(), self.limit);
        if let Some(copy) = self.stage.copy().as_mut() {
            copy.reach(reached);
        }
    }
}

impl Drop for RunningLongRead<'_> {
    fn drop(&mut self) {
        self.stage.long_reads().end(Instant::now());
    }
}

/// The progress of the copy of the audio of a source, in microseconds of its length (ADR 112).
#[derive(Debug, Clone, Copy)]
struct CopyProgress {
    /// Above 0.
    total_us: u64,
    read_us: u64,
    /// The start of the container of the source.
    start_us: u64,
    /// The time that the times of FFmpeg count from: [`Self::start_us`] or 0.
    origin_us: Option<u64>,
}

impl CopyProgress {
    /// The start of a copy of the audio of `probe`, or `None` when the length of the video is not known.
    fn new(probe: &MediaProbe) -> Option<Self> {
        let microseconds = |seconds: f64| (seconds * 1_000_000.0) as u64;
        let total_us = microseconds(probe.approximate_duration_seconds?);
        (total_us > 0).then(|| Self {
            total_us,
            read_us: 0,
            start_us: probe
                .format_start_time
                .map_or(0, |start| microseconds(start.to_f64())),
            origin_us: None,
        })
    }

    /// The value never gets smaller, and it stays below the total up to the end of the copy.
    fn reach(&mut self, reached: Reached) {
        let read_us = match reached {
            Reached::Bytes(part) => (self.total_us as f64 * part) as u64,
            // FFmpeg reports 0 before the first packet.
            Reached::Time(0) => 0,
            // Some versions of FFmpeg count from the start of the audio, and the others from 0. A first time
            // in front of the start is one that counts from it. A wrong guess is off by the start at most.
            Reached::Time(time) => {
                let start = if time < self.start_us {
                    0
                } else {
                    self.start_us
                };
                time.saturating_sub(*self.origin_us.get_or_insert(start))
            }
        };
        self.read_us = self.read_us.max(read_us.min(self.total_us - 1));
    }
}

/// The stage of preparation that runs now, the source it runs for, and the clock of the long reads
/// ([`LongRead`]), shared by the helper thread that sets them and the export thread that reads
/// them.
///
/// The stage and the source live in one atomic word, so a read never pairs the stage of one source
/// with the number of another: the low 8 bits hold the stage, and the bits above them one more than
/// the index of the source whose steps run, in the order of the first piece of each source, or 0
/// outside the steps of a source.
///
/// The clock lives behind a lock, so the export thread sees the start of a read together with its
/// limit, and it counts a read that ends in that moment once.
///
/// The check of the audio is there from the moment in which the ranges of all sources are known. The
/// reads store how far they came in it, and the export thread sends that (ADR 097).
#[derive(Debug, Default)]
pub(super) struct PreparationStageCell {
    stage: AtomicUsize,
    long_reads: Mutex<LongReadClock>,
    check: OnceLock<Arc<AudioCheck>>,
    /// The copy of the audio that runs or that ran last.
    copy: Mutex<Option<CopyProgress>>,
    /// See [`Self::has_unknown_pictures`].
    unknown_pictures: AtomicBool,
    /// How many calls of [`Self::check_progress`] read their value. A test waits for the next ones.
    #[cfg(test)]
    looks: AtomicUsize,
}

/// The bits of [`PreparationStageCell`] that hold the stage.
const STAGE_BITS: u32 = 8;

impl PreparationStageCell {
    /// Record that `stage` starts now, for the source whose steps run already, if any.
    pub(super) fn enter(&self, stage: PreparationStage) {
        let stage = stage as usize;
        // Keep the source bits, and replace the stage bits, in one exchange.
        let mut word = self.stage.load(Ordering::SeqCst);
        loop {
            let next = (word >> STAGE_BITS << STAGE_BITS) | stage;
            match self
                .stage
                .compare_exchange(word, next, Ordering::SeqCst, Ordering::SeqCst)
            {
                Ok(_) => return,
                Err(current) => word = current,
            }
        }
    }

    /// Record, in one store, that `stage` starts now for the source `index`, or, with `None`,
    /// outside the steps of a source.
    fn enter_for(&self, stage: PreparationStage, index: Option<usize>) {
        let source = index.map_or(0, |index| index.saturating_add(1));
        self.stage
            .store((source << STAGE_BITS) | stage as usize, Ordering::SeqCst);
    }

    /// The stage that runs now, and the source it runs for, read together.
    fn read(&self) -> (PreparationStage, Option<usize>) {
        let word = self.stage.load(Ordering::SeqCst);
        let stage = PreparationStage::ALL
            .get(word & ((1 << STAGE_BITS) - 1))
            .copied()
            .unwrap_or(PreparationStage::Discovery);
        (stage, (word >> STAGE_BITS).checked_sub(1))
    }

    /// The detail of `preparationTimedOut`: the stage, and the source when a step of a source runs,
    /// counted from 1 in the order of the first piece of each source (ADR 053). It is a diagnostic
    /// for a bug report (ADR 011).
    fn detail(&self) -> String {
        let (stage, source) = self.read();
        let stage = stage.name();
        match source {
            Some(index) => format!("preparation stage: {stage}, source {}", index + 1),
            None => format!("preparation stage: {stage}"),
        }
    }

    fn long_reads(&self) -> MutexGuard<'_, LongReadClock> {
        self.long_reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The limit of the next long read, of a file with `size` bytes.
    fn long_read_limit(&self, size: Option<u64>) -> Duration {
        self.long_reads().limit(size)
    }

    /// Record that a read of the audio gaps with `limit` starts now. It ends when the answer drops.
    fn start_gap_read(&self, limit: Duration) -> RunningLongRead<'_> {
        self.start_long_read(LongRead::AudioGaps, limit)
    }

    /// Record that a scan of an FLV source with `limit` starts now. It ends when the answer drops.
    fn start_flv_scan(&self, limit: Duration) -> RunningLongRead<'_> {
        self.start_long_read(LongRead::FlvScan, limit)
    }

    /// Record that a read of the pictures with `limit` starts now. It ends when the answer drops.
    fn start_picture_read(&self, limit: Duration) -> RunningLongRead<'_> {
        self.start_long_read(LongRead::Pictures, limit)
    }

    /// Record that a copy of the audio of the source with `probe` and `size` bytes starts now. It ends
    /// when the answer drops.
    fn start_audio_copy(&self, size: Option<u64>, probe: &MediaProbe) -> RunningLongRead<'_> {
        *self.copy() = CopyProgress::new(probe);
        self.start_long_read(LongRead::AudioCopy, self.long_read_limit(size))
    }

    fn copy(&self) -> MutexGuard<'_, Option<CopyProgress>> {
        self.copy.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn start_long_read(&self, read: LongRead, limit: Duration) -> RunningLongRead<'_> {
        self.long_reads().running = Some((read, Instant::now(), limit));
        RunningLongRead { stage: self, limit }
    }

    /// The time that the copies of the audio and the reads of the audio gaps took up to now, without the
    /// other long reads. The first report waits for it (ADR 097).
    fn reported_read_time(&self) -> Duration {
        self.long_reads().reported_read_time(Instant::now())
    }

    /// The time that all long reads took up to now, which the limit of preparation does not count.
    pub(super) fn long_read_time(&self) -> Duration {
        self.long_reads().time(Instant::now())
    }

    /// Record that the picture sizes of a source are not known.
    fn record_unknown_pictures(&self) {
        self.unknown_pictures.store(true, Ordering::SeqCst);
    }

    /// True when a read of the pictures failed, or when an FLV had no slices to read. The export then
    /// runs as for a source without a change, but its plan is no proof of that (ADR 104).
    pub(super) fn has_unknown_pictures(&self) -> bool {
        self.unknown_pictures.load(Ordering::SeqCst)
    }

    /// Record the check of the audio of this preparation, before the first read of the audio gaps.
    /// A preparation has one check, so a second call changes nothing.
    fn start_check(&self, check: Arc<AudioCheck>) {
        let set = self.check.set(check);
        debug_assert!(set.is_ok(), "a preparation has one check of the audio");
    }

    /// How much of the audio the reads of the audio gaps read. Before the ranges are known, this is how
    /// far the copy of the audio came (ADR 112), or `None` without a copy. It is also `None` for a
    /// preparation that reads no audio for its gaps.
    fn check_progress(&self) -> Option<AudioCheckProgress> {
        let progress = match self.check.get() {
            Some(check) => check.progress(),
            None => self.copy().map(|copy| AudioCheckProgress {
                step: AudioReadStep::Copy,
                read_us: copy.read_us,
                total_us: copy.total_us,
            }),
        };
        // Behind the read of the value, so a look that counts has its value.
        #[cfg(test)]
        self.looks.fetch_add(1, Ordering::SeqCst);
        progress
    }

    /// The stage that runs now. A cell that no step set yet reads as [`PreparationStage::Discovery`].
    #[cfg(test)]
    fn current(&self) -> PreparationStage {
        self.read().0
    }
}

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
pub(super) fn prepare_on_helper<T, Report, Prepare>(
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
struct CheckReporter<Report> {
    limits: PreparationLimits,
    report: Report,
    /// The last report, and the time after it was sent.
    last: Option<(AudioCheckProgress, Instant)>,
}

impl<Report: FnMut(AudioCheckProgress)> CheckReporter<Report> {
    fn new(limits: PreparationLimits, report: Report) -> Self {
        Self {
            limits,
            report,
            last: None,
        }
    }

    /// Send the progress in `stage` when a report is due.
    fn poll(&mut self, stage: &PreparationStageCell) {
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
fn watch_preparation<T, Report: FnMut(AudioCheckProgress)>(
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

/// Report one export from its first event to its last.
///
/// `slot` is owned here and dropped when this returns, which releases the export slot on
/// every exit path, an unwind included.
fn run_export_worker(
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
/// this module's documentation, in the order ADR 016 requires them: the success check, then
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
fn run_export_with<Emit, Process, ProbeOutput>(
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
        .map_err(|error| match error.raw_os_error() {
            Some(_) => ExportCommandError::with_detail(
                ExportErrorCode::OutputRenameFailed,
                error.to_string(),
            ),
            None => ExportCommandError::new(ExportErrorCode::OutputRenameFailed),
        })?;

    Ok(frames)
}

/// Decide whether an ffmpeg that exited zero actually wrote the video that was planned.
///
/// ADR 014 requires this comparison and ADR 016 records why it cannot be skipped: ffmpeg
/// exits **zero** when it refuses to overwrite the reserved file, having written no frames at
/// all, so the exit status alone cannot tell a finished export from an empty one.
///
/// The count of the frames that the graph gave to the encoder must be equal
/// ([`ProgressSnapshot::graph_frames`]). Fewer frames mean that the seek or the read lost pictures, or
/// that a segment did not start at its frame 0. The graph cuts each segment at its planned count
/// (ADR 100), so one graph never writes more frames, and an equal sum means that each segment has its
/// own count.
///
/// The count of the frames that ffmpeg wrote is not enough. FFmpeg 6.1 and older write a frame again
/// where the graph left a hole, so a file without the end of a segment could reach the planned count.
/// They also write one again in a right export, when the audio of a segment is longer than its video.
/// That count can therefore be higher than the plan.
///
/// A frame that ffmpeg dropped ([`ProgressSnapshot::drop_frames`]) is a planned picture that is not in
/// the file, so each one refuses the export. It is not added to the count. FFmpeg 6.1 can count one
/// frame too many there, and that hid a segment without a picture (ADR 100 measurement 8).
///
/// An absent snapshot is rejected on its own, before `expected_frames` is consulted at all.
/// `process.rs` states the rule: `last_progress` of `None` after an `Exited` "is itself a
/// finding, not an absence of information". Folding it into a count of zero and then comparing
/// would leave the gate vacuous for two plans -- an `expected_frames` of `Some(0)`, which
/// `build_plan` prevents for a mark shorter than half an output frame (ADR 100), and the `None` of
/// ADR 014's variable-frame-rate mode -- and each of those would publish an empty reservation over
/// the file the user chose.
///
/// A snapshot that exists but carries no `frame` key still counts as zero frames written, and
/// is compared: it says the child was reporting, which the absent snapshot does not.
///
/// `expected_frames` is absent in two different cases, and only the first one reaches this
/// function. A future variable-frame-rate mode cannot predict a count: there is then nothing to
/// compare a real count against, and the export proceeds. A plan without video writes no frames
/// at all, so this comparison would accept any snapshot for it and could not catch the
/// missing-`-y` failure above. [`run_export_with`] therefore never calls this function for such
/// a plan; [`verified_audio_output`] is its check.
///
/// `detail` is the process's own stderr tail, which on the missing-`-y` path holds ffmpeg's
/// refusal message and is the most useful thing a user can be shown.
fn verified_frame_count(
    expected_frames: Option<u64>,
    last_progress: Option<&ProgressSnapshot>,
    detail: Option<String>,
) -> Result<u64, ExportCommandError> {
    fn mismatch(detail: Option<String>) -> ExportCommandError {
        ExportCommandError {
            detail,
            ..ExportCommandError::new(ExportErrorCode::FrameCountMismatch)
        }
    }

    // No progress block at all, whatever was expected. See the paragraph above.
    let Some(snapshot) = last_progress else {
        return Err(mismatch(detail));
    };
    let frames = snapshot.frame.unwrap_or(0);
    let from_graph = snapshot.graph_frames().unwrap_or(0);
    let dropped = snapshot.drop_frames.unwrap_or(0);
    if expected_frames.is_some_and(|expected| from_graph != expected || dropped > 0) {
        return Err(mismatch(detail));
    }
    Ok(frames)
}

/// Decide whether an ffmpeg that exited zero actually wrote the audio that was planned, for an
/// export without video.
///
/// This is [`verified_frame_count`] for a plan that has no frames to count, and it answers the
/// same question for the same reason: the exit status alone cannot tell a finished export from
/// the empty reservation that the missing-`-y` path leaves behind.
///
/// 1. No progress block at all is a failure on its own, as it is for the frame count, and the
///    probe does not run: the child never reported, so there is nothing written to read back.
///    It reports `outputStreamsMismatch`, because the file holds none of the planned streams.
/// 2. `probe` runs ffprobe on the finished temporary file, within
///    [`crate::ffmpeg::probe::PROBE_TIMEOUT`] and under the run's cancel flag. How a probe that
///    fails is reported depends on where the fault is:
///    - ffprobe exited unsuccessfully, or wrote an answer that does not parse: the fault is in
///      the file ffmpeg wrote, such as an `.m4a` with no index or an empty reservation. This
///      reports `outputStreamsMismatch`, with ffmpeg's stderr tail as the detail, because that
///      tail says why the file is wrong and ffprobe's says only that it is.
///    - ffprobe could not start, or did not answer in time: the fault is in ffprobe or in the
///      disk, not in the file. These keep `ffprobeSpawnFailed` and `ffprobeTimedOut`, with
///      ffprobe's own diagnostic ([`map_reprobe_error`]).
///    - The run was canceled while ffprobe ran: `canceled`.
/// 3. [`verify_audio_output`] compares the answer with the plan: one audio stream, no video
///    stream, and `expected` within its tolerance. `expected` is
///    [`crate::ffmpeg::export::PlannedAudio::expected_duration`], the planned duration of the
///    segments. A wrong stream set reports `outputStreamsMismatch`. A duration outside the
///    tolerance, or none, reports `audioDurationMismatch`, with the measured and the expected
///    duration as named values. When `copied` is true, the plan copied the audio, and
///    [`verify_copied_audio_output`] compares instead: it adds the start of the audio stream to
///    the duration, because a copy keeps the place of its first packet (ADR 048).
///
/// `detail` is the process's own stderr tail, as for the frame count.
fn verified_audio_output(
    expected: Rational,
    copied: bool,
    last_progress: Option<&ProgressSnapshot>,
    detail: Option<String>,
    probe: impl FnOnce() -> Result<OutputAudioProbe, ProbeError>,
) -> Result<(), ExportCommandError> {
    if last_progress.is_none() {
        return Err(streams_mismatch(detail));
    }
    let answer = read_finished_output(probe, &detail)?;
    let verify = if copied {
        verify_copied_audio_output
    } else {
        verify_audio_output
    };
    verify(&answer, expected).map_err(|mismatch| match mismatch {
        AudioOutputMismatch::Streams { .. } => streams_mismatch(detail),
        AudioOutputMismatch::Duration { measured, expected } => ExportCommandError {
            detail,
            measured_duration_us: measured.map(duration_microseconds),
            expected_duration_us: Some(duration_microseconds(expected)),
            ..ExportCommandError::new(ExportErrorCode::AudioDurationMismatch)
        },
    })
}

/// Decide whether the finished file of an export with video that copies its audio holds the copied
/// audio, after [`verified_frame_count`] passed (ADR 048).
///
/// `probe` reads the file as it does for [`verified_audio_output`], and a probe that fails is
/// reported as there. [`verify_copy_streams`] then requires one video stream and one audio stream,
/// and any other set reports `outputStreamsMismatch`. Unlike the conditions that make the plan
/// encode the audio instead of copying it, this check fails the export: the file is wrong, and
/// publishing it would replace the file of the user with a video that lost its sound.
///
/// `detail` is the process's own stderr tail, as for the frame count.
fn verified_copy_streams(
    detail: Option<String>,
    probe: impl FnOnce() -> Result<OutputAudioProbe, ProbeError>,
) -> Result<(), ExportCommandError> {
    let answer = read_finished_output(probe, &detail)?;
    verify_copy_streams(&answer).map_err(|mismatch| match mismatch {
        AudioOutputMismatch::Streams { .. } => streams_mismatch(detail),
        // `verify_copy_streams` reads no duration today. A check that does would report it as
        // the check of an export without video does.
        AudioOutputMismatch::Duration { measured, expected } => ExportCommandError {
            detail,
            measured_duration_us: measured.map(duration_microseconds),
            expected_duration_us: Some(duration_microseconds(expected)),
            ..ExportCommandError::new(ExportErrorCode::AudioDurationMismatch)
        },
    })
}

/// Read the finished file of an export back through `probe`, and report a probe that fails as
/// [`verified_audio_output`] documents: a fault in the file is `outputStreamsMismatch` with
/// `detail`, a cancel is `canceled`, and a fault of ffprobe keeps its own code.
fn read_finished_output(
    probe: impl FnOnce() -> Result<OutputAudioProbe, ProbeError>,
    detail: &Option<String>,
) -> Result<OutputAudioProbe, ExportCommandError> {
    probe().map_err(|error| match error {
        ProbeError::ProcessFailed { .. } | ProbeError::Parse { .. } => {
            streams_mismatch(detail.clone())
        }
        ProbeError::Canceled => ExportCommandError::new(ExportErrorCode::Canceled),
        ProbeError::Spawn { .. } | ProbeError::TimedOut { .. } => map_reprobe_error(error),
    })
}

/// `outputStreamsMismatch` with `detail`: the finished file does not hold the planned streams.
fn streams_mismatch(detail: Option<String>) -> ExportCommandError {
    ExportCommandError {
        detail,
        ..ExportCommandError::new(ExportErrorCode::OutputStreamsMismatch)
    }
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
fn progress_event(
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

/// Translate the shared ffprobe mapping of `commands::media` into the export vocabulary.
///
/// The re-probe runs the same ffprobe the import ran, so it fails in the same four ways.
/// Reusing `map_probe_error` keeps one mapping from a `ProbeError` to a code, a diagnostic,
/// and an exit code, rather than letting a second copy drift away from it. The probe of a
/// finished file ([`read_finished_output`], for [`verified_audio_output`] and
/// [`verified_copy_streams`]) runs the same ffprobe through the same runner. It uses this mapping
/// only for a probe that cannot start or that
/// times out: an exit failure or a parse failure there is a wrong output, not a fault of the
/// source, and a cancel ends the run as canceled.
///
/// The timeout matters more here than it does on the import path. The run holds the single
/// export slot while the re-probe runs, so an unbounded probe would hold it for the rest of the
/// process's life, and every later export would wait behind it in the queue.
fn map_reprobe_error(error: ProbeError) -> ExportCommandError {
    let mapped = map_probe_error(error);
    let code = match mapped.code {
        ImportMediaErrorCode::FfprobeSpawnFailed => ExportErrorCode::FfprobeSpawnFailed,
        ImportMediaErrorCode::FfprobeProcessFailed => ExportErrorCode::FfprobeProcessFailed,
        ImportMediaErrorCode::FfprobeParseFailed => ExportErrorCode::FfprobeParseFailed,
        ImportMediaErrorCode::FfprobeTimedOut => ExportErrorCode::FfprobeTimedOut,
        // `map_probe_error` produces exactly the four codes above for the four ways a probe
        // fails. Its fifth variant, `Canceled`, comes only from a probe that holds a cancel
        // flag, and the re-probe and the output probe handle it before this mapping. This arm
        // is therefore unreachable. It reports rather than panics: a new probe failure mode
        // must not take an export worker down with it.
        _ => {
            debug_assert!(false, "map_probe_error produced an unexpected code");
            ExportErrorCode::FfprobeProcessFailed
        }
    };
    ExportCommandError {
        detail: mapped.detail,
        exit_code: mapped.exit_code,
        ..ExportCommandError::new(code)
    }
}

/// The event that reports `progress`, the progress of the check of the audio, for the run `run_id`
/// (ADR 097).
fn preparation_event(run_id: &str, progress: AudioCheckProgress) -> ExportEvent {
    ExportEvent::PreparationProgress {
        run_id: run_id.to_owned(),
        read_us: progress.read_us,
        total_us: progress.total_us,
    }
}

fn emit_failed(app: &tauri::AppHandle, run_id: &str, error: ExportCommandError) {
    emit_event(app, failed_event(run_id, error));
}

/// The `failed` event that reports `error`, field for field.
fn failed_event(run_id: &str, error: ExportCommandError) -> ExportEvent {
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
fn emit_event(app: &tauri::AppHandle, event: ExportEvent) {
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

fn path_to_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::ffmpeg::export::{
        AudioCut, OutputTiming, PlannedSegment, PlannedVideo, MAX_EXPORT_INPUTS,
    };
    use crate::ffmpeg::ExecutableOrigin;
    #[cfg(unix)]
    use crate::flv::test_support::{changed_recording, Config, Place, MONO_44K, STEREO_48K};
    use crate::settings::{
        AudioChannels, AudioSampleRateSetting, Container, FrameRateSetting, Quality, QualityKind,
        ResolutionSetting,
    };
    use crate::time::{FrameCount, TickCount};
    use std::cell::{Cell, RefCell};
    use std::fs;

    pub(in crate::commands) mod audio_source;
    mod changed_audio;
    mod changed_colors;
    pub(in crate::commands) mod changed_size;
    mod first_audio_frame;
    mod front_graphs;
    mod old_ffmpeg;

    fn sample_snapshot(frame: Option<u64>) -> ProgressSnapshot {
        ProgressSnapshot {
            frame,
            dup_frames: None,
            drop_frames: None,
            fps: Rational::new(30, 1),
            speed: Rational::new(2, 1),
            total_size: Some(4096),
            done: false,
        }
    }

    pub(crate) fn sample_preset(id: &str) -> Preset {
        Preset {
            id: id.to_owned(),
            name: "Test preset".to_owned(),
            container: Container::Mp4,
            default_streams: ExportStreams::VideoAndAudio,
            video_encoder: "libx264".to_owned(),
            audio_encoder: "aac".to_owned(),
            audio_bitrate: None,
            audio_sample_rate: AudioSampleRateSetting::Fixed(48_000),
            audio_channels: AudioChannels::Stereo,
            audio_gain_tenths_db: 0,
            adjust_audio_gain_by_default: false,
            quality: Quality {
                kind: QualityKind::Crf,
                value: 20,
            },
            resolution: ResolutionSetting::Source,
            frame_rate: FrameRateSetting::Source,
            pixel_format: "yuv420p".to_owned(),
            video_options: vec![],
            audio_options: vec![],
        }
    }

    pub(crate) fn sample_probe() -> MediaProbe {
        MediaProbe {
            format_names: vec!["mov".to_owned(), "mp4".to_owned()],
            format_long_name: Some("QuickTime / MOV".to_owned()),
            format_start_time: None,
            format_end_time: None,
            audio_only: false,
            video_codec: "h264".to_owned(),
            video_profile: Some("High".to_owned()),
            pixel_format: Some("yuv420p".to_owned()),
            bit_depth: Some(8),
            width: 1920,
            height: 1080,
            video_stream_index: 0,
            video_time_base: Rational::new(1, 90_000).unwrap(),
            video_start_pts: Some(Pts::new(0)),
            video_duration_ticks: Some(TickCount::new(900_000).unwrap()),
            approximate_duration_seconds: Some(10.0),
            avg_frame_rate: Some(Rational::new(30, 1).unwrap()),
            r_frame_rate: Some(Rational::new(30, 1).unwrap()),
            reported_frame_count: Some(FrameCount::new(300).unwrap()),
            sample_aspect_ratio: None,
            rotation: 0,
            has_display_matrix: false,
            video_end_pts: None,
            audio: None,
            audio_streams: Vec::new(),
            audio_stream_probes: Vec::new(),
        }
    }

    /// A read of the first audio packet that fails, so the values of the re-probe stand.
    pub(crate) fn first_packet_unread(
        _: &Path,
        _: &Path,
        _: u32,
        _: &AtomicBool,
    ) -> Result<Option<FirstAudioPacket>, ProbeError> {
        Err(ProbeError::ProcessFailed {
            code: Some(1),
            stderr: Vec::new(),
        })
    }

    /// A read of the first audio packet that reaches the end of the file without a packet of
    /// the stream: the stream holds no audio.
    fn no_first_packet(
        _: &Path,
        _: &Path,
        _: u32,
        _: &AtomicBool,
    ) -> Result<Option<FirstAudioPacket>, ProbeError> {
        Ok(None)
    }

    /// A read of the gaps inside the audio stream that finds none.
    pub(crate) fn no_audio_gaps(
        _: &Path,
        _: &Path,
        _: &AudioGapRead<'_>,
        _: &AtomicBool,
    ) -> Result<AudioFrames, ProbeError> {
        Ok(AudioFrames::default())
    }

    /// The option probe of ADR 055 on FFmpeg 7.0 and later: `-/filter_complex`.
    pub(crate) fn slash_graph_file(
        _: &Path,
        _: &WorkDirectory,
        _: &AtomicBool,
    ) -> Result<GraphFileOption, GraphFileProbeError> {
        Ok(GraphFileOption::Slash)
    }

    /// A probe of the graphs in front that a test expects never to run, because no command needs
    /// such a graph (ADR 098).
    pub(crate) fn no_front_graphs(
        _: &Path,
        _: GraphFileOption,
        _: &WorkDirectory,
        _: &AtomicBool,
    ) -> Result<FrontGraphSupport, GraphFileProbeError> {
        panic!("this job must not ask for graphs in front of its inputs")
    }

    /// The answer of the probe of ADR 102 for an `ffmpeg` without a fault.
    fn no_fault(
        _: Fault,
        _: &Path,
        _: &WorkDirectory,
        _: &AtomicBool,
    ) -> Result<bool, GraphFileProbeError> {
        Ok(false)
    }

    /// A read of the sample rate that a test expects never to run.
    pub(crate) fn sample_rate_not_read(
        _: &Path,
        _: &Path,
        _: u64,
        _: u32,
        _: &AtomicBool,
    ) -> Result<Option<u32>, ProbeError> {
        unreachable!("the re-probe reported a sample rate, or no packet gave a position")
    }

    fn sample_plan() -> ExportPlan {
        ExportPlan {
            sources: vec![crate::ffmpeg::export::PlannedSource {
                path: PathBuf::from("/media/source.mp4"),
                video_stream_index: 0,
                video_lead_ticks: 22_500,
                fit: None,
                audio: None,
                flv_input: None,
            }],
            video: Some(PlannedVideo {
                timing: OutputTiming::ConstantFrameRate(Rational::new(30, 1).unwrap()),
                canvas: None,
                encoder: "libx264".to_owned(),
                quality: Quality {
                    kind: QualityKind::Crf,
                    value: 20,
                },
                pixel_format: "yuv420p".to_owned(),
                options: vec![],
                expected_frames: Some(30),
            }),
            audio: None,
            segments: vec![PlannedSegment {
                source: 0,
                in_pts: Pts::new(0),
                out_pts: Pts::new(90_000),
                seek_seconds: None,
                audio_in_tick: None,
                audio_out_tick: None,
                frames: Some(30),
                rounds_end_up: false,
                keeps_graph: false,
                audio_cuts: vec![],
            }],
            container: Container::Mp4,
            total_duration: Rational::new(1, 1).unwrap(),
            copied_audio: None,
            audio_copy_refusal: None,
            kept_silence_waits: false,
        }
    }

    pub(crate) struct TestDirectory {
        pub(crate) path: PathBuf,
    }

    impl TestDirectory {
        pub(crate) fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "quipclip-export-command-{}-{}",
                std::process::id(),
                next_run_id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    /// The ffmpeg and the ffprobe of this machine, or `None`, in which case the test does
    /// nothing.
    pub(crate) fn real_tools() -> Option<(PathBuf, PathBuf)> {
        let mut directories: Vec<PathBuf> = std::env::var_os("PATH")
            .map(|path| std::env::split_paths(&path).collect())
            .unwrap_or_default();
        directories.push(PathBuf::from("/opt/homebrew/bin"));
        directories.push(PathBuf::from("/usr/local/bin"));
        let suffix = if cfg!(windows) { ".exe" } else { "" };
        directories.into_iter().find_map(|directory| {
            let ffmpeg = directory.join(format!("ffmpeg{suffix}"));
            let ffprobe = directory.join(format!("ffprobe{suffix}"));
            (ffmpeg.is_file() && ffprobe.is_file()).then_some((ffmpeg, ffprobe))
        })
    }

    /// Write an FLV of 4 s of H.264 at `size`, with a keyframe each second, and AAC at `rate`,
    /// made by ffmpeg.
    pub(crate) fn write_real_flv(ffmpeg: &Path, path: &Path, size: &str, rate: u32) {
        write_real_flv_of(ffmpeg, path, size, rate, 4);
    }

    /// [`write_real_flv`] of `seconds` seconds.
    fn write_real_flv_of(ffmpeg: &Path, path: &Path, size: &str, rate: u32, seconds: u32) {
        let status = crate::procutil::command_without_console(ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
            ])
            .arg(format!("testsrc2=size={size}:rate=30"))
            .args(["-f", "lavfi", "-i"])
            .arg(format!("sine=frequency=440:sample_rate={rate}"))
            .args(["-t", &seconds.to_string()])
            .args([
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-g",
                "30",
                "-c:a",
                "aac",
                "-f",
                "flv",
            ])
            .arg(path)
            .status()
            .unwrap();
        assert!(status.success());
    }

    /// The input of the slice of `source` from its keyframe at 2 s, with the head of `head_of`
    /// written to the directory `name` of `directory`, which stands for the work directory, and
    /// the path of that directory.
    fn real_input(
        directory: &TestDirectory,
        name: &str,
        source: &Path,
        head_of: &Path,
    ) -> (FlvInput, PathBuf) {
        let reader = crate::flv::FlvSource::open(source, None).unwrap();
        let offset = reader.locate(2_000, None).unwrap().0.keyframe.offset;
        let head = crate::flv::FlvSource::open(head_of, None).unwrap();
        let head_offset = if head_of == source {
            offset
        } else {
            head.head().first_frame_offset
        };
        let work_directory = directory.path.join(name);
        fs::create_dir_all(&work_directory).unwrap();
        let size = fs::metadata(source).unwrap().len();
        let input = FlvInput {
            first_frame_offset: reader.head().first_frame_offset,
            ..FlvInput::with_one_head(0, size, &[offset, offset])
        };
        fs::write(
            input.slices[0].head_path(&work_directory),
            head.head_bytes_at(head_offset),
        )
        .unwrap();
        (input, work_directory)
    }

    /// The answer of a search for an FLV input, without its reader.
    fn input_alone(
        found: Result<Option<LocatedFlvInput>, ExportCommandError>,
    ) -> Result<Option<FlvInput>, ExportCommandError> {
        Ok(found?.map(|located| located.input))
    }

    /// The checks of the slices of `source`, whose heads are in `work`. They read the audio stream
    /// 1 when `reads_audio`.
    fn slice_checks<'a>(
        ffprobe: &'a Path,
        work: &'a Path,
        source: &'a Path,
        probe: &'a MediaProbe,
        reads_audio: bool,
        cancel: &'a AtomicBool,
    ) -> SliceChecks<'a> {
        SliceChecks {
            ffprobe,
            work_directory: work,
            source,
            probe,
            audio: reads_audio.then_some(1),
            any_size_after_scan: false,
            has_other_size: false,
            crops_on_the_left: &|| false,
            cancel,
            left: ffmpeg::PROBE_TIMEOUT,
        }
    }

    /// The first check of each slice of `input`.
    fn first_check(mut checks: SliceChecks<'_>, input: &FlvInput) -> Result<(), SliceCheck> {
        let slices = input.slices.iter().cloned().collect();
        check_slices(input, &slices, |input, slice| checks.first(input, slice))
    }

    /// The second check of each slice of `input`.
    fn second_check(mut checks: SliceChecks<'_>, input: &FlvInput) -> Result<(), SliceCheck> {
        let slices = input.slices.iter().cloned().collect();
        check_slices(input, &slices, |input, slice| checks.second(input, slice))
    }

    #[test]
    fn the_slice_check_refuses_a_slice_that_decodes_with_the_configuration_of_another_part() {
        let Some((ffmpeg, ffprobe)) = real_tools() else {
            return;
        };
        let directory = TestDirectory::new();
        let wide = directory.path.join("wide.flv");
        let small = directory.path.join("small.flv");
        write_real_flv(&ffmpeg, &wide, "320x180", 48_000);
        write_real_flv(&ffmpeg, &small, "160x90", 48_000);
        let probe = ffmpeg::probe_media(&ffprobe, &small).unwrap();
        assert!(probe.audio.is_some());
        let cancel = AtomicBool::new(false);

        let (own, own_work) = real_input(&directory, "own", &small, &small);
        let checks_in = |work| slice_checks(&ffprobe, work, &small, &probe, true, &cancel);
        assert!(first_check(checks_in(&own_work), &own).is_ok());
        assert!(second_check(checks_in(&own_work), &own).is_ok());

        // The head of another recording holds the decoder configuration of another picture
        // size, as the head of a file holds before a reconnect that no read has seen.
        let (foreign, foreign_work) = real_input(&directory, "foreign", &small, &wide);
        for refused in [
            first_check(checks_in(&foreign_work), &foreign),
            second_check(checks_in(&foreign_work), &foreign),
        ] {
            let Err(SliceCheck::Refused { offset, .. }) = refused else {
                panic!("the slice with the head of another picture was not refused");
            };
            assert_eq!(offset, foreign.slices[0].offset);
        }

        cancel.store(true, Ordering::SeqCst);
        for canceled in [
            first_check(checks_in(&own_work), &own),
            second_check(checks_in(&own_work), &own),
        ] {
            assert!(matches!(canceled, Err(SliceCheck::Canceled)));
        }
    }

    #[test]
    fn only_a_head_from_a_scan_can_give_the_pictures_another_size() {
        let Some((ffmpeg, ffprobe)) = real_tools() else {
            return;
        };
        // Both sizes have the same coded pictures, and the decoder cuts off other rows.
        let directory = TestDirectory::new();
        let high = directory.path.join("high.flv");
        let low = directory.path.join("low.flv");
        write_real_flv(&ffmpeg, &high, "160x96", 48_000);
        write_real_flv(&ffmpeg, &low, "160x82", 48_000);
        let probe = ffmpeg::probe_media(&ffprobe, &high).unwrap();
        let cancel = AtomicBool::new(false);

        // The head is from an earlier change, and no read has seen the later one.
        let (old, work) = real_input(&directory, "old", &high, &low);
        let checks = || slice_checks(&ffprobe, &work, &high, &probe, false, &cancel);
        let start = checks()
            .decode(&old, &old.slices[0], None, CHECKED_VIDEO_PACKETS)
            .unwrap();
        assert!(start.clean);
        assert_eq!(start.picture, Some((160, 82)));

        let export = || SliceChecks {
            any_size_after_scan: true,
            ..checks()
        };
        for refused in [
            first_check(checks(), &old),
            first_check(export(), &old),
            // A caller that reads no sizes needs a picture of the size of the probe.
            second_check(checks(), &old),
        ] {
            assert!(matches!(refused, Err(SliceCheck::Refused { .. })));
        }
        assert!(second_check(export(), &old).is_ok());
    }

    #[test]
    fn the_slice_check_refuses_audio_that_decodes_with_the_rate_of_another_part() {
        let Some((ffmpeg, ffprobe)) = real_tools() else {
            return;
        };
        // The same picture, so the video decodes cleanly with either head. A raw AAC frame does
        // not carry its rate, so the audio decodes with no error at the rate of the head. A file
        // that starts at 44100 Hz has that rate in the head of its start. After a change to 48000
        // Hz that no read has seen, the tags of a slice advance by 1024 samples at 48000 Hz.
        let directory = TestDirectory::new();
        let low = directory.path.join("low.flv");
        let high = directory.path.join("high.flv");
        write_real_flv(&ffmpeg, &low, "160x90", 44_100);
        write_real_flv(&ffmpeg, &high, "160x90", 48_000);
        let cancel = AtomicBool::new(false);
        // The probe reads the start of the file, so it has the rate of that start. A slice behind
        // the change passes with its own head all the same: the check takes the rate of the slice,
        // and it does not look at the count of the channels (ADR 098).
        let mut probe = ffmpeg::probe_media(&ffprobe, &low).unwrap();
        let audio = probe.audio.as_mut().unwrap();
        assert_eq!((audio.sample_rate, audio.channels), (Some(44_100), Some(1)));
        audio.channels = Some(2);
        let checks_in =
            |work, reads_audio| slice_checks(&ffprobe, work, &high, &probe, reads_audio, &cancel);
        let (own, own_work) = real_input(&directory, "own", &high, &high);
        let passed = first_check(checks_in(&own_work, true), &own);
        assert!(passed.is_ok(), "{passed:?}");
        let (foreign, foreign_work) = real_input(&directory, "foreign", &high, &low);
        let Err(SliceCheck::Refused { reason, .. }) =
            first_check(checks_in(&foreign_work, true), &foreign)
        else {
            panic!("the slice with the head of another rate was not refused");
        };
        // The picture decodes cleanly, so the timing of the audio refused the slice.
        assert!(reason.contains("picture true, audio false"), "{reason}");
        // An export without audio does not check it.
        assert!(first_check(checks_in(&foreign_work, false), &foreign).is_ok());
        // Behind a complete scan, the times of the audio do not count.
        assert!(second_check(checks_in(&foreign_work, true), &foreign).is_ok());
    }

    #[test]
    fn a_damaged_audio_packet_does_not_refuse_the_second_check() {
        use crate::flv::tag::TagKind;
        let Some((ffmpeg, ffprobe)) = real_tools() else {
            return;
        };
        let directory = TestDirectory::new();
        let source = directory.path.join("damaged.flv");
        write_real_flv(&ffmpeg, &source, "160x90", 48_000);
        let probe = ffmpeg::probe_media(&ffprobe, &source).unwrap();
        // Damage the first audio frame of the slice from 2 s, and keep its tag and its two bytes in
        // front of the packet.
        let reader = crate::flv::FlvSource::open(&source, None).unwrap();
        let keyframe = reader.locate(2_000, None).unwrap().0.keyframe;
        let mut tag = reader.tag_at(keyframe.offset).unwrap().unwrap();
        while tag.header.kind != TagKind::Audio {
            tag = reader.tag_at(tag.end()).unwrap().unwrap();
        }
        let mut bytes = fs::read(&source).unwrap();
        bytes[tag.offset as usize + 13..tag.end() as usize - 4].fill(0xFF);
        fs::write(&source, bytes).unwrap();

        let (input, work) = real_input(&directory, "own", &source, &source);
        let cancel = AtomicBool::new(false);
        for reads_audio in [true, false] {
            let checks = || slice_checks(&ffprobe, &work, &source, &probe, reads_audio, &cancel);
            // ffprobe decodes the audio to find the streams, so it reports the packet in each run.
            let first = first_check(checks(), &input);
            assert!(
                matches!(first, Err(SliceCheck::Refused { .. })),
                "{first:?}"
            );
            let second = second_check(checks(), &input);
            assert!(second.is_ok(), "{second:?}");
        }
    }

    #[test]
    fn the_second_check_refuses_a_slice_without_an_audio_stream_only_when_the_job_reads_audio() {
        let Some((ffmpeg, ffprobe)) = real_tools() else {
            return;
        };
        let directory = TestDirectory::new();
        let source = directory.path.join("source.flv");
        let silent = directory.path.join("silent.flv");
        write_real_flv(&ffmpeg, &source, "160x90", 48_000);
        let status = crate::procutil::command_without_console(&ffmpeg)
            .args(["-v", "error", "-i"])
            .arg(&source)
            .args(["-an", "-c", "copy"])
            .arg(&silent)
            .status()
            .unwrap();
        assert!(status.success());
        // The probe of the file found the audio stream 1, and this part of the file has no audio.
        let probe = ffmpeg::probe_media(&ffprobe, &source).unwrap();
        assert_eq!(probe.audio.as_ref().map(|audio| audio.index), Some(1));
        let cancel = AtomicBool::new(false);
        let (input, work) = real_input(&directory, "silent", &silent, &silent);
        let checks =
            |reads_audio| slice_checks(&ffprobe, &work, &silent, &probe, reads_audio, &cancel);
        let Err(SliceCheck::Refused { offset, reason }) = second_check(checks(true), &input) else {
            panic!("the slice without an audio stream was not refused");
        };
        assert_eq!(offset, input.slices[0].offset);
        assert!(reason.contains("has no audio stream 1"), "{reason}");
        let passed = second_check(checks(false), &input);
        assert!(passed.is_ok(), "{passed:?}");
    }

    #[test]
    fn the_audio_gaps_read_through_the_slices_agree_with_the_read_by_seek() {
        let Some((ffmpeg, ffprobe)) = real_tools() else {
            return;
        };
        let directory = TestDirectory::new();
        let source = directory.path.join("source.flv");
        write_real_flv(&ffmpeg, &source, "160x90", 48_000);
        let (input, work_directory) = real_input(&directory, "own", &source, &source);
        let ranges = [
            (Rational::new(5, 2).unwrap(), Rational::new(3, 1).unwrap()),
            (Rational::new(2, 1).unwrap(), Rational::new(5, 2).unwrap()),
        ];
        let read = |flv: Option<(&FlvInput, &Path)>| {
            ffmpeg::probe_audio_gaps(
                &ffprobe,
                &source,
                &AudioGapRead {
                    stream_index: 1,
                    sample_rate: 48_000,
                    ranges: &ranges.map(|(start, end)| (Some(start), end)),
                    counted: &ranges.map(|(start, end)| (Some(start), end)),
                    input_ends: &[],
                    min_gap: Rational::new(1, 100).unwrap(),
                    flv,
                    timeout: ffmpeg::PROBE_TIMEOUT,
                    check: &SourceCheck::alone(&ranges.map(|(start, end)| (Some(start), end))),
                },
                &AtomicBool::new(false),
            )
            .unwrap()
        };
        // The plan counts a gap whose end lies inside a segment. A continuous tone has none
        // either way. The read of a slice starts at its keyframe, before the seek of the other
        // read lands, so the first frame that each read finds can differ.
        let inside = |gaps: Vec<ffmpeg::AudioGap>| -> Vec<ffmpeg::AudioGap> {
            gaps.into_iter()
                .filter(|gap| {
                    ranges
                        .iter()
                        .any(|(start, end)| gap.to > *start && gap.to < *end)
                })
                .collect()
        };
        let by_slices = read(Some((&input, &work_directory)));
        assert!(!by_slices.gaps.is_empty(), "the read found the first frame");
        // The read stops at the first packet at or after the end of the last range, 3 s.
        assert!(by_slices
            .end
            .is_some_and(|end| end >= Rational::new(3, 1).unwrap()));
        assert_eq!(inside(by_slices.gaps), vec![]);
        assert_eq!(inside(read(None).gaps), vec![]);
    }

    #[test]
    fn an_flv_source_gets_its_slices_and_a_cancel_ends_the_run() {
        let Some((ffmpeg, ffprobe)) = real_tools() else {
            return;
        };
        let directory = TestDirectory::new();
        let source = directory.path.join("source.flv");
        write_real_flv(&ffmpeg, &source, "160x90", 48_000);
        let probe = ffmpeg::probe_media(&ffprobe, &source).unwrap();
        let tb = probe.video_time_base;
        // In points at 3.5 s and 1 s, in that concat order, in the time base of the probe.
        let at = |millis: i64| Pts::new(millis * tb.den() / (1_000 * tb.num()));
        let request = ExportRequestWire {
            sources: vec![ExportSourceWire {
                id: "source".to_owned(),
                path: source.to_string_lossy().into_owned(),
                expected_revision: None,
                audio_stream: None,
                audio_only: false,
            }],
            pieces: vec![
                ExportPieceWire {
                    source_id: "source".to_owned(),
                    in_pts: at(3_500),
                    out_pts: at(3_900),
                },
                ExportPieceWire {
                    source_id: "source".to_owned(),
                    in_pts: at(1_000),
                    out_pts: at(1_500),
                },
            ],
            segment_count: 1,
            output_path: directory
                .path
                .join("out.mp4")
                .to_string_lossy()
                .into_owned(),
            preset: sample_preset("active"),
            streams: ExportStreams::VideoAndAudio,
            audio_mode: ExportAudioMode::Encode,
            new_batch: false,
            adjusted_audio_gain_tenths_db: None,
        };
        let cache_root = directory.path.join("cache");
        let work = WorkDirectory::create(
            &app_cache::work_directory(&cache_root),
            EXPORT_WORK_DIRECTORY,
        )
        .unwrap();
        let windows = PreviewWindows::default();
        let pieces = resolve_request(request.plan_scope()).unwrap().pieces;
        let inputs: Vec<_> = pieces.into_iter().map(|piece| vec![piece]).collect();
        let run = |probe: &MediaProbe, cancel: &AtomicBool| {
            input_alone(flv_input_for(
                &ffprobe,
                &source,
                probe,
                &inputs,
                request.streams,
                FlvPlace {
                    cache_directory: &cache_root,
                    work_directory: &work,
                    source_index: 2,
                    next_head: 3,
                    expected: None,
                    strict_revision: false,
                    scan_clock: None,
                    fits_pictures: false,
                    proves_heads: false,
                    crops_on_the_left: &|| false,
                },
                &windows,
                cancel,
            ))
        };
        // Both seek positions lie before the first keyframe, so both slices start at the first
        // frame of the file, which needs no check.
        let input = run(&probe, &AtomicBool::new(false)).unwrap().unwrap();
        assert_eq!(input.offsets(), [input.first_frame_offset; 2]);
        assert_eq!(input.head_names(), ["h2.flv"; 2]);
        assert!(work.file_path("h2.flv").is_file());

        let mut not_flv = probe.clone();
        not_flv.format_names = vec!["mov".to_owned()];
        assert_eq!(run(&not_flv, &AtomicBool::new(false)).unwrap(), None);

        let canceled = run(&probe, &AtomicBool::new(true));
        assert!(matches!(
            canceled,
            Err(ExportCommandError {
                code: ExportErrorCode::Canceled,
                ..
            })
        ));
    }

    #[test]
    fn the_slice_check_skips_the_slice_from_the_first_frame_of_the_file() {
        // A recording that starts in the middle of a GOP has no picture in its first frame,
        // and the head holds the configurations of the start of the file. The check runs no
        // process for that slice, so even a missing ffprobe passes.
        let directory = TestDirectory::new();
        let probe = sample_probe_with_audio();
        let ffprobe = directory.path.join("no-ffprobe");
        let source = Path::new("/media/live.flv");
        let cancel = AtomicBool::new(false);
        let checks = || slice_checks(&ffprobe, &directory.path, source, &probe, true, &cancel);
        let input = FlvInput::with_one_head(0, 1_000, &[13, 13]);
        assert!(first_check(checks(), &input).is_ok());
        assert!(second_check(checks(), &input).is_ok());
        // An ffprobe that does not start says nothing about a slice.
        let later = FlvInput::with_one_head(0, 1_000, &[13, 500]);
        for checked in [
            first_check(checks(), &later),
            second_check(checks(), &later),
        ] {
            assert!(matches!(checked, Err(SliceCheck::NoAnswer(_))));
        }
    }

    /// An FLV source of an export with one source.
    #[cfg(unix)]
    struct FlvRun {
        directory: TestDirectory,
        source: PathBuf,
        cache: PathBuf,
        work: WorkDirectory,
        windows: PreviewWindows,
        probe: MediaProbe,
        cancel: AtomicBool,
    }

    #[cfg(unix)]
    impl FlvRun {
        fn new(bytes: &[u8]) -> Self {
            let directory = TestDirectory::new();
            let source = directory.path.join("live.flv");
            fs::write(&source, bytes).unwrap();
            let cache = directory.path.join("cache");
            let parent = app_cache::work_directory(&cache);
            Self {
                work: WorkDirectory::create(&parent, EXPORT_WORK_DIRECTORY).unwrap(),
                directory,
                source,
                cache,
                windows: PreviewWindows::default(),
                probe: recording_probe(),
                cancel: AtomicBool::new(false),
            }
        }

        fn place<'a>(&'a self, scan_clock: Option<&'a PreparationStageCell>) -> FlvPlace<'a> {
            FlvPlace {
                cache_directory: &self.cache,
                work_directory: &self.work,
                source_index: 0,
                next_head: 1,
                expected: None,
                strict_revision: false,
                scan_clock,
                fits_pictures: false,
                proves_heads: false,
                crops_on_the_left: &|| false,
            }
        }

        fn checks<'a>(&'a self, ffprobe: &'a Path, reads_audio: bool) -> SliceChecks<'a> {
            let work = self.work.path();
            slice_checks(
                ffprobe,
                work,
                &self.source,
                &self.probe,
                reads_audio,
                &self.cancel,
            )
        }

        /// The audio configuration in the head `name`, whose last tag it is.
        fn audio_of(&self, name: &str) -> [u8; 2] {
            let head = fs::read(self.work.file_path(name)).unwrap();
            let config = &head[head.len() - 6..head.len() - 4];
            [config[0], config[1]]
        }
    }

    /// Pieces of one FLV source, each of one second from one of `starts`, in seconds. The slice of
    /// a piece starts at the keyframe in front of its start less 5 s.
    #[cfg(unix)]
    fn flv_pieces(starts: &[i64]) -> Vec<SegmentBoundary> {
        let piece = |start: &i64| SegmentBoundary {
            source: 0,
            in_pts: Pts::new(start * 1_000),
            out_pts: Pts::new((start + 1) * 1_000),
        };
        starts.iter().map(piece).collect()
    }

    /// The pieces of [`flv_pieces`], each with an input of its own.
    #[cfg(unix)]
    fn flv_inputs(starts: &[i64]) -> Vec<Vec<SegmentBoundary>> {
        let pieces = flv_pieces(starts).into_iter();
        pieces.map(|piece| vec![piece]).collect()
    }

    /// An ffprobe for the checks of the slices of a recording with [`recording_probe`]. It records
    /// the arguments of each run. Each slice passes both checks, but a run whose number `answers`
    /// names executes its shell commands instead.
    #[cfg(unix)]
    struct FakeProbe {
        path: PathBuf,
    }

    #[cfg(unix)]
    impl FakeProbe {
        /// The answer of a slice that does not decode.
        const NO_PICTURE: &'static str = "echo 0,video; echo 1,audio,48000";

        fn new(directory: &Path, answers: &[(usize, &str)]) -> Self {
            use std::os::unix::fs::PermissionsExt;
            let path = directory.join("ffprobe");
            let own: String = answers
                .iter()
                .map(|(run, commands)| format!("{run}) {commands}; exit;;\n"))
                .collect();
            let audio: String = [
                "2.008", "2.029", "2.051", "2.072", "2.093", "2.115", "2.136", "2.157",
            ]
            .iter()
            .map(|time| format!("echo audio,1,{time},1024; "))
            .collect();
            let script = format!(
                "#!/bin/sh\n\
                 echo \"$*\" >> \"$0.runs\"\n\
                 case $(($(wc -l < \"$0.runs\"))) in\n{own}esac\n\
                 case \"$*\" in\n\
                 *nb_samples*) echo video,0,2.000,1920,1080; {audio}echo 0,video; echo 1,audio,48000;;\n\
                 *) echo 0,video; echo 1,audio;;\n\
                 esac\n"
            );
            fs::write(&path, script).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            Self { path }
        }

        /// What each run asked: `both` streams of the first check, the `picture` alone, or the
        /// `streams`, with the start of the slice and the name of its head.
        fn runs(&self) -> Vec<(&'static str, u64, String)> {
            let runs = fs::read_to_string(self.path.with_file_name("ffprobe.runs"));
            let of_line = |line: &str| {
                let kind = if line.contains("-select_streams") {
                    "picture"
                } else if line.contains("nb_samples") {
                    "both"
                } else {
                    "streams"
                };
                let (head, slice) = line.split_once("|subfile,,start,").unwrap();
                let head = head.rsplit('/').next().unwrap().to_owned();
                (
                    kind,
                    slice.split(',').next().unwrap().parse().unwrap(),
                    head,
                )
            };
            runs.unwrap_or_default().lines().map(of_line).collect()
        }

        /// The question and the start of each run.
        fn questions(&self) -> Vec<(&'static str, u64)> {
            let runs = self.runs().into_iter();
            runs.map(|(kind, start, _)| (kind, start)).collect()
        }
    }

    /// A scan that a test expects never to run.
    #[cfg(unix)]
    fn no_scan(
        _: &mut LocatedFlvInput,
        _: &FlvInputRequest<'_>,
    ) -> Result<BTreeSet<u64>, FlvInputFallback> {
        unreachable!("this export starts no scan")
    }

    #[cfg(unix)]
    #[test]
    fn behind_a_scan_only_the_slices_without_a_pass_and_with_a_new_head_are_checked_again() {
        let (bytes, keys) = changed_recording(100, &[]);
        // The slices start at the keyframes 0, 2, 4 and 6. The first one is the start of the file,
        // and the last one belongs to an input of two pieces.
        let mut inputs = flv_inputs(&[6, 9, 13, 17]);
        inputs[3].append(&mut flv_pieces(&[19]));
        for (changed, again) in [
            (vec![], vec![4, 6]),
            // The first check accepted the slice at the keyframe 2, and then its head changed.
            (vec![0, 2, 6], vec![2, 4, 6]),
        ] {
            for reads_audio in [true, false] {
                let run = FlvRun::new(&bytes);
                // The second run refuses the slice at the keyframe 4, so the first check ends
                // there.
                let ffprobe = FakeProbe::new(&run.directory.path, &[(2, FakeProbe::NO_PICTURE)]);
                let input = input_alone(flv_input_with(
                    run.checks(&ffprobe.path, reads_audio),
                    &inputs,
                    run.place(None),
                    &run.windows,
                    Some(|_: &mut LocatedFlvInput, _: &FlvInputRequest<'_>| {
                        Ok(changed.iter().map(|key| keys[*key]).collect())
                    }),
                ))
                .unwrap()
                .expect("the slices pass the second check");
                assert_eq!(input.offsets(), [0, 2, 4, 6].map(|key| keys[key]));
                let first = if reads_audio { "both" } else { "picture" };
                let mut expected = vec![(first, keys[2]), (first, keys[4])];
                for key in &again {
                    expected.push(("picture", keys[*key]));
                    if reads_audio {
                        expected.push(("streams", keys[*key]));
                    }
                }
                assert_eq!(ffprobe.questions(), expected);
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn each_input_has_the_slice_of_its_earliest_piece() {
        // The audio changes at 10 s, so slices on the two sides of the change have two heads.
        let change = (5, Place::InFrontOfKey, Config::Audio(MONO_44K));
        let (bytes, keys) = changed_recording(100, &[change]);
        // The slices of the pieces alone would start at the keyframes 6, 2, 4 and 7. The earliest
        // piece of an input is not always its first one.
        for (inputs, gops, heads) in [
            (vec![flv_pieces(&[17, 9, 13, 19])], vec![2], vec!["h0.flv"]),
            (
                vec![flv_pieces(&[17, 19]), flv_pieces(&[13, 9])],
                vec![6, 2],
                vec!["h1.flv", "h0.flv"],
            ),
        ] {
            for reads_audio in [true, false] {
                let run = FlvRun::new(&bytes);
                let ffprobe = FakeProbe::new(&run.directory.path, &[]);
                let input = input_alone(flv_input_with(
                    run.checks(&ffprobe.path, reads_audio),
                    &inputs,
                    run.place(None),
                    &run.windows,
                    Some(no_scan),
                ));
                let input = input.unwrap().expect("each slice passes the first check");
                let mut offsets: Vec<u64> = gops.iter().map(|&gop| keys[gop]).collect();
                assert_eq!(input.offsets(), offsets);
                assert_eq!(input.head_names(), heads);
                // The check looks at each slice, in the order of the offsets.
                offsets.sort_unstable();
                let kind = if reads_audio { "both" } else { "picture" };
                let checked: Vec<_> = offsets.iter().map(|&offset| (kind, offset)).collect();
                assert_eq!(ffprobe.questions(), checked);
            }
        }
    }

    /// The answer for the two slices of the pieces from `starts` ([`flv_pieces`]) of an export that
    /// reads the audio, with the answers of [`FakeProbe`] and with `scan`.
    #[cfg(unix)]
    fn input_of_two_slices(
        run: &FlvRun,
        ffprobe: &FakeProbe,
        starts: [i64; 2],
        left: Duration,
        scan: impl FnOnce(
            &mut LocatedFlvInput,
            &FlvInputRequest<'_>,
        ) -> Result<BTreeSet<u64>, FlvInputFallback>,
    ) -> Result<Option<FlvInput>, ExportCommandError> {
        input_alone(flv_input_with(
            SliceChecks {
                left,
                ..run.checks(&ffprobe.path, true)
            },
            &flv_inputs(&starts),
            run.place(None),
            &run.windows,
            Some(scan),
        ))
    }

    #[cfg(unix)]
    #[test]
    fn a_slice_that_the_second_check_refuses_keeps_the_input_seek() {
        let (bytes, keys) = changed_recording(100, &[]);
        let limit = ffmpeg::PROBE_TIMEOUT;
        for (third, fourth, asked) in [
            (FakeProbe::NO_PICTURE, ":", 3),
            ("exit 1", ":", 3),
            // The picture is good, and the slice has no audio stream.
            ("echo video,0,2.0,1920,1080", "echo 0,video", 4),
        ] {
            let run = FlvRun::new(&bytes);
            // The first check fails on the second slice, by its times of the audio alone.
            let answers = [(2, BAD_AUDIO), (3, third), (4, fourth)];
            let ffprobe = FakeProbe::new(&run.directory.path, &answers);
            let input =
                input_of_two_slices(&run, &ffprobe, [9, 13], limit, |_, _| Ok(BTreeSet::new()));
            assert_eq!(input, Ok(None));
            let mut questions = vec![
                ("both", keys[2]),
                ("both", keys[4]),
                ("picture", keys[4]),
                ("streams", keys[4]),
            ];
            questions.truncate(asked);
            assert_eq!(ffprobe.questions(), questions);
        }
    }

    /// The answer of a slice whose audio does not fit the rate of its head.
    #[cfg(unix)]
    const BAD_AUDIO: &str = "echo video,0,2.0,1920,1080; \
                             echo audio,1,2.0,1024; echo audio,1,2.023,1024; \
                             echo audio,1,2.046,1024; echo audio,1,2.07,1024; \
                             echo audio,1,2.093,1024; echo audio,1,2.116,1024; \
                             echo 1,audio,48000";

    #[cfg(unix)]
    #[test]
    fn a_scan_that_gives_no_answer_keeps_the_input_seek_and_a_stop_in_it_ends_the_run() {
        let (bytes, _) = changed_recording(100, &[]);
        for reason in [
            FlvInputFallback::ScanIncomplete(500),
            FlvInputFallback::ScanTimedOut(Duration::from_secs(31)),
            FlvInputFallback::Unreadable("the share is gone".to_owned()),
            FlvInputFallback::StreamOrder,
            FlvInputFallback::Canceled,
        ] {
            let run = FlvRun::new(&bytes);
            // A process that fails says that the slice cannot be read, so the scan follows.
            let ffprobe = FakeProbe::new(&run.directory.path, &[(1, "exit 1")]);
            let canceled = reason == FlvInputFallback::Canceled;
            let limit = ffmpeg::PROBE_TIMEOUT;
            let answer = input_of_two_slices(&run, &ffprobe, [9, 13], limit, |_, _| Err(reason));
            match answer {
                Err(error) => assert!(canceled && error.code == ExportErrorCode::Canceled),
                Ok(input) => assert!(!canceled && input.is_none()),
            }
            // No second check follows.
            assert_eq!(ffprobe.runs().len(), 1);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_first_check_without_an_answer_starts_no_scan() {
        let (bytes, _) = changed_recording(100, &[]);
        // The time of the checks is over.
        let run = FlvRun::new(&bytes);
        let ffprobe = FakeProbe::new(&run.directory.path, &[(1, "exec /bin/sleep 60")]);
        let limit = Duration::from_millis(200);
        let answer = input_of_two_slices(&run, &ffprobe, [9, 13], limit, no_scan);
        assert_eq!(answer, Ok(None));
        // ffprobe does not start.
        let run = FlvRun::new(&bytes);
        let missing = FakeProbe {
            path: run.directory.path.join("no-ffprobe"),
        };
        let answer = input_of_two_slices(&run, &missing, [9, 13], ffmpeg::PROBE_TIMEOUT, no_scan);
        assert_eq!(answer, Ok(None));
    }

    #[cfg(unix)]
    #[test]
    fn a_refusal_without_time_for_the_second_check_starts_no_scan() {
        let (bytes, _) = changed_recording(100, &[]);
        let run = FlvRun::new(&bytes);
        // The process ends at once and refuses the slice. Its child holds the pipe open until the
        // time of the checks is over, so the answer comes too late.
        let late = format!("/bin/sleep 3 & {}", FakeProbe::NO_PICTURE);
        let ffprobe = FakeProbe::new(&run.directory.path, &[(1, &*late)]);
        let limit = Duration::from_secs(2);
        let answer = input_of_two_slices(&run, &ffprobe, [9, 13], limit, no_scan);
        assert_eq!(answer, Ok(None));
        assert_eq!(ffprobe.runs().len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_stop_in_a_run_of_ffprobe_that_still_answers_ends_the_run() {
        let (bytes, _) = changed_recording(100, &[]);
        let run = FlvRun::new(&bytes);
        // The process ends at once and refuses the slice. Its child holds the pipe open until the
        // Stop came, and it also ends when no Stop comes.
        let child = "(/bin/sleep 0.5; : > \"$0.waits\"; round=0; \
                     until [ -e \"$0.stopped\" ] || [ $round -ge 1000 ]; \
                     do round=$((round + 1)); /bin/sleep 0.02; done) &";
        let late = format!("{child} {}", FakeProbe::NO_PICTURE);
        let ffprobe = FakeProbe::new(&run.directory.path, &[(1, &*late)]);
        let waits = ffprobe.path.with_file_name("ffprobe.waits");
        let stopped = ffprobe.path.with_file_name("ffprobe.stopped");
        let answer = std::thread::scope(|scope| {
            let cancel = &run.cancel;
            scope.spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(20);
                while !waits.exists() && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(1));
                }
                cancel.store(true, Ordering::SeqCst);
                fs::write(stopped, "").unwrap();
            });
            input_of_two_slices(&run, &ffprobe, [9, 13], ffmpeg::PROBE_TIMEOUT, no_scan)
        });
        assert_eq!(answer.unwrap_err().code, ExportErrorCode::Canceled);
        assert_eq!(ffprobe.runs().len(), 1);
    }

    #[test]
    fn a_stop_in_front_of_a_run_of_ffprobe_starts_none() {
        let probe = sample_probe_with_audio();
        let cancel = AtomicBool::new(true);
        let tool = Path::new("/tools/ffprobe");
        let source = Path::new("/media/live.flv");
        let mut checks = slice_checks(tool, Path::new("/work"), source, &probe, true, &cancel);
        let input = FlvInput::with_one_head(0, 1_000, &[500]);
        let answer = checks.run(&input, &input.slices[0], |_, _, _| -> Result<(), _> {
            unreachable!("no run starts after a Stop")
        });
        assert!(matches!(answer, Err(SliceCheck::Canceled)), "{answer:?}");
    }

    // Windows file names cannot contain '|'.
    #[cfg(unix)]
    #[test]
    fn a_work_directory_with_the_concat_separator_keeps_the_input_seek() {
        // Both slices start at the first frame of the file, so no check opens them. The read of the
        // audio gaps opens them, and it names the head by its full path.
        let (bytes, _) = changed_recording(100, &[]);
        for (name, slices) in [("cache", true), ("a|b", false)] {
            let run = FlvRun::new(&bytes);
            let cache = run.directory.path.join(name);
            let parent = app_cache::work_directory(&cache);
            let run = FlvRun {
                work: WorkDirectory::create(&parent, EXPORT_WORK_DIRECTORY).unwrap(),
                cache,
                ..run
            };
            let missing = FakeProbe {
                path: run.directory.path.join("no-ffprobe"),
            };
            let limit = ffmpeg::PROBE_TIMEOUT;
            let input = input_of_two_slices(&run, &missing, [1, 3], limit, no_scan).unwrap();
            assert_eq!(input.is_some(), slices, "{name}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_two_checks_share_one_limit_that_does_not_count_the_scan() {
        let (bytes, _) = changed_recording(100, &[]);
        let limit = Duration::from_secs(2);
        // The scan lasts longer than the limit of the checks.
        let run = FlvRun::new(&bytes);
        let ffprobe = FakeProbe::new(&run.directory.path, &[(1, FakeProbe::NO_PICTURE)]);
        let input = input_of_two_slices(&run, &ffprobe, [9, 13], limit, |_, _| {
            std::thread::sleep(limit + Duration::from_millis(100));
            Ok(BTreeSet::new())
        });
        assert!(input.unwrap().is_some());
        // Each of the two runs ends within the limit, and the two together do not.
        let run = FlvRun::new(&bytes);
        let slow = "/bin/sleep 1.2; echo video,0,2.0,1920,1080";
        let ffprobe = FakeProbe::new(&run.directory.path, &[(1, slow), (2, slow)]);
        let scanned = Cell::new(false);
        let input = input_of_two_slices(&run, &ffprobe, [9, 13], limit, |_, _| {
            scanned.set(true);
            Ok(BTreeSet::new())
        });
        assert_eq!(input, Ok(None));
        assert!(scanned.get());
        assert_eq!(ffprobe.runs().len(), 2);
    }

    /// A recording whose audio changes at 6 s. The locate of a slice at 14 s does not pass that
    /// change.
    #[cfg(unix)]
    fn recording_with_an_unknown_change() -> (Vec<u8>, Vec<u64>) {
        changed_recording(3_000, &[(3, Place::InFrontOfKey, Config::Audio(MONO_44K))])
    }

    #[cfg(unix)]
    #[test]
    fn a_refused_slice_gets_the_head_of_a_scan_and_a_command_without_a_scan_fails_on_it() {
        let (bytes, keys) = recording_with_an_unknown_change();
        let inputs = flv_inputs(&[8, 19]);
        let input_with =
            |run: &FlvRun, ffprobe: &FakeProbe, clock: Option<&PreparationStageCell>| {
                input_alone(flv_input_for(
                    &ffprobe.path,
                    &run.source,
                    &run.probe,
                    &inputs,
                    ExportStreams::VideoAndAudio,
                    run.place(clock),
                    &run.windows,
                    &run.cancel,
                ))
                .unwrap()
            };
        // The third run is the second check of the slice from 14 s.
        let refused = [(2, BAD_AUDIO)];
        let run = FlvRun::new(&bytes);
        let ffprobe = FakeProbe::new(&run.directory.path, &refused);
        let stage = PreparationStageCell::default();
        let input = input_with(&run, &ffprobe, Some(&stage)).expect("the scan finds the change");
        assert_eq!(input.offsets(), [keys[1], keys[7]]);
        assert_eq!(input.head_names(), ["h0.flv", "h1.flv"]);
        assert_eq!(run.audio_of("h0.flv"), STEREO_48K);
        assert_eq!(run.audio_of("h1.flv"), MONO_44K);
        let named = |kind, key: usize, head: &str| (kind, keys[key], head.to_owned());
        assert_eq!(
            ffprobe.runs(),
            [
                named("both", 1, "h0.flv"),
                named("both", 7, "h0.flv"),
                named("picture", 7, "h1.flv"),
                named("streams", 7, "h1.flv"),
            ]
        );
        // The time of the scan is not the time of a read of the gaps.
        assert!(stage.long_reads().scans > Duration::ZERO);
        assert!(stage.long_reads().running.is_none());
        assert_eq!(stage.reported_read_time(), Duration::ZERO);
        assert_eq!(stage.long_read_time(), stage.long_reads().scans);

        // The next export knows the change from the sidecar, and each slice passes the first check.
        let ffprobe = FakeProbe::new(&run.directory.path.join("cache"), &[]);
        let stage = PreparationStageCell::default();
        let next = FlvRun {
            work: WorkDirectory::create(
                &app_cache::work_directory(&run.cache),
                EXPORT_WORK_DIRECTORY,
            )
            .unwrap(),
            windows: PreviewWindows::default(),
            ..run
        };
        assert_eq!(input_with(&next, &ffprobe, Some(&stage)), Some(input));
        assert_eq!(ffprobe.runs().len(), 2);
        assert_eq!(stage.long_read_time(), Duration::ZERO);

        // Without a clock, no scan follows, and the reader does not learn of the change.
        let run = FlvRun::new(&bytes);
        let ffprobe = FakeProbe::new(&run.directory.path, &refused);
        assert_eq!(input_with(&run, &ffprobe, None), None);
        assert_eq!(ffprobe.runs().len(), 2);
        assert_eq!(run.audio_of("h0.flv"), STEREO_48K);
        assert!(!run.work.file_path("h1.flv").exists());

        // A damaged tag that the scan meets: the configurations behind it are not known.
        let mut damaged = bytes.clone();
        let audio = keys[5] as usize + 11 + 3_000 + 4;
        assert_eq!(damaged[audio], 8);
        damaged[audio..audio + 11].fill(0xEE);
        let run = FlvRun::new(&damaged);
        let ffprobe = FakeProbe::new(&run.directory.path, &refused);
        let stage = PreparationStageCell::default();
        assert_eq!(input_with(&run, &ffprobe, Some(&stage)), None);
        assert_eq!(ffprobe.runs().len(), 2);
        assert!(stage.long_read_time() > Duration::ZERO);
    }

    #[cfg(unix)]
    #[test]
    fn a_scan_that_reaches_its_limit_differs_from_a_scan_that_a_stop_ended() {
        let (bytes, _) = recording_with_an_unknown_change();
        let cases = [
            (
                Duration::ZERO,
                false,
                Err(FlvInputFallback::ScanTimedOut(Duration::ZERO)),
            ),
            // A Stop wins over the limit.
            (Duration::ZERO, true, Err(FlvInputFallback::Canceled)),
            (
                Duration::from_secs(60),
                true,
                Err(FlvInputFallback::Canceled),
            ),
            (Duration::from_secs(60), false, Ok(1)),
        ];
        let works =
            [HeadWork::Scan, HeadWork::Proof].map(|work| cases.clone().map(|case| (work, case)));
        for (work, (limit, stopped, expected)) in works.into_iter().flatten() {
            // The frames of the recording are noise, so they prove no head.
            let expected = match work {
                HeadWork::Proof => expected.and(Err(FlvInputFallback::HeadsNotProven)),
                HeadWork::Scan => expected,
            };
            let run = FlvRun::new(&bytes);
            let ffprobe = FakeProbe::new(&run.directory.path, &[(1, FakeProbe::NO_PICTURE)]);
            let stage = PreparationStageCell::default();
            let answer = Cell::new(None);
            let input = input_of_two_slices(
                &run,
                &ffprobe,
                [8, 19],
                ffmpeg::PROBE_TIMEOUT,
                |located, request| {
                    // The recording has less than 10 MB, which add one second.
                    let in_an_export = ffmpeg::PROBE_TIMEOUT + Duration::from_secs(1);
                    assert_eq!(flv_scan_limit(&stage, located), in_an_export);
                    run.cancel.store(stopped, Ordering::SeqCst);
                    let changed =
                        scan_flv_heads(located, request, &stage, limit, work, &run.cancel);
                    answer.set(Some(changed.clone().map(|changed| changed.len())));
                    changed
                },
            );
            assert_eq!(answer.take(), Some(expected.clone()), "{work:?}");
            match expected {
                Ok(_) => assert!(input.unwrap().is_some()),
                Err(FlvInputFallback::Canceled) => {
                    assert_eq!(input.unwrap_err().code, ExportErrorCode::Canceled)
                }
                Err(_) => assert_eq!(input, Ok(None)),
            }
            // The clock stops with the scan, and it counts no more than the limit.
            assert!(stage.long_reads().running.is_none());
            assert!(stage.long_read_time() <= limit);
        }
    }

    #[test]
    fn the_watcher_of_a_read_tells_its_limit_from_a_stop() {
        // Stands for a read of an FLV source, which looks at the flag before each block.
        let read = |stop: &Arc<AtomicBool>| {
            let deadline = Instant::now() + Duration::from_secs(20);
            while !stop.load(Ordering::SeqCst) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
            stop.load(Ordering::SeqCst)
        };
        let go = AtomicBool::new(false);
        let short = Some(Duration::from_millis(30));
        assert_eq!(watch_flv_read(&go, short, read), (true, true));
        let long = Some(Duration::from_secs(60));
        for limit in [None, long] {
            let cancel = AtomicBool::new(false);
            let answer = watch_flv_read(&cancel, limit, |stop| {
                cancel.store(true, Ordering::SeqCst);
                read(stop)
            });
            assert_eq!(answer, (true, false));
            // A read that ends on its own sees no flag.
            let answer = watch_flv_read(&go, limit, |stop| stop.load(Ordering::SeqCst));
            assert_eq!(answer, (false, false));
        }
        // The flag is set before the first read, and a Stop wins over the limit.
        let look = |stop: &Arc<AtomicBool>| stop.load(Ordering::SeqCst);
        let zero = Some(Duration::ZERO);
        assert_eq!(watch_flv_read(&go, zero, look), (true, true));
        assert_eq!(
            watch_flv_read(&AtomicBool::new(true), zero, look),
            (true, false)
        );
    }

    #[test]
    fn each_input_of_a_source_gets_its_pieces() {
        // Pieces of sources 0, 1, 0, 0, 1.
        let piece = |source: usize, in_pts: i64| SegmentBoundary {
            source,
            in_pts: Pts::new(in_pts),
            out_pts: Pts::new(in_pts + 1),
        };
        let pieces = [
            piece(0, 0),
            piece(1, 0),
            piece(0, 5),
            piece(0, 2),
            piece(1, 9),
        ];
        let inputs = InputAssignment::from_inputs(vec![
            crate::ffmpeg::export::inputs::ExportInput {
                source: 0,
                pieces: vec![0, 3],
            },
            crate::ffmpeg::export::inputs::ExportInput {
                source: 1,
                pieces: vec![1, 4],
            },
            crate::ffmpeg::export::inputs::ExportInput {
                source: 0,
                pieces: vec![2],
            },
        ]);
        assert_eq!(
            pieces_of_inputs(&inputs, &pieces, 0),
            vec![vec![pieces[0], pieces[3]], vec![pieces[2]]]
        );
        assert_eq!(
            pieces_of_inputs(&inputs, &pieces, 1),
            vec![vec![pieces[1], pieces[4]]]
        );
        assert_eq!(
            pieces_of_inputs(&inputs, &pieces, 2),
            Vec::<Vec<SegmentBoundary>>::new()
        );
    }

    #[test]
    fn the_audio_of_a_slice_matches_when_its_samples_fill_its_timestamps() {
        let rate = Some(48_000);
        let frames = |times: &[&str]| -> Vec<ffmpeg::DecodedAudioFrame> {
            times
                .iter()
                .map(|time| ffmpeg::DecodedAudioFrame {
                    pts: Rational::from_decimal_str(time),
                    nb_samples: 1024,
                })
                .collect()
        };
        // AAC at 48000 Hz: 1024 samples, 21.333 ms, written as whole milliseconds.
        let at_48k = [
            "2.008", "2.029", "2.051", "2.072", "2.093", "2.115", "2.136", "2.157",
        ];
        assert!(audio_matches(&frames(&at_48k), rate));
        assert!(!audio_matches(&frames(&at_48k[..1]), rate));
        assert!(!audio_matches(&frames(&at_48k[..4]), rate));
        // A gap of 100 ms, which the export fills, and 2 ms of jitter still match.
        let with_gap = [
            "2.008", "2.029", "2.051", "2.072", "2.193", "2.214", "2.238", "2.257",
        ];
        assert!(audio_matches(&frames(&with_gap), rate));
        // The timestamps of 44100 Hz audio, decoded with the rate of a 48000 Hz head.
        let at_44k = [
            "2.008", "2.031", "2.054", "2.078", "2.101", "2.124", "2.147", "2.171",
        ];
        assert!(!audio_matches(&frames(&at_44k), rate));
        // The same timestamps with their own rate, and with no rate to compare them with.
        assert!(audio_matches(&frames(&at_44k), Some(44_100)));
        assert!(audio_matches(&frames(&at_44k), None));
        // Timestamps that go back, and a frame with no time.
        let back = [
            "2.008", "2.029", "2.051", "2.040", "2.093", "2.115", "2.136", "2.157",
        ];
        assert!(!audio_matches(&frames(&back), rate));
        let mut untimed = frames(&at_48k);
        untimed[3].pts = None;
        assert!(!audio_matches(&untimed, rate));
    }

    #[test]
    fn the_watcher_of_the_locate_stops_also_when_the_locate_panics() {
        let done = AtomicBool::new(false);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _done = SetOnDrop(&done);
            panic!("the locate failed");
        }));
        assert!(result.is_err());
        assert!(done.load(Ordering::SeqCst));
    }

    #[test]
    fn export_command_error_omits_absent_optional_fields_entirely_not_as_null() {
        let error = ExportCommandError::new(ExportErrorCode::ExportQueueClosed);

        let value = serde_json::to_value(&error).unwrap();
        let object = value.as_object().unwrap();

        assert_eq!(value["code"], "exportQueueClosed");
        assert!(!object.contains_key("detail"));
        assert!(!object.contains_key("exitCode"));
        assert!(!object.contains_key("encoder"));

        // `exitCode` is the field that pins `rename_all` on this struct. `code`, `detail` and
        // `encoder` spell the same in both conventions, so none of them can notice the
        // attribute being dropped; a rejection that sets an exit code, which the
        // `ffprobeProcessFailed` path really does, would then ship `exit_code` and the
        // frontend's `normalizeExportError` would read `exitCode` and drop it.
        let full = serde_json::to_value(ExportCommandError {
            code: ExportErrorCode::FfprobeProcessFailed,
            detail: Some("decoder rejected input".to_owned()),
            exit_code: Some(7),
            encoder: Some("libx264".to_owned()),
            measured_duration_us: None,
            expected_duration_us: None,
        })
        .unwrap();

        assert_eq!(full["code"], "ffprobeProcessFailed");
        assert_eq!(full["detail"], "decoder rejected input");
        assert_eq!(full["exitCode"], 7);
        assert_eq!(full["encoder"], "libx264");
        assert!(full.get("exit_code").is_none());
    }

    #[test]
    fn started_event_serializes_with_the_event_tag_and_camel_case_fields() {
        let event = ExportEvent::Started {
            run_id: "1-0".to_owned(),
            output_path: "/movies/out.mp4".to_owned(),
            segment_count: 2,
            total_duration_us: 3_000_000,
            expected_frames: Some(90),
        };

        let value = serde_json::to_value(&event).unwrap();

        assert_eq!(value["event"], "started");
        assert_eq!(value["runId"], "1-0");
        assert_eq!(value["outputPath"], "/movies/out.mp4");
        assert_eq!(value["segmentCount"], 2);
        assert_eq!(value["totalDurationUs"], 3_000_000);
        assert_eq!(value["expectedFrames"], 90);
        assert!(value.get("run_id").is_none());
        assert!(value.get("total_duration_us").is_none());
    }

    #[test]
    fn progress_event_serializes_the_two_rationals_as_numerator_and_denominator() {
        let event = progress_event("1-0", &sample_snapshot(Some(120)), Some(300)).unwrap();

        let value = serde_json::to_value(&event).unwrap();

        assert_eq!(value["event"], "progress");
        assert_eq!(value["runId"], "1-0");
        assert_eq!(value["frame"], 120);
        assert_eq!(value["expectedFrames"], 300);
        assert_eq!(value["fps"], serde_json::json!({ "n": 30, "d": 1 }));
        assert_eq!(value["speed"], serde_json::json!({ "n": 2, "d": 1 }));
        assert_eq!(value["totalSize"], 4096);
        // ADR 014 measurement 12: there is deliberately no out-time field of any spelling.
        assert!(value.get("outTimeUs").is_none());
        assert!(value.get("total_size").is_none());
    }

    #[test]
    fn publishing_and_finished_events_carry_the_run_id() {
        let publishing = serde_json::to_value(ExportEvent::Publishing {
            run_id: "1-0".to_owned(),
        })
        .unwrap();
        let finished = serde_json::to_value(ExportEvent::Finished {
            run_id: "1-0".to_owned(),
            output_path: "/movies/out.mp4".to_owned(),
            frames: 300,
        })
        .unwrap();

        assert_eq!(publishing["event"], "publishing");
        assert_eq!(publishing["runId"], "1-0");
        assert_eq!(finished["event"], "finished");
        assert_eq!(finished["runId"], "1-0");
        assert_eq!(finished["outputPath"], "/movies/out.mp4");
        assert_eq!(finished["frames"], 300);
    }

    #[test]
    fn failed_event_carries_the_code_and_its_optional_diagnostics() {
        let bare = serde_json::to_value(ExportEvent::Failed {
            run_id: "1-0".to_owned(),
            code: ExportErrorCode::Canceled,
            detail: None,
            exit_code: None,
            encoder: None,
            measured_duration_us: None,
            expected_duration_us: None,
        })
        .unwrap();
        let detailed = serde_json::to_value(ExportEvent::Failed {
            run_id: "1-0".to_owned(),
            code: ExportErrorCode::FfmpegProcessFailed,
            detail: Some("stderr tail".to_owned()),
            exit_code: Some(1),
            encoder: None,
            measured_duration_us: None,
            expected_duration_us: None,
        })
        .unwrap();

        assert_eq!(bare["event"], "failed");
        assert_eq!(bare["code"], "canceled");
        assert!(!bare.as_object().unwrap().contains_key("detail"));
        assert!(!bare.as_object().unwrap().contains_key("exitCode"));
        assert_eq!(detailed["detail"], "stderr tail");
        assert_eq!(detailed["exitCode"], 1);
        assert!(!detailed.as_object().unwrap().contains_key("encoder"));
    }

    #[test]
    fn a_segment_boundary_crosses_as_a_decimal_string_not_a_number() {
        let request: ExportRequestWire = serde_json::from_value(serde_json::json!({
            "sources": [{ "id": "a", "path": "/media/source.mp4" }],
            "pieces": [
                { "sourceId": "a", "inPts": "9007199254740993", "outPts": "9007199254740994" },
            ],
            "segmentCount": 1,
            "outputPath": "/movies/out.mp4",
            "preset": sample_preset("active"),
            "streams": "videoAndAudio",
            "audioMode": "encode",
        }))
        .unwrap();

        assert_eq!(request.preset, sample_preset("active"));
        assert_eq!(request.streams, ExportStreams::VideoAndAudio);
        // The value below is above `Number.MAX_SAFE_INTEGER`, which is exactly why ADR 002
        // puts a `Pts` on the wire as a string: as a JSON number it would already have been
        // rounded before it reached this parser.
        assert_eq!(request.pieces[0].in_pts, Pts::new(9_007_199_254_740_993));
        assert_eq!(request.pieces[0].out_pts, Pts::new(9_007_199_254_740_994));
        assert_eq!(request.pieces[0].source_id, "a");
        assert_eq!(request.segment_count, 1);
    }

    /// A request payload in its wire form, with `streams` set to `streams` or left out, and the
    /// audio encoded.
    fn request_json(streams: Option<serde_json::Value>) -> serde_json::Value {
        let mut value = serde_json::json!({
            "sources": [{ "id": "a", "path": "/media/source.mp4" }],
            "pieces": [{ "sourceId": "a", "inPts": "0", "outPts": "90000" }],
            "segmentCount": 1,
            "outputPath": "/movies/out.mp4",
            "preset": sample_preset("active"),
            "audioMode": "encode",
        });
        if let Some(streams) = streams {
            value["streams"] = streams;
        }
        value
    }

    /// A request payload in its wire form that writes video and audio, with `audioMode` set to
    /// `audio_mode` or left out.
    fn request_json_with_audio_mode(audio_mode: Option<serde_json::Value>) -> serde_json::Value {
        let mut value = request_json(Some(serde_json::json!("videoAndAudio")));
        let object = value.as_object_mut().unwrap();
        object.remove("audioMode");
        if let Some(audio_mode) = audio_mode {
            object.insert("audioMode".to_owned(), audio_mode);
        }
        value
    }

    #[test]
    fn the_request_carries_each_audio_mode_by_its_wire_string() {
        for (wire, audio_mode) in [
            ("encode", ExportAudioMode::Encode),
            ("copy", ExportAudioMode::Copy),
        ] {
            let request: ExportRequestWire =
                serde_json::from_value(request_json_with_audio_mode(Some(serde_json::json!(wire))))
                    .unwrap();
            assert_eq!(request.audio_mode, audio_mode, "{wire}");
        }
    }

    #[test]
    fn a_request_without_an_audio_mode_or_with_an_unknown_one_is_refused() {
        // As for `streams`, no value stands in for the choice of the user (ADR 048).
        let error = serde_json::from_value::<ExportRequestWire>(request_json_with_audio_mode(None))
            .unwrap_err();
        assert!(error.to_string().contains("audioMode"), "{error}");
        for refused in [
            serde_json::json!("Copy"),
            serde_json::json!("passthrough"),
            serde_json::json!(""),
            serde_json::json!(null),
            serde_json::json!(true),
        ] {
            assert!(
                serde_json::from_value::<ExportRequestWire>(request_json_with_audio_mode(Some(
                    refused.clone()
                )))
                .is_err(),
                "{refused}"
            );
        }
    }

    #[test]
    fn the_request_carries_an_adjusted_gain_and_reads_an_absent_one_as_none() {
        // ADR 061: the field is optional. A request without it, as every request before the
        // Adjust switch, applies the gain of the preset.
        let mut value = request_json(Some(serde_json::json!("videoAndAudio")));
        let absent: ExportRequestWire = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(absent.adjusted_audio_gain_tenths_db, None);
        value["adjustedAudioGainTenthsDb"] = serde_json::json!(-37);
        let present: ExportRequestWire = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(present.adjusted_audio_gain_tenths_db, Some(-37));
        assert_eq!(
            present.plan_scope().adjusted_audio_gain_tenths_db,
            Some(-37)
        );
        // A gain is a whole number of tenths of a decibel, as in the preset (ADR 054). A present
        // key with `null` is refused too: only an absent key means no gain.
        for refused in [
            serde_json::json!(null),
            serde_json::json!(-3.5),
            serde_json::json!(2_147_483_648_i64),
            serde_json::json!("-10"),
            serde_json::json!(true),
        ] {
            value["adjustedAudioGainTenthsDb"] = refused.clone();
            assert!(
                serde_json::from_value::<ExportRequestWire>(value.clone()).is_err(),
                "{refused}"
            );
        }
    }

    #[test]
    fn an_adjusted_gain_out_of_range_or_with_a_copy_is_refused_as_invalid_audio_gain() {
        let request = |gain: Option<i32>, audio_mode: ExportAudioMode| {
            let mut request: ExportRequestWire =
                serde_json::from_value(request_json(Some(serde_json::json!("videoAndAudio"))))
                    .unwrap();
            request.adjusted_audio_gain_tenths_db = gain;
            request.audio_mode = audio_mode;
            request
        };
        for gain in [None, Some(-200), Some(-10), Some(0), Some(200)] {
            assert!(
                validate_adjusted_audio_gain(&request(gain, ExportAudioMode::Encode)).is_ok(),
                "{gain:?}"
            );
        }
        // A copy with no adjusted gain is the copy of ADR 048.
        assert!(validate_adjusted_audio_gain(&request(None, ExportAudioMode::Copy)).is_ok());
        for (gain, audio_mode) in [
            (Some(-201), ExportAudioMode::Encode),
            (Some(201), ExportAudioMode::Encode),
            (Some(i32::MIN), ExportAudioMode::Encode),
            (Some(0), ExportAudioMode::Copy),
            (Some(-10), ExportAudioMode::Copy),
        ] {
            let error = validate_adjusted_audio_gain(&request(gain, audio_mode)).unwrap_err();
            assert_eq!(error.code, ExportErrorCode::InvalidAudioGain, "{gain:?}");
            // QuipClip decides the refusal, so the code is the whole account (ADR 011).
            assert_eq!(error.detail, None, "{gain:?}");
        }
    }

    #[test]
    fn the_checks_at_once_refuse_an_invalid_preset_and_then_an_invalid_adjusted_gain() {
        // `start_export` runs these checks before it records or submits the run, so each refusal
        // here is a refusal of the command, with no run.
        let mut request: ExportRequestWire =
            serde_json::from_value(request_json(Some(serde_json::json!("videoAndAudio")))).unwrap();
        assert!(check_request_at_once(&request).is_ok());
        request.adjusted_audio_gain_tenths_db = Some(-201);
        assert_eq!(
            check_request_at_once(&request).unwrap_err().code,
            ExportErrorCode::InvalidAudioGain
        );
        // The preset is checked first.
        request.preset.audio_gain_tenths_db = 1_000;
        assert_eq!(
            check_request_at_once(&request).unwrap_err().code,
            ExportErrorCode::InvalidPreset
        );
    }

    #[test]
    fn the_request_carries_each_stream_choice_by_its_wire_string() {
        for (wire, streams) in [
            ("videoAndAudio", ExportStreams::VideoAndAudio),
            ("videoOnly", ExportStreams::VideoOnly),
            ("audioOnly", ExportStreams::AudioOnly),
        ] {
            let request: ExportRequestWire =
                serde_json::from_value(request_json(Some(serde_json::json!(wire)))).unwrap();
            assert_eq!(request.streams, streams, "{wire}");
        }
    }

    #[test]
    fn a_request_carries_its_whole_preset() {
        let mut preset = sample_preset("custom");
        preset.video_encoder = "libx265".to_owned();
        let mut value = request_json(Some(serde_json::json!("videoAndAudio")));
        value["preset"] = serde_json::to_value(&preset).unwrap();

        let request: ExportRequestWire = serde_json::from_value(value).unwrap();

        assert_eq!(request.preset, preset);
    }

    #[test]
    fn a_request_without_a_preset_or_with_a_preset_id_is_refused() {
        // The run renders with the preset of the request and with nothing else (ADR 049). A
        // frontend that sent no preset, or only the id of the earlier contract, is refused at
        // the boundary rather than given some other preset.
        let mut without = request_json(Some(serde_json::json!("videoAndAudio")));
        without.as_object_mut().unwrap().remove("preset");
        let error = serde_json::from_value::<ExportRequestWire>(without).unwrap_err();
        assert!(error.to_string().contains("preset"), "{error}");

        let mut by_id = request_json(Some(serde_json::json!("videoAndAudio")));
        by_id["presetId"] = serde_json::json!("active");
        let error = serde_json::from_value::<ExportRequestWire>(by_id).unwrap_err();
        assert!(error.to_string().contains("presetId"), "{error}");
    }

    #[test]
    fn a_valid_preset_passes_the_check_of_the_request() {
        assert_eq!(validate_request_preset(&sample_preset("active")), Ok(()));
    }

    #[test]
    fn an_invalid_preset_reports_invalid_preset_with_the_reason() {
        let mut unnamed = sample_preset("active");
        unnamed.name = "   ".to_owned();
        // An encoder name that would reach ffmpeg as a flag. The command line is built from
        // the preset of the request, so this check is what keeps a flag out of it.
        let mut flag = sample_preset("active");
        flag.video_encoder = "-f".to_owned();

        for preset in [unnamed, flag] {
            let error = validate_request_preset(&preset).unwrap_err();

            assert_eq!(error.code, ExportErrorCode::InvalidPreset);
            let expected = settings::validate_preset(&preset).unwrap_err().to_string();
            assert_eq!(error.detail.as_deref(), Some(expected.as_str()));
        }
    }

    #[test]
    fn a_request_carries_an_optional_expected_source_revision() {
        let without: ExportRequestWire =
            serde_json::from_value(request_json(Some(serde_json::json!("videoAndAudio")))).unwrap();
        assert_eq!(without.sources[0].expected_revision, None);

        let mut value = request_json(Some(serde_json::json!("videoAndAudio")));
        value["sources"][0]["expectedRevision"] = serde_json::json!(null);
        let null: ExportRequestWire = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(null.sources[0].expected_revision, None);

        value["sources"][0]["expectedRevision"] =
            serde_json::json!({ "size": 4096, "mtime": 1_700_000_000 });
        let with: ExportRequestWire = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(
            with.sources[0].expected_revision,
            Some(ExpectedSourceRevisionWire {
                size: 4096,
                mtime: 1_700_000_000
            })
        );

        // The path is the path of the source, so a revision that names one is refused.
        value["sources"][0]["expectedRevision"]["path"] = serde_json::json!("/media/other.mp4");
        assert!(serde_json::from_value::<ExportRequestWire>(value).is_err());
    }

    #[test]
    fn a_request_of_the_old_wire_is_refused() {
        // The wire of one source is gone (ADR 053). A frontend that still sent it is refused at
        // the boundary, not read as a request of no pieces.
        let old = serde_json::json!({
            "sourcePath": "/media/source.mp4",
            "outputPath": "/movies/out.mp4",
            "segments": [{ "inPts": "0", "outPts": "90000" }],
            "preset": sample_preset("active"),
            "streams": "videoAndAudio",
            "audioMode": "encode",
        });
        assert!(serde_json::from_value::<ExportRequestWire>(old).is_err());
        let mut missing_count = request_json(Some(serde_json::json!("videoAndAudio")));
        missing_count
            .as_object_mut()
            .unwrap()
            .remove("segmentCount");
        let error = serde_json::from_value::<ExportRequestWire>(missing_count).unwrap_err();
        assert!(error.to_string().contains("segmentCount"), "{error}");
    }

    #[test]
    fn a_request_carries_an_optional_new_batch_flag() {
        let without: ExportRequestWire =
            serde_json::from_value(request_json(Some(serde_json::json!("videoAndAudio")))).unwrap();
        assert!(!without.new_batch);

        let mut value = request_json(Some(serde_json::json!("videoAndAudio")));
        value["newBatch"] = serde_json::json!(true);
        let with: ExportRequestWire = serde_json::from_value(value.clone()).unwrap();
        assert!(with.new_batch);

        value["newBatch"] = serde_json::json!("yes");
        assert!(serde_json::from_value::<ExportRequestWire>(value).is_err());
    }

    /// A request for `source` that expects `expected` as the revision of the source.
    fn request_expecting(
        source: &Path,
        expected: Option<ExpectedSourceRevisionWire>,
    ) -> ExportRequestWire {
        ExportRequestWire {
            sources: vec![ExportSourceWire {
                id: "source".to_owned(),
                path: source.to_string_lossy().into_owned(),
                expected_revision: expected,
                audio_stream: None,
                audio_only: false,
            }],
            pieces: vec![piece("source", 0, 90_000)],
            segment_count: 1,
            output_path: source
                .with_file_name("out.mp4")
                .to_string_lossy()
                .into_owned(),
            preset: sample_preset("active"),
            streams: ExportStreams::VideoAndAudio,
            audio_mode: ExportAudioMode::Encode,
            new_batch: false,
            adjusted_audio_gain_tenths_db: None,
        }
    }

    /// A piece of the source `source_id` from `in_pts` to `out_pts`.
    fn piece(source_id: &str, in_pts: i64, out_pts: i64) -> ExportPieceWire {
        ExportPieceWire {
            source_id: source_id.to_owned(),
            in_pts: Pts::new(in_pts),
            out_pts: Pts::new(out_pts),
        }
    }

    /// The revision of `path` as the import reports it.
    pub(crate) fn revision_of(path: &Path) -> ExpectedSourceRevisionWire {
        let media = crate::commands::media::validate_media(&path.to_string_lossy()).unwrap();
        ExpectedSourceRevisionWire {
            size: media.size,
            mtime: media.mtime,
        }
    }

    #[test]
    fn the_source_revision_check_accepts_the_same_file_and_refuses_a_changed_one() {
        let directory = TestDirectory::new();
        let source = directory.path.join("source.mp4");
        fs::write(&source, b"media").unwrap();
        let marked = revision_of(&source);

        assert_eq!(
            check_source_revision(&request_expecting(&source, None).sources[0]),
            Ok(())
        );
        assert_eq!(
            check_source_revision(&request_expecting(&source, Some(marked)).sources[0]),
            Ok(())
        );

        // Another file of another size at the same path.
        fs::write(&source, b"replaced media").unwrap();
        let error = check_source_revision(&request_expecting(&source, Some(marked)).sources[0])
            .unwrap_err();
        assert_eq!(error.code, ExportErrorCode::SourceRevisionMismatch);
        // The detail names the source of the request (ADR 053).
        assert_eq!(error.detail.as_deref(), Some("source"));

        // The same size, written at another time.
        fs::write(&source, b"MEDIA").unwrap();
        let earlier = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000);
        fs::File::options()
            .write(true)
            .open(&source)
            .unwrap()
            .set_modified(earlier)
            .unwrap();
        let error = check_source_revision(&request_expecting(&source, Some(marked)).sources[0])
            .unwrap_err();
        assert_eq!(error.code, ExportErrorCode::SourceRevisionMismatch);
    }

    #[test]
    fn the_source_revision_check_accepts_an_flv_that_a_recorder_only_added_to() {
        let bytes = crate::flv::test_support::recording(
            &crate::flv::test_support::RecordingOptions::default(),
        )
        .bytes;
        let directory = TestDirectory::new();
        let source = directory.path.join("live.flv");
        let cut = bytes.len() - 1000;
        fs::write(&source, &bytes[..cut]).unwrap();
        let earlier = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000);
        fs::File::options()
            .write(true)
            .open(&source)
            .unwrap()
            .set_modified(earlier)
            .unwrap();
        let marked = revision_of(&source);
        let media = crate::commands::media::validate_media(&source.to_string_lossy()).unwrap();
        growth::remember(
            &Revision {
                path: media.path_text,
                size: marked.size,
                mtime: marked.mtime,
            },
            &media.path,
        );

        // The recorder writes the rest, and the modification time moves on.
        fs::write(&source, &bytes).unwrap();
        assert_eq!(
            check_source_revision(&request_expecting(&source, Some(marked)).sources[0]),
            Ok(())
        );

        // A recorder that starts the file again changes the bytes in front of the old size.
        let mut restarted = bytes.clone();
        restarted[cut - 10] ^= 0xFF;
        fs::write(&source, &restarted).unwrap();
        let error = check_source_revision(&request_expecting(&source, Some(marked)).sources[0])
            .unwrap_err();
        assert_eq!(error.code, ExportErrorCode::SourceRevisionMismatch);
    }

    #[test]
    fn a_source_that_cannot_be_read_is_not_a_revision_mismatch() {
        // The re-probe and the plan report a file that is gone with codes of their own.
        let directory = TestDirectory::new();
        let gone = directory.path.join("gone.mp4");
        let expected = ExpectedSourceRevisionWire {
            size: 5,
            mtime: 1_700_000_000,
        };

        assert_eq!(
            check_source_revision(&request_expecting(&gone, Some(expected)).sources[0]),
            Ok(())
        );
    }

    #[test]
    fn preparation_with_a_matching_revision_reaches_the_re_probe() {
        let directory = TestDirectory::new();
        let source = directory.path.join("source.mp4");
        fs::write(&source, b"media").unwrap();
        let request = request_expecting(&source, Some(revision_of(&source)));
        let probed = RefCell::new(false);

        let prepared = prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path,
                cache_directory: &directory.path.join("cache"),
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &PreparationStageCell::default(),
                graph_file: &slash_graph_file,
                front_graph: &no_front_graphs,
                fault: &no_fault,
            },
            |_| {
                Ok(FfmpegPaths {
                    ffmpeg: directory.path.join("ffmpeg"),
                    ffprobe: directory.path.join("ffprobe"),
                    origin: ExecutableOrigin::Path,
                })
            },
            |_, _, _| {
                *probed.borrow_mut() = true;
                Ok(sample_probe())
            },
            first_packet_unread,
            sample_rate_not_read,
            no_audio_gaps,
        );

        assert!(*probed.borrow());
        assert!(prepared.is_ok(), "{:?}", prepared.err());
    }

    #[test]
    fn preparation_stops_at_a_changed_source_before_the_re_probe() {
        let directory = TestDirectory::new();
        let source = directory.path.join("source.mp4");
        fs::write(&source, b"media").unwrap();
        let marked = revision_of(&source);
        fs::write(&source, b"replaced media").unwrap();
        let request = request_expecting(&source, Some(marked));
        let probed = RefCell::new(false);

        let error = prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path,
                cache_directory: &directory.path.join("cache"),
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &PreparationStageCell::default(),
                graph_file: &slash_graph_file,
                front_graph: &no_front_graphs,
                fault: &no_fault,
            },
            |_| {
                Ok(FfmpegPaths {
                    ffmpeg: directory.path.join("ffmpeg"),
                    ffprobe: directory.path.join("ffprobe"),
                    origin: ExecutableOrigin::Path,
                })
            },
            |_, _, _| {
                *probed.borrow_mut() = true;
                unreachable!()
            },
            first_packet_unread,
            sample_rate_not_read,
            no_audio_gaps,
        )
        .unwrap_err();

        assert_eq!(error.code, ExportErrorCode::SourceRevisionMismatch);
        assert!(!*probed.borrow());
        // Nothing was reserved in the folder of the output.
        let leftovers = fs::read_dir(&directory.path)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
            .count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn a_request_without_streams_is_refused_rather_than_defaulted() {
        // No value may stand in for the user's choice. A frontend that forgot to send it is
        // refused at the boundary, before any preparation starts.
        let error = serde_json::from_value::<ExportRequestWire>(request_json(None)).unwrap_err();
        assert!(error.to_string().contains("streams"), "{error}");
    }

    #[test]
    fn a_request_with_an_unknown_or_malformed_stream_choice_is_refused() {
        for refused in [
            serde_json::json!("audio"),
            serde_json::json!("VideoOnly"),
            serde_json::json!("video_only"),
            serde_json::json!(""),
            serde_json::json!(null),
            serde_json::json!(1),
            serde_json::json!({ "video": true }),
        ] {
            assert!(
                serde_json::from_value::<ExportRequestWire>(request_json(Some(refused.clone())))
                    .is_err(),
                "{refused}"
            );
        }
    }

    #[test]
    fn the_default_streams_of_the_preset_do_not_stand_for_the_streams_of_the_request() {
        // ADR 087: the setup step resolved `streams`, and a turn of a switch can make it differ
        // from the default of the preset. The request carries both, unchanged.
        let mut value = request_json(Some(serde_json::json!("videoAndAudio")));
        value["preset"]["defaultStreams"] = serde_json::json!("audioOnly");
        let wire = serde_json::from_value::<ExportRequestWire>(value).unwrap();
        assert_eq!(wire.streams, ExportStreams::VideoAndAudio);
        assert_eq!(wire.preset.default_streams, ExportStreams::AudioOnly);

        // The preset of the request refuses an unknown default, as the settings file does.
        let mut value = request_json(Some(serde_json::json!("videoAndAudio")));
        value["preset"]["defaultStreams"] = serde_json::json!("audio");
        assert!(serde_json::from_value::<ExportRequestWire>(value).is_err());
    }

    #[test]
    fn a_duration_mismatch_carries_both_durations_as_named_values_and_nothing_else_does() {
        let mismatch = ExportCommandError {
            measured_duration_us: Some(9_500_000),
            expected_duration_us: Some(10_000_000),
            ..ExportCommandError::new(ExportErrorCode::AudioDurationMismatch)
        };

        let rejection = serde_json::to_value(&mismatch).unwrap();
        assert_eq!(rejection["code"], "audioDurationMismatch");
        assert_eq!(rejection["measuredDurationUs"], 9_500_000);
        assert_eq!(rejection["expectedDurationUs"], 10_000_000);

        let event = serde_json::to_value(failed_event("1-0", mismatch)).unwrap();
        assert_eq!(event["event"], "failed");
        assert_eq!(event["code"], "audioDurationMismatch");
        assert_eq!(event["measuredDurationUs"], 9_500_000);
        assert_eq!(event["expectedDurationUs"], 10_000_000);
        assert!(event.get("measured_duration_us").is_none());

        // Every other failure omits both keys, rather than sending them as `null`.
        let bare = serde_json::to_value(failed_event(
            "1-0",
            ExportCommandError::new(ExportErrorCode::FrameCountMismatch),
        ))
        .unwrap();
        let object = bare.as_object().unwrap();
        assert!(!object.contains_key("measuredDurationUs"));
        assert!(!object.contains_key("expectedDurationUs"));
    }

    #[test]
    fn duration_microseconds_converts_exactly_and_rounds_a_partial_microsecond() {
        // A whole number of microseconds is carried across unchanged.
        assert_eq!(
            duration_microseconds(Rational::new(3, 2).unwrap()),
            1_500_000
        );
        assert_eq!(duration_microseconds(Rational::new(0, 1).unwrap()), 0);
        // 1/3 of a second is 333333.33... microseconds: not a whole microsecond, and not
        // representable in binary floating point either. It rounds down.
        assert_eq!(duration_microseconds(Rational::new(1, 3).unwrap()), 333_333);
        // 2/3 of a second rounds up, which is the half-away-from-zero rule and not truncation.
        assert_eq!(duration_microseconds(Rational::new(2, 3).unwrap()), 666_667);
        // Exactly half a microsecond rounds away from zero rather than to even.
        assert_eq!(
            duration_microseconds(Rational::new(1, 2_000_000).unwrap()),
            1
        );
    }

    #[test]
    fn a_snapshot_with_no_frame_produces_no_event_at_all() {
        // `frame` is required on the wire, so an event without it is rejected wholesale by
        // the frontend validator. Dropping the snapshot costs one progress update; emitting
        // it costs the same update and adds a validation failure.
        assert!(progress_event("1-0", &sample_snapshot(None), Some(300)).is_none());
    }

    #[test]
    fn a_zero_encoding_rate_is_dropped_rather_than_shipped_as_a_rejected_event() {
        let snapshot = ProgressSnapshot {
            frame: Some(0),
            dup_frames: None,
            drop_frames: None,
            fps: Rational::new(0, 1),
            speed: Rational::new(0, 1),
            total_size: None,
            done: false,
        };

        let event = progress_event("1-0", &snapshot, Some(300)).unwrap();
        let value = serde_json::to_value(&event).unwrap();
        let object = value.as_object().unwrap();

        // The frontend accepts only a strictly positive `fps`, and ffmpeg writes `fps=0.00`
        // in the first blocks of a run, so the field is omitted rather than allowed to make
        // the whole event invalid. A zero `speed` is valid, so it stays.
        assert_eq!(value["frame"], 0);
        assert!(!object.contains_key("fps"));
        assert_eq!(value["speed"], serde_json::json!({ "n": 0, "d": 1 }));
        assert!(!object.contains_key("totalSize"));
    }

    #[test]
    fn another_final_frame_count_reports_a_mismatch_with_the_ffmpeg_diagnostic() {
        // One frame too many puts the audio of each later segment in front of its video (ADR 100).
        for frames in [0, 299, 301] {
            let error = verified_frame_count(
                Some(300),
                Some(&sample_snapshot(Some(frames))),
                Some("File exists".to_owned()),
            )
            .unwrap_err();

            assert_eq!(error.code, ExportErrorCode::FrameCountMismatch, "{frames}");
            assert_eq!(error.detail.as_deref(), Some("File exists"));
            assert_eq!(error.exit_code, None);
        }
    }

    #[test]
    fn the_planned_final_frame_count_succeeds() {
        assert_eq!(
            verified_frame_count(Some(300), Some(&sample_snapshot(Some(300))), None).unwrap(),
            300
        );
    }

    #[test]
    fn a_frame_that_ffmpeg_wrote_again_does_not_count_for_the_plan() {
        let check = |frame, dup, drop| {
            let snapshot = ProgressSnapshot {
                dup_frames: Some(dup),
                drop_frames: Some(drop),
                ..sample_snapshot(Some(frame))
            };
            verified_frame_count(Some(90), Some(&snapshot), None).map_err(|error| error.code)
        };
        // The graph gave 59 of 90 frames, and ffmpeg filled the hole (ADR 100 measurement 8).
        assert_eq!(check(90, 31, 0), Err(ExportErrorCode::FrameCountMismatch));
        // The graph gave all frames, and one more fills the time between two segments.
        assert_eq!(check(91, 1, 0), Ok(91));
        // A dropped frame is a picture that the file does not have, also when another frame took its
        // place in the count.
        assert_eq!(check(90, 1, 1), Err(ExportErrorCode::FrameCountMismatch));
        assert_eq!(check(91, 1, 1), Err(ExportErrorCode::FrameCountMismatch));
        assert_eq!(check(89, 0, 1), Err(ExportErrorCode::FrameCountMismatch));
        assert_eq!(check(91, 0, 0), Err(ExportErrorCode::FrameCountMismatch));
    }

    #[test]
    fn an_absent_expectation_has_nothing_to_compare_and_the_export_proceeds() {
        assert_eq!(
            verified_frame_count(None, Some(&sample_snapshot(Some(7))), None).unwrap(),
            7
        );
    }

    #[test]
    fn an_exit_with_no_progress_at_all_is_a_mismatch_whatever_was_expected() {
        // This is the measured missing-`-y` case: ffmpeg refuses the reserved file, writes no
        // progress block, and exits zero. The exit status alone would call it a success.
        //
        // No expectation does not excuse no progress. `expected_frames` of `None` means the
        // count could not be predicted -- ADR 014's variable-frame-rate mode -- and
        // `Some(0)` is reachable from a preset frame rate low enough to round a short mark
        // below half an output frame. Comparing a count of zero against either one passes, so
        // the absent snapshot has to be caught before the comparison, or ffmpeg's zero-exit
        // refusal publishes an empty reservation over the user's file.
        for expected in [None, Some(0), Some(1)] {
            let error =
                verified_frame_count(expected, None, Some("File exists".to_owned())).unwrap_err();

            assert_eq!(error.code, ExportErrorCode::FrameCountMismatch);
            assert_eq!(error.detail.as_deref(), Some("File exists"));
        }

        // A snapshot that exists is compared instead of rejected: the child was reporting.
        assert_eq!(
            verified_frame_count(Some(0), Some(&sample_snapshot(Some(0))), None).unwrap(),
            0
        );
    }

    #[test]
    fn the_preparation_of_a_plan_with_no_destination_writes_nothing_beside_the_source() {
        // The measurement of the audio of an export (ADR 061) prepares a plan with no
        // destination. The folder of the source gains no file, because the only directory that
        // these steps create is the work directory in the cache. The plan is the plan that the
        // export of the same request prepares.
        let directory = TestDirectory::new();
        let media = directory.path.join("media");
        fs::create_dir_all(&media).unwrap();
        let source = media.join("source.mp4");
        fs::write(&source, b"media").unwrap();
        let cache = directory.path.join("cache");
        let request = ExportRequestWire {
            sources: vec![ExportSourceWire {
                id: "source".to_owned(),
                path: source.to_string_lossy().into_owned(),
                expected_revision: None,
                audio_stream: None,
                audio_only: false,
            }],
            pieces: vec![ExportPieceWire {
                source_id: "source".to_owned(),
                in_pts: Pts::new(0),
                out_pts: Pts::new(90_000),
            }],
            segment_count: 1,
            output_path: media.join("out.mp4").to_string_lossy().into_owned(),
            preset: sample_preset("active"),
            streams: ExportStreams::VideoAndAudio,
            audio_mode: ExportAudioMode::Encode,
            new_batch: false,
            adjusted_audio_gain_tenths_db: None,
        };
        let executables = FfmpegPaths {
            ffmpeg: directory.path.join("ffmpeg"),
            ffprobe: directory.path.join("ffprobe"),
            origin: ExecutableOrigin::Path,
        };

        let prepared = prepare_plan_with(
            PlanPreparation {
                scope: request.plan_scope(),
                destination: None,
                reads_pictures: false,
                copy_audio: None,
                app_data_directory: &directory.path,
                cache_directory: &cache,
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &PreparationStageCell::default(),
            },
            |_| Ok(executables.clone()),
            |_, path, _| {
                assert_eq!(path, source);
                Ok(sample_probe())
            },
            first_packet_unread,
            sample_rate_not_read,
            no_audio_gaps,
        )
        .unwrap();

        let names: Vec<std::ffi::OsString> = fs::read_dir(&media)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("source.mp4")]);
        assert!(prepared.work.path().starts_with(&cache));
        assert!(prepared.work.path().is_dir());
        assert_eq!(prepared.executables, executables);

        let exported = prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path,
                cache_directory: &cache,
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &PreparationStageCell::default(),
                graph_file: &slash_graph_file,
                front_graph: &no_front_graphs,
                fault: &no_fault,
            },
            |_| Ok(executables.clone()),
            |_, _, _| Ok(sample_probe()),
            first_packet_unread,
            sample_rate_not_read,
            no_audio_gaps,
        )
        .unwrap();
        assert_eq!(prepared.plan, exported.plan);
    }

    #[test]
    fn preparation_builds_the_command_against_the_reservation_and_not_the_destination() {
        let directory = TestDirectory::new();
        let source = directory.path.join("source.mp4");
        fs::write(&source, b"media").unwrap();
        let destination = directory.path.join("out.mp4");
        let request = ExportRequestWire {
            sources: vec![ExportSourceWire {
                id: "source".to_owned(),
                path: source.to_string_lossy().into_owned(),
                expected_revision: None,
                audio_stream: None,
                audio_only: false,
            }],
            pieces: vec![ExportPieceWire {
                source_id: "source".to_owned(),
                in_pts: Pts::new(0),
                out_pts: Pts::new(90_000),
            }],
            segment_count: 1,
            output_path: destination.to_string_lossy().into_owned(),
            preset: sample_preset("active"),
            streams: ExportStreams::VideoAndAudio,
            audio_mode: ExportAudioMode::Encode,
            new_batch: false,
            adjusted_audio_gain_tenths_db: None,
        };

        let prepared = prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path,
                cache_directory: &directory.path.join("cache"),
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &PreparationStageCell::default(),
                graph_file: &slash_graph_file,
                front_graph: &no_front_graphs,
                fault: &no_fault,
            },
            |_| {
                Ok(FfmpegPaths {
                    ffmpeg: directory.path.join("ffmpeg"),
                    ffprobe: directory.path.join("ffprobe"),
                    origin: ExecutableOrigin::Path,
                })
            },
            |_, path, _| {
                assert_eq!(path, source);
                Ok(sample_probe())
            },
            first_packet_unread,
            sample_rate_not_read,
            no_audio_gaps,
        )
        .unwrap();

        assert_eq!(prepared.preset_id, "active");
        assert_eq!(prepared.pending.destination(), destination);
        assert_eq!(prepared.ffmpeg, directory.path.join("ffmpeg"));
        // ffmpeg writes the reservation. The destination must appear nowhere in the argument
        // list: the rename that publishes it happens after this process has exited.
        let reserved = path_to_string(prepared.pending.path());
        assert!(prepared.arguments.contains(&reserved));
        assert!(!prepared
            .arguments
            .iter()
            .any(|argument| *argument == path_to_string(&destination)));
        // ADR 014 makes both of these mandatory: without `-y` ffmpeg refuses the reserved
        // file and exits zero, and without `-f` it cannot select a muxer for a name with no
        // usable extension.
        assert!(prepared.arguments.iter().any(|argument| argument == "-y"));
        assert!(prepared.arguments.iter().any(|argument| argument == "-f"));
    }

    #[test]
    fn a_preset_gain_reaches_the_audio_process_and_leaves_the_encoder_as_it_was() {
        // ADR 054 through the preparation. A preset of v0.1.1 has no gain key and prepares no
        // `volume` anywhere. The same preset with -1.0 dB changes only the graph of the audio
        // process (ADR 043): one `volume` behind its `concat`.
        let directory = TestDirectory::new();
        let source = directory.path.join("source.mp4");
        fs::write(&source, b"media").unwrap();
        let destination = directory.path.join("out.mp4");
        fs::write(
            directory.path.join(settings::SETTINGS_FILE_NAME),
            settings::VERSION_2_FIXTURE,
        )
        .unwrap();
        let loaded = settings::load(&directory.path)
            .unwrap()
            .settings
            .presets
            .into_iter()
            .find(|preset| preset.id == "default-h264-mp4")
            .unwrap();
        assert_eq!(loaded.audio_gain_tenths_db, 0);
        let prepare = |preset: settings::Preset| {
            let request = ExportRequestWire {
                sources: vec![ExportSourceWire {
                    id: "source".to_owned(),
                    path: source.to_string_lossy().into_owned(),
                    expected_revision: None,
                    audio_stream: None,
                    audio_only: false,
                }],
                pieces: vec![ExportPieceWire {
                    source_id: "source".to_owned(),
                    in_pts: Pts::new(0),
                    out_pts: Pts::new(90_000),
                }],
                segment_count: 1,
                output_path: destination.to_string_lossy().into_owned(),
                preset,
                streams: ExportStreams::VideoAndAudio,
                audio_mode: ExportAudioMode::Encode,
                new_batch: false,
                adjusted_audio_gain_tenths_db: None,
            };
            let prepared = prepare_export_with(
                PrepareRequest {
                    request: &request,
                    app_data_directory: &directory.path,
                    cache_directory: &directory.path.join("cache"),
                    cancel: &AtomicBool::new(false),
                    preview_windows: &PreviewWindows::default(),
                    stage: &PreparationStageCell::default(),
                    graph_file: &slash_graph_file,
                    front_graph: &no_front_graphs,
                    fault: &no_fault,
                },
                |_| {
                    Ok(FfmpegPaths {
                        ffmpeg: directory.path.join("ffmpeg"),
                        ffprobe: directory.path.join("ffprobe"),
                        origin: ExecutableOrigin::Path,
                    })
                },
                |_, _, _| Ok(sample_probe_with_audio()),
                first_packet_unread,
                sample_rate_not_read,
                no_audio_gaps,
            )
            .unwrap();
            // The encoder command without the reservation, whose name counts up, and the graph of
            // the audio process.
            let mut arguments = prepared.arguments.clone();
            arguments.pop();
            (arguments, audio_graph_of(&prepared))
        };

        let (plain_encoder, plain_audio) = prepare(loaded.clone());
        assert!(!plain_encoder
            .iter()
            .any(|argument| argument.contains("volume")));
        assert!(
            plain_audio.ends_with("concat=n=1:v=1:a=1[pv][a]"),
            "{plain_audio}"
        );

        let (gained_encoder, gained_audio) = prepare(settings::Preset {
            audio_gain_tenths_db: -10,
            ..loaded
        });
        assert_eq!(gained_encoder, plain_encoder);
        assert_eq!(
            gained_audio,
            plain_audio.replace(
                "concat=n=1:v=1:a=1[pv][a]",
                "concat=n=1:v=1:a=1[pv][ac];[ac]volume=-1.0dB[a]"
            )
        );
    }

    #[test]
    fn a_version_1_settings_file_prepares_the_command_of_version_1_and_saving_it_keeps_the_command()
    {
        // A user upgrades from the first release, and the settings file is still at schema
        // version 1. Each preset reads with the defaults of the keys versions 2 and 3 added: the
        // graph is the graph of version 1, byte for byte, and the arguments add `-pix_fmt yuv420p`
        // only, which names the format the graph already ends in. After a save writes the current
        // version, the same export prepares the same command.
        let directory = TestDirectory::new();
        let source = directory.path.join("source.mp4");
        fs::write(&source, b"media").unwrap();
        let destination = directory.path.join("out.mp4");
        let settings_path = directory.path.join(settings::SETTINGS_FILE_NAME);
        fs::write(&settings_path, settings::VERSION_1_FIXTURE).unwrap();
        // The frontend sends the preset as it loaded it from this file, so each preparation
        // below takes the preset from the file as it is at that time.
        let request = || ExportRequestWire {
            sources: vec![ExportSourceWire {
                id: "source".to_owned(),
                path: source.to_string_lossy().into_owned(),
                expected_revision: None,
                audio_stream: None,
                audio_only: false,
            }],
            pieces: vec![ExportPieceWire {
                source_id: "source".to_owned(),
                in_pts: Pts::new(0),
                out_pts: Pts::new(90_000),
            }],
            segment_count: 1,
            output_path: destination.to_string_lossy().into_owned(),
            preset: settings::load(&directory.path)
                .unwrap()
                .settings
                .presets
                .into_iter()
                .find(|preset| preset.id == "default-h264-mp4")
                .unwrap(),
            streams: ExportStreams::VideoAndAudio,
            audio_mode: ExportAudioMode::Encode,
            new_batch: false,
            adjusted_audio_gain_tenths_db: None,
        };
        let prepare = || {
            let request = request();
            prepare_export_with(
                PrepareRequest {
                    request: &request,
                    app_data_directory: &directory.path,
                    cache_directory: &directory.path.join("cache"),
                    cancel: &AtomicBool::new(false),
                    preview_windows: &PreviewWindows::default(),
                    stage: &PreparationStageCell::default(),
                    graph_file: &slash_graph_file,
                    front_graph: &no_front_graphs,
                    fault: &no_fault,
                },
                |_| {
                    Ok(FfmpegPaths {
                        ffmpeg: directory.path.join("ffmpeg"),
                        ffprobe: directory.path.join("ffprobe"),
                        origin: ExecutableOrigin::Path,
                    })
                },
                |_, _, _| Ok(sample_probe_with_audio()),
                first_packet_unread,
                sample_rate_not_read,
                no_audio_gaps,
            )
            .unwrap()
        };
        // The command without its last argument, the reservation, whose name counts up, and the
        // graph that preparation wrote into the work directory (ADR 055).
        let command = |prepared: &PreparedExport| -> (Vec<String>, String) {
            let mut arguments = prepared.arguments.clone();
            assert_eq!(
                arguments.pop().as_deref(),
                Some(path_to_string(prepared.pending.path()).as_str())
            );
            (arguments, graph_of(prepared))
        };

        let (from_version_1, graph_of_version_1) = command(&prepare());
        assert_eq!(
            graph_of_version_1,
            concat!(
                "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
                "[v0][pa0]concat=n=1:v=1:a=1[vc][pa];",
                "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=30[v0];",
                "[0:0]trim=start_pts=-22500:end_pts=90000,setpts=PTS-0,",
                "format=yuv420p,fps=30/1[f0];",
                "anullsrc=r=48000:cl=mono,atrim=end_sample=48000,aformat=f=fltp:r=48000[pa0];",
                "[pa]anullsink",
            )
        );
        let source_argument = path_to_string(&source);
        assert_eq!(
            from_version_1,
            vec![
                "-nostdin",
                "-hide_banner",
                "-loglevel",
                "error",
                "-progress",
                "pipe:1",
                "-nostats",
                "-y",
                "-copyts",
                "-i",
                source_argument.as_str(),
                "-f",
                "wav",
                "-i",
                "pipe:0",
                "-/filter_complex",
                "encoder.graph",
                "-map",
                "[v]",
                "-map",
                "1:a",
                "-map_chapters",
                "-1",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-crf",
                "20",
                "-c:a",
                "aac",
                "-b:a",
                "320k",
                "-movflags",
                "+faststart",
                "-f",
                "mp4",
            ]
        );
        // Loading the file to read its preset wrote nothing to it.
        assert_eq!(
            fs::read_to_string(&settings_path).unwrap(),
            settings::VERSION_1_FIXTURE
        );

        let upgraded = settings::save(
            &directory.path,
            &settings::load(&directory.path).unwrap().settings,
        )
        .unwrap();
        assert_eq!(upgraded.schema_version, 5);
        assert_eq!(command(&prepare()), (from_version_1, graph_of_version_1));
    }

    #[test]
    fn preparation_plans_before_it_reserves_anything() {
        // This is obligation 1, and the destination below is the one that can hold it: its
        // parent directory does not exist, and the two orders answer that differently.
        // `build_plan` reports `outputDirectoryMissing`; a reservation attempted first would
        // fail in the parent it cannot create and be reported as `outputNotWritable`.
        //
        // The directory destination of the test below cannot make this distinction, which is
        // why it is not the guard here: reserving against a directory *succeeds*, creating a
        // temporary file in the parent, `build_plan` then rejects it, the `?` drops the
        // `PendingOutput`, and its guard removes the file. Swap the two steps and the code
        // still reports `outputPathInvalid` and still leaves nothing behind.
        let directory = TestDirectory::new();
        let source = directory.path.join("source.mp4");
        fs::write(&source, b"media").unwrap();
        let destination = directory.path.join("missing").join("out.mp4");
        let request = ExportRequestWire {
            sources: vec![ExportSourceWire {
                id: "source".to_owned(),
                path: source.to_string_lossy().into_owned(),
                expected_revision: None,
                audio_stream: None,
                audio_only: false,
            }],
            pieces: vec![ExportPieceWire {
                source_id: "source".to_owned(),
                in_pts: Pts::new(0),
                out_pts: Pts::new(90_000),
            }],
            segment_count: 1,
            output_path: destination.to_string_lossy().into_owned(),
            preset: sample_preset("active"),
            streams: ExportStreams::VideoAndAudio,
            audio_mode: ExportAudioMode::Encode,
            new_batch: false,
            adjusted_audio_gain_tenths_db: None,
        };

        let error = prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path,
                cache_directory: &directory.path.join("cache"),
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &PreparationStageCell::default(),
                graph_file: &slash_graph_file,
                front_graph: &no_front_graphs,
                fault: &no_fault,
            },
            |_| {
                Ok(FfmpegPaths {
                    ffmpeg: directory.path.join("ffmpeg"),
                    ffprobe: directory.path.join("ffprobe"),
                    origin: ExecutableOrigin::Path,
                })
            },
            |_, _, _| Ok(sample_probe()),
            first_packet_unread,
            sample_rate_not_read,
            no_audio_gaps,
        )
        .unwrap_err();

        assert_eq!(error.code, ExportErrorCode::OutputDirectoryMissing);
    }

    #[test]
    fn preparation_rejects_a_destination_that_is_a_directory_in_preflight() {
        // A directory reserves successfully and fails only at the rename, after a whole
        // encode, so `build_plan` rejecting it before ffmpeg starts is worth a test of its
        // own. It is not the test that holds the order -- see the one above for why.
        let directory = TestDirectory::new();
        let source = directory.path.join("source.mp4");
        fs::write(&source, b"media").unwrap();
        let destination = directory.path.join("folder");
        fs::create_dir_all(&destination).unwrap();
        let request = ExportRequestWire {
            sources: vec![ExportSourceWire {
                id: "source".to_owned(),
                path: source.to_string_lossy().into_owned(),
                expected_revision: None,
                audio_stream: None,
                audio_only: false,
            }],
            pieces: vec![ExportPieceWire {
                source_id: "source".to_owned(),
                in_pts: Pts::new(0),
                out_pts: Pts::new(90_000),
            }],
            segment_count: 1,
            output_path: destination.to_string_lossy().into_owned(),
            preset: sample_preset("active"),
            streams: ExportStreams::VideoAndAudio,
            audio_mode: ExportAudioMode::Encode,
            new_batch: false,
            adjusted_audio_gain_tenths_db: None,
        };

        let error = prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path,
                cache_directory: &directory.path.join("cache"),
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &PreparationStageCell::default(),
                graph_file: &slash_graph_file,
                front_graph: &no_front_graphs,
                fault: &no_fault,
            },
            |_| {
                Ok(FfmpegPaths {
                    ffmpeg: directory.path.join("ffmpeg"),
                    ffprobe: directory.path.join("ffprobe"),
                    origin: ExecutableOrigin::Path,
                })
            },
            |_, _, _| Ok(sample_probe()),
            first_packet_unread,
            sample_rate_not_read,
            no_audio_gaps,
        )
        .unwrap_err();

        assert_eq!(error.code, ExportErrorCode::OutputPathInvalid);
        // Nothing was reserved beside the folder, so no temporary file was left behind.
        let leftovers = fs::read_dir(&directory.path)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
            .count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn preparation_rejects_a_read_only_destination_in_preflight() {
        // The whole path this check exists for, through the real `inspect_path` rather than a
        // fixed table: a destination the user protected must be refused before anything is
        // reserved and before ffmpeg is spawned. Without it, `fsutil::replace_file_within`
        // refuses the same file at the rename, and the user pays for the whole encode first --
        // see `a_rename_failure_with_no_operating_system_code_carries_no_detail`, which drives
        // that late refusal with this same destination.
        //
        // `set_readonly(true)` is what makes this run on both platforms: it clears every write bit
        // on Unix and sets the read-only attribute on Windows, and `Permissions::readonly` is what
        // both arms of `replace_file_within` read. Protecting the file takes one call on both
        // platforms; releasing it again does not, so the restore below is split by platform.
        let directory = TestDirectory::new();
        let source = directory.path.join("source.mp4");
        fs::write(&source, b"media").unwrap();
        let destination = directory.path.join("out.mp4");
        fs::write(&destination, b"a previous export the user protected").unwrap();
        let mut permissions = fs::metadata(&destination).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&destination, permissions).unwrap();
        let request = ExportRequestWire {
            sources: vec![ExportSourceWire {
                id: "source".to_owned(),
                path: source.to_string_lossy().into_owned(),
                expected_revision: None,
                audio_stream: None,
                audio_only: false,
            }],
            pieces: vec![ExportPieceWire {
                source_id: "source".to_owned(),
                in_pts: Pts::new(0),
                out_pts: Pts::new(90_000),
            }],
            segment_count: 1,
            output_path: destination.to_string_lossy().into_owned(),
            preset: sample_preset("active"),
            streams: ExportStreams::VideoAndAudio,
            audio_mode: ExportAudioMode::Encode,
            new_batch: false,
            adjusted_audio_gain_tenths_db: None,
        };

        let result = prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path,
                cache_directory: &directory.path.join("cache"),
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &PreparationStageCell::default(),
                graph_file: &slash_graph_file,
                front_graph: &no_front_graphs,
                fault: &no_fault,
            },
            |_| {
                Ok(FfmpegPaths {
                    ffmpeg: directory.path.join("ffmpeg"),
                    ffprobe: directory.path.join("ffprobe"),
                    origin: ExecutableOrigin::Path,
                })
            },
            |_, _, _| Ok(sample_probe()),
            first_packet_unread,
            sample_rate_not_read,
            no_audio_gaps,
        );

        // Release the file before the assertions, so a failing assertion cannot leave a file that
        // defeats `TestDirectory`'s own cleanup on Windows, where `remove_dir_all` refuses a
        // read-only file. `set_readonly(false)` is the right call for that on Windows, where the
        // attribute is the whole of it, but not on Unix, where it would set every write bit and
        // leave the file world-writable; an explicit 0o644 restores an ordinary mode instead and
        // is all `remove_dir_all` needs. `fsutil::replace_file_within` splits its own permission
        // work the same way, and for the same reason.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            fs::set_permissions(&destination, fs::Permissions::from_mode(0o644)).unwrap();
        }
        #[cfg(windows)]
        {
            let mut permissions = fs::metadata(&destination).unwrap().permissions();
            // The lint warns that this makes a file world writable on Unix. This arm is
            // Windows-only, where clearing the attribute is the whole of it.
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(false);
            fs::set_permissions(&destination, permissions).unwrap();
        }

        let error = match result {
            Err(error) => error,
            Ok(_) => panic!("a protected destination must be refused before the encode"),
        };
        assert_eq!(error.code, ExportErrorCode::OutputReadOnly);
        // The refusal happens before the reservation, so nothing was created beside the
        // destination and there is no temporary file for a guard to clean up.
        let leftovers = fs::read_dir(&directory.path)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
            .count();
        assert_eq!(leftovers, 0);
        assert_eq!(
            fs::read(&destination).unwrap(),
            b"a previous export the user protected",
            "the protected destination must keep its contents"
        );
    }

    #[test]
    fn a_cancel_before_preparation_starts_ends_it_without_discovering_ffmpeg() {
        // The twin of the pre-re-probe test below, at the other end. `start_export` claims the
        // slot before it hands preparation to the export thread, so a cancel can already be set
        // when the first step runs. That step is `discover`, which walks `PATH` and inspects
        // each candidate; an entry on a share that stopped answering holds it. Reading the flag
        // only later would spend that time for an answer nobody wants.
        let directory = TestDirectory::new();
        let discovered = RefCell::new(false);
        let request = ExportRequestWire {
            sources: vec![ExportSourceWire {
                id: "source".to_owned(),
                path: "/media/source.mp4".to_owned(),
                expected_revision: None,
                audio_stream: None,
                audio_only: false,
            }],
            pieces: vec![ExportPieceWire {
                source_id: "source".to_owned(),
                in_pts: Pts::new(0),
                out_pts: Pts::new(90_000),
            }],
            segment_count: 1,
            output_path: directory
                .path
                .join("out.mp4")
                .to_string_lossy()
                .into_owned(),
            preset: sample_preset("active"),
            streams: ExportStreams::VideoAndAudio,
            audio_mode: ExportAudioMode::Encode,
            new_batch: false,
            adjusted_audio_gain_tenths_db: None,
        };

        let error = prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path,
                cache_directory: &directory.path.join("cache"),
                cancel: &AtomicBool::new(true),
                preview_windows: &PreviewWindows::default(),
                stage: &PreparationStageCell::default(),
                graph_file: &slash_graph_file,
                front_graph: &no_front_graphs,
                fault: &no_fault,
            },
            |_| {
                *discovered.borrow_mut() = true;
                unreachable!()
            },
            |_, _, _| unreachable!(),
            first_packet_unread,
            sample_rate_not_read,
            no_audio_gaps,
        )
        .unwrap_err();

        assert_eq!(error.code, ExportErrorCode::Canceled);
        assert!(!*discovered.borrow());
    }

    #[test]
    fn a_cancel_before_the_re_probe_ends_preparation_without_spawning_ffprobe() {
        // The run holds the export slot for the whole of preparation, and the re-probe alone
        // can spend `PROBE_TIMEOUT`. A cancel read only after preparation returned would spend
        // that time for an answer nobody wants, which is what holds an application quit past
        // its budget.
        //
        // The flag is set from inside `discover`, after the check at the top of preparation has
        // passed, so this test reaches the pre-re-probe check rather than that first one. A flag
        // that started out set would stop the run at that first check and leave this one
        // untested.
        let directory = TestDirectory::new();
        let source = directory.path.join("source.mp4");
        fs::write(&source, b"media").unwrap();
        let cancel = AtomicBool::new(false);
        let probed = RefCell::new(false);
        let request = ExportRequestWire {
            sources: vec![ExportSourceWire {
                id: "source".to_owned(),
                path: source.to_string_lossy().into_owned(),
                expected_revision: None,
                audio_stream: None,
                audio_only: false,
            }],
            pieces: vec![ExportPieceWire {
                source_id: "source".to_owned(),
                in_pts: Pts::new(0),
                out_pts: Pts::new(90_000),
            }],
            segment_count: 1,
            output_path: directory
                .path
                .join("out.mp4")
                .to_string_lossy()
                .into_owned(),
            preset: sample_preset("active"),
            streams: ExportStreams::VideoAndAudio,
            audio_mode: ExportAudioMode::Encode,
            new_batch: false,
            adjusted_audio_gain_tenths_db: None,
        };

        let error = prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path,
                cache_directory: &directory.path.join("cache"),
                cancel: &cancel,
                preview_windows: &PreviewWindows::default(),
                stage: &PreparationStageCell::default(),
                graph_file: &slash_graph_file,
                front_graph: &no_front_graphs,
                fault: &no_fault,
            },
            |_| {
                cancel.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(FfmpegPaths {
                    ffmpeg: directory.path.join("ffmpeg"),
                    ffprobe: directory.path.join("ffprobe"),
                    origin: ExecutableOrigin::Path,
                })
            },
            |_, _, _| {
                *probed.borrow_mut() = true;
                unreachable!()
            },
            first_packet_unread,
            sample_rate_not_read,
            no_audio_gaps,
        )
        .unwrap_err();

        assert_eq!(error.code, ExportErrorCode::Canceled);
        assert!(!*probed.borrow());
    }

    #[test]
    fn a_cancel_during_the_re_probe_ends_preparation_with_nothing_reserved() {
        // The realistic timing: the flag is set while the re-probe runs, which is the step a
        // cancel is most likely to land in. Preparation must then stop before the reservation
        // rather than leave a temporary file on the user's disk for a run that never starts.
        let directory = TestDirectory::new();
        let source = directory.path.join("source.mp4");
        fs::write(&source, b"media").unwrap();
        let cancel = AtomicBool::new(false);
        let request = ExportRequestWire {
            sources: vec![ExportSourceWire {
                id: "source".to_owned(),
                path: source.to_string_lossy().into_owned(),
                expected_revision: None,
                audio_stream: None,
                audio_only: false,
            }],
            pieces: vec![ExportPieceWire {
                source_id: "source".to_owned(),
                in_pts: Pts::new(0),
                out_pts: Pts::new(90_000),
            }],
            segment_count: 1,
            output_path: directory
                .path
                .join("out.mp4")
                .to_string_lossy()
                .into_owned(),
            preset: sample_preset("active"),
            streams: ExportStreams::VideoAndAudio,
            audio_mode: ExportAudioMode::Encode,
            new_batch: false,
            adjusted_audio_gain_tenths_db: None,
        };

        let error = prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path,
                cache_directory: &directory.path.join("cache"),
                cancel: &cancel,
                preview_windows: &PreviewWindows::default(),
                stage: &PreparationStageCell::default(),
                graph_file: &slash_graph_file,
                front_graph: &no_front_graphs,
                fault: &no_fault,
            },
            |_| {
                Ok(FfmpegPaths {
                    ffmpeg: directory.path.join("ffmpeg"),
                    ffprobe: directory.path.join("ffprobe"),
                    origin: ExecutableOrigin::Path,
                })
            },
            |_, _, _| {
                cancel.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(sample_probe())
            },
            first_packet_unread,
            sample_rate_not_read,
            no_audio_gaps,
        )
        .unwrap_err();

        assert_eq!(error.code, ExportErrorCode::Canceled);
        let leftovers = fs::read_dir(&directory.path)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
            .count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn a_re_probe_that_a_cancel_stopped_ends_preparation_as_canceled() {
        // The re-probe runs under the flag of the run, and stops when the flag is set. Its
        // `Canceled` is the cancel of the user, not a failure of ffprobe.
        let directory = TestDirectory::new();
        let source = directory.path.join("source.mp4");
        fs::write(&source, b"media").unwrap();
        let cancel = AtomicBool::new(false);
        let request = request_expecting(&source, None);

        let error = prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path,
                cache_directory: &directory.path.join("cache"),
                cancel: &cancel,
                preview_windows: &PreviewWindows::default(),
                stage: &PreparationStageCell::default(),
                graph_file: &slash_graph_file,
                front_graph: &no_front_graphs,
                fault: &no_fault,
            },
            |_| {
                Ok(FfmpegPaths {
                    ffmpeg: directory.path.join("ffmpeg"),
                    ffprobe: directory.path.join("ffprobe"),
                    origin: ExecutableOrigin::Path,
                })
            },
            |_, _, flag| {
                // The probe gets the flag of the run itself.
                assert!(std::ptr::eq(flag, &cancel));
                cancel.store(true, std::sync::atomic::Ordering::SeqCst);
                Err(ProbeError::Canceled)
            },
            first_packet_unread,
            sample_rate_not_read,
            no_audio_gaps,
        )
        .unwrap_err();

        assert_eq!(error.code, ExportErrorCode::Canceled);
        assert_eq!(error.detail, None);
    }

    #[test]
    fn a_missing_ffmpeg_pair_is_reported_before_the_source_is_probed() {
        let directory = TestDirectory::new();
        let request = ExportRequestWire {
            sources: vec![ExportSourceWire {
                id: "source".to_owned(),
                path: "/media/source.mp4".to_owned(),
                expected_revision: None,
                audio_stream: None,
                audio_only: false,
            }],
            pieces: vec![piece("source", 0, 90_000)],
            segment_count: 1,
            output_path: directory
                .path
                .join("out.mp4")
                .to_string_lossy()
                .into_owned(),
            preset: sample_preset("active"),
            streams: ExportStreams::VideoAndAudio,
            audio_mode: ExportAudioMode::Encode,
            new_batch: false,
            adjusted_audio_gain_tenths_db: None,
        };

        let error = prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path,
                cache_directory: &directory.path.join("cache"),
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &PreparationStageCell::default(),
                graph_file: &slash_graph_file,
                front_graph: &no_front_graphs,
                fault: &no_fault,
            },
            |_| Err(LocateError::NotFound { inspected: vec![] }),
            |_, _, _| unreachable!(),
            first_packet_unread,
            sample_rate_not_read,
            no_audio_gaps,
        )
        .unwrap_err();

        assert_eq!(error.code, ExportErrorCode::FfmpegPairMissing);
        assert_eq!(error.detail, None);
    }

    #[test]
    fn a_re_probe_failure_keeps_the_stable_code_and_the_raw_diagnostic() {
        let error = map_reprobe_error(ProbeError::ProcessFailed {
            code: Some(7),
            stderr: b"decoder rejected input".to_vec(),
        });
        let spawn = map_reprobe_error(ProbeError::Spawn {
            source: std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied"),
        });

        assert_eq!(error.code, ExportErrorCode::FfprobeProcessFailed);
        assert_eq!(error.exit_code, Some(7));
        assert_eq!(error.detail.as_deref(), Some("decoder rejected input"));
        assert_eq!(spawn.code, ExportErrorCode::FfprobeSpawnFailed);
        assert_eq!(spawn.detail.as_deref(), Some("denied"));
    }

    #[test]
    fn a_re_probe_that_times_out_reports_its_own_code_and_not_a_spawn_failure() {
        // The re-probe runs with the export slot already claimed, so a stall that was
        // reported as any other code -- or not reported at all -- would leave the slot held
        // for the life of the process and refuse every later export.
        let error = map_reprobe_error(ProbeError::TimedOut {
            timeout: Duration::from_secs(30),
            stderr: b"could not read the source".to_vec(),
        });

        assert_eq!(error.code, ExportErrorCode::FfprobeTimedOut);
        assert_eq!(error.detail.as_deref(), Some("could not read the source"));
        assert_eq!(error.exit_code, None);
    }

    #[test]
    fn the_start_payload_reports_the_reserved_destination_and_the_timing_of_the_plan() {
        let directory = TestDirectory::new();
        let destination = directory.path.join("out.mp4");
        let plan = sample_plan();
        let pending = PendingOutput::reserve(&destination).unwrap();
        let prepared = PreparedExport {
            preset_id: "active".to_owned(),
            streams: ExportStreams::VideoAndAudio,
            segment_count: 1,
            plan,
            ffmpeg: PathBuf::from("/usr/bin/ffmpeg"),
            ffprobe: PathBuf::from("/usr/bin/ffprobe"),
            arguments: vec![],
            audio_arguments: None,
            pending,
            work: WorkDirectory::create(
                &destination.parent().unwrap().join("cache"),
                EXPORT_WORK_DIRECTORY,
            )
            .unwrap(),
        };

        let start = start_payload("42-7", &prepared);

        assert_eq!(start.run_id, "42-7");
        assert_eq!(start.preset_id, "active");
        assert_eq!(start.output_path, path_to_string(&destination));
        assert_eq!(start.segment_count, 1);
        assert_eq!(start.total_duration_us, 1_000_000);
        assert_eq!(start.expected_frames, Some(30));
    }

    #[test]
    fn a_cancel_that_lands_after_a_successful_exit_publishes_nothing() {
        // ADR 016's second cancel test, and obligation 5. The process stage below reports a
        // complete encode -- zero exit, the full expected frame count -- and cancels the run
        // from inside the call, which is the window the re-check exists for: the flag is set
        // after the last poll of the supervision loop and before the rename. Delete the
        // `slot.is_canceled()` re-check and this test fails on all three assertions.
        let directory = TestDirectory::new();
        let destination = directory.path.join("out.mp4");
        let plan = sample_plan();
        let pending = PendingOutput::reserve(&destination).unwrap();
        let reserved = pending.path().to_path_buf();
        let prepared = PreparedExport {
            preset_id: "active".to_owned(),
            streams: ExportStreams::VideoAndAudio,
            segment_count: 1,
            plan,
            ffmpeg: PathBuf::from("/usr/bin/ffmpeg"),
            ffprobe: PathBuf::from("/usr/bin/ffprobe"),
            arguments: vec![],
            audio_arguments: None,
            pending,
            work: WorkDirectory::create(
                &destination.parent().unwrap().join("cache"),
                EXPORT_WORK_DIRECTORY,
            )
            .unwrap(),
        };
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("42-7").unwrap();
        let events: RefCell<Vec<ExportEvent>> = RefCell::new(Vec::new());

        let error = run_export_with(
            &slot,
            prepared,
            "42-7",
            |event| events.borrow_mut().push(event),
            |_request, _on_progress| {
                assert!(registry.cancel("42-7"));
                Ok(ExportProcessOutcome {
                    status: ExportProcessStatus::Exited {
                        code: Some(0),
                        success: true,
                    },
                    stderr: Vec::new(),
                    last_progress: Some(sample_snapshot(Some(30))),
                })
            },
            |_, _, _| unreachable!("a plan with video is verified by its frame count"),
        )
        .unwrap_err();

        assert_eq!(error.code, ExportErrorCode::Canceled);
        // The rename never ran, so the file the user chose was never written, and the
        // reservation was deleted by the guard the early return dropped.
        assert!(!destination.exists());
        assert!(!reserved.exists());
        // A `publishing` event would have told the frontend the rename was under way.
        assert!(!events
            .borrow()
            .iter()
            .any(|event| matches!(event, ExportEvent::Publishing { .. })));
    }

    // -- the stream choice: preparation ---------------------------------------------------

    /// The sample probe with a 48000 Hz stereo audio stream at index 1.
    fn sample_probe_with_audio() -> MediaProbe {
        MediaProbe {
            audio: Some(crate::ffmpeg::AudioProbe {
                index: 1,
                codec: Some("aac".to_owned()),
                sample_rate: Some(48_000),
                channels: Some(2),
                start_time: None,
                duration: None,
                tagged_end: None,
                channel_layout: None,
                reported_packets: None,
                holds_no_packets: false,
                time_base: None,
            }),
            ..sample_probe()
        }
    }

    /// Prepare an export of a real source file with the given stream choice and probe, against
    /// injected discovery and settings.
    fn prepare_streams(
        directory: &TestDirectory,
        streams: ExportStreams,
        probe: MediaProbe,
    ) -> Result<PreparedExport, ExportCommandError> {
        prepare_reading_first_packet(
            directory,
            streams,
            probe,
            &[(0, 1)],
            &AtomicBool::new(false),
            first_packet_unread,
        )
    }

    /// [`prepare_streams`] over `segments`, in whole seconds of the sample probe's video, under
    /// `cancel`, with the read of the first audio packet injected and no read of the sample rate.
    fn prepare_reading_first_packet(
        directory: &TestDirectory,
        streams: ExportStreams,
        probe: MediaProbe,
        segments: &[(i64, i64)],
        cancel: &AtomicBool,
        first_audio_packet: impl FnMut(
            &Path,
            &Path,
            u32,
            &AtomicBool,
        ) -> Result<Option<FirstAudioPacket>, ProbeError>,
    ) -> Result<PreparedExport, ExportCommandError> {
        prepare_reading_audio(
            directory,
            streams,
            probe,
            segments,
            cancel,
            first_audio_packet,
            sample_rate_not_read,
        )
    }

    /// [`prepare_reading_first_packet`] with the read of the sample rate injected too.
    fn prepare_reading_audio(
        directory: &TestDirectory,
        streams: ExportStreams,
        probe: MediaProbe,
        segments: &[(i64, i64)],
        cancel: &AtomicBool,
        first_audio_packet: impl FnMut(
            &Path,
            &Path,
            u32,
            &AtomicBool,
        ) -> Result<Option<FirstAudioPacket>, ProbeError>,
        audio_sample_rate_at: impl FnMut(
            &Path,
            &Path,
            u64,
            u32,
            &AtomicBool,
        ) -> Result<Option<u32>, ProbeError>,
    ) -> Result<PreparedExport, ExportCommandError> {
        prepare_reading_audio_and_gaps(
            directory,
            streams,
            probe,
            segments,
            cancel,
            first_audio_packet,
            audio_sample_rate_at,
            no_audio_gaps,
        )
    }

    /// [`prepare_reading_first_packet`] with the read of the gaps inside the audio stream
    /// injected too.
    fn prepare_reading_gaps(
        directory: &TestDirectory,
        streams: ExportStreams,
        probe: MediaProbe,
        segments: &[(i64, i64)],
        cancel: &AtomicBool,
        first_audio_packet: impl FnMut(
            &Path,
            &Path,
            u32,
            &AtomicBool,
        ) -> Result<Option<FirstAudioPacket>, ProbeError>,
        audio_gaps: impl FnMut(
            &Path,
            &Path,
            &AudioGapRead<'_>,
            &AtomicBool,
        ) -> Result<AudioFrames, ProbeError>,
    ) -> Result<PreparedExport, ExportCommandError> {
        prepare_reading_audio_and_gaps(
            directory,
            streams,
            probe,
            segments,
            cancel,
            first_audio_packet,
            sample_rate_not_read,
            audio_gaps,
        )
    }

    /// [`prepare_reading_audio`] with the read of the gaps injected too.
    fn prepare_reading_audio_and_gaps(
        directory: &TestDirectory,
        streams: ExportStreams,
        probe: MediaProbe,
        segments: &[(i64, i64)],
        cancel: &AtomicBool,
        first_audio_packet: impl FnMut(
            &Path,
            &Path,
            u32,
            &AtomicBool,
        ) -> Result<Option<FirstAudioPacket>, ProbeError>,
        audio_sample_rate_at: impl FnMut(
            &Path,
            &Path,
            u64,
            u32,
            &AtomicBool,
        ) -> Result<Option<u32>, ProbeError>,
        audio_gaps: impl FnMut(
            &Path,
            &Path,
            &AudioGapRead<'_>,
            &AtomicBool,
        ) -> Result<AudioFrames, ProbeError>,
    ) -> Result<PreparedExport, ExportCommandError> {
        let source = directory.path.join("source.mp4");
        fs::write(&source, b"media").unwrap();
        let request = ExportRequestWire {
            sources: vec![ExportSourceWire {
                id: "source".to_owned(),
                path: source.to_string_lossy().into_owned(),
                expected_revision: None,
                audio_stream: None,
                audio_only: false,
            }],
            pieces: segments
                .iter()
                .map(|(in_seconds, out_seconds)| ExportPieceWire {
                    source_id: "source".to_owned(),
                    in_pts: Pts::new(in_seconds * 90_000),
                    out_pts: Pts::new(out_seconds * 90_000),
                })
                .collect(),
            segment_count: 1,
            output_path: directory
                .path
                .join("out.m4a")
                .to_string_lossy()
                .into_owned(),
            preset: sample_preset("active"),
            streams,
            audio_mode: ExportAudioMode::Encode,
            new_batch: false,
            adjusted_audio_gain_tenths_db: None,
        };
        prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path,
                cache_directory: &directory.path.join("cache"),
                cancel,
                preview_windows: &PreviewWindows::default(),
                stage: &PreparationStageCell::default(),
                graph_file: &slash_graph_file,
                front_graph: &no_front_graphs,
                fault: &no_fault,
            },
            |_| {
                Ok(FfmpegPaths {
                    ffmpeg: directory.path.join("ffmpeg"),
                    ffprobe: directory.path.join("ffprobe"),
                    origin: ExecutableOrigin::Path,
                })
            },
            {
                let mut probe = Some(probe);
                move |_, _, _| Ok(probe.take().expect("one source is probed once"))
            },
            first_audio_packet,
            audio_sample_rate_at,
            audio_gaps,
        )
    }

    /// The temporary files left in `directory`.
    fn leftover_reservations(directory: &TestDirectory) -> usize {
        fs::read_dir(&directory.path)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
            .count()
    }

    #[test]
    fn preparation_refuses_an_audio_only_export_of_a_source_without_audio() {
        let directory = TestDirectory::new();
        let error = match prepare_streams(&directory, ExportStreams::AudioOnly, sample_probe()) {
            Err(error) => error,
            Ok(_) => panic!("a source without audio has no audio to export"),
        };
        assert_eq!(error.code, ExportErrorCode::SourceHasNoAudio);
        // The planner refuses before the reservation, so nothing was written.
        assert_eq!(leftover_reservations(&directory), 0);
    }

    #[test]
    fn preparation_builds_an_audio_only_command_and_a_start_payload_without_a_frame_goal() {
        let directory = TestDirectory::new();
        let prepared = prepare_streams(
            &directory,
            ExportStreams::AudioOnly,
            sample_probe_with_audio(),
        )
        .unwrap();

        assert_eq!(prepared.streams, ExportStreams::AudioOnly);
        assert_eq!(prepared.plan.video, None);
        assert_eq!(prepared.ffprobe, directory.path.join("ffprobe"));
        for flag in ["-c:v", "[v]", "-crf"] {
            assert!(
                !prepared.arguments.iter().any(|argument| argument == flag),
                "{flag}: {:?}",
                prepared.arguments
            );
        }
        let muxer = prepared
            .arguments
            .iter()
            .position(|argument| argument == "-f")
            .unwrap();
        assert_eq!(prepared.arguments[muxer + 1], "mp4");

        // The facts of the run keep the choice and carry no frame goal, so the `started` event
        // has none either and the interface shows the progress as indeterminate (ADR 025).
        let start = start_payload("42-7", &prepared);
        assert_eq!(start.streams, ExportStreams::AudioOnly);
        assert_eq!(start.expected_frames, None);
        assert_eq!(start.total_duration_us, 1_000_000);
    }

    #[test]
    fn preparation_builds_a_video_only_command_with_no_audio_flag() {
        let directory = TestDirectory::new();
        let prepared = prepare_streams(
            &directory,
            ExportStreams::VideoOnly,
            sample_probe_with_audio(),
        )
        .unwrap();

        assert_eq!(prepared.plan.audio, None);
        for flag in ["-c:a", "[a]"] {
            assert!(
                !prepared.arguments.iter().any(|argument| argument == flag),
                "{flag}: {:?}",
                prepared.arguments
            );
        }
        let start = start_payload("42-7", &prepared);
        assert_eq!(start.streams, ExportStreams::VideoOnly);
        assert_eq!(start.expected_frames, Some(30));
    }

    // -- the first audio packet --------------------------------------------------------------

    /// The sample probe as the re-probe reads a Matroska source of 120 s whose audio starts
    /// after its first 5 s: the start and the length of the container, and the tag of the track
    /// (ADR 014 measurement 24).
    pub(crate) fn sample_probe_with_a_missed_audio_start() -> MediaProbe {
        let mut probe = MediaProbe {
            video_duration_ticks: Some(TickCount::new(120 * 90_000).unwrap()),
            approximate_duration_seconds: Some(120.0),
            ..sample_probe_with_audio()
        };
        let audio = probe.audio.as_mut().unwrap();
        audio.start_time = Some(Rational::new(0, 1).unwrap());
        audio.duration = Some(Rational::new(120, 1).unwrap());
        audio.tagged_end = Some(Rational::new(120, 1).unwrap());
        probe
    }

    /// The first packet of an MPEG-TS audio stream with the PID 0x101, at `seconds`.
    fn packet_at(seconds: i64) -> FirstAudioPacket {
        FirstAudioPacket {
            time: Rational::new(seconds, 1),
            position: Some(141_608_932),
            stream_id: Some(0x101),
        }
    }

    /// A read of the first audio packet that finds it at `seconds`.
    fn first_packet_at(
        seconds: i64,
    ) -> impl FnMut(&Path, &Path, u32, &AtomicBool) -> Result<Option<FirstAudioPacket>, ProbeError>
    {
        move |_, _, _, _| Ok(Some(packet_at(seconds)))
    }

    #[test]
    fn a_later_first_audio_packet_gives_the_plan_the_audio_start_the_re_probe_missed() {
        // The re-probe puts the audio at 0 s, so the plan does not see the late start and cannot
        // cut the silence in front of it. The first packet at 12 s corrects the start.
        let directory = TestDirectory::new();
        let cancel = AtomicBool::new(false);
        let read = RefCell::new(None);
        let prepared = prepare_reading_first_packet(
            &directory,
            ExportStreams::VideoAndAudio,
            sample_probe_with_a_missed_audio_start(),
            &[(0, 1)],
            &cancel,
            |ffprobe, source, stream, flag| {
                *read.borrow_mut() = Some((
                    ffprobe.to_path_buf(),
                    source.to_path_buf(),
                    stream,
                    std::ptr::eq(flag, &cancel),
                ));
                Ok(Some(packet_at(12)))
            },
        )
        .unwrap();

        // The read names the located ffprobe, the source, the absolute index of the audio
        // stream, and the cancel flag of this run.
        assert_eq!(
            read.into_inner(),
            Some((
                directory.path.join("ffprobe"),
                directory.path.join("source.mp4"),
                1,
                true
            ))
        );
        // The audio has its own process whatever its start (ADR 043). The start the packet gives
        // places the cut in front of it; see the next test.
        assert!(prepared.audio_arguments.is_some());
    }

    #[test]
    fn the_corrected_audio_start_gives_the_segment_its_cut() {
        // A segment from 0 s to 75 s needs 70 s of silence in front of audio that starts at 70 s.
        // The audio chain streams all of it but 0.25 s on each side (ADR 096), with and without
        // video. The re-probe alone puts the audio at 0 s, and gives no cut.
        for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
            let directory = TestDirectory::new();
            let prepared = prepare_reading_first_packet(
                &directory,
                streams,
                sample_probe_with_a_missed_audio_start(),
                &[(0, 75)],
                &AtomicBool::new(false),
                first_packet_at(70),
            )
            .unwrap();
            assert_eq!(
                prepared.plan.segments[0].audio_cuts,
                [AudioCut {
                    start: 12_000,
                    end: 3_348_000
                }]
            );
            let graph = if streams == ExportStreams::VideoAndAudio {
                audio_graph_of(&prepared)
            } else {
                graph_of(&prepared)
            };
            assert!(
                graph.contains("[p0_0]atrim=end_sample=12000,apad=whole_len=3348000[q0_0]"),
                "{graph}"
            );

            let directory = TestDirectory::new();
            let uncorrected = prepare_reading_first_packet(
                &directory,
                streams,
                sample_probe_with_a_missed_audio_start(),
                &[(0, 75)],
                &AtomicBool::new(false),
                first_packet_unread,
            )
            .unwrap();
            assert_eq!(uncorrected.plan.segments[0].audio_cuts, []);
        }
    }

    #[test]
    fn an_export_with_an_adjusted_gain_applies_it_in_place_of_the_gain_of_the_preset() {
        // ADR 061: the request keeps the preset of the settings file, with its gain of -1.0 dB.
        // The plan and the graph of the audio process carry the adjusted gain instead. An
        // adjusted gain of 0 adds no chain (ADR 054).
        for (adjusted, planned, filter) in [
            (None, -10, Some("volume=-1.0dB")),
            (Some(-37), -37, Some("volume=-3.7dB")),
            (Some(15), 15, Some("volume=1.5dB")),
            (Some(0), 0, None),
        ] {
            let directory = TestDirectory::new();
            let source = directory.path.join("source.mp4");
            fs::write(&source, b"media").unwrap();
            let mut preset = sample_preset("active");
            preset.audio_gain_tenths_db = -10;
            let request = ExportRequestWire {
                sources: vec![ExportSourceWire {
                    id: "source".to_owned(),
                    path: source.to_string_lossy().into_owned(),
                    expected_revision: None,
                    audio_stream: None,
                    audio_only: false,
                }],
                pieces: vec![ExportPieceWire {
                    source_id: "source".to_owned(),
                    in_pts: Pts::new(0),
                    out_pts: Pts::new(90_000),
                }],
                segment_count: 1,
                output_path: directory
                    .path
                    .join("out.mp4")
                    .to_string_lossy()
                    .into_owned(),
                preset,
                streams: ExportStreams::VideoAndAudio,
                audio_mode: ExportAudioMode::Encode,
                new_batch: false,
                adjusted_audio_gain_tenths_db: adjusted,
            };
            let prepared = prepare_export_with(
                PrepareRequest {
                    request: &request,
                    app_data_directory: &directory.path,
                    cache_directory: &directory.path.join("cache"),
                    cancel: &AtomicBool::new(false),
                    preview_windows: &PreviewWindows::default(),
                    stage: &PreparationStageCell::default(),
                    graph_file: &slash_graph_file,
                    front_graph: &no_front_graphs,
                    fault: &no_fault,
                },
                |_| {
                    Ok(FfmpegPaths {
                        ffmpeg: directory.path.join("ffmpeg"),
                        ffprobe: directory.path.join("ffprobe"),
                        origin: ExecutableOrigin::Path,
                    })
                },
                |_, _, _| Ok(sample_probe_with_a_missed_audio_start()),
                first_packet_unread,
                sample_rate_not_read,
                no_audio_gaps,
            )
            .unwrap();
            assert_eq!(
                prepared.plan.audio.as_ref().unwrap().gain_tenths_db,
                planned,
                "{adjusted:?}"
            );
            let graph = audio_graph_of(&prepared);
            match filter {
                Some(filter) => assert!(graph.contains(filter), "{adjusted:?}: {graph}"),
                None => assert!(!graph.contains("volume="), "{graph}"),
            }
        }
    }

    #[test]
    fn a_segment_that_ends_before_the_corrected_start_writes_its_silence_frame_by_frame() {
        // A segment from 0 s to 65 s ends before audio that starts at 70 s. It does not reach the
        // first sample, so it needs no cut: its chain writes 65 s of silence frame by frame (ADR
        // 014 measurement 23).
        let directory = TestDirectory::new();
        let prepared = prepare_reading_first_packet(
            &directory,
            ExportStreams::AudioOnly,
            sample_probe_with_a_missed_audio_start(),
            &[(0, 65)],
            &AtomicBool::new(false),
            first_packet_at(70),
        )
        .unwrap();
        assert_eq!(
            prepared.plan.audio.unwrap().expected_duration,
            Rational::new(65, 1).unwrap()
        );
        // With video the same: the audio process pads every chain the same way (ADR 043).
        let directory = TestDirectory::new();
        prepare_reading_first_packet(
            &directory,
            ExportStreams::VideoAndAudio,
            sample_probe_with_a_missed_audio_start(),
            &[(0, 65)],
            &AtomicBool::new(false),
            first_packet_at(70),
        )
        .unwrap();
    }

    /// The graph of the audio process of a prepared export, as preparation wrote it into the work
    /// directory (ADR 055). The command names the file.
    fn audio_graph_of(prepared: &PreparedExport) -> String {
        let audio = prepared
            .audio_arguments
            .as_ref()
            .expect("the export has an audio process");
        assert!(audio
            .windows(2)
            .any(|pair| pair == ["-/filter_complex", AUDIO_GRAPH_FILE]));
        fs::read_to_string(prepared.work.file_path(AUDIO_GRAPH_FILE)).unwrap()
    }

    /// The graph of the encoder of a prepared export, as preparation wrote it into the work
    /// directory (ADR 055). The command names the file.
    fn graph_of(prepared: &PreparedExport) -> String {
        assert!(prepared
            .arguments
            .windows(2)
            .any(|pair| pair == ["-/filter_complex", ENCODER_GRAPH_FILE]));
        fs::read_to_string(prepared.work.file_path(ENCODER_GRAPH_FILE)).unwrap()
    }

    /// The re-probe of a Matroska source of 120 s whose audio track holds no packets, as FFmpeg
    /// 9.0.2 wrote it: the start and the length of the container, and a `DURATION` tag of
    /// `00:00:00.000000000` (ADR 014 measurement 26).
    fn sample_probe_with_an_empty_audio_track() -> MediaProbe {
        let mut probe = sample_probe_with_a_missed_audio_start();
        probe.audio.as_mut().unwrap().tagged_end = Some(Rational::new(0, 1).unwrap());
        probe
    }

    // -- the read of the gaps inside the audio stream ------------------------------------------

    /// A read of the gaps inside the audio stream that a test expects never to run: no chain reads
    /// the stream, the plan refuses the segments, or a cancel ends the run first.
    fn gaps_not_read(
        _: &Path,
        _: &Path,
        _: &AudioGapRead<'_>,
        _: &AtomicBool,
    ) -> Result<AudioFrames, ProbeError> {
        unreachable!("the test expects no read of the gaps inside the audio stream")
    }

    /// The gaps that ffprobe reads in an audio stream that stops at 10 s and resumes at 100 s.
    fn gap_from_10_to_100(
        _: &Path,
        _: &Path,
        _: &AudioGapRead<'_>,
        _: &AtomicBool,
    ) -> Result<AudioFrames, ProbeError> {
        let gaps = vec![
            ffmpeg::AudioGap {
                from: None,
                to: Rational::new(0, 1).unwrap(),
            },
            ffmpeg::AudioGap {
                from: Some(Rational::new(10, 1).unwrap()),
                to: Rational::new(100, 1).unwrap(),
            },
        ];
        Ok(AudioFrames {
            fine_gaps: gaps.clone(),
            gaps,
            end: Some(Rational::new(120, 1).unwrap()),
            longest_frame: Rational::new(1024, 48_000),
            formats: Vec::new(),
        })
    }

    #[test]
    fn the_read_of_the_gaps_gets_the_stream_its_rate_and_the_segments_in_seconds() {
        let directory = TestDirectory::new();
        let read = RefCell::new(None);
        prepare_reading_gaps(
            &directory,
            ExportStreams::VideoAndAudio,
            sample_probe_with_a_missed_audio_start(),
            &[(60, 62), (3, 20)],
            &AtomicBool::new(false),
            first_packet_unread,
            |_, _, gap_read: &AudioGapRead<'_>, _| {
                *read.borrow_mut() = Some((
                    gap_read.stream_index,
                    gap_read.sample_rate,
                    gap_read.ranges.to_vec(),
                    gap_read.counted.to_vec(),
                    gap_read.min_gap,
                ));
                Ok(AudioFrames::default())
            },
        )
        .unwrap();
        let whole = |seconds| Rational::new(seconds, 1).unwrap();
        assert_eq!(
            read.into_inner(),
            Some((
                1,
                48_000,
                // The input of each piece: from 12 s in front of its seek to 12 s behind its end.
                vec![(Some(whole(43)), whole(74)), (None, whole(32))],
                // Each piece from 5 s in front of its In point, and from the start of the file when
                // the file starts less than 5 s in front of it.
                vec![(Some(whole(55)), whole(62)), (None, whole(20))],
                Rational::new(1, 10).unwrap(),
            ))
        );
    }

    #[test]
    fn a_long_gap_inside_the_audio_gets_a_cut_in_the_graph_of_the_audio() {
        for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
            let directory = TestDirectory::new();
            let prepared = prepare_reading_gaps(
                &directory,
                streams,
                sample_probe_with_a_missed_audio_start(),
                &[(5, 110)],
                &AtomicBool::new(false),
                first_packet_unread,
                gap_from_10_to_100,
            )
            .unwrap();
            // From 10.25 s to 99.75 s, 5.25 s behind the In point.
            assert_eq!(
                prepared.plan.segments[0].audio_cuts,
                [AudioCut {
                    start: 492_000,
                    end: 4_788_000
                }]
            );
            let graph = if streams == ExportStreams::VideoAndAudio {
                audio_graph_of(&prepared)
            } else {
                graph_of(&prepared)
            };
            assert!(
                graph.contains("[p0_0]atrim=end_sample=252000,apad=whole_len=4548000[q0_0]"),
                "{graph}"
            );
        }
    }

    #[test]
    fn too_many_long_gaps_refuse_the_export_before_the_reservation() {
        // 257 gaps of 61 s, with one second of audio in front of each.
        let too_many = |_: &Path, _: &Path, _: &AudioGapRead<'_>, _: &AtomicBool| {
            let whole = |seconds| Rational::new(seconds, 1).unwrap();
            Ok(AudioFrames {
                gaps: (0..257)
                    .map(|index| ffmpeg::AudioGap {
                        from: Some(whole(62 * index + 1)),
                        to: whole(62 * index + 62),
                    })
                    .collect(),
                end: Some(whole(62 * 257 + 1)),
                ..AudioFrames::default()
            })
        };
        for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
            let directory = TestDirectory::new();
            let error = prepare_reading_gaps(
                &directory,
                streams,
                sample_probe_with_a_missed_audio_start(),
                &[(0, 62 * 257 + 1)],
                &AtomicBool::new(false),
                first_packet_unread,
                too_many,
            )
            .map(|_| ())
            .unwrap_err();
            assert_eq!(error.code, ExportErrorCode::AudioGapTooLong);
            assert_eq!(leftover_reservations(&directory), 0);
        }
    }

    #[test]
    fn a_failed_read_of_the_gaps_cuts_no_gap_and_a_cancel_ends_the_run() {
        let directory = TestDirectory::new();
        let prepare = |cancel: &AtomicBool, gaps: Result<AudioFrames, ProbeError>| {
            prepare_reading_gaps(
                &directory,
                ExportStreams::VideoAndAudio,
                sample_probe_with_a_missed_audio_start(),
                &[(5, 110)],
                cancel,
                first_packet_unread,
                {
                    let mut gaps = Some(gaps);
                    move |_, _, _, _| gaps.take().expect("one source is read once")
                },
            )
        };
        let failed = ProbeError::ProcessFailed {
            code: Some(1),
            stderr: Vec::new(),
        };
        {
            let unread = prepare(&AtomicBool::new(false), Err(failed)).unwrap();
            assert_eq!(unread.plan.segments[0].audio_cuts, []);
        }
        let canceled = prepare(&AtomicBool::new(false), Err(ProbeError::Canceled));
        assert!(
            matches!(&canceled, Err(error) if error.code == ExportErrorCode::Canceled),
            "a cancel that stops the read ends the run"
        );
        // A cancel that arrives as the first read of the audio ends stops the run before the read
        // of the gaps starts.
        let cancel = AtomicBool::new(false);
        let error = prepare_reading_gaps(
            &directory,
            ExportStreams::VideoAndAudio,
            sample_probe_with_a_missed_audio_start(),
            &[(5, 110)],
            &cancel,
            |_, _, _, _| {
                cancel.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(Some(packet_at(0)))
            },
            gaps_not_read,
        );
        assert!(matches!(&error, Err(error) if error.code == ExportErrorCode::Canceled));
        assert_eq!(leftover_reservations(&directory), 0);
    }

    /// Read the gaps of one piece of `source` with `size_of` and `audio_gaps`.
    fn read_gaps_of(
        source: &Path,
        flv: Option<(&FlvInput, &Path)>,
        cancel: &AtomicBool,
        stage: &PreparationStageCell,
        size_of: impl FnOnce(&Path) -> Option<u64>,
        audio_gaps: impl FnOnce(
            &Path,
            &Path,
            &AudioGapRead<'_>,
            &AtomicBool,
        ) -> Result<AudioFrames, ProbeError>,
    ) -> Result<AudioFrames, ExportCommandError> {
        let ranges = gap_ranges(
            &sample_probe_with_audio(),
            &[vec![SegmentBoundary {
                source: 0,
                in_pts: Pts::new(0),
                out_pts: Pts::new(90_000),
            }]],
            flv.is_some(),
            ExportStreams::VideoAndAudio,
        )
        .unwrap();
        let check = AudioCheck::new([Some(ranges.checked())]);
        stage.start_check(Arc::clone(&check));
        read_audio_gaps(
            GapReadRequest {
                ffprobe: Path::new("ffprobe"),
                source,
                ranges: &ranges,
                flv,
                cancel,
                stage,
                check: &check.source(0),
            },
            size_of,
            audio_gaps,
        )
    }

    #[test]
    fn a_read_of_the_gaps_has_time_for_the_size_of_what_it_reads() {
        let directory = TestDirectory::new();
        let source = directory.path.join("source.flv");
        fs::write(&source, b"media").unwrap();
        let limit_of = |flv: Option<(&FlvInput, &Path)>, size_of: fn(&Path) -> Option<u64>| {
            let limit = Cell::new(Duration::ZERO);
            read_gaps_of(
                &source,
                flv,
                &AtomicBool::new(false),
                &PreparationStageCell::default(),
                size_of,
                |_, _, read, _| {
                    limit.set(read.timeout);
                    Ok(AudioFrames::default())
                },
            )
            .unwrap();
            limit.get().as_secs()
        };
        // The file on the disk has 5 bytes, a started second. A file without a size has none.
        assert_eq!(limit_of(None, file_size), 31);
        assert_eq!(limit_of(None, |_| None), 30);
        assert_eq!(file_size(&directory.path.join("missing")), None);
        // The slices of an FLV source stop at the size of the input, whatever the size of the file.
        let flv = FlvInput::with_one_head(0, 1_000_000_000, &[13]);
        assert_eq!(
            limit_of(Some((&flv, &directory.path)), |_| unreachable!()),
            130
        );
    }

    /// The ranges of the read of the gaps for one source whose container starts at
    /// `container_start`, with the pieces of `inputs`. Every time is in tenths of a second.
    fn ranges_in_tenths(
        container_start: Option<i64>,
        inputs: &[&[(i64, i64)]],
        has_slices: bool,
    ) -> GapRanges {
        let mut probe = sample_probe_with_audio();
        probe.format_start_time = container_start.map(tenths);
        gap_ranges_of(&probe, inputs, has_slices)
    }

    /// [`gap_ranges`] of the source `probe`, with the pieces of `inputs` in tenths of a second.
    fn gap_ranges_of(probe: &MediaProbe, inputs: &[&[(i64, i64)]], has_slices: bool) -> GapRanges {
        let piece = |&(start, end): &(i64, i64)| SegmentBoundary {
            source: 0,
            in_pts: Pts::new(start * 9_000),
            out_pts: Pts::new(end * 9_000),
        };
        let inputs: Vec<Vec<SegmentBoundary>> = inputs
            .iter()
            .map(|pieces| pieces.iter().map(piece).collect())
            .collect();
        gap_ranges(probe, &inputs, has_slices, ExportStreams::VideoAndAudio).unwrap()
    }

    fn tenths(tenths: i64) -> Rational {
        Rational::new(tenths, 10).unwrap()
    }

    #[test]
    fn the_read_of_the_formats_goes_12_s_beyond_each_input() {
        let some = |start, end| (Some(tenths(start)), tenths(end));
        let none = |end| (None, tenths(end));
        // The seek of an input lies 5 s in front of its first piece.
        for (container_start, inputs, by_seek, with_slices) in [
            (
                Some(0),
                &[&[(1_000, 1_100)][..]][..],
                vec![some(830, 1_220)],
                vec![some(950, 1_220)],
            ),
            // The 12 s reach the start of the container. At the limit, there is no start too.
            (
                Some(0),
                &[&[(171, 180)], &[(170, 180)], &[(60, 180)], &[(50, 180)]],
                vec![some(1, 300), none(300), none(300), none(300)],
                vec![some(121, 300), some(120, 300), some(10, 300), none(300)],
            ),
            (
                Some(100),
                &[&[(271, 300)], &[(270, 300)]],
                vec![some(101, 420), none(420)],
                vec![some(221, 420), some(220, 420)],
            ),
            // A container that starts in front of zero, and one without a start time.
            (
                Some(-10),
                &[&[(165, 170)], &[(160, 170)]],
                vec![some(-5, 290), none(290)],
                vec![some(115, 290), some(110, 290)],
            ),
            (
                None,
                &[&[(171, 180)]],
                vec![some(1, 300)],
                vec![some(121, 300)],
            ),
            // The pieces of one input are in one range, with the time between them. The earliest
            // one is not always the first one.
            (
                Some(0),
                &[
                    &[(1_000, 1_100), (5_000, 5_010)],
                    &[(4_000, 4_010), (2_000, 2_500)],
                ],
                vec![some(830, 5_130), some(1_830, 4_130)],
                vec![some(950, 5_130), some(1_950, 4_130)],
            ),
        ] {
            for (has_slices, expected) in [(false, by_seek), (true, with_slices)] {
                let ranges = ranges_in_tenths(container_start, inputs, has_slices);
                assert_eq!(ranges.ranges, expected, "{inputs:?} {has_slices}");
                // The last Out point of each input is 12 s in front of the end of its range.
                let ends = expected
                    .iter()
                    .map(|(_, end)| end.sub(tenths(120)).unwrap());
                assert_eq!(ranges.input_ends, ends.collect::<Vec<_>>());
                let pieces: usize = inputs.iter().map(|pieces| pieces.len()).sum();
                assert_eq!(ranges.counted.len(), pieces);
            }
        }
    }

    #[test]
    fn the_inputs_have_one_range_when_a_seek_in_the_audio_reads_the_file_from_its_start() {
        let some = |start, end| (Some(tenths(start)), tenths(end));
        let none = |end| (None, tenths(end));
        // Far from each other, and not in order of time. The second list has an input without a
        // seek.
        let far: &[&[(i64, i64)]] = &[&[(6_000, 6_100)], &[(1_000, 1_100)], &[(3_000, 3_100)]];
        let from_the_start: &[&[(i64, i64)]] = &[&[(6_000, 6_100)], &[(20, 30)]];
        let far_apart = vec![some(5_830, 6_220), some(830, 1_220), some(2_830, 3_220)];
        let with_none = vec![some(5_830, 6_220), none(150)];
        for (names, has_slices, one_range) in [
            ("matroska,webm", false, true),
            ("flv", false, true),
            ("flv", true, false),
            ("mov,mp4,m4a,3gp,3g2,mj2", false, false),
            ("mpegts", false, false),
        ] {
            let ranges = |inputs| {
                let mut probe = sample_probe_with_audio();
                probe.format_start_time = Some(tenths(0));
                probe.format_names = names.split(',').map(str::to_owned).collect();
                gap_ranges_of(&probe, inputs, has_slices)
            };
            let (far, from_the_start) = (ranges(far), ranges(from_the_start));
            if one_range {
                assert_eq!(far.ranges, [some(830, 6_220)], "{names}");
                assert_eq!(from_the_start.ranges, [none(6_220)], "{names}");
            } else if has_slices {
                let slices = [some(5_950, 6_220), some(950, 1_220), some(2_950, 3_220)];
                assert_eq!(far.ranges, slices, "{names}");
            } else {
                assert_eq!(far.ranges, far_apart, "{names}");
                assert_eq!(from_the_start.ranges, with_none, "{names}");
            }
            // The last Out points and the ranges of the gaps stay those of the pieces.
            assert_eq!(far.input_ends, [6_100, 1_100, 3_100].map(tenths), "{names}");
            assert_eq!(
                far.counted,
                [some(5_950, 6_100), some(950, 1_100), some(2_950, 3_100)],
                "{names}"
            );
            // The check of the audio counts what the read reads.
            let total = AudioCheck::new([Some(far.checked())]).progress().unwrap();
            let expected = if one_range {
                539
            } else {
                3 * if has_slices { 27 } else { 39 }
            };
            assert_eq!(total.total_us, expected * 1_000_000, "{names}");
        }
    }

    #[test]
    fn the_read_of_the_gaps_has_no_start_where_the_export_has_no_input_seek() {
        // The ranges that count for the gaps. The slices of an FLV input change none of them.
        let ranges_of = |container_start: Option<i64>, pieces: &[(i64, i64)]| {
            let [seek, slices] = [false, true]
                .map(|has_slices| ranges_in_tenths(container_start, &[pieces], has_slices));
            assert_eq!(seek.counted, slices.counted);
            seek.counted
        };
        let ten = Some(100);
        assert_eq!(ranges_of(ten, &[(120, 200)]), [(None, tenths(200))]);
        assert_eq!(
            ranges_of(ten, &[(160, 200)]),
            [(Some(tenths(110)), tenths(200))]
        );
        // At the limit, the seek of the export is zero, and the export writes none.
        assert_eq!(ranges_of(ten, &[(150, 200)]), [(None, tenths(200))]);
        assert_eq!(
            ranges_of(ten, &[(151, 200)]),
            [(Some(tenths(101)), tenths(200))]
        );
        // A container without a start time starts at zero for the plan.
        assert_eq!(
            ranges_of(None, &[(50, 60), (51, 60)]),
            [(None, tenths(60)), (Some(tenths(1)), tenths(60))]
        );
        // Each range has its margin before the ranges join: 5 s between two pieces make the ranges
        // touch, and 5.1 s do not.
        assert_eq!(
            ranges_of(None, &[(200, 300), (350, 400), (351, 400)]),
            [
                (Some(tenths(150)), tenths(300)),
                (Some(tenths(300)), tenths(400)),
                (Some(tenths(301)), tenths(400)),
            ]
        );
    }

    #[test]
    fn a_stop_that_the_failed_read_of_the_gaps_did_not_report_ends_the_run() {
        // The process fails in the poll in which the flag comes, and the runner looks at the exit
        // first.
        let cancel = AtomicBool::new(false);
        let error = read_gaps_of(
            Path::new("source.mp4"),
            None,
            &cancel,
            &PreparationStageCell::default(),
            |_| Some(1),
            |_, _, _, _| {
                cancel.store(true, Ordering::SeqCst);
                Err(ProbeError::ProcessFailed {
                    code: Some(1),
                    stderr: Vec::new(),
                })
            },
        )
        .unwrap_err();
        assert_eq!(error.code, ExportErrorCode::Canceled);
    }

    #[test]
    fn a_stop_during_the_look_at_the_size_starts_no_read_of_the_gaps() {
        let cancel = AtomicBool::new(false);
        let error = read_gaps_of(
            Path::new("source.mp4"),
            None,
            &cancel,
            &PreparationStageCell::default(),
            |_| {
                cancel.store(true, Ordering::SeqCst);
                Some(1)
            },
            gaps_not_read,
        )
        .unwrap_err();
        assert_eq!(error.code, ExportErrorCode::Canceled);
    }

    #[test]
    fn the_time_of_a_read_of_the_gaps_ends_with_the_read_also_when_it_fails() {
        let stage = PreparationStageCell::default();
        read_gaps_of(
            Path::new("source.mp4"),
            None,
            &AtomicBool::new(false),
            &stage,
            |_| Some(1),
            |_, _, _, _| {
                assert!(stage.long_reads().running.is_some());
                std::thread::sleep(Duration::from_millis(20));
                Err(ProbeError::Spawn {
                    source: std::io::ErrorKind::NotFound.into(),
                })
            },
        )
        .unwrap();
        let time = stage.reported_read_time();
        assert!(time >= Duration::from_millis(20), "{time:?}");
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(stage.reported_read_time(), time);
    }

    #[test]
    fn the_limit_of_a_read_of_the_gaps_grows_by_one_second_for_each_started_10_mb() {
        let clock = LongReadClock::default();
        let seconds = |size| clock.limit(size).as_secs();
        assert_eq!(seconds(None), 30);
        assert_eq!(seconds(Some(0)), 30);
        assert_eq!(seconds(Some(1)), 31);
        assert_eq!(seconds(Some(10_000_000)), 31);
        assert_eq!(seconds(Some(10_000_001)), 32);
        // A recording of 19 GB.
        assert_eq!(seconds(Some(19_000_000_000)), 30 + 1900);
        assert_eq!(seconds(Some(u64::MAX)), 30 + 12 * 60 * 60);
        // A decode also has the time that its pictures play (ADR 102).
        let of_a_decode = |size, played| {
            clock
                .limit_of_a_decode(size, Duration::from_secs(played))
                .as_secs()
        };
        assert_eq!(of_a_decode(Some(10_000_001), 3600), 32 + 3600);
        assert_eq!(of_a_decode(Some(1), u64::MAX), 30 + 12 * 60 * 60);
    }

    #[test]
    fn the_reads_of_the_gaps_of_one_preparation_share_12_hours_above_their_first_30_s() {
        let hour = Duration::from_secs(3600);
        let mut now = Instant::now();
        let mut clock = LongReadClock::default();
        let mut read = |size: u64, time: Duration| {
            let limit = clock.limit(Some(size));
            clock.running = Some((LongRead::AudioGaps, now, limit));
            now += time;
            clock.end(now);
            (limit, clock.time(now))
        };
        let half = ffmpeg::PROBE_TIMEOUT / 2;
        // 1 TB and more: every read asks for more than there is. A read that ends within its first
        // 30 s takes nothing of the 12 hours, and a read takes only the time that it ran.
        assert_eq!(read(u64::MAX, half), (12 * hour + 2 * half, half));
        let (limit, time) = read(u64::MAX, 7 * hour + 2 * half);
        assert_eq!(limit, 12 * hour + 2 * half);
        assert_eq!(time, 7 * hour + 3 * half);
        // The next source has the 5 hours that are left. It runs past its limit, and counts for no
        // more than the limit.
        let (limit, time) = read(u64::MAX, 9 * hour);
        assert_eq!(limit, 5 * hour + 2 * half);
        assert_eq!(time, 12 * hour + 5 * half);
        // Nothing is left.
        assert_eq!(read(u64::MAX, half).0, ffmpeg::PROBE_TIMEOUT);
    }

    #[test]
    fn a_scan_shares_the_12_hours_with_the_reads_of_the_gaps_and_has_a_time_of_its_own() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let seconds = Duration::from_secs;
        let mut clock = LongReadClock {
            running: Some((LongRead::FlvScan, at(0), seconds(200))),
            ..LongReadClock::default()
        };
        assert_eq!(clock.time(at(50)), seconds(50));
        assert_eq!(clock.reported_read_time(at(50)), Duration::ZERO);
        // A blocked call of the scan counts up to the limit.
        assert_eq!(clock.time(at(900)), seconds(200));
        clock.end(at(130));
        assert_eq!(clock.time(at(900)), seconds(130));
        assert_eq!(clock.reported_read_time(at(900)), Duration::ZERO);
        // The scan took 100 s above its first 30 s.
        let twelve_hours = 12 * 60 * 60;
        assert_eq!(
            clock.limit(Some(u64::MAX)),
            seconds(30 + twelve_hours - 100)
        );
        clock.running = Some((LongRead::AudioGaps, at(1_000), seconds(200)));
        assert_eq!(clock.time(at(1_010)), seconds(140));
        assert_eq!(clock.reported_read_time(at(1_010)), seconds(10));
        clock.end(at(1_040));
        assert_eq!(clock.time(at(1_040)), seconds(170));
        assert_eq!(clock.reported_read_time(at(1_040)), seconds(40));
        assert_eq!(
            clock.limit(Some(u64::MAX)),
            seconds(30 + twelve_hours - 110)
        );
    }

    #[test]
    fn a_copy_of_the_audio_gets_its_limit_again_with_each_progress_within_the_12_hours() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let seconds = Duration::from_secs;
        let mut clock = LongReadClock {
            running: Some((LongRead::AudioCopy, at(0), seconds(40))),
            ..LongReadClock::default()
        };
        // It counts for the report, as a read of the gaps does.
        assert_eq!(clock.reported_read_time(at(5)), seconds(5));
        assert_eq!(clock.time(at(100)), seconds(40));
        clock.extend(at(35), seconds(40));
        assert_eq!(clock.time(at(100)), seconds(75));
        clock.extend(at(70), seconds(40));
        clock.end(at(90));
        assert_eq!(clock.time(at(500)), seconds(90));
        assert_eq!(clock.reported_read_time(at(500)), seconds(90));
        // The copy took 60 s of the 12 hours, and the check gets what is left.
        let twelve_hours = 12 * 60 * 60;
        assert_eq!(clock.limit(Some(u64::MAX)), seconds(30 + twelve_hours - 60));
        clock.running = Some((LongRead::AudioGaps, at(600), seconds(40)));
        assert_eq!(clock.reported_read_time(at(610)), seconds(100));
        clock.end(at(610));
        // A copy that always gets further ends with the 12 hours.
        clock.running = Some((LongRead::AudioCopy, at(1_000), seconds(40)));
        clock.extend(at(1_000 + 2 * twelve_hours), seconds(40));
        assert_eq!(clock.running.unwrap().2, seconds(30 + twelve_hours - 60));
        // Without a read, nothing gets a limit.
        clock.end(at(1_010));
        clock.extend(at(1_020), seconds(40));
        assert!(clock.running.is_none());
    }

    #[test]
    fn the_progress_of_a_copy_only_grows_and_stays_below_its_total() {
        let mut probe = sample_probe();
        probe.approximate_duration_seconds = Some(100.0);
        probe.format_start_time = Rational::new(50, 1);
        let of = |reached: &[Reached]| {
            let mut progress = CopyProgress::new(&probe).unwrap();
            for &reached in reached {
                progress.reach(reached);
            }
            assert_eq!(progress.total_us, 100_000_000);
            progress.read_us
        };
        assert_eq!(of(&[]), 0);
        assert_eq!(of(&[Reached::Bytes(0.25)]), 25_000_000);
        assert_eq!(of(&[Reached::Bytes(1.0)]), 99_999_999);
        // The first time above 0 tells what the times count from.
        assert_eq!(of(&[Reached::Time(20_000_000)]), 20_000_000);
        assert_eq!(of(&[Reached::Time(70_000_000)]), 20_000_000);
        let elapsed = [0, 49_000_000, 50_000_000, 90_000_000].map(Reached::Time);
        assert_eq!(of(&elapsed), 90_000_000);
        let absolute = [0, 51_000_000, 90_000_000].map(Reached::Time);
        assert_eq!(of(&absolute), 40_000_000);
        assert_eq!(of(&[Reached::Time(400_000_000)]), 99_999_999);
        let back = [Reached::Time(30_000_000), Reached::Time(10_000_000)];
        assert_eq!(of(&back), 30_000_000);
        for unknown in [None, Some(0.0)] {
            probe.approximate_duration_seconds = unknown;
            assert!(CopyProgress::new(&probe).is_none());
        }
    }

    #[test]
    fn a_preparation_reports_its_copy_and_then_its_check() {
        let mut reports = Vec::new();
        let prepared = prepare_on_helper(
            "copy-test",
            &AtomicBool::new(false),
            each_report(),
            |progress| reports.push((progress.step, progress.read_us, progress.total_us)),
            |_, stage| {
                let mut probe = sample_probe();
                probe.approximate_duration_seconds = Some(20.0);
                let copy = stage.start_audio_copy(Some(1), &probe);
                assert_eq!(copy.limit, Duration::from_secs(31));
                wait_for_a_look(stage);
                copy.reached(Reached::Bytes(0.5));
                wait_for_a_look(stage);
                drop(copy);
                let check = check_of_ten_seconds(stage);
                check.read_to(4);
                wait_for_a_look(stage);
                check.end();
                Ok(())
            },
        );
        prepared.unwrap();
        let (copy, check) = (AudioReadStep::Copy, AudioReadStep::Check);
        // A look between the start of the check and its first value can give one more report.
        reports.retain(|report| *report != (check, 0, 10_000_000));
        assert_eq!(
            reports,
            [
                (copy, 0, 20_000_000),
                (copy, 10_000_000, 20_000_000),
                (check, 4_000_000, 10_000_000),
                (check, 10_000_000, 10_000_000),
            ]
        );
    }

    #[test]
    fn a_large_source_that_reads_fast_leaves_the_12_hours_to_the_next_one() {
        // 432 GB ask for all of the 12 hours.
        let size = Some(432_000_000_000);
        let now = Instant::now();
        let mut clock = LongReadClock::default();
        let limit = clock.limit(size);
        assert_eq!(limit.as_secs(), 43_200 + 30);
        clock.running = Some((LongRead::AudioGaps, now, limit));
        clock.end(now + Duration::from_secs(60));
        assert_eq!(clock.limit(size).as_secs(), 43_170 + 30);
    }

    #[test]
    fn the_clock_of_the_reads_counts_a_running_read_up_to_its_limit_and_an_ended_one_once() {
        let start = Instant::now();
        let at = |milliseconds| start + Duration::from_millis(milliseconds);
        let ms = Duration::from_millis;
        let mut clock = LongReadClock::default();
        assert_eq!(clock.time(at(5)), Duration::ZERO);
        clock.running = Some((LongRead::AudioGaps, at(100), ms(50)));
        // A look from in front of the start counts nothing.
        assert_eq!(clock.time(at(90)), Duration::ZERO);
        assert_eq!(clock.time(at(130)), ms(30));
        assert_eq!(clock.time(at(900)), ms(50));
        clock.end(at(140));
        assert_eq!(clock.time(at(140)), ms(40));
        assert_eq!(clock.time(at(900)), ms(40));
        clock.running = Some((LongRead::AudioGaps, at(1000), ms(50)));
        assert_eq!(clock.time(at(1010)), ms(50));
    }

    #[test]
    fn the_gaps_are_not_read_when_no_chain_reads_the_audio_stream() {
        let directory = TestDirectory::new();
        // A video-only export reads no audio.
        prepare_reading_gaps(
            &directory,
            ExportStreams::VideoOnly,
            sample_probe_with_a_missed_audio_start(),
            &[(5, 110)],
            &AtomicBool::new(false),
            first_packet_unread,
            gaps_not_read,
        )
        .unwrap();
        // A stream without packets is read by no chain: its chains generate their silence.
        prepare_reading_gaps(
            &directory,
            ExportStreams::VideoAndAudio,
            sample_probe_with_an_empty_audio_track(),
            &[(5, 110)],
            &AtomicBool::new(false),
            no_first_packet,
            gaps_not_read,
        )
        .unwrap();
        // The plan refuses no segments, more segments than it takes, an In point that is not before
        // its Out point, and a stream without a sample rate.
        for (segments, code) in [
            (Vec::new(), ExportErrorCode::NoSegments),
            (
                vec![(0, 1); MAX_EXPORT_PIECES + 1],
                ExportErrorCode::TooManySegments,
            ),
        ] {
            let refused = prepare_reading_gaps(
                &directory,
                ExportStreams::VideoAndAudio,
                sample_probe_with_a_missed_audio_start(),
                &segments,
                &AtomicBool::new(false),
                first_packet_unread,
                gaps_not_read,
            );
            assert!(
                matches!(&refused, Err(error) if error.code == code),
                "{code:?}"
            );
        }
        let refused = prepare_reading_gaps(
            &directory,
            ExportStreams::VideoAndAudio,
            sample_probe_with_a_missed_audio_start(),
            &[(5, 5)],
            &AtomicBool::new(false),
            first_packet_unread,
            gaps_not_read,
        );
        assert!(matches!(&refused, Err(error) if error.code == ExportErrorCode::InvalidSegment));
        let mut probe = sample_probe_with_a_missed_audio_start();
        probe.audio.as_mut().unwrap().sample_rate = None;
        let refused = prepare_reading_gaps(
            &directory,
            ExportStreams::VideoAndAudio,
            probe,
            &[(5, 110)],
            &AtomicBool::new(false),
            first_packet_unread,
            gaps_not_read,
        );
        assert!(
            matches!(&refused, Err(error) if error.code == ExportErrorCode::SourceAudioRateUnknown)
        );
    }

    #[test]
    fn a_stream_without_packets_generates_silence_and_opens_no_input_for_the_audio() {
        // Read as audio, the track gives no frame before the end of the file, and FFmpeg keeps the
        // decoded video until then. The read of the first packet finds none and reports no error.
        let directory = TestDirectory::new();
        let prepared = prepare_reading_first_packet(
            &directory,
            ExportStreams::VideoAndAudio,
            sample_probe_with_an_empty_audio_track(),
            &[(0, 1), (30, 32)],
            &AtomicBool::new(false),
            no_first_packet,
        )
        .unwrap();
        let audio = prepared.plan.audio.as_ref().unwrap();
        assert_eq!(
            prepared.plan.sources[0]
                .audio
                .as_ref()
                .unwrap()
                .silence_layout
                .as_deref(),
            Some("stereo")
        );
        assert_eq!(audio.expected_duration, Rational::new(3, 1).unwrap());
        // One process: no chain reads the stream, so nothing waits for it.
        assert!(prepared.audio_arguments.is_none());
        // One input for each segment, and none for the audio; no chain reads stream 1.
        let inputs = prepared
            .arguments
            .iter()
            .filter(|argument| *argument == "-i")
            .count();
        assert_eq!(inputs, 2);
        let graph = graph_of(&prepared);
        assert!(!graph.contains(":1]"), "{graph}");
        assert!(
            graph.contains(
                "anullsrc=r=48000:cl=stereo,atrim=end_sample=96000,\
                 aformat=f=fltp:r=48000:cl=stereo[a1]"
            ),
            "{graph}"
        );

        // A read that fails says nothing about the stream, so the chains read it, as before.
        let directory = TestDirectory::new();
        let prepared = prepare_reading_first_packet(
            &directory,
            ExportStreams::VideoAndAudio,
            sample_probe_with_an_empty_audio_track(),
            &[(0, 1), (30, 32)],
            &AtomicBool::new(false),
            first_packet_unread,
        )
        .unwrap();
        assert_eq!(
            prepared.plan.sources[0]
                .audio
                .as_ref()
                .unwrap()
                .silence_layout,
            None
        );
        assert!(audio_graph_of(&prepared).contains("[0:1]aformat=r=48000,atrim="));
    }

    #[test]
    fn a_container_that_records_audio_overrules_a_read_that_found_no_packet() {
        // A read error that no demuxer reports ends the read as the end of the file does. A
        // positive `DURATION` tag, or a count of packets in the index of an MP4 file, shows that
        // the track holds audio, so the chains read it.
        let mut counted = sample_probe_with_an_empty_audio_track();
        counted.audio.as_mut().unwrap().reported_packets = Some(5626);
        for probe in [sample_probe_with_a_missed_audio_start(), counted] {
            let directory = TestDirectory::new();
            let prepared = prepare_reading_first_packet(
                &directory,
                ExportStreams::VideoAndAudio,
                probe,
                &[(0, 1)],
                &AtomicBool::new(false),
                no_first_packet,
            )
            .unwrap();
            assert_eq!(
                prepared.plan.sources[0]
                    .audio
                    .as_ref()
                    .unwrap()
                    .silence_layout,
                None
            );
            assert!(audio_graph_of(&prepared).contains("[0:1]aformat=r=48000,atrim="));
        }
        // A count of zero contradicts nothing.
        let mut empty = sample_probe_with_an_empty_audio_track();
        empty.audio.as_mut().unwrap().reported_packets = Some(0);
        let directory = TestDirectory::new();
        let prepared = prepare_reading_first_packet(
            &directory,
            ExportStreams::VideoAndAudio,
            empty,
            &[(0, 1)],
            &AtomicBool::new(false),
            no_first_packet,
        )
        .unwrap();
        assert!(prepared.plan.sources[0]
            .audio
            .as_ref()
            .unwrap()
            .silence_layout
            .is_some());
    }

    #[test]
    fn an_audio_only_export_of_a_stream_without_packets_is_refused_as_a_source_without_audio() {
        let directory = TestDirectory::new();
        let error = match prepare_reading_first_packet(
            &directory,
            ExportStreams::AudioOnly,
            sample_probe_with_an_empty_audio_track(),
            &[(0, 1)],
            &AtomicBool::new(false),
            no_first_packet,
        ) {
            Err(error) => error,
            Ok(_) => panic!("an empty stream gives no audio to export"),
        };
        assert_eq!(error.code, ExportErrorCode::SourceHasNoAudio);
        assert_eq!(leftover_reservations(&directory), 0);
    }

    #[test]
    fn a_cancel_that_arrives_as_the_read_finds_no_packet_ends_the_run_as_canceled() {
        // Without the check after the reads, the plan would refuse this audio-only export with
        // `sourceHasNoAudio` and report that instead of the cancel.
        let directory = TestDirectory::new();
        let cancel = AtomicBool::new(false);
        let error = match prepare_reading_first_packet(
            &directory,
            ExportStreams::AudioOnly,
            sample_probe_with_an_empty_audio_track(),
            &[(0, 1)],
            &cancel,
            |_, _, _, flag| {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(None)
            },
        ) {
            Err(error) => error,
            Ok(_) => panic!("the run was canceled"),
        };
        assert_eq!(error.code, ExportErrorCode::Canceled);
        assert_eq!(leftover_reservations(&directory), 0);
    }

    #[test]
    fn a_first_audio_packet_at_or_before_the_reported_start_leaves_the_command_as_it_was() {
        // A source that the re-probe reads correctly: its first packet lies at the reported start,
        // or before it by the priming of the encoder. The plan and the commands do not change, byte
        // for byte.
        //
        // The plan, the encoder's command without the reservation, and the audio process's
        // command (ADR 043).
        type PlanAndCommands = (ExportPlan, Vec<String>, Option<Vec<String>>);
        let plan_and_commands = |prepared: PreparedExport| -> PlanAndCommands {
            let mut arguments = prepared.arguments.clone();
            arguments.pop();
            (
                prepared.plan.clone(),
                arguments,
                prepared.audio_arguments.clone(),
            )
        };
        let directory = TestDirectory::new();
        let mut probe = sample_probe_with_a_missed_audio_start();
        probe.audio.as_mut().unwrap().start_time = Rational::new(3, 5);
        for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
            let expected = plan_and_commands(
                prepare_reading_first_packet(
                    &directory,
                    streams,
                    probe.clone(),
                    &[(0, 1), (30, 40)],
                    &AtomicBool::new(false),
                    first_packet_unread,
                )
                .unwrap(),
            );
            assert_eq!(
                expected.0.separate_audio_process(),
                streams == ExportStreams::VideoAndAudio
            );
            for time in [Rational::new(3, 5), Rational::new(2, 5)] {
                let first_packet = FirstAudioPacket {
                    time,
                    ..packet_at(0)
                };
                let prepared = prepare_reading_first_packet(
                    &directory,
                    streams,
                    probe.clone(),
                    &[(0, 1), (30, 40)],
                    &AtomicBool::new(false),
                    move |_, _, _, _| Ok(Some(first_packet)),
                )
                .unwrap();
                assert_eq!(plan_and_commands(prepared), expected, "{first_packet:?}");
            }
        }
    }

    #[test]
    fn the_first_audio_packet_is_read_only_for_an_export_that_writes_the_audio_of_a_source() {
        let directory = TestDirectory::new();
        let never = |_: &Path,
                     _: &Path,
                     _: u32,
                     _: &AtomicBool|
         -> Result<Option<FirstAudioPacket>, ProbeError> {
            unreachable!("nothing reads the audio")
        };
        prepare_reading_first_packet(
            &directory,
            ExportStreams::VideoOnly,
            sample_probe_with_a_missed_audio_start(),
            &[(0, 1)],
            &AtomicBool::new(false),
            never,
        )
        .unwrap();
        prepare_reading_first_packet(
            &directory,
            ExportStreams::VideoAndAudio,
            sample_probe(),
            &[(0, 1)],
            &AtomicBool::new(false),
            never,
        )
        .unwrap();
    }

    /// The sample probe as the re-probe reads an MPEG-TS source of 120 s whose audio starts after
    /// its first 5 s: the start and the length of the container, and no sample rate (ADR 014
    /// measurement 25).
    fn sample_probe_with_a_missed_audio_rate() -> MediaProbe {
        let mut probe = MediaProbe {
            format_names: vec!["mpegts".to_owned()],
            format_long_name: Some("MPEG-TS (MPEG-2 Transport Stream)".to_owned()),
            ..sample_probe_with_a_missed_audio_start()
        };
        let audio = probe.audio.as_mut().unwrap();
        audio.sample_rate = None;
        audio.tagged_end = None;
        probe
    }

    #[test]
    fn a_sample_rate_the_re_probe_missed_is_read_from_the_position_of_the_first_audio_packet() {
        let directory = TestDirectory::new();
        let cancel = AtomicBool::new(false);
        let read = RefCell::new(None);
        let prepared = prepare_reading_audio(
            &directory,
            ExportStreams::VideoAndAudio,
            sample_probe_with_a_missed_audio_rate(),
            &[(0, 1)],
            &cancel,
            first_packet_at(12),
            |ffprobe, source, position, stream_id, flag| {
                *read.borrow_mut() = Some((
                    ffprobe.to_path_buf(),
                    source.to_path_buf(),
                    position,
                    stream_id,
                    std::ptr::eq(flag, &cancel),
                ));
                Ok(Some(44_100))
            },
        )
        .unwrap();

        // The read names the located ffprobe, the source, the position of the first packet, the id
        // of its stream, and the cancel flag of this run.
        assert_eq!(
            read.into_inner(),
            Some((
                directory.path.join("ffprobe"),
                directory.path.join("source.mp4"),
                141_608_932,
                0x101,
                true
            ))
        );
        let audio = prepared.plan.sources[0].audio.as_ref().unwrap();
        assert_eq!(audio.sample_rate, 44_100);
        // The ticks of the cut count that rate: one second is 44100 of them.
        assert_eq!(prepared.plan.segments[0].audio_out_tick, Some(44_100));
        // The audio process converts from that rate.
        let graph = audio_graph_of(&prepared);
        assert!(graph.contains("aformat=r=44100,atrim="), "{graph}");
    }

    #[test]
    fn a_read_of_the_sample_rate_that_fails_leaves_the_audio_refused_as_before() {
        let failures = [
            Ok(None),
            Err(ProbeError::Spawn {
                source: std::io::Error::new(std::io::ErrorKind::NotFound, "gone"),
            }),
            Err(ProbeError::ProcessFailed {
                code: Some(1),
                stderr: Vec::new(),
            }),
            Err(ProbeError::Parse {
                source: crate::ffmpeg::ProbeParseError::Json(
                    serde_json::from_slice::<serde_json::Value>(b"{").unwrap_err(),
                ),
                stderr: Vec::new(),
            }),
            Err(ProbeError::TimedOut {
                timeout: Duration::from_secs(30),
                stderr: Vec::new(),
            }),
        ];
        for failure in failures {
            let directory = TestDirectory::new();
            let shown = format!("{failure:?}");
            let error = match prepare_reading_audio(
                &directory,
                ExportStreams::AudioOnly,
                sample_probe_with_a_missed_audio_rate(),
                &[(20, 30)],
                &AtomicBool::new(false),
                first_packet_at(12),
                {
                    let mut failure = Some(failure);
                    move |_, _, _, _, _| failure.take().expect("one source is read once")
                },
            ) {
                Err(error) => error,
                Ok(_) => panic!("{shown}: the rate stays unknown"),
            };
            assert_eq!(
                error.code,
                ExportErrorCode::SourceAudioRateUnknown,
                "{shown}"
            );
            assert_eq!(leftover_reservations(&directory), 0);
        }
    }

    #[test]
    fn the_sample_rate_is_read_only_from_a_packet_with_a_position_and_a_stream_id() {
        for packet in [
            None,
            Some(FirstAudioPacket {
                position: None,
                ..packet_at(12)
            }),
            Some(FirstAudioPacket {
                stream_id: None,
                ..packet_at(12)
            }),
        ] {
            let directory = TestDirectory::new();
            let error = match prepare_reading_audio(
                &directory,
                ExportStreams::VideoAndAudio,
                sample_probe_with_a_missed_audio_rate(),
                &[(0, 1)],
                &AtomicBool::new(false),
                move |_, _, _, _| Ok(packet),
                sample_rate_not_read,
            ) {
                Err(error) => error,
                Ok(_) => panic!("{packet:?}: the rate stays unknown"),
            };
            assert_eq!(error.code, ExportErrorCode::SourceAudioRateUnknown);
        }
    }

    #[test]
    fn a_sample_rate_is_not_read_in_a_container_whose_streams_have_no_id_to_read_it_by() {
        // The plan refuses the audio whatever its start, so neither read runs: the first could
        // spend the whole deadline before the same refusal.
        let never_first = |_: &Path,
                           _: &Path,
                           _: u32,
                           _: &AtomicBool|
         -> Result<Option<FirstAudioPacket>, ProbeError> {
            unreachable!("the rate cannot be read in this container")
        };
        for format_names in [vec!["mov", "mp4"], vec!["matroska", "webm"]] {
            let directory = TestDirectory::new();
            let probe = MediaProbe {
                format_names: format_names.iter().map(|name| (*name).to_owned()).collect(),
                ..sample_probe_with_a_missed_audio_rate()
            };
            let error = match prepare_reading_audio(
                &directory,
                ExportStreams::VideoAndAudio,
                probe,
                &[(0, 1)],
                &AtomicBool::new(false),
                never_first,
                sample_rate_not_read,
            ) {
                Err(error) => error,
                Ok(_) => panic!("{format_names:?}: the rate stays unknown"),
            };
            assert_eq!(error.code, ExportErrorCode::SourceAudioRateUnknown);
        }
        // MPEG-PS is the other container whose rate the reads find.
        assert!(rate_readable_from_packets(&["mpeg".to_owned()]));
        assert!(rate_readable_from_packets(&["mpegts".to_owned()]));
        assert!(!rate_readable_from_packets(&["mpegtsraw".to_owned()]));
    }

    #[test]
    fn a_cancel_before_or_during_the_read_of_the_sample_rate_ends_the_run_with_nothing_reserved() {
        // Before: the first read finished in the same poll as the cancel, so the second must not
        // start. During: the second read reports the cancel. The flag stays unset there, so only
        // the mapping of that report can end the run as canceled.
        let directory = TestDirectory::new();
        let error = match prepare_reading_audio(
            &directory,
            ExportStreams::VideoAndAudio,
            sample_probe_with_a_missed_audio_rate(),
            &[(0, 1)],
            &AtomicBool::new(false),
            |_, _, _, cancel| {
                cancel.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(Some(packet_at(12)))
            },
            sample_rate_not_read,
        ) {
            Err(error) => error,
            Ok(_) => panic!("the run was canceled"),
        };
        assert_eq!(error.code, ExportErrorCode::Canceled);
        assert_eq!(leftover_reservations(&directory), 0);

        let directory = TestDirectory::new();
        let error = match prepare_reading_audio(
            &directory,
            ExportStreams::VideoAndAudio,
            sample_probe_with_a_missed_audio_rate(),
            &[(0, 1)],
            &AtomicBool::new(false),
            first_packet_at(12),
            |_, _, _, _, _| Err(ProbeError::Canceled),
        ) {
            Err(error) => error,
            Ok(_) => panic!("the run was canceled"),
        };
        assert_eq!(error.code, ExportErrorCode::Canceled);
        assert_eq!(leftover_reservations(&directory), 0);
    }

    #[test]
    fn a_cancel_during_the_re_probe_ends_preparation_before_the_first_audio_packet_is_read() {
        // The re-probe takes no cancel flag, so a cancel that lands while it runs is read only
        // after it. The read of the first packet is the next step that can spend tens of seconds.
        let directory = TestDirectory::new();
        let cancel = AtomicBool::new(false);
        let source = directory.path.join("source.mp4");
        fs::write(&source, b"media").unwrap();
        let request = ExportRequestWire {
            sources: vec![ExportSourceWire {
                id: "source".to_owned(),
                path: source.to_string_lossy().into_owned(),
                expected_revision: None,
                audio_stream: None,
                audio_only: false,
            }],
            pieces: vec![ExportPieceWire {
                source_id: "source".to_owned(),
                in_pts: Pts::new(0),
                out_pts: Pts::new(90_000),
            }],
            segment_count: 1,
            output_path: directory
                .path
                .join("out.mp4")
                .to_string_lossy()
                .into_owned(),
            preset: sample_preset("active"),
            streams: ExportStreams::VideoAndAudio,
            audio_mode: ExportAudioMode::Encode,
            new_batch: false,
            adjusted_audio_gain_tenths_db: None,
        };
        let error = prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path,
                cache_directory: &directory.path.join("cache"),
                cancel: &cancel,
                preview_windows: &PreviewWindows::default(),
                stage: &PreparationStageCell::default(),
                graph_file: &slash_graph_file,
                front_graph: &no_front_graphs,
                fault: &no_fault,
            },
            |_| {
                Ok(FfmpegPaths {
                    ffmpeg: directory.path.join("ffmpeg"),
                    ffprobe: directory.path.join("ffprobe"),
                    origin: ExecutableOrigin::Path,
                })
            },
            |_, _, _| {
                cancel.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(sample_probe_with_a_missed_audio_start())
            },
            |_, _, _, _| unreachable!("the run was canceled before the read"),
            sample_rate_not_read,
            no_audio_gaps,
        )
        .unwrap_err();

        assert_eq!(error.code, ExportErrorCode::Canceled);
        assert_eq!(leftover_reservations(&directory), 0);
    }

    #[test]
    fn a_failed_read_of_the_first_audio_packet_keeps_the_re_probe_and_the_export() {
        // The read only adds accuracy. A failure leaves the plan the re-probe gives, and the
        // command is the command of an export without the read. Every run uses one directory, so
        // the commands name one source; the last argument, the reservation, is left out.
        let command = |prepared: PreparedExport| -> Vec<String> {
            let mut arguments = prepared.arguments.clone();
            arguments.pop();
            arguments
        };
        let directory = TestDirectory::new();
        let expected = command(
            prepare_streams(
                &directory,
                ExportStreams::VideoAndAudio,
                sample_probe_with_a_missed_audio_start(),
            )
            .unwrap(),
        );
        let failures = [
            ProbeError::Spawn {
                source: std::io::Error::new(std::io::ErrorKind::NotFound, "gone"),
            },
            ProbeError::ProcessFailed {
                code: Some(1),
                stderr: b"Invalid data found when processing input".to_vec(),
            },
            ProbeError::Parse {
                source: crate::ffmpeg::ProbeParseError::Json(
                    serde_json::from_slice::<serde_json::Value>(b"{").unwrap_err(),
                ),
                stderr: Vec::new(),
            },
            ProbeError::TimedOut {
                timeout: Duration::from_secs(30),
                stderr: Vec::new(),
            },
        ];
        for failure in failures {
            let shown = failure.to_string();
            let prepared = prepare_reading_first_packet(
                &directory,
                ExportStreams::VideoAndAudio,
                sample_probe_with_a_missed_audio_start(),
                &[(0, 1)],
                &AtomicBool::new(false),
                {
                    let mut failure = Some(failure);
                    move |_, _, _, _| Err(failure.take().expect("one source is read once"))
                },
            )
            .unwrap_or_else(|error| panic!("{shown}: {:?}", error.code));
            assert_eq!(command(prepared), expected, "{shown}");
        }
    }

    #[test]
    fn a_cancel_during_the_read_of_the_first_audio_packet_ends_the_run_with_nothing_reserved() {
        // The read stops on the flag of the run and reports the cancel. A read that finished in the
        // same poll as the cancel still ends the run before the reservation.
        for answer in [Err(ProbeError::Canceled), Ok(Some(packet_at(12)))] {
            let directory = TestDirectory::new();
            let error = match prepare_reading_first_packet(
                &directory,
                ExportStreams::VideoAndAudio,
                sample_probe_with_a_missed_audio_start(),
                &[(0, 1)],
                &AtomicBool::new(false),
                {
                    let mut answer = Some(answer);
                    move |_, _, _, cancel| {
                        cancel.store(true, std::sync::atomic::Ordering::SeqCst);
                        answer.take().expect("one source is read once")
                    }
                },
            ) {
                Err(error) => error,
                Ok(_) => panic!("the run was canceled"),
            };
            assert_eq!(error.code, ExportErrorCode::Canceled);
            assert_eq!(leftover_reservations(&directory), 0);
        }
    }

    // -- the stream choice: the success check of an export without video -------------------

    /// A one-second plan that writes 48000 Hz audio and no video.
    fn sample_audio_plan() -> ExportPlan {
        let mut plan = sample_plan();
        plan.video = None;
        plan.audio = Some(crate::ffmpeg::export::PlannedAudio {
            output_sample_rate: 48_000,
            output_channels: AudioChannels::Stereo,
            output_layout: Some("stereo".to_owned()),
            channel_count: Some(2),
            absent_layout: "stereo".to_owned(),
            encoder: "aac".to_owned(),
            bitrate: None,
            options: vec![],
            gain_tenths_db: 0,
            // The source audio covers the whole segment.
            expected_duration: Rational::new(1, 1).unwrap(),
        });
        plan.sources[0].audio = Some(crate::ffmpeg::export::SourceAudio {
            stream_index: 1,
            sample_rate: 48_000,
            silence_layout: None,
            front: None,
            drops_calculated_times: false,
        });
        plan.segments[0].audio_in_tick = Some(0);
        plan.segments[0].audio_out_tick = Some(48_000);
        plan
    }

    /// Limits for the tests of [`run_export_job_with`] that do not reach a limit: a deadline far
    /// away, and a poll long enough that a wait for it would show in the time of a test.
    const NO_LIMIT_REACHED: PreparationLimits = PreparationLimits {
        timeout: Duration::from_secs(600),
        grace: Duration::from_secs(30),
        poll: Duration::from_secs(10),
        ..PreparationLimits::PRODUCTION
    };

    /// Wait until `path` is gone, for at most five seconds, and tell whether it went.
    fn eventually_gone(path: &Path) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while path.exists() {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        true
    }

    #[test]
    fn a_failure_of_preparation_is_reported_before_the_slot_is_released() {
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("1-0").unwrap();
        let reported = RefCell::new(None);
        let ran = Cell::new(false);

        run_export_job_with(
            slot,
            NO_LIMIT_REACHED,
            |_| {},
            |_, _| Err(ExportCommandError::new(ExportErrorCode::SourceNotFound)),
            |_, _| ran.set(true),
            |error| {
                // The wait at an application quit takes a free slot to mean that the run has
                // reported and cleaned up (ADR 017).
                assert_eq!(registry.active_run_id().as_deref(), Some("1-0"));
                *reported.borrow_mut() = Some(error.code);
            },
        );

        assert_eq!(*reported.borrow(), Some(ExportErrorCode::SourceNotFound));
        assert!(!ran.get());
        assert_eq!(registry.active_run_id(), None);
    }

    #[test]
    fn the_answer_of_start_export_is_the_run_id_in_camel_case() {
        let value = serde_json::to_value(ExportSubmission {
            run_id: "42-7".to_owned(),
            queued: true,
        })
        .unwrap();

        assert_eq!(
            value,
            serde_json::json!({ "runId": "42-7", "queued": true })
        );
    }

    #[test]
    fn the_preparing_event_names_its_run_in_camel_case() {
        let value = serde_json::to_value(ExportEvent::Preparing {
            run_id: "42-7".to_owned(),
        })
        .unwrap();

        assert_eq!(
            value,
            serde_json::json!({ "event": "preparing", "runId": "42-7" })
        );
    }

    // -- the progress of the check of the audio (ADR 097) ----------------------------------------

    /// Limits that send each new value of the check of the audio at the next poll.
    pub(in crate::commands) fn each_report() -> PreparationLimits {
        PreparationLimits {
            timeout: Duration::from_secs(60),
            grace: Duration::from_secs(30),
            poll: Duration::from_millis(1),
            report_delay: Duration::ZERO,
            report_interval: Duration::ZERO,
        }
    }

    /// Start the check of one source with one range of 10 s.
    fn check_of_ten_seconds(stage: &PreparationStageCell) -> SourceCheck {
        let check = AudioCheck::new([Some(CheckedRanges {
            ranges: &[(None, Rational::new(10, 1).unwrap())],
            container_start: Rational::new(0, 1).unwrap(),
        })]);
        stage.start_check(Arc::clone(&check));
        check.source(0)
    }

    /// Wait until the watching thread read the value that the check in `stage` has at this call. A
    /// value that the check gets later does not change the report of that look.
    ///
    /// This waits for two looks, because the first one can have read its value before this call.
    fn wait_for_a_look(stage: &PreparationStageCell) {
        let second = stage.looks.load(Ordering::SeqCst) + 2;
        let deadline = Instant::now() + Duration::from_secs(10);
        while stage.looks.load(Ordering::SeqCst) < second {
            assert!(
                Instant::now() < deadline,
                "the watching thread did not look at the check of the audio for 10 s"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Wait until the watching thread sent `count` reports.
    fn wait_for_reports<T>(reports: &Mutex<Vec<T>>, count: usize) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while reports.lock().unwrap().len() < count {
            assert!(
                Instant::now() < deadline,
                "the watching thread did not send {count} reports in 10 s"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// A preparation whose check reads 4 s of 10 s, and then ends. With [`each_report`], its reports
    /// are 0 s, 4 s and 10 s.
    pub(in crate::commands) fn check_in_two_steps(
        _: &AtomicBool,
        stage: &PreparationStageCell,
    ) -> Result<(), ExportCommandError> {
        let check = check_of_ten_seconds(stage);
        wait_for_a_look(stage);
        check.read_to(4);
        wait_for_a_look(stage);
        check.end();
        Ok(())
    }

    /// A preparation whose check starts and goes on when the stop flag comes.
    pub(in crate::commands) fn check_until_stopped(
        stop: &AtomicBool,
        stage: &PreparationStageCell,
    ) -> Result<(), ExportCommandError> {
        let check = check_of_ten_seconds(stage);
        let stopped = hang(stop);
        check.read_to(4);
        std::thread::sleep(Duration::from_millis(20));
        check.end();
        stopped
    }

    /// Run `prepare` on a helper with `limits`, and give its answer and the read part of each report
    /// in microseconds, with its time. Each report has the total of [`check_of_ten_seconds`].
    fn reports_of(
        limits: PreparationLimits,
        cancel: &AtomicBool,
        prepare: impl FnOnce(&AtomicBool, &PreparationStageCell) -> Result<(), ExportCommandError>
            + Send
            + 'static,
    ) -> (Result<(), ExportCommandError>, Vec<(u64, Instant)>) {
        let mut reports = Vec::new();
        let answer = prepare_on_helper(
            "check-test",
            cancel,
            limits,
            |progress| {
                assert_eq!(progress.total_us, 10_000_000);
                reports.push((progress.read_us, Instant::now()));
            },
            prepare,
        );
        (answer, reports)
    }

    fn values(reports: &[(u64, Instant)]) -> Vec<u64> {
        reports.iter().map(|&(read, _)| read).collect()
    }

    #[test]
    fn the_reports_of_the_check_start_after_one_second_and_come_four_times_a_second() {
        let limits = PreparationLimits::PRODUCTION.for_sources(3);
        assert_eq!(limits.report_delay, Duration::from_secs(1));
        assert_eq!(limits.report_interval, Duration::from_millis(250));
        assert_eq!(limits.poll, Duration::from_millis(50));
    }

    #[test]
    fn a_check_reports_each_new_value_once_and_ends_at_the_total() {
        let (answer, reports) =
            reports_of(each_report(), &AtomicBool::new(false), check_in_two_steps);
        assert!(answer.is_ok(), "{answer:?}");
        assert_eq!(values(&reports), [0, 4_000_000, 10_000_000]);
    }

    #[test]
    fn a_check_whose_total_was_reported_reports_it_once() {
        let (answer, reports) = reports_of(each_report(), &AtomicBool::new(false), |_, stage| {
            let check = check_of_ten_seconds(stage);
            check.end();
            // The preparation goes on behind the reads. The looks of the first wait find the total,
            // and those of the second one find it again.
            wait_for_a_look(stage);
            wait_for_a_look(stage);
            Ok(())
        });
        assert!(answer.is_ok(), "{answer:?}");
        assert_eq!(values(&reports).last(), Some(&10_000_000));
        assert_eq!(
            values(&reports)
                .iter()
                .filter(|&&read| read == 10_000_000)
                .count(),
            1
        );
    }

    #[test]
    fn a_check_reports_nothing_before_its_reads_took_the_delay_together() {
        // The read counts for at most its limit of 200 ms, far below the delay.
        let limits = PreparationLimits {
            report_delay: Duration::from_secs(5),
            ..each_report()
        };
        let prepare = |_: &AtomicBool, stage: &PreparationStageCell| {
            let check = check_of_ten_seconds(stage);
            {
                let _read = stage.start_gap_read(Duration::from_millis(200));
                check.read_to(4);
                wait_for_a_look(stage);
            }
            check.end();
            Ok(())
        };
        let (answer, reports) = reports_of(limits, &AtomicBool::new(false), prepare);
        assert!(answer.is_ok(), "{answer:?}");
        assert_eq!(values(&reports), [] as [u64; 0]);
    }

    #[test]
    fn the_first_report_counts_the_time_of_the_reads_and_not_of_the_steps_between_them() {
        // Each read is shorter than the delay, and the two together are longer. A read counts for at
        // most its limit, so a loaded machine cannot make one longer than the delay.
        let read_limit = Duration::from_millis(200);
        let limits = PreparationLimits {
            report_delay: Duration::from_millis(300),
            ..each_report()
        };
        let reports = Arc::new(Mutex::new(Vec::new()));
        let helper_reports = Arc::clone(&reports);
        let answer = prepare_on_helper(
            "check-test",
            &AtomicBool::new(false),
            limits,
            |progress| reports.lock().unwrap().push(progress.read_us),
            move |_, stage| {
                let check = check_of_ten_seconds(stage);
                check.read_to(1);
                {
                    let _read = stage.start_gap_read(read_limit);
                    std::thread::sleep(read_limit);
                }
                // A step between two reads, longer than the delay. A look at its end reports
                // nothing.
                std::thread::sleep(Duration::from_millis(350));
                wait_for_a_look(stage);
                check.read_to(4);
                // No look that found the value of the first read goes on into the second read.
                wait_for_a_look(stage);
                let _read = stage.start_gap_read(read_limit);
                // The second read goes on until the first report, also on a loaded machine.
                wait_for_reports(&helper_reports, 1);
                Ok(())
            },
        );
        assert!(answer.is_ok(), "{answer:?}");
        assert_eq!(*reports.lock().unwrap(), [4_000_000, 10_000_000]);
    }

    #[test]
    fn the_first_report_does_not_count_the_time_of_a_scan() {
        let limits = PreparationLimits {
            report_delay: Duration::from_millis(300),
            ..each_report()
        };
        let prepare = |_: &AtomicBool, stage: &PreparationStageCell| {
            let check = check_of_ten_seconds(stage);
            {
                let _scan = stage.start_flv_scan(Duration::from_secs(60));
                check.read_to(4);
                std::thread::sleep(Duration::from_millis(350));
                wait_for_a_look(stage);
            }
            check.end();
            Ok(())
        };
        let (answer, reports) = reports_of(limits, &AtomicBool::new(false), prepare);
        assert!(answer.is_ok(), "{answer:?}");
        assert_eq!(values(&reports), [] as [u64; 0]);
    }

    #[test]
    fn two_reports_of_a_check_have_the_interval_between_them_and_the_last_one_does_not_wait() {
        let limits = PreparationLimits {
            report_interval: Duration::from_millis(60),
            ..each_report()
        };
        let reports = Arc::new(Mutex::new(Vec::new()));
        let helper_reports = Arc::clone(&reports);
        let answer = prepare_on_helper(
            "check-test",
            &AtomicBool::new(false),
            limits,
            |progress| {
                let report = (progress.read_us, Instant::now());
                reports.lock().unwrap().push(report);
            },
            move |_, stage| {
                let check = check_of_ten_seconds(stage);
                wait_for_reports(&helper_reports, 1);
                check.read_to(4);
                wait_for_reports(&helper_reports, 2);
                check.read_to(8);
                wait_for_reports(&helper_reports, 3);
                Ok(())
            },
        );
        assert!(answer.is_ok(), "{answer:?}");
        let reports = reports.lock().unwrap();
        assert_eq!(values(&reports), [0, 4_000_000, 8_000_000, 10_000_000]);
        for pair in reports[..3].windows(2) {
            let between = pair[1].1 - pair[0].1;
            assert!(between >= limits.report_interval, "{between:?}");
        }

        // The interval of ten minutes keeps each value behind the first one back, but not the last.
        let limits = PreparationLimits {
            report_interval: Duration::from_secs(600),
            ..each_report()
        };
        let (answer, reports) = reports_of(limits, &AtomicBool::new(false), check_in_two_steps);
        assert!(answer.is_ok(), "{answer:?}");
        assert_eq!(values(&reports), [0, 10_000_000]);
    }

    #[test]
    fn a_check_with_nothing_to_read_reports_nothing() {
        for with_check in [false, true] {
            let answer = prepare_on_helper(
                "check-test",
                &AtomicBool::new(false),
                each_report(),
                |progress| panic!("no report expected: {progress:?}"),
                move |_, stage| {
                    if with_check {
                        stage.start_check(AudioCheck::new([None, None]));
                    }
                    let _read = stage.start_gap_read(Duration::from_secs(60));
                    wait_for_a_look(stage);
                    Ok(())
                },
            );
            assert!(answer.is_ok(), "{answer:?}");
        }
    }

    #[test]
    fn a_stop_and_a_failure_of_the_preparation_end_the_reports() {
        // The check goes on in the grace, and it even ends there.
        let cancel = Arc::new(AtomicBool::new(false));
        let helper_cancel = Arc::clone(&cancel);
        let (answer, reports) = reports_of(each_report(), &cancel, move |stop, stage| {
            let check = check_of_ten_seconds(stage);
            wait_for_a_look(stage);
            helper_cancel.store(true, Ordering::SeqCst);
            let _ = hang(stop);
            check.read_to(4);
            std::thread::sleep(Duration::from_millis(20));
            check.end();
            std::thread::sleep(Duration::from_millis(20));
            Ok(())
        });
        assert_eq!(answer.unwrap_err().code, ExportErrorCode::Canceled);
        assert_eq!(values(&reports), [0]);

        let limits = PreparationLimits {
            report_interval: Duration::from_secs(600),
            ..each_report()
        };
        let (answer, reports) = reports_of(limits, &AtomicBool::new(false), |_, stage| {
            let check = check_of_ten_seconds(stage);
            wait_for_a_look(stage);
            check.end();
            Err(ExportCommandError::new(ExportErrorCode::NoSegments))
        });
        assert_eq!(answer.unwrap_err().code, ExportErrorCode::NoSegments);
        assert_eq!(values(&reports), [0]);
    }

    #[test]
    fn a_stop_that_comes_in_the_poll_of_the_answer_gets_no_last_report() {
        let reports_with = |canceled: bool| {
            let stage = PreparationStageCell::default();
            check_of_ten_seconds(&stage);
            let reports = RefCell::new(Vec::new());
            let mut reporter = CheckReporter::new(each_report(), |progress: AudioCheckProgress| {
                reports.borrow_mut().push(progress.read_us);
            });
            reporter.poll(&stage);
            // The answer is there before the first poll of the watchdog, and so is the Stop.
            let (sender, receiver) = std::sync::mpsc::channel();
            sender.send(Ok(())).unwrap();
            let answer = watch_preparation(
                &receiver,
                &AtomicBool::new(canceled),
                &AtomicBool::new(false),
                &stage,
                NO_LIMIT_REACHED,
                reporter,
            );
            assert!(answer.is_ok(), "{answer:?}");
            reports.into_inner()
        };
        assert_eq!(reports_with(false), [0, 10_000_000]);
        assert_eq!(reports_with(true), [0]);
    }

    #[test]
    fn the_poll_that_finds_the_stop_or_the_limit_is_the_end_of_the_reports() {
        let reports_with = |canceled: bool, timeout: Duration| {
            let stage = PreparationStageCell::default();
            let check = check_of_ten_seconds(&stage);
            let reports = RefCell::new(Vec::new());
            let limits = PreparationLimits {
                timeout,
                ..each_report()
            };
            let mut reporter = CheckReporter::new(limits, |progress: AudioCheckProgress| {
                reports.borrow_mut().push(progress.read_us);
            });
            reporter.poll(&stage);
            check.read_to(4);
            let stop = AtomicBool::new(false);
            let (sender, receiver) = std::sync::mpsc::channel();
            let answer = std::thread::scope(|scope| {
                scope.spawn(|| {
                    // The deadline ends the test also when the watch panics or sets no stop flag.
                    let deadline = Instant::now() + Duration::from_secs(10);
                    while !stop.load(Ordering::SeqCst) && Instant::now() < deadline {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    // The helper ends the check in the grace, and it even succeeds there.
                    check.end();
                    sender.send(Ok(())).unwrap();
                    assert!(stop.load(Ordering::SeqCst), "no stop flag for 10 s");
                });
                let canceled = AtomicBool::new(canceled);
                watch_preparation(&receiver, &canceled, &stop, &stage, limits, reporter)
            });
            (answer.unwrap_err().code, reports.into_inner())
        };
        assert_eq!(
            reports_with(true, Duration::from_secs(60)),
            (ExportErrorCode::Canceled, vec![0])
        );
        assert_eq!(
            reports_with(false, Duration::ZERO),
            (ExportErrorCode::PreparationTimedOut, vec![0])
        );
    }

    #[test]
    fn the_events_of_a_check_lie_between_the_preparation_and_the_start_with_numbers_in_order() {
        use crate::commands::export_journal::{ExportJournal, RunFacts};

        let directory = TestDirectory::new();
        let destination = directory.path.join("out.m4a");
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("1-0").unwrap();
        let journal = ExportJournal::default();
        journal.record_submission(
            "1-0",
            RunFacts {
                output_path: "/out.m4a".to_owned(),
                preset_name: "AAC".to_owned(),
                segment_count: 1,
                streams: ExportStreams::AudioOnly,
            },
        );
        let sent = RefCell::new(Vec::new());
        let emit = |event: ExportEvent| {
            journal.emit(event, |seq, event| {
                let value = serde_json::to_value(event).unwrap();
                assert_eq!(value["runId"], "1-0");
                sent.borrow_mut().push((
                    seq,
                    value["event"].as_str().unwrap().to_owned(),
                    value["readUs"].as_u64(),
                    value["totalUs"].as_u64(),
                ));
            });
        };

        emit(ExportEvent::Preparing {
            run_id: "1-0".to_owned(),
        });
        run_export_job_with(
            slot,
            each_report(),
            |progress| emit(preparation_event("1-0", progress)),
            move |stop, stage| {
                check_in_two_steps(stop, stage)?;
                Ok(prepared_audio_run(&destination).0)
            },
            |_, prepared| {
                emit(ExportEvent::Started {
                    run_id: "1-0".to_owned(),
                    output_path: "/out.m4a".to_owned(),
                    segment_count: prepared.segment_count,
                    total_duration_us: 1_000_000,
                    expected_frames: None,
                });
            },
            |error| panic!("{error:?}"),
        );

        let check = |seq, read| {
            (
                seq,
                "preparationProgress".to_owned(),
                Some(read),
                Some(10_000_000),
            )
        };
        assert_eq!(
            sent.into_inner(),
            [
                (1, "preparing".to_owned(), None, None),
                check(2, 0),
                check(3, 4_000_000),
                check(4, 10_000_000),
                (5, "started".to_owned(), None, None),
            ]
        );
    }

    #[test]
    fn a_panic_in_preparation_is_reported_as_command_execution_failed() {
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("1-0").unwrap();
        let reported = RefCell::new(None);

        run_export_job_with(
            slot,
            NO_LIMIT_REACHED,
            |_| {},
            |_, _| panic!("preparation panicked"),
            |_, _| unreachable!(),
            |error| {
                assert_eq!(registry.active_run_id().as_deref(), Some("1-0"));
                *reported.borrow_mut() = Some(error);
            },
        );

        let error = reported.into_inner().unwrap();
        assert_eq!(error.code, ExportErrorCode::CommandExecutionFailed);
        assert_eq!(error.detail.as_deref(), Some("preparation panicked"));
        assert_eq!(registry.active_run_id(), None);
    }

    #[test]
    fn a_cancel_after_preparation_deletes_the_reservation_and_reports_canceled() {
        let directory = TestDirectory::new();
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("1-0").unwrap();
        let reported = RefCell::new(None);
        let reserved = Arc::new(std::sync::Mutex::new(None));
        let destination = directory.path.join("out.m4a");
        let helper_registry = Arc::clone(&registry);
        let helper_reserved = Arc::clone(&reserved);

        run_export_job_with(
            slot,
            NO_LIMIT_REACHED,
            |_| {},
            move |_, _| {
                let (prepared, path) = prepared_audio_run(&destination);
                *helper_reserved.lock().unwrap() = Some(path);
                // The cancel lands after preparation passed its own checks.
                helper_registry.cancel("1-0");
                Ok(prepared)
            },
            |_, _| unreachable!(),
            |error| {
                let path = reserved.lock().unwrap().clone().unwrap();
                assert!(!path.exists(), "the reservation goes before the report");
                assert_eq!(registry.active_run_id().as_deref(), Some("1-0"));
                *reported.borrow_mut() = Some(error.code);
            },
        );

        assert_eq!(*reported.borrow(), Some(ExportErrorCode::Canceled));
        assert_eq!(registry.active_run_id(), None);
    }

    #[test]
    fn a_prepared_export_runs_with_its_slot_and_without_a_wait_for_the_poll() {
        let directory = TestDirectory::new();
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("1-0").unwrap();
        let ran = Cell::new(false);
        let destination = directory.path.join("out.m4a");
        let started = Instant::now();

        run_export_job_with(
            slot,
            NO_LIMIT_REACHED,
            |_| {},
            move |_, _| Ok(prepared_audio_run(&destination).0),
            |slot, prepared| {
                // The answer ends the wait at once. A wait for the poll of ten seconds would show.
                assert!(started.elapsed() < Duration::from_secs(5));
                assert_eq!(slot.run_id(), "1-0");
                assert_eq!(registry.active_run_id().as_deref(), Some("1-0"));
                assert_eq!(prepared.streams, ExportStreams::AudioOnly);
                ran.set(true);
            },
            |_| unreachable!(),
        );

        assert!(ran.get());
        assert_eq!(registry.active_run_id(), None);
    }

    #[test]
    fn a_cancel_during_a_blocked_preparation_reports_after_the_grace_and_frees_the_slot() {
        let directory = TestDirectory::new();
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("1-0").unwrap();
        let reported = RefCell::new(None);
        let ran = Cell::new(false);
        let destination = directory.path.join("out.m4a");
        let helper_registry = Arc::clone(&registry);
        let (reserved_sender, reserved) = std::sync::mpsc::channel::<PathBuf>();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let saw_stop = Arc::new(AtomicBool::new(false));
        let helper_saw_stop = Arc::clone(&saw_stop);
        let grace = Duration::from_millis(200);
        let started = Instant::now();

        run_export_job_with(
            slot,
            PreparationLimits {
                timeout: Duration::from_secs(60),
                grace,
                poll: Duration::from_millis(5),
                ..PreparationLimits::PRODUCTION
            },
            |_| {},
            move |stop, _| {
                let (prepared, path) = prepared_audio_run(&destination);
                reserved_sender.send(path).unwrap();
                helper_registry.cancel("1-0");
                // Stands for a call that a share holds: it does not read the stop flag.
                let _ = released.recv();
                helper_saw_stop.store(stop.load(Ordering::SeqCst), Ordering::SeqCst);
                Ok(prepared)
            },
            |_, _| ran.set(true),
            |error| {
                assert_eq!(registry.active_run_id().as_deref(), Some("1-0"));
                *reported.borrow_mut() = Some(error.code);
            },
        );

        assert!(started.elapsed() >= grace);
        assert_eq!(*reported.borrow(), Some(ExportErrorCode::Canceled));
        // The slot is free while the helper is still blocked, so the next run can start.
        assert_eq!(registry.active_run_id(), None);
        let path = reserved.recv().unwrap();
        assert!(
            path.exists(),
            "the blocked helper still holds its reservation"
        );

        // The blocked call returns with a prepared export. Its send fails, and the export drops
        // on the helper thread, which deletes the temporary file.
        release.send(()).unwrap();
        assert!(eventually_gone(&path), "the late reservation is deleted");
        assert!(saw_stop.load(Ordering::SeqCst));
        assert!(!ran.get());
    }

    #[test]
    fn a_blocked_preparation_times_out_and_names_its_stage() {
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("1-0").unwrap();
        let reported = RefCell::new(None);
        let (release, released) = std::sync::mpsc::channel::<()>();

        run_export_job_with(
            slot,
            PreparationLimits {
                // Long enough that the helper surely set its stage on a loaded machine.
                timeout: Duration::from_secs(1),
                grace: Duration::from_millis(50),
                poll: Duration::from_millis(5),
                ..PreparationLimits::PRODUCTION
            },
            |_| {},
            move |_, stage| {
                stage.enter(PreparationStage::ReProbe);
                // Stands for a call that a share holds.
                let _ = released.recv();
                Err(ExportCommandError::new(ExportErrorCode::FfprobeTimedOut))
            },
            |_, _| unreachable!(),
            |error| {
                assert_eq!(registry.active_run_id().as_deref(), Some("1-0"));
                *reported.borrow_mut() = Some(error);
            },
        );

        let error = reported.into_inner().unwrap();
        assert_eq!(error.code, ExportErrorCode::PreparationTimedOut);
        assert_eq!(error.detail.as_deref(), Some("preparation stage: reProbe"));
        assert_eq!(registry.active_run_id(), None);
        // A step of a source names the source too, counted from 1.
        let cell = PreparationStageCell::default();
        cell.enter_for(PreparationStage::RevisionCheck, Some(1));
        assert_eq!(cell.detail(), "preparation stage: revisionCheck, source 2");
        // A later stage of the same source keeps its number.
        cell.enter(PreparationStage::AudioReads);
        assert_eq!(cell.detail(), "preparation stage: audioReads, source 2");
        assert_eq!(cell.current(), PreparationStage::AudioReads);
        cell.enter_for(PreparationStage::Plan, None);
        assert_eq!(cell.detail(), "preparation stage: plan");
        drop(release);
    }

    /// Run a preparation of the test on a helper with a limit of 1 s, and give its answer and the
    /// time it took. A loaded machine starts the helper well within that limit.
    fn watch(
        prepare: impl FnOnce(&AtomicBool, &PreparationStageCell) -> Result<(), ExportCommandError>
            + Send
            + 'static,
    ) -> (Result<(), ExportCommandError>, Duration) {
        let started = Instant::now();
        let answer = prepare_on_helper(
            "gap-read-test",
            &AtomicBool::new(false),
            PreparationLimits {
                timeout: Duration::from_secs(1),
                grace: Duration::from_secs(10),
                poll: Duration::from_millis(5),
                ..PreparationLimits::PRODUCTION
            },
            |_| {},
            prepare,
        );
        (answer, started.elapsed())
    }

    /// Wait for the stop flag, as a step that hangs until the watchdog ends it.
    fn hang(stop: &AtomicBool) -> Result<(), ExportCommandError> {
        while !stop.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1));
        }
        Err(ExportCommandError::new(ExportErrorCode::Canceled))
    }

    fn assert_timed_out(answer: Result<(), ExportCommandError>) {
        assert_eq!(
            answer.unwrap_err().code,
            ExportErrorCode::PreparationTimedOut
        );
    }

    #[test]
    fn the_limit_of_preparation_does_not_count_a_read_of_the_gaps() {
        let (answer, took) = watch(|_, stage| {
            for _ in 0..2 {
                let _read = stage.start_gap_read(Duration::from_secs(60));
                std::thread::sleep(Duration::from_millis(700));
            }
            Ok(())
        });
        assert!(answer.is_ok(), "{answer:?}");
        assert!(took >= Duration::from_millis(1400));
    }

    #[test]
    fn the_limit_of_preparation_does_not_count_a_scan_of_an_flv_source() {
        let (answer, took) = watch(|_, stage| {
            for _ in 0..2 {
                let _scan = stage.start_flv_scan(Duration::from_secs(60));
                std::thread::sleep(Duration::from_millis(700));
            }
            Ok(())
        });
        assert!(answer.is_ok(), "{answer:?}");
        assert!(took >= Duration::from_millis(1400));
        // A scan that blocks past its own limit runs into the limit of preparation.
        let (answer, took) = watch(|stop, stage| {
            let _scan = stage.start_flv_scan(Duration::from_millis(500));
            hang(stop)
        });
        assert_timed_out(answer);
        assert!(took >= Duration::from_millis(1500), "{took:?}");
        assert!(took < Duration::from_secs(20), "{took:?}");
    }

    #[test]
    fn a_step_behind_a_read_of_the_gaps_that_ended_early_gets_no_time_of_the_read() {
        let (answer, took) = watch(|stop, stage| {
            drop(stage.start_gap_read(Duration::from_secs(60)));
            hang(stop)
        });
        assert_timed_out(answer);
        assert!(took < Duration::from_secs(20), "{took:?}");
    }

    #[test]
    fn a_read_of_the_gaps_that_blocks_past_its_own_limit_runs_into_the_limit_of_preparation() {
        let (answer, took) = watch(|stop, stage| {
            let _read = stage.start_gap_read(Duration::from_millis(500));
            hang(stop)
        });
        assert_timed_out(answer);
        assert!(took >= Duration::from_millis(1500), "{took:?}");
        assert!(took < Duration::from_secs(20), "{took:?}");
    }

    #[test]
    fn a_cancel_wins_over_the_error_that_the_stop_of_preparation_caused() {
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("1-0").unwrap();
        let reported = RefCell::new(None);
        let helper_registry = Arc::clone(&registry);
        let answered = Arc::new(AtomicBool::new(false));
        let helper_answered = Arc::clone(&answered);
        let started = Instant::now();

        run_export_job_with(
            slot,
            PreparationLimits {
                timeout: Duration::from_secs(600),
                grace: Duration::from_secs(30),
                poll: Duration::from_millis(5),
                ..PreparationLimits::PRODUCTION
            },
            |_| {},
            move |stop, _| {
                helper_registry.cancel("1-0");
                // Stands for a step that stops on the flag, takes a moment, and reports its own
                // failure.
                while !stop.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                std::thread::sleep(Duration::from_millis(100));
                helper_answered.store(true, Ordering::SeqCst);
                Err(ExportCommandError::new(
                    ExportErrorCode::FfprobeProcessFailed,
                ))
            },
            |_, _| unreachable!(),
            |error| {
                assert_eq!(registry.active_run_id().as_deref(), Some("1-0"));
                *reported.borrow_mut() = Some(error.code);
            },
        );

        assert_eq!(*reported.borrow(), Some(ExportErrorCode::Canceled));
        // The run waited for the answer of the helper, and not for the whole grace.
        assert!(answered.load(Ordering::SeqCst));
        assert!(started.elapsed() < Duration::from_secs(20));
        assert_eq!(registry.active_run_id(), None);
    }

    #[test]
    fn a_canceled_answer_within_the_grace_reports_canceled() {
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("1-0").unwrap();
        let reported = RefCell::new(None);
        let helper_registry = Arc::clone(&registry);

        run_export_job_with(
            slot,
            PreparationLimits {
                timeout: Duration::from_secs(600),
                grace: Duration::from_secs(30),
                poll: Duration::from_millis(5),
                ..PreparationLimits::PRODUCTION
            },
            |_| {},
            move |stop, _| {
                helper_registry.cancel("1-0");
                while !stop.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(ExportCommandError::new(ExportErrorCode::Canceled))
            },
            |_, _| unreachable!(),
            |error| *reported.borrow_mut() = Some(error.code),
        );

        assert_eq!(*reported.borrow(), Some(ExportErrorCode::Canceled));
        assert_eq!(registry.active_run_id(), None);
    }

    #[test]
    fn a_run_canceled_before_it_starts_reports_canceled_at_once_and_prepares_nothing() {
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("1-0").unwrap();
        registry.cancel("1-0");
        let reported = RefCell::new(None);
        let prepared = Arc::new(AtomicBool::new(false));
        let helper_prepared = Arc::clone(&prepared);
        let started = Instant::now();

        run_export_job_with(
            slot,
            NO_LIMIT_REACHED,
            |_| {},
            move |_, _| {
                helper_prepared.store(true, Ordering::SeqCst);
                Err(ExportCommandError::new(ExportErrorCode::FfmpegPairMissing))
            },
            |_, _| unreachable!(),
            |error| {
                assert_eq!(registry.active_run_id().as_deref(), Some("1-0"));
                *reported.borrow_mut() = Some(error.code);
            },
        );

        assert_eq!(*reported.borrow(), Some(ExportErrorCode::Canceled));
        // At once: no wait for the poll of ten seconds or for the grace.
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(!prepared.load(Ordering::SeqCst));
        assert_eq!(registry.active_run_id(), None);
    }

    #[test]
    fn a_failure_that_comes_with_a_cancel_of_the_run_is_reported_as_canceled() {
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("1-0").unwrap();
        let reported = RefCell::new(None);
        let helper_registry = Arc::clone(&registry);

        run_export_job_with(
            slot,
            // The poll is long, so the answer comes before the watchdog reads the cancel flag.
            NO_LIMIT_REACHED,
            |_| {},
            move |_, _| {
                helper_registry.cancel("1-0");
                Err(ExportCommandError::new(
                    ExportErrorCode::FfprobeProcessFailed,
                ))
            },
            |_, _| unreachable!(),
            |error| *reported.borrow_mut() = Some(error.code),
        );

        assert_eq!(*reported.borrow(), Some(ExportErrorCode::Canceled));
    }

    #[test]
    fn a_cancel_during_the_grace_of_the_timeout_reports_canceled() {
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("1-0").unwrap();
        let reported = RefCell::new(None);
        let helper_registry = Arc::clone(&registry);

        run_export_job_with(
            slot,
            PreparationLimits {
                timeout: Duration::from_millis(100),
                grace: Duration::from_secs(30),
                poll: Duration::from_millis(5),
                ..PreparationLimits::PRODUCTION
            },
            |_| {},
            move |stop, _| {
                while !stop.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                // The user presses Stop while the watchdog waits the grace of the timeout.
                helper_registry.cancel("1-0");
                Err(ExportCommandError::new(ExportErrorCode::Canceled))
            },
            |_, _| unreachable!(),
            |error| *reported.borrow_mut() = Some(error.code),
        );

        assert_eq!(*reported.borrow(), Some(ExportErrorCode::Canceled));
    }

    #[test]
    fn a_prepared_export_that_comes_in_the_cancel_grace_is_dropped_before_the_report() {
        let directory = TestDirectory::new();
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("1-0").unwrap();
        let reported = RefCell::new(None);
        let destination = directory.path.join("out.m4a");
        let helper_registry = Arc::clone(&registry);
        let (reserved_sender, reserved) = std::sync::mpsc::channel::<PathBuf>();

        run_export_job_with(
            slot,
            PreparationLimits {
                timeout: Duration::from_secs(600),
                grace: Duration::from_secs(30),
                poll: Duration::from_millis(5),
                ..PreparationLimits::PRODUCTION
            },
            |_| {},
            move |stop, _| {
                let (prepared, path) = prepared_audio_run(&destination);
                reserved_sender.send(path).unwrap();
                helper_registry.cancel("1-0");
                // The answer comes only after the watchdog set the stop flag, in the grace.
                while !stop.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Ok(prepared)
            },
            |_, _| unreachable!(),
            |error| {
                let path = reserved.recv().unwrap();
                assert!(!path.exists(), "the reservation goes before the report");
                assert_eq!(registry.active_run_id().as_deref(), Some("1-0"));
                *reported.borrow_mut() = Some(error.code);
            },
        );

        assert_eq!(*reported.borrow(), Some(ExportErrorCode::Canceled));
    }

    #[test]
    fn preparation_records_the_stage_of_each_step_it_runs() {
        let directory = TestDirectory::new();
        let source = directory.path.join("source.mp4");
        fs::write(&source, b"media").unwrap();
        let mut request = request_expecting(&source, None);
        request.pieces = vec![piece("source", 10 * 90_000, 20 * 90_000)];
        let stage = PreparationStageCell::default();
        let seen = RefCell::new(Vec::new());

        prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path,
                cache_directory: &directory.path.join("cache"),
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &stage,
                graph_file: &slash_graph_file,
                front_graph: &no_front_graphs,
                fault: &no_fault,
            },
            |_| {
                seen.borrow_mut().push(stage.current());
                Ok(FfmpegPaths {
                    ffmpeg: directory.path.join("ffmpeg"),
                    ffprobe: directory.path.join("ffprobe"),
                    origin: ExecutableOrigin::Path,
                })
            },
            |_, _, _| {
                seen.borrow_mut().push(stage.current());
                Ok(sample_probe_with_a_missed_audio_start())
            },
            |ffprobe, source, index, cancel| {
                seen.borrow_mut().push(stage.current());
                first_packet_unread(ffprobe, source, index, cancel)
            },
            sample_rate_not_read,
            |_, _, _, _| {
                seen.borrow_mut().push(stage.current());
                Ok(AudioFrames::default())
            },
        )
        .unwrap();

        assert_eq!(
            seen.into_inner(),
            vec![
                PreparationStage::Discovery,
                PreparationStage::ReProbe,
                PreparationStage::AudioReads,
                PreparationStage::AudioReads,
            ]
        );
        // The last step of a preparation that passed the plan and the reservation.
        assert_eq!(stage.current(), PreparationStage::Arguments);
    }

    #[test]
    fn a_plan_that_refuses_the_request_leaves_the_stage_at_the_plan() {
        let directory = TestDirectory::new();
        let source = directory.path.join("source.mp4");
        fs::write(&source, b"media").unwrap();
        let mut request = request_expecting(&source, None);
        // A destination whose directory is missing: a refusal that only the plan makes.
        request.output_path = directory
            .path
            .join("missing")
            .join("out.mp4")
            .to_string_lossy()
            .into_owned();
        let stage = PreparationStageCell::default();

        let error = prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path,
                cache_directory: &directory.path.join("cache"),
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &stage,
                graph_file: &slash_graph_file,
                front_graph: &no_front_graphs,
                fault: &no_fault,
            },
            |_| {
                Ok(FfmpegPaths {
                    ffmpeg: directory.path.join("ffmpeg"),
                    ffprobe: directory.path.join("ffprobe"),
                    origin: ExecutableOrigin::Path,
                })
            },
            |_, _, _| Ok(sample_probe()),
            first_packet_unread,
            sample_rate_not_read,
            no_audio_gaps,
        )
        .unwrap_err();

        assert_eq!(error.code, ExportErrorCode::OutputDirectoryMissing);
        assert_eq!(stage.current(), PreparationStage::Plan);
    }

    #[test]
    fn the_stage_cell_reads_back_every_stage_and_names_each_one_differently() {
        let cell = PreparationStageCell::default();
        assert_eq!(cell.current(), PreparationStage::Discovery);
        let mut names = Vec::new();
        for stage in PreparationStage::ALL {
            cell.enter(stage);
            assert_eq!(cell.current(), stage);
            names.push(stage.name());
        }
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), PreparationStage::ALL.len());
    }

    #[test]
    fn the_preparation_timeout_is_six_times_the_probe_timeout() {
        assert_eq!(PREPARATION_TIMEOUT, crate::ffmpeg::probe::PROBE_TIMEOUT * 6);
    }

    #[test]
    fn the_bounded_steps_of_a_source_leave_time_in_the_limit_of_the_preparation() {
        // The re-probe, the two reads of the audio, and the checks of the slices.
        let probes = crate::ffmpeg::probe::PROBE_TIMEOUT * 4;
        // The two runs of the option probe, and the one of the probe of the graphs in front.
        let runs_of_ffmpeg = crate::ffmpeg::export::graph_file::PROBE_TIMEOUT * 3;
        let steps = probes
            + runs_of_ffmpeg
            + crate::ffmpeg::export::faults::PROBE_TIMEOUT * 2
            + crate::flv::SLICE_WALKS_TIME;
        assert_eq!(steps, Duration::from_secs(164));
        assert_eq!(PREPARATION_TIMEOUT - steps, Duration::from_secs(16));
    }

    /// An audio-only run, ready for [`run_export_with`], and the reserved path it writes.
    fn prepared_audio_run(destination: &Path) -> (PreparedExport, PathBuf) {
        let pending = PendingOutput::reserve(destination).unwrap();
        let reserved = pending.path().to_path_buf();
        let prepared = PreparedExport {
            preset_id: "active".to_owned(),
            streams: ExportStreams::AudioOnly,
            segment_count: 1,
            plan: sample_audio_plan(),
            ffmpeg: PathBuf::from("/usr/bin/ffmpeg"),
            ffprobe: PathBuf::from("/usr/bin/ffprobe"),
            arguments: vec![],
            audio_arguments: None,
            pending,
            work: WorkDirectory::create(
                &destination.parent().unwrap().join("cache"),
                EXPORT_WORK_DIRECTORY,
            )
            .unwrap(),
        };
        (prepared, reserved)
    }

    /// The last progress block of a real audio-only run: no `frame` key at all (M5).
    fn audio_snapshot() -> ProgressSnapshot {
        ProgressSnapshot {
            frame: None,
            dup_frames: None,
            drop_frames: None,
            fps: None,
            speed: Rational::new(40, 1),
            total_size: Some(16_384),
            done: true,
        }
    }

    /// A zero exit with the given last progress block and a stderr tail.
    fn exited_zero(last_progress: Option<ProgressSnapshot>) -> ExportProcessOutcome {
        ExportProcessOutcome {
            status: ExportProcessStatus::Exited {
                code: Some(0),
                success: true,
            },
            stderr: b"stderr tail".to_vec(),
            last_progress,
        }
    }

    fn output_probe(audio: u32, video: u32, duration: Option<&str>) -> OutputAudioProbe {
        OutputAudioProbe {
            audio_streams: audio,
            video_streams: video,
            duration: duration.map(|text| Rational::from_decimal_str(text).unwrap()),
            audio_start: None,
        }
    }

    fn published(events: &RefCell<Vec<ExportEvent>>) -> usize {
        events
            .borrow()
            .iter()
            .filter(|event| matches!(event, ExportEvent::Publishing { .. }))
            .count()
    }

    #[test]
    fn an_audio_only_export_that_passes_the_check_is_published_after_the_check() {
        let directory = TestDirectory::new();
        let destination = directory.path.join("out.m4a");
        let (prepared, reserved) = prepared_audio_run(&destination);
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("42-7").unwrap();
        let events: RefCell<Vec<ExportEvent>> = RefCell::new(Vec::new());
        let probed: RefCell<Option<(PathBuf, PathBuf, usize)>> = RefCell::new(None);

        let frames = run_export_with(
            &slot,
            prepared,
            "42-7",
            |event| events.borrow_mut().push(event),
            |_request, on_progress| {
                fs::write(&reserved, b"the finished audio").unwrap();
                on_progress(&audio_snapshot());
                Ok(exited_zero(Some(audio_snapshot())))
            },
            |ffprobe, file, _cancel| {
                *probed.borrow_mut() = Some((
                    ffprobe.to_path_buf(),
                    file.to_path_buf(),
                    published(&events),
                ));
                Ok(output_probe(1, 0, Some("1.000000")))
            },
        )
        .unwrap();

        // An export without video reports no frames.
        assert_eq!(frames, 0);
        // The check read the reservation, through the located ffprobe, and it ran before the
        // publication: no `publishing` event had been sent when it ran.
        let (ffprobe, file, publishing_before) = probed.borrow().clone().unwrap();
        assert_eq!(ffprobe, PathBuf::from("/usr/bin/ffprobe"));
        assert_eq!(file, reserved);
        assert_eq!(publishing_before, 0);
        assert_eq!(published(&events), 1);
        assert_eq!(fs::read(&destination).unwrap(), b"the finished audio");
        assert!(!reserved.exists());
        // A block without `frame` produces no progress event: the interface stays
        // indeterminate rather than receiving an event its validator refuses.
        assert!(!events
            .borrow()
            .iter()
            .any(|event| matches!(event, ExportEvent::Progress { .. })));
    }

    /// Run an audio-only export whose process exits zero with `last_progress`, and whose output
    /// probe answers `answer`, over a destination that already holds a previous export.
    fn failed_audio_run(
        last_progress: Option<ProgressSnapshot>,
        answer: Result<OutputAudioProbe, ProbeError>,
    ) -> ExportCommandError {
        let directory = TestDirectory::new();
        let destination = directory.path.join("out.m4a");
        fs::write(&destination, b"a previous export").unwrap();
        let (prepared, reserved) = prepared_audio_run(&destination);
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("42-7").unwrap();
        let events: RefCell<Vec<ExportEvent>> = RefCell::new(Vec::new());

        let error = run_export_with(
            &slot,
            prepared,
            "42-7",
            |event| events.borrow_mut().push(event),
            |_request, _on_progress| {
                fs::write(&reserved, b"a wrong file").unwrap();
                Ok(exited_zero(last_progress))
            },
            |_, _, _| answer,
        )
        .unwrap_err();

        // A failed check never publishes: no `publishing` event, the file the user chose keeps
        // its contents, and the reservation is gone, as after every other failure.
        assert_eq!(published(&events), 0);
        assert_eq!(fs::read(&destination).unwrap(), b"a previous export");
        assert!(!reserved.exists());
        assert_eq!(leftover_reservations(&directory), 0);
        error
    }

    #[test]
    fn an_audio_only_export_of_the_wrong_duration_fails_with_both_durations() {
        let error = failed_audio_run(
            Some(audio_snapshot()),
            Ok(output_probe(1, 0, Some("0.500000"))),
        );

        assert_eq!(error.code, ExportErrorCode::AudioDurationMismatch);
        assert_eq!(error.measured_duration_us, Some(500_000));
        assert_eq!(error.expected_duration_us, Some(1_000_000));
        assert_eq!(error.detail.as_deref(), Some("stderr tail"));
    }

    #[test]
    fn an_audio_only_export_with_no_reported_duration_fails_with_the_expected_duration_only() {
        let error = failed_audio_run(Some(audio_snapshot()), Ok(output_probe(1, 0, None)));

        assert_eq!(error.code, ExportErrorCode::AudioDurationMismatch);
        assert_eq!(error.measured_duration_us, None);
        assert_eq!(error.expected_duration_us, Some(1_000_000));
    }

    #[test]
    fn an_audio_only_export_with_the_wrong_streams_fails_whatever_its_duration() {
        for (audio, video) in [(1, 1), (0, 0), (2, 0), (0, 1)] {
            let error = failed_audio_run(
                Some(audio_snapshot()),
                Ok(output_probe(audio, video, Some("1.000000"))),
            );

            assert_eq!(
                error.code,
                ExportErrorCode::OutputStreamsMismatch,
                "{audio} audio, {video} video"
            );
            assert_eq!(error.measured_duration_us, None);
            assert_eq!(error.expected_duration_us, None);
        }
    }

    #[test]
    fn an_audio_only_exit_with_no_progress_at_all_fails_without_probing() {
        // The missing-`-y` case of ADR 016, for an export without video: ffmpeg refused the
        // reservation, reported nothing, and exited zero. There is nothing written to read back.
        let directory = TestDirectory::new();
        let destination = directory.path.join("out.m4a");
        let (prepared, reserved) = prepared_audio_run(&destination);
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("42-7").unwrap();

        let error = run_export_with(
            &slot,
            prepared,
            "42-7",
            |_event| {},
            |_request, _on_progress| Ok(exited_zero(None)),
            |_, _, _| unreachable!("an exit with no progress block has nothing to read back"),
        )
        .unwrap_err();

        assert_eq!(error.code, ExportErrorCode::OutputStreamsMismatch);
        assert_eq!(error.detail.as_deref(), Some("stderr tail"));
        assert!(!destination.exists());
        assert!(!reserved.exists());
    }

    #[test]
    fn the_audio_check_expects_the_audio_the_source_covers_and_still_catches_a_loss() {
        // The one-second segment of a source whose audio starts 0.3 s late: the planner expects
        // 0.7 s of audio. A correct export of that source writes 0.7 s and is published; one that
        // lost more fails, and names the 0.7 s it expected.
        let run = |measured: &str| {
            let directory = TestDirectory::new();
            let destination = directory.path.join("out.m4a");
            let (mut prepared, reserved) = prepared_audio_run(&destination);
            prepared
                .plan
                .audio
                .as_mut()
                .expect("the audio plan has audio")
                .expected_duration = Rational::new(7, 10).unwrap();
            let registry = Arc::new(ExportRegistry::default());
            let slot = registry.begin("42-7").unwrap();
            let answer = output_probe(1, 0, Some(measured));
            let result = run_export_with(
                &slot,
                prepared,
                "42-7",
                |_event| {},
                |_request, _on_progress| {
                    fs::write(&reserved, b"the finished audio").unwrap();
                    Ok(exited_zero(Some(audio_snapshot())))
                },
                |_, _, _| Ok(answer),
            );
            (result, destination.exists())
        };

        let (passed, published) = run("0.700000");
        assert_eq!(passed.unwrap(), 0);
        assert!(published);

        let (lost, published) = run("0.500000");
        let error = lost.unwrap_err();
        assert_eq!(error.code, ExportErrorCode::AudioDurationMismatch);
        assert_eq!(error.measured_duration_us, Some(500_000));
        assert_eq!(error.expected_duration_us, Some(700_000));
        assert!(!published);
    }

    #[test]
    fn an_output_that_ffprobe_cannot_read_is_a_wrong_output_with_the_ffmpeg_diagnostic() {
        // An `.m4a` with no index, or an empty reservation, makes ffprobe exit 1 (M5). The fault
        // is in the file ffmpeg wrote, not in the source, so the codes that blame the source --
        // and offer no way back -- are wrong here. ffmpeg's stderr tail says why the file is
        // wrong, and ffprobe's only that it is, so the tail stays the detail.
        let process_failed = failed_audio_run(
            Some(audio_snapshot()),
            Err(ProbeError::ProcessFailed {
                code: Some(1),
                stderr: b"Invalid data found when processing input".to_vec(),
            }),
        );
        let parse_failed = failed_audio_run(
            Some(audio_snapshot()),
            Err(ProbeError::Parse {
                source: crate::ffmpeg::ProbeParseError::Json(
                    serde_json::from_slice::<serde_json::Value>(b"{").unwrap_err(),
                ),
                stderr: b"ffprobe's own text".to_vec(),
            }),
        );

        for error in [process_failed, parse_failed] {
            assert_eq!(error.code, ExportErrorCode::OutputStreamsMismatch);
            assert_eq!(error.detail.as_deref(), Some("stderr tail"));
            assert_eq!(error.exit_code, None);
            assert_eq!(error.measured_duration_us, None);
            assert_eq!(error.expected_duration_us, None);
        }
    }

    #[test]
    fn an_output_probe_that_cannot_start_or_answer_keeps_its_ffprobe_code() {
        // These faults are in ffprobe or in the disk, not in the file, so they keep the codes and
        // the diagnostics of the re-probe of the source.
        let timed_out = failed_audio_run(
            Some(audio_snapshot()),
            Err(ProbeError::TimedOut {
                timeout: Duration::from_secs(30),
                stderr: b"the share stopped answering".to_vec(),
            }),
        );
        assert_eq!(timed_out.code, ExportErrorCode::FfprobeTimedOut);
        assert_eq!(
            timed_out.detail.as_deref(),
            Some("the share stopped answering")
        );

        let spawn = failed_audio_run(
            Some(audio_snapshot()),
            Err(ProbeError::Spawn {
                source: std::io::Error::new(std::io::ErrorKind::NotFound, "ffprobe went missing"),
            }),
        );
        assert_eq!(spawn.code, ExportErrorCode::FfprobeSpawnFailed);
        assert_eq!(spawn.detail.as_deref(), Some("ffprobe went missing"));
    }

    #[test]
    fn a_cancel_during_a_slow_output_probe_ends_the_run_as_canceled_at_once() {
        // A share that stopped answering holds ffprobe for up to `PROBE_TIMEOUT`, and an
        // application quit waits five seconds (ADR 017). The run passes its own cancel flag to the
        // probe, and a probe that the flag stopped ends the run as canceled, with nothing
        // published and the reservation deleted. The probe below stands in for that ffprobe: it
        // answers only when the flag it receives is set, as `probe_output_audio` does.
        let directory = TestDirectory::new();
        let destination = directory.path.join("out.m4a");
        let (prepared, reserved) = prepared_audio_run(&destination);
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("42-7").unwrap();
        let events: RefCell<Vec<ExportEvent>> = RefCell::new(Vec::new());
        let started = std::time::Instant::now();

        let error = std::thread::scope(|scope| {
            let canceler = Arc::clone(&registry);
            scope.spawn(move || {
                std::thread::sleep(Duration::from_millis(100));
                assert!(canceler.cancel("42-7"));
            });
            run_export_with(
                &slot,
                prepared,
                "42-7",
                |event| events.borrow_mut().push(event),
                |_request, _on_progress| {
                    fs::write(&reserved, b"the finished audio").unwrap();
                    Ok(exited_zero(Some(audio_snapshot())))
                },
                |_, _, cancel| {
                    let deadline = std::time::Instant::now() + Duration::from_secs(10);
                    while !cancel.load(std::sync::atomic::Ordering::SeqCst) {
                        assert!(
                            std::time::Instant::now() < deadline,
                            "the probe never saw the run's cancel flag"
                        );
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(ProbeError::Canceled)
                },
            )
            .unwrap_err()
        });

        assert_eq!(error.code, ExportErrorCode::Canceled);
        assert_eq!(error.detail, None);
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(published(&events), 0);
        assert!(!destination.exists());
        assert!(!reserved.exists());
        assert_eq!(leftover_reservations(&directory), 0);
    }

    #[test]
    fn the_audio_check_runs_before_the_second_cancel_test() {
        // ADR 016's order, for an export without video: the success check, then the cancel
        // flag, then the publication. A cancel that arrives while ffprobe reads the output is
        // seen by the cancel test that follows the check, and nothing is published.
        let directory = TestDirectory::new();
        let destination = directory.path.join("out.m4a");
        let (prepared, reserved) = prepared_audio_run(&destination);
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("42-7").unwrap();
        let events: RefCell<Vec<ExportEvent>> = RefCell::new(Vec::new());
        let probed = RefCell::new(false);

        let error = run_export_with(
            &slot,
            prepared,
            "42-7",
            |event| events.borrow_mut().push(event),
            |_request, _on_progress| {
                fs::write(&reserved, b"the finished audio").unwrap();
                Ok(exited_zero(Some(audio_snapshot())))
            },
            |_, _, _| {
                *probed.borrow_mut() = true;
                assert!(registry.cancel("42-7"));
                Ok(output_probe(1, 0, Some("1.000000")))
            },
        )
        .unwrap_err();

        assert!(*probed.borrow(), "the check runs before the cancel test");
        assert_eq!(error.code, ExportErrorCode::Canceled);
        assert_eq!(published(&events), 0);
        assert!(!destination.exists());
        assert!(!reserved.exists());

        // A check that fails reports its own failure, even when a cancel arrived during it: the
        // check returns before the cancel test is reached.
        let directory = TestDirectory::new();
        let destination = directory.path.join("out.m4a");
        let (prepared, _reserved) = prepared_audio_run(&destination);
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("42-8").unwrap();
        let error = run_export_with(
            &slot,
            prepared,
            "42-8",
            |_event| {},
            |_request, _on_progress| Ok(exited_zero(Some(audio_snapshot()))),
            |_, _, _| {
                assert!(registry.cancel("42-8"));
                Ok(output_probe(1, 0, Some("0.100000")))
            },
        )
        .unwrap_err();
        assert_eq!(error.code, ExportErrorCode::AudioDurationMismatch);
    }

    #[test]
    fn a_plan_with_video_that_copies_no_audio_is_verified_by_its_frame_count_and_never_probed() {
        // Video and audio, and video only, keep the frame count as their success check. The
        // output probe below must never run for either. Only a plan that copies its audio reads
        // its file back (ADR 048).
        for streams in [ExportStreams::VideoAndAudio, ExportStreams::VideoOnly] {
            let directory = TestDirectory::new();
            let destination = directory.path.join("out.mp4");
            let pending = PendingOutput::reserve(&destination).unwrap();
            let reserved = pending.path().to_path_buf();
            let prepared = PreparedExport {
                preset_id: "active".to_owned(),
                streams,
                segment_count: 1,
                plan: sample_plan(),
                ffmpeg: PathBuf::from("/usr/bin/ffmpeg"),
                ffprobe: PathBuf::from("/usr/bin/ffprobe"),
                arguments: vec![],
                audio_arguments: None,
                pending,
                work: WorkDirectory::create(
                    &destination.parent().unwrap().join("cache"),
                    EXPORT_WORK_DIRECTORY,
                )
                .unwrap(),
            };
            let registry = Arc::new(ExportRegistry::default());
            let slot = registry.begin("42-7").unwrap();

            let frames = run_export_with(
                &slot,
                prepared,
                "42-7",
                |_event| {},
                |_request, _on_progress| {
                    fs::write(&reserved, b"the finished video").unwrap();
                    Ok(exited_zero(Some(sample_snapshot(Some(30)))))
                },
                |_, _, _| {
                    unreachable!("a plan that copies no audio is verified by its frame count")
                },
            )
            .unwrap();

            assert_eq!(frames, 30, "{streams:?}");
            assert_eq!(fs::read(&destination).unwrap(), b"the finished video");
        }
    }

    /// A run that the plan of [`sample_plan`] prepares, with its work directory in `directory`.
    fn prepared_video_run(directory: &TestDirectory) -> (PreparedExport, PathBuf, PathBuf) {
        let destination = directory.path.join("out.mp4");
        let pending = PendingOutput::reserve(&destination).unwrap();
        let reserved = pending.path().to_path_buf();
        let work =
            WorkDirectory::create(&directory.path.join("cache"), EXPORT_WORK_DIRECTORY).unwrap();
        let work_path = work.path().to_path_buf();
        let prepared = PreparedExport {
            preset_id: "active".to_owned(),
            streams: ExportStreams::VideoAndAudio,
            segment_count: 1,
            plan: sample_plan(),
            ffmpeg: PathBuf::from("/usr/bin/ffmpeg"),
            ffprobe: PathBuf::from("/usr/bin/ffprobe"),
            arguments: vec![],
            audio_arguments: None,
            pending,
            work,
        };
        (prepared, reserved, work_path)
    }

    #[test]
    fn the_processes_run_in_the_work_directory_which_goes_before_the_rename() {
        // ADR 055: every export runs in its work directory, and the directory is removed when
        // the processes have ended, before the publication and the rename.
        let directory = TestDirectory::new();
        let (prepared, reserved, work_path) = prepared_video_run(&directory);
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("42-7").unwrap();
        let removed_at_publishing = RefCell::new(None);

        let frames = run_export_with(
            &slot,
            prepared,
            "42-7",
            |event| {
                if matches!(event, ExportEvent::Publishing { .. }) {
                    *removed_at_publishing.borrow_mut() = Some(!work_path.exists());
                }
            },
            |request, _on_progress| {
                assert_eq!(request.working_directory, Some(work_path.as_path()));
                assert!(work_path.is_dir());
                fs::write(&reserved, b"the finished video").unwrap();
                Ok(exited_zero(Some(sample_snapshot(Some(30)))))
            },
            |_, _, _| unreachable!("a plan that copies no audio is verified by its frame count"),
        )
        .unwrap();

        assert_eq!(frames, 30);
        assert_eq!(*removed_at_publishing.borrow(), Some(true));
        assert!(!work_path.exists());
    }

    #[test]
    fn a_failed_run_and_a_dropped_run_remove_the_work_directory() {
        let directory = TestDirectory::new();
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("42-7").unwrap();

        // A process that does not start.
        let (prepared, _, work_path) = prepared_video_run(&directory);
        let error = run_export_with(
            &slot,
            prepared,
            "42-7",
            |_event| {},
            |_request, _on_progress| Err(std::io::Error::other("no ffmpeg")),
            |_, _, _| unreachable!("the run fails before its check"),
        )
        .unwrap_err();
        assert_eq!(error.code, ExportErrorCode::FfmpegSpawnFailed);
        assert!(!work_path.exists());

        // A process that fails.
        let (prepared, _, work_path) = prepared_video_run(&directory);
        let error = run_export_with(
            &slot,
            prepared,
            "42-7",
            |_event| {},
            |_request, _on_progress| {
                Ok(ExportProcessOutcome {
                    status: ExportProcessStatus::Exited {
                        code: Some(1),
                        success: false,
                    },
                    ..exited_zero(None)
                })
            },
            |_, _, _| unreachable!("the run fails before its check"),
        )
        .unwrap_err();
        assert_eq!(error.code, ExportErrorCode::FfmpegProcessFailed);
        assert!(!work_path.exists());

        // A cancel after preparation drops the prepared export.
        let (prepared, _, work_path) = prepared_video_run(&directory);
        drop(prepared);
        assert!(!work_path.exists());
    }

    #[test]
    fn a_preparation_that_fails_removes_its_work_directory() {
        // The work directory exists before the first source, and the revision check of the
        // source refuses it after that. The guard drops with the error.
        let directory = TestDirectory::new();
        let source = directory.path.join("source.mp4");
        fs::write(&source, b"media").unwrap();
        let marked = revision_of(&source);
        fs::write(&source, b"replaced media").unwrap();
        let request = request_expecting(&source, Some(marked));
        let cache = directory.path.join("cache");
        let stage = PreparationStageCell::default();

        let error = prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path,
                cache_directory: &cache,
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &stage,
                graph_file: &slash_graph_file,
                front_graph: &no_front_graphs,
                fault: &no_fault,
            },
            |_| {
                Ok(FfmpegPaths {
                    ffmpeg: directory.path.join("ffmpeg"),
                    ffprobe: directory.path.join("ffprobe"),
                    origin: ExecutableOrigin::Path,
                })
            },
            |_, _, _| unreachable!(),
            first_packet_unread,
            sample_rate_not_read,
            no_audio_gaps,
        )
        .unwrap_err();

        assert_eq!(error.code, ExportErrorCode::SourceRevisionMismatch);
        let work = app_cache::work_directory(&cache);
        assert!(
            work.is_dir(),
            "preparation created the directory of the work directories"
        );
        assert_eq!(fs::read_dir(&work).unwrap().count(), 0);
    }

    #[test]
    fn a_cache_directory_that_cannot_hold_a_work_directory_fails_the_preparation() {
        let directory = TestDirectory::new();
        let source = directory.path.join("source.mp4");
        fs::write(&source, b"media").unwrap();
        let request = request_expecting(&source, None);
        // A file where the cache directory should be.
        let cache = directory.path.join("cache");
        fs::write(&cache, b"not a directory").unwrap();
        let stage = PreparationStageCell::default();

        let error = prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path,
                cache_directory: &cache,
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &stage,
                graph_file: &slash_graph_file,
                front_graph: &no_front_graphs,
                fault: &no_fault,
            },
            |_| {
                Ok(FfmpegPaths {
                    ffmpeg: directory.path.join("ffmpeg"),
                    ffprobe: directory.path.join("ffprobe"),
                    origin: ExecutableOrigin::Path,
                })
            },
            |_, _, _| unreachable!("no source is read without a work directory"),
            first_packet_unread,
            sample_rate_not_read,
            no_audio_gaps,
        )
        .unwrap_err();

        assert_eq!(error.code, ExportErrorCode::WorkDirectoryUnavailable);
        assert!(error.detail.is_some());
        assert_eq!(stage.read(), (PreparationStage::WorkDirectory, None));
    }

    // -- the copy of the audio: the commands of a request that asks for it (ADR 048) -------

    /// What the read of the frames finds when the audio covers the segment from 10 s to 15 s.
    fn frames_covering_10_to_15() -> AudioFrames {
        let front = vec![ffmpeg::AudioGap {
            from: None,
            to: Rational::from_decimal_str("9.99").unwrap(),
        }];
        AudioFrames {
            gaps: front.clone(),
            fine_gaps: front,
            end: Rational::from_decimal_str("15.01"),
            longest_frame: Rational::new(1024, 48_000),
            formats: Vec::new(),
        }
    }

    /// Prepare a request that asks to copy the audio of the segment from 10 s to 15 s of a
    /// source with 48000 Hz AAC from 0 s to 120 s, after the read `frames`, against injected
    /// discovery, settings and probe.
    fn prepare_copy(
        directory: &TestDirectory,
        streams: ExportStreams,
        frames: AudioFrames,
    ) -> Result<PreparedExport, ExportCommandError> {
        prepare_audio_mode(directory, streams, ExportAudioMode::Copy, frames)
    }

    /// [`prepare_copy`] with the audio mode `audio_mode`.
    fn prepare_audio_mode(
        directory: &TestDirectory,
        streams: ExportStreams,
        audio_mode: ExportAudioMode,
        frames: AudioFrames,
    ) -> Result<PreparedExport, ExportCommandError> {
        prepare_audio_mode_with(
            directory,
            streams,
            audio_mode,
            frames,
            &PreparationStageCell::default(),
            &slash_graph_file,
        )
    }

    /// [`prepare_audio_mode`] with the stage cell and the option probe of ADR 055 supplied.
    fn prepare_audio_mode_with(
        directory: &TestDirectory,
        streams: ExportStreams,
        audio_mode: ExportAudioMode,
        frames: AudioFrames,
        stage: &PreparationStageCell,
        graph_file: &GraphFileProbe<'_>,
    ) -> Result<PreparedExport, ExportCommandError> {
        let source = directory.path.join("source.mp4");
        fs::write(&source, b"media").unwrap();
        let request = ExportRequestWire {
            sources: vec![ExportSourceWire {
                id: "source".to_owned(),
                path: source.to_string_lossy().into_owned(),
                expected_revision: None,
                audio_stream: None,
                audio_only: false,
            }],
            pieces: vec![ExportPieceWire {
                source_id: "source".to_owned(),
                in_pts: Pts::new(10 * 90_000),
                out_pts: Pts::new(15 * 90_000),
            }],
            segment_count: 1,
            output_path: directory
                .path
                .join("out.mp4")
                .to_string_lossy()
                .into_owned(),
            preset: sample_preset("active"),
            streams,
            audio_mode,
            new_batch: false,
            adjusted_audio_gain_tenths_db: None,
        };
        prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path,
                cache_directory: &directory.path.join("cache"),
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage,
                graph_file,
                front_graph: &no_front_graphs,
                fault: &no_fault,
            },
            |_| {
                Ok(FfmpegPaths {
                    ffmpeg: directory.path.join("ffmpeg"),
                    ffprobe: directory.path.join("ffprobe"),
                    origin: ExecutableOrigin::Path,
                })
            },
            |_, _, _| Ok(sample_probe_with_a_missed_audio_start()),
            first_packet_unread,
            sample_rate_not_read,
            move |_, _, _, _| Ok(frames.clone()),
        )
    }

    /// The value that follows `flag` in `arguments`.
    fn value_of<'a>(arguments: &'a [String], flag: &str) -> &'a str {
        let index = arguments
            .iter()
            .position(|argument| argument == flag)
            .unwrap();
        &arguments[index + 1]
    }

    /// The bytes of the graph file `name` of a prepared export, after a check that a graph file
    /// holds ASCII with no byte order mark and no line end (ADR 055).
    fn graph_file_bytes(prepared: &PreparedExport, name: &str) -> Vec<u8> {
        let bytes = fs::read(prepared.work.file_path(name)).unwrap();
        assert!(bytes.is_ascii(), "{name}");
        assert!(!bytes.starts_with(b"\xEF\xBB\xBF"), "{name}");
        assert!(!bytes.ends_with(b"\n") && !bytes.ends_with(b"\r"), "{name}");
        bytes
    }

    #[test]
    fn the_encoder_and_the_audio_process_name_their_graph_files_in_the_work_directory() {
        // ADR 055: each command that carries a graph names its file with the option of the probe,
        // and the file in the work directory holds the exact output of the builder when
        // preparation ends. The prepared export holds the directory until its processes end.
        let directory = TestDirectory::new();
        let prepared = prepare_audio_mode(
            &directory,
            ExportStreams::VideoAndAudio,
            ExportAudioMode::Encode,
            frames_covering_10_to_15(),
        )
        .unwrap();
        let plan = &prepared.plan;
        assert!(plan.separate_audio_process());

        let encoder = &prepared.arguments;
        assert_eq!(value_of(encoder, "-/filter_complex"), "encoder.graph");
        assert!(!encoder.iter().any(|argument| argument == "-filter_complex"));
        // A plan of fewer pieces than `MAX_EXPORT_INPUTS` gives each piece its own input.
        let sources: Vec<usize> = plan.segments.iter().map(|segment| segment.source).collect();
        let inputs = InputAssignment::one_per_piece(&sources);
        assert_eq!(
            graph_file_bytes(&prepared, "encoder.graph"),
            encoder_graph(plan, &inputs).into_bytes()
        );

        let audio = prepared.audio_arguments.as_deref().unwrap();
        assert_eq!(value_of(audio, "-/filter_complex"), "audio.graph");
        assert_eq!(
            graph_file_bytes(&prepared, "audio.graph"),
            build_audio_graph(plan, &inputs).into_bytes()
        );
    }

    #[test]
    fn the_option_of_the_probe_names_the_graph_files() {
        // A build older than 7.0 reads `-filter_complex_script`, and both commands use it.
        let directory = TestDirectory::new();
        let prepared = prepare_audio_mode_with(
            &directory,
            ExportStreams::VideoAndAudio,
            ExportAudioMode::Encode,
            frames_covering_10_to_15(),
            &PreparationStageCell::default(),
            &|_, _, _| Ok(GraphFileOption::Script),
        )
        .unwrap();
        assert_eq!(
            value_of(&prepared.arguments, "-filter_complex_script"),
            "encoder.graph"
        );
        assert_eq!(
            value_of(
                prepared.audio_arguments.as_deref().unwrap(),
                "-filter_complex_script"
            ),
            "audio.graph"
        );
        assert!(!prepared
            .arguments
            .iter()
            .any(|argument| argument == "-/filter_complex"));
    }

    #[test]
    fn the_probe_runs_in_its_own_stage_on_the_ffmpeg_of_the_export() {
        let directory = TestDirectory::new();
        let stage = PreparationStageCell::default();
        let runs = Cell::new(0);
        prepare_audio_mode_with(
            &directory,
            ExportStreams::VideoOnly,
            ExportAudioMode::Encode,
            frames_covering_10_to_15(),
            &stage,
            &|ffmpeg, work, cancel| {
                runs.set(runs.get() + 1);
                assert_eq!(stage.current(), PreparationStage::GraphFile);
                assert_eq!(ffmpeg, directory.path.join("ffmpeg"));
                assert!(work.path().is_dir());
                assert!(!cancel.load(Ordering::SeqCst));
                Ok(GraphFileOption::Slash)
            },
        )
        .unwrap();
        assert_eq!(runs.get(), 1);
        assert_eq!(stage.current(), PreparationStage::Arguments);
    }

    #[test]
    fn an_audio_only_copy_runs_no_probe_and_writes_no_graph_file() {
        // ADR 048: the copy of the audio alone has no graph, so it never asks `ffmpeg` how to read
        // one (ADR 055).
        let directory = TestDirectory::new();
        let prepared = prepare_audio_mode_with(
            &directory,
            ExportStreams::AudioOnly,
            ExportAudioMode::Copy,
            frames_covering_10_to_15(),
            &PreparationStageCell::default(),
            &|_, _, _| unreachable!("a copy without a graph runs no probe"),
        )
        .unwrap();
        assert!(prepared.plan.copied_audio.is_some());
        let names: Vec<String> = fs::read_dir(prepared.work.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            !names.iter().any(|name| name.ends_with(".graph")),
            "{names:?}"
        );
    }

    #[test]
    fn a_failed_probe_gives_its_code_at_the_graph_file_stage_and_keeps_no_reservation() {
        for (code, detail) in [
            (
                ExportErrorCode::GraphFileUnsupported,
                Some("Unrecognized option 'filter_complex_script'."),
            ),
            (ExportErrorCode::FfmpegSpawnFailed, Some("no such file")),
            (
                ExportErrorCode::FfmpegProcessFailed,
                Some("the graph file probe timed out after 10 s"),
            ),
            (ExportErrorCode::Canceled, None),
        ] {
            let directory = TestDirectory::new();
            let stage = PreparationStageCell::default();
            let error = prepare_audio_mode_with(
                &directory,
                ExportStreams::VideoAndAudio,
                ExportAudioMode::Encode,
                frames_covering_10_to_15(),
                &stage,
                &|_, _, _| {
                    Err(GraphFileProbeError {
                        code,
                        detail: detail.map(str::to_owned),
                    })
                },
            )
            .unwrap_err();
            assert_eq!(error.code, code);
            assert_eq!(error.detail.as_deref(), detail);
            assert_eq!(stage.current(), PreparationStage::GraphFile);
            // The reservation and the work directory went with the failure.
            let left: Vec<String> = fs::read_dir(&directory.path)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|name| name.contains(".tmp-"))
                .collect();
            assert!(left.is_empty(), "{left:?}");
            let work: Vec<_> =
                fs::read_dir(app_cache::work_directory(&directory.path.join("cache")))
                    .unwrap()
                    .collect();
            assert!(work.is_empty());
        }
    }

    #[test]
    fn a_failed_write_of_a_graph_file_gives_work_directory_unavailable() {
        // A write never creates the work directory (ADR 055). The probe removes it here, so the
        // write of the graph of the encoder fails.
        let directory = TestDirectory::new();
        let error = prepare_audio_mode_with(
            &directory,
            ExportStreams::VideoOnly,
            ExportAudioMode::Encode,
            frames_covering_10_to_15(),
            &PreparationStageCell::default(),
            &|_, work, _| {
                fs::remove_dir_all(work.path()).unwrap();
                Ok(GraphFileOption::Slash)
            },
        )
        .unwrap_err();
        assert_eq!(error.code, ExportErrorCode::WorkDirectoryUnavailable);
        assert!(error.detail.is_some());
    }

    #[test]
    fn a_copy_with_video_runs_the_copy_process_beside_the_encoder() {
        let directory = TestDirectory::new();
        let prepared = prepare_copy(
            &directory,
            ExportStreams::VideoAndAudio,
            frames_covering_10_to_15(),
        )
        .unwrap();

        assert!(prepared.plan.copied_audio.is_some());
        assert_eq!(prepared.plan.audio, None);
        // The encoder reads NUT from its stdin and copies the audio of it.
        let encoder = &prepared.arguments;
        assert!(encoder
            .windows(4)
            .any(|four| four == ["-f", "nut", "-i", "pipe:0"]));
        assert_eq!(value_of(encoder, "-c:a"), "copy");
        assert_eq!(value_of(encoder, "-/filter_complex"), ENCODER_GRAPH_FILE);
        // The copy process cuts at the In and Out points and writes NUT to its stdout.
        let copy = prepared.audio_arguments.as_deref().unwrap();
        assert_eq!(value_of(copy, "-c:a"), "copy");
        assert_eq!(value_of(copy, "-to"), "15");
        assert_eq!(copy[copy.len() - 3..], ["-f", "nut", "pipe:1"]);
        assert!(!copy
            .iter()
            .any(|argument| argument.contains("filter_complex")));
    }

    #[test]
    fn an_audio_only_copy_runs_one_command_without_a_graph_into_the_reservation() {
        let directory = TestDirectory::new();
        let prepared = prepare_copy(
            &directory,
            ExportStreams::AudioOnly,
            frames_covering_10_to_15(),
        )
        .unwrap();

        assert!(prepared.plan.copied_audio.is_some());
        assert_eq!(prepared.audio_arguments, None);
        let command = &prepared.arguments;
        assert!(!command
            .iter()
            .any(|argument| argument.contains("filter_complex")));
        assert_eq!(value_of(command, "-c:a"), "copy");
        assert_eq!(value_of(command, "-to"), "15");
        assert_eq!(value_of(command, "-f"), "mp4");
        assert_eq!(
            command.last().map(PathBuf::from),
            Some(prepared.pending.path().to_path_buf())
        );
    }

    #[test]
    fn a_request_to_encode_encodes_where_a_copy_would_be_possible() {
        let directory = TestDirectory::new();
        let prepared = prepare_audio_mode(
            &directory,
            ExportStreams::VideoAndAudio,
            ExportAudioMode::Encode,
            frames_covering_10_to_15(),
        )
        .unwrap();

        assert_eq!(prepared.plan.copied_audio, None);
        assert_eq!(prepared.plan.audio_copy_refusal, None);
        assert!(prepared
            .arguments
            .windows(4)
            .any(|four| four == ["-f", "wav", "-i", "pipe:0"]));
        assert_eq!(value_of(&prepared.arguments, "-c:a"), "aac");
    }

    #[test]
    fn a_copy_that_the_plan_refuses_prepares_the_encode() {
        // The read found no frame inside the segment, so the export encodes the audio in the
        // audio process of ADR 043, as without the request.
        let directory = TestDirectory::new();
        let prepared = prepare_copy(
            &directory,
            ExportStreams::VideoAndAudio,
            AudioFrames::default(),
        )
        .unwrap();

        assert_eq!(prepared.plan.copied_audio, None);
        assert_eq!(
            prepared.plan.audio_copy_refusal,
            Some(crate::ffmpeg::export::copy::CopyRefusal::NoFrames)
        );
        assert!(prepared.plan.audio.is_some());
        assert!(prepared
            .arguments
            .windows(4)
            .any(|four| four == ["-f", "wav", "-i", "pipe:0"]));
        let audio = prepared.audio_arguments.as_deref().unwrap();
        assert_eq!(value_of(audio, "-c:a"), "pcm_f32le");
    }

    /// Run a real export of the segment from 1 s to 2.5 s of `source` that asks to copy the audio,
    /// with `streams`, into `output`, and return the codec of its audio and its number of audio
    /// packets.
    fn real_copy(
        ffmpeg: &Path,
        ffprobe: &Path,
        directory: &TestDirectory,
        source: &Path,
        streams: ExportStreams,
        output: &Path,
    ) -> (String, usize) {
        real_copy_in(
            ffmpeg,
            ffprobe,
            directory,
            source,
            streams,
            output,
            Container::Mp4,
        )
    }

    /// [`real_copy`] with a preset of `container`.
    fn real_copy_in(
        ffmpeg: &Path,
        ffprobe: &Path,
        directory: &TestDirectory,
        source: &Path,
        streams: ExportStreams,
        output: &Path,
        container: Container,
    ) -> (String, usize) {
        real_copy_choosing(
            ffmpeg, ffprobe, directory, source, streams, output, container, None,
        )
    }

    /// [`real_copy_in`] with the audio stream `audio_stream` that the user chose (ADR 070).
    fn real_copy_choosing(
        ffmpeg: &Path,
        ffprobe: &Path,
        directory: &TestDirectory,
        source: &Path,
        streams: ExportStreams,
        output: &Path,
        container: Container,
        audio_stream: Option<AudioStreamWire>,
    ) -> (String, usize) {
        let probe = ffmpeg::probe_media(ffprobe, source).unwrap();
        let tb = probe.video_time_base;
        let at = |millis: i64| Pts::new(millis * tb.den() / (1_000 * tb.num()));
        // An encode would write AC-3, so AAC in the output can only be the copy.
        let mut preset = sample_preset("active");
        preset.container = container;
        preset.audio_encoder = "ac3".to_owned();
        preset.quality = Quality {
            kind: QualityKind::Crf,
            value: 30,
        };
        let request = ExportRequestWire {
            sources: vec![ExportSourceWire {
                id: "source".to_owned(),
                path: source.to_string_lossy().into_owned(),
                expected_revision: None,
                audio_stream,
                audio_only: probe.audio_only,
            }],
            pieces: vec![ExportPieceWire {
                source_id: "source".to_owned(),
                in_pts: at(1_000),
                out_pts: at(2_500),
            }],
            segment_count: 1,
            output_path: output.to_string_lossy().into_owned(),
            preset,
            streams,
            audio_mode: ExportAudioMode::Copy,
            new_batch: false,
            adjusted_audio_gain_tenths_db: None,
        };
        let prepared = prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path.join("app"),
                cache_directory: &directory.path.join("cache"),
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &PreparationStageCell::default(),
                graph_file: &slash_graph_file,
                front_graph: &no_front_graphs,
                fault: &no_fault,
            },
            |_| {
                Ok(FfmpegPaths {
                    ffmpeg: ffmpeg.to_path_buf(),
                    ffprobe: ffprobe.to_path_buf(),
                    origin: ExecutableOrigin::Path,
                })
            },
            ffmpeg::probe_media_until_canceled,
            ffmpeg::probe_first_audio_packet,
            ffmpeg::probe_audio_sample_rate_at,
            ffmpeg::probe_audio_gaps,
        )
        .unwrap();
        assert_eq!(prepared.plan.audio_copy_refusal, None, "{streams:?}");
        assert!(prepared.plan.copied_audio.is_some());

        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("42-7").unwrap();
        run_export_with(
            &slot,
            prepared,
            "42-7",
            |_event| {},
            |request, on_progress| run_export_process(request, on_progress),
            ffmpeg::probe_output_audio,
        )
        .unwrap();

        let answer = crate::procutil::command_without_console(ffprobe)
            .args([
                "-v",
                "error",
                "-select_streams",
                "a",
                "-show_entries",
                "stream=codec_name:packet=size",
                "-of",
                "csv=p=0",
            ])
            .arg(output)
            .output()
            .unwrap();
        // One line for the stream, its codec, and one line for each packet, its size. A packet
        // with side data ends its line with an empty field.
        let text = String::from_utf8(answer.stdout).unwrap();
        let fields: Vec<&str> = text
            .lines()
            .map(|line| line.trim().trim_end_matches(','))
            .filter(|line| !line.is_empty())
            .collect();
        let packets = fields
            .iter()
            .filter(|field| field.parse::<u64>().is_ok())
            .count();
        let codec = fields
            .iter()
            .find(|field| field.parse::<u64>().is_err())
            .copied()
            .unwrap_or_default()
            .to_owned();
        (codec, packets)
    }

    #[test]
    fn a_real_copy_of_one_segment_writes_the_aac_of_the_source() {
        let Some((ffmpeg, ffprobe)) = real_tools() else {
            return;
        };
        let directory = TestDirectory::new();
        let flv = directory.path.join("source.flv");
        write_real_flv(&ffmpeg, &flv, "160x90", 48_000);
        let mp4 = directory.path.join("source.mp4");
        let status = crate::procutil::command_without_console(&ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
            .arg(&flv)
            .args(["-c", "copy", "-f", "mp4"])
            .arg(&mp4)
            .status()
            .unwrap();
        assert!(status.success());

        // The same audio in a file with no video (ADR 109).
        let m4a = directory.path.join("source.m4a");
        let status = crate::procutil::command_without_console(&ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
            .arg(&mp4)
            .args(["-vn", "-c", "copy"])
            .arg(&m4a)
            .status()
            .unwrap();
        assert!(status.success());

        for source in [&mp4, &flv, &m4a] {
            for (streams, name) in [
                (ExportStreams::VideoAndAudio, "out.mp4"),
                (ExportStreams::AudioOnly, "out.m4a"),
            ] {
                if source == &m4a && streams.writes_video() {
                    continue;
                }
                let output = directory.path.join(name);
                let (codec, packets) =
                    real_copy(&ffmpeg, &ffprobe, &directory, source, streams, &output);
                // 1.5 s of 1024-sample AAC at 48000 Hz is 70.3 packets; each end can add or lose
                // one.
                assert_eq!(codec, "aac", "{source:?} {streams:?} {packets}");
                assert!(
                    (69..=72).contains(&packets),
                    "{source:?} {streams:?}: {packets} packets"
                );
            }
        }
    }

    #[test]
    fn a_real_copy_with_video_keeps_a_long_title_of_the_audio_stream() {
        // ADR 048, as changed on 2026-11-23. The copy process sent the tags of the source stream
        // through the NUT pipe. The NUT demuxer of the encoder reads no tag value of 1024 bytes or
        // more: it wrote "get_str failed while decoding info header", and the output lost that tag
        // and each tag after it, while the export still succeeded. The encoder now takes the tags
        // of the copied stream from the source. The title comes from a metadata file, because a
        // command line on Windows holds at most 32,767 characters.
        let Some((ffmpeg, ffprobe)) = real_tools() else {
            return;
        };
        let directory = TestDirectory::new();
        let metadata = directory.path.join("title.txt");
        fs::write(
            &metadata,
            format!(";FFMETADATA1\n[STREAM]\ntitle={}\n", "x".repeat(32_700)),
        )
        .unwrap();
        let source = directory.path.join("source.mkv");
        let status = crate::procutil::command_without_console(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
            ])
            .arg("testsrc2=size=160x90:rate=30")
            .args(["-f", "lavfi", "-i"])
            .arg("sine=frequency=440:sample_rate=48000")
            .arg("-i")
            .arg(&metadata)
            .args([
                "-map",
                "0:v",
                "-map",
                "1:a",
                "-map_metadata:s:a:0",
                "2:s:0",
                "-metadata:s:a:0",
                "language=jpn",
                // Matroska stores this tag after the title, so the test also sees the loss of the
                // tags that follow the long one.
                "-metadata:s:a:0",
                "comment=after the title",
                "-t",
                "4",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-g",
                "30",
                "-c:a",
                "aac",
            ])
            .arg(&source)
            .status()
            .unwrap();
        assert!(status.success());

        // The title, the language and the comment of the audio stream of `path`. Matroska writes
        // the comment as `COMMENT`, so the keys compare without case.
        let tags = |path: &Path| {
            let answer = crate::procutil::command_without_console(&ffprobe)
                .args([
                    "-v",
                    "error",
                    "-select_streams",
                    "a",
                    "-show_entries",
                    "stream_tags=title,language,comment",
                    "-of",
                    "default=noprint_wrappers=1",
                ])
                .arg(path)
                .output()
                .unwrap();
            let text = String::from_utf8(answer.stdout).unwrap();
            let value = |key: &str| {
                text.lines().find_map(|line| {
                    let (name, value) = line.strip_prefix("TAG:")?.split_once('=')?;
                    name.eq_ignore_ascii_case(key).then(|| value.to_owned())
                })
            };
            (value("title"), value("language"), value("comment"))
        };
        // The source holds the whole title, so the test exercises the long tag.
        let expected = (
            Some("x".repeat(32_700)),
            Some("jpn".to_owned()),
            Some("after the title".to_owned()),
        );
        assert_eq!(tags(&source), expected);

        let output = directory.path.join("out.mkv");
        let (codec, packets) = real_copy_in(
            &ffmpeg,
            &ffprobe,
            &directory,
            &source,
            ExportStreams::VideoAndAudio,
            &output,
            Container::Mkv,
        );
        assert_eq!(codec, "aac");
        assert!((69..=72).contains(&packets), "{packets} packets");
        let (title, language, comment) = tags(&output);
        assert_eq!(
            title.as_ref().map(String::len),
            Some(32_700),
            "the title of the audio stream"
        );
        assert_eq!((title, language, comment), expected);
    }

    /// Export `source` from 1.0 s to 2.5 s to `output` with the gain `tenths_db`, encoding FLAC
    /// in Matroska so that the levels compare without a lossy step, and return the RMS level and
    /// the peak level in dB and the number of samples of the output, as `astats` measures them.
    fn real_gained_export(
        ffmpeg: &Path,
        ffprobe: &Path,
        directory: &TestDirectory,
        source: &Path,
        streams: ExportStreams,
        output: &Path,
        tenths_db: i32,
    ) -> (f64, f64, u64) {
        let mut preset = sample_preset("active");
        preset.container = Container::Mkv;
        preset.audio_encoder = "flac".to_owned();
        preset.audio_bitrate = None;
        preset.audio_gain_tenths_db = tenths_db;
        preset.quality = Quality {
            kind: QualityKind::Crf,
            value: 30,
        };
        real_export_with_preset(ffmpeg, ffprobe, directory, source, streams, output, preset);

        let answer = crate::procutil::command_without_console(ffmpeg)
            .args(["-hide_banner", "-nostdin", "-i"])
            .arg(output)
            .args([
                "-map",
                "0:a",
                "-af",
                "astats=measure_perchannel=none:measure_overall=RMS_level+Peak_level+Number_of_samples",
                "-f",
                "null",
                "-",
            ])
            .output()
            .unwrap();
        assert!(answer.status.success());
        let log = String::from_utf8_lossy(&answer.stderr).into_owned();
        let value = |name: &str| -> String {
            log.lines()
                .find_map(|line| line.split_once(&format!("{name}: ")).map(|(_, v)| v.trim()))
                .unwrap_or_else(|| panic!("astats wrote no {name}: {log}"))
                .to_owned()
        };
        (
            value("RMS level dB").parse().unwrap(),
            value("Peak level dB").parse().unwrap(),
            value("Number of samples").parse().unwrap(),
        )
    }

    /// Export `source` from 1.0 s to 2.5 s to `output` with `preset`, through the preparation
    /// and the run of a real export.
    fn real_export_with_preset(
        ffmpeg: &Path,
        ffprobe: &Path,
        directory: &TestDirectory,
        source: &Path,
        streams: ExportStreams,
        output: &Path,
        preset: Preset,
    ) {
        let probe = ffmpeg::probe_media(ffprobe, source).unwrap();
        let tb = probe.video_time_base;
        let at = |millis: i64| Pts::new(millis * tb.den() / (1_000 * tb.num()));
        let request = ExportRequestWire {
            sources: vec![ExportSourceWire {
                id: "source".to_owned(),
                path: source.to_string_lossy().into_owned(),
                expected_revision: None,
                audio_stream: None,
                audio_only: false,
            }],
            pieces: vec![ExportPieceWire {
                source_id: "source".to_owned(),
                in_pts: at(1_000),
                out_pts: at(2_500),
            }],
            segment_count: 1,
            output_path: output.to_string_lossy().into_owned(),
            preset,
            streams,
            audio_mode: ExportAudioMode::Encode,
            new_batch: false,
            adjusted_audio_gain_tenths_db: None,
        };
        let prepared = prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path.join("app"),
                cache_directory: &directory.path.join("cache"),
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &PreparationStageCell::default(),
                graph_file: &probe_graph_file_option,
                front_graph: &probe_front_graphs,
                fault: &has_fault,
            },
            |_| {
                Ok(FfmpegPaths {
                    ffmpeg: ffmpeg.to_path_buf(),
                    ffprobe: ffprobe.to_path_buf(),
                    origin: ExecutableOrigin::Path,
                })
            },
            ffmpeg::probe_media_until_canceled,
            ffmpeg::probe_first_audio_packet,
            ffmpeg::probe_audio_sample_rate_at,
            ffmpeg::probe_audio_gaps,
        )
        .unwrap();
        assert_eq!(
            prepared.audio_arguments.is_some(),
            streams == ExportStreams::VideoAndAudio,
            "an export with video writes its audio in a second process (ADR 043)"
        );

        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("42-7").unwrap();
        run_export_with(
            &slot,
            prepared,
            "42-7",
            |_event| {},
            |request, on_progress| run_export_process(request, on_progress),
            ffmpeg::probe_output_audio,
        )
        .unwrap();
    }

    #[test]
    fn a_real_export_lowers_the_audio_by_the_gain_of_the_preset() {
        // ADR 054: one `volume` behind `concat`, in the audio process of an export with video and
        // in the one process of an export without video. FLAC keeps the samples, so the levels
        // fall by the gain within rounding, and the length does not change.
        let Some((ffmpeg, ffprobe)) = real_tools() else {
            return;
        };
        let directory = TestDirectory::new();
        let source = directory.path.join("source.flv");
        write_real_flv(&ffmpeg, &source, "160x90", 48_000);

        for (streams, name) in [
            (ExportStreams::VideoAndAudio, "mkv"),
            (ExportStreams::AudioOnly, "mka"),
        ] {
            let measure = |tenths_db: i32| {
                let output = directory.path.join(format!("out{tenths_db}.{name}"));
                real_gained_export(
                    &ffmpeg, &ffprobe, &directory, &source, streams, &output, tenths_db,
                )
            };
            let (rms, peak, samples) = measure(0);
            let (gained_rms, gained_peak, gained_samples) = measure(-10);
            assert_eq!(gained_samples, samples, "{streams:?}");
            assert!(
                (rms - gained_rms - 1.0).abs() < 0.05,
                "{streams:?}: RMS {rms} dB, then {gained_rms} dB"
            );
            assert!(
                (peak - gained_peak - 1.0).abs() < 0.05,
                "{streams:?}: peak {peak} dB, then {gained_peak} dB"
            );
        }
    }

    #[test]
    fn a_real_export_with_the_flac_seed_writes_24_bit_flac_at_the_source_rate() {
        // ADR 080. Every audio chain ends in planar float, so FFmpeg gives `flac` its `s32`
        // format, and `bits_per_raw_sample 24` writes it as 24 bits. The sample rate setting
        // Source keeps the 48000 Hz of the source.
        let Some((ffmpeg, ffprobe)) = real_tools() else {
            return;
        };
        let directory = TestDirectory::new();
        let source = directory.path.join("source.flv");
        write_real_flv(&ffmpeg, &source, "160x90", 48_000);
        let seed = settings::defaults::default_presets()
            .into_iter()
            .find(|preset| preset.id == settings::defaults::DEFAULT_H264_FLAC_MKV_ID)
            .expect("every platform seeds the FLAC preset");

        for (streams, name) in [
            (ExportStreams::VideoAndAudio, "mkv"),
            (ExportStreams::AudioOnly, "mka"),
        ] {
            let output = directory.path.join(format!("flac.{name}"));
            real_export_with_preset(
                &ffmpeg,
                &ffprobe,
                &directory,
                &source,
                streams,
                &output,
                seed.clone(),
            );
            let answer = crate::procutil::command_without_console(&ffprobe)
                .args([
                    "-v",
                    "error",
                    "-select_streams",
                    "a",
                    "-show_entries",
                    "stream=codec_name,sample_fmt,sample_rate,bits_per_raw_sample",
                    "-of",
                    "default=noprint_wrappers=1",
                ])
                .arg(&output)
                .output()
                .unwrap();
            assert!(answer.status.success(), "{streams:?}");
            let text = String::from_utf8_lossy(&answer.stdout).into_owned();
            for line in [
                "codec_name=flac",
                "sample_fmt=s32",
                "sample_rate=48000",
                "bits_per_raw_sample=24",
            ] {
                assert!(
                    text.lines().any(|found| found == line),
                    "{streams:?}: no {line} in {text}"
                );
            }
        }
    }

    #[test]
    fn a_real_export_with_video_of_a_source_with_a_long_title_reads_its_audio_pipe() {
        // ADR 043, as amended by ADR 061. FFmpeg writes the metadata of the source in the `LIST`
        // chunk of the WAV header of the audio process. On a pipe, a title of 32,700 bytes left
        // the size of that chunk at 0xFFFFFFFF, and the WAV demuxer of the encoder refused the
        // stream. The audio process now writes no metadata. The title comes from a metadata file,
        // because a command line on Windows holds at most 32,767 characters.
        let Some((ffmpeg, ffprobe)) = real_tools() else {
            return;
        };
        let directory = TestDirectory::new();
        let metadata = directory.path.join("title.txt");
        fs::write(
            &metadata,
            format!(";FFMETADATA1\ntitle={}\n", "x".repeat(32_700)),
        )
        .unwrap();
        let source = directory.path.join("source.mkv");
        let status = crate::procutil::command_without_console(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
            ])
            .arg("testsrc2=size=160x90:rate=30")
            .args(["-f", "lavfi", "-i"])
            .arg("sine=frequency=440:sample_rate=48000")
            .arg("-i")
            .arg(&metadata)
            .args([
                "-map",
                "0:v",
                "-map",
                "1:a",
                "-map_metadata",
                "2",
                "-t",
                "4",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-g",
                "30",
                "-c:a",
                "flac",
            ])
            .arg(&source)
            .status()
            .unwrap();
        assert!(status.success());

        let title = |path: &Path| {
            let answer = crate::procutil::command_without_console(&ffprobe)
                .args([
                    "-v",
                    "error",
                    "-show_entries",
                    "format_tags=title",
                    "-of",
                    "default=noprint_wrappers=1:nokey=1",
                ])
                .arg(path)
                .output()
                .unwrap();
            String::from_utf8(answer.stdout).unwrap().trim().to_owned()
        };
        // The source holds the whole title, so the test exercises the long `LIST` chunk.
        assert_eq!(title(&source), "x".repeat(32_700));

        let output = directory.path.join("out.mkv");
        let (_, _, samples) = real_gained_export(
            &ffmpeg,
            &ffprobe,
            &directory,
            &source,
            ExportStreams::VideoAndAudio,
            &output,
            0,
        );
        // The segment runs from 1.0 s to 2.5 s.
        assert_eq!(samples, 72_000);
        // The output keeps the title: the encoder takes the metadata from the source, not from
        // the pipe of the audio process.
        assert_eq!(title(&output), "x".repeat(32_700));
    }

    // -- the copy of the audio: the stream check of an export with video (ADR 048) ---------

    /// A run of the one-second sample plan with video that copies its audio, ready for
    /// [`run_export_with`], and the reserved path it writes.
    fn prepared_copy_run(destination: &Path) -> (PreparedExport, PathBuf) {
        let pending = PendingOutput::reserve(destination).unwrap();
        let reserved = pending.path().to_path_buf();
        let mut plan = sample_plan();
        plan.copied_audio = Some(crate::ffmpeg::export::CopiedAudio {
            stream_index: 1,
            start: Rational::new(0, 1).unwrap(),
            end: Rational::new(1, 1).unwrap(),
            adts_to_asc: false,
        });
        let prepared = PreparedExport {
            preset_id: "active".to_owned(),
            streams: ExportStreams::VideoAndAudio,
            segment_count: 1,
            plan,
            ffmpeg: PathBuf::from("/usr/bin/ffmpeg"),
            ffprobe: PathBuf::from("/usr/bin/ffprobe"),
            arguments: vec![],
            audio_arguments: Some(vec![]),
            pending,
            work: WorkDirectory::create(
                &destination.parent().unwrap().join("cache"),
                EXPORT_WORK_DIRECTORY,
            )
            .unwrap(),
        };
        (prepared, reserved)
    }

    /// Run the copy plan with video over a destination that already holds a previous export: the
    /// process exits zero after `frames` frames, and the output probe answers `answer`. Returns
    /// the result, the number of `publishing` events, whether the probe ran, and the contents of
    /// the destination afterwards.
    fn copy_run(
        frames: u64,
        answer: Result<OutputAudioProbe, ProbeError>,
    ) -> (Result<u64, ExportCommandError>, usize, bool, Vec<u8>) {
        let directory = TestDirectory::new();
        let destination = directory.path.join("out.mp4");
        fs::write(&destination, b"a previous export").unwrap();
        let (prepared, reserved) = prepared_copy_run(&destination);
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("42-7").unwrap();
        let events: RefCell<Vec<ExportEvent>> = RefCell::new(Vec::new());
        let probed = Cell::new(false);

        let result = run_export_with(
            &slot,
            prepared,
            "42-7",
            |event| events.borrow_mut().push(event),
            |_request, _on_progress| {
                fs::write(&reserved, b"the finished video").unwrap();
                Ok(exited_zero(Some(sample_snapshot(Some(frames)))))
            },
            |_, file, _| {
                // The check reads the reservation, before the publication.
                assert_eq!(file, reserved);
                assert_eq!(published(&events), 0);
                probed.set(true);
                answer
            },
        );
        assert!(!reserved.exists());
        assert_eq!(leftover_reservations(&directory), 0);
        let contents = fs::read(&destination).unwrap();
        (result, published(&events), probed.get(), contents)
    }

    #[test]
    fn a_copy_with_both_streams_is_published_after_the_frame_count_and_the_stream_check() {
        let (result, publishing, probed, contents) =
            copy_run(30, Ok(output_probe(1, 1, Some("1.010000"))));

        assert_eq!(result.unwrap(), 30);
        assert!(probed);
        assert_eq!(publishing, 1);
        assert_eq!(contents, b"the finished video");
    }

    #[test]
    fn a_copy_whose_file_lost_a_stream_is_not_published() {
        for (audio, video) in [(0, 1), (1, 0), (2, 1), (0, 0)] {
            let (result, publishing, probed, contents) =
                copy_run(30, Ok(output_probe(audio, video, Some("1.000000"))));

            let error = result.unwrap_err();
            assert_eq!(
                error.code,
                ExportErrorCode::OutputStreamsMismatch,
                "{audio} audio, {video} video"
            );
            assert_eq!(error.detail.as_deref(), Some("stderr tail"));
            assert!(probed);
            assert_eq!(publishing, 0);
            assert_eq!(contents, b"a previous export");
        }
    }

    #[test]
    fn a_copy_that_lost_frames_fails_on_its_frame_count_without_probing() {
        let (result, publishing, probed, contents) =
            copy_run(29, Ok(output_probe(1, 1, Some("1.000000"))));

        assert_eq!(
            result.unwrap_err().code,
            ExportErrorCode::FrameCountMismatch
        );
        assert!(!probed);
        assert_eq!(publishing, 0);
        assert_eq!(contents, b"a previous export");
    }

    #[test]
    fn a_failed_read_of_a_copy_is_reported_by_where_the_fault_is() {
        // A fault in the file is a wrong output, with the stderr of ffmpeg. A cancel is a cancel.
        // A fault of ffprobe keeps its own code.
        let (result, ..) = copy_run(
            30,
            Err(ProbeError::ProcessFailed {
                code: Some(1),
                stderr: b"moov atom not found".to_vec(),
            }),
        );
        let error = result.unwrap_err();
        assert_eq!(error.code, ExportErrorCode::OutputStreamsMismatch);
        assert_eq!(error.detail.as_deref(), Some("stderr tail"));

        let (result, publishing, _, contents) = copy_run(30, Err(ProbeError::Canceled));
        assert_eq!(result.unwrap_err().code, ExportErrorCode::Canceled);
        assert_eq!(publishing, 0);
        assert_eq!(contents, b"a previous export");

        let (result, publishing, _, contents) = copy_run(
            30,
            Err(ProbeError::TimedOut {
                timeout: std::time::Duration::from_secs(30),
                stderr: Vec::new(),
            }),
        );
        assert_eq!(result.unwrap_err().code, ExportErrorCode::FfprobeTimedOut);
        assert_eq!(publishing, 0);
        assert_eq!(contents, b"a previous export");
    }

    #[test]
    fn a_cancel_during_the_stream_check_of_a_copy_publishes_nothing() {
        // The cancel arrives while ffprobe reads a correct file. The second cancel test of ADR 016
        // runs after the check, so the run ends as canceled.
        let directory = TestDirectory::new();
        let destination = directory.path.join("out.mp4");
        let (prepared, reserved) = prepared_copy_run(&destination);
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("42-7").unwrap();
        let events: RefCell<Vec<ExportEvent>> = RefCell::new(Vec::new());

        let error = run_export_with(
            &slot,
            prepared,
            "42-7",
            |event| events.borrow_mut().push(event),
            |_request, _on_progress| {
                fs::write(&reserved, b"the finished video").unwrap();
                Ok(exited_zero(Some(sample_snapshot(Some(30)))))
            },
            |_, _, _| {
                registry.cancel("42-7");
                Ok(output_probe(1, 1, Some("1.000000")))
            },
        )
        .unwrap_err();

        assert_eq!(error.code, ExportErrorCode::Canceled);
        assert_eq!(published(&events), 0);
        assert!(!destination.exists());
        assert!(!reserved.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_rename_failure_with_no_operating_system_code_carries_no_detail() {
        // `fsutil::replace_file_within` manufactures exactly one error: the Unix refusal to
        // overwrite a read-only destination (ADR 015). No system call ran, so it carries no raw
        // operating-system code, and its message is Rust-authored English that ADR 011 keeps out
        // of the interface. Without the guard on this mapping that sentence reaches the frontend
        // as `detail` and is shown to the user untranslated.
        use std::os::unix::fs::PermissionsExt;

        let directory = TestDirectory::new();
        let destination = directory.path.join("out.mp4");
        fs::write(&destination, b"protected contents").unwrap();
        let plan = sample_plan();
        let pending = PendingOutput::reserve(&destination).unwrap();
        let reserved = pending.path().to_path_buf();
        fs::set_permissions(&destination, fs::Permissions::from_mode(0o444)).unwrap();
        let prepared = PreparedExport {
            preset_id: "active".to_owned(),
            streams: ExportStreams::VideoAndAudio,
            segment_count: 1,
            plan,
            ffmpeg: PathBuf::from("/usr/bin/ffmpeg"),
            ffprobe: PathBuf::from("/usr/bin/ffprobe"),
            arguments: vec![],
            audio_arguments: None,
            pending,
            work: WorkDirectory::create(
                &destination.parent().unwrap().join("cache"),
                EXPORT_WORK_DIRECTORY,
            )
            .unwrap(),
        };
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("42-7").unwrap();

        let error = run_export_with(
            &slot,
            prepared,
            "42-7",
            |_event| {},
            |_request, _on_progress| {
                Ok(ExportProcessOutcome {
                    status: ExportProcessStatus::Exited {
                        code: Some(0),
                        success: true,
                    },
                    stderr: Vec::new(),
                    last_progress: Some(sample_snapshot(Some(30))),
                })
            },
            |_, _, _| unreachable!("a plan with video is verified by its frame count"),
        )
        .unwrap_err();

        assert_eq!(error.code, ExportErrorCode::OutputRenameFailed);
        assert_eq!(
            error.detail, None,
            "a synthetic error's Rust-authored message must not reach the interface"
        );
        assert_eq!(
            fs::read(&destination).unwrap(),
            b"protected contents",
            "the protected destination must keep its contents"
        );
        assert!(
            !reserved.exists(),
            "a failed commit must still remove the reservation"
        );
    }

    // -- several sources with real ffmpeg (ADR 053) ------------------------------------------

    /// Write the media file `path` with ffmpeg from `arguments`, which name the inputs, the
    /// encoders and the muxer.
    fn write_fixture(ffmpeg: &Path, path: &Path, arguments: &[&str]) {
        let status = crate::procutil::command_without_console(ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y"])
            .args(arguments)
            .arg(path)
            .status()
            .unwrap();
        assert!(status.success(), "{path:?}");
    }

    /// The four sources of ADR 053's test, 2 s each, in `directory`:
    ///
    /// - `a`: 1920x1080 at 30 fps with 48 kHz stereo audio.
    /// - `b`: 1280x720 at 60 fps without audio.
    /// - `c`: 1080x1920, stored as 1920x1080 with a display rotation of 90 degrees.
    /// - `d`: anamorphic 720x480 at a SAR of 32:27 and 30000/1001 fps, with 44.1 kHz mono audio.
    fn write_mixed_sources(ffmpeg: &Path, directory: &Path) -> [PathBuf; 4] {
        let video = [
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
        ];
        let a = directory.join("a.mp4");
        let mut arguments = vec![
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=1920x1080:rate=30",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000",
            "-t",
            "2",
            "-ac",
            "2",
            "-c:a",
            "aac",
        ];
        arguments.extend(video);
        write_fixture(ffmpeg, &a, &arguments);

        let b = directory.join("b.mp4");
        let mut arguments = vec![
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=1280x720:rate=60",
            "-t",
            "2",
        ];
        arguments.extend(video);
        write_fixture(ffmpeg, &b, &arguments);

        let upright = directory.join("c-upright.mp4");
        let mut arguments = vec![
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=1920x1080:rate=30",
            "-t",
            "2",
        ];
        arguments.extend(video);
        write_fixture(ffmpeg, &upright, &arguments);
        let c = directory.join("c.mp4");
        write_fixture(
            ffmpeg,
            &c,
            &[
                "-display_rotation",
                "90",
                "-i",
                &upright.to_string_lossy(),
                "-c",
                "copy",
            ],
        );

        let d = directory.join("d.mp4");
        let mut arguments = vec![
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=720x480:rate=30000/1001",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=330:sample_rate=44100",
            "-t",
            "2",
            "-vf",
            "setsar=32/27",
            "-ac",
            "1",
            "-c:a",
            "aac",
        ];
        arguments.extend(video);
        write_fixture(ffmpeg, &d, &arguments);
        [a, b, c, d]
    }

    /// Export `pieces`, each a source, an In point and an Out point in milliseconds, of the
    /// sources `sources`, with real ffmpeg, to `output`, and return the prepared plan's expected
    /// frames and the frames the run wrote.
    fn real_export_of_pieces(
        tools: &(PathBuf, PathBuf),
        directory: &TestDirectory,
        sources: &[&Path],
        pieces: &[(usize, i64, i64)],
        preset: Preset,
        streams: ExportStreams,
        output: &Path,
    ) -> (Option<u64>, u64) {
        let stage = PreparationStageCell::default();
        real_export_timed(
            tools, directory, sources, pieces, preset, streams, output, &stage,
        )
    }

    /// [`real_export_of_pieces`] with the stage cell supplied, whose clock times the long reads.
    fn real_export_timed(
        tools: &(PathBuf, PathBuf),
        directory: &TestDirectory,
        sources: &[&Path],
        pieces: &[(usize, i64, i64)],
        preset: Preset,
        streams: ExportStreams,
        output: &Path,
        stage: &PreparationStageCell,
    ) -> (Option<u64>, u64) {
        let request = real_request(&tools.1, sources, pieces, preset, streams, output);
        let prepared = real_preparation(tools, directory, &request, stage);
        let expected = prepared.plan.expected_frames();
        (expected, real_run(prepared).unwrap())
    }

    /// Run `prepared` with real ffmpeg, and return the frames it wrote. The run compares them with
    /// the expected count, and fails with `frameCountMismatch` when they differ.
    fn real_run(prepared: PreparedExport) -> Result<u64, ExportCommandError> {
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("42-7").unwrap();
        run_export_with(
            &slot,
            prepared,
            "42-7",
            |_event| {},
            |request, on_progress| run_export_process(request, on_progress),
            ffmpeg::probe_output_audio,
        )
    }

    /// The request of [`real_export_of_pieces`].
    fn real_request(
        ffprobe: &Path,
        sources: &[&Path],
        pieces: &[(usize, i64, i64)],
        preset: Preset,
        streams: ExportStreams,
        output: &Path,
    ) -> ExportRequestWire {
        let at = |source: usize, millis: i64| {
            let probe = ffmpeg::probe_media(ffprobe, sources[source]).unwrap();
            let tb = probe.video_time_base;
            let ticks = Rational::new(millis, 1000)
                .and_then(|seconds| seconds.div(tb))
                .unwrap();
            assert_eq!(ticks.den(), 1, "{millis} ms is a whole number of ticks");
            Pts::new(ticks.num())
        };
        ExportRequestWire {
            sources: sources
                .iter()
                .enumerate()
                .map(|(index, path)| ExportSourceWire {
                    id: format!("source-{index}"),
                    path: path.to_string_lossy().into_owned(),
                    expected_revision: None,
                    audio_stream: None,
                    audio_only: false,
                })
                .collect(),
            pieces: pieces
                .iter()
                .map(|(source, from, to)| ExportPieceWire {
                    source_id: format!("source-{source}"),
                    in_pts: at(*source, *from),
                    out_pts: at(*source, *to),
                })
                .collect(),
            segment_count: 1,
            output_path: output.to_string_lossy().into_owned(),
            preset,
            streams,
            audio_mode: ExportAudioMode::Encode,
            new_batch: false,
            adjusted_audio_gain_tenths_db: None,
        }
    }

    /// Prepare `request` with the installed ffprobe.
    fn real_preparation(
        tools: &(PathBuf, PathBuf),
        directory: &TestDirectory,
        request: &ExportRequestWire,
        stage: &PreparationStageCell,
    ) -> PreparedExport {
        try_real_preparation(tools, directory, request, stage, &has_fault).unwrap()
    }

    /// [`real_preparation`] with the failure of the preparation, and with the probe of ADR 102.
    fn try_real_preparation(
        tools: &(PathBuf, PathBuf),
        directory: &TestDirectory,
        request: &ExportRequestWire,
        stage: &PreparationStageCell,
        fault: &FaultProbe<'_>,
    ) -> Result<PreparedExport, ExportCommandError> {
        prepare_export_with(
            PrepareRequest {
                request,
                app_data_directory: &directory.path.join("app"),
                cache_directory: &directory.path.join("cache"),
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage,
                graph_file: &probe_graph_file_option,
                front_graph: &probe_front_graphs,
                fault,
            },
            |_| Ok(real_executables(tools)),
            ffmpeg::probe_media_until_canceled,
            ffmpeg::probe_first_audio_packet,
            ffmpeg::probe_audio_sample_rate_at,
            ffmpeg::probe_audio_gaps,
        )
    }

    fn real_executables(tools: &(PathBuf, PathBuf)) -> FfmpegPaths {
        FfmpegPaths {
            ffmpeg: tools.0.clone(),
            ffprobe: tools.1.clone(),
            origin: ExecutableOrigin::Path,
        }
    }

    /// One part of [`write_changed_flv`].
    struct FlvPart {
        /// The time of the part in the joined file, in seconds.
        from: u32,
        to: u32,
        /// The frequency of the tone. A beep comes with it at the start of each second.
        tone: u32,
        rate: u32,
        channels: u32,
        /// The options of libx264 that give the decoder configuration.
        video: &'static [&'static str],
    }

    /// The first part of the files of [`write_changed_flv`]: 440 Hz at 48000 Hz stereo.
    const FIRST_PART: FlvPart = FlvPart {
        from: 0,
        to: 10,
        tone: 440,
        rate: 48_000,
        channels: 2,
        video: &["-preset", "ultrafast", "-profile:v", "baseline"],
    };

    /// The luma of the upper half of frame `frame` of a file of [`write_changed_flv`].
    fn ramp_luma(frame: u32) -> u32 {
        40 + 10 * (frame % 15)
    }

    /// Write `parts` as one FLV, as a recorder leaves it that connects again: each part has its own
    /// configurations, and its tags follow those of the part in front of it. The picture has 160x90
    /// pixels at 30 fps, with a keyframe each second. Its upper half has the luma of [`ramp_luma`],
    /// and its lower half is noise, so a part has some megabytes.
    fn write_changed_flv(ffmpeg: &Path, path: &Path, parts: &[FlvPart]) {
        let mut owns = Vec::new();
        for (index, part) in parts.iter().enumerate() {
            let own = path.with_extension(format!("{index}.flv"));
            let seconds = (part.to - part.from).to_string();
            let picture = format!(
                "color=gray:s=160x90:r=30,format=yuv420p,\
                 geq=lum='if(lt(Y,46),40+10*mod(N+{},15),255*random(1))':cb=128:cr=128",
                part.from * 30
            );
            let tone = format!(
                "sine=frequency={}:beep_factor=4:sample_rate={}",
                part.tone, part.rate
            );
            let status = crate::procutil::command_without_console(ffmpeg)
                .args(["-hide_banner", "-loglevel", "error", "-y"])
                .args(["-f", "lavfi", "-i", &picture, "-f", "lavfi", "-i", &tone])
                .args(["-t", &seconds, "-c:v", "libx264", "-g", "30", "-bf", "0"])
                .args(["-crf", "20"])
                .args(part.video)
                .args(["-c:a", "aac", "-ac", &part.channels.to_string()])
                .args(["-output_ts_offset", &part.from.to_string(), "-f", "flv"])
                .arg(&own)
                .status()
                .unwrap();
            assert!(status.success());
            owns.push(fs::read(&own).unwrap());
        }
        fs::write(path, joined_flv(owns.into_iter())).unwrap();
    }

    /// One FLV with the tags of `parts`, each of which is the bytes of an FLV.
    fn joined_flv(parts: impl Iterator<Item = Vec<u8>>) -> Vec<u8> {
        let mut joined = b"FLV\x01\x05\0\0\0\x09\0\0\0\0".to_vec();
        for (index, bytes) in parts.enumerate() {
            let mut at = 13;
            while at + 11 <= bytes.len() {
                let size = u32::from_be_bytes([0, bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
                let end = at + 11 + size as usize + 4;
                // The script tag describes one part, so only the first one stays.
                if bytes[at] != 18 || index == 0 {
                    joined.extend_from_slice(&bytes[at..end]);
                }
                at = end;
            }
        }
        joined
    }

    /// The mean luma of the upper half of each frame of `output`, without the rows at its border.
    fn upper_lumas(ffmpeg: &Path, output: &Path) -> Vec<u32> {
        let answer = crate::procutil::command_without_console(ffmpeg)
            .args(["-v", "error", "-i"])
            .arg(output)
            .args(["-map", "0:v", "-vf", "crop=160:32:0:0,extractplanes=y"])
            .args(["-f", "rawvideo", "-"])
            .output()
            .unwrap();
        assert!(answer.status.success());
        let (frames, _) = answer.stdout.as_chunks::<{ 160 * 32 }>();
        frames
            .iter()
            .map(|frame| {
                let sum: u32 = frame.iter().map(|luma| u32::from(*luma)).sum();
                (sum + 160 * 16) / (160 * 32)
            })
            .collect()
    }

    /// The samples of the first channel of `output` at 48000 Hz.
    fn first_channel(ffmpeg: &Path, output: &Path) -> Vec<i16> {
        let answer = crate::procutil::command_without_console(ffmpeg)
            .args(["-v", "error", "-i"])
            .arg(output)
            .args(["-map", "0:a", "-af", "pan=mono|c0=c0", "-ar", "48000"])
            .args(["-f", "s16le", "-"])
            .output()
            .unwrap();
        assert!(answer.status.success());
        let (samples, _) = answer.stdout.as_chunks::<2>();
        samples
            .iter()
            .map(|sample| i16::from_le_bytes(*sample))
            .collect()
    }

    /// The frequency of the tone in `samples` at 48000 Hz, by its crossings of zero.
    fn frequency(samples: &[i16]) -> f64 {
        let crossings: Vec<usize> = (1..samples.len())
            .filter(|&at| samples[at - 1] < 0 && samples[at] >= 0)
            .collect();
        let (first, last) = (crossings[0], crossings[crossings.len() - 1]);
        48_000.0 * (crossings.len() - 1) as f64 / (last - first) as f64
    }

    #[test]
    fn a_real_export_behind_a_change_of_a_configuration_has_the_right_pictures_and_sound() {
        let Some(tools) = real_tools() else {
            return;
        };
        // The second part changes the audio to 44100 Hz mono, or the video to another profile of
        // H.264 with another entropy coding.
        for (name, second) in [
            (
                "audio",
                FlvPart {
                    from: 10,
                    to: 26,
                    tone: 880,
                    rate: 44_100,
                    channels: 1,
                    ..FIRST_PART
                },
            ),
            (
                "video",
                FlvPart {
                    from: 10,
                    to: 26,
                    tone: 880,
                    video: &["-preset", "veryfast", "-profile:v", "high"],
                    ..FIRST_PART
                },
            ),
        ] {
            let directory = TestDirectory::new();
            let source = directory.path.join(format!("{name}.flv"));
            write_changed_flv(&tools.0, &source, &[FIRST_PART, second]);
            // The first export does not know the change, and its slice fails the first check. The
            // second export finds the change in the sidecar.
            for (known, output) in [(false, "first.mp4"), (true, "second.mp4")] {
                let output = directory.path.join(output);
                let stage = PreparationStageCell::default();
                // The slices start at 3 s and at 18 s, far from the change on its two sides.
                let (expected, frames) = real_export_timed(
                    &tools,
                    &directory,
                    &[source.as_path()],
                    &[(0, 8_000, 9_000), (0, 23_000, 25_000)],
                    sample_preset("active"),
                    ExportStreams::VideoAndAudio,
                    &output,
                    &stage,
                );
                assert_eq!((expected, frames), (Some(90), 90), "{name} {known}");
                let scanned = stage.long_reads().scans > Duration::ZERO;
                assert_eq!(scanned, !known, "{name}");
                let lumas = upper_lumas(&tools.0, &output);
                // The AAC of the first part starts in front of 0, so FFmpeg writes all of that part
                // 21 ms late. The first In point then lies between two pictures, and frame 0 is
                // the one in front of it (ADR 100).
                let wanted = (239..269).chain(690..750).map(ramp_luma);
                assert_eq!(lumas.len(), 90);
                for (index, (luma, wanted)) in lumas.into_iter().zip(wanted).enumerate() {
                    assert!(
                        luma.abs_diff(wanted) <= 4,
                        "{name} {known} {index}: {luma} {wanted}"
                    );
                }
                let samples = first_channel(&tools.0, &output);
                let seconds = samples.len() as f64 / 48_000.0;
                assert!((seconds - 3.0).abs() < 0.05, "{name} {known}: {seconds} s");
                for (second, wanted) in [(0, 440.0), (1, 880.0), (2, 880.0)] {
                    // The tone alone, between two beeps.
                    let tone = &samples[second * 48_000 + 9_600..][..28_800];
                    let found = frequency(tone);
                    assert!(
                        (found - wanted).abs() < 4.0,
                        "{name} {known} {second}: {found} Hz"
                    );
                }
                // The beep of the second 24 comes one second behind the second In point.
                let loud = |samples: &[i16]| samples.iter().map(|one| one.unsigned_abs()).max();
                let tone = f64::from(loud(&samples[57_600..86_400]).unwrap());
                let beep = (72_000..120_000)
                    .find(|&at| f64::from(samples[at].unsigned_abs()) > 1.4 * tone)
                    .expect("the beep is louder than the tone");
                assert!(beep.abs_diff(96_000) < 480, "{name} {known}: {beep}");
            }
        }
    }

    /// Write a file of 22 s at 30 fps whose pictures stop at 8 s and go on at 10.02 s, 0.6 of a
    /// picture behind a frame of the output. The picture has the luma of [`ramp_luma`], and the audio
    /// has no stop: 440 Hz with a beep at each full second.
    fn write_broken_pictures(ffmpeg: &Path, path: &Path) {
        write_fixture(
            ffmpeg,
            path,
            &[
                "-f",
                "lavfi",
                "-i",
                "color=gray:s=160x90:r=30:d=20,format=yuv420p,\
                 geq=lum='40+10*mod(N,15)':cb=128:cr=128,\
                 settb=1/3000,setpts='PTS+gte(N,240)*6060'",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:beep_factor=4:sample_rate=48000:d=22",
                "-enc_time_base:v",
                "1:3000",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-g",
                "30",
                "-c:a",
                "flac",
            ],
        );
    }

    #[test]
    fn a_real_export_across_a_stop_gives_each_piece_its_planned_pictures() {
        // The Out point of the first piece lies between two pictures. Before ADR 100, the piece had
        // 301 pictures, so the audio of the next piece started one picture in front of its video.
        // The third piece ends inside the stop, and the last one starts there.
        let Some(tools) = real_tools() else {
            return;
        };
        let directory = TestDirectory::new();
        let source = directory.path.join("broken.mkv");
        write_broken_pictures(&tools.0, &source);
        let output = directory.path.join("joined.mp4");
        let (expected, frames) = real_export_of_pieces(
            &tools,
            &directory,
            &[&source],
            &[
                (0, 5_000, 15_000),
                (0, 1_000, 4_000),
                (0, 7_000, 9_000),
                (0, 8_100, 11_000),
            ],
            sample_preset("active"),
            ExportStreams::VideoAndAudio,
            &output,
        );
        assert_eq!((expected, frames), (Some(537), 537));
        // Picture 240 comes at 10.02 s, which is nearest to frame 151 of the first piece and to
        // frame 58 of the last one. The picture in front of the stop stays on screen up to there.
        let held = |count: usize| std::iter::repeat_n(239, count);
        let wanted: Vec<u32> = (150..240)
            .chain(held(61))
            .chain(240..389)
            .chain(30..120)
            .chain(210..240)
            .chain(held(30))
            .chain(held(58))
            .chain(240..269)
            .map(ramp_luma)
            .collect();
        let lumas = upper_lumas(&tools.0, &output);
        assert_eq!(lumas.len(), wanted.len());
        for (index, (luma, wanted)) in lumas.into_iter().zip(wanted).enumerate() {
            assert!(luma.abs_diff(wanted) <= 4, "{index}: {luma} {wanted}");
        }
        // Each piece starts at a full second of the output, except the last one, and has a beep one
        // second behind its In point.
        let samples = first_channel(&tools.0, &output);
        let loud = |samples: &[i16]| samples.iter().map(|one| one.unsigned_abs()).max();
        let tone = f64::from(loud(&samples[14_400..38_400]).unwrap());
        for second in [1, 11, 14] {
            let around = second * 48_000 - 24_000..second * 48_000 + 24_000;
            let beep = around
                .clone()
                .find(|&at| f64::from(samples[at].unsigned_abs()) > 1.4 * tone)
                .expect("the beep is louder than the tone");
            assert!(beep.abs_diff(second * 48_000) < 480, "{second}: {beep}");
        }
    }

    #[test]
    fn a_real_export_shorter_than_half_a_frame_has_the_picture_of_its_piece() {
        // One picture of 30 fps is a third of a frame at 10 fps. The next picture is the nearest one
        // to frame 0 too, but it is not in the piece (ADR 100).
        let Some(tools) = real_tools() else {
            return;
        };
        let directory = TestDirectory::new();
        let source = directory.path.join("broken.mkv");
        write_broken_pictures(&tools.0, &source);
        let mut preset = sample_preset("active");
        preset.frame_rate = FrameRateSetting::Rate(Rational::new(10, 1).unwrap());
        let output = directory.path.join("one.mp4");
        let (expected, frames) = real_export_of_pieces(
            &tools,
            &directory,
            &[&source],
            &[(0, 5_000, 5_033)],
            preset,
            ExportStreams::VideoAndAudio,
            &output,
        );
        assert_eq!((expected, frames), (Some(1), 1));
        let lumas = upper_lumas(&tools.0, &output);
        assert_eq!(lumas.len(), 1);
        assert!(lumas[0].abs_diff(ramp_luma(150)) <= 4, "{lumas:?}");
    }

    #[test]
    fn a_real_export_to_a_slower_rate_passes_where_ffmpeg_fills_the_output() {
        // The audio of each piece is 1.1 s long and its 26 frames are 1.083 s long, so one frame of
        // the output has no picture of its own. FFmpeg 6.1 and older write the frame in front of it
        // again, and count 79 frames (ADR 100 measurement 8).
        let Some(tools) = real_tools() else {
            return;
        };
        let directory = TestDirectory::new();
        let source = directory.path.join("broken.mkv");
        write_broken_pictures(&tools.0, &source);
        let mut preset = sample_preset("active");
        preset.frame_rate = FrameRateSetting::Rate(Rational::new(24, 1).unwrap());
        let output = directory.path.join("slower.mp4");
        let (expected, frames) = real_export_of_pieces(
            &tools,
            &directory,
            &[&source],
            &[(0, 0, 1_100), (0, 1_200, 2_300), (0, 2_400, 3_500)],
            preset,
            ExportStreams::VideoAndAudio,
            &output,
        );
        assert_eq!(expected, Some(78));
        assert!((78..=79).contains(&frames), "{frames}");
    }

    #[test]
    fn a_real_export_to_the_end_of_a_clip_in_milliseconds_has_the_planned_pictures() {
        // At 60 fps, the probe takes 17 ms for the last picture of an FLV, and ffmpeg takes 16 ms. So
        // these ends lie on two sides of a half frame at 30 fps. FFmpeg 7.1 and older do the same for
        // an MKV (ADR 100).
        let Some(tools) = real_tools() else {
            return;
        };
        let directory = TestDirectory::new();
        for container in ["flv", "mkv"] {
            let source = directory.path.join(format!("sixty.{container}"));
            write_fixture(
                &tools.0,
                &source,
                &[
                    "-f",
                    "lavfi",
                    "-i",
                    "color=gray:s=160x90:r=60:d=2,format=yuv420p,\
                     geq=lum='40+10*mod(N,15)':cb=128:cr=128",
                    "-c:v",
                    "libx264",
                    "-preset",
                    "ultrafast",
                    "-g",
                    "60",
                ],
            );
            // The numbers of the pictures. Picture 117 shows at 1950 ms, and picture 118 rounds to
            // the second frame, as picture 119 does, so the second frame shows 119.
            for (start, pictures) in [
                (1_983, vec![119]),
                (1_950, vec![117, 119]),
                (1_883, vec![113, 115, 117, 119]),
            ] {
                let mut preset = sample_preset("active");
                preset.frame_rate = FrameRateSetting::Rate(Rational::new(30, 1).unwrap());
                let output = directory.path.join(format!("{container}-{start}.mp4"));
                let (expected, frames) = real_export_of_pieces(
                    &tools,
                    &directory,
                    &[&source],
                    &[(0, start, 2_000)],
                    preset,
                    ExportStreams::VideoOnly,
                    &output,
                );
                let planned = pictures.len() as u64;
                assert_eq!(
                    (expected, frames),
                    (Some(planned), planned),
                    "{container} {start}"
                );
                let wanted: Vec<u32> = pictures.into_iter().map(ramp_luma).collect();
                let seen = upper_lumas(&tools.0, &output);
                let near = |(seen, wanted): (&u32, &u32)| seen.abs_diff(*wanted) <= 4;
                assert!(
                    seen.len() == wanted.len() && seen.iter().zip(&wanted).all(near),
                    "{container} {start}: {seen:?} {wanted:?}"
                );
            }
        }
    }

    #[test]
    fn a_real_export_of_a_file_that_ends_in_its_last_picture_fails() {
        // ffmpeg ends with success after such a file. The export must not show the picture in front
        // of the lost one in its place, also when the lost picture is less than one output frame.
        let Some(tools) = real_tools() else {
            return;
        };
        let directory = TestDirectory::new();
        let source = directory.path.join("cut.mkv");
        write_fixture(
            &tools.0,
            &source,
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=160x90:rate=30",
                "-t",
                "2",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-g",
                "30",
            ],
        );
        let positions = crate::procutil::command_without_console(&tools.1)
            .args(["-v", "error", "-select_streams", "v:0"])
            .args(["-show_entries", "packet=pos", "-of", "csv=p=0"])
            .arg(&source)
            .output()
            .unwrap();
        let last: u64 = String::from_utf8(positions.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| line.trim_end_matches(',').parse().ok())
            .max()
            .expect("the packets have positions");
        let file = fs::OpenOptions::new().write(true).open(&source).unwrap();
        file.set_len(last + 20).unwrap();
        drop(file);

        let mut preset = sample_preset("active");
        preset.frame_rate = FrameRateSetting::Rate(Rational::new(25, 1).unwrap());
        let output = directory.path.join("never.mp4");
        let request = real_request(
            &tools.1,
            &[&source],
            &[(0, 0, 2_000)],
            preset,
            ExportStreams::VideoOnly,
            &output,
        );
        let stage = PreparationStageCell::default();
        let error = real_run(real_preparation(&tools, &directory, &request, &stage)).unwrap_err();
        assert_eq!(error.code, ExportErrorCode::FrameCountMismatch, "{error:?}");
        assert!(!output.exists());
    }

    #[test]
    fn a_real_export_across_a_change_of_the_pixel_format_does_not_pass_with_moved_pictures() {
        // ffmpeg builds the graph again at the change, in the middle of the first piece. When the
        // new graph writes the rest of that piece, the count is right and the next piece starts one
        // frame late (ADR 100 measurement 6). The export must fail instead. It keeps no graph at this
        // change, because only the first part names its color matrix (ADR 105).
        let Some(tools) = real_tools() else {
            return;
        };
        let directory = TestDirectory::new();
        let source = directory.path.join("format.flv");
        let first = FlvPart {
            video: &[
                "-preset",
                "ultrafast",
                "-bsf:v",
                "h264_metadata=matrix_coefficients=6",
            ],
            ..FIRST_PART
        };
        let second = FlvPart {
            from: 10,
            to: 20,
            video: &[
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv422p",
                "-bsf:v",
                "h264_metadata=matrix_coefficients=2",
            ],
            ..FIRST_PART
        };
        write_changed_flv(&tools.0, &source, &[first, second]);
        let output = directory.path.join("never.mp4");
        let request = real_request(
            &tools.1,
            &[&source],
            &[(0, 6_000, 14_000), (0, 2_000, 4_000)],
            sample_preset("active"),
            ExportStreams::VideoAndAudio,
            &output,
        );
        let stage = PreparationStageCell::default();
        let prepared = real_preparation(&tools, &directory, &request, &stage);
        let kept = prepared.plan.segments.iter().any(|piece| piece.keeps_graph);
        assert!(!kept);
        let error = real_run(prepared).unwrap_err();
        assert_eq!(error.code, ExportErrorCode::FrameCountMismatch, "{error:?}");
        assert!(!output.exists());
    }

    /// The preset of an export that keeps the rate and the layout of its sources.
    fn preset_of_the_source() -> Preset {
        let mut preset = sample_preset("active");
        preset.audio_sample_rate = AudioSampleRateSetting::Source;
        preset.audio_channels = AudioChannels::Source;
        preset
    }

    /// Write an MPEG-TS of 28 s whose audio changes at 14 s from 48000 Hz stereo to `second`, the
    /// options of the encoder of the second part. With `many`, FFmpeg writes the packets again.
    /// Each packet of the audio then holds many frames, and all times are 1.4 s later.
    fn write_changed_ts(ffmpeg: &Path, path: &Path, second: &[&str], many: bool) {
        let run = |input: &[&str], output: &[&str], path: &Path| {
            let status = crate::procutil::command_without_console(ffmpeg)
                .args(["-hide_banner", "-nostdin", "-loglevel", "error", "-y"])
                .args(input)
                .args(output)
                .args(["-muxpreload", "0", "-f", "mpegts"])
                .arg(path)
                .status()
                .unwrap();
            assert!(status.success());
        };
        let inputs = [
            ["-f", "lavfi", "-i", "testsrc2=s=160x90:r=30:d=14"],
            ["-f", "lavfi", "-i", "sine=440:d=14"],
        ]
        .concat();
        let mut joined = Vec::new();
        for (offset, encoder) in [("0", &["-ac", "2", "-ar", "48000"][..]), ("14", second)] {
            let own = path.with_extension(format!("{offset}.ts"));
            let mut output = vec!["-c:v", "libx264", "-preset", "ultrafast", "-g", "30"];
            output.extend(["-pix_fmt", "yuv420p", "-c:a", "aac"]);
            output.extend(encoder);
            output.extend(["-output_ts_offset", offset, "-muxdelay", "0"]);
            run(&inputs, &output, &own);
            joined.extend(fs::read(&own).unwrap());
        }
        if many {
            let one = path.with_extension("one.ts");
            fs::write(&one, joined).unwrap();
            let input = ["-copyts", "-i", one.to_str().unwrap()];
            run(&input, &["-c", "copy"], path);
        } else {
            fs::write(path, joined).unwrap();
        }
    }

    #[test]
    fn a_real_change_of_the_audio_decides_the_copy_and_the_layout() {
        use crate::ffmpeg::export::copy::CopyRefusal::{FormatChange, OtherFormat};
        let Some(tools) = real_tools() else {
            return;
        };
        // With an FFmpeg without graphs in front of its inputs, a job across the change fails. So
        // does one whose second input seeks to a point less than 12 s behind the change.
        let graphs = changed_audio::tools().is_some();
        // The second part, the name at the end of each chain of an export of both parts, and the
        // layout of an export of the second part alone.
        for (second, both, behind) in [
            (["-ac", "2", "-ar", "44100"], None, "stereo"),
            (["-ac", "1", "-ar", "48000"], Some("stereo"), "mono"),
            (["-ac", "6", "-ar", "48000"], Some("5.1"), "5.1"),
        ] {
            for many in [false, true] {
                let directory = TestDirectory::new();
                let source = directory.path.join("changed.ts");
                write_changed_ts(&tools.0, &source, &second, many);
                let prepare = |pieces: &[(usize, i64, i64)], audio_mode| {
                    let mut request = real_request(
                        &tools.1,
                        &[&source],
                        pieces,
                        preset_of_the_source(),
                        ExportStreams::VideoAndAudio,
                        &directory.path.join("output.mp4"),
                    );
                    request.audio_mode = audio_mode;
                    let stage = PreparationStageCell::default();
                    real_preparation(&tools, &directory, &request, &stage).plan
                };
                // A segment in each part, and one across the change.
                let (first_part, second_part) = ((0, 3_000, 7_000), (0, 20_000, 24_000));
                for (piece, refusal) in [
                    (first_part, None),
                    ((0, 12_000, 18_000), Some(FormatChange)),
                    (second_part, Some(OtherFormat)),
                ] {
                    if refusal == Some(FormatChange) && !graphs {
                        continue;
                    }
                    let plan = prepare(&[piece], ExportAudioMode::Copy);
                    let name = format!("{second:?} {many} {piece:?}");
                    assert_eq!(plan.audio_copy_refusal, refusal, "{name}");
                    assert_eq!(plan.copied_audio.is_some(), refusal.is_none(), "{name}");
                }
                for (pieces, output_layout, absent_layout) in [
                    (&[first_part][..], None, "stereo"),
                    (&[second_part], None, behind),
                    (&[first_part, second_part], both, both.unwrap_or("stereo")),
                    (&[second_part, first_part], both, both.unwrap_or("stereo")),
                ] {
                    if pieces[1..].contains(&second_part) && !graphs {
                        continue;
                    }
                    let plan = prepare(pieces, ExportAudioMode::Encode);
                    let audio = plan.audio.unwrap();
                    let name = format!("{second:?} {many} {pieces:?}");
                    assert_eq!(audio.output_layout.as_deref(), output_layout, "{name}");
                    assert_eq!(audio.absent_layout, absent_layout, "{name}");
                }
            }
        }
    }

    #[test]
    fn a_real_export_of_both_sides_of_a_change_of_the_layout_has_the_wider_layout() {
        let Some(tools) = real_tools() else {
            return;
        };
        let directory = TestDirectory::new();
        let source = directory.path.join("changed.ts");
        write_changed_ts(&tools.0, &source, &["-ac", "1", "-ar", "48000"], false);
        for (pieces, channels) in [
            (&[(0, 20_000, 22_000), (0, 5_000, 7_000)][..], 2),
            (&[(0, 20_000, 24_000)], 1),
        ] {
            let output = directory.path.join(format!("{channels}.mp4"));
            let frames = real_export_of_pieces(
                &tools,
                &directory,
                &[&source],
                pieces,
                preset_of_the_source(),
                ExportStreams::VideoAndAudio,
                &output,
            );
            assert_eq!(frames, (Some(120), 120), "{channels}");
            let streams = read_output_streams(&tools.1, &output);
            assert_eq!(streams.channels, Some(channels));
            let seconds = streams.audio_seconds.unwrap();
            assert!((seconds - 4.0).abs() < 0.05, "{channels}: {seconds} s");
        }
    }

    #[test]
    fn a_real_flv_slice_behind_a_change_decides_the_copy_and_the_count_of_channels() {
        use crate::commands::audio_job::{prepare_audio_with, AudioPreparation};
        use crate::ffmpeg::export::copy::CopyRefusal::{OtherAudioConfig, OtherFormat};
        let Some(tools) = real_tools() else {
            return;
        };
        // The audio changes to 44100 Hz mono at 10 s.
        let directory = TestDirectory::new();
        let source = directory.path.join("changed.flv");
        let second = FlvPart {
            from: 10,
            to: 26,
            tone: 880,
            rate: 44_100,
            channels: 1,
            ..FIRST_PART
        };
        write_changed_flv(&tools.0, &source, &[FIRST_PART, second]);
        // Each slice starts about 5 s in front of its segment. The first and the second one start
        // in the first part, and the third one starts in the second part. The second one gets a
        // graph in front, which gives its WAV the layout of the segment, and not the one of the
        // first frame of the slice. An older FFmpeg cannot run that graph.
        let graphs = changed_audio::tools().is_some();
        for (piece, refusal, known, channels) in [
            ((0, 1_000, 3_000), None, Some(2), 2),
            ((0, 12_000, 14_000), Some(OtherFormat), Some(1), 1),
            ((0, 22_000, 24_000), Some(OtherAudioConfig), Some(1), 1),
        ] {
            let mut request = real_request(
                &tools.1,
                &[&source],
                &[piece],
                preset_of_the_source(),
                ExportStreams::VideoAndAudio,
                &directory.path.join("output.mp4"),
            );
            let audio = prepare_audio_with(
                AudioPreparation {
                    scope: request.plan_scope(),
                    copy_audio: None,
                    app_data_directory: &directory.path.join("app"),
                    cache_directory: &directory.path.join("cache"),
                    cancel: &AtomicBool::new(false),
                    preview_windows: &PreviewWindows::default(),
                    stage: &PreparationStageCell::default(),
                    graph_file: &probe_graph_file_option,
                    front_graph: &probe_front_graphs,
                },
                Some(16_000),
                |_| Ok(real_executables(&tools)),
                ffmpeg::probe_media_until_canceled,
                ffmpeg::probe_first_audio_packet,
                ffmpeg::probe_audio_sample_rate_at,
                ffmpeg::probe_audio_gaps,
            )
            .unwrap();
            assert!(audio.plan.sources[0].flv_input.is_some(), "{piece:?}");

            request.audio_mode = ExportAudioMode::Copy;
            let stage = PreparationStageCell::default();
            let plan = real_preparation(&tools, &directory, &request, &stage).plan;
            assert_eq!(plan.audio_copy_refusal, refusal, "{piece:?}");

            if refusal == Some(OtherFormat) && !graphs {
                continue;
            }
            let count = audio.plan.audio.unwrap().channel_count;
            assert_eq!(count, known, "{piece:?}");
            let wav = crate::procutil::command_without_console(&tools.0)
                .args(audio.arguments.unwrap())
                .current_dir(audio.work.path())
                .output()
                .unwrap();
            assert!(wav.status.success(), "{piece:?}");
            let format = wav
                .stdout
                .windows(4)
                .position(|name| name == b"fmt ")
                .unwrap();
            let found = u16::from_le_bytes([wav.stdout[format + 10], wav.stdout[format + 11]]);
            assert_eq!(u32::from(found), channels, "{piece:?}");
        }
    }

    /// What ffprobe reads of the streams of a finished export.
    #[derive(Debug, Default)]
    struct OutputStreams {
        width: u32,
        height: u32,
        frame_rate: String,
        frames: u64,
        video_seconds: f64,
        audio_seconds: Option<f64>,
        sample_rate: Option<u32>,
        channels: Option<u32>,
    }

    /// Read the streams of `output` with ffprobe, counting the decoded video frames.
    fn read_output_streams(ffprobe: &Path, output: &Path) -> OutputStreams {
        let answer = crate::procutil::command_without_console(ffprobe)
            .args([
                "-v",
                "error",
                "-count_frames",
                "-show_entries",
                "stream=codec_type,width,height,r_frame_rate,nb_read_frames,duration,\
                 sample_rate,channels",
                "-of",
                "json",
            ])
            .arg(output)
            .output()
            .unwrap();
        assert!(answer.status.success());
        let value: serde_json::Value = serde_json::from_slice(&answer.stdout).unwrap();
        let text = |stream: &serde_json::Value, key: &str| {
            stream[key].as_str().map(str::to_owned).unwrap_or_default()
        };
        let mut streams = OutputStreams::default();
        for stream in value["streams"].as_array().unwrap() {
            match stream["codec_type"].as_str() {
                Some("video") => {
                    streams.width = u32::try_from(stream["width"].as_u64().unwrap()).unwrap();
                    streams.height = u32::try_from(stream["height"].as_u64().unwrap()).unwrap();
                    streams.frame_rate = text(stream, "r_frame_rate");
                    streams.frames = text(stream, "nb_read_frames").parse().unwrap();
                    streams.video_seconds = text(stream, "duration").parse().unwrap();
                }
                Some("audio") => {
                    streams.audio_seconds = text(stream, "duration").parse().ok();
                    streams.sample_rate = text(stream, "sample_rate").parse().ok();
                    streams.channels = stream["channels"]
                        .as_u64()
                        .and_then(|count| u32::try_from(count).ok());
                }
                _ => {}
            }
        }
        streams
    }

    #[test]
    fn a_real_export_of_four_sources_fits_one_canvas_one_rate_and_one_audio_format() {
        let Some(tools) = real_tools() else {
            return;
        };
        let directory = TestDirectory::new();
        let sources = write_mixed_sources(&tools.0, &directory.path);
        let sources: Vec<&Path> = sources.iter().map(PathBuf::as_path).collect();
        let output = directory.path.join("mixed.mp4");
        let mut preset = sample_preset("active");
        preset.audio_sample_rate = AudioSampleRateSetting::Source;
        preset.audio_channels = AudioChannels::Source;
        // `a` and `c` have the same display area, and `a` comes first: a landscape canvas of
        // 1920x1080. The highest rate is the 60 fps of `b`. The audio takes the 48 kHz of `a` and
        // its two channels, the most of the sources; `b` and `c` write silence.
        let (expected, frames) = real_export_of_pieces(
            &tools,
            &directory,
            &sources,
            &[
                (0, 0, 1_000),
                (2, 500, 1_500),
                (3, 0, 1_001),
                (1, 250, 1_250),
            ],
            preset,
            ExportStreams::VideoAndAudio,
            &output,
        );
        // 60 frames for each piece of 1 s, and 1001 ms of `d` at 60 fps is 60.06, which rounds to 60.
        assert_eq!(expected, Some(240));
        assert_eq!(frames, 240);
        let streams = read_output_streams(&tools.1, &output);
        assert_eq!((streams.width, streams.height), (1920, 1080), "{streams:?}");
        assert_eq!(streams.frame_rate, "60/1", "{streams:?}");
        assert_eq!(streams.frames, 240, "{streams:?}");
        assert_eq!(streams.sample_rate, Some(48_000), "{streams:?}");
        assert_eq!(streams.channels, Some(2), "{streams:?}");
        let audio = streams.audio_seconds.expect("the export writes audio");
        assert!(
            (audio - streams.video_seconds).abs() <= 1.0 / 60.0,
            "{streams:?}"
        );
        // The rotated piece, from 1 s to 2 s of the output, is fitted, not stretched: 608 pixels
        // wide at x = 656, with black bars beside it. The column at x = 100 lies in the bar, so
        // its luma is black on every row; a stretched picture would put the test pattern there.
        let column = crate::procutil::command_without_console(&tools.0)
            .args(["-v", "error", "-ss", "1.5", "-i"])
            .arg(&output)
            .args([
                "-frames:v",
                "1",
                "-vf",
                "crop=1:1080:100:0,format=gray",
                "-f",
                "rawvideo",
                "-",
            ])
            .output()
            .unwrap();
        assert!(column.status.success());
        assert_eq!(column.stdout.len(), 1080);
        assert!(
            column.stdout.iter().all(|luma| *luma <= 32),
            "the pillarbox is not black: {:?}",
            column.stdout.iter().max()
        );
    }

    #[test]
    fn each_real_flv_source_of_an_export_reads_its_slices_through_its_own_head() {
        // ADR 055: each FLV source has its own head in the work directory, so a second FLV source
        // no longer falls back to the input seek. Both are 10 s long with a keyframe each second.
        // Each piece starts more than `SEEK_MARGIN_SECONDS` in, so its seek lands on a keyframe
        // after the first frame, and each input opens a later slice that the check decodes.
        let Some(tools) = real_tools() else {
            return;
        };
        let (ffmpeg, ffprobe) = &tools;
        let directory = TestDirectory::new();
        let first = directory.path.join("first.flv");
        let second = directory.path.join("second.flv");
        write_real_flv_of(ffmpeg, &first, "160x90", 48_000, 10);
        write_real_flv_of(ffmpeg, &second, "160x90", 44_100, 10);
        let at = |source: &Path, millis: i64| {
            let tb = ffmpeg::probe_media(ffprobe, source)
                .unwrap()
                .video_time_base;
            let ticks = Rational::new(millis, 1000)
                .and_then(|seconds| seconds.div(tb))
                .unwrap();
            assert_eq!(ticks.den(), 1, "{millis} ms is a whole number of ticks");
            Pts::new(ticks.num())
        };
        let piece = |id: &str, source: &Path, from: i64, to: i64| ExportPieceWire {
            source_id: id.to_owned(),
            in_pts: at(source, from),
            out_pts: at(source, to),
        };
        let request = ExportRequestWire {
            sources: vec![
                ExportSourceWire {
                    id: "first".to_owned(),
                    path: first.to_string_lossy().into_owned(),
                    expected_revision: None,
                    audio_stream: None,
                    audio_only: false,
                },
                ExportSourceWire {
                    id: "second".to_owned(),
                    path: second.to_string_lossy().into_owned(),
                    expected_revision: None,
                    audio_stream: None,
                    audio_only: false,
                },
            ],
            pieces: vec![
                piece("first", &first, 7_500, 8_000),
                piece("second", &second, 6_500, 7_000),
                piece("first", &first, 8_200, 8_600),
            ],
            segment_count: 1,
            output_path: directory
                .path
                .join("two.mp4")
                .to_string_lossy()
                .into_owned(),
            preset: sample_preset("active"),
            streams: ExportStreams::VideoAndAudio,
            audio_mode: ExportAudioMode::Encode,
            new_batch: false,
            adjusted_audio_gain_tenths_db: None,
        };
        let prepared = prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path.join("app"),
                cache_directory: &directory.path.join("cache"),
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &PreparationStageCell::default(),
                graph_file: &probe_graph_file_option,
                front_graph: &probe_front_graphs,
                fault: &has_fault,
            },
            |_| {
                Ok(FfmpegPaths {
                    ffmpeg: ffmpeg.clone(),
                    ffprobe: ffprobe.clone(),
                    origin: ExecutableOrigin::Path,
                })
            },
            ffmpeg::probe_media_until_canceled,
            ffmpeg::probe_first_audio_packet,
            ffmpeg::probe_audio_sample_rate_at,
            ffmpeg::probe_audio_gaps,
        )
        .unwrap();
        // Under the rule of ADR 053, the second source would have used this seek with `-ss`.
        assert!(prepared.plan.segments[1].seek_seconds.is_some());
        for (index, name, path) in [(0, "h0.flv", &first), (1, "h1.flv", &second)] {
            let input = prepared.plan.sources[index]
                .flv_input
                .as_ref()
                .unwrap_or_else(|| panic!("source {index} keeps its FLV input"));
            assert!(input.head_names().iter().all(|head| *head == name));
            assert!(prepared.work.file_path(name).is_file(), "{name}");
            for command in [Some(&prepared.arguments), prepared.audio_arguments.as_ref()] {
                let command = command.expect("an export with video and audio has two processes");
                let slices: Vec<&String> = command
                    .iter()
                    .filter(|argument| argument.starts_with(&format!("concat:{name}|subfile,")))
                    .collect();
                assert!(!slices.is_empty(), "{name} in {command:?}");
                for slice in slices {
                    // A later slice of this very source, not the start of the file.
                    assert!(
                        slice.ends_with(&format!(":{}", path.to_string_lossy())),
                        "{slice}"
                    );
                    let start = slice
                        .split(",start,")
                        .nth(1)
                        .and_then(|rest| rest.split(',').next())
                        .and_then(|start| start.parse::<u64>().ok())
                        .expect("the slice names its start");
                    assert_ne!(start, input.first_frame_offset, "{slice}");
                }
            }
        }
        assert!(!prepared.arguments.iter().any(|argument| argument == "-ss"));
        drop(prepared);

        // The same request exports, and the frame count of the run matches the plan.
        let output = directory.path.join("two-run.mp4");
        let (expected, frames) = real_export_of_pieces(
            &tools,
            &directory,
            &[first.as_path(), second.as_path()],
            &[(0, 7_500, 8_000), (1, 6_500, 7_000), (0, 8_200, 8_600)],
            sample_preset("active"),
            ExportStreams::VideoAndAudio,
            &output,
        );
        assert_eq!(expected, Some(frames));
        assert_eq!(frames, 42);
    }

    #[test]
    fn a_real_export_rounds_a_half_frame_of_a_slower_source_as_the_plan_counts_it() {
        // Three frames of 24 fps last 1/8 s, which is 7.5 frames at 60 fps. The plan rounds each
        // piece on its own, half away from zero, to 8, and the end of `fps` must agree, or the
        // run fails with `frameCountMismatch`. Two such pieces expect 16, and a single source of
        // 24 fps in a preset of 60 fps does the same.
        let Some(tools) = real_tools() else {
            return;
        };
        let directory = TestDirectory::new();
        let film = directory.path.join("film.mp4");
        write_fixture(
            &tools.0,
            &film,
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=640x360:rate=24",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000",
                "-t",
                "2",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
            ],
        );
        let fast = directory.path.join("fast.mp4");
        write_fixture(
            &tools.0,
            &fast,
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=640x360:rate=60",
                "-t",
                "2",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
            ],
        );
        let output = directory.path.join("rounded.mp4");
        let (expected, frames) = real_export_of_pieces(
            &tools,
            &directory,
            &[&film, &fast],
            &[(0, 125, 250), (1, 0, 500), (0, 1_000, 1_125)],
            sample_preset("active"),
            ExportStreams::VideoAndAudio,
            &output,
        );
        assert_eq!(expected, Some(46));
        assert_eq!(frames, 46);
        let streams = read_output_streams(&tools.1, &output);
        assert_eq!(streams.frame_rate, "60/1", "{streams:?}");
        assert_eq!(streams.frames, 46, "{streams:?}");
        let audio = streams.audio_seconds.expect("the export writes audio");
        assert!(
            (audio - streams.video_seconds).abs() <= 1.0 / 60.0,
            "{streams:?}"
        );

        let mut preset = sample_preset("active");
        preset.frame_rate = FrameRateSetting::Rate(Rational::new(60, 1).unwrap());
        let single = directory.path.join("single.mp4");
        let (expected, frames) = real_export_of_pieces(
            &tools,
            &directory,
            &[&film],
            &[(0, 125, 250), (0, 1_000, 1_125)],
            preset,
            ExportStreams::VideoOnly,
            &single,
        );
        assert_eq!((expected, frames), (Some(16), 16));
    }

    /// The number of chapters that ffprobe reads in `path`. ffprobe writes `"chapters": []` for a
    /// file without a chapter, so an answer without that array fails the test.
    fn chapter_count(ffprobe: &Path, path: &Path) -> usize {
        let answer = crate::procutil::command_without_console(ffprobe)
            .args(["-v", "error", "-show_chapters", "-of", "json"])
            .arg(path)
            .output()
            .unwrap();
        assert!(answer.status.success(), "{path:?}");
        let value: serde_json::Value = serde_json::from_slice(&answer.stdout).unwrap();
        value["chapters"]
            .as_array()
            .unwrap_or_else(|| panic!("ffprobe gives no chapter array for {path:?}: {value}"))
            .len()
    }

    /// The start time in seconds of the one audio stream of `path`, as ffprobe reads it.
    fn audio_start_seconds(ffprobe: &Path, path: &Path) -> f64 {
        let answer = crate::procutil::command_without_console(ffprobe)
            .args([
                "-v",
                "error",
                "-select_streams",
                "a",
                "-show_entries",
                "stream=start_time",
                "-of",
                "csv=p=0",
            ])
            .arg(path)
            .output()
            .unwrap();
        assert!(answer.status.success(), "{path:?}");
        let text = String::from_utf8(answer.stdout).unwrap();
        text.trim()
            .parse()
            .unwrap_or_else(|_| panic!("no audio start time in {path:?}: {text:?}"))
    }

    #[test]
    fn a_real_export_of_a_source_with_chapters_writes_no_chapter() {
        // ADR 068. Without `-map_chapters -1`, ffmpeg copied the chapters of the source into the
        // output at their times in the source, and the movie header of an MP4 then had a wrong
        // duration. The source has two chapters, from 0 to 4 s and from 4 to 10 s. The encoder
        // exports two pieces of it into MP4 and into Matroska, and the copy of the audio writes
        // one piece through the pipe and into a file with no video.
        //
        // Without the chapter track, ffprobe reads a different `format.duration` of an `.m4a`. The
        // check of an export without video that copies its audio reads that duration and adds the
        // start of the audio stream (ADR 048). So the audio of the source starts after zero, and
        // the copy into the `.m4a` runs that check, through `real_copy_in`, with a positive start.
        let Some((ffmpeg, ffprobe)) = real_tools() else {
            return;
        };
        let directory = TestDirectory::new();
        let chapters = directory.path.join("chapters.txt");
        fs::write(
            &chapters,
            ";FFMETADATA1\n\
             [CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=4000\ntitle=One\n\
             [CHAPTER]\nTIMEBASE=1/1000\nSTART=4000\nEND=10000\ntitle=Two\n",
        )
        .unwrap();
        let source = directory.path.join("chapters.mp4");
        write_fixture(
            &ffmpeg,
            &source,
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=30",
                "-itsoffset",
                "0.1",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000",
                "-f",
                "ffmetadata",
                "-i",
                chapters.to_str().unwrap(),
                "-map",
                "0:v",
                "-map",
                "1:a",
                "-map_chapters",
                "2",
                "-t",
                "10",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
            ],
        );
        assert_eq!(chapter_count(&ffprobe, &source), 2);
        // 0.1 s less the priming of AAC, 1024 samples.
        assert!(audio_start_seconds(&ffprobe, &source) > 0.0);

        let tools = (ffmpeg.clone(), ffprobe.clone());
        for (container, name) in [(Container::Mp4, "out.mp4"), (Container::Mkv, "out.mkv")] {
            let output = directory.path.join(name);
            let mut preset = sample_preset("active");
            preset.container = container;
            let (expected, frames) = real_export_of_pieces(
                &tools,
                &directory,
                &[&source],
                &[(0, 1_000, 2_000), (0, 5_000, 6_500)],
                preset,
                ExportStreams::VideoAndAudio,
                &output,
            );
            assert_eq!((expected, frames), (Some(75), 75), "{name}");
            assert_eq!(chapter_count(&ffprobe, &output), 0, "{name}");
        }

        for (streams, name) in [
            (ExportStreams::VideoAndAudio, "copy.mp4"),
            (ExportStreams::AudioOnly, "copy.m4a"),
        ] {
            let output = directory.path.join(name);
            let (codec, _) = real_copy_in(
                &ffmpeg,
                &ffprobe,
                &directory,
                &source,
                streams,
                &output,
                Container::Mp4,
            );
            // `real_copy_in` runs the export with its check of the output, and a refused check
            // fails it.
            assert_eq!(codec, "aac", "{name}");
            assert_eq!(chapter_count(&ffprobe, &output), 0, "{name}");
        }
        // The check of the `.m4a` added a positive start of its audio.
        let m4a = directory.path.join("copy.m4a");
        assert!(audio_start_seconds(&ffprobe, &m4a) > 0.0);
    }

    /// Prepare the export of `request` and run its command at the debug log level. Return the log.
    fn debug_log_of_export(
        ffmpeg_path: &Path,
        ffprobe: &Path,
        directory: &TestDirectory,
        request: &ExportRequestWire,
    ) -> String {
        let prepared = prepare_export_with(
            PrepareRequest {
                request,
                app_data_directory: &directory.path.join("app"),
                cache_directory: &directory.path.join("cache"),
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &PreparationStageCell::default(),
                // The real option probe of ADR 055, on the real `ffmpeg`.
                graph_file: &probe_graph_file_option,
                front_graph: &probe_front_graphs,
                fault: &has_fault,
            },
            |_| {
                Ok(FfmpegPaths {
                    ffmpeg: ffmpeg_path.to_path_buf(),
                    ffprobe: ffprobe.to_path_buf(),
                    origin: ExecutableOrigin::Path,
                })
            },
            ffmpeg::probe_media_until_canceled,
            ffmpeg::probe_first_audio_packet,
            ffmpeg::probe_audio_sample_rate_at,
            ffmpeg::probe_audio_gaps,
        )
        .unwrap();
        let mut arguments = prepared.arguments.clone();
        let level = arguments.iter().position(|a| a == "-loglevel").unwrap() + 1;
        arguments[level] = "debug".to_owned();
        // The command names its graph file by its name alone, so it runs in the work directory.
        let answer = crate::procutil::command_without_console(ffmpeg_path)
            .args(&arguments)
            .current_dir(prepared.work.path())
            .output()
            .unwrap();
        assert!(answer.status.success());
        String::from_utf8_lossy(&answer.stderr).into_owned()
    }

    #[test]
    fn a_real_export_converts_a_4_2_2_source_with_the_lanczos_scaler() {
        // The `format` of the graph converts 4:2:2 to 4:2:0 with a scaler that ffmpeg inserts by
        // itself. Without the scaler flags of the graph, that scaler is bicubic: ffmpeg 9.0.2 logs
        // `auto_scale_0` with `flags:0x00000004`. The command of the export runs here at the debug
        // log level, and every scaler that ffmpeg inserts must use the flags of the graph.
        let Some((ffmpeg_path, ffprobe)) = real_tools() else {
            return;
        };
        let directory = TestDirectory::new();
        let source = directory.path.join("422.mp4");
        write_fixture(
            &ffmpeg_path,
            &source,
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x240:rate=25",
                "-t",
                "1",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv422p",
            ],
        );
        let probe = ffmpeg::probe_media(&ffprobe, &source).unwrap();
        let end = Rational::new(1, 2)
            .and_then(|seconds| seconds.div(probe.video_time_base))
            .unwrap();
        let request = ExportRequestWire {
            sources: vec![ExportSourceWire {
                id: "source".to_owned(),
                path: source.to_string_lossy().into_owned(),
                expected_revision: None,
                audio_stream: None,
                audio_only: false,
            }],
            pieces: vec![piece("source", 0, end.num())],
            segment_count: 1,
            output_path: directory
                .path
                .join("420.mp4")
                .to_string_lossy()
                .into_owned(),
            preset: sample_preset("active"),
            streams: ExportStreams::VideoOnly,
            audio_mode: ExportAudioMode::Encode,
            new_batch: false,
            adjusted_audio_gain_tenths_db: None,
        };
        let log = debug_log_of_export(&ffmpeg_path, &ffprobe, &directory, &request);
        let scalers: Vec<&str> = log
            .lines()
            .filter(|line| line.contains("auto_scale") && line.contains("flags:"))
            .collect();
        assert!(!scalers.is_empty(), "the conversion inserts a scaler");
        // ffmpeg 9.0.2 writes the flags as a number here: 0x00042200 is `lanczos` (0x200),
        // `full_chroma_int` (0x2000) and `accurate_rnd` (0x40000). Another build can write their
        // names.
        for line in scalers {
            assert!(!line.contains("flags:0x00000004"), "{line}");
            assert!(
                line.contains("flags:0x00042200") || line.contains("lanczos"),
                "{line}"
            );
        }
    }

    #[test]
    fn a_real_export_converts_the_matrix_of_a_source_in_front_of_fps() {
        // The two sources have one pixel format and two matrices, so ffmpeg 7.0 and later convert the
        // pictures of one of them. A converter behind `fps` converts each repeated picture, and all of
        // them wait in the graph: 580 MiB in place of 149 MiB for a gap of 40 s (ADR 100).
        let Some((ffmpeg_path, ffprobe)) = real_tools() else {
            return;
        };
        let directory = TestDirectory::new();
        let paths = ["bt709", "smpte170m"].map(|matrix| {
            let path = directory.path.join(format!("{matrix}.mp4"));
            write_fixture(
                &ffmpeg_path,
                &path,
                &[
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=size=320x240:rate=25:duration=1,format=yuv420p",
                    "-c:v",
                    "libx264",
                    "-preset",
                    "ultrafast",
                    "-colorspace",
                    matrix,
                    "-color_range",
                    "tv",
                    "-video_track_timescale",
                    "90000",
                ],
            );
            path
        });
        let mut request = request_of(
            &[("first", &paths[0]), ("second", &paths[1])],
            &[("first", 0, 45_000), ("second", 0, 45_000)],
        );
        request.streams = ExportStreams::VideoOnly;
        let log = debug_log_of_export(&ffmpeg_path, &ffprobe, &directory, &request);
        let inserted: Vec<&str> = log
            .lines()
            .filter(|line| line.contains("auto-inserting filter 'auto_scale"))
            .collect();
        for line in &inserted {
            // `format` and `fps` follow `setpts` in the chain of a segment.
            assert!(
                line.contains("between the filter 'Parsed_setpts_")
                    || line.contains("and the filter 'Parsed_fps_"),
                "{line}"
            );
        }
        // An older ffmpeg inserts no converter here. A newer one must not log it in other words.
        assert!(!inserted.is_empty() || !log.contains("auto_scale"));
    }

    // -- several sources: the request and the preparation (ADR 053) --------------------------

    /// A request of the sources `sources`, each an id and a path, and the pieces `pieces`, each
    /// a source id and an interval in ticks of 1/90000.
    fn request_of(sources: &[(&str, &Path)], pieces: &[(&str, i64, i64)]) -> ExportRequestWire {
        let output = sources
            .first()
            .map(|(_, path)| path.with_file_name("out.mp4"))
            .unwrap_or_else(|| PathBuf::from("/movies/out.mp4"));
        ExportRequestWire {
            sources: sources
                .iter()
                .map(|(id, path)| ExportSourceWire {
                    id: (*id).to_owned(),
                    path: path.to_string_lossy().into_owned(),
                    expected_revision: None,
                    audio_stream: None,
                    audio_only: false,
                })
                .collect(),
            pieces: pieces
                .iter()
                .map(|(id, from, to)| piece(id, *from, *to))
                .collect(),
            segment_count: 1,
            output_path: output.to_string_lossy().into_owned(),
            preset: sample_preset("active"),
            streams: ExportStreams::VideoAndAudio,
            audio_mode: ExportAudioMode::Encode,
            new_batch: false,
            adjusted_audio_gain_tenths_db: None,
        }
    }

    #[test]
    fn the_request_orders_its_sources_by_their_first_piece() {
        let a = Path::new("/media/a.mp4");
        let b = Path::new("/media/b.mp4");
        let request = request_of(
            &[("a", a), ("b", b)],
            &[("b", 0, 90_000), ("a", 0, 90_000), ("b", 90_000, 180_000)],
        );
        let resolved = resolve_request(request.plan_scope()).unwrap();
        let ids: Vec<&str> = resolved
            .sources
            .iter()
            .map(|source| source.id.as_str())
            .collect();
        assert_eq!(ids, vec!["b", "a"]);
        let sources: Vec<usize> = resolved.pieces.iter().map(|piece| piece.source).collect();
        assert_eq!(sources, vec![0, 1, 0]);
        assert_eq!(resolved.pieces[2].in_pts, Pts::new(90_000));
    }

    #[test]
    fn a_request_whose_sources_do_not_match_its_pieces_is_refused_with_a_code() {
        let a = Path::new("/media/a.mp4");
        let b = Path::new("/media/b.mp4");
        let refused =
            |request: ExportRequestWire| resolve_request(request.plan_scope()).unwrap_err();
        let invalid = |detail: &str| {
            ExportCommandError::with_detail(ExportErrorCode::InvalidSources, detail.to_owned())
        };

        assert_eq!(
            refused(request_of(&[("a", a)], &[])).code,
            ExportErrorCode::NoSegments
        );
        let many: Vec<(&str, i64, i64)> =
            (0..=MAX_EXPORT_PIECES).map(|_| ("a", 0, 90_000)).collect();
        assert_eq!(
            refused(request_of(&[("a", a)], &many)).code,
            ExportErrorCode::TooManySegments
        );
        // The limit of pieces does not depend on the count of sources (ADR 055). The pieces are in
        // source order, so their runs fit.
        let two: Vec<(&str, i64, i64)> = (0..MAX_EXPORT_PIECES)
            .map(|index| {
                let start = i64::try_from(index).unwrap() * 90_000;
                (["a", "b"][index % 2], start, start + 90_000)
            })
            .collect();
        assert!(resolve_request(request_of(&[("a", a), ("b", b)], &two).plan_scope()).is_ok());
        let mut two_too_many = two.clone();
        two_too_many.push(("a", 0, 90_000));
        assert_eq!(
            refused(request_of(&[("a", a), ("b", b)], &two_too_many)).code,
            ExportErrorCode::TooManySegments
        );
        assert_eq!(
            refused(request_of(&[], &[("a", 0, 1)])),
            invalid("no source")
        );
        assert_eq!(
            refused(request_of(&[("", a)], &[("", 0, 1)])),
            invalid("empty source id")
        );
        assert_eq!(
            refused(request_of(&[("a", a), ("a", b)], &[("a", 0, 1)])),
            invalid("duplicate source id: a")
        );
        assert_eq!(
            refused(request_of(&[("a", a)], &[("a", 0, 1), ("c", 0, 1)])),
            invalid("unknown source id: c")
        );
        assert_eq!(
            refused(request_of(&[("a", a), ("b", b)], &[("a", 0, 1)])),
            invalid("unused source id: b")
        );

        // The segment count lies between 1 and the number of pieces.
        let mut request = request_of(&[("a", a)], &[("a", 0, 1), ("a", 1, 2)]);
        for count in [0, 3] {
            request.segment_count = count;
            assert_eq!(
                refused(request.clone()).code,
                ExportErrorCode::InvalidSegmentCount
            );
        }
        request.segment_count = 2;
        assert!(resolve_request(request.plan_scope()).is_ok());

        assert_eq!(
            refused(request_of(&[("a", a)], &[("a", 5, 5)])).code,
            ExportErrorCode::InvalidSegment
        );

        // ADR 055: pieces that need more runs than `MAX_EXPORT_INPUTS` come last, because the
        // count of runs needs valid sources and In points before Out points. More pieces than the
        // limit of inputs, in reverse source order, need one run each.
        let reversed: Vec<(&str, i64, i64)> = (0..=MAX_EXPORT_INPUTS)
            .rev()
            .map(|index| {
                let start = i64::try_from(index).unwrap() * 90_000;
                ("a", start, start + 90_000)
            })
            .collect();
        assert_eq!(
            refused(request_of(&[("a", a)], &reversed)).code,
            ExportErrorCode::PiecesOutOfOrder
        );
        // Each earlier check wins over it.
        let mut with_invalid = reversed.clone();
        with_invalid[3] = ("a", 7, 7);
        assert_eq!(
            refused(request_of(&[("a", a)], &with_invalid)).code,
            ExportErrorCode::InvalidSegment
        );
        let mut count = request_of(&[("a", a)], &reversed);
        count.segment_count = 0;
        assert_eq!(refused(count).code, ExportErrorCode::InvalidSegmentCount);
        let mut unknown = reversed.clone();
        unknown[0] = ("c", 0, 1);
        assert_eq!(
            refused(request_of(&[("a", a)], &unknown)),
            invalid("unknown source id: c")
        );
        let too_many: Vec<(&str, i64, i64)> = (0..=MAX_EXPORT_PIECES)
            .rev()
            .map(|index| {
                let start = i64::try_from(index).unwrap() * 90_000;
                ("a", start, start + 90_000)
            })
            .collect();
        assert_eq!(
            refused(request_of(&[("a", a)], &too_many)).code,
            ExportErrorCode::TooManySegments
        );
    }

    /// The request of `count` sources, each with one piece, at the paths `/media/s<k>.mp4`.
    fn request_of_sources(count: usize) -> ExportRequestWire {
        let ids: Vec<String> = (0..count).map(|index| format!("s{index}")).collect();
        let paths: Vec<PathBuf> = (0..count)
            .map(|index| PathBuf::from(format!("/media/s{index}.mp4")))
            .collect();
        let sources: Vec<(&str, &Path)> = ids
            .iter()
            .zip(&paths)
            .map(|(id, path)| (id.as_str(), path.as_path()))
            .collect();
        let pieces: Vec<(&str, i64, i64)> = ids.iter().map(|id| (id.as_str(), 0, 90_000)).collect();
        request_of(&sources, &pieces)
    }

    #[test]
    fn a_request_of_more_sources_than_inputs_is_refused_in_the_order_of_adr_055() {
        let refused =
            |request: ExportRequestWire| resolve_request(request.plan_scope()).unwrap_err().code;
        // Each source needs one input, so an export uses at most `MAX_EXPORT_INPUTS` sources.
        assert!(resolve_request(request_of_sources(MAX_EXPORT_INPUTS).plan_scope()).is_ok());
        assert_eq!(
            refused(request_of_sources(MAX_EXPORT_INPUTS + 1)),
            ExportErrorCode::TooManySources
        );

        // The order: `tooManySegments` and `invalidSources` come before `tooManySources`.
        let mut many_pieces = request_of_sources(MAX_EXPORT_INPUTS + 1);
        while many_pieces.pieces.len() <= MAX_EXPORT_PIECES {
            many_pieces.pieces.push(piece("s0", 0, 90_000));
        }
        assert_eq!(refused(many_pieces), ExportErrorCode::TooManySegments);
        let mut unknown = request_of_sources(MAX_EXPORT_INPUTS + 1);
        unknown.pieces[5] = piece("c", 0, 90_000);
        assert_eq!(refused(unknown), ExportErrorCode::InvalidSources);
        let mut unused = request_of_sources(MAX_EXPORT_INPUTS + 1);
        unused.pieces.pop();
        unused.sources.push(ExportSourceWire {
            id: "unused".to_owned(),
            path: "/media/unused.mp4".to_owned(),
            expected_revision: None,
            audio_stream: None,
            audio_only: false,
        });
        assert_eq!(refused(unused), ExportErrorCode::InvalidSources);

        // `tooManySources` comes before `invalidSegmentCount`, `invalidSegment` and
        // `piecesOutOfOrder`.
        let mut count = request_of_sources(MAX_EXPORT_INPUTS + 1);
        count.segment_count = 0;
        assert_eq!(refused(count), ExportErrorCode::TooManySources);
        let mut empty = request_of_sources(MAX_EXPORT_INPUTS + 1);
        empty.pieces[3] = piece("s3", 7, 7);
        assert_eq!(refused(empty), ExportErrorCode::TooManySources);
        let mut reversed = request_of_sources(MAX_EXPORT_INPUTS + 1);
        for index in (1..=MAX_EXPORT_INPUTS as i64).rev() {
            reversed
                .pieces
                .push(piece("s0", index * 90_000, (index + 1) * 90_000));
        }
        assert_eq!(refused(reversed), ExportErrorCode::TooManySources);
    }

    #[test]
    fn the_run_reports_the_segment_count_of_the_request_and_not_its_pieces() {
        let a = Path::new("/media/a.mp4");
        let mut request = request_of(&[("a", a)], &[("a", 0, 1), ("a", 1, 2), ("a", 2, 3)]);
        request.segment_count = 2;
        assert_eq!(run_facts(&request).segment_count, 2);
    }

    #[test]
    fn preparation_runs_once_for_each_source_in_the_order_of_its_first_piece() {
        let directory = TestDirectory::new();
        let first = directory.path.join("first.mp4");
        let second = directory.path.join("second.mov");
        fs::write(&first, b"first").unwrap();
        fs::write(&second, b"second media").unwrap();
        let mut request = request_of(
            &[("first", &first), ("second", &second)],
            &[
                ("second", 0, 90_000),
                ("first", 0, 90_000),
                ("second", 90_000, 180_000),
            ],
        );
        request.segment_count = 2;
        let probed: RefCell<Vec<PathBuf>> = RefCell::new(Vec::new());
        let reads: RefCell<Vec<(PathBuf, usize)>> = RefCell::new(Vec::new());
        let mut with_audio = sample_probe();
        with_audio.audio = Some(AudioProbe {
            index: 1,
            codec: Some("aac".to_owned()),
            sample_rate: Some(48_000),
            channels: Some(2),
            start_time: None,
            duration: None,
            tagged_end: None,
            channel_layout: Some("stereo".to_owned()),
            reported_packets: None,
            holds_no_packets: false,
            time_base: None,
        });

        let prepared = prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path,
                cache_directory: &directory.path.join("cache"),
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &PreparationStageCell::default(),
                graph_file: &slash_graph_file,
                front_graph: &no_front_graphs,
                fault: &no_fault,
            },
            |_| {
                Ok(FfmpegPaths {
                    ffmpeg: directory.path.join("ffmpeg"),
                    ffprobe: directory.path.join("ffprobe"),
                    origin: ExecutableOrigin::Path,
                })
            },
            |_, source, _| {
                probed.borrow_mut().push(source.to_path_buf());
                Ok(with_audio.clone())
            },
            first_packet_unread,
            sample_rate_not_read,
            |_, source, read, _| {
                reads
                    .borrow_mut()
                    .push((source.to_path_buf(), read.ranges.len()));
                Ok(AudioFrames::default())
            },
        )
        .unwrap();

        // Each source is probed once, and its gaps are read inside its own pieces only.
        assert_eq!(*probed.borrow(), vec![second.clone(), first.clone()]);
        assert_eq!(
            *reads.borrow(),
            vec![(second.clone(), 2), (first.clone(), 1)]
        );
        let paths: Vec<&Path> = prepared
            .plan
            .sources
            .iter()
            .map(|source| source.path.as_path())
            .collect();
        assert_eq!(paths, vec![second.as_path(), first.as_path()]);
        assert_eq!(prepared.segment_count, 2);
        assert_eq!(start_payload("1-0", &prepared).segment_count, 2);
        assert_eq!(prepared.plan.segments.len(), 3);
    }

    #[test]
    fn preparation_reads_every_source_before_the_flv_input_and_the_gaps_of_any() {
        // ADR 055: the inputs need the time base of every source, and the FLV step of each source
        // needs the inputs. So the revision check, the re-probe and the correction of the audio run
        // for every source first. Then the FLV input runs for every source, and then the read of the
        // gaps. Each pass has the order of the first piece of each source, and the stage names the
        // source.
        let directory = TestDirectory::new();
        let first = directory.path.join("first.mp4");
        let second = directory.path.join("second.mov");
        fs::write(&first, b"first").unwrap();
        fs::write(&second, b"second media").unwrap();
        let mut request = request_of(
            &[("first", &first), ("second", &second)],
            &[
                ("second", 0, 90_000),
                ("first", 0, 90_000),
                ("second", 90_000, 180_000),
            ],
        );
        request.segment_count = 2;
        let stage = PreparationStageCell::default();
        let seen: RefCell<Vec<(&str, PreparationStage, Option<usize>)>> = RefCell::new(Vec::new());
        let note = |step: &'static str| {
            let (current, source) = stage.read();
            seen.borrow_mut().push((step, current, source));
        };

        prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path,
                cache_directory: &directory.path.join("cache"),
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &stage,
                graph_file: &slash_graph_file,
                front_graph: &no_front_graphs,
                fault: &no_fault,
            },
            |_| {
                Ok(FfmpegPaths {
                    ffmpeg: directory.path.join("ffmpeg"),
                    ffprobe: directory.path.join("ffprobe"),
                    origin: ExecutableOrigin::Path,
                })
            },
            |_, _, _| {
                note("probe");
                Ok(sample_probe_with_audio())
            },
            |ffprobe, source, index, cancel| {
                note("packet");
                first_packet_unread(ffprobe, source, index, cancel)
            },
            sample_rate_not_read,
            |_, _, _, _| {
                note("gaps");
                Ok(AudioFrames::default())
            },
        )
        .unwrap();

        assert_eq!(
            seen.into_inner(),
            vec![
                ("probe", PreparationStage::ReProbe, Some(0)),
                ("packet", PreparationStage::AudioReads, Some(0)),
                ("probe", PreparationStage::ReProbe, Some(1)),
                ("packet", PreparationStage::AudioReads, Some(1)),
                ("gaps", PreparationStage::AudioReads, Some(0)),
                ("gaps", PreparationStage::AudioReads, Some(1)),
            ]
        );
        assert_eq!(stage.current(), PreparationStage::Arguments);
    }

    /// The probe of [`write_recording`].
    fn recording_probe() -> MediaProbe {
        MediaProbe {
            format_names: vec!["flv".to_owned()],
            video_time_base: Rational::new(1, 1000).unwrap(),
            ..sample_probe_with_audio()
        }
    }

    /// Write an FLV of 20 s with a keyframe each 2 s, which the reader of ADR 046 can locate and no
    /// decoder reads, as `name` in `directory`.
    fn write_recording(directory: &TestDirectory, name: &str) -> PathBuf {
        let path = directory.path.join(name);
        let recording = crate::flv::test_support::recording(&Default::default());
        fs::write(&path, recording.bytes).unwrap();
        path
    }

    #[test]
    fn the_flv_inputs_of_all_sources_come_before_the_first_read_of_the_gaps() {
        // ADR 097: a search for the slices of an FLV source reports no progress, so it does not run
        // between two reads. Each piece starts at 0 s, so each slice is the first one of its file,
        // which the slice check does not open.
        let directory = TestDirectory::new();
        let first = write_recording(&directory, "first.flv");
        let second = write_recording(&directory, "second.flv");
        let request = request_of(
            &[("first", &first), ("second", &second)],
            &[
                ("second", 0, 2_000),
                ("first", 0, 3_000),
                ("second", 0, 4_000),
            ],
        );
        let stage = PreparationStageCell::default();
        let seen = RefCell::new(Vec::new());

        let prepared = prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path,
                cache_directory: &directory.path.join("cache"),
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &stage,
                graph_file: &slash_graph_file,
                front_graph: &no_front_graphs,
                fault: &no_fault,
            },
            |_| {
                Ok(FfmpegPaths {
                    ffmpeg: directory.path.join("ffmpeg"),
                    ffprobe: directory.path.join("ffprobe"),
                    origin: ExecutableOrigin::Path,
                })
            },
            |_, _, _| Ok(recording_probe()),
            first_packet_unread,
            sample_rate_not_read,
            |_, source, read, _| {
                let (input, work) = read.flv.expect("the source has its FLV input");
                let progress = stage.check_progress().expect("the ranges are known");
                seen.borrow_mut().push((
                    source.to_path_buf(),
                    input.slices[0].head_name.clone(),
                    ["h0.flv", "h1.flv"].map(|head| work.join(head).is_file()),
                    (progress.read_us, progress.total_us),
                    stage.read(),
                ));
                Ok(AudioFrames::default())
            },
        )
        .unwrap();

        let audio_reads = PreparationStage::AudioReads;
        assert_eq!(
            seen.into_inner(),
            [
                (
                    second,
                    "h0.flv".to_owned(),
                    [true, true],
                    (0, 31_000_000),
                    (audio_reads, Some(0)),
                ),
                (
                    first,
                    "h1.flv".to_owned(),
                    [true, true],
                    (16_000_000, 31_000_000),
                    (audio_reads, Some(1)),
                ),
            ]
        );
        let slices = |source: usize| {
            let input = prepared.plan.sources[source].flv_input.as_ref();
            input.map(FlvInput::head_names)
        };
        assert_eq!(slices(0), Some(vec!["h0.flv"; 2]));
        assert_eq!(slices(1), Some(vec!["h1.flv"]));
    }

    /// Prepare `request`, whose FLV sources are recordings with [`recording_probe`], with `ffprobe`
    /// for the checks of the slices and with the audio frames of `frames`.
    #[cfg(unix)]
    fn prepare_recordings(
        directory: &TestDirectory,
        request: &ExportRequestWire,
        ffprobe: &Path,
        probe: &MediaProbe,
        frames: &AudioFrames,
    ) -> PreparedExport {
        prepare_export_with(
            PrepareRequest {
                request,
                app_data_directory: &directory.path,
                cache_directory: &directory.path.join("cache"),
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &PreparationStageCell::default(),
                graph_file: &slash_graph_file,
                front_graph: &no_front_graphs,
                fault: &no_fault,
            },
            |_| {
                Ok(FfmpegPaths {
                    ffmpeg: directory.path.join("ffmpeg"),
                    ffprobe: ffprobe.to_path_buf(),
                    origin: ExecutableOrigin::Path,
                })
            },
            |_, source, _| {
                Ok(match source.extension().and_then(|kind| kind.to_str()) {
                    Some("flv") => probe.clone(),
                    _ => sample_probe_with_audio(),
                })
            },
            first_packet_unread,
            sample_rate_not_read,
            |_, _, _, _| Ok(frames.clone()),
        )
        .unwrap()
    }

    /// The inputs of a command that open a slice.
    #[cfg(unix)]
    fn slices_of(arguments: &[String]) -> Vec<&str> {
        let arguments = arguments.iter().map(String::as_str);
        arguments
            .filter(|argument| argument.starts_with("concat:"))
            .collect()
    }

    #[cfg(unix)]
    #[test]
    fn the_heads_of_all_sources_have_their_own_names_in_each_command() {
        // Two FLV sources with a known change at 10 s, and a source that is not an FLV between
        // them.
        let (bytes, keys) =
            changed_recording(100, &[(5, Place::InFrontOfKey, Config::Audio(MONO_44K))]);
        for first_refused in [false, true] {
            let directory = TestDirectory::new();
            let [a, b, c] = ["a.flv", "b.mp4", "c.flv"].map(|name| directory.path.join(name));
            fs::write(&a, &bytes).unwrap();
            fs::write(&b, b"media").unwrap();
            fs::write(&c, &bytes).unwrap();
            // The slices start at the keyframes 1 and 6. The later one comes first for `c`.
            let request = request_of(
                &[("a", &a), ("b", &b), ("c", &c)],
                &[
                    ("a", 8_000, 9_000),
                    ("b", 0, 90_000),
                    ("c", 17_000, 18_000),
                    ("a", 17_000, 18_000),
                    ("c", 8_000, 9_000),
                ],
            );
            // Both checks of the first slice of `a` fail when `first_refused`.
            let refused = [(1, FakeProbe::NO_PICTURE), (2, FakeProbe::NO_PICTURE)];
            let answers = if first_refused { &refused[..] } else { &[] };
            let ffprobe = FakeProbe::new(&directory.path, answers);
            let prepared = prepare_recordings(
                &directory,
                &request,
                &ffprobe.path,
                &recording_probe(),
                &AudioFrames::default(),
            );
            let slice = |head: &str, key: usize, source: &Path| {
                format!(
                    "concat:{head}|subfile,,start,{},end,{},,:{}",
                    keys[key],
                    bytes.len(),
                    source.display()
                )
            };
            // The numbers behind the three indices go to the further heads in the order of the
            // sources. A source that keeps the input seek takes none.
            let expected = if first_refused {
                vec![slice("h3.flv", 6, &c), slice("h2.flv", 1, &c)]
            } else {
                vec![
                    slice("h0.flv", 1, &a),
                    slice("h4.flv", 6, &c),
                    slice("h3.flv", 6, &a),
                    slice("h2.flv", 1, &c),
                ]
            };
            assert_eq!(slices_of(&prepared.arguments), expected);
            let audio = prepared.audio_arguments.as_deref().unwrap();
            assert_eq!(slices_of(audio), expected);
            for (name, audio) in [("h2.flv", STEREO_48K), ("h3.flv", MONO_44K)] {
                let head = fs::read(prepared.work.file_path(name)).unwrap();
                assert_eq!(head[head.len() - 6..head.len() - 4], audio, "{name}");
            }
        }
    }

    /// Prepare the copy of the audio of the second from `start` of an FLV with the bytes `bytes`
    /// and the probe `probe`, whose audio covers that second.
    #[cfg(unix)]
    fn prepare_copy_of_recording(
        directory: &TestDirectory,
        bytes: &[u8],
        probe: &MediaProbe,
        streams: ExportStreams,
        start: i64,
    ) -> PreparedExport {
        let source = directory.path.join("live.flv");
        fs::write(&source, bytes).unwrap();
        let request = ExportRequestWire {
            audio_mode: ExportAudioMode::Copy,
            streams,
            ..request_of(
                &[("live", &source)],
                &[("live", start * 1_000, (start + 1) * 1_000)],
            )
        };
        let front = vec![ffmpeg::AudioGap {
            from: None,
            to: Rational::new(start * 100 - 1, 100).unwrap(),
        }];
        let frames = AudioFrames {
            gaps: front.clone(),
            fine_gaps: front,
            end: Rational::new(start * 100 + 101, 100),
            longest_frame: Rational::new(1024, 48_000),
            formats: Vec::new(),
        };
        let ffprobe = FakeProbe::new(&directory.path, &[]);
        prepare_recordings(directory, &request, &ffprobe.path, probe, &frames)
    }

    #[cfg(unix)]
    #[test]
    fn a_copy_refuses_a_head_with_another_audio_configuration_than_the_first_one() {
        use crate::ffmpeg::export::copy::CopyRefusal::OtherAudioConfig;
        // Three parts of 48000 Hz, 44100 Hz and 48000 Hz, which change at 6 s and at 12 s. The
        // slice of a piece starts up to 7 s in front of it.
        let parts = [
            (3, Place::InFrontOfKey, Config::Audio(MONO_44K)),
            (6, Place::InFrontOfKey, Config::Audio(STEREO_48K)),
        ];
        // A change of the picture alone, and the audio configuration of the start once more.
        let picture = [
            (3, Place::InFrontOfKey, Config::Video(1)),
            (3, Place::InFrontOfKey, Config::Audio(STEREO_48K)),
        ];
        // MP3 has no configuration.
        let without_config = |bytes: Vec<u8>| {
            let mut bytes = bytes;
            // The header, the tag of the video configuration, and then the tag of the audio.
            let audio = 13 + 11 + 9 + 4;
            assert_eq!(bytes[audio..audio + 4], [8, 0, 0, 4]);
            bytes.drain(audio..audio + 11 + 4 + 4);
            bytes
        };
        let mut mp3 = recording_probe();
        mp3.audio.as_mut().unwrap().codec = Some("mp3".to_owned());
        // A server can write the first audio configuration behind the first video frame, or later.
        let late_audio = |gop: u32, change: &[(u32, Place, Config)]| {
            let first = (gop, Place::BehindKey, Config::Audio(STEREO_48K));
            without_config(changed_recording(100, &[&[first], change].concat()).0)
        };
        for (bytes, probe, start, refusal) in [
            // The piece lies in the third part, and its slice starts in the second one.
            (
                changed_recording(100, &parts).0,
                recording_probe(),
                14,
                Some(OtherAudioConfig),
            ),
            // The slice of the same part starts in the third part.
            (
                changed_recording(100, &parts).0,
                recording_probe(),
                18,
                None,
            ),
            (
                changed_recording(100, &picture).0,
                recording_probe(),
                14,
                None,
            ),
            (without_config(changed_recording(100, &[]).0), mp3, 14, None),
            // The slice lies behind that first configuration, or it is the start of the file.
            (late_audio(0, &[]), recording_probe(), 14, None),
            (late_audio(0, &[]), recording_probe(), 1, None),
            // The slice starts at 2 s, and the first configuration comes behind the keyframe at 4
            // s.
            (late_audio(2, &[]), recording_probe(), 8, None),
            // Another configuration behind the first one, at 6 s.
            (
                late_audio(0, &parts[..1]),
                recording_probe(),
                14,
                Some(OtherAudioConfig),
            ),
        ] {
            for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
                let directory = TestDirectory::new();
                let prepared =
                    prepare_copy_of_recording(&directory, &bytes, &probe, streams, start);
                assert_eq!(
                    prepared.plan.audio_copy_refusal, refusal,
                    "{start} {streams:?}"
                );
                assert_eq!(prepared.plan.copied_audio.is_some(), refusal.is_none());
                // The copy opens the slice of the piece with the head of that slice.
                let input = prepared.plan.sources[0].flv_input.as_ref().unwrap();
                let url = input.url(&input.slices[0], &directory.path.join("live.flv"));
                assert!(url.starts_with("concat:h0.flv|subfile,,start,"), "{url}");
                let audio = prepared.audio_arguments.as_deref();
                assert_eq!(
                    slices_of(audio.unwrap_or(&prepared.arguments)),
                    [url.as_str()]
                );
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_stop_in_the_flv_input_of_any_source_starts_no_read_of_the_gaps() {
        use std::os::unix::fs::PermissionsExt;

        // The pieces of the source `slow` and of each source behind it start a later slice, so the
        // slice check runs ffprobe for them. This ffprobe says that it runs, and then it does not
        // end. So the check of the source `slow` must be the first one.
        for slow in [0, 1] {
            let directory = TestDirectory::new();
            let first = write_recording(&directory, "first.flv");
            let second = write_recording(&directory, "second.flv");
            let ffprobe = directory.path.join("ffprobe");
            let runs = directory.path.join("ffprobe.runs");
            let script = "#!/bin/sh\n: > \"$0.runs\"\nexec /bin/sleep 60\n";
            fs::write(&ffprobe, script).unwrap();
            fs::set_permissions(&ffprobe, fs::Permissions::from_mode(0o755)).unwrap();
            let start = |source: usize| if source >= slow { 12_000 } else { 0 };
            let mut request = request_of(
                &[("first", &first), ("second", &second)],
                &[("first", start(0), 14_000), ("second", start(1), 14_000)],
            );
            // An export with video also runs ffprobe for the pictures of a source.
            request.streams = ExportStreams::AudioOnly;
            let stage = PreparationStageCell::default();
            let cancel = AtomicBool::new(false);
            let reads = RefCell::new(Vec::new());

            let (answer, stopped_in) = std::thread::scope(|scope| {
                let stopper = scope.spawn(|| {
                    let deadline = Instant::now() + Duration::from_secs(20);
                    while !runs.exists() && Instant::now() < deadline {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    let stopped_in = stage.read();
                    cancel.store(true, Ordering::SeqCst);
                    stopped_in
                });
                let answer = prepare_export_with(
                    PrepareRequest {
                        request: &request,
                        app_data_directory: &directory.path,
                        cache_directory: &directory.path.join("cache"),
                        cancel: &cancel,
                        preview_windows: &PreviewWindows::default(),
                        stage: &stage,
                        graph_file: &slash_graph_file,
                        front_graph: &no_front_graphs,
                        fault: &no_fault,
                    },
                    |_| {
                        Ok(FfmpegPaths {
                            ffmpeg: directory.path.join("ffmpeg"),
                            ffprobe: ffprobe.clone(),
                            origin: ExecutableOrigin::Path,
                        })
                    },
                    |_, _, _| Ok(recording_probe()),
                    first_packet_unread,
                    sample_rate_not_read,
                    |_, source, _, _| {
                        reads.borrow_mut().push(source.to_path_buf());
                        Ok(AudioFrames::default())
                    },
                );
                (answer, stopper.join().unwrap())
            });

            assert_eq!(answer.unwrap_err().code, ExportErrorCode::Canceled);
            assert_eq!(stopped_in, (PreparationStage::FlvInput, Some(slow)));
            assert_eq!(reads.into_inner(), [] as [PathBuf; 0]);
            // The ranges come behind the FLV inputs, so the check has no total yet.
            assert_eq!(stage.check_progress(), None);
        }
    }

    #[test]
    fn a_stop_ends_the_preparation_before_the_next_source_of_each_pass() {
        // The Stop comes while one step runs, and that step still gives its answer. The stage shows
        // that no later step started.
        let audio_reads = PreparationStage::AudioReads;
        for (stop_in, reads, stage_at_the_end) in [
            // The last step of the first pass, in front of the second pass.
            ("packet second", 0, (audio_reads, Some(1))),
            // Between two reads of the third pass, and behind the last one.
            ("gaps first", 1, (audio_reads, Some(0))),
            ("gaps second", 2, (audio_reads, Some(1))),
        ] {
            let directory = TestDirectory::new();
            let first = directory.path.join("first.mp4");
            let second = directory.path.join("second.mp4");
            fs::write(&first, b"first").unwrap();
            fs::write(&second, b"second").unwrap();
            let request = request_of(
                &[("first", &first), ("second", &second)],
                &[("first", 0, 90_000), ("second", 0, 90_000)],
            );
            let stage = PreparationStageCell::default();
            let cancel = AtomicBool::new(false);
            let gap_reads = Cell::new(0);
            let step = |name: &str, source: &Path| {
                let source = source.file_stem().unwrap().to_string_lossy();
                if format!("{name} {source}") == stop_in {
                    cancel.store(true, Ordering::SeqCst);
                }
            };

            let error = prepare_export_with(
                PrepareRequest {
                    request: &request,
                    app_data_directory: &directory.path,
                    cache_directory: &directory.path.join("cache"),
                    cancel: &cancel,
                    preview_windows: &PreviewWindows::default(),
                    stage: &stage,
                    graph_file: &slash_graph_file,
                    front_graph: &no_front_graphs,
                    fault: &no_fault,
                },
                |_| {
                    Ok(FfmpegPaths {
                        ffmpeg: directory.path.join("ffmpeg"),
                        ffprobe: directory.path.join("ffprobe"),
                        origin: ExecutableOrigin::Path,
                    })
                },
                |_, _, _| Ok(sample_probe_with_audio()),
                |ffprobe, source, index, cancel| {
                    step("packet", source);
                    first_packet_unread(ffprobe, source, index, cancel)
                },
                sample_rate_not_read,
                |_, source, _, _| {
                    gap_reads.set(gap_reads.get() + 1);
                    step("gaps", source);
                    Ok(AudioFrames::default())
                },
            )
            .unwrap_err();

            assert_eq!(error.code, ExportErrorCode::Canceled, "{stop_in}");
            assert_eq!(gap_reads.get(), reads, "{stop_in}");
            assert_eq!(stage.read(), stage_at_the_end, "{stop_in}");
        }
    }

    #[test]
    fn the_sources_of_a_preparation_share_the_time_of_the_reads_of_the_gaps() {
        let directory = TestDirectory::new();
        let first = directory.path.join("first.mp4");
        let second = directory.path.join("second.mp4");
        fs::write(&first, b"first").unwrap();
        fs::write(&second, b"second").unwrap();
        let request = request_of(
            &[("first", &first), ("second", &second)],
            &[("first", 0, 90_000), ("second", 0, 90_000)],
        );
        let stage = PreparationStageCell::default();
        let limits = RefCell::new(Vec::new());

        prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path,
                cache_directory: &directory.path.join("cache"),
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &stage,
                graph_file: &slash_graph_file,
                front_graph: &no_front_graphs,
                fault: &no_fault,
            },
            |_| {
                Ok(FfmpegPaths {
                    ffmpeg: directory.path.join("ffmpeg"),
                    ffprobe: directory.path.join("ffprobe"),
                    origin: ExecutableOrigin::Path,
                })
            },
            |_, _, _| Ok(sample_probe_with_audio()),
            first_packet_unread,
            sample_rate_not_read,
            |_, _, read, _| {
                limits.borrow_mut().push(read.timeout.as_secs());
                // Stands for a read of 12 hours.
                stage.long_reads().extra = LONG_READ_EXTRA_TIME;
                Ok(AudioFrames::default())
            },
        )
        .unwrap();

        assert_eq!(limits.into_inner(), vec![31, 30]);
    }

    #[test]
    fn the_check_of_the_audio_counts_the_sources_that_the_preparation_reads() {
        let directory = TestDirectory::new();
        let names = ["first", "silent", "failed", "slow"];
        let paths = names.map(|name| directory.path.join(format!("{name}.mp4")));
        for path in &paths {
            fs::write(path, b"media").unwrap();
        }
        let sources: Vec<(&str, &Path)> = names
            .into_iter()
            .zip(paths.iter().map(PathBuf::as_path))
            .collect();
        // The range of each piece starts 17 s in front of it and ends 12 s behind it, and the first
        // range of each source has no start. The first two ranges of the first source join from 0 s
        // to 20 s, and the range from 43 s stays alone.
        let second = 90_000;
        let request = request_of(
            &sources,
            &[
                ("first", 0, 2 * second),
                ("silent", 0, 3 * second),
                ("first", 6 * second, 8 * second),
                ("first", 60 * second, 61 * second),
                ("failed", 0, 4 * second),
                ("slow", second, 2 * second),
            ],
        );
        let stage = PreparationStageCell::default();
        let seen = RefCell::new(Vec::new());
        let note = |step: String| {
            let progress = stage.check_progress();
            seen.borrow_mut().push((
                step,
                progress.map(|progress| (progress.read_us, progress.total_us)),
            ));
        };
        let name_of = |path: &Path| path.file_stem().unwrap().to_string_lossy().into_owned();
        prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path,
                cache_directory: &directory.path.join("cache"),
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &stage,
                graph_file: &slash_graph_file,
                front_graph: &no_front_graphs,
                fault: &no_fault,
            },
            |_| {
                Ok(FfmpegPaths {
                    ffmpeg: directory.path.join("ffmpeg"),
                    ffprobe: directory.path.join("ffprobe"),
                    origin: ExecutableOrigin::Path,
                })
            },
            |_, source, _| {
                note(format!("probe {}", name_of(source)));
                Ok(MediaProbe {
                    audio: (name_of(source) != "silent")
                        .then(|| sample_probe_with_a_missed_audio_start().audio)
                        .flatten(),
                    ..sample_probe_with_a_missed_audio_start()
                })
            },
            first_packet_unread,
            sample_rate_not_read,
            |_, source, read, _| {
                let name = name_of(source);
                note(format!("read {name}"));
                read.check.read_to(1);
                note(format!("1 s of {name}"));
                match name.as_str() {
                    "failed" => Err(ProbeError::ProcessFailed {
                        code: Some(1),
                        stderr: Vec::new(),
                    }),
                    "slow" => Err(ProbeError::TimedOut {
                        timeout: read.timeout,
                        stderr: Vec::new(),
                    }),
                    _ => Ok(AudioFrames::default()),
                }
            },
        )
        .unwrap();
        note("end".to_owned());

        // 20 s and 30 s of the first source, 16 s of the one that fails, and 14 s of the slow one.
        let total = 80_000_000;
        let step = |step: &str, read| (step.to_owned(), Some((read, total)));
        assert_eq!(
            seen.into_inner(),
            [
                ("probe first".to_owned(), None),
                ("probe silent".to_owned(), None),
                ("probe failed".to_owned(), None),
                ("probe slow".to_owned(), None),
                step("read first", 0),
                step("1 s of first", 1_000_000),
                step("read failed", 50_000_000),
                step("1 s of failed", 51_000_000),
                step("read slow", 66_000_000),
                step("1 s of slow", 67_000_000),
                step("end", total),
            ]
        );
    }

    #[test]
    fn a_preparation_that_reads_no_audio_has_no_check() {
        let no_audio = |streams, probe: MediaProbe, pieces: &[(i64, i64)]| {
            let inputs: Vec<Vec<SegmentBoundary>> = pieces
                .iter()
                .map(|&(start, end)| {
                    vec![SegmentBoundary {
                        source: 0,
                        in_pts: Pts::new(start),
                        out_pts: Pts::new(end),
                    }]
                })
                .collect();
            gap_ranges(&probe, &inputs, false, streams).is_none()
        };
        let both = ExportStreams::VideoAndAudio;
        let piece = [(0, 90_000)];
        assert!(!no_audio(both, sample_probe_with_audio(), &piece));
        assert!(no_audio(
            ExportStreams::VideoOnly,
            sample_probe_with_audio(),
            &piece
        ));
        assert!(no_audio(both, sample_probe(), &piece));
        assert!(no_audio(
            both,
            sample_probe_with_an_empty_audio_track_marked(),
            &piece
        ));
        let mut probe = sample_probe_with_audio();
        probe.audio.as_mut().unwrap().sample_rate = None;
        assert!(no_audio(both, probe, &piece));
        assert!(no_audio(both, sample_probe_with_audio(), &[]));
        assert!(no_audio(
            both,
            sample_probe_with_audio(),
            &[(0, 90_000), (5, 5)]
        ));
        assert!(no_audio(
            both,
            sample_probe_with_audio(),
            &vec![(0, 90_000); MAX_EXPORT_PIECES + 1]
        ));
    }

    /// [`sample_probe_with_audio`] with a stream that the preparation found to hold no packets.
    fn sample_probe_with_an_empty_audio_track_marked() -> MediaProbe {
        let mut probe = sample_probe_with_audio();
        probe.audio.as_mut().unwrap().holds_no_packets = true;
        probe
    }

    #[test]
    fn pieces_out_of_order_are_refused_before_ffmpeg_is_discovered() {
        // More pieces than `MAX_EXPORT_INPUTS`, in reverse source order: one run for each piece.
        let directory = TestDirectory::new();
        let source = directory.path.join("source.mp4");
        fs::write(&source, b"media").unwrap();
        let mut request = request_expecting(&source, None);
        request.pieces = (0..=MAX_EXPORT_INPUTS)
            .rev()
            .map(|index| {
                let start = i64::try_from(index).unwrap() * 90_000;
                piece("source", start, start + 90_000)
            })
            .collect();
        let error = prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path,
                cache_directory: &directory.path.join("cache"),
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &PreparationStageCell::default(),
                graph_file: &slash_graph_file,
                front_graph: &no_front_graphs,
                fault: &no_fault,
            },
            |_| -> Result<FfmpegPaths, LocateError> {
                panic!("a refused request discovers no ffmpeg")
            },
            |_, _, _| -> Result<MediaProbe, ProbeError> {
                panic!("a refused request probes nothing")
            },
            first_packet_unread,
            sample_rate_not_read,
            no_audio_gaps,
        )
        .unwrap_err();
        assert_eq!(error.code, ExportErrorCode::PiecesOutOfOrder);
        assert_eq!(error.detail, None);
        // The same pieces in source order read one input.
        request.pieces.reverse();
        assert!(resolve_request(request.plan_scope()).is_ok());
    }

    #[test]
    fn a_revision_mismatch_of_a_later_source_names_that_source() {
        let directory = TestDirectory::new();
        let first = directory.path.join("first.mp4");
        let second = directory.path.join("second.mov");
        fs::write(&first, b"first").unwrap();
        fs::write(&second, b"second media").unwrap();
        let mut request = request_of(
            &[("first", &first), ("second", &second)],
            &[("first", 0, 90_000), ("second", 0, 90_000)],
        );
        request.sources[0].expected_revision = Some(revision_of(&first));
        request.sources[1].expected_revision = Some(ExpectedSourceRevisionWire {
            size: 1,
            mtime: 1_700_000_000,
        });
        let probed = Cell::new(0);

        let error = prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path,
                cache_directory: &directory.path.join("cache"),
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &PreparationStageCell::default(),
                graph_file: &slash_graph_file,
                front_graph: &no_front_graphs,
                fault: &no_fault,
            },
            |_| {
                Ok(FfmpegPaths {
                    ffmpeg: directory.path.join("ffmpeg"),
                    ffprobe: directory.path.join("ffprobe"),
                    origin: ExecutableOrigin::Path,
                })
            },
            |_, _, _| {
                probed.set(probed.get() + 1);
                Ok(sample_probe())
            },
            first_packet_unread,
            sample_rate_not_read,
            no_audio_gaps,
        )
        .unwrap_err();

        assert_eq!(error.code, ExportErrorCode::SourceRevisionMismatch);
        assert_eq!(error.detail.as_deref(), Some("second"));
        // The first source passed its check and was probed; the second was not.
        assert_eq!(probed.get(), 1);
    }

    #[test]
    fn the_time_limit_of_preparation_grows_with_the_number_of_sources() {
        let limits = |sources: usize| PreparationLimits::PRODUCTION.for_sources(sources).timeout;
        assert_eq!(limits(1), PREPARATION_TIMEOUT);
        assert_eq!(limits(0), PREPARATION_TIMEOUT);
        assert_eq!(limits(3), PREPARATION_TIMEOUT * 3);
        assert_eq!(PREPARATION_TIMEOUT, Duration::from_secs(180));
        let limits = PreparationLimits::PRODUCTION.for_sources(4);
        assert_eq!(limits.grace, PREPARATION_CANCEL_GRACE);
        assert_eq!(limits.poll, PREPARATION_POLL);
    }

    // -- the audio stream that the user chose (ADR 070) ------------------------------------------

    /// The full probe of an audio stream that starts at 0 and covers the 10 s of the sample probe.
    fn stream_probe(
        index: u32,
        codec: &str,
        sample_rate: u32,
        channels: u32,
    ) -> crate::ffmpeg::AudioProbe {
        crate::ffmpeg::AudioProbe {
            index,
            codec: Some(codec.to_owned()),
            sample_rate: Some(sample_rate),
            channels: Some(channels),
            channel_layout: None,
            reported_packets: None,
            holds_no_packets: false,
            time_base: None,
            start_time: Some(Rational::new(0, 1).unwrap()),
            duration: Some(Rational::new(10, 1).unwrap()),
            tagged_end: None,
        }
    }

    /// The sample probe with two audio streams: the preferred stream 1, AAC at 48000 Hz in
    /// stereo, and stream 2, AAC at 44100 Hz in mono.
    pub(crate) fn sample_probe_with_two_audio_streams() -> MediaProbe {
        let preferred = stream_probe(1, "aac", 48_000, 2);
        let second = stream_probe(2, "aac", 44_100, 1);
        MediaProbe {
            audio: Some(preferred.clone()),
            audio_stream_probes: vec![preferred, second],
            ..sample_probe()
        }
    }

    /// The override of stream 2 of [`sample_probe_with_two_audio_streams`], with the facts that the
    /// import recorded.
    pub(crate) fn second_stream_override() -> AudioStreamWire {
        AudioStreamWire {
            index: 2,
            codec: Some("aac".to_owned()),
            sample_rate: Some(44_100),
            channels: Some(1),
        }
    }

    /// What the reads of preparation saw: the stream of each read of the first packet, and the
    /// stream and the rate of each read of the gaps.
    #[derive(Default)]
    struct AudioReads {
        first_packets: RefCell<Vec<u32>>,
        gaps: RefCell<Vec<(u32, u32)>>,
    }

    /// One source with an export of 0 s to 1 s, which `adjust` can change, prepared against
    /// `probe` with the reads of the audio recorded in `reads`. The read of the first packet
    /// fails, so the values of the probe stand, unless `no_packet` says that it found none.
    fn prepare_choosing(
        directory: &TestDirectory,
        probe: MediaProbe,
        reads: &AudioReads,
        no_packet: bool,
        adjust: impl FnOnce(&mut ExportRequestWire),
    ) -> Result<PreparedExport, ExportCommandError> {
        let source = directory.path.join("source.mp4");
        fs::write(&source, b"media").unwrap();
        let mut request = ExportRequestWire {
            sources: vec![ExportSourceWire {
                id: "source".to_owned(),
                path: source.to_string_lossy().into_owned(),
                expected_revision: None,
                audio_stream: Some(second_stream_override()),
                audio_only: false,
            }],
            pieces: vec![piece("source", 0, 90_000)],
            segment_count: 1,
            output_path: directory
                .path
                .join("out.mp4")
                .to_string_lossy()
                .into_owned(),
            preset: sample_preset("active"),
            streams: ExportStreams::VideoAndAudio,
            audio_mode: ExportAudioMode::Encode,
            new_batch: false,
            adjusted_audio_gain_tenths_db: None,
        };
        adjust(&mut request);
        prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path,
                cache_directory: &directory.path.join("cache"),
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &PreparationStageCell::default(),
                graph_file: &slash_graph_file,
                front_graph: &no_front_graphs,
                fault: &no_fault,
            },
            |_| {
                Ok(FfmpegPaths {
                    ffmpeg: directory.path.join("ffmpeg"),
                    ffprobe: directory.path.join("ffprobe"),
                    origin: ExecutableOrigin::Path,
                })
            },
            move |_, _, _| Ok(probe.clone()),
            |_: &Path, _: &Path, index: u32, _: &AtomicBool| {
                reads.first_packets.borrow_mut().push(index);
                if no_packet {
                    Ok(None)
                } else {
                    Err(ProbeError::ProcessFailed {
                        code: Some(1),
                        stderr: Vec::new(),
                    })
                }
            },
            sample_rate_not_read,
            |_: &Path, _: &Path, read: &AudioGapRead<'_>, _: &AtomicBool| {
                reads
                    .gaps
                    .borrow_mut()
                    .push((read.stream_index, read.sample_rate));
                Ok(AudioFrames::default())
            },
        )
    }

    #[test]
    fn a_source_carries_an_optional_audio_stream_and_refuses_null_or_a_missing_key() {
        let mut value = request_json(Some(serde_json::json!("videoAndAudio")));
        let absent: ExportRequestWire = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(absent.sources[0].audio_stream, None);

        value["sources"][0]["audioStream"] =
            serde_json::json!({ "index": 2, "codec": "aac", "sampleRate": 44_100, "channels": 1 });
        let present: ExportRequestWire = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(
            present.sources[0].audio_stream,
            Some(second_stream_override())
        );
        // The import can report no codec, no rate and no channel count for a stream.
        value["sources"][0]["audioStream"] =
            serde_json::json!({ "index": 0, "codec": null, "sampleRate": null, "channels": null });
        let unknown: ExportRequestWire = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(
            unknown.sources[0].audio_stream,
            Some(AudioStreamWire {
                index: 0,
                codec: None,
                sample_rate: None,
                channels: None,
            })
        );

        let full =
            serde_json::json!({ "index": 2, "codec": "aac", "sampleRate": 44_100, "channels": 1 });
        let mut refused = vec![
            serde_json::json!(null),
            serde_json::json!(2),
            serde_json::json!({ "index": -1, "codec": "aac", "sampleRate": 44_100, "channels": 1 }),
            serde_json::json!({ "index": 1.5, "codec": "aac", "sampleRate": 44_100, "channels": 1 }),
            serde_json::json!({ "index": 2, "codec": 7, "sampleRate": 44_100, "channels": 1 }),
            serde_json::json!({ "index": 2, "codec": "aac", "sampleRate": "44100", "channels": 1 }),
        ];
        // Each key is required, also the ones that can be null.
        for key in ["index", "codec", "sampleRate", "channels"] {
            let mut without = full.clone();
            without.as_object_mut().unwrap().remove(key);
            refused.push(without);
        }
        let mut extra = full.clone();
        extra["language"] = serde_json::json!("eng");
        refused.push(extra);
        for stream in refused {
            value["sources"][0]["audioStream"] = stream.clone();
            assert!(
                serde_json::from_value::<ExportRequestWire>(value.clone()).is_err(),
                "{stream}"
            );
        }
    }

    #[test]
    fn an_export_with_an_override_reads_the_chosen_stream_at_each_step() {
        let directory = TestDirectory::new();
        let reads = AudioReads::default();
        let prepared = prepare_choosing(
            &directory,
            sample_probe_with_two_audio_streams(),
            &reads,
            false,
            |_| {},
        )
        .unwrap();
        // The first packet and the gaps read stream 2, at its own rate.
        assert_eq!(*reads.first_packets.borrow(), vec![2]);
        assert_eq!(*reads.gaps.borrow(), vec![(2, 44_100)]);
        // The plan maps stream 2 by its absolute index, and cuts it at its own rate.
        let audio = prepared.plan.sources[0].audio.as_ref().unwrap();
        assert_eq!(audio.stream_index, 2);
        assert_eq!(audio.sample_rate, 44_100);
        let graph = audio_graph_of(&prepared);
        assert!(graph.contains("[0:2]aformat=r=44100,"), "{graph}");
        assert!(!graph.contains("[0:1]"), "{graph}");

        // Without an override, every step reads the preferred stream 1, as before.
        let directory = TestDirectory::new();
        let reads = AudioReads::default();
        let prepared = prepare_choosing(
            &directory,
            sample_probe_with_two_audio_streams(),
            &reads,
            false,
            |request| request.sources[0].audio_stream = None,
        )
        .unwrap();
        assert_eq!(*reads.first_packets.borrow(), vec![1]);
        assert_eq!(*reads.gaps.borrow(), vec![(1, 48_000)]);
        assert_eq!(
            prepared.plan.sources[0]
                .audio
                .as_ref()
                .unwrap()
                .stream_index,
            1
        );
    }

    #[test]
    fn the_copy_decision_reads_the_chosen_stream() {
        // The preferred AAC stream passes the codec check and fails later, for want of frames.
        // A chosen Opus stream fails the codec check: the decision read the chosen stream.
        let copy = |request: &mut ExportRequestWire| request.audio_mode = ExportAudioMode::Copy;
        let directory = TestDirectory::new();
        let preferred = prepare_choosing(
            &directory,
            sample_probe_with_two_audio_streams(),
            &AudioReads::default(),
            false,
            |request| {
                copy(request);
                request.sources[0].audio_stream = None;
            },
        )
        .unwrap();
        assert_eq!(
            preferred.plan.audio_copy_refusal,
            Some(crate::ffmpeg::export::copy::CopyRefusal::NoFrames)
        );

        let mut probe = sample_probe_with_two_audio_streams();
        probe.audio_stream_probes[1].codec = Some("opus".to_owned());
        let directory = TestDirectory::new();
        let chosen = prepare_choosing(
            &directory,
            probe,
            &AudioReads::default(),
            false,
            |request| {
                copy(request);
                request.sources[0].audio_stream.as_mut().unwrap().codec = Some("opus".to_owned());
            },
        )
        .unwrap();
        assert_eq!(
            chosen.plan.audio_copy_refusal,
            Some(crate::ffmpeg::export::copy::CopyRefusal::Codec)
        );
        assert_eq!(
            chosen.plan.sources[0].audio.as_ref().unwrap().stream_index,
            2
        );
    }

    #[test]
    fn an_override_that_the_file_does_not_match_is_refused_as_audio_stream_changed() {
        let cases: [(&str, fn(&mut AudioStreamWire)); 4] = [
            ("no audio stream 5", |stream| stream.index = 5),
            ("codec", |stream| stream.codec = Some("opus".to_owned())),
            ("sample rate", |stream| stream.sample_rate = Some(48_000)),
            ("channels", |stream| stream.channels = Some(2)),
        ];
        for (fact, change) in cases {
            for export_anyway in [false, true] {
                let directory = TestDirectory::new();
                let reads = AudioReads::default();
                let error = match prepare_choosing(
                    &directory,
                    sample_probe_with_two_audio_streams(),
                    &reads,
                    false,
                    |request| {
                        change(request.sources[0].audio_stream.as_mut().unwrap());
                        // "Export anyway" sends no revision (ADR 024). Otherwise the revision is
                        // the one of the file, so only the stream can fail.
                        if !export_anyway {
                            request.sources[0].expected_revision =
                                Some(revision_of(Path::new(&request.sources[0].path)));
                        }
                    },
                ) {
                    Err(error) => error,
                    Ok(_) => panic!("{fact}: the stream does not match"),
                };
                assert_eq!(error.code, ExportErrorCode::AudioStreamChanged, "{fact}");
                let detail = error.detail.unwrap();
                assert!(detail.starts_with("source: "), "{detail}");
                assert!(detail.contains(fact), "{fact}: {detail}");
                // No read of the audio ran, and nothing was reserved.
                assert!(reads.first_packets.borrow().is_empty(), "{fact}");
                assert!(reads.gaps.borrow().is_empty(), "{fact}");
                assert_eq!(leftover_reservations(&directory), 0, "{fact}");
            }
        }
    }

    #[test]
    fn a_request_that_writes_no_audio_does_not_check_the_override() {
        let directory = TestDirectory::new();
        let reads = AudioReads::default();
        let prepared = prepare_choosing(
            &directory,
            sample_probe_with_two_audio_streams(),
            &reads,
            false,
            |request| {
                request.streams = ExportStreams::VideoOnly;
                request.sources[0].audio_stream.as_mut().unwrap().index = 9;
            },
        )
        .unwrap();
        assert_eq!(prepared.plan.audio, None);
        assert!(reads.first_packets.borrow().is_empty());
    }

    /// [`sample_probe_with_two_audio_streams`] of a file that ffprobe names FLV.
    pub(crate) fn flv_probe_with_two_audio_streams() -> MediaProbe {
        MediaProbe {
            format_names: vec!["flv".to_owned()],
            format_long_name: Some("FLV (Flash Video)".to_owned()),
            ..sample_probe_with_two_audio_streams()
        }
    }

    #[test]
    fn an_override_of_an_flv_is_refused_as_audio_stream_changed() {
        // ADR 070: an FLV has one audio stream for QuipClip, and holds no override. A file that
        // was replaced by an FLV, also after "Export anyway", is refused before any read of it.
        for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
            for export_anyway in [false, true] {
                let directory = TestDirectory::new();
                let reads = AudioReads::default();
                let error = match prepare_choosing(
                    &directory,
                    flv_probe_with_two_audio_streams(),
                    &reads,
                    false,
                    |request| {
                        request.streams = streams;
                        if !export_anyway {
                            request.sources[0].expected_revision =
                                Some(revision_of(Path::new(&request.sources[0].path)));
                        }
                    },
                ) {
                    Err(error) => error,
                    Ok(_) => panic!("{streams:?}: an FLV holds no override"),
                };
                assert_eq!(
                    error.code,
                    ExportErrorCode::AudioStreamChanged,
                    "{streams:?}"
                );
                let detail = error.detail.unwrap();
                assert!(detail.starts_with("source: "), "{detail}");
                assert!(detail.contains("FLV"), "{detail}");
                assert!(reads.first_packets.borrow().is_empty());
                assert!(reads.gaps.borrow().is_empty());
            }
        }
    }

    #[test]
    fn a_request_of_an_flv_that_writes_no_audio_does_not_check_the_override() {
        // The video of an FLV reads its slices from the file, which this test does not hold, so
        // the preparation fails later, but never on the audio stream.
        let directory = TestDirectory::new();
        let result = prepare_choosing(
            &directory,
            flv_probe_with_two_audio_streams(),
            &AudioReads::default(),
            false,
            |request| request.streams = ExportStreams::VideoOnly,
        );
        if let Err(error) = result {
            assert_ne!(error.code, ExportErrorCode::AudioStreamChanged, "{error:?}");
        }
    }

    #[test]
    fn a_chosen_stream_with_no_packets_is_silence_with_video_and_refused_without() {
        // The chosen stream holds no packets, and the preferred one does. The backend never takes
        // the preferred stream in its place (ADR 070).
        let mut probe = sample_probe_with_two_audio_streams();
        probe.audio_stream_probes[1].tagged_end = Some(Rational::new(0, 1).unwrap());

        let directory = TestDirectory::new();
        let reads = AudioReads::default();
        let error = match prepare_choosing(&directory, probe.clone(), &reads, true, |request| {
            request.streams = ExportStreams::AudioOnly;
        }) {
            Err(error) => error,
            Ok(_) => panic!("the chosen stream holds no audio"),
        };
        assert_eq!(error.code, ExportErrorCode::SourceHasNoAudio);
        assert_eq!(*reads.first_packets.borrow(), vec![2]);

        let directory = TestDirectory::new();
        let reads = AudioReads::default();
        let prepared = prepare_choosing(&directory, probe, &reads, true, |_| {}).unwrap();
        assert_eq!(*reads.first_packets.borrow(), vec![2]);
        let audio = prepared.plan.sources[0].audio.as_ref().unwrap();
        assert_eq!(audio.stream_index, 2);
        assert_eq!(audio.silence_layout.as_deref(), Some("stereo"));
        // No process reads an audio stream of the source: the encoder writes the silence.
        assert!(prepared.audio_arguments.is_none());
        let graph = graph_of(&prepared);
        assert!(
            !graph.contains("[0:1]") && !graph.contains("[0:2]"),
            "{graph}"
        );
    }

    /// Write a file of 3 s of 160x90 video with two audio streams: stream 1, the preferred one,
    /// is silence at 48000 Hz in stereo, and stream 2 is a sine of 1 kHz with its peak at
    /// -20 dBFS, at 22050 Hz in mono (ADR 070).
    pub(crate) fn write_two_audio_streams(ffmpeg: &Path, path: &Path) {
        write_fixture(
            ffmpeg,
            path,
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=160x90:rate=25",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=48000:cl=stereo",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=1000:sample_rate=22050,volume=0.1",
                "-map",
                "0:v",
                "-map",
                "1:a",
                "-map",
                "2:a",
                "-t",
                "3",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "flac",
                "-disposition:a:0",
                "default",
                "-disposition:a:1",
                "0",
            ],
        );
    }

    #[test]
    fn a_real_export_with_an_override_writes_the_chosen_stream() {
        let Some((ffmpeg_path, ffprobe)) = real_tools() else {
            return;
        };
        let directory = TestDirectory::new();
        let source = directory.path.join("two.mkv");
        write_two_audio_streams(&ffmpeg_path, &source);
        let probe = ffmpeg::probe_media(&ffprobe, &source).unwrap();
        assert_eq!(probe.audio.as_ref().unwrap().index, 1);
        let second = probe.audio_streams[1].clone();
        assert_eq!(
            (second.index, second.sample_rate, second.channels),
            (2, Some(22_050), Some(1))
        );
        let tb = probe.video_time_base;
        let at = |millis: i64| Pts::new(millis * tb.den() / (1_000 * tb.num()));
        // The preset keeps the rate and the channels of the source, so the output shows which
        // stream the export read.
        let mut preset = sample_preset("active");
        preset.audio_sample_rate = AudioSampleRateSetting::Source;
        preset.audio_channels = AudioChannels::Source;
        for (stream, expected) in [
            (
                Some(AudioStreamWire {
                    index: second.index,
                    codec: second.codec.clone(),
                    sample_rate: second.sample_rate,
                    channels: second.channels,
                }),
                (Some(22_050), Some(1)),
            ),
            (None, (Some(48_000), Some(2))),
        ] {
            let output = directory.path.join(format!("out-{}.mp4", stream.is_some()));
            let request = ExportRequestWire {
                sources: vec![ExportSourceWire {
                    id: "source".to_owned(),
                    path: source.to_string_lossy().into_owned(),
                    expected_revision: Some(revision_of(&source)),
                    audio_stream: stream,
                    audio_only: false,
                }],
                pieces: vec![ExportPieceWire {
                    source_id: "source".to_owned(),
                    in_pts: at(500),
                    out_pts: at(2_500),
                }],
                segment_count: 1,
                output_path: output.to_string_lossy().into_owned(),
                preset: preset.clone(),
                streams: ExportStreams::VideoAndAudio,
                audio_mode: ExportAudioMode::Encode,
                new_batch: false,
                adjusted_audio_gain_tenths_db: None,
            };
            let prepared = prepare_export_with(
                PrepareRequest {
                    request: &request,
                    app_data_directory: &directory.path.join("app"),
                    cache_directory: &directory.path.join("cache"),
                    cancel: &AtomicBool::new(false),
                    preview_windows: &PreviewWindows::default(),
                    stage: &PreparationStageCell::default(),
                    graph_file: &probe_graph_file_option,
                    front_graph: &probe_front_graphs,
                    fault: &has_fault,
                },
                |_| {
                    Ok(FfmpegPaths {
                        ffmpeg: ffmpeg_path.clone(),
                        ffprobe: ffprobe.clone(),
                        origin: ExecutableOrigin::Path,
                    })
                },
                ffmpeg::probe_media_until_canceled,
                ffmpeg::probe_first_audio_packet,
                ffmpeg::probe_audio_sample_rate_at,
                ffmpeg::probe_audio_gaps,
            )
            .unwrap();
            let registry = Arc::new(ExportRegistry::default());
            let slot = registry.begin("42-7").unwrap();
            run_export_with(
                &slot,
                prepared,
                "42-7",
                |_event| {},
                |request, on_progress| run_export_process(request, on_progress),
                ffmpeg::probe_output_audio,
            )
            .unwrap();
            let streams = read_output_streams(&ffprobe, &output);
            assert_eq!((streams.sample_rate, streams.channels), expected);
        }
    }

    #[test]
    fn a_real_copy_with_an_override_writes_the_packets_and_the_tags_of_the_chosen_stream() {
        // ADR 070 and ADR 048: two AAC streams that the copy can take, which differ in their
        // content, their format and their title. The preferred stream 1 is silence in stereo at
        // 48 kHz with the title "First". Stream 2 is a sine in mono at 44.1 kHz with the title
        // "Second".
        let Some((ffmpeg, ffprobe)) = real_tools() else {
            return;
        };
        let directory = TestDirectory::new();
        let source = directory.path.join("two.mkv");
        write_fixture(
            &ffmpeg,
            &source,
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=160x90:rate=30",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=48000:cl=stereo",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=44100",
                "-map",
                "0:v",
                "-map",
                "1:a",
                "-map",
                "2:a",
                "-t",
                "4",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-g",
                "30",
                "-c:a",
                "aac",
                "-metadata:s:a:0",
                "title=First",
                "-metadata:s:a:1",
                "title=Second",
                "-disposition:a:0",
                "default",
                "-disposition:a:1",
                "0",
            ],
        );
        let probe = ffmpeg::probe_media(&ffprobe, &source).unwrap();
        assert_eq!(probe.audio.as_ref().unwrap().index, 1);
        let second = probe.audio_streams[1].clone();
        assert_eq!(
            (second.index, second.sample_rate, second.channels),
            (2, Some(44_100), Some(1))
        );

        // The packet sizes of the audio stream `selector` of `path`, and its rate, its channels
        // and its title.
        let packets = |path: &Path, selector: &str| -> Vec<u64> {
            let answer = crate::procutil::command_without_console(&ffprobe)
                .args(["-v", "error", "-select_streams", selector])
                .args(["-show_entries", "packet=size", "-of", "csv=p=0"])
                .arg(path)
                .output()
                .unwrap();
            String::from_utf8(answer.stdout)
                .unwrap()
                .lines()
                .filter_map(|line| line.trim().trim_end_matches(',').parse().ok())
                .collect()
        };
        let format = |path: &Path| -> String {
            let answer = crate::procutil::command_without_console(&ffprobe)
                .args(["-v", "error", "-select_streams", "a"])
                .args([
                    "-show_entries",
                    "stream=sample_rate,channels:stream_tags=title",
                    "-of",
                    "default=noprint_wrappers=1",
                ])
                .arg(path)
                .output()
                .unwrap();
            String::from_utf8(answer.stdout).unwrap()
        };
        let contains_run = |whole: &[u64], part: &[u64]| {
            !part.is_empty() && whole.windows(part.len()).any(|window| window == part)
        };
        let first_packets = packets(&source, "a:0");
        let second_packets = packets(&source, "a:1");

        let output = directory.path.join("chosen.mkv");
        let (codec, count) = real_copy_choosing(
            &ffmpeg,
            &ffprobe,
            &directory,
            &source,
            ExportStreams::VideoAndAudio,
            &output,
            Container::Mkv,
            Some(AudioStreamWire {
                index: second.index,
                codec: second.codec.clone(),
                sample_rate: second.sample_rate,
                channels: second.channels,
            }),
        );
        // AAC, where an encode would write AC-3: the export copied the packets.
        assert_eq!(codec, "aac");
        let copied = packets(&output, "a");
        assert_eq!(copied.len(), count);
        // The packets are a run of the packets of stream 2, and not of stream 1.
        assert!(contains_run(&second_packets, &copied), "{copied:?}");
        assert!(!contains_run(&first_packets, &copied), "{copied:?}");
        let written = format(&output);
        assert!(written.contains("sample_rate=44100"), "{written}");
        assert!(written.contains("channels=1"), "{written}");
        assert!(written.contains("TAG:title=Second"), "{written}");

        // Without the override, the copy takes the preferred stream 1, as before.
        let output = directory.path.join("preferred.mkv");
        let (codec, _) = real_copy_in(
            &ffmpeg,
            &ffprobe,
            &directory,
            &source,
            ExportStreams::VideoAndAudio,
            &output,
            Container::Mkv,
        );
        assert_eq!(codec, "aac");
        assert!(contains_run(&first_packets, &packets(&output, "a")));
        let written = format(&output);
        assert!(written.contains("channels=2"), "{written}");
        assert!(written.contains("TAG:title=First"), "{written}");
    }
}
