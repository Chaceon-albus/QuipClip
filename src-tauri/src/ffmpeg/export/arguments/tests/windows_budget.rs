//! The length of the widest commands against the limit of Windows.

use super::*;
use crate::ffmpeg::export::inputs::{assign_inputs, check_runs, MAX_EXPORT_INPUTS};
use crate::ffmpeg::export::plan::SegmentBoundary;
use crate::ffmpeg::export::{FrontGraph, PictureFit, SourceFit, VideoFit, MAX_EXPORT_PIECES};
use crate::project::Resolution;
use crate::settings::{
    MAX_AUDIO_BITRATE_KBPS, MAX_AUDIO_SAMPLE_RATE, MAX_CONSTANT_QUALITY, MAX_PIXEL_FORMAT_CHARS,
    MAX_PRESET_OPTIONS, MAX_PRESET_OPTION_BYTES, MAX_RESOLUTION_DIMENSION,
    MIN_AUDIO_GAIN_TENTHS_DB, MIN_AUDIO_SAMPLE_RATE,
};

#[test]
fn the_widest_options_are_at_both_limits_of_the_settings() {
    // `widest_plan` is only as wide as these lists: the most entries in each list, and
    // the most bytes both lists may render together. The settings must also accept them.
    // An export without video writes the audio list alone, which can have all of these bytes.
    for (video, audio) in [
        (widest_options(), widest_options()),
        (vec![], widest_options_of_one_stream()),
    ] {
        assert_eq!(audio.len(), MAX_PRESET_OPTIONS);
        let bytes = |stream: OptionStream, options: &[PresetOption]| -> usize {
            let options = options.iter();
            options.map(|option| option.rendered_bytes(stream)).sum()
        };
        assert_eq!(
            bytes(OptionStream::Video, &video) + bytes(OptionStream::Audio, &audio),
            MAX_PRESET_OPTION_BYTES
        );

        let mut preset = crate::settings::defaults::default_presets().remove(0);
        preset.pixel_format = "a".repeat(MAX_PIXEL_FORMAT_CHARS);
        preset.video_options = video;
        preset.audio_options = audio;
        preset.quality = Quality {
            kind: QualityKind::Cq,
            value: MAX_CONSTANT_QUALITY,
        };
        let mut settings = crate::settings::defaults::seeded_settings();
        settings.presets = vec![preset];
        settings.active_preset_id = None;
        assert_eq!(crate::settings::validate_settings(&settings), Ok(()));
    }
}

#[test]
fn the_constant_quality_is_the_widest_quality_kind() {
    // `-cq 63 -b:v 0` is four arguments, against two for each other kind, so it is the
    // widest even beside `-b:v 200000k`. Each kind at the top of its range is measured.
    let reservation = longest_windows_path(".mp4.tmp-13724-0");
    let widest = widest_plan(MAX_EXPORT_PIECES);
    for (kind, value) in [
        (QualityKind::Crf, 63),
        (QualityKind::Bitrate, 200_000),
        (QualityKind::QualityScale, 100),
    ] {
        let mut plan = widest_plan(MAX_EXPORT_PIECES);
        video_mut(&mut plan).quality = Quality { kind, value };
        for shape in [Inputs::PerPiece, Inputs::PerSource] {
            assert!(
                measured_length(&plan, &shape.of(&plan), &reservation)
                    < measured_length(&widest, &shape.of(&widest), &reservation),
                "{kind:?} as {shape:?} is not narrower than the constant quality"
            );
        }
    }
}

/// A long, realistic Windows source path: a dated capture folder under a user profile.
///
/// 106 characters. Nothing here is unusual for a person who keeps recordings by event --
/// a full account name, a spaced folder name, and a descriptive file name -- and a Windows
/// path may be four times longer still (260 characters without the extended-length
/// prefix), so this is a long path, not the longest one.
const WINDOWS_SOURCE: &str = concat!(
    r"C:\Users\alexandra.whitfield\Videos\Captures\2026-08-31 Grand Final",
    r"\grand-final-full-broadcast-2160p60.mkv",
);

/// The reserved output path beside a destination in the same profile, in
/// `PendingOutput::reserve`'s naming.
const WINDOWS_OUTPUT: &str = concat!(
    r"C:\Users\alexandra.whitfield\Videos\Exports",
    r"\.grand-final-highlights.mp4.tmp-13724-0",
);

/// A plan sized to the widest realistic command line, over `count` segments.
///
/// Every dimension that costs command-line bytes is set near its realistic maximum, because
/// the budget question is about byte length and nothing else:
///
/// - Ten-digit PTS values and ten-digit audio ticks, as a multi-hour source at a 1/90000
///   MPEG-TS time base with high-rate audio produces.
/// - An NTSC frame rate, which spells `fps=30000/1001` rather than `fps=25/1`.
/// - An explicit 4K resolution, which adds `scale=3840:2160,setsar=1` to every video chain.
/// - A twelve-character seek, from a rational with no finite decimal.
/// - A seventeen-character encoder name, the longest among the shipped presets' candidates.
/// - The long Windows paths above, and MP4, whose `-movflags +faststart` is the only
///   container-dependent argument.
fn windows_plan(count: usize) -> ExportPlan {
    let segments = (0..count)
        .map(|index| {
            let index = i64::try_from(index).expect("the segment count fits in an i64");
            let in_pts = 1_000_000_000 + index * 5_000_000;
            let in_tick = 5_000_000_000 + index * 26_666_666;
            PlannedSegment {
                source: 0,
                in_pts: Pts::new(in_pts),
                out_pts: Pts::new(in_pts + 900_900),
                // 100000/3 = 33333.333333..., so the seek renders at the full width
                // `SEEK_DECIMALS` allows.
                seek_seconds: Rational::new(100_000 + index, 3),
                audio_in_tick: Some(in_tick),
                audio_out_tick: Some(in_tick + 4_804_800),
                // 900900 ticks of 1/90000 s at 30000/1001 frames per second.
                frames: Some(300),
                rounds_end_up: false,
                keeps_graph: false,
                audio_cuts: vec![],
            }
        })
        .collect();
    let mut source = source_at(WINDOWS_SOURCE, 1, 2, 48_000);
    source.fit = Some(SourceFit::Whole(VideoFit {
        width: 3840,
        height: 2160,
        x: 0,
        y: 0,
    }));
    ExportPlan {
        sources: vec![source],
        video: Some(PlannedVideo {
            timing: OutputTiming::ConstantFrameRate(
                Rational::new(30_000, 1_001).expect("30000/1001 is a valid rate"),
            ),
            canvas: Some(Resolution { w: 3840, h: 2160 }),
            encoder: "hevc_videotoolbox".to_owned(),
            quality: Quality {
                kind: QualityKind::Crf,
                value: 20,
            },
            pixel_format: "yuv420p".to_owned(),
            options: vec![],
            expected_frames: Some(30 * u64::try_from(count).expect("the count fits in a u64")),
        }),
        audio: Some(legacy_audio()),
        segments,
        container: Container::Mp4,
        total_duration: Rational::new(
            901 * i64::try_from(count).expect("the segment count fits in an i64"),
            30_000,
        )
        .expect("the fixture duration is representable"),
        copied_audio: None,
        audio_copy_refusal: None,
        kept_silence_waits: false,
    }
}

