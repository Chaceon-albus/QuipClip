//! The stand-ins of the two processes, and the silence that a graph generates.

use super::*;

#[test]
fn the_encoder_of_a_separate_audio_process_places_its_video_against_stand_in_silence() {
    // The graph of one process, with each audio chain replaced by the silence of its planned
    // length, from no input. No chain reads stream 2.
    let plan = fixture_plan(2);
    assert!(plan.separate_audio_process());
    assert_eq!(
        build_video_graph(&plan, Inputs::PerPiece),
        concat!(
            "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
            "[v0][pa0][v1][pa1]concat=n=2:v=1:a=1[vc][pa];",
            "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
            "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v1];",
            "[0:1]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
            "format=yuv420p,fps=25/1[f0];",
            "anullsrc=r=44100:cl=mono,atrim=end_sample=10584,aformat=f=fltp:r=48000[pa0];",
            "[1:1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
            "format=yuv420p,fps=25/1[f1];",
            "anullsrc=r=44100:cl=mono,atrim=end_sample=21168,aformat=f=fltp:r=48000[pa1];",
            "[pa]anullsink",
        )
    );
    assert_eq!(
        build_video_graph(&plan, Inputs::PerSource),
        concat!(
            "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
            "[v0][pa0][v1][pa1]concat=n=2:v=1:a=1[vc][pa];",
            "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
            "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v1];",
            "[0:1]split=2[sv0][sv1];",
            "[sv0]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
            "format=yuv420p,fps=25/1[f0];",
            "anullsrc=r=44100:cl=mono,atrim=end_sample=10584,aformat=f=fltp:r=48000[pa0];",
            "[sv1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
            "format=yuv420p,fps=25/1[f1];",
            "anullsrc=r=44100:cl=mono,atrim=end_sample=21168,aformat=f=fltp:r=48000[pa1];",
            "[pa]anullsink",
        )
    );
}

#[test]
fn the_audio_process_pads_every_chain_against_a_stand_in_video_of_the_planned_frames() {
    // The graph of one process, with each video chain replaced by the planned number of
    // frames at the output rate, from no input, and every audio chain cut to its length.
    let plan = fixture_plan(2);
    assert_eq!(
        build_audio_graph(&plan, Inputs::PerPiece),
        concat!(
            "color=s=2x2:r=25/1,trim=end_frame=6[pv0];",
            "[0:2]aformat=r=44100,atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
            "aresample=44100:first_pts=0,apad=whole_len=10584,atrim=end_sample=10584,",
            "asetpts=N,aformat=f=fltp:r=48000:cl=stereo[a0];",
            "color=s=2x2:r=25/1,trim=end_frame=12[pv1];",
            "[1:2]aformat=r=44100,atrim=start_pts=441000:end_pts=462168,asetpts=PTS-441000,",
            "aresample=44100:first_pts=0,apad=whole_len=21168,atrim=end_sample=21168,",
            "asetpts=N,aformat=f=fltp:r=48000:cl=stereo[a1];",
            "[pv0][a0][pv1][a1]concat=n=2:v=1:a=1[pv][a]",
        )
    );
    assert_eq!(
        build_audio_graph(&plan, Inputs::PerSource),
        concat!(
            "[0:2]aformat=r=44100,asplit=2[sa0][sa1];",
            "color=s=2x2:r=25/1,trim=end_frame=6[pv0];",
            "[sa0]atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
            "aresample=44100:first_pts=0,apad=whole_len=10584,atrim=end_sample=10584,",
            "asetpts=N,aformat=f=fltp:r=48000:cl=stereo[a0];",
            "color=s=2x2:r=25/1,trim=end_frame=12[pv1];",
            "[sa1]atrim=start_pts=441000:end_pts=462168,asetpts=PTS-441000,",
            "aresample=44100:first_pts=0,apad=whole_len=21168,atrim=end_sample=21168,",
            "asetpts=N,aformat=f=fltp:r=48000:cl=stereo[a1];",
            "[pv0][a0][pv1][a1]concat=n=2:v=1:a=1[pv][a]",
        )
    );
}

