//! The read of the gaps and the formats of an audio stream ([`probe_audio_gaps`], ADR 096 and ADR
//! 098): one run of ffprobe for each joined range, and the join of their answers.

use super::audio_frames::{read_frame_lines, AudioFrames, FrameFold, FrameStretches, RangeFrames};
use super::process::{answered, run_in_order, run_probe_process_with};
use super::ranges::{join_ranges, read_interval_argument, CountedRanges};
use super::{
    invalid_frames, time_out_of_range, ProbeError, ProbeParseError, ProbeRun, PROBE_POLL_INTERVAL,
};
use crate::ffmpeg::audio_check::{RunCheck, SourceCheck};
use crate::ffmpeg::audio_formats::{check_length, FormatFold};
use crate::ffmpeg::export::flv_input::{FlvInput, InputSlice};
use crate::time::Rational;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// What [`probe_audio_gaps`] reads.
#[derive(Debug, Clone, Copy)]
pub struct AudioGapRead<'a> {
    /// The absolute index of the audio stream.
    pub stream_index: u32,
    /// The sample rate of the stream, which gives each frame its length.
    pub sample_rate: u32,
    /// The ranges of the timeline to read, each a start and an end in seconds, in any order. They
    /// can overlap. A range without a start reads from the start of the file, with no seek.
    ///
    /// The list of the formats needs more audio than the gaps ([`AudioFrames::formats`]), so these
    /// ranges are longer than those of [`Self::counted`].
    ///
    /// Each range that does not touch another one costs a run of ffprobe. A file in which a seek in
    /// the audio reads from the start needs one range for the whole read, because each run would
    /// read the file up to its range.
    pub ranges: &'a [(Option<Rational>, Rational)],
    /// The ranges whose frames the gaps, the end and the longest frame count, in the same form. A
    /// frame counts when it reaches into one of them ([`CountedRanges`]).
    pub counted: &'a [(Option<Rational>, Rational)],
    /// The last Out point of each input of the export, in seconds, in any order. Each one lies in
    /// a range of [`Self::ranges`]. The list of the formats measures the audio behind them
    /// ([`crate::ffmpeg::audio_formats::has_open_end`]).
    pub input_ends: &'a [Rational],
    /// The longest gap that the answer leaves out. The frames on the two sides of a shorter gap
    /// join.
    pub min_gap: Rational,
    /// The FLV input of the export (ADR 046), with one slice for each range of [`Self::ranges`],
    /// and the work directory of the export that holds the heads (ADR 055). The read opens these
    /// slices in place of a seek. `None` for a source that opens no slices.
    pub flv: Option<(&'a FlvInput, &'a Path)>,
    /// The deadline of the read. All its runs share it. A read decodes up to a whole file, so the
    /// caller gives it time for the size of the file (ADR 096).
    pub timeout: Duration,
    /// Where the read stores how far it came (ADR 097). It is the check of [`Self::ranges`]. The
    /// caller ends it when the read ended ([`SourceCheck::end`]).
    pub check: &'a SourceCheck,
}

