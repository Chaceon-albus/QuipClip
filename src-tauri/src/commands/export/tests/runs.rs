//! Runs of a prepared export with processes that each test supplies: the checks of the output, the
//! rename, and what a cancel or a failure leaves behind.

use super::*;

#[test]
fn another_final_frame_count_reports_a_mismatch_with_the_ffmpeg_diagnostic() {
    // One frame too many puts the audio of each later segment in front of its video (ADR 100).
    for frames in [0, 299, 301] {
        let error = verified_frame_count(
            Some(300),
            Some(&sample_snapshot(Some(frames))),
            Some("File exists".to_owned()),
        )
        .unwrap_err();

        assert_eq!(error.code, ExportErrorCode::FrameCountMismatch, "{frames}");
        assert_eq!(error.detail.as_deref(), Some("File exists"));
        assert_eq!(error.exit_code, None);
    }
}

#[test]
fn the_planned_final_frame_count_succeeds() {
    assert_eq!(
        verified_frame_count(Some(300), Some(&sample_snapshot(Some(300))), None).unwrap(),
        300
    );
}

#[test]
fn a_frame_that_ffmpeg_wrote_again_does_not_count_for_the_plan() {
    let check = |frame, dup, drop| {
        let snapshot = ProgressSnapshot {
            dup_frames: Some(dup),
            drop_frames: Some(drop),
            ..sample_snapshot(Some(frame))
        };
        verified_frame_count(Some(90), Some(&snapshot), None).map_err(|error| error.code)
    };
    // The graph gave 59 of 90 frames, and ffmpeg filled the hole (ADR 100 measurement 8).
    assert_eq!(check(90, 31, 0), Err(ExportErrorCode::FrameCountMismatch));
    // The graph gave all frames, and one more fills the time between two segments.
    assert_eq!(check(91, 1, 0), Ok(91));
    // A dropped frame is a picture that the file does not have, also when another frame took its
    // place in the count.
    assert_eq!(check(90, 1, 1), Err(ExportErrorCode::FrameCountMismatch));
    assert_eq!(check(91, 1, 1), Err(ExportErrorCode::FrameCountMismatch));
    assert_eq!(check(89, 0, 1), Err(ExportErrorCode::FrameCountMismatch));
    assert_eq!(check(91, 0, 0), Err(ExportErrorCode::FrameCountMismatch));
}

#[test]
fn an_absent_expectation_has_nothing_to_compare_and_the_export_proceeds() {
    assert_eq!(
        verified_frame_count(None, Some(&sample_snapshot(Some(7))), None).unwrap(),
        7
    );
}

#[test]
fn an_exit_with_no_progress_at_all_is_a_mismatch_whatever_was_expected() {
    // This is the measured missing-`-y` case: ffmpeg refuses the reserved file, writes no
    // progress block, and exits zero. The exit status alone would call it a success.
    //
    // No expectation does not excuse no progress. `expected_frames` of `None` means the
    // count could not be predicted -- ADR 014's variable-frame-rate mode -- and
    // `Some(0)` is reachable from a preset frame rate low enough to round a short mark
    // below half an output frame. Comparing a count of zero against either one passes, so
    // the absent snapshot has to be caught before the comparison, or ffmpeg's zero-exit
    // refusal publishes an empty reservation over the user's file.
    for expected in [None, Some(0), Some(1)] {
        let error =
            verified_frame_count(expected, None, Some("File exists".to_owned())).unwrap_err();

        assert_eq!(error.code, ExportErrorCode::FrameCountMismatch);
        assert_eq!(error.detail.as_deref(), Some("File exists"));
    }

    // A snapshot that exists is compared instead of rejected: the child was reporting.
    assert_eq!(
        verified_frame_count(Some(0), Some(&sample_snapshot(Some(0))), None).unwrap(),
        0
    );
}

#[test]
fn a_cancel_that_lands_after_a_successful_exit_publishes_nothing() {
    // ADR 016's second cancel test, and obligation 5. The process stage below reports a
    // complete encode -- zero exit, the full expected frame count -- and cancels the run
    // from inside the call, which is the window the re-check exists for: the flag is set
    // after the last poll of the supervision loop and before the rename. Delete the
    // `slot.is_canceled()` re-check and this test fails on all three assertions.
    let directory = TestDirectory::new();
    let destination = directory.path.join("out.mp4");
    let plan = sample_plan();
    let pending = PendingOutput::reserve(&destination).unwrap();
    let reserved = pending.path().to_path_buf();
    let prepared = PreparedExport {
        preset_id: "active".to_owned(),
        streams: ExportStreams::VideoAndAudio,
        segment_count: 1,
        plan,
        ffmpeg: PathBuf::from("/usr/bin/ffmpeg"),
        ffprobe: PathBuf::from("/usr/bin/ffprobe"),
        arguments: vec![],
        audio_arguments: None,
        pending,
        work: WorkDirectory::create(
            &destination.parent().unwrap().join("cache"),
            EXPORT_WORK_DIRECTORY,
        )
        .unwrap(),
    };
    let registry = Arc::new(ExportRegistry::default());
    let slot = registry.begin("42-7").unwrap();
    let events: RefCell<Vec<ExportEvent>> = RefCell::new(Vec::new());

    let error = run_export_with(
        &slot,
        prepared,
        "42-7",
        |event| events.borrow_mut().push(event),
        |_request, _on_progress| {
            assert!(registry.cancel("42-7"));
            Ok(ExportProcessOutcome {
                status: ExportProcessStatus::Exited {
                    code: Some(0),
                    success: true,
                },
                stderr: Vec::new(),
                last_progress: Some(sample_snapshot(Some(30))),
            })
        },
        |_, _, _| unreachable!("a plan with video is verified by its frame count"),
    )
    .unwrap_err();

    assert_eq!(error.code, ExportErrorCode::Canceled);
    // The rename never ran, so the file the user chose was never written, and the
    // reservation was deleted by the guard the early return dropped.
    assert!(!destination.exists());
    assert!(!reserved.exists());
    // A `publishing` event would have told the frontend the rename was under way.
    assert!(!events
        .borrow()
        .iter()
        .any(|event| matches!(event, ExportEvent::Publishing { .. })));
}

