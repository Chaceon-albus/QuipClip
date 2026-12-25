//! The tests of the graphs in front and of the option against calculated times, without FFmpeg.

use super::*;
use crate::ffmpeg::audio_formats::{FormatFold, FormatFrame, FrameTime};
use crate::ffmpeg::export::flv_input::FlvInput;
use crate::ffmpeg::export::graph_file::tests::{exited, Fixture};
use crate::ffmpeg::export::graph_file::{GraphFile, AUDIO_GRAPH_FILE, ENCODER_GRAPH_FILE};
use crate::ffmpeg::export::plan::tests::{
    plan_sources_reading, sample_preset, seconds_piece, source_with,
};
use crate::ffmpeg::export::{
    assign_inputs, build_arguments, build_audio_arguments, build_audio_graph,
    build_measurement_arguments, build_video_graph, encoder_graph, AudioCut, ExportStreams,
    SegmentBoundary, SourceAudio,
};
use crate::ffmpeg::probe::{AudioFrames, AudioGap, MediaProbe};
use crate::settings::{AudioChannels, AudioSampleRateSetting, Preset};
use crate::time::Pts;
use std::sync::atomic::AtomicUsize;

const BOTH: ExportStreams = ExportStreams::VideoAndAudio;
const AUDIO: ExportStreams = ExportStreams::AudioOnly;

/// The sample format, the layout and the channels of a frame.
pub(crate) type Format = (Option<&'static str>, &'static str, u32);

pub(crate) const STEREO: Format = (Some("fltp"), "stereo", 2);
pub(crate) const MONO: Format = (Some("fltp"), "mono", 1);
pub(crate) const SURROUND: Format = (Some("fltp"), "5.1(side)", 6);
const FOUR: Format = (Some("fltp"), "4 channels (FL+FR+LFE+TC)", 4);

fn seconds(seconds: i64) -> Rational {
    Rational::new(seconds, 1).unwrap()
}

/// Audio of 48000 Hz in one format from the first to the second time, in seconds. Each frame has
/// 4800 samples and lasts the given milliseconds, so 100 fits the rate of the probe.
pub(crate) type Part = (i64, i64, Format, i64);

/// What the read of the audio finds in `parts`: one range, which ends 12 s behind the last one of
/// `outs`, the last Out points of the inputs of the source in seconds. With `calculated`, a frame
/// at the start of each part has a calculated time.
pub(crate) fn read_of(parts: &[Part], outs: &[i64], calculated: bool) -> AudioFrames {
    let range_end = seconds(outs.iter().max().unwrap_or(&1_000) + 12);
    let outs: Vec<Rational> = outs.iter().map(|&out| seconds(out)).collect();
    let mut fold = FormatFold::new(48_000, range_end, &outs).unwrap();
    for &(start, end, (sample_format, layout, channels), length) in parts {
        let starts = (0..).map(|index| start * 1_000 + index * length);
        for at in starts.take_while(|&at| at < end * 1_000) {
            let frame = FormatFrame {
                start: Rational::new(at, 1_000).unwrap(),
                time: FrameTime::Own,
                samples: 4_800,
                sample_format,
                channels: Some(channels),
                layout: Some(layout),
            };
            fold.add(&frame).unwrap();
            if calculated && at == start * 1_000 {
                let calculated = FormatFrame {
                    time: FrameTime::Calculated,
                    samples: 0,
                    ..frame
                };
                fold.add(&calculated).unwrap();
            }
        }
    }
    AudioFrames {
        formats: vec![fold.finish().unwrap()],
        ..AudioFrames::default()
    }
}

/// [`read_of`] without a last Out point, so without an open end.
fn read(parts: &[Part]) -> AudioFrames {
    read_of(parts, &[], false)
}

/// A source of 48000 Hz whose probe reports `format`.
fn probe_of((_, layout, channels): Format) -> MediaProbe {
    source_with(48_000, channels, Some(layout))
}

/// A source without an audio stream.
fn without_audio() -> (MediaProbe, AudioFrames) {
    let probe = MediaProbe {
        audio: None,
        ..probe_of(STEREO)
    };
    (probe, AudioFrames::default())
}

fn preset(channels: AudioChannels) -> Preset {
    Preset {
        audio_channels: channels,
        ..sample_preset()
    }
}

fn plan_of(
    streams: ExportStreams,
    sources: &[(MediaProbe, AudioFrames)],
    pieces: &[SegmentBoundary],
    preset: &Preset,
) -> ExportPlan {
    let (probes, frames): (Vec<_>, Vec<_>) = sources.iter().cloned().unzip();
    plan_sources_reading(streams, &probes, &frames, pieces, preset).unwrap()
}

/// The sources of a plan, as [`format_changes_in_inputs`] reads them.
fn plan_sources(sources: &[(MediaProbe, AudioFrames)]) -> Vec<PlanSource<'_>> {
    let sources = sources.iter();
    sources
        .map(|(probe, audio_frames)| PlanSource {
            path: Path::new("/media/source.mp4"),
            probe,
            audio_frames,
            other_audio_config: false,
            pictures: &[],
        })
        .collect()
}

fn audio_of(plan: &ExportPlan, source: usize) -> &SourceAudio {
    plan.sources[source].audio.as_ref().unwrap()
}

/// The inputs that production chooses for `pieces`.
fn inputs_of(pieces: &[SegmentBoundary]) -> InputAssignment {
    let sources = pieces.iter().map(|piece| piece.source).max().unwrap() + 1;
    assign_inputs(pieces, &vec![Rational::new(1, 90_000).unwrap(); sources]).unwrap()
}

/// One input for each source, which `asplit` divides among its pieces.
fn one_input_for_each_source(pieces: &[SegmentBoundary]) -> InputAssignment {
    let sources: Vec<usize> = pieces.iter().map(|piece| piece.source).collect();
    InputAssignment::one_per_source(&sources)
}

// -- which source gets what
// ---------------------------------------------------------------------------------

#[test]
fn a_source_gets_graphs_in_front_for_a_change_an_unknown_rate_an_open_end_or_its_codec() {
    let pieces = [seconds_piece(0, 60, 65)];
    let whole = read_of(&[(40, 77, STEREO, 100)], &[65], false);
    let layouts = read_of(&[(40, 70, STEREO, 100), (70, 77, MONO, 100)], &[65], false);
    let rates = read_of(&[(40, 70, STEREO, 100), (70, 77, STEREO, 50)], &[65], false);
    let ended = read_of(&[(40, 65, STEREO, 100)], &[65], false);
    // The range starts in a gap. The read gives a few frames in front of it, whose rate the times
    // do not tell. The audio behind the gap has the rate of the probe, or another one.
    let few = (10, 11, STEREO, 500);
    let unknown = read_of(&[few, (59, 77, STEREO, 100)], &[65], false);
    let unknown_slow = read_of(&[few, (59, 77, STEREO, 50)], &[65], false);
    let failed = AudioFrames::default();
    // The codec, the container, and the end of the stream and of the container.
    let probe = |codec: &str, format: &str, stream: Option<i64>, container: Option<i64>| {
        let mut probe = probe_of(STEREO);
        probe.format_names = vec![format.to_owned()];
        probe.format_end_time = container.map(seconds);
        let audio = probe.audio.as_mut().unwrap();
        audio.codec = Some(codec.to_owned());
        audio.start_time = Some(seconds(0));
        audio.duration = stream.map(seconds);
        probe
    };
    for (codec, format, stream, container, frames, expected) in [
        ("aac", "mpegts", None, None, &whole, false),
        // Both changes lie behind the Out point.
        ("aac", "mpegts", None, None, &layouts, true),
        ("aac", "mpegts", None, None, &rates, true),
        ("aac", "mpegts", None, None, &unknown, true),
        ("aac", "mpegts", None, None, &unknown_slow, true),
        // The audio stops at the Out point, and the range ends at 77 s.
        ("aac", "mpegts", None, None, &ended, true),
        ("aac", "mpegts", Some(77), Some(100), &ended, false),
        ("aac", "mpegts", Some(78), Some(70), &ended, true),
        ("aac", "mpegts", None, Some(77), &ended, false),
        ("aac", "mpegts", None, Some(78), &ended, true),
        ("aac", "flv", Some(65), Some(65), &ended, true),
        ("ac3", "mpegts", None, None, &whole, true),
        ("eac3", "mpegts", None, None, &whole, true),
        ("dts", "mpegts", None, None, &whole, true),
        ("truehd", "mpegts", None, None, &whole, false),
        ("ac3", "mpegts", None, None, &failed, false),
    ] {
        let name = format!("{codec} {format} {stream:?} {container:?} {expected}");
        let sources = [(probe(codec, format, stream, container), frames.clone())];
        for streams in [BOTH, AUDIO] {
            let plan = plan_of(streams, &sources, &pieces, &preset(AudioChannels::Source));
            let audio = audio_of(&plan, 0);
            assert_eq!(audio.front.is_some(), expected, "{name}");
            assert!(!audio.drops_calculated_times, "{name}");
            assert_eq!(plan.needs_front_graphs(), expected, "{name}");
            // Nothing of this refuses the job.
            let inputs = inputs_of(&pieces);
            let refused = format_changes_in_inputs(&plan, &inputs, &plan_sources(&sources));
            assert!(!refused, "{name}");
        }
    }
}

