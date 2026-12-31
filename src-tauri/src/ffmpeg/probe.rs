//! ffprobe execution and normalization for imported media, and for the finished file of an
//! export that writes no video ([`probe_output_audio`]).
//!
//! This file has the facts of a source ([`MediaProbe`]), the failures of every probe
//! ([`ProbeError`]), and the probes of a whole source ([`probe_media`] and its forms). The modules
//! have the rest:
//!
//! - `access` limits what the runs for a source of an MCP client can open.
//! - `process` runs ffprobe with a deadline, a cancel and bounded reads. It can run several at once.
//! - `metadata` parses and normalizes the JSON of a source. `fields` parses its single values.
//! - `output_audio` probes the finished file of an export that writes no video.
//! - `first_packet` reads the first packet of an audio stream, and the sample rate at its place.
//! - `video_tail` reads the end of the video from its last packets.
//! - `flv_extent` corrects the probe of an FLV with its tags. `flv_slices` checks the start of an
//!   input that opens a slice of an FLV.
//! - `audio_gaps` reads the gaps and the formats of an audio stream. `ranges` joins and writes the
//!   ranges of that read, and `audio_frames` folds the frames of its answer.

mod access;
mod audio_frames;
mod audio_gaps;
mod fields;
mod first_packet;
mod flv_extent;
mod flv_slices;
mod metadata;
mod output_audio;
mod process;
mod ranges;
mod video_tail;

use crate::ffmpeg::audio_source;
use crate::time::{FrameCount, Pts, Rational, TickCount};
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::ffi::OsStr;
use std::fmt;
use std::io;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use flv_extent::{correct_flv_file, flv_video_end};
use metadata::{normalize_with, RawProbe};
use process::{finish_probe_run_with, run_probe_process};
use video_tail::read_video_end;

pub use access::{ProbeAccess, ONE_FILE_FORMATS};
pub use audio_frames::{AudioFrames, AudioGap, FINE_GAP_MILLISECONDS};
pub use audio_gaps::{probe_audio_gaps, AudioGapRead};
pub use first_packet::{
    parse_first_packet_json, parse_sample_rate_json, probe_audio_sample_rate_at,
    probe_first_audio_packet, FirstAudioPacket,
};
pub use flv_extent::correct_flv_probe;
pub use flv_slices::{probe_has_audio_stream, probe_slice_start, DecodedAudioFrame, SliceStart};
pub use metadata::parse_probe_json;
pub use output_audio::{parse_output_audio_json, probe_output_audio, OutputAudioProbe};
pub use video_tail::{
    parse_video_tail_json, probe_video_end, video_end_from_packets, TailPacket, VideoTail,
};

pub(super) use access::ProbeInput;
pub(super) use audio_frames::{FRAME_LINE_LIMIT, MOST_AUDIO_GAPS};
pub(super) use audio_gaps::RANGE_READ_WORKERS;
pub(super) use fields::parse_sample_aspect_ratio;
pub(super) use first_packet::read_first_audio_packet;
pub(super) use process::{answered, run_in_order, run_probe_process_with};
pub(super) use ranges::{join_ranges, joined_ranges};
pub(super) use video_tail::{video_tail_interval, video_tail_restart, video_tail_start};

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
    /// `format.duration` can be the end timestamp: see `metadata::approximate_duration` and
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
    /// picture upright. See `metadata::display_rotation`.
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
    /// that matches. That is not always the stream that `metadata::preferred_stream` picks, which
    /// prefers the stream that carries the `default` disposition: the two rules disagree
    /// whenever the default audio stream is not the first audio stream. One test fixture
    /// shows that case — `preferred_stream` returns stream 2, and `[0:a]`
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