/// The last progress block of a real audio-only run: no `frame` key at all (M5).
fn audio_snapshot() -> ProgressSnapshot {
    ProgressSnapshot {
        frame: None,
        dup_frames: None,
        drop_frames: None,
        fps: None,
        speed: Rational::new(40, 1),
        total_size: Some(16_384),
        done: true,
    }
}

/// A zero exit with the given last progress block and a stderr tail.
fn exited_zero(last_progress: Option<ProgressSnapshot>) -> ExportProcessOutcome {
    ExportProcessOutcome {
        status: ExportProcessStatus::Exited {
            code: Some(0),
            success: true,
        },
        stderr: b"stderr tail".to_vec(),
        last_progress,
    }
}

fn output_probe(audio: u32, video: u32, duration: Option<&str>) -> OutputAudioProbe {
    OutputAudioProbe {
        audio_streams: audio,
        video_streams: video,
        duration: duration.map(|text| Rational::from_decimal_str(text).unwrap()),
        audio_start: None,
    }
}

fn published(events: &RefCell<Vec<ExportEvent>>) -> usize {
    events
        .borrow()
        .iter()
        .filter(|event| matches!(event, ExportEvent::Publishing { .. }))
        .count()
}

#[test]
fn an_audio_only_export_that_passes_the_check_is_published_after_the_check() {
    let directory = TestDirectory::new();
    let destination = directory.path.join("out.m4a");
    let (prepared, reserved) = prepared_audio_run(&destination);
    let registry = Arc::new(ExportRegistry::default());
    let slot = registry.begin("42-7").unwrap();
    let events: RefCell<Vec<ExportEvent>> = RefCell::new(Vec::new());
    let probed: RefCell<Option<(PathBuf, PathBuf, usize)>> = RefCell::new(None);

    let frames = run_export_with(
        &slot,
        prepared,
        "42-7",
        |event| events.borrow_mut().push(event),
        |_request, on_progress| {
            fs::write(&reserved, b"the finished audio").unwrap();
            on_progress(&audio_snapshot());
            Ok(exited_zero(Some(audio_snapshot())))
        },
        |ffprobe, file, _cancel| {
            *probed.borrow_mut() = Some((
                ffprobe.to_path_buf(),
                file.to_path_buf(),
                published(&events),
            ));
            Ok(output_probe(1, 0, Some("1.000000")))
        },
    )
    .unwrap();

    // An export without video reports no frames.
    assert_eq!(frames, 0);
    // The check read the reservation, through the located ffprobe, and it ran before the
    // publication: no `publishing` event had been sent when it ran.
    let (ffprobe, file, publishing_before) = probed.borrow().clone().unwrap();
    assert_eq!(ffprobe, PathBuf::from("/usr/bin/ffprobe"));
    assert_eq!(file, reserved);
    assert_eq!(publishing_before, 0);
    assert_eq!(published(&events), 1);
    assert_eq!(fs::read(&destination).unwrap(), b"the finished audio");
    assert!(!reserved.exists());
    // A block without `frame` produces no progress event: the interface stays
    // indeterminate rather than receiving an event its validator refuses.
    assert!(!events
        .borrow()
        .iter()
        .any(|event| matches!(event, ExportEvent::Progress { .. })));
}

/// Run an audio-only export whose process exits zero with `last_progress`, and whose output
/// probe answers `answer`, over a destination that already holds a previous export.
fn failed_audio_run(
    last_progress: Option<ProgressSnapshot>,
    answer: Result<OutputAudioProbe, ProbeError>,
) -> ExportCommandError {
    let directory = TestDirectory::new();
    let destination = directory.path.join("out.m4a");
    fs::write(&destination, b"a previous export").unwrap();
    let (prepared, reserved) = prepared_audio_run(&destination);
    let registry = Arc::new(ExportRegistry::default());
    let slot = registry.begin("42-7").unwrap();
    let events: RefCell<Vec<ExportEvent>> = RefCell::new(Vec::new());

    let error = run_export_with(
        &slot,
        prepared,
        "42-7",
        |event| events.borrow_mut().push(event),
        |_request, _on_progress| {
            fs::write(&reserved, b"a wrong file").unwrap();
            Ok(exited_zero(last_progress))
        },
        |_, _, _| answer,
    )
    .unwrap_err();

    // A failed check never publishes: no `publishing` event, the file the user chose keeps
    // its contents, and the reservation is gone, as after every other failure.
    assert_eq!(published(&events), 0);
    assert_eq!(fs::read(&destination).unwrap(), b"a previous export");
    assert!(!reserved.exists());
    assert_eq!(leftover_reservations(&directory), 0);
    error
}

