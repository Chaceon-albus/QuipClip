//! What the first probe can miss about audio that starts late in a file (ADR 014): the first packet
//! of the stream ([`probe_first_audio_packet`]), and the sample rate at the place of that packet
//! ([`probe_audio_sample_rate_at`]).

use super::fields::{parse_optional_i64_value, parse_optional_text_i64};
use super::process::{finish_probe_run_with, run_probe_process};
use super::{
    ProbeDataError, ProbeError, ProbeInput, ProbeParseError, PROBE_POLL_INTERVAL, PROBE_TIMEOUT,
};
use crate::time::{pts_seconds, Pts, Rational};
use serde::Deserialize;
use serde_json::Value;
use std::ffi::OsStr;
use std::path::Path;
use std::sync::atomic::AtomicBool;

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
/// [`super::probe_media`] analyzes about the first 5 s of a file. In a Matroska, MPEG-TS or MPEG-PS
/// source whose audio starts later than that, it reports the start of the container as the start of
/// the audio (ADR 014 measurements 22 and 25). After the same analysis, this run reads packets
/// until the first packet of the one stream, and decodes none of them, so it finds that start at
/// any distance. [`super::AudioProbe::take_first_packet`] applies its time. Its position and the id
/// of the stream let [`probe_audio_sample_rate_at`] read a sample rate that the analysis missed.
///
/// The answer is `None` only when the stream holds no packet, as far as this read can tell; see
/// [`first_packet_answer`]. The runner, the deadline and the cancel rule are those of
/// [`super::probe_output_audio`] (`procutil`, ADR 018).
pub fn probe_first_audio_packet(
    ffprobe_path: &Path,
    media_path: &Path,
    stream_index: u32,
    cancel: &AtomicBool,
) -> Result<Option<FirstAudioPacket>, ProbeError> {
    let input = ProbeInput::any(ffprobe_path, media_path);
    read_first_audio_packet(input, stream_index, cancel)
}

/// The body of [`probe_first_audio_packet`], with the limit of `input` for its run.
pub(in crate::ffmpeg) fn read_first_audio_packet(
    input: ProbeInput<'_>,
    stream_index: u32,
    cancel: &AtomicBool,
) -> Result<Option<FirstAudioPacket>, ProbeError> {
    let stream = stream_index.to_string();
    let options = [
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
    ];
    let run = run_probe_process(
        input.ffprobe,
        &input.arguments(&options),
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
pub(super) fn first_packet_answer(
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
/// that field `None`: the caller then keeps what [`super::probe_media`] reported for it.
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
pub(super) fn parse_stream_id(value: Option<&str>) -> Option<u32> {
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

/// Run the resolved ffprobe executable to read the sample rate of the stream with the id
/// `stream_id`, with the file read from the byte `position`, within [`PROBE_TIMEOUT`], and stop it
/// when `cancel` is set.
///
/// In an MPEG-TS or MPEG-PS source whose audio starts after the analysis of [`super::probe_media`],
/// the probe reads no packet of the audio stream and reports a sample rate of 0 (ADR 014
/// measurements 22 and 25). Only the packets of the stream carry the rate. This run starts its own
/// analysis at the position of the first of them, which [`probe_first_audio_packet`] read, so it
/// reads that packet within its first 5 s however late the audio starts (measurement 25). The
/// demuxer finds the program tables again after the skip, but it can number the streams in another
/// order, so the stream is selected by its id and not by its index.
///
/// The answer is `None` when no stream with that id reports a positive rate. The runner, the
/// deadline and the cancel rule are those of [`super::probe_output_audio`] (`procutil`, ADR 018).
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
