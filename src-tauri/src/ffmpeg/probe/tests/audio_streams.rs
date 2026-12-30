//! The audio streams that a probe lists, the preferred one, and the extent and the layout of
//! its audio.

use super::*;

#[test]
fn an_audio_source_has_the_times_of_its_preferred_audio_stream_and_no_pictures() {
    let probe = parse_value(audio_source()).unwrap();
    assert!(probe.audio_only);
    assert_eq!(probe.video_stream_index, 2);
    assert_eq!(probe.video_time_base, Rational::new(1, 14_112_000).unwrap());
    assert_eq!(probe.video_start_pts, Some(Pts::new(353_600)));
    assert_eq!(probe.video_duration_ticks, TickCount::new(28_224_000));
    assert_eq!(probe.approximate_duration_seconds, Some(2.0));
    assert_eq!(probe.audio.as_ref().unwrap().index, 2);
    assert_eq!(probe.audio_streams.len(), 2);
    // The cover image gives nothing, and the packets of the audio are not frames.
    assert_eq!((probe.width, probe.height), (0, 0));
    assert_eq!(probe.video_codec, "");
    assert_eq!((probe.avg_frame_rate, probe.r_frame_rate), (None, None));
    assert_eq!(probe.reported_frame_count, None);
    // The field is on the wire only for an audio source.
    let wire = serde_json::to_value(&probe).unwrap();
    assert_eq!(wire["audioOnly"], true);
    let video = serde_json::to_value(parse_value(base_probe()).unwrap()).unwrap();
    assert!(video.get("audioOnly").is_none());
    assert!(!parse_value(base_probe()).unwrap().audio_only);
}

#[test]
fn a_file_with_no_pictures_needs_an_audio_stream_and_a_container_other_than_flv() {
    let refused = |value: Value| {
        matches!(
            parse_value(value),
            Err(ProbeParseError::Invalid(ProbeDataError::MissingVideo))
        )
    };
    let mut flv = audio_source();
    flv["format"]["format_name"] = serde_json::json!("flv");
    assert!(refused(flv.clone()));
    // The copy of the audio of an FLV is such a file (ADR 112).
    let copy = normalize_with(serde_json::from_value(flv).unwrap(), true).unwrap();
    assert!(copy.audio.is_some());
    let mut cover_alone = audio_source();
    cover_alone["streams"].as_array_mut().unwrap().truncate(1);
    assert!(refused(cover_alone));
    let mut without_streams = audio_source();
    without_streams["streams"] = serde_json::json!([]);
    assert!(refused(without_streams));
    // The time stream of an audio source needs a time base too.
    let mut without_time_base = audio_source();
    without_time_base["streams"][2]["time_base"] = serde_json::json!("0/1");
    assert!(matches!(
        parse_value(without_time_base),
        Err(ProbeParseError::Invalid(
            ProbeDataError::InvalidTimeBase { .. }
        ))
    ));
}

#[test]
fn audio_index_is_the_absolute_stream_index_of_the_selected_default_audio_stream() {
    // Video at 0, a non-default audio at 1, and the default-disposition audio at 2:
    // `preferred_stream` must return the stream at 2, and `AudioProbe.index` must carry
    // that same absolute index so the export filter graph can name it exactly (ADR 014).
    let value = serde_json::json!({
        "streams": [
            {
                "index": 0,
                "codec_type": "video",
                "codec_name": "h264",
                "width": 1920,
                "height": 1080,
                "time_base": "1/90000",
                "disposition": {"default": 1, "attached_pic": 0}
            },
            {
                "index": 1,
                "codec_type": "audio",
                "codec_name": "ac3",
                "sample_rate": "44100",
                "channels": 2,
                "disposition": {"default": 0, "attached_pic": 0}
            },
            {
                "index": 2,
                "codec_type": "audio",
                "codec_name": "aac",
                "sample_rate": "48000",
                "channels": 6,
                "disposition": {"default": 1, "attached_pic": 0}
            }
        ],
        "format": {"format_name": "mov,mp4,m4a,3gp,3g2,mj2"}
    });
    let probe = parse_value(value).unwrap();
    // Assert the whole `AudioProbe`, not just `index`: this proves every field came from
    // stream 2, the default-disposition stream, and none of it leaked from stream 1.
    let audio = probe.audio.unwrap();
    assert_eq!(audio.index, 2);
    assert_eq!(audio.codec, Some("aac".to_owned()));
    assert_eq!(audio.sample_rate, Some(48_000));
    assert_eq!(audio.channels, Some(6));
}

