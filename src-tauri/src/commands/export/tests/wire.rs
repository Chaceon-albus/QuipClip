//! The shapes that cross to the frontend and back: the events of a run, the answer of the command,
//! and the request with its refusals.

use super::*;

#[test]
fn export_command_error_omits_absent_optional_fields_entirely_not_as_null() {
    let error = ExportCommandError::new(ExportErrorCode::ExportQueueClosed);

    let value = serde_json::to_value(&error).unwrap();
    let object = value.as_object().unwrap();

    assert_eq!(value["code"], "exportQueueClosed");
    assert!(!object.contains_key("detail"));
    assert!(!object.contains_key("exitCode"));
    assert!(!object.contains_key("encoder"));

    // `exitCode` is the field that pins `rename_all` on this struct. `code`, `detail` and
    // `encoder` spell the same in both conventions, so none of them can notice the
    // attribute being dropped; a rejection that sets an exit code, which the
    // `ffprobeProcessFailed` path really does, would then ship `exit_code` and the
    // frontend's `normalizeExportError` would read `exitCode` and drop it.
    let full = serde_json::to_value(ExportCommandError {
        code: ExportErrorCode::FfprobeProcessFailed,
        detail: Some("decoder rejected input".to_owned()),
        exit_code: Some(7),
        encoder: Some("libx264".to_owned()),
        measured_duration_us: None,
        expected_duration_us: None,
    })
    .unwrap();

    assert_eq!(full["code"], "ffprobeProcessFailed");
    assert_eq!(full["detail"], "decoder rejected input");
    assert_eq!(full["exitCode"], 7);
    assert_eq!(full["encoder"], "libx264");
    assert!(full.get("exit_code").is_none());
}

#[test]
fn started_event_serializes_with_the_event_tag_and_camel_case_fields() {
    let event = ExportEvent::Started {
        run_id: "1-0".to_owned(),
        output_path: "/movies/out.mp4".to_owned(),
        segment_count: 2,
        total_duration_us: 3_000_000,
        expected_frames: Some(90),
    };

    let value = serde_json::to_value(&event).unwrap();

    assert_eq!(value["event"], "started");
    assert_eq!(value["runId"], "1-0");
    assert_eq!(value["outputPath"], "/movies/out.mp4");
    assert_eq!(value["segmentCount"], 2);
    assert_eq!(value["totalDurationUs"], 3_000_000);
    assert_eq!(value["expectedFrames"], 90);
    assert!(value.get("run_id").is_none());
    assert!(value.get("total_duration_us").is_none());
}

#[test]
fn progress_event_serializes_the_two_rationals_as_numerator_and_denominator() {
    let event = progress_event("1-0", &sample_snapshot(Some(120)), Some(300)).unwrap();

    let value = serde_json::to_value(&event).unwrap();

    assert_eq!(value["event"], "progress");
    assert_eq!(value["runId"], "1-0");
    assert_eq!(value["frame"], 120);
    assert_eq!(value["expectedFrames"], 300);
    assert_eq!(value["fps"], serde_json::json!({ "n": 30, "d": 1 }));
    assert_eq!(value["speed"], serde_json::json!({ "n": 2, "d": 1 }));
    assert_eq!(value["totalSize"], 4096);
    // ADR 014 measurement 12: there is deliberately no out-time field of any spelling.
    assert!(value.get("outTimeUs").is_none());
    assert!(value.get("total_size").is_none());
}

#[test]
fn publishing_and_finished_events_carry_the_run_id() {
    let publishing = serde_json::to_value(ExportEvent::Publishing {
        run_id: "1-0".to_owned(),
    })
    .unwrap();
    let finished = serde_json::to_value(ExportEvent::Finished {
        run_id: "1-0".to_owned(),
        output_path: "/movies/out.mp4".to_owned(),
        frames: 300,
    })
    .unwrap();

    assert_eq!(publishing["event"], "publishing");
    assert_eq!(publishing["runId"], "1-0");
    assert_eq!(finished["event"], "finished");
    assert_eq!(finished["runId"], "1-0");
    assert_eq!(finished["outputPath"], "/movies/out.mp4");
    assert_eq!(finished["frames"], 300);
}

