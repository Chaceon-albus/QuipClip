//! The settings file: load, save, restore, reset, older versions and the configured path of
//! FFmpeg.

use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

// -- File operations: load, save, restore, reset, and the permissive accessor. --

static TEST_DIRECTORY_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TestDirectory {
    path: PathBuf,
}
impl TestDirectory {
    fn new() -> Self {
        for _ in 0..1000 {
            let sequence = TEST_DIRECTORY_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "quipclip-settings-test-{}-{sequence}",
                std::process::id()
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self { path },
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => panic!("could not create test directory: {error}"),
            }
        }
        panic!("could not create a unique test directory")
    }
}
impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Run `f` on a background thread and wait up to `timeout` for it to finish.
/// [`restore_and_reset_do_not_deadlock`] uses this so that a real regression -- a
/// `*_locked` helper calling the public [`save`] and deadlocking on the non-reentrant
/// `Mutex` -- is reported instead of hanging forever.
///
/// A timeout here means the worker is stuck holding [`SETTINGS_LOCK`], and it will never
/// release it: the thread is detached and keeps running after this function returns, so
/// every other settings test in the same process would then block behind that same lock
/// forever. Returning `None` and letting the test merely fail would not prevent that; a
/// plain `cargo test` run would still hang past this one failing test. So a timeout here
/// ends the whole process instead, which fails fast rather than hanging CI to its job
/// timeout.
fn call_with_timeout<T: Send + 'static>(
    timeout: Duration,
    f: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let _ = sender.send(f());
    });
    match receiver.recv_timeout(timeout) {
        Ok(value) => Some(value),
        Err(_) => {
            // The worker still holds SETTINGS_LOCK and never will release it, so every
            // other settings test would block behind it. End the process instead of
            // hanging CI.
            eprintln!("settings deadlock probe timed out; the worker still holds SETTINGS_LOCK");
            std::process::exit(101);
        }
    }
}

#[test]
fn a_missing_file_loads_seeded_defaults_without_creating_it() {
    let directory = TestDirectory::new();
    let loaded = load(&directory.path).unwrap();
    assert!(loaded.seeded);
    assert_eq!(loaded.settings, defaults::seeded_settings());
    assert!(
        fs::read_dir(&directory.path).unwrap().next().is_none(),
        "load must not create the settings file, or anything else, in the directory"
    );
}

#[test]
fn a_missing_app_data_directory_also_loads_seeded_defaults_without_creating_it() {
    let directory = TestDirectory::new();
    let missing = directory.path.join("does-not-exist");
    let loaded = load(&missing).unwrap();
    assert!(loaded.seeded);
    assert_eq!(loaded.settings, defaults::seeded_settings());
    assert!(
        !missing.exists(),
        "load must not create the application data directory either"
    );
}

#[test]
fn save_then_load_round_trips_with_a_trailing_newline_and_no_leftover_temporary() {
    let directory = TestDirectory::new();
    let settings = sample_settings(vec![sample_preset("preset-1")]);
    let saved = save(&directory.path, &settings).unwrap();

    // The comparison is against what `save` RETURNED, not against what it was given: the
    // document that reached disk carries the bumped revision, and the caller's copy still
    // carries the revision its edit was based on.
    assert_eq!(settings.revision, 0);
    assert_eq!(saved.revision, 1);

    let loaded = load(&directory.path).unwrap();
    assert!(!loaded.seeded);
    assert_eq!(loaded.settings, saved);

    let path = directory.path.join(SETTINGS_FILE_NAME);
    assert_eq!(fs::read(&path).unwrap().last(), Some(&b'\n'));

    let leftover = fs::read_dir(&directory.path)
        .unwrap()
        .filter_map(|entry| entry.ok())
        .any(|entry| entry.file_name().to_string_lossy().contains(".tmp-"));
    assert!(!leftover, "a temporary settings file was left behind");
}

#[test]
fn save_refuses_to_overwrite_a_file_it_cannot_read_and_leaves_the_bytes_intact() {
    let directory = TestDirectory::new();
    let path = directory.path.join(SETTINGS_FILE_NAME);
    fs::write(&path, b"{ not json").unwrap();

    let settings = sample_settings(vec![sample_preset("preset-1")]);
    let error = save(&directory.path, &settings).unwrap_err();
    assert!(matches!(error, SettingsFileError::Unreadable));
    assert_eq!(fs::read(&path).unwrap(), b"{ not json");
}

#[test]
fn save_refuses_to_overwrite_a_file_from_a_future_schema_version() {
    let directory = TestDirectory::new();
    let path = directory.path.join(SETTINGS_FILE_NAME);
    // Syntactically valid JSON, and even a schema-envelope-valid future document, but
    // this build must still refuse it: ADR 013 requires a later build's document to
    // survive an older build's save rather than being overwritten.
    let original_bytes = format!(
        r#"{{"schemaVersion":{},"presets":[],"somethingNew":true}}"#,
        CURRENT_SCHEMA_VERSION + 1
    )
    .into_bytes();
    fs::write(&path, &original_bytes).unwrap();

    let settings = sample_settings(vec![sample_preset("preset-1")]);
    let error = save(&directory.path, &settings).unwrap_err();
    assert!(matches!(error, SettingsFileError::Unreadable));
    assert_eq!(fs::read(&path).unwrap(), original_bytes);
}

#[test]
fn save_refuses_to_overwrite_a_file_that_fails_validation() {
    let directory = TestDirectory::new();
    let path = directory.path.join(SETTINGS_FILE_NAME);
    // Well-formed JSON that deserializes cleanly but fails validate_settings: an unknown
    // activePresetId. The old "does this parse as JSON" guard would have accepted this
    // and overwritten it.
    let original_bytes = br#"{"schemaVersion":1,"presets":[],"activePresetId":"gone"}"#.to_vec();
    fs::write(&path, &original_bytes).unwrap();

    let settings = sample_settings(vec![sample_preset("preset-1")]);
    let error = save(&directory.path, &settings).unwrap_err();
    assert!(matches!(error, SettingsFileError::Unreadable));
    assert_eq!(fs::read(&path).unwrap(), original_bytes);
}