#[test]
fn a_source_gets_the_option_for_wrong_calculated_times_with_and_without_a_graph_in_front() {
    let pieces = [seconds_piece(0, 60, 65), seconds_piece(1, 60, 65)];
    let (fits, misfits) = ((40, 77, STEREO, 100), (40, 77, STEREO, 50));
    let (in_front, slow) = ((40, 60, STEREO, 100), (60, 77, STEREO, 50));
    let mono = (60, 77, MONO, 100);
    for (parts, calculated, front, option) in [
        (vec![fits], true, false, false),
        (vec![misfits], false, false, false),
        // A piece far behind the change: its read holds only the other rate.
        (vec![misfits], true, false, true),
        (vec![in_front, slow], true, true, true),
        (vec![in_front, mono], true, true, false),
    ] {
        let sources = [
            (probe_of(STEREO), read_of(&parts, &[65], calculated)),
            (probe_of(STEREO), read_of(&[fits], &[65], false)),
        ];
        let plan = plan_of(BOTH, &sources, &pieces, &sample_preset());
        let audio = audio_of(&plan, 0);
        assert_eq!(audio.front.is_some(), front, "{parts:?}");
        assert_eq!(audio.drops_calculated_times, option, "{parts:?}");
        assert_eq!(plan.needs_front_graphs(), front || option, "{parts:?}");
        // The other source gets nothing.
        let audio = audio_of(&plan, 1);
        assert_eq!(audio.front, None);
        assert!(!audio.drops_calculated_times);
    }
}

#[test]
fn the_graph_in_front_takes_the_sample_formats_only_at_another_rate() {
    let part = |start, end, name| (start, end, (name, "stereo", 2), 100);
    let formats = |parts: &[Part], rate: AudioSampleRateSetting| {
        let preset = Preset {
            audio_sample_rate: rate,
            ..sample_preset()
        };
        let sources = [(probe_of(STEREO), read_of(parts, &[100], false))];
        let plan = plan_of(BOTH, &sources, &[seconds_piece(0, 0, 100)], &preset);
        audio_of(&plan, 0).front.clone().unwrap().sample_formats
    };
    let s16p = part(0, 100, Some("s16p"));
    let two = [part(0, 40, Some("s32p")), part(40, 100, Some("s16p"))];
    let three = [
        two[0],
        part(40, 60, Some("fltp")),
        part(60, 100, Some("s16p")),
    ];
    let unknown = part(0, 100, None);
    let later = [part(0, 50, None), part(50, 100, Some("s16"))];
    let same_rate = AudioSampleRateSetting::Fixed(48_000);
    // The audio ends at the Out point, so each of these sources has a graph in front.
    for (parts, expected) in [
        (&[s16p][..], &["s16p"][..]),
        (&two, &["s32p", "s16p"]),
        (&three, &["s32p", "fltp", "s16p"]),
        (&[unknown], &["fltp"]),
        (&later, &["s16"]),
    ] {
        let other_rate = AudioSampleRateSetting::Fixed(44_100);
        assert_eq!(formats(parts, other_rate), expected);
        assert_eq!(formats(parts, same_rate), ["fltp"]);
        assert_eq!(formats(parts, AudioSampleRateSetting::Source), ["fltp"]);
    }
    // With two sources, the chains of the one with the lower rate end at the higher one.
    let sources = [
        (probe_of(STEREO), read_of(&[s16p], &[100], false)),
        (
            source_with(96_000, 2, Some("stereo")),
            AudioFrames::default(),
        ),
    ];
    let pieces = [seconds_piece(0, 0, 100), seconds_piece(1, 0, 5)];
    let preset = Preset {
        audio_sample_rate: AudioSampleRateSetting::Source,
        ..sample_preset()
    };
    let plan = plan_of(BOTH, &sources, &pieces, &preset);
    let front = audio_of(&plan, 0).front.as_ref().unwrap();
    assert_eq!(front.sample_formats, ["s16p"]);
}

/// The layout of the graph in front of the first source, and the one at the end of each chain.
fn layouts(plan: &ExportPlan) -> (Option<&str>, Option<&str>) {
    let front = audio_of(plan, 0).front.as_ref().unwrap();
    let audio = plan.audio.as_ref().unwrap();
    (front.layout.as_deref(), audio.output_layout.as_deref())
}

/// A source with `parts` up to the Out point of a piece of 5 s, so with an open end. Its probe
/// reports `probed`.
fn source_in(probed: Format, parts: &[Part]) -> (MediaProbe, AudioFrames) {
    (probe_of(probed), read_of(parts, &[5], false))
}

/// [`source_in`] with one format, which is the one of the probe.
fn whole(format: Format) -> (MediaProbe, AudioFrames) {
    source_in(format, &[(0, 5, format, 100)])
}

#[test]
fn the_graph_in_front_has_the_layout_of_the_end_of_the_chains_or_the_one_of_the_source() {
    use AudioChannels::{Mono, Source, Stereo};
    let unnamed = |channels| {
        let mut source = whole(STEREO);
        let audio = source.0.audio.as_mut().unwrap();
        audio.channel_layout = None;
        audio.channels = channels;
        source
    };
    let stereo_then_mono = source_in(STEREO, &[(0, 3, STEREO, 100), (3, 5, MONO, 100)]);
    let pieces = [seconds_piece(0, 0, 5), seconds_piece(1, 0, 5)];
    let surround = Some("5.1(side)");
    for (channels, sources, front, chain) in [
        (Mono, vec![whole(SURROUND)], Some("mono"), Some("mono")),
        (
            Stereo,
            vec![whole(SURROUND)],
            Some("stereo"),
            Some("stereo"),
        ),
        (Source, vec![whole(SURROUND)], surround, None),
        (Source, vec![whole(MONO)], Some("mono"), None),
        // FFmpeg could not convert each layout to a name such as `4c`.
        (Source, vec![whole(FOUR)], None, None),
        (Stereo, vec![whole(FOUR)], Some("stereo"), Some("stereo")),
        (Source, vec![unnamed(Some(2))], None, None),
        (Source, vec![unnamed(None)], None, None),
        // The chains name a layout.
        (
            Source,
            vec![whole(STEREO), whole(SURROUND)],
            surround,
            surround,
        ),
        (
            Source,
            vec![whole(STEREO), whole(FOUR)],
            Some("4c"),
            Some("4c"),
        ),
        (
            Source,
            vec![stereo_then_mono],
            Some("stereo"),
            Some("stereo"),
        ),
        // The silence of the second source has the layout of the first one.
        (
            Source,
            vec![whole(SURROUND), without_audio()],
            surround,
            None,
        ),
    ] {
        for streams in [BOTH, AUDIO] {
            let pieces = &pieces[..sources.len()];
            let plan = plan_of(streams, &sources, pieces, &preset(channels));
            assert_eq!(
                layouts(&plan),
                (front, chain),
                "{channels:?} {front:?} {chain:?}"
            );
        }
    }
}

// -- the encoder that takes two channels
// ---------------------------------------------------------------------------------

/// The preset with the layout of the source and `encoder`.
fn preset_with(encoder: &str) -> Preset {
    Preset {
        audio_encoder: encoder.to_owned(),
        ..preset(AudioChannels::Source)
    }
}

