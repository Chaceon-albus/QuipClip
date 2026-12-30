//! The fields that the parser takes from an answer about a source or an output.

use super::*;

#[test]
fn parses_source_pts_metadata_without_synthesizing_frames() {
    let probe = parse_value(base_probe()).unwrap();
    assert_eq!(probe.video_stream_index, 2);
    assert_eq!(probe.video_time_base, Rational::new(1, 90_000).unwrap());
    assert_eq!(probe.video_start_pts, Some(Pts::new(-1800)));
    assert_eq!(
        probe.video_duration_ticks,
        Some(TickCount::new(900_000).unwrap())
    );
    assert_eq!(probe.reported_frame_count, None);
    assert_eq!(
        probe.avg_frame_rate,
        Some(Rational::new(30_000, 1001).unwrap())
    );
    assert_eq!(probe.approximate_duration_seconds, Some(10.01));
}

#[test]
fn missing_start_pts_duration_ticks_and_frame_metadata_remain_playable() {
    let mut value = base_probe();
    for field in [
        "start_pts",
        "duration_ts",
        "duration",
        "nb_frames",
        "avg_frame_rate",
        "r_frame_rate",
    ] {
        value["streams"][0].as_object_mut().unwrap().remove(field);
    }
    value["format"].as_object_mut().unwrap().remove("duration");
    let probe = parse_value(value).unwrap();
    assert_eq!(probe.video_start_pts, None);
    assert_eq!(probe.video_duration_ticks, None);
    assert_eq!(probe.approximate_duration_seconds, None);
    assert_eq!(probe.avg_frame_rate, None);
    assert_eq!(probe.r_frame_rate, None);
    assert_eq!(probe.reported_frame_count, None);
}

#[test]
fn invalid_optional_rates_and_durations_become_unavailable() {
    let mut value = base_probe();
    value["streams"][0]["avg_frame_rate"] = serde_json::json!("0/0");
    value["streams"][0]["r_frame_rate"] = serde_json::json!("broken");
    value["streams"][0]["duration"] = serde_json::json!("NaN");
    value["format"]["duration"] = serde_json::json!("-1");
    let probe = parse_value(value).unwrap();
    assert_eq!(probe.avg_frame_rate, None);
    assert_eq!(probe.r_frame_rate, None);
    assert_eq!(probe.approximate_duration_seconds, None);
}

#[test]
fn invalid_stream_duration_falls_back_to_valid_format_duration() {
    let mut value = base_probe();
    value["streams"][0]["duration"] = serde_json::json!("-1");
    value["format"]["duration"] = serde_json::json!("10.02");
    // The fixture gives no container start, so no lead comes off.
    assert_eq!(
        parse_value(value).unwrap().approximate_duration_seconds,
        Some(10.02)
    );
}

#[test]
fn the_format_duration_fallback_counts_from_the_first_video_frame() {
    // An MP4-shaped probe whose audio starts 23 ms before its video: the fallback is shorter
    // than format.duration by exactly the lead of the video start over the container start.
    let mut value = base_probe();
    value["streams"][0]
        .as_object_mut()
        .unwrap()
        .remove("duration");
    value["streams"][0]["start_pts"] = serde_json::json!("6030");
    value["format"]["duration"] = serde_json::json!("10.02");
    value["format"]["start_time"] = serde_json::json!("0.044000");
    let probe = parse_value(value).unwrap();
    let expected = 10.02 - (6030.0 / 90_000.0 - 0.044);
    let actual = probe.approximate_duration_seconds.unwrap();
    assert!(
        (actual - expected).abs() < 1e-9,
        "{actual} against {expected}"
    );
}

#[test]
fn a_matroska_duration_is_the_end_timestamp_less_the_video_start() {
    // ADR 046 measurement 16: an MKV that starts at 1234.567 s reports 1354.588.
    let mut value = base_probe();
    value["streams"][0]
        .as_object_mut()
        .unwrap()
        .remove("duration");
    value["streams"][0]["time_base"] = serde_json::json!("1/1000");
    value["streams"][0]["start_pts"] = serde_json::json!("1234567");
    value["format"]["format_name"] = serde_json::json!("matroska,webm");
    value["format"]["duration"] = serde_json::json!("1354.588000");
    value["format"]["start_time"] = serde_json::json!("1234.567000");
    let actual = parse_value(value)
        .unwrap()
        .approximate_duration_seconds
        .unwrap();
    assert!((actual - 120.021).abs() < 1e-9, "{actual}");
}