#[test]
fn save_into_a_missing_directory_creates_it_and_succeeds() {
    let directory = TestDirectory::new();
    let nested = directory.path.join("nested").join("app-data");
    assert!(!nested.exists());

    let settings = sample_settings(vec![sample_preset("preset-1")]);
    let saved = save(&nested, &settings).unwrap();

    assert!(nested.join(SETTINGS_FILE_NAME).is_file());
    assert_eq!(load(&nested).unwrap().settings, saved);
}

// -- The compare-and-swap on `Settings::revision`. --

#[test]
fn a_save_built_on_a_stale_document_is_refused_and_the_other_copys_presets_survive() {
    // This is the test that would have caught the fault. `SETTINGS_LOCK` is per-process,
    // so two QuipClip processes take two separate locks and the lock cannot order their
    // writes; before the revision comparison existed, the second save below silently
    // discarded every preset the first one had added.
    let directory = TestDirectory::new();

    // Copy A saves document A, landing it at revision 1.
    let first = sample_settings(vec![sample_preset("preset-a")]);
    let saved_first = save(&directory.path, &first).unwrap();
    assert_eq!(saved_first.revision, 1);

    // Copy B loads that document. This is the copy that goes stale.
    let stale = load(&directory.path).unwrap().settings;
    assert_eq!(stale.revision, 1);

    // Copy A loads, edits, and saves, landing the file at revision 2.
    let mut edited = load(&directory.path).unwrap().settings;
    edited.presets.push(sample_preset("preset-added-by-a"));
    let saved_second = save(&directory.path, &edited).unwrap();
    assert_eq!(saved_second.revision, 2);

    // Copy B now saves the document it loaded before that. It still carries revision 1
    // and a different preset list, so it must be refused.
    let mut stale_edit = stale;
    stale_edit.presets.push(sample_preset("preset-added-by-b"));
    let error = save(&directory.path, &stale_edit).unwrap_err();
    assert!(
        matches!(
            error,
            SettingsFileError::Conflict {
                expected: 1,
                found: 2
            }
        ),
        "got {error:?}"
    );

    // The bytes on disk still hold copy A's revision-2 preset list.
    let on_disk = load(&directory.path).unwrap().settings;
    assert_eq!(on_disk, saved_second);
    let ids: Vec<&str> = on_disk
        .presets
        .iter()
        .map(|preset| preset.id.as_str())
        .collect();
    assert_eq!(ids, vec!["preset-a", "preset-added-by-a"]);
}

#[test]
fn each_save_bumps_the_revision_and_returns_the_document_it_wrote() {
    let directory = TestDirectory::new();
    let mut document = sample_settings(vec![sample_preset("preset-1")]);

    // Each round feeds back the document the previous save RETURNED, which is the only
    // place the new revision appears. Feeding back the value that was sent would be
    // refused as a conflict from the second round onward.
    for expected_revision in 1..=3 {
        document = save(&directory.path, &document).unwrap();
        assert_eq!(document.revision, expected_revision);
        assert_eq!(load(&directory.path).unwrap().settings, document);
    }
}

#[test]
fn a_first_save_into_a_missing_file_ignores_the_callers_revision() {
    let directory = TestDirectory::new();
    let mut settings = sample_settings(vec![sample_preset("preset-1")]);
    settings.revision = 4_000;

    // Nothing exists yet, so there is nothing a comparison could protect: the caller's
    // revision is ignored rather than reported as a conflict, and the count starts at 1.
    let saved = save(&directory.path, &settings).unwrap();
    assert_eq!(saved.revision, 1);
    assert_eq!(load(&directory.path).unwrap().settings, saved);
}

#[test]
fn a_document_written_without_the_revision_key_loads_as_zero_and_saves_once() {
    let directory = TestDirectory::new();
    let path = directory.path.join(SETTINGS_FILE_NAME);
    // A document from a build before this field existed. `#[serde(default)]` reads it as
    // revision 0, which is also what `sample_settings` and `defaults::seeded_settings`
    // carry, so the first save over it compares 0 against 0 and succeeds.
    let settings = sample_settings(vec![sample_preset("preset-1")]);
    let mut value = serde_json::to_value(&settings).unwrap();
    value.as_object_mut().unwrap().remove("revision");
    assert!(!value.as_object().unwrap().contains_key("revision"));
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();

    let loaded = load(&directory.path).unwrap();
    assert!(!loaded.seeded);
    assert_eq!(loaded.settings.revision, 0);

    let saved = save(&directory.path, &loaded.settings).unwrap();
    assert_eq!(saved.revision, 1);
    assert_eq!(load(&directory.path).unwrap().settings, saved);
}

#[test]
fn restore_carries_the_revision_it_read_and_returns_the_bumped_one() {
    // `restore_default_presets` needs no token handling of its own: it carries the whole
    // loaded document forward into `save_locked`, so the revision rides along inside it.
    let directory = TestDirectory::new();
    let settings = sample_settings(vec![sample_preset("user-preset")]);
    let saved = save(&directory.path, &settings).unwrap();
    assert_eq!(saved.revision, 1);

    let restored = restore_default_presets(&directory.path).unwrap();
    assert_eq!(restored.revision, 2);
    assert_eq!(load(&directory.path).unwrap().settings, restored);
}

#[test]
fn reset_continues_the_count_from_the_document_it_moved_aside() {
    // A reset must not hand back a revision the file has held before: a copy of QuipClip
    // still holding a document from before the reset would pass the comparison and undo
    // it. `u32::MAX` wraps to 0, which is a value no stale holder can be carrying either,
    // because a save writes 0 only by wrapping.
    let directory = TestDirectory::new();
    let path = directory.path.join(SETTINGS_FILE_NAME);
    for (revision, expected) in [(1_u32, 2_u32), (12_345, 12_346), (u32::MAX, 0)] {
        let existing = Settings {
            revision,
            ..sample_settings(vec![sample_preset("preset-1")])
        };
        fs::write(&path, serde_json::to_vec(&existing).unwrap()).unwrap();

        let after_reset = reset(&directory.path).unwrap();
        assert_eq!(
            after_reset.revision, expected,
            "reset over revision {revision}"
        );
        assert_eq!(load(&directory.path).unwrap().settings, after_reset);
    }
}

