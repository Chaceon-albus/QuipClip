//! The export thread that watches a preparation: its reports, the cancel, the time limit, and the
//! release of the slot.

use super::*;

/// Limits for the tests of [`run_export_job_with`] that do not reach a limit: a deadline far
/// away, and a poll long enough that a wait for it would show in the time of a test.
const NO_LIMIT_REACHED: PreparationLimits = PreparationLimits {
    timeout: Duration::from_secs(600),
    grace: Duration::from_secs(30),
    poll: Duration::from_secs(10),
    ..PreparationLimits::PRODUCTION
};

/// Wait until `path` is gone, for at most five seconds, and tell whether it went.
fn eventually_gone(path: &Path) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while path.exists() {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    true
}

#[test]
fn a_failure_of_preparation_is_reported_before_the_slot_is_released() {
    let registry = Arc::new(ExportRegistry::default());
    let slot = registry.begin("1-0").unwrap();
    let reported = RefCell::new(None);
    let ran = Cell::new(false);

    run_export_job_with(
        slot,
        NO_LIMIT_REACHED,
        |_| {},
        |_, _| Err(ExportCommandError::new(ExportErrorCode::SourceNotFound)),
        |_, _| ran.set(true),
        |error| {
            // The wait at an application quit takes a free slot to mean that the run has
            // reported and cleaned up (ADR 017).
            assert_eq!(registry.active_run_id().as_deref(), Some("1-0"));
            *reported.borrow_mut() = Some(error.code);
        },
    );

    assert_eq!(*reported.borrow(), Some(ExportErrorCode::SourceNotFound));
    assert!(!ran.get());
    assert_eq!(registry.active_run_id(), None);
}