#[test]
fn an_flv_takes_its_length_from_the_tags_and_its_rate_from_r_frame_rate() {
    // live.flv of the test of 2026-10-17: video from 1234.588 s to a last frame at
    // 1354.555 s at 30 fps, and ffprobe's format.duration is the end timestamp.
    let mut probe = flv_probe();
    correct_flv_probe(
        &mut probe,
        Some(crate::flv::locate::Extent {
            first_video_pts: Some(1_234_588),
            last_video_pts: Some(1_354_555),
        }),
    );
    assert_eq!(probe.avg_frame_rate, Some(Rational::new(30, 1).unwrap()));
    let length = probe.approximate_duration_seconds.unwrap();
    assert!((length - (119.967 + 1.0 / 30.0)).abs() < 1e-9, "{length}");
}

#[test]
fn the_flv_rate_rule_needs_only_the_probe_and_keeps_a_rate_more_than_2_percent_away() {
    // 989/33 and 1000/33 are the measured averages of 30 fps files; 2943/100 lies 1.9 % below
    // 30 and 2937/100 lies 2.1 % below it.
    for (average, real, expected) in [
        ("989/33", "30/1", "30/1"),
        ("1000/33", "30/1", "30/1"),
        ("989/33", "30000/1001", "30000/1001"),
        ("2943/100", "30/1", "30/1"),
        ("2937/100", "30/1", "2937/100"),
        ("25/1", "30/1", "25/1"),
    ] {
        let mut value = base_probe();
        value["format"]["format_name"] = serde_json::json!("flv");
        value["streams"][0]["avg_frame_rate"] = serde_json::json!(average);
        value["streams"][0]["r_frame_rate"] = serde_json::json!(real);
        let probe = parse_value(value).unwrap();
        assert_eq!(
            probe.avg_frame_rate,
            Rational::from_ffprobe(expected),
            "average {average} against {real}"
        );
    }
    // Another container keeps both rates as ffprobe gives them.
    let mut value = base_probe();
    value["streams"][0]["avg_frame_rate"] = serde_json::json!("989/33");
    let probe = parse_value(value).unwrap();
    assert_eq!(probe.avg_frame_rate, Rational::from_ffprobe("989/33"));
}

#[test]
fn an_flv_without_metadata_reads_its_end_timestamp_as_a_length_from_the_video_start() {
    // When the reader cannot read the file, the probe still takes the video start off the
    // end timestamp that ffprobe reports.
    let mut probe = flv_probe();
    let length = probe.approximate_duration_seconds.unwrap();
    assert!((length - (1354.488 - 1234.588)).abs() < 1e-9, "{length}");
    correct_flv_probe(&mut probe, None);
    assert_eq!(probe.approximate_duration_seconds, Some(length));
}

#[test]
fn a_length_that_the_tags_put_below_zero_keeps_the_probe() {
    let mut probe = flv_probe();
    let before = probe.approximate_duration_seconds;
    correct_flv_probe(
        &mut probe,
        Some(crate::flv::locate::Extent {
            first_video_pts: Some(1_234_588),
            last_video_pts: Some(1_000),
        }),
    );
    assert_eq!(probe.approximate_duration_seconds, before);
}

#[test]
fn the_tag_length_converts_a_start_in_another_time_base() {
    let mut probe = flv_probe();
    probe.video_time_base = Rational::new(1, 90_000).unwrap();
    probe.video_start_pts = Some(Pts::new(90_000));
    correct_flv_probe(
        &mut probe,
        Some(crate::flv::locate::Extent {
            first_video_pts: None,
            last_video_pts: Some(11_000),
        }),
    );
    let length = probe.approximate_duration_seconds.unwrap();
    assert!((length - (10.0 + 1.0 / 30.0)).abs() < 1e-9, "{length}");
}

