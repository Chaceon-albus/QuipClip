//! The read of the audio gaps of a source: which ranges it reads, how long it can take, and what a
//! failure means (ADR 096, ADR 097, ADR 098).

use super::preparation_clock::PreparationStageCell;
use super::ExportCommandError;
use crate::ffmpeg::export::flv_input::FlvInput;
use crate::ffmpeg::export::{
    input_seek_seconds, ExportErrorCode, ExportStreams, SegmentBoundary,
    AUDIO_FILL_MIN_GAP_MILLISECONDS, FORMAT_MARGIN_SECONDS, MAX_EXPORT_PIECES,
};
use crate::ffmpeg::{
    self, AudioFrames, AudioGapRead, CheckedRanges, MediaProbe, ProbeError, SourceCheck,
};
use crate::time::{pts_seconds, Rational};
use std::path::Path;
use std::sync::atomic::AtomicBool;

/// The plain data [`read_audio_gaps`] needs, grouped for the reason of [`PrepareRequest`].
///
/// [`PrepareRequest`]: super::PrepareRequest
#[derive(Clone, Copy)]
pub(super) struct GapReadRequest<'a> {
    pub(super) ffprobe: &'a Path,
    pub(super) source: &'a Path,
    /// The stream and the ranges of the read.
    pub(super) ranges: &'a GapRanges,
    /// The FLV input of the source and the work directory that holds its heads.
    pub(super) flv: Option<(&'a FlvInput, &'a Path)>,
    pub(super) cancel: &'a AtomicBool,
    /// The cell that gives the read its time and that the watchdog reads it from.
    pub(super) stage: &'a PreparationStageCell,
    /// Where the read stores how far it came (ADR 097).
    pub(super) check: &'a SourceCheck,
}

/// What the read of the audio gaps of one source reads ([`gap_ranges`]).
#[derive(Debug, PartialEq, Eq)]
pub(super) struct GapRanges {
    /// The absolute index of the audio stream.
    stream_index: u32,
    sample_rate: u32,
    /// One range for each input of the source, in the order of the inputs, or one range for all of
    /// them ([`seek_reads_from_the_start`]). They are in seconds on the timeline of the container,
    /// as [`AudioGapRead::ranges`] takes them.
    pub(super) ranges: Vec<(Option<Rational>, Rational)>,
    /// One range for each piece of the source, in the same form, as [`AudioGapRead::counted`] takes
    /// them.
    pub(super) counted: Vec<(Option<Rational>, Rational)>,
    /// The last Out point of each input of the source, as [`AudioGapRead::input_ends`] takes them.
    pub(super) input_ends: Vec<Rational>,
    /// The start of the container, as the plan reads it.
    container_start: Rational,
}

impl GapRanges {
    /// The ranges as the check of the audio counts them (ADR 097).
    pub(super) fn checked(&self) -> CheckedRanges<'_> {
        CheckedRanges {
            ranges: &self.ranges,
            container_start: self.container_start,
        }
    }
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
///
/// [`SEEK_MARGIN_SECONDS`]: crate::ffmpeg::export::SEEK_MARGIN_SECONDS
/// [`pieces_of_inputs`]: super::plan_preparation::pieces_of_inputs
pub(super) fn gap_ranges(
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
///
/// [`LongReadClock::limit`]: super::preparation_clock::LongReadClock::limit
pub(super) fn read_audio_gaps<Size, Gaps>(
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
