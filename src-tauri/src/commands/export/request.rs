//! The request of an export: its wire form, and the checks that need nothing but the request.
//!
//! `source_probes` checks what the request says about a file.

use super::ExportCommandError;
use crate::ffmpeg::export::inputs::check_runs;
use crate::ffmpeg::export::{
    ExportAudioMode, ExportErrorCode, ExportStreams, SegmentBoundary, MAX_EXPORT_INPUTS,
    MAX_EXPORT_PIECES,
};
use crate::settings::{self, Preset};
use crate::time::Pts;
use serde::Deserialize;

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
    /// `check_source_revision` states what the comparison cannot see. `None` checks nothing.
    #[serde(default)]
    pub expected_revision: Option<ExpectedSourceRevisionWire>,
    /// The audio stream that the user chose for this source (ADR 070), or `None` when the source
    /// has no override and the export reads its preferred stream. A request that writes audio
    /// takes this stream after its own probe, and refuses with `audioStreamChanged` when the file
    /// has no stream with this index, or when its codec, its sample rate or its channel count
    /// differs (`take_requested_audio_stream`). A request that writes no audio does not check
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
    ///
    /// [`ExportStart::segment_count`]: super::events::ExportStart::segment_count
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
    ///
    /// [`start_export`]: super::start_export
    #[serde(default, deserialize_with = "present_gain")]
    pub adjusted_audio_gain_tenths_db: Option<i32>,
    /// Whether the export must create [`Self::output_path`] and never replace anything there. An
    /// export that no save dialog confirmed sets it. Absent means `false`: the export replaces the
    /// file that the user chose in the dialog.
    ///
    /// Preparation refuses an entry that exists, a symbolic link included, and the publication
    /// refuses one that appeared after that, while the run waited or ran
    /// ([`PendingOutput::reserve_new`]).
    ///
    /// [`PendingOutput::reserve_new`]: crate::ffmpeg::export::PendingOutput::reserve_new
    #[serde(default)]
    pub create_only: bool,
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
    pub(super) fn plan_scope(&self) -> PlanScope<'_> {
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
pub(in crate::commands) struct PlanScope<'a> {
    /// See [`ExportRequestWire::sources`].
    pub(in crate::commands) sources: &'a [ExportSourceWire],
    /// See [`ExportRequestWire::pieces`].
    pub(in crate::commands) pieces: &'a [ExportPieceWire],
    /// See [`ExportRequestWire::segment_count`].
    pub(in crate::commands) segment_count: u32,
    /// See [`ExportRequestWire::preset`].
    pub(in crate::commands) preset: &'a Preset,
    /// See [`ExportRequestWire::streams`].
    pub(in crate::commands) streams: ExportStreams,
    /// See [`ExportRequestWire::audio_mode`].
    pub(in crate::commands) audio_mode: ExportAudioMode,
    /// The gain that replaces the gain of the preset in the plan, or `None` for the gain of the
    /// preset ([`PlanRequest::audio_gain_tenths_db`]). See
    /// [`ExportRequestWire::adjusted_audio_gain_tenths_db`].
    ///
    /// [`PlanRequest::audio_gain_tenths_db`]: crate::ffmpeg::export::PlanRequest::audio_gain_tenths_db
    pub(in crate::commands) adjusted_audio_gain_tenths_db: Option<i32>,
}

/// A request whose sources and pieces [`resolve_request`] checked.
#[derive(Debug)]
pub(super) struct ResolvedRequest<'a> {
    /// The sources of the request, in the order of their first piece.
    pub(super) sources: Vec<&'a ExportSourceWire>,
    /// The pieces, in export order, each naming its source by its index in [`Self::sources`].
    pub(super) pieces: Vec<SegmentBoundary>,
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
///
/// [`build_plan`]: crate::ffmpeg::export::build_plan
pub(super) fn resolve_request(
    scope: PlanScope<'_>,
) -> Result<ResolvedRequest<'_>, ExportCommandError> {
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

/// Check the preset of a request by the rules of the settings document
/// ([`settings::validate_preset`]), and report `invalidPreset` with the reason when it fails.
///
/// The frontend sends a preset of the settings that this backend loaded or saved, and both
/// validate, so this fails only for a fault in the frontend. The reason is a diagnostic for a
/// bug report, so it goes in the detail (ADR 011).
pub(in crate::commands) fn validate_request_preset(
    preset: &Preset,
) -> Result<(), ExportCommandError> {
    settings::validate_preset(preset).map_err(|error| {
        ExportCommandError::with_detail(ExportErrorCode::InvalidPreset, error.to_string())
    })
}

/// The checks that [`start_export`] makes before it changes any state: before it records the run
/// in the journal and before it submits the run to the registry. A request that fails one is
/// refused at once, and holds no slot and no place in the queue.
///
/// [`start_export`]: super::start_export
pub(super) fn check_request_at_once(request: &ExportRequestWire) -> Result<(), ExportCommandError> {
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
pub(super) fn validate_adjusted_audio_gain(
    request: &ExportRequestWire,
) -> Result<(), ExportCommandError> {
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