#[test]
fn the_flv_correction_reads_the_tags_of_a_real_file() {
    let recording =
        crate::flv::test_support::recording(&crate::flv::test_support::RecordingOptions {
            seconds: 20,
            ..Default::default()
        });
    let dir = crate::flv::test_support::TestDirectory::new();
    let path = dir.path.join("source.flv");
    std::fs::write(&path, &recording.bytes).unwrap();
    let mut probe = flv_probe();
    probe.video_start_pts = Some(Pts::new(67));
    let extent = correct_flv_file(&mut probe, &path, u64::MAX);
    let last = recording.frames.iter().map(|f| f.2).max().unwrap();
    let expected = (last as f64 + 1000.0 / 30.0 - 67.0) / 1000.0;
    let length = probe.approximate_duration_seconds.unwrap();
    assert!(
        (length - expected).abs() < 1e-9,
        "{length} against {expected}"
    );
    // 30 fps in the 1/1000 of an FLV is 33.33 ticks, rounded up to 34. The correction gives
    // the extent and reads no end of its own; the import takes it from the extent.
    assert_eq!(probe.video_end_pts, None);
    let extent = extent.unwrap();
    assert_eq!(extent.last_video_pts, Some(last));
    assert_eq!(flv_video_end(&probe, last), Some(Pts::new(last + 34)));
    // A file with another signature keeps the probe.
    let other = dir.path.join("other.flv");
    std::fs::write(&other, b"not an flv").unwrap();
    let mut probe = flv_probe();
    let before = probe.approximate_duration_seconds;
    correct_flv_file(&mut probe, &other, u64::MAX);
    assert_eq!(probe.approximate_duration_seconds, before);

    // Within a size, the tags give the extent of the file cut at that size, as the import of
    // a recording that a recorder still writes reads it (ADR 058).
    let size = recording.bytes.len() / 2;
    let cut = dir.path.join("cut.flv");
    std::fs::write(&cut, &recording.bytes[..size]).unwrap();
    let mut within_probe = flv_probe();
    let within = correct_flv_file(&mut within_probe, &path, size as u64).unwrap();
    let mut cut_probe = flv_probe();
    let of_cut = correct_flv_file(&mut cut_probe, &cut, u64::MAX).unwrap();
    assert_eq!(within, of_cut);
    assert!(within.last_video_pts < Some(last));
    assert_eq!(
        within_probe.approximate_duration_seconds,
        cut_probe.approximate_duration_seconds
    );
}

#[test]
fn the_video_start_comes_from_a_numeric_start_pts_or_from_start_time() {
    let mut value = base_probe();
    value["streams"][0]
        .as_object_mut()
        .unwrap()
        .remove("duration");
    value["streams"][0]["start_pts"] = serde_json::json!(6030);
    value["format"]["duration"] = serde_json::json!("10.02");
    value["format"]["start_time"] = serde_json::json!("0.044000");
    let numeric = parse_value(value.clone()).unwrap();
    assert_eq!(numeric.video_start_pts, Some(Pts::new(6030)));
    let expected = 10.02 - (6030.0 / 90_000.0 - 0.044);
    assert!((numeric.approximate_duration_seconds.unwrap() - expected).abs() < 1e-9);

    value["streams"][0]
        .as_object_mut()
        .unwrap()
        .remove("start_pts");
    value["streams"][0]["start_time"] = serde_json::json!("0.067000");
    let from_text = parse_value(value).unwrap();
    let expected = 10.02 - (0.067 - 0.044);
    assert!((from_text.approximate_duration_seconds.unwrap() - expected).abs() < 1e-9);
}

#[test]
fn a_video_that_starts_before_the_container_takes_nothing_off() {
    let mut value = base_probe();
    value["streams"][0]
        .as_object_mut()
        .unwrap()
        .remove("duration");
    value["format"]["duration"] = serde_json::json!("10.02");
    value["format"]["start_time"] = serde_json::json!("0.500000");
    // The fixture video starts at -1800/90000 s, before the container start.
    assert_eq!(
        parse_value(value).unwrap().approximate_duration_seconds,
        Some(10.02)
    );
}