/// The graph file that the budget tests measure the command of the encoder with: the longer of
/// the two options of ADR 055, `-filter_complex_script`, so a command that fits with it fits
/// with either.
const MEASURED_ENCODER_GRAPH: GraphFile<'static> = GraphFile {
    option: GraphFileOption::Script,
    name: ENCODER_GRAPH_FILE,
};

/// The graph file of the audio process, as for [`MEASURED_ENCODER_GRAPH`].
const MEASURED_AUDIO_GRAPH: GraphFile<'static> = GraphFile {
    option: GraphFileOption::Script,
    name: AUDIO_GRAPH_FILE,
};

/// The length of the command line of the encoder of `plan` with `inputs`, for `output`.
fn measured_length(plan: &ExportPlan, inputs: &InputAssignment, output: &str) -> usize {
    command_line_length(&super::super::build_arguments(
        plan,
        inputs,
        MEASURED_ENCODER_GRAPH,
        Path::new(output),
    ))
}

/// The length of the command of the audio process of `plan` with `inputs`.
fn measured_audio_length(plan: &ExportPlan, inputs: &InputAssignment) -> usize {
    command_line_length(&super::super::build_audio_arguments(
        plan,
        inputs,
        MEASURED_AUDIO_GRAPH,
    ))
}

/// The video time base of every fixture of the budget tests: 1/90000, as in MPEG-TS.
fn fixture_time_base() -> Rational {
    Rational::new(1, 90_000).unwrap()
}

/// The inputs that production chooses for `plan` ([`assign_inputs`]), each source at
/// [`fixture_time_base`].
fn production_inputs(plan: &ExportPlan) -> InputAssignment {
    let pieces: Vec<SegmentBoundary> = plan
        .segments
        .iter()
        .map(|segment| SegmentBoundary {
            source: segment.source,
            in_pts: segment.in_pts,
            out_pts: segment.out_pts,
        })
        .collect();
    let time_bases = vec![fixture_time_base(); plan.sources.len()];
    assign_inputs(&pieces, &time_bases).expect("the fixture pieces fit the runs")
}

#[test]
fn a_full_length_plan_on_a_long_windows_path_fits_the_windows_command_line() {
    // A realistic plan at the limit of pieces: a 106-character path, ordinary encoder
    // names, no encoder options, and a 4K fit step in every chain. Its pieces are in source
    // order, about 45 s apart, so production reads them through runs cut at their gaps, up to
    // `MAX_EXPORT_INPUTS` inputs (ADR 055). The widest commands are measured below.
    let plan = windows_plan(MAX_EXPORT_PIECES);
    let inputs = production_inputs(&plan);
    assert_eq!(inputs.inputs().len(), MAX_EXPORT_INPUTS);
    let length = measured_length(&plan, &inputs, WINDOWS_OUTPUT);
    assert!(
        length <= WINDOWS_COMMAND_LINE_BUDGET,
        "{MAX_EXPORT_PIECES} segments need {length} bytes, over the \
         {WINDOWS_COMMAND_LINE_BUDGET}-byte budget of Windows' {WINDOWS_COMMAND_LINE_LIMIT}"
    );
    // The audio process opens the inputs of the pieces whose chains read audio, and has a
    // graph file of its own, so its command meets the same budget on its own (ADR 043).
    assert!(plan.separate_audio_process());
    let length = measured_audio_length(&plan, &inputs);
    assert!(
        length <= WINDOWS_COMMAND_LINE_BUDGET,
        "the audio process at {MAX_EXPORT_PIECES} segments needs {length} bytes"
    );
}

/// The longest path Windows accepts without the extended-length prefix, counting the
/// terminating NUL that `MAX_PATH` includes and this string does not.
const WINDOWS_MAX_PATH_CHARS: usize = 260;

/// A path of exactly `WINDOWS_MAX_PATH_CHARS - 1` characters, ending in `suffix`.
fn longest_windows_path(suffix: &str) -> String {
    let head = r"C:\Users\alexandra.whitfield\Videos\Captures\";
    let fill = WINDOWS_MAX_PATH_CHARS - 1 - head.len() - suffix.len();
    format!("{head}{}{suffix}", "a".repeat(fill))
}

/// The longest channel layout name the closing `aformat` can carry: `7.1(wide-side)`, the
/// longest name of FFmpeg's table of named layouts.
///
/// With the preset value `source` and sources of different layouts, the closing `aformat`
/// names the layout of the source with the most channels (ADR 053). The plan takes that name
/// from ffprobe only when it is plain (`plan::is_plain_layout_name`), and ffprobe writes a
/// plain name only for a layout of that table. Every other layout reads as `6 channels (...)`
/// or similar, which holds spaces, and the plan then names the default layout of the count,
/// such as `6c`.
const WIDEST_CHANNEL_LAYOUT: &str = "7.1(wide-side)";

/// The audio stream and output format that spell the longest audio chains: a two-digit
/// stream index, and 192000 Hz both in the input pin and in the closing `aformat`, with the
/// layout [`WIDEST_CHANNEL_LAYOUT`]. The gain is [`MIN_AUDIO_GAIN_TENTHS_DB`], whose text
/// `-20.0` is the longest a gain spells (ADR 054).
///
/// 192000 is the top of ADR 023's fixed range, and it is one digit longer than 48000.
/// [`WIDEST_CHANNEL_LAYOUT`], which the preset value `source` names for sources of different
/// layouts (ADR 053), is the longest layout choice: `stereo` is eight bytes shorter, `mono`
/// ten, and `source` for sources of one layout drops the whole `:cl=` option.
/// `the_widest_audio_format_is_the_one_the_widest_plan_carries_and_it_fits_at_the_cap`
/// checks the choice.
///
/// The chains are in the graph file since ADR 055. Of these values, the command holds only the
/// encoder name, the bitrate and the options.
fn widest_audio() -> PlannedAudio {
    PlannedAudio {
        output_sample_rate: MAX_AUDIO_SAMPLE_RATE,
        output_channels: AudioChannels::Source,
        output_layout: Some(WIDEST_CHANNEL_LAYOUT.to_owned()),
        // The command does not read it.
        channel_count: None,
        absent_layout: WIDEST_CHANNEL_LAYOUT.to_owned(),
        encoder: "a".repeat(MAX_ENCODER_NAME_CHARS),
        bitrate: Some(MAX_AUDIO_BITRATE_KBPS),
        options: widest_options(),
        gain_tenths_db: MIN_AUDIO_GAIN_TENTHS_DB,
        // The command does not read it; any value renders the same command.
        expected_duration: Rational::new(1, 1).unwrap(),
    }
}

