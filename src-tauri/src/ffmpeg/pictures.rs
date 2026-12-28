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
//!
//! The answer also has the colors of the pictures, in a list of its own ([`Pictures`]).
//! [`colors_change_inside`] tells whether a piece lies across a change of them (ADR 105).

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
/// two times. The changes of the colors have a count of their own with the same limit. More of them only
/// drop the colors ([`Pictures::colors`]).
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
/// The pixel format and the colors are not here, because the canvas and the fit step do not depend on
/// them. [`PictureColors`] has them.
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

/// The name that ffprobe gives to a color range or a color matrix that the picture does not name.
const UNKNOWN: &str = "unknown";

/// The pixel format, the color range and the color matrix of a decoded picture, with the names of
/// ffprobe. When one of them changes, FFmpeg 9.1 builds a new filter graph.
///
/// `yuvj420p` is another name of `yuv420p` for the full range. The H.264 decoder takes one of them for
/// its first picture, and it keeps the name when the range changes. So two reads of one picture can
/// give two names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PictureColors {
    /// The name without the `j` when [`Self::range`] is the full range.
    pub pixel_format: String,
    pub range: String,
    pub matrix: String,
}

impl PictureColors {
    fn new(pixel_format: &str, range: &str, matrix: &str) -> Self {
        let pixel_format = match pixel_format.strip_prefix("yuvj") {
            Some(rest) if range == "pc" => format!("yuv{rest}"),
            _ => pixel_format.to_owned(),
        };
        Self {
            pixel_format,
            range: range.to_owned(),
            matrix: matrix.to_owned(),
        }
    }

    /// Whether the name of the pixel format means the full range, and the picture has another one. The
    /// scaler goes by the name, so it converts such a picture wrong. The H.264 decoder gives one behind
    /// a change from the full range to the limited one (ADR 105 measurement 4).
    fn has_a_wrong_name(&self) -> bool {
        self.pixel_format.starts_with("yuvj")
    }

    /// Whether these pictures and those of `other` name the same of the two values, the range and the
    /// matrix. When only one of them names a value, FFmpeg does not convert the one to the other, and
    /// the read can find the change too early (ADR 105 measurements 5 and 9).
    fn names_the_same_as(&self, other: &Self) -> bool {
        let is_named = |value: &str| value != UNKNOWN;
        is_named(&self.range) == is_named(&other.range)
            && is_named(&self.matrix) == is_named(&other.matrix)
    }
}

/// A part of a source whose pictures have one kind of colors. It ends where the next part starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColorRun {
    /// The start, as in [`PictureRun::start`].
    pub start: Pts,
    pub colors: PictureColors,
}