/// Wait until the watching thread sent `count` reports.
fn wait_for_reports<T>(reports: &Mutex<Vec<T>>, count: usize) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while reports.lock().unwrap().len() < count {
        assert!(
            Instant::now() < deadline,
            "the watching thread did not send {count} reports in 10 s"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Run `prepare` on a helper with `limits`, and give its answer and the read part of each report
/// in microseconds, with its time. Each report has the total of [`check_of_ten_seconds`].
fn reports_of(
    limits: PreparationLimits,
    cancel: &AtomicBool,
    prepare: impl FnOnce(&AtomicBool, &PreparationStageCell) -> Result<(), ExportCommandError>
        + Send
        + 'static,
) -> (Result<(), ExportCommandError>, Vec<(u64, Instant)>) {
    let mut reports = Vec::new();
    let answer = prepare_on_helper(
        "check-test",
        cancel,
        limits,
        |progress| {
            assert_eq!(progress.total_us, 10_000_000);
            reports.push((progress.read_us, Instant::now()));
        },
        prepare,
    );
    (answer, reports)
}

fn values(reports: &[(u64, Instant)]) -> Vec<u64> {
    reports.iter().map(|&(read, _)| read).collect()
}

#[test]
fn the_reports_of_the_check_start_after_one_second_and_come_four_times_a_second() {
    let limits = PreparationLimits::PRODUCTION.for_sources(3);
    assert_eq!(limits.report_delay, Duration::from_secs(1));
    assert_eq!(limits.report_interval, Duration::from_millis(250));
    assert_eq!(limits.poll, Duration::from_millis(50));
}

#[test]
fn a_check_reports_each_new_value_once_and_ends_at_the_total() {
    let (answer, reports) = reports_of(each_report(), &AtomicBool::new(false), check_in_two_steps);
    assert!(answer.is_ok(), "{answer:?}");
    assert_eq!(values(&reports), [0, 4_000_000, 10_000_000]);
}

#[test]
fn a_check_whose_total_was_reported_reports_it_once() {
    let (answer, reports) = reports_of(each_report(), &AtomicBool::new(false), |_, stage| {
        let check = check_of_ten_seconds(stage);
        check.end();
        // The preparation goes on behind the reads. The looks of the first wait find the total,
        // and those of the second one find it again.
        wait_for_a_look(stage);
        wait_for_a_look(stage);
        Ok(())
    });
    assert!(answer.is_ok(), "{answer:?}");
    assert_eq!(values(&reports).last(), Some(&10_000_000));
    assert_eq!(
        values(&reports)
            .iter()
            .filter(|&&read| read == 10_000_000)
            .count(),
        1
    );
}

#[test]
fn a_check_reports_nothing_before_its_reads_took_the_delay_together() {
    // The read counts for at most its limit of 200 ms, far below the delay.
    let limits = PreparationLimits {
        report_delay: Duration::from_secs(5),
        ..each_report()
    };
    let prepare = |_: &AtomicBool, stage: &PreparationStageCell| {
        let check = check_of_ten_seconds(stage);
        {
            let _read = stage.start_gap_read(Duration::from_millis(200));
            check.read_to(4);
            wait_for_a_look(stage);
        }
        check.end();
        Ok(())
    };
    let (answer, reports) = reports_of(limits, &AtomicBool::new(false), prepare);
    assert!(answer.is_ok(), "{answer:?}");
    assert_eq!(values(&reports), [] as [u64; 0]);
}

#[test]
fn the_first_report_counts_the_time_of_the_reads_and_not_of_the_steps_between_them() {
    // Each read is shorter than the delay, and the two together are longer. A read counts for at
    // most its limit, so a loaded machine cannot make one longer than the delay.
    let read_limit = Duration::from_millis(200);
    let limits = PreparationLimits {
        report_delay: Duration::from_millis(300),
        ..each_report()
    };
    let reports = Arc::new(Mutex::new(Vec::new()));
    let helper_reports = Arc::clone(&reports);
    let answer = prepare_on_helper(
        "check-test",
        &AtomicBool::new(false),
        limits,
        |progress| reports.lock().unwrap().push(progress.read_us),
        move |_, stage| {
            let check = check_of_ten_seconds(stage);
            check.read_to(1);
            {
                let _read = stage.start_gap_read(read_limit);
                std::thread::sleep(read_limit);
            }
            // A step between two reads, longer than the delay. A look at its end reports
            // nothing.
            std::thread::sleep(Duration::from_millis(350));
            wait_for_a_look(stage);
            check.read_to(4);
            // No look that found the value of the first read goes on into the second read.
            wait_for_a_look(stage);
            let _read = stage.start_gap_read(read_limit);
            // The second read goes on until the first report, also on a loaded machine.
            wait_for_reports(&helper_reports, 1);
            Ok(())
        },
    );
    assert!(answer.is_ok(), "{answer:?}");
    assert_eq!(*reports.lock().unwrap(), [4_000_000, 10_000_000]);
}

#[test]
fn the_first_report_does_not_count_the_time_of_a_scan() {
    let limits = PreparationLimits {
        report_delay: Duration::from_millis(300),
        ..each_report()
    };
    let prepare = |_: &AtomicBool, stage: &PreparationStageCell| {
        let check = check_of_ten_seconds(stage);
        {
            let _scan = stage.start_flv_scan(Duration::from_secs(60));
            check.read_to(4);
            std::thread::sleep(Duration::from_millis(350));
            wait_for_a_look(stage);
        }
        check.end();
        Ok(())
    };
    let (answer, reports) = reports_of(limits, &AtomicBool::new(false), prepare);
    assert!(answer.is_ok(), "{answer:?}");
    assert_eq!(values(&reports), [] as [u64; 0]);
}

#[test]
fn two_reports_of_a_check_have_the_interval_between_them_and_the_last_one_does_not_wait() {
    let limits = PreparationLimits {
        report_interval: Duration::from_millis(60),
        ..each_report()
    };
    let reports = Arc::new(Mutex::new(Vec::new()));
    let helper_reports = Arc::clone(&reports);
    let answer = prepare_on_helper(
        "check-test",
        &AtomicBool::new(false),
        limits,
        |progress| {
            let report = (progress.read_us, Instant::now());
            reports.lock().unwrap().push(report);
        },
        move |_, stage| {
            let check = check_of_ten_seconds(stage);
            wait_for_reports(&helper_reports, 1);
            check.read_to(4);
            wait_for_reports(&helper_reports, 2);
            check.read_to(8);
            wait_for_reports(&helper_reports, 3);
            Ok(())
        },
    );
    assert!(answer.is_ok(), "{answer:?}");
    let reports = reports.lock().unwrap();
    assert_eq!(values(&reports), [0, 4_000_000, 8_000_000, 10_000_000]);
    for pair in reports[..3].windows(2) {
        let between = pair[1].1 - pair[0].1;
        assert!(between >= limits.report_interval, "{between:?}");
    }

    // The interval of ten minutes keeps each value behind the first one back, but not the last.
    let limits = PreparationLimits {
        report_interval: Duration::from_secs(600),
        ..each_report()
    };
    let (answer, reports) = reports_of(limits, &AtomicBool::new(false), check_in_two_steps);
    assert!(answer.is_ok(), "{answer:?}");
    assert_eq!(values(&reports), [0, 10_000_000]);
}

#[test]
fn a_check_with_nothing_to_read_reports_nothing() {
    for with_check in [false, true] {
        let answer = prepare_on_helper(
            "check-test",
            &AtomicBool::new(false),
            each_report(),
            |progress| panic!("no report expected: {progress:?}"),
            move |_, stage| {
                if with_check {
                    stage.start_check(AudioCheck::new([None, None]));
                }
                let _read = stage.start_gap_read(Duration::from_secs(60));
                wait_for_a_look(stage);
                Ok(())
            },
        );
        assert!(answer.is_ok(), "{answer:?}");
    }
}

#[test]
fn a_stop_and_a_failure_of_the_preparation_end_the_reports() {
    // The check goes on in the grace, and it even ends there.
    let cancel = Arc::new(AtomicBool::new(false));
    let helper_cancel = Arc::clone(&cancel);
    let (answer, reports) = reports_of(each_report(), &cancel, move |stop, stage| {
        let check = check_of_ten_seconds(stage);
        wait_for_a_look(stage);
        helper_cancel.store(true, Ordering::SeqCst);
        let _ = hang(stop);
        check.read_to(4);
        std::thread::sleep(Duration::from_millis(20));
        check.end();
        std::thread::sleep(Duration::from_millis(20));
        Ok(())
    });
    assert_eq!(answer.unwrap_err().code, ExportErrorCode::Canceled);
    assert_eq!(values(&reports), [0]);

    let limits = PreparationLimits {
        report_interval: Duration::from_secs(600),
        ..each_report()
    };
    let (answer, reports) = reports_of(limits, &AtomicBool::new(false), |_, stage| {
        let check = check_of_ten_seconds(stage);
        wait_for_a_look(stage);
        check.end();
        Err(ExportCommandError::new(ExportErrorCode::NoSegments))
    });
    assert_eq!(answer.unwrap_err().code, ExportErrorCode::NoSegments);
    assert_eq!(values(&reports), [0]);
}

#[test]
fn a_stop_that_comes_in_the_poll_of_the_answer_gets_no_last_report() {
    let reports_with = |canceled: bool| {
        let stage = PreparationStageCell::default();
        check_of_ten_seconds(&stage);
        let reports = RefCell::new(Vec::new());
        let mut reporter = CheckReporter::new(each_report(), |progress: AudioCheckProgress| {
            reports.borrow_mut().push(progress.read_us);
        });
        reporter.poll(&stage);
        // The answer is there before the first poll of the watchdog, and so is the Stop.
        let (sender, receiver) = std::sync::mpsc::channel();
        sender.send(Ok(())).unwrap();
        let answer = watch_preparation(
            &receiver,
            &AtomicBool::new(canceled),
            &AtomicBool::new(false),
            &stage,
            NO_LIMIT_REACHED,
            reporter,
        );
        assert!(answer.is_ok(), "{answer:?}");
        reports.into_inner()
    };
    assert_eq!(reports_with(false), [0, 10_000_000]);
    assert_eq!(reports_with(true), [0]);
}

#[test]
fn the_poll_that_finds_the_stop_or_the_limit_is_the_end_of_the_reports() {
    let reports_with = |canceled: bool, timeout: Duration| {
        let stage = PreparationStageCell::default();
        let check = check_of_ten_seconds(&stage);
        let reports = RefCell::new(Vec::new());
        let limits = PreparationLimits {
            timeout,
            ..each_report()
        };
        let mut reporter = CheckReporter::new(limits, |progress: AudioCheckProgress| {
            reports.borrow_mut().push(progress.read_us);
        });
        reporter.poll(&stage);
        check.read_to(4);
        let stop = AtomicBool::new(false);
        let (sender, receiver) = std::sync::mpsc::channel();
        let answer = std::thread::scope(|scope| {
            scope.spawn(|| {
                // The deadline ends the test also when the watch panics or sets no stop flag.
                let deadline = Instant::now() + Duration::from_secs(10);
                while !stop.load(Ordering::SeqCst) && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(1));
                }
                // The helper ends the check in the grace, and it even succeeds there.
                check.end();
                sender.send(Ok(())).unwrap();
                assert!(stop.load(Ordering::SeqCst), "no stop flag for 10 s");
            });
            let canceled = AtomicBool::new(canceled);
            watch_preparation(&receiver, &canceled, &stop, &stage, limits, reporter)
        });
        (answer.unwrap_err().code, reports.into_inner())
    };
    assert_eq!(
        reports_with(true, Duration::from_secs(60)),
        (ExportErrorCode::Canceled, vec![0])
    );
    assert_eq!(
        reports_with(false, Duration::ZERO),
        (ExportErrorCode::PreparationTimedOut, vec![0])
    );
}

