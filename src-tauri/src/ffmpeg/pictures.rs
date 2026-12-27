//! The formats of the pictures of a source near the pieces of an export (ADR 101).
//!
//! A recorder can write another picture size after a reconnect. The export must then know which
//! sizes its pieces hold, and it must keep one filter graph for all of them. A decode of the
//! keyframes alone shows this, because the format of the pictures can change only at a keyframe. So
//! this module asks ffprobe for them, and it learns what the decoder of the export will give:
//!
//! - [`probe_file_pictures`] reads the parts of a file near the pieces. [`can_change`] first tells
//!   whether that read is necessary at all for a file such as an MP4.
//! - [`probe_input_pictures`] reads the inputs of an FLV, each from the start of its slice.
//!
//! [`changing_runs`] then tells whether the export must do something about the answer.

use crate::ffmpeg::export::arguments::render_seek;
use crate::ffmpeg::probe::{
    answered, invalid_frames, join_ranges, parse_sample_aspect_ratio, run_in_order,
    run_probe_process_with, MediaProbe, ProbeError, ProbeParseError, FRAME_LINE_LIMIT,
    PROBE_POLL_INTERVAL, RANGE_READ_WORKERS,
};
use crate::ffmpeg::FfmpegPaths;
use crate::flv::tag::holds_one_parameter_set;
use crate::time::{format_seconds, pts_seconds, Pts, Rational};
use std::ffi::{OsStr, OsString};
use std::io::{self, BufRead, BufReader, Read};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// The most changes of the format that the runs of ffprobe of one read can give together. More of them
/// fail the read, so a damaged file cannot fill the memory. Where two runs overlap, the changes count
/// two times.
const MOST_PICTURE_RUNS: usize = 10_000;

/// The most pictures that a decoder of H.264 or HEVC holds back to show them in their order. A
/// keyframe decodes at most this number of pictures before its own time.
const MOST_REORDERED_PICTURES: i64 = 16;

/// The length of a source, in seconds, that one run of ffprobe reads when a read can start at each
/// time of the file at once. [`RANGE_READ_WORKERS`] runs work at the same time.
const CHUNK_SECONDS: i64 = 300;

/// The most chunks of one range: more than a month. Only a damaged time gives more of them, and it
/// cannot fill the memory then.
const MOST_CHUNKS: usize = 10_000;

/// The packets that the look behind the last Out point of a range reads. When a gap lies there, they
/// hold the last pictures in front of the gap and the first keyframe behind it.
const LOOK_BEHIND_PACKETS: u32 = 1000;

/// The time of a source, in seconds, that [`packets_hold_sets`] reads from the start of each range.
const SAMPLE_SECONDS: u32 = 30;

/// The most bytes of a file header that [`header_holds_one_set`] takes. A header with one parameter
/// set mostly has less than 100 bytes, and some KiB with a text of the encoder.
const MOST_HEADER_BYTES: usize = 64 * 1024;

/// The format of a decoded picture: what the fit step of an export depends on.
///
/// The pixel format and the colors are not here. A graph that stays at a change can convert the
/// pictures behind it through the pixel format or the color range of the first one. So for a change of
/// these values alone, an export must not keep its graph (ADR 101 measurement 15).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PictureFormat {
    /// The coded width, without the cropped columns.
    pub width: u32,
    /// The coded height, without the cropped rows.
    pub height: u32,
    /// The sample aspect ratio (SAR). An unknown one counts as 1, so this never is `None`.
    pub sample_aspect_ratio: Rational,
}

/// A part of a source whose pictures have one format. It ends where the next part starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PictureRun {
    /// The first keyframe of the part that the read found, in ticks of the video time base. For the
    /// first keyframe of a range, it is the start of that range when it comes earlier, because no
    /// picture between them decodes.
    pub start: Pts,
    pub format: PictureFormat,
}