#[test]
fn failed_event_carries_the_code_and_its_optional_diagnostics() {
    let bare = serde_json::to_value(ExportEvent::Failed {
        run_id: "1-0".to_owned(),
        code: ExportErrorCode::Canceled,
        detail: None,
        exit_code: None,
        encoder: None,
        measured_duration_us: None,
        expected_duration_us: None,
    })
    .unwrap();
    let detailed = serde_json::to_value(ExportEvent::Failed {
        run_id: "1-0".to_owned(),
        code: ExportErrorCode::FfmpegProcessFailed,
        detail: Some("stderr tail".to_owned()),
        exit_code: Some(1),
        encoder: None,
        measured_duration_us: None,
        expected_duration_us: None,
    })
    .unwrap();

    assert_eq!(bare["event"], "failed");
    assert_eq!(bare["code"], "canceled");
    assert!(!bare.as_object().unwrap().contains_key("detail"));
    assert!(!bare.as_object().unwrap().contains_key("exitCode"));
    assert_eq!(detailed["detail"], "stderr tail");
    assert_eq!(detailed["exitCode"], 1);
    assert!(!detailed.as_object().unwrap().contains_key("encoder"));
}

#[test]
fn a_segment_boundary_crosses_as_a_decimal_string_not_a_number() {
    let request: ExportRequestWire = serde_json::from_value(serde_json::json!({
        "sources": [{ "id": "a", "path": "/media/source.mp4" }],
        "pieces": [
            { "sourceId": "a", "inPts": "9007199254740993", "outPts": "9007199254740994" },
        ],
        "segmentCount": 1,
        "outputPath": "/movies/out.mp4",
        "preset": sample_preset("active"),
        "streams": "videoAndAudio",
        "audioMode": "encode",
    }))
    .unwrap();

    assert_eq!(request.preset, sample_preset("active"));
    assert_eq!(request.streams, ExportStreams::VideoAndAudio);
    // The value below is above `Number.MAX_SAFE_INTEGER`, which is exactly why ADR 002
    // puts a `Pts` on the wire as a string: as a JSON number it would already have been
    // rounded before it reached this parser.
    assert_eq!(request.pieces[0].in_pts, Pts::new(9_007_199_254_740_993));
    assert_eq!(request.pieces[0].out_pts, Pts::new(9_007_199_254_740_994));
    assert_eq!(request.pieces[0].source_id, "a");
    assert_eq!(request.segment_count, 1);
}

/// A request payload in its wire form, with `streams` set to `streams` or left out, and the
/// audio encoded.
fn request_json(streams: Option<serde_json::Value>) -> serde_json::Value {
    let mut value = serde_json::json!({
        "sources": [{ "id": "a", "path": "/media/source.mp4" }],
        "pieces": [{ "sourceId": "a", "inPts": "0", "outPts": "90000" }],
        "segmentCount": 1,
        "outputPath": "/movies/out.mp4",
        "preset": sample_preset("active"),
        "audioMode": "encode",
    });
    if let Some(streams) = streams {
        value["streams"] = streams;
    }
    value
}

/// A request payload in its wire form that writes video and audio, with `audioMode` set to
/// `audio_mode` or left out.
fn request_json_with_audio_mode(audio_mode: Option<serde_json::Value>) -> serde_json::Value {
    let mut value = request_json(Some(serde_json::json!("videoAndAudio")));
    let object = value.as_object_mut().unwrap();
    object.remove("audioMode");
    if let Some(audio_mode) = audio_mode {
        object.insert("audioMode".to_owned(), audio_mode);
    }
    value
}

