//! The chains of the video: the fit, the frame rate and the pixel format.

use super::*;

#[test]
fn a_source_resolution_plan_carries_neither_scale_nor_setsar() {
    // `setsar=1` overwrites the sample aspect ratio rather than preserving it, so on a
    // source without square pixels it yields a squashed picture the preview never showed
    // and no error would report -- ADR 014 measurement 16. Both shipped presets keep the
    // source resolution, so this is the default path, not an edge case.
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
    assert!(!graph.contains("scale="), "{graph}");
    assert!(!graph.contains("setsar"), "{graph}");
}

#[test]
fn an_explicit_resolution_emits_the_fit_step_before_fps() {
    // ADR 053: the fit step replaces the stretch `scale=<w>:<h>,setsar=1`, and it comes
    // before `fps`, so it does not scale the frames that `fps` repeats.
    let mut plan = fixture_plan(1);
    fit_to(&mut plan, 1920, 1080);
    let graph = build_filter_graph(&plan, Inputs::PerPiece);
    assert_eq!(
        graph,
        concat!(
            "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
            "[v0][a0]concat=n=1:v=1:a=1[vc][a];",
            "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
            "[0:1]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
            "scale=1920:1080:flags=lanczos+accurate_rnd+full_chroma_int,setsar=1,",
            "pad=1920:1080:0:0,format=yuv420p,fps=25/1[f0];",
            "[0:2]aformat=r=44100,atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
            "aresample=44100:first_pts=0,apad=whole_len=10584,asetpts=N,",
            "aformat=f=fltp:r=48000:cl=stereo[a0]",
        )
    );
    assert!(
        graph.contains("scale=1920:1080:flags=lanczos+accurate_rnd+full_chroma_int,setsar=1,"),
        "{graph}"
    );
}

#[test]
fn a_source_whose_pictures_change_gets_expressions_for_each_picture() {
    // ADR 101. The aspect ratio is a number when all sizes have the same one.
    let mut plan = fixture_plan(1);
    fit_to(&mut plan, 1920, 1080);
    let one = Rational::new(1, 1).unwrap();
    plan.sources[0].fit = Some(SourceFit::EachPicture(PictureFit {
        sample_aspect_ratio: one,
        others: Vec::new(),
    }));
    let graph = build_filter_graph(&plan, Inputs::PerPiece);
    assert_eq!(
        graph,
        concat!(
            "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
            "[v0][a0]concat=n=1:v=1:a=1[vc][a];",
            "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
            "[0:1]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
            "scale=w='if(gt(iw*1*1080,ih*1*1920),1920,",
            "max(2,2*floor(iw*1*1080/(ih*1)/2+0.5)))'",
            ":h='if(gt(iw*1*1080,ih*1*1920),",
            "max(2,2*floor(ih*1*1920/(iw*1)/2+0.5)),1080)'",
            ":flags=lanczos+accurate_rnd+full_chroma_int:eval=frame,setsar=1,",
            "pad=1920:1080:'2*floor((1920-iw)/4)':'2*floor((1080-ih)/4)':eval=frame,",
            "format=yuv420p,fps=25/1[f0];",
            "[0:2]aformat=r=44100,atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
            "aresample=44100:first_pts=0,apad=whole_len=10584,asetpts=N,",
            "aformat=f=fltp:r=48000:cl=stereo[a0]",
        )
    );
    // Another aspect ratio of some sizes makes each side a sum that depends on the size. A term
    // that adds nothing is not there.
    plan.sources[0].fit = Some(SourceFit::EachPicture(PictureFit {
        sample_aspect_ratio: Rational::new(4, 3).unwrap(),
        others: vec![(1920, 1080, one), (720, 576, Rational::new(16, 3).unwrap())],
    }));
    let graph = build_filter_graph(&plan, Inputs::PerPiece);
    let across = "iw*(4-3*eq(iw,1920)*eq(ih,1080)+12*eq(iw,720)*eq(ih,576))";
    let down = "ih*(3-2*eq(iw,1920)*eq(ih,1080))";
    let wanted = format!("scale=w='if(gt({across}*1080,{down}*1920),1920,");
    assert!(graph.contains(&wanted), "{graph}");
}

#[test]
fn an_ntsc_frame_rate_renders_as_an_exact_fraction_not_a_decimal() {
    let mut plan = fixture_plan(1);
    video_mut(&mut plan).timing =
        OutputTiming::ConstantFrameRate(Rational::new(30_000, 1001).unwrap());
    let graph = build_filter_graph(&plan, Inputs::PerPiece);
    assert_eq!(
        graph,
        concat!(
            "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
            "[v0][a0]concat=n=1:v=1:a=1[vc][a];",
            "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
            "[0:1]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
            "format=yuv420p,fps=30000/1001[f0];",
            "[0:2]aformat=r=44100,atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
            "aresample=44100:first_pts=0,apad=whole_len=10584,asetpts=N,",
            "aformat=f=fltp:r=48000:cl=stereo[a0]",
        )
    );
    // 30000/1001 has no terminating decimal expansion, so any rounded spelling of it
    // reaches ffmpeg as a different frame rate than the plan resolved.
    assert!(!graph.contains("29.97"), "{graph}");
}