#[test]
fn a_matroska_length_with_a_large_start_falls_back_to_the_lead() {
    // An MKV whose Duration is a length, as another muxer writes it, starting at 1000 s.
    let mut value = base_probe();
    value["streams"][0]
        .as_object_mut()
        .unwrap()
        .remove("duration");
    value["streams"][0]["time_base"] = serde_json::json!("1/1000");
    value["streams"][0]["start_pts"] = serde_json::json!("1000033");
    value["format"]["format_name"] = serde_json::json!("matroska,webm");
    value["format"]["duration"] = serde_json::json!("120.000000");
    value["format"]["start_time"] = serde_json::json!("1000.000000");
    let length = parse_value(value)
        .unwrap()
        .approximate_duration_seconds
        .unwrap();
    assert!((length - (120.0 - 0.033)).abs() < 1e-9, "{length}");
}

#[test]
fn a_matroska_without_a_video_start_takes_the_container_start_off() {
    let mut value = base_probe();
    value["streams"][0]
        .as_object_mut()
        .unwrap()
        .remove("duration");
    value["streams"][0]
        .as_object_mut()
        .unwrap()
        .remove("start_pts");
    value["format"]["format_name"] = serde_json::json!("matroska,webm");
    value["format"]["duration"] = serde_json::json!("1354.588000");
    value["format"]["start_time"] = serde_json::json!("1234.567000");
    let length = parse_value(value)
        .unwrap()
        .approximate_duration_seconds
        .unwrap();
    assert!((length - 120.021).abs() < 1e-9, "{length}");
}

#[test]
fn infers_bit_depth_from_pixel_format_when_numeric_depth_is_missing_or_zero() {
    for (numeric_depth, pixel_format, expected) in [
        (None, "yuv420p10le", Some(10)),
        (Some("0"), "p012le", Some(12)),
        (None, "rgb48le", Some(16)),
        (None, "yuv420p", Some(8)),
        (None, "unknown", None),
    ] {
        let mut value = base_probe();
        value["streams"][0]["pix_fmt"] = serde_json::json!(pixel_format);
        match numeric_depth {
            Some(depth) => {
                value["streams"][0]["bits_per_raw_sample"] = serde_json::json!(depth);
            }
            None => {
                value["streams"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("bits_per_raw_sample");
            }
        }
        assert_eq!(parse_value(value).unwrap().bit_depth, expected);
    }
}

#[test]
fn explicit_positive_bit_depth_takes_precedence_over_pixel_format() {
    let mut value = base_probe();
    value["streams"][0]["bits_per_raw_sample"] = serde_json::json!("12");
    value["streams"][0]["pix_fmt"] = serde_json::json!("yuv420p10le");
    assert_eq!(parse_value(value).unwrap().bit_depth, Some(12));
}

#[test]
fn accepts_full_i64_pts_range_and_rejects_negative_tick_counts_as_unavailable() {
    let mut value = base_probe();
    value["streams"][0]["start_pts"] = serde_json::json!(i64::MIN.to_string());
    value["streams"][0]["duration_ts"] = serde_json::json!("-1");
    let probe = parse_value(value).unwrap();
    assert_eq!(probe.video_start_pts, Some(Pts::new(i64::MIN)));
    assert_eq!(probe.video_duration_ticks, None);
}

#[test]
fn requires_positive_video_time_base_and_stream_index() {
    let mut value = base_probe();
    value["streams"][0]["time_base"] = serde_json::json!("0/0");
    assert!(matches!(
        parse_value(value),
        Err(ProbeParseError::Invalid(
            ProbeDataError::InvalidTimeBase { .. }
        ))
    ));

    let mut value = base_probe();
    value["streams"][0].as_object_mut().unwrap().remove("index");
    assert!(matches!(
        parse_value(value),
        Err(ProbeParseError::Invalid(ProbeDataError::MissingField {
            field: "streams.video.index"
        }))
    ));
}

#[test]
fn selects_default_non_attached_video_and_default_audio() {
    let mut value = base_probe();
    let attached = serde_json::json!({
        "index":0,"codec_type":"video","codec_name":"mjpeg","width":600,"height":600,
        "time_base":"1/25","disposition":{"default":1,"attached_pic":1}
    });
    value["streams"].as_array_mut().unwrap().insert(0, attached);
    value["streams"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "index":3,"codec_type":"audio","codec_name":"aac","sample_rate":"48000","channels":2,
            "disposition":{"default":1,"attached_pic":0}
        }));
    let probe = parse_value(value).unwrap();
    assert_eq!(probe.video_stream_index, 2);
    assert_eq!(probe.audio.as_ref().unwrap().sample_rate, Some(48_000));
}