#[test]
fn the_events_of_a_check_lie_between_the_preparation_and_the_start_with_numbers_in_order() {
    use crate::commands::export_journal::{ExportJournal, RunFacts};

    let directory = TestDirectory::new();
    let destination = directory.path.join("out.m4a");
    let registry = Arc::new(ExportRegistry::default());
    let slot = registry.begin("1-0").unwrap();
    let journal = ExportJournal::default();
    journal.record_submission(
        "1-0",
        RunFacts {
            output_path: "/out.m4a".to_owned(),
            preset_name: "AAC".to_owned(),
            segment_count: 1,
            streams: ExportStreams::AudioOnly,
        },
    );
    let sent = RefCell::new(Vec::new());
    let emit = |event: ExportEvent| {
        journal.emit(event, |seq, event| {
            let value = serde_json::to_value(event).unwrap();
            assert_eq!(value["runId"], "1-0");
            sent.borrow_mut().push((
                seq,
                value["event"].as_str().unwrap().to_owned(),
                value["readUs"].as_u64(),
                value["totalUs"].as_u64(),
            ));
        });
    };

    emit(ExportEvent::Preparing {
        run_id: "1-0".to_owned(),
    });
    run_export_job_with(
        slot,
        each_report(),
        |progress| emit(preparation_event("1-0", progress)),
        move |stop, stage| {
            check_in_two_steps(stop, stage)?;
            Ok(prepared_audio_run(&destination).0)
        },
        |_, prepared| {
            emit(ExportEvent::Started {
                run_id: "1-0".to_owned(),
                output_path: "/out.m4a".to_owned(),
                segment_count: prepared.segment_count,
                total_duration_us: 1_000_000,
                expected_frames: None,
            });
        },
        |error| panic!("{error:?}"),
    );

    let check = |seq, read| {
        (
            seq,
            "preparationProgress".to_owned(),
            Some(read),
            Some(10_000_000),
        )
    };
    assert_eq!(
        sent.into_inner(),
        [
            (1, "preparing".to_owned(), None, None),
            check(2, 0),
            check(3, 4_000_000),
            check(4, 10_000_000),
            (5, "started".to_owned(), None, None),
        ]
    );
}