#[test]
fn audio_index_falls_back_to_the_first_audio_stream_when_none_is_marked_default() {
    // No audio stream carries `default`, so `preferred_stream` falls back to the first
    // audio stream in file order, which is stream 1, not stream 0 or 2.
    let value = serde_json::json!({
        "streams": [
            {
                "index": 0,
                "codec_type": "video",
                "codec_name": "h264",
                "width": 1920,
                "height": 1080,
                "time_base": "1/90000",
                "disposition": {"default": 1, "attached_pic": 0}
            },
            {
                "index": 1,
                "codec_type": "audio",
                "codec_name": "ac3",
                "sample_rate": "44100",
                "channels": 2,
                "disposition": {"default": 0, "attached_pic": 0}
            },
            {
                "index": 2,
                "codec_type": "audio",
                "codec_name": "aac",
                "sample_rate": "48000",
                "channels": 6,
                "disposition": {"default": 0, "attached_pic": 0}
            }
        ],
        "format": {"format_name": "mov,mp4,m4a,3gp,3g2,mj2"}
    });
    let probe = parse_value(value).unwrap();
    assert_eq!(probe.audio.unwrap().index, 1);
}

#[test]
fn a_file_with_no_audio_lists_no_audio_stream() {
    let probe = parse_value(base_probe()).unwrap();
    assert_eq!(probe.audio, None);
    assert!(probe.audio_streams.is_empty());
}

#[test]
fn a_file_with_one_audio_stream_lists_that_stream() {
    let mut value = base_probe();
    value["streams"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "index": 3, "codec_type": "audio", "codec_name": "aac", "sample_rate": "48000",
            "channels": 2, "disposition": {"default": 0, "attached_pic": 0}
        }));
    let probe = parse_value(value).unwrap();
    assert_eq!(
        probe.audio_streams,
        vec![ListedAudioStream {
            index: 3,
            codec: Some("aac".to_owned()),
            sample_rate: Some(48_000),
            channels: Some(2),
            default: false,
            language: None,
            title: None,
        }]
    );
    assert_eq!(probe.audio.unwrap().index, 3);
}

#[test]
fn the_list_holds_every_audio_stream_in_file_order_and_the_preferred_one_does_not_change() {
    // The default-disposition stream is the second audio stream, so the preferred stream is
    // stream 3, and the list still starts with stream 1 (ADR 070).
    let value = serde_json::json!({
        "streams": [
            {
                "index": 0, "codec_type": "video", "codec_name": "h264", "width": 1920,
                "height": 1080, "time_base": "1/1000",
                "disposition": {"default": 1, "attached_pic": 0}
            },
            {
                "index": 1, "codec_type": "audio", "codec_name": "aac",
                "sample_rate": "48000", "channels": 2,
                "disposition": {"default": 0, "attached_pic": 0},
                "tags": {"language": "eng", "title": "Desktop"}
            },
            {
                "index": 2, "codec_type": "subtitle", "codec_name": "ass",
                "disposition": {"default": 0, "attached_pic": 0}
            },
            {
                "index": 3, "codec_type": "audio", "codec_name": "opus",
                "sample_rate": "48000", "channels": 1,
                "disposition": {"default": 1, "attached_pic": 0},
                "tags": {"title": "Microphone"}
            },
            {
                "index": 4, "codec_type": "audio", "codec_name": "ac3",
                "sample_rate": "0", "disposition": {"default": 0, "attached_pic": 0},
                "tags": {"language": " jpn ", "title": "  "}
            }
        ],
        "format": {"format_name": "matroska,webm"}
    });
    let probe = parse_value(value).unwrap();
    assert_eq!(probe.audio.as_ref().unwrap().index, 3);
    assert_eq!(
        probe.audio_streams,
        vec![
            ListedAudioStream {
                index: 1,
                codec: Some("aac".to_owned()),
                sample_rate: Some(48_000),
                channels: Some(2),
                default: false,
                language: Some("eng".to_owned()),
                title: Some("Desktop".to_owned()),
            },
            ListedAudioStream {
                index: 3,
                codec: Some("opus".to_owned()),
                sample_rate: Some(48_000),
                channels: Some(1),
                default: true,
                language: None,
                title: Some("Microphone".to_owned()),
            },
            // A rate of 0 and no channel count read as unknown, and a blank tag as none.
            ListedAudioStream {
                index: 4,
                codec: Some("ac3".to_owned()),
                sample_rate: None,
                channels: None,
                default: false,
                language: Some("jpn".to_owned()),
                title: None,
            },
        ]
    );
}