/// The source that spells the widest inputs and chains: a path of `MAX_PATH`, two-digit stream
/// indices, an audio stream at [`MAX_AUDIO_SAMPLE_RATE`], a graph in front of each input (ADR
/// 098), and a fit step whose numbers have the digits of [`MAX_RESOLUTION_DIMENSION`] on every
/// side and offset. The command holds only the name of a graph in front, so what is in it does
/// not count here. Pictures whose size changes add an option to each input
/// ([`with_changing_pictures`]).
fn widest_source(suffix: &str) -> PlannedSource {
    let mut source = source_at(&longest_windows_path(suffix), 10, 11, MAX_AUDIO_SAMPLE_RATE);
    audio_of(&mut source).front = Some(front_of(WIDEST_CHANNEL_LAYOUT));
    source.fit = Some(SourceFit::Whole(VideoFit {
        width: MAX_RESOLUTION_DIMENSION,
        height: MAX_RESOLUTION_DIMENSION,
        x: MAX_RESOLUTION_DIMENSION,
        y: MAX_RESOLUTION_DIMENSION,
    }));
    source
}

/// A graph in front that converts to `fltp` in `layout`.
fn front_of(layout: &str) -> FrontGraph {
    FrontGraph {
        sample_formats: vec!["fltp".to_owned()],
        layout: Some(layout.to_owned()),
        count_known_without: true,
    }
}

/// The audio stream of `source`, which has one.
fn audio_of(source: &mut PlannedSource) -> &mut SourceAudio {
    source.audio.as_mut().expect("the source has audio")
}

/// The option list that, on both streams, spells the longest options the settings permit:
/// [`MAX_PRESET_OPTIONS`] entries of 16 bytes each, so the two lists render exactly
/// [`MAX_PRESET_OPTION_BYTES`].
///
/// The count is at its maximum because each option costs two arguments, and each argument
/// costs [`ARGUMENT_OVERHEAD_BYTES`] beyond its content. For a fixed number of rendered
/// bytes, more options spell a longer command line.
/// `the_widest_options_are_at_both_limits_of_the_settings` checks both limits.
fn widest_options() -> Vec<PresetOption> {
    options_of_bytes(MAX_PRESET_OPTION_BYTES / 2)
}

/// The option list that renders all bytes that the settings permit for both lists. A preset can
/// give them all to the audio, and an export without video writes only that list.
fn widest_options_of_one_stream() -> Vec<PresetOption> {
    options_of_bytes(MAX_PRESET_OPTION_BYTES)
}

/// [`MAX_PRESET_OPTIONS`] options of one length that render `bytes` bytes together.
fn options_of_bytes(bytes: usize) -> Vec<PresetOption> {
    (0..MAX_PRESET_OPTIONS)
        .map(|index| PresetOption {
            name: format!("opt{index:02}"),
            // The flag has eight bytes, such as `-opt00:a`.
            value: "v".repeat(bytes / MAX_PRESET_OPTIONS - 8),
        })
        .collect()
}

/// The widest plan the settings schema permits, over `count` segments.
///
/// Every dimension is at the maximum `settings::validate_settings` accepts, or at the
/// widest a real source can make it, so this measures the bound rather than a fixture:
/// `MAX_PATH` for the source *and* the reservation, [`MAX_ENCODER_NAME_CHARS`] for both
/// encoder names, `MAX_RESOLUTION_DIMENSION` on both axes, the longest quality arguments
/// (`-cq 63 -b:v 0`, four arguments; see `the_constant_quality_is_the_widest_quality_kind`),
/// [`MAX_PIXEL_FORMAT_CHARS`] for the pixel format, which the graph and
/// `-pix_fmt` both carry, the widest option lists [`widest_options`] names, MP4 for its extra
/// `-movflags +faststart`, an NTSC rate, two-digit stream indices, the widest audio format
/// [`widest_audio`] names, the longest audio bitrate (`-b:a 1536k`, the top of ADR 023's
/// range), eleven-digit PTS values, twelve-digit audio ticks, nine-digit frame counts for the
/// stand-in video of the audio process, and a seek that fills every decimal place
/// [`SEEK_DECIMALS`] allows.
///
/// The PTS values, the ticks, the lengths and the frame counts are in the graph file since ADR
/// 055, not in the command. The command holds the seeks.
fn widest_plan(count: usize) -> ExportPlan {
    let segments = (0..count)
        .map(|index| {
            let index = i64::try_from(index).expect("the segment count fits in an i64");
            let in_pts = 10_000_000_000 + index * 100_000_000;
            let in_tick = 100_000_000_000 + index * 1_000_000_000;
            PlannedSegment {
                source: 0,
                in_pts: Pts::new(in_pts),
                out_pts: Pts::new(in_pts + 900_900),
                seek_seconds: Rational::new(100_000 + index, 3),
                audio_in_tick: Some(in_tick),
                audio_out_tick: Some(WIDEST_AUDIO_TICK),
                frames: Some(WIDEST_FRAME_COUNT),
                // A cut is only in the graph, and the command names the file of the graph.
                rounds_end_up: false,
                keeps_graph: false,
                audio_cuts: vec![],
            }
        })
        .collect();
    ExportPlan {
        sources: vec![widest_source(".mkv")],
        video: Some(PlannedVideo {
            timing: OutputTiming::ConstantFrameRate(
                Rational::new(30_000, 1_001).expect("30000/1001 is a valid rate"),
            ),
            canvas: Some(Resolution {
                w: MAX_RESOLUTION_DIMENSION,
                h: MAX_RESOLUTION_DIMENSION,
            }),
            encoder: "a".repeat(MAX_ENCODER_NAME_CHARS),
            quality: Quality {
                kind: QualityKind::Cq,
                value: MAX_CONSTANT_QUALITY,
            },
            pixel_format: "a".repeat(MAX_PIXEL_FORMAT_CHARS),
            options: widest_options(),
            expected_frames: Some(30 * u64::try_from(count).expect("the count fits in a u64")),
        }),
        audio: Some(widest_audio()),
        segments,
        container: Container::Mp4,
        total_duration: Rational::new(
            901 * i64::try_from(count).expect("the segment count fits in an i64"),
            30_000,
        )
        .expect("the fixture duration is representable"),
        copied_audio: None,
        audio_copy_refusal: None,
        kept_silence_waits: false,
    }
}

