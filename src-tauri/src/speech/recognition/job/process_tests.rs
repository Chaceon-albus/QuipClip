//! The tests of [`super::run`] with real processes: `/bin/sh` scripts that stand in for FFmpeg and
//! for a worker. Each test runs in a folder of its own, which holds the WAV headers and the
//! samples that the scripts write.

use super::process::{reap_each, start_named_thread, Hooks, Unreaped, REAP_THREAD};
use super::pump::tests::header;
use super::tests::starts_of;
use super::{
    run, EndCode, EndMessage, Preparing, Progress, RecognitionSink, RunCode, RunOutcome,
    RunRequest, EXIT_WAIT, FFMPEG_ERR_THREAD, LINES_THREAD, PROGRESS_INTERVAL, PUMP_THREAD,
    READER_WAIT, WORKER_ERR_THREAD,
};
use crate::ffmpeg::export::ExportErrorCode;
use crate::ffmpeg::waveform::registry::{JobHandle, WaveformJobs};
use crate::procutil::{self, command_without_console, Child};
use crate::speech::recognition::registry::RecognitionJobs;
use crate::speech::recognition::starts::PieceStarts;
use std::io;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// The value of each mono sample of the test audio.
const LEVEL: f32 = 0.25;

/// A folder of a test, with these files:
///
/// - `mono.wav` and `stereo.wav`: the headers of FFmpeg for 16000 Hz;
/// - `rate.wav`: a mono header for 48000 Hz;
/// - `tone.raw`: 2 s of mono samples of [`LEVEL`], and `tone2.raw` the same 2 s in stereo, with
///   the channels 0.5 and 0.0;
/// - `short.raw`: 1 s of mono samples.
struct Fake {
    directory: PathBuf,
}