/// The time that a read has.
#[derive(Debug, Clone, Copy)]
pub struct ReadTime {
    /// The deadline of the read. All its runs share it.
    deadline: Instant,
    /// The time of the whole read, for [`ProbeError::TimedOut`].
    pub timeout: Duration,
}

impl ReadTime {
    /// A read of at most `timeout` that starts now.
    #[must_use]
    pub fn starting(timeout: Duration) -> Self {
        Self {
            deadline: Instant::now() + timeout,
            timeout,
        }
    }

    /// The time that is left.
    ///
    /// # Errors
    ///
    /// [`ProbeError::TimedOut`] when there is none.
    pub fn left(self) -> Result<Duration, ProbeError> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(ProbeError::TimedOut {
                timeout: self.timeout,
                stderr: Vec::new(),
            });
        }
        Ok(left)
    }
}

/// A part of a file that an input of the export reads, in seconds on the timeline of the
/// container.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PictureRange {
    /// Where the read starts, or `None` for the start of the file.
    pub start: Option<Rational>,
    /// The last Out point of the input.
    pub out: Rational,
}

/// What [`probe_file_pictures`] and [`can_change`] read.
#[derive(Debug, Clone, Copy)]
pub struct FileRead<'a> {
    pub source: &'a Path,
    pub probe: &'a MediaProbe,
    /// Where the export reads the source, in any order. Ranges that overlap or touch join.
    pub ranges: &'a [PictureRange],
    /// The time behind the last Out point of a range that its read goes on.
    pub behind: Rational,
    /// True for the Export Frame command (ADR 104). Each size is then the one that the stream shows
    /// ([`decoder_options`]). A range shows the first keyframe behind its last Out point only when it
    /// holds no other one.
    pub for_frame: bool,
    pub time: ReadTime,
}

impl FileRead<'_> {
    /// The start of the container in seconds, as the plan reads it.
    fn container_start(&self) -> Option<Rational> {
        self.probe.format_start_time.or(Rational::new(0, 1))
    }

    /// The time by which a chunk reaches into the next one. It is [`Self::behind`], or the time of
    /// [`MOST_REORDERED_PICTURES`] at the rate of the probe when that is longer, as in a time-lapse.
    fn overlap(&self) -> Option<Rational> {
        let rate = self.probe.avg_frame_rate.or(self.probe.r_frame_rate);
        let reordered = match rate.filter(|rate| rate.num() > 0) {
            Some(rate) => Rational::new(MOST_REORDERED_PICTURES, 1)?.div(rate)?,
            None => self.behind,
        };
        Some(self.behind.max(reordered))
    }

    /// The ranges in the order of time, each with the time of [`Self::behind`]. Those that overlap
    /// or touch are one range.
    fn joined(&self) -> Option<Vec<(Option<Rational>, Rational)>> {
        let ranges = self
            .ranges
            .iter()
            .map(|range| Some((range.start, range.out.add(self.behind)?, ())))
            .collect::<Option<Vec<_>>>()?;
        let joined = join_ranges(ranges.into_iter()).into_iter();
        Some(joined.map(|(start, end, ())| (start, end)).collect())
    }
}