#[test]
fn a_document_held_from_before_a_reset_cannot_be_saved_over_the_reset() {
    // The ABA sequence the continued count closes. Process B loads the file, process A
    // resets it, and B then saves the document it was holding. B's revision was current
    // before the reset, so a reset that restarted the count at 1 would accept it and
    // silently undo A's reset.
    let directory = TestDirectory::new();
    let held_by_b = save(
        &directory.path,
        &sample_settings(vec![sample_preset("preset-b")]),
    )
    .unwrap();
    assert_eq!(held_by_b.revision, 1);

    let after_reset = reset(&directory.path).unwrap();
    assert_eq!(after_reset.revision, 2);

    let error = save(&directory.path, &held_by_b).unwrap_err();
    assert!(matches!(
        error,
        SettingsFileError::Conflict {
            expected: 1,
            found: 2
        }
    ));
    // The seeds A's reset wrote are still on disk, untouched.
    assert_eq!(load(&directory.path).unwrap().settings, after_reset);
}

#[test]
fn validate_settings_accepts_every_revision() {
    // No revision is invalid: this is a compare-and-swap counter, not a format version.
    for revision in [0, 1, u32::MAX] {
        let settings = Settings {
            revision,
            ..sample_settings(vec![sample_preset("preset-1")])
        };
        assert!(
            validate_settings(&settings).is_ok(),
            "rejected revision {revision}"
        );
    }
}

#[test]
fn the_revision_key_is_always_serialized() {
    // No `skip_serializing_if`: every save from the second onward has to compare a value
    // that was really written, so revision 0 must reach the file as an explicit key too.
    for revision in [0, 1, u32::MAX] {
        let settings = Settings {
            revision,
            ..sample_settings(vec![])
        };
        let value = serde_json::to_value(&settings).unwrap();
        assert_eq!(
            value["revision"],
            serde_json::json!(revision),
            "revision {revision} was not serialized"
        );
    }
}

#[test]
fn corrupt_json_is_an_error_not_a_silent_default() {
    let directory = TestDirectory::new();
    fs::write(directory.path.join(SETTINGS_FILE_NAME), b"{ not json").unwrap();
    assert!(matches!(
        load(&directory.path),
        Err(SettingsFileError::Json(_))
    ));
}

#[test]
fn a_future_schema_version_is_typed_and_a_lower_one_is_a_validation_error() {
    let directory = TestDirectory::new();
    let path = directory.path.join(SETTINGS_FILE_NAME);
    let settings = sample_settings(vec![]);
    let mut value = serde_json::to_value(&settings).unwrap();

    value["schemaVersion"] = serde_json::json!(6);
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    assert!(matches!(
        load(&directory.path),
        Err(SettingsFileError::FutureSchemaVersion {
            found: 6,
            supported: 5
        })
    ));

    value["schemaVersion"] = serde_json::json!(0);
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    assert!(matches!(
        load(&directory.path),
        Err(SettingsFileError::Validation(
            SettingsValidationError::SchemaVersion {
                found: 0,
                expected: 5
            }
        ))
    ));
}

// -- The read of a version-1 file. --

#[test]
fn a_version_1_file_loads_as_version_5_with_the_defaults_and_writes_nothing() {
    let directory = TestDirectory::new();
    let path = directory.path.join(SETTINGS_FILE_NAME);
    fs::write(&path, VERSION_1_FIXTURE).unwrap();

    let loaded = load(&directory.path).unwrap();
    assert!(!loaded.seeded);
    let settings = loaded.settings;
    assert_eq!(settings.schema_version, CURRENT_SCHEMA_VERSION);
    assert_eq!(settings.revision, 7);
    assert_eq!(settings.ffmpeg_path.as_deref(), Some("/opt/homebrew/bin"));
    assert_eq!(settings.active_preset_id.as_deref(), Some("user-prores"));
    assert_eq!(settings.presets.len(), 4);
    for preset in &settings.presets {
        assert_eq!(preset.pixel_format, "yuv420p", "{}", preset.id);
        assert!(preset.video_options.is_empty(), "{}", preset.id);
        assert!(preset.audio_options.is_empty(), "{}", preset.id);
        assert_eq!(preset.audio_gain_tenths_db, 0, "{}", preset.id);
        assert!(!preset.adjust_audio_gain_by_default, "{}", preset.id);
        assert_eq!(
            preset.default_streams,
            ExportStreams::VideoAndAudio,
            "{}",
            preset.id
        );
    }
    // Every version-1 value survives the read as it was.
    let prores = &settings.presets[3];
    assert_eq!(prores.video_encoder, "prores_ks");
    assert_eq!(prores.audio_bitrate, None);
    assert_eq!(
        prores.quality,
        Quality {
            kind: QualityKind::QualityScale,
            value: 9
        }
    );
    assert_eq!(
        prores.resolution,
        ResolutionSetting::Custom(Resolution { w: 1920, h: 1080 })
    );

    // The read wrote nothing: the file still holds the version-1 bytes, and no other file
    // appeared beside it.
    assert_eq!(fs::read_to_string(&path).unwrap(), VERSION_1_FIXTURE);
    assert_eq!(fs::read_dir(&directory.path).unwrap().count(), 1);
}

#[test]
fn a_save_over_a_version_1_file_writes_version_5_at_the_next_revision() {
    let directory = TestDirectory::new();
    let path = directory.path.join(SETTINGS_FILE_NAME);
    fs::write(&path, VERSION_1_FIXTURE).unwrap();

    let loaded = load(&directory.path).unwrap().settings;
    let saved = save(&directory.path, &loaded).unwrap();
    assert_eq!(saved.schema_version, 5);
    assert_eq!(saved.revision, 8);

    let on_disk: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(on_disk["schemaVersion"], serde_json::json!(5));
    assert_eq!(on_disk["revision"], serde_json::json!(8));
    for preset in on_disk["presets"].as_array().unwrap() {
        assert_eq!(preset["pixelFormat"], serde_json::json!("yuv420p"));
        assert_eq!(preset["videoOptions"], serde_json::json!([]));
        assert_eq!(preset["audioOptions"], serde_json::json!([]));
        assert_eq!(preset["audioGainTenthsDb"], serde_json::json!(0));
        assert_eq!(preset["adjustAudioGainByDefault"], serde_json::json!(false));
        assert_eq!(preset["defaultStreams"], serde_json::json!("videoAndAudio"));
    }
    assert_eq!(load(&directory.path).unwrap().settings, saved);

    // A copy that still holds the version-1 revision is refused like any stale copy.
    let error = save(&directory.path, &loaded).unwrap_err();
    assert!(matches!(
        error,
        SettingsFileError::Conflict {
            expected: 7,
            found: 8
        }
    ));
}