impl Fake {
    fn new(name: &str) -> Self {
        let directory = std::env::temp_dir().join(format!(
            "quipclip-recognition-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let write =
            |file: &str, bytes: Vec<u8>| std::fs::write(directory.join(file), bytes).unwrap();
        write("mono.wav", header(1, 16_000));
        write("stereo.wav", header(2, 16_000));
        write("rate.wav", header(1, 48_000));
        write("tone.raw", samples(&[LEVEL], 32_000));
        write("tone2.raw", samples(&[0.5, 0.0], 32_000));
        write("short.raw", samples(&[LEVEL], 16_000));
        Self { directory }
    }

    fn path(&self, file: &str) -> PathBuf {
        self.directory.join(file)
    }

    /// `/bin/sh -c script` in the folder.
    fn shell(&self, script: &str) -> Command {
        let mut command = command_without_console("/bin/sh");
        command.arg("-c").arg(script).current_dir(&self.directory);
        command
    }

    /// Run `ffmpeg` and `worker` as the processes of a mono recognition of 2 s.
    fn run(&self, handle: &JobHandle, ffmpeg: &str, worker: &str) -> RunOutcome {
        self.run_with(handle, ffmpeg, worker, &Hooks::system(), &Quiet)
    }

    fn run_with(
        &self,
        handle: &JobHandle,
        ffmpeg: &str,
        worker: &str,
        hooks: &Arc<Hooks>,
        sink: &dyn RecognitionSink,
    ) -> RunOutcome {
        self.run_request(
            handle,
            self.shell(ffmpeg),
            self.shell(worker),
            Some(1),
            &starts_of(2),
            hooks,
            &Unreaped::default(),
            sink,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn run_request(
        &self,
        handle: &JobHandle,
        ffmpeg: Command,
        worker: Command,
        channels: Option<u16>,
        starts: &PieceStarts,
        hooks: &Arc<Hooks>,
        unreaped: &Unreaped,
        sink: &dyn RecognitionSink,
    ) -> RunOutcome {
        run(
            handle,
            RunRequest {
                ffmpeg,
                worker,
                channels,
                starts,
            },
            hooks,
            unreaped,
            sink,
        )
    }

    /// The id of the process that wrote `file`, which holds `$$`.
    fn pid(&self, file: &str) -> String {
        std::fs::read_to_string(self.path(file))
            .unwrap()
            .trim()
            .to_owned()
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

/// `frames` frames of the samples of `frame`, as `pcm_f32le`.
fn samples(frame: &[f32], frames: usize) -> Vec<u8> {
    let one: Vec<u8> = frame.iter().flat_map(|value| value.to_le_bytes()).collect();
    one.repeat(frames)
}

/// A sink that drops what it gets.
struct Quiet;

impl RecognitionSink for Quiet {
    fn preparing(&self, _: &Preparing) -> bool {
        true
    }

    fn progress(&self, _: &Progress) -> bool {
        true
    }

    fn end(&self, _: &EndMessage) {}
}

/// A sink that keeps each progress message, with its time.
#[derive(Default)]
struct Recorder {
    progress: Mutex<Vec<(Instant, Progress)>>,
}

impl RecognitionSink for Recorder {
    fn preparing(&self, _: &Preparing) -> bool {
        true
    }

    fn progress(&self, progress: &Progress) -> bool {
        self.progress
            .lock()
            .unwrap()
            .push((Instant::now(), *progress));
        true
    }

    fn end(&self, _: &EndMessage) {}
}

/// A job of its own registry.
fn job() -> Arc<JobHandle> {
    WaveformJobs::default().begin(1).unwrap()
}

/// Wait up to 10 s for `condition`.
fn wait_until(condition: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if condition() {
            return true;
        }
        thread::sleep(Duration::from_millis(20));
    }
    false
}

/// True while the process `pid` exists, a zombie included.
fn exists(pid: &str) -> bool {
    command_without_console("kill")
        .args(["-0", pid])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// The hooks of the system, with a kill that each process survives, and with the threads of
/// `refused` refused.
fn hooks(survive: bool, refused: &'static str) -> Arc<Hooks> {
    Arc::new(Hooks {
        kill: if survive {
            Box::new(|_| Ok(()))
        } else {
            Box::new(Child::kill)
        },
        start_thread: Box::new(move |name, body| {
            if name == refused {
                Err(io::Error::other("refused by the test"))
            } else {
                start_named_thread(name, body)
            }
        }),
        spawn: Box::new(procutil::spawn),
    })
}

fn failed(outcome: &RunOutcome) -> (EndCode, &str) {
    match outcome {
        RunOutcome::Failed(code, Some(detail)) => (*code, detail.as_str()),
        other => panic!("{other:?}"),
    }
}

const FFMPEG: &str = "echo $$ > ffmpeg.pid; cat mono.wav tone.raw";
const WORKER: &str = concat!(
    "echo $$ > worker.pid; cat > got.raw; ",
    r#"echo '{"kind":"segment","start":0.5,"end":1.25,"text":" hello "}'; "#,
    r#"echo '{"kind":"progress","seconds":2}'; "#,
    r#"echo '{"kind":"finished"}'"#
);
/// A worker that writes its id and a failed line.
const FAILS: &str =
    r#"echo $$ > worker.pid; echo '{"kind":"failed","code":"recognitionFailed","detail":"x"}'"#;
/// The redirections that close the three pipes of a process.
const CLOSED: &str = "< /dev/null > /dev/null 2>&1";
const AUDIO: EndCode = EndCode::Run(RunCode::AudioFailed);
const WORKER_FAILED: EndCode = EndCode::Run(RunCode::WorkerFailed);

#[test]
fn a_recognition_that_works_gives_its_cues_its_starts_and_its_length() {
    let fake = Fake::new("works");
    let handle = job();
    let outcome = fake.run(&handle, FFMPEG, WORKER);
    let RunOutcome::Finished(recognized) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(recognized.cues.len(), 1);
    assert_eq!(
        (recognized.cues[0].start_ms, recognized.cues[0].end_ms),
        (500, 1250)
    );
    assert_eq!(recognized.cues[0].text, "hello");
    assert_eq!(recognized.starts, [0.0]);
    assert!((recognized.length_seconds - 2.0).abs() < 1e-9);
    // The worker got each mono sample.
    assert_eq!(
        std::fs::read(fake.path("got.raw")).unwrap(),
        samples(&[LEVEL], 32_000)
    );
    assert_eq!(handle.adopted(), 0);
    assert!(!exists(&fake.pid("ffmpeg.pid")));
    assert!(!exists(&fake.pid("worker.pid")));
}

#[test]
fn the_worker_gets_the_mean_of_the_channels_of_the_export() {
    let fake = Fake::new("stereo");
    let handle = job();
    let outcome = fake.run_request(
        &handle,
        fake.shell("cat stereo.wav tone2.raw"),
        fake.shell(WORKER),
        Some(2),
        &starts_of(2),
        &Hooks::system(),
        &Unreaped::default(),
        &Quiet,
    );
    assert!(matches!(outcome, RunOutcome::Finished(_)), "{outcome:?}");
    assert_eq!(
        std::fs::read(fake.path("got.raw")).unwrap(),
        samples(&[LEVEL], 32_000)
    );
}

#[test]
fn the_starts_of_each_piece_come_in_the_order_of_the_pieces() {
    use crate::speech::recognition::starts::{ExportTiming, PieceTiming};
    use crate::time::Rational;
    let piece = |audio_ticks: i64, frames: u64| PieceTiming {
        audio_ticks,
        tick_rate: 16_000,
        frames,
    };
    let starts = PieceStarts::compute(&ExportTiming {
        pieces: vec![piece(16_000, 25), piece(8_000, 13), piece(8_000, 12)],
        frame_rate: Rational::new(25, 1).unwrap(),
        output_sample_rate: 16_000,
    })
    .unwrap();
    let fake = Fake::new("order");
    let handle = job();
    let outcome = fake.run_request(
        &handle,
        fake.shell(FFMPEG),
        fake.shell(WORKER),
        Some(1),
        &starts,
        &Hooks::system(),
        &Unreaped::default(),
        &Quiet,
    );
    let RunOutcome::Finished(recognized) = outcome else {
        panic!("{outcome:?}");
    };
    let expected: Vec<f64> = starts.starts().iter().map(|start| start.to_f64()).collect();
    assert_eq!(recognized.starts, expected);
    assert_eq!(recognized.starts.len(), 3);
    assert!(recognized.starts.windows(2).all(|pair| pair[0] < pair[1]));
}

#[test]
fn ffmpeg_that_fails_after_some_audio_fails_the_audio_with_its_error_output() {
    let fake = Fake::new("ffmpeg-fails");
    let outcome = fake.run(
        &job(),
        "cat mono.wav; head -c 64000 tone.raw; echo 'Conversion failed!' >&2; exit 1",
        WORKER,
    );
    let (code, detail) = failed(&outcome);
    assert_eq!(code, AUDIO);
    assert!(detail.starts_with("ffmpeg "), "{detail}");
    assert!(detail.contains(" with exit status: 1\n"), "{detail}");
    assert!(detail.ends_with("Conversion failed!"), "{detail}");
}

#[test]
fn audio_that_is_too_short_fails_condition_3() {
    let fake = Fake::new("short");
    let outcome = fake.run(&job(), "cat mono.wav short.raw", WORKER);
    let (code, detail) = failed(&outcome);
    assert_eq!(code, AUDIO);
    assert_eq!(
        detail,
        "the audio lasts 1.000000 s, less than the minimum of 1.900000 s"
    );
}

#[test]
fn a_wav_of_another_format_fails_the_audio() {
    let fake = Fake::new("format");
    let outcome = fake.run(&job(), "cat rate.wav tone.raw", WORKER);
    assert_eq!(
        failed(&outcome),
        (AUDIO, "the audio has 48000 Hz, not 16000 Hz")
    );
    let outcome = fake.run(&job(), "cat stereo.wav tone2.raw", WORKER);
    assert_eq!(
        failed(&outcome),
        (AUDIO, "the audio has 2 channels, not the 1 of the export")
    );
    // A stream that ends inside a frame.
    let outcome = fake.run_request(
        &job(),
        fake.shell("cat stereo.wav tone.raw; printf 'abcd'"),
        fake.shell(WORKER),
        Some(2),
        &starts_of(1),
        &Hooks::system(),
        &Unreaped::default(),
        &Quiet,
    );
    assert_eq!(failed(&outcome).0, AUDIO);
}

#[test]
fn a_worker_that_exits_with_0_and_no_finished_line_fails() {
    let fake = Fake::new("no-finished");
    let outcome = fake.run(&job(), FFMPEG, "cat > /dev/null; exit 0");
    assert_eq!(
        failed(&outcome),
        (
            WORKER_FAILED,
            "the worker exited with 0 and wrote no finished line"
        )
    );
}

#[test]
fn a_line_longer_than_1_mib_fails_the_worker() {
    let fake = Fake::new("long-line");
    let outcome = fake.run(&job(), FFMPEG, "head -c 2000000 /dev/zero | tr '\\0' a");
    assert_eq!(
        failed(&outcome),
        (
            WORKER_FAILED,
            "the worker wrote a line longer than 1048576 bytes"
        )
    );
}

#[test]
fn a_line_that_is_not_json_fails_the_worker() {
    let fake = Fake::new("not-json");
    let outcome = fake.run(&job(), FFMPEG, "echo bad >&2; cat > /dev/null; echo hello");
    let (code, detail) = failed(&outcome);
    assert_eq!(code, WORKER_FAILED);
    assert!(
        detail.starts_with("a line of the worker is not a line of the protocol"),
        "{detail}"
    );
    assert!(detail.ends_with("bad"), "{detail}");
}

#[test]
fn each_failed_line_gives_its_code_and_the_error_output_of_the_worker() {
    let fake = Fake::new("failed-line");
    for (code, expected) in [
        ("modelLoadFailed", RunCode::ModelLoadFailed),
        ("speechUnavailable", RunCode::EngineUnavailable),
        ("unsupportedLocale", RunCode::EngineUnavailable),
        ("recognitionFailed", RunCode::WorkerFailed),
        ("vadFailed", RunCode::WorkerFailed),
    ] {
        let worker = format!(
            r#"echo 'loading' >&2; echo '{{"kind":"failed","code":"{code}","detail":"no file"}}'; exit 1"#
        );
        let outcome = fake.run(&job(), FFMPEG, &worker);
        assert_eq!(
            failed(&outcome),
            (
                EndCode::Run(expected),
                format!("the worker failed with {code}: no file\nloading").as_str()
            )
        );
    }
}

#[test]
fn a_cancel_after_a_failure_and_before_the_end_wins() {
    let fake = Fake::new("cancel-after-failure");
    let handle = job();
    // The kill of the failure sets the cancel flag, as a cancel that comes in the wait for the
    // threads after the failure does. FFmpeg runs until that kill, because a process whose exit the
    // supervisor confirmed gets no kill.
    let flag = handle.cancel_flag();
    let hooks = Arc::new(Hooks {
        kill: Box::new(move |child| {
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
            child.kill()
        }),
        start_thread: Box::new(start_named_thread),
        spawn: Box::new(procutil::spawn),
    });
    let worker = r#"echo '{"kind":"failed","code":"recognitionFailed","detail":"x"}'; exit 1"#;
    let outcome = fake.run_with(
        &handle,
        "cat mono.wav; exec sleep 30",
        worker,
        &hooks,
        &Quiet,
    );
    assert_eq!(outcome, RunOutcome::Canceled);
    assert_eq!(handle.adopted(), 0);
}

/// The hooks of the system, with a kill that sets the cancel flag of `handle` first, as a cancel
/// that comes in the cleanup after a failure. A process whose exit the supervisor confirmed gets no
/// kill, so a test must keep one process running until the cleanup.
fn cancel_on_kill(handle: &JobHandle) -> Arc<Hooks> {
    let flag = handle.cancel_flag();
    Arc::new(Hooks {
        kill: Box::new(move |child| {
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
            child.kill()
        }),
        start_thread: Box::new(start_named_thread),
        spawn: Box::new(procutil::spawn),
    })
}

#[test]
fn a_cancel_in_the_cleanup_of_a_failure_ends_the_wait_for_the_error_output_at_once() {
    // A child of the worker keeps the stderr of the worker open, so the reader of the stderr
    // stays in a read. The cancel comes with the kill of the cleanup: the end is canceled, and
    // the cleanup does not wait `READER_WAIT` for the error output.
    let fake = Fake::new("cancel-in-cleanup");
    let handle = job();
    let started = Instant::now();
    let outcome = fake.run_with(
        &handle,
        "cat mono.wav; exec sleep 30",
        concat!(
            "(exec sleep 6 >/dev/null) & ",
            r#"echo '{"kind":"failed","code":"recognitionFailed","detail":"x"}'; exit 1"#
        ),
        &cancel_on_kill(&handle),
        &Quiet,
    );
    let elapsed = started.elapsed();
    assert_eq!(outcome, RunOutcome::Canceled);
    assert!(elapsed < Duration::from_secs(1), "{elapsed:?}");
}

#[test]
fn a_cancel_while_the_worker_starts_starts_no_ffmpeg() {
    let fake = Fake::new("cancel-in-spawn");
    let handle = job();
    let flag = handle.cancel_flag();
    let spawns = Arc::new(Mutex::new(0));
    let count = Arc::clone(&spawns);
    let hooks = Arc::new(Hooks {
        kill: Box::new(Child::kill),
        start_thread: Box::new(start_named_thread),
        spawn: Box::new(move |command| {
            *count.lock().unwrap() += 1;
            let child = procutil::spawn(command);
            // The cancel comes during the start of the worker.
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
            child
        }),
    });
    let outcome = fake.run_with(
        &handle,
        "touch ffmpeg.started; cat mono.wav tone.raw",
        "echo $$ > worker.pid; exec sleep 30",
        &hooks,
        &Quiet,
    );
    assert_eq!(outcome, RunOutcome::Canceled);
    assert_eq!(*spawns.lock().unwrap(), 1);
    assert_eq!(handle.adopted(), 0);
    thread::sleep(Duration::from_millis(200));
    assert!(!fake.path("ffmpeg.started").exists());
}

#[test]
fn the_run_holds_no_lock_of_the_job_while_it_starts_a_process() {
    // The start of FFmpeg sends the cancel, which locks the list of the processes of the job and
    // each process. A lock that the run held there would stop the cancel, and the run with it.
    let handle = job();
    let (done, ended) = std::sync::mpsc::channel();
    let runner = {
        let handle = Arc::clone(&handle);
        thread::spawn(move || {
            let fake = Fake::new("no-lock-in-spawn");
            let spawns = Arc::new(Mutex::new(0));
            let signaled = Arc::clone(&handle);
            let hooks = Arc::new(Hooks {
                kill: Box::new(Child::kill),
                start_thread: Box::new(start_named_thread),
                spawn: Box::new(move |command| {
                    let mut count = spawns.lock().unwrap();
                    *count += 1;
                    if *count == 2 {
                        signaled.signal();
                    }
                    procutil::spawn(command)
                }),
            });
            let outcome = fake.run_with(
                &handle,
                "cat mono.wav; exec sleep 30",
                "exec sleep 30",
                &hooks,
                &Quiet,
            );
            let _ = done.send(outcome);
        })
    };
    let outcome = ended.recv_timeout(Duration::from_secs(10));
    assert_eq!(outcome, Ok(RunOutcome::Canceled));
    runner.join().unwrap();
    assert_eq!(handle.adopted(), 0);
}

#[test]
fn a_worker_that_does_not_start_starts_no_ffmpeg() {
    let fake = Fake::new("no-worker");
    let outcome = fake.run_request(
        &job(),
        fake.shell("touch ffmpeg.started; cat mono.wav tone.raw"),
        command_without_console(fake.path("no-such-worker")),
        Some(1),
        &starts_of(2),
        &Hooks::system(),
        &Unreaped::default(),
        &Quiet,
    );
    let (code, detail) = failed(&outcome);
    assert_eq!(code, EndCode::Run(RunCode::WorkerStartFailed));
    assert!(detail.starts_with("the worker did not start: "), "{detail}");
    assert!(!fake.path("ffmpeg.started").exists());
}

#[test]
fn ffmpeg_that_does_not_start_ends_the_worker() {
    let fake = Fake::new("no-ffmpeg");
    let handle = job();
    let outcome = fake.run_request(
        &handle,
        command_without_console(fake.path("no-such-ffmpeg")),
        fake.shell("echo $$ > worker.pid; exec sleep 30"),
        Some(1),
        &starts_of(2),
        &Hooks::system(),
        &Unreaped::default(),
        &Quiet,
    );
    assert_eq!(
        failed(&outcome).0,
        EndCode::Preparation(ExportErrorCode::FfmpegSpawnFailed)
    );
    assert_eq!(handle.adopted(), 0);
    // The kill can come before the worker wrote its id.
    thread::sleep(Duration::from_millis(100));
    if fake.path("worker.pid").exists() {
        let pid = fake.pid("worker.pid");
        assert!(wait_until(|| !exists(&pid)), "the worker {pid} still runs");
    }
}

#[test]
fn a_hanging_worker_ends_only_by_a_cancel_and_the_cancel_ends_both_processes() {
    // The worker reads nothing and writes nothing, so the pump blocks in its write.
    let fake = Fake::new("hang");
    let handle = job();
    let canceler = {
        let handle = Arc::clone(&handle);
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(500));
            handle.signal();
            Instant::now()
        })
    };
    let outcome = fake.run(
        &handle,
        "echo $$ > ffmpeg.pid; cat mono.wav; exec cat /dev/zero",
        "echo $$ > worker.pid; exec sleep 30",
    );
    let ended = Instant::now();
    let canceled = canceler.join().unwrap();
    assert_eq!(outcome, RunOutcome::Canceled);
    assert!(ended - canceled < READER_WAIT + Duration::from_secs(1));
    assert_eq!(handle.adopted(), 0);
    for file in ["ffmpeg.pid", "worker.pid"] {
        let pid = fake.pid(file);
        assert!(wait_until(|| !exists(&pid)), "{file} {pid} still runs");
    }
}

#[test]
fn a_cancel_ends_the_run_at_once_when_both_processes_wait_with_no_output() {
    // Neither process ends when the other ends, so a supervisor that waited for a process under
    // its lock would hold the kill of the cancel until the process ends by itself.
    let fake = Fake::new("both-wait");
    let handle = job();
    let canceler = {
        let handle = Arc::clone(&handle);
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(500));
            let canceled = Instant::now();
            handle.signal();
            (canceled, canceled.elapsed())
        })
    };
    let outcome = fake.run(
        &handle,
        "echo $$ > ffmpeg.pid; cat mono.wav; exec sleep 30",
        "echo $$ > worker.pid; exec sleep 30",
    );
    let ended = Instant::now();
    let (canceled, signal_took) = canceler.join().unwrap();
    assert_eq!(outcome, RunOutcome::Canceled);
    assert!(signal_took < Duration::from_secs(1), "{signal_took:?}");
    assert!(ended - canceled < READER_WAIT + Duration::from_secs(1));
    assert_eq!(handle.adopted(), 0);
    for file in ["ffmpeg.pid", "worker.pid"] {
        let pid = fake.pid(file);
        assert!(wait_until(|| !exists(&pid)), "{file} {pid} still runs");
    }
}