/// The formats of the pictures of a file in the ranges of `read`, in the order of time. The answer
/// holds each change that a decoder of the export passes.
///
/// Each range also shows the first keyframe behind its last Out point, because the export decodes
/// a picture there, and a gap of a reconnect can lie in front of it. When no keyframe comes in the
/// time [`FileRead::behind`], a short second read looks from that Out point on. A group of pictures
/// that is longer than that time gives no keyframe there either, and then the format does not
/// change. With [`FileRead::for_frame`], only a range with no keyframe gets that second read.
///
/// This reads an MPEG-TS and an MP4 in chunks of [`CHUNK_SECONDS`] at the same time ([`chunks_of`]).
/// A seek in an MPEG-TS needs no index, and an MP4 always has one. In another file, a seek can read
/// the file from its start, so each range is one run.
///
/// # Errors
///
/// [`ProbeError::Canceled`] when `cancel` stopped the read, and the first failure of a run.
pub fn probe_file_pictures(
    ffprobe_path: &Path,
    read: &FileRead<'_>,
    cancel: &AtomicBool,
) -> Result<Vec<PictureRun>, ProbeError> {
    let container_start = read.container_start().ok_or_else(unwritable)?;
    let ranges = read.joined().ok_or_else(unwritable)?;
    let overlap = read.overlap().ok_or_else(unwritable)?;
    let seeks_at_once = |name: &String| matches!(&**name, "mpegts" | "mp4");
    let seeks_at_once = read.probe.format_names.iter().any(seeks_at_once);
    let chunk = seeks_at_once.then_some(CHUNK_SECONDS);
    let mut intervals = Vec::new();
    let mut range_of = Vec::new();
    for (index, &range) in ranges.iter().enumerate() {
        let chunks = chunks_of(range, container_start, chunk, overlap);
        let chunks = chunks.ok_or_else(unwritable)?;
        range_of.extend(chunks.iter().map(|_| index));
        intervals.extend(chunks);
    }
    let input = read.source.as_os_str();
    let stream_index = read.probe.video_stream_index;
    let options = decoder_options(&read.probe.video_codec, read.for_frame);
    let changes = AtomicUsize::new(0);
    let run_all = |intervals: &[String]| {
        let jobs: Vec<_> = intervals.iter().map(|text| (input, &**text)).collect();
        run_jobs(
            ffprobe_path,
            &jobs,
            stream_index,
            options,
            read.time,
            &changes,
            cancel,
        )
    };

    let mut found: Vec<Keyframes> = ranges.iter().map(|_| Keyframes::default()).collect();
    for (index, keyframes) in range_of.into_iter().zip(run_all(&intervals)?) {
        found[index].append(keyframes);
    }
    let time_base = read.probe.video_time_base;
    let mut open = Vec::new();
    let mut looks = Vec::new();
    for (index, &(_, end)) in ranges.iter().enumerate() {
        let out = end.sub(read.behind).ok_or_else(unwritable)?;
        let last = match found[index].last {
            Some(last) => Some(pts_seconds(last, time_base).ok_or_else(unwritable)?),
            None => None,
        };
        if last.is_none_or(|last| !read.for_frame && last < out) {
            let out = format_seconds(out, 6).ok_or_else(unwritable)?;
            open.push(index);
            looks.push(format!("{out}%+#{LOOK_BEHIND_PACKETS}"));
        }
    }
    for (index, keyframes) in open.into_iter().zip(run_all(&looks)?) {
        found[index].append(keyframes);
    }

    let mut runs = Vec::new();
    for (&(start, _), keyframes) in ranges.iter().zip(found) {
        let mut of_range = keyframes.runs;
        if let (Some(start), Some(first)) = (start, of_range.first_mut()) {
            let start = floor_ticks(start, time_base).ok_or_else(unwritable)?;
            first.start = first.start.min(start);
        }
        runs.extend(of_range);
    }
    Ok(joined_runs(runs))
}