#[test]
fn the_stand_ins_take_the_exact_rates_and_lengths_of_the_plan() {
    // An NTSC rate renders as its exact fraction in the stand-in video, as in `fps`, and the
    // stand-in silence converts from the source rate to the output rate of the plan.
    let mut plan = fixture_plan(1);
    video_mut(&mut plan).timing =
        OutputTiming::ConstantFrameRate(Rational::new(30_000, 1_001).unwrap());
    plan.segments[0].frames = Some(7);
    plan.audio.as_mut().unwrap().output_sample_rate = 32_000;
    let audio = build_audio_graph(&plan, Inputs::PerPiece);
    assert!(
        audio.starts_with("color=s=2x2:r=30000/1001,trim=end_frame=7[pv0];"),
        "{audio}"
    );
    let video = build_video_graph(&plan, Inputs::PerPiece);
    assert!(
        video.contains(
            "anullsrc=r=44100:cl=mono,atrim=end_sample=10584,aformat=f=fltp:r=32000[pa0]"
        ),
        "{video}"
    );
}

/// The three pieces of the fixture with these lengths in samples and counts of frames, from a
/// source of 48000 Hz to an output at `rate`.
fn plan_of_lengths(pieces: [(i64, u64); 3], rate: (i64, i64)) -> ExportPlan {
    let mut plan = fixture_plan(3);
    stream_mut(&mut plan).sample_rate = 48_000;
    for (segment, (samples, frames)) in plan.segments.iter_mut().zip(pieces) {
        segment.audio_out_tick = segment.audio_in_tick.map(|tick| tick + samples);
        segment.frames = Some(frames);
    }
    let rate = Rational::new(rate.0, rate.1).unwrap();
    video_mut(&mut plan).timing = OutputTiming::ConstantFrameRate(rate);
    plan
}