#[test]
fn no_graph_uses_a_short_specifier_or_a_microsecond_trim_boundary() {
    // The mistakes ADR 014 forbids by name. A short specifier binds the first stream of
    // its type instead of the one the probe selected. `start=` and `end=` -- as opposed
    // to `start_pts=` and `end_pts=` -- parse into microseconds, which truncates away the
    // precision ADR 002 protects, and either end of the boundary can be mistyped
    // independently. This test is deliberately separate from the pinned strings above:
    // it still fails if someone updates every expected string to match a regression.
    let mut scaled = fixture_plan(3);
    fit_to(&mut scaled, 1280, 720);
    let mut silent = fixture_plan(3);
    silent.audio = None;

    for plan in [fixture_plan(3), scaled, silent] {
        for shape in [Inputs::PerPiece, Inputs::PerSource] {
            let graph = build_filter_graph(&plan, shape);
            assert!(!graph.contains("[0:v]"), "short video specifier in {graph}");
            assert!(!graph.contains("[0:a]"), "short audio specifier in {graph}");
            assert!(
                !graph.contains("trim=start="),
                "truncating start in {graph}"
            );
            assert!(
                !graph.contains("atrim=start="),
                "truncating astart in {graph}"
            );
            assert!(!graph.contains(":end="), "truncating end in {graph}");
            // The same guard for the rate pin. A chain that cuts audio without it reads
            // its boundary ticks in the output's rate after a seek (measurement 17), and
            // no later stage of the export reports that.
            assert!(
                plan.audio.is_none() || graph.contains("aformat=r=44100,"),
                "unpinned audio input link in {graph}"
            );
        }
    }
}

/// Each graph with real video of the fixture plans, with its plan: the graph of one process and
/// the graph of the encoder of ADR 043, for one to three pieces, with a fit step, without
/// audio, and with generated silence, in both shapes.
fn every_graph_with_video() -> Vec<(ExportPlan, String)> {
    let mut scaled = fixture_plan(3);
    fit_to(&mut scaled, 1280, 720);
    let mut mute = fixture_plan(3);
    mute.audio = None;
    for segment in &mut mute.segments {
        segment.audio_in_tick = None;
        segment.audio_out_tick = None;
    }
    let mut silent = fixture_plan(2);
    silent.sources[0]
        .audio
        .as_mut()
        .expect("fixture stream")
        .silence_layout = Some("stereo".to_owned());

    let mut graphs = Vec::new();
    for plan in [
        fixture_plan(1),
        fixture_plan(2),
        fixture_plan(3),
        scaled,
        mute,
        silent,
    ] {
        for shape in [Inputs::PerPiece, Inputs::PerSource] {
            graphs.push((plan.clone(), build_filter_graph(&plan, shape)));
            if plan.separate_audio_process() {
                graphs.push((plan.clone(), build_video_graph(&plan, shape)));
            }
        }
    }
    graphs
}

#[test]
fn the_format_chain_the_concat_and_the_cuts_open_every_graph_with_video() {
    // The order that `video_output_format` explains, swept rather than pinned. With the
    // `concat` at the end of the text, or with each cut at the end of the chain of its segment,
    // ffmpeg 9.1 converted a source of another matrix or range behind `fps`, where each repeated
    // picture becomes a picture of its own (ADR 096, ADR 100). ffmpeg negotiates these two since
    // version 7.0. Like the guard above, this still fails if every pinned string is updated to
    // match a regression.
    for (plan, graph) in every_graph_with_video() {
        let chains: Vec<&str> = graph.split(';').collect();
        // The graph option of the scaler flags stands in front, as the graph syntax requires;
        // it is no chain.
        assert_eq!(
            chains[0], "sws_flags=lanczos+accurate_rnd+full_chroma_int",
            "{graph}"
        );
        assert_eq!(chains[1], "[vc]format=yuv420p[v]", "{graph}");
        let count = plan.segments.len();
        assert!(chains[2].starts_with("[v0]"), "{graph}");
        assert!(
            chains[2].contains(&format!("concat=n={count}:v=1:")),
            "{graph}"
        );
        for (index, segment) in plan.segments.iter().enumerate() {
            let frames = segment.frames.unwrap();
            assert_eq!(
                chains[3 + index],
                format!(
                    "[f{index}]select='eq(pts,0)+gte(prev_selected_n,0)',\
                     trim=end_frame={frames}[v{index}]"
                ),
                "{graph}"
            );
            // No other filter reads or writes the link behind `fps`.
            assert_eq!(graph.matches(&format!("[f{index}]")).count(), 2, "{graph}");
        }
        // `[vc]` joins exactly two filters: `concat` writes it, the format reads it.
        assert!(chains[2].contains("[vc]"), "{graph}");
        assert_eq!(graph.matches("[vc]").count(), 2, "{graph}");
        assert_eq!(graph.matches("[v]").count(), 1, "{graph}");
        assert_eq!(graph.matches("concat=").count(), 1, "{graph}");
    }
}

