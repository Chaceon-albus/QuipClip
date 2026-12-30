//! The exact durations, the frame counts, the seeks and the audio ticks.

use super::*;

// -- round_rational_to_i128 ----------------------------------------------------------

#[test]
fn rounds_down_when_the_remainder_is_below_one_half() {
    assert_eq!(
        round_rational_to_i128(Rational::new(7, 3).unwrap()),
        Some(2)
    );
}

#[test]
fn rounds_up_when_the_remainder_is_above_one_half() {
    assert_eq!(
        round_rational_to_i128(Rational::new(8, 3).unwrap()),
        Some(3)
    );
}

#[test]
fn rounds_exact_halves_away_from_zero() {
    assert_eq!(
        round_rational_to_i128(Rational::new(1, 2).unwrap()),
        Some(1)
    );
    assert_eq!(
        round_rational_to_i128(Rational::new(-1, 2).unwrap()),
        Some(-1)
    );
    assert_eq!(
        round_rational_to_i128(Rational::new(5, 2).unwrap()),
        Some(3)
    );
    assert_eq!(
        round_rational_to_i128(Rational::new(-5, 2).unwrap()),
        Some(-3)
    );
}

#[test]
fn rounds_negative_non_half_values_away_from_zero() {
    assert_eq!(
        round_rational_to_i128(Rational::new(-8, 3).unwrap()),
        Some(-3)
    );
    assert_eq!(
        round_rational_to_i128(Rational::new(-7, 3).unwrap()),
        Some(-2)
    );
}

#[test]
fn rounds_an_exact_integer_to_itself() {
    assert_eq!(
        round_rational_to_i128(Rational::new(4, 1).unwrap()),
        Some(4)
    );
    assert_eq!(
        round_rational_to_i128(Rational::new(0, 1).unwrap()),
        Some(0)
    );
}

// -- computation: exact duration -------------------------------------------------------

#[test]
fn total_duration_is_exact_for_a_1001_over_30000_time_base() {
    let mut probe = sample_probe();
    probe.video_time_base = Rational::new(1001, 30_000).unwrap();
    // Each segment spans exactly 30000 ticks, i.e. exactly 1001 seconds at this time
    // base; two of them must sum to exactly 2002 seconds, with no rounding.
    let segments = [boundary(0, 30_000), boundary(30_000, 60_000)];
    let plan = plan_with(&segments, &probe, &sample_preset(), valid_path_facts()).unwrap();
    assert_eq!(plan.total_duration, Rational::new(2002, 1).unwrap());
}

