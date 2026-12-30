//! The inputs of a command: their order, their seeks and the slices of an FLV.

use super::*;

#[test]
fn every_input_that_a_graph_reads_is_on_the_command_line_of_its_process() {
    // For both processes and both layouts of the inputs, the graph reads exactly the inputs of the source on
    // its command line. The pipe is the last input of the encoder, and only its map reads it.
    let input_count = |arguments: &[String]| arguments.iter().filter(|a| *a == "-i").count();
    let read = |graph: &str| -> std::collections::BTreeSet<usize> {
        graph
            .split('[')
            .filter_map(|label| label.split_once(':'))
            .filter_map(|(input, _)| input.parse().ok())
            .collect()
    };
    for count in 1..=3 {
        let plan = fixture_plan(count);
        for shape in [Inputs::PerPiece, Inputs::PerSource] {
            let graph = encoder_graph(&plan, shape);
            let encoder = build_arguments(&plan, shape, GRAPH, Path::new(OUTPUT));
            let sources = input_count(&encoder) - 1;
            assert_eq!(read(&graph), (0..sources).collect(), "{count} {shape:?}");
            assert!(encoder.contains(&format!("{sources}:a")), "{encoder:?}");

            let graph = build_audio_graph(&plan, shape);
            let audio = build_audio_arguments(&plan, shape, AUDIO_GRAPH);
            assert_eq!(read(&graph), (0..input_count(&audio)).collect());
            assert_eq!(input_count(&audio), sources, "{count} {shape:?}");
        }
    }
}