/// The formats of the pictures of `inputs`, in the order of time: each input as FFmpeg reads it, and
/// the time in seconds at which its read ends. Each read starts at the start of its input, so it
/// needs no seek. The times of all inputs are on one timeline.
///
/// # Errors
///
/// [`ProbeError::Canceled`] when `cancel` stopped the read, and the first failure of a run. An input
/// with no picture fails the read too, because its format is then not known.
pub fn probe_input_pictures(
    ffprobe_path: &Path,
    inputs: &[(OsString, Rational)],
    stream_index: u32,
    for_frame: bool,
    time: ReadTime,
    cancel: &AtomicBool,
) -> Result<Vec<PictureRun>, ProbeError> {
    let intervals = inputs
        .iter()
        .map(|(_, end)| interval_text(None, *end))
        .collect::<Option<Vec<String>>>()
        .ok_or_else(unwritable)?;
    let jobs: Vec<_> = inputs
        .iter()
        .zip(&intervals)
        .map(|((input, _), interval)| (input.as_os_str(), &**interval))
        .collect();
    let changes = AtomicUsize::new(0);
    // No codec that an FLV mostly has needs the options that `decoder_options` gives for a codec.
    let options = decoder_options("", for_frame);
    let found = run_jobs(
        ffprobe_path,
        &jobs,
        stream_index,
        options,
        time,
        &changes,
        cancel,
    )?;
    if found.iter().any(|found| found.runs.is_empty()) {
        return Err(ProbeError::Parse {
            source: invalid_frames("an input has no picture"),
            stderr: Vec::new(),
        });
    }
    Ok(joined_runs(
        found.into_iter().flat_map(|found| found.runs).collect(),
    ))
}

/// Whether the pictures of a file with a header, such as an MP4 or a Matroska file, can have two
/// formats in the ranges of `read`. When they cannot, a decode of the keyframes would find nothing.
///
/// A parameter set describes the pictures that select it. Such a file mostly holds one set in its
/// header and none in its packets, and then all pictures have one format. A file that FFmpeg copies
/// from an MPEG-TS holds the sets in its packets too, and those can change. A file that a tool joined
/// can hold several sets in its header.
///
/// The answer is false for another codec than H.264 and HEVC. It is also false for a file
/// with one set in its header, when a read of [`SAMPLE_SECONDS`] from the start of each range gives
/// none. The export then runs as for a source without a change.
///
/// # Errors
///
/// [`ProbeError::Canceled`] when `cancel` stopped the read, and the first failure of a run.
pub fn can_change(
    executables: &FfmpegPaths,
    read: &FileRead<'_>,
    cancel: &AtomicBool,
) -> Result<bool, ProbeError> {
    let hevc = match &*read.probe.video_codec {
        "h264" => false,
        "hevc" => true,
        _ => return Ok(false),
    };
    Ok(
        !header_holds_one_set(&executables.ffprobe, read, hevc, cancel)?
            || packets_hold_sets(&executables.ffmpeg, read, hevc, cancel)?,
    )
}

/// Whether the header of the file of `read` holds one sequence parameter set. ffprobe writes the
/// bytes of the decoder configuration as text ([`push_dump_line`]).
fn header_holds_one_set(
    ffprobe_path: &Path,
    read: &FileRead<'_>,
    hevc: bool,
    cancel: &AtomicBool,
) -> Result<bool, ProbeError> {
    let stream = read.probe.video_stream_index.to_string();
    let mut arguments = ["-v", "error", "-select_streams", &stream, "-show_data"]
        .map(OsStr::new)
        .to_vec();
    arguments.extend(["-show_entries", "stream=extradata", "-i"].map(OsStr::new));
    arguments.push(read.source.as_os_str());
    let record = read_lines(
        ffprobe_path,
        &arguments,
        read.time,
        &[cancel],
        Vec::new(),
        push_dump_line,
    )?;
    Ok(holds_one_parameter_set(&record, hevc))
}

/// Add the bytes of one line of a dump of ffprobe to `bytes`. A line has the offset of its first byte
/// in 8 digits, a colon, up to 16 bytes in 40 columns, and the same bytes as text. The other lines
/// of the answer have another form.
fn push_dump_line(bytes: &mut Vec<u8>, line: &str) -> Result<(), ProbeParseError> {
    let Some((offset, dump)) = line
        .split_once(": ")
        .filter(|(offset, _)| offset.len() == 8)
    else {
        return Ok(());
    };
    let wrong = || invalid_frames("the header of the file cannot be read");
    if usize::from_str_radix(offset, 16) != Ok(bytes.len()) || bytes.len() >= MOST_HEADER_BYTES {
        return Err(wrong());
    }
    for pair in dump.get(..40).unwrap_or(dump).split_whitespace() {
        for byte in pair.as_bytes().chunks(2) {
            let byte = std::str::from_utf8(byte).map_err(|_| wrong())?;
            bytes.push(u8::from_str_radix(byte, 16).map_err(|_| wrong())?);
        }
    }
    Ok(())
}

