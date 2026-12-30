//! The parts of the plan for each choice of the streams, and their lengths.

use super::*;

// -- computation: the video part -------------------------------------------------------

#[test]
fn every_plan_carries_video_with_the_presets_own_settings() {
    // The plan has an optional video part, and `build_plan` fills it every time: for a
    // source without audio, and for one with audio. Every field is the preset's or the
    // probe's own, resolved once here.
    let mut probe = sample_probe();
    probe.video_stream_index = 3;
    let mut preset = sample_preset();
    preset.video_encoder = "hevc_videotoolbox".to_owned();
    preset.quality = Quality {
        kind: QualityKind::Bitrate,
        value: 8_000,
    };
    let expected = PlannedVideo {
        timing: OutputTiming::ConstantFrameRate(Rational::new(30, 1).unwrap()),
        canvas: None,
        encoder: "hevc_videotoolbox".to_owned(),
        quality: Quality {
            kind: QualityKind::Bitrate,
            value: 8_000,
        },
        // 90000 ticks at 1/90000 is one second, at 30 frames per second.
        pixel_format: "yuv420p".to_owned(),
        options: vec![],
        expected_frames: Some(30),
    };

    let silent = plan_with(&[boundary(0, 90_000)], &probe, &preset, valid_path_facts()).unwrap();
    assert_eq!(silent.audio, None);
    assert_eq!(silent.video.as_ref(), Some(&expected));
    assert_eq!(silent.sources[0].video_stream_index, 3);
    assert_eq!(silent.expected_frames(), Some(30));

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
    let with_audio =
        plan_with(&[boundary(0, 90_000)], &probe, &preset, valid_path_facts()).unwrap();
    assert!(with_audio.audio.is_some());
    assert_eq!(with_audio.video.as_ref(), Some(&expected));
    assert_eq!(with_audio.expected_frames(), Some(30));
}

// -- the stream choice -----------------------------------------------------------------

/// A probe whose audio stream reports no sample rate.
fn probe_with_unknown_audio_rate() -> MediaProbe {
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
    probe
}