#[test]
fn a_failure_reports_the_error_output_in_time_when_a_child_of_the_worker_holds_it() {
    // A child of the worker keeps the stderr of the worker open after the worker failed, so the
    // reader of the stderr stays in a read. The failure takes what that reader kept, and does not
    // wait for the end of the read.
    let fake = Fake::new("stderr-open");
    let started = Instant::now();
    let outcome = fake.run(
        &job(),
        FFMPEG,
        concat!(
            "echo 'loading' >&2; (exec sleep 6 >/dev/null) & ",
            r#"echo '{"kind":"failed","code":"recognitionFailed","detail":"x"}'; exit 1"#
        ),
    );
    assert!(
        started.elapsed() < READER_WAIT + Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(
        failed(&outcome),
        (
            WORKER_FAILED,
            "the worker failed with recognitionFailed: x\nloading"
        )
    );
}

#[test]
fn a_worker_that_ends_before_it_read_the_audio_fails() {
    // FFmpeg has 512 KB of audio. `head` can read 64 KB of it at once, and the pipe can hold 64 KB
    // more, so the pump cannot write all of it before the worker ends.
    let fake = Fake::new("early-end");
    let outcome = fake.run(
        &job(),
        "cat mono.wav tone.raw tone.raw tone.raw tone.raw",
        r#"head -c 100 > /dev/null; echo '{"kind":"finished"}'; exit 0"#,
    );
    let (code, detail) = failed(&outcome);
    assert_eq!(code, WORKER_FAILED);
    assert!(
        detail.starts_with("the worker ended before it read all of the audio"),
        "{detail}"
    );
}

#[test]
fn a_worker_whose_child_keeps_its_stdin_open_fails_within_its_bounds() {
    // The worker writes finished and exits, and its child keeps the stdin of the worker open, so
    // the pump blocks in its write and never ends.
    let fake = Fake::new("stdin-open");
    let started = Instant::now();
    let outcome = fake.run(
        &job(),
        FFMPEG,
        // A list in the background reads /dev/null, so the child takes the stdin from fd 3.
        r#"exec 3<&0; (exec sleep 6 <&3 3<&- > /dev/null 2>&1) & echo '{"kind":"finished"}'; exit 0"#,
    );
    // The wait for the pump started at the exit of the worker, and the cleanup keeps its
    // deadline: one `READER_WAIT`, not two.
    let elapsed = started.elapsed();
    assert!(
        elapsed < READER_WAIT + Duration::from_secs(1),
        "{elapsed:?}"
    );
    assert_eq!(
        failed(&outcome),
        (
            WORKER_FAILED,
            "the worker ended before it read all of the audio"
        )
    );
}

#[test]
fn a_worker_that_does_not_exit_after_finished_fails_after_its_wait() {
    let fake = Fake::new("no-exit");
    let started = Instant::now();
    let outcome = fake.run(
        &job(),
        FFMPEG,
        r#"cat > /dev/null; echo '{"kind":"finished"}'; exec sleep 30"#,
    );
    let elapsed = started.elapsed();
    assert!(elapsed >= EXIT_WAIT && elapsed < EXIT_WAIT + READER_WAIT + Duration::from_secs(1));
    assert_eq!(
        failed(&outcome),
        (WORKER_FAILED, "the worker did not exit after its last line")
    );
}

#[test]
fn a_worker_whose_child_keeps_its_output_open_fails_after_its_wait() {
    let fake = Fake::new("stdout-open");
    let started = Instant::now();
    let outcome = fake.run(
        &job(),
        FFMPEG,
        r#"cat > /dev/null; echo '{"kind":"finished"}'; (exec sleep 6 2>/dev/null) & exit 0"#,
    );
    // The wait for the output started at the exit of the worker, and the cleanup keeps its
    // deadline.
    let elapsed = started.elapsed();
    assert!(
        elapsed < READER_WAIT + Duration::from_secs(1),
        "{elapsed:?}"
    );
    assert_eq!(
        failed(&outcome),
        (
            WORKER_FAILED,
            "the output of the worker stayed open after its exit"
        )
    );
}

#[test]
fn ffmpeg_whose_child_keeps_its_output_open_fails_the_audio_after_its_wait() {
    let fake = Fake::new("ffmpeg-open");
    let started = Instant::now();
    let outcome = fake.run(
        &job(),
        "cat mono.wav tone.raw; (exec sleep 6 2>/dev/null) & exit 0",
        "cat > /dev/null",
    );
    // The reads of the pump after the exit of FFmpeg have `READER_WAIT` in all, and the cleanup
    // gives them only the rest of that time.
    let elapsed = started.elapsed();
    assert!(
        elapsed < READER_WAIT + Duration::from_secs(1),
        "{elapsed:?}"
    );
    assert_eq!(
        failed(&outcome),
        (AUDIO, "the output of ffmpeg stayed open after its exit")
    );
}

#[test]
fn a_cancel_before_the_run_starts_no_process() {
    let fake = Fake::new("cancel-before");
    let handle = job();
    handle.signal();
    let outcome = fake.run(&handle, "touch ffmpeg.started", "touch worker.started");
    assert_eq!(outcome, RunOutcome::Canceled);
    thread::sleep(Duration::from_millis(200));
    assert!(!fake.path("ffmpeg.started").exists());
    assert!(!fake.path("worker.started").exists());
}

#[test]
fn a_cancel_ends_the_run_in_time_when_a_child_of_ffmpeg_holds_its_pipe() {
    let fake = Fake::new("cancel-pipe");
    let handle = job();
    let canceler = {
        let handle = Arc::clone(&handle);
        let ready = fake.path("ready");
        thread::spawn(move || {
            assert!(wait_until(|| ready.exists()));
            handle.signal();
            Instant::now()
        })
    };
    let outcome = fake.run(
        &handle,
        "cat mono.wav; (touch ready; exec sleep 6) & wait",
        "cat > /dev/null",
    );
    let ended = Instant::now();
    let canceled = canceler.join().unwrap();
    assert_eq!(outcome, RunOutcome::Canceled);
    assert!(ended - canceled < READER_WAIT + Duration::from_secs(1));
    assert_eq!(handle.adopted(), 0);
}

#[test]
fn the_exit_cancels_the_run_and_does_not_wait() {
    let fake = Fake::new("exit");
    let jobs = Arc::new(RecognitionJobs::default());
    let handle = jobs.begin(1).unwrap();
    let runner = {
        let handle = Arc::clone(&handle);
        let ffmpeg = fake.shell("cat mono.wav; touch ready; exec cat /dev/zero");
        let worker = fake.shell("exec cat > /dev/null");
        thread::spawn(move || {
            let starts = starts_of(2);
            run(
                &handle,
                RunRequest {
                    ffmpeg,
                    worker,
                    channels: Some(1),
                    starts: &starts,
                },
                &Hooks::system(),
                &Unreaped::default(),
                &Quiet,
            )
        })
    };
    assert!(wait_until(|| fake.path("ready").exists()));
    // The registry holds both processes, so the kill of the exit reaches them itself, also when
    // the job thread never runs again before the process of the application ends.
    assert!(wait_until(|| handle.adopted() == 2));
    let closing = Instant::now();
    jobs.close_for_exit();
    assert!(closing.elapsed() < Duration::from_millis(100));
    assert_eq!(runner.join().unwrap(), RunOutcome::Canceled);
    assert!(closing.elapsed() < READER_WAIT + Duration::from_secs(1));
}

#[test]
fn a_page_that_is_gone_cancels_the_run() {
    struct Gone;
    impl RecognitionSink for Gone {
        fn preparing(&self, _: &Preparing) -> bool {
            true
        }

        fn progress(&self, _: &Progress) -> bool {
            false
        }

        fn end(&self, _: &EndMessage) {}
    }
    let fake = Fake::new("gone");
    let handle = job();
    let outcome = fake.run_with(
        &handle,
        "cat mono.wav; exec cat /dev/zero",
        r#"echo '{"kind":"progress","seconds":1}'; exec cat > /dev/null"#,
        &Hooks::system(),
        &Gone,
    );
    assert_eq!(outcome, RunOutcome::Canceled);
    assert!(handle.is_canceled());
}

#[test]
fn progress_comes_at_most_4_times_each_second_and_stays_in_the_audio() {
    let fake = Fake::new("progress");
    let recorder = Recorder::default();
    let worker = concat!(
        "cat > /dev/null; i=0; while [ $i -lt 40 ]; do ",
        r#"echo "{\"kind\":\"progress\",\"seconds\":$i}"; i=$((i+1)); sleep 0.02; done; "#,
        r#"echo '{"kind":"finished"}'"#
    );
    let outcome = fake.run_with(&job(), FFMPEG, worker, &Hooks::system(), &recorder);
    assert!(matches!(outcome, RunOutcome::Finished(_)), "{outcome:?}");
    let progress = recorder.progress.lock().unwrap();
    assert!(!progress.is_empty());
    for pair in progress.windows(2) {
        assert!(pair[1].0 - pair[0].0 >= PROGRESS_INTERVAL);
    }
    for (_, message) in progress.iter() {
        assert!((message.total_seconds - 2.0).abs() < 1e-9);
        assert!((0.0..=2.0).contains(&message.done_seconds));
    }
}

#[test]
fn a_panic_after_the_start_kills_both_processes_and_releases_them() {
    struct Panics;
    impl RecognitionSink for Panics {
        fn preparing(&self, _: &Preparing) -> bool {
            true
        }

        fn progress(&self, _: &Progress) -> bool {
            panic!("the page broke");
        }

        fn end(&self, _: &EndMessage) {}
    }
    let fake = Fake::new("panic");
    let handle = job();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        fake.run_with(
            &handle,
            "echo $$ > ffmpeg.pid; cat mono.wav; exec cat /dev/zero",
            concat!(
                "echo $$ > worker.pid; while [ ! -f ffmpeg.pid ]; do sleep 0.01; done; ",
                r#"echo '{"kind":"progress","seconds":1}'; exec cat > /dev/null"#
            ),
            &Hooks::system(),
            &Panics,
        )
    }));
    assert!(outcome.is_err());
    assert_eq!(handle.adopted(), 0);
    for file in ["ffmpeg.pid", "worker.pid"] {
        let pid = fake.pid(file);
        assert!(wait_until(|| !exists(&pid)), "{file} {pid} still runs");
    }
}