/// Whether the packets of the video hold sequence parameter sets, near the start of a range of
/// `read`.
///
/// The bitstream filter `filter_units` drops each packet without a set, and `framemd5` writes a line
/// for each other packet. A run reads [`SAMPLE_SECONDS`] from the start of each range,
/// and it decodes nothing.
fn packets_hold_sets(
    ffmpeg_path: &Path,
    read: &FileRead<'_>,
    hevc: bool,
    cancel: &AtomicBool,
) -> Result<bool, ProbeError> {
    let unit = if hevc { 33 } else { 7 };
    let container_start = read.container_start().ok_or_else(unwritable)?;
    let ranges = read.joined().ok_or_else(unwritable)?;
    let length = SAMPLE_SECONDS.to_string();
    let map = format!("0:{}", read.probe.video_stream_index);
    let filter = format!("filter_units=pass_types={unit}");
    let look = |&(start, _): &(Option<Rational>, Rational), failed: &AtomicBool| {
        let seek = match start {
            Some(start) => Some(start.sub(container_start).ok_or_else(unwritable)?),
            None => None,
        };
        let seek = seek.and_then(render_seek);
        let mut arguments = ["-nostdin", "-hide_banner", "-v", "error"]
            .map(OsStr::new)
            .to_vec();
        if let Some(seek) = &seek {
            arguments.extend(["-ss", seek].map(OsStr::new));
        }
        arguments.extend(["-t", &length, "-i"].map(OsStr::new));
        arguments.push(read.source.as_os_str());
        arguments.extend(["-map", &map, "-c", "copy", "-bsf:v", &filter].map(OsStr::new));
        arguments.extend(["-f", "framemd5", "pipe:1"].map(OsStr::new));
        read_lines(
            ffmpeg_path,
            &arguments,
            read.time,
            &[cancel, failed],
            false,
            |holds, line| {
                // The other lines are the header of the format.
                *holds |= !line.starts_with('#');
                Ok(())
            },
        )
    };
    let answers = run_in_order(&ranges, RANGE_READ_WORKERS, cancel, look);
    Ok(all_answers(answers, cancel)?.contains(&true))
}

/// What a decode of keyframes gave.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Keyframes {
    /// The changes of the format, in the order in which ffprobe gives the pictures.
    runs: Vec<PictureRun>,
    /// The last keyframe.
    last: Option<Pts>,
    /// The last keyframe in front of the last part.
    before: Option<Pts>,
    /// True while the times of the last part went down from its first picture on.
    falls: bool,
}

