//! The tests of the commands. This file has the fixtures that the topics share.

use super::*;
use crate::ffmpeg::export::graph_file::{GraphFileOption, AUDIO_GRAPH_FILE, ENCODER_GRAPH_FILE};
use crate::ffmpeg::export::{
    OutputTiming, PlannedAudio, PlannedSegment, PlannedSource, PlannedVideo, SourceAudio,
};
use crate::settings::{AudioChannels, MAX_ENCODER_NAME_CHARS, MIN_AUDIO_BITRATE_KBPS};
use crate::time::Pts;
use std::path::PathBuf;

mod audio_copy;
mod commands;
mod guards;
mod inputs;
mod options;
mod windows_budget;

/// The inputs of a pinned command: one input for each piece, or one input for each source that
/// `split` and `asplit` divide among its pieces, the single-input shape of ADR 014.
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

// The builders with the inputs of `Inputs`, so each pinned command names its layout.

fn build_arguments(
    plan: &ExportPlan,
    inputs: Inputs,
    graph: GraphFile<'_>,
    output: &Path,
) -> Vec<String> {
    super::build_arguments(plan, &inputs.of(plan), graph, output)
}

fn build_audio_arguments(plan: &ExportPlan, inputs: Inputs, graph: GraphFile<'_>) -> Vec<String> {
    super::build_audio_arguments(plan, &inputs.of(plan), graph)
}

fn encoder_graph(plan: &ExportPlan, inputs: Inputs) -> String {
    super::encoder_graph(plan, &inputs.of(plan))
}

fn build_filter_graph(plan: &ExportPlan, inputs: Inputs) -> String {
    super::build_filter_graph(plan, &inputs.of(plan))
}

fn build_audio_graph(plan: &ExportPlan, inputs: Inputs) -> String {
    crate::ffmpeg::export::graph::build_audio_graph(plan, &inputs.of(plan))
}

/// The graph file of the encoder, as the probe of ADR 055 finds it on FFmpeg 7.0 and later.
///
/// `build_arguments` writes the option and the name of the file as two arguments, and never
/// reads the graph. The graph tests pin what the graph contains for every shape, resolution, and
/// timing mode, so the pinned vectors are about the flags *around* the graph file.
const GRAPH: GraphFile<'static> = GraphFile {
    option: GraphFileOption::Slash,
    name: ENCODER_GRAPH_FILE,
};

/// The graph file of the audio process of ADR 043, as for [`GRAPH`].
const AUDIO_GRAPH: GraphFile<'static> = GraphFile {
    option: GraphFileOption::Slash,
    name: AUDIO_GRAPH_FILE,
};

/// The source path every fixture plan cuts from.
const SOURCE: &str = "/media/source.mp4";

/// The reserved temporary output path, in `PendingOutput::reserve`'s own naming: a dotted
/// name beside the destination, suffixed with the process id and a sequence number.
///
/// The destination itself (`/export/out.mp4`) must never appear on a command line. ffmpeg
/// writes the reservation, and the rename that publishes the destination happens after the
/// process has exited.
const OUTPUT: &str = "/export/.out.mp4.tmp-4242-0";

/// The three fixture segments, in concat order, with the seek each one implies.
///
/// The PTS and tick numbers are the graph tests' own fixture, so a vector here can be read
/// beside a graph there: ADR 014 measurement 6's constant-frame-rate MP4, video time base
/// 1/12800, cut against a 44100 Hz audio stream. The seeks are what `build_plan` derives
/// from those boundaries with a container start time of zero and ADR 014's five-second
/// margin: 148480/12800 - 5 = 6.6, 128000/12800 - 5 = 5, and 256000/12800 - 5 = 15.
///
/// Element 1 starts *earlier* in the source than element 0, and therefore carries the
/// smallest seek. ADR 007 makes array order authoritative and forbids sorting, so this
/// ordering is what separates `input_seek_seconds` from `segments[0]`.
fn fixture_segments(count: usize) -> Vec<PlannedSegment> {
    [
        segment(148_480, 151_552, 511_560, 522_144, Rational::new(33, 5)),
        segment(128_000, 134_144, 441_000, 462_168, Rational::new(5, 1)),
        segment(256_000, 262_144, 882_000, 903_168, Rational::new(15, 1)),
    ][..count]
        .to_vec()
}

fn segment(
    in_pts: i64,
    out_pts: i64,
    audio_in_tick: i64,
    audio_out_tick: i64,
    seek_seconds: Option<Rational>,
) -> PlannedSegment {
    PlannedSegment {
        source: 0,
        in_pts: Pts::new(in_pts),
        out_pts: Pts::new(out_pts),
        seek_seconds,
        audio_in_tick: Some(audio_in_tick),
        audio_out_tick: Some(audio_out_tick),
        // 25 frames per second at the time base of 1/12800: one frame is 512 ticks.
        frames: Some(u64::try_from((out_pts - in_pts) / 512).unwrap()),
        rounds_end_up: false,
        keeps_graph: false,
        audio_cuts: vec![],
    }
}

/// The audio part written out in the pre-ADR 023 format of 48000 Hz stereo.
fn legacy_audio() -> PlannedAudio {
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
        // The command does not read it; any value renders the same command.
        expected_duration: Rational::new(1, 1).unwrap(),
    }
}

