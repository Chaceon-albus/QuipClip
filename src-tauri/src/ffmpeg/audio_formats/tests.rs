//! The tests of the list of the formats. Most lists here have a sample rate of 1000 Hz, so a frame
//! of 100 samples lasts 100 ms.

use super::super::audio_check::SourceCheck;
use super::super::probe::{probe_audio_gaps, AudioFrames, AudioGapRead};
use super::*;
use crate::commands::export::tests::real_tools;
use crate::flv::test_support::TestDirectory;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// Milliseconds as seconds.
fn ms(milliseconds: i64) -> Rational {
    Rational::new(milliseconds, 1000).unwrap()
}

fn span(start: i64, end: i64) -> Span {
    (ms(start), ms(end))
}

/// A stereo frame at `at` milliseconds with a time of its own.
fn frame(at: i64, samples: u32) -> FormatFrame<'static> {
    FormatFrame {
        start: ms(at),
        time: FrameTime::Own,
        samples,
        sample_format: Some("fltp"),
        channels: Some(2),
        layout: Some("stereo"),
    }
}

/// `frame` with a calculated time.
fn calculated(frame: FormatFrame<'static>) -> FormatFrame<'static> {
    FormatFrame {
        time: FrameTime::Calculated,
        ..frame
    }
}

/// `frame` without a timestamp.
fn absent(frame: FormatFrame<'static>) -> FormatFrame<'static> {
    FormatFrame {
        time: FrameTime::Absent,
        ..frame
    }
}

fn mono(frame: FormatFrame<'static>) -> FormatFrame<'static> {
    FormatFrame {
        channels: Some(1),
        layout: Some("mono"),
        ..frame
    }
}

fn surround(frame: FormatFrame<'static>) -> FormatFrame<'static> {
    FormatFrame {
        channels: Some(6),
        layout: Some("5.1(side)"),
        ..frame
    }
}

fn layout(name: Option<&str>, channels: Option<u32>) -> AudioLayout {
    AudioLayout {
        name: name.map(str::to_owned),
        channels,
    }
}

fn stereo_layout() -> AudioLayout {
    layout(Some("stereo"), Some(2))
}

fn list_at(sample_rate: u32, frames: &[FormatFrame<'_>]) -> RangeFormats {
    let mut fold = FormatFold::new(sample_rate);
    for frame in frames {
        fold.add(frame).unwrap();
    }
    fold.finish().unwrap()
}

/// The list of `frames` at 1000 Hz.
fn list(frames: &[FormatFrame<'_>]) -> RangeFormats {
    list_at(1000, frames)
}

/// Frames from `start` on that make one step for each of `steps`, which holds the length in
/// milliseconds and the samples, and one frame at the end of the last step.
fn steps(start: i64, steps: &[(i64, u32)]) -> Vec<FormatFrame<'static>> {
    let mut at = start;
    let mut frames = Vec::new();
    for &(length, samples) in steps {
        frames.push(frame(at, samples));
        at += length;
    }
    frames.push(frame(at, 100));
    frames
}

/// The first block and the last block of each stretch, and whether its blocks fit.
fn stretches(list: &RangeFormats) -> Vec<(Span, Span, bool)> {
    let stretches = list.stretches.iter();
    stretches
        .map(|stretch| (stretch.first, stretch.last, stretch.misfit.is_none()))
        .collect()
}

/// Whether the blocks of `of` fit the rate of the probe, for each stretch.
fn fits(of: &[(i64, u32)]) -> Vec<bool> {
    let stretches = stretches(&list(&steps(0, of))).into_iter();
    stretches.map(|(_, _, fits)| fits).collect()
}

fn rate_changes(list: &RangeFormats) -> Vec<Span> {
    list.rate_changes().collect()
}

#[test]
fn a_change_of_each_known_value_has_the_place_of_its_frame() {
    let same = frame(100, 100);
    for (second, changes) in [
        (same, false),
        (
            FormatFrame {
                sample_format: Some("s16"),
                ..same
            },
            true,
        ),
        (
            FormatFrame {
                channels: Some(1),
                ..same
            },
            true,
        ),
        // Two layouts with one count, one of them without a plain name.
        (
            FormatFrame {
                layout: Some("2 channels (FL@a,b+FR)"),
                ..same
            },
            true,
        ),
    ] {
        let found = list(&[frame(0, 100), second, frame(200, 100)]);
        // The frame behind it has the first format again.
        let expected = [span(100, 100), span(200, 200)];
        let count = if changes { 2 } else { 0 };
        assert_eq!(found.changes, expected[..count], "{second:?}");
    }
}

#[test]
fn an_unknown_value_makes_no_change_and_the_last_known_one_stays() {
    let unknown = |at| FormatFrame {
        sample_format: None,
        channels: None,
        layout: None,
        ..frame(at, 100)
    };
    let same = [unknown(0), frame(100, 100), unknown(200), frame(300, 100)];
    assert_eq!(list(&same).changes, []);
    let other = [frame(0, 100), unknown(100), mono(frame(200, 100))];
    assert_eq!(list(&other).changes, [span(200, 200)]);
    // Only the layout is not known.
    let without_name = FormatFrame {
        layout: None,
        ..mono(frame(100, 100))
    };
    assert_eq!(
        list(&[frame(0, 100), without_name]).changes,
        [span(100, 100)]
    );
}

#[test]
fn a_change_at_a_calculated_time_has_the_place_of_its_step() {
    // The change is at the third frame of a step from 0 to 400 ms. Another change in the same step
    // has the same place.
    let step = [
        frame(0, 100),
        calculated(frame(100, 100)),
        calculated(mono(frame(200, 100))),
        calculated(surround(frame(300, 100))),
        surround(frame(400, 100)),
    ];
    assert_eq!(list(&step).changes, [span(0, 400)]);
    // At the end of the range, the place lasts 0.7 s.
    assert_eq!(list(&step[..3]).changes, [span(0, 700)]);
    // The next frame with a time of its own has another format: the place is its start.
    let at_the_end = [
        frame(0, 100),
        calculated(frame(100, 100)),
        mono(frame(200, 100)),
    ];
    assert_eq!(list(&at_the_end).changes, [span(200, 200)]);
    // A frame without a timestamp starts where the frame in front of it ends.
    let without_a_time = [frame(0, 100), absent(mono(frame(100, 100)))];
    assert_eq!(list(&without_a_time).changes, [span(100, 100)]);
}

/// Numbers that look random and are the same in each run, from 0 to `below`.
fn noise(below: i64) -> impl FnMut() -> i64 {
    let mut state = 1_u64;
    move || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        i64::try_from(state >> 33).unwrap() % below
    }
}

#[test]
fn faults_of_the_times_in_one_format_make_no_second_rate() {
    // 200 s of AAC at 48000 Hz, whose times are whole milliseconds.
    let frames = |jitter: i64, lost: i64, packet: i64| {
        let (mut move_by, mut lose) = (noise(2 * jitter + 1), noise(100));
        let mut frames = Vec::new();
        for index in 0..9_375 {
            let own = index % packet == 0;
            let at = index * 64 / 3 + if own { move_by() - jitter } else { 0 };
            if lose() < lost {
                continue;
            }
            let next = frame(at, 1024);
            frames.push(if own { next } else { calculated(next) });
        }
        frames
    };
    for (name, frames) in [
        ("whole milliseconds", frames(0, 0, 1)),
        ("a jitter of 3 ms", frames(3, 0, 1)),
        ("lost frames", frames(0, 5, 1)),
        ("eight frames in a packet", frames(0, 0, 8)),
    ] {
        let found = list_at(48_000, &frames);
        assert_eq!(found.stretches.len(), 1, "{name}");
        assert_eq!(found.stretches[0].misfit, None, "{name}");
        assert_eq!(found.changes, [], "{name}");
    }
    // A gap, and then a step back by 60 s.
    let mut moved = frames(0, 0, 1);
    for (index, frame) in moved.iter_mut().enumerate() {
        let by = match index {
            0..3_000 => 0,
            3_000..6_000 => 40_000,
            _ => -20_000,
        };
        frame.start = frame.start.add(ms(by)).unwrap();
    }
    let found = list_at(48_000, &moved);
    assert_eq!(found.stretches.len(), 1);
    assert_eq!(rate_changes(&found), []);
}

/// `count` packets of 17 frames of 1024 samples at `rate`, from `start` microseconds on, and their
/// end. FFmpeg calculates the time of each frame behind the first one from the rate 16000 Hz.
fn packets(start: i64, rate: i64, count: i64) -> (Vec<FormatFrame<'static>>, i64) {
    let time = |start: i64, frames: i64, rate: i64| start + frames * 1024 * 1_000_000 / rate;
    let mut found = Vec::new();
    for packet in 0..count {
        let first = time(start, packet * 17, rate);
        for index in 0..17 {
            let next = FormatFrame {
                start: Rational::new(time(first, index, 16_000), 1_000_000).unwrap(),
                ..frame(0, 1024)
            };
            found.push(if index == 0 { next } else { calculated(next) });
        }
    }
    (found, time(start, count * 17, rate))
}

#[test]
fn a_change_behind_many_frames_in_a_packet_shows_in_the_own_times() {
    // Behind the change to 48000 Hz, each step is 0.7 s shorter than its samples at 16000 Hz. That
    // is no jump, so the row goes on.
    let (mut frames, change) = packets(0, 16_000, 8);
    assert_eq!(change, 8_704_000);
    frames.extend(packets(change, 48_000, 12).0);
    let found = list_at(16_000, &frames);
    let states: Vec<bool> = stretches(&found).iter().map(|stretch| stretch.2).collect();
    assert!(states[0]);
    assert!(states.len() > 1 && !states[1..].contains(&true));
    let place = rate_changes(&found)[0];
    let change = Rational::new(change, 1_000_000).unwrap();
    assert!(place.0 <= change && change <= place.1, "{place:?}");
    // One row holds both rates, so the two blocks overlap.
    assert!(found.stretches[0].last.1 > found.stretches[1].first.0);
}

#[test]
fn a_block_starts_behind_the_first_half_of_the_steps_of_the_block_in_front_of_it() {
    // Each step has a larger ratio than the one in front of it, so each block is a stretch of its
    // own.
    let rising = |length: i64, count: i64| -> Vec<(i64, u32)> {
        let samples = |index: i64| u32::try_from(length * 100 / (120 + 20 * index)).unwrap();
        (0..count).map(|index| (length, samples(index))).collect()
    };
    let blocks = |of: &[(i64, u32)]| -> Vec<Span> {
        let stretches = stretches(&list(&steps(0, of))).into_iter();
        stretches.map(|(first, _, _)| first).collect()
    };
    // Four steps of 0.25 s make a block: the next one starts behind two of them.
    assert_eq!(
        blocks(&rising(250, 8)),
        [span(0, 1_000), span(500, 1_500), span(1_000, 2_000)]
    );
    // Three steps of 0.4 s make a block: the next one starts behind one of them.
    assert_eq!(
        blocks(&rising(400, 5)),
        [span(0, 1_200), span(400, 1_600), span(800, 2_000)]
    );
}

#[test]
fn a_second_of_another_rate_across_the_border_of_two_blocks_shows() {
    // Without the overlap, the blocks would last from 0 to 1 s, from 1 s to 2 s and so on. A second
    // of another rate from 1.5 s on would fill the half of two of them, and that is too little.
    let mut lengths = vec![(100, 100); 40];
    lengths[15..25].fill((100, 93));
    assert_eq!(fits(&lengths), [true, false, true]);
    let found = list(&steps(0, &lengths));
    assert_eq!(
        rate_changes(&found),
        [span(1_000, 2_500), span(1_500, 3_000)]
    );
}

#[test]
fn a_block_needs_a_time_and_a_count_of_steps() {
    for (of, count) in [
        // 1 s with three steps, and with two.
        (&[(300, 300), (300, 300), (400, 400)][..], 1),
        (&[(500, 500), (500, 500)], 0),
        (&[(900, 900), (900, 900)], 0),
        // Just less than 1 s with three steps, and with four.
        (&[(300, 300), (300, 300), (399, 399)], 0),
        (&[(300, 300), (300, 300), (300, 300), (99, 99)], 1),
        // 0.25 s with four steps, and with three, and a little less.
        (&[(60, 60), (60, 60), (60, 60), (70, 70)], 1),
        (&[(80, 80), (80, 80), (90, 90)], 0),
        (&[(60, 60), (60, 60), (60, 60), (69, 69)], 0),
    ] {
        assert_eq!(fits(of), vec![true; count], "{of:?}");
    }
}

#[test]
fn a_block_fits_when_its_ratio_or_its_median_is_near_1() {
    for (of, expected) in [
        // The median is the ratio of each step: 4 % is no other rate, and more is one.
        (&[(260, 250); 4][..], true),
        (&[(1041, 1000); 4], false),
        (&[(240, 250); 5], true),
        (&[(959, 1000); 4], false),
        // The median is 1.1 or 0.9, and the whole block differs by 3 %, and then by a little more.
        (&[(1100, 1000), (1100, 1000), (890, 1000)], true),
        (&[(1100, 1000), (1100, 1000), (891, 1000)], false),
        (&[(900, 1000), (900, 1000), (1110, 1000)], true),
        (&[(900, 1000), (900, 1000), (1109, 1000)], false),
        // The whole block is long because of one step, and the median is 1.
        (&[(100, 100), (100, 100), (700, 100), (100, 100)], true),
        // The whole block is long, and the median is short.
        (&[(900, 1000), (900, 1000), (1600, 1000)], true),
        // The median of an even count is the mean of the two steps in the middle: here 1 and 1.082,
        // and then 1 and 1.08.
        (&[(100, 200), (250, 250), (541, 500), (900, 600)], false),
        (&[(100, 200), (250, 250), (540, 500), (900, 600)], true),
    ] {
        assert_eq!(fits(of), [expected], "{of:?}");
    }
}

#[test]
fn a_stretch_holds_the_blocks_within_3_percent_of_its_first_one() {
    // One block of three steps for each ratio, because a gap ends the row behind each of them.
    let ratios = |ratios: &[i64]| -> usize {
        let mut frames = Vec::new();
        for (index, &ratio) in (0..).zip(ratios) {
            frames.extend(steps(index * 20_000, &[(ratio, 1000); 3]));
        }
        list(&frames).stretches.len()
    };
    assert_eq!(ratios(&[1080, 1112]), 1);
    assert_eq!(ratios(&[1080, 1113]), 2);
    // The 3 % are those of the first block, also when the other one is shorter.
    assert_eq!(ratios(&[1113, 1080]), 1);
    assert_eq!(ratios(&[1113, 1079]), 2);
    // Each one is near the one in front of it, and the third one is not near the first one.
    assert_eq!(ratios(&[1080, 1106, 1132]), 2);
    // Two blocks that fit are one stretch, also when they are more than 3 % apart.
    assert_eq!(ratios(&[971, 1029]), 1);
    // A block that fits does not join one that does not.
    assert_eq!(ratios(&[1030, 1050]), 2);
}

#[test]
fn a_long_step_is_a_gap_and_a_step_far_back_is_a_jump() {
    // Two steps of 0.4 s on each side make no block without the step between them, whose samples
    // last 0.1 s.
    let across = |length: i64| {
        let of = [
            (400, 400),
            (400, 400),
            (length, 100),
            (400, 400),
            (400, 400),
        ];
        fits(&of).len()
    };
    assert_eq!(across(700), 1);
    assert_eq!(across(800), 1);
    assert_eq!(across(801), 0);
    assert_eq!(across(-500), 1);
    assert_eq!(across(-501), 0);
    // A step without samples says nothing about the rate, and the row goes on.
    let empty = [(400, 400), (400, 400), (50, 0), (400, 400)];
    assert_eq!(fits(&empty), [true]);
    let empty_gap = [(400, 400), (400, 400), (701, 0), (400, 400), (400, 400)];
    assert_eq!(fits(&empty_gap).len(), 0);
}

#[test]
fn the_steps_at_the_end_of_a_row_make_a_block_with_steps_in_front_of_them() {
    // The first block lasts from 0 to 1 s. The last three steps have another rate. No other block
    // is full, so the last block takes the steps in front of them until it lasts 1 s. Seven of its
    // ten steps have the first rate.
    let mut lengths = vec![(100, 100); 11];
    lengths.extend([(100, 50); 3]);
    assert_eq!(
        stretches(&list(&steps(0, &lengths))),
        [(span(0, 1_000), span(400, 1_400), true)]
    );
    // With three steps more, six of the ten have the other rate.
    lengths.extend([(100, 50); 3]);
    assert_eq!(
        stretches(&list(&steps(0, &lengths))),
        [
            (span(0, 1_000), span(500, 1_500), true),
            (span(700, 1_700), span(700, 1_700), false)
        ]
    );
    // A row whose last step is in a block makes no block more.
    let whole = list(&steps(0, &[(100, 100); 10]));
    assert_eq!(whole.stretches[0].last, span(0, 1_000));
    let one_more = list(&steps(0, &[(100, 100); 11]));
    assert_eq!(one_more.stretches[0].last, span(100, 1_100));
}

#[test]
fn a_step_with_a_change_ends_the_row_and_belongs_to_none() {
    let blocks = |frames: &[FormatFrame<'_>]| -> Vec<(Span, Span)> {
        let stretches = stretches(&list(frames)).into_iter();
        stretches.map(|(first, last, _)| (first, last)).collect()
    };
    // Nine steps of 0.1 s.
    let frames = steps(0, &[(100, 100); 9]);
    assert_eq!(blocks(&frames), [(span(0, 900), span(0, 900))]);
    // The format changes at the frame at 0.4 s, which is the end of the step in front of it. The
    // three steps that are left there are too few. Five steps follow.
    let mut at_its_end = frames.clone();
    for frame in &mut at_its_end[4..] {
        *frame = mono(*frame);
    }
    assert_eq!(blocks(&at_its_end), [(span(400, 900), span(400, 900))]);
    // The format changes inside the step from 0.4 s to 0.5 s. That makes two rows, and the blocks
    // of both fit.
    let mut inside = frames;
    inside[4].samples = 50;
    inside.insert(5, calculated(mono(frame(450, 50))));
    for frame in &mut inside[6..] {
        *frame = mono(*frame);
    }
    assert_eq!(blocks(&inside), [(span(0, 400), span(500, 900))]);
}

#[test]
fn a_first_step_without_a_time_of_its_own_is_in_no_row() {
    let with_first = |first| {
        let mut frames = steps(0, &[(100, 100); 4]);
        frames[0] = first;
        list(&frames).stretches.len()
    };
    assert_eq!(with_first(frame(0, 100)), 1);
    assert_eq!(with_first(calculated(frame(0, 100))), 0);
    assert_eq!(with_first(absent(frame(0, 100))), 0);
}

#[test]
fn a_step_without_samples_is_in_no_block() {
    // It has no ratio. In a block with the others it would make the time twice as long.
    assert_eq!(fits(&[(100, 100), (100, 0)].repeat(10)), [true]);
}

/// The count of channels and the time of each place.
fn places(list: &RangeFormats) -> Vec<(Option<u32>, Span)> {
    let places = list.layouts.iter();
    places
        .map(|found| (found.layout.channels, found.place))
        .collect()
}

#[test]
fn the_place_of_a_frame_is_its_step() {
    // The frames of a step share its place. The step from 0.4 s to 0.8 s holds both layouts.
    let frames = [
        frame(0, 100),
        calculated(frame(100, 300)),
        frame(400, 100),
        calculated(mono(frame(500, 100))),
        mono(frame(800, 100)),
        mono(frame(900, 100)),
    ];
    assert_eq!(
        places(&list(&frames)),
        // The last frame has no complete step.
        [(Some(2), span(0, 800)), (Some(1), span(400, 1_600))]
    );
    // The layout changes at the end of a step: the places touch.
    let at_the_end = [frame(0, 100), mono(frame(100, 100)), frame(200, 100)];
    assert_eq!(
        places(&list(&at_the_end)),
        [
            (Some(2), span(0, 100)),
            (Some(1), span(100, 200)),
            (Some(2), span(200, 900))
        ]
    );
    // The first frame of a range starts a step in any case.
    let without_a_time = [calculated(mono(frame(0, 100))), frame(300, 100)];
    assert_eq!(
        places(&list(&without_a_time)),
        [(Some(1), span(0, 300)), (Some(2), span(300, 1_000))]
    );
}

#[test]
fn a_place_in_a_gap_a_jump_and_at_the_end_lasts_700_ms_or_its_samples() {
    // A gap up to 5 s, and then the time goes back by 3 s.
    let frames = [
        mono(frame(0, 100)),
        frame(5_000, 100),
        mono(frame(2_000, 100)),
    ];
    assert_eq!(
        places(&list(&frames)),
        [
            (Some(1), span(0, 700)),
            (Some(2), span(5_000, 5_700)),
            (Some(1), span(2_000, 2_700))
        ]
    );
    // The samples of these steps last longer.
    let long = [mono(frame(0, 900)), frame(5_000, 800)];
    assert_eq!(
        places(&list(&long)),
        [(Some(1), span(0, 900)), (Some(2), span(5_000, 5_800))]
    );
    // A step that goes back by at most 0.5 s has no length.
    let back = [frame(1_000, 100), mono(frame(500, 100))];
    assert_eq!(
        places(&list(&back)),
        [(Some(2), span(1_000, 1_000)), (Some(1), span(500, 1_200))]
    );
}

#[test]
fn the_places_of_one_layout_join_only_when_they_touch() {
    let mut frames = steps(0, &[(100, 100); 50]);
    assert_eq!(places(&list(&frames)), [(Some(2), span(0, 5_700))]);
    // A gap of 10 s between them.
    frames.extend(steps(15_000, &[(100, 100); 5]));
    assert_eq!(
        places(&list(&frames)),
        [(Some(2), span(0, 5_700)), (Some(2), span(15_000, 16_200))]
    );
}

/// Steps of 0.1 s with a change of the rate behind 3 s.
fn change_at_3_s() -> RangeFormats {
    let mut lengths = vec![(100, 100); 30];
    lengths.extend([(100, 93); 30]);
    list(&steps(0, &lengths))
}

#[test]
fn the_place_of_a_change_of_the_rate_holds_a_block_on_each_side() {
    // The block from 2.5 s to 3.5 s holds both rates and still fits.
    assert_eq!(rate_changes(&change_at_3_s()), [span(2_500, 4_000)]);
    // A gap of 60 s between the two rates.
    let mut frames = steps(0, &[(100, 100); 20]);
    frames.extend(steps(62_000, &[(100, 93); 20]));
    assert_eq!(rate_changes(&list(&frames)), [span(1_000, 63_000)]);
    // The time goes back between the two rates, and the place holds both blocks.
    let mut frames = steps(20_000, &[(100, 100); 20]);
    frames.extend(steps(0, &[(100, 93); 20]));
    assert_eq!(rate_changes(&list(&frames)), [span(0, 22_000)]);
}

#[test]
fn a_short_part_between_two_ends_of_a_row_is_a_block_of_its_own() {
    let good = steps(0, &[(100, 100); 20]);
    // Three steps of 0.64 s in another rate between two gaps. An MPEG-TS holds up to that time in
    // one packet when it has a long delay.
    let mut between_gaps = good.clone();
    between_gaps.extend(steps(10_000, &[(640, 107); 3]));
    between_gaps.extend(steps(20_000, &[(100, 100); 20]));
    let found = list(&between_gaps);
    assert_eq!(found.stretches.len(), 3);
    assert_eq!(found.stretches[1].first, span(10_000, 11_920));

    // The same between two changes of the layout. The step in front of the second change is in no
    // row, so the part needs one step more.
    let between_changes = |count: usize| {
        let part = steps(2_000, &vec![(640, 107); count]);
        let end = 2_000 + 640 * i64::try_from(count).unwrap();
        let mut frames = good[..20].to_vec();
        frames.extend(part[..count].iter().map(|frame| mono(*frame)));
        frames.extend(steps(end, &[(100, 100); 20]));
        list(&frames)
    };
    assert_eq!(between_changes(3).stretches.len(), 1);
    let found = between_changes(4);
    assert_eq!(found.stretches.len(), 3);
    assert_eq!(found.stretches[1].first, span(2_000, 3_920));
}

#[test]
fn the_frames_in_front_of_the_first_timestamp_move_together() {
    let mut fold = FormatFold::new(1000);
    fold.add(&absent(frame(0, 100))).unwrap();
    fold.add(&absent(mono(frame(100, 100)))).unwrap();
    fold.move_by(ms(5_000)).unwrap();
    fold.add(&mono(frame(5_200, 100))).unwrap();
    let found = fold.finish().unwrap();
    assert_eq!(found.changes, [span(5_100, 5_100)]);
    assert_eq!(
        places(&found),
        [(Some(2), span(5_000, 5_200)), (Some(1), span(5_000, 5_900))]
    );
}

#[test]
fn a_list_without_frames_is_empty() {
    assert_eq!(list(&[]), RangeFormats::default());
    // One frame has a place and no step.
    let one = list(&[frame(0, 100)]);
    assert_eq!(places(&one), [(Some(2), span(0, 700))]);
    assert_eq!(one.stretches, []);
}

#[test]
fn a_long_row_keeps_only_the_steps_that_the_rule_needs() {
    let mut fold = FormatFold::new(1000);
    for index in 0..20_000 {
        fold.add(&frame(index * 100, 100)).unwrap();
        // The last full block has ten steps, and at most four follow it before the next one.
        assert!(fold.row.steps.len() <= 14, "{}", fold.row.steps.len());
    }
    let found = fold.finish().unwrap();
    assert_eq!(found.stretches.len(), 1);
    assert_eq!(found.layouts.len(), 1);
}

#[test]
fn more_than_a_million_entries_fail() {
    let changes_too_often = |error: ProbeParseError| {
        let text = error.to_string();
        assert!(text.contains("changes too often"), "{text}");
    };
    // Each frame has another layout than the one in front of it.
    let alternate = |index: i64| {
        let next = frame(index, 1);
        if index % 2 == 0 {
            next
        } else {
            mono(next)
        }
    };
    let mut fold = FormatFold::new(1000);
    let count = i64::try_from(MOST_AUDIO_GAPS).unwrap();
    for index in 0..=count {
        fold.add(&alternate(index)).unwrap();
    }
    assert_eq!(fold.found.changes.len(), MOST_AUDIO_GAPS);
    changes_too_often(fold.add(&alternate(count + 1)).unwrap_err());

    // The lists of several ranges count together, and each kind of entry counts alone.
    let place = LayoutPlace {
        layout: layout(None, None),
        place: span(0, 1),
    };
    let stretch = Stretch {
        misfit: None,
        first: span(0, 1),
        last: span(0, 1),
        whole: span(0, 1),
    };
    let of = |stretches: usize, changes: usize, layouts: usize| RangeFormats {
        stretches: vec![stretch.clone(); stretches],
        changes: vec![span(0, 1); changes],
        layouts: vec![place.clone(); layouts],
    };
    let half = MOST_AUDIO_GAPS / 2;
    let mut lists = vec![of(half, half, half), of(half, half, half)];
    check_length(&lists).unwrap();
    for one_more in [of(1, 0, 0), of(0, 1, 0), of(0, 0, 1)] {
        lists.push(one_more);
        changes_too_often(check_length(&lists).unwrap_err());
        lists.pop();
    }
}

#[test]
fn a_row_of_more_than_a_million_steps_fails() {
    // Each frame has the time of the one in front of it, so the steps never last 1 s.
    let found = list(&[frame(5_000, 100); 1_000]);
    assert!(found.stretches.is_empty());
    assert_eq!(places(&found), [(Some(2), span(5_000, 5_700))]);
    // The same up to the limit, without a million frames.
    let with_steps = |count: usize| {
        let mut fold = FormatFold::new(1000);
        for _ in 0..2 {
            fold.add(&frame(5_000, 100)).unwrap();
        }
        fold.row.steps = vec![fold.row.steps[0]; count];
        fold.add(&frame(5_000, 100))
    };
    with_steps(MOST_AUDIO_GAPS - 1).unwrap();
    let error = with_steps(MOST_AUDIO_GAPS).unwrap_err().to_string();
    assert!(
        error.contains("times of the audio frames do not go on"),
        "{error}"
    );
}

#[test]
fn a_time_that_does_not_fit_fails() {
    let at = |seconds| FormatFrame {
        start: Rational::new(seconds, 1).unwrap(),
        ..frame(0, 100)
    };
    for frames in [
        &[at(0), at(i64::MAX)][..],
        &[at(i64::MAX)],
        &[at(-9_000_000_000_000), at(9_000_000_000_000)],
    ] {
        let mut fold = FormatFold::new(1000);
        let added = frames.iter().try_for_each(|frame| fold.add(frame));
        let answer = added.and_then(|()| fold.finish().map(|_| ()));
        let text = answer.unwrap_err().to_string();
        assert!(text.contains("out of range"), "{text}");
    }
    let mut fold = FormatFold::new(1000);
    fold.add(&absent(at(1))).unwrap();
    assert!(fold.move_by(Rational::new(i64::MAX, 1).unwrap()).is_err());
}

// -- the questions
// ---------------------------------------------------------------------------------

/// The list of audio that is stereo up to 10 s and mono from there to 20 s.
fn stereo_then_mono() -> [RangeFormats; 1] {
    let mut frames = steps(0, &[(100, 100); 200]);
    for frame in &mut frames[100..] {
        *frame = mono(*frame);
    }
    [list(&frames)]
}

fn mono_layout() -> AudioLayout {
    layout(Some("mono"), Some(1))
}

#[test]
fn the_layout_is_the_widest_one_in_the_marked_parts_when_they_hold_another_one() {
    let formats = stereo_then_mono();
    let (mono, stereo) = (mono_layout(), stereo_layout());
    let (in_front, behind) = (span(5_000, 6_000), span(15_000, 16_000));
    for (probed, parts, widest, varies) in [
        // One layout, which is the one of the probe or not.
        (&stereo, &[in_front][..], &stereo, false),
        (&stereo, &[behind], &mono, false),
        (&mono, &[in_front], &stereo, false),
        (&mono, &[behind], &mono, false),
        // Both layouts, in two parts in both orders and in one part.
        (&stereo, &[in_front, behind], &stereo, true),
        (&mono, &[behind, in_front], &stereo, true),
        (&mono, &[span(9_000, 11_000)], &stereo, true),
        // The change is at the border of the part.
        (&stereo, &[span(9_000, 10_000)], &stereo, false),
        (&stereo, &[span(10_000, 11_000)], &mono, false),
        // No frame, because the audio ends in front of the part.
        (&stereo, &[span(30_000, 31_000)], &stereo, false),
        (&mono, &[span(30_000, 31_000)], &mono, false),
        (&stereo, &[], &stereo, false),
    ] {
        let found = source_layout(&formats, probed, parts);
        let expected = (widest, varies);
        assert_eq!(
            (&found.layout, found.varies),
            expected,
            "{probed:?} {parts:?}"
        );
    }
    // A read that failed gives no list, and the plan keeps the layout of the probe.
    let found = source_layout(&[], &stereo, &[behind]);
    assert_eq!((found.layout, found.varies), (stereo, false));
}

#[test]
fn a_value_that_is_not_known_makes_no_other_layout() {
    let of = |frames: &[FormatFrame<'_>], probed: &AudioLayout| {
        let found = source_layout(&[list(frames)], probed, &[span(0, 10_000)]);
        (found.layout, found.varies)
    };
    let with = |at, name, channels| FormatFrame {
        layout: name,
        channels,
        ..frame(at, 100)
    };
    // The probe knows nothing, or a part of it: the plan keeps the layout of the probe.
    for probed in [layout(None, None), layout(None, Some(2)), stereo_layout()] {
        let found = of(&[frame(0, 100), frame(100, 100)], &probed);
        assert_eq!(found, (probed, false));
    }
    // The frames know nothing, or a part of it.
    for frames in [
        [with(0, None, None), with(100, None, None)],
        [with(0, None, Some(2)), with(100, Some("stereo"), None)],
    ] {
        assert_eq!(of(&frames, &stereo_layout()), (stereo_layout(), false));
    }
    // A count alone is another layout.
    let four = layout(None, Some(4));
    assert_eq!(
        of(&[with(0, None, Some(4))], &stereo_layout()),
        (four, false)
    );
}

#[test]
fn of_two_layouts_with_one_count_the_first_one_in_the_file_is_the_widest() {
    let with = |at, name| FormatFrame {
        layout: name,
        channels: Some(4),
        ..frame(at, 100)
    };
    let widest = |frames: &[FormatFrame<'_>]| {
        let found = source_layout(&[list(frames)], &stereo_layout(), &[span(0, 10_000)]);
        found.layout.name.unwrap()
    };
    let (quad, other) = (Some("quad"), Some("4.0"));
    assert_eq!(widest(&[with(0, quad), with(100, other)]), "quad");
    assert_eq!(widest(&[with(0, other), with(100, quad)]), "4.0");
    // The first one in the order of the frames, also when the times go back.
    assert_eq!(widest(&[with(5_000, other), with(0, quad)]), "4.0");
    // The order of the marked parts does not matter.
    let formats = [list(&[with(0, quad), with(5_000, other)])];
    let parts = [span(5_000, 5_100), span(0, 100)];
    let found = source_layout(&formats, &stereo_layout(), &parts);
    assert_eq!(found.layout.name.as_deref(), quad);
    // A frame whose name is not known does not hide the name.
    assert_eq!(widest(&[with(0, None), with(100, quad)]), "quad");
}

#[test]
fn a_short_part_inside_one_step_holds_the_layouts_of_the_step() {
    // The calculated times of the mono frames lie in front of the part.
    let formats = [list(&[
        frame(0, 100),
        calculated(mono(frame(100, 100))),
        calculated(mono(frame(200, 100))),
        mono(frame(1_000, 100)),
        mono(frame(1_100, 100)),
    ])];
    let found = source_layout(&formats, &stereo_layout(), &[span(600, 700)]);
    assert!(found.varies);
    let behind = source_layout(&formats, &stereo_layout(), &[span(1_050, 1_100)]);
    assert_eq!((behind.layout, behind.varies), (mono_layout(), false));
}

#[test]
fn the_layout_is_alone_when_all_audio_up_to_the_last_out_point_has_it() {
    let alone = |formats: &[RangeFormats], probed: &AudioLayout, parts: &[Span]| {
        source_layout(formats, probed, parts).alone
    };
    let (stereo, mono) = (stereo_layout(), mono_layout());
    // The layout changes at 10 s.
    let formats = stereo_then_mono();
    assert_eq!(alone(&formats, &stereo, &[span(4_000, 5_000)]), Some(true));
    assert_eq!(alone(&formats, &stereo, &[span(9_000, 10_000)]), Some(true));
    assert_eq!(
        alone(&formats, &stereo, &[span(9_000, 10_001)]),
        Some(false)
    );
    // The marked part has only the layout behind the change, and the one in front is another one.
    assert_eq!(alone(&formats, &mono, &[span(12_000, 13_000)]), Some(false));
    // The last Out point counts, whatever the order of the parts is.
    let parts = [span(12_000, 13_000), span(4_000, 5_000)];
    assert_eq!(alone(&formats, &stereo, &parts), Some(false));
    // The audio ends in front of the marked part, so the layout is that of the probe.
    let ended = [list(&steps(5_000, &[(100, 100); 5]))];
    let part = [span(20_000, 21_000)];
    assert_eq!(alone(&ended, &stereo, &part), Some(true));
    assert_eq!(alone(&ended, &mono, &part), Some(false));
    // A value that is not known makes no difference.
    assert_eq!(alone(&ended, &layout(None, Some(2)), &part), Some(true));
    // The list has no audio in front of the Out point.
    assert_eq!(alone(&ended, &stereo, &[span(1_000, 2_000)]), None);
    assert_eq!(alone(&[], &stereo, &part), None);
}

#[test]
fn a_change_counts_when_its_place_reaches_into_the_part() {
    let formats = stereo_then_mono();
    for (part, expected) in [
        (span(9_000, 11_000), true),
        (span(9_999, 10_001), true),
        // The change is a point at the start or at the end of the part.
        (span(10_000, 11_000), false),
        (span(9_000, 10_000), false),
        (span(0, 1_000), false),
    ] {
        assert_eq!(holds_change(&formats, part), expected, "{part:?}");
        // The list of another range has the change.
        let two_ranges = [RangeFormats::default(), formats[0].clone()];
        assert_eq!(holds_change(&two_ranges, part), expected, "{part:?}");
    }
    assert!(!holds_change(&[], span(9_000, 11_000)));

    // The place of this change of the rate lasts from 2.5 s to 4 s.
    let formats = [change_at_3_s()];
    for (part, expected) in [
        (span(0, 2_500), false),
        (span(0, 2_501), true),
        (span(3_999, 5_000), true),
        (span(4_000, 5_000), false),
    ] {
        assert_eq!(holds_change(&formats, part), expected, "{part:?}");
    }
}

#[test]
fn a_part_with_another_layout_than_the_probe_holds_another_format() {
    let formats = stereo_then_mono();
    let behind = span(15_000, 16_000);
    for (probed, part, expected) in [
        (stereo_layout(), span(5_000, 10_000), false),
        (stereo_layout(), span(5_000, 10_001), true),
        (stereo_layout(), behind, true),
        (mono_layout(), span(5_000, 6_000), true),
        (mono_layout(), span(10_000, 16_000), false),
        // A value that the probe does not know refuses nothing.
        (layout(None, None), behind, false),
        (layout(None, Some(1)), behind, false),
        (layout(None, Some(2)), behind, true),
        (layout(Some("stereo"), None), behind, true),
    ] {
        let found = holds_other_format(&formats, &probed, part);
        assert_eq!(found, expected, "{probed:?} {part:?}");
    }
    assert!(!holds_other_format(&[], &stereo_layout(), behind));
}

#[test]
fn a_block_of_another_rate_also_stands_for_the_audio_beside_it() {
    let holds = |list: &RangeFormats, part: Span| {
        holds_other_format(std::slice::from_ref(list), &stereo_layout(), part)
    };
    let (good, slow) = ([(100, 100); 20], [(100, 93); 20]);
    // The other rate alone, from 10 s to 12 s: the audio up to both ends of the range.
    let alone = list(&steps(10_000, &slow));
    assert!(holds(&alone, span(0, 1_000)));
    assert!(holds(&alone, span(50_000, 51_000)));
    // Between two parts that fit, with a gap on each side. Their last block ends at 2 s, and their
    // first one starts at 20 s.
    let mut between = steps(0, &good);
    between.extend(steps(10_000, &slow));
    between.extend(steps(20_000, &good));
    let between = list(&between);
    for (part, expected) in [
        (span(1_000, 2_000), false),
        // The last frame in front of the gap has no complete step.
        (span(1_000, 2_001), true),
        (span(5_000, 6_000), true),
        (span(11_000, 11_100), true),
        // The last packets in front of the second gap.
        (span(12_000, 12_100), true),
        (span(19_999, 20_100), true),
        (span(20_000, 20_100), false),
    ] {
        assert_eq!(holds(&between, part), expected, "{part:?}");
    }
    // The blocks of the two rates overlap in one row. The first one of the other rate starts at 3
    // s, and it counts as a whole.
    let one_row = change_at_3_s();
    assert!(!holds(&one_row, span(0, 3_000)));
    assert!(holds(&one_row, span(2_900, 3_001)));
    // A range whose blocks all fit.
    assert!(!holds(&list(&steps(0, &good)), span(0, 50_000)));
}

#[test]
fn a_block_of_another_rate_counts_in_the_whole_time_of_a_stretch_that_goes_back() {
    // The other rate from 50 s, then from 10 s, and then from 30 s. The audio with the good rate
    // lies at 90 s.
    let slow = [(100, 93); 20];
    let mut frames = steps(50_000, &slow);
    frames.extend(steps(10_000, &slow));
    frames.extend(steps(30_000, &slow));
    frames.extend(steps(90_000, &[(100, 100); 20]));
    let formats = [list(&frames)];
    assert_eq!(formats[0].stretches.len(), 2);
    assert_eq!(formats[0].stretches[0].whole, span(10_000, 52_000));
    for at in [10_000, 30_000, 50_000, 89_000] {
        let part = span(at, at + 100);
        assert!(holds_other_format(&formats, &stereo_layout(), part), "{at}");
    }
    let good = span(90_000, 90_100);
    assert!(!holds_other_format(&formats, &stereo_layout(), good));
    // The audio with the good rate is behind the other one in the file, but in front of it in time.
    let mut frames = steps(50_000, &slow);
    frames.extend(steps(10_000, &[(100, 100); 20]));
    let part = span(51_000, 51_100);
    assert!(holds_other_format(&[list(&frames)], &stereo_layout(), part));
}

// -- with the installed FFmpeg
// ----------------------------------------------------------------------

/// Write an MPEG-TS whose audio has a part of 12 s for each of `parts`, which holds the options of
/// its encoder. The parts follow each other in the time, as a recorder leaves them that connects
/// again. With `many`, FFmpeg writes the packets again. A packet of AAC then holds many frames, and
/// all times are [`DELAY`] later.
fn write_parts(ffmpeg: &Path, path: &Path, parts: &[&[&str]], many: bool) {
    let run = |input: &[&str], output: &[&str], path: &Path| {
        let status = crate::procutil::command_without_console(ffmpeg)
            .args(["-hide_banner", "-nostdin", "-loglevel", "error", "-y"])
            .args(input)
            .args(output)
            .args(["-muxpreload", "0", "-f", "mpegts"])
            .arg(path)
            .status()
            .unwrap();
        assert!(status.success());
    };
    let mut joined = Vec::new();
    for (index, encoder) in parts.iter().enumerate() {
        let own = path.with_extension(format!("{index}.ts"));
        let offset = (12 * index).to_string();
        let mut output = encoder.to_vec();
        output.extend(["-output_ts_offset", &offset, "-muxdelay", "0"]);
        run(&["-f", "lavfi", "-i", "sine=440:d=12"], &output, &own);
        joined.extend(std::fs::read(&own).unwrap());
    }
    if many {
        let one = path.with_extension("one.ts");
        std::fs::write(&one, joined).unwrap();
        let input = ["-copyts", "-i", one.to_str().unwrap()];
        run(&input, &["-c", "copy"], path);
    } else {
        std::fs::write(path, joined).unwrap();
    }
}

/// Two times 0.7 s, the time that FFmpeg adds in an MPEG-TS for its default `-muxdelay`, in
/// milliseconds.
const DELAY: i64 = 1_400;

/// Read `ranges` of the audio of `path`, whose first part has the sample rate 48000 Hz.
fn read_ranges(
    ffprobe: &Path,
    path: &Path,
    ranges: &[(Option<Rational>, Rational)],
) -> AudioFrames {
    let read = AudioGapRead {
        stream_index: 0,
        sample_rate: 48_000,
        ranges,
        counted: ranges,
        min_gap: ms(100),
        flv: None,
        timeout: Duration::from_secs(30),
        check: &SourceCheck::alone(ranges),
    };
    probe_audio_gaps(ffprobe, path, &read, &AtomicBool::new(false)).unwrap()
}

#[test]
fn the_list_of_a_real_source_has_its_change_and_each_range_has_its_own_list() {
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    let aac = |channels, rate| ["-c:a", "aac", "-ac", channels, "-ar", rate];
    let s302m = |format| {
        let samples = ["-ac", "2", "-ar", "48000", "-sample_fmt", format];
        [&["-c:a", "s302m", "-strict", "-2"], &samples[..]].concat()
    };
    let stereo = aac("2", "48000");
    let of_probe = stereo_layout();
    // The options of the two parts, whether the rate changes, and whether the layout changes.
    for (name, first, second, rate, other_layout) in [
        ("lower", &stereo[..], &aac("2", "44100")[..], true, false),
        ("higher", &stereo, &aac("2", "96000"), true, false),
        ("mono", &stereo, &aac("1", "48000"), false, true),
        ("surround", &stereo, &aac("6", "48000"), false, true),
        ("samples", &s302m("s16"), &s302m("s32"), false, false),
    ] {
        for many in [false, true] {
            let directory = TestDirectory::new();
            let path = directory.path.join("source.ts");
            write_parts(&ffmpeg, &path, &[first, second], many);
            let name = format!("{name}, many frames: {many}");
            let delay = if many { DELAY } else { 0 };
            let at = |milliseconds: i64| ms(delay + milliseconds);
            let part = |start: i64, end: i64| (at(start), at(end));

            let whole = read_ranges(&ffprobe, &path, &[(None, at(24_000))]);
            let formats = &whole.formats;
            assert_eq!(formats.len(), 1, "{name}");
            // The second part starts within one frame of 12 s, and the first one ends there too. A
            // change of the rate has a block of about 1 s on each side, and a block that holds a
            // part of both rates can have a ratio of its own.
            let at_frames = formats[0].changes.iter().copied();
            assert_eq!(at_frames.len(), usize::from(!rate), "{name}");
            let (start, end) = at_frames
                .chain(formats[0].rate_changes())
                .reduce(hull)
                .unwrap();
            let margin = if rate { 2_500 } else { 100 };
            assert!(
                at(12_000 - margin) < start && start < at(12_100),
                "{name}: {start:?}"
            );
            assert!(
                at(11_970) < end && end < at(12_600 + margin),
                "{name}: {end:?}"
            );

            let (in_front, behind) = (part(2_000, 9_000), part(15_000, 22_000));
            let across = part(9_000, 15_000);
            assert!(!holds_change(formats, in_front), "{name}");
            assert!(!holds_change(formats, behind), "{name}");
            assert!(holds_change(formats, across), "{name}");
            let other = rate || other_layout;
            assert!(!holds_other_format(formats, &of_probe, in_front), "{name}");
            assert_eq!(
                holds_other_format(formats, &of_probe, behind),
                other,
                "{name}"
            );
            let found = source_layout(formats, &of_probe, &[across]);
            assert_eq!(found.varies, other_layout, "{name}");
            let found = source_layout(formats, &of_probe, &[behind]).layout;
            assert_eq!(found != of_probe, other_layout, "{name}: {found:?}");

            // Two ranges far from each other: no change lies in one of them, and nothing crosses
            // from the first one into the second one.
            let ranges = [(None, at(5_000)), (Some(at(17_000)), at(24_000))];
            let apart = read_ranges(&ffprobe, &path, &ranges).formats;
            assert_eq!(apart.len(), 2, "{name}");
            assert!(!holds_change(&apart, part(0, 24_000)), "{name}");
            let holds = |list, part| holds_other_format(&apart[list..=list], &of_probe, part);
            assert!(!holds(0, in_front), "{name}");
            assert_eq!(holds(1, behind), other, "{name}");
        }
    }
}