#[test]
fn the_request_carries_each_audio_mode_by_its_wire_string() {
    for (wire, audio_mode) in [
        ("encode", ExportAudioMode::Encode),
        ("copy", ExportAudioMode::Copy),
    ] {
        let request: ExportRequestWire =
            serde_json::from_value(request_json_with_audio_mode(Some(serde_json::json!(wire))))
                .unwrap();
        assert_eq!(request.audio_mode, audio_mode, "{wire}");
    }
}

#[test]
fn a_request_without_an_audio_mode_or_with_an_unknown_one_is_refused() {
    // As for `streams`, no value stands in for the choice of the user (ADR 048).
    let error = serde_json::from_value::<ExportRequestWire>(request_json_with_audio_mode(None))
        .unwrap_err();
    assert!(error.to_string().contains("audioMode"), "{error}");
    for refused in [
        serde_json::json!("Copy"),
        serde_json::json!("passthrough"),
        serde_json::json!(""),
        serde_json::json!(null),
        serde_json::json!(true),
    ] {
        assert!(
            serde_json::from_value::<ExportRequestWire>(request_json_with_audio_mode(Some(
                refused.clone()
            )))
            .is_err(),
            "{refused}"
        );
    }
}

#[test]
fn the_request_carries_an_adjusted_gain_and_reads_an_absent_one_as_none() {
    // ADR 061: the field is optional. A request without it, as every request before the
    // Adjust switch, applies the gain of the preset.
    let mut value = request_json(Some(serde_json::json!("videoAndAudio")));
    let absent: ExportRequestWire = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(absent.adjusted_audio_gain_tenths_db, None);
    value["adjustedAudioGainTenthsDb"] = serde_json::json!(-37);
    let present: ExportRequestWire = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(present.adjusted_audio_gain_tenths_db, Some(-37));
    assert_eq!(
        present.plan_scope().adjusted_audio_gain_tenths_db,
        Some(-37)
    );
    // A gain is a whole number of tenths of a decibel, as in the preset (ADR 054). A present
    // key with `null` is refused too: only an absent key means no gain.
    for refused in [
        serde_json::json!(null),
        serde_json::json!(-3.5),
        serde_json::json!(2_147_483_648_i64),
        serde_json::json!("-10"),
        serde_json::json!(true),
    ] {
        value["adjustedAudioGainTenthsDb"] = refused.clone();
        assert!(
            serde_json::from_value::<ExportRequestWire>(value.clone()).is_err(),
            "{refused}"
        );
    }
}

#[test]
fn the_request_replaces_its_destination_unless_it_asks_to_create_it() {
    let mut value = request_json(Some(serde_json::json!("videoAndAudio")));
    let absent: ExportRequestWire = serde_json::from_value(value.clone()).unwrap();
    assert!(!absent.create_only);
    for create_only in [true, false] {
        value["createOnly"] = serde_json::json!(create_only);
        let present: ExportRequestWire = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(present.create_only, create_only);
    }
    // A broken value must not turn into an export that replaces a file.
    for refused in [serde_json::json!(null), serde_json::json!("true")] {
        value["createOnly"] = refused.clone();
        assert!(
            serde_json::from_value::<ExportRequestWire>(value.clone()).is_err(),
            "{refused}"
        );
    }
}

