//! The tests of the plan. This file has the fixtures that the topics share.

use super::*;
use crate::ffmpeg::audio_formats::{FormatFold, FormatFrame, FrameTime, RangeFormats};
use crate::ffmpeg::probe::AudioProbe;
use crate::settings::{AudioChannels, Container, Quality, QualityKind};
use std::collections::HashMap;
use std::path::PathBuf;

mod audio_copy;
mod audio_output;
mod gaps;
mod geometry;
mod preflight;
mod streams;
mod timing;

// -- build_plan fixtures --------------------------------------------------------------

// `source_path_is_valid` requires an absolute path, and Windows's `Path::is_absolute`
// requires a prefix (a drive letter or a UNC root) as well as a root: a Unix-style
// `/media/source.mp4` is not absolute there. These constants exist so every test
// gets a path `source_path_is_valid`/`destination_path_is_invalid` actually accepts on
// the platform CI runs the test suite on, rather than only on Unix.
#[cfg(windows)]
const SOURCE: &str = r"C:\media\source.mp4";
#[cfg(windows)]
const SOURCE_PARENT: &str = r"C:\media";
#[cfg(windows)]
const DESTINATION: &str = r"C:\export\out.mp4";
#[cfg(windows)]
const DESTINATION_PARENT: &str = r"C:\export";

#[cfg(not(windows))]
const SOURCE: &str = "/media/source.mp4";
#[cfg(not(windows))]
const SOURCE_PARENT: &str = "/media";
#[cfg(not(windows))]
const DESTINATION: &str = "/export/out.mp4";
#[cfg(not(windows))]
const DESTINATION_PARENT: &str = "/export";

fn boundary(in_pts: i64, out_pts: i64) -> SegmentBoundary {
    SegmentBoundary {
        source: 0,
        in_pts: Pts::new(in_pts),
        out_pts: Pts::new(out_pts),
    }
}

pub(crate) fn sample_probe() -> MediaProbe {
    MediaProbe {
        format_names: vec!["mov,mp4,m4a,3gp,3g2,mj2".to_owned()],
        format_long_name: None,
        format_start_time: None,
        format_end_time: None,
        audio_only: false,
        video_codec: "h264".to_owned(),
        video_profile: None,
        pixel_format: None,
        bit_depth: None,
        width: 1920,
        height: 1080,
        video_stream_index: 0,
        video_time_base: Rational::new(1, 90_000).unwrap(),
        video_start_pts: None,
        video_duration_ticks: None,
        approximate_duration_seconds: None,
        avg_frame_rate: Some(Rational::new(30, 1).unwrap()),
        r_frame_rate: Some(Rational::new(30, 1).unwrap()),
        reported_frame_count: None,
        sample_aspect_ratio: None,
        rotation: 0,
        has_display_matrix: false,
        video_end_pts: None,
        audio: None,
        audio_streams: Vec::new(),
        audio_stream_probes: Vec::new(),
    }
}

pub(crate) fn sample_preset() -> Preset {
    Preset {
        id: "preset-1".to_owned(),
        name: "Test preset".to_owned(),
        container: Container::Mp4,
        default_streams: ExportStreams::VideoAndAudio,
        video_encoder: "libx264".to_owned(),
        audio_encoder: "aac".to_owned(),
        audio_bitrate: None,
        audio_sample_rate: AudioSampleRateSetting::Fixed(48_000),
        audio_channels: AudioChannels::Stereo,
        audio_gain_tenths_db: 0,
        adjust_audio_gain_by_default: false,
        quality: Quality {
            kind: QualityKind::Crf,
            value: 20,
        },
        resolution: ResolutionSetting::Source,
        frame_rate: FrameRateSetting::Source,
        pixel_format: "yuv420p".to_owned(),
        video_options: vec![],
        audio_options: vec![],
    }
}

fn present_file(identity: u128) -> PathFacts {
    PathFacts::File {
        identity: PathIdentity::new(identity),
        read_only: false,
    }
}

/// A regular file the user protected against writing: the same file as
/// [`present_file`], with the one attribute `fsutil::replace_file_within` refuses on.
fn present_read_only_file(identity: u128) -> PathFacts {
    PathFacts::File {
        identity: PathIdentity::new(identity),
        read_only: true,
    }
}

fn present_directory() -> PathFacts {
    PathFacts::Directory
}

fn absent() -> PathFacts {
    PathFacts::Absent
}