/// Run the resolved ffprobe executable to find the gaps in the audio stream `read.stream_index` of
/// `media_path` inside `read.counted`, and the formats of the audio inside `read.ranges`, within
/// `read.timeout`, and stop it when `cancel` is set.
///
/// The fill of an export chain makes the silence of a whole gap inside the stream when the frame
/// behind the gap arrives, and FFmpeg holds that silence in memory until the fill has passed it on
/// (ADR 014 measurement 28). [`super::probe_media`] reports only where the stream starts. This read
/// decodes the frames of the one stream inside the ranges and reads the timestamp and the number of
/// samples of each frame, as the fill sees them. It decodes no other stream. A read of the packets
/// alone is not enough: an MP4 file stores a gap as the length of the packet in front of it, and
/// the decoder gives that packet the samples of one frame.
///
/// The answer lists the gaps longer than `read.min_gap`, in order of time, the end of the last
/// frame, and the formats of each range ([`FrameFold`]). An empty `read.ranges` reads nothing. The
/// answer of ffprobe has a line for each frame. The read takes it line by line while it arrives and
/// keeps only the stretches between the gaps and the changes of the format, so the length of the
/// answer has no limit (ADR 096). What the read keeps has one (`MOST_AUDIO_GAPS`). The
/// runner and the cancel rule are those of [`super::probe_output_audio`] (`procutil`, ADR 018).
///
/// The ranges that overlap or touch join, and one run reads each joined range (ADR 098). One answer
/// for several ranges would not say where a range ends, and a seek can land in front of the end of
/// the range before it.
///
/// - A run on a file seeks to the start of its range. The seek lands at or before that point in the
///   measured containers. ffprobe stops at the first packet of the stream at or after the end. So
///   the answer holds every frame of the range, give or take the first frame, which a decoder can
///   drop after a seek, and some frames in front of it.
/// - ffprobe seeks in the audio stream. An FLV has no index for its audio, with or without a
///   keyframe index, so such a seek reads the file from its start. With [`AudioGapRead::flv`], a
///   run therefore opens the earliest slice of its ranges, with the head of that slice, and reads
///   it from its start. The head is named by its full path in the work directory of the export, so
///   the run keeps the working directory of this process.
/// - A Matroska file with pictures usually has no index for its audio either. For such a file, and
///   for an FLV without slices, the caller gives one range, so one run reads the file once.
///
/// The frames that each run found join in order of time. A frame without a timestamp gets its place
/// from the frames of its own run.
///
/// An export can open up to [`crate::ffmpeg::export::inputs::MAX_EXPORT_INPUTS`] inputs, and one
/// source can have a range for each of them. The start of a process takes about 100 ms on Windows,
/// so one run after another could spend the [`super::PROBE_TIMEOUT`] of a small file on the starts
/// alone. So at most [`RANGE_READ_WORKERS`] runs work at the same time. After a failure or a
/// cancel, no new run starts, and the runs that work end at once. The first failure in the order of
/// the ranges is the answer.
pub fn probe_audio_gaps(
    ffprobe_path: &Path,
    media_path: &Path,
    read: &AudioGapRead<'_>,
    cancel: &AtomicBool,
) -> Result<AudioFrames, ProbeError> {
    let unwritable =
        || unreadable_frames(invalid_frames("a range cannot be written in microseconds"));
    let counted = CountedRanges::new(read.counted).ok_or_else(unwritable)?;
    let runs = joined_slices(read.ranges, read.flv.map(|(flv, _)| flv))
        .into_iter()
        .enumerate()
        .map(|(range, (joined_start, end, slice))| {
            let input = match (read.flv, slice) {
                (Some((flv, work_directory)), Some(slice)) => flv
                    .preparation_url(slice, work_directory, media_path)
                    .into(),
                _ => media_path.as_os_str().to_owned(),
            };
            // A slice starts at the keyframe in front of the range, and FFmpeg reads it from there.
            let start = joined_start.filter(|_| slice.is_none());
            let inside =
                |out: &Rational| joined_start.is_none_or(|from| from <= *out) && *out <= end;
            Some(RangeRun {
                range,
                interval: read_interval_argument((start, end))?,
                input,
                end,
                input_ends: read.input_ends.iter().copied().filter(inside).collect(),
            })
        })
        .collect::<Option<Vec<RangeRun>>>()
        .ok_or_else(unwritable)?;
    let deadline = Instant::now() + read.timeout;
    let stream = read.stream_index.to_string();
    let read_one = |run: &RangeRun, failed: &AtomicBool| -> Result<RangeFrames, ProbeError> {
        let arguments = audio_gap_arguments(&stream, &run.interval, &run.input);
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(ProbeError::TimedOut {
                timeout: read.timeout,
                stderr: Vec::new(),
            });
        }
        let formats = FormatFold::new(read.sample_rate, run.end, &run.input_ends)
            .ok_or_else(time_out_of_range)
            .map_err(unreadable_frames)?;
        let fold = FrameFold::new(read.sample_rate, read.min_gap, counted.clone(), formats)
            .map_err(unreadable_frames)?;
        // The ranges of the runs are those of `joined_ranges`, which the check has too.
        let check = read.check.run_of(run.range);
        read_frames(
            ffprobe_path,
            &arguments,
            read.timeout,
            fold,
            check,
            remaining,
            &[cancel, failed],
        )
    };
    let answers = run_in_order(&runs, RANGE_READ_WORKERS, cancel, read_one);
    // A Stop wins over every other answer: with runs at the same time, an earlier run can fail
    // in the same poll in which a later one sees the flag, and a failure of the read is not fatal
    // to its caller, a Stop is.
    if cancel.load(Ordering::SeqCst) {
        return Err(ProbeError::Canceled);
    }
    join_range_answers(answers, read.min_gap)
}

/// One run of [`probe_audio_gaps`].
struct RangeRun {
    /// The number of its joined range, in the order of time.
    range: usize,
    /// The value of `-read_intervals`.
    interval: String,
    input: OsString,
    /// The end of the range, and the last Out point of each input whose range this is.
    end: Rational,
    input_ends: Vec<Rational>,
}

/// The most runs of [`probe_audio_gaps`] that work at the same time.
///
/// Many runs read the audio of one short range, so their time is mostly the start of the process.
/// With 83 ranges, eight runs at a time need about 11 rounds, which is a few seconds even where a
/// start takes 300 ms, far inside [`super::PROBE_TIMEOUT`]. The count is chosen for the start of
/// the processes, not for the reads: on a network share, eight reads at a time can each be slower.
/// The ranges of two runs do not overlap, and a file in which each run would read from the start
/// has one range ([`AudioGapRead::ranges`]). So each run reads the head of the file and about its
/// own range.
pub(in crate::ffmpeg) const RANGE_READ_WORKERS: usize = 8;

