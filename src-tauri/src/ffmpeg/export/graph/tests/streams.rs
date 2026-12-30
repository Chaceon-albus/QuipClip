//! The inputs and the streams that a graph reads, and the chains it leaves out.

use super::*;

fn input_layout(plan: &ExportPlan, inputs: Inputs, every_piece: bool) -> InputLayout {
    super::super::input_layout(plan, &inputs.of(plan), every_piece)
}

#[test]
fn one_input_per_segment_renders_one_segment_as_a_single_chain_pair() {
    let graph = build_filter_graph(&fixture_plan(1), Inputs::PerPiece);
    assert_eq!(
        graph,
        concat!(
            "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
            "[v0][a0]concat=n=1:v=1:a=1[vc][a];",
            "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
            "[0:1]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
            "format=yuv420p,fps=25/1[f0];",
            "[0:2]aformat=r=44100,atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
            "aresample=44100:first_pts=0,apad=whole_len=10584,asetpts=N,",
            "aformat=f=fltp:r=48000:cl=stereo[a0]",
        )
    );
}

#[test]
fn one_input_per_segment_gives_the_second_segment_its_own_input_index() {
    let graph = build_filter_graph(&fixture_plan(2), Inputs::PerPiece);
    assert_eq!(
        graph,
        concat!(
            "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
            "[v0][a0][v1][a1]concat=n=2:v=1:a=1[vc][a];",
            "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
            "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v1];",
            "[0:1]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
            "format=yuv420p,fps=25/1[f0];",
            "[0:2]aformat=r=44100,atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
            "aresample=44100:first_pts=0,aformat=f=fltp:r=48000:cl=stereo[a0];",
            "[1:1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
            "format=yuv420p,fps=25/1[f1];",
            "[1:2]aformat=r=44100,atrim=start_pts=441000:end_pts=462168,asetpts=PTS-441000,",
            "aresample=44100:first_pts=0,apad=whole_len=21168,asetpts=N,",
            "aformat=f=fltp:r=48000:cl=stereo[a1]",
        )
    );
}

#[test]
fn one_input_per_segment_keeps_input_and_label_numbering_aligned_across_three_segments() {
    let graph = build_filter_graph(&fixture_plan(3), Inputs::PerPiece);
    assert_eq!(
        graph,
        concat!(
            "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
            "[v0][a0][v1][a1][v2][a2]concat=n=3:v=1:a=1[vc][a];",
            "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
            "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v1];",
            "[f2]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v2];",
            "[0:1]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
            "format=yuv420p,fps=25/1[f0];",
            "[0:2]aformat=r=44100,atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
            "aresample=44100:first_pts=0,aformat=f=fltp:r=48000:cl=stereo[a0];",
            "[1:1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
            "format=yuv420p,fps=25/1[f1];",
            "[1:2]aformat=r=44100,atrim=start_pts=441000:end_pts=462168,asetpts=PTS-441000,",
            "aresample=44100:first_pts=0,aformat=f=fltp:r=48000:cl=stereo[a1];",
            "[2:1]trim=start_pts=252800:end_pts=262144,setpts=PTS-256000,",
            "format=yuv420p,fps=25/1[f2];",
            "[2:2]aformat=r=44100,atrim=start_pts=882000:end_pts=903168,asetpts=PTS-882000,",
            "aresample=44100:first_pts=0,apad=whole_len=21168,asetpts=N,",
            "aformat=f=fltp:r=48000:cl=stereo[a2]",
        )
    );
}