#[test]
fn an_audio_only_export_of_the_wrong_duration_fails_with_both_durations() {
    let error = failed_audio_run(
        Some(audio_snapshot()),
        Ok(output_probe(1, 0, Some("0.500000"))),
    );

    assert_eq!(error.code, ExportErrorCode::AudioDurationMismatch);
    assert_eq!(error.measured_duration_us, Some(500_000));
    assert_eq!(error.expected_duration_us, Some(1_000_000));
    assert_eq!(error.detail.as_deref(), Some("stderr tail"));
}

#[test]
fn an_audio_only_export_with_no_reported_duration_fails_with_the_expected_duration_only() {
    let error = failed_audio_run(Some(audio_snapshot()), Ok(output_probe(1, 0, None)));

    assert_eq!(error.code, ExportErrorCode::AudioDurationMismatch);
    assert_eq!(error.measured_duration_us, None);
    assert_eq!(error.expected_duration_us, Some(1_000_000));
}

#[test]
fn an_audio_only_export_with_the_wrong_streams_fails_whatever_its_duration() {
    for (audio, video) in [(1, 1), (0, 0), (2, 0), (0, 1)] {
        let error = failed_audio_run(
            Some(audio_snapshot()),
            Ok(output_probe(audio, video, Some("1.000000"))),
        );

        assert_eq!(
            error.code,
            ExportErrorCode::OutputStreamsMismatch,
            "{audio} audio, {video} video"
        );
        assert_eq!(error.measured_duration_us, None);
        assert_eq!(error.expected_duration_us, None);
    }
}

#[test]
fn an_audio_only_exit_with_no_progress_at_all_fails_without_probing() {
    // The missing-`-y` case of ADR 016, for an export without video: ffmpeg refused the
    // reservation, reported nothing, and exited zero. There is nothing written to read back.
    let directory = TestDirectory::new();
    let destination = directory.path.join("out.m4a");
    let (prepared, reserved) = prepared_audio_run(&destination);
    let registry = Arc::new(ExportRegistry::default());
    let slot = registry.begin("42-7").unwrap();

    let error = run_export_with(
        &slot,
        prepared,
        "42-7",
        |_event| {},
        |_request, _on_progress| Ok(exited_zero(None)),
        |_, _, _| unreachable!("an exit with no progress block has nothing to read back"),
    )
    .unwrap_err();

    assert_eq!(error.code, ExportErrorCode::OutputStreamsMismatch);
    assert_eq!(error.detail.as_deref(), Some("stderr tail"));
    assert!(!destination.exists());
    assert!(!reserved.exists());
}

#[test]
fn the_audio_check_expects_the_audio_the_source_covers_and_still_catches_a_loss() {
    // The one-second segment of a source whose audio starts 0.3 s late: the planner expects
    // 0.7 s of audio. A correct export of that source writes 0.7 s and is published; one that
    // lost more fails, and names the 0.7 s it expected.
    let run = |measured: &str| {
        let directory = TestDirectory::new();
        let destination = directory.path.join("out.m4a");
        let (mut prepared, reserved) = prepared_audio_run(&destination);
        prepared
            .plan
            .audio
            .as_mut()
            .expect("the audio plan has audio")
            .expected_duration = Rational::new(7, 10).unwrap();
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("42-7").unwrap();
        let answer = output_probe(1, 0, Some(measured));
        let result = run_export_with(
            &slot,
            prepared,
            "42-7",
            |_event| {},
            |_request, _on_progress| {
                fs::write(&reserved, b"the finished audio").unwrap();
                Ok(exited_zero(Some(audio_snapshot())))
            },
            |_, _, _| Ok(answer),
        );
        (result, destination.exists())
    };

    let (passed, published) = run("0.700000");
    assert_eq!(passed.unwrap(), 0);
    assert!(published);

    let (lost, published) = run("0.500000");
    let error = lost.unwrap_err();
    assert_eq!(error.code, ExportErrorCode::AudioDurationMismatch);
    assert_eq!(error.measured_duration_us, Some(500_000));
    assert_eq!(error.expected_duration_us, Some(700_000));
    assert!(!published);
}