#[test]
fn an_adjusted_gain_out_of_range_or_with_a_copy_is_refused_as_invalid_audio_gain() {
    let request = |gain: Option<i32>, audio_mode: ExportAudioMode| {
        let mut request: ExportRequestWire =
            serde_json::from_value(request_json(Some(serde_json::json!("videoAndAudio")))).unwrap();
        request.adjusted_audio_gain_tenths_db = gain;
        request.audio_mode = audio_mode;
        request
    };
    for gain in [None, Some(-200), Some(-10), Some(0), Some(200)] {
        assert!(
            validate_adjusted_audio_gain(&request(gain, ExportAudioMode::Encode)).is_ok(),
            "{gain:?}"
        );
    }
    // A copy with no adjusted gain is the copy of ADR 048.
    assert!(validate_adjusted_audio_gain(&request(None, ExportAudioMode::Copy)).is_ok());
    for (gain, audio_mode) in [
        (Some(-201), ExportAudioMode::Encode),
        (Some(201), ExportAudioMode::Encode),
        (Some(i32::MIN), ExportAudioMode::Encode),
        (Some(0), ExportAudioMode::Copy),
        (Some(-10), ExportAudioMode::Copy),
    ] {
        let error = validate_adjusted_audio_gain(&request(gain, audio_mode)).unwrap_err();
        assert_eq!(error.code, ExportErrorCode::InvalidAudioGain, "{gain:?}");
        // QuipClip decides the refusal, so the code is the whole account (ADR 011).
        assert_eq!(error.detail, None, "{gain:?}");
    }
}

#[test]
fn the_checks_at_once_refuse_an_invalid_preset_and_then_an_invalid_adjusted_gain() {
    // `start_export` runs these checks before it records or submits the run, so each refusal
    // here is a refusal of the command, with no run.
    let mut request: ExportRequestWire =
        serde_json::from_value(request_json(Some(serde_json::json!("videoAndAudio")))).unwrap();
    assert!(check_request_at_once(&request).is_ok());
    request.adjusted_audio_gain_tenths_db = Some(-201);
    assert_eq!(
        check_request_at_once(&request).unwrap_err().code,
        ExportErrorCode::InvalidAudioGain
    );
    // The preset is checked first.
    request.preset.audio_gain_tenths_db = 1_000;
    assert_eq!(
        check_request_at_once(&request).unwrap_err().code,
        ExportErrorCode::InvalidPreset
    );
}

#[test]
fn the_request_carries_each_stream_choice_by_its_wire_string() {
    for (wire, streams) in [
        ("videoAndAudio", ExportStreams::VideoAndAudio),
        ("videoOnly", ExportStreams::VideoOnly),
        ("audioOnly", ExportStreams::AudioOnly),
    ] {
        let request: ExportRequestWire =
            serde_json::from_value(request_json(Some(serde_json::json!(wire)))).unwrap();
        assert_eq!(request.streams, streams, "{wire}");
    }
}

#[test]
fn a_request_carries_its_whole_preset() {
    let mut preset = sample_preset("custom");
    preset.video_encoder = "libx265".to_owned();
    let mut value = request_json(Some(serde_json::json!("videoAndAudio")));
    value["preset"] = serde_json::to_value(&preset).unwrap();

    let request: ExportRequestWire = serde_json::from_value(value).unwrap();

    assert_eq!(request.preset, preset);
}

#[test]
fn a_request_without_a_preset_or_with_a_preset_id_is_refused() {
    // The run renders with the preset of the request and with nothing else (ADR 049). A
    // frontend that sent no preset, or only the id of the earlier contract, is refused at
    // the boundary rather than given some other preset.
    let mut without = request_json(Some(serde_json::json!("videoAndAudio")));
    without.as_object_mut().unwrap().remove("preset");
    let error = serde_json::from_value::<ExportRequestWire>(without).unwrap_err();
    assert!(error.to_string().contains("preset"), "{error}");

    let mut by_id = request_json(Some(serde_json::json!("videoAndAudio")));
    by_id["presetId"] = serde_json::json!("active");
    let error = serde_json::from_value::<ExportRequestWire>(by_id).unwrap_err();
    assert!(error.to_string().contains("presetId"), "{error}");
}

#[test]
fn a_valid_preset_passes_the_check_of_the_request() {
    assert_eq!(validate_request_preset(&sample_preset("active")), Ok(()));
}

