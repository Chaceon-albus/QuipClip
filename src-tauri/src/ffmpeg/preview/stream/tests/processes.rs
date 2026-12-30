//! The processes and the threads of a window: how they start, fail, stop and are reaped.

use super::*;

#[test]
fn an_flv_window_streams_fragments_and_stops_at_the_keyframe_after_its_limit() {
    let Some(ffmpeg) = ffmpeg() else {
        return;
    };
    let dir = TestDirectory::new();
    let path = sample_flv(&ffmpeg, &dir);
    let source = Arc::new(FlvSource::open(&path, None).unwrap());
    let start = source.head().first_frame_offset;
    let handle = handle();
    let sink = Recorder::new();
    *sink.handle.lock().unwrap() = Some(handle.clone());
    let pcm = Recorder::new();
    let finished = Arc::new(AtomicBool::new(false));
    let done = finished.clone();
    start_flv_window(
        &ffmpeg,
        slice(&source, start, 0, 4_000),
        &flv_remux_arguments(AudioMode::Copy),
        Some((flv_pcm_arguments(0), pcm.clone() as Arc<dyn WindowSink>)),
        handle,
        sink.clone(),
        Box::new(|| {}),
        Box::new(move || done.store(true, Ordering::SeqCst)),
    )
    .unwrap();
    let end = sink.wait_end();
    assert_eq!(end.status, EndStatus::Complete, "{:?}", end.detail);
    assert!(!end.reached_end);
    let next = end.next.unwrap();
    assert!(next.pts_ms >= 4_000);
    assert!(source.is_keyframe_at(next.offset).unwrap());
    assert!(end.bytes_read > 0);
    let bytes = sink.bytes.lock().unwrap().clone();
    assert_eq!(&bytes[4..8], b"ftyp");
    assert!(bytes.windows(4).any(|w| w == b"moof"));
    // The keyframes of the window entered the table as one run.
    let (located, read) = source.locate(3_000, None).unwrap();
    assert_eq!(read, 0);
    assert!(located.keyframe.pts <= 3_000);
    // The PCM of the same slice: mono 16-bit at 48 kHz from the first tag.
    let pcm_end = pcm.wait_end();
    assert_eq!(pcm_end.status, EndStatus::Complete, "{:?}", pcm_end.detail);
    // The finish runs after both processes ended.
    let deadline = Instant::now() + Duration::from_secs(10);
    while !finished.load(Ordering::SeqCst) {
        assert!(Instant::now() < deadline, "the finish did not run");
        thread::sleep(Duration::from_millis(5));
    }
    let samples = pcm.bytes.lock().unwrap().len() / 2;
    let seconds = samples as f64 / 48_000.0;
    let expected = next.pts_ms as f64 / 1000.0;
    assert!(
        (seconds - expected).abs() < 0.2,
        "{seconds} s of PCM, {expected} s of video"
    );
}

#[cfg(unix)]
fn assert_reaped(pid: &Path, what: &str) {
    use crate::ffmpeg::capabilities::smoke::pid_child;
    let pid = pid_child::wait_for_pid(pid);
    assert!(
        !pid_child::is_known(pid),
        "{what} left process {pid} behind"
    );
}

#[cfg(unix)]
#[test]
fn a_stderr_reader_that_does_not_start_kills_and_reaps_the_process() {
    use crate::ffmpeg::capabilities::smoke::pid_child;
    let dir = TestDirectory::new();
    let pid = pid_child::pid_file(&dir.path, "process");
    let _refusals = refuse_after_pids("preview-stderr", std::slice::from_ref(&pid));

    let error = spawn(
        Path::new(pid_child::SHELL),
        &pid_child::arguments(&pid),
        true,
    )
    .err()
    .expect("a reader that does not start fails the spawn");

    assert!(error.to_string().contains("preview-stderr"), "{error}");
    assert_reaped(&pid, "the refused stderr reader");
}