#[test]
fn an_export_without_video_mixes_wide_audio_for_libmp3lame_in_front() {
    let mut ac3 = whole(SURROUND);
    ac3.0.audio.as_mut().unwrap().codec = Some("ac3".to_owned());
    let empty = |format| {
        let mut probe = probe_of(format);
        probe.audio.as_mut().unwrap().holds_no_packets = true;
        (probe, AudioFrames::default())
    };
    let pieces = [seconds_piece(0, 0, 5), seconds_piece(1, 0, 5)];
    let (stereo, mono) = ((Some("stereo"), None), (Some("mono"), None));
    let surround = (Some("5.1(side)"), None);
    let named = (Some("5.1(side)"), Some("5.1(side)"));
    for (name, sources, mp3, others) in [
        ("5.1", vec![whole(SURROUND)], stereo, surround),
        ("5.1 twice", vec![ac3, whole(SURROUND)], stereo, surround),
        ("four channels", vec![whole(FOUR)], stereo, (None, None)),
        ("mono", vec![whole(MONO)], mono, mono),
        ("stereo", vec![whole(STEREO)], stereo, stereo),
        // The chains name 5.1, so FFmpeg mixes behind `concat`.
        (
            "5.1 and stereo",
            vec![whole(SURROUND), whole(STEREO)],
            named,
            named,
        ),
        // The second piece generates silence.
        (
            "5.1 and no audio",
            vec![whole(SURROUND), without_audio()],
            surround,
            surround,
        ),
        (
            "5.1 and no packets in 5.1",
            vec![whole(SURROUND), empty(SURROUND)],
            surround,
            surround,
        ),
        (
            "5.1 and no packets in stereo",
            vec![whole(SURROUND), empty(STEREO)],
            named,
            named,
        ),
    ] {
        let pieces = &pieces[..sources.len()];
        for rate in [48_000, 44_100] {
            let plan = |streams, encoder| {
                let preset = Preset {
                    audio_sample_rate: AudioSampleRateSetting::Fixed(rate),
                    ..preset_with(encoder)
                };
                plan_of(streams, &sources, pieces, &preset)
            };
            assert_eq!(layouts(&plan(AUDIO, "libmp3lame")), mp3, "{name} {rate}");
            for (streams, encoder) in [(BOTH, "libmp3lame"), (AUDIO, "aac"), (AUDIO, "flac")] {
                let plan = plan(streams, encoder);
                assert_eq!(layouts(&plan), others, "{name} {rate} {encoder}");
            }
        }
    }
}

#[test]
fn an_export_without_video_names_stereo_for_libmp3lame_when_a_marked_part_has_another_layout() {
    let both_layouts = source_in(STEREO, &[(0, 3, STEREO, 100), (3, 5, SURROUND, 100)]);
    let other = source_in(STEREO, &[(0, 5, SURROUND, 100)]);
    let up_to_stereo = source_in(STEREO, &[(0, 3, MONO, 100), (3, 5, STEREO, 100)]);
    let pieces = [seconds_piece(0, 0, 5), seconds_piece(1, 0, 5)];
    // The layout at the end of each chain, and the count of channels.
    let stereo = (Some("stereo"), Some(2));
    let surround = (None, Some(6));
    for (name, sources, mp3, others) in [
        (
            "both layouts",
            vec![both_layouts.clone()],
            stereo,
            (Some("5.1(side)"), Some(6)),
        ),
        (
            "another layout than the probe",
            vec![other.clone()],
            stereo,
            surround,
        ),
        (
            "the same in front of a source in 5.1",
            vec![other.clone(), whole(SURROUND)],
            stereo,
            surround,
        ),
        (
            "the same behind it",
            vec![whole(SURROUND), other],
            stereo,
            surround,
        ),
        // The chains end in at most two channels, so the general rule holds.
        ("mono and stereo", vec![up_to_stereo], stereo, stereo),
        (
            "mono",
            vec![source_in(STEREO, &[(0, 5, MONO, 100)])],
            (None, Some(1)),
            (None, Some(1)),
        ),
        (
            "stereo",
            vec![source_in(SURROUND, &[(0, 5, STEREO, 100)])],
            (None, Some(2)),
            (None, Some(2)),
        ),
    ] {
        let of = |streams, encoder: &str| {
            let pieces = &pieces[..sources.len()];
            let plan = plan_of(streams, &sources, pieces, &preset_with(encoder));
            let audio = plan.audio.unwrap();
            // The silence of a piece without audio gets the layout of the chains.
            if let Some(layout) = &audio.output_layout {
                assert_eq!(&audio.absent_layout, layout, "{name}");
            }
            (audio.output_layout, audio.channel_count)
        };
        let named =
            |(layout, count): (Option<&str>, Option<u32>)| (layout.map(str::to_owned), count);
        assert_eq!(of(AUDIO, "libmp3lame"), named(mp3), "{name}");
        assert_eq!(of(BOTH, "libmp3lame"), named(others), "{name}");
        assert_eq!(of(AUDIO, "aac"), named(others), "{name}");
    }
    // The preset names mono, so the encoder changes nothing.
    let mono = Preset {
        audio_channels: AudioChannels::Mono,
        ..preset_with("libmp3lame")
    };
    let plan = plan_of(AUDIO, &[both_layouts], &pieces[..1], &mono);
    assert_eq!(layouts(&plan), (Some("mono"), Some("mono")));
}

#[test]
fn a_plan_without_the_graphs_and_the_option_names_stereo_for_libmp3lame_too() {
    // The change to 5.1 is far in front of the only piece, so the list holds one layout.
    let frames = read_of(&[(40, 78, SURROUND, 100)], &[65], false);
    let sources = [(probe_of(STEREO), frames)];
    let pieces = [seconds_piece(0, 60, 65)];
    let graph = |encoder| {
        let plan = plan_of(AUDIO, &sources, &pieces, &preset_with(encoder));
        assert!(!plan.needs_front_graphs(), "{encoder}");
        encoder_graph(&plan, &inputs_of(&pieces))
    };
    let (mp3, aac) = (graph("libmp3lame"), graph("aac"));
    assert!(mp3.contains(":cl=stereo["), "{mp3}");
    assert_eq!(mp3.replace(":cl=stereo[", "["), aac);
}

// -- a job without the graphs
// ---------------------------------------------------------------------------------

/// The count of the channels of the audio of `plan`.
fn channel_count(plan: &ExportPlan) -> Option<u32> {
    plan.audio.as_ref().unwrap().channel_count
}

#[test]
fn a_plan_that_leaves_the_graphs_out_keeps_its_layouts() {
    let pieces = [seconds_piece(0, 60, 65)];
    let plan = |channels, parts: &[Part]| {
        let sources = [(probe_of(STEREO), read_of(parts, &[65], false))];
        plan_of(BOTH, &sources, &pieces, &preset(channels))
    };
    // The marked part is in the mono audio behind a change, and the input starts in front of it.
    // The graph in front names mono, so the count is known. Without it, the output keeps the layout
    // of the first frame of the input.
    let in_front = [(40, 56, STEREO, 100), (56, 78, MONO, 100)];
    let mut left_out = plan(AudioChannels::Source, &in_front);
    assert_eq!(layouts(&left_out), (Some("mono"), None));
    assert_eq!(channel_count(&left_out), Some(1));
    let mut expected = left_out.clone();
    expected.sources[0].audio.as_mut().unwrap().front = None;
    expected.audio.as_mut().unwrap().channel_count = None;
    left_out.leave_out_front_graphs();
    assert_eq!(left_out, expected);
    assert!(!left_out.needs_front_graphs());
    // Each chain names mono.
    let mut named = plan(AudioChannels::Mono, &in_front);
    named.leave_out_front_graphs();
    assert_eq!(channel_count(&named), Some(1));
    // All audio up to the Out point has the layout of the source in the plan.
    let behind = [(40, 66, STEREO, 100), (66, 78, MONO, 100)];
    let mut later = plan(AudioChannels::Source, &behind);
    assert!(later.needs_front_graphs());
    later.leave_out_front_graphs();
    assert_eq!(channel_count(&later), Some(2));
}

#[test]
fn the_count_of_channels_is_not_known_when_a_graph_in_front_names_no_layout() {
    // The first frame of the input is in stereo, and the marked part has a layout without a plain
    // name.
    let changed = [(40, 56, STEREO, 100), (56, 77, FOUR, 100)];
    let sources = [(probe_of(STEREO), read_of(&changed, &[65], false))];
    let pieces = [seconds_piece(0, 60, 65)];
    let plan = plan_of(BOTH, &sources, &pieces, &preset(AudioChannels::Source));
    assert_eq!(layouts(&plan), (None, None));
    assert_eq!(channel_count(&plan), None);
}

// -- the cuts of a source with the option
// ---------------------------------------------------------------------------------

/// A source with the gaps `gaps`, in milliseconds, whose frames last `length` milliseconds in the
/// list of the formats. It has the option when that does not fit the rate, 100 ms does.
fn source_with_gaps(length: i64, gaps: &[(Option<i64>, i64)]) -> (MediaProbe, AudioFrames) {
    let ms = |ms| Rational::new(ms, 1_000).unwrap();
    let gaps = gaps.iter().map(|&(from, to)| AudioGap {
        from: from.map(ms),
        to: ms(to),
    });
    let frames = AudioFrames {
        gaps: gaps.collect(),
        end: Some(seconds(300)),
        ..read_of(&[(0, 300, STEREO, length)], &[], true)
    };
    (probe_of(STEREO), frames)
}

