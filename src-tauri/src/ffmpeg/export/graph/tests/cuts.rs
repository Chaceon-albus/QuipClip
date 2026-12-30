//! The cuts of the audio of a segment, and the parts between them.

use super::*;
use crate::ffmpeg::export::MAX_AUDIO_CUTS;

/// A plan of `count` fixture segments whose first segment runs from tick 1000 to tick 101000
/// and has a cut of 20000 ticks and one of 40000 ticks.
fn plan_with_two_cuts(count: usize) -> ExportPlan {
    let mut plan = fixture_plan(count);
    let cuts = [(11_000, 31_000), (51_000, 91_000)];
    cut_segment(&mut plan, 0, (1_000, 101_000), &cuts);
    plan
}

#[test]
fn two_cuts_split_the_filled_audio_into_three_parts() {
    // The cuts leave 40000 samples behind the fill: 10000, 20000 and 10000. Each `apad` adds
    // the 20000 or the 40000 samples of the cut behind its part.
    let plan = plan_with_two_cuts(1);
    assert_eq!(
        build_audio_graph(&plan, Inputs::PerPiece),
        concat!(
            "color=s=2x2:r=25/1,trim=end_frame=6[pv0];",
            "[0:2]aformat=r=44100,atrim=start_pts=1000:end_pts=101000,",
            "asetpts='PTS-if(gte(PTS,31000),if(gte(PTS,91000),61000,21000),1000)',",
            "aresample=44100:first_pts=0,asplit=3[p0_0][p0_1][p0_2];",
            "[p0_0]atrim=end_sample=10000,apad=whole_len=30000[q0_0];",
            "[p0_1]atrim=start_sample=10000:end_sample=30000,apad=whole_len=60000[q0_1];",
            "[p0_2]atrim=start_sample=30000,",
            "apad=whole_len=10000,atrim=end_sample=10000,asetpts=N[q0_2];",
            "[q0_0][q0_1][q0_2]concat=n=3:v=0:a=1,asettb=1/44100,asetpts=N,",
            "aformat=f=fltp:r=48000:cl=stereo[a0];",
            "[pv0][a0]concat=n=1:v=1:a=1[pv][a]",
        )
    );
    // A plan that keeps the layout of the source names no layout behind the cuts either.
    let mut source_layout = plan;
    source_layout.audio.as_mut().unwrap().output_layout = None;
    let graph = build_audio_graph(&source_layout, Inputs::PerPiece);
    assert!(
        graph.contains("asettb=1/44100,asetpts=N,aformat=f=fltp:r=48000[a0];"),
        "{graph}"
    );
}

#[test]
fn the_cuts_of_one_segment_leave_the_other_chains_as_they_were() {
    // With one input for both segments, the chain with cuts starts behind `asplit`, and the
    // splitter pins the rate. The next segment has no cut.
    let graph = build_audio_graph(&plan_with_two_cuts(2), Inputs::PerSource);
    assert!(
        graph.starts_with("[0:2]aformat=r=44100,asplit=2[sa0][sa1];"),
        "{graph}"
    );
    assert!(
        graph.contains(concat!(
            "[sa0]atrim=start_pts=1000:end_pts=101000,",
            "asetpts='PTS-if(gte(PTS,31000),if(gte(PTS,91000),61000,21000),1000)',",
            "aresample=44100:first_pts=0,asplit=3[p0_0][p0_1][p0_2];",
        )),
        "{graph}"
    );
    let uncut = build_audio_graph(&fixture_plan(2), Inputs::PerSource);
    let behind = |graph: &str| graph[graph.find("[pv1];").unwrap()..].to_owned();
    assert_eq!(behind(&graph), behind(&uncut));
    assert!(!behind(&graph).contains("[p1_0]"));
}

