//! The cuts of the audio at a late start and at the long gaps of a stream.

use super::*;

// -- the extent of the source audio -----------------------------------------------------

/// Plans `segments` of a source whose audio starts at 60.5 s, for `streams`.
fn plan_late_audio(
    streams: ExportStreams,
    segments: &[SegmentBoundary],
) -> Result<ExportPlan, ExportErrorCode> {
    plan_streams(
        streams,
        segments,
        &probe_with_audio_extent(Some("60.5"), Some("60")),
        &sample_preset(),
        valid_path_facts(),
    )
}

#[test]
fn a_late_start_gets_a_cut_that_leaves_a_quarter_of_a_second_on_each_side() {
    // [0.4, 61) has no audio in front of the first sample at 60.5 s.
    for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
        let plan = plan_late_audio(streams, &[seconds_boundary("0.4", "61")]).unwrap();
        assert_eq!(cuts(&plan), [[cut("0.65", "60.25")]], "{streams:?}");
        // The cut changes no boundary of the piece.
        assert_eq!(plan.segments[0].audio_in_tick, Some(19_200));
        assert_eq!(plan.segments[0].audio_out_tick, Some(61 * 48_000));
    }
    // An export of the video alone reads no audio.
    let plan = plan_late_audio(ExportStreams::VideoOnly, &[seconds_boundary("0.4", "61")]);
    assert_eq!(cuts(&plan.unwrap()), [[]]);
}

#[test]
fn a_segment_that_does_not_reach_or_does_not_wait_for_the_first_sample_gets_no_cut() {
    // The end pad of the chain writes the silence of a segment that ends at or before the first
    // sample, frame by frame (`graph::audio_end_pad`). A segment that starts at the first
    // sample or behind it has no silence in front of it.
    let segments = [
        seconds_boundary("0", "50"),
        seconds_boundary("0", "60.5"),
        seconds_boundary("60.5", "130"),
        seconds_boundary("70", "80"),
    ];
    for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
        let plan = plan_late_audio(streams, &segments).unwrap();
        assert_eq!(cuts(&plan), [[], [], [], []], "{streams:?}");
    }
    // A stream that starts before the video, at a negative time.
    let plan = plan_streams(
        ExportStreams::VideoAndAudio,
        &[seconds_boundary("0", "130")],
        &probe_with_audio_extent(Some("-1"), Some("131")),
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap();
    assert_eq!(cuts(&plan), [[]]);
}

#[test]
fn an_unknown_sample_rate_is_reported_before_the_leading_silence() {
    let mut probe = probe_with_audio_extent(Some("100"), Some("20"));
    probe.audio.as_mut().unwrap().sample_rate = None;
    let error = plan_streams(
        ExportStreams::VideoAndAudio,
        &[seconds_boundary("0", "120")],
        &probe,
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap_err();
    assert_eq!(error, ExportErrorCode::SourceAudioRateUnknown);
}

// -- the gaps inside the audio stream ------------------------------------------------------

/// A gap from `from` to `to` seconds, as `ffmpeg::probe::probe_audio_gaps` reads it.
fn audio_gap(from: Option<&str>, to: &str) -> AudioGap {
    AudioGap {
        from: from.map(|text| Rational::from_decimal_str(text).unwrap()),
        to: Rational::from_decimal_str(to).unwrap(),
    }
}

/// [`plan_streams_with_gaps`] for `streams` and `segments` of a source whose audio starts at
/// `start` seconds, with the gaps `gaps`.
fn plan_gaps(
    streams: ExportStreams,
    start: Option<&str>,
    segments: &[SegmentBoundary],
    gaps: &[AudioGap],
) -> Result<ExportPlan, ExportErrorCode> {
    plan_streams_with_gaps(
        streams,
        segments,
        &probe_with_audio_extent(start, Some("200")),
        &sample_preset(),
        valid_path_facts(),
        gaps,
    )
}

/// The gap from `from` to `to`, in whole seconds.
fn whole_gap(from: i64, to: i64) -> AudioGap {
    AudioGap {
        from: Rational::new(from, 1),
        to: Rational::new(to, 1).unwrap(),
    }
}

/// The cuts of each piece of the export of `segments` with the gaps `gaps`, of a source whose
/// audio starts at 0 s.
fn cuts_with(
    segments: &[SegmentBoundary],
    gaps: &[AudioGap],
) -> Result<Vec<Vec<AudioCut>>, ExportErrorCode> {
    plan_gaps(ExportStreams::VideoAndAudio, Some("0"), segments, gaps).map(|plan| cuts(&plan))
}

#[test]
fn a_long_gap_gets_a_cut_when_its_segment_holds_audio_behind_it() {
    // The audio of a Matroska source stops at 10 s and resumes at 100 s, as ffmpeg 9.0.2 cut a
    // test source (ADR 014 measurement 28).
    let gaps = [audio_gap(None, "0"), audio_gap(Some("10"), "100")];
    for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
        let plan = |from: &str, to: &str| {
            let segments = [seconds_boundary(from, to)];
            cuts(&plan_gaps(streams, Some("0"), &segments, &gaps).unwrap())
        };
        assert_eq!(plan("5", "110"), [[cut("10.25", "99.75")]], "{streams:?}");
        // A segment that ends in the gap or at its end holds no audio behind it, and its end
        // pad writes the rest of the segment frame by frame.
        assert_eq!(plan("5", "99"), [[]]);
        assert_eq!(plan("5", "100"), [[]]);
        // A segment that starts at the frame behind the gap holds no gap.
        assert_eq!(plan("100", "190"), [[]]);
    }
    // An export of the video alone reads no audio.
    let plan = plan_gaps(
        ExportStreams::VideoOnly,
        Some("0"),
        &[seconds_boundary("5", "110")],
        &gaps,
    );
    assert_eq!(cuts(&plan.unwrap()), [[]]);
}