/// The default filesystem fixture for a plan that should pass every path preflight
/// check: a real source file, a destination directory that exists, and a destination
/// that does not exist yet (the ordinary "export has not run before" case).
fn valid_path_facts() -> HashMap<PathBuf, PathFacts> {
    let mut facts = HashMap::new();
    facts.insert(PathBuf::from(SOURCE), present_file(1));
    facts.insert(PathBuf::from(DESTINATION_PARENT), present_directory());
    facts.insert(PathBuf::from(DESTINATION), absent());
    facts
}

/// Build an `inspect` closure from a fixed table. A path absent from the table reports
/// as if nothing were there, matching what a real `std::fs::metadata` call would report
/// for a path that does not exist.
fn inspect_from(facts: HashMap<PathBuf, PathFacts>) -> impl Fn(&Path) -> PathFacts {
    move |path: &Path| facts.get(path).copied().unwrap_or(PathFacts::Absent)
}

/// The video part of a plan that [`build_plan`] produced for an export that writes video.
fn video(plan: &ExportPlan) -> &PlannedVideo {
    plan.video
        .as_ref()
        .expect("an export that writes video plans video")
}

fn plan_with(
    segments: &[SegmentBoundary],
    probe: &MediaProbe,
    preset: &Preset,
    facts: HashMap<PathBuf, PathFacts>,
) -> Result<ExportPlan, ExportErrorCode> {
    plan_streams(ExportStreams::VideoAndAudio, segments, probe, preset, facts)
}

/// [`plan_with`] for an explicit stream choice. Every test that does not name one plans
/// video and audio, which is what every export planned before the choice existed.
fn plan_streams(
    streams: ExportStreams,
    segments: &[SegmentBoundary],
    probe: &MediaProbe,
    preset: &Preset,
    facts: HashMap<PathBuf, PathFacts>,
) -> Result<ExportPlan, ExportErrorCode> {
    plan_streams_with_gaps(streams, segments, probe, preset, facts, &[])
}

/// [`plan_streams`] with the gaps `audio_gaps` that the export read inside the audio stream. No
/// gap stands for a read that failed or found no frame.
fn plan_streams_with_gaps(
    streams: ExportStreams,
    segments: &[SegmentBoundary],
    probe: &MediaProbe,
    preset: &Preset,
    facts: HashMap<PathBuf, PathFacts>,
    audio_gaps: &[AudioGap],
) -> Result<ExportPlan, ExportErrorCode> {
    let frames = AudioFrames {
        gaps: audio_gaps.to_vec(),
        end: audio_gaps.last().map(|gap| gap.to),
        ..AudioFrames::default()
    };
    plan_read(
        streams,
        segments,
        probe,
        preset,
        facts,
        &frames,
        ExportAudioMode::Encode,
    )
}

/// Plan a request with the audio mode `audio_mode`, after the read of the frames `frames`.
fn plan_read(
    streams: ExportStreams,
    segments: &[SegmentBoundary],
    probe: &MediaProbe,
    preset: &Preset,
    facts: HashMap<PathBuf, PathFacts>,
    frames: &AudioFrames,
    audio_mode: ExportAudioMode,
) -> Result<ExportPlan, ExportErrorCode> {
    let request = PlanRequest {
        sources: &[PlanSource {
            path: Path::new(SOURCE),
            probe,
            audio_frames: frames,
            other_audio_config: false,
            pictures: &[],
        }],
        destination: Some(Path::new(DESTINATION)),
        segments,
        preset,
        streams,
        audio_mode,
        audio_gain_tenths_db: None,
    };
    build_plan(&request, inspect_from(facts))
}

// -- the stream choice -----------------------------------------------------------------

/// A probe with a 48000 Hz stereo audio stream at index 1, beside the sample video.
fn probe_with_audio() -> MediaProbe {
    let mut probe = sample_probe();
    probe.audio = Some(AudioProbe {
        index: 1,
        codec: Some("aac".to_owned()),
        sample_rate: Some(48_000),
        channels: Some(2),
        start_time: None,
        duration: None,
        tagged_end: None,
        channel_layout: None,
        reported_packets: None,
        holds_no_packets: false,
        time_base: None,
    });
    probe
}

// -- the extent of the source audio -----------------------------------------------------

/// [`probe_with_audio`] with an audio stream that starts at `start` seconds and runs for
/// `length` seconds, either side unknown when `None`.
fn probe_with_audio_extent(start: Option<&str>, length: Option<&str>) -> MediaProbe {
    let mut probe = probe_with_audio();
    let audio = probe.audio.as_mut().unwrap();
    audio.start_time = start.map(|text| Rational::from_decimal_str(text).unwrap());
    audio.duration = length.map(|text| Rational::from_decimal_str(text).unwrap());
    probe
}