#[test]
fn a_save_refuses_a_document_that_claims_version_1() {
    // The interface sends the document it loaded, which is at version 5. A document that
    // still claims version 1 did not come from this build, and the file stays as it was.
    let directory = TestDirectory::new();
    let path = directory.path.join(SETTINGS_FILE_NAME);
    fs::write(&path, VERSION_1_FIXTURE).unwrap();
    let mut stale = load(&directory.path).unwrap().settings;
    stale.schema_version = FIRST_RELEASE_SCHEMA_VERSION;

    let error = save(&directory.path, &stale).unwrap_err();
    assert!(matches!(
        error,
        SettingsFileError::Validation(SettingsValidationError::SchemaVersion {
            found: 1,
            expected: 5
        })
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), VERSION_1_FIXTURE);
}

// -- The read of a version-2 file. --

#[test]
fn a_version_2_file_loads_as_version_5_with_no_gain_and_writes_nothing() {
    let directory = TestDirectory::new();
    let path = directory.path.join(SETTINGS_FILE_NAME);
    fs::write(&path, VERSION_2_FIXTURE).unwrap();

    let loaded = load(&directory.path).unwrap();
    assert!(!loaded.seeded);
    let settings = loaded.settings;
    assert_eq!(settings.schema_version, CURRENT_SCHEMA_VERSION);
    assert_eq!(settings.revision, 12);
    assert_eq!(
        settings.ffmpeg_path.as_deref(),
        Some("/usr/local/bin/ffmpeg")
    );
    assert_eq!(
        settings.active_preset_id.as_deref(),
        Some("user-hevc-10bit")
    );
    assert_eq!(settings.presets.len(), 2);
    for preset in &settings.presets {
        assert_eq!(preset.audio_gain_tenths_db, 0, "{}", preset.id);
        assert!(!preset.adjust_audio_gain_by_default, "{}", preset.id);
        assert_eq!(
            preset.default_streams,
            ExportStreams::VideoAndAudio,
            "{}",
            preset.id
        );
    }
    // Every version-2 value survives the read as it was.
    let hevc = &settings.presets[1];
    assert_eq!(hevc.pixel_format, "yuv420p10le");
    assert_eq!(hevc.video_options, vec![option("preset", "slow")]);
    assert_eq!(hevc.audio_options, vec![option("application", "audio")]);
    assert_eq!(hevc.audio_bitrate, Some(160));

    // The read wrote nothing.
    assert_eq!(fs::read_to_string(&path).unwrap(), VERSION_2_FIXTURE);
    assert_eq!(fs::read_dir(&directory.path).unwrap().count(), 1);
}

#[test]
fn a_save_over_a_version_2_file_writes_version_5_with_the_gain_key() {
    let directory = TestDirectory::new();
    let path = directory.path.join(SETTINGS_FILE_NAME);
    fs::write(&path, VERSION_2_FIXTURE).unwrap();

    let loaded = load(&directory.path).unwrap().settings;
    let saved = save(&directory.path, &loaded).unwrap();
    assert_eq!(saved.schema_version, 5);
    assert_eq!(saved.revision, 13);

    let on_disk: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(on_disk["schemaVersion"], serde_json::json!(5));
    for preset in on_disk["presets"].as_array().unwrap() {
        assert_eq!(preset["audioGainTenthsDb"], serde_json::json!(0));
        assert_eq!(preset["adjustAudioGainByDefault"], serde_json::json!(false));
        assert_eq!(preset["defaultStreams"], serde_json::json!("videoAndAudio"));
    }
    assert_eq!(load(&directory.path).unwrap().settings, saved);
}

#[test]
fn a_save_refuses_a_document_that_claims_version_2() {
    let directory = TestDirectory::new();
    let path = directory.path.join(SETTINGS_FILE_NAME);
    fs::write(&path, VERSION_2_FIXTURE).unwrap();
    let mut stale = load(&directory.path).unwrap().settings;
    stale.schema_version = SECOND_RELEASE_SCHEMA_VERSION;

    let error = save(&directory.path, &stale).unwrap_err();
    assert!(matches!(
        error,
        SettingsFileError::Validation(SettingsValidationError::SchemaVersion {
            found: 2,
            expected: 5
        })
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), VERSION_2_FIXTURE);
}

// -- The read of a version-3 file. --

#[test]
fn a_version_3_file_loads_as_version_5_with_adjust_off_and_writes_nothing() {
    let directory = TestDirectory::new();
    let path = directory.path.join(SETTINGS_FILE_NAME);
    fs::write(&path, VERSION_3_FIXTURE).unwrap();

    let loaded = load(&directory.path).unwrap();
    assert!(!loaded.seeded);
    let settings = loaded.settings;
    assert_eq!(settings.schema_version, CURRENT_SCHEMA_VERSION);
    assert_eq!(settings.revision, 21);
    assert_eq!(settings.ffmpeg_path.as_deref(), Some("/opt/homebrew/bin"));
    assert_eq!(settings.active_preset_id.as_deref(), Some("user-flac"));
    assert_eq!(settings.presets.len(), 2);
    for preset in &settings.presets {
        assert!(!preset.adjust_audio_gain_by_default, "{}", preset.id);
        assert_eq!(
            preset.default_streams,
            ExportStreams::VideoAndAudio,
            "{}",
            preset.id
        );
    }
    // Every version-3 value survives the read as it was.
    let flac = &settings.presets[1];
    assert_eq!(flac.container, Container::Mkv);
    assert_eq!(flac.audio_encoder, "flac");
    assert_eq!(flac.audio_bitrate, None);
    assert_eq!(flac.audio_gain_tenths_db, -15);
    assert_eq!(flac.audio_options, vec![option("compression_level", "8")]);

    // The read wrote nothing.
    assert_eq!(fs::read_to_string(&path).unwrap(), VERSION_3_FIXTURE);
    assert_eq!(fs::read_dir(&directory.path).unwrap().count(), 1);
}