#[test]
fn only_a_longer_video_in_front_of_a_piece_without_frames_counts() {
    // ADR 102. `None` is a piece that changes nothing in the graphs.
    let film = (24, 1);
    let exact = |rate: (i64, i64)| Rational::new(rate.0, rate.1).unwrap();
    for (pieces, rate, wanted) in [
        // 4 frames are 8000 samples.
        ([(7_680, 4), (960, 0), (1_920, 1)], film, Some(166_667)),
        ([(7_680, 4), (960, 0), (960, 0)], film, Some(166_667)),
        ([(7_680, 4), (960, 1), (960, 0)], film, None),
        // A video that is not longer: 2 frames are 4000 samples.
        ([(4_800, 2), (960, 0), (1_920, 1)], film, None),
        ([(8_000, 4), (960, 0), (1_920, 1)], film, None),
        // `concat` rounds less than half a sample to none: 4 frames are 6406.4 samples.
        (
            [(6_405, 4), (960, 0), (1_920, 1)],
            (30_000, 1_001),
            Some(133_467),
        ),
        ([(6_406, 4), (960, 0), (1_920, 1)], (30_000, 1_001), None),
        // For `concat`, one frame has no length.
        ([(960, 1), (960, 0), (1_920, 1)], film, None),
    ] {
        let plan = plan_of_lengths(pieces, rate);
        let rate = exact(rate);
        assert_eq!(video_end_to_wait_for(&plan, 0, rate), wanted, "{pieces:?}");
        assert_eq!(
            needs_a_frame(&plan, 1, rate),
            wanted.is_some(),
            "{pieces:?}"
        );
        assert!(!needs_a_frame(&plan, 0, rate) && !needs_a_frame(&plan, 2, rate));
        assert_eq!(waits_for_a_frame(&plan), wanted.is_some(), "{pieces:?}");
    }
    // `color` gives 24 fps for this rate, and only that video is longer than the audio.
    let near = (2_400_001, 100_000);
    let mut plan = plan_of_lengths([(2_879_999, 1_440), (800, 0), (48_000, 24)], near);
    assert!(!waits_for_a_frame(&plan));
    let audio = build_audio_graph(&plan, Inputs::PerPiece);
    assert!(audio.contains("trim=end_frame=1[pv1]"), "{audio}");
    plan.kept_silence_waits = true;
    assert!(!build_video_graph(&plan, Inputs::PerPiece).contains("asettb"));
    // It gives 60 fps for this one. After three hours, both videos are still shorter.
    let pieces = [(518_400_400, 648_000), (400, 0), (48_000, 60)];
    let plan = plan_of_lengths(pieces, (59_999_999, 1_000_000));
    assert!(!waits_for_a_frame(&plan));
    let audio = build_audio_graph(&plan, Inputs::PerPiece);
    assert!(audio.contains("trim=end_frame=0[pv1]"), "{audio}");
    // 2 frames are 160 samples of 48 kHz, or 26.7 of 8 kHz. For 27 samples, FFmpeg gives only 24.
    // At 480 fps, they are 200 samples of 48 kHz, and a conversion of 228 samples loses none.
    for (pieces, rate, output_rate, wanted) in [
        ([(162, 2), (48, 0), (960, 6)], (600, 1), 48_000, None),
        ([(162, 2), (48, 0), (960, 6)], (600, 1), 8_000, Some(3_334)),
        ([(228, 2), (44, 0), (4_800, 48)], (480, 1), 44_100, None),
    ] {
        let mut plan = plan_of_lengths(pieces, rate);
        plan.audio.as_mut().unwrap().output_sample_rate = output_rate;
        let end = video_end_to_wait_for(&plan, 0, exact(rate));
        assert_eq!(end, wanted, "{pieces:?} {output_rate}");
    }
    // The last piece has none behind it, and a graph without video has no such frame.
    let mut plan = plan_of_lengths([(960, 0), (960, 0), (7_680, 4)], film);
    assert!(!waits_for_a_frame(&plan));
    plan = plan_of_lengths([(7_680, 4), (960, 0), (960, 0)], film);
    assert!(waits_for_a_frame(&plan));
    plan.video = None;
    assert!(!waits_for_a_frame(&plan));
}

#[test]
fn a_conversion_never_gives_less_than_the_calculated_samples() {
    // The last number is the count of FFmpeg.
    for (samples, from, to, calculated, real) in [
        (24, 48_000, 44_100, 0, 0),
        (25, 48_000, 44_100, 0, 19),
        (132, 48_000, 8_000, 0, 0),
        (24, 48_000, 46_080, 0, 0),
        (28, 48_000, 39_450, 0, 0),
        (26, 192_000, 182_353, 19, 20),
        (28, 32_000, 29_097, 21, 21),
        (156, 48_000, 8_000, 22, 23),
        (36, 32_000, 24_980, 25, 25),
        (192, 48_000, 8_000, 31, 32),
        (31, 8_000, 48_000, 180, 186),
        (228, 48_000, 44_100, 209, 210),
        (24, 48_000, 48_000, 24, 24),
    ] {
        let found = converted_samples(samples, from, to);
        assert_eq!(found, calculated, "{samples} {from} {to}");
        assert!(found <= real, "{samples} {from} {to}");
    }
}

#[test]
fn a_large_fraction_gets_the_rate_that_ffmpeg_gives_to_color() {
    // The answers of FFmpeg 4.4, 6.1, 7.1 and 9.1, which agree.
    for (rate, wanted) in [
        ((30_000, 1_001), (30_000, 1_001)),
        ((2_399_999, 100_000), (24, 1)),
        ((60_000_029, 1_000_000), (60, 1)),
        ((1_234_567_890, 20_576_131), (60, 1)),
        ((1_001_001, 40_040), (1_000_976, 40_039)),
        ((17_990_000, 600_601), (981_331, 32_762)),
    ] {
        let [rate, wanted] = [rate, wanted].map(|(num, den)| Rational::new(num, den).unwrap());
        assert_eq!(rate_of_color(rate), wanted, "{rate:?}");
    }
}