#[test]
fn a_panic_in_preparation_is_reported_as_command_execution_failed() {
    let registry = Arc::new(ExportRegistry::default());
    let slot = registry.begin("1-0").unwrap();
    let reported = RefCell::new(None);

    run_export_job_with(
        slot,
        NO_LIMIT_REACHED,
        |_| {},
        |_, _| panic!("preparation panicked"),
        |_, _| unreachable!(),
        |error| {
            assert_eq!(registry.active_run_id().as_deref(), Some("1-0"));
            *reported.borrow_mut() = Some(error);
        },
    );

    let error = reported.into_inner().unwrap();
    assert_eq!(error.code, ExportErrorCode::CommandExecutionFailed);
    assert_eq!(error.detail.as_deref(), Some("preparation panicked"));
    assert_eq!(registry.active_run_id(), None);
}

#[test]
fn a_cancel_after_preparation_deletes_the_reservation_and_reports_canceled() {
    let directory = TestDirectory::new();
    let registry = Arc::new(ExportRegistry::default());
    let slot = registry.begin("1-0").unwrap();
    let reported = RefCell::new(None);
    let reserved = Arc::new(std::sync::Mutex::new(None));
    let destination = directory.path.join("out.m4a");
    let helper_registry = Arc::clone(&registry);
    let helper_reserved = Arc::clone(&reserved);

    run_export_job_with(
        slot,
        NO_LIMIT_REACHED,
        |_| {},
        move |_, _| {
            let (prepared, path) = prepared_audio_run(&destination);
            *helper_reserved.lock().unwrap() = Some(path);
            // The cancel lands after preparation passed its own checks.
            helper_registry.cancel("1-0");
            Ok(prepared)
        },
        |_, _| unreachable!(),
        |error| {
            let path = reserved.lock().unwrap().clone().unwrap();
            assert!(!path.exists(), "the reservation goes before the report");
            assert_eq!(registry.active_run_id().as_deref(), Some("1-0"));
            *reported.borrow_mut() = Some(error.code);
        },
    );

    assert_eq!(*reported.borrow(), Some(ExportErrorCode::Canceled));
    assert_eq!(registry.active_run_id(), None);
}