#[test]
fn every_video_chain_names_the_pixel_format_right_in_front_of_fps() {
    // The filter pins the pixel format in front of `fps`. A converter behind `fps` converts
    // each picture that `fps` repeats through a gap of the video, and all of them wait in the
    // graph (ADR 096). The filter follows the fit step, so the `scale` of that step converts to
    // the format itself, and `setpts` in a chain with no fit step.
    for (plan, graph) in every_graph_with_video() {
        let fitted = plan.sources[0].fit.is_some();
        let chains: Vec<&str> = graph
            .split(';')
            .filter(|chain| chain.contains("]trim=start_pts="))
            .collect();
        assert_eq!(chains.len(), plan.segments.len(), "{graph}");
        for (index, (chain, segment)) in chains.iter().zip(&plan.segments).enumerate() {
            let in_front = if fitted {
                "pad=1280:720:0:0".to_owned()
            } else {
                format!("setpts=PTS-{}", segment.in_pts.value())
            };
            let tail = format!(",{in_front},format=yuv420p,fps=25/1[f{index}]");
            assert!(chain.ends_with(&tail), "{chain}");
            assert_eq!(chain.matches("format=").count(), 1, "{chain}");
        }
    }
}

#[test]
fn a_video_chain_moves_a_negative_in_point_to_zero() {
    // ADR 002 permits a negative timestamp, and `setpts=PTS--1280` is not the text of a move.
    let mut plan = fixture_plan(1);
    plan.segments[0].in_pts = Pts::new(-1_280);
    plan.segments[0].out_pts = Pts::new(1_792);
    let graph = build_video_graph(&plan, Inputs::PerPiece);
    assert!(
        graph.contains("[0:1]trim=start_pts=-4480:end_pts=1792,setpts=PTS+1280,format="),
        "{graph}"
    );
}

#[test]
fn only_a_segment_that_needs_it_rounds_the_end_of_its_video_up() {
    // The option hides a read that lost the last picture of a longer segment (ADR 100).
    let mut plan = fixture_plan(2);
    assert!(!build_video_graph(&plan, Inputs::PerPiece).contains("eof_action"));
    plan.segments[0].frames = Some(1);
    plan.segments[0].rounds_end_up = true;
    plan.segments[1].frames = Some(0);
    let graph = build_video_graph(&plan, Inputs::PerPiece);
    assert_eq!(graph.matches("eof_action").count(), 1, "{graph}");
    assert!(graph.contains(",fps=25/1:eof_action=pass[f0]"), "{graph}");
}

#[test]
fn a_segment_has_one_frame_count_in_the_encoder_and_in_the_audio_process() {
    // The audio process pads the audio of a segment to a stand-in video, and the encoder cuts
    // the real video. Another count there moves the audio of every later segment (ADR 100).
    let mut plan = fixture_plan(3);
    for (segment, frames) in plan.segments.iter_mut().zip([7, 1, 250]) {
        segment.frames = Some(frames);
    }
    for shape in [Inputs::PerPiece, Inputs::PerSource] {
        let video = build_video_graph(&plan, shape);
        let audio = build_audio_graph(&plan, shape);
        for (index, frames) in [7, 1, 250].into_iter().enumerate() {
            let cut = format!(",trim=end_frame={frames}[");
            assert!(video.contains(&format!("{cut}v{index}]")), "{video}");
            assert!(audio.contains(&format!("{cut}pv{index}]")), "{audio}");
        }
    }
}

#[test]
fn the_format_behind_concat_renders_the_pixel_format_it_is_given() {
    assert_eq!(video_output_format("yuv420p"), "[vc]format=yuv420p[v]");
    assert_eq!(video_output_format("p010le"), "[vc]format=p010le[v]");
    assert_eq!(
        video_output_format("yuv420p10le"),
        "[vc]format=yuv420p10le[v]"
    );
}

#[test]
fn the_planned_pixel_format_reaches_the_first_chain_and_each_video_chain() {
    // The preset value replaces the constant of ADR 014's template, in both shapes and with or
    // without `scale`.
    for format in ["p010le", "yuv420p10le", "nv12"] {
        let mut scaled = fixture_plan(3);
        fit_to(&mut scaled, 1280, 720);
        for mut plan in [fixture_plan(1), fixture_plan(3), scaled] {
            video_mut(&mut plan).pixel_format = format.to_owned();
            for shape in [Inputs::PerPiece, Inputs::PerSource] {
                let graph = build_filter_graph(&plan, shape);
                let first = format!("[vc]format={format}[v]");
                assert_eq!(graph.split(';').nth(1), Some(first.as_str()), "{graph}");
                assert_eq!(
                    graph.matches(&format!(",format={format},fps=")).count(),
                    plan.segments.len(),
                    "{graph}"
                );

                // Nothing else in the graph moves: the graph of the default format, with
                // the name replaced, is the same string.
                let mut default = plan.clone();
                video_mut(&mut default).pixel_format = "yuv420p".to_owned();
                let default = build_filter_graph(&default, shape);
                assert_eq!(
                    default.replace("format=yuv420p", &format!("format={format}")),
                    graph
                );
            }
        }
    }
}
