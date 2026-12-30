//! The commands that copy the audio (ADR 048).

use super::*;

#[test]
fn a_plan_with_video_that_copies_its_audio_runs_a_copy_process() {
    let plan = copy_plan(Container::Mp4);
    assert!(plan.separate_copy_process());
    // The copy process is not the audio process of ADR 043, which decodes the audio.
    assert!(!plan.separate_audio_process());
    assert!(!audio_only_copy_plan(Container::Mp4).separate_copy_process());
    assert!(!fixture_plan(1).separate_copy_process());
}

#[test]
fn the_copy_process_writes_the_cut_packets_as_nut_to_its_stdout() {
    // The input of the encoder, the stream by its absolute index, and the cut as an output
    // `-ss` and `-to` at the absolute In and Out points. The flags of the audio process: no
    // `-progress pipe:1` and no `-y`. No tags of the source on the pipe, because the encoder
    // takes them from the source. No graph, and no conversion from ADTS, which the encoder
    // writes.
    assert_eq!(
        copy_process(&adts_copy_plan(Container::Mp4)),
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
            "-map",
            "0:2",
            "-map_metadata",
            "-1",
            "-c:a",
            "copy",
            "-ss",
            "11.6",
            "-to",
            "11.84",
            "-f",
            "nut",
            "pipe:1",
        ]
    );
}

#[test]
fn the_encoder_of_a_copy_process_copies_the_audio_of_its_stdin() {
    // The graph is the graph of a plan without audio, the pipe is NUT, and the audio is
    // copied, with the tags of its stream in the source (stream 2 of input 0). Nothing cuts
    // the output of the encoder: the copy process ends the stream.
    assert_eq!(
        arguments(&copy_plan(Container::Mp4), Inputs::PerPiece),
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
            "nut",
            "-i",
            "pipe:0",
            "-/filter_complex",
            "encoder.graph",
            "-map",
            "[v]",
            "-map",
            "1:a",
            "-map_metadata:s:a:0",
            "0:s:2",
            "-map_chapters",
            "-1",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-crf",
            "20",
            "-c:a",
            "copy",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
            "/export/.out.mp4.tmp-4242-0",
        ]
    );
    let graph = |plan: &ExportPlan| encoder_graph(plan, Inputs::PerPiece);
    assert_eq!(
        graph(&copy_plan(Container::Mp4)),
        graph(&video_only_plan(1, Container::Mp4))
    );
}

#[test]
fn the_encoder_of_a_copy_writes_the_muxer_of_its_container_and_converts_adts() {
    let tail = |plan: &ExportPlan| {
        let all = arguments(plan, Inputs::PerPiece);
        let codec = all.iter().position(|a| a == "-c:a").unwrap();
        all[codec..].to_vec()
    };
    assert_eq!(
        tail(&copy_plan(Container::Mov)),
        [
            "-c:a",
            "copy",
            "-movflags",
            "+faststart",
            "-f",
            "mov",
            OUTPUT
        ]
    );
    assert_eq!(
        tail(&copy_plan(Container::Mkv)),
        ["-c:a", "copy", "-f", "matroska", OUTPUT]
    );
    assert_eq!(
        tail(&adts_copy_plan(Container::Mp4)),
        [
            "-c:a",
            "copy",
            "-bsf:a",
            "aac_adtstoasc",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
            OUTPUT
        ]
    );
}

#[test]
fn an_audio_only_copy_writes_the_output_file_in_one_command_without_a_graph() {
    assert_eq!(
        copy_to_file(&audio_only_copy_plan(Container::Mp4)),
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
            "-map",
            "0:2",
            "-map_chapters",
            "-1",
            "-c:a",
            "copy",
            "-ss",
            "11.6",
            "-to",
            "11.84",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
            "/export/.out.mp4.tmp-4242-0",
        ]
    );
    // A MOV preset writes an `.m4a` through the `mp4` muxer, as every audio-only export does,
    // and an MKV preset an `.mka` through `matroska`.
    let muxer = |plan: &ExportPlan| {
        let all = copy_to_file(plan);
        let to = all.iter().position(|a| a == "-to").unwrap();
        all[to + 2..].to_vec()
    };
    assert_eq!(
        muxer(&audio_only_copy_plan(Container::Mov)),
        ["-movflags", "+faststart", "-f", "mp4", OUTPUT]
    );
    assert_eq!(
        muxer(&audio_only_copy_plan(Container::Mkv)),
        ["-f", "matroska", OUTPUT]
    );
    let mut adts = audio_only_copy_plan(Container::Mp4);
    adts.copied_audio.as_mut().unwrap().adts_to_asc = true;
    let all = copy_to_file(&adts);
    assert!(all
        .windows(4)
        .any(|four| four == ["-c:a", "copy", "-bsf:a", "aac_adtstoasc"]));
}