#[test]
fn format_start_time_parses_a_positive_decimal_exactly() {
    let mut value = base_probe();
    value["format"]["start_time"] = serde_json::json!("9.976780");
    let probe = parse_value(value).unwrap();
    // The literal reduced fraction, not the parser checked against itself: 9976780 over
    // 1000000, reduced by 20, is 498839 over 50000.
    assert_eq!(probe.format_start_time, Rational::new(498_839, 50_000));
}

#[test]
fn format_start_time_parses_a_negative_decimal_exactly() {
    let mut value = base_probe();
    value["format"]["start_time"] = serde_json::json!("-0.500000");
    let probe = parse_value(value).unwrap();
    assert_eq!(probe.format_start_time, Rational::new(-1, 2));
}

#[test]
fn format_start_time_parses_zero_exactly() {
    let mut value = base_probe();
    value["format"]["start_time"] = serde_json::json!("0.000000");
    let probe = parse_value(value).unwrap();
    assert_eq!(probe.format_start_time, Rational::new(0, 1));
}

#[test]
fn format_start_time_is_none_when_the_field_is_absent() {
    let probe = parse_value(base_probe()).unwrap();
    assert_eq!(probe.format_start_time, None);
}

#[test]
fn format_start_time_is_none_for_an_empty_string() {
    let mut value = base_probe();
    value["format"]["start_time"] = serde_json::json!("");
    let probe = parse_value(value).unwrap();
    assert_eq!(probe.format_start_time, None);
}

#[test]
fn format_start_time_is_none_for_the_literal_n_a() {
    let mut value = base_probe();
    value["format"]["start_time"] = serde_json::json!("N/A");
    let probe = parse_value(value).unwrap();
    assert_eq!(probe.format_start_time, None);
}

#[test]
fn format_start_time_non_numeric_text_becomes_none_without_failing_the_parse() {
    let mut value = base_probe();
    value["format"]["start_time"] = serde_json::json!("not-a-number");
    let probe = parse_value(value).unwrap();
    assert_eq!(probe.format_start_time, None);
}

#[test]
fn the_end_of_the_container_is_its_length_behind_its_start() {
    for (start, length, end) in [
        (Some("9.5"), Some("60.25"), Some("69.75")),
        (Some("-0.5"), Some("60"), Some("59.5")),
        (None, Some("60"), Some("60")),
        (Some("9.5"), None, None),
        (Some("9.5"), Some("N/A"), None),
    ] {
        let mut value = base_probe();
        let text = |text: Option<&str>| text.map(serde_json::Value::from).unwrap_or_default();
        value["format"]["start_time"] = text(start);
        value["format"]["duration"] = text(length);
        let probe = parse_value(value).unwrap();
        assert_eq!(
            probe.format_end_time,
            end.map(seconds),
            "{start:?} {length:?}"
        );
        // The page does not get it.
        let page = serde_json::to_value(&probe).unwrap();
        assert!(page.get("formatEndTime").is_none());
    }
}