impl Keyframes {
    /// Add the keyframe that one line of ffprobe describes. The fields are `<name>=<value>` with a
    /// `|` between them, and their order does not count.
    ///
    /// The time is `pts`. With only the keyframes of H.264 with open groups, the decoder can give the
    /// first pictures of a part from the latest one to the earliest one, and `best_effort_timestamp` is
    /// then the time of another picture (ADR 104). So the start of a part goes down with these times.
    /// It does not follow a time that falls later, or down to a picture in front of the part: that is
    /// a recording whose times start again. FFprobe 4.4 gives a decoded picture no other time than
    /// `best_effort_timestamp`.
    fn push_line(&mut self, line: &str) -> Result<(), ProbeParseError> {
        let field = |wanted: &str| {
            line.split('|')
                .filter_map(|field| field.split_once('='))
                .find(|(name, _)| *name == wanted)
                .map(|(_, value)| value.trim())
        };
        let size = |name: &str| {
            field(name)
                .and_then(|value| value.parse::<u32>().ok())
                .filter(|side| *side > 0)
                .ok_or_else(|| invalid_frames("a frame has no picture size"))
        };
        let time = |name: &str| field(name).and_then(|value| value.parse().ok());
        let start = time("pts")
            .or_else(|| time("best_effort_timestamp"))
            .map(Pts::new)
            .ok_or_else(|| invalid_frames("a frame has no time"))?;
        let format = PictureFormat {
            width: size("width")?,
            height: size("height")?,
            sample_aspect_ratio: square_when_unknown(parse_sample_aspect_ratio(field(
                "sample_aspect_ratio",
            ))),
        };
        let before = self.last;
        self.last = before.max(Some(start));
        if let Some(run) = self.runs.last_mut().filter(|run| run.format == format) {
            self.falls &= start < run.start && self.before < Some(start);
            if self.falls {
                run.start = start;
            }
            return Ok(());
        }
        // The first run is no change.
        if self.runs.len() > MOST_PICTURE_RUNS {
            return Err(too_many_changes());
        }
        self.runs.push(PictureRun { start, format });
        self.before = before;
        self.falls = true;
        Ok(())
    }

    /// Add what a later run over the same range gave. Both can hold the same keyframes.
    fn append(&mut self, later: Self) {
        self.runs.extend(later.runs);
        self.last = self.last.max(later.last);
    }
}

/// The options of ffprobe with which the decoder of `codec` shows each format of the pictures.
///
/// The decoders of MPEG-1, MPEG-2 and MPEG-4 with B-frames hold each picture back until the next one
/// that is no B-frame, and they lose the held one at another size. With only the keyframes, this can be
/// the only one of a part. With the flag `low_delay`, they hold none back.
///
/// A keyframe of MPEG-2 can have two fields, and the second one can be a P-field. Without it, the
/// decoder shows no picture. So for these codecs, the read skips only the B-frames.
///
/// A parameter set can crop the pictures on the left. ffprobe can then give some columns more than the
/// stream shows, such as 712 for 704. With the flag `unaligned`, it gives the width that the stream
/// shows. The filter graph of ffmpeg gets that width without a flag. So the read of an image has the
/// flag (`for_frame`). The read of an export has none, as before ADR 104.
fn decoder_options(codec: &str, for_frame: bool) -> &'static [&'static str] {
    match codec {
        "mpeg1video" | "mpeg2video" | "mpeg4" => &["-skip_frame", "bidir", "-flags", "low_delay"],
        _ if for_frame => &["-skip_frame", "nokey", "-flags", "unaligned"],
        _ => &["-skip_frame", "nokey"],
    }
}

/// Decode the keyframes of the stream `stream_index` of each of `jobs`, an input and the value of
/// `-read_intervals`, and give the answers in the order of the jobs. `options` are those of the
/// decoder ([`decoder_options`]). `changes` counts the changes that all runs of the read found
/// ([`count_changes`]).
fn run_jobs(
    ffprobe_path: &Path,
    jobs: &[(&OsStr, &str)],
    stream_index: u32,
    options: &[&str],
    time: ReadTime,
    changes: &AtomicUsize,
    cancel: &AtomicBool,
) -> Result<Vec<Keyframes>, ProbeError> {
    let stream = stream_index.to_string();
    let run = |&(input, interval): &(&OsStr, &str), failed: &AtomicBool| {
        let mut arguments = ["-v", "error", "-select_streams", &stream]
            .map(OsStr::new)
            .to_vec();
        arguments.extend(options.iter().map(OsStr::new));
        let entries = "frame=pts,best_effort_timestamp,width,height,sample_aspect_ratio";
        arguments.extend(["-show_entries", entries].map(OsStr::new));
        arguments.extend(["-read_intervals", interval].map(OsStr::new));
        arguments.extend(["-of", "compact=p=0", "-i"].map(OsStr::new));
        arguments.push(input);
        let found = read_lines(
            ffprobe_path,
            &arguments,
            time,
            &[cancel, failed],
            Keyframes::default(),
            Keyframes::push_line,
        )?;
        count_changes(changes, &found)?;
        Ok(found)
    };
    all_answers(run_in_order(jobs, RANGE_READ_WORKERS, cancel, run), cancel)
}