#[test]
fn an_input_of_one_piece_feeds_its_chains_without_a_split() {
    // ADR 055: an input of one piece feeds its chains directly, so its text is the text of one
    // input for each piece, whatever the other inputs feed. Before ADR 055 the single-input
    // shape wrote `split=1` and `asplit=1` here. Only an input of several pieces splits.
    let plan = fixture_plan(1);
    let graph = build_filter_graph(&plan, Inputs::PerSource);
    assert_eq!(graph, build_filter_graph(&plan, Inputs::PerPiece));
    assert!(!graph.contains("split"), "{graph}");
    assert_eq!(
        build_audio_graph(&plan, Inputs::PerSource),
        build_audio_graph(&plan, Inputs::PerPiece)
    );
    // Two sources, one of them with one piece: only the other one splits.
    let plan = two_source_plan();
    let graph = build_filter_graph(&plan, Inputs::PerSource);
    assert!(graph.contains("[0:0]split=2[sv0][sv2]"), "{graph}");
    assert!(graph.contains("[1:1]trim="), "{graph}");
    assert_eq!(graph.matches("split=").count(), 2, "{graph}");
}

#[test]
fn a_single_input_feeds_two_segments_through_one_split_and_one_asplit() {
    let graph = build_filter_graph(&fixture_plan(2), Inputs::PerSource);
    assert_eq!(
        graph,
        concat!(
            "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
            "[v0][a0][v1][a1]concat=n=2:v=1:a=1[vc][a];",
            "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
            "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v1];",
            "[0:1]split=2[sv0][sv1];",
            "[0:2]aformat=r=44100,asplit=2[sa0][sa1];",
            "[sv0]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
            "format=yuv420p,fps=25/1[f0];",
            "[sa0]atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
            "aresample=44100:first_pts=0,aformat=f=fltp:r=48000:cl=stereo[a0];",
            "[sv1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
            "format=yuv420p,fps=25/1[f1];",
            "[sa1]atrim=start_pts=441000:end_pts=462168,asetpts=PTS-441000,",
            "aresample=44100:first_pts=0,apad=whole_len=21168,asetpts=N,",
            "aformat=f=fltp:r=48000:cl=stereo[a1]",
        )
    );
}

#[test]
fn a_single_input_keeps_split_and_chain_labels_aligned_across_three_segments() {
    let graph = build_filter_graph(&fixture_plan(3), Inputs::PerSource);
    assert_eq!(
        graph,
        concat!(
            "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
            "[v0][a0][v1][a1][v2][a2]concat=n=3:v=1:a=1[vc][a];",
            "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
            "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v1];",
            "[f2]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v2];",
            "[0:1]split=3[sv0][sv1][sv2];",
            "[0:2]aformat=r=44100,asplit=3[sa0][sa1][sa2];",
            "[sv0]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
            "format=yuv420p,fps=25/1[f0];",
            "[sa0]atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
            "aresample=44100:first_pts=0,aformat=f=fltp:r=48000:cl=stereo[a0];",
            "[sv1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
            "format=yuv420p,fps=25/1[f1];",
            "[sa1]atrim=start_pts=441000:end_pts=462168,asetpts=PTS-441000,",
            "aresample=44100:first_pts=0,aformat=f=fltp:r=48000:cl=stereo[a1];",
            "[sv2]trim=start_pts=252800:end_pts=262144,setpts=PTS-256000,",
            "format=yuv420p,fps=25/1[f2];",
            "[sa2]atrim=start_pts=882000:end_pts=903168,asetpts=PTS-882000,",
            "aresample=44100:first_pts=0,apad=whole_len=21168,asetpts=N,",
            "aformat=f=fltp:r=48000:cl=stereo[a2]",
        )
    );
}

#[test]
fn the_chains_follow_array_order_not_source_pts_order() {
    // ADR 007 makes the project's array order authoritative and forbids sorting it. The
    // fixture's second element starts earlier in the source than its first, so a builder
    // that sorted by `in_pts` would emit these three boundaries in a different order --
    // and would silently reorder the user's export.
    let graph = build_filter_graph(&fixture_plan(3), Inputs::PerPiece);
    let first = graph.find("setpts=PTS-148480,").expect("segment 0");
    let second = graph.find("setpts=PTS-128000,").expect("segment 1");
    let third = graph.find("setpts=PTS-256000,").expect("segment 2");
    assert!(first < second, "array order must survive: {graph}");
    assert!(second < third, "array order must survive: {graph}");
}