/// What a read found: two lists of the same pictures, each in the order of time. Each list has its own
/// starts and its own count of the changes, so the colors cannot change the list of the formats.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pictures {
    /// The parts with one format.
    pub formats: Vec<PictureRun>,
    /// The parts with one kind of colors. Empty when they change more than [`MOST_PICTURE_RUNS`]
    /// times: they then count as unchanged.
    pub colors: Vec<ColorRun>,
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

    /// The answer of `work`, and the time of the read as if `work` took none.
    pub fn pausing<T>(self, work: impl FnOnce() -> T) -> (T, Self) {
        let started = Instant::now();
        let answer = work();
        let deadline = self.deadline + started.elapsed();
        (answer, Self { deadline, ..self })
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
    /// True for the Export Frame command (ADR 104). The second read, from the last Out point of a range
    /// on, then comes only when the first one found no keyframe in that range.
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

/// The formats and the colors of the pictures of a file in the ranges of `read`. The answer holds each
/// change that a decoder of the export passes.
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
/// With `unaligned`, each size is the one that the stream shows ([`decoder_options`]).
///
/// # Errors
///
/// [`ProbeError::Canceled`] when `cancel` stopped the read, and the first failure of a run.
pub fn probe_file_pictures(
    ffprobe_path: &Path,
    read: &FileRead<'_>,
    unaligned: bool,
    cancel: &AtomicBool,
) -> Result<Pictures, ProbeError> {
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
    let options = decoder_options(&read.probe.video_codec, unaligned);
    let changes = Changes::default();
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

    let mut all = Keyframes::default();
    for (&(start, _), mut keyframes) in ranges.iter().zip(found) {
        if let Some(start) = start {
            keyframes.start_by(floor_ticks(start, time_base).ok_or_else(unwritable)?);
        }
        all.append(keyframes);
    }
    Ok(all.into_pictures())
}

/// The formats and the colors of the pictures of `inputs`: each input as FFmpeg reads it, and the time
/// in seconds at which its read ends. Each read starts at the start of its input, so it needs no seek.
/// The times of all inputs are on one timeline. `unaligned` is the one of [`probe_file_pictures`].
///
/// # Errors
///
/// [`ProbeError::Canceled`] when `cancel` stopped the read, and the first failure of a run. An input
/// with no picture fails the read too, because its format is then not known.
pub fn probe_input_pictures(
    ffprobe_path: &Path,
    inputs: &[(OsString, Rational)],
    stream_index: u32,
    unaligned: bool,
    time: ReadTime,
    cancel: &AtomicBool,
) -> Result<Pictures, ProbeError> {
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
    let changes = Changes::default();
    // No codec that an FLV mostly has needs the options that `decoder_options` gives for a codec.
    let options = decoder_options("", unaligned);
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
    let mut all = Keyframes::default();
    found.into_iter().for_each(|found| all.append(found));
    Ok(all.into_pictures())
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

/// How the start of the last part of a list goes down with the times of its keyframes
/// ([`Keyframes::push_line`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct LastStart {
    /// The last keyframe in front of the part.
    before: Option<Pts>,
    /// True while the times of the part went down from its first picture on.
    falls: bool,
}

impl LastStart {
    /// A new part behind the keyframe at `before`.
    fn behind(before: Option<Pts>) -> Self {
        Self {
            before,
            falls: true,
        }
    }

    /// Let `start`, the start of the part, go down to its next keyframe at `time`.
    fn follow(&mut self, start: &mut Pts, time: Pts) {
        self.falls &= time < *start && self.before < Some(time);
        if self.falls {
            *start = time;
        }
    }
}

/// What a decode of keyframes gave.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Keyframes {
    /// The changes of the format, in the order in which ffprobe gives the pictures.
    runs: Vec<PictureRun>,
    last_run: LastStart,
    /// The changes of the colors, in the same order. Empty with [`Self::many_colors`].
    colors: Vec<ColorRun>,
    last_colors: LastStart,
    /// True when the colors change too often for a list.
    many_colors: bool,
    /// The last keyframe.
    last: Option<Pts>,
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
        // A value that ffprobe does not write is as unknown as the one that it calls so.
        let name = |name: &str| field(name).unwrap_or(UNKNOWN);
        let colors = PictureColors::new(name("pix_fmt"), name("color_range"), name("color_space"));
        let before = self.last;
        self.last = before.max(Some(start));
        self.push_colors(start, before, colors);
        if let Some(run) = self.runs.last_mut().filter(|run| run.format == format) {
            self.last_run.follow(&mut run.start, start);
            return Ok(());
        }
        // The first run is no change.
        if self.runs.len() > MOST_PICTURE_RUNS {
            return Err(too_many_changes());
        }
        self.runs.push(PictureRun { start, format });
        self.last_run = LastStart::behind(before);
        Ok(())
    }

    /// Add the colors of the keyframe at `start`. The last keyframe in front of it is `before`.
    fn push_colors(&mut self, start: Pts, before: Option<Pts>, colors: PictureColors) {
        if let Some(run) = self.colors.last_mut().filter(|run| run.colors == colors) {
            self.last_colors.follow(&mut run.start, start);
        } else if self.many_colors || self.colors.len() > MOST_PICTURE_RUNS {
            self.drop_colors();
        } else {
            self.colors.push(ColorRun { start, colors });
            self.last_colors = LastStart::behind(before);
        }
    }

    /// Forget the colors, because they change too often.
    fn drop_colors(&mut self) {
        self.colors = Vec::new();
        self.many_colors = true;
    }

    /// Let the first part of each list start at `start`, the start of the range, or in front of it.
    fn start_by(&mut self, start: Pts) {
        let formats = self.runs.first_mut().map(|run| &mut run.start);
        let colors = self.colors.first_mut().map(|run| &mut run.start);
        for first in formats.into_iter().chain(colors) {
            *first = start.min(*first);
        }
    }

    /// Add what another run gave. Both can hold the same keyframes.
    fn append(&mut self, later: Self) {
        self.runs.extend(later.runs);
        self.colors.extend(later.colors);
        self.many_colors |= later.many_colors;
        self.last = self.last.max(later.last);
    }

    /// The two lists in the order of time.
    fn into_pictures(mut self) -> Pictures {
        if self.many_colors {
            self.drop_colors();
        }
        let mut colors = self.colors;
        colors.sort_by_key(|run| run.start);
        colors.dedup_by(|next, earlier| next.colors == earlier.colors);
        Pictures {
            formats: joined_runs(self.runs),
            colors,
        }
    }
}

