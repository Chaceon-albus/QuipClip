//! The rate, the layout, the gain and the silence of the planned audio.

use super::*;

// -- computation: the ADR 023 audio output format -------------------------------------

/// A probe with a 44100 Hz, six-channel audio stream at index 1: a rate that is not 48000
/// and a layout that is not stereo, so neither legacy value can pass for the source's own.
fn probe_with_44100_hz_surround_audio() -> MediaProbe {
    let mut probe = sample_probe();
    probe.video_time_base = Rational::new(1, 30_000).unwrap();
    probe.audio = Some(AudioProbe {
        index: 1,
        codec: Some("ac3".to_owned()),
        sample_rate: Some(44_100),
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
fn a_source_sample_rate_resolves_to_the_source_streams_own_rate() {
    // The graph must render a number, so `source` is resolved here rather than there. The
    // tick unit is untouched: it is the source rate whatever the preset asks for.
    let mut preset = sample_preset();
    preset.audio_sample_rate = AudioSampleRateSetting::Source;
    preset.audio_channels = AudioChannels::Source;
    let plan = plan_with(
        &[boundary(0, 1001)],
        &probe_with_44100_hz_surround_audio(),
        &preset,
        valid_path_facts(),
    )
    .unwrap();
    assert_eq!(
        plan.audio,
        Some(PlannedAudio {
            output_sample_rate: 44_100,
            output_channels: AudioChannels::Source,
            output_layout: None,
            channel_count: Some(6),
            // The silence of a source without audio would take the layout of the stream,
            // six channels without a plain name here.
            absent_layout: "6c".to_owned(),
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
    assert_eq!(plan.segments[0].audio_out_tick, Some(1471));
}

#[test]
fn a_fixed_sample_rate_and_channel_choice_reach_the_plan_and_leave_the_ticks_alone() {
    for (sample_rate, channels) in [
        (96_000, AudioChannels::Mono),
        (48_000, AudioChannels::Stereo),
        (8_000, AudioChannels::Source),
    ] {
        let mut preset = sample_preset();
        preset.audio_sample_rate = AudioSampleRateSetting::Fixed(sample_rate);
        preset.audio_channels = channels;
        let plan = plan_with(
            &[boundary(0, 1001)],
            &probe_with_44100_hz_surround_audio(),
            &preset,
            valid_path_facts(),
        )
        .unwrap();
        let audio = plan.audio.expect("the probe reports audio");
        assert_eq!(plan.sources[0].audio.as_ref().unwrap().sample_rate, 44_100);
        assert_eq!(audio.output_sample_rate, sample_rate);
        assert_eq!(audio.output_channels, channels);
        // Still 1471 at the source's 44100 Hz, not 1602 at 48000 or any other output rate.
        assert_eq!(plan.segments[0].audio_out_tick, Some(1471));
    }
}

#[test]
fn the_preset_audio_bitrate_is_copied_verbatim() {
    for bitrate in [None, Some(8), Some(320), Some(1536)] {
        let mut preset = sample_preset();
        preset.audio_bitrate = bitrate;
        let plan = plan_with(
            &[boundary(0, 1001)],
            &probe_with_44100_hz_surround_audio(),
            &preset,
            valid_path_facts(),
        )
        .unwrap();
        assert_eq!(
            plan.audio.expect("the probe reports audio").bitrate,
            bitrate
        );
    }
}

#[test]
fn a_preset_without_the_adr_023_keys_plans_the_legacy_48000_hz_stereo_output() {
    // What an older settings document deserializes to, planned against a source that is
    // neither 48000 Hz nor stereo: the output must still be 48000 Hz stereo with no bitrate,
    // which is what every export wrote before ADR 023.
    let legacy: Preset = serde_json::from_value(serde_json::json!({
        "id": "preset-1",
        "name": "Test preset",
        "container": "mp4",
        "videoEncoder": "libx264",
        "audioEncoder": "aac",
        "quality": {"kind": "crf", "value": 20},
        "resolution": "source",
        "frameRate": "source",
    }))
    .unwrap();
    let plan = plan_with(
        &[boundary(0, 1001)],
        &probe_with_44100_hz_surround_audio(),
        &legacy,
        valid_path_facts(),
    )
    .unwrap();
    let audio = plan.audio.expect("the probe reports audio");
    assert_eq!(audio.output_sample_rate, 48_000);
    assert_eq!(audio.output_channels, AudioChannels::Stereo);
    assert_eq!(audio.bitrate, None);
}

#[test]
fn a_negative_in_pts_yields_a_correctly_signed_seek_and_audio_tick() {
    // ADR 002 permits a source to start at a negative PTS (`Pts` holds the full signed
    // `i64` range), and ffprobe normalization accepts a negative `start_pts`. A segment's own
    // `in_pts` can therefore be negative too; this proves both derived values keep the
    // correct sign rather than, say, taking an absolute value.
    let mut probe = sample_probe();
    probe.video_time_base = Rational::new(1, 1).unwrap();
    probe.format_start_time = None;
    probe.audio = Some(AudioProbe {
        index: 0,
        codec: Some("aac".to_owned()),
        sample_rate: Some(2),
        channels: Some(1),
        start_time: None,
        duration: None,
        tagged_end: None,
        channel_layout: None,
        reported_packets: None,
        holds_no_packets: false,
        time_base: None,
    });
    // in_pts = -3s: seek = -3 - 0 - 5 margin = -8, clamps to None.
    // audio_in_tick = round(-3s * 2 Hz) = -6.
    let plan = plan_with(
        &[boundary(-3, 1)],
        &probe,
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap();
    assert_eq!(plan.segments[0].seek_seconds, None);
    assert_eq!(plan.segments[0].audio_in_tick, Some(-6));
}

// -- an audio stream that holds no packets -----------------------------------------------

#[test]
fn a_stream_without_packets_plans_silence_and_no_second_input() {
    let segments = [seconds_boundary("0", "1"), seconds_boundary("126", "127")];
    let plan = plan_with(
        &segments,
        &probe_with_empty_audio(),
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap();
    let audio = plan.audio.as_ref().unwrap();
    assert_eq!(
        plan.sources[0]
            .audio
            .as_ref()
            .unwrap()
            .silence_layout
            .as_deref(),
        Some("stereo")
    );
    // The ticks still give each chain its length, and the audio still runs for every segment.
    assert_eq!(plan.segments[1].audio_in_tick, Some(126 * 48_000));
    assert_eq!(plan.segments[1].audio_out_tick, Some(127 * 48_000));
    assert_eq!(audio.expected_duration, Rational::new(2, 1).unwrap());
    // The chains read no stream, so the plan is one process, while the same plan from a
    // stream with packets gives the audio its own process (ADR 043).
    assert!(!plan.separate_audio_process());
    let mut with_packets = probe_with_empty_audio();
    with_packets.audio.as_mut().unwrap().holds_no_packets = false;
    let with_packets = plan_with(
        &segments,
        &with_packets,
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap();
    assert!(with_packets.separate_audio_process());
}

#[test]
fn a_stream_without_packets_bounds_no_leading_silence() {
    // The reported start lies after the segment, but no chain fills in front of it.
    let mut probe = probe_with_audio_extent(Some("90"), Some("30"));
    probe.audio.as_mut().unwrap().holds_no_packets = true;
    plan_with(
        &[seconds_boundary("0", "80")],
        &probe,
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap();
}

#[test]
fn an_audio_only_export_of_a_stream_without_packets_has_no_audio() {
    let error = plan_streams(
        ExportStreams::AudioOnly,
        &[seconds_boundary("0", "1")],
        &probe_with_empty_audio(),
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap_err();
    assert_eq!(error, ExportErrorCode::SourceHasNoAudio);
    // A video-only export never reads the audio, so it plans as it would for any source.
    let plan = plan_streams(
        ExportStreams::VideoOnly,
        &[seconds_boundary("0", "1")],
        &probe_with_empty_audio(),
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap();
    assert!(plan.audio.is_none());
}

#[test]
fn a_stream_with_packets_plans_no_silence() {
    let plan = plan_with(
        &[seconds_boundary("0", "1")],
        &probe_with_audio(),
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap();
    assert!(plan.audio.is_some());
    assert_eq!(plan.sources[0].audio.as_ref().unwrap().silence_layout, None);
}

#[test]
fn the_audio_part_carries_the_gain_of_the_preset() {
    for gain in [0, -15, 200] {
        let preset = Preset {
            audio_gain_tenths_db: gain,
            ..sample_preset()
        };
        let plan = plan_with(
            &[seconds_boundary("0", "1")],
            &probe_with_audio(),
            &preset,
            valid_path_facts(),
        )
        .unwrap();
        assert_eq!(plan.audio.unwrap().gain_tenths_db, gain);
    }
}

#[test]
fn the_gain_of_the_request_replaces_the_gain_of_the_preset() {
    // ADR 061: the gain that the user adjusted, and the gain 0 of the measurement, replace
    // the gain of the preset. `None` keeps the gain of the preset.
    let preset = Preset {
        audio_gain_tenths_db: -10,
        ..sample_preset()
    };
    let segments = [seconds_boundary("0", "1")];
    let probe = probe_with_audio();
    let frames = AudioFrames::default();
    for (gain, planned) in [
        (None, -10),
        (Some(-37), -37),
        (Some(0), 0),
        (Some(200), 200),
    ] {
        let request = PlanRequest {
            sources: &[PlanSource {
                path: Path::new(SOURCE),
                probe: &probe,
                audio_frames: &frames,
                other_audio_config: false,
                pictures: &[],
            }],
            destination: Some(Path::new(DESTINATION)),
            segments: &segments,
            preset: &preset,
            streams: ExportStreams::VideoAndAudio,
            audio_mode: ExportAudioMode::Encode,
            audio_gain_tenths_db: gain,
        };
        let plan = build_plan(&request, inspect_from(valid_path_facts())).unwrap();
        assert_eq!(plan.audio.unwrap().gain_tenths_db, planned, "{gain:?}");
    }
}

#[test]
fn the_silence_takes_the_layout_of_the_preset_or_a_plain_layout_of_the_stream() {
    let layout_of = |channels: AudioChannels, layout: Option<&str>, count: Option<u32>| {
        let mut probe = probe_with_empty_audio();
        let audio = probe.audio.as_mut().unwrap();
        audio.channel_layout = layout.map(str::to_owned);
        audio.channels = count;
        let preset = Preset {
            audio_channels: channels,
            ..sample_preset()
        };
        plan_with(
            &[seconds_boundary("0", "1")],
            &probe,
            &preset,
            valid_path_facts(),
        )
        .unwrap()
        .sources[0]
            .audio
            .clone()
            .unwrap()
            .silence_layout
            .unwrap()
    };
    // A preset that names a layout gets it, whatever the stream reports.
    assert_eq!(
        layout_of(AudioChannels::Stereo, Some("5.1"), Some(6)),
        "stereo"
    );
    assert_eq!(layout_of(AudioChannels::Mono, Some("5.1"), Some(6)), "mono");
    // A preset that keeps the source layout gets a plain name of the stream.
    for layout in ["5.1(side)", "7.1(wide-side)", "FL+FR+LFE", "22.2"] {
        assert_eq!(
            layout_of(AudioChannels::Source, Some(layout), Some(6)),
            layout
        );
    }
    // Any other name gives the default layout of the channel count, and no count gives stereo.
    for layout in [
        "6 channels (FL+FR+FC+LFE+SL+SR)",
        "5.1:x",
        "5.1,anull",
        "FL+FR+FC+LFE+BL+BR+FLC+FRC+BC+SL+SR",
    ] {
        assert_eq!(
            layout_of(AudioChannels::Source, Some(layout), Some(6)),
            "6c",
            "{layout}"
        );
    }
    assert_eq!(layout_of(AudioChannels::Source, None, Some(3)), "3c");
    assert_eq!(layout_of(AudioChannels::Source, None, Some(8)), "8c");
    assert_eq!(layout_of(AudioChannels::Source, None, None), "stereo");
    // FFmpeg parses `<count>c` only for the counts that have a default layout.
    for count in [10, 16, 24, 64] {
        assert_eq!(
            layout_of(AudioChannels::Source, Some("unparsed name"), Some(count)),
            "stereo",
            "{count}"
        );
    }
}

#[test]
fn a_stream_without_packets_and_without_a_sample_rate_is_refused_as_before() {
    // An MPEG-TS stream without packets reports a rate of 0 (ADR 014 measurement 26). With
    // video, the rate is asked first, as for any stream without one. Without video, the stream
    // is no audio, which comes before its rate.
    let mut probe = probe_with_empty_audio();
    probe.audio.as_mut().unwrap().sample_rate = None;
    let refusal = |streams| {
        plan_streams(
            streams,
            &[seconds_boundary("0", "1")],
            &probe,
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap_err()
    };
    assert_eq!(
        refusal(ExportStreams::VideoAndAudio),
        ExportErrorCode::SourceAudioRateUnknown
    );
    assert_eq!(
        refusal(ExportStreams::AudioOnly),
        ExportErrorCode::SourceHasNoAudio
    );
}

// -- several sources (ADR 053) ----------------------------------------------------------

/// A read that found the formats of `parts` and no gap.
fn formats_read(parts: &[FormatPart<'_>]) -> AudioFrames {
    AudioFrames {
        formats: formats_of(parts),
        ..AudioFrames::default()
    }
}

#[test]
fn the_source_audio_format_is_the_highest_rate_and_the_widest_layout() {
    let preset = Preset {
        audio_sample_rate: AudioSampleRateSetting::Source,
        audio_channels: AudioChannels::Source,
        ..sample_preset()
    };
    let with_audio = |audio: Option<AudioProbe>| MediaProbe {
        audio,
        ..sample_probe()
    };
    let pieces = [
        piece(0, 0, 90_000),
        piece(1, 0, 90_000),
        piece(2, 0, 90_000),
    ];
    let audio_of = |probes: &[MediaProbe]| {
        plan_sources(
            ExportStreams::VideoAndAudio,
            probes,
            &pieces[..probes.len()],
            &preset,
        )
        .unwrap()
        .audio
        .unwrap()
    };

    // Different layouts: the closing `aformat` names the layout of the most channels, at
    // the highest rate, and a source without audio takes part in neither.
    let audio = audio_of(&[
        with_audio(Some(audio_stream(1, 44_100, 2, Some("stereo")))),
        with_audio(None),
        with_audio(Some(audio_stream(1, 48_000, 6, Some("5.1(side)")))),
    ]);
    assert_eq!(audio.output_sample_rate, 48_000);
    assert_eq!(audio.output_layout.as_deref(), Some("5.1(side)"));
    assert_eq!(audio.absent_layout, "5.1(side)");

    // One layout: no chain names it, as for one source, and the silence of a source
    // without audio takes it.
    let audio = audio_of(&[
        with_audio(Some(audio_stream(1, 32_000, 2, Some("stereo")))),
        with_audio(Some(audio_stream(1, 44_100, 2, Some("stereo")))),
        with_audio(None),
    ]);
    assert_eq!(audio.output_sample_rate, 44_100);
    assert_eq!(audio.output_layout, None);
    assert_eq!(audio.absent_layout, "stereo");

    // Equal counts: the source of the earlier piece wins, and a layout without a plain name
    // gives the default layout of its count.
    let audio = audio_of(&[
        with_audio(Some(audio_stream(
            1,
            48_000,
            6,
            Some("6 channels (FL+FR+FC+LFE+SL+SR)"),
        ))),
        with_audio(Some(audio_stream(1, 48_000, 6, Some("5.1")))),
    ]);
    assert_eq!(audio.output_layout.as_deref(), Some("6c"));

    // A stream without packets takes part, as a stream with packets does.
    let mut empty = audio_stream(1, 96_000, 8, Some("7.1"));
    empty.holds_no_packets = true;
    let plan = plan_sources(
        ExportStreams::VideoAndAudio,
        &[
            with_audio(Some(audio_stream(1, 48_000, 2, Some("stereo")))),
            with_audio(Some(empty)),
        ],
        &pieces[..2],
        &preset,
    )
    .unwrap();
    let audio = plan.audio.as_ref().unwrap();
    assert_eq!(audio.output_sample_rate, 96_000);
    assert_eq!(audio.output_layout.as_deref(), Some("7.1"));
    assert_eq!(
        plan.sources[1]
            .audio
            .as_ref()
            .unwrap()
            .silence_layout
            .as_deref(),
        Some("7.1")
    );

    // The preset's own values win.
    let fixed = plan_sources(
        ExportStreams::VideoAndAudio,
        &[
            with_audio(Some(audio_stream(1, 44_100, 2, Some("stereo")))),
            with_audio(Some(audio_stream(1, 48_000, 6, Some("5.1")))),
        ],
        &pieces[..2],
        &sample_preset(),
    )
    .unwrap();
    let audio = fixed.audio.as_ref().unwrap();
    assert_eq!(audio.output_sample_rate, 48_000);
    assert_eq!(audio.output_layout.as_deref(), Some("stereo"));
    // Each source keeps its own rate as the unit of its ticks.
    assert_eq!(fixed.sources[0].audio.as_ref().unwrap().sample_rate, 44_100);
    assert_eq!(fixed.segments[0].audio_out_tick, Some(44_100));
}

#[test]
fn the_channel_count_is_the_count_of_the_layout_that_each_chain_ends_in() {
    let with_audio = |audio: Option<AudioProbe>| MediaProbe {
        audio,
        ..sample_probe()
    };
    let pieces = [
        piece(0, 0, 90_000),
        piece(1, 0, 90_000),
        piece(2, 0, 90_000),
    ];
    let count_of = |channels: AudioChannels, probes: &[MediaProbe]| {
        let preset = Preset {
            audio_channels: channels,
            ..sample_preset()
        };
        let plan = plan_sources(
            ExportStreams::VideoAndAudio,
            probes,
            &pieces[..probes.len()],
            &preset,
        )
        .unwrap();
        plan.audio.unwrap().channel_count
    };
    let stream = |channels: Option<u32>, layout: Option<&str>| {
        let mut audio = audio_stream(1, 48_000, 2, layout);
        audio.channels = channels;
        with_audio(Some(audio))
    };
    let mono = stream(Some(1), Some("mono"));
    let stereo = stream(Some(2), Some("stereo"));
    let surround = stream(Some(6), Some("5.1(side)"));

    // The preset names the layout.
    assert_eq!(
        count_of(AudioChannels::Mono, std::slice::from_ref(&surround)),
        Some(1)
    );
    assert_eq!(
        count_of(AudioChannels::Stereo, std::slice::from_ref(&mono)),
        Some(2)
    );
    // One shared layout: its count.
    assert_eq!(
        count_of(AudioChannels::Source, std::slice::from_ref(&mono)),
        Some(1)
    );
    assert_eq!(
        count_of(AudioChannels::Source, &[surround.clone(), surround.clone()]),
        Some(6)
    );
    // Layouts that differ: the count of the widest, which the closing `aformat` names.
    assert_eq!(
        count_of(
            AudioChannels::Source,
            &[mono.clone(), stereo.clone(), with_audio(None)]
        ),
        Some(2)
    );
    assert_eq!(
        count_of(AudioChannels::Source, &[stereo.clone(), surround.clone()]),
        Some(6)
    );
    // A layout without a plain name takes `<count>c`, and above 8 channels stereo.
    assert_eq!(
        count_of(
            AudioChannels::Source,
            &[
                mono.clone(),
                stream(Some(6), Some("6 channels (FL+FR+FC+LFE+SL+SR)"))
            ]
        ),
        Some(6)
    );
    assert_eq!(
        count_of(
            AudioChannels::Source,
            &[
                mono.clone(),
                stream(Some(10), Some("10 channels (FL+FR+...)"))
            ]
        ),
        Some(2)
    );
    // A stream whose count ffprobe does not report counts as no channel.
    assert_eq!(
        count_of(
            AudioChannels::Source,
            &[mono.clone(), stream(None, Some("stereo"))]
        ),
        Some(1)
    );
    // A plain name whose count ffprobe does not report, and one shared layout without a
    // count: the plan does not give the count.
    assert_eq!(
        count_of(
            AudioChannels::Source,
            &[stream(None, Some("quad")), stream(None, None)]
        ),
        None
    );
    assert_eq!(count_of(AudioChannels::Source, &[stream(None, None)]), None);
}

/// What the plan of a video export says about the layout: the name at the end of each chain,
/// the layout of the silence of a source without audio, and the count of channels.
fn layout_of_plan(
    channels: AudioChannels,
    sources: &[(&MediaProbe, &AudioFrames)],
    pieces: &[SegmentBoundary],
) -> (Option<String>, String, Option<u32>) {
    let preset = Preset {
        audio_channels: channels,
        ..sample_preset()
    };
    let probes: Vec<MediaProbe> = sources.iter().map(|(probe, _)| (*probe).clone()).collect();
    let frames: Vec<AudioFrames> = sources.iter().map(|(_, read)| (*read).clone()).collect();
    let streams = ExportStreams::VideoAndAudio;
    let plan = plan_sources_reading(streams, &probes, &frames, pieces, &preset).unwrap();
    let audio = plan.audio.unwrap();
    (
        audio.output_layout,
        audio.absent_layout,
        audio.channel_count,
    )
}

#[test]
fn the_layout_of_one_source_is_the_widest_one_of_its_marked_parts() {
    let stereo = source_with(48_000, 2, Some("stereo"));
    // The layout changes at 50 s, and the audio ends at 100 s.
    let wider = formats_read(&[(0, 500, STEREO, 100), (500, 1000, SURROUND, 100)]);
    let (in_front, behind) = (seconds_piece(0, 10, 15), seconds_piece(0, 60, 65));
    let across = seconds_piece(0, 45, 55);
    let without_a_frame = seconds_piece(0, 150, 155);
    for (pieces, layout, absent, count) in [
        // The marked parts hold one layout, so no chain names it. The list also holds the other
        // one in front of the last two pieces, but the graph in front names the layout.
        (&[in_front][..], None, "stereo", Some(2)),
        (&[behind], None, "5.1(side)", Some(6)),
        (&[without_a_frame], None, "stereo", Some(2)),
        // Two layouts, in two pieces in both orders and in one piece.
        (&[in_front, behind], Some("5.1(side)"), "5.1(side)", Some(6)),
        (&[behind, in_front], Some("5.1(side)"), "5.1(side)", Some(6)),
        (&[across], Some("5.1(side)"), "5.1(side)", Some(6)),
    ] {
        let found = layout_of_plan(AudioChannels::Source, &[(&stereo, &wider)], pieces);
        let expected = (layout.map(str::to_owned), absent.to_owned(), count);
        assert_eq!(found, expected, "{pieces:?}");
        // The preset names the layout of each chain.
        let found = layout_of_plan(AudioChannels::Mono, &[(&stereo, &wider)], pieces);
        let expected = (Some("mono".to_owned()), "mono".to_owned(), Some(1));
        assert_eq!(found, expected, "{pieces:?}");
    }
}

#[test]
fn a_source_whose_marked_parts_lie_behind_a_change_has_the_layout_behind_it() {
    // Both probes report stereo. The first source is mono from 50 s on.
    let stereo = source_with(48_000, 2, Some("stereo"));
    let narrower = formats_read(&[(0, 500, STEREO, 100), (500, 1000, MONO, 100)]);
    let one_format = formats_read(&[(0, 1000, STEREO, 100)]);
    let reads = [(&stereo, &narrower), (&stereo, &one_format)];
    let named = (Some("stereo".to_owned()), "stereo".to_owned(), Some(2));
    let not_named = (None, "stereo".to_owned(), Some(2));
    let layout = |sources: &[(&MediaProbe, &AudioFrames)], pieces: &[SegmentBoundary]| {
        layout_of_plan(AudioChannels::Source, sources, pieces)
    };
    // The mono part beside the stereo source, in both orders.
    assert_eq!(
        layout(
            &reads,
            &[seconds_piece(0, 60, 65), seconds_piece(1, 10, 15)]
        ),
        named
    );
    assert_eq!(
        layout(
            &[reads[1], reads[0]],
            &[seconds_piece(0, 10, 15), seconds_piece(1, 60, 65)]
        ),
        named
    );
    // The stereo part of the same source beside it, and two sources without a list.
    let in_front = [seconds_piece(0, 10, 15), seconds_piece(1, 10, 15)];
    assert_eq!(layout(&reads, &in_front), not_named);
    let unread = AudioFrames::default();
    assert_eq!(
        layout(&[(&stereo, &unread), (&stereo, &unread)], &in_front),
        not_named
    );
    // A piece of another source says nothing about the layout of this one.
    let of_the_other = [
        seconds_piece(0, 10, 15),
        seconds_piece(1, 60, 65),
        seconds_piece(1, 10, 15),
    ];
    assert_eq!(layout(&reads, &of_the_other), not_named);
}

#[test]
fn the_silence_has_the_layout_of_the_marked_parts() {
    let stereo = source_with(48_000, 2, Some("stereo"));
    let surround = formats_read(&[(0, 500, STEREO, 100), (500, 1000, SURROUND, 100)]);
    // A source without an audio stream, and one whose stream holds no packets.
    let mut empty = source_with(48_000, 2, Some("stereo"));
    empty.audio.as_mut().unwrap().holds_no_packets = true;
    let preset = Preset {
        audio_channels: AudioChannels::Source,
        ..sample_preset()
    };
    let plan = plan_sources_reading(
        ExportStreams::VideoAndAudio,
        &[stereo, sample_probe(), empty],
        &[surround, AudioFrames::default(), AudioFrames::default()],
        &[
            seconds_piece(0, 60, 65),
            seconds_piece(1, 0, 5),
            seconds_piece(2, 0, 5),
        ],
        &preset,
    )
    .unwrap();
    let audio = plan.audio.as_ref().unwrap();
    assert_eq!(audio.absent_layout, "5.1(side)");
    // The empty stream keeps the layout of its probe, so the two sources differ, and each chain
    // names the wider layout.
    let of_the_empty = plan.sources[2].audio.as_ref().unwrap();
    assert_eq!(of_the_empty.silence_layout.as_deref(), Some("stereo"));
    assert_eq!(audio.output_layout.as_deref(), Some("5.1(side)"));
}

#[test]
fn a_list_of_one_format_changes_nothing_in_a_plan() {
    // Sources whose list has the format of the probe, and one whose probe knows no layout.
    let two = [
        source_with(48_000, 2, Some("stereo")),
        source_with(48_000, 6, Some("5.1(side)")),
    ];
    let same = [source_with(48_000, 2, Some("stereo")), sample_probe()];
    let unknown = [source_with(48_000, 2, None), source_with(48_000, 2, None)];
    let stereo = formats_read(&[(0, 1000, STEREO, 100)]);
    let surround = formats_read(&[(0, 1000, SURROUND, 100)]);
    let none = AudioFrames::default();
    let pieces = [
        seconds_piece(0, 10, 15),
        seconds_piece(1, 10, 15),
        seconds_piece(0, 40, 45),
    ];
    for (probes, frames) in [
        (&two, [stereo.clone(), surround]),
        (&same, [stereo.clone(), none.clone()]),
        (&unknown, [stereo.clone(), stereo]),
    ] {
        for channels in [
            AudioChannels::Source,
            AudioChannels::Stereo,
            AudioChannels::Mono,
        ] {
            let preset = Preset {
                audio_channels: channels,
                ..sample_preset()
            };
            for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
                let plan = |frames: &[AudioFrames]| {
                    plan_sources_reading(streams, probes, frames, &pieces, &preset).unwrap()
                };
                assert_eq!(plan(&frames), plan(&[none.clone(), none.clone()]));
            }
        }
    }
}

#[test]
fn the_channel_count_is_known_only_when_the_first_frame_has_the_layout_of_the_plan() {
    // The probe reports stereo at the start of an FLV, and the slice has another configuration.
    let probe = source_with(48_000, 2, Some("stereo"));
    let mono = formats_read(&[(0, 1000, MONO, 100)]);
    let unread = AudioFrames::default();
    let pieces = [seconds_piece(0, 60, 65)];
    let count_with = |probe, channels, frames: &AudioFrames, other_audio_config| {
        let source = PlanSource {
            path: Path::new(SOURCE),
            probe,
            audio_frames: frames,
            other_audio_config,
            pictures: &[],
        };
        let preset = Preset {
            audio_channels: channels,
            ..sample_preset()
        };
        let request = PlanRequest {
            sources: &[source],
            destination: None,
            preset: &preset,
            segments: &pieces,
            streams: ExportStreams::AudioOnly,
            audio_mode: ExportAudioMode::Encode,
            audio_gain_tenths_db: None,
        };
        let (audio, _) = plan_audio(&request).unwrap();
        audio.channel_count
    };
    let count = |channels, frames: &AudioFrames, other_audio_config| {
        count_with(&probe, channels, frames, other_audio_config)
    };
    let source = AudioChannels::Source;
    assert_eq!(count(source, &unread, false), Some(2));
    assert_eq!(count(source, &unread, true), None);
    assert_eq!(count(source, &mono, true), Some(1));
    assert_eq!(count(source, &mono, false), Some(1));
    // The audio changes to mono in front of the segment, or behind it. The graph in front names
    // the layout of the plan, and all audio of the input goes through it.
    let in_front = formats_read(&[(480, 550, STEREO, 100), (550, 770, MONO, 100)]);
    assert_eq!(count(source, &in_front, false), Some(1));
    assert_eq!(count(source, &in_front, true), Some(1));
    let behind = formats_read(&[(430, 650, STEREO, 100), (650, 770, MONO, 100)]);
    assert_eq!(count(source, &behind, false), Some(2));
    // The graph names no layout without a plain name. The input also decodes the audio in front
    // of the segment, and the output keeps the layout of the first frame.
    let four = ("fltp", "4 channels (FL+FR+LFE+TC)", 4);
    let to_four = formats_read(&[(480, 550, STEREO, 100), (550, 770, four, 100)]);
    assert_eq!(count(source, &to_four, false), None);
    // The mono audio ends in front of the segment. So the plan keeps the stereo of the probe,
    // but the first frame of the output is in mono.
    let ended = formats_read(&[(480, 560, MONO, 100)]);
    assert_eq!(count(source, &ended, true), None);
    assert_eq!(count(source, &ended, false), None);
    // The stereo audio ends there, so all of it has the layout of the plan. A value that is not
    // known makes no difference.
    let ended = formats_read(&[(480, 560, STEREO, 100)]);
    assert_eq!(count(source, &ended, true), Some(2));
    let without_a_name = source_with(48_000, 2, None);
    assert_eq!(count_with(&without_a_name, source, &ended, true), Some(2));
    // The list has audio only behind the segment, so it says nothing about the first frame.
    let later = formats_read(&[(700, 770, STEREO, 100)]);
    assert_eq!(count(source, &later, true), None);
    assert_eq!(count(source, &later, false), Some(2));
    // The preset names the layout of each chain, so the slice changes nothing.
    assert_eq!(count(AudioChannels::Stereo, &unread, true), Some(2));
    assert_eq!(count(AudioChannels::Mono, &in_front, true), Some(1));

    // Each source counts, whatever its place is. A job without the graphs in front does not
    // know the count of a source with a change in front of its segment.
    let whole = formats_read(&[(480, 770, STEREO, 100)]);
    let changed = formats_read(&[(480, 550, MONO, 100), (550, 770, STEREO, 100)]);
    let pieces = [seconds_piece(0, 60, 65), seconds_piece(1, 60, 65)];
    let preset = Preset {
        audio_channels: source,
        ..sample_preset()
    };
    for (frames, without_graphs) in [
        ([&whole, &whole], Some(2)),
        ([&changed, &whole], None),
        ([&whole, &changed], None),
    ] {
        let mut plan = plan_sources_reading(
            ExportStreams::AudioOnly,
            &[probe.clone(), probe.clone()],
            &frames.map(Clone::clone),
            &pieces,
            &preset,
        )
        .unwrap();
        let count = |plan: &ExportPlan| plan.audio.as_ref().unwrap().channel_count;
        assert_eq!(plan.audio.as_ref().unwrap().output_layout, None);
        assert_eq!(count(&plan), Some(2));
        plan.leave_out_front_graphs();
        assert_eq!(count(&plan), without_graphs);
    }
}

#[test]
fn a_source_without_audio_gets_silence_of_its_length_at_the_output_rate() {
    // 50 ticks of 1/90000 s at 44100 Hz are 24.5 samples, which round away from zero to 25.
    // A piece of 1 s is 44100 of them. Its ticks run from 0, so their difference is the
    // length.
    let preset = Preset {
        audio_sample_rate: AudioSampleRateSetting::Fixed(44_100),
        ..sample_preset()
    };
    let mut with_audio = sample_probe();
    with_audio.audio = Some(audio_stream(1, 48_000, 2, Some("stereo")));
    let pieces = [
        piece(1, 1_000, 1_050),
        piece(0, 0, 90_000),
        piece(1, 90_000, 180_000),
    ];
    let plan = plan_sources(
        ExportStreams::VideoAndAudio,
        &[with_audio, sample_probe()],
        &pieces,
        &preset,
    );
    // The pieces name source 1 first, but a request names its sources in the order of their
    // first piece; this one does not, which `build_plan` accepts.
    let plan = plan.unwrap();
    let ticks: Vec<(Option<i64>, Option<i64>)> = plan
        .segments
        .iter()
        .map(|piece| (piece.audio_in_tick, piece.audio_out_tick))
        .collect();
    assert_eq!(
        ticks,
        vec![
            (Some(0), Some(25)),
            (Some(0), Some(48_000)),
            (Some(0), Some(44_100)),
        ]
    );
    assert_eq!(plan.audio_tick_rate(0), Some(44_100));
    assert_eq!(plan.audio_tick_rate(1), Some(48_000));
    assert_eq!(plan.sources[1].audio, None);
    // One piece reads a stream, so the audio has its own process (ADR 043).
    assert!(plan.reads_audio_stream());
    assert!(plan.separate_audio_process());
    assert!(!plan.piece_reads_audio(0));
    assert!(plan.piece_reads_audio(1));
}

#[test]
fn the_audio_of_sources_without_packets_or_without_audio_is_written_or_refused() {
    let mut empty = sample_probe();
    empty.audio = Some(AudioProbe {
        holds_no_packets: true,
        ..audio_stream(1, 48_000, 2, Some("stereo"))
    });
    let mut with_audio = sample_probe();
    with_audio.audio = Some(audio_stream(1, 48_000, 2, Some("stereo")));
    let pieces = [piece(0, 0, 90_000), piece(1, 0, 90_000)];

    // No source has an audio stream: no audio is written, and an audio-only export of
    // streams without packets is refused.
    let plan = plan_sources(
        ExportStreams::VideoAndAudio,
        &[sample_probe(), sample_probe()],
        &pieces,
        &sample_preset(),
    )
    .unwrap();
    assert_eq!(plan.audio, None);
    assert_eq!(
        plan_sources(
            ExportStreams::AudioOnly,
            &[sample_probe(), empty.clone()],
            &pieces,
            &sample_preset(),
        )
        .unwrap_err(),
        ExportErrorCode::SourceHasNoAudio
    );
    // A stream without packets beside a source without audio writes silence in one process.
    let plan = plan_sources(
        ExportStreams::VideoAndAudio,
        &[sample_probe(), empty],
        &pieces,
        &sample_preset(),
    )
    .unwrap();
    assert!(plan.audio.is_some());
    assert!(!plan.separate_audio_process());
    // An audio-only export of a source with audio and one without writes both.
    let plan = plan_sources(
        ExportStreams::AudioOnly,
        &[sample_probe(), with_audio],
        &pieces,
        &sample_preset(),
    )
    .unwrap();
    assert_eq!(
        plan.audio.unwrap().expected_duration,
        Rational::new(2, 1).unwrap()
    );
    // A source with an audio stream of no rate is refused, whichever source it is.
    let mut unknown = sample_probe();
    unknown.audio = Some(AudioProbe {
        sample_rate: None,
        ..audio_stream(1, 48_000, 2, None)
    });
    assert_eq!(
        plan_sources(
            ExportStreams::VideoAndAudio,
            &[sample_probe(), unknown],
            &pieces,
            &sample_preset(),
        )
        .unwrap_err(),
        ExportErrorCode::SourceAudioRateUnknown
    );
}

#[test]
fn a_silence_of_another_name_than_the_shared_layout_is_named_in_the_closing_format() {
    // Streams that share a layout without a plain name, beside a source without audio or a
    // stream without packets: the silence takes `6c`, so every chain names `6c`, and
    // `concat` does not choose between two layouts.
    let preset = Preset {
        audio_sample_rate: AudioSampleRateSetting::Source,
        audio_channels: AudioChannels::Source,
        ..sample_preset()
    };
    let custom = Some("6 channels (FL+FR+FC+LFE+SL+SR)");
    let with_audio = |audio: Option<AudioProbe>| MediaProbe {
        audio,
        ..sample_probe()
    };
    let pieces = [piece(0, 0, 90_000), piece(1, 0, 90_000)];
    let layout_of = |second: Option<AudioProbe>| {
        plan_sources(
            ExportStreams::VideoAndAudio,
            &[
                with_audio(Some(audio_stream(1, 48_000, 6, custom))),
                with_audio(second),
            ],
            &pieces,
            &preset,
        )
        .unwrap()
        .audio
        .unwrap()
        .output_layout
    };
    assert_eq!(layout_of(None).as_deref(), Some("6c"));
    let mut empty = audio_stream(1, 48_000, 6, custom);
    empty.holds_no_packets = true;
    assert_eq!(layout_of(Some(empty)).as_deref(), Some("6c"));
    // Two streams of that layout, read both, need no name: no silence meets them.
    assert_eq!(layout_of(Some(audio_stream(1, 48_000, 6, custom))), None);
    // A plain shared name is the name of the silence too.
    let plan = plan_sources(
        ExportStreams::VideoAndAudio,
        &[
            with_audio(Some(audio_stream(1, 48_000, 6, Some("5.1")))),
            with_audio(None),
        ],
        &pieces,
        &preset,
    )
    .unwrap();
    assert_eq!(plan.audio.unwrap().output_layout, None);
    // One source of that layout whose stream holds no packets names none, as before.
    let mut alone = audio_stream(1, 48_000, 6, custom);
    alone.holds_no_packets = true;
    let plan = plan_sources(
        ExportStreams::VideoAndAudio,
        &[with_audio(Some(alone))],
        &pieces[..1],
        &preset,
    )
    .unwrap();
    assert_eq!(plan.audio.unwrap().output_layout, None);
}