#[test]
fn gives_every_segment_its_own_seeked_input_when_each_piece_has_one() {
    // Three inputs, three seeks, and the source path written three times -- the cost that
    // `MAX_EXPORT_INPUTS` bounds at a high segment count (ADR 055). One `-copyts` covers all
    // three inputs (ADR 014 measurement 18), so it appears once, ahead of the first.
    assert_eq!(
        arguments(&fixture_plan(3), Inputs::PerPiece),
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
            "-ss",
            "15",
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
            "3:a",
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
fn the_single_input_shape_opens_the_source_once_and_seeks_to_the_earliest_segment() {
    // The one seek is 5, from fixture element 1, and not 6.6, from element 0. Element 1
    // starts earlier in the source than element 0 while appearing after it in concat
    // order, so a builder that reused `segments[0].seek_seconds` would seek 1.6 s past
    // material element 1 still needs, and would export a truncated segment with no error
    // anywhere.
    assert_eq!(
        arguments(&fixture_plan(3), Inputs::PerSource),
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
            "aac",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
            "/export/.out.mp4.tmp-4242-0",
        ]
    );
}

/// The fixture plan of three segments with an FLV input of a source of 212700000 bytes, with a
/// slice for each input of `shape`. Element 1 starts first, as in the fixture.
fn flv_plan(shape: Inputs) -> ExportPlan {
    let mut plan = fixture_plan(3);
    plan.sources[0].path = PathBuf::from("/media/live.flv");
    let offsets: &[u64] = match shape {
        Inputs::PerPiece => &[9_000_000, 4_000_000, 30_000_000],
        Inputs::PerSource => &[4_000_000],
    };
    plan.sources[0].flv_input = Some(FlvInput::with_one_head(0, 212_700_000, offsets));
    plan
}

#[test]
fn an_flv_input_opens_each_slice_with_the_concat_protocol_and_no_seek() {
    // FFmpeg runs in the work directory, which holds the head, so each input names the head
    // by its file name. The slices start at the keyframes that the reader located, so no
    // input carries `-ss`, and `-copyts` keeps the timestamps that the `trim` boundaries use.
    assert_eq!(
        input_arguments(&flv_plan(Inputs::PerPiece), Inputs::PerPiece),
        vec![
            "-i",
            "concat:h0.flv|subfile,,start,9000000,end,212700000,,:/media/live.flv",
            "-i",
            "concat:h0.flv|subfile,,start,4000000,end,212700000,,:/media/live.flv",
            "-i",
            "concat:h0.flv|subfile,,start,30000000,end,212700000,,:/media/live.flv",
            "-f",
            "wav",
            "-i",
            "pipe:0",
        ]
    );
}

#[test]
fn the_single_flv_input_opens_the_one_slice() {
    assert_eq!(
        input_arguments(&flv_plan(Inputs::PerSource), Inputs::PerSource),
        vec![
            "-i",
            "concat:h0.flv|subfile,,start,4000000,end,212700000,,:/media/live.flv",
            "-f",
            "wav",
            "-i",
            "pipe:0",
        ]
    );
}

#[test]
fn the_audio_process_opens_the_same_flv_slices_as_the_encoder() {
    let inputs = |arguments: &[String]| -> Vec<String> {
        arguments
            .windows(2)
            .filter(|pair| pair[0] == "-i" && pair[1] != "pipe:0")
            .map(|pair| pair[1].clone())
            .collect()
    };
    for shape in [Inputs::PerPiece, Inputs::PerSource] {
        let plan = flv_plan(shape);
        let audio = build_audio_arguments(&plan, shape, AUDIO_GRAPH);
        assert!(!audio.iter().any(|argument| argument == "-ss"), "{audio:?}");
        assert_eq!(
            inputs(&audio),
            inputs(&arguments(&plan, shape)),
            "{shape:?}"
        );
    }
}

#[test]
fn a_segment_whose_seek_clamped_to_none_carries_no_ss_at_all() {
    // ADR 014 measurement 7: the trailing `-ss 0` idiom is a workaround for ffmpeg before
    // 2.1 and has no effect on any build a user can install today. The absence of the flag
    // is the spelling of a zero seek, so the second input group here opens with `-copyts`
    // and goes straight to `-i`.
    let mut plan = fixture_plan(2);
    plan.segments[1].seek_seconds = None;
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
            "2:a",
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
fn a_plan_whose_earliest_seek_clamped_opens_the_single_input_with_no_ss() {
    // `input_seek_seconds` returns `None` when the earliest segment by `in_pts`
    // clamped, and the one input group must then carry no `-ss` either.
    let mut plan = fixture_plan(3);
    plan.segments[1].seek_seconds = None;
    let arguments = arguments(&plan, Inputs::PerSource);
    assert_eq!(
        arguments,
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
fn a_positive_seek_renders_as_an_exact_decimal_and_never_lands_later() {
    // Every case is an exact rational, rendered without floating point. The pair that
    // matters is the one that does not terminate: 2/3 must render 0.666666 and never
    // 0.666667, because rounding to nearest would place the seek *after* the requested
    // instant, and ADR 014 measurement 9 is about exactly that failure -- a seek that
    // lands late removes frames the output needs, and `trim` cannot recover them.
    //
    // The name says *positive* because the guarantee is one-sided. Truncation toward zero
    // renders -2/3 as -0.666666, which is later than the value asked for. `build_plan`
    // keeps a seek only when `raw_seek.num() > 0`, so no plan can carry a negative one; the
    // two cases below pin what the total function does with one, not a property to rely on.
    for (num, den, expected) in [
        (33_i64, 5_i64, Some("6.6")),
        (5, 1, Some("5")),
        (15, 1, Some("15")),
        (1, 3, Some("0.333333")),
        (2, 3, Some("0.666666")),
        // 1/12800 is 0.000078125 exactly: three digits past ffmpeg's own resolution.
        (1, 12_800, Some("0.000078")),
        (36_000, 1, Some("36000")),
        (-8, 1, Some("-8")),
        // Toward zero, which for a negative value is toward *later*. Unreachable from a
        // plan; see the comment above.
        (-2, 3, Some("-0.666666")),
        // Under one microsecond: no flag at all, never `-ss 0`.
        (1, 1_000_000_000, None),
        (-1, 1_000_000_000, None),
    ] {
        let seek = Rational::new(num, den).expect("the fixture rational is valid");
        assert_eq!(
            render_seek(seek).as_deref(),
            expected,
            "rendering {num}/{den}"
        );
    }
}

#[test]
fn an_ntsc_plan_carries_the_exact_rational_frame_rate_and_a_truncated_seek() {
    // The real graph, not the sentinel: an NTSC rate reaches ffmpeg as 30000/1001 (ADR
    // 002), never as a rounded 29.97, and the whole graph goes into the graph file that the
    // command names (ADR 055). The seek is 1/3 s -- 160000/30000 - 5 -- which has no finite
    // decimal, so it renders truncated at ffmpeg's microsecond resolution and lands
    // marginally early.
    //
    // The `aformat=r=48000` at the head of the audio chain is the graph builder's input
    // pin, and this test is the one place in this module that shows it. It exists because
    // of the `-ss` above: ADR 014 measurement 17 found that a seeked input reports the rate
    // the graph negotiates for its *output*, so without the pin `atrim` would read the
    // plan's source-rate ticks in the wrong unit. A 48000 Hz fixture cannot show the fault
    // -- the two rates agree -- so `graph::tests::audio` owns that test; this one only pins
    // the graph beside the command that names its file.
    let mut plan = fixture_plan(1);
    video_mut(&mut plan).timing = OutputTiming::ConstantFrameRate(
        Rational::new(30_000, 1_001).expect("30000/1001 is a valid rate"),
    );
    plan.sources[0].audio.as_mut().unwrap().sample_rate = 48_000;
    plan.segments[0] = segment(160_000, 190_030, 256_000, 304_048, Rational::new(1, 3));
    plan.segments[0].frames = Some(30);
    video_mut(&mut plan).expected_frames = Some(30);
    plan.total_duration = Rational::new(1_001, 1_000).expect("1.001 is a valid duration");

    assert_eq!(
        build_filter_graph(&plan, Inputs::PerPiece),
        concat!(
            "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
            "[v0][a0]concat=n=1:v=1:a=1[vc][a];",
            "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=30[v0];",
            "[0:1]trim=start_pts=156800:end_pts=190030,setpts=PTS-160000,",
            "format=yuv420p,fps=30000/1001[f0];",
            "[0:2]aformat=r=48000,atrim=start_pts=256000:end_pts=304048,",
            "asetpts=PTS-256000,aresample=48000:first_pts=0,",
            "apad=whole_len=48048,asetpts=N,aformat=f=fltp:r=48000:cl=stereo[a0]",
        )
    );
    assert_eq!(
        build_arguments(&plan, Inputs::PerPiece, GRAPH, Path::new(OUTPUT)),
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
            "0.333333",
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

// -- several sources (ADR 053) ----------------------------------------------------------

/// The fixture plan of three pieces with piece 1 from a second source, which has no audio
/// stream and an FLV input when `flv` holds. Pieces 0 and 2 stay pieces of the first source.
fn two_source_plan(flv: bool) -> ExportPlan {
    let mut plan = fixture_plan(3);
    let mut second = source_at("/media/second.flv", 0, 1, 44_100);
    second.audio = None;
    if flv {
        second.flv_input = Some(FlvInput::with_one_head(1, 212_700_000, &[4_000_000]));
    }
    plan.sources.push(second);
    plan.segments[1].source = 1;
    plan.segments[1].audio_in_tick = Some(0);
    plan.segments[1].audio_out_tick = Some(14_400);
    plan
}

#[test]
fn each_piece_opens_its_own_source_and_the_audio_process_only_the_pieces_it_reads() {
    let plan = two_source_plan(false);
    assert!(plan.separate_audio_process());
    // The encoder reads the video of every piece: one input for each, from its own source.
    assert_eq!(
        input_arguments(&plan, Inputs::PerPiece),
        [
            "-ss",
            "6.6",
            "-i",
            SOURCE,
            "-ss",
            "5",
            "-i",
            "/media/second.flv",
            "-ss",
            "15",
            "-i",
            SOURCE,
            "-f",
            "wav",
            "-i",
            "pipe:0",
        ]
    );
    // One input for each source, in the order of its first piece, seeked for the earliest
    // of its pieces: 6.6 s for pieces 0 and 2 of the first source.
    assert_eq!(
        input_arguments(&plan, Inputs::PerSource),
        [
            "-ss",
            "6.6",
            "-i",
            SOURCE,
            "-ss",
            "5",
            "-i",
            "/media/second.flv",
            "-f",
            "wav",
            "-i",
            "pipe:0",
        ]
    );
    // The audio process reads no input for the piece of the source without audio.
    let audio = |shape: Inputs| {
        let all = build_audio_arguments(&plan, shape, AUDIO_GRAPH);
        let start = all.iter().position(|a| a == "-copyts").unwrap() + 1;
        let end = all.iter().position(|a| a == "-/filter_complex").unwrap();
        all[start..end].to_vec()
    };
    assert_eq!(
        audio(Inputs::PerPiece),
        ["-ss", "6.6", "-i", SOURCE, "-ss", "15", "-i", SOURCE]
    );
    assert_eq!(audio(Inputs::PerSource), ["-ss", "6.6", "-i", SOURCE]);
}

#[test]
fn an_input_opens_the_slice_of_its_own_source() {
    // The second source has one input, so its one slice belongs to it, and its head has the
    // index of the second source.
    let mut plan = two_source_plan(true);
    let slice = "concat:h1.flv|subfile,,start,4000000,end,212700000,,:/media/second.flv";
    assert_eq!(
        input_arguments(&plan, Inputs::PerPiece)[4..6],
        ["-i", slice]
    );
    assert_eq!(
        input_arguments(&plan, Inputs::PerSource)[4..6],
        ["-i", slice]
    );
    // The last input is the second one of the first source.
    let offsets = [9_000_000, 30_000_000];
    plan.sources[0].flv_input = Some(FlvInput::with_one_head(0, 212_700_000, &offsets));
    let opened = |start| {
        let head = format!("concat:h0.flv|subfile,,start,{start},end,212700000");
        format!("{head},,:{SOURCE}")
    };
    assert_eq!(
        input_arguments(&plan, Inputs::PerPiece)[..6],
        [
            "-i",
            &opened(9_000_000),
            "-i",
            slice,
            "-i",
            &opened(30_000_000)
        ]
    );
}
