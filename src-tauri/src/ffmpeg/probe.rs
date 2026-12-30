//! ffprobe execution and normalization for imported media, and for the finished file of an
//! export that writes no video ([`probe_output_audio`]).

use crate::ffmpeg::audio_check::{RunCheck, SourceCheck};
use crate::ffmpeg::audio_formats::{
    check_length, FormatFold, FormatFrame, FrameTime, RangeFormats,
};
use crate::ffmpeg::audio_source;
use crate::ffmpeg::capabilities::smoke::{kill_and_reap, read_capped, start_drain};
use crate::ffmpeg::export::flv_input::{FlvInput, InputSlice};
use crate::procutil::{self, command_without_console};
use crate::time::{format_seconds, pts_seconds, FrameCount, Pts, Rational, TickCount};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::borrow::Cow;
use std::error::Error;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io::{self, BufRead, BufReader, Read};
use std::path::Path;
use std::process::{ChildStdout, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

/// The deadline one `ffprobe` run gets before it is killed.
///
/// ADR 006 bounds the smoke test because "a broken hardware encoder can hang instead of
/// fail". An `ffprobe` that reads a file on a share which stops answering has the same
/// failure mode, and the cost is higher: an export holds the single export slot while its
/// re-probe runs, so a stalled probe would hold that slot until the application restarts, and
/// every later export would wait behind it in the queue (ADR 049).
///
/// 30 seconds is far above the real cost of a probe, even of a large file on a slow disk,
/// and it is short enough that a person waiting on an import is told something rather than
/// left with an interface that never leaves the loading state.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(30);

/// How often [`probe_media_within`] looks at the child process.
///
/// The same interval the smoke test uses. It bounds how long a finished `ffprobe` waits to
/// be noticed, and a probe is short enough that the poll rate costs nothing next to it.
pub(super) const PROBE_POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The largest number of stdout bytes one probe retains.
///
/// `Command::output()` kept no bound at all here. This one exists so a child that never
/// stops writing cannot exhaust memory, and it is set far above any real answer: the JSON of
/// `-show_format -show_streams` is a few kilobytes for an ordinary file and stays well under
/// a megabyte even for a container with an unusual number of streams. A truncated answer is
/// not silently accepted -- it is invalid JSON, so it reports [`ProbeError::Parse`].
///
/// The frames of [`probe_audio_gaps`] are about 3 MB for each hour of audio. That read keeps none
/// of its answer, so this limit does not apply to it (ADR 096).
const STDOUT_CAPTURE_LIMIT: usize = 16 * 1024 * 1024;

/// The longest line, in bytes, that [`probe_audio_gaps`] takes for a frame.
///
/// The line end counts too. A line holds the six short values of a [`FrameLine`], and some empty
/// fields for the side data of the frame. A longer line is not an answer of ffprobe, and the read
/// fails, so it does not collect a line that has no end.
pub(super) const FRAME_LINE_LIMIT: usize = 4096;

/// The most stretches of frames that one run of [`probe_audio_gaps`] can give, and the most
/// [`AudioFrames::fine_gaps`] that all runs of a read can give together. More of them fail the
/// read. The lists of the formats have the same limit (`audio_formats::check_length`).
///
/// The answer of the read has no limit, and a stream with a hole of 3 ms behind each frame has a
/// gap for each frame. So this bounds the memory of what a run keeps (ADR 096): up to 32 MB for
/// each of its two lists. A run fails at the first stretch above the limit, also when a later frame
/// would join two of the stretches.
///
/// The frames that wait for a timestamp ([`FrameFold`]), and the steps that wait for a block
/// (`audio_formats::FormatFold`), have this limit too.
pub(super) const MOST_AUDIO_GAPS: usize = 1_000_000;

/// The largest number of stderr bytes one probe retains, matching the smoke path's cap.
///
/// This is a **head** cap: [`read_capped`] keeps the first 8 KiB. `capabilities::smoke`'s
/// `STDERR_CAPTURE_LIMIT` is the same head cap of the same size, and `ffmpeg::export::process`'s
/// is a **tail** cap. The three are separate constants on purpose: they no longer bound the same
/// end of a stream, so one shared constant would assert an equality that is not true.
const STDERR_CAPTURE_LIMIT: usize = 8 * 1024;

/// Normalized media facts needed by the editor and later capability checks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaProbe {
    pub format_names: Vec<String>,
    pub format_long_name: Option<String>,
    /// The container start time, from `format.start_time`, in seconds.
    ///
    /// ADR 014 measurement 8: an input `-ss` is relative to this value, not to an absolute
    /// timestamp. The renderer computes each seek as `inPts * videoTimeBase - formatStartTime
    /// - margin`, so this must stay exact and must never round-trip through `f64` (ADR 002).
    ///
    /// This is not the video stream's own start time. ADR 014 measurement 2 compared the
    /// container start time against the video stream's start time, both in seconds, and the
    /// two values differed in every one of its six fixtures, not only when an audio stream
    /// starts first.
    ///
    /// A missing value here is not a harmless default: the renderer then has to treat the
    /// container as if it started at zero, and an export can silently drop frames from the
    /// start of a segment when the real start time was not zero.
    pub format_start_time: Option<Rational>,
    /// The end of the container in seconds on its own timeline: `format.duration` behind
    /// [`Self::format_start_time`], or behind 0 without one. `None` when ffprobe reports no length.
    ///
    /// Some containers, such as Matroska and FLV, report their end there and not their length. For
    /// a file that starts behind 0, this time is then behind the real end. Only
    /// [`Self::audio_end`] reads it, and it is not on the import wire.
    #[serde(skip)]
    pub format_end_time: Option<Rational>,
    /// True for an audio source (ADR 109): a file with an audio stream and no pictures. A cover image
    /// does not count as pictures.
    ///
    /// Its preferred audio stream then gives the times of the source. So `video_stream_index`,
    /// `video_time_base`, `video_start_pts`, `video_duration_ticks`, `video_end_pts` and
    /// `approximate_duration_seconds` describe that stream. The codec is empty, the size is 0 x 0, and
    /// each other fact of the pictures is absent. The import wire has this field only when it is true.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub audio_only: bool,
    pub video_codec: String,
    pub video_profile: Option<String>,
    pub pixel_format: Option<String>,
    pub bit_depth: Option<u32>,
    pub width: u32,
    pub height: u32,
    pub video_stream_index: u32,
    pub video_time_base: Rational,
    pub video_start_pts: Option<Pts>,
    pub video_duration_ticks: Option<TickCount>,
    /// The approximate length of the video in seconds, counted from the first video frame, as
    /// `video_duration_ticks` counts it (ADR 002, ADR 046). It is the stream duration when
    /// ffprobe gives one. Otherwise it is `format.duration` less the lead of the video start
    /// over the container start. Matroska and FLV have their own rules, because their
    /// `format.duration` can be the end timestamp: see [`approximate_duration`] and
    /// [`correct_flv_probe`]. For UI layout and browser seeks only.
    pub approximate_duration_seconds: Option<f64>,
    pub avg_frame_rate: Option<Rational>,
    pub r_frame_rate: Option<Rational>,
    pub reported_frame_count: Option<FrameCount>,
    /// The shape of one stored pixel, from the stream's `sample_aspect_ratio` (`64:45` gives
    /// 64/45), or `None` when ffprobe reports none, `N/A`, `0:1` or a part that is not positive.
    /// `None` reads as square pixels.
    pub sample_aspect_ratio: Option<Rational>,
    /// The clockwise turn, 0, 90, 180 or 270 degrees, that a player applies to show the stored
    /// picture upright. See [`display_rotation`].
    pub rotation: u16,
    /// Whether the stream has a display matrix or a `rotate` tag. FFmpeg can then turn or mirror the
    /// pictures in front of a filter graph, also when [`Self::rotation`] is 0 for the angle. Only the
    /// export and the check of an MP4 ([`super::preview::mp4`]) read it, so it is not on the import wire.
    #[serde(skip)]
    pub has_display_matrix: bool,
    /// The exclusive end of the video: the PTS that follows the last presented frame, in
    /// `video_time_base` (ADR 052). Only the probe of an import reads it ([`probe_media`]), from
    /// the tags of an FLV ([`flv_video_end`]) or from the last packets of any other file
    /// ([`probe_video_end`]). `None` when that read failed. The re-probe of an export
    /// ([`probe_media_until_canceled`]) leaves it `None` for every file, FLV included, so no
    /// export code reads an end that only some files carry; the export takes the end from the
    /// project.
    ///
    /// For an audio source, it is the end of the last sample that the decoder gives
    /// ([`super::audio_source`]).
    pub video_end_pts: Option<Pts>,
    pub audio: Option<AudioProbe>,
    /// Every audio stream of the file, in the order of the file (ADR 070). `audio` is one of
    /// them, chosen by its own rule. A file with no audio has an empty list.
    ///
    /// The default lets a probe that was serialized without the list read back as one with no
    /// listed streams.
    #[serde(default)]
    pub audio_streams: Vec<ListedAudioStream>,
    /// The full probe of each audio stream of the file, in the order of the file (ADR 070), for
    /// an export that reads a stream that the user chose in place of the preferred one
    /// ([`Self::take_audio_stream`]), and for the check of an MP4 ([`super::preview::mp4`]). A
    /// stream whose index does not parse is not here, as it is not in [`Self::audio_streams`]. Only
    /// these two read it, so it is not on the import wire.
    #[serde(skip)]
    pub audio_stream_probes: Vec<AudioProbe>,
}

impl MediaProbe {
    /// Make the audio stream with the absolute index `index` the stream that every later step of
    /// an export reads, in place of the preferred one (ADR 070): [`Self::audio`] becomes the full
    /// probe of that stream. Returns that probe, or `None` and changes nothing when the file has no
    /// audio stream with that index.
    pub fn take_audio_stream(&mut self, index: u32) -> Option<&AudioProbe> {
        let chosen = self
            .audio_stream_probes
            .iter()
            .find(|stream| stream.index == index)?
            .clone();
        self.audio = Some(chosen);
        self.audio.as_ref()
    }

    /// The time in seconds behind which the file holds no audio of the stream of [`Self::audio`],
    /// or `None` when its audio can always go on (ADR 098).
    ///
    /// It is the end of the stream, or the one of the container for a stream without a length. The
    /// length of an FLV comes from its metadata, which can be wrong, so its audio can always go on.
    #[must_use]
    pub fn audio_end(&self) -> Option<Rational> {
        if self.format_names.iter().any(|name| name == "flv") {
            return None;
        }
        let audio = self.audio.as_ref()?;
        let of_stream = audio
            .start_time
            .zip(audio.duration)
            .and_then(|(start, length)| start.add(length));
        of_stream.or(self.format_end_time)
    }
}

/// The facts of one audio stream that the import lists (ADR 070), so the page can name a stream
/// other than the preferred one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListedAudioStream {
    /// The absolute stream index, as ffprobe reported it. FFmpeg maps the stream as `0:<index>`.
    pub index: u32,
    pub codec: Option<String>,
    /// The sample rate in hertz, or `None` when ffprobe reports none or `0`.
    pub sample_rate: Option<u32>,
    /// The channel count, or `None` when ffprobe reports none or `0`.
    pub channels: Option<u32>,
    /// True when the stream carries the `default` disposition.
    pub default: bool,
    /// The `language` tag, or `None` when the stream has none.
    pub language: Option<String>,
    /// The `title` tag, or `None` when the stream has none.
    pub title: Option<String>,
}

/// Basic facts about the preferred audio stream, when one exists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioProbe {
    /// The absolute stream index of this audio stream, as ffprobe reported it.
    ///
    /// The export filter graph must address this exact stream by its absolute index. A short
    /// specifier such as `[0:a]` does not invoke ffmpeg's "best stream" selection; filter
    /// graph label resolution walks the input's streams in order and binds the first one
    /// that matches. That is not always the stream `preferred_stream` picked below, which
    /// prefers the stream that carries the `default` disposition: the two rules disagree
    /// whenever the default audio stream is not the first audio stream. One test fixture in
    /// this file is exactly that case — `preferred_stream` returns stream 2, and `[0:a]`
    /// would bind stream 1 (ADR 014).
    pub index: u32,
    pub codec: Option<String>,
    /// The sample rate of this stream in hertz, or `None` when ffprobe reports none or `0`.
    ///
    /// ffprobe reports `0` for the audio of an MPEG-TS or MPEG-PS source whose first packet comes
    /// after its analysis. An export that writes audio then reads the rate from that packet
    /// ([`probe_audio_sample_rate_at`]).
    pub sample_rate: Option<u32>,
    pub channels: Option<u32>,
    /// The channel layout of this stream as ffprobe names it, such as `stereo` or `5.1(side)`, or
    /// `None` when ffprobe reports none or `unknown`.
    ///
    /// Only the export reads it. It is the layout of the source in the plan, unless the read of the
    /// frames finds another one in the marked parts ([`super::audio_formats::source_layout`]). It
    /// is not on the import wire.
    #[serde(skip)]
    pub channel_layout: Option<String>,
    /// The number of packets the container records for this stream, from `nb_frames`, or `None`
    /// when ffprobe reports none.
    ///
    /// An MP4 file records the samples of each track in its index, so its count is there before
    /// any packet is read. A Matroska file records none. Only [`Self::take_no_packet`] reads it.
    #[serde(skip)]
    pub reported_packets: Option<u64>,
    /// True when the stream holds no audio at all: the export's read of its first packet found
    /// none, and the container does not contradict that read ([`Self::take_no_packet`]).
    ///
    /// The probe never sets it. It analyzes only the start of the file, and it gives a stream
    /// without packets the start and the length of the container, so such a stream looks like
    /// audio that covers the whole file. The export then generates silence and reads no input for
    /// the audio, because an input whose audio never arrives makes FFmpeg keep the decoded video
    /// of the whole rest of the file in memory (ADR 014 measurement 26).
    #[serde(skip)]
    pub holds_no_packets: bool,
    /// The time base of this stream: the unit of the times of its packets, in seconds. `None` when
    /// ffprobe reports none.
    ///
    /// The pictures can have another one ([`MediaProbe::video_time_base`]), for example in an MP4.
    /// Only the refusal of a job with an FFmpeg before version 7.1 reads this field
    /// ([`super::export::front_graph::format_changes_in_inputs`], ADR 098). It is not on the import
    /// wire.
    #[serde(skip)]
    pub time_base: Option<Rational>,
    /// The time of the first sample of this stream, in seconds on the timeline of the container,
    /// or `None` when ffprobe reports none.
    ///
    /// This is `start_pts` times the stream's `time_base`, exact, and the decimal `start_time`
    /// only when one of those two is missing. It is the time `-copyts` gives the stream's first
    /// sample, which is the timeline of the segment boundaries. A source whose audio starts after
    /// its video, such as a recording that opened the microphone late, has a value above the
    /// video's start here.
    ///
    /// The export reads this to find the silence that its segments need in front of the first
    /// sample, but only when [`probe_audio_gaps`] failed or found no frame (ADR 096). With
    /// [`Self::duration`], it also tells whether the audio can go on behind the read of the frames
    /// ([`MediaProbe::audio_end`], ADR 098). Neither is an edit boundary (ADR 002), and neither is
    /// on the import wire: the interface does not read them.
    ///
    /// ffprobe can report the start of the container here when the audio starts more than about
    /// 5 s into a Matroska, MPEG-TS or MPEG-PS file. An export that writes audio therefore
    /// corrects this value, and [`Self::duration`] with it, from the first packet of the stream
    /// ([`Self::take_first_packet`]).
    #[serde(skip)]
    pub start_time: Option<Rational>,
    /// The length of this stream in seconds, or `None` when ffprobe reports none.
    ///
    /// This is `duration_ts` times the stream's `time_base`, exact; then the decimal `duration`;
    /// then [`Self::tagged_end`] less [`Self::start_time`], because the `matroska` demuxer reports
    /// no other length for a stream and its tag holds the end of the track. A source whose audio
    /// stops before its video, such as a phone recording, has a value below the video's length
    /// here.
    #[serde(skip)]
    pub duration: Option<Rational>,
    /// The end of this stream in seconds on the timeline of the container, from its `DURATION`
    /// tag, or `None` when the stream has no such tag or the tag does not parse.
    ///
    /// Only [`Self::take_first_packet`] reads this field directly. It is the end of the track
    /// that [`Self::duration`] subtracts the start from. It is kept so that a start that moves
    /// still has an end when ffprobe reported no end of the stream, or reported an end that does
    /// not lie after the first packet.
    #[serde(skip)]
    pub tagged_end: Option<Rational>,
}

impl AudioProbe {
    /// Correct [`Self::start_time`] with `first_packet`, the time of the first packet of this
    /// stream that [`probe_first_audio_packet`] read. Returns whether the start moved.
    ///
    /// The start moves only when the packet comes after the reported start, or when ffprobe
    /// reported no start. An earlier packet changes nothing: a source that ffprobe reads
    /// correctly has its first packet at the reported start, or before it by the priming of the
    /// encoder, which the reported start of a Matroska stream already skips.
    ///
    /// The first packet comes after the reported start only when the analysis of ffprobe read
    /// no packet of the stream. The start and the length that ffprobe then reports belong to the
    /// container: `libavformat` gives a stream that it has no time for the start and the
    /// duration of the container. That `duration_ts` is therefore not a length of the stream, and
    /// the length must not stay as it is.
    ///
    /// This keeps the end of the stream and moves its start. The end is the reported start plus
    /// the reported length, which is the end of the container when the values are the
    /// container's. Only when that end is unknown, or does not lie after `first_packet`, is the
    /// end [`Self::tagged_end`], and only when the tag lies after the packet. The reported end
    /// comes first because a muxer other than FFmpeg's can write the length of the track in the
    /// tag (ADR 036), and such a tag read as an end would end the audio early. When ffprobe
    /// reported a start, the end therefore never moves before the end that the export used
    /// without this correction. When it reported none, there was no end before, and the tag can
    /// give one. The length is the end less the new start, or `None` when no end lies after the
    /// packet.
    pub fn take_first_packet(&mut self, first_packet: Rational) -> bool {
        if self.start_time.is_some_and(|start| first_packet <= start) {
            return false;
        }
        let reported_end = self
            .start_time
            .zip(self.duration)
            .and_then(|(start, length)| start.add(length));
        let end = reported_end
            .into_iter()
            .chain(self.tagged_end)
            .find(|end| *end > first_packet);
        self.start_time = Some(first_packet);
        self.duration = end
            .and_then(|end| end.sub(first_packet))
            .filter(|length| length.num() > 0);
        true
    }

    /// Record that [`probe_first_audio_packet`] read this stream and found no packet. Returns
    /// whether [`Self::holds_no_packets`] is now set.
    ///
    /// That read reports no packet only when ffprobe wrote no error, but a read error that no
    /// demuxer reports still ends the read as the end of the file does. The container can show
    /// that the read ended early, and then the mark is not set:
    ///
    /// - [`Self::reported_packets`] counts at least one packet, as the index of an MP4 file does.
    /// - [`Self::tagged_end`] lies after zero. The `matroska` muxer of FFmpeg writes the end of
    ///   the track there, `00:00:00.000000000` for a track without packets (ADR 014 measurement
    ///   26). A muxer that writes the length of the track in the same tag gives a time after zero
    ///   for audio too.
    ///
    /// Only the `DURATION` tag counts. Older versions of mkvmerge write their statistics as
    /// `DURATION-eng` and `NUMBER_OF_FRAMES-eng`, and this check does not read them, so for such a
    /// file only the stderr of the read guards a stream with audio.
    ///
    /// Without the mark the stream keeps what the probe reported, as after a read that failed.
    pub fn take_no_packet(&mut self) -> bool {
        let counted = self.reported_packets.is_some_and(|count| count > 0);
        let tagged = self.tagged_end.is_some_and(|end| end.num() > 0);
        self.holds_no_packets = !counted && !tagged;
        self.holds_no_packets
    }
}

/// A failure to invoke ffprobe or normalize its output.
#[derive(Debug)]
pub enum ProbeError {
    Spawn {
        source: io::Error,
    },
    ProcessFailed {
        code: Option<i32>,
        stderr: Vec<u8>,
    },
    Parse {
        source: ProbeParseError,
        stderr: Vec<u8>,
    },
    /// `ffprobe` was still running at the deadline and was killed. See [`PROBE_TIMEOUT`] for
    /// why the probe is bounded at all.
    TimedOut {
        timeout: Duration,
        stderr: Vec<u8>,
    },
    /// The caller's cancel flag was set while `ffprobe` ran, and the run killed it.
    ///
    /// Only [`probe_output_audio`], [`probe_first_audio_packet`], [`probe_audio_sample_rate_at`]
    /// and [`probe_audio_gaps`] take a cancel flag: they run while an export holds the
    /// export slot, where a user's Stop and an application quit (ADR 017) must not wait out
    /// [`PROBE_TIMEOUT`]. [`probe_media`] never reports this.
    Canceled,
}

/// A deterministic JSON parsing or normalization failure.
#[derive(Debug)]
pub enum ProbeParseError {
    Json(serde_json::Error),
    Invalid(ProbeDataError),
}

/// Invalid or incomplete ffprobe data required for source identification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeDataError {
    /// The file has no pictures. It is no audio source either (ADR 109), because it has no audio stream or
    /// because it is an FLV.
    MissingVideo,
    MissingField {
        field: &'static str,
    },
    InvalidInteger {
        field: &'static str,
        value: String,
    },
    InvalidTimeBase {
        value: String,
    },
    InvalidDimensions {
        width: i128,
        height: i128,
    },
    /// The answer of [`probe_audio_gaps`] cannot be read, for the reason `detail` names.
    InvalidFrames {
        detail: &'static str,
    },
}

impl fmt::Display for ProbeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Spawn { source } => write!(formatter, "could not start ffprobe: {source}"),
            Self::ProcessFailed { code, .. } => {
                write!(
                    formatter,
                    "ffprobe exited unsuccessfully with status {code:?}"
                )
            }
            Self::Parse { source, .. } => write!(formatter, "ffprobe output is invalid: {source}"),
            Self::TimedOut { timeout, .. } => {
                write!(formatter, "ffprobe did not finish within {timeout:?}")
            }
            Self::Canceled => write!(formatter, "ffprobe was stopped by a cancel request"),
        }
    }
}

impl Error for ProbeError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Spawn { source } => Some(source),
            Self::Parse { source, .. } => Some(source),
            Self::ProcessFailed { .. } | Self::TimedOut { .. } | Self::Canceled => None,
        }
    }
}

impl fmt::Display for ProbeParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(error) => write!(formatter, "malformed JSON: {error}"),
            Self::Invalid(error) => error.fmt(formatter),
        }
    }
}

impl Error for ProbeParseError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Json(error) => Some(error),
            Self::Invalid(_) => None,
        }
    }
}

impl fmt::Display for ProbeDataError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingVideo => write!(formatter, "no video stream was reported"),
            Self::MissingField { field } => write!(formatter, "required field {field} is missing"),
            Self::InvalidInteger { field, value } => {
                write!(formatter, "{field} is not a valid integer: {value}")
            }
            Self::InvalidTimeBase { value } => {
                write!(formatter, "video time_base is not positive: {value}")
            }
            Self::InvalidDimensions { width, height } => {
                write!(formatter, "video dimensions are invalid: {width}x{height}")
            }
            Self::InvalidFrames { detail } => {
                write!(formatter, "the frames of the read are invalid: {detail}")
            }
        }
    }
}

impl Error for ProbeDataError {}

impl From<serde_json::Error> for ProbeParseError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

impl From<ProbeDataError> for ProbeParseError {
    fn from(error: ProbeDataError) -> Self {
        Self::Invalid(error)
    }
}

/// Run the resolved ffprobe executable and normalize its JSON output, within
/// [`PROBE_TIMEOUT`], and read the end of the source. The import uses this form.
///
/// The end of an FLV whose tags the reader can read comes from its tags already
/// ([`correct_flv_probe`]). Any other video, and an FLV that the tags gave no end, takes it from a
/// second run that reads the last packets of the video ([`probe_video_end`]). A failure of that
/// run leaves the end `None` and does not fail the import, as a failed read of an audio start
/// does not fail an export (ADR 014).
///
/// An audio source takes its start, its end and its length from reads of its own
/// ([`audio_source::take_times`], ADR 109). It needs all of them, so a failure there fails the import.
pub fn probe_media(ffprobe_path: &Path, media_path: &Path) -> Result<MediaProbe, ProbeError> {
    probe_media_up_to(ffprobe_path, media_path, u64::MAX)
}

/// [`probe_media`] of the revision whose size is `size`: the tags of an FLV give its end from
/// its first `size` bytes. A recorder that still writes the file adds bytes during the probe,
/// and the end of the video must not pass the end of the revision that the preview reads
/// (ADR 058). The import uses this form.
pub fn probe_media_up_to(
    ffprobe_path: &Path,
    media_path: &Path,
    size: u64,
) -> Result<MediaProbe, ProbeError> {
    let (mut probe, extent) =
        probe_media_and_flv_extent(ffprobe_path, media_path, PROBE_TIMEOUT, None, size)?;
    if probe.audio_only {
        audio_source::take_times(ffprobe_path, media_path, &mut probe)?;
        return Ok(probe);
    }
    probe.video_end_pts = extent
        .and_then(|extent| extent.last_video_pts)
        .and_then(|last_ms| flv_video_end(&probe, last_ms))
        .or_else(|| probe_video_end(ffprobe_path, media_path, &probe));
    Ok(probe)
}

/// [`probe_media`] under a cancel flag: a set flag kills ffprobe at its next poll and returns
/// [`ProbeError::Canceled`].
///
/// The re-probe of an export uses this form. The export holds the single export slot while it
/// prepares, and a cancel must not wait for the whole deadline on a share that stopped
/// answering.
///
/// A file that replaced the source can be of the other kind (ADR 109), and the caller compares the kinds.
/// The start and the length of an audio source are those of ffprobe here, because an export reads neither.
pub fn probe_media_until_canceled(
    ffprobe_path: &Path,
    media_path: &Path,
    cancel: &AtomicBool,
) -> Result<MediaProbe, ProbeError> {
    probe_media_with(ffprobe_path, media_path, PROBE_TIMEOUT, Some(cancel))
}

/// [`probe_media`] with an explicit deadline.
///
/// The bound is a constant rather than a parameter of every caller because it is one policy
/// for the whole application, exactly as `capabilities::smoke::SMOKE_TIMEOUT` is; this form
/// exists so the deadline can be varied under test.
pub fn probe_media_within(
    ffprobe_path: &Path,
    media_path: &Path,
    timeout: Duration,
) -> Result<MediaProbe, ProbeError> {
    probe_media_with(ffprobe_path, media_path, timeout, None)
}

/// The body of [`probe_media_within`] and [`probe_media_until_canceled`]. These forms read no
/// end of the video, so `video_end_pts` is `None` for every file.
fn probe_media_with(
    ffprobe_path: &Path,
    media_path: &Path,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<MediaProbe, ProbeError> {
    probe_media_and_flv_extent(ffprobe_path, media_path, timeout, cancel, u64::MAX)
        .map(|(probe, _)| probe)
}

/// The first run of every probe of a source, with the extent that the tags of an FLV gave, when
/// the file is an FLV that the reader can read. The tags are read from the first `size` bytes.
fn probe_media_and_flv_extent(
    ffprobe_path: &Path,
    media_path: &Path,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
    size: u64,
) -> Result<(MediaProbe, Option<crate::flv::locate::Extent>), ProbeError> {
    let run = run_first_probe(ffprobe_path, media_path, timeout, cancel)?;
    let mut probe = finish_probe_run(run, timeout)?;
    // The tags give the length of an FLV better than ffprobe does.
    let extent = correct_flv_file(&mut probe, media_path, size);
    Ok((probe, extent))
}

/// [`probe_media_until_canceled`] for the copy of the audio of a source (ADR 112), a file with one or
/// more audio streams and no pictures.
///
/// An FLV with no video is no source (ADR 109), because the reader of an FLV finds each place at a video
/// keyframe. The copy of an FLV is such a file, and its job reads it from the start, so this takes it.
pub fn probe_audio_copy(
    ffprobe_path: &Path,
    copy_path: &Path,
    cancel: &AtomicBool,
) -> Result<MediaProbe, ProbeError> {
    let run = run_first_probe(ffprobe_path, copy_path, PROBE_TIMEOUT, Some(cancel))?;
    finish_probe_run_with(run, PROBE_TIMEOUT, |json| {
        let raw: RawProbe = serde_json::from_slice(json)?;
        normalize_with(raw, true).map_err(Into::into)
    })
}

/// The run of ffprobe that lists the container and the streams of the file at `media_path`.
fn run_first_probe(
    ffprobe_path: &Path,
    media_path: &Path,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<ProbeRun, ProbeError> {
    let arguments = [
        OsStr::new("-v"),
        OsStr::new("error"),
        OsStr::new("-of"),
        OsStr::new("json"),
        OsStr::new("-show_format"),
        OsStr::new("-show_streams"),
        OsStr::new("-i"),
        media_path.as_os_str(),
    ];
    run_probe_process(
        ffprobe_path,
        &arguments,
        timeout,
        PROBE_POLL_INTERVAL,
        cancel,
    )
    .map_err(|source| ProbeError::Spawn { source })
}

/// How one `ffprobe` run ended, and everything it wrote. `stdout` is what the reader of the stream
/// made of it: for most probes, the captured bytes.
#[derive(Debug)]
pub(super) struct ProbeRun<T = Vec<u8>> {
    pub(super) end: ProbeEnd,
    pub(super) stdout: T,
    pub(super) stderr: Vec<u8>,
}

/// How one `ffprobe` run ended.
#[derive(Debug, Clone, Copy)]
pub(super) enum ProbeEnd {
    /// The process ended on its own.
    Exited(ProbeExit),
    /// The process was still running at the deadline and was killed.
    TimedOut,
    /// The caller's cancel flag was set while the process ran, and it was killed.
    Canceled,
    /// The reader of stdout refused the answer, or panicked, while the process ran, and it was
    /// killed. What the reader returned holds the reason. After a panic it returned nothing.
    Refused,
}

/// The exit status of an `ffprobe` that ended on its own.
#[derive(Debug, Clone, Copy)]
pub(super) struct ProbeExit {
    code: Option<i32>,
    success: bool,
}

/// What ffprobe reports about the finished file of an export that writes no video.
///
/// [`MediaProbe`] describes a source. It refuses a file without a usable stream as
/// [`ProbeDataError::MissingVideo`]. This type holds only the three facts the
/// success check of `ffmpeg::export::verify` reads, and it requires nothing, so an output with
/// the wrong streams is reported by that check rather than as a parse failure here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputAudioProbe {
    /// The number of streams whose `codec_type` is `audio`.
    pub audio_streams: u32,
    /// The number of streams whose `codec_type` is `video`, an attached picture included.
    pub video_streams: u32,
    /// The duration of the file in seconds, exact, or `None` when ffprobe reports none.
    ///
    /// This is `format.duration`, and the duration of the one audio stream only when the format
    /// reports none. The format field is the one both audio containers fill: the `matroska`
    /// demuxer reports no stream duration for an `.mka`, and keeps the length in the segment
    /// header, which ffprobe shows as `format.duration`. In an `.m4a` the two agree.
    pub duration: Option<Rational>,
    /// The `start_time` of the one audio stream, in seconds, exact, or `None` when the file holds
    /// another number of audio streams or ffprobe reports none.
    ///
    /// An `.m4a` whose audio was copied starts its audio where the first packet lies after the In
    /// point, less the priming of AAC, and its `duration` counts from that start (ADR 048). The
    /// check of a copy adds the two.
    pub audio_start: Option<Rational>,
}

/// Run the resolved ffprobe executable on the finished file of an export that writes no video,
/// within [`PROBE_TIMEOUT`], and stop it when `cancel` is set.
///
/// The invocation, the runner and the deadline are those of [`probe_media`], so this probe
/// follows the same rules for its child process (`procutil`, ADR 018) and cannot hold the export
/// slot for longer than one probe of the source could.
///
/// `cancel` is the export's own flag. The runner reads it at every poll, so a Stop, or the
/// cancel that an application quit sends (ADR 017), kills ffprobe within one poll interval and
/// returns [`ProbeError::Canceled`]. The export then ends as canceled, and the guard of its
/// reservation deletes the temporary file. A source that stopped answering would otherwise hold
/// the export in the canceling state for up to [`PROBE_TIMEOUT`], far past the five seconds a
/// quit waits.
pub fn probe_output_audio(
    ffprobe_path: &Path,
    output_path: &Path,
    cancel: &AtomicBool,
) -> Result<OutputAudioProbe, ProbeError> {
    let arguments = [
        OsStr::new("-v"),
        OsStr::new("error"),
        OsStr::new("-of"),
        OsStr::new("json"),
        OsStr::new("-show_format"),
        OsStr::new("-show_streams"),
        OsStr::new("-i"),
        output_path.as_os_str(),
    ];
    let run = run_probe_process(
        ffprobe_path,
        &arguments,
        PROBE_TIMEOUT,
        PROBE_POLL_INTERVAL,
        Some(cancel),
    )
    .map_err(|source| ProbeError::Spawn { source })?;
    finish_probe_run_with(run, PROBE_TIMEOUT, parse_output_audio_json)
}

/// Read [`OutputAudioProbe`] from the JSON of `-show_format -show_streams`.
///
/// Only malformed JSON fails. A missing `streams` array counts no streams, and a duration that
/// is absent, `N/A`, or not a fixed-point decimal reads as `None`; the success check reports
/// both conditions with a code of its own.
pub fn parse_output_audio_json(json: &[u8]) -> Result<OutputAudioProbe, ProbeParseError> {
    let raw: RawOutputProbe = serde_json::from_slice(json)?;
    let count = |kind: &str| {
        let streams = raw
            .streams
            .iter()
            .filter(|stream| stream.codec_type.as_deref() == Some(kind))
            .count();
        u32::try_from(streams).unwrap_or(u32::MAX)
    };
    let audio_streams = count("audio");
    let video_streams = count("video");
    let only_audio = || {
        let mut audio = raw
            .streams
            .iter()
            .filter(|stream| stream.codec_type.as_deref() == Some("audio"));
        match (audio.next(), audio.next()) {
            (Some(stream), None) => Some(stream),
            _ => None,
        }
    };
    let duration = raw
        .format
        .as_ref()
        .and_then(|format| parse_decimal_seconds(format.duration.as_deref()))
        .or_else(|| {
            only_audio().and_then(|stream| parse_decimal_seconds(stream.duration.as_deref()))
        });
    let audio_start =
        only_audio().and_then(|stream| parse_decimal_seconds(stream.start_time.as_deref()));
    Ok(OutputAudioProbe {
        audio_streams,
        video_streams,
        duration,
        audio_start,
    })
}

#[derive(Deserialize)]
struct RawOutputProbe {
    #[serde(default)]
    streams: Vec<RawOutputStream>,
    format: Option<RawOutputFormat>,
}

#[derive(Deserialize)]
struct RawOutputStream {
    codec_type: Option<String>,
    duration: Option<String>,
    start_time: Option<String>,
}

#[derive(Deserialize)]
struct RawOutputFormat {
    duration: Option<String>,
}

/// Parse a duration that ffprobe writes with `%f`, exactly, or `None` for anything else.
///
/// This is [`parse_format_start_time`]'s rule, for a duration: fixed point through
/// `Rational::from_decimal_str`, never `f64` (ADR 002), and `N/A` or any other text as unknown.
fn parse_decimal_seconds(value: Option<&str>) -> Option<Rational> {
    let text = value
        .map(str::trim)
        .filter(|text| !text.is_empty() && *text != "N/A")?;
    Rational::from_decimal_str(text)
}

/// What [`probe_first_audio_packet`] reads about the first packet of one stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FirstAudioPacket {
    /// The `pts` of the packet times the `time_base` of the stream, exact, or `None` when the
    /// packet has no usable `pts` or the stream no positive time base.
    pub time: Option<Rational>,
    /// The byte position of the packet in the file, or `None` when ffprobe reports none.
    pub position: Option<u64>,
    /// The id of the stream in its container, such as the PID of an MPEG-TS stream, or `None`
    /// when the container gives its streams no id, as Matroska does.
    pub stream_id: Option<u32>,
}

/// Run the resolved ffprobe executable to read the first packet of the stream `stream_index` of
/// `media_path`, within [`PROBE_TIMEOUT`], and stop it when `cancel` is set.
///
/// [`probe_media`] analyzes about the first 5 s of a file. In a Matroska, MPEG-TS or MPEG-PS source
/// whose audio starts later than that, it reports the start of the container as the start of the
/// audio (ADR 014 measurements 22 and 25). After the same analysis, this run reads packets until
/// the first packet of the one stream, and decodes none of them, so it finds that start at any
/// distance.
/// [`AudioProbe::take_first_packet`] applies its time. Its position and the id of the stream let
/// [`probe_audio_sample_rate_at`] read a sample rate that the analysis missed.
///
/// The answer is `None` only when the stream holds no packet, as far as this read can tell; see
/// [`first_packet_answer`]. The runner, the deadline and the cancel rule are those of
/// [`probe_output_audio`] (`procutil`, ADR 018).
pub fn probe_first_audio_packet(
    ffprobe_path: &Path,
    media_path: &Path,
    stream_index: u32,
    cancel: &AtomicBool,
) -> Result<Option<FirstAudioPacket>, ProbeError> {
    let stream = stream_index.to_string();
    let arguments = [
        OsStr::new("-v"),
        OsStr::new("error"),
        OsStr::new("-select_streams"),
        OsStr::new(&stream),
        OsStr::new("-show_entries"),
        OsStr::new("packet=pts,pos:stream=id,time_base"),
        // Stop after one packet of the selected stream. The packets of the other streams in
        // front of it are read and dropped, not decoded.
        OsStr::new("-read_intervals"),
        OsStr::new("%+#1"),
        OsStr::new("-of"),
        OsStr::new("json"),
        OsStr::new("-i"),
        media_path.as_os_str(),
    ];
    let run = run_probe_process(
        ffprobe_path,
        &arguments,
        PROBE_TIMEOUT,
        PROBE_POLL_INTERVAL,
        Some(cancel),
    )
    .map_err(|source| ProbeError::Spawn { source })?;
    let stderr = run.stderr.clone();
    let packet = finish_probe_run_with(run, PROBE_TIMEOUT, parse_first_packet_json)?;
    first_packet_answer(packet, stderr)
}

/// Decide what an answer of [`probe_first_audio_packet`] that exited successfully says, given what
/// ffprobe wrote to stderr.
///
/// A packet is an answer whatever stderr holds. An answer without a packet is not always the end of
/// the stream: ffprobe ends its read of packets at a read error as it ends it at the end of the
/// file, and exits 0 either way. A Matroska file that ends early reports `File ended prematurely`
/// and lists no packet, although its track holds audio further on (ADR 014 measurement 26). So an
/// answer without a packet reads as `None`, a stream without packets, only when ffprobe wrote
/// nothing but white space to stderr. Otherwise it is a read that failed:
/// [`ProbeError::Parse`] with a missing `packets` field, and the stderr of the run.
fn first_packet_answer(
    packet: Option<FirstAudioPacket>,
    stderr: Vec<u8>,
) -> Result<Option<FirstAudioPacket>, ProbeError> {
    if packet.is_none() && !stderr.iter().all(u8::is_ascii_whitespace) {
        return Err(ProbeError::Parse {
            source: ProbeParseError::Invalid(ProbeDataError::MissingField { field: "packets" }),
            stderr,
        });
    }
    Ok(packet)
}

/// Read the answer of [`probe_first_audio_packet`].
///
/// Malformed JSON fails. An answer without a packet reads as `None` when it lists the selected
/// stream, and fails with a missing `streams` field when it does not: ffprobe then found no stream
/// at that index, which says nothing about the packets of the stream the caller means. A packet
/// without a usable `pts`, `pos` or stream `id`, and a missing or non-positive time base, leave
/// that field `None`: the caller then keeps what [`probe_media`] reported for it.
pub fn parse_first_packet_json(json: &[u8]) -> Result<Option<FirstAudioPacket>, ProbeParseError> {
    let raw: RawFirstPacket = serde_json::from_slice(json)?;
    let Some(packet) = raw.packets.first() else {
        if raw.streams.is_empty() {
            return Err(ProbeParseError::Invalid(ProbeDataError::MissingField {
                field: "streams",
            }));
        }
        return Ok(None);
    };
    let stream = raw.streams.first();
    let pts = parse_optional_i64_value(packet.pts.as_ref(), "packets.pts")
        .ok()
        .flatten();
    let time_base = stream
        .and_then(|stream| stream.time_base.as_deref())
        .and_then(Rational::from_ffprobe)
        .filter(|value| value.num() > 0);
    let position = parse_optional_i64_value(packet.pos.as_ref(), "packets.pos")
        .ok()
        .flatten()
        .and_then(|position| u64::try_from(position).ok());
    Ok(Some(FirstAudioPacket {
        time: pts
            .zip(time_base)
            .and_then(|(pts, time_base)| pts_seconds(Pts::new(pts), time_base)),
        position,
        stream_id: stream.and_then(|stream| parse_stream_id(stream.id.as_deref())),
    }))
}

/// Parse a stream `id` as ffprobe writes it, `0x` and hexadecimal digits, or decimal digits.
fn parse_stream_id(value: Option<&str>) -> Option<u32> {
    let text = value?.trim();
    match text.strip_prefix("0x") {
        Some(hex) if !hex.is_empty() && hex.bytes().all(|byte| byte.is_ascii_hexdigit()) => {
            u32::from_str_radix(hex, 16).ok()
        }
        Some(_) => None,
        None if !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()) => {
            text.parse().ok()
        }
        None => None,
    }
}

#[derive(Deserialize)]
struct RawFirstPacket {
    #[serde(default)]
    packets: Vec<RawPacket>,
    #[serde(default)]
    streams: Vec<RawPacketStream>,
}

#[derive(Deserialize)]
struct RawPacket {
    pts: Option<Value>,
    pos: Option<Value>,
}

#[derive(Deserialize)]
struct RawPacketStream {
    id: Option<String>,
    time_base: Option<String>,
}

/// How far in front of the approximate end of the video [`probe_video_end`] starts its read, in
/// seconds.
///
/// The approximate duration is a float of the container's or the stream's own account, and ffprobe
/// seeks to the keyframe at or before the start of the interval. 10 s covers an approximate
/// duration that is a few seconds long, and the frames that a decoder reorders past the last
/// keyframe, and it costs a few hundred packets of JSON.
const VIDEO_TAIL_MARGIN_SECONDS: i64 = 10;

/// The length of the interval that one run of [`probe_video_end`] reads, in seconds: more than 31
/// years, so the run always comes to the end of the file.
///
/// An interval that names no end, such as `12.5%`, asks for the same packets. But an ffprobe
/// without the FFmpeg commit 53ea3dddae (2026-12-20) does not initialize the end that the interval
/// does not name, and it can take the value that is there for a real one. The run then stops too
/// early, with exit code 0 and nothing on stderr. In a measurement on 2026-12-22 with ffprobe 9.1
/// on Windows, 17 of 1000 runs with `0.000000%` listed no packet of an MP4 of 2 s. With this
/// length, each of 1000 runs listed them all.
///
/// ffprobe counts the length from the first packet of the video stream that the run reads. So the
/// length also fits a file whose timestamps start at a large value. An absolute end could come
/// before them.
const VIDEO_TAIL_LENGTH_SECONDS: i64 = 1_000_000_000;

/// The deadline of one run of [`probe_video_end`].
///
/// Shorter than [`PROBE_TIMEOUT`]: the import waits for this run after the first one, and it
/// reads a fact that the import does not need. A file whose read goes back far, as a very long
/// GOP or the second read from the start makes it, or a file on a slow share, gives up its end
/// rather than hold the import for another 30 s.
const VIDEO_TAIL_TIMEOUT: Duration = Duration::from_secs(10);

/// Run the resolved ffprobe executable to read the exclusive end of the video of `media_path`
/// (ADR 052), each run within [`VIDEO_TAIL_TIMEOUT`]. `probe` is the answer of the first run.
///
/// The first run reports no end that is exact: `duration_ts` is absent from Matroska, MPEG-TS
/// and FLV, and the durations are floats. This run reads the packets of the video stream from
/// [`VIDEO_TAIL_MARGIN_SECONDS`] before the approximate end, and decodes none of them;
/// [`parse_video_tail_json`] takes the end from them.
///
/// An answer without a keyframe is not the whole tail. An MP4 or a Matroska file that is asked
/// for a start past its end goes back to its last keyframe, but MPEG-TS and MPEG-PS resync on
/// the next packet: a TS of 29.9 s asked for 40 s listed one packet, not the one with the largest
/// `pts`, and a program stream listed packets whose `pts` was their `dts`. An approximate
/// duration more than 10 s long, as a duration from the bitrate gives it, starts the read there.
/// So such an answer reads the file again once, from the start of the video
/// ([`video_tail_restart`]), and an answer from there without a keyframe is no end.
///
/// `None` when the approximate duration is unknown, so the run has no place to start, and when
/// a run fails in any way: an end that cannot be read is an unknown end, not a failed import.
/// The import has no cancel, as the first run has none.
pub fn probe_video_end(ffprobe_path: &Path, media_path: &Path, probe: &MediaProbe) -> Option<Pts> {
    let video_start = video_start_seconds(probe);
    let first = video_tail_start(
        probe.format_start_time,
        video_start,
        probe.approximate_duration_seconds,
    )?;
    match read_video_tail(ffprobe_path, media_path, probe, first)? {
        VideoTail::Read(end) => end,
        VideoTail::WithoutKeyframe => {
            let restart = video_tail_restart(probe.format_start_time, video_start)?;
            if restart >= first {
                return None;
            }
            match read_video_tail(ffprobe_path, media_path, probe, restart)? {
                VideoTail::Read(end) => end,
                VideoTail::WithoutKeyframe => None,
            }
        }
    }
}

/// One run of [`probe_video_end`] from `start` seconds. `None` when the run fails.
fn read_video_tail(
    ffprobe_path: &Path,
    media_path: &Path,
    probe: &MediaProbe,
    start: Rational,
) -> Option<VideoTail> {
    let interval = video_tail_interval(start)?;
    let stream = probe.video_stream_index.to_string();
    let arguments = [
        OsStr::new("-v"),
        OsStr::new("error"),
        OsStr::new("-select_streams"),
        OsStr::new(&stream),
        OsStr::new("-show_entries"),
        OsStr::new("packet=pts,duration,flags"),
        // From the keyframe at or before `start` to the end of the file.
        OsStr::new("-read_intervals"),
        OsStr::new(&interval),
        OsStr::new("-of"),
        OsStr::new("json"),
        OsStr::new("-i"),
        media_path.as_os_str(),
    ];
    let run = run_probe_process(
        ffprobe_path,
        &arguments,
        VIDEO_TAIL_TIMEOUT,
        PROBE_POLL_INTERVAL,
        None,
    )
    .ok()?;
    finish_probe_run_with(run, VIDEO_TAIL_TIMEOUT, |json| {
        parse_video_tail_json(json, probe)
    })
    .ok()
}

/// The interval of [`read_video_tail`] for `-read_intervals`: from `start` seconds, with the length
/// [`VIDEO_TAIL_LENGTH_SECONDS`]. `None` when `start` cannot be written as a decimal.
pub(super) fn video_tail_interval(start: Rational) -> Option<String> {
    let start = format_seconds(start, 6)?;
    Some(format!("{start}%+{VIDEO_TAIL_LENGTH_SECONDS}"))
}

/// The exact time of the first video frame of `probe` in seconds, or `None` when the probe gives
/// no start or the time base cannot carry it.
fn video_start_seconds(probe: &MediaProbe) -> Option<Rational> {
    probe
        .video_start_pts
        .and_then(|pts| pts_seconds(pts, probe.video_time_base))
}

/// The start of the first read of [`probe_video_end`], in seconds on the timeline that
/// `-read_intervals` seeks on: the start of the file plus the whole seconds of the approximate
/// duration, less [`VIDEO_TAIL_MARGIN_SECONDS`], and not below 0.
///
/// The start of the file is the container start, else the exact start of the video, else 0. A
/// TS that starts at 1000 s and reports no container start would otherwise read from its first
/// packet. This is a seek target, not a timestamp of the edit, so the float of the approximate
/// duration may decide it: only its whole seconds enter, and the rest of the arithmetic is exact.
/// `None` when the approximate duration is unknown.
pub(super) fn video_tail_start(
    format_start_time: Option<Rational>,
    video_start: Option<Rational>,
    approximate_duration_seconds: Option<f64>,
) -> Option<Rational> {
    let duration =
        approximate_duration_seconds.filter(|value| value.is_finite() && *value >= 0.0)?;
    // `as` saturates a float that is too large, and the checked arithmetic below then refuses it.
    let whole_seconds = Rational::new(duration.floor() as i64, 1)?;
    let margin = Rational::new(VIDEO_TAIL_MARGIN_SECONDS, 1)?;
    let start = format_start_time
        .or(video_start)
        .unwrap_or(Rational::new(0, 1)?)
        .add(whole_seconds)?
        .sub(margin)?;
    non_negative(start)
}

/// The start of the second read of [`probe_video_end`]: the container start, else the exact
/// start of the video, else 0, and not below 0.
pub(super) fn video_tail_restart(
    format_start_time: Option<Rational>,
    video_start: Option<Rational>,
) -> Option<Rational> {
    non_negative(
        format_start_time
            .or(video_start)
            .unwrap_or(Rational::new(0, 1)?),
    )
}

fn non_negative(value: Rational) -> Option<Rational> {
    if value.num() < 0 {
        Rational::new(0, 1)
    } else {
        Some(value)
    }
}

/// What one answer of [`probe_video_end`] says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoTail {
    /// The answer holds a keyframe, so it holds every frame from that keyframe to the end of the
    /// file: the end, or `None` when the packets give none.
    Read(Option<Pts>),
    /// The answer holds no keyframe, so it may be only a part of the tail.
    WithoutKeyframe,
}

/// Read the answer of [`probe_video_end`] for the video that `probe` describes.
///
/// Malformed JSON fails. An answer without a packet flagged `K` is
/// [`VideoTail::WithoutKeyframe`]: the frame with the largest `pts` comes after the last keyframe
/// in decode order, so only a read that starts at a keyframe is sure to hold it. Otherwise the
/// end is [`video_end_from_packets`] of the packets that are presented, with the nominal frame
/// interval of `probe` as the duration of a packet that gives none.
///
/// A packet whose `flags` hold `D` is not presented, so it gives no end. ffprobe 9 prints such
/// flags as `_D_` and `KD_`. It flags them so in an MP4 whose edit list ends before the media
/// of its track: a track of 2 s at 30 fps whose edit was cut to 1.5 s listed every packet of
/// the last 0.5 s with its own `pts` and `duration` and the flag `D`, and the last presented
/// frame was the last packet without it. The pre-roll in front of an edit list that starts
/// after the first keyframe carries the same flag. A stream copy with `-t` writes no tail edit:
/// it ends the track at a packet, and every packet that it writes is presented.
///
/// A presented packet without a usable `pts` makes the end `None`. That packet is a frame whose
/// time the read does not know, and it can be the last one: an MPEG-2 program stream with
/// B-frames listed its last two packets in decode order with `pts` `N/A`, and the largest `pts`
/// of the others ended two frames early. Such files list `N/A` throughout, so an MPEG-PS source
/// and an AVI with B-frames always get no end, and their clips keep an approximate extent
/// (ADR 052).
pub fn parse_video_tail_json(
    json: &[u8],
    probe: &MediaProbe,
) -> Result<VideoTail, ProbeParseError> {
    let raw: RawVideoTail = serde_json::from_slice(json)?;
    let flagged = |packet: &RawTailPacket, flag: char| {
        packet
            .flags
            .as_deref()
            .is_some_and(|flags| flags.contains(flag))
    };
    if !raw.packets.iter().any(|packet| flagged(packet, 'K')) {
        return Ok(VideoTail::WithoutKeyframe);
    }
    let packets: Option<Vec<TailPacket>> = raw
        .packets
        .iter()
        .filter(|packet| !flagged(packet, 'D'))
        .map(|packet| {
            let pts = parse_optional_i64_value(packet.pts.as_ref(), "packets.pts")
                .ok()
                .flatten()?;
            let duration = parse_optional_i64_value(packet.duration.as_ref(), "packets.duration")
                .ok()
                .flatten();
            Some(TailPacket { pts, duration })
        })
        .collect();
    let Some(packets) = packets else {
        return Ok(VideoTail::Read(None));
    };
    let interval = nominal_interval_ticks(
        probe.avg_frame_rate.or(probe.r_frame_rate),
        probe.video_time_base,
    )
    .map(ceil_to_ticks);
    Ok(VideoTail::Read(video_end_from_packets(
        &packets,
        interval,
        probe.video_start_pts,
    )))
}

/// One presented packet of the read of [`probe_video_end`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TailPacket {
    pub pts: i64,
    pub duration: Option<i64>,
}

/// The exclusive end of the video from its last packets (ADR 052): the largest `pts + duration`
/// over `packets`.
///
/// The packets come in decode order, so the packet with the largest `pts` is not the last one
/// when the stream reorders its frames. A packet without a duration or with a duration that is
/// not positive lasts `interval` ticks, the nominal frame interval rounded up to a whole tick;
/// when such a packet exists and there is no interval, the end is `None`. `None` as well when
/// `packets` is empty, when a sum overflows, and when the end is not after `start`, the PTS of
/// the first frame.
pub fn video_end_from_packets(
    packets: &[TailPacket],
    interval: Option<i64>,
    start: Option<Pts>,
) -> Option<Pts> {
    let end = packets
        .iter()
        .map(|packet| {
            let duration = packet
                .duration
                .filter(|duration| *duration > 0)
                .or(interval)?;
            packet.pts.checked_add(duration)
        })
        .collect::<Option<Vec<i64>>>()?
        .into_iter()
        .max()?;
    match start {
        Some(start) if end <= start.value() => None,
        _ => Some(Pts::new(end)),
    }
}

/// The nominal interval of one frame at `rate`, in ticks of `time_base`, exact: `1 / (rate *
/// time_base)`. `None` without a positive rate.
fn nominal_interval_ticks(rate: Option<Rational>, time_base: Rational) -> Option<Rational> {
    let rate = rate.filter(|rate| rate.num() > 0)?;
    rate.mul(time_base)?
        .recip()
        .filter(|interval| interval.num() > 0)
}

/// A number of ticks rounded up to a whole tick. A positive value, such as a frame interval,
/// gives at least 1.
fn ceil_to_ticks(value: Rational) -> i64 {
    // The denominator of a `Rational` is positive, so the Euclidean quotient is the floor, and
    // the floor of `i64::MAX` leaves no remainder to add.
    value.num().div_euclid(value.den()) + i64::from(value.num().rem_euclid(value.den()) != 0)
}

#[derive(Deserialize)]
struct RawVideoTail {
    #[serde(default)]
    packets: Vec<RawTailPacket>,
}

#[derive(Deserialize)]
struct RawTailPacket {
    pts: Option<Value>,
    duration: Option<Value>,
    flags: Option<String>,
}

/// Run the resolved ffprobe executable to read the sample rate of the stream with the id
/// `stream_id`, with the file read from the byte `position`, within [`PROBE_TIMEOUT`], and stop it
/// when `cancel` is set.
///
/// In an MPEG-TS or MPEG-PS source whose audio starts after the analysis of [`probe_media`], the
/// probe reads no packet of the audio stream and reports a sample rate of 0 (ADR 014 measurements
/// 22 and 25). Only the packets of the stream carry the rate. This run starts its own analysis at
/// the position of the first of them, which [`probe_first_audio_packet`] read, so it reads that
/// packet within its first 5 s however late the audio starts (measurement 25). The demuxer finds
/// the program tables again after the skip, but it can number the streams in another order, so
/// the stream is selected by its id and not by its index.
///
/// The answer is `None` when no stream with that id reports a positive rate. The runner, the
/// deadline and the cancel rule are those of [`probe_output_audio`] (`procutil`, ADR 018).
pub fn probe_audio_sample_rate_at(
    ffprobe_path: &Path,
    media_path: &Path,
    position: u64,
    stream_id: u32,
    cancel: &AtomicBool,
) -> Result<Option<u32>, ProbeError> {
    let position = position.to_string();
    let stream = format!("i:{stream_id}");
    let arguments = [
        OsStr::new("-v"),
        OsStr::new("error"),
        OsStr::new("-skip_initial_bytes"),
        OsStr::new(&position),
        OsStr::new("-select_streams"),
        OsStr::new(&stream),
        OsStr::new("-show_entries"),
        OsStr::new("stream=id,sample_rate"),
        OsStr::new("-of"),
        OsStr::new("json"),
        OsStr::new("-i"),
        media_path.as_os_str(),
    ];
    let run = run_probe_process(
        ffprobe_path,
        &arguments,
        PROBE_TIMEOUT,
        PROBE_POLL_INTERVAL,
        Some(cancel),
    )
    .map_err(|source| ProbeError::Spawn { source })?;
    finish_probe_run_with(run, PROBE_TIMEOUT, |json| {
        parse_sample_rate_json(json, stream_id)
    })
}

/// Read the answer of [`probe_audio_sample_rate_at`] for the stream with the id `stream_id`.
///
/// Only malformed JSON fails. No stream with that id, and a rate that is absent, `0`, or not an
/// integer that fits a `u32`, read as `None`.
pub fn parse_sample_rate_json(json: &[u8], stream_id: u32) -> Result<Option<u32>, ProbeParseError> {
    let raw: RawSampleRate = serde_json::from_slice(json)?;
    Ok(raw
        .streams
        .iter()
        .find(|stream| parse_stream_id(stream.id.as_deref()) == Some(stream_id))
        .and_then(|stream| {
            parse_optional_text_i64(stream.sample_rate.as_deref(), "streams.sample_rate")
                .ok()
                .flatten()
        })
        .and_then(|rate| u32::try_from(rate).ok())
        .filter(|rate| *rate > 0))
}

#[derive(Deserialize)]
struct RawSampleRate {
    #[serde(default)]
    streams: Vec<RawSampleRateStream>,
}

#[derive(Deserialize)]
struct RawSampleRateStream {
    id: Option<String>,
    sample_rate: Option<String>,
}

/// One stretch of the timeline in which [`probe_audio_gaps`] read no frame of an audio stream.
///
/// Inside a range of [`AudioGapRead::counted`], a gap is time in which the stream holds no frame.
/// Between two ranges, a gap can also hold time whose frames do not count. A segment lies inside
/// one range, so the part of a gap after its In point holds no frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioGap {
    /// The end of the last frame in front of the gap, in seconds on the timeline of the container,
    /// or `None` when the read found no frame in front of it.
    ///
    /// Only frames that reach into a range of [`AudioGapRead::counted`] count, so a frame that ends
    /// in front of the first range is not here. When the read of a range starts at the start of
    /// that range or behind it, a decoder can drop the first frame after the seek. So when this is
    /// `None`, the stream holds no frame between the start of the range of [`Self::to`] and
    /// [`Self::to`], give or take one frame.
    pub from: Option<Rational>,
    /// The start of the first frame behind the gap, in seconds on the timeline of the container.
    pub to: Rational,
}

/// The answer of [`probe_audio_gaps`]: the gaps, and what the decision on a copy of the audio
/// reads about the frames (ADR 048).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioFrames {
    /// The gaps longer than the `min_gap` of the read, in order of time, with the stretch in front
    /// of the first frame. Empty when the read found no frame.
    pub gaps: Vec<AudioGap>,
    /// The gaps longer than [`FINE_GAP_MILLISECONDS`], in the form of [`Self::gaps`].
    ///
    /// The `min_gap` of the export joins the frames on the two sides of a gap of up to 0.1 s,
    /// because the fill of a chain writes no silence for such a gap. A copy writes no silence at
    /// all, so it needs the shorter gaps too.
    pub fine_gaps: Vec<AudioGap>,
    /// The end of the last frame that counts, in seconds on the timeline of the container, or
    /// `None` when none does.
    ///
    /// The read goes on behind the last range of [`AudioGapRead::counted`], and a frame that starts
    /// at its end still counts. So where the stream covers that end, this lies at it or after it.
    /// The stretch after the last frame is not a gap, so only this shows audio that ends inside a
    /// segment.
    pub end: Option<Rational>,
    /// The length of the longest frame that counts, in seconds, or `None` when none does: one
    /// packet of the stream, as the copy keeps it.
    pub longest_frame: Option<Rational>,
    /// The formats of the audio, one list for each joined range of the read, in the order of time
    /// (ADR 098). Empty when nothing was read.
    ///
    /// These lists hold each frame that ffprobe reported. The other values count only the frames of
    /// [`AudioGapRead::counted`].
    pub formats: Vec<RangeFormats>,
}

/// The longest gap, in milliseconds, between two frames that [`AudioFrames::fine_gaps`] joins.
///
/// Matroska and FLV store their timestamps in milliseconds. A frame of 1024 samples at 48000 Hz
/// lasts 21.333 ms, so the next frame can start up to a millisecond after the end of the one in
/// front of it, with no audio missing between them.
pub const FINE_GAP_MILLISECONDS: i64 = 2;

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
    /// ([`super::audio_formats::has_open_end`]).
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
/// (ADR 014 measurement 28). [`probe_media`] reports only where the stream starts. This read
/// decodes the frames of the one stream inside the ranges and reads the timestamp and the number of
/// samples of each frame, as the fill sees them. It decodes no other stream. A read of the packets
/// alone is not enough: an MP4 file stores a gap as the length of the packet in front of it, and
/// the decoder gives that packet the samples of one frame.
///
/// The answer lists the gaps longer than `read.min_gap`, in order of time, the end of the last
/// frame, and the formats of each range ([`FrameFold`]). An empty `read.ranges` reads nothing. The
/// answer of ffprobe has a line for each frame. The read takes it line by line while it arrives and
/// keeps only the stretches between the gaps and the changes of the format, so the length of the
/// answer has no limit (ADR 096). What the read keeps has one ([`MOST_AUDIO_GAPS`]). The runner and
/// the cancel rule are those of [`probe_output_audio`] (`procutil`, ADR 018).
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
/// so one run after another could spend the [`PROBE_TIMEOUT`] of a small file on the starts alone.
/// So at most [`RANGE_READ_WORKERS`] runs work at the same time. After a failure or a cancel, no
/// new run starts, and the runs that work end at once. The first failure in the order of the ranges
/// is the answer.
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
/// start takes 300 ms, far inside [`PROBE_TIMEOUT`]. The count is chosen for the start of the
/// processes, not for the reads: on a network share, eight reads at a time can each be slower. The
/// ranges of two runs do not overlap, and a file in which each run would read from the start has
/// one range ([`AudioGapRead::ranges`]). So each run reads the head of the file and about its own
/// range.
pub(super) const RANGE_READ_WORKERS: usize = 8;

/// Join the answers of the runs of [`probe_audio_gaps`] in the order of the ranges.
///
/// A run without an answer never started, for a failure of another run or for a cancel. A run that
/// ended as canceled stopped for the same reasons, so it counts as such a run too. The first real
/// failure in the order of the ranges wins over both, so a run that stopped in front of a failure
/// does not hide that failure. Stopped runs with no failure mean a cancel.
fn join_range_answers(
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

/// [`finish_probe_run_with`] for a run whose reader folded the answer already. `timeout` is the
/// deadline of the whole read, of which one run can have less.
fn finish_frames_run(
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
/// ffprobe writes the values of a frame in its own order ([`FrameLine`]). The entries name no side
/// data, because ffprobe 5.0 and older refuse such a request (ADR 098).
fn audio_gap_arguments<'a>(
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

/// Sets its flag when the thread that holds it unwinds, so a run that panics stops the others as
/// a failure does.
///
/// The run of [`run_probe_process_with`] uses it for the reader of stdout too, so a panic there
/// ends the run as a refusal does.
struct FailOnPanic<'a>(&'a AtomicBool);

impl Drop for FailOnPanic<'_> {
    fn drop(&mut self) {
        if thread::panicking() {
            self.0.store(true, Ordering::SeqCst);
        }
    }
}

/// Run `run` on each of `jobs` with at most `workers` runs at the same time, and return the answers
/// in the order of `jobs`.
///
/// After an `Err`, a panic of a run or a set `cancel`, no new run starts, and each job that did not
/// start answers `None`. A run that works already ends as `run` decides: a probe run reads
/// `cancel` too. `run` also gets a flag that is set after an `Err` or a panic, and a probe run ends
/// at once then. A panic of a run reaches the caller when every worker has stopped.
pub(super) fn run_in_order<J: Sync, T: Send, E: Send>(
    jobs: &[J],
    workers: usize,
    cancel: &AtomicBool,
    run: impl Fn(&J, &AtomicBool) -> Result<T, E> + Sync,
) -> Vec<Option<Result<T, E>>> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let failed = AtomicBool::new(false);
    let answers: Vec<std::sync::Mutex<Option<Result<T, E>>>> =
        jobs.iter().map(|_| std::sync::Mutex::new(None)).collect();
    thread::scope(|scope| {
        for _ in 0..workers.clamp(1, jobs.len().max(1)) {
            scope.spawn(|| {
                let _guard = FailOnPanic(&failed);
                loop {
                    let index = next.fetch_add(1, Ordering::SeqCst);
                    let Some(job) = jobs.get(index) else {
                        break;
                    };
                    if failed.load(Ordering::SeqCst) || cancel.load(Ordering::SeqCst) {
                        break;
                    }
                    let answer = run(job, &failed);
                    if answer.is_err() {
                        failed.store(true, Ordering::SeqCst);
                    }
                    *answers[index]
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(answer);
                }
            });
        }
    });
    answers
        .into_iter()
        .map(|answer| {
            answer
                .into_inner()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        })
        .collect()
}

/// One audio frame that [`probe_slice_start`] decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodedAudioFrame {
    /// The presentation time in seconds, or `None` when the frame has none.
    pub pts: Option<Rational>,
    pub nb_samples: u32,
}

/// What [`probe_slice_start`] found at the start of an input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SliceStart {
    /// The width and the height of the first frame of the video stream, or `None` when the read
    /// decoded none.
    pub picture: Option<(u32, u32)>,
    /// The frames of the audio stream, in order.
    pub audio: Vec<DecodedAudioFrame>,
    /// The sample rate that ffprobe reports for the audio stream of this input, or `None` when it
    /// reports none.
    pub audio_rate: Option<u32>,
    /// True when ffprobe reported no error, also none of the audio. A frame decoded with the
    /// decoder configuration of another part of the file can make the decoder report errors, but it
    /// can also decode without one, as AAC with another sample rate does. So this value alone does
    /// not prove that the head has the right configurations.
    pub clean: bool,
}

/// Run the resolved ffprobe executable to decode the first `packets` packets of `input` within
/// `timeout`, and stop it when `cancel` is set. The answer holds the first frame of the stream
/// `video_stream`, and the frames and the sample rate of the stream `audio_stream`. With an audio
/// stream the count is of the packets of all streams. Without one, the count and the frames are of
/// the video stream alone. But ffprobe also decodes audio when it looks for the streams of the
/// input, so a damaged audio packet can still make [`SliceStart::clean`] false.
///
/// The export checks each FLV slice with it before it uses the slices (ADR 046): a slice that
/// starts after a change of the decoder configuration that no read has seen decodes with the
/// configurations of the head, which are older. `input` is the input as FFmpeg reads it, such as a
/// `concat:` input. One run reads both streams, so this check costs one process for each slice.
///
/// With `unaligned`, the width is the one that the stream shows, also when its parameter set crops the
/// pictures on the left. Without it, the width can then be larger than the one of the probe.
pub fn probe_slice_start(
    ffprobe_path: &Path,
    input: &OsStr,
    video_stream: u32,
    audio_stream: Option<u32>,
    packets: u32,
    unaligned: bool,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<SliceStart, ProbeError> {
    let interval = format!("%+#{packets}");
    let video = video_stream.to_string();
    let mut arguments = vec![OsStr::new("-v"), OsStr::new("error")];
    if unaligned {
        arguments.extend([OsStr::new("-flags"), OsStr::new("unaligned")]);
    }
    if audio_stream.is_none() {
        arguments.extend([OsStr::new("-select_streams"), OsStr::new(&video)]);
    }
    arguments.extend([
        OsStr::new("-show_entries"),
        OsStr::new(
            "frame=media_type,stream_index,best_effort_timestamp_time,nb_samples,width,height\
             :stream=index,codec_type,sample_rate",
        ),
        OsStr::new("-read_intervals"),
        OsStr::new(&interval),
        OsStr::new("-of"),
        OsStr::new("csv=p=0"),
        OsStr::new("-i"),
        input,
    ]);
    let run = run_probe_process(
        ffprobe_path,
        &arguments,
        timeout,
        PROBE_POLL_INTERVAL,
        Some(cancel),
    )
    .map_err(|source| ProbeError::Spawn { source })?;
    let clean = run.stderr.iter().all(u8::is_ascii_whitespace);
    finish_probe_run_with(run, timeout, |csv| {
        parse_slice_start(csv, video_stream, audio_stream, clean)
    })
}

/// Read the answer of [`probe_slice_start`]. FFprobe writes the fields of a frame in its own
/// order: the media type, the stream, the best time that it knows, and then the width and the height
/// of a video frame, or the samples of an audio frame. Behind the frames, it writes a line for each
/// stream: the index, the media type, and the sample rate of an audio stream.
fn parse_slice_start(
    csv: &[u8],
    video_stream: u32,
    audio_stream: Option<u32>,
    clean: bool,
) -> Result<SliceStart, ProbeParseError> {
    let text = std::str::from_utf8(csv).map_err(|_| invalid_frames("the answer is not UTF-8"))?;
    let mut picture = None;
    let mut audio = Vec::new();
    let mut audio_rate = None;
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let fields: Vec<&str> = line.split(',').map(str::trim).collect();
        let field = |index: usize| fields.get(index).copied().unwrap_or("");
        // Only the line of a stream starts with a number.
        if let Ok(stream) = field(0).parse::<u32>() {
            if Some(stream) == audio_stream {
                audio_rate = field(2).parse::<u32>().ok().filter(|rate| *rate > 0);
            }
            continue;
        }
        let Ok(stream) = field(1).parse::<u32>() else {
            return Err(invalid_frames("a frame has no stream index"));
        };
        match field(0) {
            "video" if stream == video_stream && picture.is_none() => {
                match (field(3).parse::<u32>(), field(4).parse::<u32>()) {
                    (Ok(width), Ok(height)) => picture = Some((width, height)),
                    _ => return Err(invalid_frames("a frame has no picture size")),
                }
            }
            "audio" if Some(stream) == audio_stream => {
                let pts = match field(2) {
                    "N/A" => None,
                    text => Some(
                        Rational::from_decimal_str(text)
                            .ok_or_else(|| invalid_frames("a time is not a decimal"))?,
                    ),
                };
                let nb_samples = field(3)
                    .parse::<u32>()
                    .map_err(|_| invalid_frames("an nb_samples is not a count"))?;
                audio.push(DecodedAudioFrame { pts, nb_samples });
            }
            _ => {}
        }
    }
    Ok(SliceStart {
        picture,
        audio,
        audio_rate,
        clean,
    })
}

/// Run the resolved ffprobe executable to ask whether the stream `audio_stream` of `input` is an
/// audio stream, within `timeout`, and stop it when `cancel` is set.
///
/// An FLV names no streams at its start. FFmpeg makes the audio stream from the configuration of
/// the audio or from the first audio tag that it reads. So a slice behind the end of an MP3 stream,
/// which has no configuration, has no audio stream, and a filter graph that names it fails (ADR
/// 098). ffprobe opens the input as FFmpeg does. It can decode frames when it looks for the
/// streams, so a damaged packet can give an error line here. That line does not count: the answer
/// needs only a run that ends well and that names the audio stream.
pub fn probe_has_audio_stream(
    ffprobe_path: &Path,
    input: &OsStr,
    audio_stream: u32,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<bool, ProbeError> {
    let arguments = [
        OsStr::new("-v"),
        OsStr::new("error"),
        OsStr::new("-show_entries"),
        OsStr::new("stream=index,codec_type"),
        OsStr::new("-of"),
        OsStr::new("csv=p=0"),
        OsStr::new("-i"),
        input,
    ];
    let run = run_probe_process(
        ffprobe_path,
        &arguments,
        timeout,
        PROBE_POLL_INTERVAL,
        Some(cancel),
    )
    .map_err(|source| ProbeError::Spawn { source })?;
    let wanted = format!("{audio_stream},audio");
    finish_probe_run_with(run, timeout, |csv| {
        let text = std::str::from_utf8(csv);
        let text = text.map_err(|_| invalid_frames("the answer is not UTF-8"))?;
        Ok(text.lines().any(|line| line.trim() == wanted))
    })
}

/// The ranges of [`joined_ranges`], each with the earliest slice of its ranges. That slice holds
/// all of them. The slice `i` of `flv` belongs to the range `i`. Without `flv`, no range has a
/// slice.
fn joined_slices<'a>(
    ranges: &[(Option<Rational>, Rational)],
    flv: Option<&'a FlvInput>,
) -> Vec<(Option<Rational>, Rational, Option<&'a InputSlice>)> {
    let ranges = ranges.iter().enumerate();
    join_ranges(ranges.map(|(index, &(start, end))| {
        let slice = flv.and_then(|flv| flv.slices.get(index));
        (start, end, slice)
    }))
}

/// `ranges` in order of time, where those that overlap or touch are one range. One run of ffprobe
/// reads each of them, and the check of the audio counts them (ADR 097).
///
/// A range without a start comes first, and it touches each range that starts at or before its end.
pub(super) fn joined_ranges(
    ranges: &[(Option<Rational>, Rational)],
) -> Vec<(Option<Rational>, Rational)> {
    join_ranges(ranges.iter().map(|&(start, end)| (start, end, ())))
        .into_iter()
        .map(|(start, end, ())| (start, end))
        .collect()
}

/// [`joined_ranges`] with a mark for each range. A joined range has the smallest mark of its ranges.
pub(super) fn join_ranges<Mark: Ord>(
    ranges: impl Iterator<Item = (Option<Rational>, Rational, Mark)>,
) -> Vec<(Option<Rational>, Rational, Mark)> {
    let mut sorted: Vec<(Option<Rational>, Rational, Mark)> = ranges.collect();
    // `None` sorts in front of each `Some`.
    sorted.sort_unstable();
    let mut joined: Vec<(Option<Rational>, Rational, Mark)> = Vec::with_capacity(sorted.len());
    for (start, end, mark) in sorted {
        match joined.last_mut() {
            Some(last) if start <= Some(last.1) => {
                last.1 = last.1.max(end);
                if mark < last.2 {
                    last.2 = mark;
                }
            }
            _ => joined.push((start, end, mark)),
        }
    }
    joined
}

/// `range` with the bounds that a request to ffprobe names, or `None` when one of them cannot be
/// written in microseconds.
///
/// The start moves 1 µs earlier and the end 1 µs later, and then each is rounded to a whole
/// microsecond. So each bound moves outward by at least 0.5 µs, and the rounding loses no part of
/// the range.
fn requested_range(
    (start, end): (Option<Rational>, Rational),
) -> Option<(Option<Rational>, Rational)> {
    let bound = |seconds, by| Rational::new(moved_microseconds(seconds, by)?, 1_000_000);
    let start = match start {
        Some(start) => Some(bound(start, -1)?),
        None => None,
    };
    Some((start, bound(end, 1)?))
}

/// `seconds` moved by `by` microseconds and then rounded to whole microseconds, or `None` when the
/// count does not fit. A half rounds away from zero, as in [`format_seconds`].
///
/// A sum of two [`Rational`]s can overflow although its rounded value fits, for example at a time
/// base of 1/1000000007. So this calculates in `i128`.
fn moved_microseconds(seconds: Rational, by: i128) -> Option<i64> {
    let den = i128::from(seconds.den());
    let moved = i128::from(seconds.num()) * 1_000_000 + by * den;
    let magnitude = (2 * moved.abs() + den) / (2 * den);
    i64::try_from(moved.signum() * magnitude).ok()
}

/// Spell `range` for `-read_intervals`, or `None` when [`requested_range`] has none.
///
/// A range without a start is the interval `%<end>`, which ffprobe reads from the start of its
/// input with no seek.
fn read_interval_argument(range: (Option<Rational>, Rational)) -> Option<String> {
    let (start, end) = requested_range(range)?;
    let start = match start {
        Some(start) => format_seconds(start, 6)?,
        None => String::new(),
    };
    Some(format!("{start}%{}", format_seconds(end, 6)?))
}

/// The ranges whose frames the gaps, the end and the longest frame count
/// ([`AudioGapRead::counted`]), in order of time.
///
/// A frame reaches into a range when its end lies behind the start of the range, and its start lies
/// at or in front of the end of the range. The bounds are those of [`requested_range`].
#[derive(Debug, Clone)]
struct CountedRanges(Vec<(Option<Rational>, Rational)>);

impl CountedRanges {
    /// `None` when [`requested_range`] has no bounds for a range.
    fn new(ranges: &[(Option<Rational>, Rational)]) -> Option<Self> {
        let joined = joined_ranges(ranges).into_iter();
        joined.map(requested_range).collect::<Option<_>>().map(Self)
    }

    /// Whether the frame from `start` to `end` reaches into one of the ranges.
    fn reached_by(&self, start: Rational, end: Rational) -> bool {
        // The first range that does not end in front of the frame. Each later one starts later.
        let first = self.0.partition_point(|(_, to)| *to < start);
        self.0
            .get(first)
            .is_some_and(|(from, _)| from.is_none_or(|from| from < end))
    }
}

/// Read the answer of one run of [`probe_audio_gaps`] from `reader`, line by line to its end, with
/// the rules of `fold`. Only the line that arrives is in memory.
///
/// Behind each line, `read_to` gets the end of the last frame that has a place, in seconds on the
/// timeline of the container. So it gets nothing before the first timestamp. It gets the end of
/// each frame of the run, also of one that [`CountedRanges`] does not count.
///
/// These fail: an answer that `reader` cannot read to its end, a line longer than
/// [`FRAME_LINE_LIMIT`], and what [`FrameFold`] refuses. The last line can have no line end.
fn read_frame_lines(
    reader: impl Read,
    mut fold: FrameFold,
    mut read_to: impl FnMut(Rational),
) -> Result<RangeFrames, ProbeParseError> {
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
            return fold.finish();
        }
        if line.len() > FRAME_LINE_LIMIT {
            return Err(invalid_frames("a line is too long"));
        }
        fold.add_line(&line)?;
        if let Some(end) = fold.end_in_front {
            read_to(end);
        }
    }
}

/// One line of the answer of [`probe_audio_gaps`]: one decoded frame.
///
/// ffprobe writes the values that [`audio_gap_arguments`] asks for in this order, whatever the
/// order of the request is: `pts_time`, `pkt_pos`, `sample_fmt`, `nb_samples`, `channels`, and
/// `channel_layout`. An example is `0.027000,2338,fltp,1536,6,5.1(side)`.
#[derive(Debug, PartialEq, Eq)]
struct FrameLine<'a> {
    /// `None` for `N/A`.
    start: Option<Rational>,
    /// False for `N/A`: ffprobe knows no byte position of the packet.
    has_position: bool,
    /// `None` for `N/A` and `unknown`.
    sample_format: Option<&'a str>,
    /// 0 for `N/A`.
    samples: u32,
    /// `None` for `N/A` and 0.
    channels: Option<u32>,
    /// `None` for `N/A` and `unknown`.
    layout: Option<Cow<'a, str>>,
}

impl<'a> FrameLine<'a> {
    /// Read `line`, which has no line end.
    ///
    /// The frame of a codec with side data, such as the downmix information of AC-3, can have empty
    /// fields behind the six. These fail: a line with fewer fields, such as one of ffprobe 4.4,
    /// which knows no `pts_time`, a line with another field that is not empty, and a field that is
    /// not of its kind.
    fn parse(line: &'a str) -> Result<Self, ProbeParseError> {
        let no_line = || invalid_frames("a line is not six fields");
        let mut fields = line.splitn(6, ',').map(str::trim);
        let mut field = || fields.next().ok_or_else(no_line);
        let start = match field()? {
            "N/A" => None,
            text => Some(
                Rational::from_decimal_str(text)
                    .ok_or_else(|| invalid_frames("a pts_time is not a decimal"))?,
            ),
        };
        let has_position = match field()? {
            "N/A" => false,
            text => text
                .parse::<u64>()
                .map(|_| true)
                .map_err(|_| invalid_frames("a pkt_pos is not a position"))?,
        };
        let sample_format = field()?;
        let samples = match field()? {
            "N/A" => 0,
            text => text
                .parse::<u32>()
                .map_err(|_| invalid_frames("an nb_samples is not a count"))?,
        };
        let channels = match field()? {
            "N/A" => None,
            text => text
                .parse::<u32>()
                .map(|count| (count > 0).then_some(count))
                .map_err(|_| invalid_frames("a count of channels is not a count"))?,
        };
        let (layout, rest) = first_csv_field(field()?).ok_or_else(no_line)?;
        if layout.is_empty() || rest.split(',').any(|field| !field.trim().is_empty()) {
            return Err(no_line());
        }
        let known = |name: &str| !matches!(name, "N/A" | "unknown");
        Ok(Self {
            start,
            has_position,
            sample_format: Some(sample_format).filter(|name| known(name)),
            samples,
            channels,
            layout: Some(layout).filter(|name| known(name)),
        })
    }
}

/// The first field of `text`, and what follows its comma. `None` when a quote has no end, or
/// something other than a comma follows the end.
///
/// `-of csv` writes a value with a comma or a quote between two quotes, and it writes each quote
/// inside twice. The name of a layout can be such a value, because a file can give a channel a name
/// of its own.
fn first_csv_field(text: &str) -> Option<(Cow<'_, str>, &str)> {
    let Some(quoted) = text.strip_prefix('"') else {
        let (field, rest) = text.split_once(',').unwrap_or((text, ""));
        return Some((Cow::Borrowed(field.trim()), rest));
    };
    let mut value = String::new();
    let mut left = quoted;
    loop {
        let (part, behind) = left.split_once('"')?;
        value.push_str(part);
        match behind.strip_prefix('"') {
            Some(more) => {
                value.push('"');
                left = more;
            }
            None if behind.is_empty() => return Some((Cow::Owned(value), "")),
            None => return Some((Cow::Owned(value), behind.strip_prefix(',')?)),
        }
    }
}

/// The fold over the answer of one run of [`probe_audio_gaps`]: one [`FrameLine`] for each decoded
/// frame, in the order of the read.
///
/// A frame lasts its samples at `sample_rate`. The length that the container gives the packet is
/// not read, because an MP4 file stores a gap as the length of the packet in front of it. A frame
/// without a timestamp starts where the frame in front of it ends, as FFmpeg times it. A frame in
/// front of the first timestamp of the answer ends where the next frame with a timestamp starts.
/// [`FrameStretches`] joins the frames that [`CountedRanges`] counts, and [`FormatFold`] takes all
/// frames.
///
/// These fail: a line that is not UTF-8, a line that [`FrameLine`] refuses, a `sample_rate` of 0, a
/// time that a [`Rational`] cannot hold, a list of the formats that is too long, times that do not
/// go on ([`times_do_not_go_on`]), and more than [`MOST_AUDIO_GAPS`] stretches of frames with a gap
/// or a step back in time between them, also when a later frame would join two of them. A frame
/// without a sample count lasts no time.
#[derive(Debug)]
struct FrameFold {
    sample_rate: u32,
    counted: CountedRanges,
    found: FrameStretches,
    formats: FormatFold,
    /// The end of the frame in front, which a frame without a timestamp starts at.
    end_in_front: Option<Rational>,
    /// The frames in front of the first timestamp: the samples of a frame, and how many frames with
    /// these samples follow each other.
    unplaced: Vec<(u32, u64)>,
    /// The length of these frames together.
    unplaced_length: Rational,
}

/// What one run of [`probe_audio_gaps`] found.
#[derive(Debug)]
struct RangeFrames {
    found: FrameStretches,
    formats: RangeFormats,
}

impl FrameFold {
    fn new(
        sample_rate: u32,
        min_gap: Rational,
        counted: CountedRanges,
        formats: FormatFold,
    ) -> Result<Self, ProbeParseError> {
        if sample_rate == 0 {
            return Err(invalid_frames("the sample rate is 0"));
        }
        Ok(Self {
            sample_rate,
            counted,
            found: FrameStretches::new(min_gap),
            formats,
            end_in_front: None,
            unplaced: Vec::new(),
            unplaced_length: zero_seconds(),
        })
    }

    /// Add the frame of `line`. An empty line adds nothing.
    fn add_line(&mut self, line: &[u8]) -> Result<(), ProbeParseError> {
        let line =
            std::str::from_utf8(line).map_err(|_| invalid_frames("the answer is not UTF-8"))?;
        let line = line.trim();
        if line.is_empty() {
            return Ok(());
        }
        let line = FrameLine::parse(line)?;
        if let (Some(start), None) = (line.start, self.end_in_front) {
            self.place_the_first_frames(start)?;
        }
        // Until the first timestamp, the times count from the first frame.
        let in_front = self.end_in_front.unwrap_or(self.unplaced_length);
        let start = line.start.unwrap_or(in_front);
        self.formats.add(&FormatFrame {
            start,
            time: match (line.start, line.has_position) {
                (Some(_), true) => FrameTime::Own,
                (Some(_), false) => FrameTime::Calculated,
                (None, _) => FrameTime::Absent,
            },
            samples: line.samples,
            sample_format: line.sample_format,
            channels: line.channels,
            layout: line.layout.as_deref(),
        })?;
        let end = self.end_of(start, line.samples)?;
        if line.start.is_none() && self.end_in_front.is_none() {
            self.unplaced_length = end;
            match self.unplaced.last_mut() {
                Some((samples, frames)) if *samples == line.samples => *frames += 1,
                _ => self.unplaced.push((line.samples, 1)),
            }
            if self.unplaced.len() > MOST_AUDIO_GAPS {
                return Err(times_do_not_go_on());
            }
            return Ok(());
        }
        self.end_in_front = Some(end);
        self.count(start, end)
    }

    /// Give the frames in front of the first timestamp their places: the last one ends at `end`.
    fn place_the_first_frames(&mut self, end: Rational) -> Result<(), ProbeParseError> {
        let mut start = end
            .sub(self.unplaced_length)
            .ok_or_else(time_out_of_range)?;
        self.formats.move_by(start)?;
        for (samples, frames) in std::mem::take(&mut self.unplaced) {
            for _ in 0..frames {
                let end = self.end_of(start, samples)?;
                self.count(start, end)?;
                start = end;
            }
        }
        Ok(())
    }

    /// The end of a frame with `samples` samples that starts at `start`.
    fn end_of(&self, start: Rational, samples: u32) -> Result<Rational, ProbeParseError> {
        Rational::new(i64::from(samples), i64::from(self.sample_rate))
            .and_then(|length| start.add(length))
            .ok_or_else(time_out_of_range)
    }

    /// Count the frame from `start` to `end` when it reaches into one of the ranges.
    fn count(&mut self, start: Rational, end: Rational) -> Result<(), ProbeParseError> {
        if !self.counted.reached_by(start, end) {
            return Ok(());
        }
        self.found.add(start, end).ok_or_else(time_out_of_range)?;
        if self.found.fine.stretches.len() > MOST_AUDIO_GAPS {
            return Err(too_many_gaps());
        }
        Ok(())
    }

    /// What the lines say about the frames.
    fn finish(self) -> Result<RangeFrames, ProbeParseError> {
        Ok(RangeFrames {
            found: self.found,
            // Frames without a timestamp and nothing behind them have no place.
            formats: match self.end_in_front {
                Some(_) => self.formats.finish()?,
                None => self.formats.finish_without_a_place(),
            },
        })
    }
}

/// What the runs of [`probe_audio_gaps`] found: the stretches that the frames cover, and the
/// longest frame.
///
/// Frames that overlap, or lie at most `min_gap` apart, join. The gaps are the stretches between
/// the joined frames, and the stretch in front of the first frame, which has no `from`. The fine
/// gaps are the same with frames joined across [`FINE_GAP_MILLISECONDS`] only. The end is the end
/// of the last joined stretch. Without a frame there is no gap, no end and no longest frame. All
/// of them count only the frames of [`CountedRanges`].
#[derive(Debug)]
struct FrameStretches {
    covered: CoveredStretches,
    fine: CoveredStretches,
    longest_frame: Option<Rational>,
}

impl FrameStretches {
    fn new(min_gap: Rational) -> Self {
        Self {
            covered: CoveredStretches::new(min_gap),
            fine: CoveredStretches::new(
                Rational::new(FINE_GAP_MILLISECONDS, 1000)
                    .expect("FINE_GAP_MILLISECONDS/1000 always reduces to a valid Rational"),
            ),
            longest_frame: None,
        }
    }

    /// Add the frame from `start` to `end`, or `None` when a time overflows.
    fn add(&mut self, start: Rational, end: Rational) -> Option<()> {
        self.longest_frame = self.longest_frame.max(Some(end.sub(start)?));
        self.covered.add(start, end)?;
        self.fine.add(start, end)
    }

    /// Add what another run found, or `None` when a time overflows. The runs can overlap, and
    /// their order does not change the answer.
    fn join(&mut self, other: Self) -> Option<()> {
        for (start, end) in other.covered.stretches {
            self.covered.add(start, end)?;
        }
        for (start, end) in other.fine.stretches {
            self.fine.add(start, end)?;
        }
        self.longest_frame = self.longest_frame.max(other.longest_frame);
        Some(())
    }

    /// The answer of the read, with the formats of each range. It fails when a time overflows, and
    /// when the runs together found more than [`MOST_AUDIO_GAPS`] gaps.
    fn into_frames(self, formats: Vec<RangeFormats>) -> Result<AudioFrames, ProbeParseError> {
        let (gaps, end) = self.covered.gaps_and_end().ok_or_else(time_out_of_range)?;
        let (fine_gaps, _) = self.fine.gaps_and_end().ok_or_else(time_out_of_range)?;
        if fine_gaps.len() > MOST_AUDIO_GAPS {
            return Err(too_many_gaps());
        }
        Ok(AudioFrames {
            gaps,
            fine_gaps,
            end,
            longest_frame: self.longest_frame,
            formats,
        })
    }
}

fn zero_seconds() -> Rational {
    Rational::new(0, 1).expect("0/1 always reduces to a valid Rational")
}

/// A [`ProbeParseError`] for an answer of [`probe_audio_gaps`] that cannot be read.
pub(super) fn invalid_frames(detail: &'static str) -> ProbeParseError {
    ProbeParseError::Invalid(ProbeDataError::InvalidFrames { detail })
}

/// [`invalid_frames`] for more than [`MOST_AUDIO_GAPS`] gaps.
fn too_many_gaps() -> ProbeParseError {
    invalid_frames("the audio has too many gaps")
}

/// [`invalid_frames`] for frames whose times do not go on: more than [`MOST_AUDIO_GAPS`] steps that
/// are too short together for a block of `audio_formats`, or as many entries for frames in front of
/// the first timestamp.
pub(super) fn times_do_not_go_on() -> ProbeParseError {
    invalid_frames("the times of the audio frames do not go on")
}

/// [`invalid_frames`] for a time that a [`Rational`] cannot hold.
pub(super) fn time_out_of_range() -> ProbeParseError {
    invalid_frames("a time is out of range")
}

/// The stretches of a timeline that frames cover, joined across gaps of at most `min_gap`.
#[derive(Debug)]
struct CoveredStretches {
    min_gap: Rational,
    stretches: Vec<(Rational, Rational)>,
}

impl CoveredStretches {
    fn new(min_gap: Rational) -> Self {
        Self {
            min_gap,
            stretches: Vec::new(),
        }
    }

    /// Add the frame from `start` to `end`, or `None` when the time overflows.
    ///
    /// The frames of one read come in order, so most of them join the last stretch here. The
    /// others are joined by [`Self::gaps_and_end`].
    fn add(&mut self, start: Rational, end: Rational) -> Option<()> {
        if let Some(last) = self.stretches.last_mut() {
            if start >= last.0 && start <= last.1.add(self.min_gap)? {
                last.1 = last.1.max(end);
                return Some(());
            }
        }
        self.stretches.push((start, end));
        Some(())
    }

    /// The gaps between the stretches, in order of time, and the end of the last stretch, or
    /// `None` when the time overflows.
    fn gaps_and_end(mut self) -> Option<(Vec<AudioGap>, Option<Rational>)> {
        self.stretches.sort_unstable();
        let mut joined: Vec<(Rational, Rational)> = Vec::with_capacity(self.stretches.len());
        for (start, end) in self.stretches {
            match joined.last_mut() {
                Some(last) if start <= last.1.add(self.min_gap)? => last.1 = last.1.max(end),
                _ => joined.push((start, end)),
            }
        }
        let mut from = None;
        let gaps = joined
            .into_iter()
            .map(|(start, end)| {
                let gap = AudioGap { from, to: start };
                from = Some(end);
                gap
            })
            .collect();
        // `from` now holds the end of the last stretch.
        Some((gaps, from))
    }
}

/// Turn one finished run into a probe or into the failure it reports.
///
/// Separate from [`probe_media_within`] so the four outcomes -- killed at the deadline, a
/// non-zero exit, unparsable output, and a good probe -- are each reachable from a test
/// without a real `ffprobe` and without waiting for a real deadline.
fn finish_probe_run(run: ProbeRun, timeout: Duration) -> Result<MediaProbe, ProbeError> {
    finish_probe_run_with(run, timeout, parse_probe_json)
}

/// [`finish_probe_run`] with the parse of the answer passed in, so the probe of a source and the
/// probe of an export output share one account of the ways a run can fail.
///
/// A canceled run is not parsed, as a run killed at the deadline is not: a killed probe
/// answered nothing.
fn finish_probe_run_with<T>(
    run: ProbeRun,
    timeout: Duration,
    parse: impl FnOnce(&[u8]) -> Result<T, ProbeParseError>,
) -> Result<T, ProbeError> {
    let stderr = answered(run.end, run.stderr, timeout)?;
    parse(&run.stdout).map_err(|source| ProbeError::Parse { source, stderr })
}

/// The stderr of a run that ended with an answer, or the failure that its end reports. A refused
/// answer is one too: what the reader returned holds the reason.
pub(super) fn answered(
    end: ProbeEnd,
    stderr: Vec<u8>,
    timeout: Duration,
) -> Result<Vec<u8>, ProbeError> {
    match end {
        ProbeEnd::Exited(ProbeExit { success: true, .. }) | ProbeEnd::Refused => Ok(stderr),
        ProbeEnd::Exited(ProbeExit { code, .. }) => Err(ProbeError::ProcessFailed { code, stderr }),
        ProbeEnd::TimedOut => Err(ProbeError::TimedOut { timeout, stderr }),
        ProbeEnd::Canceled => Err(ProbeError::Canceled),
    }
}

/// [`run_probe_process_with`] with a capture of stdout, which is how every probe reads its answer but
/// [`probe_audio_gaps`] and those of [`super::pictures`].
fn run_probe_process(
    program: &Path,
    args: &[&OsStr],
    timeout: Duration,
    poll: Duration,
    cancel: Option<&AtomicBool>,
) -> io::Result<ProbeRun> {
    let stops = cancel.as_slice();
    let run = run_probe_process_with(program, args, timeout, poll, stops, |stdout, _| {
        read_capped(stdout, STDOUT_CAPTURE_LIMIT)
    })?;
    Ok(ProbeRun {
        end: run.end,
        stdout: run.stdout.unwrap_or_default(),
        stderr: run.stderr,
    })
}

/// Run `program` with `args`, killing it if it has not finished by `timeout` after the call, read
/// its stdout with `read_stdout`, and capture its stderr.
///
/// The time counts from the call. So the start of the process is in it, and so is the wait for
/// other starts in [`procutil::spawn`]. With a count from the end of the start, a run of
/// [`probe_audio_gaps`] could go on after the deadline of its read. Nothing stops a start that hangs.
///
/// This is `capabilities::smoke::run_with_timeout` with a reader of stdout added. That runner
/// discards stdout, and a probe's whole answer arrives on stdout, so it cannot be called
/// here as it stands; the drain discipline it documents is reproduced exactly, and its
/// `read_capped` is shared rather than copied. The two runners should become one once that
/// one grows a stdout capture of its own.
///
/// Both pipes are drained on their own threads from the moment the child spawns. That is a
/// correctness requirement, not an optimization: a child that fills either pipe's operating
/// system buffer blocks in its own write and never exits, and an undrained pipe would then
/// produce a false timeout. Killing the child closes both of its ends: `kill_and_reap` runs on
/// each exit from the polling loop that did not already collect the child's status.
///
/// A program that the child started can hold the pipes open after the child ended. So the polling
/// loop also waits for the two threads, with the same deadline and the same flags. After a kill,
/// the run waits [`READERS_WAIT`] for them. A thread that still reads then ends on its own at the
/// end of its pipe, and the run has no output of it.
///
/// A drain thread that the system does not start ends the run before the polling loop, with
/// the error of the thread. The child is killed and reaped first, as `start_drain` states. A
/// stdout drain that already started is not joined then: it ends on its own at the end of the
/// closed pipe.
///
/// The flags `stops` are read at every poll, after the exit status and before the deadline. When
/// one of them is set, it ends the child as the deadline does, and the run reports
/// [`ProbeEnd::Canceled`]. A child that exited in the same poll, with its output read, still reports
/// its exit.
///
/// `read_stdout` runs on the drain thread of stdout and must read the pipe to its end, for the
/// reason above. It gets a flag too. When it sets that flag, or panics, the run ends the child in
/// the same way and reports [`ProbeEnd::Refused`]. The run has no `stdout` after a panic.
pub(super) fn run_probe_process_with<T: Send + 'static>(
    program: &Path,
    args: &[&OsStr],
    timeout: Duration,
    poll: Duration,
    stops: &[&AtomicBool],
    read_stdout: impl FnOnce(ChildStdout, &AtomicBool) -> T + Send + 'static,
) -> io::Result<ProbeRun<Option<T>>> {
    let deadline = Instant::now() + timeout;
    let mut child = procutil::spawn(
        command_without_console(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )?;

    let stdout = child
        .stdout
        .take()
        .expect("stdout was requested as piped above");
    let stderr = child
        .stderr
        .take()
        .expect("stderr was requested as piped above");
    // A drain thread that does not start kills and reaps the child before the error returns. A
    // stdout drain that already started then ends on its own at the end of the closed pipe.
    let refused = Arc::new(AtomicBool::new(false));
    let stdout_thread = start_drain(&mut child, "probe-stdout", {
        let refused = Arc::clone(&refused);
        move || {
            let _guard = FailOnPanic(&refused);
            read_stdout(stdout, &refused)
        }
    })?;
    let stderr_thread = start_drain(&mut child, "probe-stderr", move || {
        read_capped(stderr, STDERR_CAPTURE_LIMIT)
    })?;

    // The polling below returns its `Result` rather than using `?` in this function, so that
    // every path out of it -- the error paths included -- still ends the child before this function
    // returns. A failed `try_wait` that returned early would leave a live, unreaped `ffprobe`. On
    // Unix, dropping a `Child` neither kills nor reaps it, so nothing later would end it.
    let readers_ended = || stdout_thread.is_finished() && stderr_thread.is_finished();
    let polled = (|| -> io::Result<Result<ExitStatus, ProbeEnd>> {
        let mut exited = None;
        loop {
            if exited.is_none() {
                exited = child.try_wait()?;
            }
            if let Some(status) = exited.filter(|_| readers_ended()) {
                return Ok(Ok(status));
            }
            if stops.iter().any(|flag| flag.load(Ordering::SeqCst)) {
                return Ok(Err(ProbeEnd::Canceled));
            }
            if refused.load(Ordering::SeqCst) {
                return Ok(Err(ProbeEnd::Refused));
            }
            if Instant::now() >= deadline {
                return Ok(Err(ProbeEnd::TimedOut));
            }
            // The threads normally end some microseconds behind the child.
            thread::sleep(if exited.is_some() {
                poll.min(Duration::from_millis(1))
            } else {
                poll
            });
        }
    })();

    // Only the first arm surely has a child the polling already reaped. The deadline, the cancel, the
    // refusal and the failed-`try_wait` arms can leave a process that still runs, so each one ends it
    // here, before the wait for the threads below.
    let end = match polled {
        Ok(Ok(status)) => Ok(ProbeEnd::Exited(ProbeExit {
            code: status.code(),
            success: status.success(),
        })),
        Ok(Err(end)) => kill_and_reap(&mut child).map(|()| end),
        Err(error) => {
            // The polling failure is what this run reports, so the result of the kill has nowhere to
            // go.
            let _ = kill_and_reap(&mut child);
            Err(error)
        }
    };

    let waited = Instant::now();
    while !readers_ended() && waited.elapsed() < READERS_WAIT {
        thread::sleep(Duration::from_millis(1));
    }
    let stdout = finished(stdout_thread);
    let stderr = finished(stderr_thread).unwrap_or_default();

    Ok(ProbeRun {
        end: end?,
        stdout,
        stderr,
    })
}

/// How long a run waits for its two threads after it killed its child ([`run_probe_process_with`]).
const READERS_WAIT: Duration = Duration::from_secs(2);

/// What `thread` returned, or `None` when it panicked or still runs. It never waits.
fn finished<T>(thread: thread::JoinHandle<T>) -> Option<T> {
    thread.is_finished().then(|| thread.join().ok()).flatten()
}

/// Parse and normalize ffprobe JSON without invoking a process.
pub fn parse_probe_json(json: &[u8]) -> Result<MediaProbe, ProbeParseError> {
    let raw: RawProbe = serde_json::from_slice(json)?;
    normalize(raw).map_err(Into::into)
}

#[derive(Deserialize)]
struct RawProbe {
    #[serde(default)]
    streams: Vec<RawStream>,
    format: Option<RawFormat>,
}

#[derive(Deserialize)]
struct RawStream {
    index: Option<Value>,
    codec_type: Option<String>,
    codec_name: Option<String>,
    profile: Option<String>,
    pix_fmt: Option<String>,
    bits_per_raw_sample: Option<String>,
    bits_per_sample: Option<Value>,
    width: Option<Value>,
    height: Option<Value>,
    time_base: Option<String>,
    start_pts: Option<Value>,
    duration_ts: Option<Value>,
    duration: Option<String>,
    avg_frame_rate: Option<String>,
    r_frame_rate: Option<String>,
    nb_frames: Option<String>,
    sample_rate: Option<String>,
    channels: Option<Value>,
    channel_layout: Option<String>,
    start_time: Option<String>,
    sample_aspect_ratio: Option<String>,
    /// The side data of the stream. Only the display matrix is read ([`display_rotation`]). A
    /// `Value`, so an entry of a form this code does not know never fails the probe.
    side_data_list: Option<Value>,
    #[serde(default)]
    disposition: RawDisposition,
    #[serde(default)]
    tags: RawStreamTags,
}

#[derive(Default, Deserialize)]
struct RawStreamTags {
    /// The stream length the `matroska` muxer writes, as `HH:MM:SS.nnnnnnnnn`.
    #[serde(rename = "DURATION")]
    duration: Option<String>,
    /// The clockwise rotation that FFmpeg before version 5 reported for an MP4 with a display
    /// matrix, in degrees.
    rotate: Option<String>,
    /// The tags that the fields above do not take. Only `language` and `title` are kept.
    #[serde(flatten)]
    names: NameTags,
}

/// The `language` and `title` tags of a stream (ADR 070). ffprobe writes a tag in the letter case
/// of the container, so a Matroska track can carry `TITLE` or `LANGUAGE`. Both keys are read
/// without regard to letter case.
#[derive(Default)]
struct NameTags {
    language: CaseFreeTag,
    title: CaseFreeTag,
}

/// One tag that can occur in several letter cases.
#[derive(Default)]
struct CaseFreeTag {
    /// The text of the key in lower case.
    lower: Option<String>,
    /// The text of the first key in another case.
    other: Option<String>,
}

impl CaseFreeTag {
    /// Take the text of `key`, which is the name of this tag in some letter case. A text that is
    /// blank or not a string counts as no tag.
    fn offer(&mut self, key: &str, lower_name: &str, value: &Value) {
        let Some(text) = value
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty())
        else {
            return;
        };
        let slot = if key == lower_name {
            &mut self.lower
        } else {
            &mut self.other
        };
        slot.get_or_insert_with(|| text.to_owned());
    }

    /// The text of the key in lower case, else the text of the first key in another case.
    fn text(&self) -> Option<&str> {
        self.lower.as_deref().or(self.other.as_deref())
    }
}

impl<'de> Deserialize<'de> for NameTags {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Entries;

        impl<'de> serde::de::Visitor<'de> for Entries {
            type Value = NameTags;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("the tags of a stream")
            }

            // The entries arrive in the order of the answer, so "first" is the order of ffprobe.
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<NameTags, A::Error> {
                let mut tags = NameTags::default();
                while let Some((key, value)) = map.next_entry::<String, Value>()? {
                    if key.eq_ignore_ascii_case("language") {
                        tags.language.offer(&key, "language", &value);
                    } else if key.eq_ignore_ascii_case("title") {
                        tags.title.offer(&key, "title", &value);
                    }
                }
                Ok(tags)
            }
        }

        deserializer.deserialize_map(Entries)
    }
}

#[derive(Default, Deserialize)]
struct RawDisposition {
    #[serde(default)]
    default: i64,
    #[serde(default)]
    attached_pic: i64,
}

#[derive(Deserialize)]
struct RawFormat {
    format_name: Option<String>,
    format_long_name: Option<String>,
    duration: Option<String>,
    start_time: Option<String>,
}

fn normalize(raw: RawProbe) -> Result<MediaProbe, ProbeDataError> {
    normalize_with(raw, false)
}

/// [`normalize`]. `takes_flv_audio` also takes an FLV with no video, which only [`probe_audio_copy`] does.
fn normalize_with(raw: RawProbe, takes_flv_audio: bool) -> Result<MediaProbe, ProbeDataError> {
    let format = raw.format.as_ref();
    let format_names: Vec<String> = format
        .and_then(|value| value.format_name.as_deref())
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect();
    let has_format = |wanted: &str| format_names.iter().any(|name| name == wanted);

    let video = preferred_stream(&raw.streams, "video", |stream| {
        stream.disposition.attached_pic == 0
    });
    let audio = preferred_stream(&raw.streams, "audio", |_| true);
    // The stream that gives the times of the source: the video, or the preferred audio stream of a
    // file with no pictures (ADR 109). The reader of an FLV finds each place at a video keyframe (ADR
    // 046), so an FLV needs a video. An error names the fields of the video in each case.
    let times = video
        .or_else(|| audio.filter(|_| takes_flv_audio || !has_format("flv")))
        .ok_or(ProbeDataError::MissingVideo)?;
    required_text(
        format.and_then(|value| value.format_name.as_deref()),
        "format.format_name",
    )?;
    let mut pictures = video
        .map(normalize_pictures)
        .transpose()?
        .unwrap_or_default();
    if has_format("flv") {
        pictures.avg_frame_rate = flv_average_rate(pictures.avg_frame_rate, pictures.r_frame_rate);
    }

    let stream_index = required_json_integer(times.index.as_ref(), "streams.video.index")?;
    let video_stream_index =
        u32::try_from(stream_index).map_err(|_| ProbeDataError::InvalidInteger {
            field: "streams.video.index",
            value: stream_index.to_string(),
        })?;
    let time_base_text = required_text(times.time_base.as_deref(), "streams.video.time_base")?;
    let video_time_base = Rational::from_ffprobe(time_base_text)
        .filter(|value| value.num() > 0)
        .ok_or_else(|| ProbeDataError::InvalidTimeBase {
            value: time_base_text.to_owned(),
        })?;

    let video_start_pts =
        parse_optional_i64_value(times.start_pts.as_ref(), "streams.video.start_pts")?
            .map(Pts::new);
    let video_start = video_start_pts
        .and_then(|pts| pts_seconds(pts, video_time_base))
        .map(Rational::to_f64)
        .or_else(|| {
            times
                .start_time
                .as_deref()
                .and_then(|text| text.trim().parse::<f64>().ok())
                .filter(|value| value.is_finite())
        });
    let format_start_time =
        parse_format_start_time(format.and_then(|value| value.start_time.as_deref()));
    let format_end_time = parse_decimal_seconds(format.and_then(|value| value.duration.as_deref()))
        .and_then(|length| length.add(format_start_time.unwrap_or_else(zero_seconds)));
    let approximate_duration_seconds = approximate_duration(
        times.duration.as_deref(),
        format.and_then(|value| value.duration.as_deref()),
        video_start,
        format_start_time.map(Rational::to_f64),
        has_format("matroska") || has_format("flv"),
    );
    let video_duration_ticks =
        parse_optional_i64_value(times.duration_ts.as_ref(), "streams.video.duration_ts")?
            .and_then(TickCount::new);

    Ok(MediaProbe {
        format_names,
        format_long_name: format.and_then(|value| value.format_long_name.clone()),
        format_start_time,
        format_end_time,
        audio_only: video.is_none(),
        video_codec: pictures.codec,
        video_profile: pictures.profile,
        pixel_format: pictures.pixel_format,
        bit_depth: pictures.bit_depth,
        width: pictures.width,
        height: pictures.height,
        video_stream_index,
        video_time_base,
        video_start_pts,
        video_duration_ticks,
        approximate_duration_seconds,
        avg_frame_rate: pictures.avg_frame_rate,
        r_frame_rate: pictures.r_frame_rate,
        reported_frame_count: pictures.reported_frame_count,
        sample_aspect_ratio: pictures.sample_aspect_ratio,
        rotation: pictures.rotation,
        has_display_matrix: pictures.has_display_matrix,
        // The first run reads no packet at the end. `probe_media` and the FLV correction set it.
        video_end_pts: None,
        audio: audio.map(normalize_audio).transpose()?,
        audio_streams: list_audio_streams(&raw.streams),
        audio_stream_probes: probe_audio_streams(&raw.streams),
    })
}

/// What a video stream tells about its pictures. An audio source has the default values (ADR 109).
#[derive(Default)]
struct Pictures {
    codec: String,
    profile: Option<String>,
    pixel_format: Option<String>,
    bit_depth: Option<u32>,
    width: u32,
    height: u32,
    avg_frame_rate: Option<Rational>,
    r_frame_rate: Option<Rational>,
    reported_frame_count: Option<FrameCount>,
    sample_aspect_ratio: Option<Rational>,
    rotation: u16,
    has_display_matrix: bool,
}

fn normalize_pictures(video: &RawStream) -> Result<Pictures, ProbeDataError> {
    let codec = required_text(video.codec_name.as_deref(), "streams.video.codec_name")?.to_owned();
    let width = required_json_integer(video.width.as_ref(), "streams.video.width")?;
    let height = required_json_integer(video.height.as_ref(), "streams.video.height")?;
    if width <= 0 || height <= 0 || width > i128::from(u32::MAX) || height > i128::from(u32::MAX) {
        return Err(ProbeDataError::InvalidDimensions { width, height });
    }
    Ok(Pictures {
        codec,
        profile: video.profile.clone(),
        pixel_format: video.pix_fmt.clone(),
        bit_depth: parse_bit_depth(video)?,
        width: width as u32,
        height: height as u32,
        avg_frame_rate: optional_positive_rational(video.avg_frame_rate.as_deref()),
        r_frame_rate: optional_positive_rational(video.r_frame_rate.as_deref()),
        reported_frame_count: parse_optional_text_i64(
            video.nb_frames.as_deref(),
            "streams.video.nb_frames",
        )?
        .and_then(FrameCount::new),
        sample_aspect_ratio: parse_sample_aspect_ratio(video.sample_aspect_ratio.as_deref()),
        rotation: display_rotation(video),
        has_display_matrix: has_display_matrix(video),
    })
}

/// Every audio stream of `streams`, in their order (ADR 070).
///
/// Nothing here fails the probe. Before the list existed, the import read only the preferred
/// stream, and [`normalize_audio`] still checks that one. A field of another stream that does not
/// parse must not refuse a file that imported before, so it reads as unknown. A stream with no
/// valid index cannot be mapped, so the list leaves it out.
fn list_audio_streams(streams: &[RawStream]) -> Vec<ListedAudioStream> {
    let positive = |value: Option<i128>| {
        value
            .and_then(|value| u32::try_from(value).ok())
            .filter(|value| *value > 0)
    };
    streams
        .iter()
        .filter(|stream| stream.codec_type.as_deref() == Some("audio"))
        .filter_map(|stream| {
            let index = stream
                .index
                .as_ref()
                .and_then(|value| json_integer(value, "streams.audio.index").ok())
                .and_then(|value| u32::try_from(value).ok())?;
            Some(ListedAudioStream {
                index,
                codec: stream.codec_name.clone(),
                sample_rate: positive(
                    parse_optional_text_i64(
                        stream.sample_rate.as_deref(),
                        "streams.audio.sample_rate",
                    )
                    .ok()
                    .flatten()
                    .map(i128::from),
                ),
                channels: positive(
                    stream
                        .channels
                        .as_ref()
                        .and_then(|value| json_integer(value, "streams.audio.channels").ok()),
                ),
                default: stream.disposition.default != 0,
                language: stream.tags.names.language.text().map(str::to_owned),
                title: stream.tags.names.title.text().map(str::to_owned),
            })
        })
        .collect()
}

fn preferred_stream<'a, F>(
    streams: &'a [RawStream],
    kind: &str,
    eligible: F,
) -> Option<&'a RawStream>
where
    F: Fn(&RawStream) -> bool,
{
    let candidates = streams
        .iter()
        .filter(|stream| stream.codec_type.as_deref() == Some(kind) && eligible(stream));
    candidates
        .clone()
        .find(|stream| stream.disposition.default != 0)
        .or_else(|| candidates.into_iter().next())
}

fn normalize_audio(raw: &RawStream) -> Result<AudioProbe, ProbeDataError> {
    normalize_audio_with(raw, true)
}

/// The full probe of every audio stream of `streams` that has a valid index, in their order
/// ([`MediaProbe::audio_stream_probes`], ADR 070).
///
/// A sample rate or a channel count that does not parse reads as unknown, as in
/// [`list_audio_streams`], so the probe of a stream agrees with its entry in the list, and a
/// stream that is not preferred never fails the probe.
fn probe_audio_streams(streams: &[RawStream]) -> Vec<AudioProbe> {
    streams
        .iter()
        .filter(|stream| stream.codec_type.as_deref() == Some("audio"))
        .filter_map(|stream| normalize_audio_with(stream, false).ok())
        .collect()
}

/// The full probe of the audio stream `raw`. With `strict`, a sample rate or a channel count that
/// does not parse fails the probe. Without it, such a value reads as unknown. An index that does
/// not parse always fails.
fn normalize_audio_with(raw: &RawStream, strict: bool) -> Result<AudioProbe, ProbeDataError> {
    let stream_index = required_json_integer(raw.index.as_ref(), "streams.audio.index")?;
    let index = u32::try_from(stream_index).map_err(|_| ProbeDataError::InvalidInteger {
        field: "streams.audio.index",
        value: stream_index.to_string(),
    })?;
    let start_time = audio_start_time(raw);
    let tagged_end = parse_tag_duration(raw.tags.duration.as_deref());
    let sample_rate =
        parse_optional_text_i64(raw.sample_rate.as_deref(), "streams.audio.sample_rate");
    let channels = raw
        .channels
        .as_ref()
        .map(|value| json_integer(value, "streams.audio.channels"))
        .transpose();
    let (sample_rate, channels) = if strict {
        (sample_rate?, channels?)
    } else {
        (sample_rate.ok().flatten(), channels.ok().flatten())
    };
    Ok(AudioProbe {
        index,
        codec: raw.codec_name.clone(),
        sample_rate: sample_rate
            .and_then(|value| u32::try_from(value).ok())
            .filter(|value| *value > 0),
        channels: channels
            .and_then(|value| u32::try_from(value).ok())
            .filter(|value| *value > 0),
        channel_layout: raw
            .channel_layout
            .as_deref()
            .map(str::trim)
            .filter(|layout| !layout.is_empty() && *layout != "unknown")
            .map(str::to_owned),
        // A count that does not parse reads as unknown, as the extent below does: the import needs
        // the video stream only.
        reported_packets: parse_optional_text_i64(
            raw.nb_frames.as_deref(),
            "streams.audio.nb_frames",
        )
        .ok()
        .flatten()
        .and_then(|count| u64::try_from(count).ok()),
        holds_no_packets: false,
        time_base: audio_time_base(raw),
        start_time,
        duration: audio_duration(raw, start_time, tagged_end),
        tagged_end,
    })
}

/// The time base of an audio stream, or `None` when it is absent or not positive.
fn audio_time_base(raw: &RawStream) -> Option<Rational> {
    raw.time_base
        .as_deref()
        .and_then(Rational::from_ffprobe)
        .filter(|value| value.num() > 0)
}

/// [`AudioProbe::start_time`]: `start_pts` in the stream's time base, else the decimal
/// `start_time`.
///
/// A value that does not parse reads as unknown and never fails the probe. The import needs the
/// video stream only. The export uses the value in two places:
///
/// - The cut of a long silence at an In point takes the start of the audio from here only when the
///   read of the frames found none (`export::plan::long_gaps`).
/// - [`MediaProbe::audio_end`] adds the length of the stream to it, for each source.
///
/// It is no edit point, so a malformed audio field must not refuse a file that imported before.
fn audio_start_time(raw: &RawStream) -> Option<Rational> {
    let exact = parse_optional_i64_value(raw.start_pts.as_ref(), "streams.audio.start_pts")
        .ok()
        .flatten()
        .zip(audio_time_base(raw))
        .and_then(|(pts, time_base)| pts_seconds(Pts::new(pts), time_base));
    exact.or_else(|| parse_decimal_seconds(raw.start_time.as_deref()))
}

/// [`AudioProbe::duration`]: `duration_ts` in the stream's time base, else the decimal
/// `duration`, else `tagged_end`, the parsed `DURATION` tag, less `start`. A negative length reads
/// as unknown. As for [`audio_start_time`], nothing here fails the probe.
///
/// The tag is not a length. The `matroska` muxer of ffmpeg 9.0.2 writes it as the end of the
/// track on the container timeline: an audio track muxed to start at 0.3 s with 129.721 s of
/// audio carries `00:02:10.021000000`. Its length is therefore the tag less the start of the
/// stream, and a tag with no known start gives no length.
fn audio_duration(
    raw: &RawStream,
    start: Option<Rational>,
    tagged_end: Option<Rational>,
) -> Option<Rational> {
    let exact = parse_optional_i64_value(raw.duration_ts.as_ref(), "streams.audio.duration_ts")
        .ok()
        .flatten()
        .zip(audio_time_base(raw))
        .and_then(|(ticks, time_base)| pts_seconds(Pts::new(ticks), time_base));
    let tagged = || {
        tagged_end
            .zip(start)
            .and_then(|(end, start)| end.sub(start))
    };
    exact
        .or_else(|| parse_decimal_seconds(raw.duration.as_deref()))
        .or_else(tagged)
        .filter(|value| value.num() >= 0)
}

/// Parse a `DURATION` tag of the form `HH:MM:SS.nnnnnnnnn` exactly, or `None` for anything else.
fn parse_tag_duration(value: Option<&str>) -> Option<Rational> {
    let mut parts = value?.trim().split(':');
    let (hours, minutes, seconds) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some()
        || hours.is_empty()
        || minutes.is_empty()
        || !hours.bytes().all(|byte| byte.is_ascii_digit())
        || !minutes.bytes().all(|byte| byte.is_ascii_digit())
        || !seconds.starts_with(|first: char| first.is_ascii_digit())
    {
        return None;
    }
    let hours = Rational::new(hours.parse::<i64>().ok()?.checked_mul(3_600)?, 1)?;
    let minutes = Rational::new(minutes.parse::<i64>().ok()?.checked_mul(60)?, 1)?;
    let seconds = Rational::from_decimal_str(seconds)?;
    hours.add(minutes)?.add(seconds)
}

fn parse_bit_depth(video: &RawStream) -> Result<Option<u32>, ProbeDataError> {
    if let Some(value) = parse_optional_text_i64(
        video.bits_per_raw_sample.as_deref(),
        "streams.video.bits_per_raw_sample",
    )? {
        if let Ok(value) = u32::try_from(value) {
            if value > 0 {
                return Ok(Some(value));
            }
        }
    }
    if let Some(value) = video.bits_per_sample.as_ref() {
        let value = json_integer(value, "streams.video.bits_per_sample")?;
        if let Ok(value) = u32::try_from(value) {
            if value > 0 {
                return Ok(Some(value));
            }
        }
    }
    Ok(video.pix_fmt.as_deref().and_then(infer_pixel_bit_depth))
}

fn infer_pixel_bit_depth(pixel_format: &str) -> Option<u32> {
    let name = pixel_format.to_ascii_lowercase();
    if name.starts_with("p010") {
        return Some(10);
    }
    if name.starts_with("p012") {
        return Some(12);
    }
    if name.starts_with("p016") {
        return Some(16);
    }

    let planar_family = name.starts_with("yuv")
        || name.starts_with("yuva")
        || name.starts_with("gbr")
        || name.starts_with("gray");
    if planar_family {
        for (marker, depth) in [("p10", 10), ("p12", 12), ("p16", 16)] {
            if name.contains(marker) {
                return Some(depth);
            }
        }
        for (marker, depth) in [("gray10", 10), ("gray12", 12), ("gray16", 16)] {
            if name.starts_with(marker) {
                return Some(depth);
            }
        }
    }

    match name.as_str() {
        "rgb48le" | "rgb48be" | "bgr48le" | "bgr48be" | "rgba64le" | "rgba64be" | "bgra64le"
        | "bgra64be" => Some(16),
        "yuv420p" | "yuv422p" | "yuv444p" | "yuv410p" | "yuv411p" | "yuv440p" | "yuvj420p"
        | "yuvj422p" | "yuvj444p" | "gbrp" | "gray" | "gray8" | "nv12" | "nv21" | "yuyv422"
        | "uyvy422" | "rgb24" | "bgr24" | "rgba" | "bgra" | "argb" | "abgr" | "pal8" => Some(8),
        _ => None,
    }
}

fn required_text<'a>(
    value: Option<&'a str>,
    field: &'static str,
) -> Result<&'a str, ProbeDataError> {
    value
        .map(str::trim)
        .filter(|text| !text.is_empty() && *text != "N/A")
        .ok_or(ProbeDataError::MissingField { field })
}

fn required_json_integer(
    value: Option<&Value>,
    field: &'static str,
) -> Result<i128, ProbeDataError> {
    value
        .ok_or(ProbeDataError::MissingField { field })
        .and_then(|value| json_integer(value, field))
}

fn json_integer(value: &Value, field: &'static str) -> Result<i128, ProbeDataError> {
    match value {
        Value::Number(number) => number
            .as_i64()
            .map(i128::from)
            .or_else(|| number.as_u64().map(i128::from)),
        Value::String(text) => text.parse().ok(),
        _ => None,
    }
    .ok_or_else(|| ProbeDataError::InvalidInteger {
        field,
        value: value.to_string(),
    })
}

fn parse_optional_i64_value(
    value: Option<&Value>,
    field: &'static str,
) -> Result<Option<i64>, ProbeDataError> {
    let Some(value) = value else { return Ok(None) };
    if matches!(value, Value::String(text) if text.trim().is_empty() || text == "N/A") {
        return Ok(None);
    }
    let integer = json_integer(value, field)?;
    i64::try_from(integer)
        .map(Some)
        .map_err(|_| ProbeDataError::InvalidInteger {
            field,
            value: value.to_string(),
        })
}

fn parse_optional_text_i64(
    value: Option<&str>,
    field: &'static str,
) -> Result<Option<i64>, ProbeDataError> {
    let Some(text) = value
        .map(str::trim)
        .filter(|text| !text.is_empty() && *text != "N/A")
    else {
        return Ok(None);
    };
    text.parse()
        .map(Some)
        .map_err(|_| ProbeDataError::InvalidInteger {
            field,
            value: text.to_owned(),
        })
}

fn optional_positive_rational(value: Option<&str>) -> Option<Rational> {
    value
        .and_then(Rational::from_ffprobe)
        .filter(|value| value.num() > 0)
}

/// Parse a `sample_aspect_ratio` as ffprobe writes it, `64:45`. ffprobe writes `0:1` and `N/A`
/// for a stream that does not say, and both read as `None`, as any part that is not a positive
/// integer does.
pub(super) fn parse_sample_aspect_ratio(value: Option<&str>) -> Option<Rational> {
    let (numerator, denominator) = value?.trim().split_once(':')?;
    let numerator: i64 = numerator.trim().parse().ok()?;
    let denominator: i64 = denominator.trim().parse().ok()?;
    if numerator <= 0 || denominator <= 0 {
        return None;
    }
    Rational::new(numerator, denominator)
}

/// The clockwise turn that shows the picture of `video` upright: 0, 90, 180 or 270.
///
/// The display matrix comes first. ffprobe prints its `rotation` as the counter-clockwise angle
/// of `av_display_rotation_get`, so the clockwise turn is its negative: ffprobe 9 prints `-90`
/// for the matrix of a phone that recorded upright, a picture that turns 90 degrees clockwise,
/// and `90` for a file remuxed with `-display_rotation 90`. The legacy `rotate` tag is already
/// clockwise. An FFmpeg before version 5 printed it beside the matrix; FFmpeg 9 writes neither
/// for `-metadata:s:v rotate=90`, so only an ffprobe of another build is expected to report the
/// tag alone. An angle within 1 degree of a quarter turn takes that turn, any other angle reads
/// as 0 ([`quarter_turn`]), and a stream without either reads as 0.
fn display_rotation(video: &RawStream) -> u16 {
    let matrix = video
        .side_data_list
        .as_ref()
        .and_then(Value::as_array)
        .and_then(|entries| {
            entries.iter().find_map(|entry| {
                if entry.get("side_data_type").and_then(Value::as_str) != Some("Display Matrix") {
                    return None;
                }
                json_degrees(entry.get("rotation")?).map(|counter_clockwise| -counter_clockwise)
            })
        });
    let legacy = video
        .tags
        .rotate
        .as_deref()
        .and_then(|text| text.trim().parse::<f64>().ok())
        .filter(|degrees| degrees.is_finite());
    matrix.or(legacy).map(quarter_turn).unwrap_or(0)
}

/// Whether `video` has a display matrix, or the legacy `rotate` tag of one ([`display_rotation`]).
fn has_display_matrix(video: &RawStream) -> bool {
    let entries = video.side_data_list.as_ref().and_then(Value::as_array);
    let is_matrix = |entry: &Value| {
        entry.get("side_data_type").and_then(Value::as_str) == Some("Display Matrix")
    };
    video.tags.rotate.is_some() || entries.is_some_and(|entries| entries.iter().any(is_matrix))
}

/// An angle in degrees as a JSON number or numeric text, when it is finite.
fn json_degrees(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
    .filter(|degrees: &f64| degrees.is_finite())
}

/// The quarter turn in [0, 360) that a clockwise angle in degrees is exactly, or 0 when it is no
/// quarter turn.
///
/// ffprobe prints the rotation of a display matrix as a whole number, and FFmpeg's autorotation
/// transposes the picture only for an angle that is a quarter turn. Measured with ffmpeg 9.0.2 and
/// `-display_rotation`: 90 turns a 320x240 frame to 240x320, while 89.4, 90.6 and 91 keep 320x240
/// and rotate inside the frame. So any other angle reads as 0 here, and the canvas keeps its width
/// and height as the exported picture does. An angle between 90.5 and 91 still prints as 90; only
/// the raw matrix tells it apart, and the files of real cameras and phones use exact angles.
fn quarter_turn(clockwise: f64) -> u16 {
    if clockwise % 90.0 != 0.0 {
        return 0;
    }
    // A finite f64 divided by 90 and rounded fits an i64 after the remainder, which `as`
    // saturates in any case; `rem_euclid` brings a negative turn into 0..4.
    let quarters = ((clockwise / 90.0).round() % 4.0) as i64;
    (quarters.rem_euclid(4) * 90) as u16
}

/// Parse `format.start_time` exactly, treating anything but a fixed-point decimal as unknown.
///
/// ADR 014 measurement 8 needs this value for an exact seek computation, so it goes through
/// `Rational::from_decimal_str` rather than `f64` (ADR 002). An absent field, the literal
/// `"N/A"`, and any text that is not a base-10 integer or fixed-point decimal all become
/// `None` instead of failing the whole probe, because a missing video stream is the only
/// failure that should block importing the source. `None` is still not a safe value to see
/// here: the renderer falls back to treating the container as if it started at zero, and an
/// export can silently drop frames from the start of a segment when the real start time was
/// not zero.
///
/// `ffprobe -of json` formats this field with `%f`, so it is always fixed point today and
/// this parse never fails on real output. If the probe invocation ever adds `-unit` or
/// `-prefix`, ffprobe can switch to scientific notation, which is not fixed point; this
/// function would then return `None` for a real value, silently, and every seek that depends
/// on it would lose its container offset.
fn parse_format_start_time(value: Option<&str>) -> Option<Rational> {
    let text = value
        .map(str::trim)
        .filter(|text| !text.is_empty() && *text != "N/A")?;
    Rational::from_decimal_str(text)
}

/// The approximate length of the video, counted from its first frame (ADR 046).
///
/// The stream duration already counts from the first frame of the stream. `format.duration`
/// counts from the container start, so the lead of the video start over the container start
/// comes off it. FFmpeg's matroska and flv muxers write the end timestamp as the duration of a
/// file that starts away from 0 (ADR 046 measurements 5 and 16), so for these containers the
/// video start comes off whole. When that gives less than 0, the duration was a length after all,
/// as an MKV from another muxer or the `onMetaData` duration of an FLV gives it, and the lead
/// comes off instead. A length with a small start offset still reads short by that start, which
/// ADR 046 accepts.
fn approximate_duration(
    stream: Option<&str>,
    format: Option<&str>,
    video_start: Option<f64>,
    format_start: Option<f64>,
    end_timestamp: bool,
) -> Option<f64> {
    let parse = |text: &str| {
        text.trim()
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite() && *value >= 0.0)
    };
    if let Some(duration) = stream.and_then(parse) {
        return Some(duration);
    }
    let duration = format.and_then(parse)?;
    let valid = |value: f64| value.is_finite() && value >= 0.0;
    if end_timestamp {
        if let Some(length) = video_start
            .or(format_start)
            .map(|start| duration - start)
            .filter(|length| valid(*length))
        {
            return Some(length);
        }
    }
    let lead = video_start
        .zip(format_start)
        .map(|(video, format)| (video - format).max(0.0))
        .unwrap_or(0.0);
    Some(
        Some(duration - lead)
            .filter(|length| valid(*length))
            .unwrap_or(duration),
    )
}

/// The average rate of an FLV: `r_frame_rate` when the two rates lie within
/// [`FLV_RATE_TOLERANCE`] of each other (ADR 046). It needs only what ffprobe reports, so the probe
/// of the import and the probe of an export always agree.
fn flv_average_rate(average: Option<Rational>, real: Option<Rational>) -> Option<Rational> {
    match (average, real) {
        (Some(average), Some(real))
            if real.to_f64() > 0.0
                && ((average.to_f64() - real.to_f64()) / real.to_f64()).abs()
                    <= FLV_RATE_TOLERANCE =>
        {
            Some(real)
        }
        _ => average,
    }
}

/// The largest relative difference between `avg_frame_rate` and `r_frame_rate` that an FLV
/// treats as one constant rate. The millisecond timestamps of FLV make ffprobe report averages
/// such as 989/33 and 1000/33 for 30 fps, 0.1 % and 1.01 % away (ADR 046 measurement 5).
const FLV_RATE_TOLERANCE: f64 = 0.02;

/// Correct the length of an FLV with what the tags of the file show (ADR 046).
///
/// The length counts from the first video frame to the end of the last one: the latest video
/// presentation time, plus one frame interval, less the video start. ffprobe's `format.duration`
/// is the end timestamp of an FLV without `onMetaData` and the length that the metadata gives
/// otherwise, so it serves neither case exactly. A length below 0, as timestamps that restart
/// give, keeps the probe as it is.
pub fn correct_flv_probe(probe: &mut MediaProbe, extent: Option<crate::flv::locate::Extent>) {
    let Some(extent) = extent else {
        return;
    };
    let Some(last_ms) = extent.last_video_pts else {
        return;
    };
    let start_ms = probe
        .video_start_pts
        .and_then(|pts| pts_seconds(pts, probe.video_time_base))
        .map(|seconds| seconds.to_f64() * 1000.0)
        .or(extent.first_video_pts.map(|pts| pts as f64));
    let Some(start_ms) = start_ms else {
        return;
    };
    // The average rate first: after `flv_average_rate` it is the real rate of a constant-rate
    // file, and on a variable-rate file `r_frame_rate` can be a much higher guess.
    let interval_ms = probe
        .avg_frame_rate
        .or(probe.r_frame_rate)
        .map(|rate| 1000.0 / rate.to_f64())
        .filter(|interval| interval.is_finite() && *interval > 0.0)
        .unwrap_or(0.0);
    let length = (last_ms as f64 + interval_ms - start_ms) / 1000.0;
    if length.is_finite() && length >= 0.0 {
        probe.approximate_duration_seconds = Some(length);
    }
}

/// The exclusive end of the video of an FLV whose latest video frame shows at `last_ms`
/// milliseconds (ADR 052): that time plus the nominal frame interval, in ticks of the video time
/// base and rounded up to a whole tick.
///
/// The tags of an FLV carry no duration of a frame, so the nominal interval stands in for the
/// duration of the last frame, as it does for a packet without one in [`video_end_from_packets`].
/// ffprobe gives an FLV the time base 1/1000, so the time of the tag is already a whole number of
/// ticks; the exact arithmetic serves any other time base as well. `None` without a rate, and when
/// the end is not after the video start.
fn flv_video_end(probe: &MediaProbe, last_ms: i64) -> Option<Pts> {
    let interval = nominal_interval_ticks(
        probe.avg_frame_rate.or(probe.r_frame_rate),
        probe.video_time_base,
    )?;
    let last = Rational::new(last_ms, 1000)?.div(probe.video_time_base)?;
    let end = ceil_to_ticks(last.add(interval)?);
    match probe.video_start_pts {
        Some(start) if end <= start.value() => None,
        _ => Some(Pts::new(end)),
    }
}

/// Correct the probe of the FLV at `path` with its tags in its first `size` bytes, when it is an
/// FLV that the reader can read, and return the extent that the tags gave. Any other file keeps
/// the probe as ffprobe gave it and gives no extent.
fn correct_flv_file(
    probe: &mut MediaProbe,
    path: &Path,
    size: u64,
) -> Option<crate::flv::locate::Extent> {
    if !probe.format_names.iter().any(|name| name == "flv")
        || !crate::flv::has_signature(path).unwrap_or(false)
    {
        return None;
    }
    let extent = crate::flv::FlvSource::open_within(path, size, None)
        .and_then(|source| source.extent())
        .ok();
    correct_flv_probe(probe, extent);
    extent
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffmpeg::audio_formats::{holds_change, source_layout, AudioLayout};

    #[test]
    fn parses_source_pts_metadata_without_synthesizing_frames() {
        let probe = parse_value(base_probe()).unwrap();
        assert_eq!(probe.video_stream_index, 2);
        assert_eq!(probe.video_time_base, Rational::new(1, 90_000).unwrap());
        assert_eq!(probe.video_start_pts, Some(Pts::new(-1800)));
        assert_eq!(
            probe.video_duration_ticks,
            Some(TickCount::new(900_000).unwrap())
        );
        assert_eq!(probe.reported_frame_count, None);
        assert_eq!(
            probe.avg_frame_rate,
            Some(Rational::new(30_000, 1001).unwrap())
        );
        assert_eq!(probe.approximate_duration_seconds, Some(10.01));
    }

    #[test]
    fn missing_start_pts_duration_ticks_and_frame_metadata_remain_playable() {
        let mut value = base_probe();
        for field in [
            "start_pts",
            "duration_ts",
            "duration",
            "nb_frames",
            "avg_frame_rate",
            "r_frame_rate",
        ] {
            value["streams"][0].as_object_mut().unwrap().remove(field);
        }
        value["format"].as_object_mut().unwrap().remove("duration");
        let probe = parse_value(value).unwrap();
        assert_eq!(probe.video_start_pts, None);
        assert_eq!(probe.video_duration_ticks, None);
        assert_eq!(probe.approximate_duration_seconds, None);
        assert_eq!(probe.avg_frame_rate, None);
        assert_eq!(probe.r_frame_rate, None);
        assert_eq!(probe.reported_frame_count, None);
    }

    #[test]
    fn invalid_optional_rates_and_durations_become_unavailable() {
        let mut value = base_probe();
        value["streams"][0]["avg_frame_rate"] = serde_json::json!("0/0");
        value["streams"][0]["r_frame_rate"] = serde_json::json!("broken");
        value["streams"][0]["duration"] = serde_json::json!("NaN");
        value["format"]["duration"] = serde_json::json!("-1");
        let probe = parse_value(value).unwrap();
        assert_eq!(probe.avg_frame_rate, None);
        assert_eq!(probe.r_frame_rate, None);
        assert_eq!(probe.approximate_duration_seconds, None);
    }

    #[test]
    fn invalid_stream_duration_falls_back_to_valid_format_duration() {
        let mut value = base_probe();
        value["streams"][0]["duration"] = serde_json::json!("-1");
        value["format"]["duration"] = serde_json::json!("10.02");
        // The fixture gives no container start, so no lead comes off.
        assert_eq!(
            parse_value(value).unwrap().approximate_duration_seconds,
            Some(10.02)
        );
    }

    #[test]
    fn the_format_duration_fallback_counts_from_the_first_video_frame() {
        // An MP4-shaped probe whose audio starts 23 ms before its video: the fallback is shorter
        // than format.duration by exactly the lead of the video start over the container start.
        let mut value = base_probe();
        value["streams"][0]
            .as_object_mut()
            .unwrap()
            .remove("duration");
        value["streams"][0]["start_pts"] = serde_json::json!("6030");
        value["format"]["duration"] = serde_json::json!("10.02");
        value["format"]["start_time"] = serde_json::json!("0.044000");
        let probe = parse_value(value).unwrap();
        let expected = 10.02 - (6030.0 / 90_000.0 - 0.044);
        let actual = probe.approximate_duration_seconds.unwrap();
        assert!(
            (actual - expected).abs() < 1e-9,
            "{actual} against {expected}"
        );
    }

    #[test]
    fn a_matroska_duration_is_the_end_timestamp_less_the_video_start() {
        // ADR 046 measurement 16: an MKV that starts at 1234.567 s reports 1354.588.
        let mut value = base_probe();
        value["streams"][0]
            .as_object_mut()
            .unwrap()
            .remove("duration");
        value["streams"][0]["time_base"] = serde_json::json!("1/1000");
        value["streams"][0]["start_pts"] = serde_json::json!("1234567");
        value["format"]["format_name"] = serde_json::json!("matroska,webm");
        value["format"]["duration"] = serde_json::json!("1354.588000");
        value["format"]["start_time"] = serde_json::json!("1234.567000");
        let actual = parse_value(value)
            .unwrap()
            .approximate_duration_seconds
            .unwrap();
        assert!((actual - 120.021).abs() < 1e-9, "{actual}");
    }

    fn flv_probe() -> MediaProbe {
        let mut value = base_probe();
        value["streams"][0]["time_base"] = serde_json::json!("1/1000");
        value["streams"][0]["start_pts"] = serde_json::json!("1234588");
        value["streams"][0]["avg_frame_rate"] = serde_json::json!("1000/33");
        value["streams"][0]["r_frame_rate"] = serde_json::json!("30/1");
        value["streams"][0]
            .as_object_mut()
            .unwrap()
            .remove("duration");
        value["streams"][0]
            .as_object_mut()
            .unwrap()
            .remove("duration_ts");
        value["format"]["format_name"] = serde_json::json!("flv");
        value["format"]["duration"] = serde_json::json!("1354.488000");
        value["format"]["start_time"] = serde_json::json!("1234.567000");
        parse_value(value).unwrap()
    }

    #[test]
    fn an_flv_takes_its_length_from_the_tags_and_its_rate_from_r_frame_rate() {
        // live.flv of the test of 2026-10-17: video from 1234.588 s to a last frame at
        // 1354.555 s at 30 fps, and ffprobe's format.duration is the end timestamp.
        let mut probe = flv_probe();
        correct_flv_probe(
            &mut probe,
            Some(crate::flv::locate::Extent {
                first_video_pts: Some(1_234_588),
                last_video_pts: Some(1_354_555),
            }),
        );
        assert_eq!(probe.avg_frame_rate, Some(Rational::new(30, 1).unwrap()));
        let length = probe.approximate_duration_seconds.unwrap();
        assert!((length - (119.967 + 1.0 / 30.0)).abs() < 1e-9, "{length}");
    }

    #[test]
    fn the_flv_rate_rule_needs_only_the_probe_and_keeps_a_rate_more_than_2_percent_away() {
        // 989/33 and 1000/33 are the measured averages of 30 fps files; 2943/100 lies 1.9 % below
        // 30 and 2937/100 lies 2.1 % below it.
        for (average, real, expected) in [
            ("989/33", "30/1", "30/1"),
            ("1000/33", "30/1", "30/1"),
            ("989/33", "30000/1001", "30000/1001"),
            ("2943/100", "30/1", "30/1"),
            ("2937/100", "30/1", "2937/100"),
            ("25/1", "30/1", "25/1"),
        ] {
            let mut value = base_probe();
            value["format"]["format_name"] = serde_json::json!("flv");
            value["streams"][0]["avg_frame_rate"] = serde_json::json!(average);
            value["streams"][0]["r_frame_rate"] = serde_json::json!(real);
            let probe = parse_value(value).unwrap();
            assert_eq!(
                probe.avg_frame_rate,
                Rational::from_ffprobe(expected),
                "average {average} against {real}"
            );
        }
        // Another container keeps both rates as ffprobe gives them.
        let mut value = base_probe();
        value["streams"][0]["avg_frame_rate"] = serde_json::json!("989/33");
        let probe = parse_value(value).unwrap();
        assert_eq!(probe.avg_frame_rate, Rational::from_ffprobe("989/33"));
    }

    #[test]
    fn an_flv_without_metadata_reads_its_end_timestamp_as_a_length_from_the_video_start() {
        // When the reader cannot read the file, the probe still takes the video start off the
        // end timestamp that ffprobe reports.
        let mut probe = flv_probe();
        let length = probe.approximate_duration_seconds.unwrap();
        assert!((length - (1354.488 - 1234.588)).abs() < 1e-9, "{length}");
        correct_flv_probe(&mut probe, None);
        assert_eq!(probe.approximate_duration_seconds, Some(length));
    }

    #[test]
    fn a_length_that_the_tags_put_below_zero_keeps_the_probe() {
        let mut probe = flv_probe();
        let before = probe.approximate_duration_seconds;
        correct_flv_probe(
            &mut probe,
            Some(crate::flv::locate::Extent {
                first_video_pts: Some(1_234_588),
                last_video_pts: Some(1_000),
            }),
        );
        assert_eq!(probe.approximate_duration_seconds, before);
    }

    #[test]
    fn the_tag_length_converts_a_start_in_another_time_base() {
        let mut probe = flv_probe();
        probe.video_time_base = Rational::new(1, 90_000).unwrap();
        probe.video_start_pts = Some(Pts::new(90_000));
        correct_flv_probe(
            &mut probe,
            Some(crate::flv::locate::Extent {
                first_video_pts: None,
                last_video_pts: Some(11_000),
            }),
        );
        let length = probe.approximate_duration_seconds.unwrap();
        assert!((length - (10.0 + 1.0 / 30.0)).abs() < 1e-9, "{length}");
    }

    #[test]
    fn the_flv_correction_reads_the_tags_of_a_real_file() {
        let recording =
            crate::flv::test_support::recording(&crate::flv::test_support::RecordingOptions {
                seconds: 20,
                ..Default::default()
            });
        let dir = crate::flv::test_support::TestDirectory::new();
        let path = dir.path.join("source.flv");
        std::fs::write(&path, &recording.bytes).unwrap();
        let mut probe = flv_probe();
        probe.video_start_pts = Some(Pts::new(67));
        let extent = correct_flv_file(&mut probe, &path, u64::MAX);
        let last = recording.frames.iter().map(|f| f.2).max().unwrap();
        let expected = (last as f64 + 1000.0 / 30.0 - 67.0) / 1000.0;
        let length = probe.approximate_duration_seconds.unwrap();
        assert!(
            (length - expected).abs() < 1e-9,
            "{length} against {expected}"
        );
        // 30 fps in the 1/1000 of an FLV is 33.33 ticks, rounded up to 34. The correction gives
        // the extent and reads no end of its own; the import takes it from the extent.
        assert_eq!(probe.video_end_pts, None);
        let extent = extent.unwrap();
        assert_eq!(extent.last_video_pts, Some(last));
        assert_eq!(flv_video_end(&probe, last), Some(Pts::new(last + 34)));
        // A file with another signature keeps the probe.
        let other = dir.path.join("other.flv");
        std::fs::write(&other, b"not an flv").unwrap();
        let mut probe = flv_probe();
        let before = probe.approximate_duration_seconds;
        correct_flv_file(&mut probe, &other, u64::MAX);
        assert_eq!(probe.approximate_duration_seconds, before);

        // Within a size, the tags give the extent of the file cut at that size, as the import of
        // a recording that a recorder still writes reads it (ADR 058).
        let size = recording.bytes.len() / 2;
        let cut = dir.path.join("cut.flv");
        std::fs::write(&cut, &recording.bytes[..size]).unwrap();
        let mut within_probe = flv_probe();
        let within = correct_flv_file(&mut within_probe, &path, size as u64).unwrap();
        let mut cut_probe = flv_probe();
        let of_cut = correct_flv_file(&mut cut_probe, &cut, u64::MAX).unwrap();
        assert_eq!(within, of_cut);
        assert!(within.last_video_pts < Some(last));
        assert_eq!(
            within_probe.approximate_duration_seconds,
            cut_probe.approximate_duration_seconds
        );
    }

    #[test]
    fn the_video_start_comes_from_a_numeric_start_pts_or_from_start_time() {
        let mut value = base_probe();
        value["streams"][0]
            .as_object_mut()
            .unwrap()
            .remove("duration");
        value["streams"][0]["start_pts"] = serde_json::json!(6030);
        value["format"]["duration"] = serde_json::json!("10.02");
        value["format"]["start_time"] = serde_json::json!("0.044000");
        let numeric = parse_value(value.clone()).unwrap();
        assert_eq!(numeric.video_start_pts, Some(Pts::new(6030)));
        let expected = 10.02 - (6030.0 / 90_000.0 - 0.044);
        assert!((numeric.approximate_duration_seconds.unwrap() - expected).abs() < 1e-9);

        value["streams"][0]
            .as_object_mut()
            .unwrap()
            .remove("start_pts");
        value["streams"][0]["start_time"] = serde_json::json!("0.067000");
        let from_text = parse_value(value).unwrap();
        let expected = 10.02 - (0.067 - 0.044);
        assert!((from_text.approximate_duration_seconds.unwrap() - expected).abs() < 1e-9);
    }

    #[test]
    fn a_video_that_starts_before_the_container_takes_nothing_off() {
        let mut value = base_probe();
        value["streams"][0]
            .as_object_mut()
            .unwrap()
            .remove("duration");
        value["format"]["duration"] = serde_json::json!("10.02");
        value["format"]["start_time"] = serde_json::json!("0.500000");
        // The fixture video starts at -1800/90000 s, before the container start.
        assert_eq!(
            parse_value(value).unwrap().approximate_duration_seconds,
            Some(10.02)
        );
    }

    #[test]
    fn a_matroska_length_with_a_large_start_falls_back_to_the_lead() {
        // An MKV whose Duration is a length, as another muxer writes it, starting at 1000 s.
        let mut value = base_probe();
        value["streams"][0]
            .as_object_mut()
            .unwrap()
            .remove("duration");
        value["streams"][0]["time_base"] = serde_json::json!("1/1000");
        value["streams"][0]["start_pts"] = serde_json::json!("1000033");
        value["format"]["format_name"] = serde_json::json!("matroska,webm");
        value["format"]["duration"] = serde_json::json!("120.000000");
        value["format"]["start_time"] = serde_json::json!("1000.000000");
        let length = parse_value(value)
            .unwrap()
            .approximate_duration_seconds
            .unwrap();
        assert!((length - (120.0 - 0.033)).abs() < 1e-9, "{length}");
    }

    #[test]
    fn a_matroska_without_a_video_start_takes_the_container_start_off() {
        let mut value = base_probe();
        value["streams"][0]
            .as_object_mut()
            .unwrap()
            .remove("duration");
        value["streams"][0]
            .as_object_mut()
            .unwrap()
            .remove("start_pts");
        value["format"]["format_name"] = serde_json::json!("matroska,webm");
        value["format"]["duration"] = serde_json::json!("1354.588000");
        value["format"]["start_time"] = serde_json::json!("1234.567000");
        let length = parse_value(value)
            .unwrap()
            .approximate_duration_seconds
            .unwrap();
        assert!((length - 120.021).abs() < 1e-9, "{length}");
    }

    #[test]
    fn infers_bit_depth_from_pixel_format_when_numeric_depth_is_missing_or_zero() {
        for (numeric_depth, pixel_format, expected) in [
            (None, "yuv420p10le", Some(10)),
            (Some("0"), "p012le", Some(12)),
            (None, "rgb48le", Some(16)),
            (None, "yuv420p", Some(8)),
            (None, "unknown", None),
        ] {
            let mut value = base_probe();
            value["streams"][0]["pix_fmt"] = serde_json::json!(pixel_format);
            match numeric_depth {
                Some(depth) => {
                    value["streams"][0]["bits_per_raw_sample"] = serde_json::json!(depth);
                }
                None => {
                    value["streams"][0]
                        .as_object_mut()
                        .unwrap()
                        .remove("bits_per_raw_sample");
                }
            }
            assert_eq!(parse_value(value).unwrap().bit_depth, expected);
        }
    }

    #[test]
    fn explicit_positive_bit_depth_takes_precedence_over_pixel_format() {
        let mut value = base_probe();
        value["streams"][0]["bits_per_raw_sample"] = serde_json::json!("12");
        value["streams"][0]["pix_fmt"] = serde_json::json!("yuv420p10le");
        assert_eq!(parse_value(value).unwrap().bit_depth, Some(12));
    }

    #[test]
    fn accepts_full_i64_pts_range_and_rejects_negative_tick_counts_as_unavailable() {
        let mut value = base_probe();
        value["streams"][0]["start_pts"] = serde_json::json!(i64::MIN.to_string());
        value["streams"][0]["duration_ts"] = serde_json::json!("-1");
        let probe = parse_value(value).unwrap();
        assert_eq!(probe.video_start_pts, Some(Pts::new(i64::MIN)));
        assert_eq!(probe.video_duration_ticks, None);
    }

    #[test]
    fn requires_positive_video_time_base_and_stream_index() {
        let mut value = base_probe();
        value["streams"][0]["time_base"] = serde_json::json!("0/0");
        assert!(matches!(
            parse_value(value),
            Err(ProbeParseError::Invalid(
                ProbeDataError::InvalidTimeBase { .. }
            ))
        ));

        let mut value = base_probe();
        value["streams"][0].as_object_mut().unwrap().remove("index");
        assert!(matches!(
            parse_value(value),
            Err(ProbeParseError::Invalid(ProbeDataError::MissingField {
                field: "streams.video.index"
            }))
        ));
    }

    #[test]
    fn selects_default_non_attached_video_and_default_audio() {
        let mut value = base_probe();
        let attached = serde_json::json!({
            "index":0,"codec_type":"video","codec_name":"mjpeg","width":600,"height":600,
            "time_base":"1/25","disposition":{"default":1,"attached_pic":1}
        });
        value["streams"].as_array_mut().unwrap().insert(0, attached);
        value["streams"].as_array_mut().unwrap().push(serde_json::json!({
            "index":3,"codec_type":"audio","codec_name":"aac","sample_rate":"48000","channels":2,
            "disposition":{"default":1,"attached_pic":0}
        }));
        let probe = parse_value(value).unwrap();
        assert_eq!(probe.video_stream_index, 2);
        assert_eq!(probe.audio.as_ref().unwrap().sample_rate, Some(48_000));
    }

    /// The answer of ffprobe for a file with a cover image and two audio tracks. The preferred one is an
    /// MP3.
    fn audio_source() -> Value {
        serde_json::json!({
            "streams": [
                {
                    "index": 0, "codec_type": "video", "codec_name": "mjpeg", "width": 600,
                    "height": 600, "time_base": "1/90000", "start_pts": 0, "avg_frame_rate": "0/0",
                    "r_frame_rate": "90000/1", "disposition": {"default": 0, "attached_pic": 1}
                },
                {
                    "index": 1, "codec_type": "audio", "codec_name": "aac", "sample_rate": "48000",
                    "channels": 1, "time_base": "1/48000", "start_pts": 0, "duration_ts": 96000,
                    "duration": "2.000000", "disposition": {"default": 0, "attached_pic": 0}
                },
                {
                    "index": 2, "codec_type": "audio", "codec_name": "mp3", "sample_rate": "44100",
                    "channels": 2, "time_base": "1/14112000", "start_pts": 353600,
                    "start_time": "0.025057", "duration_ts": 28224000, "duration": "2.000000",
                    "nb_frames": "78", "disposition": {"default": 1, "attached_pic": 0}
                }
            ],
            "format": {"format_name": "matroska,webm", "start_time": "0.000000", "duration": "2.1"}
        })
    }

    #[test]
    fn an_audio_source_has_the_times_of_its_preferred_audio_stream_and_no_pictures() {
        let probe = parse_value(audio_source()).unwrap();
        assert!(probe.audio_only);
        assert_eq!(probe.video_stream_index, 2);
        assert_eq!(probe.video_time_base, Rational::new(1, 14_112_000).unwrap());
        assert_eq!(probe.video_start_pts, Some(Pts::new(353_600)));
        assert_eq!(probe.video_duration_ticks, TickCount::new(28_224_000));
        assert_eq!(probe.approximate_duration_seconds, Some(2.0));
        assert_eq!(probe.audio.as_ref().unwrap().index, 2);
        assert_eq!(probe.audio_streams.len(), 2);
        // The cover image gives nothing, and the packets of the audio are not frames.
        assert_eq!((probe.width, probe.height), (0, 0));
        assert_eq!(probe.video_codec, "");
        assert_eq!((probe.avg_frame_rate, probe.r_frame_rate), (None, None));
        assert_eq!(probe.reported_frame_count, None);
        // The field is on the wire only for an audio source.
        let wire = serde_json::to_value(&probe).unwrap();
        assert_eq!(wire["audioOnly"], true);
        let video = serde_json::to_value(parse_value(base_probe()).unwrap()).unwrap();
        assert!(video.get("audioOnly").is_none());
        assert!(!parse_value(base_probe()).unwrap().audio_only);
    }

    #[test]
    fn a_file_with_no_pictures_needs_an_audio_stream_and_a_container_other_than_flv() {
        let refused = |value: Value| {
            matches!(
                parse_value(value),
                Err(ProbeParseError::Invalid(ProbeDataError::MissingVideo))
            )
        };
        let mut flv = audio_source();
        flv["format"]["format_name"] = serde_json::json!("flv");
        assert!(refused(flv.clone()));
        // The copy of the audio of an FLV is such a file (ADR 112).
        let copy = normalize_with(serde_json::from_value(flv).unwrap(), true).unwrap();
        assert!(copy.audio.is_some());
        let mut cover_alone = audio_source();
        cover_alone["streams"].as_array_mut().unwrap().truncate(1);
        assert!(refused(cover_alone));
        let mut without_streams = audio_source();
        without_streams["streams"] = serde_json::json!([]);
        assert!(refused(without_streams));
        // The time stream of an audio source needs a time base too.
        let mut without_time_base = audio_source();
        without_time_base["streams"][2]["time_base"] = serde_json::json!("0/1");
        assert!(matches!(
            parse_value(without_time_base),
            Err(ProbeParseError::Invalid(
                ProbeDataError::InvalidTimeBase { .. }
            ))
        ));
    }

    #[test]
    fn audio_index_is_the_absolute_stream_index_of_the_selected_default_audio_stream() {
        // Video at 0, a non-default audio at 1, and the default-disposition audio at 2:
        // `preferred_stream` must return the stream at 2, and `AudioProbe.index` must carry
        // that same absolute index so the export filter graph can name it exactly (ADR 014).
        let value = serde_json::json!({
            "streams": [
                {
                    "index": 0,
                    "codec_type": "video",
                    "codec_name": "h264",
                    "width": 1920,
                    "height": 1080,
                    "time_base": "1/90000",
                    "disposition": {"default": 1, "attached_pic": 0}
                },
                {
                    "index": 1,
                    "codec_type": "audio",
                    "codec_name": "ac3",
                    "sample_rate": "44100",
                    "channels": 2,
                    "disposition": {"default": 0, "attached_pic": 0}
                },
                {
                    "index": 2,
                    "codec_type": "audio",
                    "codec_name": "aac",
                    "sample_rate": "48000",
                    "channels": 6,
                    "disposition": {"default": 1, "attached_pic": 0}
                }
            ],
            "format": {"format_name": "mov,mp4,m4a,3gp,3g2,mj2"}
        });
        let probe = parse_value(value).unwrap();
        // Assert the whole `AudioProbe`, not just `index`: this proves every field came from
        // stream 2, the default-disposition stream, and none of it leaked from stream 1.
        let audio = probe.audio.unwrap();
        assert_eq!(audio.index, 2);
        assert_eq!(audio.codec, Some("aac".to_owned()));
        assert_eq!(audio.sample_rate, Some(48_000));
        assert_eq!(audio.channels, Some(6));
    }

    #[test]
    fn audio_index_falls_back_to_the_first_audio_stream_when_none_is_marked_default() {
        // No audio stream carries `default`, so `preferred_stream` falls back to the first
        // audio stream in file order, which is stream 1, not stream 0 or 2.
        let value = serde_json::json!({
            "streams": [
                {
                    "index": 0,
                    "codec_type": "video",
                    "codec_name": "h264",
                    "width": 1920,
                    "height": 1080,
                    "time_base": "1/90000",
                    "disposition": {"default": 1, "attached_pic": 0}
                },
                {
                    "index": 1,
                    "codec_type": "audio",
                    "codec_name": "ac3",
                    "sample_rate": "44100",
                    "channels": 2,
                    "disposition": {"default": 0, "attached_pic": 0}
                },
                {
                    "index": 2,
                    "codec_type": "audio",
                    "codec_name": "aac",
                    "sample_rate": "48000",
                    "channels": 6,
                    "disposition": {"default": 0, "attached_pic": 0}
                }
            ],
            "format": {"format_name": "mov,mp4,m4a,3gp,3g2,mj2"}
        });
        let probe = parse_value(value).unwrap();
        assert_eq!(probe.audio.unwrap().index, 1);
    }

    #[test]
    fn a_file_with_no_audio_lists_no_audio_stream() {
        let probe = parse_value(base_probe()).unwrap();
        assert_eq!(probe.audio, None);
        assert!(probe.audio_streams.is_empty());
    }

    #[test]
    fn a_file_with_one_audio_stream_lists_that_stream() {
        let mut value = base_probe();
        value["streams"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "index": 3, "codec_type": "audio", "codec_name": "aac", "sample_rate": "48000",
                "channels": 2, "disposition": {"default": 0, "attached_pic": 0}
            }));
        let probe = parse_value(value).unwrap();
        assert_eq!(
            probe.audio_streams,
            vec![ListedAudioStream {
                index: 3,
                codec: Some("aac".to_owned()),
                sample_rate: Some(48_000),
                channels: Some(2),
                default: false,
                language: None,
                title: None,
            }]
        );
        assert_eq!(probe.audio.unwrap().index, 3);
    }

    #[test]
    fn the_list_holds_every_audio_stream_in_file_order_and_the_preferred_one_does_not_change() {
        // The default-disposition stream is the second audio stream, so the preferred stream is
        // stream 3, and the list still starts with stream 1 (ADR 070).
        let value = serde_json::json!({
            "streams": [
                {
                    "index": 0, "codec_type": "video", "codec_name": "h264", "width": 1920,
                    "height": 1080, "time_base": "1/1000",
                    "disposition": {"default": 1, "attached_pic": 0}
                },
                {
                    "index": 1, "codec_type": "audio", "codec_name": "aac",
                    "sample_rate": "48000", "channels": 2,
                    "disposition": {"default": 0, "attached_pic": 0},
                    "tags": {"language": "eng", "title": "Desktop"}
                },
                {
                    "index": 2, "codec_type": "subtitle", "codec_name": "ass",
                    "disposition": {"default": 0, "attached_pic": 0}
                },
                {
                    "index": 3, "codec_type": "audio", "codec_name": "opus",
                    "sample_rate": "48000", "channels": 1,
                    "disposition": {"default": 1, "attached_pic": 0},
                    "tags": {"title": "Microphone"}
                },
                {
                    "index": 4, "codec_type": "audio", "codec_name": "ac3",
                    "sample_rate": "0", "disposition": {"default": 0, "attached_pic": 0},
                    "tags": {"language": " jpn ", "title": "  "}
                }
            ],
            "format": {"format_name": "matroska,webm"}
        });
        let probe = parse_value(value).unwrap();
        assert_eq!(probe.audio.as_ref().unwrap().index, 3);
        assert_eq!(
            probe.audio_streams,
            vec![
                ListedAudioStream {
                    index: 1,
                    codec: Some("aac".to_owned()),
                    sample_rate: Some(48_000),
                    channels: Some(2),
                    default: false,
                    language: Some("eng".to_owned()),
                    title: Some("Desktop".to_owned()),
                },
                ListedAudioStream {
                    index: 3,
                    codec: Some("opus".to_owned()),
                    sample_rate: Some(48_000),
                    channels: Some(1),
                    default: true,
                    language: None,
                    title: Some("Microphone".to_owned()),
                },
                // A rate of 0 and no channel count read as unknown, and a blank tag as none.
                ListedAudioStream {
                    index: 4,
                    codec: Some("ac3".to_owned()),
                    sample_rate: None,
                    channels: None,
                    default: false,
                    language: Some("jpn".to_owned()),
                    title: None,
                },
            ]
        );
    }

    #[test]
    fn a_malformed_field_of_a_stream_that_is_not_preferred_does_not_fail_the_probe() {
        let mut value = base_probe();
        let streams = value["streams"].as_array_mut().unwrap();
        streams.push(serde_json::json!({
            "index": 3, "codec_type": "audio", "codec_name": "aac", "sample_rate": "48000",
            "channels": 2, "disposition": {"default": 1, "attached_pic": 0}
        }));
        streams.push(serde_json::json!({
            "index": 4, "codec_type": "audio", "codec_name": "mp3", "sample_rate": "fast",
            "channels": "many", "disposition": {"default": 0, "attached_pic": 0}
        }));
        // A stream with no index cannot be mapped, so the list leaves it out.
        streams.push(serde_json::json!({
            "codec_type": "audio", "codec_name": "flac",
            "disposition": {"default": 0, "attached_pic": 0}
        }));
        let probe = parse_value(value).unwrap();
        assert_eq!(probe.audio.unwrap().index, 3);
        let listed: Vec<_> = probe
            .audio_streams
            .iter()
            .map(|stream| (stream.index, stream.sample_rate, stream.channels))
            .collect();
        assert_eq!(listed, vec![(3, Some(48_000), Some(2)), (4, None, None)]);
        // The full probes agree with the list, and a field that does not parse reads as unknown.
        let probed: Vec<_> = probe
            .audio_stream_probes
            .iter()
            .map(|stream| (stream.index, stream.sample_rate, stream.channels))
            .collect();
        assert_eq!(probed, listed);
    }

    #[test]
    fn an_export_can_take_another_audio_stream_by_its_index() {
        // ADR 070: the stream that the user chose replaces the preferred one, with its full probe.
        let mut value = base_probe();
        let streams = value["streams"].as_array_mut().unwrap();
        streams.push(serde_json::json!({
            "index": 1, "codec_type": "audio", "codec_name": "aac", "sample_rate": "48000",
            "channels": 2, "start_pts": 0, "time_base": "1/48000", "duration_ts": 480_000,
            "disposition": {"default": 1, "attached_pic": 0}
        }));
        streams.push(serde_json::json!({
            "index": 2, "codec_type": "audio", "codec_name": "opus", "sample_rate": "44100",
            "channels": 1, "start_pts": 441, "time_base": "1/44100", "nb_frames": "12",
            "channel_layout": "mono", "disposition": {"default": 0, "attached_pic": 0},
            "tags": {"DURATION": "00:00:04.000000000"}
        }));
        let mut probe = parse_value(value).unwrap();
        assert_eq!(probe.audio.as_ref().unwrap().index, 1);
        // The preferred stream has the same full probe in the list as in `audio`.
        assert_eq!(probe.audio_stream_probes[0], probe.audio.clone().unwrap());
        // Each stream has its own time base, which is not the one of the pictures.
        let time_base = |probe: &MediaProbe| probe.audio.as_ref().unwrap().time_base;
        assert_eq!(time_base(&probe), Rational::new(1, 48_000));
        assert_ne!(Some(probe.video_time_base), Rational::new(1, 48_000));

        // No stream 9: nothing changes.
        assert_eq!(probe.take_audio_stream(9), None);
        assert_eq!(probe.audio.as_ref().unwrap().index, 1);

        let chosen = probe.take_audio_stream(2).cloned().unwrap();
        assert_eq!(probe.audio.as_ref(), Some(&chosen));
        assert_eq!(time_base(&probe), Rational::new(1, 44_100));
        assert_eq!(chosen.codec.as_deref(), Some("opus"));
        assert_eq!(chosen.sample_rate, Some(44_100));
        assert_eq!(chosen.channels, Some(1));
        assert_eq!(chosen.channel_layout.as_deref(), Some("mono"));
        assert_eq!(chosen.reported_packets, Some(12));
        assert_eq!(chosen.start_time, Rational::new(1, 100));
        assert_eq!(chosen.tagged_end, Rational::new(4, 1));
        // The list of the page does not change.
        assert_eq!(probe.audio_streams.len(), 2);
    }

    #[test]
    fn an_audio_stream_without_a_positive_time_base_has_none() {
        for text in [
            Some("1/0"),
            Some("0/1"),
            Some("-1/48000"),
            Some("fast"),
            None,
        ] {
            let mut value = base_probe();
            let mut stream = serde_json::json!({
                "index": 1, "codec_type": "audio", "codec_name": "aac", "sample_rate": "48000",
                "channels": 2, "disposition": {"default": 1, "attached_pic": 0}
            });
            if let Some(text) = text {
                stream["time_base"] = text.into();
            }
            value["streams"].as_array_mut().unwrap().push(stream);
            let probe = parse_value(value).unwrap();
            assert_eq!(probe.audio.unwrap().time_base, None, "{text:?}");
        }
    }

    /// The language and the title that the list reads from an audio stream whose tags are the
    /// JSON text `tags`. The text goes to the parse as it is, so its keys keep their order, as
    /// in an answer of ffprobe. A `Value` would sort them.
    fn listed_names(tags: &str) -> (Option<String>, Option<String>) {
        let video = &base_probe()["streams"][0];
        let json = format!(
            r#"{{"streams": [{video}, {{"index": 3, "codec_type": "audio", "codec_name": "aac",
            "disposition": {{"default": 1, "attached_pic": 0}}, "tags": {tags}}}],
            "format": {{"format_name": "matroska,webm"}}}}"#
        );
        let stream = parse_probe_json(json.as_bytes())
            .unwrap()
            .audio_streams
            .remove(0);
        (stream.language, stream.title)
    }

    #[test]
    fn the_list_reads_language_and_title_tags_in_upper_case() {
        // ffprobe writes the tags of a Matroska track in the case of the file, as `TITLE`.
        assert_eq!(
            listed_names(r#"{"LANGUAGE": "jpn", "TITLE": "Microphone"}"#),
            (Some("jpn".to_owned()), Some("Microphone".to_owned()))
        );
        assert_eq!(
            listed_names(r#"{"Language": "ger", "Title": "Desktop"}"#),
            (Some("ger".to_owned()), Some("Desktop".to_owned()))
        );
        // The other tags still read as before.
        let mut value = base_probe();
        value["streams"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "index": 3, "codec_type": "audio", "codec_name": "aac",
                "start_pts": 0, "time_base": "1/1000",
                "disposition": {"default": 1, "attached_pic": 0},
                "tags": {"DURATION": "00:00:05.000000000", "TITLE": "Microphone"}
            }));
        let probe = parse_value(value).unwrap();
        assert_eq!(probe.audio.unwrap().duration, Rational::new(5, 1));
        assert_eq!(probe.audio_streams[0].title.as_deref(), Some("Microphone"));
    }

    #[test]
    fn a_tag_in_several_cases_reads_the_lower_case_key_else_the_first_that_is_not_blank() {
        // The lower-case key wins wherever it stands.
        assert_eq!(
            listed_names(
                r#"{"TITLE": "Upper", "title": "Lower", "Title": "Mixed",
                "LANGUAGE": "eng", "language": "jpn"}"#
            ),
            (Some("jpn".to_owned()), Some("Lower".to_owned()))
        );
        // A blank or non-text key counts as no tag, and of the others the first one wins.
        assert_eq!(
            listed_names(
                r#"{"title": "  ", "TITLE": "", "Title": "Mixed", "TiTlE": "Later",
                "language": 7, "LANGUAGE": "eng"}"#
            ),
            (Some("eng".to_owned()), Some("Mixed".to_owned()))
        );
        assert_eq!(
            listed_names(r#"{"TiTlE": "Later", "Title": "Mixed"}"#),
            (None, Some("Later".to_owned()))
        );
        assert_eq!(
            listed_names(r#"{"title": " ", "TITLE": " "}"#),
            (None, None)
        );
    }

    #[test]
    fn the_list_goes_to_the_page_in_camel_case() {
        let mut value = base_probe();
        value["streams"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "index": 3, "codec_type": "audio", "codec_name": "aac", "sample_rate": "44100",
                "channels": 2, "disposition": {"default": 1, "attached_pic": 0},
                "tags": {"language": "eng"}
            }));
        let json = serde_json::to_value(parse_value(value).unwrap()).unwrap();
        assert_eq!(
            json["audioStreams"],
            serde_json::json!([{
                "index": 3, "codec": "aac", "sampleRate": 44100, "channels": 2,
                "default": true, "language": "eng", "title": null
            }])
        );
    }

    #[test]
    fn format_start_time_parses_a_positive_decimal_exactly() {
        let mut value = base_probe();
        value["format"]["start_time"] = serde_json::json!("9.976780");
        let probe = parse_value(value).unwrap();
        // The literal reduced fraction, not the parser checked against itself: 9976780 over
        // 1000000, reduced by 20, is 498839 over 50000.
        assert_eq!(probe.format_start_time, Rational::new(498_839, 50_000));
    }

    #[test]
    fn format_start_time_parses_a_negative_decimal_exactly() {
        let mut value = base_probe();
        value["format"]["start_time"] = serde_json::json!("-0.500000");
        let probe = parse_value(value).unwrap();
        assert_eq!(probe.format_start_time, Rational::new(-1, 2));
    }

    #[test]
    fn format_start_time_parses_zero_exactly() {
        let mut value = base_probe();
        value["format"]["start_time"] = serde_json::json!("0.000000");
        let probe = parse_value(value).unwrap();
        assert_eq!(probe.format_start_time, Rational::new(0, 1));
    }

    #[test]
    fn format_start_time_is_none_when_the_field_is_absent() {
        let probe = parse_value(base_probe()).unwrap();
        assert_eq!(probe.format_start_time, None);
    }

    #[test]
    fn format_start_time_is_none_for_an_empty_string() {
        let mut value = base_probe();
        value["format"]["start_time"] = serde_json::json!("");
        let probe = parse_value(value).unwrap();
        assert_eq!(probe.format_start_time, None);
    }

    #[test]
    fn format_start_time_is_none_for_the_literal_n_a() {
        let mut value = base_probe();
        value["format"]["start_time"] = serde_json::json!("N/A");
        let probe = parse_value(value).unwrap();
        assert_eq!(probe.format_start_time, None);
    }

    #[test]
    fn format_start_time_non_numeric_text_becomes_none_without_failing_the_parse() {
        let mut value = base_probe();
        value["format"]["start_time"] = serde_json::json!("not-a-number");
        let probe = parse_value(value).unwrap();
        assert_eq!(probe.format_start_time, None);
    }

    #[test]
    fn the_end_of_the_container_is_its_length_behind_its_start() {
        for (start, length, end) in [
            (Some("9.5"), Some("60.25"), Some("69.75")),
            (Some("-0.5"), Some("60"), Some("59.5")),
            (None, Some("60"), Some("60")),
            (Some("9.5"), None, None),
            (Some("9.5"), Some("N/A"), None),
        ] {
            let mut value = base_probe();
            let text = |text: Option<&str>| text.map(serde_json::Value::from).unwrap_or_default();
            value["format"]["start_time"] = text(start);
            value["format"]["duration"] = text(length);
            let probe = parse_value(value).unwrap();
            assert_eq!(
                probe.format_end_time,
                end.map(seconds),
                "{start:?} {length:?}"
            );
            // The page does not get it.
            let page = serde_json::to_value(&probe).unwrap();
            assert!(page.get("formatEndTime").is_none());
        }
    }

    #[test]
    fn the_audio_ends_with_its_stream_or_else_with_the_container() {
        let mut value = base_probe();
        value["streams"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "index": 3, "codec_type": "audio", "codec_name": "aac", "sample_rate": "44100",
                "channels": 2
            }));
        let mut probe = parse_value(value).unwrap();
        probe.format_end_time = Some(seconds("70"));
        let mut end = |format: &str, start: Option<&str>, length: Option<&str>| {
            probe.format_names = vec![format.to_owned()];
            let audio = probe.audio.as_mut().unwrap();
            audio.start_time = start.map(seconds);
            audio.duration = length.map(seconds);
            probe.audio_end()
        };
        assert_eq!(
            end("mpegts", Some("10"), Some("50.5")),
            Some(seconds("60.5"))
        );
        assert_eq!(end("mpegts", None, Some("50.5")), Some(seconds("70")));
        assert_eq!(end("matroska", Some("10"), None), Some(seconds("70")));
        // The length in the metadata of an FLV can be wrong.
        assert_eq!(end("flv", Some("10"), Some("50.5")), None);
        // Without a length of the container too, and for a source without audio.
        assert_eq!(end("mpegts", Some("10"), None), Some(seconds("70")));
        probe.format_end_time = None;
        assert_eq!(probe.audio_end(), None);
        probe.audio = None;
        assert_eq!(probe.audio_end(), None);
    }

    #[test]
    fn serializes_pts_and_tick_metadata_as_decimal_strings() {
        let mut raw = base_probe();
        raw["streams"][0]["nb_frames"] = serde_json::json!("300");
        raw["format"]["start_time"] = serde_json::json!("9.976780");
        raw["streams"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "index": 7,
                "codec_type": "audio",
                "codec_name": "aac",
                "sample_rate": "48000",
                "channels": 2,
                "disposition": {"default": 1, "attached_pic": 0}
            }));
        let probe = parse_value(raw).unwrap();
        assert_eq!(
            probe.reported_frame_count,
            Some(FrameCount::new(300).unwrap())
        );
        let value = serde_json::to_value(probe).unwrap();
        assert_eq!(value["videoStartPts"], "-1800");
        assert_eq!(value["videoDurationTicks"], "900000");
        assert_eq!(value["reportedFrameCount"], "300");
        // Pin the cross-IPC wire shape for both new fields: `formatStartTime` crosses as the
        // same `{"n":...,"d":...}` object every other `Rational` field uses, and the audio
        // stream index crosses under the key `index`.
        assert_eq!(
            value["formatStartTime"],
            serde_json::json!({"n": 498_839, "d": 50_000})
        );
        assert_eq!(value["audio"]["index"], 7);
        assert!(value.get("frameCount").is_none());
        assert!(value.get("isVfr").is_none());

        // An absent `format.start_time` serializes as JSON `null`: the field carries no
        // `skip_serializing_if`, so the key is always present on the wire.
        let without_start_time = parse_value(base_probe()).unwrap();
        let value = serde_json::to_value(without_start_time).unwrap();
        assert_eq!(value["formatStartTime"], serde_json::Value::Null);
    }

    // -- the bounded runner -------------------------------------------------------------------

    #[test]
    fn a_run_that_hit_the_deadline_reports_a_timeout_and_keeps_what_was_written() {
        let run = ProbeRun {
            end: ProbeEnd::TimedOut,
            stdout: b"{".to_vec(),
            stderr: b"the share stopped answering".to_vec(),
        };

        let error = finish_probe_run(run, Duration::from_secs(30)).unwrap_err();

        // The truncated stdout is not parsed at all. A killed probe answered nothing, and
        // reporting a parse failure would name the wrong cause.
        match error {
            ProbeError::TimedOut { timeout, stderr } => {
                assert_eq!(timeout, Duration::from_secs(30));
                assert_eq!(stderr, b"the share stopped answering");
            }
            other => panic!("expected a timeout, got {other:?}"),
        }
    }

    #[test]
    fn a_run_that_exited_unsuccessfully_still_reports_the_process_failure() {
        let run = ProbeRun {
            end: ProbeEnd::Exited(ProbeExit {
                code: Some(1),
                success: false,
            }),
            stdout: Vec::new(),
            stderr: b"invalid data".to_vec(),
        };

        let error = finish_probe_run(run, PROBE_TIMEOUT).unwrap_err();

        assert!(matches!(
            error,
            ProbeError::ProcessFailed { code: Some(1), .. }
        ));
    }

    #[test]
    fn a_successful_run_parses_its_captured_stdout() {
        let run = ProbeRun {
            end: ProbeEnd::Exited(ProbeExit {
                code: Some(0),
                success: true,
            }),
            stdout: serde_json::to_vec(&base_probe()).unwrap(),
            stderr: Vec::new(),
        };

        let probe = finish_probe_run(run, PROBE_TIMEOUT).unwrap();

        assert_eq!(probe.video_stream_index, 2);
    }

    #[test]
    fn a_run_that_exits_on_its_own_captures_both_streams() {
        // The test binary itself, run with an argument its harness rejects: a deterministic,
        // immediate, non-zero exit on every platform this crate targets, with no shell and no
        // dependency on ffprobe being installed. `capabilities::smoke` uses the same fixture.
        let program = std::env::current_exe().expect("the test binary has a path");

        let run = run_probe_process(
            &program,
            &[OsStr::new("--this-flag-does-not-exist")],
            Duration::from_secs(5),
            Duration::from_millis(10),
            None,
        )
        .expect("the test binary should spawn and exit quickly");

        let ProbeEnd::Exited(exit) = run.end else {
            panic!("the process exited on its own, got {:?}", run.end);
        };
        assert!(!exit.success);
    }

    #[cfg(unix)]
    #[test]
    fn a_drain_thread_that_does_not_start_kills_and_reaps_the_probe() {
        use crate::ffmpeg::capabilities::smoke::{pid_child, refused};

        // The second name refuses the stderr drain after the stdout drain started.
        for name in ["probe-stdout", "probe-stderr"] {
            let directory = crate::flv::test_support::TestDirectory::new();
            let pid_path = pid_child::pid_file(&directory.path, "shell");
            let _refusals = {
                let pid_path = pid_path.clone();
                refused::refuse(name, move || {
                    let _ = pid_child::await_pid(&pid_path);
                })
            };
            let arguments = pid_child::arguments(&pid_path);
            let arguments: Vec<&OsStr> = arguments.iter().map(OsStr::new).collect();

            let error = run_probe_process(
                Path::new(pid_child::SHELL),
                &arguments,
                Duration::from_secs(30),
                Duration::from_millis(10),
                None,
            )
            .expect_err("a drain thread that does not start fails the run");

            assert!(error.to_string().contains(name), "{error}");
            let pid = pid_child::wait_for_pid(&pid_path);
            assert!(
                !pid_child::is_known(pid),
                "the refused {name} left process {pid} behind"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_stalled_probe_is_killed_at_the_deadline_instead_of_waited_on() {
        // One process, no shell. A shell that forked would die on `Child::kill` while `sleep`
        // kept the inherited pipe write handles open, and the run would then wait for its two
        // threads for `READERS_WAIT` more, which the elapsed assertion below catches.
        let started = Instant::now();

        let run = run_probe_process(
            Path::new("/bin/sleep"),
            &[OsStr::new("10")],
            Duration::from_millis(200),
            Duration::from_millis(10),
            None,
        )
        .expect("the process should spawn and then be killed");

        let elapsed = started.elapsed();
        assert!(
            matches!(run.end, ProbeEnd::TimedOut),
            "a killed process reports no exit"
        );
        assert!(
            elapsed < Duration::from_secs(2),
            "expected the deadline to fire well before the ten-second sleep, took {elapsed:?}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_stalled_probe_is_killed_at_the_deadline_instead_of_waited_on() {
        // `cmd.exe` stands in for a launcher, as the `ffprobe` of a scoop installation is one. It
        // starts `ping`, which runs for about nineteen seconds and needs no tool outside a default
        // install, and it waits for it. The kill must end both (ADR 093): a `ping` that is left
        // keeps the inherited pipe write handles open, and the drain joins then block for that full
        // runtime.
        let started = Instant::now();

        let run = run_probe_process(
            Path::new("cmd.exe"),
            &["/d", "/c", "ping -n 20 127.0.0.1"].map(OsStr::new),
            Duration::from_millis(200),
            Duration::from_millis(10),
            None,
        )
        .expect("the process should spawn and then be killed");

        let elapsed = started.elapsed();
        assert!(
            matches!(run.end, ProbeEnd::TimedOut),
            "a killed process reports no exit"
        );
        assert!(
            elapsed < Duration::from_secs(2),
            "expected the deadline to fire well before ping finishes, took {elapsed:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_program_that_holds_the_pipes_of_a_probe_does_not_hold_the_run() {
        // The shell ends at once, and `sleep` keeps the pipes that it inherited.
        let arguments = ["-c", "sleep 30 & echo answer"].map(OsStr::new);
        let started = Instant::now();
        let run = run_probe_process(
            Path::new("/bin/sh"),
            &arguments,
            Duration::from_millis(300),
            Duration::from_millis(10),
            None,
        )
        .unwrap();
        assert!(matches!(run.end, ProbeEnd::TimedOut), "{:?}", run.end);
        let (end, canceled) = run_and_cancel(Path::new("/bin/sh"), &arguments);
        assert!(matches!(end, ProbeEnd::Canceled), "{end:?}");
        assert!(canceled < Duration::from_secs(10), "{canceled:?}");
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    /// Run `program` under a 30-second deadline, and set its cancel flag from another thread
    /// after 150 ms. Returns how the run ended and how long it took.
    fn run_and_cancel(program: &Path, args: &[&OsStr]) -> (ProbeEnd, Duration) {
        let cancel = AtomicBool::new(false);
        let started = Instant::now();
        let run = thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(150));
                cancel.store(true, Ordering::SeqCst);
            });
            run_probe_process(
                program,
                args,
                PROBE_TIMEOUT,
                Duration::from_millis(10),
                Some(&cancel),
            )
            .expect("the process should spawn and then be killed")
        });
        (run.end, started.elapsed())
    }

    #[cfg(unix)]
    #[test]
    fn a_canceled_probe_is_killed_at_once_instead_of_waiting_for_the_deadline() {
        // The probe of an export output runs under the export's cancel flag. A share that stopped
        // answering holds ffprobe for the whole deadline, and an application quit waits only five
        // seconds (ADR 017), so the flag has to end the child, not only the wait for it. One
        // process, no shell, for the reason the deadline test above gives.
        let (end, elapsed) = run_and_cancel(Path::new("/bin/sleep"), &[OsStr::new("10")]);

        assert!(matches!(end, ProbeEnd::Canceled), "{end:?}");
        assert!(
            elapsed < Duration::from_secs(2),
            "expected the cancel to end the ten-second sleep at once, took {elapsed:?}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_canceled_probe_is_killed_at_once_instead_of_waiting_for_the_deadline() {
        // The Windows twin of the test above, with the process of the Windows deadline test.
        let (end, elapsed) = run_and_cancel(
            Path::new("cmd.exe"),
            &["/d", "/c", "ping -n 20 127.0.0.1"].map(OsStr::new),
        );

        assert!(matches!(end, ProbeEnd::Canceled), "{end:?}");
        assert!(
            elapsed < Duration::from_secs(2),
            "expected the cancel to end ping at once, took {elapsed:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_media_probe_stops_on_the_cancel_flag_and_reports_the_cancel() {
        // The re-probe of an export runs under the flag of the run. The program here ignores
        // the arguments of ffprobe and waits, as an ffprobe that a share holds does: `exec`
        // keeps it one process, so the kill reaches it. A Windows twin is not written, because
        // no Windows program that is always present ignores these arguments. The
        // `run_probe_process` twins cover the kill there.
        use std::os::unix::fs::PermissionsExt;

        let directory = std::env::temp_dir().join(format!(
            "quipclip-probe-cancel-{}-{}",
            std::process::id(),
            crate::commands::next_run_id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let program = directory.join("stalled-ffprobe");
        std::fs::write(&program, "#!/bin/sh\nexec /bin/sleep 10\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let cancel = AtomicBool::new(false);
        let started = Instant::now();

        let result = thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(150));
                cancel.store(true, Ordering::SeqCst);
            });
            probe_media_until_canceled(&program, Path::new("/media/source.mp4"), &cancel)
        });
        let elapsed = started.elapsed();
        let _ = std::fs::remove_dir_all(&directory);

        assert!(matches!(result, Err(ProbeError::Canceled)), "{result:?}");
        assert!(
            elapsed < Duration::from_secs(2),
            "expected the cancel to end the stalled probe at once, took {elapsed:?}"
        );
    }

    #[test]
    fn a_canceled_run_reports_the_cancel_and_parses_nothing() {
        // What the child wrote before it was killed is not an answer, as for a timeout.
        let run = ProbeRun {
            end: ProbeEnd::Canceled,
            stdout: br#"{"streams":[{"codec_type":"audio"}]}"#.to_vec(),
            stderr: Vec::new(),
        };
        assert!(matches!(
            finish_probe_run_with(run, PROBE_TIMEOUT, parse_output_audio_json),
            Err(ProbeError::Canceled)
        ));
    }

    #[test]
    fn an_unset_cancel_flag_lets_the_probe_run_to_its_own_exit() {
        let program = std::env::current_exe().expect("the test binary has a path");
        let cancel = AtomicBool::new(false);

        let run = run_probe_process(
            &program,
            &[OsStr::new("--this-flag-does-not-exist")],
            Duration::from_secs(5),
            Duration::from_millis(10),
            Some(&cancel),
        )
        .expect("the test binary should spawn and exit quickly");

        assert!(matches!(run.end, ProbeEnd::Exited(_)), "{:?}", run.end);
    }

    // -- the extent of the source audio stream -------------------------------------------------

    /// The base probe with one audio stream whose fields are `audio`, merged over an index and a
    /// codec type.
    fn probe_with_audio_stream(audio: Value) -> MediaProbe {
        let mut value = base_probe();
        let mut stream = serde_json::json!({ "index": 1, "codec_type": "audio" });
        for (key, field) in audio.as_object().unwrap() {
            stream[key] = field.clone();
        }
        value["streams"].as_array_mut().unwrap().push(stream);
        parse_value(value).unwrap()
    }

    #[test]
    fn the_audio_extent_is_exact_from_its_ticks_and_its_time_base() {
        // An audio stream that starts 0.3 s late and runs 129.7 s, at 44100 Hz: the ticks give
        // the exact values, whatever the rounded decimals say.
        let audio = probe_with_audio_stream(serde_json::json!({
            "time_base": "1/44100",
            "start_pts": 13230,
            "start_time": "0.299999",
            "duration_ts": 5719770,
            "duration": "129.699999"
        }))
        .audio
        .unwrap();
        assert_eq!(audio.start_time, Some(seconds("0.3")));
        assert_eq!(audio.duration, Some(seconds("129.7")));
    }

    #[test]
    fn the_audio_extent_falls_back_to_the_decimals_and_then_to_the_duration_tag() {
        // Without ticks, the decimals.
        let audio = probe_with_audio_stream(serde_json::json!({
            "time_base": "1/1000",
            "start_time": "0.300000",
            "duration": "129.000000"
        }))
        .audio
        .unwrap();
        assert_eq!(audio.start_time, Some(seconds("0.3")));
        assert_eq!(audio.duration, Some(seconds("129")));

        // The shape the `matroska` demuxer gives, copied from the measured late-audio source: no
        // stream duration, and a tag that holds the end of the track, 0.3 s + 129.721 s.
        let audio = probe_with_audio_stream(serde_json::json!({
            "time_base": "1/1000",
            "start_pts": 300,
            "start_time": "0.300000",
            "duration_ts": "N/A",
            "duration": "N/A",
            "tags": { "DURATION": "00:02:10.021000000" }
        }))
        .audio
        .unwrap();
        assert_eq!(audio.start_time, Some(seconds("0.3")));
        assert_eq!(audio.duration, Some(seconds("129.721")));

        // A tag is an end, so with no start it places nothing and gives no length.
        let audio = probe_with_audio_stream(serde_json::json!({
            "time_base": "1/1000",
            "start_time": "N/A",
            "tags": { "DURATION": "00:02:10.021000000" }
        }))
        .audio
        .unwrap();
        assert_eq!(audio.start_time, None);
        assert_eq!(audio.duration, None);
    }

    #[test]
    fn a_missing_or_malformed_audio_extent_reads_as_unknown_and_never_fails_the_probe() {
        // The import needs the video stream only. An audio field this probe did not read before
        // must not refuse a file that imported before.
        for audio in [
            serde_json::json!({}),
            serde_json::json!({ "start_pts": "abc", "duration_ts": [1], "time_base": "1/44100" }),
            serde_json::json!({ "start_pts": 0, "time_base": "0/1", "duration_ts": 10 }),
            serde_json::json!({ "start_time": "N/A", "duration": "-1.000000" }),
            serde_json::json!({ "tags": { "DURATION": "2:09" } }),
            serde_json::json!({ "tags": { "DURATION": "00:02:x9.000000000" } }),
        ] {
            let audio = probe_with_audio_stream(audio.clone()).audio.unwrap();
            assert_eq!(audio.start_time, None, "{audio:?}");
            assert_eq!(audio.duration, None, "{audio:?}");
        }
    }

    #[test]
    fn the_duration_tag_parses_hours_minutes_and_exact_seconds() {
        assert_eq!(
            parse_tag_duration(Some("01:02:03.500000000")),
            Some(seconds("3723.5"))
        );
        assert_eq!(parse_tag_duration(Some("00:00:05")), Some(seconds("5")));
        for refused in ["", "5.0", "1:2:3:4", ":00:05.0", "00:-1:05.0", "00:00:.5"] {
            assert_eq!(parse_tag_duration(Some(refused)), None, "{refused:?}");
        }
    }

    #[test]
    fn the_audio_extent_is_not_on_the_import_wire() {
        // Only the export reads it. The interface's validator and types know nothing of it.
        let probe = probe_with_audio_stream(serde_json::json!({
            "time_base": "1/44100",
            "start_pts": 13230,
            "duration_ts": 5719770
        }));
        let value = serde_json::to_value(&probe).unwrap();
        let audio = value["audio"].as_object().unwrap();
        assert!(!audio.contains_key("startTime"));
        assert!(!audio.contains_key("duration"));
        assert!(!audio.contains_key("taggedEnd"));
        assert!(!audio.contains_key("channelLayout"));
        assert!(!audio.contains_key("holdsNoPackets"));
        assert_eq!(value["audio"]["index"], 1);
    }

    #[test]
    fn a_read_without_a_packet_marks_the_stream_only_when_the_container_does_not_record_audio() {
        let audio = |fields: Value| probe_with_audio_stream(fields).audio.unwrap();
        // The Matroska track of ADR 014 measurement 26: no count, and a tag of zero.
        let mut empty = audio(serde_json::json!({
            "time_base": "1/1000",
            "start_pts": 0,
            "duration_ts": 120_000,
            "tags": { "DURATION": "00:00:00.000000000" }
        }));
        assert_eq!(empty.reported_packets, None);
        assert!(empty.take_no_packet());
        assert!(empty.holds_no_packets);
        // A track with audio: a positive tag, or a count in the index of an MP4 file.
        for fields in [
            serde_json::json!({ "time_base": "1/1000", "tags": { "DURATION": "00:02:00.021000000" } }),
            serde_json::json!({ "time_base": "1/48000", "nb_frames": "5626" }),
        ] {
            let mut recorded = audio(fields.clone());
            assert!(!recorded.take_no_packet(), "{fields}");
            assert!(!recorded.holds_no_packets, "{fields}");
        }
        // A count of zero, or one that does not parse, records nothing.
        for count in ["0", "N/A", "x"] {
            let mut stream = audio(serde_json::json!({ "nb_frames": count }));
            assert!(stream.take_no_packet(), "{count}");
        }
        assert_eq!(
            audio(serde_json::json!({ "nb_frames": "5626" })).reported_packets,
            Some(5626)
        );
    }

    #[test]
    fn the_channel_layout_is_the_name_ffprobe_gives_and_unknown_reads_as_none() {
        for (reported, expected) in [
            (serde_json::json!("stereo"), Some("stereo")),
            (serde_json::json!("5.1(side)"), Some("5.1(side)")),
            (serde_json::json!("unknown"), None),
            (serde_json::json!(""), None),
            (Value::Null, None),
        ] {
            let audio = probe_with_audio_stream(serde_json::json!({
                "channels": 2,
                "channel_layout": reported
            }))
            .audio
            .unwrap();
            assert_eq!(audio.channel_layout.as_deref(), expected, "{reported:?}");
            assert!(!audio.holds_no_packets);
        }
    }

    // -- the first packet of the source audio stream ------------------------------------------

    fn parse_first_packet(value: Value) -> Option<FirstAudioPacket> {
        parse_first_packet_json(&serde_json::to_vec(&value).unwrap()).unwrap()
    }

    #[test]
    fn the_first_packet_is_its_pts_in_the_time_base_its_position_and_the_id_of_its_stream() {
        // The answers ffprobe 9.0.2 wrote for sources whose audio starts 60 s after the video:
        // Matroska at 1/1000 without stream ids, MPEG-TS at 1/90000 with its program and the PID,
        // MPEG-PS with its stream id, and MP4 at 1/48000.
        let matroska = parse_first_packet(serde_json::json!({
            "packets": [{ "pts": 59979, "pos": "137779244", "side_data_list": [{}] }],
            "programs": [],
            "stream_groups": [],
            "streams": [{ "time_base": "1/1000" }]
        }));
        assert_eq!(
            matroska,
            Some(FirstAudioPacket {
                time: Some(seconds("59.979")),
                position: Some(137_779_244),
                stream_id: None,
            })
        );
        let transport = parse_first_packet(serde_json::json!({
            "packets": [{ "pts": 5524080, "pos": "141608932", "side_data_list": [{}] }],
            "programs": [{ "streams": [{ "id": "0x101", "time_base": "1/90000" }] }],
            "stream_groups": [],
            "streams": [{ "id": "0x101", "time_base": "1/90000" }]
        }));
        assert_eq!(
            transport,
            Some(FirstAudioPacket {
                time: Rational::new(5_524_080, 90_000),
                position: Some(141_608_932),
                stream_id: Some(0x101),
            })
        );
        let program = parse_first_packet(serde_json::json!({
            "packets": [{ "pts": 5447098, "pos": "48171022" }],
            "programs": [],
            "stream_groups": [],
            "streams": [{ "id": "0x1c0", "time_base": "1/90000" }]
        }))
        .unwrap();
        assert_eq!(program.stream_id, Some(0x1c0));
        let mp4 = parse_first_packet(serde_json::json!({
            "packets": [{ "pts": 2878976 }],
            "streams": [{ "time_base": "1/48000" }]
        }))
        .unwrap();
        assert_eq!(mp4.time, Rational::new(2_878_976, 48_000));
        assert_eq!(mp4.position, None);
        // The priming of an encoder puts the first packet before zero.
        let primed = parse_first_packet(serde_json::json!({
            "packets": [{ "pts": -1024 }],
            "streams": [{ "time_base": "1/48000" }]
        }))
        .unwrap();
        assert_eq!(primed.time, Rational::new(-1024, 48_000));
    }

    #[test]
    fn an_answer_without_a_packet_reads_as_none_only_when_it_lists_the_stream() {
        // The answer ffprobe 9.0.2 wrote for a Matroska track that holds no packets.
        for answer in [
            serde_json::json!({
                "packets": [],
                "programs": [],
                "stream_groups": [],
                "streams": [{ "time_base": "1/1000" }]
            }),
            serde_json::json!({ "streams": [{ "id": "0x101", "time_base": "1/1000" }] }),
        ] {
            assert_eq!(parse_first_packet(answer.clone()), None, "{answer}");
        }
        // The answer for an index that names no stream lists none. It says nothing about the
        // packets of the stream the caller means.
        for answer in [
            serde_json::json!({ "packets": [], "programs": [], "stream_groups": [], "streams": [] }),
            serde_json::json!({}),
        ] {
            assert!(
                matches!(
                    parse_first_packet_json(&serde_json::to_vec(&answer).unwrap()),
                    Err(ProbeParseError::Invalid(ProbeDataError::MissingField {
                        field: "streams"
                    }))
                ),
                "{answer}"
            );
        }
        assert!(matches!(
            parse_first_packet_json(b"{"),
            Err(ProbeParseError::Json(_))
        ));
    }

    #[test]
    fn an_answer_without_a_packet_counts_only_when_ffprobe_reported_no_error() {
        let packet = FirstAudioPacket {
            time: Some(seconds("59.979")),
            position: None,
            stream_id: None,
        };
        // A packet is an answer whatever stderr holds.
        assert_eq!(
            first_packet_answer(Some(packet), b"[h264] error\n".to_vec()).unwrap(),
            Some(packet)
        );
        for stderr in [&b""[..], b"\n", b" \r\n\t"] {
            assert_eq!(first_packet_answer(None, stderr.to_vec()).unwrap(), None);
        }
        // What ffprobe 9.0.2 wrote for a Matroska file cut off before its first audio packet.
        let stderr = b"[matroska,webm @ 0x7ac1040000] File ended prematurely\n".to_vec();
        match first_packet_answer(None, stderr.clone()) {
            Err(ProbeError::Parse {
                source: ProbeParseError::Invalid(ProbeDataError::MissingField { field }),
                stderr: reported,
            }) => {
                assert_eq!(field, "packets");
                assert_eq!(reported, stderr);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_packet_field_that_does_not_parse_reads_as_none_and_keeps_the_others() {
        let time_base = |value: Value| serde_json::json!([{ "id": "0x101", "time_base": value }]);
        for (packet, streams) in [
            (serde_json::json!({}), time_base("1/1000".into())),
            (
                serde_json::json!({ "pts": "N/A" }),
                time_base("1/1000".into()),
            ),
            (
                serde_json::json!({ "pts": "x" }),
                time_base("1/1000".into()),
            ),
            (serde_json::json!({ "pts": 12 }), time_base("0/1".into())),
            (
                serde_json::json!({ "pts": 12 }),
                serde_json::json!([{ "id": "0x101" }]),
            ),
        ] {
            let answer = serde_json::json!({ "packets": [packet], "streams": streams });
            let packet = parse_first_packet(answer.clone()).unwrap();
            assert_eq!(packet.time, None, "{answer}");
            assert_eq!(packet.stream_id, Some(0x101), "{answer}");
        }
        for position in [
            serde_json::json!("N/A"),
            serde_json::json!("-1"),
            serde_json::json!("x"),
        ] {
            let packet = parse_first_packet(serde_json::json!({
                "packets": [{ "pts": 12, "pos": position }],
                "streams": [{ "time_base": "1/1000" }]
            }))
            .unwrap();
            assert_eq!(packet.position, None, "{position}");
            assert_eq!(packet.time, Some(seconds("0.012")));
        }
    }

    #[test]
    fn a_stream_id_parses_as_ffprobe_writes_it_and_nothing_else() {
        assert_eq!(parse_stream_id(Some("0x101")), Some(0x101));
        assert_eq!(parse_stream_id(Some("0x1c0")), Some(0x1c0));
        assert_eq!(parse_stream_id(Some("257")), Some(257));
        for refused in ["", "0x", "0xg1", "-1", "1.5", "a:1", "0x100000000"] {
            assert_eq!(parse_stream_id(Some(refused)), None, "{refused:?}");
        }
        assert_eq!(parse_stream_id(None), None);
    }

    #[test]
    fn the_sample_rate_is_read_from_the_stream_with_the_id_and_only_a_positive_rate_counts() {
        // The answer ffprobe 9.0.2 wrote for an MPEG-TS source with AAC 60 s late, read from the
        // position of its first audio packet: the stream appears in its program too.
        let answer = serde_json::json!({
            "programs": [{ "streams": [{ "id": "0x101", "sample_rate": "48000" }] }],
            "stream_groups": [],
            "streams": [{ "id": "0x101", "sample_rate": "48000" }]
        });
        let parse = |value: &Value, id| {
            parse_sample_rate_json(&serde_json::to_vec(value).unwrap(), id).unwrap()
        };
        assert_eq!(parse(&answer, 0x101), Some(48_000));
        // Another stream's rate is not this stream's.
        assert_eq!(parse(&answer, 0x100), None);
        for streams in [
            serde_json::json!([]),
            serde_json::json!([{ "id": "0x101" }]),
            serde_json::json!([{ "id": "0x101", "sample_rate": "0" }]),
            serde_json::json!([{ "id": "0x101", "sample_rate": "-48000" }]),
            serde_json::json!([{ "id": "0x101", "sample_rate": "N/A" }]),
            serde_json::json!([{ "id": "0x101", "sample_rate": "4294967296" }]),
            serde_json::json!([{ "sample_rate": "48000" }]),
        ] {
            assert_eq!(
                parse(&serde_json::json!({ "streams": streams }), 0x101),
                None,
                "{streams}"
            );
        }
        assert!(matches!(
            parse_sample_rate_json(b"{", 0x101),
            Err(ProbeParseError::Json(_))
        ));
    }

    /// The lines of ffprobe for the frames of `csv`: for each line `<pts_time>,<nb_samples>`, a
    /// stereo frame in `fltp` with a byte position. The line keeps what follows these two values.
    /// Each other line stays as it is.
    fn frame_lines(csv: &str) -> String {
        let line = |line: &str| {
            let (time, rest) = line.split_once(',')?;
            let end = rest.find([',', '\r', '\n']).unwrap_or(rest.len());
            let (samples, rest) = rest.split_at(end);
            Some(format!("{time},0,fltp,{samples},2,stereo{rest}"))
        };
        csv.split_inclusive('\n')
            .map(|text| line(text).unwrap_or_else(|| text.to_owned()))
            .collect()
    }

    /// A fold at `sample_rate` that counts each frame, with the minimum gap of the export, 0.1 s.
    fn fold_at(sample_rate: u32) -> Result<FrameFold, ProbeParseError> {
        let every_time = (None, Rational::new(1_000_000_000, 1).unwrap());
        let counted = CountedRanges::new(&[every_time]).unwrap();
        FrameFold::new(
            sample_rate,
            seconds("0.1"),
            counted,
            formats_at(sample_rate),
        )
    }

    /// The fold of the formats at `sample_rate` for a range that holds no last Out point.
    fn formats_at(sample_rate: u32) -> FormatFold {
        FormatFold::new(sample_rate, seconds("1000000"), &[]).unwrap()
    }

    /// What one run of the read of the audio gaps makes of the lines `csv` at `sample_rate`.
    fn run_of_lines(csv: &str, sample_rate: u32) -> Result<RangeFrames, ProbeParseError> {
        read_frame_lines(csv.as_bytes(), fold_at(sample_rate)?, |_| {})
    }

    /// The answer of a read with the one run `run`.
    fn answer_of(run: RangeFrames) -> Result<AudioFrames, ProbeParseError> {
        run.found.into_frames(vec![run.formats])
    }

    /// The gaps of [`frames_of`].
    fn gaps_of(csv: &str, sample_rate: u32) -> Vec<AudioGap> {
        frames_of(csv, sample_rate).gaps
    }

    /// The answer of a read whose one run gives the frames of `csv` ([`frame_lines`]), without the
    /// formats.
    fn frames_of(csv: &str, sample_rate: u32) -> AudioFrames {
        let run = run_of_lines(&frame_lines(csv), sample_rate).unwrap();
        without_formats(answer_of(run).unwrap())
    }

    fn without_formats(frames: AudioFrames) -> AudioFrames {
        AudioFrames {
            formats: Vec::new(),
            ..frames
        }
    }

    #[test]
    fn the_end_is_the_end_of_the_last_frame_after_the_frames_join() {
        // The last frame starts at 9.984 s and lasts 1024 samples at 48000 Hz.
        let csv = "9.920000,1024\n9.941000,1024\n9.963000,1024\n9.984000,1024\n";
        assert_eq!(
            frames_of(csv, 48_000).end,
            Some(
                seconds("9.984")
                    .add(Rational::new(1024, 48_000).unwrap())
                    .unwrap()
            )
        );
        // Frames that arrive out of order: the end is that of the latest stretch, not of the last
        // line.
        assert_eq!(
            frames_of("5,1000\n1,1000\n", 1000),
            AudioFrames {
                gaps: vec![gap(None, "1"), gap(Some("2"), "5")],
                fine_gaps: vec![gap(None, "1"), gap(Some("2"), "5")],
                end: Some(seconds("6")),
                longest_frame: Some(seconds("1")),
                formats: vec![],
            }
        );
        // An answer without frames has no end, and frames without a place have no length.
        assert_eq!(frames_of("", 48_000), AudioFrames::default());
        assert_eq!(frames_of("N/A,1000\n", 1000), AudioFrames::default());
    }

    #[test]
    fn the_fine_gaps_show_the_gaps_that_the_bound_joins_and_not_the_rounding_of_milliseconds() {
        // Frames of 1024 samples at 48000 Hz timed to the millisecond, as Matroska and FLV store
        // them, with a hole of 85 ms after the second frame and one of 0.5 s later.
        let csv = "10.000,1024\n10.021,1024\n10.128,1024\n10.149,1024\n11.000,1024\n";
        let frames = frames_of(csv, 48_000);
        // The bound joins the frames across 0.1 s, so it sees only the hole of 0.5 s.
        assert_eq!(
            frames.gaps,
            vec![
                gap(None, "10"),
                AudioGap {
                    from: Some(
                        seconds("10.149")
                            .add(Rational::new(1024, 48_000).unwrap())
                            .unwrap()
                    ),
                    to: seconds("11"),
                }
            ]
        );
        // The fine gaps join only across 2 ms: the 1/3 ms of rounding between the first two
        // frames is no gap, and the hole of 85 ms is one.
        assert_eq!(frames.fine_gaps.len(), 3);
        assert_eq!(
            frames.fine_gaps[1],
            AudioGap {
                from: Some(
                    seconds("10.021")
                        .add(Rational::new(1024, 48_000).unwrap())
                        .unwrap()
                ),
                to: seconds("10.128"),
            }
        );
        assert_eq!(frames.longest_frame, Rational::new(1024, 48_000));
        // The longest frame is the longest line.
        assert_eq!(
            frames_of("0,1024\n0.5,2048\n", 48_000).longest_frame,
            Rational::new(2048, 48_000)
        );
    }

    fn gap(from: Option<&str>, to: &str) -> AudioGap {
        AudioGap {
            from: from.map(seconds),
            to: seconds(to),
        }
    }

    #[test]
    fn frames_without_a_gap_leave_only_the_stretch_in_front_of_the_first_frame() {
        // Frames of 1024 samples at 48000 Hz, as ffprobe 9.0.2 timed them in a Matroska source,
        // to the millisecond: each frame ends a third of a millisecond after the next one starts.
        let csv = "9.920000,1024\n9.941000,1024\n9.963000,1024\n9.984000,1024\n";
        assert_eq!(gaps_of(csv, 48_000), vec![gap(None, "9.92")]);
        assert_eq!(gaps_of("", 48_000), vec![]);
        // Lines that end in a carriage return, as on Windows.
        assert_eq!(
            gaps_of("1,1000\r\n3,1000\r\n", 1000),
            vec![gap(None, "1"), gap(Some("2"), "3")]
        );
        // An AC-3 frame carries side data, and ffprobe 9.0.2 writes an empty field for it.
        assert_eq!(
            gaps_of("0.000000,1280,\n0.029000,1536,\n0.061000,1536,\n", 48_000),
            vec![gap(None, "0")]
        );
    }

    #[test]
    fn a_frame_lasts_its_samples_and_not_the_length_of_its_packet() {
        // ffprobe 9.0.2 on an MP4 copy of a source whose audio stops at 10.0055 s and resumes at
        // 100.011 s. The packet in front of the gap lasts 90 s in the file, and it decodes to 1024
        // samples. The second read lands on that packet again.
        let csv = "9.962500,16\n9.962833,1024\n9.984167,1024\n9.984167,1024\n\
                   100.011000,1024\n100.032333,1024\n";
        let end = seconds("9.984167")
            .add(Rational::new(1024, 48_000).unwrap())
            .unwrap();
        assert_eq!(
            gaps_of(csv, 48_000),
            vec![
                gap(None, "9.9625"),
                AudioGap {
                    from: Some(end),
                    to: seconds("100.011"),
                },
            ]
        );
    }

    #[test]
    fn a_gap_of_at_most_the_minimum_joins_its_frames() {
        // Frames of 1 s. 0.1 s between the first two joins them, and 0.2 s is a gap.
        assert_eq!(
            gaps_of("0,1000\n1.1,1000\n2.3,1000\n", 1000),
            vec![gap(None, "0"), gap(Some("2.1"), "2.3")]
        );
        // A frame without a sample count lasts no time.
        assert_eq!(
            gaps_of("5,N/A\n6,1000\n", 1000),
            vec![gap(None, "5"), gap(Some("5"), "6")]
        );
    }

    #[test]
    fn a_frame_without_a_timestamp_follows_the_frame_in_front_of_it() {
        // The AAC of an MPEG-TS source whose audio the analysis missed: only the first frame of
        // each PES packet has a timestamp. The two frames in front of the first timestamp end at
        // it, and a frame behind a frame starts where that one ends.
        let csv = "N/A,1000\nN/A,1000\n10,1000\nN/A,1000\nN/A,1000\n13,1000\n20,1000\nN/A,1000\n";
        assert_eq!(
            gaps_of(csv, 1000),
            vec![gap(None, "8"), gap(Some("14"), "20")]
        );
        // A timestamp in front of the start of the file.
        assert_eq!(
            gaps_of("-0.5,1000\n0.5,1000\n2,1000\n", 1000),
            vec![gap(None, "-0.5"), gap(Some("1.5"), "2")]
        );
        // Frames without a timestamp and nothing behind them have no place.
        assert_eq!(gaps_of("N/A,1000\nN/A,1000\n", 1000), vec![]);
    }

    #[test]
    fn the_frames_of_each_read_join_where_they_belong_in_time() {
        // The second read lands in front of the end of the first one and repeats two frames.
        assert_eq!(
            gaps_of(
                "10,1000\n11,1000\n12,1000\n11,1000\n12,1000\n30,1000\n",
                1000
            ),
            vec![gap(None, "10"), gap(Some("13"), "30")]
        );
        // The seek of an MPEG-TS source can land far in front of its target.
        assert_eq!(
            gaps_of("10,1000\n11,1000\n5,1000\n6,1000\n40,1000\n", 1000),
            vec![gap(None, "5"), gap(Some("7"), "10"), gap(Some("12"), "40")]
        );
    }

    #[test]
    fn a_line_of_a_frame_gives_the_six_values_of_ffprobe() {
        let line = |start: Option<&str>, has_position, samples, channels, layout| FrameLine {
            start: start.map(seconds),
            has_position,
            sample_format: Some("fltp"),
            samples,
            channels,
            layout,
        };
        let read = |text| FrameLine::parse(text).unwrap();
        // Lines of ffprobe 9.1.
        let surround = line(
            Some("0.027"),
            true,
            1536,
            Some(6),
            Some(Cow::Borrowed("5.1(side)")),
        );
        assert_eq!(read("0.027000,2338,fltp,1536,6,5.1(side)"), surround);
        // The empty fields that ffprobe 9.0.2 wrote for the side data of a frame of AC-3.
        assert_eq!(read("0.027000,2338,fltp,1536,6,5.1(side),"), surround);
        assert_eq!(read("0.027000,2338,fltp,1536,6,5.1(side),,"), surround);
        let stereo = Some(Cow::Borrowed("stereo"));
        assert_eq!(
            read("1.421333,N/A,fltp,1024,2,stereo"),
            line(Some("1.421333"), false, 1024, Some(2), stereo.clone())
        );
        assert_eq!(
            read("N/A,547,fltp,1024,2,stereo"),
            line(None, true, 1024, Some(2), stereo)
        );
        assert_eq!(
            read("0.000000,547,fltp,1024,4,4 channels (FL+FR+LFE+TC)"),
            line(
                Some("0"),
                true,
                1024,
                Some(4),
                Some(Cow::Borrowed("4 channels (FL+FR+LFE+TC)"))
            )
        );
        // What ffprobe does not know.
        let unknown = line(Some("0"), true, 0, None, None);
        assert_eq!(read("0.000000,78,fltp,N/A,0,unknown"), unknown);
        assert_eq!(read("0.000000,78,fltp,N/A,N/A,N/A"), unknown);
        for sample_format in ["N/A", "unknown"] {
            let text = format!("0,78,{sample_format},4096,2,stereo");
            assert_eq!(FrameLine::parse(&text).unwrap().sample_format, None);
        }
        // ffprobe writes a name with a comma or a quote between two quotes.
        for (field, name) in [
            ("\"2 channels (FL@a,b+FR)\"", "2 channels (FL@a,b+FR)"),
            ("\"a \"\"b\"\", c\"", "a \"b\", c"),
            ("\"\"\"\"", "\""),
        ] {
            for end in ["", ",", ",,"] {
                let text = format!("0,78,fltp,1024,2,{field}{end}");
                let found = FrameLine::parse(&text).unwrap().layout;
                assert_eq!(found.as_deref(), Some(name), "{text}");
            }
        }
    }

    #[test]
    fn an_answer_of_frames_that_cannot_be_read_fails() {
        let fails = |csv: &[u8], rate| {
            matches!(
                fold_at(rate).and_then(|fold| read_frame_lines(csv, fold, |_| {})),
                Err(ProbeParseError::Invalid(
                    ProbeDataError::InvalidFrames { .. }
                ))
            )
        };
        const FRAME: &str = "1.5,0,fltp,1024,2,stereo";
        assert!(!fails(FRAME.as_bytes(), 48_000));
        for csv in [
            "1.5\n",
            "1.5,1024\n",
            // ffprobe 4.4 knows no pts_time.
            "547,fltp,1024,2,stereo\n",
            "N/A,fltp,1024,2,stereo\n",
            "547,fltp,1024,2,stereo,\n",
            "1.5,0,fltp,1024,2\n",
            "1.5,0,fltp,1024,2,\n",
            "1.5,0,fltp,1024,2,,\n",
            "1.5,0,fltp,1024,2,\"\"\n",
            "1.5,0,fltp,1024,2,stereo,5\n",
            "1.5,0,fltp,1024,2,stereo,,5\n",
            "1.5,0,fltp,1024,2,\"a,b\n",
            "1.5,0,fltp,1024,2,\"a\"b\n",
            "1.5,0,fltp,1024,2,\"a\",5\n",
            "x,0,fltp,1024,2,stereo\n",
            "1.5.2,0,fltp,1024,2,stereo\n",
            ",0,fltp,1024,2,stereo\n",
            "1.5,x,fltp,1024,2,stereo\n",
            "1.5,-1,fltp,1024,2,stereo\n",
            "1.5,,fltp,1024,2,stereo\n",
            "1.5,0,fltp,-1,2,stereo\n",
            "1.5,0,fltp,1.5,2,stereo\n",
            "1.5,0,fltp,4294967296,2,stereo\n",
            "1.5,0,fltp,1024,x,stereo\n",
            "1.5,0,fltp,1024,-1,stereo\n",
        ] {
            assert!(fails(csv.as_bytes(), 48_000), "{csv:?}");
        }
        assert!(fails(FRAME.as_bytes(), 0));
        assert!(fails(&[FRAME.as_bytes(), b"\n\xff\n"].concat(), 48_000));
        // The limit counts the whole line with its line end. One byte more is no line.
        let line = |length: usize| {
            let mut line = FRAME.as_bytes().to_vec();
            line.resize(length, b',');
            line
        };
        for end in ["", "\n", "\r\n"] {
            let ended = |whole: usize| {
                let mut csv = line(whole - end.len());
                csv.extend_from_slice(end.as_bytes());
                if !end.is_empty() {
                    csv.extend_from_slice(FRAME.as_bytes());
                }
                csv
            };
            assert!(!fails(&ended(FRAME_LINE_LIMIT), 48_000), "{end:?}");
            assert!(fails(&ended(FRAME_LINE_LIMIT + 1), 48_000), "{end:?}");
        }
    }

    #[test]
    fn a_frame_counts_when_it_reaches_into_a_range() {
        let range = |start: Option<&str>, end| (start.map(seconds), seconds(end));
        let counted = CountedRanges::new(&[
            range(Some("40"), "50"),
            range(Some("20"), "25"),
            range(Some("24"), "30"),
        ])
        .unwrap();
        // The bounds of the request lie 1 microsecond outward.
        for (start, end, counts) in [
            ("0", "19.999998", false),
            ("0", "19.999999", false),
            ("0", "20", true),
            ("19.9999985", "19.9999995", true),
            ("22", "22", true),
            ("0", "100", true),
            ("30", "31", true),
            ("30.000001", "31", true),
            ("30.0000011", "31", false),
            ("31", "39.999999", false),
            ("31", "40", true),
            ("50.000001", "50.000001", true),
            ("50.000002", "60", false),
        ] {
            let reached = counted.reached_by(seconds(start), seconds(end));
            assert_eq!(reached, counts, "{start} {end}");
        }
        let from_the_start = CountedRanges::new(&[range(None, "10")]).unwrap();
        assert!(from_the_start.reached_by(seconds("-5"), seconds("-4")));
        assert!(!from_the_start.reached_by(seconds("10.1"), seconds("11")));
        let nothing = CountedRanges::new(&[]).unwrap();
        assert!(!nothing.reached_by(seconds("0"), seconds("1")));
    }

    #[test]
    fn the_frames_outside_of_the_counted_ranges_change_only_the_formats_and_the_progress() {
        // Frames of 1 s in the counted range from 20 s to 30 s, with a gap in it.
        let inside = "19.5,1000\n20.5,1000\n25,1000\n26,1000\n";
        // Frames in front of it and behind it: another length, gaps of their own, and frames
        // without a timestamp at the start of the answer.
        let whole =
            format!("N/A,900\nN/A,900\n8,1000\n9,1500\n12,7000\n{inside}35,2000\n40,1000\n");
        let read = |csv: &str| {
            let counted = CountedRanges::new(&[(Some(seconds("20")), seconds("30"))]).unwrap();
            let fold = FrameFold::new(1000, seconds("0.1"), counted, formats_at(1000)).unwrap();
            let mut ends = Vec::new();
            let lines = frame_lines(csv);
            let run = read_frame_lines(lines.as_bytes(), fold, |end| ends.push(end)).unwrap();
            (answer_of(run).unwrap(), ends)
        };
        let (short, short_ends) = read(inside);
        let (long, long_ends) = read(&whole);
        assert_eq!(short.gaps, vec![gap(None, "19.5"), gap(Some("21.5"), "25")]);
        assert_eq!(short.end, Some(seconds("27")));
        assert_eq!(short.longest_frame, Some(seconds("1")));
        assert_ne!(short.formats, long.formats);
        assert_eq!(without_formats(short), without_formats(long));
        assert_eq!((short_ends.len(), long_ends.len()), (4, 9));
        // Frames without a timestamp count one by one: the first one ends in front of the range.
        let (late, _) = read("N/A,900\nN/A,900\n20.5,1000\n");
        assert_eq!(late.gaps, vec![gap(None, "19.6")]);
        let (later, _) = read("N/A,900\nN/A,900\n21,1000\n");
        assert_eq!(later.gaps, vec![gap(None, "19.2")]);
    }

    #[test]
    fn a_frame_without_a_timestamp_starts_a_step_only_at_the_start_of_a_range() {
        // The two frames in front of the first timestamp end at it. The change at the second one
        // has its place there.
        let csv = "N/A,0,fltp,1000,2,stereo\nN/A,0,fltp,1000,1,mono\n10,0,fltp,1000,1,mono\n";
        let formats = run_of_lines(csv, 1000).unwrap().formats;
        let stereo = AudioLayout {
            name: Some("stereo".to_owned()),
            channels: Some(2),
        };
        let part = |start, end| [(seconds(start), seconds(end))];
        let formats = [formats];
        let layout_in = |start, end| source_layout(&formats, &stereo, &part(start, end));
        assert!(!layout_in("7", "8").varies);
        assert!(layout_in("8", "8.5").varies);
        assert!(!layout_in("10", "11").varies);
        assert_eq!(layout_in("10", "11").layout.channels, Some(1));
        for (start, end, holds) in [("8", "9", false), ("8.9", "9.1", true), ("9", "10", false)] {
            let part = part(start, end)[0];
            assert_eq!(holds_change(&formats, part), holds, "{start} {end}");
        }
        // Without a timestamp behind them, the frames have no place.
        let nothing = run_of_lines("N/A,0,fltp,1000,2,stereo\n", 1000).unwrap();
        assert_eq!(nothing.formats, RangeFormats::default());
    }

    #[test]
    fn the_frames_in_front_of_the_first_timestamp_take_no_memory_each() {
        // Frames of 1 s without a timestamp, then two of 0.5 s and one of 1 s.
        let frame = |samples: u32| format!("N/A,0,fltp,{samples},2,stereo");
        let counted = CountedRanges::new(&[(Some(seconds("10998.6")), seconds("20000"))]).unwrap();
        let mut fold = FrameFold::new(1000, seconds("0.1"), counted, formats_at(1000)).unwrap();
        for _ in 0..10_000 {
            fold.add_line(frame(1000).as_bytes()).unwrap();
        }
        for samples in [500, 500, 1000] {
            fold.add_line(frame(samples).as_bytes()).unwrap();
        }
        assert_eq!(fold.unplaced, [(1000, 10_000), (500, 2), (1000, 1)]);
        // They end at 11000 s. The first one that reaches into the range starts at 10998.5 s.
        fold.add_line(b"11000,0,fltp,1000,2,stereo").unwrap();
        let answer = answer_of(fold.finish().unwrap()).unwrap();
        assert_eq!(answer.gaps, [gap(None, "10998.5")]);
        assert_eq!(answer.end, Some(seconds("11001")));
        assert_eq!(answer.longest_frame, Some(seconds("1")));
        // The list has all of them, from 998 s on.
        let stereo = AudioLayout::default();
        for (start, end, alone) in [("900", "998", None), ("900", "998.1", Some(true))] {
            let part = (seconds(start), seconds(end));
            let found = source_layout(&answer.formats, &stereo, &[part]);
            assert_eq!(found.alone, alone, "{end}");
        }

        // More than a million entries fail. A frame like the one in front of it adds none.
        let mut fold = fold_at(1000).unwrap();
        fold.unplaced = vec![(1000, 1); MOST_AUDIO_GAPS];
        fold.add_line(frame(1000).as_bytes()).unwrap();
        let error = fold.add_line(frame(500).as_bytes()).unwrap_err();
        assert!(error.to_string().contains("do not go on"), "{error}");
    }

    #[test]
    fn a_time_without_a_byte_position_is_a_calculated_one() {
        // The change at the second frame can lie anywhere in the step from 0 s to 2 s when ffprobe
        // knows no position of its packet.
        for (position, near_the_start) in [("0", false), ("N/A", true)] {
            let csv = format!(
                "0,0,fltp,1000,2,stereo\n1,{position},fltp,1000,1,mono\n2,0,fltp,1000,1,mono\n"
            );
            let formats = [run_of_lines(&csv, 1000).unwrap().formats];
            let holds = |start, end| holds_change(&formats, (seconds(start), seconds(end)));
            assert_eq!(holds("0", "0.5"), near_the_start, "{position}");
            assert!(holds("0.9", "1.1"), "{position}");
        }
    }

    #[test]
    fn a_read_that_finds_more_than_a_million_gaps_fails() {
        // Frames of 1 ms with a hole of 3 ms behind each.
        let mut fold = fold_at(1000).unwrap();
        let rest = "0,fltp,1,2,stereo";
        for index in 0..MOST_AUDIO_GAPS {
            let line = format!("{}.{:03},{rest}", index * 4 / 1000, index * 4 % 1000);
            fold.add_line(line.as_bytes()).unwrap();
        }
        let next = fold
            .add_line(format!("4000.000,{rest}").as_bytes())
            .unwrap_err();
        assert!(next.to_string().contains("too many gaps"), "{next}");
    }

    #[test]
    fn the_gaps_of_all_runs_count_together_and_a_gap_that_two_of_them_read_counts_once() {
        // Runs that each found 600 000 frames of 1 ms with holes of 3 ms, from `first` on.
        let run = |first: i64| {
            let mut found = FrameStretches::new(seconds("0.1"));
            for index in first..first + 600_000 {
                let at = |ms| Rational::new(ms, 1000).unwrap();
                found.add(at(index * 4), at(index * 4 + 1)).unwrap();
            }
            Some(Ok(RangeFrames {
                found,
                formats: RangeFormats::default(),
            }))
        };
        let read = |answers| join_range_answers(answers, seconds("0.1"));
        let twice = read(vec![run(0), run(0)]).unwrap();
        assert_eq!(twice.fine_gaps.len(), 600_000);
        let error = read(vec![run(0), run(600_000)]).unwrap_err();
        assert!(error.to_string().contains("too many gaps"), "{error}");
    }

    #[test]
    fn the_changes_of_the_format_of_all_runs_count_together() {
        // Each frame has another count of channels than the one in front of it.
        let mut fold = formats_at(1000);
        for index in 0..600_000 {
            let frame = FormatFrame {
                start: Rational::new(index, 1000).unwrap(),
                time: FrameTime::Own,
                samples: 1,
                sample_format: None,
                channels: Some(if index % 2 == 0 { 1 } else { 2 }),
                layout: None,
            };
            fold.add(&frame).unwrap();
        }
        let formats = fold.finish().unwrap();
        let run = || {
            Some(Ok(RangeFrames {
                found: FrameStretches::new(seconds("0.1")),
                formats: formats.clone(),
            }))
        };
        let read = |answers| join_range_answers(answers, seconds("0.1"));
        assert_eq!(read(vec![run()]).unwrap().formats.len(), 1);
        let error = read(vec![run(), run()]).unwrap_err();
        assert!(error.to_string().contains("changes too often"), "{error}");
    }

    #[test]
    fn a_line_without_an_end_fails_before_it_is_in_memory() {
        /// Gives the letter `a` for good, and counts what it gave.
        struct Endless(usize);
        impl Read for Endless {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                buffer.fill(b'a');
                self.0 += buffer.len();
                Ok(buffer.len())
            }
        }
        let mut endless = Endless(0);
        assert!(read_frame_lines(&mut endless, fold_at(48_000).unwrap(), |_| {}).is_err());
        assert!(endless.0 < 100_000, "{} bytes", endless.0);
    }

    #[test]
    fn an_answer_that_breaks_off_fails() {
        /// Gives one frame, and then the error of a pipe that broke.
        struct Broken(bool);
        impl Read for Broken {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                if std::mem::replace(&mut self.0, true) {
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
                let line = b"1.5,0,fltp,1024,2,stereo\n";
                buffer[..line.len()].copy_from_slice(line);
                Ok(line.len())
            }
        }
        assert!(read_frame_lines(Broken(false), fold_at(48_000).unwrap(), |_| {}).is_err());
    }

    #[test]
    fn an_answer_reads_the_same_however_it_arrives() {
        /// Gives one byte at a time, so each line arrives in pieces.
        struct Slow<'a>(&'a [u8]);
        impl Read for Slow<'_> {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                let length = buffer.len().min(1);
                self.0.read(&mut buffer[..length])
            }
        }
        // With a gap, a frame without a timestamp, Windows line ends, and no end of the last line.
        let csv = "10.000,1024\r\nN/A,1024\r\n\r\n12.5,1024,\r\n12.521,1024";
        let lines = frame_lines(csv);
        let slow = Slow(lines.as_bytes());
        let found = read_frame_lines(slow, fold_at(48_000).unwrap(), |_| {}).unwrap();
        let found = answer_of(found).unwrap();
        let whole = answer_of(run_of_lines(&lines, 48_000).unwrap()).unwrap();
        assert_eq!(found, whole);
        assert_eq!(found.gaps.len(), 2);
        assert!(found.end.is_some_and(|end| end > seconds("12.54")));
    }

    /// The interval and the offset of the slice of each run of a read of `ranges`, for the slices
    /// from `offsets`.
    fn runs_of(
        ranges: &[(Option<Rational>, Rational)],
        offsets: &[u64],
    ) -> Vec<(Option<String>, Option<u64>)> {
        let flv = FlvInput::with_one_head(0, 1_000, offsets);
        joined_slices(ranges, (!offsets.is_empty()).then_some(&flv))
            .into_iter()
            .map(|(start, end, slice)| {
                let interval = read_interval_argument((start, end));
                (interval, slice.map(|slice| slice.offset))
            })
            .collect()
    }

    fn run(interval: &str, offset: Option<u64>) -> (Option<String>, Option<u64>) {
        (Some(interval.to_owned()), offset)
    }

    #[test]
    fn the_runs_join_overlapping_ranges_in_order_and_round_outward() {
        let ranges = [
            (Some(seconds("60")), seconds("62.5")),
            (Some(seconds("0")), seconds("2")),
            (Some(seconds("1")), seconds("3")),
            (Some(seconds("3")), seconds("4")),
            (Some(seconds("-1.5")), seconds("-1")),
            (
                Some(Rational::new(301, 3).unwrap()),
                Rational::new(302, 3).unwrap(),
            ),
        ];
        assert_eq!(
            runs_of(&ranges, &[]),
            vec![
                run("-1.500001%-0.999999", None),
                run("-0.000001%4.000001", None),
                run("59.999999%62.500001", None),
                run("100.333332%100.666668", None),
            ]
        );
    }

    #[test]
    fn a_bound_of_a_request_is_a_whole_microsecond_for_each_time_base() {
        let time = |num, den| Rational::new(num, den).unwrap();
        for (start, end, interval) in [
            (time(5, 1), time(6, 1), "4.999999%6.000001"),
            (time(-7, 2), time(-1, 1), "-3.500001%-0.999999"),
            // No whole microseconds: 1/3 s and 2/3 s, on both sides of zero.
            (time(1, 3), time(2, 3), "0.333332%0.666668"),
            (time(-2, 3), time(-1, 3), "-0.666668%-0.333332"),
            // Exactly between two microseconds. The half rounds away from zero.
            (time(5, 2_000_000), time(5, 2_000_000), "0.000002%0.000004"),
            (
                time(-5, 2_000_000),
                time(-5, 2_000_000),
                "-0.000004%-0.000002",
            ),
            (
                time(1, 2_000_000),
                time(-1, 2_000_000),
                "-0.000001%0.000001",
            ),
            // A time base of 1/1000000007, 9228 s behind the start. The sum of this end and 1 µs
            // has a numerator above `i64::MAX`.
            (
                time(5, 1),
                time(9_228_033_397_930, 1_000_000_007),
                "4.999999%9228.033334",
            ),
        ] {
            let range = (Some(start), end);
            assert_eq!(read_interval_argument(range).as_deref(), Some(interval));
            // The bounds of the counted ranges are the same.
            let (start, end) = interval.split_once('%').unwrap();
            let bounds = (Some(seconds(start)), seconds(end));
            assert_eq!(requested_range(range), Some(bounds));
        }
        // More microseconds than an `i64` holds.
        assert_eq!(requested_range((None, time(i64::MAX, 1))), None);
        assert_eq!(requested_range((Some(time(i64::MIN, 1)), time(1, 1))), None);
    }

    #[test]
    fn a_range_without_a_start_is_the_first_run() {
        let none = |end| (None, seconds(end));
        let some = |start, end| (Some(seconds(start)), seconds(end));
        // It joins what starts at or before its end, whatever the start: also in front of zero.
        let ranges = [
            some("20", "30"),
            some("7", "9"),
            none("7"),
            none("3"),
            some("-4", "-2"),
        ];
        assert_eq!(
            runs_of(&ranges, &[900, 70, 40, 13, 50]),
            vec![
                run("%9.000001", Some(13)),
                run("19.999999%30.000001", Some(900))
            ]
        );
        let apart = [some("7.1", "9"), none("7")];
        assert_eq!(
            runs_of(&apart, &[70, 13]),
            vec![
                run("%7.000001", Some(13)),
                run("7.099999%9.000001", Some(70))
            ]
        );
    }

    #[test]
    fn two_ranges_that_touch_give_one_run_and_with_a_time_between_them_they_give_two() {
        for (second, runs) in [("30", 1), ("30.1", 2)] {
            let ranges = [
                (Some(seconds("15")), seconds("30")),
                (Some(seconds(second)), seconds("40")),
            ];
            assert_eq!(runs_of(&ranges, &[]).len(), runs);
            assert_eq!(runs_of(&ranges, &[100, 200]).len(), runs);
        }
    }

    /// The length of the command of a read of the audio gaps, as the export measures a command
    /// line.
    fn gap_read_length(interval: &str, input: &str) -> usize {
        let arguments: Vec<String> = audio_gap_arguments("99", interval, OsStr::new(input))
            .iter()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect();
        crate::ffmpeg::export::arguments::command_line_length(&arguments)
    }

    /// A path of 259 characters, the longest that Windows accepts without the extended-length
    /// prefix, ending in `suffix`.
    fn longest_windows_path(suffix: &str) -> String {
        let head = r"C:\Users\alexandra.whitfield\Videos\Captures\";
        format!(
            "{head}{}{suffix}",
            "a".repeat(259 - head.len() - suffix.len())
        )
    }

    #[test]
    fn a_run_of_the_gap_read_fits_the_windows_budget() {
        use crate::ffmpeg::export::arguments::WINDOWS_COMMAND_LINE_BUDGET;
        use crate::ffmpeg::export::flv_input::head_name;
        use crate::ffmpeg::export::inputs::MAX_EXPORT_INPUTS;

        // The widest bounds that the code writes have thirteen integer digits, a sign and six
        // decimals. A bound with more integer digits does not survive the move of 1 microsecond in
        // an `i64` rational, so the code does not write it.
        let range_at = |start: Rational| {
            let end = start.add(Rational::new(1, 1).unwrap()).unwrap();
            read_interval_argument((Some(start), end))
        };
        let thirteen_digits = Rational::new(-9_200_000_000_000_000_001, 1_000_000).unwrap();
        let interval = range_at(thirteen_digits).unwrap();
        assert!(interval
            .split('%')
            .all(|bound| bound.len() == "-9200000000000.000000".len()));
        assert_eq!(
            range_at(Rational::new(-20_000_000_000_001, 2).unwrap()),
            None
        );
        // No bound is longer than an `i64` of seconds with six decimals, which is 27 characters, so
        // this measures at that width, whatever the rational.
        let widest_bound = format!("-{}.000000", i64::MAX);
        let widest = format!("{widest_bound}%{widest_bound}");
        assert!(interval.len() < widest.len());
        let source = longest_windows_path(".mkv");
        let length = gap_read_length(&widest, &source);
        // `cargo test -- --nocapture` prints the lengths.
        println!("gap read: {length} bytes");
        assert!(length <= WINDOWS_COMMAND_LINE_BUDGET, "{length} bytes");

        // A run on an FLV source opens a slice: the widest head in a work directory of 259
        // characters, the widest offsets and the widest source. Each input can have a head of its
        // own, whose number is then below the limit of inputs (ADR 098).
        let number = MAX_EXPORT_INPUTS - 1;
        let head = longest_windows_path(&format!("\\{}", head_name(number)));
        let flv = FlvInput::with_one_head(number, u64::MAX, &[u64::MAX - 1]);
        // The full path of the head stands in the place of its name, as in `preparation_url`.
        let slice = InputSlice {
            head_name: head,
            ..flv.slices[0].clone()
        };
        let url = flv.url(&slice, Path::new(&source));
        let length = gap_read_length(&format!("%{widest_bound}"), &url);
        println!("FLV gap read: {length} bytes");
        assert!(length <= WINDOWS_COMMAND_LINE_BUDGET, "{length} bytes");
    }

    #[test]
    fn a_run_on_an_flv_opens_the_earliest_slice_of_its_ranges() {
        // The ranges and the slices have the order of the inputs. The ranges that overlap or touch
        // give one run, which reads from the earliest of their slices.
        let ranges = [
            (Some(seconds("60")), seconds("62.5")),
            (Some(seconds("0")), seconds("2")),
            (Some(seconds("1")), seconds("3")),
            (Some(seconds("3")), seconds("4")),
        ];
        let slice = |offset: u64, head: &str| InputSlice {
            offset,
            start_ms: None,
            head_name: head.to_owned(),
            other_audio_config: false,
        };
        // Each run has the head of its slice, wherever that slice is in the list, and whatever the
        // names of the heads are (ADR 098).
        let mut flv = FlvInput::with_one_head(0, 10_000, &[]);
        flv.slices = vec![
            slice(9_000, "h2.flv"),
            slice(500, "h1.flv"),
            slice(100, "h3.flv"),
            slice(800, "h1.flv"),
        ];
        let at = |start, end| (Some(seconds(start)), seconds(end));
        assert_eq!(
            joined_slices(&ranges, Some(&flv)),
            vec![
                (at("0", "4").0, at("0", "4").1, Some(&flv.slices[2])),
                (at("60", "62.5").0, at("60", "62.5").1, Some(&flv.slices[0])),
            ]
        );
        assert_eq!(joined_slices(&[], Some(&flv)), vec![]);
    }

    #[test]
    fn the_start_of_a_slice_answers_its_picture_and_its_audio_frames() {
        let csv = b"audio,1,2.008000,1024\n\
                    audio,1,N/A,1024\n\
                    video,0,2.067000,1280,720\n\
                    video,0,2.100000,640,360\n\
                    audio,1,2.051000,1024\n\
                    audio,2,2.051000,1024\n\
                    data,3,2.0,,\n\
                    0,video\n\
                    1,audio,44100\n\
                    2,audio,48000\n";
        let start = parse_slice_start(csv, 0, Some(1), true).unwrap();
        assert!(start.clean);
        // The first frame of the video stream counts.
        assert_eq!(start.picture, Some((1280, 720)));
        assert_eq!(
            start.audio,
            vec![
                DecodedAudioFrame {
                    pts: Some(seconds("2.008")),
                    nb_samples: 1024,
                },
                DecodedAudioFrame {
                    pts: None,
                    nb_samples: 1024,
                },
                DecodedAudioFrame {
                    pts: Some(seconds("2.051")),
                    nb_samples: 1024,
                },
            ]
        );
        // The rate of the audio stream of the question, not of another one.
        assert_eq!(start.audio_rate, Some(44_100));
        for unknown in [&b"1,audio,0\n"[..], b"1,audio,N/A\n", b"0,video\n"] {
            let start = parse_slice_start(unknown, 0, Some(1), true).unwrap();
            assert_eq!(start.audio_rate, None);
        }
        let video_only = parse_slice_start(csv, 0, None, false).unwrap();
        assert!(video_only.audio.is_empty());
        assert_eq!(video_only.audio_rate, None);
        assert!(!video_only.clean);
        assert_eq!(
            parse_slice_start(b"", 0, Some(1), true).unwrap(),
            SliceStart {
                picture: None,
                audio: vec![],
                audio_rate: None,
                clean: true,
            }
        );
        assert!(parse_slice_start(b"video,0,2.0,N/A,N/A\n", 0, None, true).is_err());
        assert!(parse_slice_start(b"audio,1,2.0,many\n", 0, Some(1), true).is_err());
        assert!(parse_slice_start(b"audio,x,2.0,1024\n", 0, Some(1), true).is_err());
    }

    #[test]
    fn a_frames_probe_run_reports_the_failures_of_every_probe() {
        let run_of = |end, csv: &str| ProbeRun {
            end,
            stdout: Some(run_of_lines(&frame_lines(csv), 1000)),
            stderr: b"a warning".to_vec(),
        };
        let run = |end| run_of(end, "1,1000\n3,1000\n");
        let exited = |code| {
            ProbeEnd::Exited(ProbeExit {
                code: Some(code),
                success: code == 0,
            })
        };
        assert_eq!(
            finish_frames_run(run(exited(0)), PROBE_TIMEOUT)
                .map(|run| without_formats(answer_of(run).unwrap()))
                .unwrap(),
            AudioFrames {
                gaps: vec![gap(None, "1"), gap(Some("2"), "3")],
                fine_gaps: vec![gap(None, "1"), gap(Some("2"), "3")],
                end: Some(seconds("4")),
                longest_frame: Some(seconds("1")),
                formats: vec![],
            }
        );
        assert!(matches!(
            finish_frames_run(run(ProbeEnd::TimedOut), PROBE_TIMEOUT),
            Err(ProbeError::TimedOut {
                timeout: PROBE_TIMEOUT,
                ..
            })
        ));
        assert!(matches!(
            finish_frames_run(run(ProbeEnd::Canceled), PROBE_TIMEOUT),
            Err(ProbeError::Canceled)
        ));
        // A process that failed reports that, also when its last line cannot be read.
        assert!(matches!(
            finish_frames_run(run_of(exited(1), "1,10"), PROBE_TIMEOUT),
            Err(ProbeError::ProcessFailed { code: Some(1), .. })
        ));
        assert!(matches!(
            finish_frames_run(run_of(exited(1), "no frame"), PROBE_TIMEOUT),
            Err(ProbeError::ProcessFailed { code: Some(1), .. })
        ));
        for end in [exited(0), ProbeEnd::Refused] {
            assert!(matches!(
                finish_frames_run(run_of(end, "no frame"), PROBE_TIMEOUT),
                Err(ProbeError::Parse { stderr, .. }) if stderr == b"a warning"
            ));
        }
        // A reader that panicked read no answer.
        let panicked = ProbeRun {
            end: exited(0),
            stdout: None,
            stderr: Vec::new(),
        };
        assert!(matches!(
            finish_frames_run(panicked, PROBE_TIMEOUT),
            Err(ProbeError::Parse { .. })
        ));
    }

    /// Run [`probe_audio_gaps`] with the script `script` as ffprobe, on one range, within
    /// `timeout`, and give its answer and the time it took.
    #[cfg(unix)]
    fn gaps_from_script(
        script: &str,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> (Result<AudioFrames, ProbeError>, Duration) {
        let (directory, program) = fake_ffprobe(script);
        let range = (Some(seconds("0")), seconds("20000"));
        let started = Instant::now();
        let answer = probe_audio_gaps(
            &program,
            &directory.path.join("source.mkv"),
            &AudioGapRead {
                stream_index: 1,
                sample_rate: 1000,
                ranges: &[range],
                counted: &[range],
                input_ends: &[],
                min_gap: seconds("0.1"),
                flv: None,
                timeout,
                check: &SourceCheck::alone(&[range]),
            },
            cancel,
        );
        (answer, started.elapsed())
    }

    #[cfg(unix)]
    #[test]
    fn each_run_measures_the_audio_behind_the_last_out_points_of_its_own_range() {
        use crate::ffmpeg::audio_formats::has_open_end;
        // Two joined ranges. The audio of the first one goes on up to 20 s. The one of the second
        // one stops at 108 s, or it has no frame.
        let script = |second: &str| {
            format!(
                "#!/bin/sh\ncase \"$*\" in\n*' 0.999999%'*) seconds='1 19' ;;\n\
                 *) seconds='{second}' ;;\nesac\n\
                 [ -z \"$seconds\" ] || for at in $(seq $seconds); do\n\
                 echo \"$at,0,fltp,1000,2,stereo\"\ndone\n"
            )
        };
        let range = |start, end| (Some(seconds(start)), seconds(end));
        let ranges = [range("95", "122"), range("1", "17"), range("5", "20")];
        for (second, outs, open) in [
            ("95 107", ["8", "110", "5"], [false, true]),
            ("95 107", ["8", "106", "5"], [false, false]),
            ("95 107", ["8", "107.5", "20"], [true, true]),
            ("", ["8", "110", "5"], [false, true]),
        ] {
            let (directory, program) = fake_ffprobe(&script(second));
            let frames = probe_audio_gaps(
                &program,
                &directory.path.join("source.ts"),
                &AudioGapRead {
                    stream_index: 1,
                    sample_rate: 1000,
                    ranges: &ranges,
                    counted: &ranges,
                    input_ends: &outs.map(seconds),
                    min_gap: seconds("0.1"),
                    flv: None,
                    timeout: PROBE_TIMEOUT,
                    check: &SourceCheck::alone(&ranges),
                },
                &AtomicBool::new(false),
            )
            .unwrap();
            let found = [0, 1].map(|range| has_open_end(&frames.formats[range..=range], None));
            assert_eq!(found, open, "{second} {outs:?}");
            // The file ends at the end of the second range.
            let end = Some(seconds("122"));
            assert!(!has_open_end(&frames.formats[1..], end));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_read_of_the_gaps_takes_an_answer_longer_than_the_capture_limit() {
        // 5000 frames of 1 s with a gap of 1 s behind each, on lines of 4000 bytes: 20 MB. The last
        // line has no line end.
        let script = "#!/bin/sh\nexec awk 'BEGIN { \
                      pad = sprintf(\"%3980s\", \"\"); gsub(/ /, \",\", pad); \
                      for (i = 0; i < 5000; i++) printf \"%d,0,fltp,1000,2,stereo%s\\n\", 2 * i, pad; \
                      printf \"10000,0,fltp,1000,2,stereo\" }'\n";
        let (answer, _) = gaps_from_script(script, PROBE_TIMEOUT, &AtomicBool::new(false));
        let frames = answer.unwrap();
        const { assert!(5000 * 3980 > STDOUT_CAPTURE_LIMIT) };
        assert_eq!(frames.gaps.len(), 5001);
        assert_eq!(frames.fine_gaps, frames.gaps);
        assert_eq!(frames.gaps[5000], gap(Some("9999"), "10000"));
        assert_eq!(frames.end, Some(seconds("10001")));
        assert_eq!(frames.longest_frame, Some(seconds("1")));
    }

    #[cfg(unix)]
    #[test]
    fn a_read_of_the_gaps_ends_at_its_deadline_and_at_a_stop() {
        // A process that writes more than a pipe holds and then waits, as an ffprobe on a share
        // that stops answering does.
        let script = "#!/bin/sh\ni=0\nwhile [ $i -lt 20000 ]; do\n  \
                      echo \"$i.000000,0,fltp,1000,2,stereo\"\n  i=$((i + 1))\ndone\nexec /bin/sleep 20\n";
        let limit = Duration::from_millis(1500);
        let (answer, took) = gaps_from_script(script, limit, &AtomicBool::new(false));
        assert!(
            matches!(answer, Err(ProbeError::TimedOut { timeout, .. }) if timeout == limit),
            "{answer:?}"
        );
        assert!(took >= limit && took < Duration::from_secs(8), "{took:?}");

        let cancel = AtomicBool::new(false);
        let (answer, took) = thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(300));
                cancel.store(true, Ordering::SeqCst);
            });
            gaps_from_script(script, Duration::from_secs(3600), &cancel)
        });
        assert!(matches!(answer, Err(ProbeError::Canceled)), "{answer:?}");
        assert!(took < Duration::from_secs(8), "{took:?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_read_of_the_gaps_ends_at_once_at_a_line_that_is_no_frame() {
        for script in [
            // A process that goes on for a long time behind the line.
            "#!/bin/sh\necho 1.0,1000\necho no frame\nexec /bin/sleep 20\n",
            // A process that writes one line for good.
            "#!/bin/sh\nexec tr '\\0' a < /dev/zero\n",
        ] {
            let (answer, took) =
                gaps_from_script(script, Duration::from_secs(3600), &AtomicBool::new(false));
            assert!(
                matches!(answer, Err(ProbeError::Parse { .. })),
                "{answer:?}"
            );
            assert!(took < Duration::from_secs(8), "{took:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_run_that_fails_ends_the_runs_that_work() {
        // The run for the first range goes on for 60 s. The others fail after half a second: with
        // their exit code, and with a line that is no frame.
        let answer_after = |failure: &str| {
            let started = Instant::now();
            let answer = gaps_from_slices(
                &format!(
                    "case $interval in\n\
                     %10.*) exec /bin/sleep 60 ;;\n\
                     *) /bin/sleep 0.5; {failure} ;;\nesac\n"
                ),
                Duration::from_secs(3600),
            );
            let took = started.elapsed();
            assert!(took < Duration::from_secs(20), "{took:?}");
            answer
        };
        let exit = answer_after("exit 3");
        assert!(
            matches!(exit, Err(ProbeError::ProcessFailed { code: Some(3), .. })),
            "{exit:?}"
        );
        let line = answer_after("echo no frame; exec /bin/sleep 60");
        assert!(matches!(line, Err(ProbeError::Parse { .. })), "{line:?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_reader_of_stdout_that_panics_ends_a_child_that_goes_on() {
        let (_directory, program) = fake_ffprobe("#!/bin/sh\nexec /bin/sleep 20\n");
        let started = Instant::now();
        let run = run_probe_process_with(
            &program,
            &[],
            Duration::from_secs(3600),
            PROBE_POLL_INTERVAL,
            &[],
            |_, _| -> Result<RangeFrames, ProbeParseError> {
                panic!("the panic of the test of the reader")
            },
        )
        .unwrap();
        let took = started.elapsed();
        assert!(took < Duration::from_secs(8), "{took:?}");
        assert!(matches!(run.end, ProbeEnd::Refused), "{:?}", run.end);
        assert!(run.stdout.is_none());
        assert!(matches!(
            finish_frames_run(run, PROBE_TIMEOUT),
            Err(ProbeError::Parse { .. })
        ));
    }

    /// Run [`probe_audio_gaps`] on the slices of three ranges that do not touch, with the script
    /// `script` as ffprobe, which finds the interval of its run in `$interval`.
    #[cfg(unix)]
    fn gaps_from_slices(script: &str, timeout: Duration) -> Result<AudioFrames, ProbeError> {
        gaps_and_check_from_slices(script, timeout, &AtomicBool::new(false), |_| ()).0
    }

    /// [`gaps_from_slices`], and what `watch` answers. It gets the check of the read and runs at the
    /// same time as the read.
    #[cfg(unix)]
    fn gaps_and_check_from_slices<T>(
        script: &str,
        timeout: Duration,
        cancel: &AtomicBool,
        watch: impl FnOnce(&SourceCheck) -> T,
    ) -> (Result<AudioFrames, ProbeError>, T) {
        let (directory, program) = fake_ffprobe(&format!(
            "#!/bin/sh\nwhile [ \"$1\" != -read_intervals ]; do shift; done\ninterval=$2\n{script}"
        ));
        let flv = FlvInput::with_one_head(0, 9000, &[100, 200, 300]);
        let ranges = [
            (Some(seconds("0")), seconds("10")),
            (Some(seconds("20")), seconds("30")),
            (Some(seconds("40")), seconds("50")),
        ];
        let check = SourceCheck::alone(&ranges);
        thread::scope(|scope| {
            let read = scope.spawn(|| {
                probe_audio_gaps(
                    &program,
                    &directory.path.join("source.flv"),
                    &AudioGapRead {
                        stream_index: 1,
                        sample_rate: 1000,
                        ranges: &ranges,
                        counted: &ranges,
                        input_ends: &[],
                        min_gap: seconds("0.1"),
                        flv: Some((&flv, &directory.path)),
                        timeout,
                        check: &check,
                    },
                    cancel,
                )
            });
            let watched = watch(&check);
            (read.join().unwrap(), watched)
        })
    }

    #[cfg(unix)]
    #[test]
    fn each_read_of_the_gaps_opens_its_slice_with_the_head_of_that_slice() {
        let (directory, program) =
            fake_ffprobe("#!/bin/sh\necho \"$*\" >> \"$0.runs\"\necho 1,0,fltp,1000,2,stereo\n");
        // The second and the third range overlap, and the earliest slice of the two is the one of
        // the second range. No run takes the head of the slice at byte 200 (ADR 098).
        let ranges = [
            (Some(seconds("40")), seconds("50")),
            (Some(seconds("0")), seconds("10")),
            (Some(seconds("8")), seconds("12")),
        ];
        let mut flv = FlvInput::with_one_head(0, 9000, &[300, 100, 200]);
        flv.slices[0].head_name = "h4.flv".to_owned();
        flv.slices[2].head_name = "h3.flv".to_owned();
        let source = directory.path.join("source.flv");
        probe_audio_gaps(
            &program,
            &source,
            &AudioGapRead {
                stream_index: 1,
                sample_rate: 1000,
                ranges: &ranges,
                counted: &ranges,
                input_ends: &[],
                min_gap: seconds("0.1"),
                flv: Some((&flv, &directory.path)),
                timeout: Duration::from_secs(20),
                check: &SourceCheck::alone(&ranges),
            },
            &AtomicBool::new(false),
        )
        .unwrap();
        let mut name = program.into_os_string();
        name.push(".runs");
        let runs = std::fs::read_to_string(name).unwrap();
        assert_eq!(runs.lines().count(), 2, "{runs}");
        // The two runs work at the same time.
        for (end, head, offset) in [("%12.000001", "h0.flv", 100), ("%50.000001", "h4.flv", 300)] {
            let input = format!(
                "concat:{}|subfile,,start,{offset},end,9000,,:{}",
                directory.path.join(head).display(),
                source.display()
            );
            let run = runs.lines().find(|run| run.contains(end)).unwrap();
            assert!(run.ends_with(&input), "{run}");
        }
    }

    #[test]
    fn the_lines_of_the_frames_tell_how_far_the_read_came() {
        let ends = |csv: &str| {
            let mut ends = Vec::new();
            let lines = frame_lines(csv);
            let fold = fold_at(1000).unwrap();
            read_frame_lines(lines.as_bytes(), fold, |end| ends.push(end)).unwrap();
            ends
        };
        let times = |texts: &[&str]| texts.iter().map(|text| seconds(text)).collect::<Vec<_>>();
        assert_eq!(ends("1,1000\n2,500\n5,1000"), times(&["2", "2.5", "6"]));
        // A frame without a timestamp lies behind the frame in front of it. Before the first
        // timestamp, no frame has a place.
        assert_eq!(
            ends("N/A,1000\nN/A,1000\n3,1000\nN/A,1000\n"),
            times(&["4", "5"])
        );
        assert_eq!(ends(""), []);
    }

    #[cfg(unix)]
    #[test]
    fn a_read_of_the_gaps_stores_how_far_it_came_while_it_runs() {
        let (directory, program) = fake_ffprobe(
            "#!/bin/sh\nprintf '%s,0,fltp,1000,2,stereo\\n' 0 3 1\nexec /bin/sleep 20\n",
        );
        let ranges = [(Some(seconds("0")), seconds("10"))];
        let check = SourceCheck::alone(&ranges);
        let cancel = AtomicBool::new(false);
        let answer = thread::scope(|scope| {
            let read = scope.spawn(|| {
                probe_audio_gaps(
                    &program,
                    &directory.path.join("source.mkv"),
                    &AudioGapRead {
                        stream_index: 1,
                        sample_rate: 1000,
                        ranges: &ranges,
                        counted: &ranges,
                        input_ends: &[],
                        min_gap: seconds("0.1"),
                        flv: None,
                        timeout: PROBE_TIMEOUT,
                        check: &check,
                    },
                    &cancel,
                )
            });
            // The process still runs when the value is there.
            let deadline = Instant::now() + Duration::from_secs(10);
            while check.progress() != Some((4_000_000, 10_000_000)) && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            let while_it_runs = (check.progress(), read.is_finished());
            cancel.store(true, Ordering::SeqCst);
            (while_it_runs, read.join().unwrap())
        });
        assert_eq!(answer.0, (Some((4_000_000, 10_000_000)), false));
        assert!(matches!(answer.1, Err(ProbeError::Canceled)), "{answer:?}");
    }

    #[cfg(unix)]
    #[test]
    fn the_runs_for_the_slices_add_up_and_a_run_that_ended_is_done() {
        // The audio of the first slice ends at 2 s. The run for the second slice reads the slice in
        // front again, and the run for the third one also starts in front of its range. These two
        // go on until the Stop.
        let cancel = AtomicBool::new(false);
        let (answer, progress) = gaps_and_check_from_slices(
            "case $interval in\n\
             %10.*) printf '0,0,fltp,1000,2,stereo\\n1,0,fltp,1000,2,stereo\\n' ;;\n\
             %30.*) printf '9,0,fltp,1000,2,stereo\\n19,0,fltp,2000,2,stereo\\n21,0,fltp,2000,2,stereo\\n'; exec /bin/sleep 20 ;;\n\
             *) printf '20,0,fltp,1000,2,stereo\\n45,0,fltp,1000,2,stereo\\n'; exec /bin/sleep 20 ;;\nesac\n",
            PROBE_TIMEOUT,
            &cancel,
            |check| {
                let expected = Some((10_000_000 + 3_000_000 + 6_000_000, 30_000_000));
                let deadline = Instant::now() + Duration::from_secs(10);
                while check.progress() != expected && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(5));
                }
                // Before the Stop, because the Stop ends the other two runs.
                let progress = check.progress();
                cancel.store(true, Ordering::SeqCst);
                (progress, expected)
            },
        );
        assert!(matches!(answer, Err(ProbeError::Canceled)), "{answer:?}");
        assert_eq!(progress.0, progress.1);
    }

    #[cfg(unix)]
    #[test]
    fn a_run_that_failed_or_took_too_long_is_done_too() {
        let check_after = |script: &str, timeout| {
            let (directory, program) = fake_ffprobe(script);
            let ranges = [(Some(seconds("0")), seconds("10"))];
            let check = SourceCheck::alone(&ranges);
            let answer = probe_audio_gaps(
                &program,
                &directory.path.join("source.mkv"),
                &AudioGapRead {
                    stream_index: 1,
                    sample_rate: 1000,
                    ranges: &ranges,
                    counted: &ranges,
                    input_ends: &[],
                    min_gap: seconds("0.1"),
                    flv: None,
                    timeout,
                    check: &check,
                },
                &AtomicBool::new(false),
            );
            (answer, check.progress())
        };
        // The read of the source did not end here, so the value stays below the total.
        let done = Some((9_999_999, 10_000_000));
        let failed = check_after(
            "#!/bin/sh\necho 1,0,fltp,1000,2,stereo\nexit 1\n",
            PROBE_TIMEOUT,
        );
        assert!(
            matches!(failed.0, Err(ProbeError::ProcessFailed { .. })),
            "{failed:?}"
        );
        assert_eq!(failed.1, done);
        let late = check_after(
            "#!/bin/sh\necho 1,0,fltp,1000,2,stereo\nexec /bin/sleep 20\n",
            Duration::from_millis(300),
        );
        assert!(
            matches!(late.0, Err(ProbeError::TimedOut { .. })),
            "{late:?}"
        );
        assert_eq!(late.1, done);
    }

    #[cfg(unix)]
    #[test]
    fn each_run_for_a_slice_folds_its_own_answer() {
        // The run for the second slice ends last. It starts with a frame that has no timestamp, and
        // it reads one frame of the slice in front again.
        let frames = gaps_from_slices(
            "case $interval in\n\
             %10.*) printf '0,0,fltp,1000,2,stereo\\n1,0,fltp,1000,2,stereo\\n9,0,fltp,1000,2,stereo' ;;\n\
             %30.*) sleep 0.3; printf 'N/A,0,fltp,500,2,stereo\\n9.5,0,fltp,1000,2,stereo\\n20,0,fltp,2000,2,stereo\\n' ;;\n\
             *) printf '20,0,fltp,1000,2,stereo\\n45,0,fltp,1000,2,stereo\\n' ;;\nesac\n",
            PROBE_TIMEOUT,
        )
        .unwrap();
        assert_eq!(
            frames.gaps,
            vec![
                gap(None, "0"),
                gap(Some("2"), "9"),
                gap(Some("10.5"), "20"),
                gap(Some("22"), "45"),
            ]
        );
        assert_eq!(frames.end, Some(seconds("46")));
        assert_eq!(frames.longest_frame, Some(seconds("2")));
    }

    #[cfg(unix)]
    #[test]
    fn the_runs_of_a_read_share_one_deadline() {
        // Each run ends inside the limit. But one range more than there are workers waits for a run
        // to end, and then too little time is left.
        let (directory, program) =
            fake_ffprobe("#!/bin/sh\necho 1,0,fltp,1000,2,stereo\nexec /bin/sleep 0.6\n");
        let ranges: Vec<(Option<Rational>, Rational)> = (0..=RANGE_READ_WORKERS as i64)
            .map(|at| {
                (
                    Rational::new(20 * at, 1),
                    Rational::new(20 * at + 10, 1).unwrap(),
                )
            })
            .collect();
        let read_within = |limit: Duration| {
            let read = AudioGapRead {
                stream_index: 1,
                sample_rate: 1000,
                ranges: &ranges,
                counted: &ranges,
                input_ends: &[],
                min_gap: seconds("0.1"),
                flv: None,
                timeout: limit,
                check: &SourceCheck::alone(&ranges),
            };
            let source = directory.path.join("source.mp4");
            probe_audio_gaps(&program, &source, &read, &AtomicBool::new(false))
        };
        let limit = Duration::from_secs(1);
        let answer = read_within(limit);
        assert!(
            matches!(answer, Err(ProbeError::TimedOut { timeout, .. }) if timeout == limit),
            "{answer:?}"
        );
        // With enough time, all of them give an answer.
        assert_eq!(
            read_within(PROBE_TIMEOUT).unwrap().formats.len(),
            ranges.len()
        );
    }

    #[test]
    fn a_first_packet_probe_run_reports_the_failures_of_every_probe() {
        let run = |end, stdout: &[u8]| ProbeRun {
            end,
            stdout: stdout.to_vec(),
            stderr: Vec::new(),
        };
        let answer = br#"{"packets":[{"pts":12000}],"streams":[{"time_base":"1/1000"}]}"#;
        let exited = |success| {
            ProbeEnd::Exited(ProbeExit {
                code: Some(if success { 0 } else { 1 }),
                success,
            })
        };
        assert_eq!(
            finish_probe_run_with(
                run(exited(true), answer),
                PROBE_TIMEOUT,
                parse_first_packet_json
            )
            .unwrap()
            .and_then(|packet| packet.time),
            Some(seconds("12"))
        );
        assert!(matches!(
            finish_probe_run_with(
                run(exited(false), b""),
                PROBE_TIMEOUT,
                parse_first_packet_json
            ),
            Err(ProbeError::ProcessFailed { code: Some(1), .. })
        ));
        assert!(matches!(
            finish_probe_run_with(
                run(ProbeEnd::TimedOut, answer),
                PROBE_TIMEOUT,
                parse_first_packet_json
            ),
            Err(ProbeError::TimedOut { .. })
        ));
        assert!(matches!(
            finish_probe_run_with(
                run(ProbeEnd::Canceled, answer),
                PROBE_TIMEOUT,
                parse_first_packet_json
            ),
            Err(ProbeError::Canceled)
        ));
    }

    #[test]
    fn a_later_first_packet_moves_a_missed_matroska_start_and_keeps_the_reported_end() {
        // The shape ffprobe 9.0.2 reported for a Matroska source whose audio starts 60 s after
        // its video: the start of the container, the duration of the container as `duration_ts`,
        // and the tag of the track. A length kept as a length would end the audio at 180.01 s.
        let mut audio = probe_with_audio_stream(serde_json::json!({
            "time_base": "1/1000",
            "start_pts": 0,
            "start_time": "0.000000",
            "duration_ts": 120010,
            "duration": "120.010000",
            "tags": { "DURATION": "00:02:00.010000000" }
        }))
        .audio
        .unwrap();
        assert_eq!(audio.start_time, Some(seconds("0")));
        assert_eq!(audio.duration, Some(seconds("120.01")));
        assert_eq!(audio.tagged_end, Some(seconds("120.01")));

        assert!(audio.take_first_packet(seconds("59.979")));
        assert_eq!(audio.start_time, Some(seconds("59.979")));
        assert_eq!(audio.duration, Some(seconds("60.031")));

        // A tag that another muxer wrote as the length of the track, 108 s of audio from 12 s in
        // a file of 120 s. Read as an end, it would end the audio at 108 s, before the end the
        // export used without the correction. The reported end, the end of the container, stays.
        let mut audio = probe_with_audio_stream(serde_json::json!({
            "time_base": "1/1000",
            "start_pts": 0,
            "duration_ts": 120000,
            "tags": { "DURATION": "00:01:48.000000000" }
        }))
        .audio
        .unwrap();
        assert!(audio.take_first_packet(seconds("12")));
        assert_eq!(audio.start_time, Some(seconds("12")));
        assert_eq!(audio.duration, Some(seconds("108")));

        // The same end wins over a tag of FFmpeg's muxer that ends the audio before the
        // container. That keeps the end the export used before, and gives up the earlier end.
        let mut audio = probe_with_audio_stream(serde_json::json!({
            "time_base": "1/1000",
            "start_pts": 0,
            "duration_ts": 120010,
            "tags": { "DURATION": "00:01:40.000000000" }
        }))
        .audio
        .unwrap();
        assert!(audio.take_first_packet(seconds("12")));
        assert_eq!(audio.duration, Some(seconds("108.01")));
    }

    #[test]
    fn a_later_first_packet_moves_a_missed_transport_stream_start_and_keeps_its_end() {
        // The shape ffprobe 9.0.2 reported for an MPEG-TS source whose audio starts 60 s after
        // its video: the start and the duration of the container, and no tag. The end of the
        // container stays the end of the audio.
        let mut audio = probe_with_audio_stream(serde_json::json!({
            "time_base": "1/90000",
            "start_pts": 126000,
            "start_time": "1.400000",
            "duration_ts": 10800000,
            "duration": "120.000000"
        }))
        .audio
        .unwrap();
        let first_packet = Rational::new(5_524_080, 90_000).unwrap();
        assert!(audio.take_first_packet(first_packet));
        assert_eq!(audio.start_time, Some(first_packet));
        assert_eq!(
            audio.duration,
            seconds("121.4").sub(first_packet),
            "the end stays at 1.4 s + 120 s"
        );
    }

    #[test]
    fn a_first_packet_at_or_before_the_reported_start_changes_nothing() {
        // A source that ffprobe reads correctly. In Matroska, the reported start already skips the
        // priming of the encoder, so the first packet lies 21 ms before it. In MPEG-TS the two are
        // equal.
        let matroska = probe_with_audio_stream(serde_json::json!({
            "time_base": "1/1000",
            "start_pts": 0,
            "tags": { "DURATION": "00:02:00.021000000" }
        }))
        .audio
        .unwrap();
        let mut corrected = matroska.clone();
        assert!(!corrected.take_first_packet(seconds("-0.021")));
        assert_eq!(corrected, matroska);
        assert!(!corrected.take_first_packet(seconds("0")));
        assert_eq!(corrected, matroska);
    }

    #[test]
    fn a_first_packet_gives_a_start_that_was_not_reported_and_a_length_only_from_an_end() {
        // No start was reported, so a reported length places no end; the tag still does.
        let mut audio = probe_with_audio_stream(serde_json::json!({
            "time_base": "1/1000",
            "duration_ts": 50000,
            "tags": { "DURATION": "00:01:00.000000000" }
        }))
        .audio
        .unwrap();
        assert_eq!(audio.start_time, None);
        assert!(audio.take_first_packet(seconds("12")));
        assert_eq!(audio.start_time, Some(seconds("12")));
        assert_eq!(audio.duration, Some(seconds("48")));

        let mut audio = probe_with_audio_stream(serde_json::json!({
            "time_base": "1/1000",
            "duration_ts": 50000
        }))
        .audio
        .unwrap();
        assert!(audio.take_first_packet(seconds("12")));
        assert_eq!(audio.start_time, Some(seconds("12")));
        assert_eq!(audio.duration, None);
    }

    #[test]
    fn an_end_at_or_before_the_first_packet_is_not_an_end() {
        // A reported end before the first packet gives way to a tag after it.
        let mut audio = probe_with_audio_stream(serde_json::json!({
            "time_base": "1/1000",
            "start_pts": 0,
            "duration_ts": 10000,
            "tags": { "DURATION": "00:00:30.000000000" }
        }))
        .audio
        .unwrap();
        assert!(audio.take_first_packet(seconds("12")));
        assert_eq!(audio.duration, Some(seconds("18")));

        // A tag at the first packet is no end either.
        let mut audio = probe_with_audio_stream(serde_json::json!({
            "time_base": "1/1000",
            "tags": { "DURATION": "00:01:00.000000000" }
        }))
        .audio
        .unwrap();
        assert!(audio.take_first_packet(seconds("60")));
        assert_eq!(audio.start_time, Some(seconds("60")));
        assert_eq!(audio.duration, None);

        // Neither end lies after the first packet.
        let mut audio = probe_with_audio_stream(serde_json::json!({
            "time_base": "1/1000",
            "start_pts": 0,
            "duration_ts": 10000,
            "tags": { "DURATION": "00:00:12.000000000" }
        }))
        .audio
        .unwrap();
        assert!(audio.take_first_packet(seconds("12")));
        assert_eq!(audio.duration, None);

        // No end after the first packet at all: the length is unknown, not zero or negative.
        let mut audio = probe_with_audio_stream(serde_json::json!({
            "time_base": "1/1000",
            "start_pts": 0,
            "duration_ts": 10000
        }))
        .audio
        .unwrap();
        assert!(audio.take_first_packet(seconds("10")));
        assert_eq!(audio.start_time, Some(seconds("10")));
        assert_eq!(audio.duration, None);
    }

    // -- the probe of an export output without video ------------------------------------------

    fn parse_output(value: Value) -> OutputAudioProbe {
        parse_output_audio_json(&serde_json::to_vec(&value).unwrap()).unwrap()
    }

    fn seconds(text: &str) -> Rational {
        Rational::from_decimal_str(text).unwrap()
    }

    #[test]
    fn an_m4a_output_reports_one_audio_stream_and_the_format_duration() {
        // The shape ffprobe 9.0.2 writes for an `.m4a` of the `mp4` muxer: the stream and the
        // format report the same duration.
        let probe = parse_output(serde_json::json!({
            "streams": [{
                "index": 0,
                "codec_type": "audio",
                "codec_name": "aac",
                "start_time": "0.016000",
                "duration": "5.000000"
            }],
            "format": { "format_name": "mov,mp4,m4a,3gp,3g2,mj2", "duration": "5.000000" }
        }));
        assert_eq!(
            probe,
            OutputAudioProbe {
                audio_streams: 1,
                video_streams: 0,
                duration: Some(seconds("5")),
                audio_start: Some(seconds("0.016")),
            }
        );
        // Two audio streams have no one start.
        let two = parse_output(serde_json::json!({
            "streams": [
                { "codec_type": "audio", "start_time": "0.016000" },
                { "codec_type": "audio", "start_time": "0.016000" }
            ],
            "format": { "duration": "5.000000" }
        }));
        assert_eq!(two.audio_start, None);
    }

    #[test]
    fn an_mka_output_reports_the_format_duration_where_the_stream_reports_none() {
        // The `matroska` demuxer reports no stream duration, only a `DURATION` tag; the length
        // is the segment's, which ffprobe shows as `format.duration`.
        let probe = parse_output(serde_json::json!({
            "streams": [{
                "index": 0,
                "codec_type": "audio",
                "codec_name": "opus",
                "duration": "N/A",
                "tags": { "DURATION": "00:00:05.008000000" }
            }],
            "format": { "format_name": "matroska,webm", "duration": "5.008000" }
        }));
        assert_eq!(probe.duration, Some(seconds("5.008")));
        assert_eq!(probe.audio_streams, 1);
    }

    #[test]
    fn the_stream_duration_stands_in_only_for_a_missing_format_duration_and_one_audio_stream() {
        let one = parse_output(serde_json::json!({
            "streams": [{ "codec_type": "audio", "duration": "4.250000" }],
            "format": { "duration": "N/A" }
        }));
        assert_eq!(one.duration, Some(seconds("4.25")));

        // Two audio streams fail the check anyway; neither one's duration speaks for the file.
        let two = parse_output(serde_json::json!({
            "streams": [
                { "codec_type": "audio", "duration": "4.250000" },
                { "codec_type": "audio", "duration": "4.250000" }
            ],
            "format": {}
        }));
        assert_eq!(two.duration, None);
        assert_eq!(two.audio_streams, 2);
    }

    #[test]
    fn video_streams_are_counted_whatever_their_disposition_and_other_types_are_not() {
        let probe = parse_output(serde_json::json!({
            "streams": [
                { "codec_type": "audio" },
                { "codec_type": "video", "disposition": { "attached_pic": 1 } },
                { "codec_type": "video" },
                { "codec_type": "data" },
                { "codec_type": "subtitle" },
                {}
            ],
            "format": { "duration": "1.000000" }
        }));
        assert_eq!(probe.audio_streams, 1);
        assert_eq!(probe.video_streams, 2);
    }

    #[test]
    fn an_answer_without_streams_or_a_usable_duration_parses_and_only_bad_json_fails() {
        // An empty or unusable answer is a finding for the success check, not a parse failure:
        // the check reports it with the code that names what is wrong with the file.
        let empty = parse_output(serde_json::json!({}));
        assert_eq!(
            empty,
            OutputAudioProbe {
                audio_streams: 0,
                video_streams: 0,
                duration: None,
                audio_start: None,
            }
        );
        let scientific = parse_output(serde_json::json!({
            "streams": [{ "codec_type": "audio" }],
            "format": { "duration": "1e+01" }
        }));
        assert_eq!(scientific.duration, None);

        assert!(matches!(
            parse_output_audio_json(b"{"),
            Err(ProbeParseError::Json(_))
        ));
    }

    #[test]
    fn a_successful_output_probe_run_parses_its_captured_stdout_and_a_failed_one_reports_it() {
        let run = ProbeRun {
            end: ProbeEnd::Exited(ProbeExit {
                code: Some(0),
                success: true,
            }),
            stdout: br#"{"streams":[{"codec_type":"audio"}],"format":{"duration":"2.500000"}}"#
                .to_vec(),
            stderr: Vec::new(),
        };
        let probe = finish_probe_run_with(run, PROBE_TIMEOUT, parse_output_audio_json).unwrap();
        assert_eq!(probe.duration, Some(seconds("2.5")));

        // An empty reservation is not a media file. ffprobe exits unsuccessfully on it, and the
        // output probe reports that exit as the probe of a source does.
        let run = ProbeRun {
            end: ProbeEnd::Exited(ProbeExit {
                code: Some(1),
                success: false,
            }),
            stdout: Vec::new(),
            stderr: b"Invalid data found when processing input".to_vec(),
        };
        assert!(matches!(
            finish_probe_run_with(run, PROBE_TIMEOUT, parse_output_audio_json),
            Err(ProbeError::ProcessFailed { code: Some(1), .. })
        ));
    }

    // -- the shape of the picture and the end of the video -------------------------------------

    fn sample_aspect_ratio_of(value: Option<&str>) -> Option<Rational> {
        let mut raw = base_probe();
        if let Some(value) = value {
            raw["streams"][0]["sample_aspect_ratio"] = serde_json::json!(value);
        }
        parse_value(raw).unwrap().sample_aspect_ratio
    }

    #[test]
    fn the_sample_aspect_ratio_is_a_positive_ratio_or_none() {
        assert_eq!(sample_aspect_ratio_of(Some("1:1")), Rational::new(1, 1));
        assert_eq!(sample_aspect_ratio_of(Some("64:45")), Rational::new(64, 45));
        assert_eq!(sample_aspect_ratio_of(Some("32:30")), Rational::new(16, 15));
        assert_eq!(sample_aspect_ratio_of(Some("0:1")), None);
        assert_eq!(sample_aspect_ratio_of(Some("1:0")), None);
        assert_eq!(sample_aspect_ratio_of(Some("-4:3")), None);
        assert_eq!(sample_aspect_ratio_of(Some("N/A")), None);
        assert_eq!(sample_aspect_ratio_of(Some("4/3")), None);
        assert_eq!(sample_aspect_ratio_of(Some("")), None);
        assert_eq!(sample_aspect_ratio_of(None), None);
        let value = serde_json::to_value(parse_value(base_probe()).unwrap()).unwrap();
        assert_eq!(value["sampleAspectRatio"], Value::Null);
    }

    fn rotation_of(side_data: Option<Value>, rotate_tag: Option<&str>) -> u16 {
        turned_probe(side_data, rotate_tag).rotation
    }

    fn turned_probe(side_data: Option<Value>, rotate_tag: Option<&str>) -> MediaProbe {
        let mut raw = base_probe();
        if let Some(side_data) = side_data {
            raw["streams"][0]["side_data_list"] = side_data;
        }
        if let Some(rotate) = rotate_tag {
            raw["streams"][0]["tags"] = serde_json::json!({ "rotate": rotate });
        }
        parse_value(raw).unwrap()
    }

    fn display_matrix(rotation: Value) -> Value {
        serde_json::json!([{
            "side_data_type": "Display Matrix",
            "displaymatrix": "\n00000000:            0       65536           0\n",
            "rotation": rotation
        }])
    }

    #[test]
    fn the_rotation_is_the_clockwise_quarter_turn_of_the_display_matrix_or_the_rotate_tag() {
        // ffprobe prints the counter-clockwise angle of the matrix.
        assert_eq!(
            rotation_of(Some(display_matrix(serde_json::json!(-90))), None),
            90
        );
        assert_eq!(
            rotation_of(Some(display_matrix(serde_json::json!(90))), None),
            270
        );
        assert_eq!(
            rotation_of(Some(display_matrix(serde_json::json!(180))), None),
            180
        );
        assert_eq!(
            rotation_of(Some(display_matrix(serde_json::json!(-180))), None),
            180
        );
        assert_eq!(
            rotation_of(Some(display_matrix(serde_json::json!(0))), None),
            0
        );
        assert_eq!(
            rotation_of(Some(display_matrix(serde_json::json!(-90.0))), None),
            90
        );
        // Only an exact quarter turn counts; any other angle reads as 0, as FFmpeg transposes
        // only a quarter turn and otherwise keeps the size of the frame.
        assert_eq!(
            rotation_of(Some(display_matrix(serde_json::json!(-89.5))), None),
            0
        );
        assert_eq!(
            rotation_of(Some(display_matrix(serde_json::json!(-91))), None),
            0
        );
        assert_eq!(
            rotation_of(Some(display_matrix(serde_json::json!(179.2))), None),
            0
        );
        assert_eq!(
            rotation_of(Some(display_matrix(serde_json::json!(0.5))), None),
            0
        );
        assert_eq!(
            rotation_of(Some(display_matrix(serde_json::json!(-88.5))), None),
            0
        );
        assert_eq!(
            rotation_of(Some(display_matrix(serde_json::json!(-30))), None),
            0
        );
        assert_eq!(
            rotation_of(Some(display_matrix(serde_json::json!(-50))), None),
            0
        );
        assert_eq!(
            rotation_of(Some(display_matrix(serde_json::json!(-135.5))), None),
            0
        );
        assert_eq!(rotation_of(None, Some("45")), 0);
        assert_eq!(
            rotation_of(Some(display_matrix(serde_json::json!(-450))), None),
            90
        );
        // The legacy tag is clockwise already, and the matrix comes first.
        assert_eq!(rotation_of(None, Some("90")), 90);
        assert_eq!(rotation_of(None, Some("270")), 270);
        assert_eq!(rotation_of(None, Some("-90")), 270);
        assert_eq!(
            rotation_of(Some(display_matrix(serde_json::json!(-180))), Some("90")),
            180
        );
        // A matrix without a usable angle leaves the tag, and nothing reads as 0.
        assert_eq!(
            rotation_of(Some(display_matrix(serde_json::json!("x"))), Some("90")),
            90
        );
        assert_eq!(rotation_of(None, None), 0);
        assert_eq!(rotation_of(None, Some("N/A")), 0);
        // Other side data and a list of an unknown form never fail the probe.
        assert_eq!(
            rotation_of(
                Some(serde_json::json!([{"side_data_type": "CPB properties"}])),
                None
            ),
            0
        );
        assert_eq!(rotation_of(Some(serde_json::json!("odd")), None), 0);
        let value = serde_json::to_value(parse_value(base_probe()).unwrap()).unwrap();
        assert_eq!(value["rotation"], 0);
    }

    #[test]
    fn each_display_matrix_counts_also_one_without_a_quarter_turn() {
        let has = |side_data: Option<Value>, rotate_tag: Option<&str>| {
            turned_probe(side_data, rotate_tag).has_display_matrix
        };
        for rotation in [-90, 45, 0] {
            assert!(has(Some(display_matrix(rotation.into())), None));
        }
        assert!(has(None, Some("45")));
        assert!(!has(None, None));
        let other = serde_json::json!([{"side_data_type": "CPB properties"}]);
        assert!(!has(Some(other), None));
    }

    fn tail_probe() -> MediaProbe {
        let mut raw = base_probe();
        raw["streams"][0]["time_base"] = serde_json::json!("1/15360");
        raw["streams"][0]["start_pts"] = serde_json::json!(0);
        raw["streams"][0]["avg_frame_rate"] = serde_json::json!("30/1");
        parse_value(raw).unwrap()
    }

    fn tail_answer(probe: &MediaProbe, packets: Value) -> VideoTail {
        let json = serde_json::to_vec(&serde_json::json!({ "packets": packets })).unwrap();
        parse_video_tail_json(&json, probe).unwrap()
    }

    /// The end that `packets` give, as the answer of a read that starts at a keyframe: the first
    /// packet takes the flags `K__` when it has no flags of its own.
    fn tail_end(probe: &MediaProbe, mut packets: Value) -> Option<Pts> {
        if let Some(first) = packets.get_mut(0).and_then(Value::as_object_mut) {
            first
                .entry("flags")
                .or_insert_with(|| serde_json::json!("K__"));
        }
        match tail_answer(probe, packets) {
            VideoTail::Read(end) => end,
            VideoTail::WithoutKeyframe => panic!("the answer has a keyframe"),
        }
    }

    #[test]
    fn the_end_of_the_video_is_the_largest_pts_plus_duration_of_the_presented_packets() {
        let probe = tail_probe();
        // The last packets of a 2 s H.264 file at 30 fps, in decode order: the packet with the
        // largest pts is not the last one.
        let packets = serde_json::json!([
            {"pts": 26624, "duration": 512, "flags": "K__"},
            {"pts": 28160, "duration": 512, "flags": "___"},
            {"pts": 28672, "duration": 512, "flags": "___"},
            {"pts": 30208, "duration": 512, "flags": "___"},
            {"pts": 29184, "duration": 512, "flags": "___"},
            {"pts": 29696, "duration": 512, "flags": "___"}
        ]);
        assert_eq!(tail_end(&probe, packets), Some(Pts::new(30720)));
        // A packet flagged as discarded is not presented, whatever its time.
        let packets = serde_json::json!([
            {"pts": 22016, "duration": 512, "flags": "K__"},
            {"pts": 23552, "duration": 512, "flags": "_D_"},
            {"pts": 22528, "duration": 512, "flags": "___"},
            {"pts": 23040, "duration": 512, "flags": "KD_"}
        ]);
        assert_eq!(tail_end(&probe, packets), Some(Pts::new(23040)));
        // A pts and a duration as text count.
        let packets = serde_json::json!([{"pts": "1024", "duration": "512"}]);
        assert_eq!(tail_end(&probe, packets), Some(Pts::new(1536)));
    }

    #[test]
    fn a_presented_packet_without_a_pts_makes_the_end_unknown() {
        let probe = tail_probe();
        // An MPEG-2 program stream with B-frames lists its last packets in decode order with
        // `pts` `N/A`; the largest pts of the others ends early, so there is no end.
        let packets = serde_json::json!([
            {"pts": 1024, "duration": 512, "flags": "K__"},
            {"pts": 2048, "duration": 512, "flags": "___"},
            {"pts": "N/A", "duration": 512, "flags": "___"},
            {"duration": 512, "flags": "___"}
        ]);
        assert_eq!(tail_end(&probe, packets), None);
        let packets = serde_json::json!([
            {"pts": 1024, "duration": 512, "flags": "K__"},
            {"pts": "x", "duration": 512}
        ]);
        assert_eq!(tail_end(&probe, packets), None);
        // A discarded packet without a pts is not presented, so it does not count.
        let packets = serde_json::json!([
            {"pts": 1024, "duration": 512, "flags": "K__"},
            {"pts": "N/A", "duration": 512, "flags": "_D_"}
        ]);
        assert_eq!(tail_end(&probe, packets), Some(Pts::new(1536)));
    }

    #[test]
    fn an_answer_without_a_keyframe_is_not_a_tail() {
        let probe = tail_probe();
        // A TS asked for a start past its end lists one packet, not the one with the largest
        // pts.
        let packets = serde_json::json!([{"pts": 2_817_000, "duration": 3000, "flags": "___"}]);
        assert_eq!(tail_answer(&probe, packets), VideoTail::WithoutKeyframe);
        let packets = serde_json::json!([{"pts": 512, "duration": 512}]);
        assert_eq!(tail_answer(&probe, packets), VideoTail::WithoutKeyframe);
        assert_eq!(
            tail_answer(&probe, serde_json::json!([])),
            VideoTail::WithoutKeyframe
        );
        assert_eq!(
            parse_video_tail_json(b"{}", &probe).unwrap(),
            VideoTail::WithoutKeyframe
        );
        // A discarded keyframe still shows that the read started at a keyframe.
        let packets = serde_json::json!([
            {"pts": 0, "duration": 512, "flags": "KD_"},
            {"pts": 512, "duration": 512, "flags": "___"}
        ]);
        assert_eq!(
            tail_answer(&probe, packets),
            VideoTail::Read(Some(Pts::new(1024)))
        );
    }

    #[test]
    fn a_packet_without_a_duration_lasts_the_nominal_interval_rounded_up() {
        let mut probe = tail_probe();
        // 30 fps in 1/15360 is 512 ticks exactly.
        let packets = serde_json::json!([
            {"pts": 1024, "duration": 512},
            {"pts": 1536}
        ]);
        assert_eq!(tail_end(&probe, packets.clone()), Some(Pts::new(2048)));
        let zero =
            serde_json::json!([{"pts": 1024, "duration": 512}, {"pts": 1536, "duration": 0}]);
        assert_eq!(tail_end(&probe, zero), Some(Pts::new(2048)));
        // Every packet without a duration takes the interval, not only the last one.
        let packets_in_front = serde_json::json!([
            {"pts": 0, "duration": 100},
            {"pts": 1536},
            {"pts": 1600, "duration": 100}
        ]);
        assert_eq!(
            tail_end(&probe, packets_in_front.clone()),
            Some(Pts::new(2048))
        );
        // 30000/1001 in 1/90000 is 3003 ticks; 29.97 in 1/1000 is 33.36 ticks, so 34.
        probe.video_time_base = Rational::new(1, 1000).unwrap();
        probe.avg_frame_rate = Rational::new(30000, 1001);
        assert_eq!(tail_end(&probe, packets.clone()), Some(Pts::new(1570)));
        probe.video_time_base = Rational::new(1, 90000).unwrap();
        assert_eq!(tail_end(&probe, packets.clone()), Some(Pts::new(4539)));
        // `r_frame_rate` stands in for a missing average rate.
        probe.avg_frame_rate = None;
        probe.r_frame_rate = Rational::new(25, 1);
        assert_eq!(
            tail_end(&probe, packets.clone()),
            Some(Pts::new(1536 + 3600))
        );
        // An interval below one tick is one tick.
        probe.r_frame_rate = Rational::new(1_000_000, 1);
        assert_eq!(tail_end(&probe, packets.clone()), Some(Pts::new(1537)));
        // Without a rate, any packet that needs the interval makes the end unknown, the last
        // one or one in front of it.
        probe.r_frame_rate = None;
        assert_eq!(tail_end(&probe, packets), None);
        assert_eq!(tail_end(&probe, packets_in_front), None);
        // Packets that all have a duration need no rate, and a packet in front of the one with
        // the largest pts that ends later still decides the end.
        let packets =
            serde_json::json!([{"pts": 0, "duration": 9000}, {"pts": 1536, "duration": 512}]);
        assert_eq!(tail_end(&probe, packets), Some(Pts::new(9000)));
    }

    #[test]
    fn a_tail_without_a_presented_packet_or_with_an_end_not_after_the_start_has_no_end() {
        let mut probe = tail_probe();
        let discarded = serde_json::json!([{"pts": 512, "duration": 512, "flags": "KD_"}]);
        assert_eq!(tail_end(&probe, discarded), None);
        assert!(parse_video_tail_json(b"{", &probe).is_err());

        probe.video_start_pts = Some(Pts::new(1024));
        let packets =
            serde_json::json!([{"pts": 0, "duration": 512}, {"pts": 512, "duration": 512}]);
        assert_eq!(tail_end(&probe, packets), None);
        let packets = serde_json::json!([{"pts": 512, "duration": 513}]);
        assert_eq!(tail_end(&probe, packets), Some(Pts::new(1025)));
        // A sum past the range of a PTS is no end.
        let packets = serde_json::json!([{"pts": i64::MAX, "duration": 1}]);
        assert_eq!(tail_end(&probe, packets), None);
        // The end is a PTS string on the wire.
        probe.video_end_pts = Some(Pts::new(30720));
        let value = serde_json::to_value(&probe).unwrap();
        assert_eq!(value["videoEndPts"], "30720");
        probe.video_end_pts = None;
        let value = serde_json::to_value(&probe).unwrap();
        assert_eq!(value["videoEndPts"], Value::Null);
    }

    #[test]
    fn the_tail_read_starts_ten_seconds_before_the_approximate_end_and_not_before_zero() {
        let decimal = |text: Option<&str>| text.and_then(Rational::from_decimal_str);
        let start = |format: Option<&str>, video: Option<&str>, duration: Option<f64>| {
            video_tail_start(decimal(format), decimal(video), duration)
        };
        assert_eq!(
            start(Some("1.5"), None, Some(60.9)),
            Rational::from_decimal_str("51.5")
        );
        assert_eq!(start(None, None, Some(60.9)), Rational::new(50, 1));
        // Without a container start, the exact start of the video stands in.
        assert_eq!(
            start(None, Some("1000.04"), Some(60.9)),
            Rational::from_decimal_str("1050.04")
        );
        assert_eq!(
            start(Some("1.5"), Some("1000"), Some(60.9)),
            Rational::from_decimal_str("51.5")
        );
        assert_eq!(start(Some("1.5"), None, Some(2.0)), Rational::new(0, 1));
        assert_eq!(start(Some("-5"), None, Some(12.0)), Rational::new(0, 1));
        assert_eq!(start(Some("1.5"), None, None), None);
        assert_eq!(start(Some("1.5"), None, Some(f64::NAN)), None);
        assert_eq!(start(Some("1.5"), None, Some(-1.0)), None);

        let restart = |format: Option<&str>, video: Option<&str>| {
            video_tail_restart(decimal(format), decimal(video))
        };
        assert_eq!(
            restart(Some("1001.4"), Some("1002")),
            Rational::from_decimal_str("1001.4")
        );
        assert_eq!(restart(None, Some("1002")), Rational::new(1002, 1));
        assert_eq!(restart(None, None), Rational::new(0, 1));
        assert_eq!(restart(Some("-1.4"), None), Rational::new(0, 1));

        let mut probe = tail_probe();
        probe.video_start_pts = Some(Pts::new(15360 * 3));
        assert_eq!(video_start_seconds(&probe), Rational::new(3, 1));
        probe.video_start_pts = None;
        assert_eq!(video_start_seconds(&probe), None);
    }

    #[test]
    fn the_tail_read_names_the_length_of_its_interval() {
        // An interval with no end, `0.000000%`, reads the same packets, but a released ffprobe can
        // stop too early in it (`VIDEO_TAIL_LENGTH_SECONDS`).
        let interval =
            |start: &str| Rational::from_decimal_str(start).and_then(video_tail_interval);
        assert_eq!(interval("0").as_deref(), Some("0.000000%+1000000000"));
        assert_eq!(
            interval("1023.4").as_deref(),
            Some("1023.400000%+1000000000")
        );
    }

    #[test]
    fn the_end_of_an_flv_is_its_last_frame_plus_the_nominal_interval_rounded_up() {
        // 30 fps in 1/1000 is 33.33 ticks, so 34.
        let probe = flv_probe();
        assert_eq!(flv_video_end(&probe, 1_354_555), Some(Pts::new(1_354_589)));
        // A rate of 25 fps lasts 40 ticks exactly.
        let mut probe = flv_probe();
        probe.avg_frame_rate = Rational::new(25, 1);
        assert_eq!(flv_video_end(&probe, 1_354_555), Some(Pts::new(1_354_595)));
        // Another time base takes the exact time of the tag.
        let mut probe = flv_probe();
        probe.video_time_base = Rational::new(1, 90000).unwrap();
        probe.video_start_pts = Some(Pts::new(0));
        probe.avg_frame_rate = Rational::new(30, 1);
        assert_eq!(flv_video_end(&probe, 1000), Some(Pts::new(93_000)));
        // Without a rate, and with an end not after the start: no end.
        let mut probe = flv_probe();
        probe.avg_frame_rate = None;
        probe.r_frame_rate = None;
        assert_eq!(flv_video_end(&probe, 1_354_555), None);
        assert_eq!(flv_video_end(&flv_probe(), 1_234_500), None);
        // The correction of the length and the probe of the stream read no end of their own.
        let mut probe = flv_probe();
        correct_flv_probe(
            &mut probe,
            Some(crate::flv::locate::Extent {
                first_video_pts: Some(1_234_588),
                last_video_pts: Some(1_354_555),
            }),
        );
        assert_eq!(probe.video_end_pts, None);
        assert_eq!(flv_probe().video_end_pts, None);
    }

    /// Write `script` as an executable fake ffprobe in a new directory, and return the directory
    /// and the program.
    #[cfg(unix)]
    fn fake_ffprobe(script: &str) -> (crate::flv::test_support::TestDirectory, std::path::PathBuf) {
        use std::os::unix::fs::PermissionsExt;

        let directory = crate::flv::test_support::TestDirectory::new();
        let program = directory.path.join("fake-ffprobe");
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        (directory, program)
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_tail_read_leaves_the_import_probe_without_an_end() {
        let answer = serde_json::to_string(&base_probe()).unwrap();
        let (directory, program) = fake_ffprobe(&format!(
            "#!/bin/sh\nfor argument in \"$@\"; do\n  if [ \"$argument\" = -read_intervals ]; then\n    echo 'read failed' >&2\n    exit 1\n  fi\ndone\ncat <<'JSON'\n{answer}\nJSON\n"
        ));
        let media = directory.path.join("source.mp4");
        let probe = probe_media(&program, &media).unwrap();
        assert_eq!(probe.video_end_pts, None);
        assert_eq!(probe.video_codec, "h264");
        assert_eq!(probe, parse_value(base_probe()).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn an_answer_without_a_keyframe_reads_the_tail_again_from_the_start_once() {
        // The first read, from 40 s, answers one packet without a keyframe, as a TS asked for a
        // start past its end does. The read from 0 s answers the whole tail.
        let mut probe = tail_probe();
        probe.format_start_time = Rational::new(0, 1);
        probe.approximate_duration_seconds = Some(50.0);
        let script = "#!/bin/sh\nwhile [ $# -gt 0 ]; do\n  if [ \"$1\" = -read_intervals ]; then\n    shift\n    if [ \"$1\" = 0.000000%+1000000000 ]; then\n      echo '{\"packets\":[{\"pts\":0,\"duration\":512,\"flags\":\"K__\"},{\"pts\":1024,\"duration\":512,\"flags\":\"___\"},{\"pts\":512,\"duration\":512,\"flags\":\"___\"}]}'\n    else\n      echo '{\"packets\":[{\"pts\":512,\"duration\":512,\"flags\":\"___\"}]}'\n    fi\n    exit 0\n  fi\n  shift\ndone\nexit 1\n";
        let (directory, program) = fake_ffprobe(script);
        let media = directory.path.join("source.ts");
        assert_eq!(
            probe_video_end(&program, &media, &probe),
            Some(Pts::new(1536))
        );
        // A read that starts at the start already is not repeated, and gives no end.
        probe.approximate_duration_seconds = Some(5.0);
        let (directory, program) = fake_ffprobe(
            "#!/bin/sh\necho '{\"packets\":[{\"pts\":512,\"duration\":512,\"flags\":\"___\"}]}'\n",
        );
        let media = directory.path.join("source.ts");
        assert_eq!(probe_video_end(&program, &media, &probe), None);
        // A second answer without a keyframe gives no end.
        probe.approximate_duration_seconds = Some(50.0);
        assert_eq!(probe_video_end(&program, &media, &probe), None);
    }

    /// The `ffmpeg` and the `ffprobe` that this machine has, as `real_tools` in
    /// `commands::export` finds them, or `None`, and the test that needs them passes without a
    /// check.
    fn real_tools() -> Option<(std::path::PathBuf, std::path::PathBuf)> {
        let mut directories: Vec<std::path::PathBuf> = std::env::var_os("PATH")
            .map(|path| std::env::split_paths(&path).collect())
            .unwrap_or_default();
        directories.push(std::path::PathBuf::from("/opt/homebrew/bin"));
        directories.push(std::path::PathBuf::from("/usr/local/bin"));
        let suffix = if cfg!(windows) { ".exe" } else { "" };
        directories.into_iter().find_map(|directory| {
            let ffmpeg = directory.join(format!("ffmpeg{suffix}"));
            let ffprobe = directory.join(format!("ffprobe{suffix}"));
            (ffmpeg.is_file() && ffprobe.is_file()).then_some((ffmpeg, ffprobe))
        })
    }

    /// Run the real `ffmpeg` with `arguments` and then the output `path`.
    fn run_real_ffmpeg(ffmpeg: &Path, arguments: &[&str], path: &Path) {
        let status = crate::procutil::command_without_console(ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y"])
            .args(arguments)
            .arg(path)
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn the_import_probe_reads_the_exact_end_of_a_real_constant_rate_mp4() {
        let Some((ffmpeg, ffprobe)) = real_tools() else {
            return;
        };
        let dir = crate::flv::test_support::TestDirectory::new();
        let path = dir.path.join("cfr.mp4");
        run_real_ffmpeg(
            &ffmpeg,
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc2=s=320x240:r=30:d=2",
                "-c:v",
                "libx264",
                "-g",
                "30",
                "-video_track_timescale",
                "15360",
            ],
            &path,
        );
        let probe = probe_media(&ffprobe, &path).unwrap();
        assert_eq!(probe.video_time_base, Rational::new(1, 15360).unwrap());
        assert_eq!(probe.rotation, 0);
        assert_eq!(probe.sample_aspect_ratio, Rational::new(1, 1));
        let start = probe.video_start_pts.unwrap().value();
        let end = probe.video_end_pts.unwrap().value();
        assert_eq!(end - start, 2 * 15360);
        // The re-probe of an export reads no end.
        let cancel = AtomicBool::new(false);
        let reprobe = probe_media_until_canceled(&ffprobe, &path, &cancel).unwrap();
        assert_eq!(reprobe.video_end_pts, None);
    }

    /// What a fake ffprobe answers for the audio source of [`audio_source`].
    #[cfg(unix)]
    struct AudioAnswers {
        /// The start PTS that the first run gives.
        start: Option<i64>,
        /// The first packet, as JSON.
        first: &'static str,
        /// The packets from the place that the estimate of the length gives.
        near: &'static str,
        /// The packets from the start of the file.
        all: &'static str,
        /// The decoded frames.
        frames: &'static str,
        /// The length that ffprobe estimates, in seconds.
        length: Option<&'static str>,
    }

    #[cfg(unix)]
    impl Default for AudioAnswers {
        fn default() -> Self {
            Self {
                start: None,
                first: r#"{"packets":[{"pts":1105}],"streams":[{"time_base":"1/14112000"}]}"#,
                near: "pts=282240000|duration=368640",
                all: "pts=1105|duration=368640\npts=282240000|duration=368640",
                frames: "pts=282240000|best_effort_timestamp=282240000|nb_samples=441",
                length: Some("40.0"),
            }
        }
    }

    #[cfg(unix)]
    impl AudioAnswers {
        /// The answer of the import probe, and the value of `-read_intervals` of each read after the
        /// first run.
        fn probe(&self) -> (Result<MediaProbe, ProbeError>, Vec<String>) {
            let mut answer = audio_source();
            let stream = answer["streams"][2].as_object_mut().unwrap();
            stream.insert("start_pts".into(), serde_json::json!(self.start));
            stream.remove("duration_ts");
            stream.remove("duration");
            let format = answer["format"].as_object_mut().unwrap();
            format.insert("duration".into(), serde_json::json!(self.length));
            let Self {
                first,
                near,
                all,
                frames,
                ..
            } = self;
            let (directory, program) = fake_ffprobe(&format!(
                "#!/bin/sh\n\
                 while [ \"$#\" -gt 0 ]; do\n\
                 [ \"$1\" = -read_intervals ] && interval=$2\n\
                 [ \"$1\" = -show_entries ] && entries=$2\n\
                 shift\n\
                 done\n\
                 [ -n \"$interval\" ] && echo \"$interval\" >> \"$0.log\"\n\
                 case \"$interval $entries\" in\n\
                 '%+#1 '*) answer='{first}' ;;\n\
                 '0.000000%+'*' packet='*) answer='{all}' ;;\n\
                 *' packet='*) answer='{near}' ;;\n\
                 *' frame='*) answer='{frames}' ;;\n\
                 *) answer='{answer}' ;;\n\
                 esac\n\
                 [ \"$answer\" = fail ] && exit 1\n\
                 printf '%s\\n' \"$answer\"\n"
            ));
            let probe = probe_media(&program, &directory.path.join("source.mka"));
            let log = std::fs::read_to_string(directory.path.join("fake-ffprobe.log")).unwrap();
            (probe, log.lines().map(str::to_owned).collect())
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_audio_source_takes_its_start_and_its_exact_end_from_reads_of_its_own() {
        let end = 282_240_000 + 441 * 320;
        let has_the_times = |probe: &MediaProbe| {
            assert_eq!(probe.video_start_pts, Some(Pts::new(1105)));
            assert_eq!(probe.video_end_pts, Some(Pts::new(end)));
            // The length is the one up to the exact end, and not the one that ffprobe reported.
            assert_eq!(probe.video_duration_ticks, TickCount::new(end - 1105));
            let seconds = probe.approximate_duration_seconds.unwrap();
            assert!((seconds - (end - 1105) as f64 / 14_112_000.0).abs() < 1e-12);
        };
        // The estimate of the end is 40 s, and the length from the start less than that. The end of the
        // last packet is 20.026122 s. The decode starts 10 s in front of it.
        let (probe, reads) = AudioAnswers::default().probe();
        has_the_times(&probe.unwrap());
        let to_the_end = "%+1000000000";
        assert_eq!(
            reads,
            [
                "%+#1".to_owned(),
                format!("29.000000{to_the_end}"),
                format!("10.026122{to_the_end}"),
            ]
        );

        // The estimate lies behind the end of the file, and ffprobe lists no packet there.
        let (probe, reads) = AudioAnswers {
            near: "",
            ..AudioAnswers::default()
        }
        .probe();
        has_the_times(&probe.unwrap());
        assert_eq!(reads[2], format!("0.000000{to_the_end}"));

        // ffprobe gives no length.
        let (probe, reads) = AudioAnswers {
            length: None,
            ..AudioAnswers::default()
        }
        .probe();
        has_the_times(&probe.unwrap());
        assert_eq!(reads[1], format!("0.000000{to_the_end}"));

        // The first run gives the start of the container for a stream that starts later.
        let (probe, _) = AudioAnswers {
            start: Some(0),
            ..AudioAnswers::default()
        }
        .probe();
        has_the_times(&probe.unwrap());
        // It leaves out the samples that the encoder added in front of the sound, and the first packet has
        // them.
        let (probe, _) = AudioAnswers {
            start: Some(353_600),
            ..AudioAnswers::default()
        }
        .probe();
        assert_eq!(probe.unwrap().video_start_pts, Some(Pts::new(353_600)));

        // A file that is shorter than 10 s decodes from its start.
        let (probe, reads) = AudioAnswers {
            all: "pts=14112000|duration=368640",
            frames: "pts=14112000|nb_samples=1152",
            length: Some("1.02"),
            ..AudioAnswers::default()
        }
        .probe();
        assert_eq!(probe.unwrap().video_end_pts, Some(Pts::new(14_480_640)));
        assert_eq!(reads.last().unwrap(), &format!("0.000000{to_the_end}"));
    }

    #[cfg(unix)]
    #[test]
    fn an_audio_source_without_a_start_or_an_exact_end_is_refused() {
        let missing = |answers: AudioAnswers| match answers.probe().0 {
            Err(ProbeError::Parse {
                source: ProbeParseError::Invalid(ProbeDataError::MissingField { field }),
                ..
            }) => field,
            other => panic!("{other:?}"),
        };
        for first in [
            r#"{"packets":[{"pts":"N/A"}],"streams":[{"time_base":"1/14112000"}]}"#,
            r#"{"packets":[],"streams":[{"time_base":"1/14112000"}]}"#,
        ] {
            let answers = AudioAnswers {
                first,
                ..AudioAnswers::default()
            };
            assert_eq!(missing(answers), "streams.audio.start_pts");
        }
        for answers in [
            AudioAnswers {
                near: "",
                all: "",
                ..AudioAnswers::default()
            },
            // The decoder gives no frame, or the last one lies in front of the start.
            AudioAnswers {
                frames: "",
                ..AudioAnswers::default()
            },
            AudioAnswers {
                frames: "pts=0|nb_samples=1",
                ..AudioAnswers::default()
            },
        ] {
            assert_eq!(missing(answers), "streams.audio.end_pts");
        }
        // A read that fails is not an unknown end, as it is for a video.
        for answers in [
            AudioAnswers {
                near: "fail",
                ..AudioAnswers::default()
            },
            AudioAnswers {
                frames: "fail",
                ..AudioAnswers::default()
            },
        ] {
            assert!(matches!(
                answers.probe().0,
                Err(ProbeError::ProcessFailed { code: Some(1), .. })
            ));
        }
    }

    #[test]
    fn the_import_probe_reads_the_start_and_the_end_of_real_audio_files() {
        let Some((ffmpeg, ffprobe)) = real_tools() else {
            return;
        };
        let dir = crate::flv::test_support::TestDirectory::new();
        let sound = |name: &str, seconds: u32, arguments: &[&str]| {
            let source = format!("anoisesrc=r=48000:d={seconds}:a=0.5:seed=1");
            let path = dir.path.join(name);
            let input = ["-f", "lavfi", "-i", &source];
            run_real_ffmpeg(&ffmpeg, &[&input[..], arguments].concat(), &path);
            path
        };
        // ffprobe estimates the length of a raw AAC file from the bitrate of its first packets.
        let mut raw = std::fs::read(sound("low.aac", 5, &["-b:a", "32k"])).unwrap();
        raw.extend(std::fs::read(sound("high.aac", 20, &["-b:a", "128k"])).unwrap());
        let joined = dir.path.join("sound.aac");
        std::fs::write(&joined, raw).unwrap();
        let estimate = probe_media_within(&ffprobe, &joined, PROBE_TIMEOUT).unwrap();
        assert!(estimate.approximate_duration_seconds.unwrap() > 50.0);

        let aac = ["-c:a", "aac"];
        let shifted = [&aac[..], &["-output_ts_offset", "1000"]].concat();
        // The file has no length, like one that a web page recorded.
        let live = [&aac[..], &["-live", "1"]].concat();
        // The second track is the preferred one, and it starts 12 s behind the first one. ffprobe gives
        // the start of the file for it.
        let late = ["-itsoffset", "12", "-f", "lavfi", "-i"];
        let tracks = ["-map", "0:a", "-map", "1:a", "-c:a", "flac"];
        let preferred = ["-disposition:a:0", "0", "-disposition:a:1", "default"];
        let late = [&late[..], &["anoisesrc=r=48000:d=5"], &tracks, &preferred].concat();
        // Each other file has 25 s of sound. The encoder of AAC adds 1024 samples in front of it, and it
        // fills the last packet. An MP4 and a Matroska file tell the decoder to remove both parts, but a
        // raw file and an MPEG-TS do not. The muxer of the MPEG-TS sets the start of the sound to 1.4 s.
        let ts = 90_000 * 10_014 / 10 - 1920;
        for (path, rate, start, end) in [
            (joined, 28_224_000, 0, (236 + 939) * 1024 * 588),
            (sound("sound.wav", 25, &[]), 48_000, 0, 1_200_000),
            (sound("sound.m4a", 25, &aac), 48_000, 0, 1_200_000),
            (sound("sound.mka", 25, &live), 1000, 0, 25_000),
            (
                sound("sound.ts", 25, &shifted),
                90_000,
                ts,
                ts + 1173 * 1920,
            ),
            (sound("late.mka", 17, &late), 1000, 12_000, 17_000),
        ] {
            let probe = probe_media(&ffprobe, &path).unwrap();
            assert!(probe.audio_only, "{path:?}");
            assert_eq!(probe.video_time_base, Rational::new(1, rate).unwrap());
            assert_eq!(probe.video_start_pts, Some(Pts::new(start)), "{path:?}");
            assert_eq!(probe.video_end_pts, Some(Pts::new(end)), "{path:?}");
            assert_eq!(probe.video_duration_ticks, TickCount::new(end - start));
            let seconds = probe.approximate_duration_seconds.unwrap();
            assert!((seconds - (end - start) as f64 / rate as f64).abs() < 1e-9);
            // The probe of an export reads the time stream too, but not its exact end.
            let cancel = AtomicBool::new(false);
            let reprobe = probe_media_until_canceled(&ffprobe, &path, &cancel).unwrap();
            assert!(reprobe.audio_only, "{path:?}");
            assert_eq!(reprobe.video_time_base, probe.video_time_base);
            assert_eq!(reprobe.video_end_pts, None);
        }
    }

    #[test]
    fn the_gaps_of_a_real_source_do_not_depend_on_the_ranges_of_the_read() {
        let Some((ffmpeg, ffprobe)) = real_tools() else {
            return;
        };
        // The audio has no samples from 3 s to 4 s, from 30 s to 32 s, and behind 58 s.
        let dir = crate::flv::test_support::TestDirectory::new();
        let sound = "sine=440:r=48000:d=58,\
                     aselect='not(between(t,3,4)+between(t,30,32))'";
        let sound = ["-f", "lavfi", "-i", sound];
        let pictures = ["-f", "lavfi", "-i", "testsrc2=s=64x48:r=5:d=60"];
        let both = [&sound[..], &pictures, &["-map", "0", "-map", "1"]].concat();
        // The Matroska file with pictures has no index for its audio.
        for (name, input, codec) in [
            ("sound.mkv", &sound[..], "aac"),
            ("pictures.mkv", &both, "aac"),
            ("sound.ts", &sound, "mp2"),
        ] {
            let path = dir.path.join(name);
            run_real_ffmpeg(&ffmpeg, &[input, &["-c:a", codec]].concat(), &path);
            // The timeline of the MPEG-TS starts later.
            let start = probe_media_start(&ffprobe, &path);
            let at = |text: &str| start.add(seconds(text)).unwrap();
            let counted = [
                (None, at("5")),
                (Some(at("29.5")), at("33")),
                (Some(at("50")), at("70")),
            ];
            // The ranges of the export go 12 s farther. The last two then overlap.
            let read = [
                (None, at("17")),
                (Some(at("17.5")), at("45")),
                (Some(at("38")), at("82")),
            ];
            // With the range from the start of the file, and without it.
            for (first, runs) in [(0, (3, 2)), (1, (2, 1))] {
                let (counted, read) = (&counted[first..], &read[first..]);
                let answer = |ranges: &[(Option<Rational>, Rational)]| {
                    let read = AudioGapRead {
                        stream_index: 0,
                        sample_rate: 48_000,
                        ranges,
                        counted,
                        input_ends: &[],
                        min_gap: seconds("0.1"),
                        flv: None,
                        timeout: PROBE_TIMEOUT,
                        check: &SourceCheck::alone(ranges),
                    };
                    probe_audio_gaps(&ffprobe, &path, &read, &AtomicBool::new(false)).unwrap()
                };
                let (near, far) = (answer(counted), answer(read));
                assert_eq!((near.formats.len(), far.formats.len()), runs, "{name}");
                // One range for all, as the export reads a Matroska file.
                let together = answer(&[(read[0].0, at("82"))]);
                assert_eq!(together.formats.len(), 1, "{name}");

                // One run that reads all ranges, as before ADR 098.
                let intervals: Vec<String> = counted
                    .iter()
                    .map(|&range| read_interval_argument(range).unwrap())
                    .collect();
                let output = crate::procutil::command_without_console(&ffprobe)
                    .args(audio_gap_arguments(
                        "0",
                        &intervals.join(","),
                        path.as_os_str(),
                    ))
                    .output()
                    .unwrap();
                assert!(output.status.success());
                let ranges = CountedRanges::new(counted).unwrap();
                let fold =
                    FrameFold::new(48_000, seconds("0.1"), ranges, formats_at(48_000)).unwrap();
                let run = read_frame_lines(&output.stdout[..], fold, |_| {}).unwrap();
                let one_run = without_formats(answer_of(run).unwrap());

                // The audio in front of the first In point, a hole, and the time between the
                // ranges.
                assert!(one_run.gaps.len() >= 3, "{name}: {:?}", one_run.gaps);
                for (kind, answer) in [("near", near), ("far", far), ("together", together)] {
                    assert_eq!(without_formats(answer), one_run, "{name} {kind} {first}");
                }
            }
        }
    }

    /// The start of the container of `path`, which holds no video.
    fn probe_media_start(ffprobe: &Path, path: &Path) -> Rational {
        let output = crate::procutil::command_without_console(ffprobe)
            .args(["-v", "error", "-show_entries", "format=start_time"])
            .args(["-of", "csv=p=0"])
            .arg(path)
            .output()
            .unwrap();
        seconds(std::str::from_utf8(&output.stdout).unwrap().trim())
    }

    #[test]
    fn the_import_probe_seeks_to_the_tail_of_a_real_transport_stream_with_an_offset() {
        let Some((ffmpeg, ffprobe)) = real_tools() else {
            return;
        };
        // 32 s at 25 fps with B-frames, from 1000 s: 800 frames of 3600 ticks of 1/90000. The
        // read starts at about 1023 s, so it runs the seek, the container start and the margin.
        let dir = crate::flv::test_support::TestDirectory::new();
        let path = dir.path.join("offset.ts");
        run_real_ffmpeg(
            &ffmpeg,
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc2=s=160x120:r=25:d=32",
                "-c:v",
                "libx264",
                "-bf",
                "3",
                "-g",
                "50",
                "-output_ts_offset",
                "1000",
                "-f",
                "mpegts",
            ],
            &path,
        );
        let probe = probe_media(&ffprobe, &path).unwrap();
        assert_eq!(probe.video_time_base, Rational::new(1, 90000).unwrap());
        let start = probe.video_start_pts.unwrap().value();
        assert!(start > 1000 * 90000, "{start}");
        let end = probe.video_end_pts.unwrap().value();
        assert_eq!(end - start, 800 * 3600);

        // An approximate duration 40 s too long starts the read past the end, where the TS
        // answers a part of the tail without a keyframe. The read from the start gives the
        // same end.
        let mut long = probe.clone();
        long.approximate_duration_seconds = probe.approximate_duration_seconds.map(|d| d + 40.0);
        assert_eq!(probe_video_end(&ffprobe, &path, &long), Some(Pts::new(end)));
        // Without a container start, the exact start of the video places the read.
        let mut without_start = probe.clone();
        without_start.format_start_time = None;
        assert_eq!(
            probe_video_end(&ffprobe, &path, &without_start),
            Some(Pts::new(end))
        );
    }

    fn parse_value(value: Value) -> Result<MediaProbe, ProbeParseError> {
        parse_probe_json(&serde_json::to_vec(&value).unwrap())
    }

    fn base_probe() -> Value {
        serde_json::json!({
            "streams": [{
                "index": 2,
                "codec_type": "video",
                "codec_name": "h264",
                "profile": "High",
                "pix_fmt": "yuv420p",
                "bits_per_raw_sample": "8",
                "width": 1920,
                "height": 1080,
                "time_base": "1/90000",
                "start_pts": "-1800",
                "duration_ts": "900000",
                "duration": "10.01",
                "avg_frame_rate": "30000/1001",
                "r_frame_rate": "30/1",
                "nb_frames": "N/A",
                "disposition": {"default": 1, "attached_pic": 0}
            }],
            "format": {
                "format_name": "mov,mp4,m4a,3gp,3g2,mj2",
                "format_long_name": "QuickTime / MOV",
                "duration": "10.02"
            }
        })
    }

    #[test]
    fn runs_in_order_answer_in_the_order_of_the_jobs_and_run_as_many_as_the_workers() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::Barrier;
        let jobs: Vec<usize> = (0..64).collect();
        let working = AtomicUsize::new(0);
        let most = AtomicUsize::new(0);
        // The first eight jobs wait for each other, so they can only finish when eight run at
        // the same time. The bound below then shows that no more than eight ever do.
        let first_eight = Barrier::new(8);
        let answers = run_in_order(&jobs, 8, &AtomicBool::new(false), |job, _| {
            let now = working.fetch_add(1, Ordering::SeqCst) + 1;
            most.fetch_max(now, Ordering::SeqCst);
            if *job < 8 {
                first_eight.wait();
            }
            working.fetch_sub(1, Ordering::SeqCst);
            Ok::<usize, ()>(job * 10)
        });
        let answers: Vec<usize> = answers.into_iter().map(|a| a.unwrap().unwrap()).collect();
        assert_eq!(answers, (0..64).map(|job| job * 10).collect::<Vec<_>>());
        assert_eq!(most.load(Ordering::SeqCst), 8);
    }

    #[test]
    fn runs_in_order_start_nothing_new_after_a_failure_or_a_cancel() {
        use std::sync::atomic::AtomicUsize;
        let jobs: Vec<usize> = (0..200).collect();
        let started = AtomicUsize::new(0);
        let answers = run_in_order(&jobs, 1, &AtomicBool::new(false), |job, _| {
            started.fetch_add(1, Ordering::SeqCst);
            if *job == 3 {
                Err("failed")
            } else {
                Ok(*job)
            }
        });
        assert_eq!(started.load(Ordering::SeqCst), 4);
        assert_eq!(answers[3], Some(Err("failed")));
        assert!(answers[4..].iter().all(Option::is_none));

        let canceled = AtomicBool::new(true);
        let answers = run_in_order(&jobs, 8, &canceled, |job, _| Ok::<usize, ()>(*job));
        assert!(answers.iter().all(Option::is_none));

        let none: Vec<usize> = Vec::new();
        assert!(
            run_in_order(&none, 8, &AtomicBool::new(false), |job, _| Ok::<usize, ()>(
                *job
            ))
            .is_empty()
        );
    }

    #[test]
    fn a_run_that_works_sees_that_another_one_failed_or_panicked() {
        use std::sync::Barrier;
        for panics in [false, true] {
            let both_work = Barrier::new(2);
            let seen = AtomicBool::new(false);
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run_in_order(&[0, 1], 2, &AtomicBool::new(false), |job, failed| {
                    both_work.wait();
                    if *job == 1 {
                        assert!(!panics, "the panic of the test of the runs");
                        return Err("failed");
                    }
                    let deadline = Instant::now() + Duration::from_secs(20);
                    while !failed.load(Ordering::SeqCst) && Instant::now() < deadline {
                        thread::sleep(Duration::from_millis(1));
                    }
                    seen.store(failed.load(Ordering::SeqCst), Ordering::SeqCst);
                    Ok(())
                })
            }));
            assert_eq!(outcome.is_err(), panics);
            assert!(seen.load(Ordering::SeqCst), "{panics}");
        }
    }

    #[test]
    fn a_run_that_panics_stops_the_others_and_reaches_the_caller() {
        use std::sync::atomic::AtomicUsize;
        let jobs: Vec<usize> = (0..200).collect();
        let started = AtomicUsize::new(0);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_in_order(&jobs, 1, &AtomicBool::new(false), |job, _| {
                started.fetch_add(1, Ordering::SeqCst);
                assert!(*job != 2, "the operating system refused a thread");
                Ok::<usize, ()>(*job)
            })
        }));
        assert!(outcome.is_err());
        assert_eq!(started.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn the_answers_of_the_runs_join_in_order_and_the_first_failure_wins() {
        let join = |answers| join_range_answers(answers, seconds("0.1"));
        let ok = |csv: &str| Some(Ok(run_of_lines(&frame_lines(csv), 1000).unwrap()));
        let failed = || {
            Some(Err(ProbeError::ProcessFailed {
                code: Some(1),
                stderr: Vec::new(),
            }))
        };
        let frames = |answers| without_formats(join(answers).unwrap());
        // The runs overlap, one holds nothing, and their order does not change the answer.
        let expected = frames_of("1,1000\n1.5,1000\n5,2000\n", 1000);
        assert_eq!(
            frames(vec![ok("1,1000\n5,2000"), ok(""), ok("1.5,1000\n")]),
            expected
        );
        assert_eq!(
            frames(vec![ok("1.5,1000\n"), ok("1,1000\n5,2000"), ok("")]),
            expected
        );
        assert_eq!(expected.gaps, vec![gap(None, "1"), gap(Some("2.5"), "5")]);
        // A frame without a timestamp at the start of a slice ends where the next frame of that
        // slice starts. It does not follow the last frame of the slice in front.
        assert_eq!(
            frames(vec![ok("1,1000\n"), ok("N/A,500\n9,1000\n")]).gaps,
            vec![gap(None, "1"), gap(Some("2"), "8.5")]
        );
        // Frames with no place say nothing about the frames of another slice.
        assert_eq!(
            frames(vec![ok("N/A,5000\n"), ok("1,1000\n"), ok("N/A,5000\n")]),
            frames_of("1,1000\n", 1000)
        );
        // The list of each run stays a list of its own, in the order of the runs.
        let formats = |csv: &str| run_of_lines(&frame_lines(csv), 1000).unwrap().formats;
        assert_eq!(
            join(vec![ok("1,1000\n2,1000\n"), ok(""), ok("3,1000\n")])
                .unwrap()
                .formats,
            vec![
                formats("1,1000\n2,1000\n"),
                RangeFormats::default(),
                formats("3,1000\n"),
            ]
        );
        // A run that stopped in front of the failure does not hide it: it never started, or it
        // worked when the other one failed.
        let ended = || Some(Err(ProbeError::Canceled));
        assert!(matches!(
            join(vec![ok("1,2"), None, ended(), failed(), None]),
            Err(ProbeError::ProcessFailed { .. })
        ));
        assert!(matches!(
            join(vec![ok("1,2"), ended()]),
            Err(ProbeError::Canceled)
        ));
        assert!(matches!(
            join(vec![failed(), ok("1,2")]),
            Err(ProbeError::ProcessFailed { .. })
        ));
        // Skipped runs and no failure: only a cancel skips a run then.
        assert!(matches!(
            join(vec![ok("1,2"), None]),
            Err(ProbeError::Canceled)
        ));
        assert_eq!(frames(Vec::new()), AudioFrames::default());
    }
}