#[test]
fn two_cut_segments_of_one_input_keep_the_gain_and_the_layout_of_an_export_without_video() {
    let mut plan = plan_with_two_cuts(2);
    cut_segment(&mut plan, 1, (200_000, 260_000), &[(212_000, 242_000)]);
    plan.video = None;
    let audio = plan.audio.as_mut().unwrap();
    audio.output_channels = AudioChannels::Source;
    audio.output_layout = Some("5.1".to_owned());
    audio.gain_tenths_db = -10;
    assert_eq!(
        build_filter_graph(&plan, Inputs::PerSource),
        concat!(
            "[0:2]aformat=r=44100,asplit=2[sa0][sa1];",
            "[sa0]atrim=start_pts=1000:end_pts=101000,",
            "asetpts='PTS-if(gte(PTS,31000),if(gte(PTS,91000),61000,21000),1000)',",
            "aresample=44100:first_pts=0,asplit=3[p0_0][p0_1][p0_2];",
            "[p0_0]atrim=end_sample=10000,apad=whole_len=30000[q0_0];",
            "[p0_1]atrim=start_sample=10000:end_sample=30000,apad=whole_len=60000[q0_1];",
            "[p0_2]atrim=start_sample=30000,apad=whole_len=10000,asetpts=N[q0_2];",
            "[q0_0][q0_1][q0_2]concat=n=3:v=0:a=1,asettb=1/44100,asetpts=N,",
            "aformat=f=fltp:r=48000:cl=5.1[a0];",
            "[sa1]atrim=start_pts=200000:end_pts=260000,",
            "asetpts='PTS-if(gte(PTS,242000),230000,200000)',",
            "aresample=44100:first_pts=0,asplit=2[p1_0][p1_1];",
            "[p1_0]atrim=end_sample=12000,apad=whole_len=42000[q1_0];",
            "[p1_1]atrim=start_sample=12000,apad=whole_len=18000,asetpts=N[q1_1];",
            "[q1_0][q1_1]concat=n=2:v=0:a=1,asettb=1/44100,asetpts=N,",
            "aformat=f=fltp:r=48000:cl=5.1[a1];",
            "[a0][a1]concat=n=2:v=0:a=1[ac];[ac]volume=-1.0dB[a]",
        )
    );
}

#[test]
fn the_last_part_ends_as_a_chain_without_cuts_ends() {
    // An export without video pads the audio and does not cut it, so audio that overlaps itself
    // keeps its length.
    let mut plan = plan_with_two_cuts(1);
    plan.video = None;
    let graph = build_filter_graph(&plan, Inputs::PerPiece);
    assert!(
        graph.contains(concat!(
            "[p0_1]atrim=start_sample=10000:end_sample=30000,apad=whole_len=60000[q0_1];",
            "[p0_2]atrim=start_sample=30000,apad=whole_len=10000,asetpts=N[q0_2];",
        )),
        "{graph}"
    );
    // In the graph of one process with video, `concat` pads each segment but the last.
    let graph = build_filter_graph(&plan_with_two_cuts(2), Inputs::PerPiece);
    assert!(
        graph.contains("[p0_2]atrim=start_sample=30000[q0_2];"),
        "{graph}"
    );
}

#[test]
fn a_cut_below_zero_keeps_its_sign_inside_the_offset() {
    let mut plan = fixture_plan(1);
    cut_segment(&mut plan, 0, (-20_000, 50_000), &[(-9_000, -4_000)]);
    let graph = build_audio_graph(&plan, Inputs::PerPiece);
    assert!(
        graph.contains(concat!(
            "atrim=start_pts=-20000:end_pts=50000,",
            "asetpts='PTS-if(gte(PTS,-4000),-15000,-20000)',",
        )),
        "{graph}"
    );
    assert!(
        graph.contains("[p0_0]atrim=end_sample=11000,apad=whole_len=16000[q0_0];"),
        "{graph}"
    );
}

#[test]
fn the_labels_of_a_cut_segment_take_its_number_and_not_the_number_of_its_input() {
    // The first piece has no audio stream, so the audio process opens no input for it. The
    // second piece reads input 0.
    let mut plan = two_source_plan();
    plan.segments.remove(0);
    let (start, end) = (
        plan.segments[1].audio_in_tick.unwrap(),
        plan.segments[1].audio_out_tick.unwrap(),
    );
    let cut = (start + 12_000, start + 30_000);
    cut_segment(&mut plan, 1, (start, end), &[cut]);
    let graph = build_audio_graph(&plan, Inputs::PerPiece);
    assert!(
        graph.contains(&format!(
            "[0:1]aformat=r=48000,atrim=start_pts={start}:end_pts={end},"
        )),
        "{graph}"
    );
    assert!(
        graph.contains("[p1_0]atrim=end_sample=12000,apad=whole_len=30000[q1_0];"),
        "{graph}"
    );
    assert!(graph.contains("[q1_0][q1_1]concat=n=2:v=0:a=1,"), "{graph}");
}