#[test]
fn a_thread_that_does_not_start_ends_both_processes() {
    for refused in [
        PUMP_THREAD,
        LINES_THREAD,
        FFMPEG_ERR_THREAD,
        WORKER_ERR_THREAD,
    ] {
        let fake = Fake::new("thread");
        let handle = job();
        let outcome = fake.run_with(
            &handle,
            "echo $$ > ffmpeg.pid; cat mono.wav; exec cat /dev/zero",
            "echo $$ > worker.pid; exec cat > /dev/null",
            &hooks(false, refused),
            &Quiet,
        );
        let (code, detail) = failed(&outcome);
        assert_eq!(
            code,
            EndCode::Preparation(ExportErrorCode::CommandExecutionFailed)
        );
        assert!(detail.contains(refused), "{detail}");
        assert_eq!(handle.adopted(), 0);
        for file in ["ffmpeg.pid", "worker.pid"] {
            if fake.path(file).exists() {
                let pid = fake.pid(file);
                assert!(
                    wait_until(|| !exists(&pid)),
                    "{refused}: {file} {pid} still runs"
                );
            }
        }
    }
}

#[test]
fn a_process_that_survives_the_kill_goes_to_a_thread_that_reaps_it() {
    // The kill of the test does nothing. The worker fails, closes its pipes and runs on for 3 s:
    // the run ends at once, and the reaper reaps the worker after its own end.
    let fake = Fake::new("reaper");
    let handle = job();
    let started = Instant::now();
    let outcome = fake.run_with(
        &handle,
        FFMPEG,
        &format!("{FAILS}; exec sleep 3 {CLOSED}"),
        &hooks(true, ""),
        &Quiet,
    );
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(failed(&outcome).0, WORKER_FAILED);
    assert_eq!(handle.adopted(), 0);
    let pid = fake.pid("worker.pid");
    assert!(exists(&pid), "the worker ended before the test looked");
    // `kill -0` sees a zombie, so the end of `exists` shows the reap.
    assert!(
        wait_until(|| !exists(&pid)),
        "nobody reaped the worker {pid}"
    );
}