/// [`widest_plan`] with its pieces spread over `sources` sources in turn, piece `i` from
/// source `i % sources`, each source at a path of `MAX_PATH` ([`widest_source`]). With as many
/// sources as pieces, every piece opens an input of its own.
fn widest_plan_of_sources(count: usize, sources: usize) -> ExportPlan {
    let sources = sources.clamp(1, count);
    let mut plan = widest_plan(count);
    plan.sources = (0..sources)
        .map(|index| widest_source(&format!("-{index:03}.mkv")))
        .collect();
    for (index, segment) in plan.segments.iter_mut().enumerate() {
        segment.source = index % sources;
    }
    plan
}

/// The second layout of [`silenced`]: `5.1.2(back)`, the longest name of FFmpeg's table of
/// eight channels after [`WIDEST_CHANNEL_LAYOUT`]. Its count ties with the widest layout, so
/// the earlier source keeps the name of the closing `aformat`, and the silence of its own
/// source is as long as a second name can be.
const SECOND_CHANNEL_LAYOUT: &str = "5.1.2(back)";

/// `plan` with no piece that reads an audio stream, so the export is one process whose graph
/// generates the silence of every piece: the first source has a stream without packets in the
/// layout [`WIDEST_CHANNEL_LAYOUT`], the second one in [`SECOND_CHANNEL_LAYOUT`], and every
/// other source has no audio stream. The layouts differ, so every closing `aformat` names
/// [`WIDEST_CHANNEL_LAYOUT`], and every silence of a source without audio is generated in it at
/// the output rate, with a length of twelve digits.
fn silenced(mut plan: ExportPlan) -> ExportPlan {
    for (index, source) in plan.sources.iter_mut().enumerate() {
        source.audio = match index {
            0 => Some(SourceAudio {
                stream_index: 11,
                sample_rate: MAX_AUDIO_SAMPLE_RATE,
                silence_layout: Some(WIDEST_CHANNEL_LAYOUT.to_owned()),
                front: None,
                drops_calculated_times: false,
            }),
            1 => Some(SourceAudio {
                stream_index: 11,
                sample_rate: MAX_AUDIO_SAMPLE_RATE,
                silence_layout: Some(SECOND_CHANNEL_LAYOUT.to_owned()),
                front: None,
                drops_calculated_times: false,
            }),
            _ => None,
        };
    }
    for segment in &mut plan.segments {
        if segment.source >= 2 {
            segment.audio_in_tick = Some(0);
        }
    }
    plan
}

/// [`widest_plan`] of `count` pieces of `sources` sources in which the first source holds the
/// first `first_pieces` pieces, the second source the next one, and the other sources the
/// rest in turn, or the second source all of them when there are two, and the one source all
/// of them when there is one. Every source holds a
/// piece, so `count` is at least `first_pieces + sources - 1`. Skewed toward the first source,
/// with an FLV input on every source or on none, this covers how the inputs fall among the
/// sources.
fn skewed_plan(count: usize, sources: usize, first_pieces: usize) -> ExportPlan {
    assert!(count >= first_pieces + sources - 1);
    let mut plan = widest_plan(count);
    plan.sources = (0..sources)
        .map(|index| widest_source(&format!("-{index:03}.mkv")))
        .collect();
    for (index, segment) in plan.segments.iter_mut().enumerate() {
        segment.source = if index < first_pieces || sources == 1 {
            0
        } else if index == first_pieces || sources == 2 {
            1
        } else {
            2 + (index - first_pieces - 1) % (sources - 2)
        };
    }
    plan
}

/// The counts of pieces of the first source that the budget sweep skews toward, for `sources`
/// sources at `count` pieces: every count from 1 to `count - sources + 1` would make the sweep
/// at [`MAX_EXPORT_PIECES`] pieces and up to [`MAX_EXPORT_INPUTS`] sources last minutes, so it
/// takes the smallest counts, the counts around [`MAX_EXPORT_INPUTS`], where the rules of
/// `inputs` change, every 16th count, and the largest counts.
fn sampled_skews(count: usize, sources: usize) -> Vec<usize> {
    let most = count - sources + 1;
    let mut skews: Vec<usize> = [1, 2, 3, most - 1, most]
        .into_iter()
        .chain(MAX_EXPORT_INPUTS - 1..=MAX_EXPORT_INPUTS + 1)
        .chain((16..most).step_by(16))
        .filter(|first_pieces| (1..=most).contains(first_pieces))
        .collect();
    skews.sort_unstable();
    skews.dedup();
    skews
}

/// Every plan the budget sweep measures for `sources` sources at `count` pieces, with a name
/// for a report. The shapes are the round robin of [`widest_plan_of_sources`] and, with two
/// sources or more, the skews of [`skewed_plan`] toward the first source that
/// [`sampled_skews`] names, with one piece for each other source or all `count` pieces. Each
/// shape comes with every piece reading audio and [`silenced`], with video and
/// [`without_video`], and with and without an FLV input on every source (ADR 055).
fn budget_sweep(count: usize, sources: usize) -> Vec<(String, ExportPlan)> {
    let mut shapes = vec![(
        format!("{sources} sources in turn"),
        widest_plan_of_sources(count, sources),
    )];
    if sources > 1 {
        for first_pieces in sampled_skews(count, sources) {
            // The other sources hold one piece each, or share every piece that is left.
            for total in [first_pieces + sources - 1, count] {
                shapes.push((
                    format!("{sources} sources, {first_pieces} of {total} pieces in the first"),
                    skewed_plan(total, sources, first_pieces),
                ));
            }
        }
    }
    let mut plans = Vec::new();
    for (name, plan) in shapes {
        for silent in [false, true] {
            for video in [true, false] {
                let mut plan = if silent {
                    silenced(plan.clone())
                } else {
                    plan.clone()
                };
                if !video {
                    plan = without_video(plan);
                }
                let name = format!(
                    "{name}{}{}",
                    if silent { ", silent" } else { "" },
                    if video { "" } else { ", no video" }
                );
                plans.push((name.clone(), plan.clone()));
                plans.push((format!("{name}, FLV"), with_flv_inputs_everywhere(plan)));
            }
        }
    }
    plans
}

/// The length of the command of the encoder of `plan` and of its audio process, with the
/// inputs production chooses. The audio process is `None` for an export of one process.
fn chosen_lengths(plan: &ExportPlan, reservation: &str) -> (usize, Option<usize>) {
    let inputs = production_inputs(plan);
    assert!(inputs.inputs().len() <= MAX_EXPORT_INPUTS);
    let encoder = measured_length(plan, &inputs, reservation);
    let audio = plan
        .separate_audio_process()
        .then(|| measured_audio_length(plan, &inputs));
    (encoder, audio)
}