/// A segment from `from` to `to` seconds, at the sample probe's time base of 1/90000.
fn seconds_boundary(from: &str, to: &str) -> SegmentBoundary {
    let ticks = |text: &str| {
        let value = Rational::from_decimal_str(text)
            .unwrap()
            .mul(Rational::new(90_000, 1).unwrap())
            .unwrap();
        assert_eq!(value.den(), 1, "{text} s is a whole number of ticks");
        value.num()
    };
    boundary(ticks(from), ticks(to))
}

fn decimal(text: &str) -> Rational {
    Rational::from_decimal_str(text).unwrap()
}

/// The cut from `start` to `end` seconds at 48000 Hz.
fn cut(start: &str, end: &str) -> AudioCut {
    let tick = |text: &str| {
        let value = Rational::from_decimal_str(text)
            .unwrap()
            .mul(Rational::new(48_000, 1).unwrap())
            .unwrap();
        assert_eq!(value.den(), 1, "{text} s is a whole number of ticks");
        value.num()
    };
    AudioCut {
        start: tick(start),
        end: tick(end),
    }
}

/// The cuts of each piece of `plan`.
fn cuts(plan: &ExportPlan) -> Vec<Vec<AudioCut>> {
    plan.segments
        .iter()
        .map(|segment| segment.audio_cuts.clone())
        .collect()
}

// -- an audio stream that holds no packets -----------------------------------------------

/// The probe of a Matroska source of 120 s whose audio track holds no packets, after the
/// export read its first packet: the start and the length are the container's.
fn probe_with_empty_audio() -> MediaProbe {
    let mut probe = probe_with_audio_extent(Some("0"), Some("120"));
    probe.audio.as_mut().unwrap().holds_no_packets = true;
    probe
}

// -- the copy of the audio (ADR 048) --------------------------------------------------

/// The length of one AAC frame at 48000 Hz, 1024/48000 s.
fn aac_frame() -> Rational {
    Rational::new(1024, 48_000).unwrap()
}

/// What the read of the frames finds from `first` to `end` seconds with `fine` gaps between
/// them, in AAC frames at 48000 Hz. The gaps of the bound join across 0.1 s.
fn read(first: &str, fine: &[(&str, &str)], end: &str) -> AudioFrames {
    let front = AudioGap {
        from: None,
        to: decimal(first),
    };
    let between = fine.iter().map(|(from, to)| AudioGap {
        from: Some(decimal(from)),
        to: decimal(to),
    });
    let long = |gap: &AudioGap| {
        gap.from
            .is_none_or(|from| gap.to.sub(from).unwrap() > Rational::new(1, 10).unwrap())
    };
    let fine_gaps: Vec<AudioGap> = std::iter::once(front).chain(between).collect();
    AudioFrames {
        gaps: fine_gaps.iter().copied().filter(long).collect(),
        fine_gaps,
        end: Some(decimal(end)),
        longest_frame: Some(aac_frame()),
        formats: Vec::new(),
    }
}

// -- several sources (ADR 053) ----------------------------------------------------------

#[cfg(windows)]
const SOURCES: [&str; 4] = [
    r"C:\media\source.mp4",
    r"C:\media\second.mov",
    r"C:\media\third.mkv",
    r"C:\media\fourth.mkv",
];
#[cfg(not(windows))]
const SOURCES: [&str; 4] = [
    "/media/source.mp4",
    "/media/second.mov",
    "/media/third.mkv",
    "/media/fourth.mkv",
];

/// The path facts of [`valid_path_facts`], with every path of [`SOURCES`] a file of its own.
fn several_path_facts() -> HashMap<PathBuf, PathFacts> {
    let mut facts = valid_path_facts();
    for (identity, source) in (1..).zip(SOURCES) {
        facts.insert(PathBuf::from(source), present_file(identity));
    }
    facts
}

/// A piece of the source `source` from `in_pts` to `out_pts`.
fn piece(source: usize, in_pts: i64, out_pts: i64) -> SegmentBoundary {
    SegmentBoundary {
        source,
        in_pts: Pts::new(in_pts),
        out_pts: Pts::new(out_pts),
    }
}

