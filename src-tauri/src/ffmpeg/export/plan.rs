//! Build a pure [`ExportPlan`] from a source probe, a preset, and the requested segments.
//!
//! [`build_plan`] performs ADR 014's preflight checks and its timestamp arithmetic with no
//! side effect of its own: every filesystem fact it needs travels through the injected
//! `inspect` closure, the same pattern `capabilities::probe_capabilities_with` uses for its
//! injected `run_list`, `run_smoke`, and `emit`. A caller with a real filesystem supplies a
//! closure that calls `std::fs::metadata`; a test supplies a closure backed by a fixed table
//! and never touches disk. [`PathFacts`] is an enum, not three independent booleans,
//! specifically so an existing file with no usable identity cannot be represented; see its
//! doc comment for why that distinction is load-bearing.

use super::copy::{self, CopyQuestion};
use super::graph::least_file_samples;
use super::{
    AudioCut, ExportAudioMode, ExportErrorCode, ExportPlan, ExportStreams, FrontGraph,
    OutputTiming, PictureFit, PlannedAudio, PlannedSegment, PlannedSource, PlannedVideo,
    SourceAudio, SourceFit, VideoFit, AUDIO_CUT_MARGIN_MILLISECONDS, LONG_AUDIO_GAP_MILLISECONDS,
    MAX_AUDIO_CUTS, MAX_EXPORT_PIECES, MAX_HELD_AUDIO_SILENCE_SECONDS,
    MOVED_AUDIO_CUT_MARGIN_SECONDS, SEEK_MARGIN_SECONDS, VIDEO_LEAD_MILLISECONDS,
};
use crate::ffmpeg::audio_formats::{
    has_change, has_misleading_times, has_open_end, has_unknown_rate, sample_formats,
    source_layout, AudioLayout, SourceLayout, Span,
};
use crate::ffmpeg::pictures::PictureRun;
use crate::ffmpeg::probe::{AudioFrames, AudioGap, MediaProbe};
use crate::project::Resolution;
use crate::settings::{
    AudioChannels, AudioSampleRateSetting, FrameRateSetting, Preset, ResolutionSetting,
};
use crate::time::{pts_seconds, Pts, Rational};
use std::path::Path;

/// One requested piece, before [`build_plan`] derives a seek position or audio ticks from it.
///
/// A piece is one interval of one source (ADR 052, ADR 053). This is deliberately narrower than
/// `project::Segment`: a plan request only needs the source and the two PTS values that name the
/// interval, not a segment's id. ADR 002's half-open convention applies here exactly as it does to
/// `project::Segment`: `in_pts` is inclusive, `out_pts` is the PTS of the first excluded
/// presented frame, and a valid boundary has `in_pts < out_pts`. Both PTS values are in the time
/// base of the source that `source` names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SegmentBoundary {
    /// The index of the source of the piece in [`PlanRequest::sources`].
    pub source: usize,
    pub in_pts: Pts,
    pub out_pts: Pts,
}

impl SegmentBoundary {
    /// The In and Out points in seconds, for a source with the video time base `time_base`. `None`
    /// when one of them is not a time.
    pub(super) fn seconds(&self, time_base: Rational) -> Option<Span> {
        Some((
            pts_seconds(self.in_pts, time_base)?,
            pts_seconds(self.out_pts, time_base)?,
        ))
    }
}

/// One source of a plan request, with what the export read of it in preparation.
#[derive(Debug, Clone, Copy)]
pub struct PlanSource<'a> {
    /// The media file. Must be an absolute path.
    pub path: &'a Path,
    /// The source's probe, from a re-probe taken when the export starts (ADR 014's
    /// "Other rules": the renderer re-probes rather than trusting stale project metadata).
    pub probe: &'a MediaProbe,
    /// What the export read about the frames of the audio stream of [`MediaProbe::audio`] near the
    /// pieces of this source, from `ffmpeg::probe::probe_audio_gaps`. Empty when the export read
    /// none, or the read failed. The gaps, the end and the longest frame count only the frames
    /// inside the pieces and [`SEEK_MARGIN_SECONDS`] in front of each.
    ///
    /// The fill of a chain holds the silence of each gap of [`AudioFrames::gaps`] in memory, so the
    /// plan cuts long ones. It bounds the sum of the longest one that it leaves in each piece
    /// (check 15). The layout of the source in the plan comes from [`AudioFrames::formats`]
    /// ([`layouts_of_sources`]), and so do its graphs in front ([`needs_front_graphs`]). The
    /// decision on a copy of the audio reads the formats and the other fields (step 13a).
    pub audio_frames: &'a AudioFrames,
    /// True when the export opens a piece of this source as an FLV slice whose head holds another
    /// audio configuration than the first one in the file
    /// (`flv_input::InputSlice::other_audio_config`). Such a piece does not copy its audio (step
    /// 13a). False for a source without an FLV input.
    pub other_audio_config: bool,
    /// The parts of this source with their picture formats, in the order of time, when the pictures
    /// change near its pieces, from `commands::export::read_pictures` (ADR 101). Empty for each other
    /// source, whose pictures all have the format of the probe.
    pub pictures: &'a [PictureRun],
}

/// The plain data [`build_plan`] needs to plan one export.
///
/// `segments` carries request order, and [`ExportPlan::segments`] preserves that order
/// exactly: ADR 014's "The command" section concatenates the rendered pieces in project
/// array order, so this function must never reorder or deduplicate them. Concat order need
/// not match source-PTS order; see [`ExportPlan::input_seek_seconds`] for a case
/// where that distinction matters.
pub struct PlanRequest<'a> {
    /// The sources of the pieces, in the order of their first piece. Every source has a piece.
    pub sources: &'a [PlanSource<'a>],
    /// The final output location. Must also be an absolute path. `None` for a request that
    /// writes no file, such as the measurement of the audio of an export (ADR 061): the plan
    /// then skips the checks of the output path (checks 7 to 11 of [`build_plan`]). No encoder of
    /// the preset reads the audio of such a request, so the rule for [`NARROW_ENCODER`] does not
    /// hold for it.
    pub destination: Option<&'a Path>,
    /// The requested pieces, in concat order.
    pub segments: &'a [SegmentBoundary],
    /// The export preset selecting the container, the encoders, the quality, and the two
    /// output settings.
    pub preset: &'a Preset,
    /// Which streams of the sources the export writes, as the user chose them. This decides
    /// which parts of [`ExportPlan`] exist; see [`ExportStreams`].
    pub streams: ExportStreams,
    /// Whether the request asks to copy the audio rather than encode it (ADR 048, step 13a).
    pub audio_mode: ExportAudioMode,
    /// The gain in tenths of a decibel that replaces the gain of the preset in
    /// [`PlannedAudio::gain_tenths_db`], or `None` for the gain of the preset (ADR 054). An
    /// export carries the gain that the user adjusted in the setup step (ADR 061). The
    /// measurement of ADR 061 asks for 0. The caller checks the range: this function writes the
    /// value as it is.
    pub audio_gain_tenths_db: Option<i32>,
}

/// An opaque, comparable identity for one file on disk, used only to detect that two
/// different path strings name the same underlying file.
///
/// A real `inspect` implementation packs a platform file identity into this value -- for
/// example a device and inode number on a Unix filesystem, or a file index obtained from
/// `GetFileInformationByHandle` on Windows -- so that a symlink, a hard link, or a
/// case-insensitive filesystem cannot defeat the "destination equals source" check by
/// spelling the same file two different ways. This type carries no meaning of its own
/// beyond equality: [`build_plan`] never inspects the wrapped value, only compares two of
/// them. [`PathFacts::File`] requires one of these for every existing file precisely so
/// that obligation cannot be skipped; see that type's doc comment for why.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PathIdentity(u128);

impl PathIdentity {
    /// Wrap a platform-specific file identity, already packed into a `u128` by the caller.
    #[must_use]
    pub const fn new(value: u128) -> Self {
        Self(value)
    }
}

/// What the filesystem reports about one path, injected into [`build_plan`] through
/// `inspect` so the function itself never touches disk.
///
/// This is an enum, not three independent booleans, on purpose. [`PathFacts::File`] always
/// carries a [`PathIdentity`], so "this path exists and is a regular file, but there is no
/// usable identity for it" is not a value this type can hold at all. The struct this
/// replaced *could* hold that combination (`exists: true, is_file: true, identity: None`),
/// and so could a real, existing destination file on a filesystem where identity lookup is
/// expensive or was simply skipped -- and that value compared equal, under "no identity,"
/// to a destination that does not exist yet. `build_plan`'s same-file check could then not
/// tell "different file" from "I could not tell," and treated both as safe to write to.
///
/// Concretely: a Windows `inspect` built on `std::fs::metadata` alone cannot produce a file
/// index -- that needs `GetFileInformationByHandle` on an open handle -- so a naive
/// implementation reports `identity: None` for a real, existing destination file. If that
/// destination is actually the source under a different name (a hard link, or a
/// case-insensitive-volume collision such as `SOURCE.mp4` beside `source.mp4` on NTFS or
/// APFS), the plan would still pass, and the renderer would rename its temporary output
/// over the user's own source: unrecoverable data loss with no error reported. Moving the
/// obligation into the type means the *caller* -- the only layer that can open a handle --
/// must produce a real identity for every path it reports as a file, or the code does not
/// compile.
///
/// **Symlinks.** This contract does not by itself say whether `inspect` follows a symlink
/// (`std::fs::metadata`) or reports the link itself (`std::fs::symlink_metadata`); that
/// choice belongs to the concrete `inspect`, which is [`super::fsinspect::inspect_path`]. It
/// is not a free choice,
/// though: `inspect` must follow symlinks when it computes identity, exactly as
/// `std::fs::metadata` does, or a symlinked destination that targets the source reports the
/// link's own identity instead of the source's, and the same-file check can be defeated the
/// same way a missing identity defeated it above. `commands::media::import_media` already
/// canonicalizes the imported source path (`fs::canonicalize` inside `validate_media`)
/// before it reaches any later pipeline, so a symlink at the *source* position is already
/// resolved by the time an export plans; a symlinked *destination* -- freshly chosen by the
/// user on each export -- is the case this contract still has to cover.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathFacts {
    /// The path does not exist.
    Absent,
    /// The path exists and is a regular file, with this identity.
    ///
    /// `read_only` is the attribute [`crate::fsutil::replace_file_within`] refuses a
    /// destination on (ADR 015): on Unix, no write bit set for anybody; on Windows, the
    /// read-only attribute. It is read from the path's own final component, never from a
    /// symlink's target, because the rename that publishes the export never resolves that
    /// component either -- so a symlinked destination reports the link's attribute and is
    /// replaced, exactly as `replace_file_within` replaces it. An attribute that could not be
    /// read is `false`: `replace_file_within` treats an unreadable attribute as no confirmed
    /// refusal on both platforms, and this preflight must not refuse a file that the
    /// publication would accept. [`build_plan`] reads this only in the destination position; a
    /// read-only source is an ordinary source, since the renderer only reads it.
    File {
        identity: PathIdentity,
        read_only: bool,
    },
    /// The path exists and is a directory.
    Directory,
    /// The path exists but is neither a regular file nor a directory (for example, a
    /// device node or a named pipe on a Unix filesystem).
    Other,
}

/// Build a fully resolved [`ExportPlan`], or the first preflight or computation failure.
///
/// # Preflight
///
/// Checks run in this order; the first failure wins:
///
/// 1. `segments` is empty -- [`ExportErrorCode::NoSegments`].
/// 2. `segments` holds more than [`MAX_EXPORT_PIECES`] pieces --
///    [`ExportErrorCode::TooManySegments`].
/// 3. `sources` is empty, a piece names a source index out of range, or a source has no piece --
///    [`ExportErrorCode::InvalidSources`]. Then `sources` holds more than
///    [`super::inputs::MAX_EXPORT_INPUTS`] sources -- [`ExportErrorCode::TooManySources`]. Then
///    any segment has `in_pts >= out_pts` -- [`ExportErrorCode::InvalidSegment`]. Then the pieces
///    need more runs in source order than [`super::inputs::MAX_EXPORT_INPUTS`] --
///    [`ExportErrorCode::PiecesOutOfOrder`] ([`super::inputs::check_runs`], ADR 055). This is the
///    order of `commands::export`, which refuses such a request before the plan; these checks
///    hold the precondition for any other caller.
/// 4. A source path is empty, contains a NUL byte, or is not absolute --
///    [`ExportErrorCode::SourcePathInvalid`]. Checks 4 to 6 run for each source in turn.
/// 5. A source does not exist -- [`ExportErrorCode::SourceNotFound`].
/// 6. A source is not a regular file -- [`ExportErrorCode::SourceNotFile`].
/// 7. `destination` is empty, contains a NUL byte, has no file name, has no parent, or is
///    not absolute -- [`ExportErrorCode::OutputPathInvalid`].
/// 8. `destination`'s parent is missing or is not a directory --
///    [`ExportErrorCode::OutputDirectoryMissing`].
/// 9. `destination` exists but is a directory, or is neither a regular file nor a directory
///    -- [`ExportErrorCode::OutputPathInvalid`].
/// 10. `destination` and a source name the same file --
///     [`ExportErrorCode::OutputEqualsSource`].
/// 11. `destination` exists as a regular file the user protected against writing --
///     [`ExportErrorCode::OutputReadOnly`].
///
///     Checks 7 to 11 run only when the request has a destination. A request with no
///     destination ([`PlanRequest::destination`] is `None`) writes no file, and every other
///     check runs for it as for an export.
/// 12. The export writes video ([`ExportStreams::writes_video`]), and the preset's frame rate
///     is [`FrameRateSetting::Source`] but no source has a valid `avg_frame_rate` or
///     `r_frame_rate`, or the resolved rate is not strictly positive --
///     [`ExportErrorCode::SourceFrameRateUnknown`]. `source` is the highest nominal rate among
///     the sources (ADR 053), and a source with no rate does not take part. An audio-only export
///     times no frames, so it skips this check.
/// 13. The export is [`ExportStreams::AudioOnly`], and no source has an audio stream that holds
///     packets ([`AudioProbe::holds_no_packets`]) -- [`ExportErrorCode::SourceHasNoAudio`]. This
///     check opens the audio step, because it is the one question about the audio that comes
///     before its sample rate: a stream that is absent has no rate to ask about. An export of
///     only the audio of empty streams would write a file of silence and nothing else.
///
///     Step 13a is no check: a request with [`ExportAudioMode::Copy`] asks [`copy::decide`]
///     whether the plan copies the audio (ADR 048), with the probe of the source of the first
///     piece; it refuses any request of more than one piece (ADR 053). When it copies, the plan
///     carries [`ExportPlan::copied_audio`] and no [`ExportPlan::audio`], so checks 14 and 15,
///     which are about the decode of the stream, do not run. When it does not, the plan carries
///     the reason in [`ExportPlan::audio_copy_refusal`], and every later step runs as for an
///     encode.
/// 14. The export writes audio ([`ExportStreams::writes_audio`]), and a source reports an
///     audio stream whose sample rate is absent, not positive, or larger than `u32` --
///     [`ExportErrorCode::SourceAudioRateUnknown`]. A video-only export never reads the
///     audio stream, so it skips this check.
/// 15. The export writes audio, and the longest long gaps with no cut of the pieces, one for each
///     piece, add up to more than [`MAX_HELD_AUDIO_SILENCE_SECONDS`], also after [`MAX_AUDIO_CUTS`]
///     cuts of the longest gaps -- [`ExportErrorCode::AudioGapTooLong`]. The plan first cuts each
///     long gap that starts at an In point, and those cuts are not among the [`MAX_AUDIO_CUTS`]
///     ([`PlannedSegment::audio_cuts`], `cut_long_gaps`, ADR 096). The gaps come from
///     [`PlanSource::audio_frames`], or from the probed start of the stream when that read found no
///     frame (`long_gaps`). The check runs once every piece is planned, because the longest gap can
///     be in any piece. A stream that holds no packets, or a source without a stream, bounds
///     nothing: its chains generate their silence frame by frame.
///
/// `destination` must be absolute for the same reason `source` must: a CWD-relative path
/// would carry an ambiguous location into a pipeline that spawns a child process and later
/// renames a file, and `fsutil::parent_directory` already treats an empty parent as
/// deliberately unusable rather than "the current directory."
///
/// This function deliberately does not validate a segment boundary against
/// `probe.video_duration_ticks` or `probe.video_start_pts`. ADR 002 states that duration
/// metadata describes the reported source extent and "is not an edit boundary"; treating it
/// as one here would let unreliable container metadata reject a boundary the user actually
/// selected against real decoded frames.
///
/// # Computation
///
/// For each segment, in order: the exact duration in seconds, the input seek position (ADR
/// 014's "The seek", clamped at zero and reported as `None` when clamped), and the audio
/// tick boundary when [`ExportPlan::audio`] is `Some`. `total_duration` is the exact
/// rational sum of every segment's duration, and [`PlannedVideo::expected_frames`] rounds
/// each segment's frame count individually before summing -- never the reverse, since
/// rounding the total instead can produce a different, and wrong, expected count. When every
/// segment rounds to zero frames, the first one gets one frame (ADR 100).
/// [`PlannedAudio::expected_duration`] is `total_duration`: the graph writes the audio of every
/// segment at its whole length, whatever part of it the source audio stream reaches
/// (`graph::audio_end_pad`). An export without video can be longer than that, because its file has a
/// least length (`graph::least_file_samples`).
///
/// Each piece is timed with the probe of its own source: its video time base, its container
/// start, its stream indices and its audio sample rate. No step compares a PTS of one source with
/// a PTS of another (ADR 002, ADR 053).
///
/// The plan carries [`ExportPlan::video`] exactly when the export writes video, with the canvas
/// and the fit steps of ADR 053 (`video_geometry`). It carries [`ExportPlan::audio`] exactly when
/// the export writes audio, a source reports an audio stream, and the plan does not copy it (step
/// 13a). Check 13 makes the rules leave no plan that writes nothing: the one choice without video
/// is refused when there is no audio to write, and otherwise its plan encodes or copies the audio.
/// A source whose stream holds no packets carries [`SourceAudio::silence_layout`], and the chains
/// of its pieces generate silence instead of reading the stream. A piece of a source without an
/// audio stream generates silence at the output rate and layout.
///
/// With one source, every rule of ADR 053 gives the value of the plan before it, except for an
/// explicit preset size, which now fits the picture with black bars instead of stretching it.
///
/// [`ExportStreams::VideoAndAudio`] with [`ExportAudioMode::Encode`] plans exactly what every
/// export planned before the two choices existed, so such a request renders the same command as
/// before, byte for byte.
///
/// No step here uses floating point. Every quantity is either an integer or a [`Rational`],
/// per ADR 002.
pub fn build_plan(
    request: &PlanRequest<'_>,
    inspect: impl Fn(&Path) -> PathFacts,
) -> Result<ExportPlan, ExportErrorCode> {
    let segments = request.segments;
    if segments.is_empty() {
        return Err(ExportErrorCode::NoSegments);
    }
    if segments.len() > MAX_EXPORT_PIECES {
        return Err(ExportErrorCode::TooManySegments);
    }
    let sources = request.sources;
    if sources.is_empty()
        || segments
            .iter()
            .any(|segment| segment.source >= sources.len())
        || (0..sources.len()).any(|index| !segments.iter().any(|segment| segment.source == index))
    {
        return Err(ExportErrorCode::InvalidSources);
    }
    if sources.len() > super::inputs::MAX_EXPORT_INPUTS {
        return Err(ExportErrorCode::TooManySources);
    }
    if segments
        .iter()
        .any(|segment| segment.in_pts >= segment.out_pts)
    {
        return Err(ExportErrorCode::InvalidSegment);
    }
    super::inputs::check_runs(segments)?;

    let mut source_identities = Vec::with_capacity(sources.len());
    for source in sources {
        if !source_path_is_valid(source.path) {
            return Err(ExportErrorCode::SourcePathInvalid);
        }
        match inspect(source.path) {
            PathFacts::Absent => return Err(ExportErrorCode::SourceNotFound),
            PathFacts::Directory | PathFacts::Other => return Err(ExportErrorCode::SourceNotFile),
            PathFacts::File { identity, .. } => source_identities.push(identity),
        }
    }

    // Checks 7 to 11 are about the output file. A request with no destination, such as the
    // measurement of ADR 061, writes no file, so it skips them.
    if let Some(destination) = request.destination {
        let source_paths: Vec<&Path> = sources.iter().map(|source| source.path).collect();
        check_destination(destination, &source_paths, &source_identities, &inspect)?;
    }

    let preset = request.preset;
    let streams = request.streams;
    // Only an export that writes video times frames. An audio-only export reads neither rate,
    // so a source whose frame rate is unknown can still export its audio.
    let output_frame_rate = if streams.writes_video() {
        let rate = match preset.frame_rate {
            FrameRateSetting::Rate(rate) => rate,
            FrameRateSetting::Source => {
                highest_nominal_rate(sources).ok_or(ExportErrorCode::SourceFrameRateUnknown)?
            }
        };
        // A non-positive frame rate cannot time anything (the graph builder would have to emit
        // `fps=0` or worse). `settings::validate_settings` already rejects a non-positive rate
        // for a saved preset, and `probe::normalize` already filters the probe's own rates to
        // strictly positive ones, but `PlanRequest` accepts any `&Preset` and any `&MediaProbe`,
        // so this function re-checks cheaply here rather than trusting either precondition
        // silently. There is no dedicated "invalid frame rate" code, so this reuses
        // `SourceFrameRateUnknown`: whichever path produced the value, the renderer still has no
        // usable rate to time the output with.
        if rate.num() <= 0 {
            return Err(ExportErrorCode::SourceFrameRateUnknown);
        }
        Some(rate)
    } else {
        None
    };

    let zero = zero_rational();
    // An audio-only export of sources with no audio would write nothing at all, so it is
    // refused here, before the rate question below can be asked of a stream that is absent. A
    // stream that holds no packets is no audio either: the export would be silence alone.
    if streams == ExportStreams::AudioOnly
        && sources.iter().all(|source| {
            source
                .probe
                .audio
                .as_ref()
                .is_none_or(|audio| audio.holds_no_packets)
        })
    {
        return Err(ExportErrorCode::SourceHasNoAudio);
    }
    // Step 13a: a request that asks to copy the audio gets a copy when `copy::decide` agrees, and
    // an encode otherwise, with the reason for the log. A copy plans no `PlannedAudio`, so the
    // checks below that read the audio stream, the rate and the silence of the fills, are those of
    // an encode only (ADR 048). `copy::decide` refuses more than one piece, so the source of the
    // first piece is the source of the one piece it can copy (ADR 053).
    let first_source = &sources[segments[0].source];
    let copy = match request.audio_mode {
        ExportAudioMode::Encode => None,
        ExportAudioMode::Copy => Some(copy::decide(&CopyQuestion {
            probe: first_source.probe,
            streams,
            container: preset.container,
            segments,
            frames: first_source.audio_frames,
            other_audio_config: first_source.other_audio_config,
        })),
    };
    let audio_copy_refusal = copy
        .as_ref()
        .and_then(|answer| answer.as_ref().err().copied());
    let copied_audio = copy.and_then(Result::ok);
    // An audio stream with no usable sample rate is refused, not dropped. ADR 014 cuts audio
    // at integer ticks of `1 / sample_rate` and forbids the microsecond `atrim` fallback, so
    // there is no exact way to cut this track. Planning it away instead would set `concat=a=0`
    // and emit neither `-map "[a]"` nor `-c:a`, and the export would then exit zero with a
    // video-only file for a source whose audio the preview played -- the same silent failure
    // ADR 014 rules out for the short stream specifier one paragraph earlier.
    //
    // A video-only export is the one exception, and it is not the silent failure: the user
    // asked for a file without sound, so the audio stream is never read and its rate is never
    // needed.
    //
    // The output format is resolved here too, so the graph renders numbers and never reads the
    // preset (`plan_audio`). The rate range and the bitrate range are not re-checked here:
    // `settings::validate_settings` bounds both, and `commands::export` plans only from the
    // preset of a request that `start_export` checked with `settings::validate_preset`, which
    // applies the same rules.
    let writes_audio = streams.writes_audio()
        && copied_audio.is_none()
        && sources.iter().any(|source| source.probe.audio.is_some());
    let (audio, source_audio) = if writes_audio {
        let (mut audio, source_audio) = plan_audio(request)?;
        // ADR 061: the gain of the request replaces the gain of the preset.
        if let Some(gain) = request.audio_gain_tenths_db {
            audio.gain_tenths_db = gain;
        }
        (Some(audio), source_audio)
    } else {
        (None, vec![None; sources.len()])
    };
    // The long gaps of the audio of all pieces, in piece order. The cuts and the bound read them
    // once every piece is planned.
    let mut gaps: Vec<LongGap> = Vec::new();

    let mut planned_segments = Vec::with_capacity(segments.len());
    let mut total_duration = zero;
    let mut total_frames: u64 = 0;

    for segment in segments {
        let source = &sources[segment.source];
        let probe = source.probe;
        // Every value of a piece comes from the probe of its own source (ADR 053).
        let video_time_base = probe.video_time_base;
        let format_start_time = probe.format_start_time.unwrap_or(zero);
        // Every `Option`-returning step below can fail for more reasons than one segment's
        // own PTS values overflowing. `probe.video_time_base` is not re-validated here: a
        // `MediaProbe` built outside `probe::normalize` (a test, or a future caller) could
        // carry a non-positive time base, and `pts_seconds` returns `None` for that. An
        // extreme `format_start_time` could also overflow the subtraction below on its own,
        // independent of any single segment. There is no dedicated overflow code in
        // `ExportErrorCode`, and that is deliberate: a sweep of realistic time bases, start
        // times, frame rates, and sample rates out to 30 days of media found no overflow
        // anywhere in this function. `InvalidSegment` is reported here only as a
        // last-resort fallback for an input this function cannot make sense of; its
        // closest existing meaning, "this segment's numbers cannot be used to render," fits
        // an unrepresentable timestamp too.
        let in_seconds =
            pts_seconds(segment.in_pts, video_time_base).ok_or(ExportErrorCode::InvalidSegment)?;
        let out_seconds =
            pts_seconds(segment.out_pts, video_time_base).ok_or(ExportErrorCode::InvalidSegment)?;
        let duration = out_seconds
            .sub(in_seconds)
            .ok_or(ExportErrorCode::InvalidSegment)?;

        let seek_seconds = input_seek_seconds(in_seconds, format_start_time)
            .ok_or(ExportErrorCode::InvalidSegment)?;

        let (audio_in_tick, audio_out_tick) = match (&audio, &source_audio[segment.source]) {
            (Some(_), Some(stream)) => {
                let in_tick = audio_tick(segment.in_pts, video_time_base, stream.sample_rate)
                    .ok_or(ExportErrorCode::InvalidSegment)?;
                let out_tick = audio_tick(segment.out_pts, video_time_base, stream.sample_rate)
                    .ok_or(ExportErrorCode::InvalidSegment)?;
                // A stream that holds no packets is read by no chain, so no fill waits for it.
                if stream.reads_stream() {
                    let piece = PieceAudio {
                        piece: planned_segments.len(),
                        seconds: (in_seconds, out_seconds),
                        ticks: (in_tick, out_tick),
                        sample_rate: stream.sample_rate,
                        times_move: stream.drops_calculated_times,
                    };
                    let start = probe.audio.as_ref().and_then(|audio| audio.start_time);
                    gaps.extend(
                        long_gaps(piece, source.audio_frames, start)
                            .ok_or(ExportErrorCode::InvalidSegment)?,
                    );
                }
                (Some(in_tick), Some(out_tick))
            }
            // A source without an audio stream reads nothing, and its silence is generated at the
            // output rate. Its length is the duration of the piece at that rate, rounded half away
            // from zero (ADR 002), and the ticks run from 0 to it (ADR 053).
            (Some(planned), None) => {
                let rate = Rational::new(i64::from(planned.output_sample_rate), 1)
                    .ok_or(ExportErrorCode::InvalidSegment)?;
                let length = duration
                    .mul(rate)
                    .and_then(round_rational_to_i128)
                    .and_then(|value| i64::try_from(value).ok())
                    .ok_or(ExportErrorCode::InvalidSegment)?;
                (Some(0), Some(length))
            }
            // `ExportPlan::audio` is `None`: no source has an audio stream, the export is video
            // only, or the plan copies the audio. Both ticks stay `None` too, distinct from an
            // overflow above, which is reported as an error rather than silently `None`.
            (None, _) => (None, None),
        };

        let (frames, rounds_end_up) = match output_frame_rate {
            Some(rate) => {
                let segment_frames = rounded_frames(duration, rate)
                    .and_then(|value| u64::try_from(value).ok())
                    .ok_or(ExportErrorCode::InvalidSegment)?;
                total_frames = total_frames
                    .checked_add(segment_frames)
                    .ok_or(ExportErrorCode::InvalidSegment)?;
                // In milliseconds, ffmpeg can end the last picture one tick earlier (ADR 100).
                let loses_one = Rational::new(1, 1_000) == Some(video_time_base)
                    && duration
                        .sub(video_time_base)
                        .and_then(|shorter| rounded_frames(shorter, rate))
                        .ok_or(ExportErrorCode::InvalidSegment)?
                        < i128::from(segment_frames);
                (Some(segment_frames), segment_frames == 1 || loses_one)
            }
            None => (None, false),
        };

        total_duration = total_duration
            .add(duration)
            .ok_or(ExportErrorCode::InvalidSegment)?;

        planned_segments.push(PlannedSegment {
            source: segment.source,
            in_pts: segment.in_pts,
            out_pts: segment.out_pts,
            seek_seconds,
            audio_in_tick,
            audio_out_tick,
            frames,
            rounds_end_up,
            keeps_graph: false,
            audio_cuts: Vec::new(),
        });
    }

    // Each segment rounds on its own, so the segments of a very short export can all have no frame.
    // An export with video holds at least one, or ffmpeg writes a file without a picture (ADR 100).
    if output_frame_rate.is_some() && total_frames == 0 {
        if let Some(first) = planned_segments.first_mut() {
            first.frames = Some(1);
            first.rounds_end_up = true;
            total_frames = 1;
        }
    }

    cut_long_gaps(&mut planned_segments, gaps)?;

    // The canvas and the fit step of each source, only for a plan that writes video.
    let (canvas, fits) = if output_frame_rate.is_some() {
        video_geometry(sources, segments, preset.resolution)
            .ok_or(ExportErrorCode::InvalidSegment)?
    } else {
        (None, vec![None; sources.len()])
    };
    // Every audio chain that reads the stream ends at the length of its segment
    // (`graph::audio_end_pad`), and `concat` pads it further to the length of its video where
    // there is video. A late start, an early end, and a segment that the audio does not reach at
    // all therefore write silence, and the audio of every segment runs for the whole segment (ADR
    // 014 measurement 23).
    let audio = audio
        .map(|audio| {
            let mut expected_duration = total_duration;
            if output_frame_rate.is_none() {
                let rate = audio.output_sample_rate;
                let least = Rational::new(least_file_samples(rate), i64::from(rate))
                    .ok_or(ExportErrorCode::InvalidSegment)?;
                expected_duration = expected_duration.max(least);
            }
            Ok(PlannedAudio {
                expected_duration,
                ..audio
            })
        })
        .transpose()?;
    let leads = sources
        .iter()
        .map(|source| video_lead_ticks(source.probe.video_time_base))
        .collect::<Option<Vec<i64>>>()
        .ok_or(ExportErrorCode::InvalidSegment)?;
    let planned_sources = sources
        .iter()
        .zip(source_audio)
        .zip(fits)
        .zip(leads)
        .map(|(((source, audio), fit), lead)| PlannedSource {
            path: source.path.to_path_buf(),
            video_stream_index: source.probe.video_stream_index,
            video_lead_ticks: lead,
            fit,
            audio,
            flv_input: None,
        })
        .collect();

    Ok(ExportPlan {
        sources: planned_sources,
        video: output_frame_rate.map(|rate| PlannedVideo {
            timing: OutputTiming::ConstantFrameRate(rate),
            canvas,
            encoder: preset.video_encoder.clone(),
            quality: preset.quality,
            pixel_format: preset.pixel_format.clone(),
            options: preset.video_options.clone(),
            expected_frames: Some(total_frames),
        }),
        audio,
        copied_audio,
        audio_copy_refusal,
        segments: planned_segments,
        container: preset.container,
        total_duration,
        kept_silence_waits: false,
    })
}

