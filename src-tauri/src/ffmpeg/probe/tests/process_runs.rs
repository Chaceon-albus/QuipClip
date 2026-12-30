//! The process of a probe: its deadline, its cancel, its pipes, and several runs at a time.

use super::*;

// -- the bounded runner -------------------------------------------------------------------

#[test]
fn a_run_that_hit_the_deadline_reports_a_timeout_and_keeps_what_was_written() {
    let run = ProbeRun {
        end: ProbeEnd::TimedOut,
        stdout: b"{".to_vec(),
        stderr: b"the share stopped answering".to_vec(),
    };

    let error = finish_probe_run(run, Duration::from_secs(30)).unwrap_err();

    // The truncated stdout is not parsed at all. A killed probe answered nothing, and
    // reporting a parse failure would name the wrong cause.
    match error {
        ProbeError::TimedOut { timeout, stderr } => {
            assert_eq!(timeout, Duration::from_secs(30));
            assert_eq!(stderr, b"the share stopped answering");
        }
        other => panic!("expected a timeout, got {other:?}"),
    }
}

#[test]
fn a_run_that_exited_unsuccessfully_still_reports_the_process_failure() {
    let run = ProbeRun {
        end: ProbeEnd::Exited(ProbeExit {
            code: Some(1),
            success: false,
        }),
        stdout: Vec::new(),
        stderr: b"invalid data".to_vec(),
    };

    let error = finish_probe_run(run, PROBE_TIMEOUT).unwrap_err();

    assert!(matches!(
        error,
        ProbeError::ProcessFailed { code: Some(1), .. }
    ));
}

#[test]
fn a_successful_run_parses_its_captured_stdout() {
    let run = ProbeRun {
        end: ProbeEnd::Exited(ProbeExit {
            code: Some(0),
            success: true,
        }),
        stdout: serde_json::to_vec(&base_probe()).unwrap(),
        stderr: Vec::new(),
    };

    let probe = finish_probe_run(run, PROBE_TIMEOUT).unwrap();

    assert_eq!(probe.video_stream_index, 2);
}

#[test]
fn a_run_that_exits_on_its_own_captures_both_streams() {
    // The test binary itself, run with an argument its harness rejects: a deterministic,
    // immediate, non-zero exit on every platform this crate targets, with no shell and no
    // dependency on ffprobe being installed. `capabilities::smoke` uses the same fixture.
    let program = std::env::current_exe().expect("the test binary has a path");

    let run = run_probe_process(
        &program,
        &[OsStr::new("--this-flag-does-not-exist")],
        Duration::from_secs(5),
        Duration::from_millis(10),
        None,
    )
    .expect("the test binary should spawn and exit quickly");

    let ProbeEnd::Exited(exit) = run.end else {
        panic!("the process exited on its own, got {:?}", run.end);
    };
    assert!(!exit.success);
}