/// `count` cuts inside a segment that starts at `in_tick`, with lengths and distances that
/// differ, and the Out tick behind them.
fn varied_cuts(in_tick: i64, count: i64) -> (Vec<(i64, i64)>, i64) {
    let mut tick = in_tick;
    let cuts = (0..count)
        .map(|index| {
            let start = tick + 1 + index * 7_919 % 1_009;
            let end = start + 1 + index * 104_729 % 2_003;
            tick = end;
            (start, end)
        })
        .collect();
    (cuts, tick + 17)
}

#[test]
fn the_parts_of_a_cut_segment_add_up_to_its_length() {
    /// The number behind each `name` of `text`, in the order of the text.
    fn numbers(text: &str, name: &str) -> Vec<i64> {
        text.split(name)
            .skip(1)
            .map(|rest| {
                let digits = rest.find(|c: char| !c.is_ascii_digit());
                rest[..digits.unwrap_or(rest.len())].parse().unwrap()
            })
            .collect()
    }
    for count in 1..=40 {
        for in_tick in [-50_000, 0, 441_000] {
            let (cuts, out_tick) = varied_cuts(in_tick, count);
            let mut plan = fixture_plan(1);
            cut_segment(&mut plan, 0, (in_tick, out_tick), &cuts);
            plan.video = None;
            // At one rate, no piece is too short for a conversion.
            plan.audio.as_mut().unwrap().output_sample_rate = 44_100;
            let graph = build_filter_graph(&plan, Inputs::PerPiece);
            // The end of a very short file has a length too.
            let (graph, _) = graph.rsplit_once(";[a0]concat=").unwrap();
            let lengths = numbers(graph, "whole_len=");
            assert_eq!(lengths.len(), cuts.len() + 1);
            assert_eq!(lengths.iter().sum::<i64>(), out_tick - in_tick, "{graph}");
            // Each part starts where the part in front of it ends, and its pad adds its cut.
            let ends = numbers(graph, "end_sample=");
            assert_eq!(numbers(graph, "start_sample="), ends, "{graph}");
            let mut start = 0;
            for ((cut, end), length) in cuts.iter().zip(ends).zip(lengths) {
                assert_eq!(length, end - start + cut.1 - cut.0, "{graph}");
                start = end;
            }
        }
    }
}

#[test]
fn the_offset_of_the_most_cuts_of_one_segment_stays_far_from_the_depth_that_ffmpeg_refuses() {
    /// The value of the expression at the start of `text` for the timestamp `pts`, and the text
    /// behind the expression.
    fn value(text: &str, pts: i64) -> (i64, &str) {
        let Some(rest) = text.strip_prefix("if(gte(PTS,") else {
            let end = text.find([',', ')']).unwrap_or(text.len());
            return (text[..end].parse().unwrap(), &text[end..]);
        };
        let (first, rest) = rest.split_once("),").unwrap();
        let (later, rest) = value(rest, pts);
        let (earlier, rest) = value(rest.strip_prefix(',').unwrap(), pts);
        let chosen = if pts >= first.parse().unwrap() {
            later
        } else {
            earlier
        };
        (chosen, rest.strip_prefix(')').unwrap())
    }
    // 256 cuts of rule 3, and one at the In point.
    let most = i64::try_from(MAX_AUDIO_CUTS).unwrap() + 1;
    for count in [1, 2, 3, 100, most] {
        let (pairs, _) = varied_cuts(-1_000, count);
        let mut plan = fixture_plan(1);
        cut_segment(&mut plan, 0, (-1_000, 0), &pairs);
        let text = audio_offset(-1_000, &plan.segments[0].audio_cuts);
        let (mut depth, mut deepest) = (0, 0);
        for character in text.chars() {
            match character {
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
            deepest = deepest.max(depth);
        }
        // FFmpeg refuses 100 levels.
        assert!(deepest <= 10, "{count} cuts: {deepest} levels");
        // Each cut that ends at or before a timestamp moves it.
        let offset = |pts: i64| -> i64 {
            let taken = pairs.iter().filter(|(_, end)| *end <= pts);
            -1_000 + taken.map(|(start, end)| end - start).sum::<i64>()
        };
        assert_eq!(value(&text, -1_000), (-1_000, ""));
        for (start, end) in &pairs {
            for pts in [*start, end - 1, *end] {
                assert_eq!(
                    value(&text, pts),
                    (offset(pts), ""),
                    "{count} cuts at {pts}"
                );
            }
        }
    }
}