#[test]
fn a_malformed_field_of_a_stream_that_is_not_preferred_does_not_fail_the_probe() {
    let mut value = base_probe();
    let streams = value["streams"].as_array_mut().unwrap();
    streams.push(serde_json::json!({
        "index": 3, "codec_type": "audio", "codec_name": "aac", "sample_rate": "48000",
        "channels": 2, "disposition": {"default": 1, "attached_pic": 0}
    }));
    streams.push(serde_json::json!({
        "index": 4, "codec_type": "audio", "codec_name": "mp3", "sample_rate": "fast",
        "channels": "many", "disposition": {"default": 0, "attached_pic": 0}
    }));
    // A stream with no index cannot be mapped, so the list leaves it out.
    streams.push(serde_json::json!({
        "codec_type": "audio", "codec_name": "flac",
        "disposition": {"default": 0, "attached_pic": 0}
    }));
    let probe = parse_value(value).unwrap();
    assert_eq!(probe.audio.unwrap().index, 3);
    let listed: Vec<_> = probe
        .audio_streams
        .iter()
        .map(|stream| (stream.index, stream.sample_rate, stream.channels))
        .collect();
    assert_eq!(listed, vec![(3, Some(48_000), Some(2)), (4, None, None)]);
    // The full probes agree with the list, and a field that does not parse reads as unknown.
    let probed: Vec<_> = probe
        .audio_stream_probes
        .iter()
        .map(|stream| (stream.index, stream.sample_rate, stream.channels))
        .collect();
    assert_eq!(probed, listed);
}

#[test]
fn an_export_can_take_another_audio_stream_by_its_index() {
    // ADR 070: the stream that the user chose replaces the preferred one, with its full probe.
    let mut value = base_probe();
    let streams = value["streams"].as_array_mut().unwrap();
    streams.push(serde_json::json!({
        "index": 1, "codec_type": "audio", "codec_name": "aac", "sample_rate": "48000",
        "channels": 2, "start_pts": 0, "time_base": "1/48000", "duration_ts": 480_000,
        "disposition": {"default": 1, "attached_pic": 0}
    }));
    streams.push(serde_json::json!({
        "index": 2, "codec_type": "audio", "codec_name": "opus", "sample_rate": "44100",
        "channels": 1, "start_pts": 441, "time_base": "1/44100", "nb_frames": "12",
        "channel_layout": "mono", "disposition": {"default": 0, "attached_pic": 0},
        "tags": {"DURATION": "00:00:04.000000000"}
    }));
    let mut probe = parse_value(value).unwrap();
    assert_eq!(probe.audio.as_ref().unwrap().index, 1);
    // The preferred stream has the same full probe in the list as in `audio`.
    assert_eq!(probe.audio_stream_probes[0], probe.audio.clone().unwrap());
    // Each stream has its own time base, which is not the one of the pictures.
    let time_base = |probe: &MediaProbe| probe.audio.as_ref().unwrap().time_base;
    assert_eq!(time_base(&probe), Rational::new(1, 48_000));
    assert_ne!(Some(probe.video_time_base), Rational::new(1, 48_000));

    // No stream 9: nothing changes.
    assert_eq!(probe.take_audio_stream(9), None);
    assert_eq!(probe.audio.as_ref().unwrap().index, 1);

    let chosen = probe.take_audio_stream(2).cloned().unwrap();
    assert_eq!(probe.audio.as_ref(), Some(&chosen));
    assert_eq!(time_base(&probe), Rational::new(1, 44_100));
    assert_eq!(chosen.codec.as_deref(), Some("opus"));
    assert_eq!(chosen.sample_rate, Some(44_100));
    assert_eq!(chosen.channels, Some(1));
    assert_eq!(chosen.channel_layout.as_deref(), Some("mono"));
    assert_eq!(chosen.reported_packets, Some(12));
    assert_eq!(chosen.start_time, Rational::new(1, 100));
    assert_eq!(chosen.tagged_end, Rational::new(4, 1));
    // The list of the page does not change.
    assert_eq!(probe.audio_streams.len(), 2);
}

