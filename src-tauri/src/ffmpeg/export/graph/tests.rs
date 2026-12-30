//! The tests of the graphs. This file has the fixtures that the topics share.

use super::*;
use crate::ffmpeg::export::ExportStreams;
use crate::ffmpeg::export::PlannedSource;
use crate::settings::{AudioChannels, Container, Quality, QualityKind};
use crate::time::{Pts, Rational};
use std::path::PathBuf;

mod audio;
mod cuts;
mod silence;
mod streams;
mod video;

/// The inputs that a pinned graph renders: one input for each piece, or one input for each
/// source that `split` and `asplit` divide among its pieces, the single-input shape of ADR 014.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Inputs {
    PerPiece,
    PerSource,
}

impl Inputs {
    /// The assignment of these inputs for the pieces of `plan`.
    fn of(self, plan: &ExportPlan) -> InputAssignment {
        let sources: Vec<usize> = plan.segments.iter().map(|segment| segment.source).collect();
        match self {
            Self::PerPiece => InputAssignment::one_per_piece(&sources),
            Self::PerSource => InputAssignment::one_per_source(&sources),
        }
    }
}

// The builders with the inputs of `Inputs`, so each pinned graph names its layout.

fn build_filter_graph(plan: &ExportPlan, inputs: Inputs) -> String {
    super::build_filter_graph(plan, &inputs.of(plan))
}

fn build_video_graph(plan: &ExportPlan, inputs: Inputs) -> String {
    super::build_video_graph(plan, &inputs.of(plan))
}

fn build_audio_graph(plan: &ExportPlan, inputs: Inputs) -> String {
    super::build_audio_graph(plan, &inputs.of(plan))
}

/// The three fixture segments, in concat order.
///
/// The numbers describe one real source: ADR 014 measurement 6's constant-frame-rate
/// MP4, whose video time base is 1/12800, cut against a **44100 Hz** audio stream. One
/// audio tick is therefore `pts * 441 / 128`, and 148480 is the exact PTS (11.6 s) that
/// measurement's accurate seek returned. Every boundary is a whole 25 fps frame, 512
/// ticks apart, so a fixture number can never accidentally be a rounded one.
///
/// Two properties of this fixture are load-bearing, not decoration:
///
/// - The source rate is 44100, while the plan's output rate is 48000 -- the value a preset
///   from before ADR 023 plans. Rendering [`SourceAudio::sample_rate`] where
///   [`PlannedAudio::output_sample_rate`] belongs therefore changes every pinned string,
///   instead of passing unnoticed as it would if the fixture also ran at 48000. The
///   same gap is what makes [`audio_input_pin`] visible at all: its `44100` and the chain's
///   closing `48000` are two different rates in one chain, and a 48000 Hz fixture would
///   render them identically -- which is exactly why the fault ADR 014 measurement 17
///   records reached a shipped graph unseen.
/// - The output is 48000 Hz stereo, the pre-ADR 023 default, so every pinned string is
///   byte-identical to the graph ADR 014 shipped before the output format became a preset
///   setting. That is ADR 023's compatibility promise, stated as a fixture.
/// - Element 1 starts *earlier* in the source than element 0. ADR 007 makes array order
///   authoritative and forbids sorting; a builder that sorted by `in_pts` would reorder
///   this fixture and change every pinned string of two or more segments.
fn fixture_segments(count: usize) -> Vec<PlannedSegment> {
    [
        segment(148_480, 151_552, 511_560, 522_144),
        segment(128_000, 134_144, 441_000, 462_168),
        segment(256_000, 262_144, 882_000, 903_168),
    ][..count]
        .to_vec()
}

/// One planned segment. `seek_seconds` is filled with a plausible value the graph must
/// ignore: the seek belongs on the command line, never inside a filter chain.
fn segment(in_pts: i64, out_pts: i64, audio_in_tick: i64, audio_out_tick: i64) -> PlannedSegment {
    PlannedSegment {
        source: 0,
        in_pts: Pts::new(in_pts),
        out_pts: Pts::new(out_pts),
        seek_seconds: Rational::new(33, 5),
        audio_in_tick: Some(audio_in_tick),
        audio_out_tick: Some(audio_out_tick),
        // 25 frames per second at the time base of 1/12800: one frame is 512 ticks.
        frames: Some(u64::try_from((out_pts - in_pts) / 512).unwrap()),
        rounds_end_up: false,
        keeps_graph: false,
        audio_cuts: vec![],
    }
}