#[test]
fn a_save_over_a_version_3_file_writes_version_5_with_the_adjust_key() {
    let directory = TestDirectory::new();
    let path = directory.path.join(SETTINGS_FILE_NAME);
    fs::write(&path, VERSION_3_FIXTURE).unwrap();

    let loaded = load(&directory.path).unwrap().settings;
    let saved = save(&directory.path, &loaded).unwrap();
    assert_eq!(saved.schema_version, 5);
    assert_eq!(saved.revision, 22);

    let on_disk: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(on_disk["schemaVersion"], serde_json::json!(5));
    for preset in on_disk["presets"].as_array().unwrap() {
        assert_eq!(preset["adjustAudioGainByDefault"], serde_json::json!(false));
        assert_eq!(preset["defaultStreams"], serde_json::json!("videoAndAudio"));
    }
    assert_eq!(
        on_disk["presets"][1]["audioGainTenthsDb"],
        serde_json::json!(-15)
    );
    assert_eq!(load(&directory.path).unwrap().settings, saved);
}

#[test]
fn a_save_refuses_a_document_that_claims_version_3() {
    let directory = TestDirectory::new();
    let path = directory.path.join(SETTINGS_FILE_NAME);
    fs::write(&path, VERSION_3_FIXTURE).unwrap();
    let mut stale = load(&directory.path).unwrap().settings;
    stale.schema_version = THIRD_RELEASE_SCHEMA_VERSION;

    let error = save(&directory.path, &stale).unwrap_err();
    assert!(matches!(
        error,
        SettingsFileError::Validation(SettingsValidationError::SchemaVersion {
            found: 3,
            expected: 5
        })
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), VERSION_3_FIXTURE);
}

// -- The read of a version-4 file. --

#[test]
fn a_version_4_file_loads_as_version_5_with_both_streams_and_writes_nothing() {
    let directory = TestDirectory::new();
    let path = directory.path.join(SETTINGS_FILE_NAME);
    fs::write(&path, VERSION_4_FIXTURE).unwrap();

    let loaded = load(&directory.path).unwrap();
    assert!(!loaded.seeded);
    let settings = loaded.settings;
    assert_eq!(settings.schema_version, CURRENT_SCHEMA_VERSION);
    assert_eq!(settings.revision, 30);
    assert_eq!(
        settings.ffmpeg_path.as_deref(),
        Some("/opt/homebrew/bin/ffmpeg")
    );
    assert_eq!(
        settings.active_preset_id.as_deref(),
        Some("default-h264-flac-mkv")
    );
    assert_eq!(settings.presets.len(), 2);
    for preset in &settings.presets {
        assert_eq!(
            preset.default_streams,
            ExportStreams::VideoAndAudio,
            "{}",
            preset.id
        );
    }
    // Every version-4 value survives the read as it was.
    let flac = &settings.presets[1];
    assert_eq!(flac.container, Container::Mkv);
    assert_eq!(flac.audio_encoder, "flac");
    assert!(flac.adjust_audio_gain_by_default);
    assert_eq!(
        flac.audio_options,
        vec![option("bits_per_raw_sample", "24")]
    );
    assert!(!settings.presets[0].adjust_audio_gain_by_default);

    // The read wrote nothing.
    assert_eq!(fs::read_to_string(&path).unwrap(), VERSION_4_FIXTURE);
    assert_eq!(fs::read_dir(&directory.path).unwrap().count(), 1);
}

#[test]
fn a_save_over_a_version_4_file_writes_version_5_with_the_streams_key() {
    let directory = TestDirectory::new();
    let path = directory.path.join(SETTINGS_FILE_NAME);
    fs::write(&path, VERSION_4_FIXTURE).unwrap();

    let loaded = load(&directory.path).unwrap().settings;
    let saved = save(&directory.path, &loaded).unwrap();
    assert_eq!(saved.schema_version, 5);
    assert_eq!(saved.revision, 31);

    let on_disk: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(on_disk["schemaVersion"], serde_json::json!(5));
    for preset in on_disk["presets"].as_array().unwrap() {
        assert_eq!(preset["defaultStreams"], serde_json::json!("videoAndAudio"));
    }
    assert_eq!(
        on_disk["presets"][1]["adjustAudioGainByDefault"],
        serde_json::json!(true)
    );
    assert_eq!(load(&directory.path).unwrap().settings, saved);
}

#[test]
fn a_save_refuses_a_document_that_claims_version_4() {
    let directory = TestDirectory::new();
    let path = directory.path.join(SETTINGS_FILE_NAME);
    fs::write(&path, VERSION_4_FIXTURE).unwrap();
    let mut stale = load(&directory.path).unwrap().settings;
    stale.schema_version = FOURTH_RELEASE_SCHEMA_VERSION;

    let error = save(&directory.path, &stale).unwrap_err();
    assert!(matches!(
        error,
        SettingsFileError::Validation(SettingsValidationError::SchemaVersion {
            found: 4,
            expected: 5
        })
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), VERSION_4_FIXTURE);
}

#[test]
fn configured_ffmpeg_path_reads_a_file_of_every_version() {
    let directory = TestDirectory::new();
    let path = directory.path.join(SETTINGS_FILE_NAME);
    fs::write(&path, VERSION_1_FIXTURE).unwrap();
    assert_eq!(
        configured_ffmpeg_path(&directory.path),
        Some(PathBuf::from("/opt/homebrew/bin"))
    );

    let saved = save(&directory.path, &load(&directory.path).unwrap().settings).unwrap();
    assert_eq!(saved.schema_version, 5);
    assert_eq!(
        configured_ffmpeg_path(&directory.path),
        Some(PathBuf::from("/opt/homebrew/bin"))
    );

    fs::write(&path, VERSION_2_FIXTURE).unwrap();
    assert_eq!(
        configured_ffmpeg_path(&directory.path),
        Some(PathBuf::from("/usr/local/bin/ffmpeg"))
    );

    fs::write(&path, VERSION_3_FIXTURE).unwrap();
    assert_eq!(
        configured_ffmpeg_path(&directory.path),
        Some(PathBuf::from("/opt/homebrew/bin"))
    );

    fs::write(&path, VERSION_4_FIXTURE).unwrap();
    assert_eq!(
        configured_ffmpeg_path(&directory.path),
        Some(PathBuf::from("/opt/homebrew/bin/ffmpeg"))
    );
}