#[test]
fn an_invalid_preset_reports_invalid_preset_with_the_reason() {
    let mut unnamed = sample_preset("active");
    unnamed.name = "   ".to_owned();
    // An encoder name that would reach ffmpeg as a flag. The command line is built from
    // the preset of the request, so this check is what keeps a flag out of it.
    let mut flag = sample_preset("active");
    flag.video_encoder = "-f".to_owned();

    for preset in [unnamed, flag] {
        let error = validate_request_preset(&preset).unwrap_err();

        assert_eq!(error.code, ExportErrorCode::InvalidPreset);
        let expected = settings::validate_preset(&preset).unwrap_err().to_string();
        assert_eq!(error.detail.as_deref(), Some(expected.as_str()));
    }
}

#[test]
fn a_request_carries_an_optional_expected_source_revision() {
    let without: ExportRequestWire =
        serde_json::from_value(request_json(Some(serde_json::json!("videoAndAudio")))).unwrap();
    assert_eq!(without.sources[0].expected_revision, None);

    let mut value = request_json(Some(serde_json::json!("videoAndAudio")));
    value["sources"][0]["expectedRevision"] = serde_json::json!(null);
    let null: ExportRequestWire = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(null.sources[0].expected_revision, None);

    value["sources"][0]["expectedRevision"] =
        serde_json::json!({ "size": 4096, "mtime": 1_700_000_000 });
    let with: ExportRequestWire = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(
        with.sources[0].expected_revision,
        Some(ExpectedSourceRevisionWire {
            size: 4096,
            mtime: 1_700_000_000
        })
    );

    // The path is the path of the source, so a revision that names one is refused.
    value["sources"][0]["expectedRevision"]["path"] = serde_json::json!("/media/other.mp4");
    assert!(serde_json::from_value::<ExportRequestWire>(value).is_err());
}

#[test]
fn a_request_of_the_old_wire_is_refused() {
    // The wire of one source is gone (ADR 053). A frontend that still sent it is refused at
    // the boundary, not read as a request of no pieces.
    let old = serde_json::json!({
        "sourcePath": "/media/source.mp4",
        "outputPath": "/movies/out.mp4",
        "segments": [{ "inPts": "0", "outPts": "90000" }],
        "preset": sample_preset("active"),
        "streams": "videoAndAudio",
        "audioMode": "encode",
    });
    assert!(serde_json::from_value::<ExportRequestWire>(old).is_err());
    let mut missing_count = request_json(Some(serde_json::json!("videoAndAudio")));
    missing_count
        .as_object_mut()
        .unwrap()
        .remove("segmentCount");
    let error = serde_json::from_value::<ExportRequestWire>(missing_count).unwrap_err();
    assert!(error.to_string().contains("segmentCount"), "{error}");
}

#[test]
fn a_request_carries_an_optional_new_batch_flag() {
    let without: ExportRequestWire =
        serde_json::from_value(request_json(Some(serde_json::json!("videoAndAudio")))).unwrap();
    assert!(!without.new_batch);

    let mut value = request_json(Some(serde_json::json!("videoAndAudio")));
    value["newBatch"] = serde_json::json!(true);
    let with: ExportRequestWire = serde_json::from_value(value.clone()).unwrap();
    assert!(with.new_batch);

    value["newBatch"] = serde_json::json!("yes");
    assert!(serde_json::from_value::<ExportRequestWire>(value).is_err());
}

#[test]
fn a_request_without_streams_is_refused_rather_than_defaulted() {
    // No value may stand in for the user's choice. A frontend that forgot to send it is
    // refused at the boundary, before any preparation starts.
    let error = serde_json::from_value::<ExportRequestWire>(request_json(None)).unwrap_err();
    assert!(error.to_string().contains("streams"), "{error}");
}

#[test]
fn a_request_with_an_unknown_or_malformed_stream_choice_is_refused() {
    for refused in [
        serde_json::json!("audio"),
        serde_json::json!("VideoOnly"),
        serde_json::json!("video_only"),
        serde_json::json!(""),
        serde_json::json!(null),
        serde_json::json!(1),
        serde_json::json!({ "video": true }),
    ] {
        assert!(
            serde_json::from_value::<ExportRequestWire>(request_json(Some(refused.clone())))
                .is_err(),
            "{refused}"
        );
    }
}