#[test]
fn a_gap_that_holds_the_in_point_counts_only_inside_the_segment() {
    let gaps = [audio_gap(None, "0"), audio_gap(Some("600"), "720")];
    let cuts = |from: &str| cuts_with(&[seconds_boundary(from, "730")], &gaps).unwrap();
    // Rule 1 cuts such a gap also when the fills hold less than the bound.
    assert_eq!(cuts("700"), [[cut("700.25", "719.75")]]);
    assert_eq!(cuts("600"), [[cut("600.25", "719.75")]]);
    // Only 1.25 s or more inside the segment are a long gap.
    assert_eq!(cuts("718.75"), [[cut("719", "719.75")]]);
    assert_eq!(cuts("718.76"), [[]]);
    assert_eq!(cuts("719"), [[]]);
    // A gap that starts at the In point gets its cut, and a gap that starts behind an audio
    // frame of the segment waits for rule 3.
    let short = [audio_gap(None, "0"), audio_gap(Some("600"), "650")];
    let cuts = |from: &str| cuts_with(&[seconds_boundary(from, "730")], &short).unwrap();
    assert_eq!(cuts("600"), [[cut("600.25", "649.75")]]);
    assert_eq!(cuts("599.9"), [[]]);
}

#[test]
fn a_gap_of_less_than_a_second_and_a_quarter_does_not_count() {
    // 49 pieces of one gap each. With 1.25 s, the sum is 61.25 s, and one cut brings it down to
    // the 60 s of the bound. With 1.24 s, the sum would be 60.76 s, but no gap counts.
    let pieces: Vec<SegmentBoundary> = (0..49)
        .map(|index| boundary(index * 900_000, (index + 1) * 900_000))
        .collect();
    let count = |hundredths: i64| {
        let gaps: Vec<AudioGap> = (0..49)
            .map(|index| AudioGap {
                from: Rational::new(10 * index + 2, 1),
                to: Rational::new(100 * (10 * index + 2) + hundredths, 100).unwrap(),
            })
            .collect();
        let cuts = cuts_with(&pieces, &gaps).unwrap();
        assert!(cuts[1..].iter().all(Vec::is_empty));
        cuts[0].clone()
    };
    assert_eq!(count(125), [cut("2.25", "3")]);
    assert_eq!(count(124), []);
}

