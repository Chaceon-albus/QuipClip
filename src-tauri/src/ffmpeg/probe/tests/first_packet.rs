//! The read of the first audio packet, and the start and the length that it corrects.

use super::*;

// -- the first packet of the source audio stream ------------------------------------------

fn parse_first_packet(value: Value) -> Option<FirstAudioPacket> {
    parse_first_packet_json(&serde_json::to_vec(&value).unwrap()).unwrap()
}

#[test]
fn the_first_packet_is_its_pts_in_the_time_base_its_position_and_the_id_of_its_stream() {
    // The answers ffprobe 9.0.2 wrote for sources whose audio starts 60 s after the video:
    // Matroska at 1/1000 without stream ids, MPEG-TS at 1/90000 with its program and the PID,
    // MPEG-PS with its stream id, and MP4 at 1/48000.
    let matroska = parse_first_packet(serde_json::json!({
        "packets": [{ "pts": 59979, "pos": "137779244", "side_data_list": [{}] }],
        "programs": [],
        "stream_groups": [],
        "streams": [{ "time_base": "1/1000" }]
    }));
    assert_eq!(
        matroska,
        Some(FirstAudioPacket {
            time: Some(seconds("59.979")),
            position: Some(137_779_244),
            stream_id: None,
        })
    );
    let transport = parse_first_packet(serde_json::json!({
        "packets": [{ "pts": 5524080, "pos": "141608932", "side_data_list": [{}] }],
        "programs": [{ "streams": [{ "id": "0x101", "time_base": "1/90000" }] }],
        "stream_groups": [],
        "streams": [{ "id": "0x101", "time_base": "1/90000" }]
    }));
    assert_eq!(
        transport,
        Some(FirstAudioPacket {
            time: Rational::new(5_524_080, 90_000),
            position: Some(141_608_932),
            stream_id: Some(0x101),
        })
    );
    let program = parse_first_packet(serde_json::json!({
        "packets": [{ "pts": 5447098, "pos": "48171022" }],
        "programs": [],
        "stream_groups": [],
        "streams": [{ "id": "0x1c0", "time_base": "1/90000" }]
    }))
    .unwrap();
    assert_eq!(program.stream_id, Some(0x1c0));
    let mp4 = parse_first_packet(serde_json::json!({
        "packets": [{ "pts": 2878976 }],
        "streams": [{ "time_base": "1/48000" }]
    }))
    .unwrap();
    assert_eq!(mp4.time, Rational::new(2_878_976, 48_000));
    assert_eq!(mp4.position, None);
    // The priming of an encoder puts the first packet before zero.
    let primed = parse_first_packet(serde_json::json!({
        "packets": [{ "pts": -1024 }],
        "streams": [{ "time_base": "1/48000" }]
    }))
    .unwrap();
    assert_eq!(primed.time, Rational::new(-1024, 48_000));
}

#[test]
fn an_answer_without_a_packet_reads_as_none_only_when_it_lists_the_stream() {
    // The answer ffprobe 9.0.2 wrote for a Matroska track that holds no packets.
    for answer in [
        serde_json::json!({
            "packets": [],
            "programs": [],
            "stream_groups": [],
            "streams": [{ "time_base": "1/1000" }]
        }),
        serde_json::json!({ "streams": [{ "id": "0x101", "time_base": "1/1000" }] }),
    ] {
        assert_eq!(parse_first_packet(answer.clone()), None, "{answer}");
    }
    // The answer for an index that names no stream lists none. It says nothing about the
    // packets of the stream the caller means.
    for answer in [
        serde_json::json!({ "packets": [], "programs": [], "stream_groups": [], "streams": [] }),
        serde_json::json!({}),
    ] {
        assert!(
            matches!(
                parse_first_packet_json(&serde_json::to_vec(&answer).unwrap()),
                Err(ProbeParseError::Invalid(ProbeDataError::MissingField {
                    field: "streams"
                }))
            ),
            "{answer}"
        );
    }
    assert!(matches!(
        parse_first_packet_json(b"{"),
        Err(ProbeParseError::Json(_))
    ));
}