#[test]
fn a_prepared_export_runs_with_its_slot_and_without_a_wait_for_the_poll() {
    let directory = TestDirectory::new();
    let registry = Arc::new(ExportRegistry::default());
    let slot = registry.begin("1-0").unwrap();
    let ran = Cell::new(false);
    let destination = directory.path.join("out.m4a");
    let started = Instant::now();

    run_export_job_with(
        slot,
        NO_LIMIT_REACHED,
        |_| {},
        move |_, _| Ok(prepared_audio_run(&destination).0),
        |slot, prepared| {
            // The answer ends the wait at once. A wait for the poll of ten seconds would show.
            assert!(started.elapsed() < Duration::from_secs(5));
            assert_eq!(slot.run_id(), "1-0");
            assert_eq!(registry.active_run_id().as_deref(), Some("1-0"));
            assert_eq!(prepared.streams, ExportStreams::AudioOnly);
            ran.set(true);
        },
        |_| unreachable!(),
    );

    assert!(ran.get());
    assert_eq!(registry.active_run_id(), None);
}

#[test]
fn a_cancel_during_a_blocked_preparation_reports_after_the_grace_and_frees_the_slot() {
    let directory = TestDirectory::new();
    let registry = Arc::new(ExportRegistry::default());
    let slot = registry.begin("1-0").unwrap();
    let reported = RefCell::new(None);
    let ran = Cell::new(false);
    let destination = directory.path.join("out.m4a");
    let helper_registry = Arc::clone(&registry);
    let (reserved_sender, reserved) = std::sync::mpsc::channel::<PathBuf>();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let saw_stop = Arc::new(AtomicBool::new(false));
    let helper_saw_stop = Arc::clone(&saw_stop);
    let grace = Duration::from_millis(200);
    let started = Instant::now();

    run_export_job_with(
        slot,
        PreparationLimits {
            timeout: Duration::from_secs(60),
            grace,
            poll: Duration::from_millis(5),
            ..PreparationLimits::PRODUCTION
        },
        |_| {},
        move |stop, _| {
            let (prepared, path) = prepared_audio_run(&destination);
            reserved_sender.send(path).unwrap();
            helper_registry.cancel("1-0");
            // Stands for a call that a share holds: it does not read the stop flag.
            let _ = released.recv();
            helper_saw_stop.store(stop.load(Ordering::SeqCst), Ordering::SeqCst);
            Ok(prepared)
        },
        |_, _| ran.set(true),
        |error| {
            assert_eq!(registry.active_run_id().as_deref(), Some("1-0"));
            *reported.borrow_mut() = Some(error.code);
        },
    );

    assert!(started.elapsed() >= grace);
    assert_eq!(*reported.borrow(), Some(ExportErrorCode::Canceled));
    // The slot is free while the helper is still blocked, so the next run can start.
    assert_eq!(registry.active_run_id(), None);
    let path = reserved.recv().unwrap();
    assert!(
        path.exists(),
        "the blocked helper still holds its reservation"
    );

    // The blocked call returns with a prepared export. Its send fails, and the export drops
    // on the helper thread, which deletes the temporary file.
    release.send(()).unwrap();
    assert!(eventually_gone(&path), "the late reservation is deleted");
    assert!(saw_stop.load(Ordering::SeqCst));
    assert!(!ran.get());
}

