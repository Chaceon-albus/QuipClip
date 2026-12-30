//! The chains of the audio: their rates, their format, their end and the gain.

use super::*;

#[test]
fn the_audio_output_rate_is_the_plans_output_rate_not_the_sources_tick_rate() {
    // The fixture's audio stream runs at 44100 Hz, so its ticks are in 1/44100 units,
    // while its plan resamples every chain to 48000 Hz for `concat`. Rendering
    // `SourceAudio::sample_rate` in the closing `aformat` instead of `output_sample_rate`
    // would keep the ticks correct and still produce the wrong output rate. The chain
    // carries the source rate too, in `audio_input_pin` at its head, so this asserts the
    // two rates by position rather than by presence: 44100 in front of the cut, 48000
    // behind it.
    let graph = build_filter_graph(&fixture_plan(1), Inputs::PerPiece);
    assert!(
        graph.contains("aformat=r=44100,atrim=start_pts=511560:end_pts=522144"),
        "{graph}"
    );
    assert!(
        graph.contains("aformat=f=fltp:r=48000:cl=stereo"),
        "{graph}"
    );
    assert!(!graph.contains("r=44100:cl"), "{graph}");
}

#[test]
fn the_audio_input_link_is_pinned_to_the_source_rate_in_both_shapes() {
    // The test class ADR 014's consequences ask for: a fixture that is not 48000 Hz.
    //
    // Measurement 17. An input seek makes ffmpeg configure that input's audio at the rate
    // the graph negotiates for its *output*, pulled backwards out of the closing `aformat`.
    // `atrim` then reads the plan's source-rate ticks as 48000ths: on this 44100 Hz
    // fixture `start_pts=441000` means 9.1875 s instead of 10 s, and a 1.000000 s segment
    // exports 0.918750 s of audio, starting in the wrong place, with the error growing
    // with the segment's position in the source. The video frame count is untouched, so
    // ADR 014's `frameCountMismatch` guard cannot see it and the export exits zero.
    //
    // Only a source whose rate differs from 48000 can show the fault, which is why this
    // asserts the fixture's rate first: at 48000 the two rates agree and every assertion
    // below would still pass with the pin deleted.
    let plan = fixture_plan(2);
    assert_eq!(plan.sources[0].audio.as_ref().unwrap().sample_rate, 44_100);

    // One input for each segment: every chain begins at an input link of its own, so
    // every chain carries the pin.
    let graph = build_filter_graph(&plan, Inputs::PerPiece);
    assert!(graph.contains("[0:2]aformat=r=44100,atrim="), "{graph}");
    assert!(graph.contains("[1:2]aformat=r=44100,atrim="), "{graph}");

    // One input: the chains begin behind `asplit`, so the pin belongs on the single input
    // link in front of it. That is the link ffmpeg configures the buffer source from, and
    // one filter covers every branch instead of one for each segment.
    let graph = build_filter_graph(&plan, Inputs::PerSource);
    assert!(
        graph.contains("[0:2]aformat=r=44100,asplit=2[sa0][sa1];"),
        "{graph}"
    );
    assert_eq!(graph.matches("aformat=r=44100").count(), 1, "{graph}");
    assert!(graph.contains("[sa0]atrim=start_pts=511560"), "{graph}");
    assert!(graph.contains("[sa1]atrim=start_pts=441000"), "{graph}");
}

