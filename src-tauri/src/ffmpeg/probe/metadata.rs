//! The parse of the JSON of `-show_format -show_streams`, and its normalization into a
//! [`MediaProbe`]: the choice of the streams, the pictures, the audio streams and the times.

use super::fields::{
    json_integer, optional_positive_rational, parse_decimal_seconds, parse_optional_i64_value,
    parse_optional_text_i64, parse_sample_aspect_ratio, required_json_integer, required_text,
};
use super::{
    zero_seconds, AudioProbe, ListedAudioStream, MediaProbe, ProbeDataError, ProbeParseError,
};
use crate::time::{pts_seconds, FrameCount, Pts, Rational, TickCount};
use serde::Deserialize;
use serde_json::Value;
use std::fmt;

/// Parse and normalize ffprobe JSON without invoking a process.
pub fn parse_probe_json(json: &[u8]) -> Result<MediaProbe, ProbeParseError> {
    let raw: RawProbe = serde_json::from_slice(json)?;
    normalize(raw).map_err(Into::into)
}

#[derive(Deserialize)]
pub(super) struct RawProbe {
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

/// [`normalize`]. `takes_flv_audio` also takes an FLV with no video, which only
/// [`super::probe_audio_copy`] does.
pub(super) fn normalize_with(
    raw: RawProbe,
    takes_flv_audio: bool,
) -> Result<MediaProbe, ProbeDataError> {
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
pub(super) fn parse_tag_duration(value: Option<&str>) -> Option<Rational> {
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
