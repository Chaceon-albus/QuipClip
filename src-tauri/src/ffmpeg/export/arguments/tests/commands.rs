//! The exact commands of the encoder, of the audio process and of a frame.

use super::*;
use crate::ffmpeg::capabilities::{CodecKind, TESTED_ENCODERS};
use crate::ffmpeg::export::AudioCut;

#[test]
fn builds_the_exact_adr_014_command_for_one_segment() {
    assert_eq!(
        arguments(&fixture_plan(1), Inputs::PerPiece),
        vec![
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-progress",
            "pipe:1",
            "-nostats",
            "-y",
            "-copyts",
            "-ss",
            "6.6",
            "-i",
            "/media/source.mp4",
            "-f",
            "wav",
            "-i",
            "pipe:0",
            "-/filter_complex",
            "encoder.graph",
            "-map",
            "[v]",
            "-map",
            "1:a",
            "-map_chapters",
            "-1",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-crf",
            "20",
            "-c:a",
            "aac",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
            "/export/.out.mp4.tmp-4242-0",
        ]
    );
}

#[test]
fn the_script_option_names_the_same_file_in_the_same_place() {
    // The probe of ADR 055 finds `-filter_complex_script` on a build older than 7.0. The
    // command is the command of `-/filter_complex` with the other flag.
    let script = |name| GraphFile {
        option: GraphFileOption::Script,
        name,
    };
    assert_eq!(
        build_arguments(
            &fixture_plan(1),
            Inputs::PerPiece,
            script(ENCODER_GRAPH_FILE),
            Path::new(OUTPUT)
        ),
        vec![
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-progress",
            "pipe:1",
            "-nostats",
            "-y",
            "-copyts",
            "-ss",
            "6.6",
            "-i",
            "/media/source.mp4",
            "-f",
            "wav",
            "-i",
            "pipe:0",
            "-filter_complex_script",
            "encoder.graph",
            "-map",
            "[v]",
            "-map",
            "1:a",
            "-map_chapters",
            "-1",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-crf",
            "20",
            "-c:a",
            "aac",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
            "/export/.out.mp4.tmp-4242-0",
        ]
    );
    assert_eq!(
        build_audio_arguments(&fixture_plan(1), Inputs::PerPiece, script(AUDIO_GRAPH_FILE)),
        vec![
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostats",
            "-copyts",
            "-ss",
            "6.6",
            "-i",
            "/media/source.mp4",
            "-filter_complex_script",
            "audio.graph",
            "-map",
            "[a]",
            "-map_metadata",
            "-1",
            "-c:a",
            "pcm_f32le",
            "-f",
            "wav",
            "pipe:1",
            "-map",
            "[pv]",
            "-c:v",
            "rawvideo",
            "-f",
            "null",
            "-",
        ]
    );
}

#[test]
fn the_audio_process_writes_its_audio_as_wav_to_its_stdout_and_no_progress() {
    // The same inputs as the encoder, the `[a]` of its graph, and 32-bit float PCM in WAV on
    // stdout, with no metadata in its header. No `-progress pipe:1`, which would write text
    // into that stdout, and no `-y`.
    // The stand-in video goes to the `null` muxer, which opens no file.
    let plan = fixture_plan(3);
    let tail = [
        "-/filter_complex",
        "audio.graph",
        "-map",
        "[a]",
        "-map_metadata",
        "-1",
        "-c:a",
        "pcm_f32le",
        "-f",
        "wav",
        "pipe:1",
        "-map",
        "[pv]",
        "-c:v",
        "rawvideo",
        "-f",
        "null",
        "-",
    ];
    let head = [
        "-nostdin",
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostats",
        "-copyts",
    ];
    let per_segment = [
        "-ss", "6.6", "-i", SOURCE, "-ss", "5", "-i", SOURCE, "-ss", "15", "-i", SOURCE,
    ];
    assert_eq!(
        build_audio_arguments(&plan, Inputs::PerPiece, AUDIO_GRAPH),
        [&head[..], &per_segment[..], &tail[..]].concat()
    );
    assert_eq!(
        build_audio_arguments(&plan, Inputs::PerSource, AUDIO_GRAPH),
        [&head[..], &["-ss", "5", "-i", SOURCE][..], &tail[..]].concat()
    );
}