#[cfg(unix)]
#[test]
fn a_drain_thread_that_does_not_start_kills_and_reaps_the_probe() {
    use crate::ffmpeg::capabilities::smoke::{pid_child, refused};

    // The second name refuses the stderr drain after the stdout drain started.
    for name in ["probe-stdout", "probe-stderr"] {
        let directory = crate::flv::test_support::TestDirectory::new();
        let pid_path = pid_child::pid_file(&directory.path, "shell");
        let _refusals = {
            let pid_path = pid_path.clone();
            refused::refuse(name, move || {
                let _ = pid_child::await_pid(&pid_path);
            })
        };
        let arguments = pid_child::arguments(&pid_path);
        let arguments: Vec<&OsStr> = arguments.iter().map(OsStr::new).collect();

        let error = run_probe_process(
            Path::new(pid_child::SHELL),
            &arguments,
            Duration::from_secs(30),
            Duration::from_millis(10),
            None,
        )
        .expect_err("a drain thread that does not start fails the run");

        assert!(error.to_string().contains(name), "{error}");
        let pid = pid_child::wait_for_pid(&pid_path);
        assert!(
            !pid_child::is_known(pid),
            "the refused {name} left process {pid} behind"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_stalled_probe_is_killed_at_the_deadline_instead_of_waited_on() {
    // One process, no shell. A shell that forked would die on `Child::kill` while `sleep`
    // kept the inherited pipe write handles open, and the run would then wait for its two
    // threads for `READERS_WAIT` more, which the elapsed assertion below catches.
    let started = Instant::now();

    let run = run_probe_process(
        Path::new("/bin/sleep"),
        &[OsStr::new("10")],
        Duration::from_millis(200),
        Duration::from_millis(10),
        None,
    )
    .expect("the process should spawn and then be killed");

    let elapsed = started.elapsed();
    assert!(
        matches!(run.end, ProbeEnd::TimedOut),
        "a killed process reports no exit"
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "expected the deadline to fire well before the ten-second sleep, took {elapsed:?}"
    );
}

#[cfg(windows)]
#[test]
fn a_stalled_probe_is_killed_at_the_deadline_instead_of_waited_on() {
    // `cmd.exe` stands in for a launcher, as the `ffprobe` of a scoop installation is one. It
    // starts `ping`, which runs for about nineteen seconds and needs no tool outside a default
    // install, and it waits for it. The kill must end both (ADR 093): a `ping` that is left
    // keeps the inherited pipe write handles open, and the drain joins then block for that full
    // runtime.
    let started = Instant::now();

    let run = run_probe_process(
        Path::new("cmd.exe"),
        &["/d", "/c", "ping -n 20 127.0.0.1"].map(OsStr::new),
        Duration::from_millis(200),
        Duration::from_millis(10),
        None,
    )
    .expect("the process should spawn and then be killed");

    let elapsed = started.elapsed();
    assert!(
        matches!(run.end, ProbeEnd::TimedOut),
        "a killed process reports no exit"
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "expected the deadline to fire well before ping finishes, took {elapsed:?}"
    );
}

#[cfg(unix)]
#[test]
fn a_program_that_holds_the_pipes_of_a_probe_does_not_hold_the_run() {
    // The shell ends at once, and `sleep` keeps the pipes that it inherited.
    let arguments = ["-c", "sleep 30 & echo answer"].map(OsStr::new);
    let started = Instant::now();
    let run = run_probe_process(
        Path::new("/bin/sh"),
        &arguments,
        Duration::from_millis(300),
        Duration::from_millis(10),
        None,
    )
    .unwrap();
    assert!(matches!(run.end, ProbeEnd::TimedOut), "{:?}", run.end);
    let (end, canceled) = run_and_cancel(Path::new("/bin/sh"), &arguments);
    assert!(matches!(end, ProbeEnd::Canceled), "{end:?}");
    assert!(canceled < Duration::from_secs(10), "{canceled:?}");
    assert!(started.elapsed() < Duration::from_secs(20));
}

/// Run `program` under a 30-second deadline, and set its cancel flag from another thread
/// after 150 ms. Returns how the run ended and how long it took.
fn run_and_cancel(program: &Path, args: &[&OsStr]) -> (ProbeEnd, Duration) {
    let cancel = AtomicBool::new(false);
    let started = Instant::now();
    let run = thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(Duration::from_millis(150));
            cancel.store(true, Ordering::SeqCst);
        });
        run_probe_process(
            program,
            args,
            PROBE_TIMEOUT,
            Duration::from_millis(10),
            Some(&cancel),
        )
        .expect("the process should spawn and then be killed")
    });
    (run.end, started.elapsed())
}

#[cfg(unix)]
#[test]
fn a_canceled_probe_is_killed_at_once_instead_of_waiting_for_the_deadline() {
    // The probe of an export output runs under the export's cancel flag. A share that stopped
    // answering holds ffprobe for the whole deadline, and an application quit waits only five
    // seconds (ADR 017), so the flag has to end the child, not only the wait for it. One
    // process, no shell, for the reason the deadline test above gives.
    let (end, elapsed) = run_and_cancel(Path::new("/bin/sleep"), &[OsStr::new("10")]);

    assert!(matches!(end, ProbeEnd::Canceled), "{end:?}");
    assert!(
        elapsed < Duration::from_secs(2),
        "expected the cancel to end the ten-second sleep at once, took {elapsed:?}"
    );
}

#[cfg(windows)]
#[test]
fn a_canceled_probe_is_killed_at_once_instead_of_waiting_for_the_deadline() {
    // The Windows twin of the test above, with the process of the Windows deadline test.
    let (end, elapsed) = run_and_cancel(
        Path::new("cmd.exe"),
        &["/d", "/c", "ping -n 20 127.0.0.1"].map(OsStr::new),
    );

    assert!(matches!(end, ProbeEnd::Canceled), "{end:?}");
    assert!(
        elapsed < Duration::from_secs(2),
        "expected the cancel to end ping at once, took {elapsed:?}"
    );
}

#[cfg(unix)]
#[test]
fn a_media_probe_stops_on_the_cancel_flag_and_reports_the_cancel() {
    // The re-probe of an export runs under the flag of the run. The program here ignores
    // the arguments of ffprobe and waits, as an ffprobe that a share holds does: `exec`
    // keeps it one process, so the kill reaches it. A Windows twin is not written, because
    // no Windows program that is always present ignores these arguments. The
    // `run_probe_process` twins cover the kill there.
    use std::os::unix::fs::PermissionsExt;

    let directory = std::env::temp_dir().join(format!(
        "quipclip-probe-cancel-{}-{}",
        std::process::id(),
        crate::commands::next_run_id()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let program = directory.join("stalled-ffprobe");
    std::fs::write(&program, "#!/bin/sh\nexec /bin/sleep 10\n").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let cancel = AtomicBool::new(false);
    let started = Instant::now();

    let result = thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(Duration::from_millis(150));
            cancel.store(true, Ordering::SeqCst);
        });
        probe_media_until_canceled(&program, Path::new("/media/source.mp4"), &cancel)
    });
    let elapsed = started.elapsed();
    let _ = std::fs::remove_dir_all(&directory);

    assert!(matches!(result, Err(ProbeError::Canceled)), "{result:?}");
    assert!(
        elapsed < Duration::from_secs(2),
        "expected the cancel to end the stalled probe at once, took {elapsed:?}"
    );
}