/// Whether every command of `plan` fits the Windows budget with the inputs production chooses.
fn fits_windows(plan: &ExportPlan, reservation: &str) -> bool {
    let (encoder, audio) = chosen_lengths(plan, reservation);
    encoder <= WINDOWS_COMMAND_LINE_BUDGET
        && audio.is_none_or(|length| length <= WINDOWS_COMMAND_LINE_BUDGET)
}

/// The FLV input of a source of at most `count` inputs whose numbers have the digits of `size`:
/// `count` slices, each from an offset just below `size`. The head has the highest number that
/// an export can give: each input can have a head of its own (ADR 098), so the numbers stay
/// below the limit of inputs.
fn widest_flv_input(count: usize, size: u64) -> FlvInput {
    let count = u64::try_from(count).expect("the count fits in a u64");
    let offsets: Vec<u64> = (0..count).map(|index| size - 1 - index).collect();
    FlvInput::with_one_head(MAX_EXPORT_INPUTS - 1, size, &offsets)
}

/// `plan` with the FLV input of [`widest_flv_input`] on its first source.
fn with_flv_input(mut plan: ExportPlan, size: u64) -> ExportPlan {
    let count = plan
        .segments
        .iter()
        .filter(|segment| segment.source == 0)
        .count();
    plan.sources[0].flv_input = Some(widest_flv_input(count, size));
    plan
}

/// `plan` with the FLV input of [`widest_flv_input`] on every source, at the largest size a
/// file can have: each FLV source of an export gets its own head (ADR 055).
fn with_flv_inputs_everywhere(mut plan: ExportPlan) -> ExportPlan {
    for index in 0..plan.sources.len() {
        let count = plan
            .segments
            .iter()
            .filter(|segment| segment.source == index)
            .count();
        plan.sources[index].flv_input = Some(widest_flv_input(count, u64::MAX));
    }
    plan
}

#[test]
fn the_widest_plan_with_an_flv_input_still_fits_at_the_segment_cap() {
    // Every source of the plan has an FLV input, and each command of the plan, with the
    // inputs production chooses, still fits at the limit of pieces, with the
    // largest numbers a file can have. A long path of the application data does not count:
    // each command names its heads by their file names.
    let reservation = longest_windows_path(".mp4.tmp-13724-0");
    for sources in [1, 2, 7, MAX_EXPORT_INPUTS] {
        let plan = with_flv_inputs_everywhere(widest_plan_of_sources(MAX_EXPORT_PIECES, sources));
        assert!(fits_windows(&plan, &reservation), "{sources} sources");
    }
}

/// The largest audio tick of twelve digits, which [`widest_plan`] assumes as the widest.
const WIDEST_AUDIO_TICK: i64 = 999_999_999_999;

/// The largest frame count of nine digits, which [`widest_plan`] gives every segment for the
/// stand-in video of the audio process (`graph::stand_in_video_chain`).
///
/// Nine digits cover more than 96 days of one segment at 120 frames per second. The PTS of
/// [`widest_plan`] have eleven digits at a time base of 1/90000, about 12.9 days.
const WIDEST_FRAME_COUNT: u64 = 999_999_999;

/// The widest plan of an export without video, over `count` segments: [`widest_plan`]
/// without its video part.
///
/// Every audio chain of a graph without video ends in the end pad (`graph::audio_end_pad`),
/// so every segment here ends at [`WIDEST_AUDIO_TICK`], and every pad carries a twelve-digit
/// length.
fn widest_audio_only_plan(count: usize) -> ExportPlan {
    without_video(widest_plan(count))
}

/// `plan` without its video part, every segment ending at [`WIDEST_AUDIO_TICK`], and with all
/// bytes of the options in the audio list ([`widest_options_of_one_stream`]).
fn without_video(mut plan: ExportPlan) -> ExportPlan {
    plan.video = None;
    plan.audio.as_mut().expect("the plan has audio").options = widest_options_of_one_stream();
    for segment in &mut plan.segments {
        segment.audio_out_tick = Some(WIDEST_AUDIO_TICK);
    }
    plan
}

/// The widest plan of `count` inputs: [`widest_plan`] of `count` pieces, each of its own source
/// at a path of `MAX_PATH`, and each source an FLV input with the widest numbers
/// ([`with_flv_inputs_everywhere`]). Each piece is one input, so the assignment is one input for
/// each piece.
///
/// An FLV input is the widest input that the code writes. A seeked input writes `-ss`, a seek
/// of at most fourteen characters for a source shorter than 12.9 days, `-i` and the path. An
/// FLV input writes `-i` and the path with the head, two numbers of twenty digits, and the
/// separators of the concat protocol around them, about 60 bytes more.
///
/// Each input has a graph in front, which the audio process and the one process of an export
/// without video name (ADR 098). The option against calculated times is not here, because no
/// time of an FLV is a calculated one. A seeked input with that option is shorter than an FLV
/// input: `the_option_against_calculated_times_is_shorter_than_an_flv_input` measures it.
fn widest_inputs_plan(count: usize) -> ExportPlan {
    with_flv_inputs_everywhere(widest_plan_of_sources(count, count))
}

/// `plan` with a source size that changes in every source (ADR 101).
fn with_changing_pictures(mut plan: ExportPlan) -> ExportPlan {
    for source in &mut plan.sources {
        source.fit = Some(SourceFit::EachPicture(PictureFit {
            sample_aspect_ratio: Rational::new(1, 1).unwrap(),
            others: Vec::new(),
        }));
    }
    plan
}

/// The longest command of the encoder and of the audio process of an export of `count` inputs,
/// over every kind of plan of [`widest_inputs_plan`].
fn widest_lengths(count: usize) -> (usize, usize) {
    lengths_of_one_input_per_piece(&widest_inputs_plan(count))
}

/// The longest command of the encoder and of the audio process of `plan` with one input for each
/// piece: with the audio in its own process, with every piece generating silence
/// ([`silenced`]), and without video ([`without_video`]).
fn lengths_of_one_input_per_piece(plan: &ExportPlan) -> (usize, usize) {
    let reservation = longest_windows_path(".mp4.tmp-13724-0");
    let mut encoder = 0;
    let mut audio = 0;
    for plan in [
        plan.clone(),
        silenced(plan.clone()),
        without_video(plan.clone()),
        without_video(silenced(plan.clone())),
    ] {
        let sources: Vec<usize> = plan.segments.iter().map(|segment| segment.source).collect();
        let inputs = InputAssignment::one_per_piece(&sources);
        assert_eq!(inputs.inputs().len(), plan.segments.len());
        encoder = encoder.max(measured_length(&plan, &inputs, &reservation));
        if plan.separate_audio_process() {
            audio = audio.max(measured_audio_length(&plan, &inputs));
        }
    }
    (encoder, audio)
}