#[test]
fn an_answer_without_a_packet_counts_only_when_ffprobe_reported_no_error() {
    let packet = FirstAudioPacket {
        time: Some(seconds("59.979")),
        position: None,
        stream_id: None,
    };
    // A packet is an answer whatever stderr holds.
    assert_eq!(
        first_packet_answer(Some(packet), b"[h264] error\n".to_vec()).unwrap(),
        Some(packet)
    );
    for stderr in [&b""[..], b"\n", b" \r\n\t"] {
        assert_eq!(first_packet_answer(None, stderr.to_vec()).unwrap(), None);
    }
    // What ffprobe 9.0.2 wrote for a Matroska file cut off before its first audio packet.
    let stderr = b"[matroska,webm @ 0x7ac1040000] File ended prematurely\n".to_vec();
    match first_packet_answer(None, stderr.clone()) {
        Err(ProbeError::Parse {
            source: ProbeParseError::Invalid(ProbeDataError::MissingField { field }),
            stderr: reported,
        }) => {
            assert_eq!(field, "packets");
            assert_eq!(reported, stderr);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_packet_field_that_does_not_parse_reads_as_none_and_keeps_the_others() {
    let time_base = |value: Value| serde_json::json!([{ "id": "0x101", "time_base": value }]);
    for (packet, streams) in [
        (serde_json::json!({}), time_base("1/1000".into())),
        (
            serde_json::json!({ "pts": "N/A" }),
            time_base("1/1000".into()),
        ),
        (
            serde_json::json!({ "pts": "x" }),
            time_base("1/1000".into()),
        ),
        (serde_json::json!({ "pts": 12 }), time_base("0/1".into())),
        (
            serde_json::json!({ "pts": 12 }),
            serde_json::json!([{ "id": "0x101" }]),
        ),
    ] {
        let answer = serde_json::json!({ "packets": [packet], "streams": streams });
        let packet = parse_first_packet(answer.clone()).unwrap();
        assert_eq!(packet.time, None, "{answer}");
        assert_eq!(packet.stream_id, Some(0x101), "{answer}");
    }
    for position in [
        serde_json::json!("N/A"),
        serde_json::json!("-1"),
        serde_json::json!("x"),
    ] {
        let packet = parse_first_packet(serde_json::json!({
            "packets": [{ "pts": 12, "pos": position }],
            "streams": [{ "time_base": "1/1000" }]
        }))
        .unwrap();
        assert_eq!(packet.position, None, "{position}");
        assert_eq!(packet.time, Some(seconds("0.012")));
    }
}

#[test]
fn a_stream_id_parses_as_ffprobe_writes_it_and_nothing_else() {
    assert_eq!(parse_stream_id(Some("0x101")), Some(0x101));
    assert_eq!(parse_stream_id(Some("0x1c0")), Some(0x1c0));
    assert_eq!(parse_stream_id(Some("257")), Some(257));
    for refused in ["", "0x", "0xg1", "-1", "1.5", "a:1", "0x100000000"] {
        assert_eq!(parse_stream_id(Some(refused)), None, "{refused:?}");
    }
    assert_eq!(parse_stream_id(None), None);
}

#[test]
fn the_sample_rate_is_read_from_the_stream_with_the_id_and_only_a_positive_rate_counts() {
    // The answer ffprobe 9.0.2 wrote for an MPEG-TS source with AAC 60 s late, read from the
    // position of its first audio packet: the stream appears in its program too.
    let answer = serde_json::json!({
        "programs": [{ "streams": [{ "id": "0x101", "sample_rate": "48000" }] }],
        "stream_groups": [],
        "streams": [{ "id": "0x101", "sample_rate": "48000" }]
    });
    let parse = |value: &Value, id| {
        parse_sample_rate_json(&serde_json::to_vec(value).unwrap(), id).unwrap()
    };
    assert_eq!(parse(&answer, 0x101), Some(48_000));
    // Another stream's rate is not this stream's.
    assert_eq!(parse(&answer, 0x100), None);
    for streams in [
        serde_json::json!([]),
        serde_json::json!([{ "id": "0x101" }]),
        serde_json::json!([{ "id": "0x101", "sample_rate": "0" }]),
        serde_json::json!([{ "id": "0x101", "sample_rate": "-48000" }]),
        serde_json::json!([{ "id": "0x101", "sample_rate": "N/A" }]),
        serde_json::json!([{ "id": "0x101", "sample_rate": "4294967296" }]),
        serde_json::json!([{ "sample_rate": "48000" }]),
    ] {
        assert_eq!(
            parse(&serde_json::json!({ "streams": streams }), 0x101),
            None,
            "{streams}"
        );
    }
    assert!(matches!(
        parse_sample_rate_json(b"{", 0x101),
        Err(ProbeParseError::Json(_))
    ));
}

#[test]
fn a_first_packet_probe_run_reports_the_failures_of_every_probe() {
    let run = |end, stdout: &[u8]| ProbeRun {
        end,
        stdout: stdout.to_vec(),
        stderr: Vec::new(),
    };
    let answer = br#"{"packets":[{"pts":12000}],"streams":[{"time_base":"1/1000"}]}"#;
    let exited = |success| {
        ProbeEnd::Exited(ProbeExit {
            code: Some(if success { 0 } else { 1 }),
            success,
        })
    };
    assert_eq!(
        finish_probe_run_with(
            run(exited(true), answer),
            PROBE_TIMEOUT,
            parse_first_packet_json
        )
        .unwrap()
        .and_then(|packet| packet.time),
        Some(seconds("12"))
    );
    assert!(matches!(
        finish_probe_run_with(
            run(exited(false), b""),
            PROBE_TIMEOUT,
            parse_first_packet_json
        ),
        Err(ProbeError::ProcessFailed { code: Some(1), .. })
    ));
    assert!(matches!(
        finish_probe_run_with(
            run(ProbeEnd::TimedOut, answer),
            PROBE_TIMEOUT,
            parse_first_packet_json
        ),
        Err(ProbeError::TimedOut { .. })
    ));
    assert!(matches!(
        finish_probe_run_with(
            run(ProbeEnd::Canceled, answer),
            PROBE_TIMEOUT,
            parse_first_packet_json
        ),
        Err(ProbeError::Canceled)
    ));
}

#[test]
fn a_later_first_packet_moves_a_missed_matroska_start_and_keeps_the_reported_end() {
    // The shape ffprobe 9.0.2 reported for a Matroska source whose audio starts 60 s after
    // its video: the start of the container, the duration of the container as `duration_ts`,
    // and the tag of the track. A length kept as a length would end the audio at 180.01 s.
    let mut audio = probe_with_audio_stream(serde_json::json!({
        "time_base": "1/1000",
        "start_pts": 0,
        "start_time": "0.000000",
        "duration_ts": 120010,
        "duration": "120.010000",
        "tags": { "DURATION": "00:02:00.010000000" }
    }))
    .audio
    .unwrap();
    assert_eq!(audio.start_time, Some(seconds("0")));
    assert_eq!(audio.duration, Some(seconds("120.01")));
    assert_eq!(audio.tagged_end, Some(seconds("120.01")));

    assert!(audio.take_first_packet(seconds("59.979")));
    assert_eq!(audio.start_time, Some(seconds("59.979")));
    assert_eq!(audio.duration, Some(seconds("60.031")));

    // A tag that another muxer wrote as the length of the track, 108 s of audio from 12 s in
    // a file of 120 s. Read as an end, it would end the audio at 108 s, before the end the
    // export used without the correction. The reported end, the end of the container, stays.
    let mut audio = probe_with_audio_stream(serde_json::json!({
        "time_base": "1/1000",
        "start_pts": 0,
        "duration_ts": 120000,
        "tags": { "DURATION": "00:01:48.000000000" }
    }))
    .audio
    .unwrap();
    assert!(audio.take_first_packet(seconds("12")));
    assert_eq!(audio.start_time, Some(seconds("12")));
    assert_eq!(audio.duration, Some(seconds("108")));

    // The same end wins over a tag of FFmpeg's muxer that ends the audio before the
    // container. That keeps the end the export used before, and gives up the earlier end.
    let mut audio = probe_with_audio_stream(serde_json::json!({
        "time_base": "1/1000",
        "start_pts": 0,
        "duration_ts": 120010,
        "tags": { "DURATION": "00:01:40.000000000" }
    }))
    .audio
    .unwrap();
    assert!(audio.take_first_packet(seconds("12")));
    assert_eq!(audio.duration, Some(seconds("108.01")));
}

#[test]
fn a_later_first_packet_moves_a_missed_transport_stream_start_and_keeps_its_end() {
    // The shape ffprobe 9.0.2 reported for an MPEG-TS source whose audio starts 60 s after
    // its video: the start and the duration of the container, and no tag. The end of the
    // container stays the end of the audio.
    let mut audio = probe_with_audio_stream(serde_json::json!({
        "time_base": "1/90000",
        "start_pts": 126000,
        "start_time": "1.400000",
        "duration_ts": 10800000,
        "duration": "120.000000"
    }))
    .audio
    .unwrap();
    let first_packet = Rational::new(5_524_080, 90_000).unwrap();
    assert!(audio.take_first_packet(first_packet));
    assert_eq!(audio.start_time, Some(first_packet));
    assert_eq!(
        audio.duration,
        seconds("121.4").sub(first_packet),
        "the end stays at 1.4 s + 120 s"
    );
}

#[test]
fn a_first_packet_at_or_before_the_reported_start_changes_nothing() {
    // A source that ffprobe reads correctly. In Matroska, the reported start already skips the
    // priming of the encoder, so the first packet lies 21 ms before it. In MPEG-TS the two are
    // equal.
    let matroska = probe_with_audio_stream(serde_json::json!({
        "time_base": "1/1000",
        "start_pts": 0,
        "tags": { "DURATION": "00:02:00.021000000" }
    }))
    .audio
    .unwrap();
    let mut corrected = matroska.clone();
    assert!(!corrected.take_first_packet(seconds("-0.021")));
    assert_eq!(corrected, matroska);
    assert!(!corrected.take_first_packet(seconds("0")));
    assert_eq!(corrected, matroska);
}

#[test]
fn a_first_packet_gives_a_start_that_was_not_reported_and_a_length_only_from_an_end() {
    // No start was reported, so a reported length places no end; the tag still does.
    let mut audio = probe_with_audio_stream(serde_json::json!({
        "time_base": "1/1000",
        "duration_ts": 50000,
        "tags": { "DURATION": "00:01:00.000000000" }
    }))
    .audio
    .unwrap();
    assert_eq!(audio.start_time, None);
    assert!(audio.take_first_packet(seconds("12")));
    assert_eq!(audio.start_time, Some(seconds("12")));
    assert_eq!(audio.duration, Some(seconds("48")));

    let mut audio = probe_with_audio_stream(serde_json::json!({
        "time_base": "1/1000",
        "duration_ts": 50000
    }))
    .audio
    .unwrap();
    assert!(audio.take_first_packet(seconds("12")));
    assert_eq!(audio.start_time, Some(seconds("12")));
    assert_eq!(audio.duration, None);
}

#[test]
fn an_end_at_or_before_the_first_packet_is_not_an_end() {
    // A reported end before the first packet gives way to a tag after it.
    let mut audio = probe_with_audio_stream(serde_json::json!({
        "time_base": "1/1000",
        "start_pts": 0,
        "duration_ts": 10000,
        "tags": { "DURATION": "00:00:30.000000000" }
    }))
    .audio
    .unwrap();
    assert!(audio.take_first_packet(seconds("12")));
    assert_eq!(audio.duration, Some(seconds("18")));

    // A tag at the first packet is no end either.
    let mut audio = probe_with_audio_stream(serde_json::json!({
        "time_base": "1/1000",
        "tags": { "DURATION": "00:01:00.000000000" }
    }))
    .audio
    .unwrap();
    assert!(audio.take_first_packet(seconds("60")));
    assert_eq!(audio.start_time, Some(seconds("60")));
    assert_eq!(audio.duration, None);

    // Neither end lies after the first packet.
    let mut audio = probe_with_audio_stream(serde_json::json!({
        "time_base": "1/1000",
        "start_pts": 0,
        "duration_ts": 10000,
        "tags": { "DURATION": "00:00:12.000000000" }
    }))
    .audio
    .unwrap();
    assert!(audio.take_first_packet(seconds("12")));
    assert_eq!(audio.duration, None);

    // No end after the first packet at all: the length is unknown, not zero or negative.
    let mut audio = probe_with_audio_stream(serde_json::json!({
        "time_base": "1/1000",
        "start_pts": 0,
        "duration_ts": 10000
    }))
    .audio
    .unwrap();
    assert!(audio.take_first_packet(seconds("10")));
    assert_eq!(audio.start_time, Some(seconds("10")));
    assert_eq!(audio.duration, None);
}