#[test]
fn the_cuts_of_the_audio_change_the_graph_and_not_a_command() {
    let uncut = fixture_plan(3);
    let mut cut = uncut.clone();
    for segment in &mut cut.segments {
        let start = segment.audio_in_tick.unwrap() + 2_000;
        segment.audio_cuts = vec![AudioCut {
            start,
            end: start + 4_000,
        }];
    }
    for shape in [Inputs::PerPiece, Inputs::PerSource] {
        assert_ne!(
            build_audio_graph(&cut, shape),
            build_audio_graph(&uncut, shape)
        );
        assert_eq!(
            build_audio_arguments(&cut, shape, AUDIO_GRAPH),
            build_audio_arguments(&uncut, shape, AUDIO_GRAPH),
            "{shape:?}"
        );
        assert_eq!(
            build_arguments(&cut, shape, GRAPH, Path::new(OUTPUT)),
            build_arguments(&uncut, shape, GRAPH, Path::new(OUTPUT)),
            "{shape:?}"
        );
    }
    // Without video, the one process holds the cuts.
    let (mut cut, mut uncut) = (cut, uncut);
    cut.video = None;
    uncut.video = None;
    for shape in [Inputs::PerPiece, Inputs::PerSource] {
        assert_ne!(
            build_filter_graph(&cut, shape),
            build_filter_graph(&uncut, shape)
        );
        assert_eq!(
            build_arguments(&cut, shape, GRAPH, Path::new(OUTPUT)),
            build_arguments(&uncut, shape, GRAPH, Path::new(OUTPUT)),
            "{shape:?}"
        );
    }
}

#[test]
fn the_encoder_of_a_separate_audio_process_maps_the_audio_of_its_stdin() {
    // The pipe follows the inputs of the source, and the encoder maps its audio by input
    // number, past the graph.
    let plan = fixture_plan(3);
    assert!(plan.separate_audio_process());
    let per_segment = arguments(&plan, Inputs::PerPiece);
    let pipe = per_segment.iter().position(|a| a == "pipe:0").unwrap();
    assert_eq!(per_segment[pipe - 3..pipe], ["-f", "wav", "-i"]);
    assert_eq!(per_segment[pipe + 1], "-/filter_complex");
    let maps: Vec<&str> = per_segment
        .iter()
        .enumerate()
        .filter(|(_, argument)| *argument == "-map")
        .map(|(index, _)| per_segment[index + 1].as_str())
        .collect();
    assert_eq!(maps, ["[v]", "3:a"]);
    let single = arguments(&plan, Inputs::PerSource);
    assert!(single.windows(2).any(|pair| pair == ["-map", "1:a"]));
    assert_eq!(
        input_arguments(&plan, Inputs::PerSource),
        ["-ss", "5", "-i", SOURCE, "-f", "wav", "-i", "pipe:0"]
    );
}

#[test]
fn an_export_of_one_process_opens_no_pipe() {
    let mut silence = fixture_plan(2);
    silence.sources[0].audio.as_mut().unwrap().silence_layout = Some("stereo".to_owned());
    for plan in [
        video_only_plan(2, Container::Mp4),
        audio_only_plan(2, Container::Mp4),
        silence,
    ] {
        assert!(!plan.separate_audio_process());
        for shape in [Inputs::PerPiece, Inputs::PerSource] {
            let all = arguments(&plan, shape);
            assert!(!all.iter().any(|a| a == "pipe:0"), "{all:?}");
            assert!(
                !all.windows(2)
                    .any(|pair| pair[0] == "-map" && pair[1].ends_with(":a")),
                "{all:?}"
            );
        }
    }
}

#[test]
fn a_plan_without_audio_maps_and_encodes_video_only() {
    // `build_filter_graph` writes no `[a]` label for such a plan, so a stray `-map "[a]"`
    // here would fail the export while ffmpeg resolves the map, and a stray `-c:a` would
    // name an encoder for a stream that does not exist.
    let mut plan = fixture_plan(1);
    plan.audio = None;
    plan.segments[0].audio_in_tick = None;
    plan.segments[0].audio_out_tick = None;
    assert_eq!(
        arguments(&plan, Inputs::PerPiece),
        vec![
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-progress",
            "pipe:1",
            "-nostats",
            "-y",
            "-copyts",
            "-ss",
            "6.6",
            "-i",
            "/media/source.mp4",
            "-/filter_complex",
            "encoder.graph",
            "-map",
            "[v]",
            "-map_chapters",
            "-1",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-crf",
            "20",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
            "/export/.out.mp4.tmp-4242-0",
        ]
    );
}

