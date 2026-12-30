//! The settings document: its wire shape and the rules of its validation.

use super::*;

/// A preset as a document written before ADR 023 holds it: none of the three audio keys.
fn pre_adr_023_preset_json() -> serde_json::Value {
    serde_json::json!({
        "id": "preset-1",
        "name": "Sample",
        "container": "mp4",
        "videoEncoder": "libx264",
        "audioEncoder": "aac",
        "quality": {"kind": "crf", "value": 20},
        "resolution": "source",
        "frameRate": "source",
    })
}

#[test]
fn settings_json_uses_camel_case_and_the_decided_keyword_shapes() {
    let source_preset = sample_preset("source-preset");
    let mut custom_preset = sample_preset("custom-preset");
    custom_preset.resolution = ResolutionSetting::Custom(Resolution { w: 1920, h: 1080 });
    custom_preset.frame_rate = FrameRateSetting::Rate(Rational::new(30000, 1001).unwrap());

    let settings = Settings {
        schema_version: CURRENT_SCHEMA_VERSION,
        revision: 7,
        ffmpeg_path: Some("/opt/homebrew/bin/ffmpeg".to_owned()),
        presets: vec![source_preset, custom_preset],
        active_preset_id: Some("source-preset".to_owned()),
    };

    let value = serde_json::to_value(&settings).unwrap();
    assert_eq!(value["schemaVersion"], serde_json::json!(5));
    assert_eq!(value["revision"], serde_json::json!(7));
    assert_eq!(
        value["presets"][0]["videoEncoder"],
        serde_json::json!("libx264")
    );
    assert_eq!(value["presets"][0]["container"], serde_json::json!("mp4"));
    assert_eq!(
        value["presets"][0]["quality"],
        serde_json::json!({"kind": "crf", "value": 20})
    );
    assert_eq!(
        value["presets"][0]["resolution"],
        serde_json::json!("source")
    );
    assert_eq!(
        value["presets"][0]["frameRate"],
        serde_json::json!("source")
    );
    assert_eq!(
        value["presets"][1]["resolution"],
        serde_json::json!({"w": 1920, "h": 1080})
    );
    assert_eq!(
        value["presets"][1]["frameRate"],
        serde_json::json!({"n": 30000, "d": 1001})
    );
    assert_eq!(value["activePresetId"], serde_json::json!("source-preset"));
}

#[test]
fn an_unset_ffmpeg_path_and_active_preset_are_absent_not_null() {
    let settings = sample_settings(vec![]);
    let value = serde_json::to_value(&settings).unwrap();
    let object = value.as_object().unwrap();
    assert!(!object.contains_key("ffmpegPath"));
    assert!(!object.contains_key("activePresetId"));
}

#[test]
fn a_null_ffmpeg_path_still_deserializes_as_unset() {
    let json = r#"{"schemaVersion":1,"ffmpegPath":null,"presets":[],"activePresetId":null}"#;
    let settings: Settings = serde_json::from_str(json).unwrap();
    assert_eq!(settings.ffmpeg_path, None);
    assert_eq!(settings.active_preset_id, None);
}

#[test]
fn absent_optional_keys_deserialize_as_unset() {
    // `ffmpegPath` and `activePresetId` are absent entirely here, not `null`. Only
    // `#[serde(default)]` lets this document -- the module's own serialized output for
    // an unset value, per `an_unset_ffmpeg_path_and_active_preset_are_absent_not_null`
    // -- load at all.
    let json = r#"{"schemaVersion":1,"presets":[]}"#;
    let settings: Settings = serde_json::from_str(json).unwrap();
    assert_eq!(settings.ffmpeg_path, None);
    assert_eq!(settings.active_preset_id, None);
}

#[test]
fn a_settings_value_with_unset_optionals_round_trips_through_json() {
    let settings = sample_settings(vec![]);
    let json = serde_json::to_string(&settings).unwrap();
    let round_tripped: Settings = serde_json::from_str(&json).unwrap();
    assert_eq!(round_tripped, settings);
}