#[test]
fn configured_ffmpeg_path_survives_a_damaged_preset() {
    let directory = TestDirectory::new();
    let path = directory.path.join(SETTINGS_FILE_NAME);
    let json = serde_json::json!({
        "schemaVersion": 1,
        "ffmpegPath": "/opt/homebrew/bin/ffmpeg",
        "presets": [{"id": "broken", "container": "not-a-real-container"}],
        "activePresetId": "broken",
    });
    fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();

    // The strict surface really does reject this document; the probe below must still
    // find the path despite that failure, not because the document happens to be fine.
    assert!(load(&directory.path).is_err());
    assert_eq!(
        configured_ffmpeg_path(&directory.path),
        Some(PathBuf::from("/opt/homebrew/bin/ffmpeg"))
    );
}

#[test]
fn configured_ffmpeg_path_returns_none_for_a_missing_corrupt_or_future_file() {
    let directory = TestDirectory::new();
    assert_eq!(configured_ffmpeg_path(&directory.path), None);

    let path = directory.path.join(SETTINGS_FILE_NAME);
    fs::write(&path, b"{ not json").unwrap();
    assert_eq!(configured_ffmpeg_path(&directory.path), None);

    let future = serde_json::json!({
        "schemaVersion": CURRENT_SCHEMA_VERSION + 1,
        "ffmpegPath": "/opt/homebrew/bin/ffmpeg",
        "presets": [],
    });
    fs::write(&path, serde_json::to_vec(&future).unwrap()).unwrap();
    assert_eq!(configured_ffmpeg_path(&directory.path), None);
}