#[test]
fn an_audio_stream_without_a_positive_time_base_has_none() {
    for text in [
        Some("1/0"),
        Some("0/1"),
        Some("-1/48000"),
        Some("fast"),
        None,
    ] {
        let mut value = base_probe();
        let mut stream = serde_json::json!({
            "index": 1, "codec_type": "audio", "codec_name": "aac", "sample_rate": "48000",
            "channels": 2, "disposition": {"default": 1, "attached_pic": 0}
        });
        if let Some(text) = text {
            stream["time_base"] = text.into();
        }
        value["streams"].as_array_mut().unwrap().push(stream);
        let probe = parse_value(value).unwrap();
        assert_eq!(probe.audio.unwrap().time_base, None, "{text:?}");
    }
}

/// The language and the title that the list reads from an audio stream whose tags are the
/// JSON text `tags`. The text goes to the parse as it is, so its keys keep their order, as
/// in an answer of ffprobe. A `Value` would sort them.
fn listed_names(tags: &str) -> (Option<String>, Option<String>) {
    let video = &base_probe()["streams"][0];
    let json = format!(
        r#"{{"streams": [{video}, {{"index": 3, "codec_type": "audio", "codec_name": "aac",
            "disposition": {{"default": 1, "attached_pic": 0}}, "tags": {tags}}}],
            "format": {{"format_name": "matroska,webm"}}}}"#
    );
    let stream = parse_probe_json(json.as_bytes())
        .unwrap()
        .audio_streams
        .remove(0);
    (stream.language, stream.title)
}

#[test]
fn the_list_reads_language_and_title_tags_in_upper_case() {
    // ffprobe writes the tags of a Matroska track in the case of the file, as `TITLE`.
    assert_eq!(
        listed_names(r#"{"LANGUAGE": "jpn", "TITLE": "Microphone"}"#),
        (Some("jpn".to_owned()), Some("Microphone".to_owned()))
    );
    assert_eq!(
        listed_names(r#"{"Language": "ger", "Title": "Desktop"}"#),
        (Some("ger".to_owned()), Some("Desktop".to_owned()))
    );
    // The other tags still read as before.
    let mut value = base_probe();
    value["streams"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "index": 3, "codec_type": "audio", "codec_name": "aac",
            "start_pts": 0, "time_base": "1/1000",
            "disposition": {"default": 1, "attached_pic": 0},
            "tags": {"DURATION": "00:00:05.000000000", "TITLE": "Microphone"}
        }));
    let probe = parse_value(value).unwrap();
    assert_eq!(probe.audio.unwrap().duration, Rational::new(5, 1));
    assert_eq!(probe.audio_streams[0].title.as_deref(), Some("Microphone"));
}