#[test]
fn concat_has_no_silence_to_write_in_front_of_a_piece_without_frames() {
    // ADR 102. Only the two stand-ins change. The chains that make the output stay.
    let mut waits = plan_of_lengths([(7_680, 4), (960, 0), (1_920, 1)], (24, 1));
    let chain = |graph: &str, label: &str| -> String {
        let mut chains = graph.split(';').filter(|chain| chain.ends_with(label));
        chains.next().unwrap().to_owned()
    };
    // With an FFmpeg that has no such fault, the encoder keeps its graph.
    let encoder = build_video_graph(&waits, Inputs::PerPiece);
    assert_eq!(
        chain(&encoder, "[pa0]"),
        "anullsrc=r=48000:cl=mono,atrim=end_sample=7680,aformat=f=fltp:r=48000[pa0]"
    );
    waits.kept_silence_waits = true;
    let encoder = build_video_graph(&waits, Inputs::PerPiece);
    assert_eq!(
        chain(&encoder, "[pa0]"),
        "anullsrc=r=48000:cl=mono,atrim=end_sample=7680,aformat=f=fltp:r=48000,\
         asettb=1/1000000,asetpts='max(PTS,166667-round(NB_SAMPLES*1000000/48000))'[pa0]"
    );
    assert_eq!(
        chain(&encoder, "[pa1]"),
        "anullsrc=r=48000:cl=mono,atrim=end_sample=960,aformat=f=fltp:r=48000[pa1]"
    );
    assert!(chain(&encoder, "[v1]").ends_with("trim=end_frame=0[v1]"));
    let audio = build_audio_graph(&waits, Inputs::PerPiece);
    for (label, frames) in [("[pv0]", 4), ("[pv1]", 1), ("[pv2]", 1)] {
        let wanted = format!("color=s=2x2:r=24/1,trim=end_frame={frames}{label}");
        assert_eq!(chain(&audio, label), wanted);
    }
    // The same pieces in another order have the graphs of before.
    let mut ends = plan_of_lengths([(960, 0), (7_680, 4), (1_920, 1)], (24, 1));
    ends.kept_silence_waits = true;
    assert!(!build_video_graph(&ends, Inputs::PerPiece).contains("asettb"));
    let audio = build_audio_graph(&ends, Inputs::PerPiece);
    assert!(audio.contains("trim=end_frame=0[pv0]"), "{audio}");
}

#[test]
fn a_plan_of_silence_can_have_the_two_graphs_with_the_stand_ins() {
    // ADR 102. The graph of one process has no stand-ins, so it stays as it is.
    let silent = |pieces, rate| {
        let mut plan = plan_of_lengths(pieces, rate);
        stream_mut(&mut plan).silence_layout = Some("stereo".to_owned());
        assert!(!plan.reads_audio_stream() && !plan.separate_audio_process());
        plan
    };
    let waits = [(7_680, 4), (960, 0), (1_920, 1)];
    assert!(!waits_for_a_frame(&silent(
        [(7_680, 4), (1_920, 1), (960, 0)],
        (24, 1)
    )));
    let mut plan = silent(waits, (24, 1));
    assert!(waits_for_a_frame(&plan));
    let graph = build_filter_graph(&plan, Inputs::PerPiece);
    assert!(graph.contains("trim=end_frame=0[v1]") && !graph.contains("asettb"));
    plan.kept_silence_waits = true;
    assert!(plan.separate_audio_process());
    assert!(build_video_graph(&plan, Inputs::PerPiece).contains("asettb"));
    // `color` gives 24 fps for this rate. The video of one process has the exact rate, so the
    // stand-in for it has the exact rate too.
    let rate = (2_400_001, 100_000);
    plan = silent(waits, rate);
    plan.kept_silence_waits = true;
    let audio = build_audio_graph(&plan, Inputs::PerPiece);
    let exact = "color=s=2x2:r=2400001/100000,fps=2400001/100000,trim=end_frame=4[pv0];";
    assert!(audio.starts_with(exact), "{audio}");
    let audio = build_audio_graph(&plan_of_lengths(waits, rate), Inputs::PerPiece);
    assert!(audio.starts_with("color=s=2x2:r=2400001/100000,trim=end_frame=4[pv0];"));
}