#[test]
fn a_canceled_run_reports_the_cancel_and_parses_nothing() {
    // What the child wrote before it was killed is not an answer, as for a timeout.
    let run = ProbeRun {
        end: ProbeEnd::Canceled,
        stdout: br#"{"streams":[{"codec_type":"audio"}]}"#.to_vec(),
        stderr: Vec::new(),
    };
    assert!(matches!(
        finish_probe_run_with(run, PROBE_TIMEOUT, parse_output_audio_json),
        Err(ProbeError::Canceled)
    ));
}

#[test]
fn an_unset_cancel_flag_lets_the_probe_run_to_its_own_exit() {
    let program = std::env::current_exe().expect("the test binary has a path");
    let cancel = AtomicBool::new(false);

    let run = run_probe_process(
        &program,
        &[OsStr::new("--this-flag-does-not-exist")],
        Duration::from_secs(5),
        Duration::from_millis(10),
        Some(&cancel),
    )
    .expect("the test binary should spawn and exit quickly");

    assert!(matches!(run.end, ProbeEnd::Exited(_)), "{:?}", run.end);
}

#[test]
fn runs_in_order_answer_in_the_order_of_the_jobs_and_run_as_many_as_the_workers() {
    use std::sync::atomic::AtomicUsize;
    use std::sync::Barrier;
    let jobs: Vec<usize> = (0..64).collect();
    let working = AtomicUsize::new(0);
    let most = AtomicUsize::new(0);
    // The first eight jobs wait for each other, so they can only finish when eight run at
    // the same time. The bound below then shows that no more than eight ever do.
    let first_eight = Barrier::new(8);
    let answers = run_in_order(&jobs, 8, &AtomicBool::new(false), |job, _| {
        let now = working.fetch_add(1, Ordering::SeqCst) + 1;
        most.fetch_max(now, Ordering::SeqCst);
        if *job < 8 {
            first_eight.wait();
        }
        working.fetch_sub(1, Ordering::SeqCst);
        Ok::<usize, ()>(job * 10)
    });
    let answers: Vec<usize> = answers.into_iter().map(|a| a.unwrap().unwrap()).collect();
    assert_eq!(answers, (0..64).map(|job| job * 10).collect::<Vec<_>>());
    assert_eq!(most.load(Ordering::SeqCst), 8);
}

#[test]
fn runs_in_order_start_nothing_new_after_a_failure_or_a_cancel() {
    use std::sync::atomic::AtomicUsize;
    let jobs: Vec<usize> = (0..200).collect();
    let started = AtomicUsize::new(0);
    let answers = run_in_order(&jobs, 1, &AtomicBool::new(false), |job, _| {
        started.fetch_add(1, Ordering::SeqCst);
        if *job == 3 {
            Err("failed")
        } else {
            Ok(*job)
        }
    });
    assert_eq!(started.load(Ordering::SeqCst), 4);
    assert_eq!(answers[3], Some(Err("failed")));
    assert!(answers[4..].iter().all(Option::is_none));

    let canceled = AtomicBool::new(true);
    let answers = run_in_order(&jobs, 8, &canceled, |job, _| Ok::<usize, ()>(*job));
    assert!(answers.iter().all(Option::is_none));

    let none: Vec<usize> = Vec::new();
    assert!(
        run_in_order(&none, 8, &AtomicBool::new(false), |job, _| Ok::<usize, ()>(
            *job
        ))
        .is_empty()
    );
}

#[test]
fn a_run_that_works_sees_that_another_one_failed_or_panicked() {
    use std::sync::Barrier;
    for panics in [false, true] {
        let both_work = Barrier::new(2);
        let seen = AtomicBool::new(false);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_in_order(&[0, 1], 2, &AtomicBool::new(false), |job, failed| {
                both_work.wait();
                if *job == 1 {
                    assert!(!panics, "the panic of the test of the runs");
                    return Err("failed");
                }
                let deadline = Instant::now() + Duration::from_secs(20);
                while !failed.load(Ordering::SeqCst) && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(1));
                }
                seen.store(failed.load(Ordering::SeqCst), Ordering::SeqCst);
                Ok(())
            })
        }));
        assert_eq!(outcome.is_err(), panics);
        assert!(seen.load(Ordering::SeqCst), "{panics}");
    }
}

#[test]
fn a_run_that_panics_stops_the_others_and_reaches_the_caller() {
    use std::sync::atomic::AtomicUsize;
    let jobs: Vec<usize> = (0..200).collect();
    let started = AtomicUsize::new(0);
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run_in_order(&jobs, 1, &AtomicBool::new(false), |job, _| {
            started.fetch_add(1, Ordering::SeqCst);
            assert!(*job != 2, "the operating system refused a thread");
            Ok::<usize, ()>(*job)
        })
    }));
    assert!(outcome.is_err());
    assert_eq!(started.load(Ordering::SeqCst), 3);
}