#[test]
fn an_output_that_ffprobe_cannot_read_is_a_wrong_output_with_the_ffmpeg_diagnostic() {
    // An `.m4a` with no index, or an empty reservation, makes ffprobe exit 1 (M5). The fault
    // is in the file ffmpeg wrote, not in the source, so the codes that blame the source --
    // and offer no way back -- are wrong here. ffmpeg's stderr tail says why the file is
    // wrong, and ffprobe's only that it is, so the tail stays the detail.
    let process_failed = failed_audio_run(
        Some(audio_snapshot()),
        Err(ProbeError::ProcessFailed {
            code: Some(1),
            stderr: b"Invalid data found when processing input".to_vec(),
        }),
    );
    let parse_failed = failed_audio_run(
        Some(audio_snapshot()),
        Err(ProbeError::Parse {
            source: crate::ffmpeg::ProbeParseError::Json(
                serde_json::from_slice::<serde_json::Value>(b"{").unwrap_err(),
            ),
            stderr: b"ffprobe's own text".to_vec(),
        }),
    );

    for error in [process_failed, parse_failed] {
        assert_eq!(error.code, ExportErrorCode::OutputStreamsMismatch);
        assert_eq!(error.detail.as_deref(), Some("stderr tail"));
        assert_eq!(error.exit_code, None);
        assert_eq!(error.measured_duration_us, None);
        assert_eq!(error.expected_duration_us, None);
    }
}

#[test]
fn an_output_probe_that_cannot_start_or_answer_keeps_its_ffprobe_code() {
    // These faults are in ffprobe or in the disk, not in the file, so they keep the codes and
    // the diagnostics of the re-probe of the source.
    let timed_out = failed_audio_run(
        Some(audio_snapshot()),
        Err(ProbeError::TimedOut {
            timeout: Duration::from_secs(30),
            stderr: b"the share stopped answering".to_vec(),
        }),
    );
    assert_eq!(timed_out.code, ExportErrorCode::FfprobeTimedOut);
    assert_eq!(
        timed_out.detail.as_deref(),
        Some("the share stopped answering")
    );

    let spawn = failed_audio_run(
        Some(audio_snapshot()),
        Err(ProbeError::Spawn {
            source: std::io::Error::new(std::io::ErrorKind::NotFound, "ffprobe went missing"),
        }),
    );
    assert_eq!(spawn.code, ExportErrorCode::FfprobeSpawnFailed);
    assert_eq!(spawn.detail.as_deref(), Some("ffprobe went missing"));
}

#[test]
fn a_cancel_during_a_slow_output_probe_ends_the_run_as_canceled_at_once() {
    // A share that stopped answering holds ffprobe for up to `PROBE_TIMEOUT`, and an
    // application quit waits five seconds (ADR 017). The run passes its own cancel flag to the
    // probe, and a probe that the flag stopped ends the run as canceled, with nothing
    // published and the reservation deleted. The probe below stands in for that ffprobe: it
    // answers only when the flag it receives is set, as `probe_output_audio` does.
    let directory = TestDirectory::new();
    let destination = directory.path.join("out.m4a");
    let (prepared, reserved) = prepared_audio_run(&destination);
    let registry = Arc::new(ExportRegistry::default());
    let slot = registry.begin("42-7").unwrap();
    let events: RefCell<Vec<ExportEvent>> = RefCell::new(Vec::new());
    let started = std::time::Instant::now();

    let error = std::thread::scope(|scope| {
        let canceler = Arc::clone(&registry);
        scope.spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            assert!(canceler.cancel("42-7"));
        });
        run_export_with(
            &slot,
            prepared,
            "42-7",
            |event| events.borrow_mut().push(event),
            |_request, _on_progress| {
                fs::write(&reserved, b"the finished audio").unwrap();
                Ok(exited_zero(Some(audio_snapshot())))
            },
            |_, _, cancel| {
                let deadline = std::time::Instant::now() + Duration::from_secs(10);
                while !cancel.load(std::sync::atomic::Ordering::SeqCst) {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "the probe never saw the run's cancel flag"
                    );
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(ProbeError::Canceled)
            },
        )
        .unwrap_err()
    });

    assert_eq!(error.code, ExportErrorCode::Canceled);
    assert_eq!(error.detail, None);
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(published(&events), 0);
    assert!(!destination.exists());
    assert!(!reserved.exists());
    assert_eq!(leftover_reservations(&directory), 0);
}