#[test]
fn max_export_inputs_fit_the_windows_budget_at_the_widest_settings() {
    // ADR 055: every assignment holds at most `MAX_EXPORT_INPUTS` inputs, so the widest
    // command of that many inputs is the widest command of any export. Each input is an FLV
    // input, each path has 259 characters, and each setting is at its widest.
    let (encoder, audio) = widest_lengths(MAX_EXPORT_INPUTS);
    assert!(
        encoder <= WINDOWS_COMMAND_LINE_BUDGET,
        "the encoder of {MAX_EXPORT_INPUTS} inputs needs {encoder} bytes, over the \
         {WINDOWS_COMMAND_LINE_BUDGET}-byte budget"
    );
    assert!(
        audio <= WINDOWS_COMMAND_LINE_BUDGET,
        "the audio process of {MAX_EXPORT_INPUTS} inputs needs {audio} bytes, over the \
         {WINDOWS_COMMAND_LINE_BUDGET}-byte budget"
    );
    // The one process of an export without video names the same graphs in front as the audio
    // process, and it also has the options of the preset. So it is the longest command.
    assert!(audio <= encoder);
    println!("{MAX_EXPORT_INPUTS} inputs: {encoder} bytes, and {audio} for the audio process");
}

#[test]
fn only_the_encoder_keeps_its_graph_and_only_for_a_source_whose_pictures_change() {
    // ADR 101: the option stands in front of its input, with the index of the video stream.
    let mut plan = widest_plan_of_sources(4, 3);
    let steady = plan.clone();
    plan.sources[1].video_stream_index = 7;
    plan.sources[1].fit = with_changing_pictures(steady.clone()).sources[1].fit.take();
    let inputs = InputAssignment::one_per_piece(&[0, 1, 2, 0]);
    let output = Path::new("/out.mp4");
    let options = |command: &[String]| {
        command
            .iter()
            .enumerate()
            .filter(|(_, argument)| argument.starts_with(KEEP_GRAPH_FLAG))
            .map(|(at, argument)| {
                let inputs = command[..at].iter().filter(|text| *text == "-i").count();
                (inputs, argument.clone(), command[at + 1].clone())
            })
            .collect::<Vec<_>>()
    };
    let encoder = |plan: &ExportPlan| {
        super::super::build_arguments(plan, &inputs, MEASURED_ENCODER_GRAPH, output)
    };
    let audio = super::super::build_audio_arguments(&plan, &inputs, MEASURED_AUDIO_GRAPH);
    assert_eq!(options(&audio), []);
    assert_eq!(options(&encoder(&steady)), []);
    let option = [(1, "-reinit_filter:7".to_owned(), "0".to_owned())];
    assert_eq!(options(&encoder(&plan)), option);
    // An input in which the colors change has the same option when the export must keep its graph
    // (ADR 102). Its audio does not.
    plan.sources[1].fit = steady.sources[1].fit.clone();
    assert_eq!(options(&encoder(&plan)), []);
    plan.segments[1].keeps_graph = true;
    assert_eq!(options(&encoder(&plan)), option);
    let audio = super::super::build_audio_arguments(&plan, &inputs, MEASURED_AUDIO_GRAPH);
    assert_eq!(options(&audio), []);
}

#[test]
fn max_export_inputs_fit_the_windows_budget_when_the_pictures_of_each_source_change() {
    // ADR 101: the option of such a source makes each input of the encoder longer. The widest
    // numbers that an FLV input can write in theory have 20 digits, and with them the command
    // is over the budget. With the numbers of a file below 10 TB, it fits.
    const LARGEST_SIZE: u64 = 9_999_999_999_999;
    let mut plan = with_changing_pictures(widest_inputs_plan(MAX_EXPORT_INPUTS));
    let (encoder, _) = lengths_of_one_input_per_piece(&plan);
    assert!(encoder > WINDOWS_COMMAND_LINE_BUDGET);
    for source in &mut plan.sources {
        source.flv_input = Some(widest_flv_input(1, LARGEST_SIZE));
    }
    let (encoder, _) = lengths_of_one_input_per_piece(&plan);
    println!("{MAX_EXPORT_INPUTS} inputs with a change: {encoder} bytes");
    assert!(encoder <= WINDOWS_COMMAND_LINE_BUDGET, "{encoder} bytes");
    // An input with a seek has no such numbers.
    let seeked =
        with_changing_pictures(widest_plan_of_sources(MAX_EXPORT_INPUTS, MAX_EXPORT_INPUTS));
    let (seeked, _) = lengths_of_one_input_per_piece(&seeked);
    assert!(seeked < encoder);
}

#[test]
fn the_option_against_calculated_times_is_shorter_than_an_flv_input() {
    // An input of an MPEG-TS can have the seek, the option and the graph in front together
    // (ADR 098). The index of its audio stream can have ten digits.
    let flv = without_video(widest_inputs_plan(MAX_EXPORT_INPUTS));
    let mut seeked = without_video(widest_plan_of_sources(MAX_EXPORT_INPUTS, MAX_EXPORT_INPUTS));
    for source in &mut seeked.sources {
        let audio = audio_of(source);
        audio.stream_index = u32::MAX;
        audio.drops_calculated_times = true;
    }
    let length = |plan: &ExportPlan| {
        let inputs = production_inputs(plan);
        assert_eq!(inputs.inputs().len(), MAX_EXPORT_INPUTS);
        measured_length(plan, &inputs, &longest_windows_path(".m4a.tmp-13724-0"))
    };
    assert!(length(&seeked) < length(&flv));
}

#[test]
fn one_more_input_does_not_fit_the_windows_budget() {
    // `MAX_EXPORT_INPUTS` is the largest count that fits, not a count that fits: a command
    // made shorter must raise it, as a longer one must lower it.
    let (encoder, _) = widest_lengths(MAX_EXPORT_INPUTS + 1);
    println!("{} inputs: {encoder} bytes", MAX_EXPORT_INPUTS + 1);
    assert!(
        encoder > WINDOWS_COMMAND_LINE_BUDGET,
        "the encoder of {} inputs needs only {encoder} bytes; raise MAX_EXPORT_INPUTS",
        MAX_EXPORT_INPUTS + 1
    );
}

#[test]
fn the_widest_plan_of_one_source_fits_at_every_count_of_pieces() {
    // The pieces of one source in source order, with gaps of about 1100 s, at every count up
    // to the limit: production reads them through one input for each piece, and past
    // `MAX_EXPORT_INPUTS` through runs cut at their gaps, up to that many inputs.
    let reservation = longest_windows_path(".mp4.tmp-13724-0");
    for count in 1..=MAX_EXPORT_PIECES {
        for plan in [
            widest_plan(count),
            with_flv_input(widest_plan(count), u64::MAX),
        ] {
            assert!(
                fits_windows(&plan, &reservation),
                "{count} pieces: {:?}",
                chosen_lengths(&plan, &reservation)
            );
        }
    }
}