/// The cuts of the piece from 0 to 200 s of each source, in ticks.
fn cuts(plan: &ExportPlan) -> Vec<Vec<(i64, i64)>> {
    let of = |cuts: &[AudioCut]| cuts.iter().map(|cut| (cut.start, cut.end)).collect();
    let segments = plan.segments.iter();
    segments.map(|segment| of(&segment.audio_cuts)).collect()
}

#[test]
fn a_cut_starts_1_s_behind_the_audio_when_the_inputs_drop_the_calculated_times() {
    let plan = |sources: &[(MediaProbe, AudioFrames)]| {
        let pieces: Vec<SegmentBoundary> = (0..sources.len())
            .map(|source| seconds_piece(source, 0, 200))
            .collect();
        plan_of(BOTH, sources, &pieces, &sample_preset())
    };
    // A gap of 70 s from 100 s on. The cut leaves 1 s in front of it in place of 0.25 s, and 0.25 s
    // behind it, as each other cut.
    let long = [(Some(100_000), 170_000)];
    let moved = (101_000 * 48, 169_750 * 48);
    let as_before = (100_250 * 48, 169_750 * 48);
    let with_option = plan(&[source_with_gaps(50, &long)]);
    assert_eq!(cuts(&with_option), [[moved]]);
    assert_eq!(cuts(&plan(&[source_with_gaps(100, &long)])), [[as_before]]);
    // Each source has the cuts of its own rule.
    let two = [source_with_gaps(100, &long), source_with_gaps(50, &long)];
    assert_eq!(cuts(&plan(&two)), [[as_before], [moved]]);
    // A job without the option keeps the cut that the option moved.
    let mut left_out = with_option;
    left_out.leave_out_front_graphs();
    assert!(!left_out.needs_front_graphs());
    assert_eq!(cuts(&left_out), [[moved]]);
    // A gap at the In point: 1 s behind that point.
    let leading = |length, to| cuts(&plan(&[source_with_gaps(length, &[(None, to)])]));
    assert_eq!(leading(50, 5_000), [[(48_000, 4_750 * 48)]]);
    assert_eq!(leading(100, 5_000), [[(12_000, 4_750 * 48)]]);
    // In a gap of 1.25 s, the cut would have no length. With 1 ms more, it has one.
    assert_eq!(leading(50, 1_250), [[]; 1]);
    assert_eq!(leading(50, 1_251), [[(48_000, 48_048)]]);
    assert_eq!(leading(100, 1_250), [[(12_000, 48_000)]]);
}

// -- the text
// ---------------------------------------------------------------------------------

#[test]
fn the_graph_in_front_has_the_text_of_the_record() {
    let front = |formats: &[&str], layout: Option<&str>| FrontGraph {
        sample_formats: formats.iter().map(|&name| name.to_owned()).collect(),
        layout: layout.map(str::to_owned),
        count_known_without: true,
    };
    let one = front(&["fltp"], Some("stereo"));
    assert_eq!(
        front_graph(&one, 0, 1, 48_000, 4_800_000, 0),
        "[0:1]aformat=f=fltp:r=48000:cl=stereo,asettb=1/48000,apad=pad_len=2:packet_size=1,\
         asetpts='if(eq(S,1)*(isnan(PTS)+eq(PTS,PREV_INPTS+1)),4800000,PTS)',\
         aselect='1-eq(samples_n,1)*lt(pts,4800000)'[n0]"
    );
    // Two formats, no layout, and an In and an Out point in front of 0.
    let two = front(&["s16p", "s32p"], None);
    assert_eq!(
        front_graph(&two, 12, 3, 44_100, -7, 100),
        "[12:3]aformat=f=s16p|s32p:r=44100,aformat=f=flt,asettb=1/44100,\
         apad=pad_len=2:packet_size=1,\
         asetpts='if(eq(S,1)*(isnan(PTS)+eq(PTS,PREV_INPTS+1)),93,PTS+100)',\
         aselect='1-eq(samples_n,1)*lt(pts,93)'[n12]"
    );
}

/// Three sources: the first one and the last one have graphs in front, and the second one has none.
/// With `silent`, the second one has no audio.
fn three_sources(silent: bool) -> [(MediaProbe, AudioFrames); 3] {
    let changed = read(&[(0, 50, STEREO, 100), (50, 200, MONO, 100)]);
    let between = if silent {
        without_audio()
    } else {
        (probe_of(STEREO), read(&[(0, 200, STEREO, 100)]))
    };
    [
        (probe_of(STEREO), changed.clone()),
        between,
        (probe_of(STEREO), changed),
    ]
}

/// The label of each graph in front, and its time `<last>` in seconds.
fn fronts_of(plan: &ExportPlan, inputs: &InputAssignment) -> Vec<(String, i64)> {
    let graphs = front_graphs(plan, inputs).into_iter();
    graphs
        .map(|(name, graph)| {
            assert!(graph.ends_with(&format!("[{name}]")), "{graph}");
            assert!(graph.starts_with(&format!("[{}:1]", &name[1..])), "{graph}");
            let last = graph.split("lt(pts,").nth(1).unwrap();
            let last: i64 = last[..last.find(')').unwrap()].parse().unwrap();
            assert_eq!(last % 48_000, 0);
            (name, last / 48_000)
        })
        .collect()
}

#[test]
fn each_input_of_a_source_with_graphs_has_one_that_ends_at_its_last_out_point() {
    let pieces = [
        seconds_piece(2, 20, 30),
        seconds_piece(1, 0, 5),
        seconds_piece(0, 40, 60),
        seconds_piece(2, 100, 110),
        seconds_piece(2, 0, 10),
    ];
    let named = |fronts: &[(&str, i64)]| -> Vec<(String, i64)> {
        let fronts = fronts.iter();
        fronts
            .map(|&(name, last)| (name.to_owned(), last))
            .collect()
    };
    for streams in [BOTH, AUDIO] {
        let plan = plan_of(streams, &three_sources(false), &pieces, &sample_preset());
        assert_eq!(
            fronts_of(&plan, &inputs_of(&pieces)),
            named(&[("n0", 30), ("n2", 60), ("n3", 110), ("n4", 10)])
        );
        // One input for each source: the largest Out point counts, and not the one of the last
        // piece.
        assert_eq!(
            fronts_of(&plan, &one_input_for_each_source(&pieces)),
            named(&[("n0", 110), ("n2", 60)])
        );
        // The process that filters the audio does not open the source without audio, so the
        // inputs behind it have lower numbers.
        let plan = plan_of(streams, &three_sources(true), &pieces, &sample_preset());
        assert_eq!(
            fronts_of(&plan, &inputs_of(&pieces)),
            named(&[("n0", 30), ("n1", 60), ("n2", 110), ("n3", 10)])
        );
    }
}

// -- the main graph and the commands
// ---------------------------------------------------------------------------------

#[test]
fn the_main_graph_reads_the_graphs_in_front_and_changes_nowhere_else() {
    let pieces = [
        seconds_piece(0, 20, 30),
        seconds_piece(1, 0, 5),
        seconds_piece(2, 40, 60),
        seconds_piece(2, 100, 110),
        seconds_piece(1, 10, 15),
    ];
    for streams in [BOTH, AUDIO] {
        let plan = plan_of(streams, &three_sources(false), &pieces, &sample_preset());
        let mut without = plan.clone();
        without.leave_out_front_graphs();
        for inputs in [inputs_of(&pieces), one_input_for_each_source(&pieces)] {
            let graph = |plan: &ExportPlan| match streams {
                BOTH => build_audio_graph(plan, &inputs),
                _ => encoder_graph(plan, &inputs),
            };
            let mut expected = graph(&without);
            let fronts = front_graphs(&plan, &inputs);
            assert!(!fronts.is_empty());
            for (name, _) in &fronts {
                let link = format!("[{}:1]aformat=r=48000,", &name[1..]);
                assert_eq!(expected.matches(&link).count(), 1, "{link} {expected}");
                expected = expected.replace(&link, &format!("[{name}]"));
            }
            assert_eq!(graph(&plan), expected);
            // The input of the second source keeps its link.
            assert!(expected.contains("[1:1]aformat=r=48000,"), "{expected}");
            assert!(front_graphs(&without, &inputs).is_empty());
            // The encoder of an export with video reads no audio of a source.
            if streams == BOTH {
                assert_eq!(
                    build_video_graph(&plan, &inputs),
                    build_video_graph(&without, &inputs)
                );
            }
        }
    }
}