/// A [`ProbeParseError`] for an answer of [`probe_audio_gaps`] that cannot be read.
pub(super) fn invalid_frames(detail: &'static str) -> ProbeParseError {
    ProbeParseError::Invalid(ProbeDataError::InvalidFrames { detail })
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

fn zero_seconds() -> Rational {
    Rational::new(0, 1).expect("0/1 always reduces to a valid Rational")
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
/// (ADR 058).
pub fn probe_media_up_to(
    ffprobe_path: &Path,
    media_path: &Path,
    size: u64,
) -> Result<MediaProbe, ProbeError> {
    probe_import(ffprobe_path, media_path, size, ProbeAccess::Any)
}

/// [`probe_media_up_to`] with the limit `access` for each run of ffprobe. The import uses this form.
///
/// The reader of the tags of an FLV opens the file itself. It runs only after ffprobe took the file as an
/// FLV, and an FLV names no other file.
pub fn probe_import(
    ffprobe_path: &Path,
    media_path: &Path,
    size: u64,
    access: ProbeAccess,
) -> Result<MediaProbe, ProbeError> {
    let input = ProbeInput {
        ffprobe: ffprobe_path,
        media: media_path,
        access,
    };
    let (mut probe, extent) = probe_media_and_flv_extent(input, PROBE_TIMEOUT, None, size)?;
    if probe.audio_only {
        audio_source::take_times(input, &mut probe)?;
        return Ok(probe);
    }
    probe.video_end_pts = extent
        .and_then(|extent| extent.last_video_pts)
        .and_then(|last_ms| flv_video_end(&probe, last_ms))
        .or_else(|| read_video_end(input, &probe));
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
    let input = ProbeInput::any(ffprobe_path, media_path);
    probe_media_and_flv_extent(input, timeout, cancel, u64::MAX).map(|(probe, _)| probe)
}

/// The first run of every probe of a source, with the extent that the tags of an FLV gave, when
/// the file is an FLV that the reader can read. The tags are read from the first `size` bytes.
fn probe_media_and_flv_extent(
    input: ProbeInput<'_>,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
    size: u64,
) -> Result<(MediaProbe, Option<crate::flv::locate::Extent>), ProbeError> {
    let run = run_first_probe(input, timeout, cancel)?;
    let mut probe = finish_probe_run(run, timeout)?;
    // The tags give the length of an FLV better than ffprobe does.
    let extent = correct_flv_file(&mut probe, input.media, size);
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
    let input = ProbeInput::any(ffprobe_path, copy_path);
    let run = run_first_probe(input, PROBE_TIMEOUT, Some(cancel))?;
    finish_probe_run_with(run, PROBE_TIMEOUT, |json| {
        let raw: RawProbe = serde_json::from_slice(json)?;
        normalize_with(raw, true).map_err(Into::into)
    })
}

/// The run of ffprobe that lists the container and the streams of the file of `input`.
fn run_first_probe(
    input: ProbeInput<'_>,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<ProbeRun, ProbeError> {
    let options = [
        OsStr::new("-v"),
        OsStr::new("error"),
        OsStr::new("-of"),
        OsStr::new("json"),
        OsStr::new("-show_format"),
        OsStr::new("-show_streams"),
    ];
    run_probe_process(
        input.ffprobe,
        &input.arguments(&options),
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

/// Turn one finished run into a probe or into the failure it reports.
///
/// Separate from [`probe_media_within`] so the four outcomes -- killed at the deadline, a
/// non-zero exit, unparsable output, and a good probe -- are each reachable from a test
/// without a real `ffprobe` and without waiting for a real deadline.
fn finish_probe_run(run: ProbeRun, timeout: Duration) -> Result<MediaProbe, ProbeError> {
    finish_probe_run_with(run, timeout, parse_probe_json)
}

// The tests take these names from here with `use super::*`.
#[cfg(test)]
use self::{
    audio_frames::{read_frame_lines, FrameFold, FrameLine, FrameStretches, RangeFrames},
    audio_gaps::{audio_gap_arguments, finish_frames_run, join_range_answers, joined_slices},
    first_packet::{first_packet_answer, parse_stream_id},
    flv_slices::parse_slice_start,
    metadata::parse_tag_duration,
    ranges::{read_interval_argument, requested_range, CountedRanges},
    video_tail::video_start_seconds,
};
#[cfg(test)]
use crate::ffmpeg::{
    audio_check::SourceCheck,
    audio_formats::{FormatFold, FormatFrame, FrameTime, RangeFormats},
    export::flv_input::{FlvInput, InputSlice},
};
#[cfg(all(test, unix))]
use process::STDOUT_CAPTURE_LIMIT;
#[cfg(test)]
use serde_json::Value;
#[cfg(test)]
use std::{borrow::Cow, io::Read, sync::atomic::Ordering, thread, time::Instant};

#[cfg(test)]
mod tests;