#[test]
fn a_plan_without_video_maps_and_encodes_audio_only() {
    // An audio-only export plans no video. The rule for a plan without it mirrors the
    // rule above: `build_filter_graph` writes no `[v]` label for such a plan, so neither
    // `-map "[v]"` nor `-c:v` nor the quality flag may appear.
    let mut plan = fixture_plan(1);
    plan.video = None;
    assert_eq!(
        arguments(&plan, Inputs::PerPiece),
        vec![
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-progress",
            "pipe:1",
            "-nostats",
            "-y",
            "-copyts",
            "-ss",
            "6.6",
            "-i",
            "/media/source.mp4",
            "-/filter_complex",
            "encoder.graph",
            "-map",
            "[a]",
            "-map_chapters",
            "-1",
            "-c:a",
            "aac",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
            "/export/.out.mp4.tmp-4242-0",
        ]
    );
}

#[test]
fn an_audio_only_mov_plan_writes_an_m4a_through_the_mp4_muxer() {
    // The one container whose muxer changes. The `mov` muxer refuses `flac` and `opus`
    // (ADR 023 measurement 2), and an audio file beside a MOV preset is an `.m4a`, which the
    // `mp4` muxer writes. `+faststart` stays, as for every MP4.
    let mut plan = audio_only_plan(2, Container::Mov);
    audio_mut(&mut plan).bitrate = Some(320);
    assert_eq!(
        arguments(&plan, Inputs::PerPiece),
        vec![
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-progress",
            "pipe:1",
            "-nostats",
            "-y",
            "-copyts",
            "-ss",
            "6.6",
            "-i",
            "/media/source.mp4",
            "-ss",
            "5",
            "-i",
            "/media/source.mp4",
            "-/filter_complex",
            "encoder.graph",
            "-map",
            "[a]",
            "-map_chapters",
            "-1",
            "-c:a",
            "aac",
            "-b:a",
            "320k",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
            "/export/.out.mp4.tmp-4242-0",
        ]
    );
}

#[test]
fn an_audio_only_single_input_mkv_plan_writes_an_mka_through_the_matroska_muxer() {
    assert_eq!(
        arguments(&audio_only_plan(3, Container::Mkv), Inputs::PerSource),
        vec![
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-progress",
            "pipe:1",
            "-nostats",
            "-y",
            "-copyts",
            "-ss",
            "5",
            "-i",
            "/media/source.mp4",
            "-/filter_complex",
            "encoder.graph",
            "-map",
            "[a]",
            "-map_chapters",
            "-1",
            "-c:a",
            "aac",
            "-f",
            "matroska",
            "/export/.out.mp4.tmp-4242-0",
        ]
    );
}

/// The arguments of the audio encoder in `command`: from `-c:a` to the arguments of the muxer.
fn audio_encoder_arguments(command: &[String]) -> &[String] {
    let start = command.iter().position(|text| text == "-c:a").unwrap();
    let end = command[start..]
        .iter()
        .position(|text| text == "-movflags" || text == "-f")
        .unwrap();
    &command[start..start + end]
}

#[test]
fn a_block_size_stands_between_the_encoder_and_the_options_of_an_audio_only_plan() {
    // ADR 099. The options of the preset come behind it, so a `frame_size` of the preset wins.
    for encoder in ["flac", "wavpack"] {
        for container in [Container::Mp4, Container::Mov, Container::Mkv] {
            for shape in [Inputs::PerPiece, Inputs::PerSource] {
                let mut plan = audio_only_plan(2, container);
                let audio = audio_mut(&mut plan);
                audio.encoder = encoder.to_owned();
                let block = ["-c:a", encoder, "-frame_size:a", "4608"];
                assert_eq!(audio_encoder_arguments(&arguments(&plan, shape)), block);

                let audio = audio_mut(&mut plan);
                audio.bitrate = Some(320);
                audio.options = vec![
                    option("bits_per_raw_sample", "24"),
                    option("frame_size", "1152"),
                ];
                let options = [
                    "-b:a",
                    "320k",
                    "-bits_per_raw_sample:a",
                    "24",
                    "-frame_size:a",
                    "1152",
                ];
                assert_eq!(
                    audio_encoder_arguments(&arguments(&plan, shape)),
                    [&block[..], &options].concat()
                );
            }
        }
    }
}