/// The count of the inputs of the sources that `command` opens: each `-i` but the one of the
/// pipe of the encoder.
fn source_input_count(command: &[String]) -> usize {
    command
        .windows(2)
        .filter(|pair| pair[0] == "-i" && pair[1] != "pipe:0")
        .count()
}

#[test]
fn the_widest_plan_the_settings_permit_fits_with_any_number_of_sources() {
    // ADR 055: for every count of sources up to `MAX_EXPORT_INPUTS`, every plan of
    // `budget_sweep` at `MAX_EXPORT_PIECES` pieces must fit both commands, with the inputs that
    // `assign_inputs` chooses: the pieces in turn or skewed toward the first source, every
    // piece reading audio or every piece generating silence ([`silenced`]), with and without
    // video, and with and without an FLV input on every source. The sweep also holds the plans
    // of fewer pieces in which each source but the first holds one piece. A plan that
    // `check_runs` refuses never reaches a command, so it is skipped, but each count of sources
    // keeps at least one plan.
    let reservation = longest_windows_path(".mp4.tmp-13724-0");
    let time_bases = vec![fixture_time_base(); MAX_EXPORT_INPUTS];
    let mut widest_encoder = (0, String::new());
    let mut widest_audio = (0, String::new());
    for sources in 1..=MAX_EXPORT_INPUTS {
        let mut measured = 0;
        for (name, plan) in budget_sweep(MAX_EXPORT_PIECES, sources) {
            let pieces: Vec<SegmentBoundary> = plan
                .segments
                .iter()
                .map(|segment| SegmentBoundary {
                    source: segment.source,
                    in_pts: segment.in_pts,
                    out_pts: segment.out_pts,
                })
                .collect();
            if check_runs(&pieces).is_err() {
                continue;
            }
            measured += 1;
            let inputs = assign_inputs(&pieces, &time_bases[..plan.sources.len()])
                .expect("check_runs accepted the pieces");
            assert!(inputs.inputs().len() <= MAX_EXPORT_INPUTS, "{name}");
            let encoder = super::super::build_arguments(
                &plan,
                &inputs,
                MEASURED_ENCODER_GRAPH,
                Path::new(&reservation),
            );
            let length = command_line_length(&encoder);
            assert!(
                length <= WINDOWS_COMMAND_LINE_BUDGET,
                "the encoder of {name} needs {length} bytes"
            );
            assert!(source_input_count(&encoder) <= MAX_EXPORT_INPUTS, "{name}");
            if length > widest_encoder.0 {
                widest_encoder = (length, name.clone());
            }
            if plan.separate_audio_process() {
                let audio =
                    super::super::build_audio_arguments(&plan, &inputs, MEASURED_AUDIO_GRAPH);
                let length = command_line_length(&audio);
                assert!(
                    length <= WINDOWS_COMMAND_LINE_BUDGET,
                    "the audio process of {name} needs {length} bytes"
                );
                assert!(source_input_count(&audio) <= MAX_EXPORT_INPUTS, "{name}");
                if length > widest_audio.0 {
                    widest_audio = (length, name);
                }
            }
        }
        assert!(measured > 0, "{sources} sources: no plan was measured");
    }
    // `cargo test -- --nocapture` prints the widest commands of the sweep.
    println!(
        "widest encoder: {} bytes, {}; widest audio process: {} bytes, {}",
        widest_encoder.0, widest_encoder.1, widest_audio.0, widest_audio.1
    );
    // The sweep holds both kinds of plan.
    let plan = widest_plan_of_sources(MAX_EXPORT_PIECES, 3);
    assert!(silenced(plan.clone()).audio.is_some());
    assert!(!silenced(plan.clone()).separate_audio_process());
    assert!(plan.separate_audio_process());
}

#[test]
fn the_widest_plan_without_video_still_fits_at_the_segment_cap() {
    // A graph without video pads every audio chain (`graph::audio_end_pad`). The graph is in
    // a file since ADR 055, so only the command that names it is measured here. The sweep
    // above holds the plans without video of several sources.
    let reservation = longest_windows_path(".m4a.tmp-13724-0");
    let plan = widest_audio_only_plan(MAX_EXPORT_PIECES);
    let inputs = production_inputs(&plan);
    let graph = super::super::build_filter_graph(&plan, &inputs);
    assert_eq!(
        graph.matches("apad=whole_len=").count(),
        MAX_EXPORT_PIECES,
        "every chain of a graph without video ends in the pad"
    );
    let length = measured_length(&plan, &inputs, &reservation);
    assert!(
        length <= WINDOWS_COMMAND_LINE_BUDGET,
        "the widest plan without video at {MAX_EXPORT_PIECES} segments needs {length} \
         bytes, over the {WINDOWS_COMMAND_LINE_BUDGET}-byte budget"
    );
}