#[test]
fn the_start_of_the_probe_counts_only_when_the_read_found_no_frame() {
    let segment = [seconds_boundary("0", "90")];
    let read = |start: Option<&str>, gaps: &[AudioGap], end: Option<&str>| {
        let plan = plan_read(
            ExportStreams::VideoAndAudio,
            &segment,
            &probe_with_audio_extent(start, None),
            &sample_preset(),
            valid_path_facts(),
            &AudioFrames {
                gaps: gaps.to_vec(),
                end: end.map(decimal),
                ..AudioFrames::default()
            },
            ExportAudioMode::Encode,
        );
        cuts(&plan.unwrap()).remove(0)
    };
    let late = [cut("0.25", "79.75")];
    // The read failed, or it found no frame: only the probe knows the start.
    assert_eq!(read(Some("80"), &[], None), late);
    assert_eq!(read(None, &[], None), []);
    // The read shows the same start: one cut, not two.
    let start = [audio_gap(None, "80")];
    assert_eq!(read(Some("80"), &start, Some("91")), late);
    // The read shows a start that the probe does not report.
    assert_eq!(read(Some("0"), &start, Some("91")), late);
    assert_eq!(read(None, &start, Some("91")), late);
    // The read found frames in front of the start of the probe, with no gap or with another
    // one.
    assert_eq!(read(Some("80"), &[], Some("91")), []);
    let inside = [audio_gap(None, "0"), audio_gap(Some("10"), "80")];
    assert_eq!(
        read(Some("80"), &inside, Some("91")),
        [cut("10.25", "79.75")]
    );
}

#[test]
fn the_cuts_start_only_above_the_bound_and_the_longest_gap_comes_first() {
    let pieces = [seconds_boundary("5", "50"), seconds_boundary("55", "100")];
    let gaps = |first: &str, second: &str| {
        [
            audio_gap(None, "0"),
            audio_gap(Some("10"), first),
            audio_gap(Some("60"), second),
        ]
    };
    // 30 s and 30 s are exactly the bound.
    assert_eq!(
        cuts_with(&pieces, &gaps("40", "90")).unwrap(),
        [vec![], vec![]]
    );
    // One hundredth of a second more needs a cut, and it goes to the longer gap.
    assert_eq!(
        cuts_with(&pieces, &gaps("40", "90.01")).unwrap(),
        [vec![], vec![cut("60.25", "89.76")]]
    );
    assert_eq!(
        cuts_with(&pieces, &gaps("40.01", "90")).unwrap(),
        [vec![cut("10.25", "39.76")], vec![]]
    );
    // Of two equal gaps, the gap of the earlier piece of the export goes first, also when it is
    // the later one in the source.
    let equal = gaps("45", "95");
    assert_eq!(
        cuts_with(&pieces, &equal).unwrap(),
        [vec![cut("10.25", "44.75")], vec![]]
    );
    let reversed = [pieces[1], pieces[0]];
    assert_eq!(
        cuts_with(&reversed, &equal).unwrap(),
        [vec![cut("60.25", "94.75")], vec![]]
    );
}

#[test]
fn gaps_that_add_up_to_the_bound_in_thirds_of_a_second_need_no_cut() {
    // The gaps last 61/3 s, 61/3 s and 58/3 s, which is 60 s together.
    let gaps = [(1, 61), (100, 61), (200, 58)].map(|(from, thirds)| AudioGap {
        from: Rational::new(from, 1),
        to: Rational::new(3 * from + thirds, 3).unwrap(),
    });
    let segments = [
        whole_segment(0, 50),
        whole_segment(99, 150),
        whole_segment(199, 250),
    ];
    assert_eq!(cuts_with(&segments, &gaps).unwrap(), [[], [], []]);
}

#[test]
fn one_segment_can_need_several_cuts_and_they_come_in_the_order_of_time() {
    // The gap of 70 s gets its cut first, and it lies behind the gap of 61 s. The gap of 20 s
    // stays in the fill.
    let gaps = [
        audio_gap(None, "0"),
        audio_gap(Some("10"), "71"),
        audio_gap(Some("80"), "150"),
        audio_gap(Some("155"), "175"),
    ];
    assert_eq!(
        cuts_with(&[seconds_boundary("5", "180")], &gaps).unwrap(),
        [[cut("10.25", "70.75"), cut("80.25", "149.75")]]
    );
    // A late start in front of them gets its own cut.
    assert_eq!(
        cuts_with(&[seconds_boundary("-20", "180")], &gaps).unwrap(),
        [[
            cut("-19.75", "-0.25"),
            cut("10.25", "70.75"),
            cut("80.25", "149.75")
        ]]
    );
}