#[test]
fn the_audio_check_runs_before_the_second_cancel_test() {
    // ADR 016's order, for an export without video: the success check, then the cancel
    // flag, then the publication. A cancel that arrives while ffprobe reads the output is
    // seen by the cancel test that follows the check, and nothing is published.
    let directory = TestDirectory::new();
    let destination = directory.path.join("out.m4a");
    let (prepared, reserved) = prepared_audio_run(&destination);
    let registry = Arc::new(ExportRegistry::default());
    let slot = registry.begin("42-7").unwrap();
    let events: RefCell<Vec<ExportEvent>> = RefCell::new(Vec::new());
    let probed = RefCell::new(false);

    let error = run_export_with(
        &slot,
        prepared,
        "42-7",
        |event| events.borrow_mut().push(event),
        |_request, _on_progress| {
            fs::write(&reserved, b"the finished audio").unwrap();
            Ok(exited_zero(Some(audio_snapshot())))
        },
        |_, _, _| {
            *probed.borrow_mut() = true;
            assert!(registry.cancel("42-7"));
            Ok(output_probe(1, 0, Some("1.000000")))
        },
    )
    .unwrap_err();

    assert!(*probed.borrow(), "the check runs before the cancel test");
    assert_eq!(error.code, ExportErrorCode::Canceled);
    assert_eq!(published(&events), 0);
    assert!(!destination.exists());
    assert!(!reserved.exists());

    // A check that fails reports its own failure, even when a cancel arrived during it: the
    // check returns before the cancel test is reached.
    let directory = TestDirectory::new();
    let destination = directory.path.join("out.m4a");
    let (prepared, _reserved) = prepared_audio_run(&destination);
    let registry = Arc::new(ExportRegistry::default());
    let slot = registry.begin("42-8").unwrap();
    let error = run_export_with(
        &slot,
        prepared,
        "42-8",
        |_event| {},
        |_request, _on_progress| Ok(exited_zero(Some(audio_snapshot()))),
        |_, _, _| {
            assert!(registry.cancel("42-8"));
            Ok(output_probe(1, 0, Some("0.100000")))
        },
    )
    .unwrap_err();
    assert_eq!(error.code, ExportErrorCode::AudioDurationMismatch);
}

#[test]
fn a_plan_with_video_that_copies_no_audio_is_verified_by_its_frame_count_and_never_probed() {
    // Video and audio, and video only, keep the frame count as their success check. The
    // output probe below must never run for either. Only a plan that copies its audio reads
    // its file back (ADR 048).
    for streams in [ExportStreams::VideoAndAudio, ExportStreams::VideoOnly] {
        let directory = TestDirectory::new();
        let destination = directory.path.join("out.mp4");
        let pending = PendingOutput::reserve(&destination).unwrap();
        let reserved = pending.path().to_path_buf();
        let prepared = PreparedExport {
            preset_id: "active".to_owned(),
            streams,
            segment_count: 1,
            plan: sample_plan(),
            ffmpeg: PathBuf::from("/usr/bin/ffmpeg"),
            ffprobe: PathBuf::from("/usr/bin/ffprobe"),
            arguments: vec![],
            audio_arguments: None,
            pending,
            work: WorkDirectory::create(
                &destination.parent().unwrap().join("cache"),
                EXPORT_WORK_DIRECTORY,
            )
            .unwrap(),
        };
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("42-7").unwrap();

        let frames = run_export_with(
            &slot,
            prepared,
            "42-7",
            |_event| {},
            |_request, _on_progress| {
                fs::write(&reserved, b"the finished video").unwrap();
                Ok(exited_zero(Some(sample_snapshot(Some(30)))))
            },
            |_, _, _| unreachable!("a plan that copies no audio is verified by its frame count"),
        )
        .unwrap();

        assert_eq!(frames, 30, "{streams:?}");
        assert_eq!(fs::read(&destination).unwrap(), b"the finished video");
    }
}

/// A run that the plan of [`sample_plan`] prepares, with its work directory in `directory`.
fn prepared_video_run(directory: &TestDirectory) -> (PreparedExport, PathBuf, PathBuf) {
    let destination = directory.path.join("out.mp4");
    let pending = PendingOutput::reserve(&destination).unwrap();
    let reserved = pending.path().to_path_buf();
    let work = WorkDirectory::create(&directory.path.join("cache"), EXPORT_WORK_DIRECTORY).unwrap();
    let work_path = work.path().to_path_buf();
    let prepared = PreparedExport {
        preset_id: "active".to_owned(),
        streams: ExportStreams::VideoAndAudio,
        segment_count: 1,
        plan: sample_plan(),
        ffmpeg: PathBuf::from("/usr/bin/ffmpeg"),
        ffprobe: PathBuf::from("/usr/bin/ffprobe"),
        arguments: vec![],
        audio_arguments: None,
        pending,
        work,
    };
    (prepared, reserved, work_path)
}

#[test]
fn the_processes_run_in_the_work_directory_which_goes_before_the_rename() {
    // ADR 055: every export runs in its work directory, and the directory is removed when
    // the processes have ended, before the publication and the rename.
    let directory = TestDirectory::new();
    let (prepared, reserved, work_path) = prepared_video_run(&directory);
    let registry = Arc::new(ExportRegistry::default());
    let slot = registry.begin("42-7").unwrap();
    let removed_at_publishing = RefCell::new(None);

    let frames = run_export_with(
        &slot,
        prepared,
        "42-7",
        |event| {
            if matches!(event, ExportEvent::Publishing { .. }) {
                *removed_at_publishing.borrow_mut() = Some(!work_path.exists());
            }
        },
        |request, _on_progress| {
            assert_eq!(request.working_directory, Some(work_path.as_path()));
            assert!(work_path.is_dir());
            fs::write(&reserved, b"the finished video").unwrap();
            Ok(exited_zero(Some(sample_snapshot(Some(30)))))
        },
        |_, _, _| unreachable!("a plan that copies no audio is verified by its frame count"),
    )
    .unwrap();

    assert_eq!(frames, 30);
    assert_eq!(*removed_at_publishing.borrow(), Some(true));
    assert!(!work_path.exists());
}