#[test]
fn a_tag_in_several_cases_reads_the_lower_case_key_else_the_first_that_is_not_blank() {
    // The lower-case key wins wherever it stands.
    assert_eq!(
        listed_names(
            r#"{"TITLE": "Upper", "title": "Lower", "Title": "Mixed",
                "LANGUAGE": "eng", "language": "jpn"}"#
        ),
        (Some("jpn".to_owned()), Some("Lower".to_owned()))
    );
    // A blank or non-text key counts as no tag, and of the others the first one wins.
    assert_eq!(
        listed_names(
            r#"{"title": "  ", "TITLE": "", "Title": "Mixed", "TiTlE": "Later",
                "language": 7, "LANGUAGE": "eng"}"#
        ),
        (Some("eng".to_owned()), Some("Mixed".to_owned()))
    );
    assert_eq!(
        listed_names(r#"{"TiTlE": "Later", "Title": "Mixed"}"#),
        (None, Some("Later".to_owned()))
    );
    assert_eq!(
        listed_names(r#"{"title": " ", "TITLE": " "}"#),
        (None, None)
    );
}

#[test]
fn the_list_goes_to_the_page_in_camel_case() {
    let mut value = base_probe();
    value["streams"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "index": 3, "codec_type": "audio", "codec_name": "aac", "sample_rate": "44100",
            "channels": 2, "disposition": {"default": 1, "attached_pic": 0},
            "tags": {"language": "eng"}
        }));
    let json = serde_json::to_value(parse_value(value).unwrap()).unwrap();
    assert_eq!(
        json["audioStreams"],
        serde_json::json!([{
            "index": 3, "codec": "aac", "sampleRate": 44100, "channels": 2,
            "default": true, "language": "eng", "title": null
        }])
    );
}

// -- the extent of the source audio stream -------------------------------------------------

#[test]
fn the_audio_extent_is_exact_from_its_ticks_and_its_time_base() {
    // An audio stream that starts 0.3 s late and runs 129.7 s, at 44100 Hz: the ticks give
    // the exact values, whatever the rounded decimals say.
    let audio = probe_with_audio_stream(serde_json::json!({
        "time_base": "1/44100",
        "start_pts": 13230,
        "start_time": "0.299999",
        "duration_ts": 5719770,
        "duration": "129.699999"
    }))
    .audio
    .unwrap();
    assert_eq!(audio.start_time, Some(seconds("0.3")));
    assert_eq!(audio.duration, Some(seconds("129.7")));
}

#[test]
fn the_audio_extent_falls_back_to_the_decimals_and_then_to_the_duration_tag() {
    // Without ticks, the decimals.
    let audio = probe_with_audio_stream(serde_json::json!({
        "time_base": "1/1000",
        "start_time": "0.300000",
        "duration": "129.000000"
    }))
    .audio
    .unwrap();
    assert_eq!(audio.start_time, Some(seconds("0.3")));
    assert_eq!(audio.duration, Some(seconds("129")));

    // The shape the `matroska` demuxer gives, copied from the measured late-audio source: no
    // stream duration, and a tag that holds the end of the track, 0.3 s + 129.721 s.
    let audio = probe_with_audio_stream(serde_json::json!({
        "time_base": "1/1000",
        "start_pts": 300,
        "start_time": "0.300000",
        "duration_ts": "N/A",
        "duration": "N/A",
        "tags": { "DURATION": "00:02:10.021000000" }
    }))
    .audio
    .unwrap();
    assert_eq!(audio.start_time, Some(seconds("0.3")));
    assert_eq!(audio.duration, Some(seconds("129.721")));

    // A tag is an end, so with no start it places nothing and gives no length.
    let audio = probe_with_audio_stream(serde_json::json!({
        "time_base": "1/1000",
        "start_time": "N/A",
        "tags": { "DURATION": "00:02:10.021000000" }
    }))
    .audio
    .unwrap();
    assert_eq!(audio.start_time, None);
    assert_eq!(audio.duration, None);
}