/// `count` gaps of `length` seconds in the order of time, one second of audio in front of each,
/// from `start` seconds on. The second value is the end of the last gap.
fn regular_gaps(start: i64, count: i64, length: i64) -> (Vec<AudioGap>, i64) {
    let step = length + 1;
    let gaps = (0..count)
        .map(|index| start + index * step)
        .map(|at| whole_gap(at + 1, at + step))
        .collect();
    (gaps, start + count * step)
}

/// The segment from `from` to `to`, in whole seconds.
fn whole_segment(from: i64, to: i64) -> SegmentBoundary {
    boundary(from * 90_000, to * 90_000)
}

#[test]
fn a_segment_counts_only_its_longest_gap_with_no_cut() {
    // Ten gaps of 16 s with nine gaps of 61 s between them: the nine get a cut, and the segment
    // then counts 16 s, not 160 s.
    let mut gaps = vec![audio_gap(None, "0")];
    let mut end = 0;
    for index in 0..19 {
        let (gap, next) = regular_gaps(end, 1, if index % 2 == 0 { 16 } else { 61 });
        gaps.extend(gap);
        end = next;
    }
    let cuts = &cuts_with(&[whole_segment(0, end + 1)], &gaps).unwrap()[0];
    assert_eq!(cuts.len(), 9);
    assert!(cuts
        .iter()
        .all(|cut| cut.end - cut.start == 60 * 48_000 + 24_000));

    // 256 gaps of 31 s, one gap of 61 s and one of 30 s: the cut of the gap of 61 s is enough.
    let (mut gaps, end) = regular_gaps(0, 256, 31);
    gaps.push(whole_gap(end + 1, end + 62));
    gaps.push(whole_gap(end + 63, end + 93));
    let cuts = &cuts_with(&[whole_segment(0, end + 94)], &gaps).unwrap()[0];
    assert_eq!(
        cuts,
        &[AudioCut {
            start: (end + 1) * 48_000 + 12_000,
            end: (end + 62) * 48_000 - 12_000
        }]
    );
}

#[test]
fn a_gap_at_an_in_point_gets_its_cut_first_and_counts_nothing() {
    // 257 gaps of 31 s in one segment, and a second segment with a late start of 30 s. The sum
    // is 31 s, because rule 1 cuts the late start.
    let (mut gaps, end) = regular_gaps(0, 257, 31);
    gaps.push(whole_gap(end + 1, end + 41));
    let segments = [whole_segment(0, end + 1), whole_segment(end + 11, end + 50)];
    let cuts = cuts_with(&segments, &gaps).unwrap();
    assert_eq!(cuts[0], []);
    assert_eq!(
        cuts[1],
        [AudioCut {
            start: (end + 11) * 48_000 + 12_000,
            end: (end + 41) * 48_000 - 12_000
        }]
    );
}

#[test]
fn rule_three_makes_at_most_256_cuts_and_the_gaps_at_the_in_points_are_not_among_them() {
    assert_eq!(MAX_AUDIO_CUTS, 256);
    let count = |gaps: i64, from: i64| {
        let (gaps, end) = regular_gaps(0, gaps, 61);
        let mut all = vec![audio_gap(None, "0")];
        all.extend(gaps);
        cuts_with(&[whole_segment(from, end + 1)], &all).map(|cuts| cuts[0].len())
    };
    assert_eq!(count(256, 0).unwrap(), 256);
    assert_eq!(count(257, 0).unwrap_err(), ExportErrorCode::AudioGapTooLong);
    // The late start of 10 s takes no cut of rule 3.
    assert_eq!(count(256, -10).unwrap(), 257);
    assert_eq!(
        count(257, -10).unwrap_err(),
        ExportErrorCode::AudioGapTooLong
    );
}