#[test]
fn the_widest_audio_format_is_the_one_the_widest_plan_carries_and_it_fits_at_the_cap() {
    // ADR 023 made the closing `aformat` and `-b:a` preset settings, so the widest command
    // now depends on them, and the test above is only as good as `widest_audio` is wide.
    // This sweeps every other audio choice at the cap to prove none spells a longer command
    // with either layout of the inputs, and then asks the budget question for the widest one directly.
    let reservation = longest_windows_path(".mp4.tmp-13724-0");
    let widest = widest_plan(MAX_EXPORT_PIECES);
    let widest_length =
        |inputs: &InputAssignment| -> usize { measured_length(&widest, inputs, &reservation) };

    for output_sample_rate in [MIN_AUDIO_SAMPLE_RATE, 44_100, 48_000, MAX_AUDIO_SAMPLE_RATE] {
        for (output_channels, output_layout) in [
            (AudioChannels::Source, None),
            (AudioChannels::Source, Some("5.1(side)")),
            (AudioChannels::Source, Some(WIDEST_CHANNEL_LAYOUT)),
            (AudioChannels::Stereo, Some("stereo")),
            (AudioChannels::Mono, Some("mono")),
        ] {
            for audio_bitrate in [
                None,
                Some(MIN_AUDIO_BITRATE_KBPS),
                Some(320),
                Some(MAX_AUDIO_BITRATE_KBPS),
            ] {
                let mut plan = widest_plan(MAX_EXPORT_PIECES);
                plan.audio = Some(PlannedAudio {
                    output_sample_rate,
                    output_channels,
                    output_layout: output_layout.map(str::to_owned),
                    bitrate: audio_bitrate,
                    ..widest_audio()
                });
                for shape in [Inputs::PerPiece, Inputs::PerSource] {
                    let inputs = shape.of(&plan);
                    assert!(
                        measured_length(&plan, &inputs, &reservation) <= widest_length(&inputs),
                        "{output_sample_rate} Hz, {output_channels:?}, {audio_bitrate:?} \
                         as {shape:?} is wider than the widest plan"
                    );
                    assert!(
                        measured_audio_length(&plan, &inputs)
                            <= measured_audio_length(&widest, &inputs),
                        "the audio process of {output_sample_rate} Hz, {output_channels:?} \
                         as {shape:?} is wider than the widest plan"
                    );
                }
            }
        }
    }

    // What ADR 023 costs on the command line, byte for byte. Against the 48000 Hz stereo
    // format ADR 014 fixed, with no bitrate: `-b:a 1536k`, which is two arguments of 4 and 5
    // bytes plus the per-argument overhead of each. The closing `aformat` filters are in the
    // graph, which is in a file since ADR 055, so they contribute nothing to the difference.
    let inputs = production_inputs(&widest);
    let mut legacy = widest_plan(MAX_EXPORT_PIECES);
    legacy.audio = Some(PlannedAudio {
        output_sample_rate: 48_000,
        output_channels: AudioChannels::Stereo,
        output_layout: Some("stereo".to_owned()),
        bitrate: None,
        ..widest_audio()
    });
    assert_eq!(
        widest_length(&inputs) - measured_length(&legacy, &inputs, &reservation),
        (4 + ARGUMENT_OVERHEAD_BYTES) + (5 + ARGUMENT_OVERHEAD_BYTES)
    );

    let length = widest_length(&inputs);
    assert!(
        length <= WINDOWS_COMMAND_LINE_BUDGET,
        "the widest audio format at {MAX_EXPORT_PIECES} segments needs {length} bytes, \
         over the {WINDOWS_COMMAND_LINE_BUDGET}-byte budget"
    );
    let audio_length = measured_audio_length(&widest, &inputs);
    assert!(
        audio_length <= WINDOWS_COMMAND_LINE_BUDGET,
        "the audio process of the widest audio format at {MAX_EXPORT_PIECES} segments \
         needs {audio_length} bytes, over the budget"
    );
}

#[test]
fn a_command_over_its_budget_is_refused_with_both_lengths_and_one_at_it_is_not() {
    // The guard of ADR 055 against a command that the tests of the budget missed: measured
    // against an artificial budget, the refusal comes exactly one byte past the length.
    let plan = windows_plan(20);
    let command = super::super::build_arguments(
        &plan,
        &production_inputs(&plan),
        GRAPH,
        Path::new(WINDOWS_OUTPUT),
    );
    let length = command_line_length(&command);
    for (unit, name) in [(Unit::Bytes, "bytes"), (Unit::Characters, "characters")] {
        assert_eq!(check_command_line_within(&command, length, unit), Ok(()));
        assert_eq!(
            check_command_line_within(&command, length - 1, unit),
            Err(format!(
                "the command line needs {length} {name}, over the budget of {}",
                length - 1
            ))
        );
    }
    // The host's own budget accepts every command that fits the Windows one.
    assert_eq!(check_command_line(&command), Ok(()));
}

#[test]
fn windows_counts_the_characters_of_a_path_and_not_its_bytes() {
    // A path of 124 characters and 360 bytes, for as many inputs as an export can have.
    let mut plan = widest_plan_of_sources(MAX_EXPORT_INPUTS, 1);
    for source in &mut plan.sources {
        source.path = PathBuf::from(format!(r"C:\{}.ts", "录".repeat(118)));
    }
    let command = super::super::build_arguments(
        &plan,
        &production_inputs(&plan),
        GRAPH,
        Path::new(WINDOWS_OUTPUT),
    );
    let check = |unit| check_command_line_within(&command, WINDOWS_COMMAND_LINE_BUDGET, unit);
    assert!(check(Unit::Bytes).is_err());
    assert_eq!(check(Unit::Characters), Ok(()));
}

#[test]
fn the_encoder_and_the_audio_process_open_the_same_inputs_with_the_same_seeks_and_slices() {
    // One assignment serves both processes (ADR 055). The audio process opens the inputs whose
    // pieces read audio, each exactly as the encoder opens it.
    let mut plan = with_flv_input(widest_plan_of_sources(MAX_EXPORT_INPUTS + 6, 3), u64::MAX);
    // The third source has no audio stream: its pieces generate silence in the audio process.
    plan.sources[2].audio = None;
    let inputs = production_inputs(&plan);
    let groups = |arguments: &[String]| -> Vec<Vec<String>> {
        let mut groups = Vec::new();
        let mut index = 0;
        while index < arguments.len() {
            match arguments[index].as_str() {
                "-ss" => {
                    groups.push(arguments[index..index + 4].to_vec());
                    index += 4;
                }
                "-i" if arguments[index + 1] != "pipe:0" => {
                    groups.push(arguments[index..index + 2].to_vec());
                    index += 2;
                }
                _ => index += 1,
            }
        }
        groups
    };
    let encoder = groups(&super::super::build_arguments(
        &plan,
        &inputs,
        GRAPH,
        Path::new(OUTPUT),
    ));
    let audio = groups(&super::super::build_audio_arguments(
        &plan,
        &inputs,
        AUDIO_GRAPH,
    ));
    assert_eq!(encoder.len(), inputs.inputs().len());
    let reading: Vec<Vec<String>> = inputs
        .inputs()
        .iter()
        .zip(&encoder)
        .filter(|(input, _)| input.source != 2)
        .map(|(_, group)| group.clone())
        .collect();
    assert_eq!(audio, reading);
    assert!(audio.len() < encoder.len());
    assert!(audio.iter().any(|group| group[1].starts_with("concat:")));
}

#[test]
fn the_windows_budget_leaves_room_for_the_executable_and_is_below_the_platform_limit() {
    // The headroom is the part of the limit this module cannot measure: argument zero, the
    // ffmpeg executable path, which the process stage supplies.
    assert_eq!(
        WINDOWS_COMMAND_LINE_BUDGET + COMMAND_LINE_HEADROOM_BYTES,
        WINDOWS_COMMAND_LINE_LIMIT
    );
    assert_eq!(
        UNIX_COMMAND_LINE_BUDGET + COMMAND_LINE_HEADROOM_BYTES,
        UNIX_ARGUMENT_LIMIT
    );
    // The host budget is one of the two, and never something else. This is a compile-time
    // assertion because both operands are constants: a `cfg` that selected neither, or a
    // third budget added without a platform behind it, fails to build rather than to run.
    const {
        assert!(
            COMMAND_LINE_BUDGET == WINDOWS_COMMAND_LINE_BUDGET
                || COMMAND_LINE_BUDGET == UNIX_COMMAND_LINE_BUDGET
        );
    }
}