/// Add the changes in `found` to `changes`, the count of all runs of one read.
fn count_changes(changes: &AtomicUsize, found: &Keyframes) -> Result<(), ProbeError> {
    let more = found.runs.len().saturating_sub(1);
    if changes.fetch_add(more, Ordering::SeqCst) + more <= MOST_PICTURE_RUNS {
        return Ok(());
    }
    Err(ProbeError::Parse {
        source: too_many_changes(),
        stderr: Vec::new(),
    })
}

fn too_many_changes() -> ProbeParseError {
    invalid_frames("the picture format changes too often")
}

/// The answers of [`run_in_order`], or the first failure in their order. A run that did not start or
/// that ended as canceled stopped for the failure of another run, or for a cancel.
fn all_answers<T>(
    answers: Vec<Option<Result<T, ProbeError>>>,
    cancel: &AtomicBool,
) -> Result<Vec<T>, ProbeError> {
    if cancel.load(Ordering::SeqCst) {
        return Err(ProbeError::Canceled);
    }
    let mut all = Vec::with_capacity(answers.len());
    let mut stopped = false;
    for answer in answers {
        match answer {
            Some(Ok(answer)) => all.push(answer),
            None | Some(Err(ProbeError::Canceled)) => stopped = true,
            Some(Err(error)) => return Err(error),
        }
    }
    if stopped {
        return Err(ProbeError::Canceled);
    }
    Ok(all)
}

/// Run `program` with `arguments`, and fold the lines of its answer into `found`. The process ends
/// at once when a line cannot be read or when one of the flags `stops` is set.
fn read_lines<T: Send + 'static>(
    program: &Path,
    arguments: &[&OsStr],
    time: ReadTime,
    stops: &[&AtomicBool],
    found: T,
    fold: fn(&mut T, &str) -> Result<(), ProbeParseError>,
) -> Result<T, ProbeError> {
    let run = run_probe_process_with(
        program,
        arguments,
        time.left()?,
        PROBE_POLL_INTERVAL,
        stops,
        move |mut stdout, refused| {
            let found = fold_lines(&mut stdout, found, fold);
            if found.is_err() {
                refused.store(true, Ordering::SeqCst);
                // The pipe stays open and empty until the kill, so the process does not end on a
                // failed write first and report that instead.
                let _ = io::copy(&mut stdout, &mut io::sink());
            }
            found
        },
    )
    .map_err(|source| ProbeError::Spawn { source })?;
    let stderr = answered(run.end, run.stderr, time.timeout)?;
    run.stdout
        .unwrap_or_else(|| Err(invalid_frames("the read of the answer ended early")))
        .map_err(|source| ProbeError::Parse { source, stderr })
}

/// Fold the lines of `reader` that are not empty into `found`.
fn fold_lines<T>(
    reader: impl Read,
    mut found: T,
    fold: fn(&mut T, &str) -> Result<(), ProbeParseError>,
) -> Result<T, ProbeParseError> {
    let mut reader = BufReader::new(reader);
    let mut line = Vec::new();
    loop {
        line.clear();
        let count = reader
            .by_ref()
            .take(FRAME_LINE_LIMIT as u64 + 1)
            .read_until(b'\n', &mut line)
            .map_err(|_| invalid_frames("the answer cannot be read to its end"))?;
        if count == 0 {
            return Ok(found);
        }
        if line.len() > FRAME_LINE_LIMIT {
            return Err(invalid_frames("a line is too long"));
        }
        let text = std::str::from_utf8(&line)
            .map_err(|_| invalid_frames("the answer is not UTF-8"))?
            .trim();
        if !text.is_empty() {
            fold(&mut found, text)?;
        }
    }
}