/// A probe of a `width`x`height` video with the SAR `sar`, the rotation `rotation` and the
/// nominal rate `rate`, at the time base of 1/90000 and without audio.
fn video_probe(
    width: u32,
    height: u32,
    sar: Option<(i64, i64)>,
    rotation: u16,
    rate: Option<(i64, i64)>,
) -> MediaProbe {
    let rate = rate.map(|(num, den)| Rational::new(num, den).unwrap());
    MediaProbe {
        width,
        height,
        sample_aspect_ratio: sar.map(|(num, den)| Rational::new(num, den).unwrap()),
        rotation,
        avg_frame_rate: rate,
        r_frame_rate: rate,
        ..sample_probe()
    }
}

/// An audio stream at `index` of `rate` Hz with `channels` channels in `layout`.
fn audio_stream(index: u32, rate: u32, channels: u32, layout: Option<&str>) -> AudioProbe {
    AudioProbe {
        index,
        codec: Some("aac".to_owned()),
        sample_rate: Some(rate),
        channels: Some(channels),
        start_time: None,
        duration: None,
        tagged_end: None,
        channel_layout: layout.map(str::to_owned),
        reported_packets: None,
        holds_no_packets: false,
        time_base: None,
    }
}

/// The audio from the first to the second time, in tenths of a second, in the format `(sample
/// format, layout, channels)`. A frame has 4800 samples, and it lasts the given time in
/// milliseconds: 100 at 48000 Hz.
type FormatPart<'a> = (i64, i64, (&'a str, &'a str, u32), i64);

const STEREO: (&str, &str, u32) = ("fltp", "stereo", 2);
const SURROUND: (&str, &str, u32) = ("fltp", "5.1(side)", 6);
const MONO: (&str, &str, u32) = ("fltp", "mono", 1);

/// The list of the formats of a source of 48000 Hz whose audio has `parts`, from one read.
fn formats_of(parts: &[FormatPart<'_>]) -> Vec<RangeFormats> {
    let range_end = Rational::new(1_000_000, 1).unwrap();
    let mut fold = FormatFold::new(48_000, range_end, &[]).unwrap();
    for &(start, end, (sample_format, layout, channels), length) in parts {
        let starts = (0..).map(|index| start * 100 + index * length);
        for start in starts.take_while(|&start| start < end * 100) {
            fold.add(&FormatFrame {
                start: Rational::new(start, 1000).unwrap(),
                time: FrameTime::Own,
                samples: 4800,
                sample_format: Some(sample_format),
                channels: Some(channels),
                layout: Some(layout),
            })
            .unwrap();
        }
    }
    vec![fold.finish().unwrap()]
}

/// Plan `pieces` of the sources `probes`, at the paths of [`SOURCES`] in that order.
fn plan_sources(
    streams: ExportStreams,
    probes: &[MediaProbe],
    pieces: &[SegmentBoundary],
    preset: &Preset,
) -> Result<ExportPlan, ExportErrorCode> {
    let frames = vec![AudioFrames::default(); probes.len()];
    plan_sources_reading(streams, probes, &frames, pieces, preset)
}

/// [`plan_sources`] after the reads `frames` of the audio frames, one for each source.
pub(crate) fn plan_sources_reading(
    streams: ExportStreams,
    probes: &[MediaProbe],
    frames: &[AudioFrames],
    pieces: &[SegmentBoundary],
    preset: &Preset,
) -> Result<ExportPlan, ExportErrorCode> {
    let sources: Vec<PlanSource<'_>> = probes
        .iter()
        .zip(frames)
        .zip(SOURCES)
        .map(|((probe, audio_frames), path)| PlanSource {
            path: Path::new(path),
            probe,
            audio_frames,
            other_audio_config: false,
            pictures: &[],
        })
        .collect();
    build_plan(
        &PlanRequest {
            sources: &sources,
            destination: Some(Path::new(DESTINATION)),
            segments: pieces,
            preset,
            streams,
            audio_mode: ExportAudioMode::Encode,
            audio_gain_tenths_db: None,
        },
        inspect_from(several_path_facts()),
    )
}

/// A piece of the source `source` from `start` to `end` seconds.
pub(crate) fn seconds_piece(source: usize, start: i64, end: i64) -> SegmentBoundary {
    piece(source, start * 90_000, end * 90_000)
}

pub(crate) fn source_with(rate: u32, channels: u32, layout: Option<&str>) -> MediaProbe {
    MediaProbe {
        audio: Some(audio_stream(1, rate, channels, layout)),
        ..sample_probe()
    }
}