#[test]
fn a_plan_without_audio_renders_no_audio_chain_and_one_output_label() {
    let mut plan = fixture_plan(2);
    plan.audio = None;
    for segment in &mut plan.segments {
        segment.audio_in_tick = None;
        segment.audio_out_tick = None;
    }
    let graph = build_filter_graph(&plan, Inputs::PerPiece);
    assert_eq!(
        graph,
        concat!(
            "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
            "[v0][v1]concat=n=2:v=1:a=0[vc];",
            "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
            "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v1];",
            "[0:1]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
            "format=yuv420p,fps=25/1[f0];",
            "[1:1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
            "format=yuv420p,fps=25/1[f1]",
        )
    );
}

#[test]
fn a_single_input_without_audio_emits_no_asplit() {
    let mut plan = fixture_plan(2);
    plan.audio = None;
    for segment in &mut plan.segments {
        segment.audio_in_tick = None;
        segment.audio_out_tick = None;
    }
    let graph = build_filter_graph(&plan, Inputs::PerSource);
    assert_eq!(
        graph,
        concat!(
            "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
            "[v0][v1]concat=n=2:v=1:a=0[vc];",
            "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
            "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v1];",
            "[0:1]split=2[sv0][sv1];",
            "[sv0]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
            "format=yuv420p,fps=25/1[f0];",
            "[sv1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
            "format=yuv420p,fps=25/1[f1]",
        )
    );
    assert!(!graph.contains("asplit"));
}

#[test]
fn a_plan_without_video_renders_no_video_chain_and_one_output_label_in_both_shapes() {
    // An audio-only export plans no video. The rule for a plan without it is the rule
    // for a plan without audio, applied to the other part: nothing of the part anywhere,
    // `v=0` on `concat`, no `format`, and `[a]` as the only output label.
    let mut plan = fixture_plan(2);
    plan.video = None;
    assert_eq!(
        build_filter_graph(&plan, Inputs::PerPiece),
        concat!(
            "[0:2]aformat=r=44100,atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
            "aresample=44100:first_pts=0,apad=whole_len=10584,asetpts=N,",
            "aformat=f=fltp:r=48000:cl=stereo[a0];",
            "[1:2]aformat=r=44100,atrim=start_pts=441000:end_pts=462168,asetpts=PTS-441000,",
            "aresample=44100:first_pts=0,apad=whole_len=21168,asetpts=N,",
            "aformat=f=fltp:r=48000:cl=stereo[a1];",
            "[a0][a1]concat=n=2:v=0:a=1[a]",
        )
    );
    assert_eq!(
        build_filter_graph(&plan, Inputs::PerSource),
        concat!(
            "[0:2]aformat=r=44100,asplit=2[sa0][sa1];",
            "[sa0]atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
            "aresample=44100:first_pts=0,apad=whole_len=10584,asetpts=N,",
            "aformat=f=fltp:r=48000:cl=stereo[a0];",
            "[sa1]atrim=start_pts=441000:end_pts=462168,asetpts=PTS-441000,",
            "aresample=44100:first_pts=0,apad=whole_len=21168,asetpts=N,",
            "aformat=f=fltp:r=48000:cl=stereo[a1];",
            "[a0][a1]concat=n=2:v=0:a=1[a]",
        )
    );
}

// -- The stream choice, through the planner -------------------------------------------

#[test]
fn video_and_audio_from_the_planner_renders_the_graph_of_every_earlier_export() {
    // The default choice changes nothing: the planned plan renders exactly the fixture plan's
    // graph, which the pinned strings above hold, in both shapes.
    let plan = planned(ExportStreams::VideoAndAudio, true).unwrap();
    for shape in [Inputs::PerPiece, Inputs::PerSource] {
        assert_eq!(
            build_filter_graph(&plan, shape),
            build_filter_graph(&fixture_plan(2), shape)
        );
    }
}