#[test]
fn a_blocked_preparation_times_out_and_names_its_stage() {
    let registry = Arc::new(ExportRegistry::default());
    let slot = registry.begin("1-0").unwrap();
    let reported = RefCell::new(None);
    let (release, released) = std::sync::mpsc::channel::<()>();

    run_export_job_with(
        slot,
        PreparationLimits {
            // Long enough that the helper surely set its stage on a loaded machine.
            timeout: Duration::from_secs(1),
            grace: Duration::from_millis(50),
            poll: Duration::from_millis(5),
            ..PreparationLimits::PRODUCTION
        },
        |_| {},
        move |_, stage| {
            stage.enter(PreparationStage::ReProbe);
            // Stands for a call that a share holds.
            let _ = released.recv();
            Err(ExportCommandError::new(ExportErrorCode::FfprobeTimedOut))
        },
        |_, _| unreachable!(),
        |error| {
            assert_eq!(registry.active_run_id().as_deref(), Some("1-0"));
            *reported.borrow_mut() = Some(error);
        },
    );

    let error = reported.into_inner().unwrap();
    assert_eq!(error.code, ExportErrorCode::PreparationTimedOut);
    assert_eq!(error.detail.as_deref(), Some("preparation stage: reProbe"));
    assert_eq!(registry.active_run_id(), None);
    // A step of a source names the source too, counted from 1.
    let cell = PreparationStageCell::default();
    cell.enter_for(PreparationStage::RevisionCheck, Some(1));
    assert_eq!(cell.detail(), "preparation stage: revisionCheck, source 2");
    // A later stage of the same source keeps its number.
    cell.enter(PreparationStage::AudioReads);
    assert_eq!(cell.detail(), "preparation stage: audioReads, source 2");
    assert_eq!(cell.current(), PreparationStage::AudioReads);
    cell.enter_for(PreparationStage::Plan, None);
    assert_eq!(cell.detail(), "preparation stage: plan");
    drop(release);
}

/// Run a preparation of the test on a helper with a limit of 1 s, and give its answer and the
/// time it took. A loaded machine starts the helper well within that limit.
fn watch(
    prepare: impl FnOnce(&AtomicBool, &PreparationStageCell) -> Result<(), ExportCommandError>
        + Send
        + 'static,
) -> (Result<(), ExportCommandError>, Duration) {
    let started = Instant::now();
    let answer = prepare_on_helper(
        "gap-read-test",
        &AtomicBool::new(false),
        PreparationLimits {
            timeout: Duration::from_secs(1),
            grace: Duration::from_secs(10),
            poll: Duration::from_millis(5),
            ..PreparationLimits::PRODUCTION
        },
        |_| {},
        prepare,
    );
    (answer, started.elapsed())
}

fn assert_timed_out(answer: Result<(), ExportCommandError>) {
    assert_eq!(
        answer.unwrap_err().code,
        ExportErrorCode::PreparationTimedOut
    );
}

#[test]
fn the_limit_of_preparation_does_not_count_a_read_of_the_gaps() {
    let (answer, took) = watch(|_, stage| {
        for _ in 0..2 {
            let _read = stage.start_gap_read(Duration::from_secs(60));
            std::thread::sleep(Duration::from_millis(700));
        }
        Ok(())
    });
    assert!(answer.is_ok(), "{answer:?}");
    assert!(took >= Duration::from_millis(1400));
}