/// The preset value `source` for the frame rate: the highest nominal rate among `sources`, where
/// the nominal rate of a source is its `avg_frame_rate`, else its `r_frame_rate` (ADR 014), and
/// the rates compare as exact rationals (ADR 053). A source with no rate does not take part, and
/// `None` means that no source has one.
///
/// With the highest rate, `fps` only repeats frames of a slower constant-frame-rate source, and
/// every chain gives `concat` the one rate, so `concat` never falls back to 25 frames per second.
fn highest_nominal_rate(sources: &[PlanSource<'_>]) -> Option<Rational> {
    sources
        .iter()
        .filter_map(|source| source.probe.avg_frame_rate.or(source.probe.r_frame_rate))
        .max()
}

/// The audio part of a plan that writes audio, and the [`SourceAudio`] of each source, in the
/// order of `sources` (ADR 053, ADR 023).
///
/// - The output rate of the preset value `source` is the highest rate among the sources with an
///   audio stream, with or without packets. Each of their streams needs a rate, or the plan is
///   refused with [`ExportErrorCode::SourceAudioRateUnknown`] (check 14).
/// - The layout of the preset value `source` is the layout of the source with the most channels,
///   the earlier source on a tie. The closing `aformat` names it ([`PlannedAudio::output_layout`])
///   when the layouts of those sources differ, and when the marked parts of one source hold more
///   than one layout. A layout is the pair of the name and the channel count, and that of a source
///   is the one of [`layouts_of_sources`].
/// - A piece of a source without an audio stream generates its silence in
///   [`PlannedAudio::absent_layout`], at the output rate, and a piece of a stream without packets
///   in its [`SourceAudio::silence_layout`]. When some pieces read a stream and some generate
///   silence, and the name of a silence is not the name of the layout of the streams, the closing
///   `aformat` names the layout too. That is so for a layout without a plain name, such as
///   ffprobe's `6 channels (FL+FR+...)`, whose silence takes `6c`. So `concat` never chooses
///   between two layouts (ADR 053). Otherwise no chain names a layout, as before.
///
/// The silence of a layout of more than 8 channels without a plain name is stereo
/// (`silence_layout`). FFmpeg 9.0.2 parses `<count>c` above 8 only for 10, 12, 14, 16 and 24
/// channels, and FFmpeg 4.3 to 5.0 for none of them.
///
/// With one source, the rate is its rate. No chain names a layout, as before ADR 053, when its
/// marked parts hold one layout: its pieces either all read the stream or all generate silence.
///
/// `libmp3lame` is an exception to this in an export without video ([`NARROW_ENCODER`]). Each chain
/// can then name `stereo`, also when no source gets the graphs or the option below.
///
/// A source whose audio can change gets the graphs in front of its inputs ([`needs_front_graphs`]),
/// and a source with wrong calculated times gets the option against them
/// ([`has_misleading_times`]). The one does not depend on the other.
fn plan_audio(
    request: &PlanRequest<'_>,
) -> Result<(PlannedAudio, Vec<Option<SourceAudio>>), ExportErrorCode> {
    let &PlanRequest {
        sources, preset, ..
    } = request;
    let layouts = layouts_of_sources(sources, request.segments);
    let mut source_audio = Vec::with_capacity(sources.len());
    let mut highest_rate: Option<u32> = None;
    let mut first: Option<&AudioLayout> = None;
    let mut layouts_differ = false;
    let mut other_than_probed = false;
    for (source, found) in sources.iter().zip(&layouts) {
        let (Some(audio), Some(found)) = (source.probe.audio.as_ref(), found) else {
            source_audio.push(None);
            continue;
        };
        let layout = &found.layout;
        other_than_probed |= found.other;
        let sample_rate = audio
            .sample_rate
            .ok_or(ExportErrorCode::SourceAudioRateUnknown)?;
        highest_rate = Some(highest_rate.map_or(sample_rate, |rate| rate.max(sample_rate)));
        layouts_differ |= found.varies || *first.get_or_insert(layout) != layout;
        source_audio.push(Some(SourceAudio {
            stream_index: audio.index,
            sample_rate,
            silence_layout: audio
                .holds_no_packets
                .then(|| silence_layout(preset.audio_channels, layout)),
            front: None,
            drops_calculated_times: has_misleading_times(&source.audio_frames.formats),
        }));
    }
    let (Some(highest_rate), Some(widest)) = (highest_rate, widest_layout(&layouts)) else {
        // The caller plans audio only when a source has an audio stream.
        return Err(ExportErrorCode::SourceHasNoAudio);
    };
    let output_sample_rate = match preset.audio_sample_rate {
        AudioSampleRateSetting::Source => highest_rate,
        AudioSampleRateSetting::Fixed(rate) => rate,
    };
    let mut absent_layout = silence_layout(preset.audio_channels, widest);
    // The layout the streams that are read share, when they share one, and whether a silence of
    // another name meets them in `concat`.
    let read_layout = sources
        .iter()
        .zip(&layouts)
        .find(|(source, _)| {
            let audio = source.probe.audio.as_ref();
            audio.is_some_and(|audio| !audio.holds_no_packets)
        })
        .and_then(|(_, layout)| layout.as_ref())
        .map(|source| source.layout.name.as_deref());
    let silence_differs = read_layout.is_some_and(|read| {
        sources
            .iter()
            .zip(&source_audio)
            .filter_map(|(source, planned)| match (&source.probe.audio, planned) {
                (None, _) => Some(absent_layout.as_str()),
                (Some(_), Some(planned)) => planned.silence_layout.as_deref(),
                (Some(_), None) => None,
            })
            .any(|silence| read != Some(silence))
    });
    let mut output_layout = match preset.audio_channels {
        AudioChannels::Source => (layouts_differ || silence_differs).then(|| absent_layout.clone()),
        AudioChannels::Stereo | AudioChannels::Mono => Some(absent_layout.clone()),
    };
    let mut channel_count = match preset.audio_channels {
        AudioChannels::Mono => Some(1),
        AudioChannels::Stereo => Some(2),
        AudioChannels::Source if output_layout.is_some() => silence_channel_count(widest),
        AudioChannels::Source => widest.channels,
    };
    let encoder_mixes = !request.streams.writes_video()
        && request.destination.is_some()
        && preset.audio_encoder == NARROW_ENCODER.name
        && channel_count.is_some_and(|count| count > NARROW_ENCODER.channels);
    if encoder_mixes && other_than_probed {
        absent_layout = NARROW_ENCODER.layout.to_owned();
        output_layout = Some(absent_layout.clone());
        channel_count = Some(NARROW_ENCODER.channels);
    }
    let every_piece_reads = sources.iter().all(|source| {
        let audio = source.probe.audio.as_ref();
        audio.is_some_and(|audio| !audio.holds_no_packets)
    });
    for ((source, found), planned) in sources.iter().zip(&layouts).zip(&mut source_audio) {
        let (Some(found), Some(planned)) = (found, planned) else {
            continue;
        };
        // Without audio in the list, the probe tells the layout, but it reports the start of the
        // file.
        let first_frame_known = found.alone.unwrap_or(!source.other_audio_config);
        planned.front = needs_front_graphs(source).then(|| FrontGraph {
            sample_formats: front_sample_formats(source, planned.sample_rate, output_sample_rate),
            layout: match &output_layout {
                Some(layout) => Some(layout.clone()),
                None if encoder_mixes && every_piece_reads => {
                    Some(NARROW_ENCODER.layout.to_owned())
                }
                None => {
                    let name = found.layout.name.as_deref();
                    name.filter(|name| is_plain_layout_name(name))
                        .map(str::to_owned)
                }
            },
            count_known_without: first_frame_known,
        });
        // The sources share the layout then, and the output keeps the one of the first frame that a
        // chain reads. A graph in front that names a layout gives each frame that layout.
        let front = planned.front.as_ref();
        let layout_fixed = front.is_some_and(|front| front.layout.is_some());
        if output_layout.is_none() && !first_frame_known && !layout_fixed {
            channel_count = None;
        }
    }
    Ok((
        PlannedAudio {
            output_sample_rate,
            output_channels: preset.audio_channels,
            output_layout,
            channel_count,
            absent_layout,
            encoder: preset.audio_encoder.clone(),
            bitrate: preset.audio_bitrate,
            options: preset.audio_options.clone(),
            gain_tenths_db: preset.audio_gain_tenths_db,
            // The total duration, once the pieces are summed.
            expected_duration: zero_rational(),
        },
        source_audio,
    ))
}

/// An audio encoder that takes fewer channels than 5.1 has.
struct NarrowEncoder {
    name: &'static str,
    /// The most channels that it takes, and their layout.
    channels: u32,
    layout: &'static str,
}

/// The one encoder whose count of channels the plan reads (ADR 098). Of the encoders that QuipClip
/// tests, only this one takes fewer channels than 5.1. The user can type the name of another such
/// encoder, and it gets no rule.
///
/// FFmpeg mixes wider audio in front of the encoder. In an export without video, that is in the
/// main graph: in each chain, or for all parts together behind `concat`. A mix of all parts uses
/// the data for a downmix and the sample format of one part for all of them. So when the chains
/// would end in more channels than the encoder takes, two rules hold:
///
/// - Each chain names the layout of this encoder at its end when a marked part holds another layout
///   than the probe of its source reports.
/// - Otherwise, the graph in front names it when the chains name no layout and each piece reads a
///   stream with packets. FFmpeg mixes in each chain there, and the graph in front must do it with
///   the data of each part.
///
/// Neither holds for an export with video, whose audio process writes PCM, nor for a request
/// without a destination ([`PlanRequest::destination`]).
const NARROW_ENCODER: NarrowEncoder = NarrowEncoder {
    name: "libmp3lame",
    channels: 2,
    layout: "stereo",
};

/// The audio codecs, as ffprobe names them, whose frames can hold data that say how a downmix mixes
/// the channels (ADR 098 measurement 17).
///
/// FFmpeg builds the filter graph again when these data change. For the levels of AC-3 and E-AC-3,
/// that is so from version 8.0 on, and for the matrix of DTS from 9.1 on.
///
/// The read of the frames does not ask for these data. ffprobe 9.1 reports the levels of AC-3 and
/// E-AC-3, but of DTS only that a frame has a matrix. ffprobe 8.0 reports only that a frame has
/// such data. ffprobe 5.0 and older refuse a request that names the side data of a frame. So the
/// codec decides, and each source in one of these codecs gets the graphs in front.
///
/// In the library of FFmpeg 9.1, only the decoders of these three write such data. A later FFmpeg
/// can write them for another codec too, which must then come here.
///
/// The codec is no sign of a change of the format, so it refuses no copy and no job.
const DOWNMIX_CODECS: [&str; 3] = ["ac3", "eac3", "dts"];

/// Whether each input of `source` needs a graph in front of it (ADR 098). It does when the read of
/// the frames holds a change of the format, or audio with an unknown rate, or when an input has an
/// open end, or when the codec is one of [`DOWNMIX_CODECS`]. A source without a list of the formats
/// gets none.
fn needs_front_graphs(source: &PlanSource<'_>) -> bool {
    let formats = &source.audio_frames.formats;
    let codec = source.probe.audio.as_ref();
    let codec = codec.and_then(|audio| audio.codec.as_deref());
    !formats.is_empty()
        && (has_change(formats)
            || has_unknown_rate(formats)
            || has_open_end(formats, source.probe.audio_end())
            || codec.is_some_and(|codec| DOWNMIX_CODECS.contains(&codec)))
}

/// [`FrontGraph::sample_formats`] of `source`, whose audio has the rate `sample_rate`, in a plan
/// whose chains end at `output_sample_rate`.
fn front_sample_formats(
    source: &PlanSource<'_>,
    sample_rate: u32,
    output_sample_rate: u32,
) -> Vec<String> {
    let names = sample_formats(&source.audio_frames.formats);
    if sample_rate == output_sample_rate || names.is_empty() {
        return vec!["fltp".to_owned()];
    }
    names.into_iter().map(str::to_owned).collect()
}

/// The layout of the audio of each source in the plan, in the order of `sources`, or `None` for a
/// source without an audio stream: the one that the probe reports, or the widest one in the marked
/// parts of the source ([`source_layout`], ADR 098). A stream without packets keeps the one of the
/// probe, because no read found a frame of it.
fn layouts_of_sources(
    sources: &[PlanSource<'_>],
    segments: &[SegmentBoundary],
) -> Vec<Option<SourceLayout>> {
    let layout_of = |(index, source): (usize, &PlanSource<'_>)| {
        let probed = AudioLayout::of(source.probe.audio.as_ref()?);
        let parts = marked_parts(index, source, segments);
        Some(source_layout(&source.audio_frames.formats, &probed, &parts))
    };
    sources.iter().enumerate().map(layout_of).collect()
}

/// The marked parts of `source`, the source `index` of the plan, in seconds. The plan refuses a
/// segment whose boundary is not a time, so each segment of the source gives one.
fn marked_parts(index: usize, source: &PlanSource<'_>, segments: &[SegmentBoundary]) -> Vec<Span> {
    segments
        .iter()
        .filter(|segment| segment.source == index)
        .filter_map(|segment| segment.seconds(source.probe.video_time_base))
        .collect()
}

/// The layout with the most channels among `layouts`, the earlier source on a tie, or `None` when
/// no source has an audio stream. An unknown count is 0.
fn widest_layout(layouts: &[Option<SourceLayout>]) -> Option<&AudioLayout> {
    let layouts = layouts.iter().flatten().map(|source| &source.layout);
    layouts.reduce(|widest, layout| {
        // Strictly more, so an earlier source wins a tie.
        if layout.channels.unwrap_or(0) > widest.channels.unwrap_or(0) {
            layout
        } else {
            widest
        }
    })
}

/// The frame of one source as a player shows it (ADR 053): the coded size with the SAR and the
/// rotation applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DisplayGeometry {
    /// The display width: the coded width times the SAR, rounded half up, swapped with the height
    /// for a rotation of 90 or 270 degrees.
    width: u32,
    /// The display height.
    height: u32,
    /// The exact display aspect ratio: the coded width times the SAR over the coded height, or
    /// its inverse for a rotation of 90 or 270 degrees. It is not the ratio of the rounded size.
    aspect: Rational,
    /// Whether the pixels are square: no SAR, or a SAR of 1.
    square: bool,
}

/// The display size of `probe` as `(width, height)`: the coded size with the SAR and the rotation
/// applied, as the plan reads it before it fits a picture into a canvas (ADR 053). `None` for a
/// frame without a size, or when the arithmetic overflows.
///
/// The Export Frame command (ADR 069) writes its picture at this size.
#[must_use]
pub fn display_size(probe: &MediaProbe) -> Option<(u32, u32)> {
    display_geometry(probe).map(|geometry| (geometry.width, geometry.height))
}

/// The [`DisplayGeometry`] of `probe`, or `None` for a frame without a size. An unknown SAR
/// counts as 1.
fn display_geometry(probe: &MediaProbe) -> Option<DisplayGeometry> {
    let sar = probe.sample_aspect_ratio.or(Rational::new(1, 1))?;
    geometry_of((probe.width, probe.height), sar, probe.rotation)
}

/// The [`DisplayGeometry`] of a picture of the coded size `coded` with the SAR `sar`, turned
/// clockwise by `rotation` degrees.
fn geometry_of(coded: (u32, u32), sar: Rational, rotation: u16) -> Option<DisplayGeometry> {
    let one = Rational::new(1, 1)?;
    let (coded_width, coded_height) = coded;
    let scaled_width = Rational::new(i64::from(coded_width), 1)?.mul(sar)?;
    let width = u32::try_from(round_half_up(scaled_width)?).ok()?;
    let aspect = scaled_width.div(Rational::new(i64::from(coded_height), 1)?)?;
    let quarter_turn = matches!(rotation, 90 | 270);
    let (width, height, aspect) = if quarter_turn {
        (coded_height, width, one.div(aspect)?)
    } else {
        (width, coded_height, aspect)
    };
    (width > 0 && height > 0).then_some(DisplayGeometry {
        width,
        height,
        aspect,
        square: sar == one,
    })
}

/// Round a non-negative rational to the nearest integer, a half up.
fn round_half_up(value: Rational) -> Option<i64> {
    let numerator = i128::from(value.num());
    let denominator = i128::from(value.den());
    i64::try_from((2 * numerator + denominator).div_euclid(2 * denominator)).ok()
}

/// A side of a canvas made even, as the 4:2:0 pixel formats need it and `pad` rounds an odd side
/// down: an odd side loses one pixel, and a side of 1 becomes 2 (ADR 053).
fn even_side(side: u32) -> u32 {
    if side <= 1 {
        2
    } else {
        side - side % 2
    }
}

/// The parts `runs` of the source `index` that its pieces hold, in the order of the pieces and then
/// of time, and only the first part of each coded size (ADR 101). `runs` is not empty.
///
/// A piece holds the part in force at its In point and each part that starts inside it. A piece in
/// front of the first part that the export knows holds that part.
fn held_runs<'a>(
    index: usize,
    runs: &'a [PictureRun],
    segments: &[SegmentBoundary],
) -> Vec<&'a PictureRun> {
    let size = |run: &PictureRun| (run.format.width, run.format.height);
    let mut held: Vec<&PictureRun> = Vec::new();
    for piece in segments.iter().filter(|segment| segment.source == index) {
        let from = runs.partition_point(|run| run.start <= piece.in_pts);
        let until = runs.partition_point(|run| run.start < piece.out_pts);
        for run in &runs[from.saturating_sub(1)..until.max(1)] {
            if held.iter().all(|known| size(known) != size(run)) {
                held.push(run);
            }
        }
    }
    held
}

/// The fit step of a source with the parts `runs`. When two parts with one coded size have two SARs,
/// the first one counts, because the chain knows a picture by its size alone. `None` without a part.
fn picture_fit<'a>(runs: impl IntoIterator<Item = &'a PictureRun>) -> Option<PictureFit> {
    let mut formats = runs.into_iter().map(|run| &run.format);
    let first = formats.next()?;
    let mut fit = PictureFit {
        sample_aspect_ratio: first.sample_aspect_ratio,
        others: Vec::new(),
    };
    let mut sizes = vec![(first.width, first.height)];
    for format in formats {
        let size = (format.width, format.height);
        if sizes.contains(&size) {
            continue;
        }
        sizes.push(size);
        if format.sample_aspect_ratio != fit.sample_aspect_ratio {
            let sar = format.sample_aspect_ratio;
            fit.others.push((format.width, format.height, sar));
        }
    }
    Some(fit)
}

/// The geometries of the pictures of the source `index`, and its fit step when its pictures change
/// (ADR 101). `None` when a picture has no size or the arithmetic overflows.
///
/// The geometry is the one of the probe, or for a source whose pictures change those of the parts
/// that its pieces hold ([`held_runs`]). These parts come first in the fit step too. So the SAR that
/// counts for a size is one of the output, and the canvas and the fit step have the same one.
fn pictures_of(
    index: usize,
    source: &PlanSource<'_>,
    segments: &[SegmentBoundary],
) -> Option<(Vec<DisplayGeometry>, Option<PictureFit>)> {
    if source.pictures.is_empty() {
        return Some((vec![display_geometry(source.probe)?], None));
    }
    let held = held_runs(index, source.pictures, segments);
    let fit = picture_fit(held.iter().copied().chain(source.pictures))?;
    let geometries = held.iter().map(|run| {
        let size = (run.format.width, run.format.height);
        geometry_of(size, fit.sample_aspect_ratio_of(size), 0)
    });
    Some((geometries.collect::<Option<_>>()?, Some(fit)))
}

/// The canvas of a plan with video, and the [`SourceFit`] of each source, in the order of
/// `sources` (ADR 053), or `None` when a source has a frame without a size or the arithmetic
/// overflows.
///
/// - An explicit preset size is the canvas, with even sides.
/// - With `source`, sources that all share the coded size, the SAR and the rotation get no canvas
///   and no fit, as a single source always does, unless the pictures of one of them change. Two SARs
///   compare after an unknown SAR is read as 1, as the probe reads it.
/// - Otherwise the canvas is the display size with the largest area, the earlier source on a
///   tie, with even sides. A source whose pictures change takes part with the sizes that its pieces
///   hold ([`pictures_of`], ADR 101).
///
/// A source whose display size is not the canvas, or whose SAR is not 1, gets a fit step
/// ([`fit_on_canvas`]). A source whose pictures change always gets one ([`picture_fit`]).
#[allow(clippy::type_complexity)]
fn video_geometry(
    sources: &[PlanSource<'_>],
    segments: &[SegmentBoundary],
    resolution: ResolutionSetting,
) -> Option<(Option<Resolution>, Vec<Option<SourceFit>>)> {
    let pictures: Vec<(Vec<DisplayGeometry>, Option<PictureFit>)> = sources
        .iter()
        .enumerate()
        .map(|(index, source)| pictures_of(index, source, segments))
        .collect::<Option<_>>()?;
    let canvas = match resolution {
        ResolutionSetting::Custom(Resolution { w, h }) => Some(Resolution {
            w: even_side(w),
            h: even_side(h),
        }),
        ResolutionSetting::Source => {
            let key = |probe: &MediaProbe| {
                (
                    probe.width,
                    probe.height,
                    probe
                        .sample_aspect_ratio
                        .filter(|sar| *sar != Rational::new(1, 1).expect("1/1 is valid")),
                    probe.rotation,
                )
            };
            let first = key(sources[0].probe);
            let as_first =
                |source: &PlanSource<'_>| source.pictures.is_empty() && key(source.probe) == first;
            if sources.iter().all(as_first) {
                None
            } else {
                let mut geometries = pictures.iter().flat_map(|(geometries, _)| geometries);
                let mut largest = *geometries.next()?;
                for geometry in geometries {
                    // Strictly larger, so an earlier picture wins a tie.
                    if u64::from(geometry.width) * u64::from(geometry.height)
                        > u64::from(largest.width) * u64::from(largest.height)
                    {
                        largest = *geometry;
                    }
                }
                Some(Resolution {
                    w: even_side(largest.width),
                    h: even_side(largest.height),
                })
            }
        }
    };
    let Some(canvas) = canvas else {
        return Some((None, vec![None; sources.len()]));
    };
    let fits = pictures
        .into_iter()
        .map(|(geometries, fit)| {
            if let Some(fit) = fit {
                return Some(Some(SourceFit::EachPicture(fit)));
            }
            let geometry = geometries.first()?;
            if geometry.square && geometry.width == canvas.w && geometry.height == canvas.h {
                Some(None)
            } else {
                fit_on_canvas(canvas, geometry.aspect).map(|fit| Some(SourceFit::Whole(fit)))
            }
        })
        .collect::<Option<_>>()?;
    Some((Some(canvas), fits))
}

/// The fit of a picture of the exact display aspect ratio `aspect` on `canvas`, whose sides are
/// even (ADR 053).
///
/// 1. The side that limits the fit takes the size of the canvas on that side: the width when the
///    picture is wider than the canvas, the height when it is narrower, both when the two aspect
///    ratios are equal.
/// 2. The other side is the exact value for `aspect`, rounded to the nearest even number, a tie
///    up, and at least 2.
/// 3. Each offset is half of the difference to the canvas, rounded down to an even number.
///
/// So a 1080x1920 picture on a 1920x1080 canvas is 1080 high and 1080 x 9/16 = 607.5 wide, which
/// rounds to 608, at x = 656.
fn fit_on_canvas(canvas: Resolution, aspect: Rational) -> Option<VideoFit> {
    let canvas_width = Rational::new(i64::from(canvas.w), 1)?;
    let canvas_height = Rational::new(i64::from(canvas.h), 1)?;
    let canvas_aspect = canvas_width.div(canvas_height)?;
    let (width, height) = match aspect.cmp(&canvas_aspect) {
        std::cmp::Ordering::Equal => (canvas.w, canvas.h),
        std::cmp::Ordering::Greater => (canvas.w, round_even(canvas_width.div(aspect)?)?),
        std::cmp::Ordering::Less => (round_even(canvas_height.mul(aspect)?)?, canvas.h),
    };
    let width = width.min(canvas.w);
    let height = height.min(canvas.h);
    let offset = |canvas_side: u32, side: u32| {
        let half = (canvas_side - side) / 2;
        half - half % 2
    };
    Some(VideoFit {
        width,
        height,
        x: offset(canvas.w, width),
        y: offset(canvas.h, height),
    })
}

/// Round a positive rational to the nearest even number, a tie up, and at least 2: twice the half
/// of the value rounded half up.
fn round_even(value: Rational) -> Option<u32> {
    let half = value.div(Rational::new(2, 1)?)?;
    let even = round_half_up(half)?.checked_mul(2)?;
    u32::try_from(even.max(2)).ok()
}

/// `source` must be a non-empty, NUL-free, absolute path.
///
/// `OsStr::as_encoded_bytes` reports the platform-native byte representation without
/// requiring the path to be valid Unicode, so this check works the same way on a Windows
/// UTF-16 path and a Unix arbitrary-bytes path.
pub(crate) fn source_path_is_valid(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && !path.as_os_str().as_encoded_bytes().contains(&0)
        && path.is_absolute()
}

/// Checks 7 to 11 of [`build_plan`], for a request that has a destination: the output path is
/// valid, its parent directory exists, the path is not a directory or another kind of special
/// file, it does not name a source, and the user did not protect it against writing.
/// `source_paths` holds the path of each source, and `source_identities` the identity of each
/// source file, which checks 4 to 6 read.
///
/// The Export Frame command (ADR 069) runs the same checks on its output path, with every source
/// of the session, so an image and an export refuse the same destinations.
pub fn check_destination(
    destination: &Path,
    source_paths: &[&Path],
    source_identities: &[PathIdentity],
    inspect: &impl Fn(&Path) -> PathFacts,
) -> Result<(), ExportErrorCode> {
    if destination_path_is_invalid(destination) {
        return Err(ExportErrorCode::OutputPathInvalid);
    }
    let parent = destination
        .parent()
        .expect("destination_path_is_invalid rejected a destination with no parent");
    if !matches!(inspect(parent), PathFacts::Directory) {
        return Err(ExportErrorCode::OutputDirectoryMissing);
    }

    let destination_facts = inspect(destination);
    // The renderer reserves a temporary file beside the destination
    // (`fsutil::reserve_temporary_path`), lets ffmpeg write into it, and then renames that
    // file over the destination (`PendingOutput::commit`, which calls `commit_within`, which
    // calls `fsutil::replace_file_within` with `EXPORT_PUBLISH_BUDGET`). A rename cannot replace a
    // directory with a regular file (`EISDIR` on Unix; `MoveFileEx` with
    // `MOVEFILE_REPLACE_EXISTING` is documented to fail on a directory target on Windows),
    // and a device node, a socket, or a named pipe is not a file the renderer can rename
    // over either. The reservation only touches the destination's *parent*, so it would
    // still succeed here, and the whole encode -- potentially minutes of it -- would run
    // before the final rename failed. Reject the destination now instead, which is what
    // this preflight exists for. There is no dedicated code for this case:
    // `OutputPathInvalid` already means "the destination is not a usable output file
    // path," whichever way the path is unusable.
    match destination_facts {
        PathFacts::Directory | PathFacts::Other => return Err(ExportErrorCode::OutputPathInvalid),
        PathFacts::Absent | PathFacts::File { .. } => {}
    }

    // Any source, not only the first: the rename would replace whichever source the destination
    // names.
    let same_identity = matches!(
        destination_facts,
        PathFacts::File { identity, .. } if source_identities.contains(&identity)
    );
    if source_paths.contains(&destination) || same_identity {
        return Err(ExportErrorCode::OutputEqualsSource);
    }

    // The same argument as the check above, for the other file the rename can refuse. ADR 015
    // makes `fsutil::replace_file_within` refuse to replace a destination the user protected,
    // on both platforms, and `PendingOutput::commit`'s own documentation asks a planning stage
    // to reject such a destination ahead of the render. This is that stage: without the check
    // here, a user who protected their output file waits out the whole encode and then reads
    // `outputRenameFailed`, and the cleanup guard deletes the render on the way out.
    //
    // `read_only` is the very attribute the replacement guard reads, taken from the
    // destination's own final component, so the preflight and the publication cannot disagree
    // about which files are refused; `PathFacts::File` carries what that means, including why
    // an unreadable attribute reads as `false` here. This runs after the same-file check on
    // purpose: a destination that *is* a source is the more dangerous condition and the more
    // specific report, whether or not the source happens to be protected.
    //
    // The late guard in `commit` stays. This check closes the common path, where the user
    // protected the file before the export started; the file can still be protected between
    // this check and the rename, and that window is what the late guard is for.
    if matches!(
        destination_facts,
        PathFacts::File {
            read_only: true,
            ..
        }
    ) {
        return Err(ExportErrorCode::OutputReadOnly);
    }
    Ok(())
}

/// `destination` must be non-empty, NUL-free, absolute, and must have both a file name and
/// a parent.
fn destination_path_is_invalid(path: &Path) -> bool {
    path.as_os_str().is_empty()
        || path.as_os_str().as_encoded_bytes().contains(&0)
        || path.file_name().is_none()
        || path.parent().is_none()
        || !path.is_absolute()
}

/// The rational zero, `0/1`.
///
/// `Rational::new` is not a `const fn` (it runs `Rational::reduce`'s gcd loop at runtime),
/// so this is a small function rather than a true module constant; it exists so
/// [`build_plan`] does not construct and `.expect()` this value inline.
fn zero_rational() -> Rational {
    Rational::new(0, 1).expect("0/1 always reduces to a valid Rational")
}

/// [`SEEK_MARGIN_SECONDS`] as a [`Rational`], for the same reason as [`zero_rational`].
fn seek_margin_rational() -> Rational {
    Rational::new(SEEK_MARGIN_SECONDS, 1)
        .expect("SEEK_MARGIN_SECONDS/1 always reduces to a valid Rational")
}

/// The input seek of ADR 014 for a cut that starts at `in_seconds` on the timeline of the
/// container: `in_seconds` less the start time of the container less [`SEEK_MARGIN_SECONDS`].
/// `None` inside the answer means no seek: the value is not above zero. `None` as the answer
/// means that the arithmetic overflowed.
///
/// ADR 014's "The seek" section clamps at zero and requires the renderer to omit `-ss` for a
/// clamped input rather than emit a trailing `-ss 0` (measurement 7). `Rational` always stores a
/// positive denominator, so the sign lives entirely in the numerator: `num() > 0` is an exact "is
/// this strictly positive" test, so an exact zero clamps to `None` exactly like a negative value
/// does.
///
/// [`build_plan`] seeks each piece with it, and the Export Frame command (ADR 069) seeks its one
/// frame with it, so both read a source from the same point.
#[must_use]
pub fn input_seek_seconds(
    in_seconds: Rational,
    format_start_time: Rational,
) -> Option<Option<Rational>> {
    let raw_seek = in_seconds
        .sub(format_start_time)?
        .sub(seek_margin_rational())?;
    Some((raw_seek.num() > 0).then_some(raw_seek))
}

/// [`VIDEO_LEAD_MILLISECONDS`] in ticks of the video time base `time_base`, rounded up
/// ([`PlannedSource::video_lead_ticks`]). `None` when the time base is not positive.
fn video_lead_ticks(time_base: Rational) -> Option<i64> {
    let numerator = u128::try_from(time_base.num()).ok()?;
    let denominator = u128::try_from(time_base.den()).ok()?;
    let lead = u128::try_from(VIDEO_LEAD_MILLISECONDS).ok()?;
    if numerator == 0 {
        return None;
    }
    i64::try_from((lead * denominator).div_ceil(1_000 * numerator)).ok()
}

/// The longest channel layout name [`silence_layout`] copies from the probe into the graph.
const MAX_SILENCE_LAYOUT_NAME_BYTES: usize = 32;

/// The channel layout of the silence of an audio stream that holds no packets
/// ([`SourceAudio::silence_layout`]).
///
/// A preset that names a layout gets that layout, the one every chain ends in anyway. A preset
/// that keeps the source layout gets the name of `layout`, when it is a plain name such as `stereo`
/// or `5.1(side)`. A name with other characters, such as the
/// `6 channels (FL+FR+...)` that ffprobe writes for a custom order, or a name longer than
/// [`MAX_SILENCE_LAYOUT_NAME_BYTES`], does not go into the graph text. The silence then takes
/// `<count>c`, the default layout of the channel count, for 1 to 8 channels. FFmpeg 4.3 and later
/// parse that spelling for those counts. FFmpeg 4.3 to 5.0 have no default layout for most larger
/// counts, and FFmpeg 9.0.2 refuses `64c`. For a larger count, or no count, the silence is stereo,
/// the default of the presets.
fn silence_layout(channels: AudioChannels, layout: &AudioLayout) -> String {
    match channels {
        AudioChannels::Stereo => "stereo".to_owned(),
        AudioChannels::Mono => "mono".to_owned(),
        AudioChannels::Source => layout
            .name
            .as_deref()
            .filter(|name| is_plain_layout_name(name))
            .map(str::to_owned)
            .or_else(|| {
                layout
                    .channels
                    .filter(|count| (1..=8).contains(count))
                    .map(|count| format!("{count}c"))
            })
            .unwrap_or_else(|| "stereo".to_owned()),
    }
}

/// The count of channels of [`silence_layout`] for the preset value `source` and `layout`: the
/// count that ffprobe reports for a plain name, the count of `<count>c`, or 2 for `stereo`. `None`
/// for a plain name whose count ffprobe does not report: this module does not read the count from a
/// name.
fn silence_channel_count(layout: &AudioLayout) -> Option<u32> {
    if layout.name.as_deref().is_some_and(is_plain_layout_name) {
        layout.channels
    } else {
        Some(
            layout
                .channels
                .filter(|count| (1..=8).contains(count))
                .unwrap_or(2),
        )
    }
}

/// Whether ffprobe's name of a layout is plain: at most [`MAX_SILENCE_LAYOUT_NAME_BYTES`] of
/// letters, digits and `.()+-_`, as `stereo` and `5.1(side)` are.
fn is_plain_layout_name(layout: &str) -> bool {
    layout.len() <= MAX_SILENCE_LAYOUT_NAME_BYTES
        && layout
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".()+-_".contains(&byte))
}

/// `milliseconds` as a [`Rational`] of seconds, for the constants of the gaps.
fn milliseconds_rational(milliseconds: i64) -> Rational {
    Rational::new(milliseconds, 1000).expect("a count of milliseconds is a valid Rational")
}

/// A piece whose chain reads an audio stream, as [`long_gaps`] reads it.
#[derive(Debug, Clone, Copy)]
struct PieceAudio {
    /// The index of the piece in the export.
    piece: usize,
    /// The In point and the Out point, in seconds on the timeline of the container.
    seconds: (Rational, Rational),
    /// [`PlannedSegment::audio_in_tick`] and [`PlannedSegment::audio_out_tick`].
    ticks: (i64, i64),
    /// The rate of these ticks.
    sample_rate: u32,
    /// Whether the inputs of the source drop the calculated times
    /// ([`SourceAudio::drops_calculated_times`]). The gaps come from these times, so the audio in
    /// front of a gap can then end later.
    times_move: bool,
}

/// One long gap of one piece ([`LONG_AUDIO_GAP_MILLISECONDS`]).
#[derive(Debug, Clone, Copy)]
struct LongGap {
    /// The index of the piece in the export.
    piece: usize,
    /// True when the gap starts at the In point of the piece: the piece has no audio in front of
    /// it.
    leading: bool,
    /// The length of the gap inside the piece, in seconds.
    length: Rational,
    /// The cut that takes this gap out of the fill.
    cut: AudioCut,
}

/// The long gaps of `piece`, in the order of time, or `None` when a time overflows (ADR 096).
///
/// The gaps are those of `frames`, the read of the decoded frames of the source. When that read
/// failed or found no frame, only the start of the stream that the probe reports is known,
/// `audio_start`. The audio in front of it is then the one gap. When the read found a frame, it
/// alone decides, because the start of the probe can lie behind audio that the read saw.
///
/// A gap counts when a frame of the piece ends it. The silence at the end of a piece is no gap
/// here, because the end pad of the chain writes it frame by frame (`graph::audio_end_pad`). A gap
/// that holds the In point, and a gap with no frame in front of it, start at the In point: only the
/// time inside the piece counts.
///
/// [`AudioCut::start`] is `ceil(from * rate)` plus the margin of [`AUDIO_CUT_MARGIN_MILLISECONDS`]
/// in whole ticks, or the In tick plus that margin for a gap that starts at the In point. When the
/// inputs drop the calculated times, this margin is [`MOVED_AUDIO_CUT_MARGIN_SECONDS`].
/// [`AudioCut::end`] is `floor((to - margin) * rate)`, always with the first margin. A gap of 1.25
/// s can thus give a cut without a length. At a sample rate of a few hertz, a cut can have no
/// length too, or it can reach an edge of the piece. The gap is then no long gap here, because its
/// silence is short or has only a few samples for each second.
fn long_gaps(
    piece: PieceAudio,
    frames: &AudioFrames,
    audio_start: Option<Rational>,
) -> Option<Vec<LongGap>> {
    let (in_seconds, out_seconds) = piece.seconds;
    let (in_tick, out_tick) = piece.ticks;
    let shortest = milliseconds_rational(LONG_AUDIO_GAP_MILLISECONDS);
    let margin = milliseconds_rational(AUDIO_CUT_MARGIN_MILLISECONDS);
    let rate = Rational::new(i64::from(piece.sample_rate), 1)?;
    let margin_ticks = if piece.times_move {
        MOVED_AUDIO_CUT_MARGIN_SECONDS * i64::from(piece.sample_rate)
    } else {
        floor_rational(margin.mul(rate)?)
    };

    let probed_start = audio_start.map(|to| AudioGap { from: None, to });
    let gaps = if frames.end.is_some() {
        frames.gaps.as_slice()
    } else {
        probed_start.as_slice()
    };
    // The gaps are in the order of time and do not overlap, so those that end inside the piece are
    // one stretch of the list.
    let first = gaps.partition_point(|gap| gap.to <= in_seconds);
    let mut long = Vec::new();
    for gap in gaps[first..].iter().take_while(|gap| gap.to < out_seconds) {
        let from = gap.from.filter(|from| *from > in_seconds);
        let length = gap.to.sub(from.unwrap_or(in_seconds))?;
        if length < shortest {
            continue;
        }
        let from_tick = match from {
            Some(from) => ceil_rational(from.mul(rate)?),
            None => in_tick,
        };
        let cut = AudioCut {
            start: from_tick.checked_add(margin_ticks)?,
            end: floor_rational(gap.to.sub(margin)?.mul(rate)?),
        };
        if in_tick < cut.start && cut.start < cut.end && cut.end < out_tick {
            long.push(LongGap {
                piece: piece.piece,
                leading: from.is_none(),
                length,
                cut,
            });
        }
    }
    Some(long)
}