#[test]
fn no_other_command_names_a_block_size() {
    // The other encoders choose the size of their frames themselves, or take each size.
    let tested = TESTED_ENCODERS
        .iter()
        .filter(|encoder| encoder.kind == CodecKind::Audio && encoder.name != "flac")
        .map(|encoder| encoder.name);
    for encoder in tested.chain(["pcm_s16le", "pcm_s24le", "ac3", "FLAC"]) {
        let mut plan = audio_only_plan(1, Container::Mkv);
        audio_mut(&mut plan).encoder = encoder.to_owned();
        let emitted = arguments(&plan, Inputs::PerPiece);
        assert_eq!(audio_encoder_arguments(&emitted), ["-c:a", encoder]);
    }
    // With video, the encoder reads the pipe of the audio process.
    for encoder in ["flac", "wavpack"] {
        let mut plan = fixture_plan(1);
        audio_mut(&mut plan).encoder = encoder.to_owned();
        assert!(plan.separate_audio_process());
        let emitted = arguments(&plan, Inputs::PerPiece);
        assert_eq!(audio_encoder_arguments(&emitted), ["-c:a", encoder]);
    }
}

#[test]
fn a_plan_with_video_whose_audio_is_silence_names_a_block_size() {
    // A stream without packets needs no audio process, so the encoder reads the graph.
    for encoder in ["flac", "wavpack"] {
        let mut plan = fixture_plan(1);
        audio_mut(&mut plan).encoder = encoder.to_owned();
        plan.sources[0].audio.as_mut().unwrap().silence_layout = Some("stereo".to_owned());
        assert!(plan.video.is_some() && !plan.separate_audio_process());
        let emitted = arguments(&plan, Inputs::PerPiece);
        let block = ["-c:a", encoder, "-frame_size:a", "4608"];
        assert_eq!(audio_encoder_arguments(&emitted), block);
        // Silence has these options from the pipe too.
        let mut plan = fixture_plan(2);
        audio_mut(&mut plan).encoder = encoder.to_owned();
        plan.sources[0].audio.as_mut().unwrap().silence_layout = Some("stereo".to_owned());
        plan.kept_silence_waits = true;
        assert!(plan.separate_audio_process());
        let emitted = arguments(&plan, Inputs::PerPiece);
        assert_eq!(audio_encoder_arguments(&emitted), block);
    }
}

#[test]
fn a_block_size_makes_no_command_longer_than_the_longest_encoder_name_does() {
    // The tests of the widest command give each encoder a name of the maximum length.
    let length = |encoder: &str| {
        let mut plan = audio_only_plan(1, Container::Mkv);
        audio_mut(&mut plan).encoder = encoder.to_owned();
        command_line_length(&arguments(&plan, Inputs::PerPiece))
    };
    let longest = length(&"a".repeat(MAX_ENCODER_NAME_CHARS));
    for encoder in BLOCK_SIZE_ENCODERS {
        assert!(length(encoder) < longest, "{encoder}");
    }
}

#[test]
fn the_audio_only_muxer_follows_the_container_in_both_shapes() {
    // MP4 and MOV write an `.m4a` through `mp4`, with `+faststart`; MKV writes an `.mka`
    // through `matroska`, without it. No video flag of any kind reaches the line.
    for shape in [Inputs::PerPiece, Inputs::PerSource] {
        for (container, muxer, faststart) in [
            (Container::Mp4, "mp4", true),
            (Container::Mov, "mp4", true),
            (Container::Mkv, "matroska", false),
        ] {
            let emitted = arguments(&audio_only_plan(2, container), shape);
            let position = emitted
                .iter()
                .position(|argument| argument == "-f")
                .expect("every command names a muxer");
            assert_eq!(emitted[position + 1], muxer, "{container:?} {shape:?}");
            assert_eq!(
                emitted.iter().any(|argument| argument == "+faststart"),
                faststart,
                "{container:?} {shape:?}: {emitted:?}"
            );
            for flag in ["[v]", "-c:v", "-pix_fmt", "-crf", "-cq", "-b:v", "-q:v"] {
                assert!(
                    !emitted.iter().any(|argument| argument == flag),
                    "{flag} in an audio-only command: {emitted:?}"
                );
            }
            assert!(emitted.iter().any(|argument| argument == "[a]"));
            assert!(emitted.iter().any(|argument| argument == "-c:a"));
        }
    }
}