#[test]
fn the_limit_of_preparation_does_not_count_a_scan_of_an_flv_source() {
    let (answer, took) = watch(|_, stage| {
        for _ in 0..2 {
            let _scan = stage.start_flv_scan(Duration::from_secs(60));
            std::thread::sleep(Duration::from_millis(700));
        }
        Ok(())
    });
    assert!(answer.is_ok(), "{answer:?}");
    assert!(took >= Duration::from_millis(1400));
    // A scan that blocks past its own limit runs into the limit of preparation.
    let (answer, took) = watch(|stop, stage| {
        let _scan = stage.start_flv_scan(Duration::from_millis(500));
        hang(stop)
    });
    assert_timed_out(answer);
    assert!(took >= Duration::from_millis(1500), "{took:?}");
    assert!(took < Duration::from_secs(20), "{took:?}");
}

#[test]
fn a_step_behind_a_read_of_the_gaps_that_ended_early_gets_no_time_of_the_read() {
    let (answer, took) = watch(|stop, stage| {
        drop(stage.start_gap_read(Duration::from_secs(60)));
        hang(stop)
    });
    assert_timed_out(answer);
    assert!(took < Duration::from_secs(20), "{took:?}");
}

#[test]
fn a_read_of_the_gaps_that_blocks_past_its_own_limit_runs_into_the_limit_of_preparation() {
    let (answer, took) = watch(|stop, stage| {
        let _read = stage.start_gap_read(Duration::from_millis(500));
        hang(stop)
    });
    assert_timed_out(answer);
    assert!(took >= Duration::from_millis(1500), "{took:?}");
    assert!(took < Duration::from_secs(20), "{took:?}");
}

#[test]
fn a_cancel_wins_over_the_error_that_the_stop_of_preparation_caused() {
    let registry = Arc::new(ExportRegistry::default());
    let slot = registry.begin("1-0").unwrap();
    let reported = RefCell::new(None);
    let helper_registry = Arc::clone(&registry);
    let answered = Arc::new(AtomicBool::new(false));
    let helper_answered = Arc::clone(&answered);
    let started = Instant::now();

    run_export_job_with(
        slot,
        PreparationLimits {
            timeout: Duration::from_secs(600),
            grace: Duration::from_secs(30),
            poll: Duration::from_millis(5),
            ..PreparationLimits::PRODUCTION
        },
        |_| {},
        move |stop, _| {
            helper_registry.cancel("1-0");
            // Stands for a step that stops on the flag, takes a moment, and reports its own
            // failure.
            while !stop.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(1));
            }
            std::thread::sleep(Duration::from_millis(100));
            helper_answered.store(true, Ordering::SeqCst);
            Err(ExportCommandError::new(
                ExportErrorCode::FfprobeProcessFailed,
            ))
        },
        |_, _| unreachable!(),
        |error| {
            assert_eq!(registry.active_run_id().as_deref(), Some("1-0"));
            *reported.borrow_mut() = Some(error.code);
        },
    );

    assert_eq!(*reported.borrow(), Some(ExportErrorCode::Canceled));
    // The run waited for the answer of the helper, and not for the whole grace.
    assert!(answered.load(Ordering::SeqCst));
    assert!(started.elapsed() < Duration::from_secs(20));
    assert_eq!(registry.active_run_id(), None);
}

#[test]
fn a_canceled_answer_within_the_grace_reports_canceled() {
    let registry = Arc::new(ExportRegistry::default());
    let slot = registry.begin("1-0").unwrap();
    let reported = RefCell::new(None);
    let helper_registry = Arc::clone(&registry);

    run_export_job_with(
        slot,
        PreparationLimits {
            timeout: Duration::from_secs(600),
            grace: Duration::from_secs(30),
            poll: Duration::from_millis(5),
            ..PreparationLimits::PRODUCTION
        },
        |_| {},
        move |stop, _| {
            helper_registry.cancel("1-0");
            while !stop.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(ExportCommandError::new(ExportErrorCode::Canceled))
        },
        |_, _| unreachable!(),
        |error| *reported.borrow_mut() = Some(error.code),
    );

    assert_eq!(*reported.borrow(), Some(ExportErrorCode::Canceled));
    assert_eq!(registry.active_run_id(), None);
}