#[test]
fn the_audio_ends_with_its_stream_or_else_with_the_container() {
    let mut value = base_probe();
    value["streams"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "index": 3, "codec_type": "audio", "codec_name": "aac", "sample_rate": "44100",
            "channels": 2
        }));
    let mut probe = parse_value(value).unwrap();
    probe.format_end_time = Some(seconds("70"));
    let mut end = |format: &str, start: Option<&str>, length: Option<&str>| {
        probe.format_names = vec![format.to_owned()];
        let audio = probe.audio.as_mut().unwrap();
        audio.start_time = start.map(seconds);
        audio.duration = length.map(seconds);
        probe.audio_end()
    };
    assert_eq!(
        end("mpegts", Some("10"), Some("50.5")),
        Some(seconds("60.5"))
    );
    assert_eq!(end("mpegts", None, Some("50.5")), Some(seconds("70")));
    assert_eq!(end("matroska", Some("10"), None), Some(seconds("70")));
    // The length in the metadata of an FLV can be wrong.
    assert_eq!(end("flv", Some("10"), Some("50.5")), None);
    // Without a length of the container too, and for a source without audio.
    assert_eq!(end("mpegts", Some("10"), None), Some(seconds("70")));
    probe.format_end_time = None;
    assert_eq!(probe.audio_end(), None);
    probe.audio = None;
    assert_eq!(probe.audio_end(), None);
}

#[test]
fn serializes_pts_and_tick_metadata_as_decimal_strings() {
    let mut raw = base_probe();
    raw["streams"][0]["nb_frames"] = serde_json::json!("300");
    raw["format"]["start_time"] = serde_json::json!("9.976780");
    raw["streams"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "index": 7,
            "codec_type": "audio",
            "codec_name": "aac",
            "sample_rate": "48000",
            "channels": 2,
            "disposition": {"default": 1, "attached_pic": 0}
        }));
    let probe = parse_value(raw).unwrap();
    assert_eq!(
        probe.reported_frame_count,
        Some(FrameCount::new(300).unwrap())
    );
    let value = serde_json::to_value(probe).unwrap();
    assert_eq!(value["videoStartPts"], "-1800");
    assert_eq!(value["videoDurationTicks"], "900000");
    assert_eq!(value["reportedFrameCount"], "300");
    // Pin the cross-IPC wire shape for both new fields: `formatStartTime` crosses as the
    // same `{"n":...,"d":...}` object every other `Rational` field uses, and the audio
    // stream index crosses under the key `index`.
    assert_eq!(
        value["formatStartTime"],
        serde_json::json!({"n": 498_839, "d": 50_000})
    );
    assert_eq!(value["audio"]["index"], 7);
    assert!(value.get("frameCount").is_none());
    assert!(value.get("isVfr").is_none());

    // An absent `format.start_time` serializes as JSON `null`: the field carries no
    // `skip_serializing_if`, so the key is always present on the wire.
    let without_start_time = parse_value(base_probe()).unwrap();
    let value = serde_json::to_value(without_start_time).unwrap();
    assert_eq!(value["formatStartTime"], serde_json::Value::Null);
}

// -- the probe of an export output without video ------------------------------------------

fn parse_output(value: Value) -> OutputAudioProbe {
    parse_output_audio_json(&serde_json::to_vec(&value).unwrap()).unwrap()
}

#[test]
fn an_m4a_output_reports_one_audio_stream_and_the_format_duration() {
    // The shape ffprobe 9.0.2 writes for an `.m4a` of the `mp4` muxer: the stream and the
    // format report the same duration.
    let probe = parse_output(serde_json::json!({
        "streams": [{
            "index": 0,
            "codec_type": "audio",
            "codec_name": "aac",
            "start_time": "0.016000",
            "duration": "5.000000"
        }],
        "format": { "format_name": "mov,mp4,m4a,3gp,3g2,mj2", "duration": "5.000000" }
    }));
    assert_eq!(
        probe,
        OutputAudioProbe {
            audio_streams: 1,
            video_streams: 0,
            duration: Some(seconds("5")),
            audio_start: Some(seconds("0.016")),
        }
    );
    // Two audio streams have no one start.
    let two = parse_output(serde_json::json!({
        "streams": [
            { "codec_type": "audio", "start_time": "0.016000" },
            { "codec_type": "audio", "start_time": "0.016000" }
        ],
        "format": { "duration": "5.000000" }
    }));
    assert_eq!(two.audio_start, None);
}