#[test]
fn the_two_graphs_move_the_audio_of_an_input_that_starts_in_front_of_zero() {
    let second = 48_000;
    let [one_source, _, another] = three_sources(false);
    let sources = [one_source, another];
    // The pieces, whether each source has one input, and for each input the link of its stream, the
    // distance, and `<last>` with the distance, in seconds.
    type Moved = (&'static str, i64, i64);
    let one = [seconds_piece(0, -9, -3)];
    // The first piece of the export is not the earliest one of the source.
    let two = [seconds_piece(0, 4, 7), seconds_piece(0, -9, -3)];
    let two_sources = [
        seconds_piece(0, -9, 1),
        seconds_piece(1, 4, 7),
        seconds_piece(0, -20, -12),
    ];
    let at_zero = [seconds_piece(0, 0, 5)];
    let cases: [(&[SegmentBoundary], bool, &[Moved]); 6] = [
        (&one, false, &[("[0:1]", 9, 6)]),
        (&two, false, &[("[0:1]", 0, 7), ("[1:1]", 9, 6)]),
        (&two, true, &[("[0:1]", 9, 16)]),
        (
            &two_sources,
            false,
            &[("[0:1]", 9, 10), ("[1:1]", 0, 7), ("[2:1]", 20, 8)],
        ),
        (&two_sources, true, &[("[0:1]", 20, 21), ("[1:1]", 0, 7)]),
        (&at_zero, false, &[("[0:1]", 0, 5)]),
    ];
    for (pieces, shared, moved) in cases {
        let inputs = if shared {
            one_input_for_each_source(pieces)
        } else {
            inputs_of(pieces)
        };
        let count = pieces.iter().map(|piece| piece.source).max().unwrap() + 1;
        for streams in [BOTH, AUDIO] {
            let plan = plan_of(streams, &sources[..count], pieces, &sample_preset());
            let mut without = plan.clone();
            without.leave_out_front_graphs();
            let graph = |plan: &ExportPlan| match streams {
                BOTH => build_audio_graph(plan, &inputs),
                _ => encoder_graph(plan, &inputs),
            };
            let mut expected = graph(&without);
            let fronts = front_graphs(&plan, &inputs);
            assert_eq!(fronts.len(), moved.len(), "{pieces:?}");
            for ((name, front), &(link, shift, last)) in fronts.iter().zip(moved) {
                let last = last * second;
                let (up, down) = match shift * second {
                    0 => (String::new(), String::new()),
                    shift => (format!("+{shift}"), format!("asetpts=PTS-{shift},")),
                };
                let end = format!(",{last},PTS{up})',aselect='1-eq(samples_n,1)*lt(pts,{last})'");
                assert!(front.starts_with(link), "{front}");
                assert!(front.ends_with(&format!("{end}[{name}]")), "{front}");
                // Directly behind the link, in front of `atrim` or `asplit`.
                let link = format!("{link}aformat=r=48000,");
                assert_eq!(expected.matches(&link).count(), 1, "{expected}");
                expected = expected.replace(&link, &format!("[{name}]{down}"));
            }
            assert_eq!(graph(&plan), expected);
        }
    }
}

/// `-/filter_complex` with the graph file `name`.
fn slash(name: &'static str) -> GraphFile<'static> {
    GraphFile {
        option: GraphFileOption::Slash,
        name,
    }
}

/// The arguments of `command` behind `-copyts` and in front of the first `-map`.
fn input_part(command: &[String]) -> Vec<&str> {
    let from = command.iter().position(|text| text == "-copyts").unwrap() + 1;
    let to = command.iter().position(|text| text == "-map").unwrap();
    command[from..to].iter().map(String::as_str).collect()
}

/// `plan` with the option against calculated times on the source `source`, whose audio stream gets
/// the index 2.
fn with_option(mut plan: ExportPlan, source: usize) -> ExportPlan {
    let audio = plan.sources[source].audio.as_mut().unwrap();
    audio.stream_index = 2;
    audio.drops_calculated_times = true;
    plan
}

#[test]
fn a_command_names_the_option_in_front_of_its_input_and_the_graphs_behind_all_inputs() {
    let pieces = [
        seconds_piece(2, 20, 30),
        seconds_piece(1, 0, 5),
        seconds_piece(0, 40, 60),
    ];
    let inputs = inputs_of(&pieces);
    let plan = plan_of(BOTH, &three_sources(false), &pieces, &sample_preset());
    let plan = with_option(plan, 2);
    let path = |source: usize| plan.sources[source].path.to_str().unwrap();
    let expected = |graph| {
        [
            "-ss",
            "15",
            "-bsf:2",
            "setts=ts='if(lt(POS,0),NOPTS,TS)'",
            "-i",
            path(2),
            "-i",
            path(1),
            "-ss",
            "35",
            "-i",
            path(0),
            "-/lavfi",
            "n0",
            "-/lavfi",
            "n2",
            "-/filter_complex",
            graph,
        ]
    };
    let audio = build_audio_arguments(&plan, &inputs, slash(AUDIO_GRAPH_FILE));
    assert_eq!(input_part(&audio), expected(AUDIO_GRAPH_FILE));
    // The encoder of the same export has the command of a plan without all of this.
    let mut without = plan.clone();
    without.leave_out_front_graphs();
    let encoder = |plan: &ExportPlan| {
        let output = Path::new("/export/out.mp4");
        build_arguments(plan, &inputs, slash(ENCODER_GRAPH_FILE), output)
    };
    assert_eq!(encoder(&plan), encoder(&without));

    // The one process of an export without video, and the measurement of its audio.
    let mut without_video = plan.clone();
    without_video.video = None;
    let export = encoder(&without_video);
    assert_eq!(input_part(&export), expected(ENCODER_GRAPH_FILE));
    let measurement = slash(AUDIO_GRAPH_FILE);
    let measurement = build_measurement_arguments(&without_video, &inputs, measurement);
    assert_eq!(input_part(&measurement), expected(AUDIO_GRAPH_FILE));
}

#[test]
fn an_flv_input_has_the_option_and_the_graph_in_front_in_the_same_places() {
    let pieces = [seconds_piece(0, 40, 60)];
    let changed = read(&[(0, 50, STEREO, 100), (50, 200, MONO, 100)]);
    let sources = [(probe_of(STEREO), changed)];
    let mut plan = with_option(plan_of(BOTH, &sources, &pieces, &sample_preset()), 0);
    plan.sources[0].flv_input = Some(FlvInput::with_one_head(0, 10_000, &[500]));
    let audio = build_audio_arguments(&plan, &inputs_of(&pieces), slash(AUDIO_GRAPH_FILE));
    let part = input_part(&audio);
    assert_eq!(part[..3], ["-bsf:2", DROP_CALCULATED_TIMES, "-i"]);
    assert!(part[3].contains("h0.flv|"), "{part:?}");
    assert_eq!(
        part[4..],
        ["-/lavfi", "n0", "-/filter_complex", AUDIO_GRAPH_FILE]
    );
}

// -- the refusal
// ---------------------------------------------------------------------------------

/// Whether the job of `pieces` needs the graphs in front, with `inputs` and after `change`. The
/// first source changes its layout at `at` seconds, and the second one has one format. The
/// containers of both start at `container` seconds.
fn refuses(
    (at, container): (i64, i64),
    pieces: &[SegmentBoundary],
    inputs: &InputAssignment,
    change: impl Fn(&mut ExportPlan),
) -> bool {
    let probe = MediaProbe {
        format_start_time: Some(seconds(container)),
        ..probe_of(STEREO)
    };
    let changed = read(&[(container, at, STEREO, 100), (at, 400, MONO, 100)]);
    let one_format = read(&[(container, 400, STEREO, 100)]);
    let sources = [(probe.clone(), changed), (probe, one_format)];
    let count = pieces.iter().map(|piece| piece.source).max().unwrap() + 1;
    let mut plan = plan_of(BOTH, &sources[..count], pieces, &sample_preset());
    change(&mut plan);
    format_changes_in_inputs(&plan, inputs, &plan_sources(&sources[..count]))
}

/// The places of a change, in whole seconds from 80 on, that refuse the job of `pieces`.
fn refused_places(pieces: &[SegmentBoundary], inputs: &InputAssignment) -> Vec<i64> {
    let places = 80..215;
    places
        .filter(|&at| refuses((at, 0), pieces, inputs, |_| ()))
        .collect()
}

#[test]
fn a_change_counts_from_the_start_of_the_input_to_its_last_out_point() {
    let first = seconds_piece(0, 100, 110);
    let second = seconds_piece(0, 200, 210);
    let of_the_other = seconds_piece(1, 100, 110);
    let places = |pieces: &[SegmentBoundary]| refused_places(pieces, &inputs_of(pieces));
    // Each part has its first and its last second.
    let of = |parts: &[(i64, i64)]| -> Vec<i64> {
        let parts = parts.iter();
        parts.flat_map(|&(first, last)| first..=last).collect()
    };
    // The input of the first piece of the job counts from the In point of the piece on. Each other
    // input counts from 12 s in front of its seek point, which is 5 s in front of its piece. FFmpeg
    // also reads a change at the Out point, because the frame in front of it starts 0.1 s earlier.
    assert_eq!(places(&[first]), of(&[(101, 110)]));
    assert_eq!(places(&[first, second]), of(&[(101, 110), (184, 210)]));
    assert_eq!(places(&[second, first]), of(&[(84, 110), (201, 210)]));
    // The first piece of the job is of another source.
    assert_eq!(places(&[of_the_other, first]), of(&[(84, 110)]));
    // One input for two pieces: the audio between them counts, and so does the lead-in of the
    // second one.
    let near = [first, seconds_piece(0, 120, 130)];
    let shared = one_input_for_each_source(&near);
    assert_eq!(refused_places(&near, &shared), of(&[(101, 130)]));
    let behind_another = [of_the_other, first, near[1]];
    let shared = one_input_for_each_source(&behind_another);
    assert_eq!(refused_places(&behind_another, &shared), of(&[(84, 130)]));
}

#[test]
fn an_input_starts_near_its_seek_point_at_its_slice_or_at_the_start_of_the_file() {
    let in_front = seconds_piece(1, 100, 105);
    let pieces = [in_front, seconds_piece(0, 100, 110)];
    let refuses_at = |at, pieces: &[SegmentBoundary], change: &dyn Fn(&mut ExportPlan)| {
        refuses(at, pieces, &inputs_of(pieces), change)
    };
    // The slice starts at a keyframe in front of the seek point of 95 s.
    let slice = |start_ms: Option<i64>| {
        move |plan: &mut ExportPlan| {
            let mut flv = FlvInput::with_one_head(0, 10_000, &[500]);
            flv.slices[0].start_ms = start_ms;
            plan.sources[0].flv_input = Some(flv);
        }
    };
    let at_the_seek = |_: &mut ExportPlan| ();
    assert!(refuses_at((92, 0), &pieces, &at_the_seek));
    assert!(!refuses_at((92, 0), &pieces, &slice(Some(91_999))));
    assert!(refuses_at((92, 0), &pieces, &slice(Some(91_998))));
    // A slice from the first frame is the start of the file.
    assert!(refuses_at((1, 0), &pieces, &slice(None)));
    // The first piece of the job counts from its In point on, whatever its slice is.
    assert!(!refuses_at((92, 0), &pieces[1..], &slice(None)));
    // An input without a seek starts at the start of the file.
    let near_the_start = [in_front, seconds_piece(0, 4, 10)];
    assert!(refuses_at((1, 0), &near_the_start, &at_the_seek));
    assert!(!refuses_at((1, 0), &near_the_start[1..], &at_the_seek));
    // The seek counts from the start of the container, and the times of the list do not.
    assert!(!refuses_at((83, 50), &pieces, &at_the_seek));
    assert!(refuses_at((84, 50), &pieces, &at_the_seek));
}

#[test]
fn the_limit_in_front_of_a_seek_point_counts_from_the_estimated_end_of_the_old_audio() {
    // A Matroska file with FLAC of 46200 Hz, whose times are whole milliseconds. The mono audio
    // really ends at 6.386 s. But 44100 Hz is the lowest rate that the list finds possible. So the
    // last-but-one mono frame, which starts at 5.851 s, has the estimated end 6.407938 s.
    let mut fold = FormatFold::new(46_200, seconds(1_000), &[]).unwrap();
    let mut position = 0;
    for (count, samples, layout, channels) in [
        (12, 24_576, "mono", 1),
        (1, 100, "mono", 1),
        (51, 24_576, "stereo", 2),
    ] {
        for _ in 0..count {
            let milliseconds = (position * 1_000 + 23_100) / 46_200;
            let frame = FormatFrame {
                start: Rational::new(milliseconds, 1_000).unwrap(),
                time: FrameTime::Own,
                samples,
                sample_format: Some("s16"),
                channels: Some(channels),
                layout: Some(layout),
            };
            fold.add(&frame).unwrap();
            position += i64::from(samples);
        }
    }
    let frames = AudioFrames {
        formats: vec![fold.finish().unwrap()],
        ..AudioFrames::default()
    };
    let mut probe = source_with(46_200, 1, Some("mono"));
    probe.audio.as_mut().unwrap().time_base = Rational::new(1, 1_000);
    let sources = [(probe, frames)];
    // The second input seeks to 5 s in front of its piece, and changes count from 12 s in front of
    // that point on. With the seek point 18.4 s, the real end lies in front of this limit, and the
    // estimated end lies behind it. The change counts, and that is on purpose: the estimate is on
    // the safe side, and the 12 s are a limit that we chose.
    for (in_tick, expected) in [
        (2_106_000, true),  // seek 18.4 s, limit 6.4 s
        (2_106_713, true),  // limit at the sample 296046
        (2_106_714, false), // limit at the sample 296047, the one of the estimated end
    ] {
        let second = SegmentBoundary {
            source: 0,
            in_pts: Pts::new(in_tick),
            out_pts: Pts::new(in_tick + 4 * 90_000),
        };
        let pieces = [seconds_piece(0, 0, 4), second];
        let plan = plan_of(AUDIO, &sources, &pieces, &sample_preset());
        let found = format_changes_in_inputs(&plan, &inputs_of(&pieces), &plan_sources(&sources));
        assert_eq!(found, expected, "In {in_tick}");
    }
}

/// The list of one frame in stereo and the next one in mono, which starts where the first one ends.
/// The first one starts at `start` microseconds and has `samples` samples of `rate`. The start of
/// the next one is in whole microseconds too.
fn two_frames(rate: u32, start: i64, samples: u32) -> AudioFrames {
    let mut fold = FormatFold::new(rate, seconds(1_000), &[]).unwrap();
    let next = start + i64::from(samples) * 1_000_000 / i64::from(rate);
    for (at, layout, channels) in [(start, "stereo", 2), (next, "mono", 1)] {
        let frame = FormatFrame {
            start: Rational::new(at, 1_000_000).unwrap(),
            time: FrameTime::Own,
            samples,
            sample_format: Some("fltp"),
            channels: Some(channels),
            layout: Some(layout),
        };
        fold.add(&frame).unwrap();
    }
    AudioFrames {
        formats: vec![fold.finish().unwrap()],
        ..AudioFrames::default()
    }
}

#[test]
fn old_audio_that_ends_at_the_start_of_a_slice_refuses_nothing() {
    // The slice starts at 92 s, and so does the audio in mono. The times of the file are whole
    // milliseconds, so the last frame in stereo seems to end 0.3 ms behind that.
    let mut changed = two_frames(48_000, 91_979_000, 1_024);
    let one_format = read(&[(0, 200, STEREO, 100)]);
    let pieces = [seconds_piece(1, 10, 15), seconds_piece(0, 98, 105)];
    let refuses = |changed: &AudioFrames, start_ms| {
        let changed = (probe_of(STEREO), changed.clone());
        let sources = [changed, (probe_of(STEREO), one_format.clone())];
        let mut plan = plan_of(AUDIO, &sources, &pieces, &sample_preset());
        let mut flv = FlvInput::with_one_head(0, 10_000, &[500]);
        flv.slices[0].start_ms = Some(start_ms);
        plan.sources[0].flv_input = Some(flv);
        format_changes_in_inputs(&plan, &inputs_of(&pieces), &plan_sources(&sources))
    };
    assert!(!refuses(&changed, 92_000));
    // One frame of the old audio lies in the slice.
    assert!(refuses(&changed, 91_979));
    // The audio of the slice ends 1.3 ms behind its start.
    changed = two_frames(48_000, 91_980_000, 1_024);
    assert!(refuses(&changed, 92_000));
}

/// The time bases of an MPEG-TS, for [`needs`].
const NINETY: (i64, Option<i64>) = (90_000, Some(90_000));

/// Whether a job of one piece needs the graphs. Its audio is `frames` at `rate`. A second has
/// `pictures` units of the time base of the pictures, and `audio` units of the one of the audio.
/// The piece goes from the first of `points` to the second one, in units of the pictures.
fn needs(
    frames: &AudioFrames,
    rate: u32,
    (pictures, audio): (i64, Option<i64>),
    points: (i64, i64),
) -> bool {
    let time_base = |units| Rational::new(1, units).unwrap();
    let mut probe = probe_of(STEREO);
    probe.video_time_base = time_base(pictures);
    let stream = probe.audio.as_mut().unwrap();
    stream.sample_rate = Some(rate);
    stream.time_base = audio.map(time_base);
    let sources = [(probe, frames.clone())];
    let piece = SegmentBoundary {
        source: 0,
        in_pts: Pts::new(points.0),
        out_pts: Pts::new(points.1),
    };
    let plan = plan_of(AUDIO, &sources, &[piece], &sample_preset());
    let inputs = assign_inputs(&[piece], &[time_base(pictures)]).unwrap();
    format_changes_in_inputs(&plan, &inputs, &plan_sources(&sources))
}

#[test]
fn ffmpeg_moves_a_frame_by_a_half_of_a_unit_that_is_longer_than_a_sample() {
    for (units, rate, (num, den)) in [
        // 22.55 samples and 24.5 samples.
        (Some(1_000), 44_100, (451, 882_000)),
        (Some(1_000), 48_000, (49, 96_000)),
        (Some(90_000), 48_000, (0, 1)),
        // One unit is 1.07 samples, so this is 1.03 samples.
        (Some(90_000), 96_000, (31, 2_880_000)),
        (Some(44_100), 44_100, (0, 1)),
        (Some(48_000), 48_000, (0, 1)),
        (None, 48_000, (0, 1)),
    ] {
        let time_base = units.map(|units| Rational::new(1, units).unwrap());
        let found = frame_tolerance(time_base, rate);
        assert_eq!(found, Rational::new(num, den), "{units:?} {rate}");
    }
}

#[test]
fn a_frame_at_the_last_out_point_ends_the_read_only_when_the_times_are_as_exact_as_the_samples() {
    // The last frame in stereo starts at 109.9 s, and FFmpeg can put it 17 samples earlier. At
    // 48000 Hz, that is the sample 5275183.
    let frames = read(&[(0, 110, STEREO, 100), (110, 400, MONO, 100)]);
    // The units of the pictures and of the audio in a second, and the rate. Then the Out points,
    // and whether the job needs the graphs.
    for (units, rate, points) in [
        (
            (90_000, Some(90_000)),
            48_000,
            [(9_890_968, false), (9_890_969, false), (9_890_970, true)],
        ),
        // An FLV and a Matroska file have times of whole milliseconds. The frame can start up to
        // 0.5 ms earlier than that.
        (
            (1_000, Some(1_000)),
            48_000,
            [(109_899, false), (109_900, true), (109_901, true)],
        ),
        (
            (48_000, Some(48_000)),
            48_000,
            [(5_275_182, false), (5_275_183, false), (5_275_184, true)],
        ),
        (
            (48_000, Some(48_000)),
            48_001,
            [(5_275_182, false), (5_275_183, true), (5_275_184, true)],
        ),
        // The time base of the pictures does not count.
        (
            (12_800, Some(48_000)),
            48_000,
            [(1_406_714, false), (1_406_715, false), (1_406_716, true)],
        ),
        (
            (30, Some(48_000)),
            48_000,
            [(3_296, false), (3_297, true), (3_298, true)],
        ),
        // The frame can start 24 samples earlier than that, which are 45 units of the pictures. The
        // last point is one that runs with exact times.
        (
            (90_000, Some(1_000)),
            48_000,
            [(9_890_924, false), (9_890_925, true), (9_890_969, true)],
        ),
        (
            (1_000, None),
            48_000,
            [(109_899, false), (109_900, true), (109_901, true)],
        ),
    ] {
        for (out, expected) in points {
            let found = needs(&frames, rate, units, (100 * units.0, out));
            assert_eq!(found, expected, "{units:?} {rate} {out}");
        }
    }
    // One unit is 1.07 samples here. A frame can start 17 samples and one unit earlier, which are
    // 16.9 units. So one that starts 16 units behind the Out point can start in front of it. Only
    // at the tick 90008, the two round to one sample.
    for tick in 90_001..=90_015 {
        let start = (tick * 1_000_000 + 45_000) / 90_000;
        let frames = two_frames(96_000, start, 1_536);
        for (out, expected) in [
            (tick - 17, false),
            (tick - 16, tick != 90_008),
            (tick - 15, true),
        ] {
            let found = needs(&frames, 96_000, (90_000, Some(90_000)), (0, out));
            assert_eq!(found, expected, "{tick} {out}");
        }
    }
}

#[test]
fn a_frame_can_end_behind_the_in_point_when_the_times_are_less_exact_than_the_samples() {
    // The last frame in stereo ends at 110 s, and a gap follows it.
    let frames = read(&[(0, 110, STEREO, 100), (112, 400, MONO, 100)]);
    // As in the test above, with the In points of the first piece.
    for (units, points) in [
        (
            (90_000, Some(90_000)),
            [(9_899_999, true), (9_900_000, false)],
        ),
        ((1_000, Some(1_000)), [(110_000, true), (110_001, false)]),
        // The frame can end 24 samples later. The rule takes one sample more.
        (
            (90_000, Some(1_000)),
            [(9_900_045, true), (9_900_046, false)],
        ),
        (
            (12_800, Some(48_000)),
            [(1_407_999, true), (1_408_000, false)],
        ),
        ((30, Some(48_000)), [(3_299, true), (3_300, false)]),
        ((1_000, None), [(109_999, true), (110_000, false)]),
    ] {
        for (in_tick, expected) in points {
            let found = needs(&frames, 48_000, units, (in_tick, 120 * units.0));
            assert_eq!(found, expected, "{units:?} {in_tick}");
        }
    }
    // A frame of AC-3 in an MKV. In the list, it ends at the sample 178157, and FFmpeg can end it
    // at the sample 178179. The In points are the samples 178164 and 178208.
    let frames = two_frames(44_100, 4_005_000, 1_536);
    for (in_tick, expected) in [(4_040, true), (4_041, false)] {
        let found = needs(&frames, 44_100, (1_000, Some(1_000)), (in_tick, 9_000));
        assert_eq!(found, expected, "{in_tick}");
    }
}

#[test]
fn a_later_input_starts_at_the_sample_of_its_point() {
    // The input starts 17 s in front of its piece. At this In point, it starts at 4.8 s, which is
    // the sample 230400. One tick is 0.53 samples.
    let in_point = 21 * 90_000 + 72_000;
    // The first frame ends at 4.8 s or one sample later, but up to 0.5 us behind that in the list.
    // The next one starts there. So the job needs the graphs when the input starts in front of it.
    for (start, points) in [
        (4_778_667, [(in_point - 1, true), (in_point, false)]),
        (4_778_688, [(in_point, true), (in_point + 1, false)]),
    ] {
        let sources = [
            (probe_of(STEREO), two_frames(48_000, start, 1_024)),
            (probe_of(STEREO), read(&[(0, 200, STEREO, 100)])),
        ];
        for (in_tick, expected) in points {
            let piece = SegmentBoundary {
                in_pts: Pts::new(in_tick),
                ..seconds_piece(0, 20, 30)
            };
            let pieces = [seconds_piece(1, 10, 15), piece];
            let plan = plan_of(AUDIO, &sources, &pieces, &sample_preset());
            let inputs = inputs_of(&pieces);
            let found = format_changes_in_inputs(&plan, &inputs, &plan_sources(&sources));
            assert_eq!(found, expected, "{start} {in_tick}");
        }
    }
}

#[test]
fn the_edges_of_a_piece_count_in_samples_although_ffprobe_rounds_to_microseconds() {
    // The frame starts at the tick 430080, which is 4.7786666... s, so it ends at 4.8 s. The In
    // point 431999 is 0.53 samples in front of that, and 432001 is 0.53 samples behind it.
    for (in_tick, expected) in [
        (431_998, true),
        (431_999, true),
        (432_000, false),
        (432_001, false),
    ] {
        let frames = two_frames(48_000, 4_778_667, 1_024);
        let found = needs(&frames, 48_000, NINETY, (in_tick, 900_000));
        assert_eq!(found, expected, "{in_tick}");
    }
    // The frame starts at the tick 428160, which is 4.7573333... s and the sample 228352. FFmpeg
    // can put it 17 samples earlier, at the sample 228335. The last tick of 1/90000 s that rounds
    // to this sample is 428129.
    for (ticks, out_tick) in [(90_000, 428_129), (48_000, 228_335)] {
        for (out_tick, expected) in [
            (out_tick - 1, false),
            (out_tick, false),
            (out_tick + 1, true),
        ] {
            let frames = two_frames(48_000, 4_757_333, 1_024);
            let found = needs(&frames, 48_000, (ticks, Some(ticks)), (ticks, out_tick));
            assert_eq!(found, expected, "{ticks} {out_tick}");
        }
    }
    // At 44100 Hz, 0.105 s are 4630.5 samples. The plan and FFmpeg round this to the sample 4631,
    // and the time in front of zero to -4631. The first frame ends there, and the In point is at
    // the sample that the comment names.
    for (end, points) in [
        (
            -105_000,
            [
                (-9_453, true),  // -4632
                (-9_452, false), // -4631
                (-9_450, false), // -4631
                (-9_449, false), // -4630
            ],
        ),
        (
            105_000,
            [
                (9_448, true),  // 4630
                (9_449, true),  // 4630
                (9_450, false), // 4631
                (9_451, false), // 4631
            ],
        ),
    ] {
        for (in_tick, expected) in points {
            let frames = two_frames(44_100, end - 20_000, 882);
            let found = needs(&frames, 44_100, NINETY, (in_tick, 900_000));
            assert_eq!(found, expected, "In {in_tick}");
        }
    }
    // The first frame starts there, and FFmpeg can put it 17 samples earlier. The rule subtracts
    // them as 385 whole microseconds and then rounds to a sample as the plan. So the start is at
    // -0.105385 s or 0.104615 s, which is the sample -4647 or 4614. Exact fractions would give
    // -4647.5 and so the sample -4648. The Out point is at the sample that the comment names.
    for (start, points) in [
        (
            -105_000,
            [
                (-9_485, false), // -4648
                (-9_483, false), // -4647
                (-9_482, true),  // -4646
                (-9_480, true),  // -4645
            ],
        ),
        (
            105_000,
            [
                (9_415, false), // 4613
                (9_416, false), // 4614
                (9_417, false), // 4614
                (9_418, true),  // 4615
            ],
        ),
    ] {
        for (out_tick, expected) in points {
            let frames = two_frames(44_100, start, 882);
            let found = needs(&frames, 44_100, NINETY, (-90_000, out_tick));
            assert_eq!(found, expected, "Out {out_tick}");
        }
    }
}

#[test]
fn the_codec_decides_whether_a_change_of_the_rate_comes_one_frame_late() {
    // The rate changes behind a gap, and the segment starts in the gap.
    let frames = read(&[(0, 80, STEREO, 100), (100, 400, STEREO, 50)]);
    let pieces = [seconds_piece(0, 90, 110)];
    for (codec, expected) in [("mp2", true), ("mp3", true), ("aac", false)] {
        let mut probe = probe_of(STEREO);
        probe.audio.as_mut().unwrap().codec = Some(codec.to_owned());
        let sources = [(probe, frames.clone())];
        let plan = plan_of(BOTH, &sources, &pieces, &sample_preset());
        let inputs = inputs_of(&pieces);
        let found = format_changes_in_inputs(&plan, &inputs, &plan_sources(&sources));
        assert_eq!(found, expected, "{codec}");
    }
}

// -- the probe
// ---------------------------------------------------------------------------------

/// Run the probe against `memo`. A run gives `answer`. The result also has the count of the runs.
fn ask(
    fixture: &Fixture,
    memo: &Mutex<Vec<BinaryKey>>,
    option: GraphFileOption,
    stop: &AtomicBool,
    answer: impl FnOnce() -> io::Result<CommandOutcome>,
) -> (Result<FrontGraphSupport, GraphFileProbeError>, usize) {
    let runs = AtomicUsize::new(0);
    let run = |ffmpeg: &Path, arguments: &[String], directory: &Path, flag: &AtomicBool| {
        runs.fetch_add(1, Ordering::SeqCst);
        assert!(std::ptr::eq(flag, stop));
        assert_eq!(ffmpeg, fixture.ffmpeg);
        assert_eq!(directory, fixture.work.path());
        assert_eq!(arguments, probe_arguments());
        // The two files exist while the process runs.
        let text = |name| std::fs::read_to_string(directory.join(name)).unwrap();
        assert_eq!(text("front-probe.n0"), probe_front_graph());
        assert_eq!(text("front-probe.graph"), "[n0]atrim=end_pts=800[a]");
        answer()
    };
    let result = probe_with(&fixture.ffmpeg, option, &fixture.work, stop, memo, run);
    (result, runs.into_inner())
}

const SLASH: GraphFileOption = GraphFileOption::Slash;

fn timed_out() -> io::Result<CommandOutcome> {
    Ok(CommandOutcome {
        status: CommandStatus::TimedOut,
        stderr: Vec::new(),
        stdout: Vec::new(),
    })
}

#[test]
fn the_probe_has_each_filter_of_a_graph_in_front_and_the_option() {
    assert_eq!(
        probe_front_graph(),
        "[0:0]aformat=f=s16p|fltp:r=8000:cl=stereo,aformat=f=flt,asettb=1/8000,\
         apad=pad_len=2:packet_size=1,\
         asetpts='if(eq(S,1)*(isnan(PTS)+eq(PTS,PREV_INPTS+1)),800,PTS)',\
         aselect='1-eq(samples_n,1)*lt(pts,800)'[n0]"
    );
    assert_eq!(
        probe_arguments(),
        [
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-bsf:0",
            "setts=ts='if(lt(POS,0),NOPTS,TS)'",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=8000:cl=mono:d=0.1",
            "-/lavfi",
            "front-probe.n0",
            "-/filter_complex",
            "front-probe.graph",
            "-map",
            "[a]",
            "-f",
            "null",
            "-",
        ]
    );
}

#[test]
fn an_exit_of_zero_is_a_yes_that_the_probe_keeps_for_the_binary() {
    let fixture = Fixture::new("front-memo");
    let memo = Mutex::new(Vec::new());
    let stop = AtomicBool::new(false);
    let unknown_filter = "Unknown bitstream filter 'setts'\n";
    // The probe keeps no other answer.
    let (result, runs) = ask(&fixture, &memo, SLASH, &stop, || {
        exited(false, unknown_filter)
    });
    let no = FrontGraphSupport::Unsupported(Some(unknown_filter.to_owned()));
    assert_eq!((result, runs), (Ok(no), 1));
    assert!(memo.lock().unwrap().is_empty());
    let yes = Ok(FrontGraphSupport::Supported);
    let again = || ask(&fixture, &memo, SLASH, &stop, || exited(true, ""));
    assert_eq!(again(), (yes.clone(), 1));
    assert_eq!(again(), (yes.clone(), 0));
    // Another size is another binary.
    std::fs::write(&fixture.ffmpeg, b"another stand-in").unwrap();
    assert_eq!(again(), (yes, 1));
    assert_eq!(memo.lock().unwrap().len(), 1);
}

#[test]
fn a_build_that_needs_the_script_option_is_a_no_without_a_run() {
    let fixture = Fixture::new("front-script");
    let memo = Mutex::new(Vec::new());
    let stop = AtomicBool::new(false);
    let script = GraphFileOption::Script;
    let (result, runs) = ask(&fixture, &memo, script, &stop, || exited(true, ""));
    assert_eq!(
        (result, runs),
        (Ok(FrontGraphSupport::Unsupported(None)), 0)
    );
}

#[test]
fn a_probe_without_an_answer_gives_the_codes_of_the_option_probe() {
    let fixture = Fixture::new("front-failed");
    let memo = Mutex::new(Vec::new());
    let stop = AtomicBool::new(false);
    let (result, _) = ask(&fixture, &memo, SLASH, &stop, || {
        Err(io::Error::new(io::ErrorKind::NotFound, "no such file"))
    });
    assert_eq!(result.unwrap_err().code, ExportErrorCode::FfmpegSpawnFailed);
    let (result, _) = ask(&fixture, &memo, SLASH, &stop, timed_out);
    let error = result.unwrap_err();
    assert_eq!(error.code, ExportErrorCode::FfmpegProcessFailed);
    assert!(error.detail.unwrap().contains("timed out after 10 s"));
    // A Stop during the run, also when the run ends with a yes, and one in front of it.
    let (result, runs) = ask(&fixture, &memo, SLASH, &stop, || {
        stop.store(true, Ordering::SeqCst);
        exited(true, "")
    });
    assert_eq!(result.unwrap_err().code, ExportErrorCode::Canceled);
    assert_eq!(runs, 1);
    let (result, runs) = ask(&fixture, &memo, SLASH, &stop, timed_out);
    assert_eq!(result.unwrap_err().code, ExportErrorCode::Canceled);
    assert_eq!(runs, 0);
    assert!(memo.lock().unwrap().is_empty());
    // The work directory is gone.
    std::fs::remove_dir_all(fixture.work.path()).unwrap();
    stop.store(false, Ordering::SeqCst);
    let (result, runs) = ask(&fixture, &memo, SLASH, &stop, timed_out);
    let code = result.unwrap_err().code;
    assert_eq!(code, ExportErrorCode::WorkDirectoryUnavailable);
    assert_eq!(runs, 0);
}