#[cfg(unix)]
#[test]
fn a_seek_reader_that_does_not_start_kills_and_reaps_the_process() {
    use crate::ffmpeg::capabilities::smoke::pid_child;
    let dir = TestDirectory::new();
    let pid = pid_child::pid_file(&dir.path, "process");
    let _refusals = refuse_after_pids("preview-seek", std::slice::from_ref(&pid));
    let handle = handle();

    let error = start_seek_window(
        Path::new(pid_child::SHELL),
        &pid_child::arguments(&pid),
        handle.clone(),
        Recorder::new(),
        Box::new(|| {}),
    )
    .expect_err("a reader that does not start fails the window");

    assert!(error.to_string().contains("preview-seek"), "{error}");
    assert!(handle.is_canceled());
    assert_reaped(&pid, "the refused seek reader");
}

#[cfg(unix)]
#[test]
fn a_window_of_an_audio_source_passes_its_bytes_as_they_are() {
    // These bytes are no MP4, and the lane is the one of the video windows.
    let handle = handle();
    assert_eq!(handle.lane, Lane::Video);
    let sink = Recorder::new();
    *sink.handle.lock().unwrap() = Some(handle.clone());
    let print = ["-c", "printf 'not an mp4, only samples'"].map(str::to_owned);

    start_audio_window(
        Path::new("/bin/sh"),
        &print,
        handle,
        sink.clone(),
        Box::new(|| {}),
    )
    .unwrap();

    assert_eq!(sink.wait_end().status, EndStatus::Complete);
    assert_eq!(*sink.bytes.lock().unwrap(), b"not an mp4, only samples");
}

#[cfg(unix)]
#[test]
fn an_flv_reader_that_does_not_start_kills_and_reaps_both_processes() {
    use crate::ffmpeg::capabilities::smoke::pid_child;
    let recording =
        crate::flv::test_support::recording(&crate::flv::test_support::RecordingOptions::default());
    let dir = TestDirectory::new();
    let source = write_file(&dir, &recording.bytes);
    let start = source.head().first_frame_offset;
    let remux = pid_child::pid_file(&dir.path, "remux");
    let pcm = pid_child::pid_file(&dir.path, "pcm");
    // The remux reader starts last, after the writer and the PCM reader.
    let _refusals = refuse_after_pids("preview-remux", &[remux.clone(), pcm.clone()]);
    let handle = handle();
    let pcm_sink = Recorder::new();

    let error = start_flv_window(
        Path::new(pid_child::SHELL),
        slice(&source, start, 0, 60_000),
        &pid_child::arguments(&remux),
        Some((
            pid_child::arguments(&pcm),
            pcm_sink.clone() as Arc<dyn WindowSink>,
        )),
        handle.clone(),
        Recorder::new(),
        Box::new(|| {}),
        Box::new(|| {}),
    )
    .expect_err("a reader that does not start fails the window");

    assert!(error.to_string().contains("preview-remux"), "{error}");
    assert!(handle.is_canceled());
    assert_reaped(&remux, "the refused remux reader");
    assert_reaped(&pcm, "the refused remux reader");
    // The PCM reader had started, so it still reports the end of its process.
    assert_eq!(pcm_sink.wait_end().status, EndStatus::Canceled);
}

#[test]
fn a_failed_pcm_process_does_not_stop_the_video() {
    let Some(ffmpeg) = ffmpeg() else {
        return;
    };
    let dir = TestDirectory::new();
    let path = sample_flv(&ffmpeg, &dir);
    let source = Arc::new(FlvSource::open(&path, None).unwrap());
    let start = source.head().first_frame_offset;
    let handle = handle();
    let sink = Recorder::new();
    *sink.handle.lock().unwrap() = Some(handle.clone());
    let pcm = Recorder::new();
    // A PCM process that maps a stream that does not exist ends at once.
    let broken = vec![
        "-hide_banner".to_owned(),
        "-loglevel".to_owned(),
        "error".to_owned(),
        "-f".to_owned(),
        "flv".to_owned(),
        "-i".to_owned(),
        "pipe:0".to_owned(),
        "-map".to_owned(),
        "0:s:9".to_owned(),
        "-f".to_owned(),
        "s16le".to_owned(),
        "pipe:1".to_owned(),
    ];
    start_flv_window(
        &ffmpeg,
        slice(&source, start, 0, 60_000),
        &flv_remux_arguments(AudioMode::Copy),
        Some((broken, pcm.clone() as Arc<dyn WindowSink>)),
        handle,
        sink.clone(),
        Box::new(|| {}),
        Box::new(|| {}),
    )
    .unwrap();
    let end = sink.wait_end();
    assert_eq!(end.status, EndStatus::Complete, "{:?}", end.detail);
    assert!(end.reached_end);
    assert_eq!(pcm.wait_end().status, EndStatus::Failed);
}