/// Cut the long gaps `gaps` of the pieces `segments`, which come in the order of the pieces and
/// then of time, by the four rules of ADR 096:
///
/// 1. Each gap that starts at an In point gets a cut.
/// 2. Each piece counts its longest gap with no cut in whole nanoseconds, rounded down, and a piece
///    without one counts 0. It counts one gap, because one chain holds the silence of one gap at a
///    time (ADR 014 measurement 28). The sum of the counts is not all of the silence in memory: the
///    gaps that are not long and the silence that a cut leaves of its gap count nothing.
/// 3. While the sum is more than [`MAX_HELD_AUDIO_SILENCE_SECONDS`], the longest gap that is left
///    gets a cut. Of two equal gaps, the gap of the earlier piece comes first, and in one piece the
///    earlier gap.
/// 4. Rule 3 makes at most [`MAX_AUDIO_CUTS`] cuts. When the sum is then still too large, the
///    answer is [`ExportErrorCode::AudioGapTooLong`].
fn cut_long_gaps(
    segments: &mut [PlannedSegment],
    gaps: Vec<LongGap>,
) -> Result<(), ExportErrorCode> {
    let (leading, mut uncut): (Vec<LongGap>, Vec<LongGap>) =
        gaps.into_iter().partition(|gap| gap.leading);
    for gap in leading {
        segments[gap.piece].audio_cuts.push(gap.cut);
    }

    // The sort is stable, so equal gaps keep the order of the pieces and of time.
    uncut.sort_by_key(|gap| std::cmp::Reverse(gap.length));
    // The lengths of the gaps of each piece with no cut, the longest last. Rule 3 takes the gaps in
    // the order of `uncut`, so it always takes the last length of a piece.
    //
    // They are in whole nanoseconds (rule 2), because the exact sum of the lengths of several
    // sources can need a numerator or a denominator that a `Rational` cannot hold. The sum of the
    // whole nanoseconds cannot overflow, and it is less than 1 ns too low for each piece.
    let mut lengths: Vec<Vec<i128>> = vec![Vec::new(); segments.len()];
    for gap in uncut.iter().rev() {
        lengths[gap.piece].push(whole_nanoseconds(gap.length));
    }
    let mut held: i128 = lengths.iter().filter_map(|lengths| lengths.last()).sum();

    let bound = i128::from(MAX_HELD_AUDIO_SILENCE_SECONDS) * NANOSECONDS_PER_SECOND;
    for (cuts, gap) in uncut.into_iter().enumerate() {
        if held <= bound {
            break;
        }
        if cuts == MAX_AUDIO_CUTS {
            return Err(ExportErrorCode::AudioGapTooLong);
        }
        segments[gap.piece].audio_cuts.push(gap.cut);
        held -= lengths[gap.piece].pop().unwrap_or(0);
        held += lengths[gap.piece].last().copied().unwrap_or(0);
    }
    for segment in segments {
        segment.audio_cuts.sort_by_key(|cut| cut.start);
    }
    Ok(())
}

/// The nanoseconds in one second, for [`whole_nanoseconds`].
const NANOSECONDS_PER_SECOND: i128 = 1_000_000_000;

/// `seconds` in whole nanoseconds, rounded down.
fn whole_nanoseconds(seconds: Rational) -> i128 {
    (i128::from(seconds.num()) * NANOSECONDS_PER_SECOND).div_euclid(i128::from(seconds.den()))
}

/// The largest whole number that is not above `value`, also for a negative value.
fn floor_rational(value: Rational) -> i64 {
    // `Rational` always stores a positive denominator, so the Euclidean quotient is the floor.
    value.num().div_euclid(value.den())
}

/// The smallest whole number that is not below `value`, also for a negative value.
fn ceil_rational(value: Rational) -> i64 {
    // `Rational` stores a reduced fraction, so its denominator is 1 exactly when the value is
    // whole. Any other value is at most half of the range, so the addition cannot overflow.
    floor_rational(value) + i64::from(value.den() != 1)
}

/// Convert one source PTS into an audio tick at `sample_rate`, as `round(pts * time_base *
/// sample_rate)`, computed as one exact rational value and rounded exactly once.
///
/// Returns `None` only on an arithmetic overflow; the caller distinguishes that case from
/// "no audio," which never calls this function at all.
fn audio_tick(pts: Pts, time_base: Rational, sample_rate: u32) -> Option<i64> {
    sample_at(pts_seconds(pts, time_base)?, sample_rate)
}

/// The sample at the time `seconds`, rounded as each audio tick of the plan. `None` when a number
/// overflows.
pub(in crate::ffmpeg) fn sample_at(seconds: Rational, sample_rate: u32) -> Option<i64> {
    let sample_rate = Rational::new(i64::from(sample_rate), 1)?;
    let rounded = round_rational_to_i128(seconds.mul(sample_rate)?)?;
    i64::try_from(rounded).ok()
}

/// Round a rational value to the nearest integer, with ties rounding away from zero.
///
/// This matches `time::format_seconds`'s tie-breaking rule elsewhere in this crate: both
/// round the magnitude half up and then reapply the sign, so `1/2` rounds to `1` and `-1/2`
/// rounds to `-1`.
///
/// Every `Rational` this crate can construct stores its numerator and denominator as `i64`
/// (`Rational::reduce` guarantees it), so widening both to `i128`/`u128` here leaves well
/// over 64 bits of headroom before any step below could overflow. Given that invariant,
/// this function cannot actually return `None` for any `Rational` value that exists today
/// -- every intermediate value here stays far inside `i128`'s range. It still returns
/// `Option<i128>` rather than a plain `i128`, matching the checked style every other
/// arithmetic helper in this crate uses, so a future widening of `Rational` itself does not
/// quietly hand a caller here an unchecked assumption. The `debug_assert!` below states,
/// locally, the one invariant this function actually leans on.
fn round_rational_to_i128(value: Rational) -> Option<i128> {
    debug_assert!(
        value.den() > 0,
        "Rational::reduce guarantees a positive denominator"
    );
    round_ratio_to_i128(i128::from(value.num()), i128::from(value.den()))
}

/// The number of frames of `length` seconds at `rate`, rounded as [`round_rational_to_i128`] rounds.
///
/// It does not reduce the product to a [`Rational`]. A custom rate can have so many digits that the
/// product of a length of 9.999 s does not fit in one, although the product of 10 s does.
fn rounded_frames(length: Rational, rate: Rational) -> Option<i128> {
    round_ratio_to_i128(
        i128::from(length.num()).checked_mul(i128::from(rate.num()))?,
        i128::from(length.den()).checked_mul(i128::from(rate.den()))?,
    )
}