/// The values of `-read_intervals` that read `range` in chunks of `length` seconds, or in one part
/// without a length. Each chunk goes on for `overlap` into the next one. `None` when a time cannot be
/// written, and when there are more than [`MOST_CHUNKS`].
///
/// A seek in an MPEG-TS goes by the time at which a picture decodes. So it can pass a keyframe that
/// the decoder shows at that time or a little later, because this one decodes earlier. The end of a
/// chunk goes by the time at which a picture shows. Without the overlap, no chunk would have this
/// keyframe. The first chunk of a range has no chunk in front, but it starts long before the export
/// needs its pictures.
fn chunks_of(
    (start, end): (Option<Rational>, Rational),
    container_start: Rational,
    length: Option<i64>,
    overlap: Rational,
) -> Option<Vec<String>> {
    let mut chunks = Vec::new();
    let mut from = start;
    if let Some(length) = length {
        let length = Rational::new(length, 1)?;
        loop {
            let next = from.unwrap_or(container_start).add(length)?;
            let until = next.add(overlap)?;
            if until >= end {
                break;
            }
            if chunks.len() + 1 == MOST_CHUNKS {
                return None;
            }
            chunks.push(interval_text(from, until)?);
            from = Some(next);
        }
    }
    chunks.push(interval_text(from, end)?);
    Some(chunks)
}

/// The value of `-read_intervals` for a read from `start` up to `end`. Without a start, ffprobe
/// reads from the start of its input with no seek.
fn interval_text(start: Option<Rational>, end: Rational) -> Option<String> {
    let start = match start {
        Some(start) => format_seconds(start, 6)?,
        None => String::new(),
    };
    Some(format!("{start}%{}", format_seconds(end, 6)?))
}

/// `seconds` in ticks of `time_base`, rounded down.
fn floor_ticks(seconds: Rational, time_base: Rational) -> Option<Pts> {
    let ticks = seconds.div(time_base)?;
    Some(Pts::new(ticks.num().div_euclid(ticks.den())))
}

/// The failure of a read whose times do not fit the text of a command, or that is too long.
fn unwritable() -> ProbeError {
    ProbeError::Parse {
        source: invalid_frames("a range is too long, or its times cannot be written in seconds"),
        stderr: Vec::new(),
    }
}

/// `sample_aspect_ratio`, or 1 for an unknown one, as FFmpeg shows such a picture.
fn square_when_unknown(sample_aspect_ratio: Option<Rational>) -> Rational {
    sample_aspect_ratio.unwrap_or_else(|| Rational::new(1, 1).expect("1/1 is a valid Rational"))
}

/// `runs` in the order of time, where neighbours with one format are one part.
fn joined_runs(mut runs: Vec<PictureRun>) -> Vec<PictureRun> {
    runs.sort_by_key(|run| run.start);
    runs.dedup_by(|next, earlier| next.format == earlier.format);
    runs
}

/// `runs`, when the pictures of the source with `probe` change there, and nothing otherwise.
///
/// They change when the export reads two or more formats. They also change when it reads one that
/// is not the one of the probe, because each piece then lies behind a change.
#[must_use]
pub fn changing_runs(runs: Vec<PictureRun>, probe: &MediaProbe) -> Vec<PictureRun> {
    let as_probed = |format: &PictureFormat| {
        (format.width, format.height, format.sample_aspect_ratio)
            == (
                probe.width,
                probe.height,
                square_when_unknown(probe.sample_aspect_ratio),
            )
    };
    match &*runs {
        [only] if as_probed(&only.format) => Vec::new(),
        _ => runs,
    }
}

#[cfg(test)]
mod tests;