/// A writer that fails at once, as the stdin of a process that died does.
struct Broken;

impl Write for Broken {
    fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
        Err(io::Error::from(io::ErrorKind::BrokenPipe))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_broken_pcm_writer_does_not_stop_the_video() {
    let recording =
        crate::flv::test_support::recording(&crate::flv::test_support::RecordingOptions::default());
    let dir = TestDirectory::new();
    let source = write_file(&dir, &recording.bytes);
    let start = source.head().first_frame_offset;
    let mut video = Vec::new();
    let outcome = write_slice(
        &slice(&source, start, 0, 600_000),
        &mut video,
        Some(Broken),
        &AtomicBool::new(false),
        &AtomicBool::new(false),
    );
    assert!(outcome.reached_end);
    let head = source.head_bytes_at(start);
    assert_eq!(
        video.len(),
        head.len() + recording.bytes.len() - start as usize
    );
}

/// A sink whose first piece waits until the test lets it go, so the window is still running
/// when the test kills it.
struct Held {
    released: AtomicBool,
    end: Mutex<Option<EndMessage>>,
}

impl WindowSink for Held {
    fn chunk(&self, _bytes: Vec<u8>) -> bool {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !self.released.load(Ordering::SeqCst) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        true
    }

    fn end(&self, message: &EndMessage) {
        *self.end.lock().unwrap() = Some(message.clone());
    }
}

#[test]
fn a_killed_window_ends_as_canceled() {
    let Some(ffmpeg) = ffmpeg() else {
        return;
    };
    let dir = TestDirectory::new();
    let path = sample_flv(&ffmpeg, &dir);
    let source = Arc::new(FlvSource::open(&path, None).unwrap());
    let start = source.head().first_frame_offset;
    let handle = handle();
    let sink = Arc::new(Held {
        released: AtomicBool::new(false),
        end: Mutex::new(None),
    });
    start_flv_window(
        &ffmpeg,
        slice(&source, start, 0, 60_000),
        &flv_remux_arguments(AudioMode::Copy),
        None,
        handle.clone(),
        sink.clone(),
        Box::new(|| {}),
        Box::new(|| {}),
    )
    .unwrap();
    thread::sleep(Duration::from_millis(300));
    handle.kill();
    sink.released.store(true, Ordering::SeqCst);
    let deadline = Instant::now() + Duration::from_secs(30);
    let end = loop {
        if let Some(end) = sink.end.lock().unwrap().clone() {
            break end;
        }
        assert!(Instant::now() < deadline, "the window did not end");
        thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(end.status, EndStatus::Canceled);
}

#[test]
fn a_seek_window_reads_its_part_of_a_matroska_file() {
    let Some(ffmpeg) = ffmpeg() else {
        return;
    };
    let dir = TestDirectory::new();
    let flv = sample_flv(&ffmpeg, &dir);
    let mkv = dir.path.join("sample.mkv");
    let status = command_without_console(&ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(&flv)
        .args(["-c", "copy"])
        .arg(&mkv)
        .status()
        .unwrap();
    assert!(status.success());
    let handle = handle();
    let sink = Recorder::new();
    *sink.handle.lock().unwrap() = Some(handle.clone());
    start_seek_window(
        &ffmpeg,
        &seek_remux_arguments(
            &mkv,
            SeekContainer::Matroska,
            Some(5.0),
            3.0,
            AudioMode::Copy,
            Some(1),
            true,
        ),
        handle,
        sink.clone(),
        Box::new(|| {}),
    )
    .unwrap();
    let end = sink.wait_end();
    assert_eq!(end.status, EndStatus::Complete, "{:?}", end.detail);
    let bytes = sink.bytes.lock().unwrap().clone();
    assert_eq!(&bytes[4..8], b"ftyp");
}