/// Join the answers of the runs of [`probe_audio_gaps`] in the order of the ranges.
///
/// A run without an answer never started, for a failure of another run or for a cancel. A run that
/// ended as canceled stopped for the same reasons, so it counts as such a run too. The first real
/// failure in the order of the ranges wins over both, so a run that stopped in front of a failure
/// does not hide that failure. Stopped runs with no failure mean a cancel.
pub(super) fn join_range_answers(
    answers: Vec<Option<Result<RangeFrames, ProbeError>>>,
    min_gap: Rational,
) -> Result<AudioFrames, ProbeError> {
    let mut joined = FrameStretches::new(min_gap);
    let mut formats = Vec::with_capacity(answers.len());
    let mut stopped = false;
    for answer in answers {
        match answer {
            Some(Ok(range)) => {
                joined
                    .join(range.found)
                    .ok_or_else(|| unreadable_frames(time_out_of_range()))?;
                formats.push(range.formats);
            }
            None | Some(Err(ProbeError::Canceled)) => stopped = true,
            Some(Err(error)) => return Err(error),
        }
    }
    if stopped {
        return Err(ProbeError::Canceled);
    }
    check_length(&formats).map_err(unreadable_frames)?;
    joined.into_frames(formats).map_err(unreadable_frames)
}

/// One run of ffprobe for [`probe_audio_gaps`], with `arguments`, within `remaining`: what `fold`
/// makes of the lines of its answer. `timeout` is the deadline of the whole read, of which the run
/// can have less.
///
/// The thread that drains stdout reads the lines ([`read_frame_lines`]) and stores in `check` how
/// far the frames came. `check` ends with the run, whatever its answer is. When a line cannot be
/// read, the run ends at once, because the rest of the answer can take as long as the whole read
/// has. It also ends at once, as canceled, when one of the flags `stops` is set.
fn read_frames(
    ffprobe_path: &Path,
    arguments: &[&OsStr],
    timeout: Duration,
    fold: FrameFold,
    check: RunCheck,
    remaining: Duration,
    stops: &[&AtomicBool],
) -> Result<RangeFrames, ProbeError> {
    let frames = check.clone();
    let run = run_probe_process_with(
        ffprobe_path,
        arguments,
        remaining,
        PROBE_POLL_INTERVAL,
        stops,
        move |mut stdout, refused| {
            let found = read_frame_lines(&mut stdout, fold, |end| frames.read_to(end));
            if found.is_err() {
                refused.store(true, Ordering::SeqCst);
                // The pipe stays open and empty until the kill, so the process does not end on a
                // failed write first and report that instead.
                let _ = io::copy(&mut stdout, &mut io::sink());
            }
            found
        },
    );
    check.end();
    let run = run.map_err(|source| ProbeError::Spawn { source })?;
    finish_frames_run(run, timeout)
}

/// [`super::process::finish_probe_run_with`] for a run whose reader folded the answer already.
/// `timeout` is the deadline of the whole read, of which one run can have less.
pub(super) fn finish_frames_run(
    run: ProbeRun<Option<Result<RangeFrames, ProbeParseError>>>,
    timeout: Duration,
) -> Result<RangeFrames, ProbeError> {
    let stderr = answered(run.end, run.stderr, timeout)?;
    run.stdout
        .unwrap_or_else(|| Err(invalid_frames("the read of the answer ended early")))
        .map_err(|source| ProbeError::Parse { source, stderr })
}

/// The failure of a read of the audio gaps whose frames cannot be read, outside a run of ffprobe.
fn unreadable_frames(source: ProbeParseError) -> ProbeError {
    ProbeError::Parse {
        source,
        stderr: Vec::new(),
    }
}

/// The arguments of one run of [`probe_audio_gaps`]: the stream `stream`, the interval `interval`
/// of `-read_intervals`, and the input `input`.
///
/// ffprobe writes the values of a frame in its own order ([`super::audio_frames::FrameLine`]). The
/// entries name no side data, because ffprobe 5.0 and older refuse such a request (ADR 098).
pub(super) fn audio_gap_arguments<'a>(
    stream: &'a str,
    interval: &'a str,
    input: &'a OsStr,
) -> [&'a OsStr; 12] {
    [
        OsStr::new("-v"),
        OsStr::new("error"),
        OsStr::new("-select_streams"),
        OsStr::new(stream),
        OsStr::new("-show_entries"),
        OsStr::new("frame=pts_time,nb_samples,pkt_pos,sample_fmt,channels,channel_layout"),
        OsStr::new("-read_intervals"),
        OsStr::new(interval),
        OsStr::new("-of"),
        OsStr::new("csv=p=0"),
        OsStr::new("-i"),
        input,
    ]
}

/// The ranges of [`super::joined_ranges`], each with the earliest slice of its ranges. That slice
/// holds all of them. The slice `i` of `flv` belongs to the range `i`. Without `flv`, no range has
/// a slice.
pub(super) fn joined_slices<'a>(
    ranges: &[(Option<Rational>, Rational)],
    flv: Option<&'a FlvInput>,
) -> Vec<(Option<Rational>, Rational, Option<&'a InputSlice>)> {
    let ranges = ranges.iter().enumerate();
    join_ranges(ranges.map(|(index, &(start, end))| {
        let slice = flv.and_then(|flv| flv.slices.get(index));
        (start, end, slice)
    }))
}