#[test]
fn a_chain_whose_input_keeps_the_graph_has_one_scaler() {
    // ADR 102. The scaler of the fit step converts each picture already.
    let mut plan = fixture_plan(2);
    let before = build_video_graph(&plan, Inputs::PerPiece);
    plan.segments[1].keeps_graph = true;
    let scaler = ",scale=flags=lanczos+accurate_rnd+full_chroma_int,format=yuv420p,";
    let (first, second) = before.split_at(before.rfind(",format=yuv420p,").unwrap());
    assert!(first.contains(",format=yuv420p,") && second.contains("[f1]"));
    assert_eq!(
        build_video_graph(&plan, Inputs::PerPiece),
        format!("{first}{}", second.replace(",format=yuv420p,", scaler))
    );
    fit_to(&mut plan, 1280, 720);
    let kept = build_video_graph(&plan, Inputs::PerPiece);
    plan.segments[1].keeps_graph = false;
    assert_eq!(kept, build_video_graph(&plan, Inputs::PerPiece));
}

#[test]
fn a_plan_without_video_or_with_silence_has_no_separate_audio_process() {
    let mut audio_only = fixture_plan(1);
    audio_only.video = None;
    let mut video_only = fixture_plan(1);
    video_only.audio = None;
    for plan in [audio_only, video_only, plan_with_silence(1, "stereo")] {
        assert!(!plan.separate_audio_process());
    }
}

#[test]
fn a_stream_without_packets_generates_the_silence_of_each_segment_from_no_input() {
    // Each chain generates its length at the source rate and ends in the format of every
    // other chain. No chain reads stream 2, and the last chain needs no pad of its own.
    let graph = build_filter_graph(&plan_with_silence(2, "stereo"), Inputs::PerPiece);
    assert_eq!(
        graph,
        concat!(
            "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
            "[v0][a0][v1][a1]concat=n=2:v=1:a=1[vc][a];",
            "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
            "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v1];",
            "[0:1]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
            "format=yuv420p,fps=25/1[f0];",
            "anullsrc=r=44100:cl=stereo,atrim=end_sample=10584,",
            "aformat=f=fltp:r=48000:cl=stereo[a0];",
            "[1:1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
            "format=yuv420p,fps=25/1[f1];",
            "anullsrc=r=44100:cl=stereo,atrim=end_sample=21168,",
            "aformat=f=fltp:r=48000:cl=stereo[a1]",
        )
    );
}

#[test]
fn a_single_input_of_a_stream_without_packets_splits_only_the_video() {
    let graph = build_filter_graph(&plan_with_silence(2, "5.1(side)"), Inputs::PerSource);
    assert_eq!(
        graph,
        concat!(
            "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
            "[v0][a0][v1][a1]concat=n=2:v=1:a=1[vc][a];",
            "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
            "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v1];",
            "[0:1]split=2[sv0][sv1];",
            "[sv0]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
            "format=yuv420p,fps=25/1[f0];",
            "anullsrc=r=44100:cl=5.1(side),atrim=end_sample=10584,",
            "aformat=f=fltp:r=48000:cl=stereo[a0];",
            "[sv1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
            "format=yuv420p,fps=25/1[f1];",
            "anullsrc=r=44100:cl=5.1(side),atrim=end_sample=21168,",
            "aformat=f=fltp:r=48000:cl=stereo[a1]",
        )
    );
}