#[test]
fn an_unknown_resolution_keyword_names_the_expected_value() {
    let error = serde_json::from_str::<ResolutionSetting>(r#""src""#).unwrap_err();
    assert!(error.to_string().contains("source"), "message was: {error}");
}

#[test]
fn rejects_an_unknown_field_on_settings() {
    let json = r#"{"schemaVersion":1,"presets":[],"bogus":true}"#;
    let error = serde_json::from_str::<Settings>(json).unwrap_err();
    assert!(
        error.to_string().contains("unknown field"),
        "message was: {error}"
    );
}

#[test]
fn rejects_an_unknown_field_on_preset() {
    let value = serde_json::json!({
        "id": "preset-1",
        "name": "Sample",
        "container": "mp4",
        "videoEncoder": "libx264",
        "audioEncoder": "aac",
        "quality": {"kind": "crf", "value": 20},
        "resolution": "source",
        "frameRate": "source",
        "bogus": true,
    });
    let error = serde_json::from_value::<Preset>(value).unwrap_err();
    assert!(
        error.to_string().contains("unknown field"),
        "message was: {error}"
    );
}

#[test]
fn rejects_an_unknown_field_on_quality() {
    let value = serde_json::json!({"kind": "crf", "value": 20, "bogus": true});
    let error = serde_json::from_value::<Quality>(value).unwrap_err();
    assert!(
        error.to_string().contains("unknown field"),
        "message was: {error}"
    );
}

#[test]
fn a_misspelled_resolution_field_is_reported_as_an_unknown_field() {
    let error =
        serde_json::from_str::<ResolutionSetting>(r#"{"width":1920,"height":1080}"#).unwrap_err();
    assert!(
        error.to_string().contains("unknown field"),
        "message was: {error}"
    );
}

#[test]
fn a_misspelled_frame_rate_field_is_reported_as_an_unknown_field() {
    let error = serde_json::from_str::<FrameRateSetting>(r#"{"num":30,"den":1}"#).unwrap_err();
    assert!(
        error.to_string().contains("unknown field"),
        "message was: {error}"
    );
}

#[test]
fn a_zero_denominator_frame_rate_is_rejected_by_the_inner_rational() {
    let error = serde_json::from_str::<FrameRateSetting>(r#"{"n":30,"d":0}"#).unwrap_err();
    assert!(
        error.to_string().contains("invalid rational"),
        "message was: {error}"
    );
}

#[test]
fn rejects_an_encoder_name_that_could_be_read_as_an_ffmpeg_flag() {
    let names: Vec<String> = vec![
        "-f".to_owned(),
        "libx264 -y".to_owned(),
        "lib;rm".to_owned(),
        String::new(),
        ".hidden".to_owned(),
        "_lead".to_owned(),
        "a".repeat(MAX_ENCODER_NAME_CHARS + 1),
    ];
    for field in [PresetField::VideoEncoder, PresetField::AudioEncoder] {
        for name in &names {
            let mut preset = sample_preset("preset-1");
            match field {
                PresetField::VideoEncoder => preset.video_encoder = name.clone(),
                PresetField::AudioEncoder => preset.audio_encoder = name.clone(),
            }
            let error = validate_settings(&sample_settings(vec![preset])).unwrap_err();
            assert!(
                matches!(
                    error,
                    SettingsValidationError::InvalidEncoderName { field: error_field, .. }
                        if error_field == field
                ),
                "field {field:?}, name {name:?}: got {error:?}"
            );
        }
    }
}

#[test]
fn accepts_the_encoder_names_the_capability_probe_reports() {
    for name in [
        "libx264",
        "h264_videotoolbox",
        "libsvtav1",
        "aac",
        "aac_at",
        "libopus",
        "libmp3lame",
        "flac",
        "alac",
    ] {
        let mut preset = sample_preset("preset-1");
        preset.video_encoder = name.to_owned();
        preset.audio_encoder = name.to_owned();
        assert!(
            validate_settings(&sample_settings(vec![preset])).is_ok(),
            "rejected {name}"
        );
    }
}

#[test]
fn resolution_and_frame_rate_source_and_custom_round_trip() {
    let resolution_source = ResolutionSetting::Source;
    let json = serde_json::to_string(&resolution_source).unwrap();
    assert_eq!(
        serde_json::from_str::<ResolutionSetting>(&json).unwrap(),
        resolution_source
    );

    let resolution_custom = ResolutionSetting::Custom(Resolution { w: 1920, h: 1080 });
    let json = serde_json::to_string(&resolution_custom).unwrap();
    assert_eq!(
        serde_json::from_str::<ResolutionSetting>(&json).unwrap(),
        resolution_custom
    );

    let frame_rate_source = FrameRateSetting::Source;
    let json = serde_json::to_string(&frame_rate_source).unwrap();
    assert_eq!(
        serde_json::from_str::<FrameRateSetting>(&json).unwrap(),
        frame_rate_source
    );

    let frame_rate_custom = FrameRateSetting::Rate(Rational::new(30, 1).unwrap());
    let json = serde_json::to_string(&frame_rate_custom).unwrap();
    assert_eq!(
        serde_json::from_str::<FrameRateSetting>(&json).unwrap(),
        frame_rate_custom
    );
}

// -- The three ADR 023 audio fields. --

#[test]
fn a_preset_without_the_audio_keys_reads_as_the_behaviour_from_before_adr_023() {
    // ADR 023: an older document must render the same command line as before, byte for
    // byte, so each absent key reads as the value the renderer used to hard-code -- no
    // `-b:a`, 48000 Hz, stereo -- and never as `source`.
    let preset: Preset = serde_json::from_value(pre_adr_023_preset_json()).unwrap();
    assert_eq!(preset.audio_bitrate, None);
    assert_eq!(
        preset.audio_sample_rate,
        AudioSampleRateSetting::Fixed(48_000)
    );
    assert_eq!(preset.audio_channels, AudioChannels::Stereo);
    assert_eq!(
        AudioSampleRateSetting::default(),
        AudioSampleRateSetting::Fixed(48_000)
    );
    assert_eq!(AudioChannels::default(), AudioChannels::Stereo);
    assert!(validate_settings(&sample_settings(vec![preset])).is_ok());
}

#[test]
fn a_saved_preset_always_writes_the_rate_and_channels_and_omits_an_unset_bitrate() {
    let mut preset = sample_preset("preset-1");
    let value = serde_json::to_value(&preset).unwrap();
    let object = value.as_object().unwrap();
    assert!(!object.contains_key("audioBitrate"), "{value}");
    assert_eq!(value["audioSampleRate"], serde_json::json!(48_000));
    assert_eq!(value["audioChannels"], serde_json::json!("stereo"));

    preset.audio_bitrate = Some(320);
    preset.audio_sample_rate = AudioSampleRateSetting::Source;
    preset.audio_channels = AudioChannels::Source;
    let value = serde_json::to_value(&preset).unwrap();
    assert_eq!(value["audioBitrate"], serde_json::json!(320));
    assert_eq!(value["audioSampleRate"], serde_json::json!("source"));
    assert_eq!(value["audioChannels"], serde_json::json!("source"));
}

#[test]
fn a_null_audio_bitrate_still_deserializes_as_unset() {
    // The same tolerance `ffmpegPath` has: `#[serde(default)]` on an `Option` also accepts
    // an explicit `null`, so the interface can clear the value either way.
    let mut value = pre_adr_023_preset_json();
    value["audioBitrate"] = serde_json::Value::Null;
    let preset: Preset = serde_json::from_value(value).unwrap();
    assert_eq!(preset.audio_bitrate, None);
}

#[test]
fn every_audio_value_round_trips_through_a_preset() {
    for bitrate in [None, Some(MIN_AUDIO_BITRATE_KBPS), Some(320), Some(1536)] {
        for sample_rate in [
            AudioSampleRateSetting::Source,
            AudioSampleRateSetting::Fixed(44_100),
            AudioSampleRateSetting::Fixed(MAX_AUDIO_SAMPLE_RATE),
        ] {
            for channels in [
                AudioChannels::Source,
                AudioChannels::Stereo,
                AudioChannels::Mono,
            ] {
                let mut preset = sample_preset("preset-1");
                preset.audio_bitrate = bitrate;
                preset.audio_sample_rate = sample_rate;
                preset.audio_channels = channels;
                let json = serde_json::to_string(&preset).unwrap();
                assert_eq!(
                    serde_json::from_str::<Preset>(&json).unwrap(),
                    preset,
                    "{json}"
                );
            }
        }
    }
}

#[test]
fn audio_sample_rate_reads_the_word_source_or_an_integer() {
    assert_eq!(
        serde_json::from_str::<AudioSampleRateSetting>(r#""source""#).unwrap(),
        AudioSampleRateSetting::Source
    );
    assert_eq!(
        serde_json::from_str::<AudioSampleRateSetting>("44100").unwrap(),
        AudioSampleRateSetting::Fixed(44_100)
    );
    assert_eq!(
        serde_json::to_string(&AudioSampleRateSetting::Source).unwrap(),
        r#""source""#
    );
    assert_eq!(
        serde_json::to_string(&AudioSampleRateSetting::Fixed(96_000)).unwrap(),
        "96000"
    );
}

#[test]
fn a_wrong_audio_sample_rate_shape_names_the_expectation() {
    // The reason for the hand-written `Visitor`: an untagged enum would report "data did not
    // match any variant" and name neither the field nor the expected shape.
    for json in [
        r#""src""#,
        r#""48000""#,
        "48000.5",
        "-1",
        "4294967296",
        r#"{"hz": 48000}"#,
        "[48000]",
        "true",
    ] {
        let error = serde_json::from_str::<AudioSampleRateSetting>(json).unwrap_err();
        let message = error.to_string();
        assert!(
            message.contains("\"source\"") && message.contains("integer sample rate"),
            "{json}: {message}"
        );
    }
}

#[test]
fn a_null_audio_sample_rate_is_rejected_with_the_expected_shape() {
    // `audioBitrate` accepts an explicit `null` as unset, but `audioSampleRate` has no unset
    // value: only an absent key reads as the default. A `null` is a wrong shape.
    let error = serde_json::from_str::<AudioSampleRateSetting>("null").unwrap_err();
    let message = error.to_string();
    assert!(
        message.contains("\"source\"") && message.contains("integer sample rate"),
        "message was: {message}"
    );

    let mut value = pre_adr_023_preset_json();
    value["audioSampleRate"] = serde_json::Value::Null;
    let error = serde_json::from_value::<Preset>(value).unwrap_err();
    let message = error.to_string();
    assert!(
        message.contains("\"source\"") && message.contains("integer sample rate"),
        "message was: {message}"
    );
}

#[test]
fn a_capitalized_source_sample_rate_is_rejected_with_the_expected_shape() {
    // The word is matched exactly, as `audioChannels` matches its words.
    let error = serde_json::from_str::<AudioSampleRateSetting>(r#""Source""#).unwrap_err();
    let message = error.to_string();
    assert!(
        message.contains("\"source\"") && message.contains("integer sample rate"),
        "message was: {message}"
    );

    let mut value = pre_adr_023_preset_json();
    value["audioSampleRate"] = serde_json::json!("Source");
    let error = serde_json::from_value::<Preset>(value).unwrap_err();
    let message = error.to_string();
    assert!(
        message.contains("\"source\"") && message.contains("integer sample rate"),
        "message was: {message}"
    );
}

#[test]
fn audio_channels_round_trip_and_an_unknown_word_is_rejected() {
    for (channels, wire) in [
        (AudioChannels::Source, "source"),
        (AudioChannels::Stereo, "stereo"),
        (AudioChannels::Mono, "mono"),
    ] {
        let json = serde_json::to_string(&channels).unwrap();
        assert_eq!(json, format!("\"{wire}\""), "channels were: {channels:?}");
        assert_eq!(
            serde_json::from_str::<AudioChannels>(&json).unwrap(),
            channels
        );
    }

    for json in [r#""surround""#, r#""Stereo""#, r#""5.1""#, "2"] {
        assert!(
            serde_json::from_str::<AudioChannels>(json).is_err(),
            "accepted {json}"
        );
    }
    let mut value = pre_adr_023_preset_json();
    value["audioChannels"] = serde_json::json!("surround");
    let error = serde_json::from_value::<Preset>(value).unwrap_err();
    assert!(
        error.to_string().contains("unknown variant"),
        "message was: {error}"
    );
}

#[test]
fn enforces_the_audio_bitrate_bounds() {
    for bitrate in [
        None,
        Some(MIN_AUDIO_BITRATE_KBPS),
        Some(MAX_AUDIO_BITRATE_KBPS),
    ] {
        let mut preset = sample_preset("preset-1");
        preset.audio_bitrate = bitrate;
        assert!(
            validate_settings(&sample_settings(vec![preset])).is_ok(),
            "rejected {bitrate:?}"
        );
    }

    for bitrate in [0, MIN_AUDIO_BITRATE_KBPS - 1, MAX_AUDIO_BITRATE_KBPS + 1] {
        let mut preset = sample_preset("preset-1");
        preset.audio_bitrate = Some(bitrate);
        let other = sample_preset("preset-0");
        assert_eq!(
            validate_settings(&sample_settings(vec![other, preset])),
            Err(SettingsValidationError::AudioBitrateOutOfRange {
                index: 1,
                value: bitrate
            })
        );
    }
}

#[test]
fn enforces_the_audio_sample_rate_bounds_and_accepts_source() {
    for sample_rate in [
        AudioSampleRateSetting::Source,
        AudioSampleRateSetting::Fixed(MIN_AUDIO_SAMPLE_RATE),
        AudioSampleRateSetting::Fixed(MAX_AUDIO_SAMPLE_RATE),
    ] {
        let mut preset = sample_preset("preset-1");
        preset.audio_sample_rate = sample_rate;
        assert!(
            validate_settings(&sample_settings(vec![preset])).is_ok(),
            "rejected {sample_rate:?}"
        );
    }

    for rate in [0, MIN_AUDIO_SAMPLE_RATE - 1, MAX_AUDIO_SAMPLE_RATE + 1] {
        let mut preset = sample_preset("preset-1");
        preset.audio_sample_rate = AudioSampleRateSetting::Fixed(rate);
        let other = sample_preset("preset-0");
        assert_eq!(
            validate_settings(&sample_settings(vec![other, preset])),
            Err(SettingsValidationError::AudioSampleRateOutOfRange {
                index: 1,
                value: rate
            })
        );
    }
}

#[test]
fn enforces_the_audio_gain_bounds() {
    for gain in [
        MIN_AUDIO_GAIN_TENTHS_DB,
        -10,
        0,
        5,
        MAX_AUDIO_GAIN_TENTHS_DB,
    ] {
        let mut preset = sample_preset("preset-1");
        preset.audio_gain_tenths_db = gain;
        assert!(
            validate_settings(&sample_settings(vec![preset])).is_ok(),
            "rejected {gain}"
        );
    }

    for gain in [
        i32::MIN,
        MIN_AUDIO_GAIN_TENTHS_DB - 1,
        MAX_AUDIO_GAIN_TENTHS_DB + 1,
        i32::MAX,
    ] {
        let mut preset = sample_preset("preset-1");
        preset.audio_gain_tenths_db = gain;
        let other = sample_preset("preset-0");
        assert_eq!(
            validate_settings(&sample_settings(vec![other, preset])),
            Err(SettingsValidationError::AudioGainOutOfRange {
                index: 1,
                value: gain
            })
        );
    }
}

#[test]
fn the_audio_ranges_are_the_ones_adr_023_states() {
    // The frontend holds its own copy of these bounds (ADR 023), so both sides pin them.
    assert_eq!(MIN_AUDIO_BITRATE_KBPS, 8);
    assert_eq!(MAX_AUDIO_BITRATE_KBPS, 1536);
    assert_eq!(MIN_AUDIO_SAMPLE_RATE, 8_000);
    assert_eq!(MAX_AUDIO_SAMPLE_RATE, 192_000);
    // ADR 054 adds the gain, in tenths of a decibel.
    assert_eq!(MIN_AUDIO_GAIN_TENTHS_DB, -200);
    assert_eq!(MAX_AUDIO_GAIN_TENTHS_DB, 200);
}

#[test]
fn the_audio_range_errors_name_the_field_and_the_value() {
    let bitrate = SettingsValidationError::AudioBitrateOutOfRange {
        index: 3,
        value: 2000,
    }
    .to_string();
    assert!(
        bitrate.contains("presets[3].audioBitrate") && bitrate.contains("2000"),
        "message was: {bitrate}"
    );
    let sample_rate = SettingsValidationError::AudioSampleRateOutOfRange {
        index: 4,
        value: 7_999,
    }
    .to_string();
    assert!(
        sample_rate.contains("presets[4].audioSampleRate") && sample_rate.contains("7999"),
        "message was: {sample_rate}"
    );
}

#[test]
fn rejects_a_quality_value_outside_its_kinds_range() {
    for (kind, value) in [(QualityKind::Crf, 0), (QualityKind::Crf, 63)] {
        let mut preset = sample_preset("preset-1");
        preset.quality = Quality { kind, value };
        assert!(validate_settings(&sample_settings(vec![preset])).is_ok());
    }

    for (kind, value) in [
        (QualityKind::Crf, 64),
        (QualityKind::Bitrate, 0),
        (QualityKind::QualityScale, 101),
    ] {
        let mut preset = sample_preset("preset-1");
        preset.quality = Quality { kind, value };
        assert!(matches!(
            validate_settings(&sample_settings(vec![preset])),
            Err(SettingsValidationError::QualityOutOfRange { .. })
        ));
    }
}

#[test]
fn enforces_the_bitrate_and_quality_scale_bounds() {
    let mut at_bitrate_cap = sample_preset("preset-1");
    at_bitrate_cap.quality = Quality {
        kind: QualityKind::Bitrate,
        value: 200_000,
    };
    assert!(validate_settings(&sample_settings(vec![at_bitrate_cap])).is_ok());

    let mut over_bitrate_cap = sample_preset("preset-1");
    over_bitrate_cap.quality = Quality {
        kind: QualityKind::Bitrate,
        value: 200_001,
    };
    assert!(matches!(
        validate_settings(&sample_settings(vec![over_bitrate_cap])),
        Err(SettingsValidationError::QualityOutOfRange { .. })
    ));

    let mut min_quality_scale = sample_preset("preset-1");
    min_quality_scale.quality = Quality {
        kind: QualityKind::QualityScale,
        value: 1,
    };
    assert!(validate_settings(&sample_settings(vec![min_quality_scale])).is_ok());

    let mut max_quality_scale = sample_preset("preset-1");
    max_quality_scale.quality = Quality {
        kind: QualityKind::QualityScale,
        value: 100,
    };
    assert!(validate_settings(&sample_settings(vec![max_quality_scale])).is_ok());
}

#[test]
fn rejects_a_zero_or_oversized_resolution() {
    for resolution in [
        Resolution { w: 0, h: 1080 },
        Resolution { w: 1920, h: 0 },
        Resolution {
            w: MAX_RESOLUTION_DIMENSION + 1,
            h: 1080,
        },
        Resolution {
            w: 1920,
            h: MAX_RESOLUTION_DIMENSION + 1,
        },
    ] {
        let mut preset = sample_preset("preset-1");
        preset.resolution = ResolutionSetting::Custom(resolution);
        assert!(matches!(
            validate_settings(&sample_settings(vec![preset])),
            Err(SettingsValidationError::InvalidResolution { .. })
        ));
    }

    // The cap itself is inclusive on both axes.
    let mut preset = sample_preset("preset-1");
    preset.resolution = ResolutionSetting::Custom(Resolution {
        w: MAX_RESOLUTION_DIMENSION,
        h: MAX_RESOLUTION_DIMENSION,
    });
    assert!(validate_settings(&sample_settings(vec![preset])).is_ok());
}

#[test]
fn rejects_a_non_positive_or_unsafe_frame_rate() {
    for rate in [Rational::new(0, 1).unwrap(), Rational::new(-30, 1).unwrap()] {
        let mut preset = sample_preset("preset-1");
        preset.frame_rate = FrameRateSetting::Rate(rate);
        assert!(matches!(
            validate_settings(&sample_settings(vec![preset])),
            Err(SettingsValidationError::InvalidFrameRate { .. })
        ));
    }

    // A safe positive numerator paired with a denominator outside the JavaScript safe
    // integer range must be rejected as unsafe, not silently accepted.
    let mut preset = sample_preset("preset-1");
    preset.frame_rate = FrameRateSetting::Rate(Rational::new(1, i64::MAX).unwrap());
    assert!(matches!(
        validate_settings(&sample_settings(vec![preset])),
        Err(SettingsValidationError::UnsafeInteger { .. })
    ));
}

#[test]
fn rejects_empty_and_duplicate_preset_ids() {
    let empty_id_preset = sample_preset("");
    assert!(matches!(
        validate_settings(&sample_settings(vec![empty_id_preset])),
        Err(SettingsValidationError::EmptyPresetId { index: 0 })
    ));

    // A whitespace-only id must be rejected the same way, matching the trimmed check
    // already applied to the preset name.
    let whitespace_id_preset = sample_preset("   ");
    assert!(matches!(
        validate_settings(&sample_settings(vec![whitespace_id_preset])),
        Err(SettingsValidationError::EmptyPresetId { index: 0 })
    ));

    let first = sample_preset("dup");
    let second = sample_preset("dup");
    assert!(matches!(
        validate_settings(&sample_settings(vec![first, second])),
        Err(SettingsValidationError::DuplicatePresetId { index: 1 })
    ));
}

#[test]
fn allows_duplicate_preset_names() {
    let mut first = sample_preset("preset-1");
    first.name = "Web 1080p".to_owned();
    let mut second = sample_preset("preset-2");
    second.name = "Web 1080p".to_owned();
    assert!(validate_settings(&sample_settings(vec![first, second])).is_ok());
}

#[test]
fn rejects_a_blank_or_over_long_preset_name() {
    let mut blank = sample_preset("preset-1");
    blank.name = "   ".to_owned();
    assert!(matches!(
        validate_settings(&sample_settings(vec![blank])),
        Err(SettingsValidationError::EmptyPresetName { .. })
    ));

    // A multi-byte character proves the count uses `chars()`, not the byte length:
    // "\u{e9}" is two bytes in UTF-8 but one char.
    let mut too_long = sample_preset("preset-2");
    too_long.name = "\u{e9}".repeat(MAX_PRESET_NAME_CHARS + 1);
    assert!(matches!(
        validate_settings(&sample_settings(vec![too_long])),
        Err(SettingsValidationError::PresetNameTooLong { chars, .. })
            if chars == MAX_PRESET_NAME_CHARS + 1
    ));
}

#[test]
fn rejects_more_presets_than_the_cap() {
    let over_cap: Vec<Preset> = (0..=MAX_PRESETS)
        .map(|index| sample_preset(&format!("preset-{index}")))
        .collect();
    assert!(matches!(
        validate_settings(&sample_settings(over_cap)),
        Err(SettingsValidationError::TooManyPresets { count })
            if count == MAX_PRESETS + 1
    ));

    let at_cap: Vec<Preset> = (0..MAX_PRESETS)
        .map(|index| sample_preset(&format!("preset-{index}")))
        .collect();
    assert!(validate_settings(&sample_settings(at_cap)).is_ok());
}

#[test]
fn rejects_an_active_preset_id_that_names_nothing() {
    let mut settings = sample_settings(vec![sample_preset("preset-1")]);
    settings.active_preset_id = Some("missing".to_owned());
    assert!(matches!(
        validate_settings(&settings),
        Err(SettingsValidationError::UnknownActivePreset { preset_id })
            if preset_id == "missing"
    ));
}

#[test]
fn accepts_no_active_preset_alongside_a_non_empty_preset_list() {
    let settings = sample_settings(vec![sample_preset("preset-1"), sample_preset("preset-2")]);
    assert!(validate_settings(&settings).is_ok());
}

#[test]
fn rejects_a_blank_or_nul_bearing_ffmpeg_path() {
    for path in ["", "   ", "/opt/homebrew/bin/ffmpeg\0"] {
        let mut settings = sample_settings(vec![]);
        settings.ffmpeg_path = Some(path.to_owned());
        assert!(
            matches!(
                validate_settings(&settings),
                Err(SettingsValidationError::InvalidFfmpegPath)
            ),
            "accepted {path:?}"
        );
    }
}

#[test]
fn accepts_a_path_that_does_not_exist() {
    let mut settings = sample_settings(vec![]);
    settings.ffmpeg_path = Some("/this/path/does/not/exist/ffmpeg".to_owned());
    assert!(validate_settings(&settings).is_ok());
}

#[test]
fn round_trips_every_container_and_quality_kind() {
    for (container, wire) in [
        (Container::Mp4, "mp4"),
        (Container::Mov, "mov"),
        (Container::Mkv, "mkv"),
    ] {
        let json = serde_json::to_string(&container).unwrap();
        assert_eq!(json, format!("\"{wire}\""), "container was: {container:?}");
        assert_eq!(serde_json::from_str::<Container>(&json).unwrap(), container);
    }
    for (kind, wire) in [
        (QualityKind::Crf, "crf"),
        (QualityKind::Cq, "cq"),
        (QualityKind::Bitrate, "bitrate"),
        (QualityKind::QualityScale, "qualityScale"),
    ] {
        let json = serde_json::to_string(&kind).unwrap();
        assert_eq!(json, format!("\"{wire}\""), "kind was: {kind:?}");
        assert_eq!(serde_json::from_str::<QualityKind>(&json).unwrap(), kind);
    }
}

#[test]
fn rejects_a_schema_version_other_than_the_current_one() {
    // Versions 1 to 4 too: `load` upgrades such a document before it validates, so only a
    // caller that sends one of them reaches this check with it, and a save never writes it.
    for found in [0, 1, 2, 3, 4, 6] {
        let mut settings = sample_settings(vec![]);
        settings.schema_version = found;
        assert_eq!(
            validate_settings(&settings),
            Err(SettingsValidationError::SchemaVersion { found, expected: 5 })
        );
    }
    assert_eq!(CURRENT_SCHEMA_VERSION, 5);
    assert_eq!(FIRST_RELEASE_SCHEMA_VERSION, 1);
    assert_eq!(SECOND_RELEASE_SCHEMA_VERSION, 2);
    assert_eq!(THIRD_RELEASE_SCHEMA_VERSION, 3);
    assert_eq!(FOURTH_RELEASE_SCHEMA_VERSION, 4);
}

#[test]
fn validate_settings_accepts_a_well_formed_document() {
    let mut custom_preset = sample_preset("custom");
    custom_preset.resolution = ResolutionSetting::Custom(Resolution { w: 1280, h: 720 });
    custom_preset.frame_rate = FrameRateSetting::Rate(Rational::new(24, 1).unwrap());
    let mut settings = sample_settings(vec![sample_preset("default"), custom_preset]);
    settings.active_preset_id = Some("default".to_owned());
    settings.ffmpeg_path = Some("/opt/homebrew/bin/ffmpeg".to_owned());
    assert!(validate_settings(&settings).is_ok());
}

// -- The schema-2 preset fields: the pixel format, the encoder options, and `cq`. --

#[test]
fn a_saved_preset_always_writes_the_pixel_format_and_both_option_lists() {
    let mut preset = sample_preset("preset-1");
    let value = serde_json::to_value(&preset).unwrap();
    assert_eq!(value["pixelFormat"], serde_json::json!("yuv420p"));
    assert_eq!(value["videoOptions"], serde_json::json!([]));
    assert_eq!(value["audioOptions"], serde_json::json!([]));

    preset.pixel_format = "p010le".to_owned();
    preset.video_options = vec![option("preset", "slow"), option("tag", "hvc1")];
    preset.audio_options = vec![option("aac_coder", "twoloop")];
    let value = serde_json::to_value(&preset).unwrap();
    assert_eq!(value["pixelFormat"], serde_json::json!("p010le"));
    assert_eq!(
        value["videoOptions"],
        serde_json::json!([
            {"name": "preset", "value": "slow"},
            {"name": "tag", "value": "hvc1"},
        ])
    );
    assert_eq!(
        value["audioOptions"],
        serde_json::json!([{"name": "aac_coder", "value": "twoloop"}])
    );
    assert_eq!(serde_json::from_value::<Preset>(value).unwrap(), preset);
}

#[test]
fn a_preset_without_the_schema_2_keys_reads_as_the_export_of_version_1() {
    let preset: Preset = serde_json::from_value(pre_adr_023_preset_json()).unwrap();
    assert_eq!(preset.pixel_format, DEFAULT_PIXEL_FORMAT);
    assert_eq!(DEFAULT_PIXEL_FORMAT, "yuv420p");
    assert!(preset.video_options.is_empty());
    assert!(preset.audio_options.is_empty());
}

// -- The schema-3 preset field: the audio gain (ADR 054). --

#[test]
fn a_preset_without_the_gain_key_reads_as_no_gain() {
    let preset: Preset = serde_json::from_value(pre_adr_023_preset_json()).unwrap();
    assert_eq!(preset.audio_gain_tenths_db, 0);
}

#[test]
fn a_saved_preset_always_writes_the_gain() {
    let mut preset = sample_preset("preset-1");
    let value = serde_json::to_value(&preset).unwrap();
    assert_eq!(value["audioGainTenthsDb"], serde_json::json!(0));

    preset.audio_gain_tenths_db = -15;
    let value = serde_json::to_value(&preset).unwrap();
    assert_eq!(value["audioGainTenthsDb"], serde_json::json!(-15));
    assert_eq!(serde_json::from_value::<Preset>(value).unwrap(), preset);
}

#[test]
fn the_gain_refuses_a_fraction_and_a_string() {
    for gain in [serde_json::json!(-1.5), serde_json::json!("-15")] {
        let mut value = pre_adr_023_preset_json();
        value["audioGainTenthsDb"] = gain.clone();
        assert!(
            serde_json::from_value::<Preset>(value).is_err(),
            "accepted {gain}"
        );
    }
}

// -- The schema-4 preset field: the default of the Adjust switch (ADR 080). --

#[test]
fn a_preset_without_the_adjust_key_keeps_the_switch_off() {
    let preset: Preset = serde_json::from_value(pre_adr_023_preset_json()).unwrap();
    assert!(!preset.adjust_audio_gain_by_default);
}

#[test]
fn a_saved_preset_always_writes_the_adjust_key() {
    let mut preset = sample_preset("preset-1");
    let value = serde_json::to_value(&preset).unwrap();
    assert_eq!(value["adjustAudioGainByDefault"], serde_json::json!(false));

    preset.adjust_audio_gain_by_default = true;
    let value = serde_json::to_value(&preset).unwrap();
    assert_eq!(value["adjustAudioGainByDefault"], serde_json::json!(true));
    assert_eq!(serde_json::from_value::<Preset>(value).unwrap(), preset);
}

#[test]
fn the_adjust_key_refuses_a_value_that_is_not_a_boolean() {
    for adjust in [
        serde_json::json!(1),
        serde_json::json!("true"),
        serde_json::Value::Null,
    ] {
        let mut value = pre_adr_023_preset_json();
        value["adjustAudioGainByDefault"] = adjust.clone();
        assert!(
            serde_json::from_value::<Preset>(value).is_err(),
            "accepted {adjust}"
        );
    }
}

// -- The schema-5 preset field: the default of the stream switches (ADR 087). --

#[test]
fn a_preset_without_the_streams_key_starts_with_both_streams() {
    let preset: Preset = serde_json::from_value(pre_adr_023_preset_json()).unwrap();
    assert_eq!(preset.default_streams, ExportStreams::VideoAndAudio);
    assert_eq!(default_streams(), ExportStreams::VideoAndAudio);
}

#[test]
fn a_saved_preset_always_writes_the_streams_key_and_reads_each_value_back() {
    for (streams, wire) in [
        (ExportStreams::VideoAndAudio, "videoAndAudio"),
        (ExportStreams::VideoOnly, "videoOnly"),
        (ExportStreams::AudioOnly, "audioOnly"),
    ] {
        let mut preset = sample_preset("preset-1");
        preset.default_streams = streams;
        let value = serde_json::to_value(&preset).unwrap();
        assert_eq!(value["defaultStreams"], serde_json::json!(wire));
        assert_eq!(serde_json::from_value::<Preset>(value).unwrap(), preset);
        // The same value checks as a whole document, whatever the default.
        assert!(validate_settings(&sample_settings(vec![preset])).is_ok());
    }
}

#[test]
fn the_streams_key_refuses_an_unknown_value() {
    for streams in [
        serde_json::json!("both"),
        serde_json::json!("VideoAndAudio"),
        serde_json::json!("video_only"),
        serde_json::json!(""),
        serde_json::json!(1),
        serde_json::json!(true),
        serde_json::json!({ "video": true, "audio": false }),
        serde_json::Value::Null,
    ] {
        let mut value = pre_adr_023_preset_json();
        value["defaultStreams"] = streams.clone();
        assert!(
            serde_json::from_value::<Preset>(value).is_err(),
            "accepted {streams}"
        );
    }
}

#[test]
fn an_option_entry_refuses_an_unknown_or_missing_key() {
    let mut value = pre_adr_023_preset_json();
    value["videoOptions"] = serde_json::json!([{"name": "g", "value": "1", "scope": "v"}]);
    let error = serde_json::from_value::<Preset>(value).unwrap_err();
    assert!(
        error.to_string().contains("unknown field"),
        "message was: {error}"
    );

    let mut value = pre_adr_023_preset_json();
    value["videoOptions"] = serde_json::json!([{"name": "g"}]);
    assert!(serde_json::from_value::<Preset>(value).is_err());
}

#[test]
fn enforces_the_constant_quality_range() {
    for value in [MIN_CONSTANT_QUALITY, 25, MAX_CONSTANT_QUALITY] {
        let mut preset = sample_preset("preset-1");
        preset.quality = Quality {
            kind: QualityKind::Cq,
            value,
        };
        assert!(
            validate_settings(&sample_settings(vec![preset])).is_ok(),
            "rejected cq {value}"
        );
    }
    // NVENC reads 0 as "choose automatically", so 0 is not a quality.
    for value in [0, MAX_CONSTANT_QUALITY + 1] {
        let mut preset = sample_preset("preset-1");
        preset.quality = Quality {
            kind: QualityKind::Cq,
            value,
        };
        assert_eq!(
            validate_settings(&sample_settings(vec![preset])),
            Err(SettingsValidationError::QualityOutOfRange {
                index: 0,
                kind: QualityKind::Cq,
                value
            })
        );
    }
    assert_eq!((MIN_CONSTANT_QUALITY, MAX_CONSTANT_QUALITY), (1, 63));
}

#[test]
fn enforces_the_pixel_format_rule() {
    for name in ["yuv420p", "yuv420p10le", "p010le", "nv12", "gbrap16le"] {
        let mut preset = sample_preset("preset-1");
        preset.pixel_format = name.to_owned();
        assert!(
            validate_settings(&sample_settings(vec![preset])).is_ok(),
            "rejected {name}"
        );
    }
    let mut longest = sample_preset("preset-1");
    longest.pixel_format = "a".repeat(MAX_PIXEL_FORMAT_CHARS);
    assert!(validate_settings(&sample_settings(vec![longest])).is_ok());

    // A `:`, `,`, `;`, `[`, or `]` would change the filter graph the name is written into.
    for name in [
        String::new(),
        "YUV420P".to_owned(),
        "yuv420p:x".to_owned(),
        "yuv420p,scale=2:2".to_owned(),
        "yuv420p[v];".to_owned(),
        "yuv 420p".to_owned(),
        "-yuv420p".to_owned(),
        "a".repeat(MAX_PIXEL_FORMAT_CHARS + 1),
    ] {
        let mut preset = sample_preset("preset-1");
        preset.pixel_format = name.clone();
        let other = sample_preset("preset-0");
        assert_eq!(
            validate_settings(&sample_settings(vec![other, preset])),
            Err(SettingsValidationError::InvalidPixelFormat { index: 1 }),
            "accepted {name:?}"
        );
    }
}

#[test]
fn accepts_the_encoder_options_of_the_seeds_and_of_common_command_lines() {
    let mut preset = sample_preset("preset-1");
    preset.video_options = vec![
        option("preset", "slow"),
        option(
            "x264-params",
            "aq-mode=3:aq-strength=0.9:psy-rd=0.8,0.0:deblock=0,0",
        ),
        option("profile", "main10"),
        option("tag", "hvc1"),
        option("b_ref_mode", "middle"),
        option("rc-lookahead", "32"),
        option("g", "-1"),
        option("maxrate", "24M"),
        option("a.b", "x y z"),
    ];
    preset.audio_options = vec![option("profile", "aac_low"), option("cutoff", "20000")];
    assert!(validate_settings(&sample_settings(vec![preset])).is_ok());
}

#[test]
fn refuses_an_option_name_outside_the_character_rule() {
    for (stream, list) in [
        (OptionStream::Video, "video"),
        (OptionStream::Audio, "audio"),
    ] {
        for name in [
            String::new(),
            "-g".to_owned(),
            "/filter_complex".to_owned(),
            "profile:v".to_owned(),
            "1pass".to_owned(),
            "_x".to_owned(),
            "a b".to_owned(),
            "é".to_owned(),
            "a".repeat(MAX_OPTION_NAME_CHARS + 1),
        ] {
            let mut preset = sample_preset("preset-1");
            let options = vec![option("preset", "slow"), option(&name, "1")];
            match stream {
                OptionStream::Video => preset.video_options = options,
                OptionStream::Audio => preset.audio_options = options,
            }
            assert_eq!(
                validate_settings(&sample_settings(vec![preset])),
                Err(SettingsValidationError::InvalidOptionName {
                    index: 0,
                    stream,
                    option: 1
                }),
                "{list}: accepted {name:?}"
            );
        }
    }
    let mut longest = sample_preset("preset-1");
    longest.video_options = vec![option(&"a".repeat(MAX_OPTION_NAME_CHARS), "1")];
    assert!(validate_settings(&sample_settings(vec![longest])).is_ok());
}

#[test]
fn refuses_every_denied_option_name_in_both_lists() {
    // `noshortest` is named on its own: fftools reads `-noshortest` as `-shortest` set to
    // false, and the option takes no argument either way.
    assert!(DENIED_OPTION_NAMES.contains(&"shortest"));
    assert!(DENIED_OPTION_NAMES.contains(&"noshortest"));
    for name in DENIED_OPTION_NAMES {
        for stream in [OptionStream::Video, OptionStream::Audio] {
            let mut preset = sample_preset("preset-1");
            let options = vec![option(name, "1")];
            match stream {
                OptionStream::Video => preset.video_options = options,
                OptionStream::Audio => preset.audio_options = options,
            }
            assert_eq!(
                validate_settings(&sample_settings(vec![preset])),
                Err(SettingsValidationError::DeniedOptionName {
                    index: 0,
                    stream,
                    option: 0
                }),
                "accepted {name} for {stream}"
            );
        }
    }
    // The comparison is exact: a name that only starts like a denied one is an encoder
    // option, such as the `mapping_family` of libopus.
    let mut preset = sample_preset("preset-1");
    preset.audio_options = vec![option("mapping_family", "1"), option("Y", "1")];
    assert!(validate_settings(&sample_settings(vec![preset])).is_ok());
}

#[test]
fn the_denied_option_names_are_unique_and_each_one_passes_the_name_rule() {
    // A name the character rule refuses could never reach the list check, so it would be
    // dead weight here, and a repeated name would hide a missing one.
    let unique: HashSet<&str> = DENIED_OPTION_NAMES.iter().copied().collect();
    assert_eq!(unique.len(), DENIED_OPTION_NAMES.len());
    for name in DENIED_OPTION_NAMES {
        assert!(is_valid_option_name(name), "{name}");
    }
    // The managed flags of the renderer, each one by name.
    for name in [
        "c",
        "codec",
        "f",
        "i",
        "y",
        "map",
        "filter_complex",
        "pix_fmt",
        "crf",
        "cq",
        "q",
        "b",
        "ar",
        "ac",
        "progress",
        "nostats",
        "loglevel",
        "copyts",
        "movflags",
        "ss",
        "t",
    ] {
        assert!(unique.contains(name), "{name}");
    }
}

#[test]
fn refuses_a_repeated_option_name_in_one_list_but_not_across_the_two() {
    let mut preset = sample_preset("preset-1");
    preset.video_options = vec![
        option("preset", "slow"),
        option("g", "250"),
        option("preset", "fast"),
    ];
    assert_eq!(
        validate_settings(&sample_settings(vec![preset])),
        Err(SettingsValidationError::DuplicateOptionName {
            index: 0,
            stream: OptionStream::Video,
            option: 2
        })
    );

    let mut preset = sample_preset("preset-1");
    preset.video_options = vec![option("profile", "main10")];
    preset.audio_options = vec![option("profile", "aac_low")];
    assert!(validate_settings(&sample_settings(vec![preset])).is_ok());
}

#[test]
fn enforces_the_option_value_rule() {
    let mut longest = sample_preset("preset-1");
    longest.video_options = vec![option("x", &"a".repeat(MAX_OPTION_VALUE_CHARS))];
    assert!(validate_settings(&sample_settings(vec![longest])).is_ok());
    // A multi-byte character proves the count uses `chars()`: "é" is two bytes. A preset
    // could not carry this value, because it renders past the byte limit of the lists.
    assert!(is_valid_option_value(&"é".repeat(MAX_OPTION_VALUE_CHARS)));
    assert!(!is_valid_option_value(
        &"é".repeat(MAX_OPTION_VALUE_CHARS + 1)
    ));

    for value in [
        String::new(),
        "a".repeat(MAX_OPTION_VALUE_CHARS + 1),
        "a\nb".to_owned(),
        "a\rb".to_owned(),
        "a\0b".to_owned(),
        // The Windows quoting would lengthen these past the counted budget.
        "a\"b".to_owned(),
        "C:\\x265\\".to_owned(),
    ] {
        let mut preset = sample_preset("preset-1");
        preset.audio_options = vec![option("x", &value)];
        assert_eq!(
            validate_settings(&sample_settings(vec![preset])),
            Err(SettingsValidationError::InvalidOptionValue {
                index: 0,
                stream: OptionStream::Audio,
                option: 0
            }),
            "accepted {value:?}"
        );
    }
}

#[test]
fn enforces_the_option_count_of_each_list() {
    let options = |count: usize| -> Vec<PresetOption> {
        (0..count)
            .map(|index| option(&format!("o{index}"), "1"))
            .collect()
    };
    let mut full = sample_preset("preset-1");
    full.video_options = options(MAX_PRESET_OPTIONS);
    full.audio_options = options(MAX_PRESET_OPTIONS);
    assert!(validate_settings(&sample_settings(vec![full])).is_ok());

    let mut over = sample_preset("preset-1");
    over.audio_options = options(MAX_PRESET_OPTIONS + 1);
    assert_eq!(
        validate_settings(&sample_settings(vec![over])),
        Err(SettingsValidationError::TooManyOptions {
            index: 0,
            stream: OptionStream::Audio,
            count: MAX_PRESET_OPTIONS + 1
        })
    );
    assert_eq!(MAX_PRESET_OPTIONS, 32);
}

#[test]
fn enforces_the_byte_limit_of_both_option_lists_together() {
    // `-x:v` is the flag, four bytes, and the value adds its own bytes.
    let flag_bytes = option("x", "").flag(OptionStream::Video).len();
    assert_eq!(flag_bytes, 4);
    assert_eq!(
        option("x", "abc").rendered_bytes(OptionStream::Audio),
        "-x:a".len() + "abc".len()
    );

    // Exactly the limit, split over both lists, passes: 2 × 505 bytes of video options and
    // 14 bytes of audio options.
    let mut at_limit = sample_preset("preset-1");
    at_limit.video_options = vec![
        option("xa", &"v".repeat(500)),
        option("xb", &"v".repeat(500)),
    ];
    at_limit.audio_options = vec![option("xc", &"a".repeat(9))];
    assert_eq!(
        option_list_bytes(OptionStream::Video, &at_limit.video_options)
            + option_list_bytes(OptionStream::Audio, &at_limit.audio_options),
        MAX_PRESET_OPTION_BYTES
    );
    assert!(validate_settings(&sample_settings(vec![at_limit.clone()])).is_ok());

    // One byte more is refused, and the audio list is the one that passed the limit.
    let mut over = at_limit.clone();
    over.audio_options[0].value.push('a');
    assert_eq!(
        validate_settings(&sample_settings(vec![over])),
        Err(SettingsValidationError::OptionsTooLong {
            index: 0,
            stream: OptionStream::Audio,
            bytes: MAX_PRESET_OPTION_BYTES + 1
        })
    );

    // The video list alone over the limit names the video list.
    let mut video_over = sample_preset("preset-1");
    video_over.video_options = (0..3)
        .map(|index| option(&format!("o{index}"), &"v".repeat(400)))
        .collect();
    assert!(matches!(
        validate_settings(&sample_settings(vec![video_over])),
        Err(SettingsValidationError::OptionsTooLong {
            stream: OptionStream::Video,
            ..
        })
    ));
    assert_eq!(MAX_PRESET_OPTION_BYTES, 1024);
}

#[test]
fn the_schema_2_errors_name_the_field_path() {
    for (error, path) in [
        (
            SettingsValidationError::InvalidPixelFormat { index: 2 },
            "presets[2].pixelFormat",
        ),
        (
            SettingsValidationError::DeniedOptionName {
                index: 1,
                stream: OptionStream::Video,
                option: 3,
            },
            "presets[1].videoOptions[3].name",
        ),
        (
            SettingsValidationError::InvalidOptionValue {
                index: 0,
                stream: OptionStream::Audio,
                option: 4,
            },
            "presets[0].audioOptions[4].value",
        ),
        (
            SettingsValidationError::TooManyOptions {
                index: 5,
                stream: OptionStream::Audio,
                count: 33,
            },
            "presets[5].audioOptions",
        ),
    ] {
        let message = error.to_string();
        assert!(message.contains(path), "{message}");
    }
}