#[test]
fn a_refused_reaper_leaves_the_process_to_the_job_thread() {
    let fake = Fake::new("no-reaper");
    let handle = job();
    let unreaped = Unreaped::default();
    let survive = hooks(true, REAP_THREAD);
    let outcome = fake.run_request(
        &handle,
        fake.shell(FFMPEG),
        fake.shell(&format!("{FAILS}; exec sleep 3 {CLOSED}")),
        Some(1),
        &starts_of(2),
        &survive,
        &unreaped,
        &Quiet,
    );
    assert_eq!(failed(&outcome).0, WORKER_FAILED);
    assert_eq!(handle.adopted(), 0);
    let pid = fake.pid("worker.pid");
    assert!(exists(&pid), "the worker ended before the test looked");
    // The worker at least, and FFmpeg when it had not ended yet.
    assert!(!unreaped.lock().unwrap().is_empty());
    reap_each(&unreaped, &*survive.kill);
    assert!(unreaped.lock().unwrap().is_empty());
    assert!(!exists(&pid), "the worker {pid} was not reaped");
    assert!(!exists(&fake.pid("ffmpeg.pid")), "ffmpeg was not reaped");
}

#[test]
fn the_job_thread_reaps_each_process_also_when_one_survives_its_kills() {
    // The kill of the first process does nothing until the second process got its kill. A reap
    // of one process at a time stays at the first one, and never kills the second.
    let sleep = || {
        let child = procutil::spawn(command_without_console("/bin/sleep").arg("30")).unwrap();
        Arc::new(Mutex::new(child))
    };
    let first = sleep();
    let second = sleep();
    let first_pid = first.lock().unwrap().id();
    let second_pid = second.lock().unwrap().id();
    let unreaped = Unreaped::default();
    unreaped.lock().unwrap().extend([first, second]);
    let (done, ended) = std::sync::mpsc::channel();
    let reaper = {
        let unreaped = Arc::clone(&unreaped);
        thread::spawn(move || {
            let second_killed = std::sync::atomic::AtomicBool::new(false);
            let kill = move |child: &mut Child| -> io::Result<()> {
                if child.id() == second_pid {
                    second_killed.store(true, std::sync::atomic::Ordering::SeqCst);
                    return child.kill();
                }
                if second_killed.load(std::sync::atomic::Ordering::SeqCst) {
                    return child.kill();
                }
                Ok(())
            };
            reap_each(&unreaped, &kill);
            let _ = done.send(());
        })
    };
    let reaped = ended.recv_timeout(Duration::from_secs(10));
    if reaped.is_err() {
        // Let the test end: the reaper ends when the first process ends.
        let _ = command_without_console("kill")
            .args(["-9", &first_pid.to_string(), &second_pid.to_string()])
            .status();
    }
    assert_eq!(reaped, Ok(()), "the reap stayed at the first process");
    reaper.join().unwrap();
    assert!(unreaped.lock().unwrap().is_empty());
    assert!(!exists(&first_pid.to_string()));
    assert!(!exists(&second_pid.to_string()));
}