#[test]
fn the_default_streams_of_the_preset_do_not_stand_for_the_streams_of_the_request() {
    // ADR 087: the setup step resolved `streams`, and a turn of a switch can make it differ
    // from the default of the preset. The request carries both, unchanged.
    let mut value = request_json(Some(serde_json::json!("videoAndAudio")));
    value["preset"]["defaultStreams"] = serde_json::json!("audioOnly");
    let wire = serde_json::from_value::<ExportRequestWire>(value).unwrap();
    assert_eq!(wire.streams, ExportStreams::VideoAndAudio);
    assert_eq!(wire.preset.default_streams, ExportStreams::AudioOnly);

    // The preset of the request refuses an unknown default, as the settings file does.
    let mut value = request_json(Some(serde_json::json!("videoAndAudio")));
    value["preset"]["defaultStreams"] = serde_json::json!("audio");
    assert!(serde_json::from_value::<ExportRequestWire>(value).is_err());
}

#[test]
fn a_duration_mismatch_carries_both_durations_as_named_values_and_nothing_else_does() {
    let mismatch = ExportCommandError {
        measured_duration_us: Some(9_500_000),
        expected_duration_us: Some(10_000_000),
        ..ExportCommandError::new(ExportErrorCode::AudioDurationMismatch)
    };

    let rejection = serde_json::to_value(&mismatch).unwrap();
    assert_eq!(rejection["code"], "audioDurationMismatch");
    assert_eq!(rejection["measuredDurationUs"], 9_500_000);
    assert_eq!(rejection["expectedDurationUs"], 10_000_000);

    let event = serde_json::to_value(failed_event("1-0", mismatch)).unwrap();
    assert_eq!(event["event"], "failed");
    assert_eq!(event["code"], "audioDurationMismatch");
    assert_eq!(event["measuredDurationUs"], 9_500_000);
    assert_eq!(event["expectedDurationUs"], 10_000_000);
    assert!(event.get("measured_duration_us").is_none());

    // Every other failure omits both keys, rather than sending them as `null`.
    let bare = serde_json::to_value(failed_event(
        "1-0",
        ExportCommandError::new(ExportErrorCode::FrameCountMismatch),
    ))
    .unwrap();
    let object = bare.as_object().unwrap();
    assert!(!object.contains_key("measuredDurationUs"));
    assert!(!object.contains_key("expectedDurationUs"));
}

#[test]
fn duration_microseconds_converts_exactly_and_rounds_a_partial_microsecond() {
    // A whole number of microseconds is carried across unchanged.
    assert_eq!(
        duration_microseconds(Rational::new(3, 2).unwrap()),
        1_500_000
    );
    assert_eq!(duration_microseconds(Rational::new(0, 1).unwrap()), 0);
    // 1/3 of a second is 333333.33... microseconds: not a whole microsecond, and not
    // representable in binary floating point either. It rounds down.
    assert_eq!(duration_microseconds(Rational::new(1, 3).unwrap()), 333_333);
    // 2/3 of a second rounds up, which is the half-away-from-zero rule and not truncation.
    assert_eq!(duration_microseconds(Rational::new(2, 3).unwrap()), 666_667);
    // Exactly half a microsecond rounds away from zero rather than to even.
    assert_eq!(
        duration_microseconds(Rational::new(1, 2_000_000).unwrap()),
        1
    );
}

#[test]
fn a_snapshot_with_no_frame_produces_no_event_at_all() {
    // `frame` is required on the wire, so an event without it is rejected wholesale by
    // the frontend validator. Dropping the snapshot costs one progress update; emitting
    // it costs the same update and adds a validation failure.
    assert!(progress_event("1-0", &sample_snapshot(None), Some(300)).is_none());
}