#[test]
fn a_video_only_plan_keeps_the_container_muxer_and_names_no_audio_flag_in_both_shapes() {
    // The muxer of a video-only export is the muxer of every video export: `mov` stays
    // `mov`. The audio part is absent, so its map, its encoder and its bitrate are too.
    for shape in [Inputs::PerPiece, Inputs::PerSource] {
        for (container, muxer) in [
            (Container::Mp4, "mp4"),
            (Container::Mov, "mov"),
            (Container::Mkv, "matroska"),
        ] {
            let emitted = arguments(&video_only_plan(2, container), shape);
            let position = emitted
                .iter()
                .position(|argument| argument == "-f")
                .expect("every command names a muxer");
            assert_eq!(emitted[position + 1], muxer, "{container:?} {shape:?}");
            for flag in ["[a]", "-c:a", "-b:a"] {
                assert!(
                    !emitted.iter().any(|argument| argument == flag),
                    "{flag} in a video-only command: {emitted:?}"
                );
            }
            assert!(emitted.iter().any(|argument| argument == "[v]"));
            assert!(emitted.iter().any(|argument| argument == "-c:v"));
        }
    }
    assert_eq!(
        arguments(&video_only_plan(2, Container::Mov), Inputs::PerSource),
        vec![
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-progress",
            "pipe:1",
            "-nostats",
            "-y",
            "-copyts",
            "-ss",
            "5",
            "-i",
            "/media/source.mp4",
            "-/filter_complex",
            "encoder.graph",
            "-map",
            "[v]",
            "-map_chapters",
            "-1",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-crf",
            "20",
            "-movflags",
            "+faststart",
            "-f",
            "mov",
            "/export/.out.mp4.tmp-4242-0",
        ]
    );
}

#[test]
fn the_mov_container_selects_the_mov_muxer_and_keeps_faststart() {
    let mut plan = fixture_plan(1);
    plan.container = Container::Mov;
    assert_eq!(
        arguments(&plan, Inputs::PerPiece),
        vec![
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-progress",
            "pipe:1",
            "-nostats",
            "-y",
            "-copyts",
            "-ss",
            "6.6",
            "-i",
            "/media/source.mp4",
            "-f",
            "wav",
            "-i",
            "pipe:0",
            "-/filter_complex",
            "encoder.graph",
            "-map",
            "[v]",
            "-map",
            "1:a",
            "-map_chapters",
            "-1",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-crf",
            "20",
            "-c:a",
            "aac",
            "-movflags",
            "+faststart",
            "-f",
            "mov",
            "/export/.out.mp4.tmp-4242-0",
        ]
    );
}

#[test]
fn the_mkv_container_selects_the_matroska_muxer_and_drops_faststart() {
    // `-f mkv` is not a muxer: `ffmpeg -h muxer=mkv` reports nothing, and the muxer is
    // named `matroska`. `+faststart` belongs to the mov/mp4 family only, so passing it to
    // the matroska muxer is an unknown option, not a no-op.
    let mut plan = fixture_plan(1);
    plan.container = Container::Mkv;
    assert_eq!(
        arguments(&plan, Inputs::PerPiece),
        vec![
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-progress",
            "pipe:1",
            "-nostats",
            "-y",
            "-copyts",
            "-ss",
            "6.6",
            "-i",
            "/media/source.mp4",
            "-f",
            "wav",
            "-i",
            "pipe:0",
            "-/filter_complex",
            "encoder.graph",
            "-map",
            "[v]",
            "-map",
            "1:a",
            "-map_chapters",
            "-1",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-crf",
            "20",
            "-c:a",
            "aac",
            "-f",
            "matroska",
            "/export/.out.mp4.tmp-4242-0",
        ]
    );
}