#[test]
fn a_failed_run_and_a_dropped_run_remove_the_work_directory() {
    let directory = TestDirectory::new();
    let registry = Arc::new(ExportRegistry::default());
    let slot = registry.begin("42-7").unwrap();

    // A process that does not start.
    let (prepared, _, work_path) = prepared_video_run(&directory);
    let error = run_export_with(
        &slot,
        prepared,
        "42-7",
        |_event| {},
        |_request, _on_progress| Err(std::io::Error::other("no ffmpeg")),
        |_, _, _| unreachable!("the run fails before its check"),
    )
    .unwrap_err();
    assert_eq!(error.code, ExportErrorCode::FfmpegSpawnFailed);
    assert!(!work_path.exists());

    // A process that fails.
    let (prepared, _, work_path) = prepared_video_run(&directory);
    let error = run_export_with(
        &slot,
        prepared,
        "42-7",
        |_event| {},
        |_request, _on_progress| {
            Ok(ExportProcessOutcome {
                status: ExportProcessStatus::Exited {
                    code: Some(1),
                    success: false,
                },
                ..exited_zero(None)
            })
        },
        |_, _, _| unreachable!("the run fails before its check"),
    )
    .unwrap_err();
    assert_eq!(error.code, ExportErrorCode::FfmpegProcessFailed);
    assert!(!work_path.exists());

    // A cancel after preparation drops the prepared export.
    let (prepared, _, work_path) = prepared_video_run(&directory);
    drop(prepared);
    assert!(!work_path.exists());
}

// -- the copy of the audio: the stream check of an export with video (ADR 048) ---------

/// A run of the one-second sample plan with video that copies its audio, ready for
/// [`run_export_with`], and the reserved path it writes.
fn prepared_copy_run(destination: &Path) -> (PreparedExport, PathBuf) {
    let pending = PendingOutput::reserve(destination).unwrap();
    let reserved = pending.path().to_path_buf();
    let mut plan = sample_plan();
    plan.copied_audio = Some(crate::ffmpeg::export::CopiedAudio {
        stream_index: 1,
        start: Rational::new(0, 1).unwrap(),
        end: Rational::new(1, 1).unwrap(),
        adts_to_asc: false,
    });
    let prepared = PreparedExport {
        preset_id: "active".to_owned(),
        streams: ExportStreams::VideoAndAudio,
        segment_count: 1,
        plan,
        ffmpeg: PathBuf::from("/usr/bin/ffmpeg"),
        ffprobe: PathBuf::from("/usr/bin/ffprobe"),
        arguments: vec![],
        audio_arguments: Some(vec![]),
        pending,
        work: WorkDirectory::create(
            &destination.parent().unwrap().join("cache"),
            EXPORT_WORK_DIRECTORY,
        )
        .unwrap(),
    };
    (prepared, reserved)
}

/// Run the copy plan with video over a destination that already holds a previous export: the
/// process exits zero after `frames` frames, and the output probe answers `answer`. Returns
/// the result, the number of `publishing` events, whether the probe ran, and the contents of
/// the destination afterwards.
fn copy_run(
    frames: u64,
    answer: Result<OutputAudioProbe, ProbeError>,
) -> (Result<u64, ExportCommandError>, usize, bool, Vec<u8>) {
    let directory = TestDirectory::new();
    let destination = directory.path.join("out.mp4");
    fs::write(&destination, b"a previous export").unwrap();
    let (prepared, reserved) = prepared_copy_run(&destination);
    let registry = Arc::new(ExportRegistry::default());
    let slot = registry.begin("42-7").unwrap();
    let events: RefCell<Vec<ExportEvent>> = RefCell::new(Vec::new());
    let probed = Cell::new(false);

    let result = run_export_with(
        &slot,
        prepared,
        "42-7",
        |event| events.borrow_mut().push(event),
        |_request, _on_progress| {
            fs::write(&reserved, b"the finished video").unwrap();
            Ok(exited_zero(Some(sample_snapshot(Some(frames)))))
        },
        |_, file, _| {
            // The check reads the reservation, before the publication.
            assert_eq!(file, reserved);
            assert_eq!(published(&events), 0);
            probed.set(true);
            answer
        },
    );
    assert!(!reserved.exists());
    assert_eq!(leftover_reservations(&directory), 0);
    let contents = fs::read(&destination).unwrap();
    (result, published(&events), probed.get(), contents)
}

#[test]
fn a_copy_with_both_streams_is_published_after_the_frame_count_and_the_stream_check() {
    let (result, publishing, probed, contents) =
        copy_run(30, Ok(output_probe(1, 1, Some("1.010000"))));

    assert_eq!(result.unwrap(), 30);
    assert!(probed);
    assert_eq!(publishing, 1);
    assert_eq!(contents, b"the finished video");
}

#[test]
fn a_copy_whose_file_lost_a_stream_is_not_published() {
    for (audio, video) in [(0, 1), (1, 0), (2, 1), (0, 0)] {
        let (result, publishing, probed, contents) =
            copy_run(30, Ok(output_probe(audio, video, Some("1.000000"))));

        let error = result.unwrap_err();
        assert_eq!(
            error.code,
            ExportErrorCode::OutputStreamsMismatch,
            "{audio} audio, {video} video"
        );
        assert_eq!(error.detail.as_deref(), Some("stderr tail"));
        assert!(probed);
        assert_eq!(publishing, 0);
        assert_eq!(contents, b"a previous export");
    }
}