#[test]
fn the_plan_does_not_look_for_fewer_cuts_at_other_gaps() {
    // Two segments of 257 gaps of 40 s each count 80 s. The 256 cuts all go to the first one,
    // and it still counts its last gap.
    let two = |first: i64| {
        let (mut gaps, middle) = regular_gaps(0, first, 40);
        let (more, end) = regular_gaps(middle + 1, 257, 40);
        gaps.extend(more);
        let segments = [
            whole_segment(0, middle + 1),
            whole_segment(middle + 1, end + 1),
        ];
        cuts_with(&segments, &gaps)
            .map(|cuts| cuts.iter().map(|cuts| cuts.len()).collect::<Vec<_>>())
    };
    assert_eq!(two(257).unwrap_err(), ExportErrorCode::AudioGapTooLong);
    assert_eq!(two(256).unwrap(), [256, 0]);
}

#[test]
fn every_segment_of_the_largest_export_can_start_late() {
    // Segment `i` starts 2 s behind the start of a gap of 5 s, so 3 s of the gap are inside it.
    let count = i64::try_from(MAX_EXPORT_PIECES).unwrap();
    let gaps: Vec<AudioGap> = (0..count)
        .map(|index| whole_gap(10 * index - 2, 10 * index + 3))
        .collect();
    let segments: Vec<SegmentBoundary> = (0..count)
        .map(|index| whole_segment(10 * index, 10 * index + 5))
        .collect();
    for (index, cuts) in (0..).zip(cuts_with(&segments, &gaps).unwrap()) {
        let start = 10 * index * 48_000;
        assert_eq!(
            cuts,
            [AudioCut {
                start: start + 12_000,
                end: start + 3 * 48_000 - 12_000
            }]
        );
    }
}

/// The cuts of one segment from `from` to `to` seconds at `rate` Hz, with the gaps `gaps`.
fn cuts_at(rate: u32, from: &str, to: &str, gaps: &[AudioGap]) -> Vec<(i64, i64)> {
    let mut probe = probe_with_audio_extent(None, None);
    probe.audio.as_mut().unwrap().sample_rate = Some(rate);
    let plan = plan_streams_with_gaps(
        ExportStreams::VideoAndAudio,
        &[seconds_boundary(from, to)],
        &probe,
        &sample_preset(),
        valid_path_facts(),
        gaps,
    );
    plan.unwrap().segments[0]
        .audio_cuts
        .iter()
        .map(|cut| (cut.start, cut.end))
        .collect()
}

#[test]
fn a_cut_takes_whole_ticks_and_leaves_at_least_the_margin_of_the_gap() {
    // At 44100 Hz, the In point at 0.001 s is tick 44, and a quarter of a second is 11025
    // ticks.
    let late = [audio_gap(None, "61")];
    assert_eq!(cuts_at(44_100, "0.001", "62", &late), [(11_069, 2_679_075)]);
    // The start of a cut rounds up, and its end rounds down: 10.0001 s is tick 441004.41, and
    // 99.7501 s is tick 4398979.41.
    let inside = [audio_gap(Some("10.0001"), "100.0001")];
    assert_eq!(
        cuts_at(44_100, "5", "110", &inside),
        [(441_005 + 11_025, 4_398_979)]
    );
    // Below zero in the same directions: -90.0005 s is tick -3969022.05, and -20.2505 s is tick
    // -893047.05.
    let negative = [audio_gap(Some("-90.0005"), "-20.0005")];
    assert_eq!(
        cuts_at(44_100, "-100", "0", &negative),
        [(-3_969_022 + 11_025, -893_048)]
    );
    // A quarter of a second rounds down to whole ticks: 5512 at 22050 Hz.
    assert_eq!(cuts_at(22_050, "0", "62", &late), [(5_512, 1_339_537)]);
    // At 2 Hz the margin is no whole tick, so the cut of a late start would start at the In
    // point. The segment then has no cut, and its silence of 122 samples counts nothing.
    assert_eq!(cuts_at(2, "0", "62", &late), []);
    // At 1 Hz, this cut would end at the Out point, tick 62.
    let to_the_end = [audio_gap(Some("1"), "62.3")];
    assert_eq!(cuts_at(1, "0", "62.4", &to_the_end), []);
}