/// `numerator / denominator` as [`round_rational_to_i128`] rounds it, for a positive `denominator`.
fn round_ratio_to_i128(numerator: i128, denominator: i128) -> Option<i128> {
    let negative = numerator < 0;
    let magnitude = numerator.unsigned_abs();
    let denominator_magnitude = denominator.unsigned_abs();
    let quotient = magnitude / denominator_magnitude;
    let remainder = magnitude % denominator_magnitude;
    let doubled_remainder = remainder.checked_mul(2)?;
    let rounded_magnitude = if doubled_remainder >= denominator_magnitude {
        quotient.checked_add(1)?
    } else {
        quotient
    };
    let rounded_magnitude = i128::try_from(rounded_magnitude).ok()?;
    if negative {
        rounded_magnitude.checked_neg()
    } else {
        Some(rounded_magnitude)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::ffmpeg::audio_formats::{FormatFold, FormatFrame, FrameTime, RangeFormats};
    use crate::ffmpeg::export::copy::CopyRefusal;
    use crate::ffmpeg::export::{encoder_graph, CopiedAudio, InputAssignment, MAX_EXPORT_INPUTS};
    use crate::ffmpeg::pictures::PictureFormat;
    use crate::ffmpeg::probe::AudioProbe;
    use crate::project::Resolution;
    use crate::settings::{AudioChannels, Container, Quality, QualityKind};
    use std::collections::HashMap;
    use std::path::PathBuf;

    // -- round_rational_to_i128 ----------------------------------------------------------

    #[test]
    fn rounds_down_when_the_remainder_is_below_one_half() {
        assert_eq!(
            round_rational_to_i128(Rational::new(7, 3).unwrap()),
            Some(2)
        );
    }

    #[test]
    fn rounds_up_when_the_remainder_is_above_one_half() {
        assert_eq!(
            round_rational_to_i128(Rational::new(8, 3).unwrap()),
            Some(3)
        );
    }

    #[test]
    fn rounds_exact_halves_away_from_zero() {
        assert_eq!(
            round_rational_to_i128(Rational::new(1, 2).unwrap()),
            Some(1)
        );
        assert_eq!(
            round_rational_to_i128(Rational::new(-1, 2).unwrap()),
            Some(-1)
        );
        assert_eq!(
            round_rational_to_i128(Rational::new(5, 2).unwrap()),
            Some(3)
        );
        assert_eq!(
            round_rational_to_i128(Rational::new(-5, 2).unwrap()),
            Some(-3)
        );
    }

    #[test]
    fn rounds_negative_non_half_values_away_from_zero() {
        assert_eq!(
            round_rational_to_i128(Rational::new(-8, 3).unwrap()),
            Some(-3)
        );
        assert_eq!(
            round_rational_to_i128(Rational::new(-7, 3).unwrap()),
            Some(-2)
        );
    }

    #[test]
    fn rounds_an_exact_integer_to_itself() {
        assert_eq!(
            round_rational_to_i128(Rational::new(4, 1).unwrap()),
            Some(4)
        );
        assert_eq!(
            round_rational_to_i128(Rational::new(0, 1).unwrap()),
            Some(0)
        );
    }

    // -- build_plan fixtures --------------------------------------------------------------

    // `source_path_is_valid` requires an absolute path, and Windows's `Path::is_absolute`
    // requires a prefix (a drive letter or a UNC root) as well as a root: a Unix-style
    // `/media/source.mp4` is not absolute there. These constants exist so every test below
    // gets a path `source_path_is_valid`/`destination_path_is_invalid` actually accepts on
    // the platform CI runs the test suite on, rather than only on Unix.
    #[cfg(windows)]
    const SOURCE: &str = r"C:\media\source.mp4";
    #[cfg(windows)]
    const SOURCE_PARENT: &str = r"C:\media";
    #[cfg(windows)]
    const DESTINATION: &str = r"C:\export\out.mp4";
    #[cfg(windows)]
    const DESTINATION_PARENT: &str = r"C:\export";

    #[cfg(not(windows))]
    const SOURCE: &str = "/media/source.mp4";
    #[cfg(not(windows))]
    const SOURCE_PARENT: &str = "/media";
    #[cfg(not(windows))]
    const DESTINATION: &str = "/export/out.mp4";
    #[cfg(not(windows))]
    const DESTINATION_PARENT: &str = "/export";

    fn boundary(in_pts: i64, out_pts: i64) -> SegmentBoundary {
        SegmentBoundary {
            source: 0,
            in_pts: Pts::new(in_pts),
            out_pts: Pts::new(out_pts),
        }
    }

    pub(crate) fn sample_probe() -> MediaProbe {
        MediaProbe {
            format_names: vec!["mov,mp4,m4a,3gp,3g2,mj2".to_owned()],
            format_long_name: None,
            format_start_time: None,
            format_end_time: None,
            audio_only: false,
            video_codec: "h264".to_owned(),
            video_profile: None,
            pixel_format: None,
            bit_depth: None,
            width: 1920,
            height: 1080,
            video_stream_index: 0,
            video_time_base: Rational::new(1, 90_000).unwrap(),
            video_start_pts: None,
            video_duration_ticks: None,
            approximate_duration_seconds: None,
            avg_frame_rate: Some(Rational::new(30, 1).unwrap()),
            r_frame_rate: Some(Rational::new(30, 1).unwrap()),
            reported_frame_count: None,
            sample_aspect_ratio: None,
            rotation: 0,
            has_display_matrix: false,
            video_end_pts: None,
            audio: None,
            audio_streams: Vec::new(),
            audio_stream_probes: Vec::new(),
        }
    }

    pub(crate) fn sample_preset() -> Preset {
        Preset {
            id: "preset-1".to_owned(),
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

    fn present_file(identity: u128) -> PathFacts {
        PathFacts::File {
            identity: PathIdentity::new(identity),
            read_only: false,
        }
    }

    /// A regular file the user protected against writing: the same file as
    /// [`present_file`], with the one attribute `fsutil::replace_file_within` refuses on.
    fn present_read_only_file(identity: u128) -> PathFacts {
        PathFacts::File {
            identity: PathIdentity::new(identity),
            read_only: true,
        }
    }

    fn present_directory() -> PathFacts {
        PathFacts::Directory
    }

    fn present_other() -> PathFacts {
        PathFacts::Other
    }

    fn absent() -> PathFacts {
        PathFacts::Absent
    }

    /// The default filesystem fixture for a plan that should pass every path preflight
    /// check: a real source file, a destination directory that exists, and a destination
    /// that does not exist yet (the ordinary "export has not run before" case).
    fn valid_path_facts() -> HashMap<PathBuf, PathFacts> {
        let mut facts = HashMap::new();
        facts.insert(PathBuf::from(SOURCE), present_file(1));
        facts.insert(PathBuf::from(DESTINATION_PARENT), present_directory());
        facts.insert(PathBuf::from(DESTINATION), absent());
        facts
    }

    /// Build an `inspect` closure from a fixed table. A path absent from the table reports
    /// as if nothing were there, matching what a real `std::fs::metadata` call would report
    /// for a path that does not exist.
    fn inspect_from(facts: HashMap<PathBuf, PathFacts>) -> impl Fn(&Path) -> PathFacts {
        move |path: &Path| facts.get(path).copied().unwrap_or(PathFacts::Absent)
    }

    /// The video part of a plan that [`build_plan`] produced for an export that writes video.
    fn video(plan: &ExportPlan) -> &PlannedVideo {
        plan.video
            .as_ref()
            .expect("an export that writes video plans video")
    }

    fn plan_with(
        segments: &[SegmentBoundary],
        probe: &MediaProbe,
        preset: &Preset,
        facts: HashMap<PathBuf, PathFacts>,
    ) -> Result<ExportPlan, ExportErrorCode> {
        plan_streams(ExportStreams::VideoAndAudio, segments, probe, preset, facts)
    }

    /// [`plan_with`] for an explicit stream choice. Every test that does not name one plans
    /// video and audio, which is what every export planned before the choice existed.
    fn plan_streams(
        streams: ExportStreams,
        segments: &[SegmentBoundary],
        probe: &MediaProbe,
        preset: &Preset,
        facts: HashMap<PathBuf, PathFacts>,
    ) -> Result<ExportPlan, ExportErrorCode> {
        plan_streams_with_gaps(streams, segments, probe, preset, facts, &[])
    }

    /// [`plan_streams`] with the gaps `audio_gaps` that the export read inside the audio stream. No
    /// gap stands for a read that failed or found no frame.
    fn plan_streams_with_gaps(
        streams: ExportStreams,
        segments: &[SegmentBoundary],
        probe: &MediaProbe,
        preset: &Preset,
        facts: HashMap<PathBuf, PathFacts>,
        audio_gaps: &[AudioGap],
    ) -> Result<ExportPlan, ExportErrorCode> {
        let frames = AudioFrames {
            gaps: audio_gaps.to_vec(),
            end: audio_gaps.last().map(|gap| gap.to),
            ..AudioFrames::default()
        };
        plan_read(
            streams,
            segments,
            probe,
            preset,
            facts,
            &frames,
            ExportAudioMode::Encode,
        )
    }

    /// Plan a request with the audio mode `audio_mode`, after the read of the frames `frames`.
    fn plan_read(
        streams: ExportStreams,
        segments: &[SegmentBoundary],
        probe: &MediaProbe,
        preset: &Preset,
        facts: HashMap<PathBuf, PathFacts>,
        frames: &AudioFrames,
        audio_mode: ExportAudioMode,
    ) -> Result<ExportPlan, ExportErrorCode> {
        let request = PlanRequest {
            sources: &[PlanSource {
                path: Path::new(SOURCE),
                probe,
                audio_frames: frames,
                other_audio_config: false,
                pictures: &[],
            }],
            destination: Some(Path::new(DESTINATION)),
            segments,
            preset,
            streams,
            audio_mode,
            audio_gain_tenths_db: None,
        };
        build_plan(&request, inspect_from(facts))
    }

    /// Plan a request that asks to copy the audio (ADR 048), after the read of the frames
    /// `frames`, against valid paths.
    fn plan_copy(
        streams: ExportStreams,
        segments: &[SegmentBoundary],
        probe: &MediaProbe,
        preset: &Preset,
        frames: &AudioFrames,
    ) -> Result<ExportPlan, ExportErrorCode> {
        plan_read(
            streams,
            segments,
            probe,
            preset,
            valid_path_facts(),
            frames,
            ExportAudioMode::Copy,
        )
    }

    // -- preflight: segment count and ordering --------------------------------------------

    #[test]
    fn an_empty_segment_list_is_rejected_with_no_segments() {
        let error =
            plan_with(&[], &sample_probe(), &sample_preset(), valid_path_facts()).unwrap_err();
        assert_eq!(error, ExportErrorCode::NoSegments);
    }

    #[test]
    fn more_than_the_maximum_segment_count_is_rejected_with_too_many_segments() {
        let segments: Vec<SegmentBoundary> = (0..=MAX_EXPORT_PIECES as i64)
            .map(|index| boundary(index * 10, index * 10 + 5))
            .collect();
        let error = plan_with(
            &segments,
            &sample_probe(),
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap_err();
        assert_eq!(error, ExportErrorCode::TooManySegments);
    }

    #[test]
    fn exactly_the_maximum_segment_count_is_accepted() {
        let segments: Vec<SegmentBoundary> = (0..MAX_EXPORT_PIECES as i64)
            .map(|index| boundary(index * 10, index * 10 + 5))
            .collect();
        let plan = plan_with(
            &segments,
            &sample_probe(),
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap();
        assert_eq!(plan.segments.len(), MAX_EXPORT_PIECES);
    }

    #[test]
    fn a_segment_whose_in_pts_is_not_before_its_out_pts_is_rejected_with_invalid_segment() {
        for segment in [boundary(5, 5), boundary(5, 4)] {
            let error = plan_with(
                &[segment],
                &sample_probe(),
                &sample_preset(),
                valid_path_facts(),
            )
            .unwrap_err();
            assert_eq!(error, ExportErrorCode::InvalidSegment);
        }
    }

    // -- preflight: source path --------------------------------------------------------

    #[test]
    fn a_malformed_source_path_is_rejected_with_source_path_invalid() {
        for source in ["", "relative/source.mp4", "/media/bad\0source.mp4"] {
            let request = PlanRequest {
                sources: &[PlanSource {
                    path: Path::new(source),
                    probe: &sample_probe(),
                    audio_frames: &AudioFrames::default(),
                    other_audio_config: false,
                    pictures: &[],
                }],
                destination: Some(Path::new(DESTINATION)),
                segments: &[boundary(0, 1)],
                preset: &sample_preset(),
                streams: ExportStreams::VideoAndAudio,
                audio_mode: ExportAudioMode::Encode,
                audio_gain_tenths_db: None,
            };
            let error = build_plan(&request, inspect_from(valid_path_facts())).unwrap_err();
            assert_eq!(
                error,
                ExportErrorCode::SourcePathInvalid,
                "source: {source:?}"
            );
        }
    }

    #[test]
    fn a_source_that_does_not_exist_is_rejected_with_source_not_found() {
        let mut facts = valid_path_facts();
        facts.insert(PathBuf::from(SOURCE), absent());
        let error =
            plan_with(&[boundary(0, 1)], &sample_probe(), &sample_preset(), facts).unwrap_err();
        assert_eq!(error, ExportErrorCode::SourceNotFound);
    }

    #[test]
    fn a_source_that_is_a_directory_is_rejected_with_source_not_file() {
        let mut facts = valid_path_facts();
        facts.insert(PathBuf::from(SOURCE), present_directory());
        let error =
            plan_with(&[boundary(0, 1)], &sample_probe(), &sample_preset(), facts).unwrap_err();
        assert_eq!(error, ExportErrorCode::SourceNotFile);
    }

    #[test]
    fn a_source_that_is_neither_a_file_nor_a_directory_is_rejected_with_source_not_file() {
        let mut facts = valid_path_facts();
        facts.insert(PathBuf::from(SOURCE), present_other());
        let error =
            plan_with(&[boundary(0, 1)], &sample_probe(), &sample_preset(), facts).unwrap_err();
        assert_eq!(error, ExportErrorCode::SourceNotFile);
    }

    // -- preflight: destination path ----------------------------------------------------

    #[test]
    fn a_malformed_destination_path_is_rejected_with_output_path_invalid() {
        for destination in [
            "",
            "relative/out.mp4",
            "/export/bad\0out.mp4",
            "/",
            "/export/..",
        ] {
            let request = PlanRequest {
                sources: &[PlanSource {
                    path: Path::new(SOURCE),
                    probe: &sample_probe(),
                    audio_frames: &AudioFrames::default(),
                    other_audio_config: false,
                    pictures: &[],
                }],
                destination: Some(Path::new(destination)),
                segments: &[boundary(0, 1)],
                preset: &sample_preset(),
                streams: ExportStreams::VideoAndAudio,
                audio_mode: ExportAudioMode::Encode,
                audio_gain_tenths_db: None,
            };
            let error = build_plan(&request, inspect_from(valid_path_facts())).unwrap_err();
            assert_eq!(
                error,
                ExportErrorCode::OutputPathInvalid,
                "destination: {destination:?}"
            );
        }
    }

    #[test]
    fn a_missing_destination_directory_is_rejected_with_output_directory_missing() {
        let mut facts = valid_path_facts();
        facts.insert(PathBuf::from(DESTINATION_PARENT), absent());
        let error =
            plan_with(&[boundary(0, 1)], &sample_probe(), &sample_preset(), facts).unwrap_err();
        assert_eq!(error, ExportErrorCode::OutputDirectoryMissing);
    }

    #[test]
    fn a_destination_parent_that_is_a_file_is_rejected_with_output_directory_missing() {
        let mut facts = valid_path_facts();
        facts.insert(PathBuf::from(DESTINATION_PARENT), present_file(9));
        let error =
            plan_with(&[boundary(0, 1)], &sample_probe(), &sample_preset(), facts).unwrap_err();
        assert_eq!(error, ExportErrorCode::OutputDirectoryMissing);
    }

    #[test]
    fn a_destination_that_is_an_existing_directory_is_rejected_with_output_path_invalid() {
        // The parent exists and is a directory, so step 8 passes; without step 9 this plan
        // would be returned as valid, ffmpeg would encode the whole export, and only the
        // final rename in `commit` would fail.
        let mut facts = valid_path_facts();
        facts.insert(PathBuf::from(DESTINATION), present_directory());
        let error =
            plan_with(&[boundary(0, 1)], &sample_probe(), &sample_preset(), facts).unwrap_err();
        assert_eq!(error, ExportErrorCode::OutputPathInvalid);
    }

    #[test]
    fn a_destination_that_is_neither_a_file_nor_a_directory_is_rejected_with_output_path_invalid() {
        // A device node, a socket, or a named pipe is not something the renderer can rename
        // a finished temporary file over either.
        let mut facts = valid_path_facts();
        facts.insert(PathBuf::from(DESTINATION), present_other());
        let error =
            plan_with(&[boundary(0, 1)], &sample_probe(), &sample_preset(), facts).unwrap_err();
        assert_eq!(error, ExportErrorCode::OutputPathInvalid);
    }

    #[test]
    fn an_absent_destination_and_an_unrelated_existing_file_both_still_pass_the_output_path_check()
    {
        // The guard against step 9 over-rejecting: the two destination shapes an ordinary
        // export actually produces -- a first export, where nothing is there yet, and a
        // re-export over a previous output whose identity differs from the source -- must
        // both still plan.
        for destination_facts in [absent(), present_file(7)] {
            let mut facts = valid_path_facts();
            facts.insert(PathBuf::from(DESTINATION), destination_facts);
            plan_with(&[boundary(0, 1)], &sample_probe(), &sample_preset(), facts)
                .unwrap_or_else(|error| panic!("destination: {destination_facts:?}, {error:?}"));
        }
    }

    #[test]
    fn a_destination_identical_to_the_source_path_is_rejected_with_output_equals_source() {
        let request = PlanRequest {
            sources: &[PlanSource {
                path: Path::new(SOURCE),
                probe: &sample_probe(),
                audio_frames: &AudioFrames::default(),
                other_audio_config: false,
                pictures: &[],
            }],
            destination: Some(Path::new(SOURCE)),
            segments: &[boundary(0, 1)],
            preset: &sample_preset(),
            streams: ExportStreams::VideoAndAudio,
            audio_mode: ExportAudioMode::Encode,
            audio_gain_tenths_db: None,
        };
        let mut facts = valid_path_facts();
        facts.insert(PathBuf::from(SOURCE), present_file(1));
        // The destination is the source path itself here, so its parent is `SOURCE_PARENT`,
        // not `DESTINATION_PARENT`: the fixture must report that directory as present too,
        // or the parent check (step 8) would fail the plan with `OutputDirectoryMissing`
        // before this check (step 10) ever runs.
        facts.insert(PathBuf::from(SOURCE_PARENT), present_directory());
        let error = build_plan(&request, inspect_from(facts)).unwrap_err();
        assert_eq!(error, ExportErrorCode::OutputEqualsSource);
    }

    #[test]
    fn a_destination_sharing_the_sources_file_identity_is_rejected_with_output_equals_source() {
        // Different path text, e.g. a symlink or a hard link, but the same underlying file:
        // the plain string comparison above must not be the only guard.
        let mut facts = valid_path_facts();
        facts.insert(PathBuf::from(SOURCE), present_file(42));
        facts.insert(PathBuf::from(DESTINATION), present_file(42));
        let error =
            plan_with(&[boundary(0, 1)], &sample_probe(), &sample_preset(), facts).unwrap_err();
        assert_eq!(error, ExportErrorCode::OutputEqualsSource);
    }

    #[test]
    fn a_destination_with_no_identity_conflict_is_accepted() {
        plan_with(
            &[boundary(0, 1)],
            &sample_probe(),
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap();
    }

    #[test]
    fn an_ordinary_overwrite_of_a_pre_existing_different_file_is_accepted() {
        // Every other fixture makes the destination absent (a first export). This is the
        // common re-export case: the destination already exists, as a previous export's
        // output, but it is not the source.
        let mut facts = valid_path_facts();
        facts.insert(PathBuf::from(DESTINATION), present_file(7));
        plan_with(&[boundary(0, 1)], &sample_probe(), &sample_preset(), facts).unwrap();
    }

    // -- preflight: a protected destination ------------------------------------------------

    #[test]
    fn a_read_only_destination_is_rejected_with_output_read_only() {
        // The refusal this check exists for. `fsutil::replace_file_within` refuses this file at
        // the rename (ADR 015), so without the check the user sits through the whole encode and
        // then reads `outputRenameFailed` while the cleanup guard deletes the render.
        let mut facts = valid_path_facts();
        facts.insert(PathBuf::from(DESTINATION), present_read_only_file(7));
        let error =
            plan_with(&[boundary(0, 1)], &sample_probe(), &sample_preset(), facts).unwrap_err();
        assert_eq!(error, ExportErrorCode::OutputReadOnly);
    }

    #[test]
    fn a_destination_that_does_not_exist_yet_is_never_refused_as_read_only() {
        // The ordinary case: a first export has nothing at the destination at all, and there is
        // no attribute to refuse it on. `valid_path_facts` already reports `DESTINATION` as
        // absent, so this states the requirement rather than discovering it.
        plan_with(
            &[boundary(0, 1)],
            &sample_probe(),
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap();
    }

    #[test]
    fn a_read_only_source_does_not_refuse_the_export() {
        // The attribute is read in the destination position only. The renderer only reads the
        // source, so a user whose source is protected -- a file on a read-only volume, or one
        // they deliberately locked -- must still be able to export from it.
        let mut facts = valid_path_facts();
        facts.insert(PathBuf::from(SOURCE), present_read_only_file(1));
        let plan = plan_with(&[boundary(0, 1)], &sample_probe(), &sample_preset(), facts).unwrap();
        assert_eq!(plan.sources[0].path, PathBuf::from(SOURCE));
    }

    #[test]
    fn a_read_only_destination_that_is_the_source_reports_output_equals_source() {
        // Check order, stated as a test: the same-file refusal is the more dangerous condition
        // and the more specific report, so it must win over the read-only refusal rather than
        // depend on which check a later edit happens to put first.
        let mut facts = valid_path_facts();
        facts.insert(PathBuf::from(SOURCE), present_read_only_file(42));
        facts.insert(PathBuf::from(DESTINATION), present_read_only_file(42));
        let error =
            plan_with(&[boundary(0, 1)], &sample_probe(), &sample_preset(), facts).unwrap_err();
        assert_eq!(error, ExportErrorCode::OutputEqualsSource);
    }

    // -- preflight: no destination (ADR 061) ------------------------------------------------

    /// Plan a request with no destination, such as the measurement of the audio of an export
    /// (ADR 061), with the `inspect` closure `inspect`.
    fn plan_without_destination(
        streams: ExportStreams,
        probe: &MediaProbe,
        inspect: impl Fn(&Path) -> PathFacts,
    ) -> Result<ExportPlan, ExportErrorCode> {
        let request = PlanRequest {
            sources: &[PlanSource {
                path: Path::new(SOURCE),
                probe,
                audio_frames: &AudioFrames::default(),
                other_audio_config: false,
                pictures: &[],
            }],
            destination: None,
            segments: &[boundary(0, 90_000)],
            preset: &sample_preset(),
            streams,
            audio_mode: ExportAudioMode::Encode,
            audio_gain_tenths_db: None,
        };
        build_plan(&request, inspect)
    }

    #[test]
    fn a_request_with_no_destination_inspects_only_its_sources_and_plans_as_an_export() {
        // Checks 7 to 11 inspect the destination and its parent. With no destination, the plan
        // inspects no path but the source, so no fact of an output path can refuse it. Every
        // other part of the plan is the plan of an export of the same pieces.
        for (streams, probe) in [
            (ExportStreams::VideoAndAudio, probe_with_audio()),
            (ExportStreams::AudioOnly, probe_with_audio()),
            (ExportStreams::VideoAndAudio, probe_with_empty_audio()),
            (ExportStreams::VideoAndAudio, sample_probe()),
        ] {
            let plan = plan_without_destination(streams, &probe, |path: &Path| {
                assert_eq!(path, Path::new(SOURCE), "the plan inspected {path:?}");
                present_file(1)
            })
            .unwrap_or_else(|error| panic!("{streams:?}: {error:?}"));
            let export = plan_streams(
                streams,
                &[boundary(0, 90_000)],
                &probe,
                &sample_preset(),
                valid_path_facts(),
            )
            .unwrap();
            assert_eq!(plan, export, "{streams:?}");
        }
    }

    #[test]
    fn a_request_with_no_destination_still_runs_the_checks_of_its_sources_and_its_streams() {
        // A source that is not there: check 5.
        let error =
            plan_without_destination(ExportStreams::VideoAndAudio, &probe_with_audio(), |_| {
                absent()
            })
            .unwrap_err();
        assert_eq!(error, ExportErrorCode::SourceNotFound);
        // Only the audio of a source with no audio stream: check 13, which ADR 061 keeps for a
        // measurement without video.
        let error = plan_without_destination(ExportStreams::AudioOnly, &sample_probe(), |_| {
            present_file(1)
        })
        .unwrap_err();
        assert_eq!(error, ExportErrorCode::SourceHasNoAudio);
    }

    // -- preflight: frame rate ------------------------------------------------------------

    #[test]
    fn a_source_frame_rate_preset_with_no_reported_rate_is_rejected() {
        let mut probe = sample_probe();
        probe.avg_frame_rate = None;
        probe.r_frame_rate = None;
        let error = plan_with(
            &[boundary(0, 1)],
            &probe,
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap_err();
        assert_eq!(error, ExportErrorCode::SourceFrameRateUnknown);
    }

    #[test]
    fn an_explicit_preset_frame_rate_needs_no_reported_rate_at_all() {
        let mut probe = sample_probe();
        probe.avg_frame_rate = None;
        probe.r_frame_rate = None;
        let mut preset = sample_preset();
        preset.frame_rate = FrameRateSetting::Rate(Rational::new(24, 1).unwrap());
        let plan = plan_with(&[boundary(0, 1)], &probe, &preset, valid_path_facts()).unwrap();
        assert_eq!(
            video(&plan).timing,
            OutputTiming::ConstantFrameRate(Rational::new(24, 1).unwrap())
        );
    }

    #[test]
    fn a_source_frame_rate_preset_falls_back_from_avg_to_r_frame_rate() {
        let mut probe = sample_probe();
        probe.avg_frame_rate = None;
        probe.r_frame_rate = Some(Rational::new(25, 1).unwrap());
        let plan = plan_with(
            &[boundary(0, 1)],
            &probe,
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap();
        assert_eq!(
            video(&plan).timing,
            OutputTiming::ConstantFrameRate(Rational::new(25, 1).unwrap())
        );
    }

    #[test]
    fn a_non_positive_explicit_frame_rate_is_rejected_with_source_frame_rate_unknown() {
        // `PlanRequest` accepts any `&Preset`, so a caller that skipped
        // `settings::validate_settings` (or a future one that never runs it) must not be
        // able to plan a `0/1` rate through to `expected_frames: Some(0)` and an `fps=0`
        // filter.
        let mut preset = sample_preset();
        preset.frame_rate = FrameRateSetting::Rate(Rational::new(0, 1).unwrap());
        let error = plan_with(
            &[boundary(0, 1)],
            &sample_probe(),
            &preset,
            valid_path_facts(),
        )
        .unwrap_err();
        assert_eq!(error, ExportErrorCode::SourceFrameRateUnknown);
    }

    // -- computation: exact duration -------------------------------------------------------

    #[test]
    fn total_duration_is_exact_for_a_1001_over_30000_time_base() {
        let mut probe = sample_probe();
        probe.video_time_base = Rational::new(1001, 30_000).unwrap();
        // Each segment spans exactly 30000 ticks, i.e. exactly 1001 seconds at this time
        // base; two of them must sum to exactly 2002 seconds, with no rounding.
        let segments = [boundary(0, 30_000), boundary(30_000, 60_000)];
        let plan = plan_with(&segments, &probe, &sample_preset(), valid_path_facts()).unwrap();
        assert_eq!(plan.total_duration, Rational::new(2002, 1).unwrap());
    }

    #[test]
    fn total_duration_preserves_request_order_across_segments() {
        let segments = [boundary(0, 90), boundary(200, 500), boundary(500, 700)];
        let plan = plan_with(
            &segments,
            &sample_probe(),
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap();
        let boundaries: Vec<(i64, i64)> = plan
            .segments
            .iter()
            .map(|segment| (segment.in_pts.value(), segment.out_pts.value()))
            .collect();
        assert_eq!(boundaries, vec![(0, 90), (200, 500), (500, 700)]);
    }

    // -- computation: expected_frames rounds per segment, not once at the end -------------

    #[test]
    fn expected_frames_rounds_each_segment_before_summing() {
        // Each segment is 2.5 seconds long at 1 frame per second: 2.5 rounds to 3 away from
        // zero, so two such segments must total 6. Rounding the 5-second total instead
        // would give exactly 5, so this proves the code truly rounds per segment.
        let mut probe = sample_probe();
        probe.video_time_base = Rational::new(1, 2).unwrap();
        let mut preset = sample_preset();
        preset.frame_rate = FrameRateSetting::Rate(Rational::new(1, 1).unwrap());
        let segments = [boundary(0, 5), boundary(5, 10)];
        let plan = plan_with(&segments, &probe, &preset, valid_path_facts()).unwrap();
        assert_eq!(video(&plan).expected_frames, Some(6));
        assert_eq!(plan.total_duration, Rational::new(5, 1).unwrap());
    }

    #[test]
    fn expected_frames_at_ntsc_rounds_each_segment_before_summing() {
        // Real NTSC: tb 1/30000, rate 30000/1001. Each segment is 501 ticks = 501/30000 s;
        // at this rate that is 501/1001 frames per segment (~0.5005), which rounds up to 1
        // per segment for three segments, summing to 3. Rounding the 1503-tick total
        // instead gives 1503/1001 frames (~1.5025), which rounds to 2 -- a different, and
        // wrong, answer.
        let mut probe = sample_probe();
        probe.video_time_base = Rational::new(1, 30_000).unwrap();
        let mut preset = sample_preset();
        preset.frame_rate = FrameRateSetting::Rate(Rational::new(30_000, 1001).unwrap());
        let segments = [boundary(0, 501), boundary(501, 1002), boundary(1002, 1503)];
        let plan = plan_with(&segments, &probe, &preset, valid_path_facts()).unwrap();
        assert_eq!(video(&plan).expected_frames, Some(3));
    }

    #[test]
    fn a_plan_shorter_than_half_a_frame_has_one_frame_in_its_first_segment() {
        // At 10 frames per second, 3000 ticks at 1/90000 are a third of a frame. A plan of no frame
        // made ffmpeg write a file without a picture (ADR 100).
        let source = video_probe(1920, 1080, None, 0, Some((30, 1)));
        let mut preset = sample_preset();
        preset.frame_rate = FrameRateSetting::Rate(Rational::new(10, 1).unwrap());
        let frames = |pieces: &[SegmentBoundary]| {
            let streams = ExportStreams::VideoOnly;
            let sources = std::slice::from_ref(&source);
            let plan = plan_sources(streams, sources, pieces, &preset).unwrap();
            let frames: Vec<(Option<u64>, bool)> = plan
                .segments
                .iter()
                .map(|one| (one.frames, one.rounds_end_up))
                .collect();
            (frames, plan.expected_frames())
        };
        let short = |start: i64| piece(0, start, start + 3_000);
        assert_eq!(frames(&[short(0)]), (vec![(Some(1), true)], Some(1)));
        assert_eq!(
            frames(&[short(9_000), short(0)]),
            (vec![(Some(1), true), (Some(0), false)], Some(1))
        );
        // A plan that has a frame anyway keeps the count of each segment.
        assert_eq!(
            frames(&[short(0), piece(0, 90_000, 180_000)]),
            (vec![(Some(0), false), (Some(10), false)], Some(10))
        );
    }

    #[test]
    fn a_segment_in_milliseconds_rounds_its_end_up_when_one_tick_less_takes_a_frame() {
        // 60 fps to 30 fps. The clip ends at 2000 ms, and ffmpeg can end its video at 1999 ms.
        let mut source = video_probe(1920, 1080, None, 0, Some((60, 1)));
        let mut preset = sample_preset();
        preset.frame_rate = FrameRateSetting::Rate(Rational::new(30, 1).unwrap());
        let mut ends = |per_second: i64| {
            source.video_time_base = Rational::new(1, per_second).unwrap();
            [1_983, 1_967, 1_950, 1_933, 1_917, 1_900, 1_883].map(|start| {
                let sources = std::slice::from_ref(&source);
                let ticks = per_second / 1_000;
                let pieces = [piece(0, start * ticks, 2_000 * ticks)];
                let plan =
                    plan_sources(ExportStreams::VideoOnly, sources, &pieces, &preset).unwrap();
                (plan.segments[0].frames, plan.segments[0].rounds_end_up)
            })
        };
        let expected = [
            // One frame needs only the first picture.
            (Some(1), true),
            (Some(1), true),
            // 1.5 frames, and 1.47 for ffmpeg.
            (Some(2), true),
            (Some(2), false),
            // 2.49 frames, which rounds down in both.
            (Some(2), false),
            (Some(3), false),
            // 3.51 frames, and 3.48 for ffmpeg.
            (Some(4), true),
        ];
        assert_eq!(ends(1_000), expected);
        // A finer time base holds the length of a picture.
        let rounded = ends(90_000).map(|(_, rounds_end_up)| rounds_end_up);
        assert_eq!(rounded, [true, true, false, false, false, false, false]);
    }

    #[test]
    fn a_rate_with_many_digits_has_a_frame_count_for_each_length() {
        // 9.999 s at this rate is a fraction that a `Rational` cannot hold, and 10 s is not.
        let mut source = video_probe(1920, 1080, None, 0, Some((30, 1)));
        source.video_time_base = Rational::new(1, 1_000).unwrap();
        let rate = Rational::new(2_997_002_997_002_997, 100_000_000_000_000).unwrap();
        let shorter = Rational::new(9_999, 1_000).unwrap();
        assert_eq!(shorter.mul(rate), None);
        assert_eq!(rounded_frames(shorter, rate), Some(300));
        let mut preset = sample_preset();
        preset.frame_rate = FrameRateSetting::Rate(rate);
        for end in [10_000, 9_999] {
            let sources = std::slice::from_ref(&source);
            let pieces = [piece(0, 0, end)];
            let plan = plan_sources(ExportStreams::VideoOnly, sources, &pieces, &preset).unwrap();
            assert_eq!(plan.segments[0].frames, Some(300), "{end}");
            assert!(!plan.segments[0].rounds_end_up, "{end}");
        }
    }

    #[test]
    fn the_video_lead_is_a_quarter_of_a_second_in_the_ticks_of_each_source() {
        let lead = |num, den| video_lead_ticks(Rational::new(num, den).unwrap());
        assert_eq!(lead(1, 1_000), Some(250));
        assert_eq!(lead(1, 12_800), Some(3_200));
        assert_eq!(lead(1, 90_000), Some(22_500));
        // It rounds up, so it never is less than a quarter of a second.
        assert_eq!(lead(1, 30), Some(8));
        assert_eq!(lead(1_001, 30_000), Some(8));
        assert_eq!(lead(1, 1), Some(1));
        assert_eq!(lead(0, 1), None);
        assert_eq!(lead(-1, 1_000), None);

        let mut other = video_probe(1920, 1080, None, 0, Some((30, 1)));
        other.video_time_base = Rational::new(1, 1_000).unwrap();
        let plan = plan_sources(
            ExportStreams::VideoOnly,
            &[video_probe(1920, 1080, None, 0, Some((30, 1))), other],
            &[piece(0, 0, 90_000), piece(1, 0, 1_000)],
            &sample_preset(),
        )
        .unwrap();
        let leads: Vec<i64> = plan
            .sources
            .iter()
            .map(|one| one.video_lead_ticks)
            .collect();
        assert_eq!(leads, vec![22_500, 250]);
    }

    // -- computation: seek, clamped and unclamped -----------------------------------------

    #[test]
    fn a_seek_that_would_go_negative_clamps_to_none_and_a_positive_seek_survives() {
        let mut probe = sample_probe();
        probe.video_time_base = Rational::new(1, 1).unwrap();
        probe.format_start_time = Some(Rational::new(10, 1).unwrap());
        // Segment 1: in_pts=3s. 3 - 10 - 5 margin = -12, clamps to zero -> None.
        // Segment 2: in_pts=20s. 20 - 10 - 5 margin = 5 -> Some(5).
        let segments = [boundary(3, 4), boundary(20, 21)];
        let plan = plan_with(&segments, &probe, &sample_preset(), valid_path_facts()).unwrap();
        assert_eq!(plan.segments[0].seek_seconds, None);
        assert_eq!(
            plan.segments[1].seek_seconds,
            Some(Rational::new(5, 1).unwrap())
        );
    }

    #[test]
    fn a_missing_format_start_time_is_treated_as_zero() {
        let mut probe = sample_probe();
        probe.video_time_base = Rational::new(1, 1).unwrap();
        probe.format_start_time = None;
        // in_pts = 20s, no format start time, margin 5 -> 15.
        let plan = plan_with(
            &[boundary(20, 21)],
            &probe,
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap();
        assert_eq!(
            plan.segments[0].seek_seconds,
            Some(Rational::new(15, 1).unwrap())
        );
    }

    #[test]
    fn a_seek_of_exactly_zero_is_none_not_some_zero() {
        // Measurement 7 of ADR 014: a trailing `-ss 0` must never be emitted. This is the
        // exact boundary that decides whether the argument builder omits `-ss` at all.
        let mut probe = sample_probe();
        probe.video_time_base = Rational::new(1, 1).unwrap();
        probe.format_start_time = Some(Rational::new(10, 1).unwrap());
        // in_pts = 15s: 15 - 10 - 5 margin = 0 exactly.
        let plan = plan_with(
            &[boundary(15, 16)],
            &probe,
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap();
        assert_eq!(plan.segments[0].seek_seconds, None);
    }

    #[test]
    fn a_tiny_positive_seek_survives_clamping() {
        let mut probe = sample_probe();
        probe.video_time_base = Rational::new(1, 30_000).unwrap();
        probe.format_start_time = None;
        // in_pts = 150001 ticks: 150001/30000 - 0 - 150000/30000 (margin) = 1/30000, a
        // sub-tick-of-a-second positive value that must survive the clamp as `Some`.
        let plan = plan_with(
            &[boundary(150_001, 150_002)],
            &probe,
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap();
        assert_eq!(
            plan.segments[0].seek_seconds,
            Some(Rational::new(1, 30_000).unwrap())
        );
    }

    #[test]
    fn a_negative_format_start_time_is_subtracted_correctly() {
        // ADR 002 permits a negative reported time, and `probe::parse_format_start_time`
        // already parses one; this proves the seek arithmetic treats "subtract a negative"
        // as "add" rather than mishandling the sign.
        let mut probe = sample_probe();
        probe.video_time_base = Rational::new(1, 1).unwrap();
        probe.format_start_time = Some(Rational::new(-2, 1).unwrap());
        // in_pts = 10s: 10 - (-2) - 5 margin = 7.
        let plan = plan_with(
            &[boundary(10, 11)],
            &probe,
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap();
        assert_eq!(
            plan.segments[0].seek_seconds,
            Some(Rational::new(7, 1).unwrap())
        );
    }

    // -- computation: the seek of an input of several pieces -----------------------------------

    #[test]
    fn input_seek_seconds_uses_the_earliest_segment_by_in_pts_not_array_order() {
        // Concat order deliberately reverses source order here: the first segment in the
        // array starts later in the source than the second. A naive implementation that
        // reused `segments[0].seek_seconds` for an input of both pieces would seek to
        // 5 seconds in, skipping past the second segment's material, which starts at 1
        // second.
        let mut probe = sample_probe();
        probe.video_time_base = Rational::new(1, 90_000).unwrap();
        let segments = [boundary(900_000, 1_800_000), boundary(90_000, 180_000)];
        let plan = plan_with(&segments, &probe, &sample_preset(), valid_path_facts()).unwrap();
        assert_eq!(
            plan.segments[0].seek_seconds,
            Some(Rational::new(5, 1).unwrap())
        );
        assert_eq!(plan.segments[1].seek_seconds, None);
        assert_eq!(plan.input_seek_seconds(&[0, 1]), None);
    }

    // -- computation: audio ticks ----------------------------------------------------------

    #[test]
    fn audio_ticks_round_correctly_at_44100_hz() {
        let mut probe = sample_probe();
        probe.video_time_base = Rational::new(1, 30_000).unwrap();
        probe.audio = Some(AudioProbe {
            index: 1,
            codec: Some("aac".to_owned()),
            sample_rate: Some(44_100),
            channels: Some(2),
            start_time: None,
            duration: None,
            tagged_end: None,
            channel_layout: None,
            reported_packets: None,
            holds_no_packets: false,
            time_base: None,
        });
        // 1001 ticks * 1/30000 s = 1001/30000 s; * 44100 = 44144100/30000 = 1471.47,
        // which rounds to 1471.
        let plan = plan_with(
            &[boundary(0, 1001)],
            &probe,
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap();
        assert_eq!(
            plan.audio,
            Some(PlannedAudio {
                output_sample_rate: 48_000,
                output_channels: AudioChannels::Stereo,
                output_layout: Some("stereo".to_owned()),
                channel_count: Some(2),
                absent_layout: "stereo".to_owned(),
                encoder: "aac".to_owned(),
                bitrate: None,
                options: vec![],
                gain_tenths_db: 0,
                // Every segment is expected for its whole length.
                expected_duration: Rational::new(1001, 30_000).unwrap(),
            })
        );
        assert_eq!(
            plan.sources[0].audio,
            Some(SourceAudio {
                stream_index: 1,
                sample_rate: 44_100,
                silence_layout: None,
                front: None,
                drops_calculated_times: false,
            })
        );
        assert_eq!(plan.segments[0].audio_in_tick, Some(0));
        assert_eq!(plan.segments[0].audio_out_tick, Some(1471));
    }

    #[test]
    fn audio_ticks_round_correctly_at_48000_hz() {
        let mut probe = sample_probe();
        probe.video_time_base = Rational::new(1, 30_000).unwrap();
        probe.audio = Some(AudioProbe {
            index: 2,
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
        });
        // 1001 ticks * 1/30000 s = 1001/30000 s; * 48000 = 48048000/30000 = 1601.6,
        // which rounds to 1602.
        let plan = plan_with(
            &[boundary(0, 1001)],
            &probe,
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap();
        assert_eq!(
            plan.audio,
            Some(PlannedAudio {
                output_sample_rate: 48_000,
                output_channels: AudioChannels::Stereo,
                output_layout: Some("stereo".to_owned()),
                channel_count: Some(2),
                absent_layout: "stereo".to_owned(),
                encoder: "aac".to_owned(),
                bitrate: None,
                options: vec![],
                gain_tenths_db: 0,
                // Every segment is expected for its whole length.
                expected_duration: Rational::new(1001, 30_000).unwrap(),
            })
        );
        assert_eq!(
            plan.sources[0].audio,
            Some(SourceAudio {
                stream_index: 2,
                sample_rate: 48_000,
                silence_layout: None,
                front: None,
                drops_calculated_times: false,
            })
        );
        assert_eq!(plan.segments[0].audio_in_tick, Some(0));
        assert_eq!(plan.segments[0].audio_out_tick, Some(1602));
    }

    #[test]
    fn audio_ticks_use_the_absolute_source_pts_origin_not_video_start_pts_or_format_start_time() {
        // ADR 014's own reference fixture: tb 1/12800, video starts at PTS 128000 (10.0s).
        // This is the load-bearing regression test for the audio-tick conversion: at
        // in_pts=128000 the absolute PTS-to-seconds conversion, a
        // `video_start_pts`-relative conversion, and a `format_start_time`-relative
        // conversion all diverge hugely at 48000 Hz (480000 vs 0 vs 1115), so a
        // reimplementation that subtracts either origin before converting to ticks fails
        // this test -- even though it could pass every other audio-tick test here, where
        // `in_pts` starts at (or near) zero and every origin collapses to the same value.
        let mut probe = sample_probe();
        probe.video_time_base = Rational::new(1, 12_800).unwrap();
        probe.video_start_pts = Some(Pts::new(128_000));
        probe.format_start_time = Some(Rational::from_decimal_str("9.97678").unwrap());
        probe.audio = Some(AudioProbe {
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
        });
        let plan = plan_with(
            &[boundary(128_000, 140_800)],
            &probe,
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap();
        assert_eq!(plan.segments[0].audio_in_tick, Some(480_000));
        assert_eq!(plan.segments[0].audio_out_tick, Some(528_000));
    }

    #[test]
    fn a_source_with_no_audio_yields_no_audio_and_no_ticks() {
        let probe = sample_probe();
        assert!(probe.audio.is_none());
        let plan = plan_with(
            &[boundary(0, 1001)],
            &probe,
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap();
        assert_eq!(plan.audio, None);
        assert_eq!(plan.segments[0].audio_in_tick, None);
        assert_eq!(plan.segments[0].audio_out_tick, None);
    }

    #[test]
    fn audio_present_but_with_no_reported_sample_rate_refuses_the_whole_plan() {
        let mut probe = sample_probe();
        probe.audio = Some(AudioProbe {
            index: 1,
            codec: Some("ac3".to_owned()),
            sample_rate: None,
            channels: Some(6),
            start_time: None,
            duration: None,
            tagged_end: None,
            channel_layout: None,
            reported_packets: None,
            holds_no_packets: false,
            time_base: None,
        });
        let error = plan_with(
            &[boundary(0, 1001)],
            &probe,
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap_err();
        // No usable sample rate means no exact way to cut this audio at all (ADR 014
        // forbids the imprecise `atrim` start/end fallback). Planning the track away
        // instead would export a video-only file for a source the preview played with
        // sound, and report nothing, so the preflight refuses the export here.
        assert_eq!(error, ExportErrorCode::SourceAudioRateUnknown);
    }

    // -- computation: the ADR 023 audio output format -------------------------------------

    /// A probe with a 44100 Hz, six-channel audio stream at index 1: a rate that is not 48000
    /// and a layout that is not stereo, so neither legacy value can pass for the source's own.
    fn probe_with_44100_hz_surround_audio() -> MediaProbe {
        let mut probe = sample_probe();
        probe.video_time_base = Rational::new(1, 30_000).unwrap();
        probe.audio = Some(AudioProbe {
            index: 1,
            codec: Some("ac3".to_owned()),
            sample_rate: Some(44_100),
            channels: Some(6),
            start_time: None,
            duration: None,
            tagged_end: None,
            channel_layout: None,
            reported_packets: None,
            holds_no_packets: false,
            time_base: None,
        });
        probe
    }

    #[test]
    fn a_source_sample_rate_resolves_to_the_source_streams_own_rate() {
        // The graph must render a number, so `source` is resolved here rather than there. The
        // tick unit is untouched: it is the source rate whatever the preset asks for.
        let mut preset = sample_preset();
        preset.audio_sample_rate = AudioSampleRateSetting::Source;
        preset.audio_channels = AudioChannels::Source;
        let plan = plan_with(
            &[boundary(0, 1001)],
            &probe_with_44100_hz_surround_audio(),
            &preset,
            valid_path_facts(),
        )
        .unwrap();
        assert_eq!(
            plan.audio,
            Some(PlannedAudio {
                output_sample_rate: 44_100,
                output_channels: AudioChannels::Source,
                output_layout: None,
                channel_count: Some(6),
                // The silence of a source without audio would take the layout of the stream,
                // six channels without a plain name here.
                absent_layout: "6c".to_owned(),
                encoder: "aac".to_owned(),
                bitrate: None,
                options: vec![],
                gain_tenths_db: 0,
                // Every segment is expected for its whole length.
                expected_duration: Rational::new(1001, 30_000).unwrap(),
            })
        );
        assert_eq!(
            plan.sources[0].audio,
            Some(SourceAudio {
                stream_index: 1,
                sample_rate: 44_100,
                silence_layout: None,
                front: None,
                drops_calculated_times: false,
            })
        );
        assert_eq!(plan.segments[0].audio_out_tick, Some(1471));
    }

    #[test]
    fn a_fixed_sample_rate_and_channel_choice_reach_the_plan_and_leave_the_ticks_alone() {
        for (sample_rate, channels) in [
            (96_000, AudioChannels::Mono),
            (48_000, AudioChannels::Stereo),
            (8_000, AudioChannels::Source),
        ] {
            let mut preset = sample_preset();
            preset.audio_sample_rate = AudioSampleRateSetting::Fixed(sample_rate);
            preset.audio_channels = channels;
            let plan = plan_with(
                &[boundary(0, 1001)],
                &probe_with_44100_hz_surround_audio(),
                &preset,
                valid_path_facts(),
            )
            .unwrap();
            let audio = plan.audio.expect("the probe reports audio");
            assert_eq!(plan.sources[0].audio.as_ref().unwrap().sample_rate, 44_100);
            assert_eq!(audio.output_sample_rate, sample_rate);
            assert_eq!(audio.output_channels, channels);
            // Still 1471 at the source's 44100 Hz, not 1602 at 48000 or any other output rate.
            assert_eq!(plan.segments[0].audio_out_tick, Some(1471));
        }
    }

    #[test]
    fn the_preset_audio_bitrate_is_copied_verbatim() {
        for bitrate in [None, Some(8), Some(320), Some(1536)] {
            let mut preset = sample_preset();
            preset.audio_bitrate = bitrate;
            let plan = plan_with(
                &[boundary(0, 1001)],
                &probe_with_44100_hz_surround_audio(),
                &preset,
                valid_path_facts(),
            )
            .unwrap();
            assert_eq!(
                plan.audio.expect("the probe reports audio").bitrate,
                bitrate
            );
        }
    }

    #[test]
    fn a_preset_without_the_adr_023_keys_plans_the_legacy_48000_hz_stereo_output() {
        // What an older settings document deserializes to, planned against a source that is
        // neither 48000 Hz nor stereo: the output must still be 48000 Hz stereo with no bitrate,
        // which is what every export wrote before ADR 023.
        let legacy: Preset = serde_json::from_value(serde_json::json!({
            "id": "preset-1",
            "name": "Test preset",
            "container": "mp4",
            "videoEncoder": "libx264",
            "audioEncoder": "aac",
            "quality": {"kind": "crf", "value": 20},
            "resolution": "source",
            "frameRate": "source",
        }))
        .unwrap();
        let plan = plan_with(
            &[boundary(0, 1001)],
            &probe_with_44100_hz_surround_audio(),
            &legacy,
            valid_path_facts(),
        )
        .unwrap();
        let audio = plan.audio.expect("the probe reports audio");
        assert_eq!(audio.output_sample_rate, 48_000);
        assert_eq!(audio.output_channels, AudioChannels::Stereo);
        assert_eq!(audio.bitrate, None);
    }

    #[test]
    fn a_negative_in_pts_yields_a_correctly_signed_seek_and_audio_tick() {
        // ADR 002 permits a source to start at a negative PTS (`Pts` holds the full signed
        // `i64` range), and `probe.rs` accepts a negative `start_pts`. A segment's own
        // `in_pts` can therefore be negative too; this proves both derived values keep the
        // correct sign rather than, say, taking an absolute value.
        let mut probe = sample_probe();
        probe.video_time_base = Rational::new(1, 1).unwrap();
        probe.format_start_time = None;
        probe.audio = Some(AudioProbe {
            index: 0,
            codec: Some("aac".to_owned()),
            sample_rate: Some(2),
            channels: Some(1),
            start_time: None,
            duration: None,
            tagged_end: None,
            channel_layout: None,
            reported_packets: None,
            holds_no_packets: false,
            time_base: None,
        });
        // in_pts = -3s: seek = -3 - 0 - 5 margin = -8, clamps to None.
        // audio_in_tick = round(-3s * 2 Hz) = -6.
        let plan = plan_with(
            &[boundary(-3, 1)],
            &probe,
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap();
        assert_eq!(plan.segments[0].seek_seconds, None);
        assert_eq!(plan.segments[0].audio_in_tick, Some(-6));
    }

    // -- computation: resolution ------------------------------------------------------------

    #[test]
    fn a_source_resolution_preset_carries_no_resolution_override() {
        let plan = plan_with(
            &[boundary(0, 1)],
            &sample_probe(),
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap();
        assert_eq!(video(&plan).canvas, None);
    }

    #[test]
    fn a_custom_resolution_preset_carries_its_explicit_dimensions() {
        let mut preset = sample_preset();
        preset.resolution = ResolutionSetting::Custom(Resolution { w: 1280, h: 720 });
        let plan = plan_with(
            &[boundary(0, 1)],
            &sample_probe(),
            &preset,
            valid_path_facts(),
        )
        .unwrap();
        assert_eq!(video(&plan).canvas, Some(Resolution { w: 1280, h: 720 }));
    }

    // -- computation: the video part -------------------------------------------------------

    #[test]
    fn every_plan_carries_video_with_the_presets_own_settings() {
        // The plan has an optional video part, and `build_plan` fills it every time: for a
        // source without audio, and for one with audio. Every field is the preset's or the
        // probe's own, resolved once here.
        let mut probe = sample_probe();
        probe.video_stream_index = 3;
        let mut preset = sample_preset();
        preset.video_encoder = "hevc_videotoolbox".to_owned();
        preset.quality = Quality {
            kind: QualityKind::Bitrate,
            value: 8_000,
        };
        let expected = PlannedVideo {
            timing: OutputTiming::ConstantFrameRate(Rational::new(30, 1).unwrap()),
            canvas: None,
            encoder: "hevc_videotoolbox".to_owned(),
            quality: Quality {
                kind: QualityKind::Bitrate,
                value: 8_000,
            },
            // 90000 ticks at 1/90000 is one second, at 30 frames per second.
            pixel_format: "yuv420p".to_owned(),
            options: vec![],
            expected_frames: Some(30),
        };

        let silent =
            plan_with(&[boundary(0, 90_000)], &probe, &preset, valid_path_facts()).unwrap();
        assert_eq!(silent.audio, None);
        assert_eq!(silent.video.as_ref(), Some(&expected));
        assert_eq!(silent.sources[0].video_stream_index, 3);
        assert_eq!(silent.expected_frames(), Some(30));

        probe.audio = Some(AudioProbe {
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
        });
        let with_audio =
            plan_with(&[boundary(0, 90_000)], &probe, &preset, valid_path_facts()).unwrap();
        assert!(with_audio.audio.is_some());
        assert_eq!(with_audio.video.as_ref(), Some(&expected));
        assert_eq!(with_audio.expected_frames(), Some(30));
    }

    // -- the stream choice -----------------------------------------------------------------

    /// A probe with a 48000 Hz stereo audio stream at index 1, beside the sample video.
    fn probe_with_audio() -> MediaProbe {
        let mut probe = sample_probe();
        probe.audio = Some(AudioProbe {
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
        });
        probe
    }

    /// A probe whose audio stream reports no sample rate.
    fn probe_with_unknown_audio_rate() -> MediaProbe {
        let mut probe = sample_probe();
        probe.audio = Some(AudioProbe {
            index: 1,
            codec: Some("ac3".to_owned()),
            sample_rate: None,
            channels: Some(6),
            start_time: None,
            duration: None,
            tagged_end: None,
            channel_layout: None,
            reported_packets: None,
            holds_no_packets: false,
            time_base: None,
        });
        probe
    }

    #[test]
    fn video_and_audio_plans_both_parts_as_every_export_did_before_the_choice() {
        // The default choice. `plan_with` plans it, so every other test in this module is a
        // test of this choice too; this one states the two parts side by side.
        let plan = plan_streams(
            ExportStreams::VideoAndAudio,
            &[boundary(0, 90_000)],
            &probe_with_audio(),
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap();
        assert!(plan.video.is_some());
        assert!(plan.audio.is_some());
        assert_eq!(
            plan.sources[0]
                .audio
                .as_ref()
                .map(|audio| audio.stream_index),
            Some(1)
        );
        assert_eq!(plan.expected_frames(), Some(30));
        assert_eq!(plan.segments[0].audio_out_tick, Some(48_000));
    }

    #[test]
    fn audio_only_plans_the_audio_part_and_no_video_part() {
        let segments = [boundary(900_000, 990_000), boundary(90_000, 180_000)];
        let both = plan_streams(
            ExportStreams::VideoAndAudio,
            &segments,
            &probe_with_audio(),
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap();
        let audio_only = plan_streams(
            ExportStreams::AudioOnly,
            &segments,
            &probe_with_audio(),
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap();

        assert_eq!(audio_only.video, None);
        // No video part, so no frame count to predict or to check.
        assert_eq!(audio_only.expected_frames(), None);
        // Everything that does not belong to the video part is the plan of both parts: the
        // audio, every segment with its seek and its ticks, the container, and the duration. The
        // frame count of each segment belongs to the video part.
        assert_eq!(audio_only.audio, both.audio);
        let without_frames: Vec<PlannedSegment> = both
            .segments
            .iter()
            .map(|segment| PlannedSegment {
                frames: None,
                ..segment.clone()
            })
            .collect();
        assert_eq!(audio_only.segments, without_frames);
        assert_eq!(audio_only.container, both.container);
        assert_eq!(audio_only.total_duration, Rational::new(2, 1).unwrap());
        assert_eq!(audio_only.total_duration, both.total_duration);
    }

    #[test]
    fn audio_only_of_a_source_without_audio_is_refused_with_source_has_no_audio() {
        let error = plan_streams(
            ExportStreams::AudioOnly,
            &[boundary(0, 90_000)],
            &sample_probe(),
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap_err();
        assert_eq!(error, ExportErrorCode::SourceHasNoAudio);
    }

    #[test]
    fn the_missing_audio_check_comes_after_the_path_checks() {
        // Check 13 sits in the stream checks, behind every path check: a source that is not
        // there is reported as missing, not as a source without audio.
        let mut facts = valid_path_facts();
        facts.insert(PathBuf::from(SOURCE), absent());
        let error = plan_streams(
            ExportStreams::AudioOnly,
            &[boundary(0, 90_000)],
            &sample_probe(),
            &sample_preset(),
            facts,
        )
        .unwrap_err();
        assert_eq!(error, ExportErrorCode::SourceNotFound);

        let mut facts = valid_path_facts();
        facts.insert(PathBuf::from(DESTINATION), present_read_only_file(7));
        let error = plan_streams(
            ExportStreams::AudioOnly,
            &[boundary(0, 90_000)],
            &sample_probe(),
            &sample_preset(),
            facts,
        )
        .unwrap_err();
        assert_eq!(error, ExportErrorCode::OutputReadOnly);
    }

    #[test]
    fn audio_only_still_refuses_an_audio_stream_with_no_sample_rate() {
        // The audio part needs the rate exactly as before: it is the unit of the ticks.
        let error = plan_streams(
            ExportStreams::AudioOnly,
            &[boundary(0, 90_000)],
            &probe_with_unknown_audio_rate(),
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap_err();
        assert_eq!(error, ExportErrorCode::SourceAudioRateUnknown);
    }

    #[test]
    fn audio_only_needs_no_frame_rate() {
        // A source whose frame rate is unknown cannot export video, and it can still export its
        // audio: the audio part times no frames. A preset rate of zero is ignored the same way.
        let mut probe = probe_with_audio();
        probe.avg_frame_rate = None;
        probe.r_frame_rate = None;
        for frame_rate in [
            FrameRateSetting::Source,
            FrameRateSetting::Rate(Rational::new(0, 1).unwrap()),
        ] {
            let mut preset = sample_preset();
            preset.frame_rate = frame_rate;
            let plan = plan_streams(
                ExportStreams::AudioOnly,
                &[boundary(0, 90_000)],
                &probe,
                &preset,
                valid_path_facts(),
            )
            .unwrap();
            assert_eq!(plan.video, None);
            assert!(plan.audio.is_some());
        }

        // The same source and preset refuse an export that writes video.
        let error = plan_streams(
            ExportStreams::VideoAndAudio,
            &[boundary(0, 90_000)],
            &probe,
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap_err();
        assert_eq!(error, ExportErrorCode::SourceFrameRateUnknown);
    }

    #[test]
    fn video_only_plans_no_audio_part_and_no_audio_ticks() {
        let plan = plan_streams(
            ExportStreams::VideoOnly,
            &[boundary(0, 90_000)],
            &probe_with_audio(),
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap();
        assert_eq!(plan.audio, None);
        assert_eq!(plan.segments[0].audio_in_tick, None);
        assert_eq!(plan.segments[0].audio_out_tick, None);
        assert_eq!(plan.expected_frames(), Some(30));

        // The video part is the one an export of both parts plans.
        let both = plan_streams(
            ExportStreams::VideoAndAudio,
            &[boundary(0, 90_000)],
            &probe_with_audio(),
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap();
        assert_eq!(plan.video, both.video);
        assert_eq!(plan.total_duration, both.total_duration);
    }

    #[test]
    fn video_only_accepts_a_source_without_audio_and_one_whose_audio_rate_is_unknown() {
        // Neither condition can affect a file without sound. Check 14 refuses the second one
        // for every export that writes audio, and a video-only export never reads the stream.
        for probe in [sample_probe(), probe_with_unknown_audio_rate()] {
            let plan = plan_streams(
                ExportStreams::VideoOnly,
                &[boundary(0, 90_000)],
                &probe,
                &sample_preset(),
                valid_path_facts(),
            )
            .unwrap();
            assert_eq!(plan.audio, None);
            assert_eq!(plan.expected_frames(), Some(30));
        }
    }

    #[test]
    fn video_only_still_refuses_an_unknown_frame_rate() {
        let mut probe = probe_with_audio();
        probe.avg_frame_rate = None;
        probe.r_frame_rate = None;
        let error = plan_streams(
            ExportStreams::VideoOnly,
            &[boundary(0, 90_000)],
            &probe,
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap_err();
        assert_eq!(error, ExportErrorCode::SourceFrameRateUnknown);
    }

    #[test]
    fn no_stream_choice_plans_an_export_with_neither_part() {
        // The graph and the argument builder both reject a plan with neither part. The
        // planner is the place that keeps one from existing: every choice either plans a part
        // or refuses.
        for streams in [
            ExportStreams::VideoAndAudio,
            ExportStreams::VideoOnly,
            ExportStreams::AudioOnly,
        ] {
            for probe in [sample_probe(), probe_with_audio()] {
                let has_audio = probe.audio.is_some();
                match plan_streams(
                    streams,
                    &[boundary(0, 90_000)],
                    &probe,
                    &sample_preset(),
                    valid_path_facts(),
                ) {
                    Ok(plan) => {
                        assert!(plan.video.is_some() || plan.audio.is_some());
                        assert_eq!(plan.video.is_some(), streams.writes_video());
                        assert_eq!(plan.audio.is_some(), streams.writes_audio() && has_audio);
                    }
                    Err(error) => {
                        assert_eq!(
                            (streams, has_audio, error),
                            (
                                ExportStreams::AudioOnly,
                                false,
                                ExportErrorCode::SourceHasNoAudio
                            )
                        );
                    }
                }
            }
        }
    }

    // -- the extent of the source audio -----------------------------------------------------

    /// [`probe_with_audio`] with an audio stream that starts at `start` seconds and runs for
    /// `length` seconds, either side unknown when `None`.
    fn probe_with_audio_extent(start: Option<&str>, length: Option<&str>) -> MediaProbe {
        let mut probe = probe_with_audio();
        let audio = probe.audio.as_mut().unwrap();
        audio.start_time = start.map(|text| Rational::from_decimal_str(text).unwrap());
        audio.duration = length.map(|text| Rational::from_decimal_str(text).unwrap());
        probe
    }

    /// A segment from `from` to `to` seconds, at the sample probe's time base of 1/90000.
    fn seconds_boundary(from: &str, to: &str) -> SegmentBoundary {
        let ticks = |text: &str| {
            let value = Rational::from_decimal_str(text)
                .unwrap()
                .mul(Rational::new(90_000, 1).unwrap())
                .unwrap();
            assert_eq!(value.den(), 1, "{text} s is a whole number of ticks");
            value.num()
        };
        boundary(ticks(from), ticks(to))
    }

    /// The expected audio of an audio-only export of `segments` from `probe`.
    fn expected_audio(probe: &MediaProbe, segments: &[SegmentBoundary]) -> (Rational, Rational) {
        let plan = plan_streams(
            ExportStreams::AudioOnly,
            segments,
            probe,
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap();
        (
            plan.audio
                .expect("audio only plans audio")
                .expected_duration,
            plan.total_duration,
        )
    }

    fn decimal(text: &str) -> Rational {
        Rational::from_decimal_str(text).unwrap()
    }

    #[test]
    fn an_audio_only_export_expects_its_whole_planned_duration_whatever_the_audio_reaches() {
        // Every audio chain of a graph without video ends at the length of its segment
        // (`graph::audio_end_pad`, ADR 014 measurement 23), and the gap fill starts it at the In
        // point. So the extent of the source audio no longer shortens what an audio-only export
        // writes: a late start is filled in front of the first sample, and the part of a segment
        // after the last sample, or a segment the audio does not reach at all, is padded.
        let cases = [
            // The audio covers every segment.
            (
                vec![seconds_boundary("0", "2"), seconds_boundary("60", "62.5")],
                (Some("0"), Some("130")),
                "4.5",
            ),
            // A recording that opened the microphone 0.3 s after the camera.
            (
                vec![seconds_boundary("0", "2"), seconds_boundary("60", "62")],
                (Some("0.3"), Some("129.7")),
                "4",
            ),
            // [0, 0.2) ends before the first sample, and [0.1, 0.4) reaches it.
            (
                vec![
                    seconds_boundary("0", "0.2"),
                    seconds_boundary("60", "62"),
                    seconds_boundary("0.1", "0.4"),
                ],
                (Some("0.3"), Some("129.7")),
                "2.5",
            ),
            // One segment reaches past both ends of the audio.
            (
                vec![seconds_boundary("0", "130")],
                (Some("0.3"), Some("128.7")),
                "130",
            ),
            // A phone recording whose audio stops 1 s before its video, with one segment wholly
            // after the end.
            (
                vec![
                    seconds_boundary("128", "130"),
                    seconds_boundary("60", "61"),
                    seconds_boundary("129.3", "129.9"),
                ],
                (Some("0"), Some("129")),
                "3.6",
            ),
            // Every segment lies after the end of the audio. The plan refused this before the
            // pad, because the export wrote an empty file that a check against 0 s passed. It
            // now writes silence for the whole duration, as the export with video does.
            (
                vec![
                    seconds_boundary("129.2", "129.8"),
                    seconds_boundary("129.5", "130"),
                ],
                (Some("0"), Some("129")),
                "1.1",
            ),
            // The probe reports one side of the extent, or neither.
            (
                vec![seconds_boundary("0", "0.2"), seconds_boundary("128", "130")],
                (Some("0.3"), None),
                "2.2",
            ),
            (
                vec![seconds_boundary("0", "0.2"), seconds_boundary("128", "130")],
                (None, Some("129")),
                "2.2",
            ),
            (
                vec![seconds_boundary("0", "0.2"), seconds_boundary("128", "130")],
                (None, None),
                "2.2",
            ),
        ];
        for (segments, (start, length), total) in cases {
            let (expected, planned) =
                expected_audio(&probe_with_audio_extent(start, length), &segments);
            assert_eq!(planned, decimal(total), "{start:?} {length:?}");
            assert_eq!(expected, planned, "{start:?} {length:?}");
        }
    }

    #[test]
    fn a_very_short_export_without_video_expects_the_least_length_of_its_file() {
        // ADR 109: 9 ms and 64 samples at least. One tick is 1/90000 s.
        let expect = |streams, rate: u32, ticks: i64| {
            let mut preset = sample_preset();
            preset.audio_sample_rate = AudioSampleRateSetting::Fixed(rate);
            let plan = plan_streams(
                streams,
                &[boundary(0, ticks)],
                &probe_with_audio(),
                &preset,
                valid_path_facts(),
            )
            .unwrap();
            assert_eq!(plan.total_duration, Rational::new(ticks, 90_000).unwrap());
            plan.audio.unwrap().expected_duration
        };
        let ms = |count| Rational::new(count, 1_000).unwrap();
        for (rate, ticks, expected) in [
            (48_000, 900, ms(10)),
            (48_000, 809, ms(9)),
            (48_000, 1, ms(9)),
            (100, 900, ms(640)),
            (100, 57_600, ms(640)),
            (100, 90_000, ms(1_000)),
        ] {
            assert_eq!(expect(ExportStreams::AudioOnly, rate, ticks), expected);
        }
        // With video, the audio has the length of the segment.
        assert_eq!(expect(ExportStreams::VideoAndAudio, 100, 900), ms(10));
    }

    #[test]
    fn a_late_audio_start_leaves_the_in_tick_at_the_in_point_for_every_choice_with_audio() {
        // The graph subtracts the In tick to start the audio of a segment at its In point
        // (`graph::audio_chain`), so the tick must name the In point itself, never the first
        // sample of a stream that starts after it. The probed start can give the segment a cut
        // (`long_gaps`), but it does not move this tick. At the sample probe's 1/90000 and 48000
        // Hz, 0 s and 2 s are the ticks 0 and 96000.
        let segments = [seconds_boundary("0", "2")];
        for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
            for probe in [
                probe_with_audio_extent(Some("0.3"), Some("129.7")),
                probe_with_audio_extent(None, None),
            ] {
                let plan = plan_streams(
                    streams,
                    &segments,
                    &probe,
                    &sample_preset(),
                    valid_path_facts(),
                )
                .unwrap();
                assert_eq!(plan.segments[0].audio_in_tick, Some(0), "{streams:?}");
                assert_eq!(plan.segments[0].audio_out_tick, Some(96_000), "{streams:?}");
            }
        }
    }

    /// Plans `segments` of a source whose audio starts at 60.5 s, for `streams`.
    fn plan_late_audio(
        streams: ExportStreams,
        segments: &[SegmentBoundary],
    ) -> Result<ExportPlan, ExportErrorCode> {
        plan_streams(
            streams,
            segments,
            &probe_with_audio_extent(Some("60.5"), Some("60")),
            &sample_preset(),
            valid_path_facts(),
        )
    }

    /// The cut from `start` to `end` seconds at 48000 Hz.
    fn cut(start: &str, end: &str) -> AudioCut {
        let tick = |text: &str| {
            let value = Rational::from_decimal_str(text)
                .unwrap()
                .mul(Rational::new(48_000, 1).unwrap())
                .unwrap();
            assert_eq!(value.den(), 1, "{text} s is a whole number of ticks");
            value.num()
        };
        AudioCut {
            start: tick(start),
            end: tick(end),
        }
    }

    /// The cuts of each piece of `plan`.
    fn cuts(plan: &ExportPlan) -> Vec<Vec<AudioCut>> {
        plan.segments
            .iter()
            .map(|segment| segment.audio_cuts.clone())
            .collect()
    }

    #[test]
    fn a_late_start_gets_a_cut_that_leaves_a_quarter_of_a_second_on_each_side() {
        // [0.4, 61) has no audio in front of the first sample at 60.5 s.
        for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
            let plan = plan_late_audio(streams, &[seconds_boundary("0.4", "61")]).unwrap();
            assert_eq!(cuts(&plan), [[cut("0.65", "60.25")]], "{streams:?}");
            // The cut changes no boundary of the piece.
            assert_eq!(plan.segments[0].audio_in_tick, Some(19_200));
            assert_eq!(plan.segments[0].audio_out_tick, Some(61 * 48_000));
        }
        // An export of the video alone reads no audio.
        let plan = plan_late_audio(ExportStreams::VideoOnly, &[seconds_boundary("0.4", "61")]);
        assert_eq!(cuts(&plan.unwrap()), [[]]);
    }

    #[test]
    fn a_segment_that_does_not_reach_or_does_not_wait_for_the_first_sample_gets_no_cut() {
        // The end pad of the chain writes the silence of a segment that ends at or before the first
        // sample, frame by frame (`graph::audio_end_pad`). A segment that starts at the first
        // sample or behind it has no silence in front of it.
        let segments = [
            seconds_boundary("0", "50"),
            seconds_boundary("0", "60.5"),
            seconds_boundary("60.5", "130"),
            seconds_boundary("70", "80"),
        ];
        for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
            let plan = plan_late_audio(streams, &segments).unwrap();
            assert_eq!(cuts(&plan), [[], [], [], []], "{streams:?}");
        }
        // A stream that starts before the video, at a negative time.
        let plan = plan_streams(
            ExportStreams::VideoAndAudio,
            &[seconds_boundary("0", "130")],
            &probe_with_audio_extent(Some("-1"), Some("131")),
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap();
        assert_eq!(cuts(&plan), [[]]);
    }

    #[test]
    fn an_unknown_sample_rate_is_reported_before_the_leading_silence() {
        let mut probe = probe_with_audio_extent(Some("100"), Some("20"));
        probe.audio.as_mut().unwrap().sample_rate = None;
        let error = plan_streams(
            ExportStreams::VideoAndAudio,
            &[seconds_boundary("0", "120")],
            &probe,
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap_err();
        assert_eq!(error, ExportErrorCode::SourceAudioRateUnknown);
    }

    // -- the gaps inside the audio stream ------------------------------------------------------

    /// A gap from `from` to `to` seconds, as `ffmpeg::probe::probe_audio_gaps` reads it.
    fn audio_gap(from: Option<&str>, to: &str) -> AudioGap {
        AudioGap {
            from: from.map(|text| Rational::from_decimal_str(text).unwrap()),
            to: Rational::from_decimal_str(to).unwrap(),
        }
    }

    /// [`plan_streams_with_gaps`] for `streams` and `segments` of a source whose audio starts at
    /// `start` seconds, with the gaps `gaps`.
    fn plan_gaps(
        streams: ExportStreams,
        start: Option<&str>,
        segments: &[SegmentBoundary],
        gaps: &[AudioGap],
    ) -> Result<ExportPlan, ExportErrorCode> {
        plan_streams_with_gaps(
            streams,
            segments,
            &probe_with_audio_extent(start, Some("200")),
            &sample_preset(),
            valid_path_facts(),
            gaps,
        )
    }

    /// The gap from `from` to `to`, in whole seconds.
    fn whole_gap(from: i64, to: i64) -> AudioGap {
        AudioGap {
            from: Rational::new(from, 1),
            to: Rational::new(to, 1).unwrap(),
        }
    }

    /// The cuts of each piece of the export of `segments` with the gaps `gaps`, of a source whose
    /// audio starts at 0 s.
    fn cuts_with(
        segments: &[SegmentBoundary],
        gaps: &[AudioGap],
    ) -> Result<Vec<Vec<AudioCut>>, ExportErrorCode> {
        plan_gaps(ExportStreams::VideoAndAudio, Some("0"), segments, gaps).map(|plan| cuts(&plan))
    }

    #[test]
    fn a_long_gap_gets_a_cut_when_its_segment_holds_audio_behind_it() {
        // The audio of a Matroska source stops at 10 s and resumes at 100 s, as ffmpeg 9.0.2 cut a
        // test source (ADR 014 measurement 28).
        let gaps = [audio_gap(None, "0"), audio_gap(Some("10"), "100")];
        for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
            let plan = |from: &str, to: &str| {
                let segments = [seconds_boundary(from, to)];
                cuts(&plan_gaps(streams, Some("0"), &segments, &gaps).unwrap())
            };
            assert_eq!(plan("5", "110"), [[cut("10.25", "99.75")]], "{streams:?}");
            // A segment that ends in the gap or at its end holds no audio behind it, and its end
            // pad writes the rest of the segment frame by frame.
            assert_eq!(plan("5", "99"), [[]]);
            assert_eq!(plan("5", "100"), [[]]);
            // A segment that starts at the frame behind the gap holds no gap.
            assert_eq!(plan("100", "190"), [[]]);
        }
        // An export of the video alone reads no audio.
        let plan = plan_gaps(
            ExportStreams::VideoOnly,
            Some("0"),
            &[seconds_boundary("5", "110")],
            &gaps,
        );
        assert_eq!(cuts(&plan.unwrap()), [[]]);
    }

    #[test]
    fn a_gap_that_holds_the_in_point_counts_only_inside_the_segment() {
        let gaps = [audio_gap(None, "0"), audio_gap(Some("600"), "720")];
        let cuts = |from: &str| cuts_with(&[seconds_boundary(from, "730")], &gaps).unwrap();
        // Rule 1 cuts such a gap also when the fills hold less than the bound.
        assert_eq!(cuts("700"), [[cut("700.25", "719.75")]]);
        assert_eq!(cuts("600"), [[cut("600.25", "719.75")]]);
        // Only 1.25 s or more inside the segment are a long gap.
        assert_eq!(cuts("718.75"), [[cut("719", "719.75")]]);
        assert_eq!(cuts("718.76"), [[]]);
        assert_eq!(cuts("719"), [[]]);
        // A gap that starts at the In point gets its cut, and a gap that starts behind an audio
        // frame of the segment waits for rule 3.
        let short = [audio_gap(None, "0"), audio_gap(Some("600"), "650")];
        let cuts = |from: &str| cuts_with(&[seconds_boundary(from, "730")], &short).unwrap();
        assert_eq!(cuts("600"), [[cut("600.25", "649.75")]]);
        assert_eq!(cuts("599.9"), [[]]);
    }

    #[test]
    fn a_gap_of_less_than_a_second_and_a_quarter_does_not_count() {
        // 49 pieces of one gap each. With 1.25 s, the sum is 61.25 s, and one cut brings it down to
        // the 60 s of the bound. With 1.24 s, the sum would be 60.76 s, but no gap counts.
        let pieces: Vec<SegmentBoundary> = (0..49)
            .map(|index| boundary(index * 900_000, (index + 1) * 900_000))
            .collect();
        let count = |hundredths: i64| {
            let gaps: Vec<AudioGap> = (0..49)
                .map(|index| AudioGap {
                    from: Rational::new(10 * index + 2, 1),
                    to: Rational::new(100 * (10 * index + 2) + hundredths, 100).unwrap(),
                })
                .collect();
            let cuts = cuts_with(&pieces, &gaps).unwrap();
            assert!(cuts[1..].iter().all(Vec::is_empty));
            cuts[0].clone()
        };
        assert_eq!(count(125), [cut("2.25", "3")]);
        assert_eq!(count(124), []);
    }

    #[test]
    fn the_start_of_the_probe_counts_only_when_the_read_found_no_frame() {
        let segment = [seconds_boundary("0", "90")];
        let read = |start: Option<&str>, gaps: &[AudioGap], end: Option<&str>| {
            let plan = plan_read(
                ExportStreams::VideoAndAudio,
                &segment,
                &probe_with_audio_extent(start, None),
                &sample_preset(),
                valid_path_facts(),
                &AudioFrames {
                    gaps: gaps.to_vec(),
                    end: end.map(decimal),
                    ..AudioFrames::default()
                },
                ExportAudioMode::Encode,
            );
            cuts(&plan.unwrap()).remove(0)
        };
        let late = [cut("0.25", "79.75")];
        // The read failed, or it found no frame: only the probe knows the start.
        assert_eq!(read(Some("80"), &[], None), late);
        assert_eq!(read(None, &[], None), []);
        // The read shows the same start: one cut, not two.
        let start = [audio_gap(None, "80")];
        assert_eq!(read(Some("80"), &start, Some("91")), late);
        // The read shows a start that the probe does not report.
        assert_eq!(read(Some("0"), &start, Some("91")), late);
        assert_eq!(read(None, &start, Some("91")), late);
        // The read found frames in front of the start of the probe, with no gap or with another
        // one.
        assert_eq!(read(Some("80"), &[], Some("91")), []);
        let inside = [audio_gap(None, "0"), audio_gap(Some("10"), "80")];
        assert_eq!(
            read(Some("80"), &inside, Some("91")),
            [cut("10.25", "79.75")]
        );
    }

    #[test]
    fn the_cuts_start_only_above_the_bound_and_the_longest_gap_comes_first() {
        let pieces = [seconds_boundary("5", "50"), seconds_boundary("55", "100")];
        let gaps = |first: &str, second: &str| {
            [
                audio_gap(None, "0"),
                audio_gap(Some("10"), first),
                audio_gap(Some("60"), second),
            ]
        };
        // 30 s and 30 s are exactly the bound.
        assert_eq!(
            cuts_with(&pieces, &gaps("40", "90")).unwrap(),
            [vec![], vec![]]
        );
        // One hundredth of a second more needs a cut, and it goes to the longer gap.
        assert_eq!(
            cuts_with(&pieces, &gaps("40", "90.01")).unwrap(),
            [vec![], vec![cut("60.25", "89.76")]]
        );
        assert_eq!(
            cuts_with(&pieces, &gaps("40.01", "90")).unwrap(),
            [vec![cut("10.25", "39.76")], vec![]]
        );
        // Of two equal gaps, the gap of the earlier piece of the export goes first, also when it is
        // the later one in the source.
        let equal = gaps("45", "95");
        assert_eq!(
            cuts_with(&pieces, &equal).unwrap(),
            [vec![cut("10.25", "44.75")], vec![]]
        );
        let reversed = [pieces[1], pieces[0]];
        assert_eq!(
            cuts_with(&reversed, &equal).unwrap(),
            [vec![cut("60.25", "94.75")], vec![]]
        );
    }

    #[test]
    fn gaps_that_add_up_to_the_bound_in_thirds_of_a_second_need_no_cut() {
        // The gaps last 61/3 s, 61/3 s and 58/3 s, which is 60 s together.
        let gaps = [(1, 61), (100, 61), (200, 58)].map(|(from, thirds)| AudioGap {
            from: Rational::new(from, 1),
            to: Rational::new(3 * from + thirds, 3).unwrap(),
        });
        let segments = [
            whole_segment(0, 50),
            whole_segment(99, 150),
            whole_segment(199, 250),
        ];
        assert_eq!(cuts_with(&segments, &gaps).unwrap(), [[], [], []]);
    }

    #[test]
    fn one_segment_can_need_several_cuts_and_they_come_in_the_order_of_time() {
        // The gap of 70 s gets its cut first, and it lies behind the gap of 61 s. The gap of 20 s
        // stays in the fill.
        let gaps = [
            audio_gap(None, "0"),
            audio_gap(Some("10"), "71"),
            audio_gap(Some("80"), "150"),
            audio_gap(Some("155"), "175"),
        ];
        assert_eq!(
            cuts_with(&[seconds_boundary("5", "180")], &gaps).unwrap(),
            [[cut("10.25", "70.75"), cut("80.25", "149.75")]]
        );
        // A late start in front of them gets its own cut.
        assert_eq!(
            cuts_with(&[seconds_boundary("-20", "180")], &gaps).unwrap(),
            [[
                cut("-19.75", "-0.25"),
                cut("10.25", "70.75"),
                cut("80.25", "149.75")
            ]]
        );
    }

    /// `count` gaps of `length` seconds in the order of time, one second of audio in front of each,
    /// from `start` seconds on. The second value is the end of the last gap.
    fn regular_gaps(start: i64, count: i64, length: i64) -> (Vec<AudioGap>, i64) {
        let step = length + 1;
        let gaps = (0..count)
            .map(|index| start + index * step)
            .map(|at| whole_gap(at + 1, at + step))
            .collect();
        (gaps, start + count * step)
    }

    /// The segment from `from` to `to`, in whole seconds.
    fn whole_segment(from: i64, to: i64) -> SegmentBoundary {
        boundary(from * 90_000, to * 90_000)
    }

    #[test]
    fn a_segment_counts_only_its_longest_gap_with_no_cut() {
        // Ten gaps of 16 s with nine gaps of 61 s between them: the nine get a cut, and the segment
        // then counts 16 s, not 160 s.
        let mut gaps = vec![audio_gap(None, "0")];
        let mut end = 0;
        for index in 0..19 {
            let (gap, next) = regular_gaps(end, 1, if index % 2 == 0 { 16 } else { 61 });
            gaps.extend(gap);
            end = next;
        }
        let cuts = &cuts_with(&[whole_segment(0, end + 1)], &gaps).unwrap()[0];
        assert_eq!(cuts.len(), 9);
        assert!(cuts
            .iter()
            .all(|cut| cut.end - cut.start == 60 * 48_000 + 24_000));

        // 256 gaps of 31 s, one gap of 61 s and one of 30 s: the cut of the gap of 61 s is enough.
        let (mut gaps, end) = regular_gaps(0, 256, 31);
        gaps.push(whole_gap(end + 1, end + 62));
        gaps.push(whole_gap(end + 63, end + 93));
        let cuts = &cuts_with(&[whole_segment(0, end + 94)], &gaps).unwrap()[0];
        assert_eq!(
            cuts,
            &[AudioCut {
                start: (end + 1) * 48_000 + 12_000,
                end: (end + 62) * 48_000 - 12_000
            }]
        );
    }

    #[test]
    fn a_gap_at_an_in_point_gets_its_cut_first_and_counts_nothing() {
        // 257 gaps of 31 s in one segment, and a second segment with a late start of 30 s. The sum
        // is 31 s, because rule 1 cuts the late start.
        let (mut gaps, end) = regular_gaps(0, 257, 31);
        gaps.push(whole_gap(end + 1, end + 41));
        let segments = [whole_segment(0, end + 1), whole_segment(end + 11, end + 50)];
        let cuts = cuts_with(&segments, &gaps).unwrap();
        assert_eq!(cuts[0], []);
        assert_eq!(
            cuts[1],
            [AudioCut {
                start: (end + 11) * 48_000 + 12_000,
                end: (end + 41) * 48_000 - 12_000
            }]
        );
    }

    #[test]
    fn rule_three_makes_at_most_256_cuts_and_the_gaps_at_the_in_points_are_not_among_them() {
        assert_eq!(MAX_AUDIO_CUTS, 256);
        let count = |gaps: i64, from: i64| {
            let (gaps, end) = regular_gaps(0, gaps, 61);
            let mut all = vec![audio_gap(None, "0")];
            all.extend(gaps);
            cuts_with(&[whole_segment(from, end + 1)], &all).map(|cuts| cuts[0].len())
        };
        assert_eq!(count(256, 0).unwrap(), 256);
        assert_eq!(count(257, 0).unwrap_err(), ExportErrorCode::AudioGapTooLong);
        // The late start of 10 s takes no cut of rule 3.
        assert_eq!(count(256, -10).unwrap(), 257);
        assert_eq!(
            count(257, -10).unwrap_err(),
            ExportErrorCode::AudioGapTooLong
        );
    }

    #[test]
    fn the_plan_does_not_look_for_fewer_cuts_at_other_gaps() {
        // Two segments of 257 gaps of 40 s each count 80 s. The 256 cuts all go to the first one,
        // and it still counts its last gap.
        let two = |first: i64| {
            let (mut gaps, middle) = regular_gaps(0, first, 40);
            let (more, end) = regular_gaps(middle + 1, 257, 40);
            gaps.extend(more);
            let segments = [
                whole_segment(0, middle + 1),
                whole_segment(middle + 1, end + 1),
            ];
            cuts_with(&segments, &gaps)
                .map(|cuts| cuts.iter().map(|cuts| cuts.len()).collect::<Vec<_>>())
        };
        assert_eq!(two(257).unwrap_err(), ExportErrorCode::AudioGapTooLong);
        assert_eq!(two(256).unwrap(), [256, 0]);
    }

    #[test]
    fn every_segment_of_the_largest_export_can_start_late() {
        // Segment `i` starts 2 s behind the start of a gap of 5 s, so 3 s of the gap are inside it.
        let count = i64::try_from(MAX_EXPORT_PIECES).unwrap();
        let gaps: Vec<AudioGap> = (0..count)
            .map(|index| whole_gap(10 * index - 2, 10 * index + 3))
            .collect();
        let segments: Vec<SegmentBoundary> = (0..count)
            .map(|index| whole_segment(10 * index, 10 * index + 5))
            .collect();
        for (index, cuts) in (0..).zip(cuts_with(&segments, &gaps).unwrap()) {
            let start = 10 * index * 48_000;
            assert_eq!(
                cuts,
                [AudioCut {
                    start: start + 12_000,
                    end: start + 3 * 48_000 - 12_000
                }]
            );
        }
    }

    /// The cuts of one segment from `from` to `to` seconds at `rate` Hz, with the gaps `gaps`.
    fn cuts_at(rate: u32, from: &str, to: &str, gaps: &[AudioGap]) -> Vec<(i64, i64)> {
        let mut probe = probe_with_audio_extent(None, None);
        probe.audio.as_mut().unwrap().sample_rate = Some(rate);
        let plan = plan_streams_with_gaps(
            ExportStreams::VideoAndAudio,
            &[seconds_boundary(from, to)],
            &probe,
            &sample_preset(),
            valid_path_facts(),
            gaps,
        );
        plan.unwrap().segments[0]
            .audio_cuts
            .iter()
            .map(|cut| (cut.start, cut.end))
            .collect()
    }

    #[test]
    fn a_cut_takes_whole_ticks_and_leaves_at_least_the_margin_of_the_gap() {
        // At 44100 Hz, the In point at 0.001 s is tick 44, and a quarter of a second is 11025
        // ticks.
        let late = [audio_gap(None, "61")];
        assert_eq!(cuts_at(44_100, "0.001", "62", &late), [(11_069, 2_679_075)]);
        // The start of a cut rounds up, and its end rounds down: 10.0001 s is tick 441004.41, and
        // 99.7501 s is tick 4398979.41.
        let inside = [audio_gap(Some("10.0001"), "100.0001")];
        assert_eq!(
            cuts_at(44_100, "5", "110", &inside),
            [(441_005 + 11_025, 4_398_979)]
        );
        // Below zero in the same directions: -90.0005 s is tick -3969022.05, and -20.2505 s is tick
        // -893047.05.
        let negative = [audio_gap(Some("-90.0005"), "-20.0005")];
        assert_eq!(
            cuts_at(44_100, "-100", "0", &negative),
            [(-3_969_022 + 11_025, -893_048)]
        );
        // A quarter of a second rounds down to whole ticks: 5512 at 22050 Hz.
        assert_eq!(cuts_at(22_050, "0", "62", &late), [(5_512, 1_339_537)]);
        // At 2 Hz the margin is no whole tick, so the cut of a late start would start at the In
        // point. The segment then has no cut, and its silence of 122 samples counts nothing.
        assert_eq!(cuts_at(2, "0", "62", &late), []);
        // At 1 Hz, this cut would end at the Out point, tick 62.
        let to_the_end = [audio_gap(Some("1"), "62.3")];
        assert_eq!(cuts_at(1, "0", "62.4", &to_the_end), []);
    }

    #[test]
    fn a_gap_whose_cut_would_have_no_length_does_not_count() {
        // 50 pieces at 1 Hz, each with a gap of 1.4 s that starts half a second behind its In
        // point. A cut would start and end at the first tick behind the In point. The gaps add up
        // to 70 s, but none is a long gap.
        let pieces: Vec<SegmentBoundary> = (0..50)
            .map(|index| whole_segment(10 * index, 10 * index + 10))
            .collect();
        let gaps: Vec<AudioGap> = (0..50)
            .map(|index| AudioGap {
                from: Rational::new(20 * index + 1, 2),
                to: Rational::new(100 * index + 19, 10).unwrap(),
            })
            .collect();
        let mut probe = probe_with_audio_extent(None, None);
        probe.audio.as_mut().unwrap().sample_rate = Some(1);
        let plan = plan_streams_with_gaps(
            ExportStreams::VideoAndAudio,
            &pieces,
            &probe,
            &sample_preset(),
            valid_path_facts(),
            &gaps,
        );
        assert!(cuts(&plan.unwrap()).iter().all(Vec::is_empty));
    }

    #[test]
    fn a_cut_counts_on_the_timeline_of_the_container() {
        // An MPEG-TS source whose container starts at 1.4 s. The In point, the gap and the cut are
        // all on that timeline, and none of them moves by the start of the container.
        let mut probe = probe_with_audio_extent(Some("1.4"), Some("200"));
        probe.format_start_time = Some(decimal("1.4"));
        let plan = plan_streams_with_gaps(
            ExportStreams::VideoAndAudio,
            &[seconds_boundary("1.4", "111.4")],
            &probe,
            &sample_preset(),
            valid_path_facts(),
            &[audio_gap(None, "1.4"), audio_gap(Some("11.4"), "101.4")],
        )
        .unwrap();
        assert_eq!(plan.segments[0].audio_in_tick, Some(67_200));
        assert_eq!(cuts(&plan), [[cut("11.65", "101.15")]]);
    }

    #[test]
    fn a_stream_that_holds_no_packets_gets_no_cut() {
        // No chain reads such a stream.
        let mut probe = probe_with_audio_extent(Some("80"), Some("200"));
        probe.audio.as_mut().unwrap().holds_no_packets = true;
        for gaps in [&[][..], &[audio_gap(Some("5"), "80")]] {
            let plan = plan_streams_with_gaps(
                ExportStreams::VideoAndAudio,
                &[seconds_boundary("0", "90")],
                &probe,
                &sample_preset(),
                valid_path_facts(),
                gaps,
            );
            assert_eq!(cuts(&plan.unwrap()), [[]]);
        }
    }

    // -- an audio stream that holds no packets -----------------------------------------------

    /// The probe of a Matroska source of 120 s whose audio track holds no packets, after the
    /// export read its first packet: the start and the length are the container's.
    fn probe_with_empty_audio() -> MediaProbe {
        let mut probe = probe_with_audio_extent(Some("0"), Some("120"));
        probe.audio.as_mut().unwrap().holds_no_packets = true;
        probe
    }

    #[test]
    fn a_stream_without_packets_plans_silence_and_no_second_input() {
        let segments = [seconds_boundary("0", "1"), seconds_boundary("126", "127")];
        let plan = plan_with(
            &segments,
            &probe_with_empty_audio(),
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap();
        let audio = plan.audio.as_ref().unwrap();
        assert_eq!(
            plan.sources[0]
                .audio
                .as_ref()
                .unwrap()
                .silence_layout
                .as_deref(),
            Some("stereo")
        );
        // The ticks still give each chain its length, and the audio still runs for every segment.
        assert_eq!(plan.segments[1].audio_in_tick, Some(126 * 48_000));
        assert_eq!(plan.segments[1].audio_out_tick, Some(127 * 48_000));
        assert_eq!(audio.expected_duration, Rational::new(2, 1).unwrap());
        // The chains read no stream, so the plan is one process, while the same plan from a
        // stream with packets gives the audio its own process (ADR 043).
        assert!(!plan.separate_audio_process());
        let mut with_packets = probe_with_empty_audio();
        with_packets.audio.as_mut().unwrap().holds_no_packets = false;
        let with_packets = plan_with(
            &segments,
            &with_packets,
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap();
        assert!(with_packets.separate_audio_process());
    }

    #[test]
    fn a_stream_without_packets_bounds_no_leading_silence() {
        // The reported start lies after the segment, but no chain fills in front of it.
        let mut probe = probe_with_audio_extent(Some("90"), Some("30"));
        probe.audio.as_mut().unwrap().holds_no_packets = true;
        plan_with(
            &[seconds_boundary("0", "80")],
            &probe,
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap();
    }

    #[test]
    fn an_audio_only_export_of_a_stream_without_packets_has_no_audio() {
        let error = plan_streams(
            ExportStreams::AudioOnly,
            &[seconds_boundary("0", "1")],
            &probe_with_empty_audio(),
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap_err();
        assert_eq!(error, ExportErrorCode::SourceHasNoAudio);
        // A video-only export never reads the audio, so it plans as it would for any source.
        let plan = plan_streams(
            ExportStreams::VideoOnly,
            &[seconds_boundary("0", "1")],
            &probe_with_empty_audio(),
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap();
        assert!(plan.audio.is_none());
    }

    #[test]
    fn a_stream_with_packets_plans_no_silence() {
        let plan = plan_with(
            &[seconds_boundary("0", "1")],
            &probe_with_audio(),
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap();
        assert!(plan.audio.is_some());
        assert_eq!(plan.sources[0].audio.as_ref().unwrap().silence_layout, None);
    }

    #[test]
    fn the_audio_part_carries_the_gain_of_the_preset() {
        for gain in [0, -15, 200] {
            let preset = Preset {
                audio_gain_tenths_db: gain,
                ..sample_preset()
            };
            let plan = plan_with(
                &[seconds_boundary("0", "1")],
                &probe_with_audio(),
                &preset,
                valid_path_facts(),
            )
            .unwrap();
            assert_eq!(plan.audio.unwrap().gain_tenths_db, gain);
        }
    }

    #[test]
    fn the_gain_of_the_request_replaces_the_gain_of_the_preset() {
        // ADR 061: the gain that the user adjusted, and the gain 0 of the measurement, replace
        // the gain of the preset. `None` keeps the gain of the preset.
        let preset = Preset {
            audio_gain_tenths_db: -10,
            ..sample_preset()
        };
        let segments = [seconds_boundary("0", "1")];
        let probe = probe_with_audio();
        let frames = AudioFrames::default();
        for (gain, planned) in [
            (None, -10),
            (Some(-37), -37),
            (Some(0), 0),
            (Some(200), 200),
        ] {
            let request = PlanRequest {
                sources: &[PlanSource {
                    path: Path::new(SOURCE),
                    probe: &probe,
                    audio_frames: &frames,
                    other_audio_config: false,
                    pictures: &[],
                }],
                destination: Some(Path::new(DESTINATION)),
                segments: &segments,
                preset: &preset,
                streams: ExportStreams::VideoAndAudio,
                audio_mode: ExportAudioMode::Encode,
                audio_gain_tenths_db: gain,
            };
            let plan = build_plan(&request, inspect_from(valid_path_facts())).unwrap();
            assert_eq!(plan.audio.unwrap().gain_tenths_db, planned, "{gain:?}");
        }
    }

    #[test]
    fn the_silence_takes_the_layout_of_the_preset_or_a_plain_layout_of_the_stream() {
        let layout_of = |channels: AudioChannels, layout: Option<&str>, count: Option<u32>| {
            let mut probe = probe_with_empty_audio();
            let audio = probe.audio.as_mut().unwrap();
            audio.channel_layout = layout.map(str::to_owned);
            audio.channels = count;
            let preset = Preset {
                audio_channels: channels,
                ..sample_preset()
            };
            plan_with(
                &[seconds_boundary("0", "1")],
                &probe,
                &preset,
                valid_path_facts(),
            )
            .unwrap()
            .sources[0]
                .audio
                .clone()
                .unwrap()
                .silence_layout
                .unwrap()
        };
        // A preset that names a layout gets it, whatever the stream reports.
        assert_eq!(
            layout_of(AudioChannels::Stereo, Some("5.1"), Some(6)),
            "stereo"
        );
        assert_eq!(layout_of(AudioChannels::Mono, Some("5.1"), Some(6)), "mono");
        // A preset that keeps the source layout gets a plain name of the stream.
        for layout in ["5.1(side)", "7.1(wide-side)", "FL+FR+LFE", "22.2"] {
            assert_eq!(
                layout_of(AudioChannels::Source, Some(layout), Some(6)),
                layout
            );
        }
        // Any other name gives the default layout of the channel count, and no count gives stereo.
        for layout in [
            "6 channels (FL+FR+FC+LFE+SL+SR)",
            "5.1:x",
            "5.1,anull",
            "FL+FR+FC+LFE+BL+BR+FLC+FRC+BC+SL+SR",
        ] {
            assert_eq!(
                layout_of(AudioChannels::Source, Some(layout), Some(6)),
                "6c",
                "{layout}"
            );
        }
        assert_eq!(layout_of(AudioChannels::Source, None, Some(3)), "3c");
        assert_eq!(layout_of(AudioChannels::Source, None, Some(8)), "8c");
        assert_eq!(layout_of(AudioChannels::Source, None, None), "stereo");
        // FFmpeg parses `<count>c` only for the counts that have a default layout.
        for count in [10, 16, 24, 64] {
            assert_eq!(
                layout_of(AudioChannels::Source, Some("unparsed name"), Some(count)),
                "stereo",
                "{count}"
            );
        }
    }

    #[test]
    fn a_stream_without_packets_and_without_a_sample_rate_is_refused_as_before() {
        // An MPEG-TS stream without packets reports a rate of 0 (ADR 014 measurement 26). With
        // video, the rate is asked first, as for any stream without one. Without video, the stream
        // is no audio, which comes before its rate.
        let mut probe = probe_with_empty_audio();
        probe.audio.as_mut().unwrap().sample_rate = None;
        let refusal = |streams| {
            plan_streams(
                streams,
                &[seconds_boundary("0", "1")],
                &probe,
                &sample_preset(),
                valid_path_facts(),
            )
            .unwrap_err()
        };
        assert_eq!(
            refusal(ExportStreams::VideoAndAudio),
            ExportErrorCode::SourceAudioRateUnknown
        );
        assert_eq!(
            refusal(ExportStreams::AudioOnly),
            ExportErrorCode::SourceHasNoAudio
        );
    }

    #[test]
    fn a_plan_with_video_and_audio_from_the_stream_gives_the_audio_its_own_process() {
        // Whatever the extent of the audio: the encoder's graph then reads no audio input, so no
        // late start, early end or gap of the stream makes FFmpeg keep the decoded video (ADR
        // 043). Without video or without audio, the plan is one process.
        let segments = [seconds_boundary("0", "10"), seconds_boundary("30", "40")];
        for probe in [
            probe_with_audio(),
            probe_with_audio_extent(Some("30"), Some("100")),
            probe_with_audio_extent(Some("0"), Some("20")),
            probe_with_audio_extent(None, None),
        ] {
            let plan = |streams| {
                plan_streams(
                    streams,
                    &segments,
                    &probe,
                    &sample_preset(),
                    valid_path_facts(),
                )
                .unwrap()
            };
            assert!(plan(ExportStreams::VideoAndAudio).separate_audio_process());
            assert!(!plan(ExportStreams::AudioOnly).separate_audio_process());
            assert!(!plan(ExportStreams::VideoOnly).separate_audio_process());
        }
        let without_audio = plan_with(
            &segments,
            &sample_probe(),
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap();
        assert!(!without_audio.separate_audio_process());
    }

    #[test]
    fn every_segment_carries_its_frame_count_when_the_plan_writes_video() {
        // The terms of the expected count, one for each segment, rounded as it rounds them.
        let segments = [
            seconds_boundary("0", "1.25"),
            seconds_boundary("10", "10.02"),
        ];
        let preset = Preset {
            frame_rate: FrameRateSetting::Rate(Rational::new(30_000, 1_001).unwrap()),
            ..sample_preset()
        };
        let plan = plan_with(&segments, &probe_with_audio(), &preset, valid_path_facts()).unwrap();
        // 1.25 s is 37.46 frames and 0.02 s is 0.5994 frames at 30000/1001.
        let frames: Vec<Option<u64>> = plan.segments.iter().map(|segment| segment.frames).collect();
        assert_eq!(frames, [Some(37), Some(1)]);
        assert_eq!(plan.expected_frames(), Some(38));
        let audio_only = plan_streams(
            ExportStreams::AudioOnly,
            &segments,
            &probe_with_audio(),
            &preset,
            valid_path_facts(),
        )
        .unwrap();
        assert!(audio_only
            .segments
            .iter()
            .all(|segment| segment.frames.is_none()));
    }

    #[test]
    fn the_extent_changes_nothing_in_an_audio_only_plan_with_no_long_gap() {
        // An audio-only plan reads the extent only for a long gap at the In point (`long_gaps`).
        // The start at 0.3 s gives no long gap, so a source whose audio starts there and ends
        // inside the segment plans the same ticks and the same expected audio as a source whose
        // probe reports no extent.
        let segments = [seconds_boundary("0", "2")];
        let plan = |probe: &MediaProbe| {
            plan_streams(
                ExportStreams::AudioOnly,
                &segments,
                probe,
                &sample_preset(),
                valid_path_facts(),
            )
            .unwrap()
        };
        let late = plan(&probe_with_audio_extent(Some("0.3"), Some("1.2")));
        let unknown = plan(&probe_with_audio_extent(None, None));
        assert_eq!(late.segments, unknown.segments);
        assert_eq!(late.total_duration, unknown.total_duration);
        assert_eq!(late.audio, unknown.audio);
        assert_eq!(
            late.audio
                .expect("audio only plans audio")
                .expected_duration,
            decimal("2")
        );
    }

    // -- the copy of the audio (ADR 048) --------------------------------------------------

    /// An MP4 source as the probe splits its format names, with 48000 Hz AAC from 0 s to 100 s.
    fn copy_probe() -> MediaProbe {
        let mut probe = probe_with_audio_extent(Some("0"), Some("100"));
        probe.format_names = ["mov", "mp4", "m4a", "3gp", "3g2", "mj2"]
            .map(str::to_owned)
            .to_vec();
        probe
    }

    /// The one segment of the copy tests, from 10 s to 15 s.
    fn copy_segment() -> SegmentBoundary {
        seconds_boundary("10", "15")
    }

    /// The length of one AAC frame at 48000 Hz, 1024/48000 s.
    fn aac_frame() -> Rational {
        Rational::new(1024, 48_000).unwrap()
    }

    /// What the read of the frames finds from `first` to `end` seconds with `fine` gaps between
    /// them, in AAC frames at 48000 Hz. The gaps of the bound join across 0.1 s.
    fn read(first: &str, fine: &[(&str, &str)], end: &str) -> AudioFrames {
        let front = AudioGap {
            from: None,
            to: decimal(first),
        };
        let between = fine.iter().map(|(from, to)| AudioGap {
            from: Some(decimal(from)),
            to: decimal(to),
        });
        let long = |gap: &AudioGap| {
            gap.from
                .is_none_or(|from| gap.to.sub(from).unwrap() > Rational::new(1, 10).unwrap())
        };
        let fine_gaps: Vec<AudioGap> = std::iter::once(front).chain(between).collect();
        AudioFrames {
            gaps: fine_gaps.iter().copied().filter(long).collect(),
            fine_gaps,
            end: Some(decimal(end)),
            longest_frame: Some(aac_frame()),
            formats: Vec::new(),
        }
    }

    /// The read of the frames when the audio covers the copy segment: the first frame starts in
    /// front of the In point, and the last one ends after the Out point.
    fn covered() -> AudioFrames {
        read("9.99", &[], "15.01")
    }

    /// Plan a copy of `segments` from `probe` with `preset`, after the read `frames`.
    fn copy_of(
        streams: ExportStreams,
        segments: &[SegmentBoundary],
        probe: &MediaProbe,
        preset: &Preset,
        frames: &AudioFrames,
    ) -> ExportPlan {
        plan_copy(streams, segments, probe, preset, frames).unwrap()
    }

    /// Assert that a request to copy plans exactly the encode of the same request after the same
    /// read, and carries `refusal` as the reason.
    fn assert_refused(
        refusal: CopyRefusal,
        streams: ExportStreams,
        segments: &[SegmentBoundary],
        probe: &MediaProbe,
        preset: &Preset,
        frames: &AudioFrames,
    ) {
        let mut copy = copy_of(streams, segments, probe, preset, frames);
        assert_eq!(copy.audio_copy_refusal, Some(refusal));
        assert_eq!(copy.copied_audio, None);
        copy.audio_copy_refusal = None;
        let encode = plan_read(
            streams,
            segments,
            probe,
            preset,
            valid_path_facts(),
            frames,
            ExportAudioMode::Encode,
        )
        .unwrap();
        assert_eq!(copy, encode, "{refusal:?}");
    }

    /// [`assert_refused`] for the copy segment of [`copy_probe`] with the sample preset, in both
    /// choices of streams that write audio.
    fn assert_refused_both(refusal: CopyRefusal, frames: &AudioFrames) {
        for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
            assert_refused(
                refusal,
                streams,
                &[copy_segment()],
                &copy_probe(),
                &sample_preset(),
                frames,
            );
        }
    }

    /// Whether the copy segment of [`copy_probe`] copies after the read `frames`, in both choices
    /// of streams that write audio.
    fn copies_both(frames: &AudioFrames) -> bool {
        [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly]
            .into_iter()
            .all(|streams| {
                copy_of(
                    streams,
                    &[copy_segment()],
                    &copy_probe(),
                    &sample_preset(),
                    frames,
                )
                .copied_audio
                .is_some()
            })
    }

    #[test]
    fn a_copy_of_one_covered_segment_plans_the_copy_and_no_encode_of_the_audio() {
        for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
            let plan = copy_of(
                streams,
                &[copy_segment()],
                &copy_probe(),
                &sample_preset(),
                &covered(),
            );
            assert_eq!(
                plan.copied_audio,
                Some(CopiedAudio {
                    stream_index: 1,
                    start: decimal("10"),
                    end: decimal("15"),
                    adts_to_asc: false,
                }),
                "{streams:?}"
            );
            assert_eq!(plan.audio_copy_refusal, None);
            assert_eq!(plan.audio, None);
            assert_eq!(plan.video.is_some(), streams.writes_video());
            // No chain reads the audio, so no segment has ticks or a cut.
            assert_eq!(plan.segments[0].audio_in_tick, None);
            assert_eq!(plan.segments[0].audio_out_tick, None);
            assert_eq!(plan.segments[0].audio_cuts, []);
            assert_eq!(plan.total_duration, decimal("5"));
        }
    }

    #[test]
    fn a_slice_with_another_audio_configuration_refuses_a_copy_behind_the_reasons_of_the_audio() {
        use crate::ffmpeg::export::copy::{decide, CopyQuestion};
        let probe = copy_probe();
        let segments = [copy_segment()];
        let answer = |frames: &AudioFrames, other_audio_config: bool| {
            decide(&CopyQuestion {
                streams: ExportStreams::VideoAndAudio,
                container: Container::Mp4,
                segments: &segments,
                probe: &probe,
                frames,
                other_audio_config,
            })
            .map(|copied| copied.stream_index)
        };
        assert_eq!(answer(&covered(), false), Ok(1));
        assert_eq!(answer(&covered(), true), Err(CopyRefusal::OtherAudioConfig));
        // A reason that the audio itself gives comes first.
        let early = read("9.99", &[], "14");
        assert_eq!(answer(&early, true), Err(CopyRefusal::EarlyEnd));
    }

    /// What the read finds when the audio covers the copy segment and has the formats of `parts`.
    fn covered_with(parts: &[FormatPart<'_>]) -> AudioFrames {
        AudioFrames {
            formats: formats_of(parts),
            ..covered()
        }
    }

    #[test]
    fn a_copy_needs_one_format_in_the_segment_and_that_of_the_probe() {
        use CopyRefusal::{FormatChange, OtherFormat};
        // The probe reports 48000 Hz and two channels. A frame of 109 ms is one at 44100 Hz.
        let short_samples = ("s16p", "stereo", 2);
        for (parts, refusal) in [
            (&[(0, 300, STEREO, 100)][..], None),
            // Another layout, up to the In point at 10 s and from the Out point at 15 s on, and far
            // from them.
            (
                &[
                    (0, 100, SURROUND, 100),
                    (100, 150, STEREO, 100),
                    (150, 300, MONO, 100),
                ],
                None,
            ),
            (
                &[
                    (0, 20, SURROUND, 100),
                    (20, 250, STEREO, 100),
                    (250, 300, MONO, 100),
                ],
                None,
            ),
            // A change inside the segment, also when only the sample format changes, and also 0.1 s
            // from its ends.
            (
                &[(0, 120, STEREO, 100), (120, 300, MONO, 100)],
                Some(FormatChange),
            ),
            (
                &[(0, 120, STEREO, 100), (120, 300, short_samples, 100)],
                Some(FormatChange),
            ),
            (
                &[(0, 101, SURROUND, 100), (101, 300, STEREO, 100)],
                Some(FormatChange),
            ),
            (
                &[(0, 149, STEREO, 100), (149, 300, SURROUND, 100)],
                Some(FormatChange),
            ),
            // The whole segment is in the second format.
            (&[(0, 300, SURROUND, 100)], Some(OtherFormat)),
            (
                &[(0, 100, STEREO, 100), (100, 300, SURROUND, 100)],
                Some(OtherFormat),
            ),
            // The copy keeps the packets, so another sample format alone refuses nothing.
            (
                &[(0, 100, STEREO, 100), (100, 300, short_samples, 100)],
                None,
            ),
            // Another rate: inside the segment, in all of it, and far from it on both sides.
            (
                &[(0, 120, STEREO, 100), (120, 300, STEREO, 109)],
                Some(FormatChange),
            ),
            (&[(0, 300, STEREO, 109)], Some(OtherFormat)),
            (
                &[(0, 50, STEREO, 100), (50, 300, STEREO, 109)],
                Some(OtherFormat),
            ),
            (&[(0, 50, STEREO, 109), (50, 300, STEREO, 100)], None),
            (&[(0, 200, STEREO, 100), (200, 300, STEREO, 109)], None),
            // The rate changes 0.3 s in front of the segment. A block that holds a part of both
            // rates reaches into the segment, so the change can lie there.
            (
                &[(0, 97, STEREO, 109), (97, 300, STEREO, 100)],
                Some(FormatChange),
            ),
        ] {
            let frames = covered_with(parts);
            match refusal {
                Some(refusal) => assert_refused_both(refusal, &frames),
                None => assert!(copies_both(&frames), "{parts:?}"),
            }
        }
    }

    #[test]
    fn a_format_that_the_probe_does_not_know_refuses_no_copy() {
        let frames = covered_with(&[(0, 300, SURROUND, 100)]);
        let copies = |channels: Option<u32>, layout: Option<&str>| {
            let mut probe = copy_probe();
            let audio = probe.audio.as_mut().unwrap();
            audio.channels = channels;
            audio.channel_layout = layout.map(str::to_owned);
            let plan = copy_of(
                ExportStreams::VideoAndAudio,
                &[copy_segment()],
                &probe,
                &sample_preset(),
                &frames,
            );
            plan.audio_copy_refusal.is_none()
        };
        assert!(copies(None, None));
        assert!(copies(Some(6), None));
        assert!(copies(Some(6), Some("5.1(side)")));
        assert!(!copies(Some(2), None));
        assert!(!copies(Some(6), Some("5.1")));
    }

    #[test]
    fn the_formats_give_the_last_two_reasons_against_a_copy() {
        use crate::ffmpeg::export::copy::{decide, CopyQuestion};
        let probe = copy_probe();
        let segments = [copy_segment()];
        let answer = |frames: &AudioFrames, other_audio_config: bool| {
            let answer = decide(&CopyQuestion {
                streams: ExportStreams::VideoAndAudio,
                container: Container::Mp4,
                segments: &segments,
                probe: &probe,
                frames,
                other_audio_config,
            });
            answer.map(|copied| copied.stream_index).unwrap_err()
        };
        // The part behind the change has another format than the probe too.
        let changed = covered_with(&[(0, 120, STEREO, 100), (120, 300, MONO, 100)]);
        assert_eq!(answer(&changed, true), CopyRefusal::OtherAudioConfig);
        assert_eq!(answer(&changed, false), CopyRefusal::FormatChange);
        let early = AudioFrames {
            end: Some(decimal("14")),
            ..changed
        };
        assert_eq!(answer(&early, true), CopyRefusal::EarlyEnd);
    }

    #[test]
    fn a_request_to_encode_plans_no_copy_and_ignores_what_only_a_copy_reads() {
        let plan = |frames: &AudioFrames| {
            plan_read(
                ExportStreams::VideoAndAudio,
                &[copy_segment()],
                &copy_probe(),
                &sample_preset(),
                valid_path_facts(),
                frames,
                ExportAudioMode::Encode,
            )
            .unwrap()
        };
        let encode = plan(&covered());
        assert_eq!(encode.copied_audio, None);
        assert_eq!(encode.audio_copy_refusal, None);
        assert!(encode.audio.is_some());
        // The fine gaps and the longest frame change nothing in an encode. The end stays, because
        // it says that the read found a frame, so that the plan takes the gaps of the read
        // (`long_gaps`).
        let gaps_only = AudioFrames {
            gaps: covered().gaps,
            end: covered().end,
            ..AudioFrames::default()
        };
        assert_eq!(encode, plan(&gaps_only));
    }

    #[test]
    fn a_copy_across_a_long_gap_is_an_encode_with_the_cut_and_the_times_of_no_gap() {
        let segments = [seconds_boundary("5", "95")];
        let with_the_gap = read("4.99", &[("10", "80")], "95.01");
        for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
            assert_refused(
                CopyRefusal::Gap,
                streams,
                &segments,
                &copy_probe(),
                &sample_preset(),
                &with_the_gap,
            );
            let plan = copy_of(
                streams,
                &segments,
                &copy_probe(),
                &sample_preset(),
                &with_the_gap,
            );
            assert_eq!(cuts(&plan), [[cut("10.25", "79.75")]]);
            let no_gap = plan_read(
                streams,
                &segments,
                &copy_probe(),
                &sample_preset(),
                valid_path_facts(),
                &read("4.99", &[], "95.01"),
                ExportAudioMode::Encode,
            )
            .unwrap();
            assert_eq!(cuts(&no_gap), [[]]);
            // Without the cut and the reason, the two plans are the same: the duration, the frames
            // and the ticks too.
            let mut uncut = plan;
            uncut.segments[0].audio_cuts.clear();
            uncut.audio_copy_refusal = None;
            assert_eq!(uncut, no_gap, "{streams:?}");
        }
    }

    #[test]
    fn a_copy_that_the_request_or_the_source_does_not_allow_is_an_encode() {
        let preset = sample_preset();
        let video_and_audio = ExportStreams::VideoAndAudio;
        // Two segments.
        assert_refused(
            CopyRefusal::NotOneSegment,
            video_and_audio,
            &[copy_segment(), seconds_boundary("20", "25")],
            &copy_probe(),
            &preset,
            &covered(),
        );
        // No audio to write.
        assert_refused(
            CopyRefusal::NoAudioWritten,
            ExportStreams::VideoOnly,
            &[copy_segment()],
            &copy_probe(),
            &preset,
            &covered(),
        );
        // A stream that holds no packets.
        let mut empty = copy_probe();
        empty.audio.as_mut().unwrap().holds_no_packets = true;
        assert_refused(
            CopyRefusal::NoAudio,
            video_and_audio,
            &[copy_segment()],
            &empty,
            &preset,
            &covered(),
        );
        // A demuxer that was not measured.
        let mut avi = copy_probe();
        avi.format_names = vec!["avi".to_owned()];
        assert_refused(
            CopyRefusal::SourceFormat,
            video_and_audio,
            &[copy_segment()],
            &avi,
            &preset,
            &covered(),
        );
        // A rate below the minimum.
        let mut low = copy_probe();
        low.audio.as_mut().unwrap().sample_rate = Some(22_050);
        assert_refused(
            CopyRefusal::SampleRate,
            video_and_audio,
            &[copy_segment()],
            &low,
            &preset,
            &covered(),
        );
        // Opus into MP4, FLAC anywhere, E-AC-3, and a codec that the probe does not name.
        for codec in [Some("opus"), Some("flac"), Some("eac3"), None] {
            let mut probe = copy_probe();
            probe.audio.as_mut().unwrap().codec = codec.map(str::to_owned);
            assert_refused(
                CopyRefusal::Codec,
                video_and_audio,
                &[copy_segment()],
                &probe,
                &preset,
                &covered(),
            );
        }
        // An In point before zero, where an output `-ss` was not measured.
        assert_refused(
            CopyRefusal::Boundary,
            video_and_audio,
            &[boundary(-90_000, 90_000)],
            &copy_probe(),
            &preset,
            &read("-1.01", &[], "1.01"),
        );
    }

    #[test]
    fn a_read_that_found_no_frame_or_failed_is_an_encode() {
        // The probe says that the audio covers the segment, but the read found nothing there: a
        // dropout across the segment, or a read that failed. Nothing shows a packet to copy.
        assert_refused_both(CopyRefusal::NoFrames, &AudioFrames::default());
        // An FLV source, whose probe reports no length of its audio, encodes as well.
        let mut flv = copy_probe();
        flv.format_names = vec!["flv".to_owned()];
        flv.audio.as_mut().unwrap().duration = None;
        assert_refused(
            CopyRefusal::NoFrames,
            ExportStreams::VideoAndAudio,
            &[copy_segment()],
            &flv,
            &sample_preset(),
            &AudioFrames::default(),
        );
        // The read gives the frames of the FLV source, and the copy runs.
        let plan = copy_of(
            ExportStreams::AudioOnly,
            &[copy_segment()],
            &flv,
            &sample_preset(),
            &covered(),
        );
        assert!(plan.copied_audio.is_some(), "{:?}", plan.audio_copy_refusal);
    }

    #[test]
    fn the_first_frame_may_lie_up_to_one_packet_and_a_rounding_after_the_in_point() {
        // Audio that starts one packet late is one packet of error. Matroska and FLV time the
        // frames in whole milliseconds.
        let latest = Rational::new(10, 1)
            .unwrap()
            .add(aac_frame())
            .unwrap()
            .add(decimal("0.002"))
            .unwrap();
        let at = |first: Rational| AudioFrames {
            fine_gaps: vec![AudioGap {
                from: None,
                to: first,
            }],
            ..covered()
        };
        assert!(copies_both(&at(latest)));
        let later = latest.add(Rational::new(1, 48_000).unwrap()).unwrap();
        assert_refused_both(CopyRefusal::LateStart, &at(later));
    }

    #[test]
    fn a_gap_that_holds_the_in_point_is_a_late_first_frame() {
        assert_refused_both(
            CopyRefusal::LateStart,
            &read("9", &[("9.95", "10.05")], "15.01"),
        );
        assert_refused_both(
            CopyRefusal::LateStart,
            &read("5", &[("9", "10.5")], "15.01"),
        );
        // The recording stopped at 600 s and came back at 720 s. The In point is the first picture
        // behind the break, and the first audio frame lies a little later. The bound is one packet
        // and a rounding, 23.33 ms.
        let mut probe = copy_probe();
        probe.audio.as_mut().unwrap().duration = Some(decimal("800"));
        let back_at = |to: &str| {
            copy_of(
                ExportStreams::VideoAndAudio,
                &[seconds_boundary("720", "725")],
                &probe,
                &sample_preset(),
                &read("599", &[("600", to)], "725.01"),
            )
            .audio_copy_refusal
        };
        assert_eq!(back_at("720.013"), None);
        assert_eq!(back_at("720.0233"), None);
        assert_eq!(back_at("720.0234"), Some(CopyRefusal::LateStart));
    }

    #[test]
    fn a_gap_less_than_one_longest_frame_behind_the_in_point_is_a_late_first_packet() {
        // AAC at 32000 Hz: a frame from -16 ms to 16 ms, and the next one at 48 ms. The gap is one
        // packet long, but the copy leaves out the first packet, so it starts 48 ms late.
        let first_lost = AudioFrames {
            longest_frame: Some(decimal("0.032")),
            ..read("-0.016", &[("0.016", "0.048")], "5.01")
        };
        for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
            assert_refused(
                CopyRefusal::LateStart,
                streams,
                &[seconds_boundary("0", "5")],
                &copy_probe(),
                &sample_preset(),
                &first_lost,
            );
        }
        let frames_of = |longest: &str, gap: (&str, &str)| AudioFrames {
            longest_frame: Some(decimal(longest)),
            ..read("9", &[gap], "15.01")
        };
        // Frames of 20 ms. The frame behind a gap that starts less than one frame behind the In point
        // can start one packet and 2 ms behind that point. So a gap of one packet can start up to 2 ms
        // behind it.
        assert!(copies_both(&frames_of("0.02", ("10", "10.02"))));
        assert!(copies_both(&frames_of("0.02", ("10.002", "10.022"))));
        for gap in [("10.0021", "10.0221"), ("10.0199", "10.0399")] {
            assert_refused_both(CopyRefusal::LateStart, &frames_of("0.02", gap));
        }
        // From one frame on, a packet starts in front of the gap, and only the length of the gap
        // counts.
        assert!(copies_both(&frames_of("0.02", ("10.02", "10.04"))));
        assert_refused_both(CopyRefusal::Gap, &frames_of("0.02", ("10.02", "10.0401")));
        // Frames of 120 ms: the longest frame is not capped here, and the bound of the start is.
        assert_refused_both(
            CopyRefusal::LateStart,
            &frames_of("0.12", ("10.11", "10.115")),
        );
        assert!(copies_both(&frames_of("0.12", ("10.05", "10.062"))));
        assert!(copies_both(&frames_of("0.12", ("10.12", "10.18"))));
        assert_refused_both(CopyRefusal::Gap, &frames_of("0.12", ("10.12", "10.1801")));
    }

    #[test]
    fn a_segment_shorter_than_three_frames_is_an_encode() {
        // One frame of video at 60 fps holds no AAC packet start when the In point falls just after
        // one, and the copy would write a stream without packets. The bound is three of the longest
        // frames, not capped.
        let three = Rational::new(3, 1).unwrap().mul(aac_frame()).unwrap();
        let ticks = three.mul(Rational::new(90_000, 1).unwrap()).unwrap();
        assert_eq!(
            ticks.den(),
            1,
            "three AAC frames are whole ticks of 1/90000"
        );
        let from = 900_000;
        let read_around = || read("9.99", &[], "10.1");
        for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
            assert_refused(
                CopyRefusal::ShortSegment,
                streams,
                &[boundary(from, from + ticks.num() - 1)],
                &copy_probe(),
                &sample_preset(),
                &read_around(),
            );
            let plan = copy_of(
                streams,
                &[boundary(from, from + ticks.num())],
                &copy_probe(),
                &sample_preset(),
                &read_around(),
            );
            assert!(plan.copied_audio.is_some(), "{:?}", plan.audio_copy_refusal);
        }
        // Long frames make a longer shortest segment: 120 ms Opus frames ask for 0.36 s.
        let long = AudioFrames {
            longest_frame: Some(decimal("0.12")),
            ..read("9.99", &[], "10.5")
        };
        assert_refused(
            CopyRefusal::ShortSegment,
            ExportStreams::VideoAndAudio,
            &[seconds_boundary("10", "10.35")],
            &copy_probe(),
            &sample_preset(),
            &long,
        );
    }

    #[test]
    fn a_gap_longer_than_one_packet_inside_the_segment_is_an_encode() {
        // 85 ms inside the segment: the gaps of the bound join it, and the fine gaps show it.
        let joined = read("9.99", &[("12", "12.085")], "15.01");
        assert!(joined.gaps.iter().all(|gap| gap.from.is_none()));
        assert_refused_both(CopyRefusal::Gap, &joined);
        // A gap that starts inside the segment and ends after it.
        assert_refused_both(CopyRefusal::Gap, &read("9.99", &[("14.9", "15.5")], "16"));
        // A gap of one packet or less is one packet of error, as at the ends.
        assert!(copies_both(&read("9.99", &[("12", "12.02")], "15.01")));
        // A gap that ends in front of the In point leaves the segment covered.
        assert!(copies_both(&read("0", &[("1", "9.99")], "15.01")));
    }

    #[test]
    fn the_last_frame_may_end_up_to_one_packet_before_the_out_point() {
        let one = Rational::new(15, 1).unwrap().sub(aac_frame()).unwrap();
        let ending = |end: Rational| AudioFrames {
            end: Some(end),
            ..covered()
        };
        assert!(copies_both(&ending(one)));
        let earlier = one.sub(Rational::new(1, 48_000).unwrap()).unwrap();
        assert_refused_both(CopyRefusal::EarlyEnd, &ending(earlier));
        // Audio that ends in front of the In point: the read found frames, and none in the segment.
        assert_refused_both(CopyRefusal::EarlyEnd, &read("5", &[], "9.9"));
    }

    #[test]
    fn one_packet_is_never_more_than_the_cap() {
        // Frames of 120 ms, as Opus can write them: each end may still lie only 60 ms off.
        let long = |end: &str| AudioFrames {
            longest_frame: Some(decimal("0.12")),
            ..read("9.99", &[], end)
        };
        assert!(copies_both(&long("14.94")));
        assert_refused_both(CopyRefusal::EarlyEnd, &long("14.939"));
    }

    #[test]
    fn the_muxer_of_the_output_decides_which_codecs_copy() {
        let mut mkv = sample_preset();
        mkv.container = Container::Mkv;
        let mut mov = sample_preset();
        mov.container = Container::Mov;
        let copies = |codec: &str, preset: &Preset, streams: ExportStreams| {
            let mut probe = copy_probe();
            probe.audio.as_mut().unwrap().codec = Some(codec.to_owned());
            copy_of(streams, &[copy_segment()], &probe, preset, &covered())
                .copied_audio
                .is_some()
        };
        let video_and_audio = ExportStreams::VideoAndAudio;
        assert!(copies("opus", &mkv, video_and_audio));
        assert!(copies("opus", &mkv, ExportStreams::AudioOnly));
        assert!(!copies("opus", &mov, video_and_audio));
        // An audio-only export of a MOV preset writes through the `mp4` muxer.
        assert!(!copies("opus", &mov, ExportStreams::AudioOnly));
        for codec in ["aac", "mp3", "ac3"] {
            for preset in [&sample_preset(), &mkv, &mov] {
                for streams in [video_and_audio, ExportStreams::AudioOnly] {
                    assert!(copies(codec, preset, streams), "{codec} {streams:?}");
                }
            }
        }
    }

    #[test]
    fn the_aac_of_an_mpeg_ts_source_converts_from_adts() {
        let mut probe = copy_probe();
        probe.format_names = vec!["mpegts".to_owned()];
        let plan = copy_of(
            ExportStreams::VideoAndAudio,
            &[copy_segment()],
            &probe,
            &sample_preset(),
            &covered(),
        );
        assert!(plan.copied_audio.unwrap().adts_to_asc);
        probe.audio.as_mut().unwrap().codec = Some("mp3".to_owned());
        let plan = copy_of(
            ExportStreams::VideoAndAudio,
            &[copy_segment()],
            &probe,
            &sample_preset(),
            &covered(),
        );
        assert!(!plan.copied_audio.unwrap().adts_to_asc);
    }

    #[test]
    fn a_copy_never_hides_a_refusal_of_the_plan() {
        // A source whose audio has no rate is refused as for an encode, and an audio-only export
        // of a source without audio too.
        let mut unknown = copy_probe();
        unknown.audio.as_mut().unwrap().sample_rate = None;
        assert_eq!(
            plan_copy(
                ExportStreams::VideoAndAudio,
                &[copy_segment()],
                &unknown,
                &sample_preset(),
                &covered(),
            ),
            Err(ExportErrorCode::SourceAudioRateUnknown)
        );
        assert_eq!(
            plan_copy(
                ExportStreams::AudioOnly,
                &[copy_segment()],
                &sample_probe(),
                &sample_preset(),
                &covered(),
            ),
            Err(ExportErrorCode::SourceHasNoAudio)
        );
    }

    // -- several sources (ADR 053) ----------------------------------------------------------

    #[cfg(windows)]
    const SOURCES: [&str; 4] = [
        r"C:\media\source.mp4",
        r"C:\media\second.mov",
        r"C:\media\third.mkv",
        r"C:\media\fourth.mkv",
    ];
    #[cfg(not(windows))]
    const SOURCES: [&str; 4] = [
        "/media/source.mp4",
        "/media/second.mov",
        "/media/third.mkv",
        "/media/fourth.mkv",
    ];

    /// The path facts of [`valid_path_facts`], with every path of [`SOURCES`] a file of its own.
    fn several_path_facts() -> HashMap<PathBuf, PathFacts> {
        let mut facts = valid_path_facts();
        for (identity, source) in (1..).zip(SOURCES) {
            facts.insert(PathBuf::from(source), present_file(identity));
        }
        facts
    }

    /// A piece of the source `source` from `in_pts` to `out_pts`.
    fn piece(source: usize, in_pts: i64, out_pts: i64) -> SegmentBoundary {
        SegmentBoundary {
            source,
            in_pts: Pts::new(in_pts),
            out_pts: Pts::new(out_pts),
        }
    }

    /// A probe of a `width`x`height` video with the SAR `sar`, the rotation `rotation` and the
    /// nominal rate `rate`, at the time base of 1/90000 and without audio.
    fn video_probe(
        width: u32,
        height: u32,
        sar: Option<(i64, i64)>,
        rotation: u16,
        rate: Option<(i64, i64)>,
    ) -> MediaProbe {
        let rate = rate.map(|(num, den)| Rational::new(num, den).unwrap());
        MediaProbe {
            width,
            height,
            sample_aspect_ratio: sar.map(|(num, den)| Rational::new(num, den).unwrap()),
            rotation,
            avg_frame_rate: rate,
            r_frame_rate: rate,
            ..sample_probe()
        }
    }

    /// An audio stream at `index` of `rate` Hz with `channels` channels in `layout`.
    fn audio_stream(index: u32, rate: u32, channels: u32, layout: Option<&str>) -> AudioProbe {
        AudioProbe {
            index,
            codec: Some("aac".to_owned()),
            sample_rate: Some(rate),
            channels: Some(channels),
            start_time: None,
            duration: None,
            tagged_end: None,
            channel_layout: layout.map(str::to_owned),
            reported_packets: None,
            holds_no_packets: false,
            time_base: None,
        }
    }

    /// The audio from the first to the second time, in tenths of a second, in the format `(sample
    /// format, layout, channels)`. A frame has 4800 samples, and it lasts the given time in
    /// milliseconds: 100 at 48000 Hz.
    type FormatPart<'a> = (i64, i64, (&'a str, &'a str, u32), i64);

    const STEREO: (&str, &str, u32) = ("fltp", "stereo", 2);
    const SURROUND: (&str, &str, u32) = ("fltp", "5.1(side)", 6);
    const MONO: (&str, &str, u32) = ("fltp", "mono", 1);

    /// The list of the formats of a source of 48000 Hz whose audio has `parts`, from one read.
    fn formats_of(parts: &[FormatPart<'_>]) -> Vec<RangeFormats> {
        let range_end = Rational::new(1_000_000, 1).unwrap();
        let mut fold = FormatFold::new(48_000, range_end, &[]).unwrap();
        for &(start, end, (sample_format, layout, channels), length) in parts {
            let starts = (0..).map(|index| start * 100 + index * length);
            for start in starts.take_while(|&start| start < end * 100) {
                fold.add(&FormatFrame {
                    start: Rational::new(start, 1000).unwrap(),
                    time: FrameTime::Own,
                    samples: 4800,
                    sample_format: Some(sample_format),
                    channels: Some(channels),
                    layout: Some(layout),
                })
                .unwrap();
            }
        }
        vec![fold.finish().unwrap()]
    }

    /// A read that found the formats of `parts` and no gap.
    fn formats_read(parts: &[FormatPart<'_>]) -> AudioFrames {
        AudioFrames {
            formats: formats_of(parts),
            ..AudioFrames::default()
        }
    }

    /// Plan `pieces` of the sources `probes`, at the paths of [`SOURCES`] in that order.
    fn plan_sources(
        streams: ExportStreams,
        probes: &[MediaProbe],
        pieces: &[SegmentBoundary],
        preset: &Preset,
    ) -> Result<ExportPlan, ExportErrorCode> {
        let frames = vec![AudioFrames::default(); probes.len()];
        plan_sources_reading(streams, probes, &frames, pieces, preset)
    }

    /// [`plan_sources`] after the reads `frames` of the audio frames, one for each source.
    pub(crate) fn plan_sources_reading(
        streams: ExportStreams,
        probes: &[MediaProbe],
        frames: &[AudioFrames],
        pieces: &[SegmentBoundary],
        preset: &Preset,
    ) -> Result<ExportPlan, ExportErrorCode> {
        let sources: Vec<PlanSource<'_>> = probes
            .iter()
            .zip(frames)
            .zip(SOURCES)
            .map(|((probe, audio_frames), path)| PlanSource {
                path: Path::new(path),
                probe,
                audio_frames,
                other_audio_config: false,
                pictures: &[],
            })
            .collect();
        build_plan(
            &PlanRequest {
                sources: &sources,
                destination: Some(Path::new(DESTINATION)),
                segments: pieces,
                preset,
                streams,
                audio_mode: ExportAudioMode::Encode,
                audio_gain_tenths_db: None,
            },
            inspect_from(several_path_facts()),
        )
    }

    #[test]
    fn the_cuts_count_in_the_ticks_of_their_source_and_compare_in_seconds() {
        // The gap of 40 s at 44100 Hz has fewer ticks than the gap of 39 s at 48000 Hz, but it is
        // longer, so it gets the cut. The third source has no audio stream, and no cut.
        let source = |rate: u32| MediaProbe {
            audio: Some(audio_stream(1, rate, 2, None)),
            ..sample_probe()
        };
        let read = |to: i64| AudioFrames {
            gaps: vec![whole_gap(10, to)],
            end: Rational::new(100, 1),
            ..AudioFrames::default()
        };
        let probes = [source(48_000), source(44_100), sample_probe()];
        let frames = [read(49), read(50), AudioFrames::default()];
        let seconds = 90_000;
        let pieces = [
            piece(0, 0, 60 * seconds),
            piece(1, 0, 60 * seconds),
            piece(2, 0, 60 * seconds),
        ];
        for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
            let plan =
                plan_sources_reading(streams, &probes, &frames, &pieces, &sample_preset()).unwrap();
            assert_eq!(
                cuts(&plan),
                [
                    vec![],
                    vec![AudioCut {
                        start: 10 * 44_100 + 11_025,
                        end: 50 * 44_100 - 11_025
                    }],
                    vec![]
                ],
                "{streams:?}"
            );
        }
    }

    #[test]
    fn the_sum_of_the_gaps_of_sources_with_other_rates_does_not_overflow() {
        // Each source has frames of 1024 samples at 0 s, at 6 s and at `last`, and one piece from
        // 1 s to 2 s behind `last`. With `last` at 9 s, the exact sum of the gaps in front of the
        // last frames is 31627303718152802524/2654484485759879997 s, about 11.9 s. Its numerator
        // does not fit in an `i64`.
        let rates = [47_999, 48_001, 48_002, 48_003];
        let probes = rates.map(|rate| MediaProbe {
            audio: Some(audio_stream(1, rate, 2, None)),
            ..sample_probe()
        });
        let cuts_with_the_last_frame_at = |last: i64| {
            let frames = rates.map(|rate| {
                let whole = |seconds: i64| Rational::new(seconds, 1).unwrap();
                let frame = Rational::new(1024, i64::from(rate)).unwrap();
                let end_of_frame = |start: i64| whole(start).add(frame);
                AudioFrames {
                    gaps: vec![
                        audio_gap(None, "0"),
                        AudioGap {
                            from: end_of_frame(0),
                            to: whole(6),
                        },
                        AudioGap {
                            from: end_of_frame(6),
                            to: whole(last),
                        },
                    ],
                    end: end_of_frame(last),
                    ..AudioFrames::default()
                }
            });
            let pieces = [0, 1, 2, 3].map(|source| piece(source, 90_000, (last + 2) * 90_000));
            let plan = plan_sources_reading(
                ExportStreams::VideoAndAudio,
                &probes,
                &frames,
                &pieces,
                &sample_preset(),
            );
            cuts(&plan.unwrap())
        };
        // The gap at the In point of each piece gets its cut, from 1.25 s to 5.75 s.
        let mut expected = rates.map(i64::from).map(|rate| {
            vec![AudioCut {
                start: rate + rate / 4,
                end: 23 * rate / 4,
            }]
        });
        assert_eq!(cuts_with_the_last_frame_at(9), expected);
        // With `last` at 26 s, the four gaps add up to 79.9 s. The gap of the highest rate is the
        // longest one, because its frame is the shortest, and its cut is enough.
        expected[3].push(AudioCut {
            start: 6 * 48_003 + 1024 + 48_003 / 4,
            end: 103 * 48_003 / 4,
        });
        assert_eq!(cuts_with_the_last_frame_at(26), expected);
    }

    #[test]
    fn the_cuts_of_rule_three_count_for_the_whole_export() {
        // One piece of each of two sources. Each piece counts 61 s until all of its gaps have a
        // cut.
        let source = MediaProbe {
            audio: Some(audio_stream(1, 48_000, 2, None)),
            ..sample_probe()
        };
        let probes = [source.clone(), source];
        let counts = |second: i64| {
            let reads = [128, second].map(|count| regular_gaps(0, count, 61));
            let pieces = [0, 1].map(|source| piece(source, 0, (reads[source].1 + 1) * 90_000));
            let frames = reads.map(|(gaps, end)| AudioFrames {
                gaps,
                end: Rational::new(end + 1, 1),
                ..AudioFrames::default()
            });
            plan_sources_reading(
                ExportStreams::VideoAndAudio,
                &probes,
                &frames,
                &pieces,
                &sample_preset(),
            )
            .map(|plan| [0, 1].map(|piece| cuts(&plan)[piece].len()))
        };
        assert_eq!(counts(128).unwrap(), [128, 128]);
        assert_eq!(counts(129).unwrap_err(), ExportErrorCode::AudioGapTooLong);
    }

    #[test]
    fn a_cut_needs_no_special_rate_or_layout() {
        // The first piece holds the whole gap, and the second one starts inside it. The silence
        // prefix that the cut at an In point replaces had exceptions for these rates and layouts
        // (ADR 014 measurement 27).
        let segments = [seconds_boundary("5", "90"), seconds_boundary("75", "90")];
        let gaps = [audio_gap(None, "0"), audio_gap(Some("10"), "80")];
        for (rate, channels, layout) in [
            (352_800, 2, "stereo"),
            (48_000, 2, "binaural"),
            (48_000, 4, "ambisonic 1"),
        ] {
            let probe = MediaProbe {
                audio: Some(audio_stream(1, rate, channels, Some(layout))),
                ..sample_probe()
            };
            let rate = i64::from(rate);
            for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
                let plan = plan_streams_with_gaps(
                    streams,
                    &segments,
                    &probe,
                    &sample_preset(),
                    valid_path_facts(),
                    &gaps,
                );
                let cut_from = |second: i64| {
                    [AudioCut {
                        start: second * rate + rate / 4,
                        end: 80 * rate - rate / 4,
                    }]
                };
                assert_eq!(
                    cuts(&plan.unwrap()),
                    [cut_from(10), cut_from(75)],
                    "{rate} Hz, {layout}, {streams:?}"
                );
            }
        }
    }

    /// The canvas and the fit of each source of a plan of one piece of each of `probes`.
    fn geometry_of(
        probes: &[MediaProbe],
        resolution: ResolutionSetting,
    ) -> (Option<Resolution>, Vec<Option<VideoFit>>) {
        let pieces: Vec<SegmentBoundary> = (0..probes.len())
            .map(|source| piece(source, 0, 90_000))
            .collect();
        let preset = Preset {
            resolution,
            ..sample_preset()
        };
        let plan = plan_sources(ExportStreams::VideoOnly, probes, &pieces, &preset).unwrap();
        let whole = |fit: &SourceFit| match fit {
            SourceFit::Whole(fit) => *fit,
            SourceFit::EachPicture(fit) => panic!("no picture changes here: {fit:?}"),
        };
        let fits = plan.sources.iter();
        let fits = fits.map(|source| source.fit.as_ref().map(whole)).collect();
        (video(&plan).canvas, fits)
    }

    fn fit(width: u32, height: u32, x: u32, y: u32) -> Option<VideoFit> {
        Some(VideoFit {
            width,
            height,
            x,
            y,
        })
    }

    #[test]
    fn an_anamorphic_source_beside_a_full_hd_source_fits_the_full_hd_canvas() {
        // 720x480 at 32:27 shows 853x480 at 16:9 exactly, so it fills 1920x1080. Its SAR is not
        // 1, so it gets the fit step even though its aspect ratio is the canvas's.
        let anamorphic = video_probe(720, 480, Some((32, 27)), 0, Some((30_000, 1001)));
        let full_hd = video_probe(1920, 1080, None, 0, Some((30, 1)));
        assert_eq!(
            geometry_of(&[anamorphic, full_hd], ResolutionSetting::Source),
            (
                Some(Resolution { w: 1920, h: 1080 }),
                vec![fit(1920, 1080, 0, 0), None]
            )
        );
    }

    #[test]
    fn a_portrait_source_after_a_landscape_source_is_pillarboxed_on_the_landscape_canvas() {
        // The two display sizes have the same area, so the source of the earlier piece wins. The
        // portrait picture is 1080 high and 1080 x 9/16 = 607.5 wide, which rounds to 608, at
        // x = (1920 - 608) / 2 = 656. A coded portrait and a rotated landscape show the same.
        let landscape = video_probe(1920, 1080, None, 0, Some((30, 1)));
        for portrait in [
            video_probe(1080, 1920, None, 0, Some((30, 1))),
            video_probe(1920, 1080, None, 90, Some((30, 1))),
            video_probe(1920, 1080, None, 270, Some((30, 1))),
        ] {
            assert_eq!(
                geometry_of(&[landscape.clone(), portrait], ResolutionSetting::Source),
                (
                    Some(Resolution { w: 1920, h: 1080 }),
                    vec![None, fit(608, 1080, 656, 0)]
                )
            );
        }
    }

    #[test]
    fn a_portrait_source_first_gives_a_portrait_canvas() {
        let portrait = video_probe(1080, 1920, None, 0, Some((30, 1)));
        let landscape = video_probe(1920, 1080, None, 0, Some((30, 1)));
        assert_eq!(
            geometry_of(&[portrait, landscape], ResolutionSetting::Source),
            (
                Some(Resolution { w: 1080, h: 1920 }),
                vec![None, fit(1080, 608, 0, 656)]
            )
        );
    }

    #[test]
    fn sources_of_one_size_sar_and_rotation_get_no_canvas_and_no_fit() {
        // As a single source always does: an anamorphic source keeps its own SAR, and no chain
        // scales (ADR 014 measurement 16).
        let anamorphic = || video_probe(720, 480, Some((32, 27)), 0, Some((30, 1)));
        assert_eq!(
            geometry_of(&[anamorphic(), anamorphic()], ResolutionSetting::Source),
            (None, vec![None, None])
        );
        assert_eq!(
            geometry_of(&[anamorphic()], ResolutionSetting::Source),
            (None, vec![None])
        );
        // An unknown SAR reads as square pixels, as the probe reads it.
        let square = video_probe(1920, 1080, Some((1, 1)), 0, Some((30, 1)));
        let unknown = video_probe(1920, 1080, None, 0, Some((30, 1)));
        assert_eq!(
            geometry_of(&[square, unknown], ResolutionSetting::Source),
            (None, vec![None, None])
        );
        // Another rotation of the same coded size is another picture.
        let rotated = video_probe(1920, 1080, None, 90, Some((30, 1)));
        let upright = video_probe(1920, 1080, None, 0, Some((30, 1)));
        assert_eq!(
            geometry_of(&[upright, rotated], ResolutionSetting::Source).0,
            Some(Resolution { w: 1920, h: 1080 })
        );
    }

    #[test]
    fn a_preset_size_is_the_canvas_with_even_sides_and_fits_every_source() {
        // An odd side loses one pixel, and a side of 1 becomes 2. A source of the canvas's size
        // and square pixels needs no fit; one of another aspect ratio is pillarboxed.
        let full_hd = video_probe(1920, 1080, None, 0, Some((30, 1)));
        assert_eq!(
            geometry_of(
                std::slice::from_ref(&full_hd),
                ResolutionSetting::Custom(Resolution { w: 1281, h: 721 })
            ),
            (
                Some(Resolution { w: 1280, h: 720 }),
                vec![fit(1280, 720, 0, 0)]
            )
        );
        assert_eq!(
            geometry_of(
                std::slice::from_ref(&full_hd),
                ResolutionSetting::Custom(Resolution { w: 1920, h: 1080 })
            ),
            (Some(Resolution { w: 1920, h: 1080 }), vec![None])
        );
        let four_three = video_probe(640, 480, None, 0, Some((30, 1)));
        assert_eq!(
            geometry_of(
                &[four_three],
                ResolutionSetting::Custom(Resolution { w: 1920, h: 1080 })
            ),
            (
                Some(Resolution { w: 1920, h: 1080 }),
                vec![fit(1440, 1080, 240, 0)]
            )
        );
        assert_eq!(
            geometry_of(
                &[full_hd],
                ResolutionSetting::Custom(Resolution { w: 1, h: 3 })
            )
            .0,
            Some(Resolution { w: 2, h: 2 })
        );
    }

    #[test]
    fn the_fit_rounds_to_an_even_side_a_tie_up_and_each_offset_down_to_an_even_number() {
        let canvas = Resolution { w: 1920, h: 1080 };
        let aspect = |num: i64, den: i64| Rational::new(num, den).unwrap();
        // 1080 x 607/1080 = 607, an odd number: the tie between 606 and 608 goes up.
        assert_eq!(
            fit_on_canvas(canvas, aspect(607, 1080)),
            fit(608, 1080, 656, 0)
        );
        // 1080 x 605.9/1080 rounds to 606, and the half of 1314 is 657, rounded down to 656.
        assert_eq!(
            fit_on_canvas(canvas, aspect(6059, 10_800)),
            fit(606, 1080, 656, 0)
        );
        // A wide picture takes the width, and its height rounds: 1920 / (21/9) = 822.86 -> 822,
        // at y = 129 rounded down to 128.
        assert_eq!(fit_on_canvas(canvas, aspect(21, 9)), fit(1920, 822, 0, 128));
        // The canvas's own aspect ratio fills it.
        assert_eq!(fit_on_canvas(canvas, aspect(16, 9)), fit(1920, 1080, 0, 0));
        // A side never rounds to nothing.
        assert_eq!(
            fit_on_canvas(canvas, aspect(1, 100_000)),
            fit(2, 1080, 958, 0)
        );
    }

    #[test]
    fn the_display_size_rounds_the_width_half_up_and_swaps_for_a_quarter_turn() {
        // 720 x 32/27 = 853.33 -> 853; 704 x 10/11 = 640 exactly; 3 x 1/2 = 1.5 -> 2.
        let size_of = |width: u32, sar: (i64, i64), rotation: u16| {
            let geometry =
                display_geometry(&video_probe(width, 480, Some(sar), rotation, None)).unwrap();
            (geometry.width, geometry.height)
        };
        assert_eq!(size_of(720, (32, 27), 0), (853, 480));
        assert_eq!(size_of(704, (10, 11), 0), (640, 480));
        assert_eq!(size_of(3, (1, 2), 0), (2, 480));
        assert_eq!(size_of(720, (32, 27), 90), (480, 853));
        assert_eq!(size_of(720, (32, 27), 180), (853, 480));
    }

    /// The part of a source from `start` on, in ticks of 1/90000 s, whose pictures have `size` and
    /// the sample aspect ratio `sar`.
    fn pictures_from(start: i64, size: (u32, u32), sar: (i64, i64)) -> PictureRun {
        PictureRun {
            start: Pts::new(start),
            format: PictureFormat {
                width: size.0,
                height: size.1,
                sample_aspect_ratio: Rational::new(sar.0, sar.1).unwrap(),
            },
        }
    }

    /// The plan of `pieces` of sources with the probes and the pictures of `sources`.
    fn plan_of_pictures(
        sources: &[(MediaProbe, Vec<PictureRun>)],
        pieces: &[SegmentBoundary],
        resolution: ResolutionSetting,
    ) -> ExportPlan {
        let frames = AudioFrames::default();
        let sources: Vec<PlanSource<'_>> = sources
            .iter()
            .zip(SOURCES)
            .map(|((probe, pictures), path)| PlanSource {
                path: Path::new(path),
                probe,
                audio_frames: &frames,
                other_audio_config: false,
                pictures,
            })
            .collect();
        let preset = Preset {
            resolution,
            ..sample_preset()
        };
        let request = PlanRequest {
            sources: &sources,
            destination: Some(Path::new(DESTINATION)),
            segments: pieces,
            preset: &preset,
            streams: ExportStreams::VideoOnly,
            audio_mode: ExportAudioMode::Encode,
            audio_gain_tenths_db: None,
        };
        build_plan(&request, inspect_from(several_path_facts())).unwrap()
    }

    #[test]
    fn the_canvas_of_a_changing_source_has_the_largest_size_of_the_marked_parts() {
        // The size of the probe is the one of the first part. The largest part is from 20 s to 30 s.
        let second = 90_000;
        let one = (1, 1);
        let source = (
            video_probe(1280, 720, None, 0, Some((30, 1))),
            vec![
                pictures_from(second, (1280, 720), one),
                pictures_from(10 * second, (640, 360), one),
                pictures_from(20 * second, (1920, 1080), one),
                pictures_from(30 * second, (853, 481), one),
            ],
        );
        let sources = std::slice::from_ref(&source);
        for (pieces, wanted) in [
            // One part alone, also with points on its limits. The Out point is not in the piece.
            (&[(2, 4)][..], (1280, 720)),
            (&[(1, 10)], (1280, 720)),
            (&[(10, 20)], (640, 360)),
            (&[(12, 14), (15, 16)], (640, 360)),
            (&[(20, 30)], (1920, 1080)),
            // A side of the canvas is even.
            (&[(30, 40)], (852, 480)),
            // A piece in front of the first known picture.
            (&[(0, 1)], (1280, 720)),
            // Two parts, in one piece and in two, in any order.
            (&[(8, 12)], (1280, 720)),
            (&[(12, 14), (2, 4)], (1280, 720)),
            (&[(12, 14), (31, 32)], (852, 480)),
            // The largest part lies inside the piece.
            (&[(12, 32)], (1920, 1080)),
        ] {
            let pieces: Vec<_> = pieces
                .iter()
                .map(|&(from, to)| piece(0, from * second, to * second))
                .collect();
            let plan = plan_of_pictures(sources, &pieces, ResolutionSetting::Source);
            let (w, h) = wanted;
            assert_eq!(video(&plan).canvas, Some(Resolution { w, h }), "{pieces:?}");
            // Each picture of the source gets its fit, also when the pieces hold one size: the
            // decoder passes other sizes.
            assert!(matches!(
                plan.sources[0].fit,
                Some(SourceFit::EachPicture(_))
            ));
        }
        // The size of the preset is the canvas, and the pictures still get their fit.
        let custom = Resolution { w: 1000, h: 500 };
        let pieces = [piece(0, 2 * second, 4 * second)];
        let plan = plan_of_pictures(sources, &pieces, ResolutionSetting::Custom(custom));
        assert_eq!(video(&plan).canvas, Some(custom));
        assert!(matches!(
            plan.sources[0].fit,
            Some(SourceFit::EachPicture(_))
        ));
    }

    #[test]
    fn the_canvas_of_two_sources_counts_the_sizes_of_a_changing_one() {
        let second = 90_000;
        let steady = (video_probe(1280, 720, None, 0, Some((30, 1))), Vec::new());
        let changing = (
            video_probe(1280, 720, None, 0, Some((30, 1))),
            vec![
                pictures_from(0, (1280, 720), (1, 1)),
                pictures_from(10 * second, (720, 1280), (1, 1)),
                // This shows 1920x1080.
                pictures_from(20 * second, (1440, 1080), (4, 3)),
            ],
        );
        let sources = [steady, changing];
        let plan = |from: i64, to: i64| {
            let pieces = [piece(0, 0, second), piece(1, from * second, to * second)];
            plan_of_pictures(&sources, &pieces, ResolutionSetting::Source)
        };
        // The size of the steady source is the canvas, so that source keeps its pictures. The first
        // one of two equal areas wins.
        for (from, to) in [(0, 5), (10, 15)] {
            let plan = plan(from, to);
            let canvas = Some(Resolution { w: 1280, h: 720 });
            assert_eq!(video(&plan).canvas, canvas);
            assert_eq!(plan.sources[0].fit, None);
            assert!(plan.sources[1].fit.is_some());
        }
        let plan = plan(15, 25);
        let canvas = Some(Resolution { w: 1920, h: 1080 });
        assert_eq!(video(&plan).canvas, canvas);
        let whole = fit(1920, 1080, 0, 0).map(SourceFit::Whole);
        assert_eq!(plan.sources[0].fit, whole);
        let wanted = PictureFit {
            sample_aspect_ratio: Rational::new(1, 1).unwrap(),
            others: vec![(1440, 1080, Rational::new(4, 3).unwrap())],
        };
        assert_eq!(plan.sources[1].fit, Some(SourceFit::EachPicture(wanted)));
    }

    #[test]
    fn the_fit_names_each_size_with_another_aspect_ratio_once() {
        let (anamorphic, square) = ((4, 3), (1, 1));
        let runs = [
            pictures_from(0, (1440, 1080), anamorphic),
            pictures_from(1, (1920, 1080), square),
            pictures_from(2, (720, 540), anamorphic),
            pictures_from(3, (1920, 1080), square),
            pictures_from(4, (1280, 720), square),
            // One size with two aspect ratios keeps the first one.
            pictures_from(5, (1440, 1080), square),
            pictures_from(6, (1280, 720), anamorphic),
        ];
        let one = Rational::new(1, 1).unwrap();
        assert_eq!(
            picture_fit(&runs),
            Some(PictureFit {
                sample_aspect_ratio: Rational::new(4, 3).unwrap(),
                others: vec![(1920, 1080, one), (1280, 720, one)],
            })
        );
        assert_eq!(picture_fit(&[]), None);
    }

    #[test]
    fn the_canvas_and_the_fit_take_one_aspect_ratio_for_a_size_from_the_marked_parts() {
        let second = 90_000;
        let (square, anamorphic) = ((1, 1), (4, 3));
        // One coded size shows 720x480 up to 10 s, and 960x480 behind that.
        let source = (
            video_probe(720, 480, None, 0, Some((30, 1))),
            vec![
                pictures_from(0, (720, 480), square),
                pictures_from(10 * second, (720, 480), anamorphic),
            ],
        );
        let sources = std::slice::from_ref(&source);
        for (pieces, width, sar) in [
            (&[(2, 4)][..], 720, square),
            // The part in front of the change is near the piece, but not in it.
            (&[(12, 14)], 960, anamorphic),
            // With both in the output, the first one counts for all pictures of this size.
            (&[(8, 12)], 720, square),
            (&[(12, 14), (2, 4)], 960, anamorphic),
        ] {
            let pieces: Vec<_> = pieces
                .iter()
                .map(|&(from, to)| piece(0, from * second, to * second))
                .collect();
            let plan = plan_of_pictures(sources, &pieces, ResolutionSetting::Source);
            let canvas = Some(Resolution { w: width, h: 480 });
            assert_eq!(video(&plan).canvas, canvas, "{pieces:?}");
            let wanted = PictureFit {
                sample_aspect_ratio: Rational::new(sar.0, sar.1).unwrap(),
                others: Vec::new(),
            };
            assert_eq!(plan.sources[0].fit, Some(SourceFit::EachPicture(wanted)));
        }
    }

    #[test]
    fn the_plan_takes_each_size_of_the_marked_parts_once() {
        let runs: Vec<PictureRun> = (0..1_000)
            .map(|index| {
                let size = [(64, 48), (80, 48), (96, 48)][index as usize % 3];
                pictures_from(index * 10, size, (1, 1))
            })
            .collect();
        let held = |pieces: &[SegmentBoundary]| -> Vec<(i64, u32)> {
            held_runs(0, &runs, pieces)
                .iter()
                .map(|run| (run.start.value(), run.format.width))
                .collect()
        };
        let whole = piece(0, 0, 10_000);
        assert_eq!(held(&[whole; 100]), [(0, 64), (10, 80), (20, 96)]);
        assert_eq!(
            held(&[piece(0, 45, 55), whole]),
            [(40, 80), (50, 96), (0, 64)]
        );
        assert_eq!(held(&[piece(0, 42, 48), piece(1, 0, 100)]), [(40, 80)]);
    }

    /// The value of the FFmpeg expression `text` for a picture of `iw`x`ih`. It knows what the fit
    /// step writes: numbers, `iw`, `ih`, the operators, brackets, and some functions.
    fn value_of(text: &str, iw: f64, ih: f64) -> f64 {
        struct Reader<'a> {
            rest: &'a str,
            iw: f64,
            ih: f64,
        }
        impl Reader<'_> {
            fn takes(&mut self, sign: &str) -> bool {
                let rest = self.rest.strip_prefix(sign);
                self.rest = rest.unwrap_or(self.rest);
                rest.is_some()
            }
            fn sum(&mut self) -> f64 {
                let mut value = self.product();
                loop {
                    if self.takes("+") {
                        value += self.product();
                    } else if self.takes("-") {
                        value -= self.product();
                    } else {
                        return value;
                    }
                }
            }
            fn product(&mut self) -> f64 {
                let mut value = self.factor();
                loop {
                    if self.takes("*") {
                        value *= self.factor();
                    } else if self.takes("/") {
                        value /= self.factor();
                    } else {
                        return value;
                    }
                }
            }
            fn factor(&mut self) -> f64 {
                if self.takes("(") {
                    let value = self.sum();
                    assert!(self.takes(")"), "{}", self.rest);
                    return value;
                }
                let is_word = |one: char| one.is_ascii_alphanumeric() || one == '.';
                let end = self.rest.find(|one| !is_word(one));
                let (word, rest) = self.rest.split_at(end.unwrap_or(self.rest.len()));
                self.rest = rest;
                match word {
                    "iw" => return self.iw,
                    "ih" => return self.ih,
                    _ => {}
                }
                if !self.takes("(") {
                    return word.parse().unwrap();
                }
                let mut values = vec![self.sum()];
                while self.takes(",") {
                    values.push(self.sum());
                }
                assert!(self.takes(")"), "{}", self.rest);
                match (word, &values[..]) {
                    ("if", [test, yes, no]) => {
                        if *test == 0.0 {
                            *no
                        } else {
                            *yes
                        }
                    }
                    ("gt", [a, b]) => f64::from(u8::from(a > b)),
                    ("eq", [a, b]) => f64::from(u8::from(a == b)),
                    ("max", [a, b]) => a.max(*b),
                    ("floor", [a]) => a.floor(),
                    _ => panic!("{word}{values:?}"),
                }
            }
        }
        let mut reader = Reader { rest: text, iw, ih };
        let value = reader.sum();
        assert_eq!(reader.rest, "", "{text}");
        value
    }

    #[test]
    fn the_expressions_of_the_fit_give_the_numbers_of_the_plan_for_each_picture() {
        let one = (1, 1);
        let mut runs = vec![
            pictures_from(0, (1920, 1080), one),
            pictures_from(0, (1280, 720), one),
            pictures_from(0, (1080, 1920), one),
            pictures_from(0, (720, 576), (64, 45)),
            pictures_from(0, (720, 480), (8, 9)),
            pictures_from(0, (720, 482), (32, 27)),
            pictures_from(0, (1440, 1080), (4, 3)),
            pictures_from(0, (1, 4000), one),
            pictures_from(0, (4000, 1), one),
            pictures_from(0, (853, 481), one),
            pictures_from(0, (606, 1080), one),
            pictures_from(0, (607, 1080), one),
            pictures_from(0, (2, 2), one),
        ];
        // Many sizes near each other, for the ties of the rounding.
        for side in 0..40 {
            runs.push(pictures_from(0, (640 + side, 480), one));
            runs.push(pictures_from(0, (639, 460 + side), (16, 15)));
        }
        let probe = video_probe(1920, 1080, None, 0, Some((30, 1)));
        for (w, h) in [
            (1920, 1080),
            (1080, 1920),
            (1280, 720),
            (852, 480),
            (2, 2),
            (640, 480),
        ] {
            let canvas = Resolution { w, h };
            let source = (probe.clone(), runs.clone());
            let plan = plan_of_pictures(
                &[source],
                &[piece(0, 0, 90_000)],
                ResolutionSetting::Custom(canvas),
            );
            let inputs = InputAssignment::one_per_piece(&[0]);
            let graph = encoder_graph(&plan, &inputs);
            // scale=w='<width>':h='<height>':...,pad=<w>:<h>:'<x>':'<y>':eval=frame
            let step = graph.split_once("scale=w=").unwrap().1;
            let texts: Vec<&str> = step.split('\'').skip(1).step_by(2).take(4).collect();
            let [width, height, x, y] = texts[..] else {
                panic!("{graph}");
            };
            for run in &runs {
                let format = &run.format;
                let size = (format.width, format.height);
                let sar = format.sample_aspect_ratio;
                let aspect = super::geometry_of(size, sar, 0).unwrap().aspect;
                let wanted = fit_on_canvas(canvas, aspect).unwrap();
                let of_source = |text| value_of(text, size.0.into(), size.1.into());
                let scaled = (of_source(width), of_source(height));
                let place = |text| value_of(text, scaled.0, scaled.1);
                let found = [scaled.0, scaled.1, place(x), place(y)];
                let wanted = [wanted.width, wanted.height, wanted.x, wanted.y];
                assert_eq!(
                    found,
                    wanted.map(f64::from),
                    "{size:?} {sar:?} on {canvas:?}"
                );
            }
        }
    }

    #[test]
    fn the_source_frame_rate_is_the_highest_nominal_rate_of_the_sources() {
        let at = |rate: Option<(i64, i64)>| video_probe(1920, 1080, None, 0, rate);
        let pieces = [
            piece(0, 0, 90_000),
            piece(1, 0, 90_000),
            piece(2, 0, 90_000),
        ];
        let rate_of = |probes: &[MediaProbe]| {
            plan_sources(
                ExportStreams::VideoOnly,
                probes,
                &pieces[..probes.len()],
                &sample_preset(),
            )
            .map(|plan| video(&plan).timing)
        };
        let rate =
            |num: i64, den: i64| OutputTiming::ConstantFrameRate(Rational::new(num, den).unwrap());
        // Compared as exact rationals: 30000/1001 is below 30, and 60 is above both.
        assert_eq!(
            rate_of(&[
                at(Some((30_000, 1001))),
                at(Some((60, 1))),
                at(Some((24, 1)))
            ]),
            Ok(rate(60, 1))
        );
        assert_eq!(
            rate_of(&[at(Some((30_000, 1001))), at(Some((30, 1)))]),
            Ok(rate(30, 1))
        );
        // A source without a rate does not take part, and none at all is refused.
        assert_eq!(rate_of(&[at(None), at(Some((25, 1)))]), Ok(rate(25, 1)));
        assert_eq!(
            rate_of(&[at(None), at(None)]),
            Err(ExportErrorCode::SourceFrameRateUnknown)
        );
        // `avg_frame_rate` comes before `r_frame_rate`, as for one source.
        let mut averaged = at(Some((50, 1)));
        averaged.avg_frame_rate = Some(Rational::new(24, 1).unwrap());
        assert_eq!(rate_of(&[averaged, at(Some((30, 1)))]), Ok(rate(30, 1)));
        // An explicit rate wins, and then no source needs one.
        let preset = Preset {
            frame_rate: FrameRateSetting::Rate(Rational::new(25, 1).unwrap()),
            ..sample_preset()
        };
        let plan = plan_sources(
            ExportStreams::VideoOnly,
            &[at(None), at(None)],
            &pieces[..2],
            &preset,
        )
        .unwrap();
        assert_eq!(video(&plan).timing, rate(25, 1));
    }

    #[test]
    fn the_expected_frames_round_each_piece_on_its_own_with_a_half_away_from_zero() {
        // Three frames of a 24 fps source last 1/8 s, which is 7.5 frames at 60 fps. Each piece
        // rounds to 8, so two of them expect 16, not the 15 of the rounded sum.
        let film = video_probe(1920, 1080, None, 0, Some((24, 1)));
        let fast = video_probe(1280, 720, None, 0, Some((60, 1)));
        let pieces = [
            piece(0, 0, 11_250),
            piece(1, 0, 90_000),
            piece(0, 90_000, 101_250),
        ];
        let plan = plan_sources(
            ExportStreams::VideoOnly,
            &[film, fast],
            &pieces,
            &sample_preset(),
        )
        .unwrap();
        let frames: Vec<Option<u64>> = plan.segments.iter().map(|piece| piece.frames).collect();
        assert_eq!(frames, vec![Some(8), Some(60), Some(8)]);
        assert_eq!(plan.expected_frames(), Some(76));
    }

    #[test]
    fn each_piece_is_timed_with_its_own_source() {
        // The second source has another time base and a container start of 10 s. Its In point of
        // 20 s seeks to 20 - 10 - 5 = 5 s, and its ticks count its own audio rate.
        let mut first = video_probe(1920, 1080, None, 0, Some((30, 1)));
        first.audio = Some(audio_stream(1, 48_000, 2, Some("stereo")));
        let mut second = video_probe(1920, 1080, None, 0, Some((30, 1)));
        second.video_time_base = Rational::new(1, 1000).unwrap();
        second.format_start_time = Some(Rational::new(10, 1).unwrap());
        second.video_stream_index = 1;
        second.audio = Some(audio_stream(0, 44_100, 2, Some("stereo")));
        let pieces = [piece(0, 900_000, 990_000), piece(1, 20_000, 21_000)];
        let plan = plan_sources(
            ExportStreams::VideoAndAudio,
            &[first, second],
            &pieces,
            &sample_preset(),
        )
        .unwrap();
        assert_eq!(plan.segments[0].seek_seconds, Rational::new(5, 1));
        assert_eq!(plan.segments[1].seek_seconds, Rational::new(5, 1));
        assert_eq!(
            (
                plan.segments[0].audio_in_tick,
                plan.segments[0].audio_out_tick
            ),
            (Some(480_000), Some(528_000))
        );
        assert_eq!(
            (
                plan.segments[1].audio_in_tick,
                plan.segments[1].audio_out_tick
            ),
            (Some(882_000), Some(926_100))
        );
        assert_eq!(plan.total_duration, Rational::new(2, 1).unwrap());
        assert_eq!(plan.sources[1].video_stream_index, 1);
        assert_eq!(plan.sources[1].audio.as_ref().unwrap().stream_index, 0);
        assert_eq!(plan.sources[1].path, PathBuf::from(SOURCES[1]));
        // The single input of a source seeks for the pieces of that source only.
        assert_eq!(plan.input_seek_seconds(&[1]), Rational::new(5, 1));
    }

    #[test]
    fn the_source_audio_format_is_the_highest_rate_and_the_widest_layout() {
        let preset = Preset {
            audio_sample_rate: AudioSampleRateSetting::Source,
            audio_channels: AudioChannels::Source,
            ..sample_preset()
        };
        let with_audio = |audio: Option<AudioProbe>| MediaProbe {
            audio,
            ..sample_probe()
        };
        let pieces = [
            piece(0, 0, 90_000),
            piece(1, 0, 90_000),
            piece(2, 0, 90_000),
        ];
        let audio_of = |probes: &[MediaProbe]| {
            plan_sources(
                ExportStreams::VideoAndAudio,
                probes,
                &pieces[..probes.len()],
                &preset,
            )
            .unwrap()
            .audio
            .unwrap()
        };

        // Different layouts: the closing `aformat` names the layout of the most channels, at
        // the highest rate, and a source without audio takes part in neither.
        let audio = audio_of(&[
            with_audio(Some(audio_stream(1, 44_100, 2, Some("stereo")))),
            with_audio(None),
            with_audio(Some(audio_stream(1, 48_000, 6, Some("5.1(side)")))),
        ]);
        assert_eq!(audio.output_sample_rate, 48_000);
        assert_eq!(audio.output_layout.as_deref(), Some("5.1(side)"));
        assert_eq!(audio.absent_layout, "5.1(side)");

        // One layout: no chain names it, as for one source, and the silence of a source
        // without audio takes it.
        let audio = audio_of(&[
            with_audio(Some(audio_stream(1, 32_000, 2, Some("stereo")))),
            with_audio(Some(audio_stream(1, 44_100, 2, Some("stereo")))),
            with_audio(None),
        ]);
        assert_eq!(audio.output_sample_rate, 44_100);
        assert_eq!(audio.output_layout, None);
        assert_eq!(audio.absent_layout, "stereo");

        // Equal counts: the source of the earlier piece wins, and a layout without a plain name
        // gives the default layout of its count.
        let audio = audio_of(&[
            with_audio(Some(audio_stream(
                1,
                48_000,
                6,
                Some("6 channels (FL+FR+FC+LFE+SL+SR)"),
            ))),
            with_audio(Some(audio_stream(1, 48_000, 6, Some("5.1")))),
        ]);
        assert_eq!(audio.output_layout.as_deref(), Some("6c"));

        // A stream without packets takes part, as a stream with packets does.
        let mut empty = audio_stream(1, 96_000, 8, Some("7.1"));
        empty.holds_no_packets = true;
        let plan = plan_sources(
            ExportStreams::VideoAndAudio,
            &[
                with_audio(Some(audio_stream(1, 48_000, 2, Some("stereo")))),
                with_audio(Some(empty)),
            ],
            &pieces[..2],
            &preset,
        )
        .unwrap();
        let audio = plan.audio.as_ref().unwrap();
        assert_eq!(audio.output_sample_rate, 96_000);
        assert_eq!(audio.output_layout.as_deref(), Some("7.1"));
        assert_eq!(
            plan.sources[1]
                .audio
                .as_ref()
                .unwrap()
                .silence_layout
                .as_deref(),
            Some("7.1")
        );

        // The preset's own values win.
        let fixed = plan_sources(
            ExportStreams::VideoAndAudio,
            &[
                with_audio(Some(audio_stream(1, 44_100, 2, Some("stereo")))),
                with_audio(Some(audio_stream(1, 48_000, 6, Some("5.1")))),
            ],
            &pieces[..2],
            &sample_preset(),
        )
        .unwrap();
        let audio = fixed.audio.as_ref().unwrap();
        assert_eq!(audio.output_sample_rate, 48_000);
        assert_eq!(audio.output_layout.as_deref(), Some("stereo"));
        // Each source keeps its own rate as the unit of its ticks.
        assert_eq!(fixed.sources[0].audio.as_ref().unwrap().sample_rate, 44_100);
        assert_eq!(fixed.segments[0].audio_out_tick, Some(44_100));
    }

    #[test]
    fn the_channel_count_is_the_count_of_the_layout_that_each_chain_ends_in() {
        let with_audio = |audio: Option<AudioProbe>| MediaProbe {
            audio,
            ..sample_probe()
        };
        let pieces = [
            piece(0, 0, 90_000),
            piece(1, 0, 90_000),
            piece(2, 0, 90_000),
        ];
        let count_of = |channels: AudioChannels, probes: &[MediaProbe]| {
            let preset = Preset {
                audio_channels: channels,
                ..sample_preset()
            };
            let plan = plan_sources(
                ExportStreams::VideoAndAudio,
                probes,
                &pieces[..probes.len()],
                &preset,
            )
            .unwrap();
            plan.audio.unwrap().channel_count
        };
        let stream = |channels: Option<u32>, layout: Option<&str>| {
            let mut audio = audio_stream(1, 48_000, 2, layout);
            audio.channels = channels;
            with_audio(Some(audio))
        };
        let mono = stream(Some(1), Some("mono"));
        let stereo = stream(Some(2), Some("stereo"));
        let surround = stream(Some(6), Some("5.1(side)"));

        // The preset names the layout.
        assert_eq!(
            count_of(AudioChannels::Mono, std::slice::from_ref(&surround)),
            Some(1)
        );
        assert_eq!(
            count_of(AudioChannels::Stereo, std::slice::from_ref(&mono)),
            Some(2)
        );
        // One shared layout: its count.
        assert_eq!(
            count_of(AudioChannels::Source, std::slice::from_ref(&mono)),
            Some(1)
        );
        assert_eq!(
            count_of(AudioChannels::Source, &[surround.clone(), surround.clone()]),
            Some(6)
        );
        // Layouts that differ: the count of the widest, which the closing `aformat` names.
        assert_eq!(
            count_of(
                AudioChannels::Source,
                &[mono.clone(), stereo.clone(), with_audio(None)]
            ),
            Some(2)
        );
        assert_eq!(
            count_of(AudioChannels::Source, &[stereo.clone(), surround.clone()]),
            Some(6)
        );
        // A layout without a plain name takes `<count>c`, and above 8 channels stereo.
        assert_eq!(
            count_of(
                AudioChannels::Source,
                &[
                    mono.clone(),
                    stream(Some(6), Some("6 channels (FL+FR+FC+LFE+SL+SR)"))
                ]
            ),
            Some(6)
        );
        assert_eq!(
            count_of(
                AudioChannels::Source,
                &[
                    mono.clone(),
                    stream(Some(10), Some("10 channels (FL+FR+...)"))
                ]
            ),
            Some(2)
        );
        // A stream whose count ffprobe does not report counts as no channel.
        assert_eq!(
            count_of(
                AudioChannels::Source,
                &[mono.clone(), stream(None, Some("stereo"))]
            ),
            Some(1)
        );
        // A plain name whose count ffprobe does not report, and one shared layout without a
        // count: the plan does not give the count.
        assert_eq!(
            count_of(
                AudioChannels::Source,
                &[stream(None, Some("quad")), stream(None, None)]
            ),
            None
        );
        assert_eq!(count_of(AudioChannels::Source, &[stream(None, None)]), None);
    }

    /// What the plan of a video export says about the layout: the name at the end of each chain,
    /// the layout of the silence of a source without audio, and the count of channels.
    fn layout_of_plan(
        channels: AudioChannels,
        sources: &[(&MediaProbe, &AudioFrames)],
        pieces: &[SegmentBoundary],
    ) -> (Option<String>, String, Option<u32>) {
        let preset = Preset {
            audio_channels: channels,
            ..sample_preset()
        };
        let probes: Vec<MediaProbe> = sources.iter().map(|(probe, _)| (*probe).clone()).collect();
        let frames: Vec<AudioFrames> = sources.iter().map(|(_, read)| (*read).clone()).collect();
        let streams = ExportStreams::VideoAndAudio;
        let plan = plan_sources_reading(streams, &probes, &frames, pieces, &preset).unwrap();
        let audio = plan.audio.unwrap();
        (
            audio.output_layout,
            audio.absent_layout,
            audio.channel_count,
        )
    }

    /// A piece of the source `source` from `start` to `end` seconds.
    pub(crate) fn seconds_piece(source: usize, start: i64, end: i64) -> SegmentBoundary {
        piece(source, start * 90_000, end * 90_000)
    }

    pub(crate) fn source_with(rate: u32, channels: u32, layout: Option<&str>) -> MediaProbe {
        MediaProbe {
            audio: Some(audio_stream(1, rate, channels, layout)),
            ..sample_probe()
        }
    }

    #[test]
    fn the_layout_of_one_source_is_the_widest_one_of_its_marked_parts() {
        let stereo = source_with(48_000, 2, Some("stereo"));
        // The layout changes at 50 s, and the audio ends at 100 s.
        let wider = formats_read(&[(0, 500, STEREO, 100), (500, 1000, SURROUND, 100)]);
        let (in_front, behind) = (seconds_piece(0, 10, 15), seconds_piece(0, 60, 65));
        let across = seconds_piece(0, 45, 55);
        let without_a_frame = seconds_piece(0, 150, 155);
        for (pieces, layout, absent, count) in [
            // The marked parts hold one layout, so no chain names it. The list also holds the other
            // one in front of the last two pieces, but the graph in front names the layout.
            (&[in_front][..], None, "stereo", Some(2)),
            (&[behind], None, "5.1(side)", Some(6)),
            (&[without_a_frame], None, "stereo", Some(2)),
            // Two layouts, in two pieces in both orders and in one piece.
            (&[in_front, behind], Some("5.1(side)"), "5.1(side)", Some(6)),
            (&[behind, in_front], Some("5.1(side)"), "5.1(side)", Some(6)),
            (&[across], Some("5.1(side)"), "5.1(side)", Some(6)),
        ] {
            let found = layout_of_plan(AudioChannels::Source, &[(&stereo, &wider)], pieces);
            let expected = (layout.map(str::to_owned), absent.to_owned(), count);
            assert_eq!(found, expected, "{pieces:?}");
            // The preset names the layout of each chain.
            let found = layout_of_plan(AudioChannels::Mono, &[(&stereo, &wider)], pieces);
            let expected = (Some("mono".to_owned()), "mono".to_owned(), Some(1));
            assert_eq!(found, expected, "{pieces:?}");
        }
    }

    #[test]
    fn a_source_whose_marked_parts_lie_behind_a_change_has_the_layout_behind_it() {
        // Both probes report stereo. The first source is mono from 50 s on.
        let stereo = source_with(48_000, 2, Some("stereo"));
        let narrower = formats_read(&[(0, 500, STEREO, 100), (500, 1000, MONO, 100)]);
        let one_format = formats_read(&[(0, 1000, STEREO, 100)]);
        let reads = [(&stereo, &narrower), (&stereo, &one_format)];
        let named = (Some("stereo".to_owned()), "stereo".to_owned(), Some(2));
        let not_named = (None, "stereo".to_owned(), Some(2));
        let layout = |sources: &[(&MediaProbe, &AudioFrames)], pieces: &[SegmentBoundary]| {
            layout_of_plan(AudioChannels::Source, sources, pieces)
        };
        // The mono part beside the stereo source, in both orders.
        assert_eq!(
            layout(
                &reads,
                &[seconds_piece(0, 60, 65), seconds_piece(1, 10, 15)]
            ),
            named
        );
        assert_eq!(
            layout(
                &[reads[1], reads[0]],
                &[seconds_piece(0, 10, 15), seconds_piece(1, 60, 65)]
            ),
            named
        );
        // The stereo part of the same source beside it, and two sources without a list.
        let in_front = [seconds_piece(0, 10, 15), seconds_piece(1, 10, 15)];
        assert_eq!(layout(&reads, &in_front), not_named);
        let unread = AudioFrames::default();
        assert_eq!(
            layout(&[(&stereo, &unread), (&stereo, &unread)], &in_front),
            not_named
        );
        // A piece of another source says nothing about the layout of this one.
        let of_the_other = [
            seconds_piece(0, 10, 15),
            seconds_piece(1, 60, 65),
            seconds_piece(1, 10, 15),
        ];
        assert_eq!(layout(&reads, &of_the_other), not_named);
    }

    #[test]
    fn the_silence_has_the_layout_of_the_marked_parts() {
        let stereo = source_with(48_000, 2, Some("stereo"));
        let surround = formats_read(&[(0, 500, STEREO, 100), (500, 1000, SURROUND, 100)]);
        // A source without an audio stream, and one whose stream holds no packets.
        let mut empty = source_with(48_000, 2, Some("stereo"));
        empty.audio.as_mut().unwrap().holds_no_packets = true;
        let preset = Preset {
            audio_channels: AudioChannels::Source,
            ..sample_preset()
        };
        let plan = plan_sources_reading(
            ExportStreams::VideoAndAudio,
            &[stereo, sample_probe(), empty],
            &[surround, AudioFrames::default(), AudioFrames::default()],
            &[
                seconds_piece(0, 60, 65),
                seconds_piece(1, 0, 5),
                seconds_piece(2, 0, 5),
            ],
            &preset,
        )
        .unwrap();
        let audio = plan.audio.as_ref().unwrap();
        assert_eq!(audio.absent_layout, "5.1(side)");
        // The empty stream keeps the layout of its probe, so the two sources differ, and each chain
        // names the wider layout.
        let of_the_empty = plan.sources[2].audio.as_ref().unwrap();
        assert_eq!(of_the_empty.silence_layout.as_deref(), Some("stereo"));
        assert_eq!(audio.output_layout.as_deref(), Some("5.1(side)"));
    }

    #[test]
    fn a_list_of_one_format_changes_nothing_in_a_plan() {
        // Sources whose list has the format of the probe, and one whose probe knows no layout.
        let two = [
            source_with(48_000, 2, Some("stereo")),
            source_with(48_000, 6, Some("5.1(side)")),
        ];
        let same = [source_with(48_000, 2, Some("stereo")), sample_probe()];
        let unknown = [source_with(48_000, 2, None), source_with(48_000, 2, None)];
        let stereo = formats_read(&[(0, 1000, STEREO, 100)]);
        let surround = formats_read(&[(0, 1000, SURROUND, 100)]);
        let none = AudioFrames::default();
        let pieces = [
            seconds_piece(0, 10, 15),
            seconds_piece(1, 10, 15),
            seconds_piece(0, 40, 45),
        ];
        for (probes, frames) in [
            (&two, [stereo.clone(), surround]),
            (&same, [stereo.clone(), none.clone()]),
            (&unknown, [stereo.clone(), stereo]),
        ] {
            for channels in [
                AudioChannels::Source,
                AudioChannels::Stereo,
                AudioChannels::Mono,
            ] {
                let preset = Preset {
                    audio_channels: channels,
                    ..sample_preset()
                };
                for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
                    let plan = |frames: &[AudioFrames]| {
                        plan_sources_reading(streams, probes, frames, &pieces, &preset).unwrap()
                    };
                    assert_eq!(plan(&frames), plan(&[none.clone(), none.clone()]));
                }
            }
        }
    }

    #[test]
    fn the_channel_count_is_known_only_when_the_first_frame_has_the_layout_of_the_plan() {
        // The probe reports stereo at the start of an FLV, and the slice has another configuration.
        let probe = source_with(48_000, 2, Some("stereo"));
        let mono = formats_read(&[(0, 1000, MONO, 100)]);
        let unread = AudioFrames::default();
        let pieces = [seconds_piece(0, 60, 65)];
        let count_with = |probe, channels, frames: &AudioFrames, other_audio_config| {
            let source = PlanSource {
                path: Path::new(SOURCE),
                probe,
                audio_frames: frames,
                other_audio_config,
                pictures: &[],
            };
            let preset = Preset {
                audio_channels: channels,
                ..sample_preset()
            };
            let request = PlanRequest {
                sources: &[source],
                destination: None,
                preset: &preset,
                segments: &pieces,
                streams: ExportStreams::AudioOnly,
                audio_mode: ExportAudioMode::Encode,
                audio_gain_tenths_db: None,
            };
            let (audio, _) = plan_audio(&request).unwrap();
            audio.channel_count
        };
        let count = |channels, frames: &AudioFrames, other_audio_config| {
            count_with(&probe, channels, frames, other_audio_config)
        };
        let source = AudioChannels::Source;
        assert_eq!(count(source, &unread, false), Some(2));
        assert_eq!(count(source, &unread, true), None);
        assert_eq!(count(source, &mono, true), Some(1));
        assert_eq!(count(source, &mono, false), Some(1));
        // The audio changes to mono in front of the segment, or behind it. The graph in front names
        // the layout of the plan, and all audio of the input goes through it.
        let in_front = formats_read(&[(480, 550, STEREO, 100), (550, 770, MONO, 100)]);
        assert_eq!(count(source, &in_front, false), Some(1));
        assert_eq!(count(source, &in_front, true), Some(1));
        let behind = formats_read(&[(430, 650, STEREO, 100), (650, 770, MONO, 100)]);
        assert_eq!(count(source, &behind, false), Some(2));
        // The graph names no layout without a plain name. The input also decodes the audio in front
        // of the segment, and the output keeps the layout of the first frame.
        let four = ("fltp", "4 channels (FL+FR+LFE+TC)", 4);
        let to_four = formats_read(&[(480, 550, STEREO, 100), (550, 770, four, 100)]);
        assert_eq!(count(source, &to_four, false), None);
        // The mono audio ends in front of the segment. So the plan keeps the stereo of the probe,
        // but the first frame of the output is in mono.
        let ended = formats_read(&[(480, 560, MONO, 100)]);
        assert_eq!(count(source, &ended, true), None);
        assert_eq!(count(source, &ended, false), None);
        // The stereo audio ends there, so all of it has the layout of the plan. A value that is not
        // known makes no difference.
        let ended = formats_read(&[(480, 560, STEREO, 100)]);
        assert_eq!(count(source, &ended, true), Some(2));
        let without_a_name = source_with(48_000, 2, None);
        assert_eq!(count_with(&without_a_name, source, &ended, true), Some(2));
        // The list has audio only behind the segment, so it says nothing about the first frame.
        let later = formats_read(&[(700, 770, STEREO, 100)]);
        assert_eq!(count(source, &later, true), None);
        assert_eq!(count(source, &later, false), Some(2));
        // The preset names the layout of each chain, so the slice changes nothing.
        assert_eq!(count(AudioChannels::Stereo, &unread, true), Some(2));
        assert_eq!(count(AudioChannels::Mono, &in_front, true), Some(1));

        // Each source counts, whatever its place is. A job without the graphs in front does not
        // know the count of a source with a change in front of its segment.
        let whole = formats_read(&[(480, 770, STEREO, 100)]);
        let changed = formats_read(&[(480, 550, MONO, 100), (550, 770, STEREO, 100)]);
        let pieces = [seconds_piece(0, 60, 65), seconds_piece(1, 60, 65)];
        let preset = Preset {
            audio_channels: source,
            ..sample_preset()
        };
        for (frames, without_graphs) in [
            ([&whole, &whole], Some(2)),
            ([&changed, &whole], None),
            ([&whole, &changed], None),
        ] {
            let mut plan = plan_sources_reading(
                ExportStreams::AudioOnly,
                &[probe.clone(), probe.clone()],
                &frames.map(Clone::clone),
                &pieces,
                &preset,
            )
            .unwrap();
            let count = |plan: &ExportPlan| plan.audio.as_ref().unwrap().channel_count;
            assert_eq!(plan.audio.as_ref().unwrap().output_layout, None);
            assert_eq!(count(&plan), Some(2));
            plan.leave_out_front_graphs();
            assert_eq!(count(&plan), without_graphs);
        }
    }

    #[test]
    fn a_source_without_audio_gets_silence_of_its_length_at_the_output_rate() {
        // 50 ticks of 1/90000 s at 44100 Hz are 24.5 samples, which round away from zero to 25.
        // A piece of 1 s is 44100 of them. Its ticks run from 0, so their difference is the
        // length.
        let preset = Preset {
            audio_sample_rate: AudioSampleRateSetting::Fixed(44_100),
            ..sample_preset()
        };
        let mut with_audio = sample_probe();
        with_audio.audio = Some(audio_stream(1, 48_000, 2, Some("stereo")));
        let pieces = [
            piece(1, 1_000, 1_050),
            piece(0, 0, 90_000),
            piece(1, 90_000, 180_000),
        ];
        let plan = plan_sources(
            ExportStreams::VideoAndAudio,
            &[with_audio, sample_probe()],
            &pieces,
            &preset,
        );
        // The pieces name source 1 first, but a request names its sources in the order of their
        // first piece; this one does not, which `build_plan` accepts.
        let plan = plan.unwrap();
        let ticks: Vec<(Option<i64>, Option<i64>)> = plan
            .segments
            .iter()
            .map(|piece| (piece.audio_in_tick, piece.audio_out_tick))
            .collect();
        assert_eq!(
            ticks,
            vec![
                (Some(0), Some(25)),
                (Some(0), Some(48_000)),
                (Some(0), Some(44_100)),
            ]
        );
        assert_eq!(plan.audio_tick_rate(0), Some(44_100));
        assert_eq!(plan.audio_tick_rate(1), Some(48_000));
        assert_eq!(plan.sources[1].audio, None);
        // One piece reads a stream, so the audio has its own process (ADR 043).
        assert!(plan.reads_audio_stream());
        assert!(plan.separate_audio_process());
        assert!(!plan.piece_reads_audio(0));
        assert!(plan.piece_reads_audio(1));
    }

    #[test]
    fn the_audio_of_sources_without_packets_or_without_audio_is_written_or_refused() {
        let mut empty = sample_probe();
        empty.audio = Some(AudioProbe {
            holds_no_packets: true,
            ..audio_stream(1, 48_000, 2, Some("stereo"))
        });
        let mut with_audio = sample_probe();
        with_audio.audio = Some(audio_stream(1, 48_000, 2, Some("stereo")));
        let pieces = [piece(0, 0, 90_000), piece(1, 0, 90_000)];

        // No source has an audio stream: no audio is written, and an audio-only export of
        // streams without packets is refused.
        let plan = plan_sources(
            ExportStreams::VideoAndAudio,
            &[sample_probe(), sample_probe()],
            &pieces,
            &sample_preset(),
        )
        .unwrap();
        assert_eq!(plan.audio, None);
        assert_eq!(
            plan_sources(
                ExportStreams::AudioOnly,
                &[sample_probe(), empty.clone()],
                &pieces,
                &sample_preset(),
            )
            .unwrap_err(),
            ExportErrorCode::SourceHasNoAudio
        );
        // A stream without packets beside a source without audio writes silence in one process.
        let plan = plan_sources(
            ExportStreams::VideoAndAudio,
            &[sample_probe(), empty],
            &pieces,
            &sample_preset(),
        )
        .unwrap();
        assert!(plan.audio.is_some());
        assert!(!plan.separate_audio_process());
        // An audio-only export of a source with audio and one without writes both.
        let plan = plan_sources(
            ExportStreams::AudioOnly,
            &[sample_probe(), with_audio],
            &pieces,
            &sample_preset(),
        )
        .unwrap();
        assert_eq!(
            plan.audio.unwrap().expected_duration,
            Rational::new(2, 1).unwrap()
        );
        // A source with an audio stream of no rate is refused, whichever source it is.
        let mut unknown = sample_probe();
        unknown.audio = Some(AudioProbe {
            sample_rate: None,
            ..audio_stream(1, 48_000, 2, None)
        });
        assert_eq!(
            plan_sources(
                ExportStreams::VideoAndAudio,
                &[sample_probe(), unknown],
                &pieces,
                &sample_preset(),
            )
            .unwrap_err(),
            ExportErrorCode::SourceAudioRateUnknown
        );
    }

    #[test]
    fn a_copy_of_the_audio_needs_one_piece() {
        // A segment across a junction has two pieces, so its audio is encoded (ADR 048, ADR 053).
        let probe = probe_with_audio();
        let frames = AudioFrames::default();
        let sources = [
            PlanSource {
                path: Path::new(SOURCES[0]),
                probe: &probe,
                audio_frames: &frames,
                other_audio_config: false,
                pictures: &[],
            },
            PlanSource {
                path: Path::new(SOURCES[1]),
                probe: &probe,
                audio_frames: &frames,
                other_audio_config: false,
                pictures: &[],
            },
        ];
        let plan = build_plan(
            &PlanRequest {
                sources: &sources,
                destination: Some(Path::new(DESTINATION)),
                segments: &[piece(0, 0, 450_000), piece(1, 0, 450_000)],
                preset: &sample_preset(),
                streams: ExportStreams::VideoAndAudio,
                audio_mode: ExportAudioMode::Copy,
                audio_gain_tenths_db: None,
            },
            inspect_from(several_path_facts()),
        )
        .unwrap();
        assert_eq!(plan.copied_audio, None);
        assert_eq!(
            plan.audio_copy_refusal,
            Some(copy::CopyRefusal::NotOneSegment)
        );
        assert!(plan.audio.is_some());
    }

    #[test]
    fn the_sources_must_match_the_pieces_and_the_destination_must_be_none_of_them() {
        let probes = [sample_probe(), sample_probe()];
        let plan = |pieces: &[SegmentBoundary]| {
            plan_sources(ExportStreams::VideoOnly, &probes, pieces, &sample_preset())
        };
        // A piece names a source that is not there, or a source has no piece.
        assert_eq!(
            plan(&[piece(0, 0, 1), piece(2, 0, 1)]).unwrap_err(),
            ExportErrorCode::InvalidSources
        );
        assert_eq!(
            plan(&[piece(0, 0, 1), piece(0, 1, 2)]).unwrap_err(),
            ExportErrorCode::InvalidSources
        );
        assert!(plan(&[piece(1, 0, 1), piece(0, 0, 1)]).is_ok());
        // Every source is checked in turn.
        let frames = AudioFrames::default();
        let sources: Vec<PlanSource<'_>> = probes
            .iter()
            .zip(SOURCES)
            .map(|(probe, path)| PlanSource {
                path: Path::new(path),
                probe,
                audio_frames: &frames,
                other_audio_config: false,
                pictures: &[],
            })
            .collect();
        let preset = sample_preset();
        let pieces = [piece(0, 0, 1), piece(1, 0, 1)];
        let request = |destination: &'static str| PlanRequest {
            sources: &sources,
            destination: Some(Path::new(destination)),
            segments: &pieces,
            preset: &preset,
            streams: ExportStreams::VideoOnly,
            audio_mode: ExportAudioMode::Encode,
            audio_gain_tenths_db: None,
        };
        let mut facts = several_path_facts();
        facts.insert(PathBuf::from(SOURCES[1]), absent());
        assert_eq!(
            build_plan(&request(DESTINATION), inspect_from(facts)).unwrap_err(),
            ExportErrorCode::SourceNotFound
        );
        // A destination that is the second source is refused, by its identity and by its path.
        let mut facts = several_path_facts();
        facts.insert(PathBuf::from(DESTINATION), present_file(2));
        assert_eq!(
            build_plan(&request(DESTINATION), inspect_from(facts)).unwrap_err(),
            ExportErrorCode::OutputEqualsSource
        );
        let mut facts = several_path_facts();
        facts.insert(PathBuf::from(SOURCE_PARENT), present_directory());
        assert_eq!(
            build_plan(&request(SOURCES[1]), inspect_from(facts)).unwrap_err(),
            ExportErrorCode::OutputEqualsSource
        );
    }

    #[test]
    fn pieces_too_far_out_of_order_are_refused_after_the_checks_of_the_sources() {
        // ADR 055: more pieces than `MAX_EXPORT_INPUTS` in reverse source order need one run each.
        let probes = [sample_probe()];
        let reversed: Vec<SegmentBoundary> = (0..=MAX_EXPORT_INPUTS)
            .rev()
            .map(|index| {
                let start = i64::try_from(index).unwrap() * 90_000;
                piece(0, start, start + 90_000)
            })
            .collect();
        let refusal = |pieces: &[SegmentBoundary]| {
            plan_sources(ExportStreams::VideoOnly, &probes, pieces, &sample_preset()).unwrap_err()
        };
        assert_eq!(refusal(&reversed), ExportErrorCode::PiecesOutOfOrder);
        let mut unknown = reversed.clone();
        unknown[0].source = 1;
        assert_eq!(refusal(&unknown), ExportErrorCode::InvalidSources);
        let mut empty = reversed.clone();
        empty[1].out_pts = empty[1].in_pts;
        assert_eq!(refusal(&empty), ExportErrorCode::InvalidSegment);
        let mut ordered = reversed;
        ordered.reverse();
        assert!(plan_sources(
            ExportStreams::VideoOnly,
            &probes,
            &ordered,
            &sample_preset()
        )
        .is_ok());
    }

    #[test]
    fn the_limit_counts_pieces_whatever_the_count_of_sources() {
        // ADR 055: the limit of pieces no longer lowers with each source.
        let probes = [sample_probe(), sample_probe()];
        // The pieces are in source order, so their runs fit (ADR 055).
        let pieces: Vec<SegmentBoundary> = (0..=MAX_EXPORT_PIECES)
            .map(|index| {
                let start = i64::try_from(index).unwrap() * 90_000;
                piece(index % 2, start, start + 90_000)
            })
            .collect();
        assert_eq!(
            plan_sources(ExportStreams::VideoOnly, &probes, &pieces, &sample_preset()).unwrap_err(),
            ExportErrorCode::TooManySegments
        );
        assert!(plan_sources(
            ExportStreams::VideoOnly,
            &probes,
            &pieces[..MAX_EXPORT_PIECES],
            &sample_preset()
        )
        .is_ok());
    }

    /// The plan of `pieces` over `count` sources, all at the path of the first of [`SOURCES`],
    /// with the probe of [`sample_probe`].
    fn plan_of_many_sources(
        count: usize,
        pieces: &[SegmentBoundary],
    ) -> Result<ExportPlan, ExportErrorCode> {
        let frames = AudioFrames::default();
        let probe = sample_probe();
        let sources: Vec<PlanSource<'_>> = (0..count)
            .map(|_| PlanSource {
                path: Path::new(SOURCES[0]),
                probe: &probe,
                audio_frames: &frames,
                other_audio_config: false,
                pictures: &[],
            })
            .collect();
        build_plan(
            &PlanRequest {
                sources: &sources,
                destination: Some(Path::new(DESTINATION)),
                segments: pieces,
                preset: &sample_preset(),
                streams: ExportStreams::VideoOnly,
                audio_mode: ExportAudioMode::Encode,
                audio_gain_tenths_db: None,
            },
            inspect_from(several_path_facts()),
        )
    }

    #[test]
    fn more_sources_than_inputs_are_refused_in_the_order_of_adr_055() {
        // Each source needs one input, so an export uses at most `MAX_EXPORT_INPUTS` sources.
        let one_each = |count: usize| -> Vec<SegmentBoundary> {
            (0..count).map(|source| piece(source, 0, 90_000)).collect()
        };
        assert!(plan_of_many_sources(MAX_EXPORT_INPUTS, &one_each(MAX_EXPORT_INPUTS)).is_ok());
        let over = MAX_EXPORT_INPUTS + 1;
        assert_eq!(
            plan_of_many_sources(over, &one_each(over)).unwrap_err(),
            ExportErrorCode::TooManySources
        );

        // `noSegments`, `tooManySegments` and `invalidSources` come first.
        assert_eq!(
            plan_of_many_sources(over, &[]).unwrap_err(),
            ExportErrorCode::NoSegments
        );
        let mut many = one_each(over);
        many.resize(MAX_EXPORT_PIECES + 1, piece(0, 0, 90_000));
        assert_eq!(
            plan_of_many_sources(over, &many).unwrap_err(),
            ExportErrorCode::TooManySegments
        );
        let mut unknown = one_each(over);
        unknown[4].source = over;
        assert_eq!(
            plan_of_many_sources(over, &unknown).unwrap_err(),
            ExportErrorCode::InvalidSources
        );
        // `invalidSources` also comes before `invalidSegment`.
        let mut both = one_each(over);
        both[4].source = over;
        both[2].out_pts = both[2].in_pts;
        assert_eq!(
            plan_of_many_sources(over, &both).unwrap_err(),
            ExportErrorCode::InvalidSources
        );

        // `invalidSegment` and `piecesOutOfOrder` come after.
        let mut empty = one_each(over);
        empty[2].out_pts = empty[2].in_pts;
        assert_eq!(
            plan_of_many_sources(over, &empty).unwrap_err(),
            ExportErrorCode::TooManySources
        );
        let mut reversed = one_each(over);
        for index in (1..=MAX_EXPORT_INPUTS as i64).rev() {
            reversed.push(piece(0, index * 90_000, (index + 1) * 90_000));
        }
        assert_eq!(
            plan_of_many_sources(over, &reversed).unwrap_err(),
            ExportErrorCode::TooManySources
        );
    }

    #[test]
    fn a_silence_of_another_name_than_the_shared_layout_is_named_in_the_closing_format() {
        // Streams that share a layout without a plain name, beside a source without audio or a
        // stream without packets: the silence takes `6c`, so every chain names `6c`, and
        // `concat` does not choose between two layouts.
        let preset = Preset {
            audio_sample_rate: AudioSampleRateSetting::Source,
            audio_channels: AudioChannels::Source,
            ..sample_preset()
        };
        let custom = Some("6 channels (FL+FR+FC+LFE+SL+SR)");
        let with_audio = |audio: Option<AudioProbe>| MediaProbe {
            audio,
            ..sample_probe()
        };
        let pieces = [piece(0, 0, 90_000), piece(1, 0, 90_000)];
        let layout_of = |second: Option<AudioProbe>| {
            plan_sources(
                ExportStreams::VideoAndAudio,
                &[
                    with_audio(Some(audio_stream(1, 48_000, 6, custom))),
                    with_audio(second),
                ],
                &pieces,
                &preset,
            )
            .unwrap()
            .audio
            .unwrap()
            .output_layout
        };
        assert_eq!(layout_of(None).as_deref(), Some("6c"));
        let mut empty = audio_stream(1, 48_000, 6, custom);
        empty.holds_no_packets = true;
        assert_eq!(layout_of(Some(empty)).as_deref(), Some("6c"));
        // Two streams of that layout, read both, need no name: no silence meets them.
        assert_eq!(layout_of(Some(audio_stream(1, 48_000, 6, custom))), None);
        // A plain shared name is the name of the silence too.
        let plan = plan_sources(
            ExportStreams::VideoAndAudio,
            &[
                with_audio(Some(audio_stream(1, 48_000, 6, Some("5.1")))),
                with_audio(None),
            ],
            &pieces,
            &preset,
        )
        .unwrap();
        assert_eq!(plan.audio.unwrap().output_layout, None);
        // One source of that layout whose stream holds no packets names none, as before.
        let mut alone = audio_stream(1, 48_000, 6, custom);
        alone.holds_no_packets = true;
        let plan = plan_sources(
            ExportStreams::VideoAndAudio,
            &[with_audio(Some(alone))],
            &pieces[..1],
            &preset,
        )
        .unwrap();
        assert_eq!(plan.audio.unwrap().output_layout, None);
    }
}
