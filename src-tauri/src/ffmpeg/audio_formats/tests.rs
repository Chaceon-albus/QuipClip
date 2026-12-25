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

/// A fold at `sample_rate` whose range holds no last Out point.
fn fold_at(sample_rate: u32) -> FormatFold {
    FormatFold::new(sample_rate, ms(1_000_000), &[]).unwrap()
}

fn list_at(sample_rate: u32, frames: &[FormatFrame<'_>]) -> RangeFormats {
    let mut fold = fold_at(sample_rate);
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

/// `frames` with a last step that is one microsecond shorter.
fn one_microsecond_shorter(frames: &[FormatFrame<'static>]) -> Vec<FormatFrame<'static>> {
    let mut frames = frames.to_vec();
    let last = frames.last_mut().unwrap();
    last.start = last
        .start
        .sub(Rational::new(1, 1_000_000).unwrap())
        .unwrap();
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

/// The place of each change at a frame.
fn change_places(list: &RangeFormats) -> Vec<Span> {
    list.changes.iter().map(|change| change.place).collect()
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
        assert_eq!(change_places(&found), expected[..count], "{second:?}");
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
    assert_eq!(change_places(&list(&same)), []);
    let other = [frame(0, 100), unknown(100), mono(frame(200, 100))];
    assert_eq!(change_places(&list(&other)), [span(200, 200)]);
    // Only the layout is not known.
    let without_name = FormatFrame {
        layout: None,
        ..mono(frame(100, 100))
    };
    assert_eq!(
        change_places(&list(&[frame(0, 100), without_name])),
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
    assert_eq!(change_places(&list(&step)), [span(0, 400)]);
    // At the end of the range, the place lasts 0.7 s.
    assert_eq!(change_places(&list(&step[..3])), [span(0, 700)]);
    // The next frame with a time of its own has another format: the place is its start.
    let at_the_end = [
        frame(0, 100),
        calculated(frame(100, 100)),
        mono(frame(200, 100)),
    ];
    assert_eq!(change_places(&list(&at_the_end)), [span(200, 200)]);
    // A frame without a timestamp starts where the frame in front of it ends.
    let without_a_time = [frame(0, 100), absent(mono(frame(100, 100)))];
    assert_eq!(change_places(&list(&without_a_time)), [span(100, 100)]);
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
        assert_eq!(change_places(&found), [], "{name}");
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
    let mut fold = fold_at(1000);
    fold.add(&absent(frame(0, 100))).unwrap();
    fold.add(&absent(mono(frame(100, 100)))).unwrap();
    fold.move_by(ms(5_000)).unwrap();
    fold.add(&mono(frame(5_200, 100))).unwrap();
    let found = fold.finish().unwrap();
    assert_eq!(change_places(&found), [span(5_100, 5_100)]);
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
    let mut fold = fold_at(1000);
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
    let mut fold = fold_at(1000);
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
    let change = Change::inside_a_row(span(0, 1), None);
    let pace = Pace {
        microseconds: 1_000,
        samples: 1,
    };
    let stretch = Stretch {
        audio_start: None,
        row_start: None,
        in_front_of_row: None,
        misfit: None,
        first: span(0, 1),
        last: span(0, 1),
        whole: span(0, 1),
        pace,
        last_pace: pace,
    };
    let of = |stretches: usize, changes: usize, layouts: usize| RangeFormats {
        stretches: vec![stretch.clone(); stretches],
        changes: vec![change; changes],
        layouts: vec![place.clone(); layouts],
        ..RangeFormats::default()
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
        let mut fold = fold_at(1000);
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
        let mut fold = fold_at(1000);
        let added = frames.iter().try_for_each(|frame| fold.add(frame));
        let answer = added.and_then(|()| fold.finish().map(|_| ()));
        let text = answer.unwrap_err().to_string();
        assert!(text.contains("out of range"), "{text}");
    }
    let mut fold = fold_at(1000);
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

/// The list of `frames` at 1000 Hz from a range that ends at 100 s, with the last Out points `outs`
/// in milliseconds.
fn list_with_ends(frames: &[FormatFrame<'_>], outs: &[i64]) -> RangeFormats {
    let outs: Vec<Rational> = outs.iter().map(|&out| ms(out)).collect();
    let mut fold = FormatFold::new(1000, ms(100_000), &outs).unwrap();
    for frame in frames {
        fold.add(frame).unwrap();
    }
    fold.finish().unwrap()
}

/// Whether an input that ends at `out` milliseconds has an open end, when the audio can always go
/// on.
fn open_at(frames: &[FormatFrame<'_>], out: i64) -> bool {
    has_open_end(&[list_with_ends(frames, &[out])], None)
}

#[test]
fn an_input_has_an_open_end_with_less_than_1_s_of_audio_behind_its_last_out_point() {
    // Frames of 100 ms up to 20.1 s. The step of the last one has no end, so it does not count.
    // Each other step is in several blocks and counts once.
    let frames = steps(0, &[(100, 100); 200]);
    for (out, open) in [
        (10_000, false),
        (19_000, false),
        (19_001, true),
        (19_100, true),
    ] {
        assert_eq!(open_at(&frames, out), open, "{out}");
    }
    // One microsecond less than 1 s.
    assert!(open_at(&one_microsecond_shorter(&frames), 19_000));
    // An Out point between two microseconds: the step that starts right in front of it does not
    // count.
    let out = ms(19_000)
        .add(Rational::new(1, 3_000_000).unwrap())
        .unwrap();
    let mut fold = FormatFold::new(1000, ms(100_000), &[out]).unwrap();
    for frame in &frames {
        fold.add(frame).unwrap();
    }
    assert!(has_open_end(&[fold.finish().unwrap()], None));
    // The audio behind the Out point can have another rate: its time counts, and not its samples.
    let mut slower = steps(0, &[(100, 100); 50]);
    slower.extend(steps(5_100, &[(100, 40); 10]));
    assert!(!open_at(&slower, 5_100));
    assert!(open_at(&slower, 5_200));
    // Each input of the range counts, and so does each range.
    let far = list_with_ends(&frames, &[10_000]);
    let near = list_with_ends(&frames, &[10_000, 19_500]);
    assert!(!has_open_end(&[far.clone(), far.clone()], None));
    assert!(has_open_end(&[far.clone(), near.clone()], None));
    assert!(has_open_end(&[near, far], None));
}

#[test]
fn an_input_has_an_open_end_only_when_the_audio_can_go_on_behind_the_range() {
    let open = [list_with_ends(&steps(0, &[(100, 100); 50]), &[4_900])];
    // The range ends at 100 s.
    for (audio_end, expected) in [
        (None, true),
        (Some(ms(5_100)), false),
        (Some(ms(100_000)), false),
        (Some(ms(100_001)), true),
    ] {
        assert_eq!(has_open_end(&open, audio_end), expected, "{audio_end:?}");
    }
    // A read that failed, and one of a range that holds no last Out point.
    assert!(!has_open_end(&[], None));
    assert!(!has_open_end(&[list(&steps(0, &[(100, 100); 50]))], None));
}

#[test]
fn only_the_steps_of_a_block_count_behind_the_last_out_point() {
    // A gap behind 10 s, and then packets of 0.64 s: two steps are in no block, and three are.
    let behind_a_gap = |count: usize| {
        let mut frames = steps(0, &[(100, 100); 99]);
        frames.extend(steps(15_000, &vec![(640, 640); count]));
        frames
    };
    assert!(open_at(&behind_a_gap(2), 10_000));
    assert!(!open_at(&behind_a_gap(3), 10_000));
    // The step starts in front of the Out point, and the calculated times of its frames lie behind
    // it.
    let mut frames = steps(0, &[(1_000, 1_000); 10]);
    frames.pop();
    frames.push(frame(10_000, 500));
    frames.extend((0..10).map(|index| calculated(frame(10_500 + index * 500, 500))));
    frames.push(frame(15_500, 100));
    assert!(open_at(&frames, 10_001));
    assert!(!open_at(&frames, 10_000));
    // No frame has a place, so nothing lies behind the Out point.
    let fold = FormatFold::new(1000, ms(100_000), &[ms(5_000)]).unwrap();
    assert!(has_open_end(&[fold.finish_without_a_place()], None));
}

#[test]
fn a_source_has_a_change_when_one_of_its_ranges_holds_one() {
    let same = list(&steps(0, &[(100, 100); 50]));
    // A range wholly in another rate holds no change, and neither does one beside it.
    let other = list(&steps(10_000, &[(100, 50); 50]));
    let [layouts] = stereo_then_mono();
    for (formats, expected) in [
        (vec![], false),
        (vec![same.clone()], false),
        (vec![same.clone(), other.clone()], false),
        (vec![layouts], true),
        (vec![same, change_at_3_s(), other], true),
    ] {
        assert_eq!(has_change(&formats), expected);
    }
}

#[test]
fn the_calculated_times_mislead_only_with_a_block_that_does_not_fit() {
    let with_calculated = |length: i64| {
        let mut frames = steps(0, &[(length, 100); 50]);
        frames.insert(
            10,
            calculated(FormatFrame {
                samples: 0,
                ..frames[9]
            }),
        );
        list(&frames)
    };
    let (fits, misfits) = (with_calculated(100), with_calculated(200));
    let (own_fits, own_misfits) = (
        list(&steps(0, &[(100, 100); 50])),
        list(&steps(0, &[(200, 100); 50])),
    );
    for (formats, expected) in [
        (vec![], false),
        (vec![fits.clone()], false),
        (vec![own_misfits.clone()], false),
        (vec![misfits], true),
        // The two signs in two ranges, in both orders.
        (vec![fits.clone(), own_misfits.clone()], true),
        (vec![own_misfits, fits.clone()], true),
        (vec![own_fits, fits], false),
    ] {
        assert_eq!(has_misleading_times(&formats), expected);
    }
}

#[test]
fn the_sample_formats_have_the_order_of_their_first_frames() {
    let of = |names: &[Option<&'static str>]| {
        let frames = names.iter().zip(0..).map(|(&name, index)| FormatFrame {
            sample_format: name,
            ..frame(index * 100, 100)
        });
        list(&frames.collect::<Vec<_>>())
    };
    let first = of(&[None, Some("s32p"), Some("s16p"), Some("s32p")]);
    let second = of(&[Some("fltp"), Some("s16p")]);
    assert_eq!(
        sample_formats(&[first.clone(), second.clone()]),
        ["s32p", "s16p", "fltp"]
    );
    assert_eq!(sample_formats(&[second, first]), ["fltp", "s16p", "s32p"]);
    assert_eq!(sample_formats(&[of(&[None])]), [""; 0]);
    assert_eq!(sample_formats(&[]), [""; 0]);
}

/// The input that starts at the start of the file.
const AT_THE_START: InputStart = InputStart::At(None);

/// An input that is not the one of the first piece and starts at `start` milliseconds. At 1000 Hz,
/// each millisecond is a sample.
fn other(start: i64) -> InputStart {
    InputStart::At(Some(start))
}

/// The input of the first piece, whose In point is at `in_point` milliseconds.
fn first(in_point: i64) -> InputStart {
    InputStart::FirstPiece(in_point)
}

/// What an input from `start` on reads, whose last Out point is at `out` milliseconds.
fn read_to(start: InputStart, out: i64) -> InputRead {
    InputRead {
        start,
        last_out: out,
        sample_rate: 1_000,
        tolerance: ms(0),
    }
}

/// Whether a change in `frames` refuses a job with `input`, whose last Out point is at `out`
/// milliseconds.
fn refuses(frames: &[FormatFrame<'_>], input: InputStart, out: i64) -> bool {
    let formats = [RangeFormats::default(), list(frames)];
    reads_change_after_writing(&formats, None, read_to(input, out))
}

/// Whether the audio up to 100 s holds a change that refuses a job. `parts` are rows of steps with
/// a gap between them.
fn lasting(parts: &[&[(i64, u32)]]) -> bool {
    let mut frames: Vec<FormatFrame<'static>> = Vec::new();
    for part in parts {
        let at = frames.last().map_or(ms(0), |last| last.start);
        let at = at.num() * 1_000 / at.den();
        frames.extend(steps(at + 2_000, part));
    }
    refuses(&frames, AT_THE_START, 100_000)
}

#[test]
fn only_a_rate_that_lasts_3_s_on_both_sides_is_a_lasting_change() {
    let good = &[(100, 100); 50][..];
    let slow = |count: usize| vec![(100, 50); count];
    // The time of the steps counts once for each step, also when several blocks hold it.
    assert!(lasting(&[good, &slow(30)]));
    assert!(!lasting(&[good, &slow(29)]));
    assert!(lasting(&[&slow(30), good]));
    assert!(!lasting(&[&slow(29), good]));
    // One microsecond less than 3 s.
    let mut frames = steps(0, good);
    frames.extend(steps(7_000, &slow(30)));
    let changes = |frames: &[FormatFrame<'static>]| refuses(frames, AT_THE_START, 100_000);
    assert!(changes(&frames));
    assert!(!changes(&one_microsecond_shorter(&frames)));
    // The short part in the middle leaves two stretches that follow each other.
    assert!(!lasting(&[good, &slow(20), good]));
    assert!(!lasting(&[&slow(40), &good[..20], &slow(40)]));
    assert!(lasting(&[good, &[(100, 80); 20], &slow(40)]));
    // A gap inside a stretch does not count for its time, and both sides of the gap do.
    assert!(lasting(&[good, &slow(15), &slow(15)]));
    assert!(!lasting(&[good, &slow(15), &slow(14)]));
    // The 3 % are those of the earlier block, also here: 1.113 is more than 3 % above 1.080, and
    // 1.080 is less than 3 % below 1.113.
    let (low, high) = (&[(1_080, 1_000); 5][..], &[(1_113, 1_000); 5][..]);
    assert!(lasting(&[low, high]));
    assert!(!lasting(&[high, low]));
    assert!(lasting(&[low, &good[..20], high]));
    assert!(!lasting(&[high, &good[..20], low]));
    assert!(!lasting(&[good, good]));
    assert!(!lasting(&[]));
}

/// Audio of 100 ms frames from `start` to `end` milliseconds.
fn old_audio(start: i64, end: i64) -> Vec<FormatFrame<'static>> {
    let starts = (start..end).step_by(100);
    starts.map(|at| frame(at, 100)).collect()
}

/// 10 s of audio from `start` milliseconds on that has another rate, or with `in_mono` another
/// layout.
fn new_audio(start: i64, in_mono: bool) -> Vec<FormatFrame<'static>> {
    let starts = (0..100).map(|index| start + index * 100);
    let new = |at| {
        if in_mono {
            mono(frame(at, 100))
        } else {
            frame(at, 50)
        }
    };
    starts.map(new).collect()
}

#[test]
fn a_change_counts_when_ffmpeg_wrote_audio_before_it() {
    // The old audio ends at 10 s, and its last frame starts at 9.9 s.
    let with = |start, in_mono| [old_audio(0, 10_000), new_audio(start, in_mono)].concat();
    let gap = |in_mono| with(40_000, in_mono);
    for in_mono in [true, false] {
        let frames = gap(in_mono);
        let refuses = |input| refuses(&frames, input, 45_000);
        for (in_point, expected) in [
            (5_000, true),
            // In the last old frame, and just behind its end.
            (9_900, true),
            (9_999, true),
            (10_000, false),
            (10_001, false),
            (25_000, false),
            // At the first new frame.
            (40_000, false),
            (41_000, false),
        ] {
            assert_eq!(refuses(first(in_point)), expected, "{in_mono} {in_point}");
        }
        // Another input wrote audio before, so the change alone counts here.
        for (start, expected) in [
            (5_000, true),
            (10_000, true),
            (25_000, true),
            (39_999, true),
            (40_000, false),
            (41_000, false),
        ] {
            assert_eq!(refuses(other(start)), expected, "{in_mono} {start}");
        }
        assert!(refuses(AT_THE_START));
    }
    // The new audio starts 50 ms in front of the end of the old one. A piece from the first new
    // frame on gets the end of the old audio first.
    let overlap = with(9_950, true);
    for (point, expected) in [
        (9_900, true),
        (9_949, true),
        (9_950, true),
        (9_999, true),
        (10_000, false),
    ] {
        for input in [first(point), other(point)] {
            assert_eq!(refuses(&overlap, input, 15_000), expected, "{input:?}");
        }
    }
    // The old audio ends half a sample behind 10 s, which rounds to the next sample.
    let mut half = with(40_000, true);
    half[99].start = half[99]
        .start
        .add(Rational::new(1, 2_000).unwrap())
        .unwrap();
    assert!(refuses(&half, first(10_000), 45_000));
    assert!(!refuses(&half, first(10_001), 45_000));
    // Without a gap and an overlap.
    for (point, expected) in [(9_999, true), (10_000, false)] {
        for input in [first(point), other(point)] {
            let found = refuses(&with(10_000, true), input, 15_000);
            assert_eq!(found, expected, "{input:?}");
        }
    }
}

#[test]
fn a_change_counts_when_no_frame_in_front_of_it_ends_the_read() {
    let with = |start, in_mono| [old_audio(0, 10_000), new_audio(start, in_mono)].concat();
    let check = |frames: &[FormatFrame<'_>], outs: &[(i64, bool)]| {
        for &(out, expected) in outs {
            for input in [first(5_000), other(5_000), AT_THE_START] {
                assert_eq!(refuses(frames, input, out), expected, "{input:?} {out}");
            }
        }
    };
    for in_mono in [true, false] {
        // FFmpeg reads up to the first frame that starts at or behind the Out point. The last old
        // frame starts at 9.9 s, and FFmpeg can put it 17 ms earlier.
        let gap = with(40_000, in_mono);
        let around = [(9_883, false), (9_884, true), (9_900, true)];
        check(&gap, &around);
        check(&gap, &[(20_000, true), (40_000, true), (45_000, true)]);
        // The time jumps back by 5 s. The new audio is behind the frame that ends the read.
        let jump = with(5_000, in_mono);
        check(&jump, &around);
        check(&jump, &[(7_000, false)]);
    }
    // The new audio starts 0.25 s in front of the end of the old one, so its first frames have an
    // earlier time than the last old one.
    let overlap = with(9_750, true);
    check(&overlap, &[(9_760, false), (9_883, false), (9_884, true)]);
    // The time jumps back to the start of the file, and the rate changes 4 s behind the jump,
    // inside a row. The last frame in front of the jump goes from 6.9 s to 7 s.
    let back = [
        old_audio(0, 7_000),
        old_audio(0, 4_000),
        new_audio(4_000, false),
    ];
    let back = back.concat();
    check(&back, &[(6_000, false), (6_883, false)]);
    check(&back, &[(6_884, true), (9_000, true)]);
    assert!(!refuses(&back, first(1_000), 4_000));
    // FFmpeg writes the end of that frame before it reads the change.
    assert!(refuses(&back, first(6_999), 9_000));
    assert!(!refuses(&back, first(7_000), 9_000));
}

#[test]
fn a_later_input_starts_at_a_sample() {
    // The old audio ends at `end` ms and the new audio starts at `start` ms, both plus a part of a
    // sample. The input starts at the sample 10000.
    let counts = |end: i64, start: i64, part: (i64, i64)| {
        let part = Rational::new(part.0, part.1).unwrap();
        let mut frames = [old_audio(0, 10_000), new_audio(start, true)].concat();
        frames[99].start = ms(end - 100).add(part).unwrap();
        frames[100].start = ms(start).add(part).unwrap();
        refuses(&frames, other(10_000), 15_000)
    };
    // A half of a sample is the next sample.
    for (part, expected) in [((0, 1), false), ((4, 10_000), false), ((5, 10_000), true)] {
        // Both, only the new audio, and only the end of the old audio.
        for (end, start) in [(10_000, 10_000), (9_990, 10_000), (10_000, 9_990)] {
            assert_eq!(counts(end, start, part), expected, "{end} {start} {part:?}");
        }
    }
    assert!(counts(9_990, 10_001, (0, 1)));
}

#[test]
fn ffmpeg_can_place_a_frame_in_front_of_a_change_earlier_and_later() {
    // The last old frame goes from 9.9 s to 10 s. Its start can also be 17 samples earlier.
    let with = |start| {
        [list(
            &[old_audio(0, 10_000), new_audio(start, true)].concat(),
        )]
    };
    let counts = |formats: &[RangeFormats], start, out| {
        let read = InputRead {
            tolerance: ms(5),
            ..read_to(start, out)
        };
        reads_change_after_writing(formats, None, read)
    };
    let gap = with(40_000);
    for (in_point, expected) in [(10_000, true), (10_004, true), (10_005, false)] {
        assert_eq!(
            counts(&gap, first(in_point), 45_000),
            expected,
            "{in_point}"
        );
    }
    for start in [first(5_000), other(5_000), AT_THE_START] {
        for (out, expected) in [(9_878, false), (9_879, true), (9_900, true)] {
            assert_eq!(counts(&gap, start, out), expected, "{start:?} {out}");
        }
    }
    // The start of a later input has no tolerance, for the end of the old audio and for the change.
    for formats in [with(10_000), with(9_990)] {
        for (start, expected) in [(9_999, true), (10_000, false), (10_004, false)] {
            assert_eq!(counts(&formats, other(start), 15_000), expected, "{start}");
        }
    }
}

#[test]
fn a_time_that_is_too_large_to_compare_counts() {
    let formats = [list(
        &[old_audio(0, 5_000), new_audio(5_000, true)].concat(),
    )];
    for start in [first(1_000), other(1_000)] {
        let counts = |tolerance| {
            let read = InputRead {
                tolerance,
                ..read_to(start, 4_000)
            };
            reads_change_after_writing(&formats, None, read)
        };
        assert!(!counts(ms(0)), "{start:?}");
        assert!(counts(Rational::new(1, i64::MAX).unwrap()), "{start:?}");
    }
}

#[test]
fn a_change_at_a_calculated_time_counts_in_its_whole_step() {
    // The step goes from 1 s to 1.4 s, and its third frame is in mono. FFmpeg can put the start of
    // each frame 17 ms earlier.
    let step = [
        frame(1_000, 100),
        calculated(frame(1_100, 100)),
        calculated(mono(frame(1_200, 100))),
        calculated(mono(frame(1_300, 100))),
        mono(frame(1_400, 100)),
    ];
    let check = |in_front: &[FormatFrame<'static>], points: &[i64], outs: (i64, i64)| {
        let frames = [in_front, &step].concat();
        let &[last, behind] = points else {
            unreachable!()
        };
        for input in [first, other] {
            assert!(refuses(&frames, input(last), 5_000), "{last}");
            assert!(!refuses(&frames, input(behind), 5_000), "{behind}");
            assert!(!refuses(&frames, input(500), outs.0), "{outs:?}");
            assert!(refuses(&frames, input(500), outs.1), "{outs:?}");
        }
    };
    let steady = [frame(800, 100), frame(900, 100)];
    check(&steady, &[1_399, 1_400], (983, 984));
    check(&[], &[1_399, 1_400], (983, 984));
    // A frame in front of the step starts later than the step, or ends later.
    check(&[frame(1_050, 100)], &[1_399, 1_400], (1_033, 1_034));
    check(&[frame(900, 700)], &[1_599, 1_600], (983, 984));
    // The calculated times go on up to 1.6 s, behind the end of the step. FFmpeg reads them too.
    let ahead = [
        frame(1_000, 100),
        calculated(frame(1_100, 500)),
        calculated(mono(frame(1_600, 100))),
        mono(frame(1_400, 100)),
    ];
    assert!(refuses(&ahead, first(1_599), 5_000));
    assert!(!refuses(&ahead, first(1_600), 5_000));
    // The last frames of the range have a place of 0.7 s.
    let end = [&steady, &step[..3]].concat();
    assert!(refuses(&end, first(1_699), 5_000));
    assert!(!refuses(&end, first(1_700), 5_000));
}

#[test]
fn a_change_in_front_of_the_first_timestamp_counts_at_the_place_that_it_gets() {
    let with = |unplaced: &[FormatFrame<'static>], next: FormatFrame<'_>| {
        let mut fold = fold_at(1000);
        for frame in unplaced {
            fold.add(&absent(*frame)).unwrap();
        }
        fold.move_by(ms(5_000)).unwrap();
        fold.add(&next).unwrap();
        [fold.finish().unwrap()]
    };
    let among = [frame(0, 100), mono(frame(100, 100))];
    let among = with(&among, mono(frame(5_200, 100)));
    let behind = with(&[frame(0, 50), frame(50, 50)], mono(frame(5_100, 100)));
    // The place of the change, and the earliest start of the frame in front of it, at 5 s or at
    // 5.05 s.
    for (formats, change, in_front) in [(among, 5_100, 4_983), (behind, 5_100, 5_033)] {
        let refuses = |input, out| reads_change_after_writing(&formats, None, read_to(input, out));
        for input in [first, other] {
            assert!(refuses(input(change - 1), 9_000));
            assert!(!refuses(input(change), 9_000));
        }
        assert!(!refuses(AT_THE_START, in_front));
        assert!(refuses(AT_THE_START, in_front + 1));
    }
}

#[test]
fn a_change_of_the_rate_inside_a_row_counts_in_a_block_on_each_side() {
    // From the last block of the first rate at 4 s to the first block of the second one, which
    // ends at 6 s. The block between them holds both rates.
    let inside = steps(0, &[&[(100, 100); 50][..], &[(100, 50); 50]].concat());
    for (point, expected) in [(5_999, true), (6_000, false)] {
        for input in [first(point), other(point)] {
            assert_eq!(refuses(&inside, input, 9_000), expected, "{input:?}");
        }
    }
    for (out, expected) in [(4_000, false), (4_001, true)] {
        assert_eq!(refuses(&inside, first(1_000), out), expected, "{out}");
    }
    // The second rate starts with a row that is too short for a block of 1 s. The change is at the
    // first frame of that row, although the stretch gets its 3 s behind the next gap.
    let short_row = [
        old_audio(0, 5_000),
        steps(20_000, &[(50, 25); 10]),
        steps(40_000, &[(100, 50); 40]),
    ];
    let short_row = short_row.concat();
    for (input, out, expected) in [
        (first(4_999), 45_000, true),
        (first(5_000), 45_000, false),
        (other(19_999), 45_000, true),
        (other(20_000), 45_000, false),
        (first(1_000), 4_883, false),
        (first(1_000), 4_884, true),
    ] {
        let found = refuses(&short_row, input, out);
        assert_eq!(found, expected, "{input:?} {out}");
    }
    // The second rate is 1.3 s long at the end of a row. Its first block is the last block of that
    // row, from 25.4 s to 26.4 s, and not the first one.
    let end_of_row = [&[(100, 100); 51][..], &[(100, 50); 13]].concat();
    let end_of_row = [
        old_audio(0, 1_000),
        steps(20_000, &end_of_row),
        steps(50_000, &[(100, 50); 40]),
    ];
    let end_of_row = end_of_row.concat();
    assert!(refuses(&end_of_row, first(26_399), 60_000));
    assert!(!refuses(&end_of_row, first(26_400), 60_000));
    // A short part with a third rate starts the row, and the second rate follows in it. The change
    // can be anywhere from the first frame of the row on.
    let third = [
        old_audio(0, 5_000),
        steps(20_000, &[&[(100, 80); 20][..], &[(100, 50); 50]].concat()),
    ];
    let third = third.concat();
    assert!(refuses(&third, first(5_000), 30_000));
    assert!(refuses(&third, first(21_999), 30_000));
    assert!(!refuses(&third, first(1_000), 4_883));
    assert!(refuses(&third, first(1_000), 4_884));
}

/// 2 s of audio from `start` milliseconds on, in a third rate. Its last frame starts there and has
/// no known end, so it lasts 0.7 s.
fn third_audio(start: i64) -> Vec<FormatFrame<'static>> {
    steps(start, &[(100, 80); 20])
}

#[test]
fn a_change_goes_from_the_first_other_audio_behind_a_stretch_to_the_next_one_that_lasts() {
    let few = |start| old_audio(start, start + 300);
    let one = |start| vec![frame(start, 100)];
    let new = || new_audio(40_000, false);
    // The two stretches that last are 5 s in the first rate and 10 s in the second one. Or the
    // range starts with audio that can have the first rate, and only the second one lasts.
    let old = old_audio(0, 5_000);
    let fits = old_audio(0, 2_000);
    let third = third_audio;
    // The rate changes from 5 s on. The last block in front of that starts at 4 s.
    let tail = steps(0, &[&[(100, 100); 50][..], &[(100, 80); 20]].concat());
    // A few frames, whose first one has no time of its own.
    let absent_first = vec![absent(frame(0, 100)), frame(100, 100), frame(200, 100)];
    // The start of the last frame in front of the earliest point, which FFmpeg can put 17 ms
    // earlier, and the end of the last one in front of the latest point.
    for (name, parts, start, end) in [
        ("nothing else", vec![old.clone()], 4_883, 5_000),
        (
            "a few frames",
            vec![old.clone(), few(20_000)],
            4_883,
            20_300,
        ),
        ("one frame", vec![old.clone(), one(20_000)], 4_883, 20_100),
        (
            "two short parts",
            vec![old.clone(), few(20_000), few(30_000)],
            4_883,
            30_300,
        ),
        (
            "two single frames",
            vec![old.clone(), one(20_000), one(30_000)],
            4_883,
            30_100,
        ),
        ("a stretch", vec![old.clone(), third(20_000)], 4_883, 22_700),
        (
            "a few frames and a stretch",
            vec![old.clone(), few(10_000), third(20_000)],
            4_883,
            22_700,
        ),
        (
            "a stretch and a few frames",
            vec![old.clone(), third(20_000), few(30_000)],
            4_883,
            30_900,
        ),
        // The last block of the first stretch can hold both rates.
        (
            "a stretch in the same row",
            vec![tail.clone()],
            4_000,
            7_700,
        ),
        (
            "a stretch in the same row and a few frames",
            vec![tail, few(20_000)],
            4_000,
            20_900,
        ),
        // A later block of the first rate belongs to the first stretch.
        (
            "a few frames inside the stretch",
            vec![old.clone(), few(10_000), old_audio(20_000, 25_000)],
            24_883,
            25_000,
        ),
        (
            "a few frames inside the stretch and behind it",
            vec![old, few(10_000), old_audio(20_000, 25_000), few(30_000)],
            24_883,
            30_300,
        ),
        // The first stretch that lasts is the second rate.
        ("short", vec![fits.clone()], 1_883, 2_000),
        (
            "short, a few frames",
            vec![fits.clone(), few(20_000)],
            1_883,
            20_300,
        ),
        (
            "short, one frame",
            vec![fits.clone(), one(20_000)],
            1_883,
            20_100,
        ),
        ("short, a stretch", vec![fits, third(20_000)], 1_883, 22_700),
        ("unknown", vec![few(0)], 183, 300),
        ("unknown, its first time", vec![absent_first], 183, 300),
        (
            "unknown, a few frames",
            vec![few(0), few(20_000)],
            183,
            20_300,
        ),
        ("unknown, one frame", vec![one(0), one(20_000)], -17, 20_100),
        (
            "unknown, a stretch",
            vec![few(0), third(20_000)],
            183,
            22_700,
        ),
        (
            "unknown, a stretch and a few frames",
            vec![few(0), third(20_000), few(30_000)],
            183,
            30_900,
        ),
        // The stretch in front of the unknown part does not fit the rate of the probe, and that
        // part can fit it. FFmpeg puts the last frame of this stretch 21.25 ms earlier.
        (
            "a stretch, a few frames",
            vec![third(0), few(20_000)],
            1_979,
            20_900,
        ),
    ] {
        let frames = [parts.concat(), new()].concat();
        for (input, out, expected) in [
            (AT_THE_START, start, false),
            (AT_THE_START, start + 1, true),
            (first(0), start + 1, true),
            (first(end - 1), 45_000, true),
            (first(end), 45_000, false),
            // The last audio can end at 0.7 s behind its start, and the second rate is far behind.
            (other(39_999), 45_000, true),
            (other(40_000), 45_000, false),
        ] {
            let found = refuses(&frames, input, out);
            assert_eq!(found, expected, "{name}: {input:?} {out}");
        }
    }
}

#[test]
fn a_piece_runs_only_in_front_of_other_audio_between_two_stretches_or_behind_it() {
    let parts = |short: Vec<FormatFrame<'static>>, new: Vec<FormatFrame<'static>>| {
        [old_audio(0, 5_000), short, new].concat()
    };
    // The rate can change at 20 s, where 0.3 s of other audio starts, or at 40 s.
    let rate = parts(old_audio(20_000, 20_300), new_audio(40_000, false));
    for (in_point, out, expected) in [
        // From the first stretch to its last frame, which ends the read, and to each later point.
        (1_000, 4_883, false),
        (1_000, 4_884, true),
        (1_000, 10_000, true),
        (1_000, 20_100, true),
        (1_000, 30_000, true),
        (1_000, 40_000, true),
        (1_000, 45_000, true),
        // From the first gap, from the other audio, from its end and from the second gap.
        (10_000, 45_000, true),
        (20_100, 30_000, true),
        (20_299, 45_000, true),
        (20_300, 45_000, false),
        (30_000, 45_000, false),
        (40_000, 45_000, false),
    ] {
        let found = refuses(&rate, first(in_point), out);
        assert_eq!(found, expected, "{in_point} {out}");
    }
    // In MP2, FFmpeg reads each change one frame later. So the first frame of the other audio can
    // end the read, and the first frame behind the second gap can be the first one that it writes.
    // That one has 50 samples.
    let formats = [list(&rate)];
    for (in_point, out, expected) in [
        (1_000, 10_000, false),
        (1_000, 19_983, false),
        (1_000, 19_984, true),
        (1_000, 30_000, true),
        (20_300, 45_000, true),
        (40_049, 45_000, true),
        (40_050, 45_000, false),
    ] {
        let read = read_to(first(in_point), out);
        let found = reads_change_after_writing(&formats, Some("mp2"), read);
        assert_eq!(found, expected, "mp2 {in_point} {out}");
    }
    // One frame lies between the gap and another layout, so no gap is behind it.
    let new = new_audio(20_100, false).into_iter().map(mono).collect();
    let beside = parts(vec![frame(20_000, 100)], new);
    assert!(!refuses(&beside, first(1_000), 4_883));
    assert!(refuses(&beside, first(1_000), 10_000));
    assert!(refuses(&beside, first(20_099), 25_000));
    assert!(!refuses(&beside, first(20_100), 25_000));
    // The row at 20 s has a block in the first rate. Then its time goes back by 0.4 s three times,
    // so the steps behind the block make no other block. The change is behind the row.
    let back = steps(20_000, &[&[(100, 100); 10][..], &[(-400, 100); 3]].concat());
    let back = parts(back, new_audio(40_000, false));
    assert!(!refuses(&back, first(1_000), 10_000));
    assert!(refuses(&back, first(1_000), 30_000));
    // Without a change of the rate behind it, the other audio refuses nothing.
    let same = parts(old_audio(20_000, 20_300), old_audio(40_000, 45_000));
    assert!(!refuses(&same, AT_THE_START, 45_000));
}

/// `count` frames of 100 samples from `start` on, and a new one each `length` milliseconds.
///
/// With 200 ms, the audio has 500 Hz. FFmpeg can put the start of a frame 34 ms earlier, and its
/// end 30 ms earlier. With 50 ms, the audio has 2000 Hz, and this is 17 ms and 15 ms.
fn at_rate(start: i64, length: i64, count: i64) -> Vec<FormatFrame<'static>> {
    let starts = (0..count).map(|index| start + index * length);
    starts.map(|at| frame(at, 100)).collect()
}

/// Check where the audio in front of the change in `parts` has its latest start and its latest end.
fn check_edges(
    name: &str,
    parts: &[Vec<FormatFrame<'static>>],
    codec: Option<&str>,
    (start, end): (i64, i64),
) {
    let formats = [list(&parts.concat())];
    for (input, out, expected) in [
        (AT_THE_START, start, false),
        (AT_THE_START, start + 1, true),
        (first(end - 1), 45_000, true),
        (first(end), 45_000, false),
    ] {
        let found = reads_change_after_writing(&formats, codec, read_to(input, out));
        assert_eq!(found, expected, "{name}: {input:?} {out}");
    }
}

/// One frame of another layout.
fn change(at: i64) -> Vec<FormatFrame<'static>> {
    vec![mono(frame(at, 100))]
}

#[test]
fn ffmpeg_puts_audio_in_another_rate_than_the_probe_earlier() {
    // 10 s of audio, whose last frame starts at 9.8 s or at 9.95 s.
    let slow = at_rate(0, 200, 50);
    let fast = at_rate(0, 50, 200);
    for (name, old, edges, inside) in [
        ("slow", slow, (9_766, 9_970), 9_820),
        ("fast", fast, (9_933, 9_985), 9_960),
    ] {
        // Behind a gap, at the end of the old audio, and in front of this end.
        for at in [40_000, 10_000, inside] {
            check_edges(name, &[old.clone(), change(at)], None, edges);
        }
        // Only the rate changes.
        check_edges(name, &[old, old_audio(40_000, 45_000)], None, edges);
    }
    // The first block has 206 ms for 100 samples, and the whole stretch has 200.6 ms.
    let uneven = steps(0, &[&[(206, 100); 5][..], &[(200, 100); 45]].concat());
    check_edges("uneven", &[uneven, change(40_000)], None, (9_996, 10_201));
}

#[test]
fn ffmpeg_puts_an_8000_hz_frame_2_ms_earlier_at_48000_hz() {
    // The last frame of the old audio starts at 19.904 s and ends at 20.032 s. FFmpeg puts it 2.125
    // ms and 1.875 ms earlier.
    let old = (0..94).map(|index| frame(8_000 + index * 128, 1_024));
    let old: Vec<FormatFrame<'static>> = old.collect();
    // Behind a gap, and 61 ms in front of the end of the old audio.
    for at in [28_000, 19_971] {
        let formats = [list_at(48_000, &[old.clone(), change(at)].concat())];
        for (start, last_out, expected) in [
            (AT_THE_START, 955_290, false),
            (AT_THE_START, 955_291, true),
            // 19.903 s.
            (AT_THE_START, 955_344, true),
            (InputStart::FirstPiece(961_445), 1_440_000, true),
            (InputStart::FirstPiece(961_446), 1_440_000, false),
        ] {
            let read = InputRead {
                start,
                last_out,
                sample_rate: 48_000,
                tolerance: ms(0),
            };
            let found = reads_change_after_writing(&formats, None, read);
            assert_eq!(found, expected, "{at} {start:?} {last_out}");
        }
    }
}

/// Frames of `samples` that start at `starts`, in microseconds.
fn at_times(samples: u32, starts: impl IntoIterator<Item = i64>) -> Vec<FormatFrame<'static>> {
    let frames = starts.into_iter().map(|start| FormatFrame {
        start: Rational::new(start, 1_000_000).unwrap(),
        ..frame(0, samples)
    });
    frames.collect()
}

/// `count` frames with a new one each `step`, and the last one at `last`, in microseconds.
fn up_to(last: i64, samples: u32, step: i64, count: i64) -> Vec<FormatFrame<'static>> {
    at_times(samples, (1 - count..=0).map(|index| last + index * step))
}

/// Frames of 160 samples at 8000 Hz, from 0 s on. One of 25 is lost, so their pace is 7680 Hz.
fn with_lost_frames() -> Vec<FormatFrame<'static>> {
    let kept = (0..200).filter(|index| index % 25 != 12);
    at_times(160, kept.map(|index| index * 20_000))
}

#[test]
fn a_frame_lasts_as_long_as_its_samples_at_the_lowest_rate_that_it_can_have() {
    let even = |step| up_to(30_000_000, 1_024, step, 200);
    // Each second is a recording of its own with 8 frames of 128 ms.
    let seconds = (0..200).map(|index| index / 8 * 1_000_000 + index % 8 * 128_000);
    let seconds = at_times(1_024, seconds);
    // Each second overlaps the one in front of it by 0.124 s.
    let overlap = (0..200).map(|index| index / 8 * 900_000 + index % 8 * 128_000);
    let overlap = at_times(1_024, overlap);
    // A new frame each so many microseconds, so many times.
    let in_a_row = |steps: &[(i64, usize)]| {
        let steps = steps.iter().flat_map(|&(step, count)| vec![step; count]);
        let starts = steps.scan(0, |at, step| {
            *at += step;
            Some(*at)
        });
        at_times(1_024, starts)
    };
    let behind_probed = in_a_row(&[(128_000, 70), (133_050, 150)]);
    let overlap_at_end = in_a_row(&[(133_050, 300), (13_050, 1), (133_050, 5)]);
    // In these two, the last block ends at the last frame. The block in front of it also holds its
    // first 4 steps.
    let one_late = in_a_row(&[(128_000, 192), (160_000, 1)]);
    let higher_at_end = in_a_row(&[(128_000, 101), (64_000, 8)]);
    let short = up_to(30_000_000, 160, 20_833, 400);
    // The last frame of a FLAC file can have a few samples.
    let mut few = up_to(30_000_000, 4_608, 24_000, 200);
    few.last_mut().unwrap().samples = 2;
    // The time from the latest start to the start of the last frame, and from there to the latest
    // end. The resampler holds back 17 and 15 samples of the lower rate.
    for (name, probed, old, expected) in [
        ("8000 Hz", 48_000, even(128_000), (2_125, 126_125)),
        ("8000 Hz, 0.96", 48_000, even(122_880), (2_125, 126_125)),
        ("8000 Hz, 1000/1024", 48_000, seconds, (2_125, 126_125)),
        ("44100 Hz, 0.98", 48_000, even(22_755), (385, 22_879)),
        ("44100 Hz, 0.956", 48_000, even(22_199), (385, 22_879)),
        ("7350 Hz", 48_000, even(139_319), (2_312, 137_279)),
        ("7350 Hz, 0.9637", 48_000, even(134_262), (2_312, 137_279)),
        // The pace is nearer to 8000 Hz, but the audio can have 7350 Hz.
        ("8000 Hz, lost", 48_000, with_lost_frames(), (2_312, 19_728)),
        // No usual rate is a little lower, so the times count.
        ("8000 Hz, 1.001", 48_000, even(128_128), (2_127, 126_252)),
        ("44100 Hz, 1.02", 48_000, even(23_684), (393, 23_338)),
        ("8511 Hz", 48_000, even(120_320), (1_997, 118_558)),
        // This can be the rate of the probe, and then the end does not come earlier. The frame of
        // 160 samples has the end at 8000 Hz, which is behind the one at 7350 Hz.
        ("8000 Hz, 0.955", 8_000, even(122_240), (2_125, 128_000)),
        ("8000 Hz, 1.0417", 8_000, short, (2_312, 20_000)),
        // This cannot be the rate of the probe.
        ("48000 Hz", 8_000, even(21_333), (2_125, 19_458)),
        ("192000 Hz, 2 samples", 182_000, few, (93, -72)),
        // Audio that fits the rate of the probe can have another rate or that one.
        ("8000 Hz, fits", 8_000, even(128_000), (2_125, 128_000)),
        ("7820 Hz, fits", 8_000, even(130_946), (2_173, 129_028)),
        (
            "7350 Hz, 0.955, fits",
            8_000,
            even(133_050),
            (2_312, 137_279),
        ),
        ("8000 Hz, 0.98", 8_000, even(125_440), (2_125, 128_000)),
        ("8000 Hz, overlap", 8_000, overlap, (2_125, 128_000)),
        // The last block has the pace 7696 Hz. The whole stretch has 7790 Hz, and that is too much.
        ("8000 and 7350 Hz", 8_000, behind_probed, (2_312, 137_279)),
        // The whole stretch has the pace 7719 Hz, and the last block has 8553 Hz.
        ("7350 Hz, overlap", 8_000, overlap_at_end, (2_312, 137_279)),
        // The last block has the pace 7758 Hz. Its last 4 steps alone have 7529 Hz.
        ("8000 Hz, one late", 8_000, one_late, (2_191, 130_067)),
        // The last block is a stretch of its own with the pace 12000 Hz, and its last 8 steps have
        // 16000 Hz. The rate is not sure, so the end is the one of a gap.
        ("8000 and 16000 Hz", 48_000, higher_at_end, (1_416, 700_000)),
    ] {
        let last = old.last().unwrap().start;
        let formats = list_at(probed, &[old, change(100_000)].concat());
        let [change] = formats.changes[..] else {
            panic!("{name}: {:?}", formats.changes);
        };
        let at = |time| last.add(Rational::new(time, 1_000_000).unwrap()).unwrap();
        let expected = InFront {
            latest_start: at(-expected.0),
            latest_end: at(expected.1),
        };
        assert_eq!(change.in_front, expected, "{name}");
    }
}

#[test]
fn the_lowest_rate_is_a_usual_one_at_most_5_percent_below_the_pace() {
    let pace = |microseconds, samples| Pace {
        microseconds,
        samples,
    };
    // 1024 samples last 128 ms at 8000 Hz.
    for (time, usual) in [
        (121_599, false),
        (121_600, true),
        (128_000, true),
        (128_001, false),
        (0, false),
        (-128_000, false),
    ] {
        let own = pace(time, 1_024);
        let expected = if usual { pace(1_000_000, 8_000) } else { own };
        assert_eq!(own.lowest_rate(), expected, "{time}");
    }
    // The times go 1 % too fast.
    for rate in [
        7_350, 8_000, 11_025, 12_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000, 64_000,
        88_200, 96_000, 176_400, 192_000,
    ] {
        let usual = pace(1_000_000, rate);
        assert_eq!(pace(990_000, rate).lowest_rate(), usual, "{rate}");
    }
    // No pace has two usual rates within reach.
    for pair in USUAL_RATES.windows(2) {
        assert!(pair[0] * 100 < pair[1] * 95, "{pair:?}");
    }
    // The largest numbers.
    for time in [i64::MIN, i64::MAX] {
        let own = pace(time, u64::MAX);
        assert_eq!(own.lowest_rate(), own);
    }
}

#[test]
fn a_piece_behind_old_audio_runs_only_from_the_latest_end_of_that_audio_on() {
    // The start of the new audio in milliseconds, an In point that must not run, and the first one
    // that runs, in samples. In a measurement, each one but the last gave a wrong output.
    for (name, probed, tolerance, old, new, wrong, runs) in [
        // The times go at 0.96. FFmpeg ends the last frame at 4.963125 s.
        (
            "8000 Hz",
            48_000,
            ms(0),
            up_to(4_837_000, 1_024, 122_880, 31),
            5_165,
            238_080,
            238_230,
        ),
        // The times are right, but whole milliseconds. FFmpeg ends the last frame at 32.9376 s.
        (
            "FLAC at 46200 Hz",
            44_100,
            Rational::new(451, 882_000).unwrap(),
            up_to(32_406_000, 24_576, 531_948, 45),
            32_960,
            1_451_772,
            1_453_703,
        ),
        // The times go at 0.9637. FFmpeg ends the last frame at 29.410883 s.
        (
            "AAC at 7350 Hz",
            48_000,
            ms(0),
            up_to(29_273_604, 1_024, 134_262, 151),
            30_000,
            1_411_200,
            1_411_722,
        ),
        // The times go at 0.956. FFmpeg ends the last frame at 20.530724 s.
        (
            "AAC at 44100 Hz",
            48_000,
            ms(0),
            up_to(20_507_844, 1_024, 22_199, 500),
            20_731,
            985_413,
            985_475,
        ),
        // These three fit the rate of the probe. FFmpeg ends the last frame at 20.518713 s and at
        // 28.169102 s, with times that go at 0.955, and 676 samples behind the In point.
        (
            "AAC at 44100 Hz, fits",
            48_000,
            ms(0),
            up_to(20_495_833, 1_024, 22_178, 500),
            20_719,
            984_875,
            984_898,
        ),
        (
            "another AAC at 44100 Hz, fits",
            48_000,
            ms(0),
            up_to(28_146_222, 1_024, 22_178, 800),
            28_370,
            1_352_044,
            1_352_117,
        ),
        (
            "FLAC at 46200 Hz, fits",
            48_000,
            Rational::new(49, 96_000).unwrap(),
            // The rate of the probe comes first.
            [
                up_to(8_488_404, 24_576, 512_000, 17),
                up_to(23_363_000, 24_576, 531_948, 28),
            ]
            .concat(),
            23_895,
            1_146_240,
            1_148_182,
        ),
        // The last frame starts at 3.98 s, and FFmpeg ends it at 3.998125 s. This In point is
        // behind that end, but the audio can also have 7350 Hz.
        (
            "8000 Hz with lost frames",
            48_000,
            ms(0),
            with_lost_frames(),
            4_200,
            191_920,
            191_987,
        ),
    ] {
        let formats = [list_at(probed, &[old, change(new)].concat())];
        for (in_point, expected) in [(wrong, true), (runs - 1, true), (runs, false)] {
            let read = InputRead {
                start: InputStart::FirstPiece(in_point),
                last_out: 45 * i64::from(probed),
                sample_rate: probed,
                tolerance,
            };
            let found = reads_change_after_writing(&formats, None, read);
            assert_eq!(found, expected, "{name}: {in_point}");
        }
    }
}

#[test]
fn the_start_of_old_audio_comes_earlier_also_when_its_rate_can_be_the_one_of_the_probe() {
    // In the first two, the times go at 1.04 or at 1.0417. So the pace is a little above the rate
    // of the probe, but FFmpeg converts this audio. In a measurement, the output was too long with
    // an Out point 0.3 ms or 2 ms in front of the last old frame, and right 0.5 ms or 2.5 ms in
    // front of it. The third one has right times, which are whole milliseconds, and fits the rate
    // of the probe. FFmpeg starts its last old frame at the sample 279991.
    for (name, probed, tolerance, old, new, wrong, right, runs) in [
        (
            "48000 Hz beside 44100 Hz",
            44_100,
            ms(0),
            up_to(21_535_200, 1_024, 22_187, 500),
            21_780,
            949_689,
            949_680,
            949_685,
        ),
        (
            "8000 Hz beside 7350 Hz",
            7_350,
            ms(0),
            up_to(21_763_600, 1_024, 133_338, 90),
            22_231,
            159_948,
            159_944,
            159_945,
        ),
        (
            "7820 Hz beside 8000 Hz",
            8_000,
            Rational::new(9, 16_000).unwrap(),
            up_to(35_001_000, 576, 73_657, 350),
            35_075,
            280_000,
            279_900,
            279_986,
        ),
    ] {
        let formats = [list_at(probed, &[old, change(new)].concat())];
        for (last_out, expected) in [
            (wrong, true),
            (runs + 1, true),
            (runs, false),
            (right, false),
        ] {
            let read = InputRead {
                start: InputStart::FirstPiece(17 * i64::from(probed)),
                last_out,
                sample_rate: probed,
                tolerance,
            };
            let found = reads_change_after_writing(&formats, None, read);
            assert_eq!(found, expected, "{name}: {last_out}");
        }
    }
}

#[test]
fn the_latest_of_three_ends_counts_when_the_rate_is_not_sure() {
    let lasting = |length| at_rate(0, length, 10_000 / length);
    // The last frame ends latest at the rate of the probe, at the rate of the stretch, or with its
    // place: 0.7 s in a gap, or the time up to the change.
    for (name, parts, edges) in [
        // Less than 3 s of the other rate. The last frame starts at 2.85 s or at 2.6 s.
        (
            "short, probe",
            [vec![], at_rate(0, 50, 58), change(2_900)],
            (2_833, 2_950),
        ),
        (
            "short, stretch",
            [vec![], at_rate(0, 200, 14), change(2_620)],
            (2_566, 2_770),
        ),
        (
            "short, place",
            [vec![], at_rate(0, 200, 14), change(2_800)],
            (2_566, 2_800),
        ),
        (
            "short, gap",
            [vec![], at_rate(0, 200, 14), change(40_000)],
            (2_566, 3_300),
        ),
        // A row without a block behind a stretch that lasts. The last frame starts at 20.1 s or at
        // 20.4 s.
        (
            "no block, probe",
            [lasting(50), at_rate(20_000, 50, 3), change(20_150)],
            (20_083, 20_200),
        ),
        (
            "no block, stretch",
            [lasting(200), at_rate(20_000, 200, 3), change(20_420)],
            (20_366, 20_570),
        ),
        (
            "no block, place",
            [lasting(200), at_rate(20_000, 200, 3), change(20_600)],
            (20_366, 20_600),
        ),
        (
            "no block, gap",
            [lasting(200), at_rate(20_000, 200, 3), change(40_000)],
            (20_366, 21_100),
        ),
        // The row has the rate of the probe. That shows only in the block at its end.
        (
            "no block, fits",
            [lasting(50), at_rate(20_000, 100, 5), change(20_500)],
            (20_383, 20_500),
        ),
        // The rate is sure from 3 s of the stretch on. The last frame then ends at 3.035 s, but the
        // rate is not sure for the frame in front of it, which can end at 3.05 s.
        (
            "2.95 s",
            [vec![], at_rate(0, 50, 60), change(40_000)],
            (2_933, 3_650),
        ),
        (
            "3 s",
            [vec![], at_rate(0, 50, 61), change(40_000)],
            (2_983, 3_050),
        ),
        // It is sure from the first block of the row on, which has 1 s.
        (
            "0.95 s of a row",
            [lasting(50), at_rate(20_000, 50, 20), change(40_000)],
            (20_933, 21_650),
        ),
        (
            "1 s of a row",
            [lasting(50), at_rate(20_000, 50, 21), change(40_000)],
            (20_983, 21_050),
        ),
        // The block at the end of a short row is the first one that shows the rate. So it is not
        // known for the start of the last frame, at 0.8 s, which gets the rate of the probe.
        (
            "a short row",
            [vec![], at_rate(0, 200, 5), change(820)],
            (783, 970),
        ),
        // It is known for one frame behind the gap.
        (
            "behind a short row",
            [at_rate(0, 200, 5), vec![frame(20_000, 100)], change(20_020)],
            (19_966, 20_170),
        ),
    ] {
        check_edges(name, &parts, None, edges);
    }
}

#[test]
fn the_calculated_times_of_a_packet_count_in_another_rate() {
    // Packets with four frames of 100 samples. Only the first one has a time of its own, and FFmpeg
    // calculates the others with the rate of the probe.
    let packet = |start: i64| {
        let behind = |time| calculated(frame(start + time, 100));
        vec![frame(start, 100), behind(100), behind(200), behind(300)]
    };
    let packets = |length: i64, count: i64| -> Vec<FormatFrame<'static>> {
        let starts = (0..count).map(|index| index * length);
        starts.flat_map(packet).collect()
    };
    // The last frame gets the time 9.9 s or 10.1 s. It counts from there on, and not up to the end
    // of the packet.
    for (name, old, end_of_packet, edges) in [
        ("slow", packets(800, 13), 10_400, (9_866, 10_070)),
        ("fast", packets(200, 50), 10_000, (10_083, 10_135)),
    ] {
        for at in [end_of_packet, 40_000] {
            check_edges(name, &[old.clone(), change(at)], None, edges);
        }
    }
    // The layout changes inside of the last packet, which goes from 9.6 s to 10.4 s. FFmpeg can
    // read the change directly behind the first frame of this packet, or at its end.
    let mut inside = packets(800, 13);
    for frame in inside.iter_mut().skip(50) {
        *frame = mono(*frame);
    }
    let edges = (9_566, 10_400);
    check_edges("inside", &[inside, change(10_400)], None, edges);
}

#[test]
fn mpeg_audio_has_a_change_of_the_rate_one_frame_later() {
    // The first packet behind the gap has two frames. The first one goes from 40 s to 40.03 s at
    // the rate of the probe.
    let behind = |start: i64, mut new: Vec<FormatFrame<'static>>| {
        let samples = new[0].samples;
        new[0].samples = 30;
        let second = FormatFrame {
            samples: samples - 30,
            ..new[0]
        };
        new.insert(1, calculated(second));
        [old_audio(0, start), new].concat()
    };
    let rate = behind(10_000, new_audio(40_000, false));
    // The range has only a short part in front of the change.
    let near = behind(300, new_audio(40_000, false));
    // Only the layout changes there.
    let in_mono = behind(10_000, new_audio(40_000, true));
    for (frames, late) in [(&rate, true), (&near, true), (&in_mono, false)] {
        let formats = [list(frames)];
        for (codec, late) in [
            (Some("mp1"), late),
            (Some("mp2"), late),
            (Some("mp3"), late),
            (Some("aac"), false),
            (None, false),
        ] {
            let refuses =
                |input, out| reads_change_after_writing(&formats, codec, read_to(input, out));
            for in_point in [10_000, 40_000, 40_029] {
                assert_eq!(
                    refuses(first(in_point), 45_000),
                    late,
                    "{codec:?} {in_point}"
                );
            }
            assert!(!refuses(first(40_030), 45_000), "{codec:?}");
            // The first new frame can end the read, and then FFmpeg reads no change.
            for (out, expected) in [
                (20_000, !late),
                (39_983, !late),
                (39_984, true),
                (40_000, true),
            ] {
                let found = refuses(AT_THE_START, out);
                assert_eq!(found, expected, "{codec:?} {out}");
            }
            // The input starts at the first new frame.
            assert_eq!(refuses(other(40_000), 45_000), late, "{codec:?}");
            assert!(refuses(other(39_999), 45_000), "{codec:?}");
        }
    }
    // The first new frame has the old rate, so it lasts 200 ms or 50 ms. The new audio has the rate
    // of the probe.
    let new = old_audio(40_000, 45_000);
    for (name, old, edges) in [
        ("slow", at_rate(0, 200, 50), (39_966, 40_170)),
        ("fast", at_rate(0, 50, 200), (39_983, 40_035)),
    ] {
        check_edges(name, &[old, new.clone()], Some("mp2"), edges);
    }
    // The old rate shows only in the block at the end of a short row. The change can also be at the
    // start of this row.
    let old = [old_audio(0, 5_000), at_rate(20_000, 200, 5)].concat();
    let fast = at_rate(40_000, 50, 100);
    check_edges("short", &[old, fast], Some("mp2"), (19_983, 40_170));
    // The old audio ends behind the first new frame, for example when the time jumps back.
    let jump = [old_audio(0, 10_000), new_audio(5_000, false)].concat();
    let formats = [list(&jump)];
    let refuses = |in_point| {
        let read = read_to(first(in_point), 20_000);
        reads_change_after_writing(&formats, Some("mp2"), read)
    };
    assert!(refuses(9_999));
    assert!(!refuses(10_000));
}

#[test]
fn a_part_between_gaps_or_jumps_without_a_block_has_an_unknown_rate() {
    let unknown = |parts: &[Vec<FormatFrame<'static>>]| has_unknown_rate(&[list(&parts.concat())]);
    let long = |start| old_audio(start, start + 5_000);
    let few = |start| old_audio(start, start + 300);
    // The range starts in the gap, and the read gives the last frame in front of it first.
    assert!(unknown(&[vec![frame(0, 100)], long(30_000)]));
    // A few frames behind the last gap of the range, and between two gaps.
    assert!(unknown(&[long(0), few(30_000)]));
    assert!(unknown(&[long(0), few(30_000), long(60_000)]));
    assert!(!unknown(&[long(0), long(30_000)]));
    // A jump in place of the gap.
    assert!(unknown(&[vec![frame(30_000, 100)], long(0)]));
    assert!(unknown(&[long(30_000), few(0)]));
    // Without a gap and without a jump, no part is unknown.
    assert!(!unknown(&[few(0)]));
    assert!(!unknown(&[vec![frame(0, 100)]]));
    assert!(!unknown(&[]));
    // The row of a part is just long enough for a block, or just not. The last frame starts no
    // step of the row.
    for (lengths, expected) in [
        (&[63, 62, 63, 62][..], false),
        (&[63, 62, 62, 62], true),
        (&[500, 499], true),
        (&[100, 100, 100], true),
    ] {
        let part = |start| {
            let steps_of: Vec<(i64, u32)> = lengths.iter().map(|&length| (length, 60)).collect();
            steps(start, &steps_of)
        };
        for parts in [
            [part(0), long(30_000)],
            [long(0), part(30_000)],
            [long(0), [part(30_000), long(60_000)].concat()],
        ] {
            assert_eq!(unknown(&parts), expected, "{lengths:?}");
        }
    }
    // A change of the layout ends a row, but no part. So the few frames behind it belong to the
    // part of the row in front of them, or of the row behind them.
    let few_mono = |start| few(start).into_iter().map(mono).collect::<Vec<_>>();
    assert!(!unknown(&[long(0), few_mono(5_000), long(30_000)]));
    assert!(!unknown(&[long(0), few_mono(30_000), long(30_300)]));
    assert!(!unknown(&[long(0), long(30_000), few_mono(35_000)]));
    // Both rows of the part are too short.
    assert!(unknown(&[few(0), few_mono(300), long(30_000)]));
    // One of several ranges is enough.
    let (without, with) = (list(&long(0)), list(&[few(0), long(30_000)].concat()));
    assert!(has_unknown_rate(&[without.clone(), with]));
    assert!(!has_unknown_rate(&[without.clone(), without]));
    assert!(!has_unknown_rate(&[]));
}

#[test]
fn audio_with_an_unknown_rate_is_no_change_and_no_other_format() {
    let formats = [list(
        &[vec![frame(0, 100)], old_audio(30_000, 40_000)].concat(),
    )];
    assert!(has_unknown_rate(&formats));
    assert!(!has_change(&formats));
    assert!(!holds_change(&formats, span(0, 40_000)));
    assert!(!holds_other_format(
        &formats,
        &stereo_layout(),
        span(0, 40_000)
    ));
    assert!(!has_misleading_times(&formats));
    assert!(!reads_change_after_writing(
        &formats,
        None,
        read_to(AT_THE_START, 40_000)
    ));
}

#[test]
fn a_first_lasting_rate_that_does_not_fit_is_a_change_behind_audio_that_can_fit() {
    let slow = |start| new_audio(start, false);
    let fits = |start| old_audio(start, start + 2_000);
    let few = |start| old_audio(start, start + 300);
    let any = |parts: &[Vec<FormatFrame<'static>>]| {
        let frames = parts.concat();
        refuses(&frames, AT_THE_START, 200_000)
    };
    // Nothing is in front of it.
    assert!(!any(&[slow(0)]));
    // A short stretch that fits, a part with an unknown rate, and both in the two orders.
    assert!(any(&[fits(0), slow(30_000)]));
    assert!(any(&[few(0), slow(30_000)]));
    assert!(any(&[fits(0), few(30_000), slow(60_000)]));
    assert!(any(&[few(0), fits(30_000), slow(60_000)]));
    // A short stretch that does not fit is no sign alone. The unknown part behind it is one.
    let third = |start| steps(start, &[(100, 80); 20]);
    assert!(!any(&[third(0), slow(30_000)]));
    assert!(any(&[third(0), few(30_000), slow(60_000)]));
    assert!(any(&[fits(0), third(30_000), slow(60_000)]));
    // Of two unknown parts, one is in front of it.
    assert!(any(&[few(0), slow(30_000), few(60_000)]));
    // The unknown part is behind the start of the stretch.
    assert!(!any(&[slow(0), few(30_000)]));
    assert!(!any(&[slow(0), few(30_000), slow(60_000)]));
    let half = |start| steps(start, &[(100, 50); 20]);
    assert!(!any(&[half(0), few(30_000), half(60_000)]));
    // The first long stretch fits. The change behind it counts as before.
    let long = |start| old_audio(start, start + 5_000);
    assert!(!any(&[few(0), long(30_000)]));
    assert!(!any(&[few(0), long(30_000), third(60_000)]));
    assert!(any(&[few(0), long(30_000), slow(60_000)]));

    let check = |parts: &[Vec<FormatFrame<'static>>], points: &[(InputStart, i64, bool)]| {
        let frames = parts.concat();
        for &(input, out, expected) in points {
            assert_eq!(refuses(&frames, input, out), expected, "{input:?} {out}");
        }
    };
    // The stretch starts a row, so the change is at the first frame of that row. The audio in front
    // of it ends at `end`. Its last frame starts 0.1 s earlier, and FFmpeg can put it 17 ms in
    // front of that.
    for (parts, end, start) in [
        (vec![few(0), slow(30_000)], 300, 30_000),
        (vec![fits(0), slow(30_000)], 2_000, 30_000),
    ] {
        check(
            &parts,
            &[
                (first(end - 1), 65_000, true),
                (first(end), 65_000, false),
                (other(start - 1), 65_000, true),
                (other(start), 65_000, false),
                (AT_THE_START, end - 117, false),
                (AT_THE_START, end - 116, true),
            ],
        );
    }
    // The stretch does not start its row. The place goes from the last block that fits, which
    // starts at 31 s, to the first block of the stretch, which ends at 33 s.
    let one_row = steps(30_000, &[&[(100, 100); 20][..], &[(100, 50); 50]].concat());
    check(
        &[few(0), one_row],
        &[
            (first(32_999), 38_000, true),
            (first(33_000), 38_000, false),
            (other(33_000), 38_000, false),
            (AT_THE_START, 31_000, false),
            (AT_THE_START, 31_001, true),
        ],
    );
    // Of two stretches that fit, the last one counts. It goes from 34 s to 36 s.
    let (fit, third) = ([(100, 100); 20], [(100, 80); 20]);
    let one_row = steps(30_000, &[&fit[..], &third, &fit, &[(100, 50); 50]].concat());
    check(
        &[one_row],
        &[(AT_THE_START, 34_000, false), (AT_THE_START, 36_000, true)],
    );
    // No stretch fits in front of it. The place goes from the first audio behind the unknown part,
    // the third rate at 30 s, to the first block of the stretch.
    let one_row = steps(30_000, &[&[(100, 80); 20][..], &[(100, 50); 50]].concat());
    check(
        &[few(0), one_row],
        &[
            (first(32_999), 38_000, true),
            (first(33_000), 38_000, false),
            (AT_THE_START, 183, false),
            (AT_THE_START, 184, true),
        ],
    );
}

#[test]
fn a_marked_part_can_hold_another_layout_than_the_probe_reports() {
    let formats = stereo_then_mono();
    let (in_front, behind) = (span(5_000, 6_000), span(15_000, 16_000));
    for (probed, parts, other) in [
        (stereo_layout(), &[in_front][..], false),
        (stereo_layout(), &[behind], true),
        (stereo_layout(), &[in_front, behind], true),
        (mono_layout(), &[behind], false),
        (mono_layout(), &[in_front], true),
        (layout(None, None), &[in_front, behind], false),
        (stereo_layout(), &[span(30_000, 31_000)], false),
    ] {
        let found = source_layout(&formats, &probed, parts);
        assert_eq!(found.other, other, "{probed:?} {parts:?}");
    }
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
        input_ends: &[],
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
            let at_frames = formats[0].changes.iter().map(|change| change.place);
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