#[test]
fn a_gap_whose_cut_would_have_no_length_does_not_count() {
    // 50 pieces at 1 Hz, each with a gap of 1.4 s that starts half a second behind its In
    // point. A cut would start and end at the first tick behind the In point. The gaps add up
    // to 70 s, but none is a long gap.
    let pieces: Vec<SegmentBoundary> = (0..50)
        .map(|index| whole_segment(10 * index, 10 * index + 10))
        .collect();
    let gaps: Vec<AudioGap> = (0..50)
        .map(|index| AudioGap {
            from: Rational::new(20 * index + 1, 2),
            to: Rational::new(100 * index + 19, 10).unwrap(),
        })
        .collect();
    let mut probe = probe_with_audio_extent(None, None);
    probe.audio.as_mut().unwrap().sample_rate = Some(1);
    let plan = plan_streams_with_gaps(
        ExportStreams::VideoAndAudio,
        &pieces,
        &probe,
        &sample_preset(),
        valid_path_facts(),
        &gaps,
    );
    assert!(cuts(&plan.unwrap()).iter().all(Vec::is_empty));
}

#[test]
fn a_cut_counts_on_the_timeline_of_the_container() {
    // An MPEG-TS source whose container starts at 1.4 s. The In point, the gap and the cut are
    // all on that timeline, and none of them moves by the start of the container.
    let mut probe = probe_with_audio_extent(Some("1.4"), Some("200"));
    probe.format_start_time = Some(decimal("1.4"));
    let plan = plan_streams_with_gaps(
        ExportStreams::VideoAndAudio,
        &[seconds_boundary("1.4", "111.4")],
        &probe,
        &sample_preset(),
        valid_path_facts(),
        &[audio_gap(None, "1.4"), audio_gap(Some("11.4"), "101.4")],
    )
    .unwrap();
    assert_eq!(plan.segments[0].audio_in_tick, Some(67_200));
    assert_eq!(cuts(&plan), [[cut("11.65", "101.15")]]);
}

#[test]
fn a_stream_that_holds_no_packets_gets_no_cut() {
    // No chain reads such a stream.
    let mut probe = probe_with_audio_extent(Some("80"), Some("200"));
    probe.audio.as_mut().unwrap().holds_no_packets = true;
    for gaps in [&[][..], &[audio_gap(Some("5"), "80")]] {
        let plan = plan_streams_with_gaps(
            ExportStreams::VideoAndAudio,
            &[seconds_boundary("0", "90")],
            &probe,
            &sample_preset(),
            valid_path_facts(),
            gaps,
        );
        assert_eq!(cuts(&plan.unwrap()), [[]]);
    }
}

// -- several sources (ADR 053) ----------------------------------------------------------

#[test]
fn the_cuts_count_in_the_ticks_of_their_source_and_compare_in_seconds() {
    // The gap of 40 s at 44100 Hz has fewer ticks than the gap of 39 s at 48000 Hz, but it is
    // longer, so it gets the cut. The third source has no audio stream, and no cut.
    let source = |rate: u32| MediaProbe {
        audio: Some(audio_stream(1, rate, 2, None)),
        ..sample_probe()
    };
    let read = |to: i64| AudioFrames {
        gaps: vec![whole_gap(10, to)],
        end: Rational::new(100, 1),
        ..AudioFrames::default()
    };
    let probes = [source(48_000), source(44_100), sample_probe()];
    let frames = [read(49), read(50), AudioFrames::default()];
    let seconds = 90_000;
    let pieces = [
        piece(0, 0, 60 * seconds),
        piece(1, 0, 60 * seconds),
        piece(2, 0, 60 * seconds),
    ];
    for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
        let plan =
            plan_sources_reading(streams, &probes, &frames, &pieces, &sample_preset()).unwrap();
        assert_eq!(
            cuts(&plan),
            [
                vec![],
                vec![AudioCut {
                    start: 10 * 44_100 + 11_025,
                    end: 50 * 44_100 - 11_025
                }],
                vec![]
            ],
            "{streams:?}"
        );
    }
}