#[test]
fn video_only_from_the_planner_renders_no_audio_in_both_shapes_with_and_without_source_audio() {
    let input_per_segment = concat!(
        "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
        "[v0][v1]concat=n=2:v=1:a=0[vc];",
        "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
        "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v1];",
        "[0:1]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
        "format=yuv420p,fps=25/1[f0];",
        "[1:1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
        "format=yuv420p,fps=25/1[f1]",
    );
    let single_input = concat!(
        "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
        "[v0][v1]concat=n=2:v=1:a=0[vc];",
        "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
        "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v1];",
        "[0:1]split=2[sv0][sv1];",
        "[sv0]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
        "format=yuv420p,fps=25/1[f0];",
        "[sv1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
        "format=yuv420p,fps=25/1[f1]",
    );
    // A video-only export of a source with audio, of a source without it, and an export of
    // both parts from a source without audio all render the one silent graph.
    for (streams, with_audio) in [
        (ExportStreams::VideoOnly, true),
        (ExportStreams::VideoOnly, false),
        (ExportStreams::VideoAndAudio, false),
    ] {
        let plan = planned(streams, with_audio).unwrap();
        assert_eq!(
            build_filter_graph(&plan, Inputs::PerPiece),
            input_per_segment,
            "{streams:?}, source audio {with_audio}"
        );
        assert_eq!(
            build_filter_graph(&plan, Inputs::PerSource),
            single_input,
            "{streams:?}, source audio {with_audio}"
        );
    }
}

#[test]
fn audio_only_from_the_planner_renders_no_video_in_both_shapes() {
    let plan = planned(ExportStreams::AudioOnly, true).unwrap();
    assert_eq!(
        build_filter_graph(&plan, Inputs::PerPiece),
        concat!(
            "[0:2]aformat=r=44100,atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
            "aresample=44100:first_pts=0,apad=whole_len=10584,asetpts=N,",
            "aformat=f=fltp:r=48000:cl=stereo[a0];",
            "[1:2]aformat=r=44100,atrim=start_pts=441000:end_pts=462168,asetpts=PTS-441000,",
            "aresample=44100:first_pts=0,apad=whole_len=21168,asetpts=N,",
            "aformat=f=fltp:r=48000:cl=stereo[a1];",
            "[a0][a1]concat=n=2:v=0:a=1[a]",
        )
    );
    assert_eq!(
        build_filter_graph(&plan, Inputs::PerSource),
        concat!(
            "[0:2]aformat=r=44100,asplit=2[sa0][sa1];",
            "[sa0]atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
            "aresample=44100:first_pts=0,apad=whole_len=10584,asetpts=N,",
            "aformat=f=fltp:r=48000:cl=stereo[a0];",
            "[sa1]atrim=start_pts=441000:end_pts=462168,asetpts=PTS-441000,",
            "aresample=44100:first_pts=0,apad=whole_len=21168,asetpts=N,",
            "aformat=f=fltp:r=48000:cl=stereo[a1];",
            "[a0][a1]concat=n=2:v=0:a=1[a]",
        )
    );

    // Without audio in the source there is no graph to render: the planner refuses.
    assert_eq!(
        planned(ExportStreams::AudioOnly, false),
        Err(crate::ffmpeg::export::ExportErrorCode::SourceHasNoAudio)
    );
}

