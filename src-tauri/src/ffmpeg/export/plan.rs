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
        // for a saved preset, and ffprobe normalization already filters the probe's own rates to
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
        // `MediaProbe` built outside ffprobe normalization (a test, or a future caller) could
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
pub(crate) mod tests;