#[test]
fn the_silence_of_an_audio_only_plan_ends_each_chain_at_its_length() {
    // `build_plan` refuses an audio-only export of a stream without packets. The graph still
    // renders a hand-built one with one chain for each segment and nothing else.
    let mut plan = plan_with_silence(2, "mono");
    plan.video = None;
    let graph = build_filter_graph(&plan, Inputs::PerPiece);
    assert_eq!(
        graph,
        concat!(
            "anullsrc=r=44100:cl=mono,atrim=end_sample=10584,",
            "aformat=f=fltp:r=48000:cl=stereo[a0];",
            "anullsrc=r=44100:cl=mono,atrim=end_sample=21168,",
            "aformat=f=fltp:r=48000:cl=stereo[a1];",
            "[a0][a1]concat=n=2:v=0:a=1[a]",
        )
    );
}

#[test]
fn a_short_piece_without_video_gets_silence_behind_it_before_its_rate_changes() {
    // ADR 109: 63 samples at 44100 Hz are 68.57 at 48000 Hz.
    let mut plan = fixture_plan(2);
    plan.video = None;
    plan.segments[0].audio_out_tick = Some(511_560 + 63);
    assert_eq!(
        build_filter_graph(&plan, Inputs::PerPiece),
        concat!(
            "[0:2]aformat=r=44100,atrim=start_pts=511560:end_pts=511623,asetpts=PTS-511560,",
            "aresample=44100:first_pts=0,",
            "apad=whole_len=44163,asetpts=N,aresample=48000,atrim=end_sample=69,",
            "aformat=f=fltp:r=48000:cl=stereo[a0];",
            "[1:2]aformat=r=44100,atrim=start_pts=441000:end_pts=462168,asetpts=PTS-441000,",
            "aresample=44100:first_pts=0,apad=whole_len=21168,asetpts=N,",
            "aformat=f=fltp:r=48000:cl=stereo[a1];",
            "[a0][a1]concat=n=2:v=0:a=1[a]",
        )
    );
    // The silence of a stream without packets.
    stream_mut(&mut plan).silence_layout = Some("mono".to_owned());
    let graph = build_filter_graph(&plan, Inputs::PerPiece);
    let silence = "anullsrc=r=44100:cl=mono,atrim=end_sample=63,apad=whole_len=44163,asetpts=N,\
                   aresample=48000,atrim=end_sample=69,aformat=f=fltp:r=48000:cl=stereo[a0];";
    assert!(graph.starts_with(silence), "{graph}");
    // A graph with video has no such end, also for its last piece.
    let mut plan = fixture_plan(1);
    plan.segments[0].audio_out_tick = Some(511_560 + 63);
    let graph = build_filter_graph(&plan, Inputs::PerPiece);
    assert!(
        graph.contains("apad=whole_len=63,asetpts=N,aformat="),
        "{graph}"
    );
}

#[test]
fn a_piece_without_video_is_short_below_64_samples_at_one_of_its_rates() {
    let end = |length: i64, from: u32, to: u32| {
        ChainEnd::without_video((1_000, 1_000 + length), from, to).filters(1_000, 1_000 + length)
    };
    let padded = |length: i64| format!(",apad=whole_len={length},asetpts=N");
    // 64 samples at 8000 Hz are 384 at 48000 Hz.
    assert_eq!(end(64, 8_000, 48_000), padded(64));
    assert_eq!(end(384, 48_000, 8_000), padded(384));
    for (length, from, to, whole, samples) in [
        (63, 8_000, 48_000, 8_063, 378),
        (383, 48_000, 8_000, 48_383, 64),
        // A half sample goes up, and less than a half still gives one sample.
        (3, 16_000, 8_000, 16_003, 2),
        (1, 192_000, 8_000, 192_001, 1),
        // One second has fewer than 64 samples at one of the rates.
        (1, 20, 48_000, 65, 2_400),
        (1, 48_000, 50, 61_441, 1),
    ] {
        let short =
            format!(",apad=whole_len={whole},asetpts=N,aresample={to},atrim=end_sample={samples}");
        assert_eq!(end(length, from, to), short);
    }
    // One rate needs no conversion.
    assert_eq!(end(1, 48_000, 48_000), padded(1));
}