#[test]
fn every_audio_chain_from_the_planner_resets_at_the_planned_in_tick() {
    // The reset subtracts the plan's own In tick, the number `atrim` cuts at, and not a
    // number of its own: a second computation of the tick could round the other way, and
    // the audio of the segment would then start one sample off its In point. Both choices
    // that write audio render the same audio chains, in both shapes.
    for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
        let plan = planned(streams, true).unwrap();
        for shape in [Inputs::PerPiece, Inputs::PerSource] {
            let graph = build_filter_graph(&plan, shape);
            for segment in &plan.segments {
                let (in_tick, out_tick) = (
                    segment.audio_in_tick.expect("a planned tick"),
                    segment.audio_out_tick.expect("a planned tick"),
                );
                let chain = format!(
                    "atrim=start_pts={in_tick}:end_pts={out_tick},asetpts=PTS-{in_tick},\
                     aresample=44100:first_pts=0,"
                );
                assert_eq!(graph.matches(&chain).count(), 1, "{streams:?} {graph}");
            }
        }
    }
}

#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "video, audio, or both")]
fn a_plan_with_neither_part_trips_the_debug_assertion() {
    // `build_plan` refuses the one request that could produce this plan, an audio-only
    // export of a source without audio, so this is unreachable through the pipeline.
    // Rendered anyway it would produce `concat=n=1:v=0:a=0`, which ffmpeg rejects.
    let mut plan = fixture_plan(1);
    plan.video = None;
    plan.audio = None;
    plan.segments[0].audio_in_tick = None;
    plan.segments[0].audio_out_tick = None;
    let _ = build_filter_graph(&plan, Inputs::PerPiece);
}

#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "audio ticks on every segment")]
fn a_plan_that_declares_audio_but_lost_a_segments_ticks_trips_the_debug_assertion() {
    // `build_plan` cannot produce this state; it fills every segment's ticks exactly
    // when the plan carries audio. Neither rendering choice would export successfully if
    // it ever did arise -- see `build_filter_graph`'s doc -- so the assertion is the
    // report, and the video-only fallback a release build takes is only the quieter of
    // two failures. This test is compiled out of a release build, where that fallback is
    // what happens instead.
    let mut plan = fixture_plan(2);
    plan.segments[1].audio_out_tick = None;
    let _ = build_filter_graph(&plan, Inputs::PerPiece);
}

#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "at least one segment")]
fn an_empty_plan_trips_the_debug_assertion() {
    // `build_plan` returns `NoSegments` for an empty request, so this is unreachable
    // through the pipeline. Rendered anyway it would produce `concat=n=0`, which ffmpeg
    // rejects.
    let mut plan = fixture_plan(1);
    plan.segments.clear();
    let _ = build_filter_graph(&plan, Inputs::PerPiece);
}

#[test]
fn every_chain_names_the_stream_index_the_probe_chose_in_both_shapes() {
    // ADR 014's real disagreement case: the default audio stream is not the first audio
    // stream. A hardcoded 1, or the short specifier `[0:a]`, would bind the wrong stream
    // and export audio the preview never played, with no error reported anywhere.
    let mut plan = fixture_plan(1);
    plan.sources[0].video_stream_index = 2;
    plan.sources[0].audio = Some(fixture_stream(5, 44_100));
    assert_eq!(
        build_filter_graph(&plan, Inputs::PerPiece),
        concat!(
            "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
            "[v0][a0]concat=n=1:v=1:a=1[vc][a];",
            "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
            "[0:2]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
            "format=yuv420p,fps=25/1[f0];",
            "[0:5]aformat=r=44100,atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
            "aresample=44100:first_pts=0,apad=whole_len=10584,asetpts=N,",
            "aformat=f=fltp:r=48000:cl=stereo[a0]",
        )
    );
    // An input of one piece feeds its chains directly, so one input for the source renders
    // the same graph (ADR 055). Before ADR 055 it wrote `split=1` and `asplit=1`.
    assert_eq!(
        build_filter_graph(&plan, Inputs::PerSource),
        build_filter_graph(&plan, Inputs::PerPiece)
    );
}

#[test]
fn the_graph_is_one_line_with_no_trailing_separator() {
    for count in 1..=3 {
        for shape in [Inputs::PerPiece, Inputs::PerSource] {
            let graph = build_filter_graph(&fixture_plan(count), shape);
            assert!(!graph.contains('\n'), "newline in {graph}");
            assert!(!graph.ends_with(';'), "trailing separator in {graph}");
            assert!(!graph.contains(";;"), "empty chain in {graph}");
        }
    }
}