#[test]
fn configured_ffmpeg_path_returns_none_for_a_blank_or_absent_path() {
    let directory = TestDirectory::new();
    let path = directory.path.join(SETTINGS_FILE_NAME);

    fs::write(
        &path,
        serde_json::to_vec(&serde_json::json!({"schemaVersion": 1, "presets": []})).unwrap(),
    )
    .unwrap();
    assert_eq!(configured_ffmpeg_path(&directory.path), None);

    fs::write(
        &path,
        serde_json::to_vec(&serde_json::json!({
            "schemaVersion": 1,
            "ffmpegPath": "   ",
            "presets": [],
        }))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(configured_ffmpeg_path(&directory.path), None);
}

#[test]
fn configured_ffmpeg_path_returns_none_for_a_path_the_strict_surface_would_reject() {
    // validate_settings rejects a NUL-bearing ffmpegPath (InvalidFfmpegPath); the
    // permissive probe must reject it too, not report a path load/save would refuse.
    let directory = TestDirectory::new();
    let path = directory.path.join(SETTINGS_FILE_NAME);
    fs::write(
        &path,
        serde_json::to_vec(&serde_json::json!({
            "schemaVersion": 1,
            "ffmpegPath": "/a\0b",
            "presets": [],
        }))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(configured_ffmpeg_path(&directory.path), None);
}

#[test]
fn configured_ffmpeg_path_reads_a_document_saved_through_the_strict_surface() {
    let directory = TestDirectory::new();
    let mut settings = sample_settings(vec![sample_preset("preset-1")]);
    settings.ffmpeg_path = Some("/usr/local/bin/ffmpeg".to_owned());
    save(&directory.path, &settings).unwrap();
    assert_eq!(
        configured_ffmpeg_path(&directory.path),
        Some(PathBuf::from("/usr/local/bin/ffmpeg"))
    );
}

#[test]
fn restore_default_presets_replaces_an_edited_default_by_id_and_keeps_user_presets() {
    let directory = TestDirectory::new();
    let mut edited_default = defaults::default_presets().remove(0);
    edited_default.name = "Edited name".to_owned();
    edited_default.quality.value = 63;
    edited_default.default_streams = ExportStreams::AudioOnly;
    let mut user_preset = sample_preset("user-preset");
    user_preset.default_streams = ExportStreams::VideoOnly;

    let mut settings = sample_settings(vec![edited_default.clone(), user_preset.clone()]);
    settings.active_preset_id = Some(user_preset.id.clone());
    save(&directory.path, &settings).unwrap();

    let restored = restore_default_presets(&directory.path).unwrap();

    let restored_default = restored
        .presets
        .iter()
        .find(|preset| preset.id == edited_default.id)
        .unwrap();
    assert_eq!(restored_default, &defaults::default_presets()[0]);
    assert_ne!(restored_default.name, "Edited name");
    // The seed starts with both streams again (ADR 087).
    assert_eq!(
        restored_default.default_streams,
        ExportStreams::VideoAndAudio
    );
    assert_eq!(
        restored.presets[0].id, edited_default.id,
        "the seed must replace the edited default in place, keeping display order"
    );

    // The preset of the user keeps its own default streams.
    assert!(restored.presets.contains(&user_preset));
    assert_eq!(restored.active_preset_id, Some(user_preset.id));
    assert_eq!(load(&directory.path).unwrap().settings, restored);
}

#[test]
fn restore_default_presets_keeps_the_configured_ffmpeg_path() {
    let directory = TestDirectory::new();
    let mut settings = sample_settings(vec![sample_preset("preset-1")]);
    settings.ffmpeg_path = Some("/opt/homebrew/bin/ffmpeg".to_owned());
    save(&directory.path, &settings).unwrap();

    let restored = restore_default_presets(&directory.path).unwrap();
    assert_eq!(
        restored.ffmpeg_path.as_deref(),
        Some("/opt/homebrew/bin/ffmpeg")
    );
    assert_eq!(
        load(&directory.path)
            .unwrap()
            .settings
            .ffmpeg_path
            .as_deref(),
        Some("/opt/homebrew/bin/ffmpeg")
    );
}

#[test]
fn restore_default_presets_appends_missing_seeds_and_seeds_an_absent_active_preset() {
    let directory = TestDirectory::new();
    let empty = Settings {
        schema_version: CURRENT_SCHEMA_VERSION,
        revision: 0,
        ffmpeg_path: None,
        presets: vec![],
        active_preset_id: None,
    };
    save(&directory.path, &empty).unwrap();

    let restored = restore_default_presets(&directory.path).unwrap();
    let seed_ids: Vec<String> = defaults::default_presets()
        .into_iter()
        .map(|preset| preset.id)
        .collect();
    for id in &seed_ids {
        assert!(restored.presets.iter().any(|preset| &preset.id == id));
    }
    assert_eq!(restored.active_preset_id.as_ref(), Some(&seed_ids[0]));
}

#[test]
fn restore_default_presets_on_a_missing_file_creates_it_with_the_seeds() {
    let directory = TestDirectory::new();
    let restored = restore_default_presets(&directory.path).unwrap();
    // The seeds, at the revision a first save writes: `restore_default_presets` loaded a
    // missing file, so `save_locked` took its "no file" arm and started the count at 1.
    assert_eq!(
        restored,
        Settings {
            revision: 1,
            ..defaults::seeded_settings()
        }
    );
    assert!(directory.path.join(SETTINGS_FILE_NAME).is_file());
    assert_eq!(load(&directory.path).unwrap().settings, restored);
}

#[test]
fn restore_default_presets_on_a_corrupt_existing_file_is_an_error() {
    let directory = TestDirectory::new();
    fs::write(directory.path.join(SETTINGS_FILE_NAME), b"{ not json").unwrap();
    assert!(matches!(
        restore_default_presets(&directory.path),
        Err(SettingsFileError::Json(_))
    ));
}

#[test]
fn restore_default_presets_refuses_rather_than_exceeding_the_preset_cap() {
    // With a full preset library, appending the seeds would push the count past
    // MAX_PRESETS. Refusing beats silently truncating the user's library, so this pins
    // that refusal -- and that nothing is written -- as documented behaviour rather than
    // a surprise.
    let directory = TestDirectory::new();
    let full_presets: Vec<Preset> = (0..MAX_PRESETS)
        .map(|index| sample_preset(&format!("preset-{index}")))
        .collect();
    let settings = sample_settings(full_presets);
    let saved = save(&directory.path, &settings).unwrap();

    let seed_count = defaults::default_presets().len();
    let error = restore_default_presets(&directory.path).unwrap_err();
    assert!(matches!(
        error,
        SettingsFileError::Validation(SettingsValidationError::TooManyPresets { count })
            if count == MAX_PRESETS + seed_count
    ));

    // Nothing was written: the file on disk still holds the un-restored settings, at the
    // revision the save that put them there returned.
    assert_eq!(load(&directory.path).unwrap().settings, saved);
}

#[test]
fn deleting_every_default_and_saving_does_not_reseed_on_the_next_load() {
    let directory = TestDirectory::new();
    let user_preset = sample_preset("only-user-preset");
    let mut settings = sample_settings(vec![user_preset.clone()]);
    settings.active_preset_id = Some(user_preset.id.clone());
    save(&directory.path, &settings).unwrap();

    let loaded = load(&directory.path).unwrap();
    assert!(!loaded.seeded);
    assert_eq!(loaded.settings.presets.len(), 1);
    assert_eq!(loaded.settings.presets[0].id, user_preset.id);
}

#[test]
fn reset_moves_the_damaged_file_aside_and_writes_defaults() {
    let directory = TestDirectory::new();
    let path = directory.path.join(SETTINGS_FILE_NAME);
    let original_bytes = b"{ this is not valid settings json".to_vec();
    fs::write(&path, &original_bytes).unwrap();

    let settings = reset(&directory.path).unwrap();
    // The seeds at revision 1: these bytes are not JSON, so the probe finds no revision
    // to continue from and the save that follows starts the count at 1.
    assert_eq!(
        settings,
        Settings {
            revision: 1,
            ..defaults::seeded_settings()
        }
    );

    let backup_path = directory.path.join(INVALID_SETTINGS_FILE_NAME);
    assert_eq!(fs::read(&backup_path).unwrap(), original_bytes);

    let loaded = load(&directory.path).unwrap();
    assert!(!loaded.seeded);
    assert_eq!(loaded.settings, settings);
}

#[test]
fn reset_with_no_existing_file_just_writes_seeds() {
    let directory = TestDirectory::new();
    let settings = reset(&directory.path).unwrap();
    assert_eq!(
        settings,
        Settings {
            revision: 1,
            ..defaults::seeded_settings()
        }
    );
    assert!(!directory.path.join(INVALID_SETTINGS_FILE_NAME).exists());
    assert_eq!(load(&directory.path).unwrap().settings, settings);
}

#[test]
fn reset_overwrites_a_previous_backup_rather_than_accumulating_files() {
    let directory = TestDirectory::new();
    let path = directory.path.join(SETTINGS_FILE_NAME);

    fs::write(&path, b"first damaged file").unwrap();
    reset(&directory.path).unwrap();

    fs::write(&path, b"{ not json, second damage").unwrap();
    reset(&directory.path).unwrap();

    let backup_path = directory.path.join(INVALID_SETTINGS_FILE_NAME);
    assert_eq!(
        fs::read(&backup_path).unwrap(),
        b"{ not json, second damage"
    );

    let entries: Vec<_> = fs::read_dir(&directory.path).unwrap().collect();
    assert_eq!(
        entries.len(),
        2,
        "only the live settings file and one fixed backup should exist"
    );
}

#[test]
fn reset_writes_nothing_when_the_rename_fails() {
    let directory = TestDirectory::new();
    let path = directory.path.join(SETTINGS_FILE_NAME);
    let original_bytes = b"{ this is not valid settings json".to_vec();
    fs::write(&path, &original_bytes).unwrap();
    // A non-empty directory at the backup name makes fs::rename fail with something
    // other than NotFound.
    let backup_path = directory.path.join(INVALID_SETTINGS_FILE_NAME);
    fs::create_dir(&backup_path).unwrap();
    fs::write(backup_path.join("occupied"), b"x").unwrap();

    let error = reset(&directory.path).unwrap_err();
    assert!(matches!(error, SettingsFileError::Backup(_)));
    assert_eq!(fs::read(&path).unwrap(), original_bytes);
}

#[test]
fn save_recovers_from_a_poisoned_lock() {
    let directory = TestDirectory::new();
    // Poison SETTINGS_LOCK from a thread that panics while holding it, the same way a
    // panicking save would. save's `PoisonError::into_inner` recovery must still hand
    // back a usable guard afterward instead of propagating the poison as a panic.
    let poison_result = thread::spawn(|| {
        let _guard = SETTINGS_LOCK.lock().unwrap();
        panic!("poison SETTINGS_LOCK on purpose for the recovery test");
    })
    .join();
    assert!(poison_result.is_err());
    assert!(SETTINGS_LOCK.is_poisoned());

    let settings = sample_settings(vec![sample_preset("preset-1")]);
    let saved = save(&directory.path, &settings).unwrap();
    assert_eq!(load(&directory.path).unwrap().settings, saved);
}

#[test]
fn restore_and_reset_do_not_deadlock() {
    let directory = TestDirectory::new();

    let restore_path = directory.path.clone();
    let restore_result = call_with_timeout(Duration::from_secs(5), move || {
        restore_default_presets(&restore_path)
    });
    assert!(
        restore_result.is_some(),
        "restore_default_presets did not return; it likely deadlocked on its own lock"
    );
    assert!(restore_result.unwrap().is_ok());

    let reset_path = directory.path.clone();
    let reset_result = call_with_timeout(Duration::from_secs(5), move || reset(&reset_path));
    assert!(
        reset_result.is_some(),
        "reset did not return; it likely deadlocked on its own lock"
    );
    assert!(reset_result.unwrap().is_ok());
}

#[test]
fn file_name_constants_match_adr_013() {
    assert_eq!(SETTINGS_FILE_NAME, "settings.json");
    assert_eq!(INVALID_SETTINGS_FILE_NAME, "settings.invalid.json");
}

#[test]
fn settings_file_error_display_messages_name_the_kind_of_failure() {
    let io_error = SettingsFileError::from(io::Error::other("boom"));
    assert!(io_error.to_string().contains("I/O"));

    let json_error = SettingsFileError::from(serde_json::from_str::<Settings>("{").unwrap_err());
    assert!(json_error.to_string().contains("JSON"));

    let validation_error = SettingsFileError::from(SettingsValidationError::InvalidFfmpegPath);
    assert!(validation_error.to_string().contains("values are invalid"));

    let future = SettingsFileError::FutureSchemaVersion {
        found: 9,
        supported: 1,
    };
    assert!(future.to_string().contains("newer than supported"));

    assert!(SettingsFileError::Unreadable
        .to_string()
        .contains("could not be read"));

    let conflict = SettingsFileError::Conflict {
        expected: 4,
        found: 5,
    };
    let conflict_message = conflict.to_string();
    assert!(
        conflict_message.contains("revision 4") && conflict_message.contains("revision 5"),
        "message was: {conflict_message}"
    );
    assert!(conflict.source().is_none());

    let backup_error = SettingsFileError::Backup(io::Error::other("boom"));
    assert!(backup_error.to_string().contains("backup failed"));
}

// -- Composition with real ffmpeg discovery. --
//
// `commands::capabilities::start_capability_probe` wires `configured_ffmpeg_path` into
// `ffmpeg::discover`, through the named `commands::capabilities::discover_for_probe`,
// which that module tests directly against a real settings file. This test instead covers
// the composition itself, from this side: a real settings file on disk, read by the real
// `configured_ffmpeg_path`, feeding the real `ffmpeg::discover_with_path` with an empty
// `PATH` slice, so nothing but the configured entry can satisfy the lookup.
// `discover_with_path`, not `discover`, is what this test calls: `discover` unconditionally
// appends the Homebrew directories of ADR 012 and ADR 060 on macOS, which would let a real
// Homebrew ffmpeg on this machine satisfy the lookup instead of the configured entry
// actually being exercised.

// Fake executable names, following the same platform `cfg` split as the private
// `FFMPEG_NAME`/`FFPROBE_NAME` constants in `ffmpeg::locate`, which this module cannot
// reach directly because they are private to that module.
#[cfg(windows)]
const FAKE_FFMPEG_NAME: &str = "ffmpeg.exe";
#[cfg(not(windows))]
const FAKE_FFMPEG_NAME: &str = "ffmpeg";
#[cfg(windows)]
const FAKE_FFPROBE_NAME: &str = "ffprobe.exe";
#[cfg(not(windows))]
const FAKE_FFPROBE_NAME: &str = "ffprobe";

/// Create a fake executable file: a plain file on Windows, a file with the execute
/// permission bit set on Unix, mirroring `ffmpeg::locate`'s own test helpers. The file
/// never runs; discovery only checks that it exists and, on Unix, that it is executable.
fn create_fake_executable(path: &Path) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::File::create(path).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[test]
fn a_configured_path_written_to_settings_is_what_discovery_receives() {
    let directory = TestDirectory::new();

    // A fake ffmpeg/ffprobe pair the configured path will point at. Discovery must find
    // this pair through `configured_ffmpeg_path`, with an empty PATH slice so nothing but
    // the configured entry can satisfy the lookup.
    let configured = directory.path.join("configured");
    fs::create_dir_all(&configured).unwrap();
    create_fake_executable(&configured.join(FAKE_FFMPEG_NAME));
    create_fake_executable(&configured.join(FAKE_FFPROBE_NAME));

    let app_data = directory.path.join("app-data");
    let mut settings = sample_settings(vec![]);
    settings.ffmpeg_path = Some(configured.to_string_lossy().into_owned());
    save(&app_data, &settings).unwrap();

    let resolved = configured_ffmpeg_path(&app_data);
    assert_eq!(resolved.as_deref(), Some(configured.as_path()));

    let found =
        crate::ffmpeg::discover_with_path(resolved.as_deref(), &[], &app_data, None).unwrap();
    assert_eq!(found.origin, crate::ffmpeg::ExecutableOrigin::Configured);
    assert_eq!(
        found.ffmpeg,
        configured.join(FAKE_FFMPEG_NAME).canonicalize().unwrap()
    );
    assert_eq!(
        found.ffprobe,
        configured.join(FAKE_FFPROBE_NAME).canonicalize().unwrap()
    );

    // Negative half: a configured directory holding no pair, still with an empty PATH
    // slice, must genuinely fail to resolve. This rules out the app-data fallback, or an
    // empty PATH being treated as "no restriction", quietly satisfying the lookup instead
    // of the configured entry actually being consulted.
    let empty_configured = directory.path.join("configured-empty");
    fs::create_dir_all(&empty_configured).unwrap();
    let mut empty_settings = sample_settings(vec![]);
    empty_settings.ffmpeg_path = Some(empty_configured.to_string_lossy().into_owned());
    let empty_app_data = directory.path.join("app-data-empty");
    save(&empty_app_data, &empty_settings).unwrap();

    let empty_resolved = configured_ffmpeg_path(&empty_app_data);
    assert_eq!(empty_resolved.as_deref(), Some(empty_configured.as_path()));

    let error =
        crate::ffmpeg::discover_with_path(empty_resolved.as_deref(), &[], &empty_app_data, None)
            .unwrap_err();
    assert!(matches!(error, crate::ffmpeg::LocateError::NotFound { .. }));
}