/// One source at `path`: video at `video_index`, and an audio stream at `audio_index`, with
/// ticks at `sample_rate`, that the chains read.
fn source_at(path: &str, video_index: u32, audio_index: u32, sample_rate: u32) -> PlannedSource {
    PlannedSource {
        path: PathBuf::from(path),
        video_stream_index: video_index,
        // 0.25 s at the time base of 1/12800.
        video_lead_ticks: 3_200,
        fit: None,
        audio: Some(SourceAudio {
            stream_index: audio_index,
            sample_rate,
            silence_layout: None,
            front: None,
            drops_calculated_times: false,
        }),
        flv_input: None,
    }
}

/// A plan over the first `count` fixture segments: H.264 video at CRF 20, AAC audio at the
/// encoder's own default bitrate, MP4.
///
/// No audio bitrate, as a preset from before ADR 023 plans, so every pinned vector
/// that does not set one is the vector ADR 014 shipped.
pub(in crate::ffmpeg::export) fn fixture_plan(count: usize) -> ExportPlan {
    let frames = 6 + 12 * (count - 1);
    ExportPlan {
        sources: vec![source_at(SOURCE, 1, 2, 44_100)],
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
        audio: Some(legacy_audio()),
        segments: fixture_segments(count),
        container: Container::Mp4,
        total_duration: Rational::new(i64::try_from(frames).unwrap(), 25).unwrap(),
        copied_audio: None,
        audio_copy_refusal: None,
        kept_silence_waits: false,
    }
}

/// The video part of a fixture plan, which every fixture carries.
fn video_mut(plan: &mut ExportPlan) -> &mut PlannedVideo {
    plan.video
        .as_mut()
        .expect("every fixture plan carries video")
}

/// The audio part of a fixture plan that still carries one.
fn audio_mut(plan: &mut ExportPlan) -> &mut PlannedAudio {
    plan.audio
        .as_mut()
        .expect("this fixture plan carries audio")
}

/// `build_arguments` for a fixture plan and the sentinel graph, against `OUTPUT`.
fn arguments(plan: &ExportPlan, shape: Inputs) -> Vec<String> {
    build_arguments(plan, shape, GRAPH, Path::new(OUTPUT))
}

/// The input arguments of a command: everything between `-copyts` and the graph file.
fn input_arguments(plan: &ExportPlan, shape: Inputs) -> Vec<String> {
    let all = arguments(plan, shape);
    let start = all.iter().position(|a| a == "-copyts").unwrap() + 1;
    let end = all.iter().position(|a| a == "-/filter_complex").unwrap();
    all[start..end].to_vec()
}

/// The fixture plan without its video part, as an audio-only export plans it.
fn audio_only_plan(count: usize, container: Container) -> ExportPlan {
    let mut plan = fixture_plan(count);
    plan.video = None;
    plan.container = container;
    plan
}

/// The fixture plan without its audio part, as a video-only export plans it.
fn video_only_plan(count: usize, container: Container) -> ExportPlan {
    let mut plan = fixture_plan(count);
    plan.audio = None;
    for segment in &mut plan.segments {
        segment.audio_in_tick = None;
        segment.audio_out_tick = None;
    }
    plan.container = container;
    plan
}

fn option(name: &str, value: &str) -> PresetOption {
    PresetOption {
        name: name.to_owned(),
        value: value.to_owned(),
    }
}

/// The fixture plan with a 10-bit pixel format, the NVENC constant quality, and encoder
/// options on both streams.
fn plan_with_options(count: usize) -> ExportPlan {
    let mut plan = fixture_plan(count);
    let video = video_mut(&mut plan);
    video.encoder = "hevc_nvenc".to_owned();
    video.pixel_format = "p010le".to_owned();
    video.quality = Quality {
        kind: QualityKind::Cq,
        value: 25,
    };
    video.options = vec![
        option("preset", "p7"),
        option("rc", "vbr"),
        option("tag", "hvc1"),
    ];
    let audio = audio_mut(&mut plan);
    audio.bitrate = Some(320);
    audio.options = vec![option("aac_coder", "twoloop")];
    plan
}

/// The fixture plan of one segment that copies its audio (ADR 048): the video-only plan with
/// a [`CopiedAudio`] of stream 2, cut at the In and Out points of the segment,
/// 148480/12800 = 11.6 s and 151552/12800 = 11.84 s.
fn copy_plan(container: Container) -> ExportPlan {
    let mut plan = video_only_plan(1, container);
    plan.copied_audio = Some(CopiedAudio {
        stream_index: 2,
        start: Rational::new(148_480, 12_800).unwrap(),
        end: Rational::new(151_552, 12_800).unwrap(),
        adts_to_asc: false,
    });
    plan
}

/// The copy plan without its video part, as an audio-only export plans it.
fn audio_only_copy_plan(container: Container) -> ExportPlan {
    let mut plan = copy_plan(container);
    plan.video = None;
    plan
}

/// The copy plan of an MPEG-TS source, whose AAC needs the conversion from ADTS.
fn adts_copy_plan(container: Container) -> ExportPlan {
    let mut plan = copy_plan(container);
    plan.copied_audio.as_mut().unwrap().adts_to_asc = true;
    plan
}

/// The command of the copy process of `plan`.
fn copy_process(plan: &ExportPlan) -> Vec<String> {
    build_copy_arguments(plan, CopyOutput::Pipe).expect("the plan copies its audio")
}

/// The command of an export without video that copies its audio, against `OUTPUT`.
fn copy_to_file(plan: &ExportPlan) -> Vec<String> {
    build_copy_arguments(plan, CopyOutput::File(Path::new(OUTPUT)))
        .expect("the plan copies its audio")
}
