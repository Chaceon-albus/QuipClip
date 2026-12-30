//! The checks of an input that opens a slice of an FLV: the frames at its start
//! ([`probe_slice_start`], ADR 046), and whether it has its audio stream
//! ([`probe_has_audio_stream`], ADR 098).

use super::process::{finish_probe_run_with, run_probe_process};
use super::{invalid_frames, ProbeError, ProbeParseError, PROBE_POLL_INTERVAL};
use crate::time::Rational;
use std::ffi::OsStr;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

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
pub(super) fn parse_slice_start(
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
