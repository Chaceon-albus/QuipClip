//! The exclusive end of the video of a source from its last packets ([`probe_video_end`], ADR 052).

use super::fields::parse_optional_i64_value;
use super::process::{finish_probe_run_with, run_probe_process};
use super::{MediaProbe, ProbeInput, ProbeParseError, PROBE_POLL_INTERVAL};
use crate::time::{format_seconds, pts_seconds, Pts, Rational};
use serde::Deserialize;
use serde_json::Value;
use std::ffi::OsStr;
use std::path::Path;
use std::time::Duration;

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
/// Shorter than [`super::PROBE_TIMEOUT`]: the import waits for this run after the first one, and it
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
    read_video_end(ProbeInput::any(ffprobe_path, media_path), probe)
}

/// The body of [`probe_video_end`], with the limit of `input` for each run.
pub(super) fn read_video_end(input: ProbeInput<'_>, probe: &MediaProbe) -> Option<Pts> {
    let video_start = video_start_seconds(probe);
    let first = video_tail_start(
        probe.format_start_time,
        video_start,
        probe.approximate_duration_seconds,
    )?;
    match read_video_tail(input, probe, first)? {
        VideoTail::Read(end) => end,
        VideoTail::WithoutKeyframe => {
            let restart = video_tail_restart(probe.format_start_time, video_start)?;
            if restart >= first {
                return None;
            }
            match read_video_tail(input, probe, restart)? {
                VideoTail::Read(end) => end,
                VideoTail::WithoutKeyframe => None,
            }
        }
    }
}

/// One run of [`probe_video_end`] from `start` seconds. `None` when the run fails.
fn read_video_tail(
    input: ProbeInput<'_>,
    probe: &MediaProbe,
    start: Rational,
) -> Option<VideoTail> {
    let interval = video_tail_interval(start)?;
    let stream = probe.video_stream_index.to_string();
    let options = [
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
    ];
    let run = run_probe_process(
        input.ffprobe,
        &input.arguments(&options),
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
pub(in crate::ffmpeg) fn video_tail_interval(start: Rational) -> Option<String> {
    let start = format_seconds(start, 6)?;
    Some(format!("{start}%+{VIDEO_TAIL_LENGTH_SECONDS}"))
}

/// The exact time of the first video frame of `probe` in seconds, or `None` when the probe gives
/// no start or the time base cannot carry it.
pub(super) fn video_start_seconds(probe: &MediaProbe) -> Option<Rational> {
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
pub(in crate::ffmpeg) fn video_tail_start(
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
pub(in crate::ffmpeg) fn video_tail_restart(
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
pub(super) fn nominal_interval_ticks(
    rate: Option<Rational>,
    time_base: Rational,
) -> Option<Rational> {
    let rate = rate.filter(|rate| rate.num() > 0)?;
    rate.mul(time_base)?
        .recip()
        .filter(|interval| interval.num() > 0)
}

/// A number of ticks rounded up to a whole tick. A positive value, such as a frame interval,
/// gives at least 1.
pub(super) fn ceil_to_ticks(value: Rational) -> i64 {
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