#[test]
fn a_copy_that_lost_frames_fails_on_its_frame_count_without_probing() {
    let (result, publishing, probed, contents) =
        copy_run(29, Ok(output_probe(1, 1, Some("1.000000"))));

    assert_eq!(
        result.unwrap_err().code,
        ExportErrorCode::FrameCountMismatch
    );
    assert!(!probed);
    assert_eq!(publishing, 0);
    assert_eq!(contents, b"a previous export");
}

#[test]
fn a_failed_read_of_a_copy_is_reported_by_where_the_fault_is() {
    // A fault in the file is a wrong output, with the stderr of ffmpeg. A cancel is a cancel.
    // A fault of ffprobe keeps its own code.
    let (result, ..) = copy_run(
        30,
        Err(ProbeError::ProcessFailed {
            code: Some(1),
            stderr: b"moov atom not found".to_vec(),
        }),
    );
    let error = result.unwrap_err();
    assert_eq!(error.code, ExportErrorCode::OutputStreamsMismatch);
    assert_eq!(error.detail.as_deref(), Some("stderr tail"));

    let (result, publishing, _, contents) = copy_run(30, Err(ProbeError::Canceled));
    assert_eq!(result.unwrap_err().code, ExportErrorCode::Canceled);
    assert_eq!(publishing, 0);
    assert_eq!(contents, b"a previous export");

    let (result, publishing, _, contents) = copy_run(
        30,
        Err(ProbeError::TimedOut {
            timeout: std::time::Duration::from_secs(30),
            stderr: Vec::new(),
        }),
    );
    assert_eq!(result.unwrap_err().code, ExportErrorCode::FfprobeTimedOut);
    assert_eq!(publishing, 0);
    assert_eq!(contents, b"a previous export");
}

#[test]
fn a_cancel_during_the_stream_check_of_a_copy_publishes_nothing() {
    // The cancel arrives while ffprobe reads a correct file. The second cancel test of ADR 016
    // runs after the check, so the run ends as canceled.
    let directory = TestDirectory::new();
    let destination = directory.path.join("out.mp4");
    let (prepared, reserved) = prepared_copy_run(&destination);
    let registry = Arc::new(ExportRegistry::default());
    let slot = registry.begin("42-7").unwrap();
    let events: RefCell<Vec<ExportEvent>> = RefCell::new(Vec::new());

    let error = run_export_with(
        &slot,
        prepared,
        "42-7",
        |event| events.borrow_mut().push(event),
        |_request, _on_progress| {
            fs::write(&reserved, b"the finished video").unwrap();
            Ok(exited_zero(Some(sample_snapshot(Some(30)))))
        },
        |_, _, _| {
            registry.cancel("42-7");
            Ok(output_probe(1, 1, Some("1.000000")))
        },
    )
    .unwrap_err();

    assert_eq!(error.code, ExportErrorCode::Canceled);
    assert_eq!(published(&events), 0);
    assert!(!destination.exists());
    assert!(!reserved.exists());
}

#[test]
fn an_export_that_must_create_its_file_keeps_a_file_that_appeared_while_it_ran() {
    let directory = TestDirectory::new();
    let destination = fs::canonicalize(&directory.path).unwrap().join("out.mp4");
    let (mut prepared, _) = prepared_copy_run(&destination);
    prepared.pending = PendingOutput::reserve_new(&destination).unwrap();
    let reserved = prepared.pending.path().to_path_buf();
    let registry = Arc::new(ExportRegistry::default());
    let slot = registry.begin("42-7").unwrap();

    let error = run_export_with(
        &slot,
        prepared,
        "42-7",
        |_event| {},
        |_request, _on_progress| {
            fs::write(&reserved, b"the finished video").unwrap();
            fs::write(&destination, b"a file of another program").unwrap();
            Ok(exited_zero(Some(sample_snapshot(Some(30)))))
        },
        |_, _, _| Ok(output_probe(1, 1, Some("1.000000"))),
    )
    .unwrap_err();

    assert_eq!(error.code, ExportErrorCode::OutputRenameFailed);
    // The system made this refusal, so its message stays as the diagnostic.
    assert!(error.detail.is_some());
    assert_eq!(
        fs::read(&destination).unwrap(),
        b"a file of another program"
    );
    assert_eq!(leftover_reservations(&directory), 0);
}