#[test]
fn an_mka_output_reports_the_format_duration_where_the_stream_reports_none() {
    // The `matroska` demuxer reports no stream duration, only a `DURATION` tag; the length
    // is the segment's, which ffprobe shows as `format.duration`.
    let probe = parse_output(serde_json::json!({
        "streams": [{
            "index": 0,
            "codec_type": "audio",
            "codec_name": "opus",
            "duration": "N/A",
            "tags": { "DURATION": "00:00:05.008000000" }
        }],
        "format": { "format_name": "matroska,webm", "duration": "5.008000" }
    }));
    assert_eq!(probe.duration, Some(seconds("5.008")));
    assert_eq!(probe.audio_streams, 1);
}

#[test]
fn the_stream_duration_stands_in_only_for_a_missing_format_duration_and_one_audio_stream() {
    let one = parse_output(serde_json::json!({
        "streams": [{ "codec_type": "audio", "duration": "4.250000" }],
        "format": { "duration": "N/A" }
    }));
    assert_eq!(one.duration, Some(seconds("4.25")));

    // Two audio streams fail the check anyway; neither one's duration speaks for the file.
    let two = parse_output(serde_json::json!({
        "streams": [
            { "codec_type": "audio", "duration": "4.250000" },
            { "codec_type": "audio", "duration": "4.250000" }
        ],
        "format": {}
    }));
    assert_eq!(two.duration, None);
    assert_eq!(two.audio_streams, 2);
}

#[test]
fn video_streams_are_counted_whatever_their_disposition_and_other_types_are_not() {
    let probe = parse_output(serde_json::json!({
        "streams": [
            { "codec_type": "audio" },
            { "codec_type": "video", "disposition": { "attached_pic": 1 } },
            { "codec_type": "video" },
            { "codec_type": "data" },
            { "codec_type": "subtitle" },
            {}
        ],
        "format": { "duration": "1.000000" }
    }));
    assert_eq!(probe.audio_streams, 1);
    assert_eq!(probe.video_streams, 2);
}

#[test]
fn an_answer_without_streams_or_a_usable_duration_parses_and_only_bad_json_fails() {
    // An empty or unusable answer is a finding for the success check, not a parse failure:
    // the check reports it with the code that names what is wrong with the file.
    let empty = parse_output(serde_json::json!({}));
    assert_eq!(
        empty,
        OutputAudioProbe {
            audio_streams: 0,
            video_streams: 0,
            duration: None,
            audio_start: None,
        }
    );
    let scientific = parse_output(serde_json::json!({
        "streams": [{ "codec_type": "audio" }],
        "format": { "duration": "1e+01" }
    }));
    assert_eq!(scientific.duration, None);

    assert!(matches!(
        parse_output_audio_json(b"{"),
        Err(ProbeParseError::Json(_))
    ));
}

#[test]
fn a_successful_output_probe_run_parses_its_captured_stdout_and_a_failed_one_reports_it() {
    let run = ProbeRun {
        end: ProbeEnd::Exited(ProbeExit {
            code: Some(0),
            success: true,
        }),
        stdout: br#"{"streams":[{"codec_type":"audio"}],"format":{"duration":"2.500000"}}"#
            .to_vec(),
        stderr: Vec::new(),
    };
    let probe = finish_probe_run_with(run, PROBE_TIMEOUT, parse_output_audio_json).unwrap();
    assert_eq!(probe.duration, Some(seconds("2.5")));

    // An empty reservation is not a media file. ffprobe exits unsuccessfully on it, and the
    // output probe reports that exit as the probe of a source does.
    let run = ProbeRun {
        end: ProbeEnd::Exited(ProbeExit {
            code: Some(1),
            success: false,
        }),
        stdout: Vec::new(),
        stderr: b"Invalid data found when processing input".to_vec(),
    };
    assert!(matches!(
        finish_probe_run_with(run, PROBE_TIMEOUT, parse_output_audio_json),
        Err(ProbeError::ProcessFailed { code: Some(1), .. })
    ));
}