#[test]
fn a_bitrate_preset_reaches_ffmpeg_in_kilobits() {
    // ADR 013 stores a bitrate in kilobits per second. Dropping the `k` would ask for 8000
    // bits per second, a thousand times too small -- and ffmpeg would encode that without
    // complaint.
    let mut plan = fixture_plan(1);
    video_mut(&mut plan).encoder = "h264_nvenc".to_owned();
    video_mut(&mut plan).quality = Quality {
        kind: QualityKind::Bitrate,
        value: 8_000,
    };
    assert_eq!(
        arguments(&plan, Inputs::PerPiece),
        vec![
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-progress",
            "pipe:1",
            "-nostats",
            "-y",
            "-copyts",
            "-ss",
            "6.6",
            "-i",
            "/media/source.mp4",
            "-f",
            "wav",
            "-i",
            "pipe:0",
            "-/filter_complex",
            "encoder.graph",
            "-map",
            "[v]",
            "-map",
            "1:a",
            "-map_chapters",
            "-1",
            "-c:v",
            "h264_nvenc",
            "-pix_fmt",
            "yuv420p",
            "-b:v",
            "8000k",
            "-c:a",
            "aac",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
            "/export/.out.mp4.tmp-4242-0",
        ]
    );
}

#[test]
fn a_quality_scale_preset_uses_q_v_and_leaves_an_unset_audio_bitrate_off_the_line() {
    // `Quality` describes the video stream only, so `-q:v` never turns into an audio flag.
    // The fixture holds no audio bitrate, so the audio encoder runs at its own default and
    // no `-b:a` appears; `the_audio_bitrate_flag_appears_exactly_when_set_and_there_is_audio`
    // below covers the other half.
    let mut plan = fixture_plan(1);
    video_mut(&mut plan).quality = Quality {
        kind: QualityKind::QualityScale,
        value: 3,
    };
    assert_eq!(
        arguments(&plan, Inputs::PerPiece),
        vec![
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-progress",
            "pipe:1",
            "-nostats",
            "-y",
            "-copyts",
            "-ss",
            "6.6",
            "-i",
            "/media/source.mp4",
            "-f",
            "wav",
            "-i",
            "pipe:0",
            "-/filter_complex",
            "encoder.graph",
            "-map",
            "[v]",
            "-map",
            "1:a",
            "-map_chapters",
            "-1",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-q:v",
            "3",
            "-c:a",
            "aac",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
            "/export/.out.mp4.tmp-4242-0",
        ]
    );
}

#[test]
fn an_audio_bitrate_reaches_ffmpeg_in_kilobits_directly_after_the_audio_encoder() {
    // ADR 023's seed value. `-b:a` sits between `-c:a aac` and the muxer flags, and it
    // carries the `k` suffix for the reason `a_bitrate_preset_reaches_ffmpeg_in_kilobits`
    // gives for `-b:v`.
    let mut plan = fixture_plan(1);
    audio_mut(&mut plan).bitrate = Some(320);
    assert_eq!(
        arguments(&plan, Inputs::PerPiece),
        vec![
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-progress",
            "pipe:1",
            "-nostats",
            "-y",
            "-copyts",
            "-ss",
            "6.6",
            "-i",
            "/media/source.mp4",
            "-f",
            "wav",
            "-i",
            "pipe:0",
            "-/filter_complex",
            "encoder.graph",
            "-map",
            "[v]",
            "-map",
            "1:a",
            "-map_chapters",
            "-1",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-crf",
            "20",
            "-c:a",
            "aac",
            "-b:a",
            "320k",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
            "/export/.out.mp4.tmp-4242-0",
        ]
    );
}

#[test]
fn a_single_input_mkv_plan_with_a_bitrate_carries_b_a_after_c_a_and_no_faststart() {
    // The other shape and the container without `+faststart`, so the flag's position is
    // pinned against the end of the vector as well as against the `-c:a` in front of it.
    let mut plan = fixture_plan(3);
    plan.container = Container::Mkv;
    // 510 kbps, not the settings maximum: libopus refuses more than 256 kbps for each
    // channel, and 510 kbps is valid for stereo.
    audio_mut(&mut plan).encoder = "libopus".to_owned();
    audio_mut(&mut plan).bitrate = Some(510);
    assert_eq!(
        arguments(&plan, Inputs::PerSource),
        vec![
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-progress",
            "pipe:1",
            "-nostats",
            "-y",
            "-copyts",
            "-ss",
            "5",
            "-i",
            "/media/source.mp4",
            "-f",
            "wav",
            "-i",
            "pipe:0",
            "-/filter_complex",
            "encoder.graph",
            "-map",
            "[v]",
            "-map",
            "1:a",
            "-map_chapters",
            "-1",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-crf",
            "20",
            "-c:a",
            "libopus",
            "-b:a",
            "510k",
            "-f",
            "matroska",
            "/export/.out.mp4.tmp-4242-0",
        ]
    );
}