#[test]
fn a_missing_or_malformed_audio_extent_reads_as_unknown_and_never_fails_the_probe() {
    // The import needs the video stream only. An audio field this probe did not read before
    // must not refuse a file that imported before.
    for audio in [
        serde_json::json!({}),
        serde_json::json!({ "start_pts": "abc", "duration_ts": [1], "time_base": "1/44100" }),
        serde_json::json!({ "start_pts": 0, "time_base": "0/1", "duration_ts": 10 }),
        serde_json::json!({ "start_time": "N/A", "duration": "-1.000000" }),
        serde_json::json!({ "tags": { "DURATION": "2:09" } }),
        serde_json::json!({ "tags": { "DURATION": "00:02:x9.000000000" } }),
    ] {
        let audio = probe_with_audio_stream(audio.clone()).audio.unwrap();
        assert_eq!(audio.start_time, None, "{audio:?}");
        assert_eq!(audio.duration, None, "{audio:?}");
    }
}

#[test]
fn the_duration_tag_parses_hours_minutes_and_exact_seconds() {
    assert_eq!(
        parse_tag_duration(Some("01:02:03.500000000")),
        Some(seconds("3723.5"))
    );
    assert_eq!(parse_tag_duration(Some("00:00:05")), Some(seconds("5")));
    for refused in ["", "5.0", "1:2:3:4", ":00:05.0", "00:-1:05.0", "00:00:.5"] {
        assert_eq!(parse_tag_duration(Some(refused)), None, "{refused:?}");
    }
}

#[test]
fn the_audio_extent_is_not_on_the_import_wire() {
    // Only the export reads it. The interface's validator and types know nothing of it.
    let probe = probe_with_audio_stream(serde_json::json!({
        "time_base": "1/44100",
        "start_pts": 13230,
        "duration_ts": 5719770
    }));
    let value = serde_json::to_value(&probe).unwrap();
    let audio = value["audio"].as_object().unwrap();
    assert!(!audio.contains_key("startTime"));
    assert!(!audio.contains_key("duration"));
    assert!(!audio.contains_key("taggedEnd"));
    assert!(!audio.contains_key("channelLayout"));
    assert!(!audio.contains_key("holdsNoPackets"));
    assert_eq!(value["audio"]["index"], 1);
}

#[test]
fn a_read_without_a_packet_marks_the_stream_only_when_the_container_does_not_record_audio() {
    let audio = |fields: Value| probe_with_audio_stream(fields).audio.unwrap();
    // The Matroska track of ADR 014 measurement 26: no count, and a tag of zero.
    let mut empty = audio(serde_json::json!({
        "time_base": "1/1000",
        "start_pts": 0,
        "duration_ts": 120_000,
        "tags": { "DURATION": "00:00:00.000000000" }
    }));
    assert_eq!(empty.reported_packets, None);
    assert!(empty.take_no_packet());
    assert!(empty.holds_no_packets);
    // A track with audio: a positive tag, or a count in the index of an MP4 file.
    for fields in [
        serde_json::json!({ "time_base": "1/1000", "tags": { "DURATION": "00:02:00.021000000" } }),
        serde_json::json!({ "time_base": "1/48000", "nb_frames": "5626" }),
    ] {
        let mut recorded = audio(fields.clone());
        assert!(!recorded.take_no_packet(), "{fields}");
        assert!(!recorded.holds_no_packets, "{fields}");
    }
    // A count of zero, or one that does not parse, records nothing.
    for count in ["0", "N/A", "x"] {
        let mut stream = audio(serde_json::json!({ "nb_frames": count }));
        assert!(stream.take_no_packet(), "{count}");
    }
    assert_eq!(
        audio(serde_json::json!({ "nb_frames": "5626" })).reported_packets,
        Some(5626)
    );
}

#[test]
fn the_channel_layout_is_the_name_ffprobe_gives_and_unknown_reads_as_none() {
    for (reported, expected) in [
        (serde_json::json!("stereo"), Some("stereo")),
        (serde_json::json!("5.1(side)"), Some("5.1(side)")),
        (serde_json::json!("unknown"), None),
        (serde_json::json!(""), None),
        (Value::Null, None),
    ] {
        let audio = probe_with_audio_stream(serde_json::json!({
            "channels": 2,
            "channel_layout": reported
        }))
        .audio
        .unwrap();
        assert_eq!(audio.channel_layout.as_deref(), expected, "{reported:?}");
        assert!(!audio.holds_no_packets);
    }
}