/// A plan over the first `count` fixture segments: video stream 1, audio stream 2 at
/// 44100 Hz written out as 48000 Hz stereo, 25 fps, and the source's own resolution.
///
/// Neither stream index is the one a short specifier would bind. `[0:v]` and `[0:a]`
/// would both resolve to stream 0 on a file laid out this way, so a chain that used a
/// short specifier, or hardcoded index 1 for audio, fails every pinned string.
fn fixture_plan(count: usize) -> ExportPlan {
    let frames = 6 + 12 * (count - 1);
    ExportPlan {
        sources: vec![PlannedSource {
            path: PathBuf::from("/media/source.mp4"),
            video_stream_index: 1,
            // 0.25 s at the time base of 1/12800.
            video_lead_ticks: 3_200,
            fit: None,
            audio: Some(fixture_stream(2, 44_100)),
            flv_input: None,
        }],
        video: Some(PlannedVideo {
            timing: OutputTiming::ConstantFrameRate(Rational::new(25, 1).unwrap()),
            canvas: None,
            encoder: "libx264".to_owned(),
            quality: Quality {
                kind: QualityKind::Crf,
                value: 20,
            },
            pixel_format: "yuv420p".to_owned(),
            options: vec![],
            expected_frames: Some(u64::try_from(frames).unwrap()),
        }),
        audio: Some(fixture_audio()),
        segments: fixture_segments(count),
        container: Container::Mp4,
        total_duration: Rational::new(i64::try_from(frames).unwrap(), 25).unwrap(),
        copied_audio: None,
        audio_copy_refusal: None,
        kept_silence_waits: false,
    }
}

/// An audio stream at `stream_index`, with ticks at `sample_rate`, that the chains read.
fn fixture_stream(stream_index: u32, sample_rate: u32) -> SourceAudio {
    SourceAudio {
        stream_index,
        sample_rate,
        silence_layout: None,
        front: None,
        drops_calculated_times: false,
    }
}

/// The audio part of a fixture plan: the pre-ADR 023 format of 48000 Hz stereo.
fn fixture_audio() -> PlannedAudio {
    PlannedAudio {
        output_sample_rate: 48_000,
        output_channels: AudioChannels::Stereo,
        output_layout: Some("stereo".to_owned()),
        channel_count: Some(2),
        absent_layout: "stereo".to_owned(),
        encoder: "aac".to_owned(),
        bitrate: None,
        options: vec![],
        gain_tenths_db: 0,
        // The graph does not read it; any value renders the same graph.
        expected_duration: Rational::new(1, 1).unwrap(),
    }
}

/// The audio stream of the one source of a fixture plan.
fn stream_mut(plan: &mut ExportPlan) -> &mut SourceAudio {
    plan.sources[0]
        .audio
        .as_mut()
        .expect("every fixture source has an audio stream")
}

/// Give the fixture plan the canvas `w`x`h`, as an explicit preset size gives it, with a fit
/// step that fills the whole canvas.
fn fit_to(plan: &mut ExportPlan, w: u32, h: u32) {
    video_mut(plan).canvas = Some(Resolution { w, h });
    for source in &mut plan.sources {
        source.fit = Some(SourceFit::Whole(VideoFit {
            width: w,
            height: h,
            x: 0,
            y: 0,
        }));
    }
}

/// The video part of a fixture plan, which every fixture carries.
fn video_mut(plan: &mut ExportPlan) -> &mut PlannedVideo {
    plan.video
        .as_mut()
        .expect("every fixture plan carries video")
}

/// Give the segment `index` of `plan` the ticks `ticks` and a cut for each pair of `cuts`.
fn cut_segment(plan: &mut ExportPlan, index: usize, ticks: (i64, i64), cuts: &[(i64, i64)]) {
    let segment = &mut plan.segments[index];
    segment.audio_in_tick = Some(ticks.0);
    segment.audio_out_tick = Some(ticks.1);
    segment.audio_cuts = cuts
        .iter()
        .map(|(start, end)| AudioCut {
            start: *start,
            end: *end,
        })
        .collect();
}

/// `fixture_plan(count)` with an audio stream that holds no packets, silenced in `layout`.
fn plan_with_silence(count: usize, layout: &str) -> ExportPlan {
    let mut plan = fixture_plan(count);
    stream_mut(&mut plan).silence_layout = Some(layout.to_owned());
    plan
}

// -- The stream choice, through the planner -------------------------------------------

// Absolute on the platform the tests run on, as `build_plan` requires. The graph never
// shows a path, so only the planner reads these.
#[cfg(windows)]
const PLANNED_SOURCE: &str = r"C:\media\source.mp4";
#[cfg(windows)]
const PLANNED_DESTINATION: &str = r"C:\export\out.mp4";
#[cfg(not(windows))]
const PLANNED_SOURCE: &str = "/media/source.mp4";
#[cfg(not(windows))]
const PLANNED_DESTINATION: &str = "/export/out.mp4";