#[test]
fn the_copy_writes_its_output_seek_at_an_in_point_of_zero() {
    // An In point of zero needs no input seek, which ADR 014 never writes as zero. The output
    // `-ss 0` still drops the priming packet of AAC, so it stays.
    let mut plan = copy_plan(Container::Mp4);
    plan.segments[0].seek_seconds = None;
    let copied = plan.copied_audio.as_mut().unwrap();
    copied.start = Rational::new(0, 1).unwrap();
    copied.end = Rational::new(5, 1).unwrap();
    assert_eq!(
        copy_process(&plan)[5..10],
        ["-copyts", "-i", SOURCE, "-map", "0:2"]
    );
    assert_eq!(
        copy_process(&plan)[12..18],
        ["-c:a", "copy", "-ss", "0", "-to", "5"]
    );
}

#[test]
fn the_copy_process_opens_the_flv_slice_of_the_encoder() {
    let mut plan = copy_plan(Container::Mp4);
    plan.sources[0].path = PathBuf::from("/media/live.flv");
    plan.sources[0].flv_input = Some(FlvInput::with_one_head(0, 212_700_000, &[9_000_000]));
    let slice = "concat:h0.flv|subfile,,start,9000000,end,212700000,,:/media/live.flv";
    assert_eq!(copy_process(&plan)[5..8], ["-copyts", "-i", slice]);
    assert_eq!(
        input_arguments(&plan, Inputs::PerPiece),
        ["-i", slice, "-f", "nut", "-i", "pipe:0"]
    );
}

#[test]
fn no_copy_command_cuts_the_encoder_or_carries_a_graph() {
    // The encoder must read `pipe:0` to its end, and an output option of the encoder would cut
    // the video too. So `-ss` appears in the encoder only in front of its input, and `-to`,
    // `-t` and `-shortest` never. A copy command has no graph, and each command has one
    // `-copyts`.
    let count = |all: &[String], flag: &str| all.iter().filter(|a| *a == flag).count();
    for container in [Container::Mp4, Container::Mov, Container::Mkv] {
        for plan in [copy_plan(container), adts_copy_plan(container)] {
            let encoder = arguments(&plan, Inputs::PerPiece);
            for flag in ["-to", "-t", "-shortest"] {
                assert_eq!(count(&encoder, flag), 0, "{flag} in {encoder:?}");
            }
            let first_input = encoder.iter().position(|a| a == "-i").unwrap();
            assert!(encoder[first_input..].iter().all(|a| a != "-ss"));
            assert_eq!(count(&encoder, "-copyts"), 1);
            let copy = copy_process(&plan);
            assert_eq!(count(&copy, "-filter_complex"), 0);
            assert_eq!(count(&copy, "-copyts"), 1);
            assert_eq!(count(&copy, "-to"), 1);
        }
        let file = copy_to_file(&audio_only_copy_plan(container));
        assert_eq!(count(&file, "-filter_complex"), 0);
        assert_eq!(count(&file, "-copyts"), 1);
    }
}

#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "the copy of an export without video has no graph")]
fn the_encoder_command_of_an_audio_only_copy_trips_the_debug_assertion() {
    // `commands::export` writes that export with `build_copy_arguments` alone. Its graph
    // would have neither part, which ffmpeg rejects.
    let _ = arguments(&audio_only_copy_plan(Container::Mp4), Inputs::PerPiece);
}

#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "never both")]
fn a_plan_that_encodes_and_copies_its_audio_trips_the_debug_assertion() {
    let mut plan = copy_plan(Container::Mp4);
    plan.audio = fixture_plan(1).audio;
    let _ = arguments(&plan, Inputs::PerPiece);
}

#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "a copy with video writes to the pipe")]
fn a_copy_with_video_into_the_file_trips_the_debug_assertion() {
    // The file of a copy holds the audio alone. With video, the encoder writes the file.
    let _ = copy_to_file(&copy_plan(Container::Mp4));
}

#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "one segment only")]
fn a_copy_of_two_segments_trips_the_debug_assertion() {
    let mut plan = copy_plan(Container::Mp4);
    plan.segments = video_only_plan(2, Container::Mp4).segments;
    let _ = copy_process(&plan);
}

#[test]
fn a_plan_that_copies_no_audio_has_no_copy_command() {
    for plan in [fixture_plan(1), video_only_plan(1, Container::Mp4)] {
        assert_eq!(build_copy_arguments(&plan, CopyOutput::Pipe), None);
        assert_eq!(
            build_copy_arguments(&plan, CopyOutput::File(Path::new(OUTPUT))),
            None
        );
    }
}

#[test]
fn the_time_of_a_copy_renders_a_zero_and_truncates_as_a_seek() {
    assert_eq!(render_time(Rational::new(0, 1).unwrap()), "0");
    assert_eq!(render_time(Rational::new(1, 3_000_000).unwrap()), "0");
    assert_eq!(render_time(Rational::new(58, 5).unwrap()), "11.6");
    assert_eq!(
        render_time(Rational::new(1001, 30_000).unwrap()),
        "0.033366"
    );
}