#[test]
fn the_audio_bitrate_flag_appears_exactly_when_set_and_there_is_audio() {
    // Four cases, both shapes. With no bitrate the vector is the pre-ADR 023 one, byte for
    // byte. With no audio, the bitrate leaves with the audio part, and `-b:a` must not reach
    // the line either: it would name a bitrate for a stream the graph never writes, exactly
    // as a stray `-c:a` would.
    for shape in [Inputs::PerPiece, Inputs::PerSource] {
        for bitrate in [None, Some(MIN_AUDIO_BITRATE_KBPS), Some(320)] {
            for has_audio in [true, false] {
                let mut plan = fixture_plan(2);
                audio_mut(&mut plan).bitrate = bitrate;
                if !has_audio {
                    plan.audio = None;
                    for segment in &mut plan.segments {
                        segment.audio_in_tick = None;
                        segment.audio_out_tick = None;
                    }
                }
                let emitted = arguments(&plan, shape);
                let flags = emitted
                    .iter()
                    .filter(|argument| argument.as_str() == "-b:a")
                    .count();
                let expected = match bitrate {
                    Some(_) if has_audio => 1,
                    _ => 0,
                };
                assert_eq!(
                    flags, expected,
                    "{bitrate:?}, audio {has_audio}: {emitted:?}"
                );

                if let (Some(bitrate), true) = (bitrate, has_audio) {
                    let encoder = emitted
                        .iter()
                        .position(|argument| argument == "-c:a")
                        .expect("a plan with audio names an audio encoder");
                    assert_eq!(emitted[encoder + 2], "-b:a", "{emitted:?}");
                    assert_eq!(emitted[encoder + 3], format!("{bitrate}k"), "{emitted:?}");
                } else if has_audio {
                    // Removing the setting changes nothing else: the vector equals the one
                    // a plan with no bitrate at all produces.
                    let mut unset = plan.clone();
                    audio_mut(&mut unset).bitrate = None;
                    assert_eq!(emitted, arguments(&unset, shape));
                } else {
                    // Without audio, nothing of the audio part reaches the line: no map, no
                    // encoder, and no bitrate, whatever bitrate the dropped part carried.
                    // The vector equals the one a plan that never held a bitrate produces.
                    for flag in ["[a]", "-c:a", "-b:a"] {
                        assert!(
                            !emitted.iter().any(|argument| argument == flag),
                            "{flag} with no audio: {emitted:?}"
                        );
                    }
                    let mut silent = fixture_plan(2);
                    silent.audio = None;
                    for segment in &mut silent.segments {
                        segment.audio_in_tick = None;
                        segment.audio_out_tick = None;
                    }
                    assert_eq!(emitted, arguments(&silent, shape));
                }
            }
        }
    }
}

/// The plan of a frame of stream 1 at PTS 123456, at 1280x720, read through `input`.
fn frame_plan(source: &str, input: FrameInput) -> FramePlan {
    FramePlan {
        source: PathBuf::from(source),
        video_stream_index: 1,
        pts: crate::time::Pts::new(123_456),
        near: 0,
        width: 1280,
        height: 720,
        input,
    }
}

/// The output part of every frame command, after its input (ADR 069).
fn frame_output(output: &str) -> Vec<String> {
    [
        "-filter_complex",
        "[0:1]trim=start_pts=123456,setpts=PTS-STARTPTS,scale=1280:720,setsar=1,format=rgb24[v]",
        "-map",
        "[v]",
        "-frames:v",
        "1",
        "-c:v",
        "png",
        "-f",
        "image2",
        "-update",
        "1",
        output,
    ]
    .iter()
    .map(|argument| (*argument).to_owned())
    .collect()
}

const FRAME_FLAGS: [&str; 7] = [
    "-nostdin",
    "-hide_banner",
    "-loglevel",
    "error",
    "-nostats",
    "-y",
    "-copyts",
];