#[test]
fn total_duration_preserves_request_order_across_segments() {
    let segments = [boundary(0, 90), boundary(200, 500), boundary(500, 700)];
    let plan = plan_with(
        &segments,
        &sample_probe(),
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap();
    let boundaries: Vec<(i64, i64)> = plan
        .segments
        .iter()
        .map(|segment| (segment.in_pts.value(), segment.out_pts.value()))
        .collect();
    assert_eq!(boundaries, vec![(0, 90), (200, 500), (500, 700)]);
}

// -- computation: expected_frames rounds per segment, not once at the end -------------

#[test]
fn expected_frames_rounds_each_segment_before_summing() {
    // Each segment is 2.5 seconds long at 1 frame per second: 2.5 rounds to 3 away from
    // zero, so two such segments must total 6. Rounding the 5-second total instead
    // would give exactly 5, so this proves the code truly rounds per segment.
    let mut probe = sample_probe();
    probe.video_time_base = Rational::new(1, 2).unwrap();
    let mut preset = sample_preset();
    preset.frame_rate = FrameRateSetting::Rate(Rational::new(1, 1).unwrap());
    let segments = [boundary(0, 5), boundary(5, 10)];
    let plan = plan_with(&segments, &probe, &preset, valid_path_facts()).unwrap();
    assert_eq!(video(&plan).expected_frames, Some(6));
    assert_eq!(plan.total_duration, Rational::new(5, 1).unwrap());
}

#[test]
fn expected_frames_at_ntsc_rounds_each_segment_before_summing() {
    // Real NTSC: tb 1/30000, rate 30000/1001. Each segment is 501 ticks = 501/30000 s;
    // at this rate that is 501/1001 frames per segment (~0.5005), which rounds up to 1
    // per segment for three segments, summing to 3. Rounding the 1503-tick total
    // instead gives 1503/1001 frames (~1.5025), which rounds to 2 -- a different, and
    // wrong, answer.
    let mut probe = sample_probe();
    probe.video_time_base = Rational::new(1, 30_000).unwrap();
    let mut preset = sample_preset();
    preset.frame_rate = FrameRateSetting::Rate(Rational::new(30_000, 1001).unwrap());
    let segments = [boundary(0, 501), boundary(501, 1002), boundary(1002, 1503)];
    let plan = plan_with(&segments, &probe, &preset, valid_path_facts()).unwrap();
    assert_eq!(video(&plan).expected_frames, Some(3));
}

#[test]
fn a_plan_shorter_than_half_a_frame_has_one_frame_in_its_first_segment() {
    // At 10 frames per second, 3000 ticks at 1/90000 are a third of a frame. A plan of no frame
    // made ffmpeg write a file without a picture (ADR 100).
    let source = video_probe(1920, 1080, None, 0, Some((30, 1)));
    let mut preset = sample_preset();
    preset.frame_rate = FrameRateSetting::Rate(Rational::new(10, 1).unwrap());
    let frames = |pieces: &[SegmentBoundary]| {
        let streams = ExportStreams::VideoOnly;
        let sources = std::slice::from_ref(&source);
        let plan = plan_sources(streams, sources, pieces, &preset).unwrap();
        let frames: Vec<(Option<u64>, bool)> = plan
            .segments
            .iter()
            .map(|one| (one.frames, one.rounds_end_up))
            .collect();
        (frames, plan.expected_frames())
    };
    let short = |start: i64| piece(0, start, start + 3_000);
    assert_eq!(frames(&[short(0)]), (vec![(Some(1), true)], Some(1)));
    assert_eq!(
        frames(&[short(9_000), short(0)]),
        (vec![(Some(1), true), (Some(0), false)], Some(1))
    );
    // A plan that has a frame anyway keeps the count of each segment.
    assert_eq!(
        frames(&[short(0), piece(0, 90_000, 180_000)]),
        (vec![(Some(0), false), (Some(10), false)], Some(10))
    );
}

#[test]
fn a_segment_in_milliseconds_rounds_its_end_up_when_one_tick_less_takes_a_frame() {
    // 60 fps to 30 fps. The clip ends at 2000 ms, and ffmpeg can end its video at 1999 ms.
    let mut source = video_probe(1920, 1080, None, 0, Some((60, 1)));
    let mut preset = sample_preset();
    preset.frame_rate = FrameRateSetting::Rate(Rational::new(30, 1).unwrap());
    let mut ends = |per_second: i64| {
        source.video_time_base = Rational::new(1, per_second).unwrap();
        [1_983, 1_967, 1_950, 1_933, 1_917, 1_900, 1_883].map(|start| {
            let sources = std::slice::from_ref(&source);
            let ticks = per_second / 1_000;
            let pieces = [piece(0, start * ticks, 2_000 * ticks)];
            let plan = plan_sources(ExportStreams::VideoOnly, sources, &pieces, &preset).unwrap();
            (plan.segments[0].frames, plan.segments[0].rounds_end_up)
        })
    };
    let expected = [
        // One frame needs only the first picture.
        (Some(1), true),
        (Some(1), true),
        // 1.5 frames, and 1.47 for ffmpeg.
        (Some(2), true),
        (Some(2), false),
        // 2.49 frames, which rounds down in both.
        (Some(2), false),
        (Some(3), false),
        // 3.51 frames, and 3.48 for ffmpeg.
        (Some(4), true),
    ];
    assert_eq!(ends(1_000), expected);
    // A finer time base holds the length of a picture.
    let rounded = ends(90_000).map(|(_, rounds_end_up)| rounds_end_up);
    assert_eq!(rounded, [true, true, false, false, false, false, false]);
}

#[test]
fn a_rate_with_many_digits_has_a_frame_count_for_each_length() {
    // 9.999 s at this rate is a fraction that a `Rational` cannot hold, and 10 s is not.
    let mut source = video_probe(1920, 1080, None, 0, Some((30, 1)));
    source.video_time_base = Rational::new(1, 1_000).unwrap();
    let rate = Rational::new(2_997_002_997_002_997, 100_000_000_000_000).unwrap();
    let shorter = Rational::new(9_999, 1_000).unwrap();
    assert_eq!(shorter.mul(rate), None);
    assert_eq!(rounded_frames(shorter, rate), Some(300));
    let mut preset = sample_preset();
    preset.frame_rate = FrameRateSetting::Rate(rate);
    for end in [10_000, 9_999] {
        let sources = std::slice::from_ref(&source);
        let pieces = [piece(0, 0, end)];
        let plan = plan_sources(ExportStreams::VideoOnly, sources, &pieces, &preset).unwrap();
        assert_eq!(plan.segments[0].frames, Some(300), "{end}");
        assert!(!plan.segments[0].rounds_end_up, "{end}");
    }
}

#[test]
fn the_video_lead_is_a_quarter_of_a_second_in_the_ticks_of_each_source() {
    let lead = |num, den| video_lead_ticks(Rational::new(num, den).unwrap());
    assert_eq!(lead(1, 1_000), Some(250));
    assert_eq!(lead(1, 12_800), Some(3_200));
    assert_eq!(lead(1, 90_000), Some(22_500));
    // It rounds up, so it never is less than a quarter of a second.
    assert_eq!(lead(1, 30), Some(8));
    assert_eq!(lead(1_001, 30_000), Some(8));
    assert_eq!(lead(1, 1), Some(1));
    assert_eq!(lead(0, 1), None);
    assert_eq!(lead(-1, 1_000), None);

    let mut other = video_probe(1920, 1080, None, 0, Some((30, 1)));
    other.video_time_base = Rational::new(1, 1_000).unwrap();
    let plan = plan_sources(
        ExportStreams::VideoOnly,
        &[video_probe(1920, 1080, None, 0, Some((30, 1))), other],
        &[piece(0, 0, 90_000), piece(1, 0, 1_000)],
        &sample_preset(),
    )
    .unwrap();
    let leads: Vec<i64> = plan
        .sources
        .iter()
        .map(|one| one.video_lead_ticks)
        .collect();
    assert_eq!(leads, vec![22_500, 250]);
}

// -- computation: seek, clamped and unclamped -----------------------------------------

#[test]
fn a_seek_that_would_go_negative_clamps_to_none_and_a_positive_seek_survives() {
    let mut probe = sample_probe();
    probe.video_time_base = Rational::new(1, 1).unwrap();
    probe.format_start_time = Some(Rational::new(10, 1).unwrap());
    // Segment 1: in_pts=3s. 3 - 10 - 5 margin = -12, clamps to zero -> None.
    // Segment 2: in_pts=20s. 20 - 10 - 5 margin = 5 -> Some(5).
    let segments = [boundary(3, 4), boundary(20, 21)];
    let plan = plan_with(&segments, &probe, &sample_preset(), valid_path_facts()).unwrap();
    assert_eq!(plan.segments[0].seek_seconds, None);
    assert_eq!(
        plan.segments[1].seek_seconds,
        Some(Rational::new(5, 1).unwrap())
    );
}

#[test]
fn a_missing_format_start_time_is_treated_as_zero() {
    let mut probe = sample_probe();
    probe.video_time_base = Rational::new(1, 1).unwrap();
    probe.format_start_time = None;
    // in_pts = 20s, no format start time, margin 5 -> 15.
    let plan = plan_with(
        &[boundary(20, 21)],
        &probe,
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap();
    assert_eq!(
        plan.segments[0].seek_seconds,
        Some(Rational::new(15, 1).unwrap())
    );
}

#[test]
fn a_seek_of_exactly_zero_is_none_not_some_zero() {
    // Measurement 7 of ADR 014: a trailing `-ss 0` must never be emitted. This is the
    // exact boundary that decides whether the argument builder omits `-ss` at all.
    let mut probe = sample_probe();
    probe.video_time_base = Rational::new(1, 1).unwrap();
    probe.format_start_time = Some(Rational::new(10, 1).unwrap());
    // in_pts = 15s: 15 - 10 - 5 margin = 0 exactly.
    let plan = plan_with(
        &[boundary(15, 16)],
        &probe,
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap();
    assert_eq!(plan.segments[0].seek_seconds, None);
}

#[test]
fn a_tiny_positive_seek_survives_clamping() {
    let mut probe = sample_probe();
    probe.video_time_base = Rational::new(1, 30_000).unwrap();
    probe.format_start_time = None;
    // in_pts = 150001 ticks: 150001/30000 - 0 - 150000/30000 (margin) = 1/30000, a
    // sub-tick-of-a-second positive value that must survive the clamp as `Some`.
    let plan = plan_with(
        &[boundary(150_001, 150_002)],
        &probe,
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap();
    assert_eq!(
        plan.segments[0].seek_seconds,
        Some(Rational::new(1, 30_000).unwrap())
    );
}

#[test]
fn a_negative_format_start_time_is_subtracted_correctly() {
    // ADR 002 permits a negative reported time, and `probe::metadata::parse_format_start_time`
    // already parses one; this proves the seek arithmetic treats "subtract a negative"
    // as "add" rather than mishandling the sign.
    let mut probe = sample_probe();
    probe.video_time_base = Rational::new(1, 1).unwrap();
    probe.format_start_time = Some(Rational::new(-2, 1).unwrap());
    // in_pts = 10s: 10 - (-2) - 5 margin = 7.
    let plan = plan_with(
        &[boundary(10, 11)],
        &probe,
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap();
    assert_eq!(
        plan.segments[0].seek_seconds,
        Some(Rational::new(7, 1).unwrap())
    );
}

// -- computation: the seek of an input of several pieces -----------------------------------

#[test]
fn input_seek_seconds_uses_the_earliest_segment_by_in_pts_not_array_order() {
    // Concat order deliberately reverses source order here: the first segment in the
    // array starts later in the source than the second. A naive implementation that
    // reused `segments[0].seek_seconds` for an input of both pieces would seek to
    // 5 seconds in, skipping past the second segment's material, which starts at 1
    // second.
    let mut probe = sample_probe();
    probe.video_time_base = Rational::new(1, 90_000).unwrap();
    let segments = [boundary(900_000, 1_800_000), boundary(90_000, 180_000)];
    let plan = plan_with(&segments, &probe, &sample_preset(), valid_path_facts()).unwrap();
    assert_eq!(
        plan.segments[0].seek_seconds,
        Some(Rational::new(5, 1).unwrap())
    );
    assert_eq!(plan.segments[1].seek_seconds, None);
    assert_eq!(plan.input_seek_seconds(&[0, 1]), None);
}

// -- computation: audio ticks ----------------------------------------------------------

#[test]
fn audio_ticks_round_correctly_at_44100_hz() {
    let mut probe = sample_probe();
    probe.video_time_base = Rational::new(1, 30_000).unwrap();
    probe.audio = Some(AudioProbe {
        index: 1,
        codec: Some("aac".to_owned()),
        sample_rate: Some(44_100),
        channels: Some(2),
        start_time: None,
        duration: None,
        tagged_end: None,
        channel_layout: None,
        reported_packets: None,
        holds_no_packets: false,
        time_base: None,
    });
    // 1001 ticks * 1/30000 s = 1001/30000 s; * 44100 = 44144100/30000 = 1471.47,
    // which rounds to 1471.
    let plan = plan_with(
        &[boundary(0, 1001)],
        &probe,
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap();
    assert_eq!(
        plan.audio,
        Some(PlannedAudio {
            output_sample_rate: 48_000,
            output_channels: AudioChannels::Stereo,
            output_layout: Some("stereo".to_owned()),
            channel_count: Some(2),
            absent_layout: "stereo".to_owned(),
            encoder: "aac".to_owned(),
            bitrate: None,
            options: vec![],
            gain_tenths_db: 0,
            // Every segment is expected for its whole length.
            expected_duration: Rational::new(1001, 30_000).unwrap(),
        })
    );
    assert_eq!(
        plan.sources[0].audio,
        Some(SourceAudio {
            stream_index: 1,
            sample_rate: 44_100,
            silence_layout: None,
            front: None,
            drops_calculated_times: false,
        })
    );
    assert_eq!(plan.segments[0].audio_in_tick, Some(0));
    assert_eq!(plan.segments[0].audio_out_tick, Some(1471));
}

#[test]
fn audio_ticks_round_correctly_at_48000_hz() {
    let mut probe = sample_probe();
    probe.video_time_base = Rational::new(1, 30_000).unwrap();
    probe.audio = Some(AudioProbe {
        index: 2,
        codec: Some("aac".to_owned()),
        sample_rate: Some(48_000),
        channels: Some(2),
        start_time: None,
        duration: None,
        tagged_end: None,
        channel_layout: None,
        reported_packets: None,
        holds_no_packets: false,
        time_base: None,
    });
    // 1001 ticks * 1/30000 s = 1001/30000 s; * 48000 = 48048000/30000 = 1601.6,
    // which rounds to 1602.
    let plan = plan_with(
        &[boundary(0, 1001)],
        &probe,
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap();
    assert_eq!(
        plan.audio,
        Some(PlannedAudio {
            output_sample_rate: 48_000,
            output_channels: AudioChannels::Stereo,
            output_layout: Some("stereo".to_owned()),
            channel_count: Some(2),
            absent_layout: "stereo".to_owned(),
            encoder: "aac".to_owned(),
            bitrate: None,
            options: vec![],
            gain_tenths_db: 0,
            // Every segment is expected for its whole length.
            expected_duration: Rational::new(1001, 30_000).unwrap(),
        })
    );
    assert_eq!(
        plan.sources[0].audio,
        Some(SourceAudio {
            stream_index: 2,
            sample_rate: 48_000,
            silence_layout: None,
            front: None,
            drops_calculated_times: false,
        })
    );
    assert_eq!(plan.segments[0].audio_in_tick, Some(0));
    assert_eq!(plan.segments[0].audio_out_tick, Some(1602));
}

#[test]
fn audio_ticks_use_the_absolute_source_pts_origin_not_video_start_pts_or_format_start_time() {
    // ADR 014's own reference fixture: tb 1/12800, video starts at PTS 128000 (10.0s).
    // This is the load-bearing regression test for the audio-tick conversion: at
    // in_pts=128000 the absolute PTS-to-seconds conversion, a
    // `video_start_pts`-relative conversion, and a `format_start_time`-relative
    // conversion all diverge hugely at 48000 Hz (480000 vs 0 vs 1115), so a
    // reimplementation that subtracts either origin before converting to ticks fails
    // this test -- even though it could pass every other audio-tick test here, where
    // `in_pts` starts at (or near) zero and every origin collapses to the same value.
    let mut probe = sample_probe();
    probe.video_time_base = Rational::new(1, 12_800).unwrap();
    probe.video_start_pts = Some(Pts::new(128_000));
    probe.format_start_time = Some(Rational::from_decimal_str("9.97678").unwrap());
    probe.audio = Some(AudioProbe {
        index: 1,
        codec: Some("aac".to_owned()),
        sample_rate: Some(48_000),
        channels: Some(2),
        start_time: None,
        duration: None,
        tagged_end: None,
        channel_layout: None,
        reported_packets: None,
        holds_no_packets: false,
        time_base: None,
    });
    let plan = plan_with(
        &[boundary(128_000, 140_800)],
        &probe,
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap();
    assert_eq!(plan.segments[0].audio_in_tick, Some(480_000));
    assert_eq!(plan.segments[0].audio_out_tick, Some(528_000));
}

#[test]
fn a_source_with_no_audio_yields_no_audio_and_no_ticks() {
    let probe = sample_probe();
    assert!(probe.audio.is_none());
    let plan = plan_with(
        &[boundary(0, 1001)],
        &probe,
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap();
    assert_eq!(plan.audio, None);
    assert_eq!(plan.segments[0].audio_in_tick, None);
    assert_eq!(plan.segments[0].audio_out_tick, None);
}

#[test]
fn audio_present_but_with_no_reported_sample_rate_refuses_the_whole_plan() {
    let mut probe = sample_probe();
    probe.audio = Some(AudioProbe {
        index: 1,
        codec: Some("ac3".to_owned()),
        sample_rate: None,
        channels: Some(6),
        start_time: None,
        duration: None,
        tagged_end: None,
        channel_layout: None,
        reported_packets: None,
        holds_no_packets: false,
        time_base: None,
    });
    let error = plan_with(
        &[boundary(0, 1001)],
        &probe,
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap_err();
    // No usable sample rate means no exact way to cut this audio at all (ADR 014
    // forbids the imprecise `atrim` start/end fallback). Planning the track away
    // instead would export a video-only file for a source the preview played with
    // sound, and report nothing, so the preflight refuses the export here.
    assert_eq!(error, ExportErrorCode::SourceAudioRateUnknown);
}

// -- several sources (ADR 053) ----------------------------------------------------------

#[test]
fn the_source_frame_rate_is_the_highest_nominal_rate_of_the_sources() {
    let at = |rate: Option<(i64, i64)>| video_probe(1920, 1080, None, 0, rate);
    let pieces = [
        piece(0, 0, 90_000),
        piece(1, 0, 90_000),
        piece(2, 0, 90_000),
    ];
    let rate_of = |probes: &[MediaProbe]| {
        plan_sources(
            ExportStreams::VideoOnly,
            probes,
            &pieces[..probes.len()],
            &sample_preset(),
        )
        .map(|plan| video(&plan).timing)
    };
    let rate =
        |num: i64, den: i64| OutputTiming::ConstantFrameRate(Rational::new(num, den).unwrap());
    // Compared as exact rationals: 30000/1001 is below 30, and 60 is above both.
    assert_eq!(
        rate_of(&[
            at(Some((30_000, 1001))),
            at(Some((60, 1))),
            at(Some((24, 1)))
        ]),
        Ok(rate(60, 1))
    );
    assert_eq!(
        rate_of(&[at(Some((30_000, 1001))), at(Some((30, 1)))]),
        Ok(rate(30, 1))
    );
    // A source without a rate does not take part, and none at all is refused.
    assert_eq!(rate_of(&[at(None), at(Some((25, 1)))]), Ok(rate(25, 1)));
    assert_eq!(
        rate_of(&[at(None), at(None)]),
        Err(ExportErrorCode::SourceFrameRateUnknown)
    );
    // `avg_frame_rate` comes before `r_frame_rate`, as for one source.
    let mut averaged = at(Some((50, 1)));
    averaged.avg_frame_rate = Some(Rational::new(24, 1).unwrap());
    assert_eq!(rate_of(&[averaged, at(Some((30, 1)))]), Ok(rate(30, 1)));
    // An explicit rate wins, and then no source needs one.
    let preset = Preset {
        frame_rate: FrameRateSetting::Rate(Rational::new(25, 1).unwrap()),
        ..sample_preset()
    };
    let plan = plan_sources(
        ExportStreams::VideoOnly,
        &[at(None), at(None)],
        &pieces[..2],
        &preset,
    )
    .unwrap();
    assert_eq!(video(&plan).timing, rate(25, 1));
}

#[test]
fn the_expected_frames_round_each_piece_on_its_own_with_a_half_away_from_zero() {
    // Three frames of a 24 fps source last 1/8 s, which is 7.5 frames at 60 fps. Each piece
    // rounds to 8, so two of them expect 16, not the 15 of the rounded sum.
    let film = video_probe(1920, 1080, None, 0, Some((24, 1)));
    let fast = video_probe(1280, 720, None, 0, Some((60, 1)));
    let pieces = [
        piece(0, 0, 11_250),
        piece(1, 0, 90_000),
        piece(0, 90_000, 101_250),
    ];
    let plan = plan_sources(
        ExportStreams::VideoOnly,
        &[film, fast],
        &pieces,
        &sample_preset(),
    )
    .unwrap();
    let frames: Vec<Option<u64>> = plan.segments.iter().map(|piece| piece.frames).collect();
    assert_eq!(frames, vec![Some(8), Some(60), Some(8)]);
    assert_eq!(plan.expected_frames(), Some(76));
}

#[test]
fn each_piece_is_timed_with_its_own_source() {
    // The second source has another time base and a container start of 10 s. Its In point of
    // 20 s seeks to 20 - 10 - 5 = 5 s, and its ticks count its own audio rate.
    let mut first = video_probe(1920, 1080, None, 0, Some((30, 1)));
    first.audio = Some(audio_stream(1, 48_000, 2, Some("stereo")));
    let mut second = video_probe(1920, 1080, None, 0, Some((30, 1)));
    second.video_time_base = Rational::new(1, 1000).unwrap();
    second.format_start_time = Some(Rational::new(10, 1).unwrap());
    second.video_stream_index = 1;
    second.audio = Some(audio_stream(0, 44_100, 2, Some("stereo")));
    let pieces = [piece(0, 900_000, 990_000), piece(1, 20_000, 21_000)];
    let plan = plan_sources(
        ExportStreams::VideoAndAudio,
        &[first, second],
        &pieces,
        &sample_preset(),
    )
    .unwrap();
    assert_eq!(plan.segments[0].seek_seconds, Rational::new(5, 1));
    assert_eq!(plan.segments[1].seek_seconds, Rational::new(5, 1));
    assert_eq!(
        (
            plan.segments[0].audio_in_tick,
            plan.segments[0].audio_out_tick
        ),
        (Some(480_000), Some(528_000))
    );
    assert_eq!(
        (
            plan.segments[1].audio_in_tick,
            plan.segments[1].audio_out_tick
        ),
        (Some(882_000), Some(926_100))
    );
    assert_eq!(plan.total_duration, Rational::new(2, 1).unwrap());
    assert_eq!(plan.sources[1].video_stream_index, 1);
    assert_eq!(plan.sources[1].audio.as_ref().unwrap().stream_index, 0);
    assert_eq!(plan.sources[1].path, PathBuf::from(SOURCES[1]));
    // The single input of a source seeks for the pieces of that source only.
    assert_eq!(plan.input_seek_seconds(&[1]), Rational::new(5, 1));
}