/// [`build_plan`] over the first two fixture segments, for a source laid out as the fixture
/// plan describes it: video stream 1 at time base 1/12800 and 25 fps, and, when `with_audio`
/// holds, audio stream 2 at 44100 Hz. The preset writes 25 fps H.264 and 48000 Hz stereo AAC.
///
/// [`build_plan`]: crate::ffmpeg::export::plan::build_plan
fn planned(
    streams: ExportStreams,
    with_audio: bool,
) -> Result<ExportPlan, crate::ffmpeg::export::ExportErrorCode> {
    use crate::ffmpeg::export::plan::{
        build_plan, PathFacts, PathIdentity, PlanRequest, PlanSource, SegmentBoundary,
    };
    use crate::ffmpeg::probe::{AudioProbe, MediaProbe};
    use crate::settings::{AudioSampleRateSetting, FrameRateSetting, Preset, ResolutionSetting};
    use std::path::Path;

    let probe = MediaProbe {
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
        video_stream_index: 1,
        video_time_base: Rational::new(1, 12_800).unwrap(),
        video_start_pts: None,
        video_duration_ticks: None,
        approximate_duration_seconds: None,
        avg_frame_rate: Some(Rational::new(25, 1).unwrap()),
        r_frame_rate: Some(Rational::new(25, 1).unwrap()),
        reported_frame_count: None,
        sample_aspect_ratio: None,
        rotation: 0,
        has_display_matrix: false,
        video_end_pts: None,
        audio: with_audio.then(|| AudioProbe {
            index: 2,
            codec: Some("aac".to_owned()),
            sample_rate: Some(44_100),
            channels: Some(2),
            start_time: None,
            duration: None,
            tagged_end: None,
            channel_layout: None,
            reported_packets: None,
            holds_no_packets: false,
            time_base: None,
        }),
        audio_streams: Vec::new(),
        audio_stream_probes: Vec::new(),
    };
    let preset = Preset {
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
    };
    let segments: Vec<SegmentBoundary> = fixture_segments(2)
        .iter()
        .map(|segment| SegmentBoundary {
            source: 0,
            in_pts: segment.in_pts,
            out_pts: segment.out_pts,
        })
        .collect();
    let source = Path::new(PLANNED_SOURCE);
    let destination = Path::new(PLANNED_DESTINATION);
    let parent = destination.parent().unwrap().to_path_buf();
    build_plan(
        &PlanRequest {
            sources: &[PlanSource {
                path: source,
                probe: &probe,
                audio_frames: &crate::ffmpeg::AudioFrames::default(),
                other_audio_config: false,
                pictures: &[],
            }],
            destination: Some(destination),
            segments: &segments,
            preset: &preset,
            streams,
            audio_mode: crate::ffmpeg::ExportAudioMode::Encode,
            audio_gain_tenths_db: None,
        },
        move |path: &Path| {
            if path == Path::new(PLANNED_SOURCE) {
                PathFacts::File {
                    identity: PathIdentity::new(1),
                    read_only: false,
                }
            } else if path == parent {
                PathFacts::Directory
            } else {
                PathFacts::Absent
            }
        },
    )
}

// -- several sources (ADR 053) ----------------------------------------------------------

/// A plan of three pieces of two sources, at 60 fps on a canvas of 1920x1080:
///
/// - Source 0 is landscape 1920x1080 with an audio stream at index 1 of 48000 Hz, and
///   needs no fit. Pieces 0 and 2 cut 1 s of it each.
/// - Source 1 is a portrait video with no audio stream, pillarboxed to 608x1080 at x = 656.
///   Piece 1 cuts 1 s of it, and its silence counts at the output rate of 44100 Hz.
fn two_source_plan() -> ExportPlan {
    let piece =
        |source: usize, in_pts: i64, ticks: (i64, i64), seek: Option<Rational>| PlannedSegment {
            source,
            in_pts: Pts::new(in_pts),
            out_pts: Pts::new(in_pts + 90_000),
            seek_seconds: seek,
            audio_in_tick: Some(ticks.0),
            audio_out_tick: Some(ticks.1),
            frames: Some(60),
            rounds_end_up: false,
            keeps_graph: false,
            audio_cuts: vec![],
        };
    ExportPlan {
        sources: vec![
            PlannedSource {
                path: PathBuf::from("/media/landscape.mp4"),
                video_stream_index: 0,
                video_lead_ticks: 22_500,
                fit: None,
                audio: Some(fixture_stream(1, 48_000)),
                flv_input: None,
            },
            PlannedSource {
                path: PathBuf::from("/media/portrait.mov"),
                video_stream_index: 1,
                video_lead_ticks: 22_500,
                fit: Some(SourceFit::Whole(VideoFit {
                    width: 608,
                    height: 1080,
                    x: 656,
                    y: 0,
                })),
                audio: None,
                flv_input: None,
            },
        ],
        video: Some(PlannedVideo {
            timing: OutputTiming::ConstantFrameRate(Rational::new(60, 1).unwrap()),
            canvas: Some(Resolution { w: 1920, h: 1080 }),
            encoder: "libx264".to_owned(),
            quality: Quality {
                kind: QualityKind::Crf,
                value: 20,
            },
            pixel_format: "yuv420p".to_owned(),
            options: vec![],
            expected_frames: Some(180),
        }),
        audio: Some(PlannedAudio {
            output_sample_rate: 44_100,
            ..fixture_audio()
        }),
        segments: vec![
            piece(0, 900_000, (480_000, 528_000), Rational::new(5, 1)),
            piece(1, 0, (0, 44_100), None),
            piece(0, 0, (0, 48_000), None),
        ],
        container: Container::Mp4,
        total_duration: Rational::new(3, 1).unwrap(),
        copied_audio: None,
        audio_copy_refusal: None,
        kept_silence_waits: false,
    }
}
