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
pub(crate) mod tests;