#[test]
fn a_worker_that_writes_finished_before_the_end_of_the_audio_fails() {
    // The worker gives its stdin to a child, writes finished and exits with 0 at once. FFmpeg
    // writes the samples 0.5 s later, and the child reads all of them, so the pump completes the
    // audio stream. The reader of the lines read the line before that.
    let fake = Fake::new("early-finished");
    let outcome = fake.run(
        &job(),
        "cat mono.wav; sleep 0.5; cat tone.raw",
        concat!(
            "exec 3<&0; (exec cat <&3 3<&- > got.raw 2>/dev/null) & ",
            r#"echo '{"kind":"finished"}'; exit 0"#
        ),
    );
    assert_eq!(
        failed(&outcome),
        (
            WORKER_FAILED,
            "the worker wrote finished before the audio of FFmpeg ended"
        )
    );
    // The child got each sample.
    let all = samples(&[LEVEL], 32_000);
    assert!(wait_until(
        || std::fs::read(fake.path("got.raw")).is_ok_and(|got| got == all)
    ));
}

#[test]
fn a_worker_that_exited_before_the_end_of_the_audio_fails_when_the_reader_of_its_lines_is_late() {
    // As above, but the reader of the lines starts only after the child of the worker read the
    // end of its stdin, so after the pump set its flag and closed that stdin. The reader then
    // reads `finished` with the flag set. The pump found the worker ended before its close.
    let fake = Fake::new("early-exit");
    let closed = fake.path("closed");
    let hooks = Arc::new(Hooks {
        kill: Box::new(Child::kill),
        start_thread: Box::new(move |name, body| {
            if name != LINES_THREAD {
                return start_named_thread(name, body);
            }
            let closed = closed.clone();
            start_named_thread(
                name,
                Box::new(move || {
                    // At most 10 s: the test fails after that wait, with another reason.
                    wait_until(|| closed.exists());
                    body();
                }),
            )
        }),
        spawn: Box::new(procutil::spawn),
    });
    let outcome = fake.run_with(
        &job(),
        "cat mono.wav; sleep 0.5; cat tone.raw",
        concat!(
            "exec 3<&0; ",
            "(cat <&3 3<&- > got.raw; touch closed) > /dev/null 2>&1 & ",
            r#"echo '{"kind":"finished"}'; exit 0"#
        ),
        &hooks,
        &Quiet,
    );
    assert_eq!(
        failed(&outcome),
        (
            WORKER_FAILED,
            "the worker exited before the audio of FFmpeg ended"
        )
    );
    // The child got each sample.
    let all = samples(&[LEVEL], 32_000);
    assert!(std::fs::read(fake.path("got.raw")).is_ok_and(|got| got == all));
}

