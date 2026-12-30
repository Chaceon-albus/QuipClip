//! The flags that every command must have, or must not have.

use super::*;

/// Every plan and shape the guard tests below sweep: both shapes, every container, with and
/// without audio, without video, every quality kind, an audio bitrate, a clamped seek, and a
/// sub-microsecond seek.
fn guard_matrix() -> Vec<(ExportPlan, Inputs)> {
    let mut cases: Vec<(ExportPlan, Inputs)> = Vec::new();
    for shape in [Inputs::PerPiece, Inputs::PerSource] {
        for count in [1, 3] {
            cases.push((fixture_plan(count), shape));
        }
        for container in [Container::Mp4, Container::Mov, Container::Mkv] {
            let mut plan = fixture_plan(2);
            plan.container = container;
            cases.push((plan, shape));
            cases.push((audio_only_plan(2, container), shape));
            cases.push((video_only_plan(2, container), shape));
        }
        for kind in [
            QualityKind::Crf,
            QualityKind::Cq,
            QualityKind::Bitrate,
            QualityKind::QualityScale,
        ] {
            let mut plan = fixture_plan(2);
            video_mut(&mut plan).quality = Quality { kind, value: 7 };
            cases.push((plan, shape));
        }
        cases.push((plan_with_options(2), shape));
        let mut with_audio_bitrate = fixture_plan(2);
        audio_mut(&mut with_audio_bitrate).bitrate = Some(320);
        cases.push((with_audio_bitrate, shape));

        let mut silent = fixture_plan(2);
        silent.audio = None;
        for segment in &mut silent.segments {
            segment.audio_in_tick = None;
            segment.audio_out_tick = None;
        }
        cases.push((silent, shape));

        let mut clamped = fixture_plan(3);
        clamped.segments[1].seek_seconds = None;
        cases.push((clamped, shape));

        let mut all_clamped = fixture_plan(2);
        for segment in &mut all_clamped.segments {
            segment.seek_seconds = None;
        }
        cases.push((all_clamped, shape));

        let mut sub_microsecond = fixture_plan(2);
        for segment in &mut sub_microsecond.segments {
            segment.seek_seconds = Rational::new(1, 1_000_000_000);
        }
        cases.push((sub_microsecond, shape));
    }
    cases
}

#[test]
fn every_command_with_a_graph_names_one_graph_file_and_never_a_bare_ss_zero() {
    // Two rules that no single pinned vector can guarantee, so they are swept over the whole
    // matrix instead, for both options of the probe.
    //
    // ADR 055: each command that carries a graph names its file once, with the option that
    // the probe found, and never carries the graph inline. The process runs in the work
    // directory, so the name has no path. A copy command has no graph (ADR 048), and names no
    // file. `-ss 0` (ADR 014 measurement 7) is a workaround for ffmpeg before 2.1 with no
    // effect on any build a user can install.
    let is_graph_flag =
        |argument: &str| argument == "-/filter_complex" || argument == "-filter_complex_script";
    for option in [GraphFileOption::Slash, GraphFileOption::Script] {
        for (plan, shape) in guard_matrix() {
            let encoder = GraphFile {
                option,
                name: ENCODER_GRAPH_FILE,
            };
            let mut commands = vec![(
                build_arguments(&plan, shape, encoder, Path::new(OUTPUT)),
                ENCODER_GRAPH_FILE,
            )];
            if plan.separate_audio_process() {
                let audio = GraphFile {
                    option,
                    name: AUDIO_GRAPH_FILE,
                };
                commands.push((build_audio_arguments(&plan, shape, audio), AUDIO_GRAPH_FILE));
            }
            for (arguments, name) in commands {
                assert!(
                    !arguments
                        .iter()
                        .any(|argument| argument == "-filter_complex"),
                    "{arguments:?}"
                );
                let flags: Vec<usize> = arguments
                    .iter()
                    .enumerate()
                    .filter(|(_, argument)| is_graph_flag(argument))
                    .map(|(index, _)| index)
                    .collect();
                assert_eq!(flags.len(), 1, "{arguments:?}");
                assert_eq!(arguments[flags[0]], option.flag());
                assert_eq!(arguments[flags[0] + 1], name);
                assert!(!name.contains(['/', '\\']), "{name}");
                for (index, argument) in arguments.iter().enumerate() {
                    if argument != "-ss" {
                        continue;
                    }
                    let value = &arguments[index + 1];
                    assert_ne!(value, "0", "{arguments:?}");
                    assert_ne!(
                        value.trim_start_matches('-').trim_matches('0'),
                        ".",
                        "{arguments:?}"
                    );
                }
            }
        }
    }
    for container in [Container::Mp4, Container::Mov, Container::Mkv] {
        for copy in [
            copy_process(&copy_plan(container)),
            copy_to_file(&audio_only_copy_plan(container)),
        ] {
            assert!(
                !copy
                    .iter()
                    .any(|argument| argument.contains("filter_complex")),
                "{copy:?}"
            );
            assert!(
                !copy.iter().any(|argument| argument.ends_with(".graph")),
                "{copy:?}"
            );
        }
    }
}

#[test]
fn every_command_carries_the_mandatory_overwrite_and_muxer_flags_and_writes_the_reservation() {
    // `-y` and `-f` are the two flags whose absence `output.rs` documents as export-losing:
    // without `-y`, ffmpeg refuses to touch the reserved file and still exits zero, so a
    // caller reading the exit status alone publishes zero bytes over the user's video;
    // without `-f`, the `.tmp-<pid>-<sequence>` suffix leaves ffmpeg no extension to infer
    // a muxer from. The last argument must be the reservation. ffmpeg never writes the
    // published path: the plan does not hold it, so the builder cannot name it.
    for (plan, shape) in guard_matrix() {
        let arguments = arguments(&plan, shape);
        assert!(arguments.iter().any(|argument| argument == "-y"));
        // The last `-f`: the one in front of a pipe of audio names its demuxer.
        let muxer = arguments
            .iter()
            .rposition(|argument| argument == "-f")
            .expect("every command names a muxer");
        assert!(matches!(
            arguments[muxer + 1].as_str(),
            "mp4" | "mov" | "matroska"
        ));
        assert_eq!(arguments.last().map(String::as_str), Some(OUTPUT));
    }
}