#[test]
fn a_short_piece_with_a_cut_ends_behind_the_join_of_its_parts() {
    // 60 samples at 44100 Hz are 65 at 48000 Hz. The cut has 30 of them.
    let mut plan = fixture_plan(1);
    plan.video = None;
    cut_segment(&mut plan, 0, (1_000, 1_060), &[(1_010, 1_040)]);
    let graph = build_filter_graph(&plan, Inputs::PerPiece);
    let parts = concat!(
        "[p0_0]atrim=end_sample=10,apad=whole_len=40[q0_0];",
        "[p0_1]atrim=start_sample=10,apad=whole_len=20,asetpts=N[q0_1];",
        "[q0_0][q0_1]concat=n=2:v=0:a=1,asettb=1/44100,asetpts=N,",
        "apad=whole_len=44160,asetpts=N,aresample=48000,atrim=end_sample=65,",
        "aformat=f=fltp:r=48000:cl=stereo[a0];",
    );
    assert!(graph.contains(parts), "{graph}");
    // At one rate, the piece needs no such end.
    plan.audio.as_mut().unwrap().output_sample_rate = 44_100;
    let graph = build_filter_graph(&plan, Inputs::PerPiece);
    assert!(!graph.contains("aresample=48000"), "{graph}");
    assert!(
        graph.contains(",asetpts=N,aformat=f=fltp:r=44100"),
        "{graph}"
    );
}

#[test]
fn a_very_short_file_without_video_gets_silence_behind_it() {
    // ADR 109: 9 ms at 48000 Hz are 432 samples. The pieces have 44100 Hz.
    let end_at = |rate: u32, lengths: &[i64], has_video: bool, gain: i32| {
        let mut plan = fixture_plan(lengths.len());
        plan.audio.as_mut().unwrap().output_sample_rate = rate;
        if !has_video {
            plan.video = None;
        }
        for (segment, length) in plan.segments.iter_mut().zip(lengths) {
            segment.audio_out_tick = segment.audio_in_tick.map(|tick| tick + length);
        }
        plan.audio.as_mut().unwrap().gain_tenths_db = gain;
        let graph = build_filter_graph(&plan, Inputs::PerPiece);
        graph.rsplit_once(":a=1").unwrap().1.to_owned()
    };
    let end = |lengths: &[i64], has_video, gain| end_at(48_000, lengths, has_video, gain);
    for (lengths, is_short) in [
        // 431.02 and 432.11 samples.
        (&[396][..], true),
        (&[397], false),
        // Each piece counts with its whole samples: 215.51 are 215, and 216.59 are 216.
        (&[198, 198], true),
        (&[199, 199], false),
        // A piece without a whole sample of the output counts as nothing.
        (&[1], true),
        (&[0, 397], false),
    ] {
        let pad = if is_short {
            ",apad=whole_len=432,asettb=1/48000,asetpts=N"
        } else {
            ""
        };
        assert_eq!(end(lengths, false, 0), format!("{pad}[a]"), "{lengths:?}");
        let louder = format!("{pad}[ac];[ac]volume=1.5dB[a]");
        assert_eq!(end(lengths, false, 15), louder, "{lengths:?}");
        assert!(!end(lengths, true, 0).contains("whole_len=432"));
    }
    // At one rate, a piece whose two points have the same sample has no audio.
    assert_eq!(
        end_at(44_100, &[0, 396], false, 0),
        ",apad=whole_len=397,asettb=1/44100,asetpts=N[a]"
    );
    assert_eq!(end_at(44_100, &[0, 397], false, 0), "[a]");
}

#[test]
fn the_least_length_of_a_file_is_less_than_one_step_at_each_usual_rate() {
    for (rate, least) in [
        (2_000, 64),
        (7_111, 64),
        (8_000, 72),
        (44_100, 397),
        (48_000, 432),
        (384_000, 3_456),
    ] {
        assert_eq!(least_file_samples(rate), least, "{rate}");
        // A step of an audio source has 10 ms.
        assert_eq!(rate >= 6_400, 100 * least <= i64::from(rate), "{rate}");
    }
}