#[test]
fn a_child_of_ffmpeg_that_writes_a_little_from_time_to_time_fails_the_audio_in_time() {
    // FFmpeg writes all of its audio and exits with 0. Its child keeps the output open and writes
    // one sample each 0.5 s, so each read of the pump returns. The reads wait `READER_WAIT` in all
    // after the exit of FFmpeg, and the run fails then.
    let fake = Fake::new("ffmpeg-drip");
    let started = Instant::now();
    let outcome = fake.run(
        &job(),
        concat!(
            "cat mono.wav tone.raw; ",
            "(i=0; while [ $i -lt 12 ]; do sleep 0.5; head -c 4 tone.raw; i=$((i+1)); done) ",
            "2>/dev/null & exit 0"
        ),
        "cat > /dev/null",
    );
    let elapsed = started.elapsed();
    assert!(
        elapsed < READER_WAIT + Duration::from_secs(1),
        "{elapsed:?}"
    );
    assert_eq!(
        failed(&outcome),
        (AUDIO, "the output of ffmpeg stayed open after its exit")
    );
}

/// A sink whose progress takes `delay`, and that keeps the time of the start and of the end of
/// each progress message.
struct Slow {
    delay: Duration,
    sends: Mutex<Vec<(Instant, Instant)>>,
}