#[test]
fn a_zero_encoding_rate_is_dropped_rather_than_shipped_as_a_rejected_event() {
    let snapshot = ProgressSnapshot {
        frame: Some(0),
        dup_frames: None,
        drop_frames: None,
        fps: Rational::new(0, 1),
        speed: Rational::new(0, 1),
        total_size: None,
        done: false,
    };

    let event = progress_event("1-0", &snapshot, Some(300)).unwrap();
    let value = serde_json::to_value(&event).unwrap();
    let object = value.as_object().unwrap();

    // The frontend accepts only a strictly positive `fps`, and ffmpeg writes `fps=0.00`
    // in the first blocks of a run, so the field is omitted rather than allowed to make
    // the whole event invalid. A zero `speed` is valid, so it stays.
    assert_eq!(value["frame"], 0);
    assert!(!object.contains_key("fps"));
    assert_eq!(value["speed"], serde_json::json!({ "n": 0, "d": 1 }));
    assert!(!object.contains_key("totalSize"));
}

#[test]
fn the_answer_of_start_export_is_the_run_id_in_camel_case() {
    let value = serde_json::to_value(ExportSubmission {
        run_id: "42-7".to_owned(),
        queued: true,
    })
    .unwrap();

    assert_eq!(
        value,
        serde_json::json!({ "runId": "42-7", "queued": true })
    );
}

#[test]
fn the_preparing_event_names_its_run_in_camel_case() {
    let value = serde_json::to_value(ExportEvent::Preparing {
        run_id: "42-7".to_owned(),
    })
    .unwrap();

    assert_eq!(
        value,
        serde_json::json!({ "event": "preparing", "runId": "42-7" })
    );
}

#[test]
fn a_source_carries_an_optional_audio_stream_and_refuses_null_or_a_missing_key() {
    let mut value = request_json(Some(serde_json::json!("videoAndAudio")));
    let absent: ExportRequestWire = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(absent.sources[0].audio_stream, None);

    value["sources"][0]["audioStream"] =
        serde_json::json!({ "index": 2, "codec": "aac", "sampleRate": 44_100, "channels": 1 });
    let present: ExportRequestWire = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(
        present.sources[0].audio_stream,
        Some(second_stream_override())
    );
    // The import can report no codec, no rate and no channel count for a stream.
    value["sources"][0]["audioStream"] =
        serde_json::json!({ "index": 0, "codec": null, "sampleRate": null, "channels": null });
    let unknown: ExportRequestWire = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(
        unknown.sources[0].audio_stream,
        Some(AudioStreamWire {
            index: 0,
            codec: None,
            sample_rate: None,
            channels: None,
        })
    );

    let full =
        serde_json::json!({ "index": 2, "codec": "aac", "sampleRate": 44_100, "channels": 1 });
    let mut refused = vec![
        serde_json::json!(null),
        serde_json::json!(2),
        serde_json::json!({ "index": -1, "codec": "aac", "sampleRate": 44_100, "channels": 1 }),
        serde_json::json!({ "index": 1.5, "codec": "aac", "sampleRate": 44_100, "channels": 1 }),
        serde_json::json!({ "index": 2, "codec": 7, "sampleRate": 44_100, "channels": 1 }),
        serde_json::json!({ "index": 2, "codec": "aac", "sampleRate": "44100", "channels": 1 }),
    ];
    // Each key is required, also the ones that can be null.
    for key in ["index", "codec", "sampleRate", "channels"] {
        let mut without = full.clone();
        without.as_object_mut().unwrap().remove(key);
        refused.push(without);
    }
    let mut extra = full.clone();
    extra["language"] = serde_json::json!("eng");
    refused.push(extra);
    for stream in refused {
        value["sources"][0]["audioStream"] = stream.clone();
        assert!(
            serde_json::from_value::<ExportRequestWire>(value.clone()).is_err(),
            "{stream}"
        );
    }
}