// -- several sources (ADR 053) ----------------------------------------------------------

#[test]
fn the_encoder_of_two_sources_fits_each_piece_before_fps_and_stands_in_for_its_audio() {
    let plan = two_source_plan();
    assert!(plan.separate_audio_process());
    assert_eq!(
        build_video_graph(&plan, Inputs::PerPiece),
        concat!(
            "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
            "[v0][pa0][v1][pa1][v2][pa2]concat=n=3:v=1:a=1[vc][pa];",
            "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=60[v0];",
            "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=60[v1];",
            "[f2]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=60[v2];",
            "[0:0]trim=start_pts=877500:end_pts=990000,setpts=PTS-900000,",
            "format=yuv420p,fps=60/1[f0];",
            "anullsrc=r=48000:cl=mono,atrim=end_sample=48000,aformat=f=fltp:r=44100[pa0];",
            "[1:1]trim=start_pts=-22500:end_pts=90000,setpts=PTS-0,",
            "scale=608:1080:flags=lanczos+accurate_rnd+full_chroma_int,setsar=1,",
            "pad=1920:1080:656:0,format=yuv420p,fps=60/1[f1];",
            "anullsrc=r=44100:cl=mono,atrim=end_sample=44100,aformat=f=fltp:r=44100[pa1];",
            "[2:0]trim=start_pts=-22500:end_pts=90000,setpts=PTS-0,",
            "format=yuv420p,fps=60/1[f2];",
            "anullsrc=r=48000:cl=mono,atrim=end_sample=48000,aformat=f=fltp:r=44100[pa2];",
            "[pa]anullsink",
        )
    );
    // One input for each source, in the order of its first piece. The input of two pieces is
    // split into them; the input of one piece feeds it directly (ADR 055).
    assert_eq!(
        build_video_graph(&plan, Inputs::PerSource),
        concat!(
            "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
            "[v0][pa0][v1][pa1][v2][pa2]concat=n=3:v=1:a=1[vc][pa];",
            "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=60[v0];",
            "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=60[v1];",
            "[f2]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=60[v2];",
            "[0:0]split=2[sv0][sv2];",
            "[sv0]trim=start_pts=877500:end_pts=990000,setpts=PTS-900000,",
            "format=yuv420p,fps=60/1[f0];",
            "anullsrc=r=48000:cl=mono,atrim=end_sample=48000,aformat=f=fltp:r=44100[pa0];",
            "[1:1]trim=start_pts=-22500:end_pts=90000,setpts=PTS-0,",
            "scale=608:1080:flags=lanczos+accurate_rnd+full_chroma_int,setsar=1,",
            "pad=1920:1080:656:0,format=yuv420p,fps=60/1[f1];",
            "anullsrc=r=44100:cl=mono,atrim=end_sample=44100,aformat=f=fltp:r=44100[pa1];",
            "[sv2]trim=start_pts=-22500:end_pts=90000,setpts=PTS-0,",
            "format=yuv420p,fps=60/1[f2];",
            "anullsrc=r=48000:cl=mono,atrim=end_sample=48000,aformat=f=fltp:r=44100[pa2];",
            "[pa]anullsink",
        )
    );
}