/// The changes that all runs of one read found, for [`MOST_PICTURE_RUNS`].
#[derive(Debug, Default)]
struct Changes {
    formats: AtomicUsize,
    colors: AtomicUsize,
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
/// shows. The read of an image has the flag. The read of an export must give the width that the filter
/// graph gets, so the version of ffmpeg decides
/// ([`crops_on_the_left`](crate::ffmpeg::export::new_graph::crops_on_the_left)).
fn decoder_options(codec: &str, unaligned: bool) -> &'static [&'static str] {
    match codec {
        "mpeg1video" | "mpeg2video" | "mpeg4" => &["-skip_frame", "bidir", "-flags", "low_delay"],
        _ if unaligned => &["-skip_frame", "nokey", "-flags", "unaligned"],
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
    changes: &Changes,
    cancel: &AtomicBool,
) -> Result<Vec<Keyframes>, ProbeError> {
    let stream = stream_index.to_string();
    let run = |&(input, interval): &(&OsStr, &str), failed: &AtomicBool| {
        let mut arguments = ["-v", "error", "-select_streams", &stream]
            .map(OsStr::new)
            .to_vec();
        arguments.extend(options.iter().map(OsStr::new));
        let entries = "frame=pts,best_effort_timestamp,width,height,sample_aspect_ratio,\
                       pix_fmt,color_range,color_space";
        arguments.extend(["-show_entries", entries].map(OsStr::new));
        arguments.extend(["-read_intervals", interval].map(OsStr::new));
        arguments.extend(["-of", "compact=p=0", "-i"].map(OsStr::new));
        arguments.push(input);
        let mut found = read_lines(
            ffprobe_path,
            &arguments,
            time,
            &[cancel, failed],
            Keyframes::default(),
            Keyframes::push_line,
        )?;
        count_changes(&changes.formats, &found)?;
        if !fits(&changes.colors, found.colors.len()) {
            found.drop_colors();
        }
        Ok(found)
    };
    all_answers(run_in_order(jobs, RANGE_READ_WORKERS, cancel, run), cancel)
}

/// Add the changes between `parts` parts of one list to `count`, the count of all runs of one read. True
/// when these are not too many.
fn fits(count: &AtomicUsize, parts: usize) -> bool {
    let more = parts.saturating_sub(1);
    count.fetch_add(more, Ordering::SeqCst) + more <= MOST_PICTURE_RUNS
}

/// Add the changes of the format in `found` to `changes`, the count of all runs of one read.
fn count_changes(changes: &AtomicUsize, found: &Keyframes) -> Result<(), ProbeError> {
    if fits(changes, found.runs.len()) {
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
pub(super) fn read_lines<T: Send + 'static>(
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

/// Whether the colors change behind `from` and not behind `until`, the In and the Out point of a
/// piece, in the parts `runs` of its source (ADR 105).
///
/// A change at the Out point counts. The export decodes the first picture there, and that one builds a new
/// graph before the old one wrote its last picture. A change at the In point does not count, because the
/// piece then has pictures of the new graph alone. Such a piece must not get a graph that stays, because
/// that graph can take levels away from its pictures (ADR 101 measurement 15).
///
/// The answer is false when FFmpeg cannot convert the pictures of all parts to the same colors
/// ([`PictureColors::has_a_wrong_name`], [`PictureColors::names_the_same_as`]). The export then stays as
/// it is, and it fails when it loses pictures. That is better than wrong colors without an error.
#[must_use]
pub fn colors_change_inside(runs: &[ColorRun], from: Pts, until: Pts) -> bool {
    let converts = |pair: &[ColorRun]| pair[1].colors.names_the_same_as(&pair[0].colors);
    let is_inside = |run: &ColorRun| from < run.start && run.start <= until;
    !runs.iter().any(|run| run.colors.has_a_wrong_name())
        && runs.windows(2).all(converts)
        && runs.iter().skip(1).any(is_inside)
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