/// An export to `output/out.mp4` that must create its file. The swap moves `output` away, puts a link
/// to `elsewhere` in its place, and puts a file of another program there with the reserved name.
#[cfg(unix)]
fn swapped_folder_run(directory: &TestDirectory) -> (PreparedExport, PathBuf, impl Fn()) {
    let root = fs::canonicalize(&directory.path).unwrap();
    let (output, elsewhere) = (root.join("output"), root.join("elsewhere"));
    fs::create_dir(&output).unwrap();
    fs::create_dir(&elsewhere).unwrap();
    // The work directory of the run is outside of the folder that moves.
    let (mut prepared, _) = prepared_copy_run(&root.join("out.mp4"));
    prepared.pending = PendingOutput::reserve_new(&output.join("out.mp4")).unwrap();
    let foreign = elsewhere.join(prepared.pending.path().file_name().unwrap());
    let written = foreign.clone();
    let swap = move || {
        fs::rename(&output, root.join("moved")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &output).unwrap();
        fs::write(&written, b"a file of another program").unwrap();
    };
    (prepared, foreign, swap)
}

#[cfg(unix)]
#[test]
fn an_export_that_must_create_its_file_does_not_start_when_its_folder_was_swapped() {
    let directory = TestDirectory::new();
    let (prepared, foreign, swap) = swapped_folder_run(&directory);
    swap();
    let registry = Arc::new(ExportRegistry::default());
    let slot = registry.begin("42-7").unwrap();

    let error = run_export_with(
        &slot,
        prepared,
        "42-7",
        |_event| {},
        |_, _| unreachable!("ffmpeg would write over the file of another program"),
        |_, _, _| unreachable!("nothing was written"),
    )
    .unwrap_err();

    assert_eq!(error.code, ExportErrorCode::OutputNotWritable);
    assert_eq!(error.detail, None);
    assert_eq!(fs::read(&foreign).unwrap(), b"a file of another program");
}

#[cfg(unix)]
#[test]
fn a_folder_that_was_swapped_while_ffmpeg_ran_is_neither_probed_nor_cleaned() {
    let finished = ExportProcessStatus::Exited {
        code: Some(0),
        success: true,
    };
    for (status, code) in [
        (finished, ExportErrorCode::OutputNotWritable),
        (ExportProcessStatus::Canceled, ExportErrorCode::Canceled),
    ] {
        let directory = TestDirectory::new();
        let (prepared, foreign, swap) = swapped_folder_run(&directory);
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("42-7").unwrap();
        let events: RefCell<Vec<ExportEvent>> = RefCell::new(Vec::new());

        let error = run_export_with(
            &slot,
            prepared,
            "42-7",
            |event| events.borrow_mut().push(event),
            |_request, _on_progress| {
                swap();
                Ok(ExportProcessOutcome {
                    status,
                    ..exited_zero(Some(sample_snapshot(Some(30))))
                })
            },
            |_, _, _| unreachable!("the path leads to the file of another program"),
        )
        .unwrap_err();

        assert_eq!(error.code, code);
        assert_eq!(published(&events), 0);
        assert_eq!(fs::read(&foreign).unwrap(), b"a file of another program");
    }
}

#[cfg(unix)]
#[test]
fn a_rename_failure_with_no_operating_system_code_carries_no_detail() {
    // `fsutil::replace_file_within` manufactures exactly one error: the Unix refusal to
    // overwrite a read-only destination (ADR 015). No system call ran, so it carries no raw
    // operating-system code, and its message is Rust-authored English that ADR 011 keeps out
    // of the interface. Without the guard on this mapping that sentence reaches the frontend
    // as `detail` and is shown to the user untranslated.
    use std::os::unix::fs::PermissionsExt;

    let directory = TestDirectory::new();
    let destination = directory.path.join("out.mp4");
    fs::write(&destination, b"protected contents").unwrap();
    let plan = sample_plan();
    let pending = PendingOutput::reserve(&destination).unwrap();
    let reserved = pending.path().to_path_buf();
    fs::set_permissions(&destination, fs::Permissions::from_mode(0o444)).unwrap();
    let prepared = PreparedExport {
        preset_id: "active".to_owned(),
        streams: ExportStreams::VideoAndAudio,
        segment_count: 1,
        plan,
        ffmpeg: PathBuf::from("/usr/bin/ffmpeg"),
        ffprobe: PathBuf::from("/usr/bin/ffprobe"),
        arguments: vec![],
        audio_arguments: None,
        pending,
        work: WorkDirectory::create(
            &destination.parent().unwrap().join("cache"),
            EXPORT_WORK_DIRECTORY,
        )
        .unwrap(),
    };
    let registry = Arc::new(ExportRegistry::default());
    let slot = registry.begin("42-7").unwrap();

    let error = run_export_with(
        &slot,
        prepared,
        "42-7",
        |_event| {},
        |_request, _on_progress| {
            Ok(ExportProcessOutcome {
                status: ExportProcessStatus::Exited {
                    code: Some(0),
                    success: true,
                },
                stderr: Vec::new(),
                last_progress: Some(sample_snapshot(Some(30))),
            })
        },
        |_, _, _| unreachable!("a plan with video is verified by its frame count"),
    )
    .unwrap_err();

    assert_eq!(error.code, ExportErrorCode::OutputRenameFailed);
    assert_eq!(
        error.detail, None,
        "a synthetic error's Rust-authored message must not reach the interface"
    );
    assert_eq!(
        fs::read(&destination).unwrap(),
        b"protected contents",
        "the protected destination must keep its contents"
    );
    assert!(
        !reserved.exists(),
        "a failed commit must still remove the reservation"
    );
}