/// The positions of `-map_chapters` in `arguments`.
fn chapter_flags(arguments: &[String]) -> Vec<usize> {
    arguments
        .iter()
        .enumerate()
        .filter(|(_, argument)| *argument == "-map_chapters")
        .map(|(index, _)| index)
        .collect()
}

/// Assert the rule of ADR 068 for a command that writes the output file: `-map_chapters -1`
/// once, directly after the last `-map` or `-map_metadata` pair, and directly before the first
/// codec.
fn assert_writes_no_chapter(arguments: &[String]) {
    let flags = chapter_flags(arguments);
    assert_eq!(flags.len(), 1, "{arguments:?}");
    let at = flags[0];
    assert_eq!(arguments[at + 1], "-1", "{arguments:?}");
    let last_map = arguments
        .iter()
        .rposition(|argument| argument == "-map" || argument.starts_with("-map_metadata"))
        .expect("every command that writes the file maps a stream");
    assert_eq!(at, last_map + 2, "{arguments:?}");
    let first_codec = arguments
        .iter()
        .position(|argument| argument == "-c:v" || argument == "-c:a")
        .expect("every command that writes the file names a codec");
    assert_eq!(at + 2, first_codec, "{arguments:?}");
}

#[test]
fn every_command_that_writes_the_output_file_writes_no_chapter_once() {
    // ADR 068: without `-map_chapters -1`, ffmpeg copies the chapters of the first input that
    // has chapters, at their times in the source. Every kind of plan of the encoder: the audio
    // in its own process (ADR 043), in the one process, copied through the pipe (ADR 048),
    // video only, and audio only through the graph. Then the copy of an export without video,
    // which writes the file in one command.
    let mut one_process = fixture_plan(2);
    one_process.sources[0]
        .audio
        .as_mut()
        .unwrap()
        .silence_layout = Some("stereo".to_owned());
    assert!(fixture_plan(2).separate_audio_process());
    assert!(!one_process.separate_audio_process() && one_process.audio.is_some());
    let mut encoders: Vec<(ExportPlan, Inputs)> = guard_matrix();
    for shape in [Inputs::PerPiece, Inputs::PerSource] {
        encoders.push((one_process.clone(), shape));
    }
    for container in [Container::Mp4, Container::Mov, Container::Mkv] {
        for plan in [copy_plan(container), adts_copy_plan(container)] {
            assert!(plan.separate_copy_process());
            encoders.push((plan, Inputs::PerPiece));
        }
    }
    for (plan, shape) in encoders {
        assert_writes_no_chapter(&arguments(&plan, shape));
    }
    for container in [Container::Mp4, Container::Mov, Container::Mkv] {
        let mut adts = audio_only_copy_plan(container);
        adts.copied_audio.as_mut().unwrap().adts_to_asc = true;
        for plan in [audio_only_copy_plan(container), adts] {
            assert_writes_no_chapter(&copy_to_file(&plan));
        }
    }
}

#[test]
fn no_command_that_writes_into_a_pipe_names_map_chapters() {
    // These commands write no file that QuipClip publishes (ADR 068). The encoder removes a
    // chapter that the copy pipe carries, and WAV has no chapter.
    for container in [Container::Mp4, Container::Mov, Container::Mkv] {
        for plan in [copy_plan(container), adts_copy_plan(container)] {
            let pipe = copy_process(&plan);
            assert!(chapter_flags(&pipe).is_empty(), "{pipe:?}");
        }
    }
    for shape in [Inputs::PerPiece, Inputs::PerSource] {
        for count in [1, 3] {
            let audio = build_audio_arguments(&fixture_plan(count), shape, AUDIO_GRAPH);
            assert!(chapter_flags(&audio).is_empty(), "{audio:?}");
        }
        let plan = audio_only_plan(2, Container::Mp4);
        let measurement = build_measurement_arguments(&plan, &shape.of(&plan), AUDIO_GRAPH);
        assert!(chapter_flags(&measurement).is_empty(), "{measurement:?}");
    }
}

#[test]
fn writing_no_chapter_adds_no_map_metadata() {
    // ADR 068 keeps the tags of the file and of its streams. The encoder of a copy keeps its
    // one `-map_metadata:s:a:0` (ADR 048), and no other command that writes the file has one.
    let metadata = |all: &[String]| -> Vec<String> {
        all.iter()
            .filter(|argument| argument.starts_with("-map_metadata"))
            .cloned()
            .collect()
    };
    for (plan, shape) in guard_matrix() {
        let all = arguments(&plan, shape);
        assert!(metadata(&all).is_empty(), "{all:?}");
    }
    for container in [Container::Mp4, Container::Mov, Container::Mkv] {
        let encoder = arguments(&copy_plan(container), Inputs::PerPiece);
        assert_eq!(metadata(&encoder), ["-map_metadata:s:a:0"], "{encoder:?}");
        assert!(encoder
            .windows(2)
            .any(|pair| pair == ["-map_metadata:s:a:0", "0:s:2"]));
        let file = copy_to_file(&audio_only_copy_plan(container));
        assert!(metadata(&file).is_empty(), "{file:?}");
    }
}