#[test]
fn the_audio_process_of_two_sources_reads_only_the_pieces_with_a_stream() {
    // The piece of the source without audio gets the silence of its length at the output
    // rate and layout, and opens no input, so the second input of the command is the input of
    // piece 2 (ADR 053).
    let plan = two_source_plan();
    let read = |index: usize, input: &str, ticks: (i64, i64)| {
        let (in_tick, out_tick) = ticks;
        let length = out_tick - in_tick;
        format!(
            "{input}atrim=start_pts={in_tick}:end_pts={out_tick},asetpts=PTS-{in_tick},\
             aresample=48000:first_pts=0,apad=whole_len={length},atrim=end_sample={length},\
             asetpts=N,aformat=f=fltp:r=44100:cl=stereo[a{index}]"
        )
    };
    let stand_in = |index: usize| format!("color=s=2x2:r=60/1,trim=end_frame=60[pv{index}]");
    let silence = concat!(
        "anullsrc=r=44100:cl=stereo,atrim=end_sample=44100,",
        "aformat=f=fltp:r=44100:cl=stereo[a1]"
    );
    let tail = "[pv0][a0][pv1][a1][pv2][a2]concat=n=3:v=1:a=1[pv][a]";
    assert_eq!(
        build_audio_graph(&plan, Inputs::PerPiece),
        [
            stand_in(0),
            read(0, "[0:1]aformat=r=48000,", (480_000, 528_000)),
            stand_in(1),
            silence.to_owned(),
            stand_in(2),
            read(2, "[1:1]aformat=r=48000,", (0, 48_000)),
            tail.to_owned(),
        ]
        .join(";")
    );
    assert_eq!(
        build_audio_graph(&plan, Inputs::PerSource),
        [
            "[0:1]aformat=r=48000,asplit=2[sa0][sa2]".to_owned(),
            stand_in(0),
            read(0, "[sa0]", (480_000, 528_000)),
            stand_in(1),
            silence.to_owned(),
            stand_in(2),
            read(2, "[sa2]", (0, 48_000)),
            tail.to_owned(),
        ]
        .join(";")
    );
    // The graph of the audio process scales nothing, so it carries no scaler flags.
    assert!(!build_audio_graph(&plan, Inputs::PerPiece).contains("sws_flags"));
}

#[test]
fn an_export_without_video_of_two_sources_opens_only_the_inputs_it_reads() {
    let mut plan = two_source_plan();
    plan.video = None;
    let layout = input_layout(&plan, Inputs::PerPiece, false);
    assert_eq!(layout.piece_input, vec![Some(0), None, Some(1)]);
    let graph = build_filter_graph(&plan, Inputs::PerPiece);
    assert!(
        graph.contains("[0:1]aformat=r=48000,atrim=start_pts=480000"),
        "{graph}"
    );
    assert!(
        graph.contains("[1:1]aformat=r=48000,atrim=start_pts=0"),
        "{graph}"
    );
    assert!(
        graph.contains(
            "anullsrc=r=44100:cl=stereo,atrim=end_sample=44100,aformat=f=fltp:r=44100:\
             cl=stereo[a1]"
        ),
        "{graph}"
    );
    assert!(!graph.contains("sws_flags"), "{graph}");
    assert!(
        graph.ends_with("[a0][a1][a2]concat=n=3:v=0:a=1[a]"),
        "{graph}"
    );
    let graph = build_filter_graph(&plan, Inputs::PerSource);
    assert!(
        graph.starts_with("[0:1]aformat=r=48000,asplit=2[sa0][sa2];"),
        "{graph}"
    );
}

#[test]
fn the_input_layout_gives_each_source_one_input_in_the_order_of_its_first_piece() {
    let mut plan = two_source_plan();
    plan.segments.swap(0, 1);
    let layout = input_layout(&plan, Inputs::PerSource, true);
    assert_eq!(
        layout.inputs,
        vec![
            GraphInput {
                assigned: 0,
                source: 1,
                pieces: vec![0],
            },
            GraphInput {
                assigned: 1,
                source: 0,
                pieces: vec![1, 2],
            },
        ]
    );
    assert_eq!(layout.piece_input, vec![Some(0), Some(1), Some(1)]);
    let layout = input_layout(&plan, Inputs::PerPiece, true);
    assert_eq!(layout.piece_input, vec![Some(0), Some(1), Some(2)]);
    assert_eq!(layout.inputs[2].source, 0);
}