impl RecognitionSink for Slow {
    fn preparing(&self, _: &Preparing) -> bool {
        true
    }

    fn progress(&self, _: &Progress) -> bool {
        let start = Instant::now();
        thread::sleep(self.delay);
        self.sends.lock().unwrap().push((start, Instant::now()));
        true
    }

    fn end(&self, _: &EndMessage) {}
}

#[test]
fn the_next_progress_comes_an_interval_after_the_end_of_a_slow_send() {
    let fake = Fake::new("slow-progress");
    let sink = Slow {
        delay: Duration::from_millis(200),
        sends: Mutex::default(),
    };
    let worker = concat!(
        "cat > /dev/null; i=0; while [ $i -lt 100 ]; do ",
        r#"echo "{\"kind\":\"progress\",\"seconds\":1}"; i=$((i+1)); sleep 0.02; done; "#,
        r#"echo '{"kind":"finished"}'"#
    );
    let outcome = fake.run_with(&job(), FFMPEG, worker, &Hooks::system(), &sink);
    assert!(matches!(outcome, RunOutcome::Finished(_)), "{outcome:?}");
    let sends = sink.sends.lock().unwrap();
    assert!(sends.len() >= 3, "{}", sends.len());
    for pair in sends.windows(2) {
        let gap = pair[1].0 - pair[0].1;
        assert!(gap >= PROGRESS_INTERVAL, "{gap:?}");
    }
}

#[test]
fn a_cue_that_ends_after_the_cap_fails_the_worker() {
    // Rule 6 keeps the symbol and ends it 1 ms after the cap, which the page cannot read.
    let fake = Fake::new("too-late");
    let worker = concat!(
        "cat > /dev/null; ",
        r#"echo '{"kind":"segment","start":1e13,"end":1.1e13,"text":"♪"}'; "#,
        r#"echo '{"kind":"finished"}'"#
    );
    let outcome = fake.run(&job(), FFMPEG, worker);
    assert_eq!(
        failed(&outcome),
        (
            WORKER_FAILED,
            "a time of the worker is too large: a cue ends at 9007199254740992 ms, after \
             9007199254740991 ms"
        )
    );
}

#[test]
fn a_cancel_that_comes_while_the_cleanup_waits_for_the_error_output_ends_the_wait() {
    // A child of the worker keeps the stderr of the worker open after the worker failed, and the
    // cancel comes 300 ms after the kill of the cleanup, while the cleanup waits for that error
    // output. A cleanup that read the cancel flag only when it started would wait `READER_WAIT`.
    // FFmpeg runs until the kill of the cleanup, so the kill hook sees at least that kill: a
    // process whose exit the supervisor confirmed gets no kill.
    let fake = Fake::new("cancel-later-in-cleanup");
    let handle = job();
    let (killed, kill_seen) = std::sync::mpsc::channel();
    let killed = Mutex::new(killed);
    let hooks = Arc::new(Hooks {
        kill: Box::new(move |child| {
            let _ = killed.lock().unwrap().send(());
            child.kill()
        }),
        start_thread: Box::new(start_named_thread),
        spawn: Box::new(procutil::spawn),
    });
    let canceler = {
        let handle = Arc::clone(&handle);
        thread::spawn(move || {
            kill_seen.recv_timeout(Duration::from_secs(10)).unwrap();
            thread::sleep(Duration::from_millis(300));
            handle.signal();
            Instant::now()
        })
    };
    let outcome = fake.run_with(
        &handle,
        "cat mono.wav; exec sleep 30",
        concat!(
            "(exec sleep 6 >/dev/null) & ",
            r#"echo '{"kind":"failed","code":"recognitionFailed","detail":"x"}'; exit 1"#
        ),
        &hooks,
        &Quiet,
    );
    let ended = Instant::now();
    let canceled = canceler.join().unwrap();
    assert_eq!(outcome, RunOutcome::Canceled);
    let late = ended.saturating_duration_since(canceled);
    assert!(late < Duration::from_millis(500), "{late:?}");
}