#[test]
fn the_input_pin_renders_the_plans_own_rate_not_the_fixtures() {
    // ADR 014 measurement 4 met source rates of 44100, 48000, and 32000 Hz. A pin that
    // spelled a literal 44100 would satisfy every other test in this module and would
    // still misread a 32000 Hz source's boundaries, by the mechanism the pin exists to
    // stop. The ticks here are that source's own: 148480 and 151552 at time base 1/12800
    // are 11.6 s and 11.84 s, which are 371200 and 378880 ticks at 32000 Hz.
    let mut plan = fixture_plan(1);
    plan.sources[0].audio = Some(fixture_stream(2, 32_000));
    plan.segments[0].audio_in_tick = Some(371_200);
    plan.segments[0].audio_out_tick = Some(378_880);
    assert_eq!(
        build_filter_graph(&plan, Inputs::PerPiece),
        concat!(
            "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
            "[v0][a0]concat=n=1:v=1:a=1[vc][a];",
            "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
            "[0:1]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
            "format=yuv420p,fps=25/1[f0];",
            "[0:2]aformat=r=32000,atrim=start_pts=371200:end_pts=378880,asetpts=PTS-371200,",
            "aresample=32000:first_pts=0,apad=whole_len=7680,asetpts=N,",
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

// -- The ADR 023 output format --------------------------------------------------------

/// The fixture plan with its output format replaced, and nothing else touched.
fn plan_with_output(count: usize, rate: u32, channels: AudioChannels) -> ExportPlan {
    let mut plan = fixture_plan(count);
    let output_layout = match channels {
        AudioChannels::Source => None,
        AudioChannels::Stereo => Some("stereo".to_owned()),
        AudioChannels::Mono => Some("mono".to_owned()),
    };
    plan.audio = Some(PlannedAudio {
        output_sample_rate: rate,
        output_channels: channels,
        absent_layout: output_layout.clone().unwrap_or_else(|| "stereo".to_owned()),
        output_layout,
        ..fixture_audio()
    });
    plan
}

#[test]
fn a_source_rate_ends_every_chain_at_44100_and_keeps_the_input_pin_in_both_shapes() {
    // `build_plan` resolves the preset's `source` rate to the stream's own 44100, so the
    // closing `aformat` now renders the same number as the pin at the head of the chain.
    // The pin must stay anyway: see `audio_input_pin`.
    let plan = plan_with_output(2, 44_100, AudioChannels::Stereo);
    assert_eq!(
        build_filter_graph(&plan, Inputs::PerPiece),
        concat!(
            "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
            "[v0][a0][v1][a1]concat=n=2:v=1:a=1[vc][a];",
            "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
            "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v1];",
            "[0:1]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
            "format=yuv420p,fps=25/1[f0];",
            "[0:2]aformat=r=44100,atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
            "aresample=44100:first_pts=0,aformat=f=fltp:r=44100:cl=stereo[a0];",
            "[1:1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
            "format=yuv420p,fps=25/1[f1];",
            "[1:2]aformat=r=44100,atrim=start_pts=441000:end_pts=462168,asetpts=PTS-441000,",
            "aresample=44100:first_pts=0,apad=whole_len=21168,asetpts=N,",
            "aformat=f=fltp:r=44100:cl=stereo[a1]",
        )
    );
    assert_eq!(
        build_filter_graph(&plan, Inputs::PerSource),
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
            "aresample=44100:first_pts=0,aformat=f=fltp:r=44100:cl=stereo[a0];",
            "[sv1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
            "format=yuv420p,fps=25/1[f1];",
            "[sa1]atrim=start_pts=441000:end_pts=462168,asetpts=PTS-441000,",
            "aresample=44100:first_pts=0,apad=whole_len=21168,asetpts=N,",
            "aformat=f=fltp:r=44100:cl=stereo[a1]",
        )
    );
    assert!(!build_filter_graph(&plan, Inputs::PerPiece).contains("48000"));
}

#[test]
fn source_channels_name_no_channel_layout_in_both_shapes() {
    // The seeds' own format: the source rate and the source layout. With no `cl` option
    // (`channel_layouts`) each chain keeps the stream's layout, so a 5.1 source stays 5.1
    // through an encoder that takes it (ADR 023 measurement 3).
    let plan = plan_with_output(2, 44_100, AudioChannels::Source);
    assert_eq!(
        build_filter_graph(&plan, Inputs::PerPiece),
        concat!(
            "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
            "[v0][a0][v1][a1]concat=n=2:v=1:a=1[vc][a];",
            "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
            "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v1];",
            "[0:1]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
            "format=yuv420p,fps=25/1[f0];",
            "[0:2]aformat=r=44100,atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
            "aresample=44100:first_pts=0,aformat=f=fltp:r=44100[a0];",
            "[1:1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
            "format=yuv420p,fps=25/1[f1];",
            "[1:2]aformat=r=44100,atrim=start_pts=441000:end_pts=462168,asetpts=PTS-441000,",
            "aresample=44100:first_pts=0,apad=whole_len=21168,asetpts=N,",
            "aformat=f=fltp:r=44100[a1]",
        )
    );
    assert_eq!(
        build_filter_graph(&plan, Inputs::PerSource),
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
            "aresample=44100:first_pts=0,aformat=f=fltp:r=44100[a0];",
            "[sv1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
            "format=yuv420p,fps=25/1[f1];",
            "[sa1]atrim=start_pts=441000:end_pts=462168,asetpts=PTS-441000,",
            "aresample=44100:first_pts=0,apad=whole_len=21168,asetpts=N,",
            "aformat=f=fltp:r=44100[a1]",
        )
    );

    // Source channels with a fixed rate: the option is still absent, and the rate is the
    // plan's own.
    let fixed_rate = plan_with_output(1, 96_000, AudioChannels::Source);
    for shape in [Inputs::PerPiece, Inputs::PerSource] {
        let graph = build_filter_graph(&fixed_rate, shape);
        assert!(!graph.contains("cl="), "{graph}");
        assert!(graph.ends_with(",aformat=f=fltp:r=96000[a0]"), "{graph}");
    }
}

#[test]
fn mono_channels_render_the_mono_layout_in_both_shapes() {
    let plan = plan_with_output(1, 48_000, AudioChannels::Mono);
    assert_eq!(
        build_filter_graph(&plan, Inputs::PerPiece),
        concat!(
            "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
            "[v0][a0]concat=n=1:v=1:a=1[vc][a];",
            "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
            "[0:1]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
            "format=yuv420p,fps=25/1[f0];",
            "[0:2]aformat=r=44100,atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
            "aresample=44100:first_pts=0,apad=whole_len=10584,asetpts=N,",
            "aformat=f=fltp:r=48000:cl=mono[a0]",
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
fn every_chain_of_one_graph_ends_in_the_same_audio_format() {
    // `concat` needs inputs that agree. Every chain reads the same stream, or generates
    // silence, and renders the same closing filter, so one graph must hold exactly one
    // spelling of it, once for each segment, whatever the format.
    for channels in [
        AudioChannels::Source,
        AudioChannels::Stereo,
        AudioChannels::Mono,
    ] {
        for rate in [8_000, 44_100, 192_000] {
            let plan = plan_with_output(3, rate, channels);
            let expected = audio_output_format(plan.audio.as_ref().expect("fixture audio"));
            for shape in [Inputs::PerPiece, Inputs::PerSource] {
                let graph = build_filter_graph(&plan, shape);
                assert_eq!(graph.matches("aformat=f=").count(), 3, "{graph}");
                assert_eq!(
                    graph.matches(&format!("{expected}[a")).count(),
                    3,
                    "{graph}"
                );
            }
        }
    }
}

#[test]
fn every_audio_chain_starts_at_its_in_point_and_fills_the_gap_in_both_shapes() {
    // The rule `audio_chain` holds, swept rather than pinned, so this still fails if every
    // pinned string is updated to match a regression. `asetpts=PTS-STARTPTS` subtracts the
    // first sample that `atrim` passes, and that sample lies after the In point when the
    // source audio starts late or has a gap there (measurement M7). The reset must name the
    // In tick, and the fill must follow it, in front of the closing `aformat`. The video
    // chains name the In point too: their `trim` also passes pictures in front of it, and no
    // picture has to start there (ADR 100).
    for count in 1..=3 {
        for plan in [
            fixture_plan(count),
            plan_with_output(count, 44_100, AudioChannels::Source),
        ] {
            let audio = plan.audio.as_ref().expect("fixture audio");
            let fill = audio_gap_fill(plan.sources[0].audio.as_ref().expect("fixture stream"));
            let closing = audio_output_format(audio);
            for shape in [Inputs::PerPiece, Inputs::PerSource] {
                let graph = build_filter_graph(&plan, shape);
                let audio_chains: Vec<&str> = graph
                    .split(';')
                    .filter(|chain| chain.contains("atrim="))
                    .collect();
                assert_eq!(audio_chains.len(), count, "{graph}");
                for (index, (chain, segment)) in audio_chains.iter().zip(&plan.segments).enumerate()
                {
                    let in_tick = segment.audio_in_tick.expect("fixture ticks");
                    let out_tick = segment.audio_out_tick.expect("fixture ticks");
                    // The last chain also ends at the segment's length; see
                    // `the_chains_that_concat_does_not_pad_end_at_the_planned_length`.
                    let pad = if index + 1 == count {
                        format!(",{}", audio_end_pad(in_tick, out_tick))
                    } else {
                        String::new()
                    };
                    let tail = format!(",asetpts=PTS-{in_tick},{fill}{pad},{closing}[a{index}]");
                    assert!(chain.ends_with(&tail), "{chain}");
                    assert!(!chain.contains("STARTPTS"), "{chain}");
                }
                assert_eq!(graph.matches(&fill).count(), count, "{graph}");
                assert_eq!(graph.matches("aresample=").count(), count, "{graph}");
                let video_chains: Vec<&str> = graph
                    .split(';')
                    .filter(|chain| chain.contains("]trim="))
                    .collect();
                assert_eq!(video_chains.len(), count, "{graph}");
                for (chain, segment) in video_chains.iter().zip(&plan.segments) {
                    let reset = format!(",setpts=PTS-{},format=", segment.in_pts.value());
                    assert!(chain.contains(&reset), "{chain}");
                }
            }
        }
    }
}

#[test]
fn the_gap_fill_writes_the_source_rate_and_leaves_the_resampling_to_ffmpeg() {
    // The fixture resamples 44100 Hz to 48000 Hz. A fill at the output rate, or at no rate,
    // would take the resampling over from the converter ffmpeg inserts in front of the
    // closing `aformat`, and M7 found a downmix with a resample in one conversion a few
    // float steps away from the samples of the earlier graph. See `audio_gap_fill`.
    for shape in [Inputs::PerPiece, Inputs::PerSource] {
        let graph = build_filter_graph(&fixture_plan(3), shape);
        assert_eq!(
            graph.matches("aresample=44100:first_pts=0,").count(),
            3,
            "{graph}"
        );
        assert!(!graph.contains("aresample=48000"), "{graph}");
        assert!(!graph.contains("aresample=first_pts"), "{graph}");
    }
}

#[test]
fn a_negative_in_tick_resets_by_adding_its_magnitude() {
    // ADR 002 permits a source to start at a negative PTS, so an In tick can be negative;
    // the plan tests pin the sign of the tick itself. The reset then adds the magnitude.
    assert_eq!(audio_timestamp_reset(0), "asetpts=PTS-0");
    assert_eq!(audio_timestamp_reset(511_560), "asetpts=PTS-511560");
    assert_eq!(audio_timestamp_reset(-6), "asetpts=PTS+6");
    assert_eq!(
        audio_timestamp_reset(i64::MIN),
        "asetpts=PTS+9223372036854775808"
    );

    let mut plan = fixture_plan(1);
    plan.segments[0].audio_in_tick = Some(-6);
    plan.segments[0].audio_out_tick = Some(4);
    for shape in [Inputs::PerPiece, Inputs::PerSource] {
        let graph = build_filter_graph(&plan, shape);
        assert!(
            graph.contains("atrim=start_pts=-6:end_pts=4,asetpts=PTS+6,aresample=44100:"),
            "{graph}"
        );
    }
}

#[test]
fn no_graph_spells_an_aformat_option_by_its_long_name() {
    // The short names pay for the gap fill in every chain; `audio_output_format` has the
    // arithmetic, and the command-line budget tests measure the budget at the segment cap. A long
    // name back in a chain costs its bytes once for each segment.
    for channels in [
        AudioChannels::Source,
        AudioChannels::Stereo,
        AudioChannels::Mono,
    ] {
        for count in 1..=3 {
            let plan = plan_with_output(count, 48_000, channels);
            for shape in [Inputs::PerPiece, Inputs::PerSource] {
                let graph = build_filter_graph(&plan, shape);
                for long in ["sample_fmts=", "sample_rates=", "channel_layouts="] {
                    assert!(!graph.contains(long), "{long} in {graph}");
                }
            }
        }
    }
}

// -- The end pad ------------------------------------------------------------------------

#[test]
fn the_chains_that_concat_does_not_pad_end_at_the_planned_length() {
    // `concat` pads the audio of a segment to its video only when another segment follows,
    // so a graph with video pads its last chain, and a graph without video pads every chain
    // (measurement 23). A chain that pads nothing else stays as it was, byte for byte, which
    // is what keeps a source whose audio covers the segments unchanged.
    for count in 1..=3 {
        for with_video in [true, false] {
            let mut plan = fixture_plan(count);
            if !with_video {
                plan.video = None;
            }
            let audio = plan.audio.clone().expect("fixture audio");
            for shape in [Inputs::PerPiece, Inputs::PerSource] {
                let graph = build_filter_graph(&plan, shape);
                let audio_chains: Vec<&str> = graph
                    .split(';')
                    .filter(|chain| chain.contains("atrim="))
                    .collect();
                assert_eq!(audio_chains.len(), count, "{graph}");
                for (index, (chain, segment)) in audio_chains.iter().zip(&plan.segments).enumerate()
                {
                    let in_tick = segment.audio_in_tick.expect("fixture ticks");
                    let out_tick = segment.audio_out_tick.expect("fixture ticks");
                    let fill =
                        audio_gap_fill(plan.sources[0].audio.as_ref().expect("fixture stream"));
                    let closing = audio_output_format(&audio);
                    let padded = !with_video || index + 1 == count;
                    let tail = if padded {
                        format!(
                            ",{fill},apad=whole_len={},asetpts=N,{closing}[a{index}]",
                            out_tick - in_tick
                        )
                    } else {
                        format!(",{fill},{closing}[a{index}]")
                    };
                    assert!(chain.ends_with(&tail), "{shape:?} {chain}");
                }
                let pads = if with_video { 1 } else { count };
                assert_eq!(graph.matches("apad=").count(), pads, "{graph}");
                assert_eq!(graph.matches(",asetpts=N,").count(), pads, "{graph}");
            }
        }
    }
}

#[test]
fn the_pad_length_is_the_planned_tick_length_of_the_segment() {
    // The length is the difference of the two ticks `atrim` cuts at, in samples of the
    // source rate, so it never adds a sample to a chain whose audio covers the segment. A
    // negative In tick, which ADR 002 permits, still gives the length and not a position.
    assert_eq!(
        audio_end_pad(511_560, 522_144),
        "apad=whole_len=10584,asetpts=N"
    );
    assert_eq!(audio_end_pad(-6, 4), "apad=whole_len=10,asetpts=N");
    assert_eq!(audio_end_pad(0, 0), "apad=whole_len=0,asetpts=N");

    let mut plan = fixture_plan(1);
    plan.segments[0].audio_in_tick = Some(-6);
    plan.segments[0].audio_out_tick = Some(4);
    for shape in [Inputs::PerPiece, Inputs::PerSource] {
        let graph = build_filter_graph(&plan, shape);
        assert!(
            graph.contains(
                "asetpts=PTS+6,aresample=44100:first_pts=0,apad=whole_len=10,asetpts=N,aformat="
            ),
            "{graph}"
        );
    }
}

#[test]
fn the_pad_follows_the_gap_fill_at_the_source_rate_and_never_the_closing_format() {
    // `whole_len` counts samples of the link `apad` reads. Behind the gap fill that link runs
    // at the source rate, the unit of the ticks; behind the closing `aformat` it would run at
    // the output rate, 48000 Hz on this 44100 Hz fixture, and the length would be wrong by
    // the ratio of the two rates.
    let plan = fixture_plan(2);
    for shape in [Inputs::PerPiece, Inputs::PerSource] {
        let graph = build_filter_graph(&plan, shape);
        assert!(
            graph.contains("aresample=44100:first_pts=0,apad=whole_len=21168,asetpts=N,"),
            "{graph}"
        );
        assert!(!graph.contains("cl=stereo,apad"), "{graph}");
    }
}

// -- several sources (ADR 053) ----------------------------------------------------------

#[test]
fn a_layout_that_the_sources_do_not_share_is_named_in_every_closing_format() {
    // With the preset value `source` and different layouts, the plan names the widest one,
    // and every chain, the silence included, ends in it, so `concat` does not choose one.
    let mut plan = two_source_plan();
    plan.video = None;
    plan.audio = Some(PlannedAudio {
        output_channels: AudioChannels::Source,
        output_layout: Some("5.1(side)".to_owned()),
        absent_layout: "5.1(side)".to_owned(),
        ..fixture_audio()
    });
    let graph = build_filter_graph(&plan, Inputs::PerPiece);
    assert_eq!(graph.matches(":cl=5.1(side)[a").count(), 3, "{graph}");
    assert!(graph.contains("anullsrc=r=48000:cl=5.1(side),"), "{graph}");
    // One shared layout names none, as for one source.
    plan.audio = Some(PlannedAudio {
        output_channels: AudioChannels::Source,
        output_layout: None,
        absent_layout: "stereo".to_owned(),
        ..fixture_audio()
    });
    let graph = build_filter_graph(&plan, Inputs::PerPiece);
    assert!(!graph.contains(",aformat=f=fltp:r=48000:cl="), "{graph}");
    assert!(graph.contains("anullsrc=r=48000:cl=stereo,"), "{graph}");
}

// -- The gain of ADR 054: one `volume` behind `concat`. --

/// `plan` with the gain `tenths_db` on its audio part.
fn with_gain(mut plan: ExportPlan, tenths_db: i32) -> ExportPlan {
    plan.audio
        .as_mut()
        .expect("the plan has audio")
        .gain_tenths_db = tenths_db;
    plan
}

#[test]
fn the_decibel_text_of_a_gain_is_exact_with_one_decimal_place() {
    for (tenths_db, text) in [
        (-200, "-20.0"),
        (-15, "-1.5"),
        (-10, "-1.0"),
        (-1, "-0.1"),
        (0, "0.0"),
        (5, "0.5"),
        (200, "20.0"),
    ] {
        assert_eq!(decibel_text(tenths_db), text, "{tenths_db}");
    }
    assert_eq!(volume_filter(-10), "volume=-1.0dB");
    assert_eq!(volume_filter(5), "volume=0.5dB");
}

#[test]
fn the_audio_process_applies_the_gain_once_behind_concat_in_both_shapes() {
    for shape in [Inputs::PerPiece, Inputs::PerSource] {
        let plain = build_audio_graph(&fixture_plan(2), shape);
        let gained = build_audio_graph(&with_gain(fixture_plan(2), -10), shape);
        let tail = "concat=n=2:v=1:a=1[pv][a]";
        assert!(plain.ends_with(tail), "{plain}");
        assert_eq!(
            gained,
            format!(
                "{}concat=n=2:v=1:a=1[pv][ac];[ac]volume=-1.0dB[a]",
                plain.strip_suffix(tail).unwrap()
            ),
            "{shape:?}"
        );
        assert_eq!(gained.matches("volume=").count(), 1);
    }
}

#[test]
fn an_export_without_video_applies_the_gain_once_behind_concat_in_both_shapes() {
    let plan = planned(ExportStreams::AudioOnly, true).unwrap();
    for shape in [Inputs::PerPiece, Inputs::PerSource] {
        let plain = build_filter_graph(&plan, shape);
        let gained = build_filter_graph(&with_gain(plan.clone(), 5), shape);
        let tail = "concat=n=2:v=0:a=1[a]";
        assert!(plain.ends_with(tail), "{plain}");
        assert_eq!(
            gained,
            format!(
                "{}concat=n=2:v=0:a=1[ac];[ac]volume=0.5dB[a]",
                plain.strip_suffix(tail).unwrap()
            ),
            "{shape:?}"
        );
    }
}

#[test]
fn a_plan_whose_other_pieces_generate_silence_applies_the_gain_once() {
    // A piece of the source without audio generates its silence, and the other pieces read
    // the stream of the first source. The plan reads a stream, so it gets one gain, behind the
    // `concat` that joins the silence and the stream.
    let plan = with_gain(two_source_plan(), -10);
    assert!(plan.reads_audio_stream());
    assert!(!plan.piece_reads_audio(1));
    let mut without_video = plan.clone();
    without_video.video = None;
    for shape in [Inputs::PerPiece, Inputs::PerSource] {
        for graph in [
            build_audio_graph(&plan, shape),
            build_filter_graph(&without_video, shape),
        ] {
            assert_eq!(graph.matches("volume=").count(), 1, "{graph}");
            assert!(graph.ends_with("[ac];[ac]volume=-1.0dB[a]"), "{graph}");
            assert!(graph.contains("anullsrc="), "{graph}");
        }
    }
}

#[test]
fn a_gain_of_zero_leaves_every_graph_as_it_was() {
    // The fixtures carry no gain, so every pinned graph above is also the graph of a gain of
    // 0. This states the rule for each builder.
    let plan = fixture_plan(2);
    assert_eq!(plan.audio.as_ref().unwrap().gain_tenths_db, 0);
    for shape in [Inputs::PerPiece, Inputs::PerSource] {
        for graph in [
            build_audio_graph(&plan, shape),
            build_video_graph(&plan, shape),
            build_filter_graph(&plan_with_silence(2, "stereo"), shape),
        ] {
            assert!(!graph.contains("volume"), "{graph}");
            assert!(!graph.contains("[ac]"), "{graph}");
        }
    }
}

#[test]
fn the_encoder_of_a_separate_audio_process_and_a_silent_plan_apply_no_gain() {
    // The encoder discards the audio of its graph and maps the pipe of the audio process, so
    // its graph does not change. Silence has no level to change, and a plan of silence only
    // keeps the longest command of the encoder as it was (ADR 014).
    for shape in [Inputs::PerPiece, Inputs::PerSource] {
        assert_eq!(
            build_video_graph(&with_gain(fixture_plan(2), -200), shape),
            build_video_graph(&fixture_plan(2), shape)
        );
        let silent = plan_with_silence(2, "stereo");
        assert!(!silent.reads_audio_stream());
        assert_eq!(
            build_filter_graph(&with_gain(silent.clone(), -200), shape),
            build_filter_graph(&silent, shape)
        );
    }
}