#[test]
fn a_run_canceled_before_it_starts_reports_canceled_at_once_and_prepares_nothing() {
    let registry = Arc::new(ExportRegistry::default());
    let slot = registry.begin("1-0").unwrap();
    registry.cancel("1-0");
    let reported = RefCell::new(None);
    let prepared = Arc::new(AtomicBool::new(false));
    let helper_prepared = Arc::clone(&prepared);
    let started = Instant::now();

    run_export_job_with(
        slot,
        NO_LIMIT_REACHED,
        |_| {},
        move |_, _| {
            helper_prepared.store(true, Ordering::SeqCst);
            Err(ExportCommandError::new(ExportErrorCode::FfmpegPairMissing))
        },
        |_, _| unreachable!(),
        |error| {
            assert_eq!(registry.active_run_id().as_deref(), Some("1-0"));
            *reported.borrow_mut() = Some(error.code);
        },
    );

    assert_eq!(*reported.borrow(), Some(ExportErrorCode::Canceled));
    // At once: no wait for the poll of ten seconds or for the grace.
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(!prepared.load(Ordering::SeqCst));
    assert_eq!(registry.active_run_id(), None);
}

#[test]
fn a_failure_that_comes_with_a_cancel_of_the_run_is_reported_as_canceled() {
    let registry = Arc::new(ExportRegistry::default());
    let slot = registry.begin("1-0").unwrap();
    let reported = RefCell::new(None);
    let helper_registry = Arc::clone(&registry);

    run_export_job_with(
        slot,
        // The poll is long, so the answer comes before the watchdog reads the cancel flag.
        NO_LIMIT_REACHED,
        |_| {},
        move |_, _| {
            helper_registry.cancel("1-0");
            Err(ExportCommandError::new(
                ExportErrorCode::FfprobeProcessFailed,
            ))
        },
        |_, _| unreachable!(),
        |error| *reported.borrow_mut() = Some(error.code),
    );

    assert_eq!(*reported.borrow(), Some(ExportErrorCode::Canceled));
}

#[test]
fn a_cancel_during_the_grace_of_the_timeout_reports_canceled() {
    let registry = Arc::new(ExportRegistry::default());
    let slot = registry.begin("1-0").unwrap();
    let reported = RefCell::new(None);
    let helper_registry = Arc::clone(&registry);

    run_export_job_with(
        slot,
        PreparationLimits {
            timeout: Duration::from_millis(100),
            grace: Duration::from_secs(30),
            poll: Duration::from_millis(5),
            ..PreparationLimits::PRODUCTION
        },
        |_| {},
        move |stop, _| {
            while !stop.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(1));
            }
            // The user presses Stop while the watchdog waits the grace of the timeout.
            helper_registry.cancel("1-0");
            Err(ExportCommandError::new(ExportErrorCode::Canceled))
        },
        |_, _| unreachable!(),
        |error| *reported.borrow_mut() = Some(error.code),
    );

    assert_eq!(*reported.borrow(), Some(ExportErrorCode::Canceled));
}

#[test]
fn a_prepared_export_that_comes_in_the_cancel_grace_is_dropped_before_the_report() {
    let directory = TestDirectory::new();
    let registry = Arc::new(ExportRegistry::default());
    let slot = registry.begin("1-0").unwrap();
    let reported = RefCell::new(None);
    let destination = directory.path.join("out.m4a");
    let helper_registry = Arc::clone(&registry);
    let (reserved_sender, reserved) = std::sync::mpsc::channel::<PathBuf>();

    run_export_job_with(
        slot,
        PreparationLimits {
            timeout: Duration::from_secs(600),
            grace: Duration::from_secs(30),
            poll: Duration::from_millis(5),
            ..PreparationLimits::PRODUCTION
        },
        |_| {},
        move |stop, _| {
            let (prepared, path) = prepared_audio_run(&destination);
            reserved_sender.send(path).unwrap();
            helper_registry.cancel("1-0");
            // The answer comes only after the watchdog set the stop flag, in the grace.
            while !stop.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(prepared)
        },
        |_, _| unreachable!(),
        |error| {
            let path = reserved.recv().unwrap();
            assert!(!path.exists(), "the reservation goes before the report");
            assert_eq!(registry.active_run_id().as_deref(), Some("1-0"));
            *reported.borrow_mut() = Some(error.code);
        },
    );

    assert_eq!(*reported.borrow(), Some(ExportErrorCode::Canceled));
}