#[test]
fn the_sum_of_the_gaps_of_sources_with_other_rates_does_not_overflow() {
    // Each source has frames of 1024 samples at 0 s, at 6 s and at `last`, and one piece from
    // 1 s to 2 s behind `last`. With `last` at 9 s, the exact sum of the gaps in front of the
    // last frames is 31627303718152802524/2654484485759879997 s, about 11.9 s. Its numerator
    // does not fit in an `i64`.
    let rates = [47_999, 48_001, 48_002, 48_003];
    let probes = rates.map(|rate| MediaProbe {
        audio: Some(audio_stream(1, rate, 2, None)),
        ..sample_probe()
    });
    let cuts_with_the_last_frame_at = |last: i64| {
        let frames = rates.map(|rate| {
            let whole = |seconds: i64| Rational::new(seconds, 1).unwrap();
            let frame = Rational::new(1024, i64::from(rate)).unwrap();
            let end_of_frame = |start: i64| whole(start).add(frame);
            AudioFrames {
                gaps: vec![
                    audio_gap(None, "0"),
                    AudioGap {
                        from: end_of_frame(0),
                        to: whole(6),
                    },
                    AudioGap {
                        from: end_of_frame(6),
                        to: whole(last),
                    },
                ],
                end: end_of_frame(last),
                ..AudioFrames::default()
            }
        });
        let pieces = [0, 1, 2, 3].map(|source| piece(source, 90_000, (last + 2) * 90_000));
        let plan = plan_sources_reading(
            ExportStreams::VideoAndAudio,
            &probes,
            &frames,
            &pieces,
            &sample_preset(),
        );
        cuts(&plan.unwrap())
    };
    // The gap at the In point of each piece gets its cut, from 1.25 s to 5.75 s.
    let mut expected = rates.map(i64::from).map(|rate| {
        vec![AudioCut {
            start: rate + rate / 4,
            end: 23 * rate / 4,
        }]
    });
    assert_eq!(cuts_with_the_last_frame_at(9), expected);
    // With `last` at 26 s, the four gaps add up to 79.9 s. The gap of the highest rate is the
    // longest one, because its frame is the shortest, and its cut is enough.
    expected[3].push(AudioCut {
        start: 6 * 48_003 + 1024 + 48_003 / 4,
        end: 103 * 48_003 / 4,
    });
    assert_eq!(cuts_with_the_last_frame_at(26), expected);
}

#[test]
fn the_cuts_of_rule_three_count_for_the_whole_export() {
    // One piece of each of two sources. Each piece counts 61 s until all of its gaps have a
    // cut.
    let source = MediaProbe {
        audio: Some(audio_stream(1, 48_000, 2, None)),
        ..sample_probe()
    };
    let probes = [source.clone(), source];
    let counts = |second: i64| {
        let reads = [128, second].map(|count| regular_gaps(0, count, 61));
        let pieces = [0, 1].map(|source| piece(source, 0, (reads[source].1 + 1) * 90_000));
        let frames = reads.map(|(gaps, end)| AudioFrames {
            gaps,
            end: Rational::new(end + 1, 1),
            ..AudioFrames::default()
        });
        plan_sources_reading(
            ExportStreams::VideoAndAudio,
            &probes,
            &frames,
            &pieces,
            &sample_preset(),
        )
        .map(|plan| [0, 1].map(|piece| cuts(&plan)[piece].len()))
    };
    assert_eq!(counts(128).unwrap(), [128, 128]);
    assert_eq!(counts(129).unwrap_err(), ExportErrorCode::AudioGapTooLong);
}

#[test]
fn a_cut_needs_no_special_rate_or_layout() {
    // The first piece holds the whole gap, and the second one starts inside it. The silence
    // prefix that the cut at an In point replaces had exceptions for these rates and layouts
    // (ADR 014 measurement 27).
    let segments = [seconds_boundary("5", "90"), seconds_boundary("75", "90")];
    let gaps = [audio_gap(None, "0"), audio_gap(Some("10"), "80")];
    for (rate, channels, layout) in [
        (352_800, 2, "stereo"),
        (48_000, 2, "binaural"),
        (48_000, 4, "ambisonic 1"),
    ] {
        let probe = MediaProbe {
            audio: Some(audio_stream(1, rate, channels, Some(layout))),
            ..sample_probe()
        };
        let rate = i64::from(rate);
        for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
            let plan = plan_streams_with_gaps(
                streams,
                &segments,
                &probe,
                &sample_preset(),
                valid_path_facts(),
                &gaps,
            );
            let cut_from = |second: i64| {
                [AudioCut {
                    start: second * rate + rate / 4,
                    end: 80 * rate - rate / 4,
                }]
            };
            assert_eq!(
                cuts(&plan.unwrap()),
                [cut_from(10), cut_from(75)],
                "{rate} Hz, {layout}, {streams:?}"
            );
        }
    }
}
