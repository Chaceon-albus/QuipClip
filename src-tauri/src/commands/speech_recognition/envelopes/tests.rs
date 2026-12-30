use super::*;
use crate::commands::export::tests::sample_probe_with_a_missed_audio_start;
use crate::commands::export::ExpectedSourceRevisionWire;
use crate::ffmpeg::waveform::registry::WaveformJobs;
use crate::flv::test_support::TestDirectory;

/// A source in `directory` with a copy of its audio, both with no media in them.
fn copied(directory: &TestDirectory) -> CopiedSource {
    let source = directory.path.join("source.mp4");
    let copy = directory.path.join("audio-0.mov");
    fs::write(&source, b"source").unwrap();
    fs::write(&copy, b"the copy").unwrap();
    let facts = validate_media(source.to_str().unwrap()).unwrap();
    CopiedSource {
        path: facts.path_text,
        expected_revision: Some(ExpectedSourceRevisionWire {
            size: facts.size,
            mtime: facts.mtime,
        }),
        probe: sample_probe_with_a_missed_audio_start(),
        copy,
        copy_stream: 0,
    }
}

#[test]
fn the_request_reads_the_copy_and_keeps_the_key_of_the_source() {
    let directory = TestDirectory::new();
    let mut source = copied(&directory);
    source.probe.audio.as_mut().unwrap().index = 3;
    let ffmpeg = Path::new("ffmpeg");
    let envelopes = envelopes_of(ffmpeg, std::slice::from_ref(&source));
    let root = directory.path.join("cache");
    let request = envelopes[0].clone().request(&root).unwrap();
    assert_eq!(request.path, source.copy);
    assert_eq!(request.audio_stream_index, 0);
    assert_eq!(request.total_bytes, 8);
    assert!(!request.flv);
    assert_eq!(request.cache_key.audio_stream_index, 3);
    assert_eq!(request.cache_key.revision.path, source.path);
    assert_eq!(request.cache_key.revision.size, 6);
    assert!((request.still_same)());
    fs::write(&source.path, b"another source").unwrap();
    assert!(!(request.still_same)());
    // The source is another file now.
    assert!(envelopes[0].clone().request(&root).is_none());
}

#[test]
fn no_job_runs_for_an_entry_that_is_there_or_a_source_with_no_revision_or_no_start() {
    let directory = TestDirectory::new();
    let source = copied(&directory);
    let root = directory.path.join("cache");
    let envelope = Envelope::new(Path::new("ffmpeg"), &source).unwrap();
    let key = envelope.clone().request(&root).unwrap().cache_key;
    let entry = cache::CachedEnvelope {
        buckets: vec![1, 2],
        flags: cache::EnvelopeFlags::default(),
    };
    cache::write(&root, &key, &entry).unwrap();
    assert!(envelope.request(&root).is_none());

    let mut unknown = copied(&directory);
    unknown.expected_revision = None;
    assert_eq!(Envelope::new(Path::new("ffmpeg"), &unknown), None);
    let mut no_start = copied(&directory);
    no_start.probe.video_start_pts = None;
    assert_eq!(Envelope::new(Path::new("ffmpeg"), &no_start), None);
}

#[test]
fn a_recognition_with_no_envelope_or_no_cache_starts_no_thread() {
    let directory = TestDirectory::new();
    let jobs = WaveformJobs::default();
    let handle = jobs.begin(0).unwrap();
    let started = Instant::now();
    let root = Some(directory.path.join("cache"));
    assert_eq!(run_beside(&handle, Vec::new(), root, |_| true, || 7), 7);
    let envelopes = envelopes_of(Path::new("ffmpeg"), &[copied(&directory)]);
    assert_eq!(run_beside(&handle, envelopes, None, |_| true, || 8), 8);
    assert!(started.elapsed() < Duration::from_secs(1));
}

/// A program that never ends in the place of FFmpeg. It writes a file when it starts.
#[cfg(unix)]
fn slow_ffmpeg(directory: &TestDirectory) -> (PathBuf, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let program = directory.path.join("slow-ffmpeg");
    let started = directory.path.join("started");
    let script = format!("#!/bin/sh\n: > '{}'\nexec sleep 60\n", started.display());
    fs::write(&program, script).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    (program, started)
}

#[cfg(unix)]
fn wait_for(path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !path.exists() {
        assert!(Instant::now() < deadline, "{path:?} did not come");
        thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(unix)]
#[test]
fn a_recognition_that_did_not_finish_ends_its_envelope_at_once() {
    let directory = TestDirectory::new();
    let (program, started) = slow_ffmpeg(&directory);
    let jobs = WaveformJobs::default();
    let handle = jobs.begin(0).unwrap();
    let envelopes = envelopes_of(&program, &[copied(&directory)]);
    let root = directory.path.join("cache");
    let mut ended = None;
    run_beside(
        &handle,
        envelopes,
        Some(root.clone()),
        |()| false,
        || {
            wait_for(&started);
            ended = Some(Instant::now());
        },
    );
    let time = ended.unwrap().elapsed();
    assert!(time < CANCEL_WAIT, "{time:?}");
    assert!(!root.exists());
}

#[cfg(unix)]
#[test]
fn a_cancel_ends_the_wait_of_a_recognition_that_finished() {
    let directory = TestDirectory::new();
    let (program, started) = slow_ffmpeg(&directory);
    let jobs = WaveformJobs::default();
    let handle = jobs.begin(0).unwrap();
    let envelopes = envelopes_of(&program, &[copied(&directory)]);
    let root = directory.path.join("cache");
    let canceler = {
        let handle = Arc::clone(&handle);
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(500));
            handle.signal();
        })
    };
    let begin = Instant::now();
    run_beside(
        &handle,
        envelopes,
        Some(root),
        |()| true,
        || wait_for(&started),
    );
    canceler.join().unwrap();
    let time = begin.elapsed();
    assert!(time >= Duration::from_millis(500), "{time:?}");
    assert!(time < FINISH_WAIT / 2, "{time:?}");
}