#[test]
fn a_frame_of_a_file_seeks_before_the_frame_and_writes_one_png_picture() {
    let plan = frame_plan(
        "/media/clip.mp4",
        FrameInput::File {
            seek_seconds: Some(Rational::new(29, 2).unwrap()),
        },
    );
    let mut expected: Vec<String> = FRAME_FLAGS.iter().map(|flag| (*flag).to_owned()).collect();
    expected.extend(["-ss", "14.5", "-i", "/media/clip.mp4"].map(str::to_owned));
    expected.extend(frame_output("/out/.cover.png.tmp-1-0"));
    assert_eq!(
        build_frame_arguments(&plan, Path::new("/out/.cover.png.tmp-1-0")),
        expected
    );
}

#[test]
fn a_frame_of_a_file_with_no_seek_writes_no_ss() {
    let plan = frame_plan("/media/clip.mp4", FrameInput::File { seek_seconds: None });
    let mut expected: Vec<String> = FRAME_FLAGS.iter().map(|flag| (*flag).to_owned()).collect();
    expected.extend(["-i", "/media/clip.mp4"].map(str::to_owned));
    expected.extend(frame_output("/out/.cover.png.tmp-1-0"));
    let arguments = build_frame_arguments(&plan, Path::new("/out/.cover.png.tmp-1-0"));
    assert_eq!(arguments, expected);
    assert!(!arguments.iter().any(|argument| argument == "-ss"));
}

#[test]
fn a_frame_of_an_flv_opens_the_head_and_the_slice_with_no_seek() {
    let url = "concat:h0.flv|subfile,,start,12288,end,50000,,:/media/live.flv";
    let plan = frame_plan(
        "/media/live.flv",
        FrameInput::Flv {
            url: url.to_owned(),
        },
    );
    let mut expected: Vec<String> = FRAME_FLAGS.iter().map(|flag| (*flag).to_owned()).collect();
    expected.extend(["-i", url].map(str::to_owned));
    expected.extend(frame_output("/out/.cover.png.tmp-1-0"));
    assert_eq!(
        build_frame_arguments(&plan, Path::new("/out/.cover.png.tmp-1-0")),
        expected
    );
}

/// `plain` with `-ar <rate>` after the pair `-c:a pcm_f32le`, the one change that a sample
/// rate makes.
fn with_rate(plain: &[String], rate: &str) -> Vec<String> {
    let codec = plain
        .windows(2)
        .position(|pair| pair == ["-c:a", AUDIO_PIPE_CODEC])
        .expect("the WAV output names its codec");
    let mut expected = plain.to_vec();
    expected.splice(codec + 2..codec + 2, ["-ar".to_owned(), rate.to_owned()]);
    expected
}

#[test]
fn a_sample_rate_adds_only_its_output_option_to_the_wav_output() {
    // ADR 085: a recognition adds `-ar 16000` to the audio process of ADR 043, after the
    // codec and before `-f wav pipe:1`, so FFmpeg converts the audio after the graph.
    for shape in [Inputs::PerPiece, Inputs::PerSource] {
        for count in [1, 3] {
            let plan = fixture_plan(count);
            let plain = build_audio_arguments(&plan, shape, AUDIO_GRAPH);
            assert_eq!(
                super::super::build_audio_arguments_at(&plan, &shape.of(&plan), AUDIO_GRAPH, None),
                plain
            );
            let resampled = super::super::build_audio_arguments_at(
                &plan,
                &shape.of(&plan),
                AUDIO_GRAPH,
                Some(16_000),
            );
            assert_eq!(resampled, with_rate(&plain, "16000"));
            let wav = resampled
                .windows(6)
                .position(|six| six == ["-c:a", "pcm_f32le", "-ar", "16000", "-f", "wav"])
                .expect("the rate is an option of the WAV output");
            assert_eq!(resampled[wav + 6], "pipe:1");
        }
        let plan = audio_only_plan(2, Container::Mp4);
        let plain = build_measurement_arguments(&plan, &shape.of(&plan), AUDIO_GRAPH);
        assert_eq!(
            super::super::build_measurement_arguments_at(
                &plan,
                &shape.of(&plan),
                AUDIO_GRAPH,
                None
            ),
            plain
        );
        assert_eq!(
            super::super::build_measurement_arguments_at(
                &plan,
                &shape.of(&plan),
                AUDIO_GRAPH,
                Some(16_000)
            ),
            with_rate(&plain, "16000")
        );
    }
}