#[test]
fn video_and_audio_plans_both_parts_as_every_export_did_before_the_choice() {
    // The default choice. `plan_with` plans it, so every other test in this module is a
    // test of this choice too; this one states the two parts side by side.
    let plan = plan_streams(
        ExportStreams::VideoAndAudio,
        &[boundary(0, 90_000)],
        &probe_with_audio(),
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap();
    assert!(plan.video.is_some());
    assert!(plan.audio.is_some());
    assert_eq!(
        plan.sources[0]
            .audio
            .as_ref()
            .map(|audio| audio.stream_index),
        Some(1)
    );
    assert_eq!(plan.expected_frames(), Some(30));
    assert_eq!(plan.segments[0].audio_out_tick, Some(48_000));
}

#[test]
fn audio_only_plans_the_audio_part_and_no_video_part() {
    let segments = [boundary(900_000, 990_000), boundary(90_000, 180_000)];
    let both = plan_streams(
        ExportStreams::VideoAndAudio,
        &segments,
        &probe_with_audio(),
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap();
    let audio_only = plan_streams(
        ExportStreams::AudioOnly,
        &segments,
        &probe_with_audio(),
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap();

    assert_eq!(audio_only.video, None);
    // No video part, so no frame count to predict or to check.
    assert_eq!(audio_only.expected_frames(), None);
    // Everything that does not belong to the video part is the plan of both parts: the
    // audio, every segment with its seek and its ticks, the container, and the duration. The
    // frame count of each segment belongs to the video part.
    assert_eq!(audio_only.audio, both.audio);
    let without_frames: Vec<PlannedSegment> = both
        .segments
        .iter()
        .map(|segment| PlannedSegment {
            frames: None,
            ..segment.clone()
        })
        .collect();
    assert_eq!(audio_only.segments, without_frames);
    assert_eq!(audio_only.container, both.container);
    assert_eq!(audio_only.total_duration, Rational::new(2, 1).unwrap());
    assert_eq!(audio_only.total_duration, both.total_duration);
}

#[test]
fn audio_only_of_a_source_without_audio_is_refused_with_source_has_no_audio() {
    let error = plan_streams(
        ExportStreams::AudioOnly,
        &[boundary(0, 90_000)],
        &sample_probe(),
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap_err();
    assert_eq!(error, ExportErrorCode::SourceHasNoAudio);
}

#[test]
fn the_missing_audio_check_comes_after_the_path_checks() {
    // Check 13 sits in the stream checks, behind every path check: a source that is not
    // there is reported as missing, not as a source without audio.
    let mut facts = valid_path_facts();
    facts.insert(PathBuf::from(SOURCE), absent());
    let error = plan_streams(
        ExportStreams::AudioOnly,
        &[boundary(0, 90_000)],
        &sample_probe(),
        &sample_preset(),
        facts,
    )
    .unwrap_err();
    assert_eq!(error, ExportErrorCode::SourceNotFound);

    let mut facts = valid_path_facts();
    facts.insert(PathBuf::from(DESTINATION), present_read_only_file(7));
    let error = plan_streams(
        ExportStreams::AudioOnly,
        &[boundary(0, 90_000)],
        &sample_probe(),
        &sample_preset(),
        facts,
    )
    .unwrap_err();
    assert_eq!(error, ExportErrorCode::OutputReadOnly);
}

#[test]
fn audio_only_still_refuses_an_audio_stream_with_no_sample_rate() {
    // The audio part needs the rate exactly as before: it is the unit of the ticks.
    let error = plan_streams(
        ExportStreams::AudioOnly,
        &[boundary(0, 90_000)],
        &probe_with_unknown_audio_rate(),
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap_err();
    assert_eq!(error, ExportErrorCode::SourceAudioRateUnknown);
}

#[test]
fn audio_only_needs_no_frame_rate() {
    // A source whose frame rate is unknown cannot export video, and it can still export its
    // audio: the audio part times no frames. A preset rate of zero is ignored the same way.
    let mut probe = probe_with_audio();
    probe.avg_frame_rate = None;
    probe.r_frame_rate = None;
    for frame_rate in [
        FrameRateSetting::Source,
        FrameRateSetting::Rate(Rational::new(0, 1).unwrap()),
    ] {
        let mut preset = sample_preset();
        preset.frame_rate = frame_rate;
        let plan = plan_streams(
            ExportStreams::AudioOnly,
            &[boundary(0, 90_000)],
            &probe,
            &preset,
            valid_path_facts(),
        )
        .unwrap();
        assert_eq!(plan.video, None);
        assert!(plan.audio.is_some());
    }

    // The same source and preset refuse an export that writes video.
    let error = plan_streams(
        ExportStreams::VideoAndAudio,
        &[boundary(0, 90_000)],
        &probe,
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap_err();
    assert_eq!(error, ExportErrorCode::SourceFrameRateUnknown);
}

#[test]
fn video_only_plans_no_audio_part_and_no_audio_ticks() {
    let plan = plan_streams(
        ExportStreams::VideoOnly,
        &[boundary(0, 90_000)],
        &probe_with_audio(),
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap();
    assert_eq!(plan.audio, None);
    assert_eq!(plan.segments[0].audio_in_tick, None);
    assert_eq!(plan.segments[0].audio_out_tick, None);
    assert_eq!(plan.expected_frames(), Some(30));

    // The video part is the one an export of both parts plans.
    let both = plan_streams(
        ExportStreams::VideoAndAudio,
        &[boundary(0, 90_000)],
        &probe_with_audio(),
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap();
    assert_eq!(plan.video, both.video);
    assert_eq!(plan.total_duration, both.total_duration);
}

#[test]
fn video_only_accepts_a_source_without_audio_and_one_whose_audio_rate_is_unknown() {
    // Neither condition can affect a file without sound. Check 14 refuses the second one
    // for every export that writes audio, and a video-only export never reads the stream.
    for probe in [sample_probe(), probe_with_unknown_audio_rate()] {
        let plan = plan_streams(
            ExportStreams::VideoOnly,
            &[boundary(0, 90_000)],
            &probe,
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap();
        assert_eq!(plan.audio, None);
        assert_eq!(plan.expected_frames(), Some(30));
    }
}

#[test]
fn video_only_still_refuses_an_unknown_frame_rate() {
    let mut probe = probe_with_audio();
    probe.avg_frame_rate = None;
    probe.r_frame_rate = None;
    let error = plan_streams(
        ExportStreams::VideoOnly,
        &[boundary(0, 90_000)],
        &probe,
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap_err();
    assert_eq!(error, ExportErrorCode::SourceFrameRateUnknown);
}

#[test]
fn no_stream_choice_plans_an_export_with_neither_part() {
    // The graph and the argument builder both reject a plan with neither part. The
    // planner is the place that keeps one from existing: every choice either plans a part
    // or refuses.
    for streams in [
        ExportStreams::VideoAndAudio,
        ExportStreams::VideoOnly,
        ExportStreams::AudioOnly,
    ] {
        for probe in [sample_probe(), probe_with_audio()] {
            let has_audio = probe.audio.is_some();
            match plan_streams(
                streams,
                &[boundary(0, 90_000)],
                &probe,
                &sample_preset(),
                valid_path_facts(),
            ) {
                Ok(plan) => {
                    assert!(plan.video.is_some() || plan.audio.is_some());
                    assert_eq!(plan.video.is_some(), streams.writes_video());
                    assert_eq!(plan.audio.is_some(), streams.writes_audio() && has_audio);
                }
                Err(error) => {
                    assert_eq!(
                        (streams, has_audio, error),
                        (
                            ExportStreams::AudioOnly,
                            false,
                            ExportErrorCode::SourceHasNoAudio
                        )
                    );
                }
            }
        }
    }
}

// -- the extent of the source audio -----------------------------------------------------

/// The expected audio of an audio-only export of `segments` from `probe`.
fn expected_audio(probe: &MediaProbe, segments: &[SegmentBoundary]) -> (Rational, Rational) {
    let plan = plan_streams(
        ExportStreams::AudioOnly,
        segments,
        probe,
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap();
    (
        plan.audio
            .expect("audio only plans audio")
            .expected_duration,
        plan.total_duration,
    )
}

#[test]
fn an_audio_only_export_expects_its_whole_planned_duration_whatever_the_audio_reaches() {
    // Every audio chain of a graph without video ends at the length of its segment
    // (`graph::audio_end_pad`, ADR 014 measurement 23), and the gap fill starts it at the In
    // point. So the extent of the source audio no longer shortens what an audio-only export
    // writes: a late start is filled in front of the first sample, and the part of a segment
    // after the last sample, or a segment the audio does not reach at all, is padded.
    let cases = [
        // The audio covers every segment.
        (
            vec![seconds_boundary("0", "2"), seconds_boundary("60", "62.5")],
            (Some("0"), Some("130")),
            "4.5",
        ),
        // A recording that opened the microphone 0.3 s after the camera.
        (
            vec![seconds_boundary("0", "2"), seconds_boundary("60", "62")],
            (Some("0.3"), Some("129.7")),
            "4",
        ),
        // [0, 0.2) ends before the first sample, and [0.1, 0.4) reaches it.
        (
            vec![
                seconds_boundary("0", "0.2"),
                seconds_boundary("60", "62"),
                seconds_boundary("0.1", "0.4"),
            ],
            (Some("0.3"), Some("129.7")),
            "2.5",
        ),
        // One segment reaches past both ends of the audio.
        (
            vec![seconds_boundary("0", "130")],
            (Some("0.3"), Some("128.7")),
            "130",
        ),
        // A phone recording whose audio stops 1 s before its video, with one segment wholly
        // after the end.
        (
            vec![
                seconds_boundary("128", "130"),
                seconds_boundary("60", "61"),
                seconds_boundary("129.3", "129.9"),
            ],
            (Some("0"), Some("129")),
            "3.6",
        ),
        // Every segment lies after the end of the audio. The plan refused this before the
        // pad, because the export wrote an empty file that a check against 0 s passed. It
        // now writes silence for the whole duration, as the export with video does.
        (
            vec![
                seconds_boundary("129.2", "129.8"),
                seconds_boundary("129.5", "130"),
            ],
            (Some("0"), Some("129")),
            "1.1",
        ),
        // The probe reports one side of the extent, or neither.
        (
            vec![seconds_boundary("0", "0.2"), seconds_boundary("128", "130")],
            (Some("0.3"), None),
            "2.2",
        ),
        (
            vec![seconds_boundary("0", "0.2"), seconds_boundary("128", "130")],
            (None, Some("129")),
            "2.2",
        ),
        (
            vec![seconds_boundary("0", "0.2"), seconds_boundary("128", "130")],
            (None, None),
            "2.2",
        ),
    ];
    for (segments, (start, length), total) in cases {
        let (expected, planned) =
            expected_audio(&probe_with_audio_extent(start, length), &segments);
        assert_eq!(planned, decimal(total), "{start:?} {length:?}");
        assert_eq!(expected, planned, "{start:?} {length:?}");
    }
}

#[test]
fn a_very_short_export_without_video_expects_the_least_length_of_its_file() {
    // ADR 109: 9 ms and 64 samples at least. One tick is 1/90000 s.
    let expect = |streams, rate: u32, ticks: i64| {
        let mut preset = sample_preset();
        preset.audio_sample_rate = AudioSampleRateSetting::Fixed(rate);
        let plan = plan_streams(
            streams,
            &[boundary(0, ticks)],
            &probe_with_audio(),
            &preset,
            valid_path_facts(),
        )
        .unwrap();
        assert_eq!(plan.total_duration, Rational::new(ticks, 90_000).unwrap());
        plan.audio.unwrap().expected_duration
    };
    let ms = |count| Rational::new(count, 1_000).unwrap();
    for (rate, ticks, expected) in [
        (48_000, 900, ms(10)),
        (48_000, 809, ms(9)),
        (48_000, 1, ms(9)),
        (100, 900, ms(640)),
        (100, 57_600, ms(640)),
        (100, 90_000, ms(1_000)),
    ] {
        assert_eq!(expect(ExportStreams::AudioOnly, rate, ticks), expected);
    }
    // With video, the audio has the length of the segment.
    assert_eq!(expect(ExportStreams::VideoAndAudio, 100, 900), ms(10));
}

#[test]
fn a_late_audio_start_leaves_the_in_tick_at_the_in_point_for_every_choice_with_audio() {
    // The graph subtracts the In tick to start the audio of a segment at its In point
    // (`graph::audio_chain`), so the tick must name the In point itself, never the first
    // sample of a stream that starts after it. The probed start can give the segment a cut
    // (`long_gaps`), but it does not move this tick. At the sample probe's 1/90000 and 48000
    // Hz, 0 s and 2 s are the ticks 0 and 96000.
    let segments = [seconds_boundary("0", "2")];
    for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
        for probe in [
            probe_with_audio_extent(Some("0.3"), Some("129.7")),
            probe_with_audio_extent(None, None),
        ] {
            let plan = plan_streams(
                streams,
                &segments,
                &probe,
                &sample_preset(),
                valid_path_facts(),
            )
            .unwrap();
            assert_eq!(plan.segments[0].audio_in_tick, Some(0), "{streams:?}");
            assert_eq!(plan.segments[0].audio_out_tick, Some(96_000), "{streams:?}");
        }
    }
}

#[test]
fn a_plan_with_video_and_audio_from_the_stream_gives_the_audio_its_own_process() {
    // Whatever the extent of the audio: the encoder's graph then reads no audio input, so no
    // late start, early end or gap of the stream makes FFmpeg keep the decoded video (ADR
    // 043). Without video or without audio, the plan is one process.
    let segments = [seconds_boundary("0", "10"), seconds_boundary("30", "40")];
    for probe in [
        probe_with_audio(),
        probe_with_audio_extent(Some("30"), Some("100")),
        probe_with_audio_extent(Some("0"), Some("20")),
        probe_with_audio_extent(None, None),
    ] {
        let plan = |streams| {
            plan_streams(
                streams,
                &segments,
                &probe,
                &sample_preset(),
                valid_path_facts(),
            )
            .unwrap()
        };
        assert!(plan(ExportStreams::VideoAndAudio).separate_audio_process());
        assert!(!plan(ExportStreams::AudioOnly).separate_audio_process());
        assert!(!plan(ExportStreams::VideoOnly).separate_audio_process());
    }
    let without_audio = plan_with(
        &segments,
        &sample_probe(),
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap();
    assert!(!without_audio.separate_audio_process());
}

#[test]
fn every_segment_carries_its_frame_count_when_the_plan_writes_video() {
    // The terms of the expected count, one for each segment, rounded as it rounds them.
    let segments = [
        seconds_boundary("0", "1.25"),
        seconds_boundary("10", "10.02"),
    ];
    let preset = Preset {
        frame_rate: FrameRateSetting::Rate(Rational::new(30_000, 1_001).unwrap()),
        ..sample_preset()
    };
    let plan = plan_with(&segments, &probe_with_audio(), &preset, valid_path_facts()).unwrap();
    // 1.25 s is 37.46 frames and 0.02 s is 0.5994 frames at 30000/1001.
    let frames: Vec<Option<u64>> = plan.segments.iter().map(|segment| segment.frames).collect();
    assert_eq!(frames, [Some(37), Some(1)]);
    assert_eq!(plan.expected_frames(), Some(38));
    let audio_only = plan_streams(
        ExportStreams::AudioOnly,
        &segments,
        &probe_with_audio(),
        &preset,
        valid_path_facts(),
    )
    .unwrap();
    assert!(audio_only
        .segments
        .iter()
        .all(|segment| segment.frames.is_none()));
}

#[test]
fn the_extent_changes_nothing_in_an_audio_only_plan_with_no_long_gap() {
    // An audio-only plan reads the extent only for a long gap at the In point (`long_gaps`).
    // The start at 0.3 s gives no long gap, so a source whose audio starts there and ends
    // inside the segment plans the same ticks and the same expected audio as a source whose
    // probe reports no extent.
    let segments = [seconds_boundary("0", "2")];
    let plan = |probe: &MediaProbe| {
        plan_streams(
            ExportStreams::AudioOnly,
            &segments,
            probe,
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap()
    };
    let late = plan(&probe_with_audio_extent(Some("0.3"), Some("1.2")));
    let unknown = plan(&probe_with_audio_extent(None, None));
    assert_eq!(late.segments, unknown.segments);
    assert_eq!(late.total_duration, unknown.total_duration);
    assert_eq!(late.audio, unknown.audio);
    assert_eq!(
        late.audio
            .expect("audio only plans audio")
            .expected_duration,
        decimal("2")
    );
}
