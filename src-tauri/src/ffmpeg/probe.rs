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
mod tests;
