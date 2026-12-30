//! The copy of the audio in the work directory (ADR 112): the source is read once, the recognition gets
//! the same audio as without a copy, and the envelope of the source goes into its cache.

use super::*;
use crate::commands::export::tests::{real_tools, sample_probe_with_a_missed_audio_start};
use crate::commands::export::{AudioCopier, ExpectedSourceRevisionWire};
use crate::commands::media::validate_media;
use crate::ffmpeg::audio_copy::{self, AudioCopy, CopyFailure, CopyRequest};
use crate::ffmpeg::waveform::cache::{self, CachedEnvelope, EnvelopeKey};
use crate::ffmpeg::waveform::job::{EndMessage as EnvelopeEnd, JobRequest, WaveformSink};
use crate::ffmpeg::waveform::registry::WaveformJobs;
use crate::ffmpeg::waveform::{self, origin_samples};
use crate::flv::cache::Revision;
use crate::flv::growth;
use std::process::Stdio;

type Tools = (PathBuf, PathBuf);

fn paths_of(tools: &Tools) -> FfmpegPaths {
    FfmpegPaths {
        ffmpeg: tools.0.clone(),
        ffprobe: tools.1.clone(),
        origin: ExecutableOrigin::Path,
    }
}

/// [`audio_copy::copy_audio`] in a job of its own.
fn copy_audio(request: &CopyRequest<'_>) -> Result<AudioCopy, CopyFailure> {
    audio_copy::copy_audio(request, &WaveformJobs::default().begin(1).unwrap())
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

/// Write 6 s of video with a tone that gets higher. The tone starts at 0.5 s and has a gap from 3 s to 4
/// s, so the check of the audio finds a gap. The container comes from the extension of `path`.
fn write_media(ffmpeg: &Path, path: &Path) {
    let status = command_without_console(ffmpeg)
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg("testsrc2=size=160x90:rate=25:duration=6")
        .args(["-f", "lavfi", "-i"])
        .arg("aevalsrc='sin(2*PI*(300+50*t)*t)|0.5*sin(2*PI*200*t)':s=48000:d=6")
        .args(["-af", "aselect='gte(t,0.5)*not(between(t,3,4))'"])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-g", "25"])
        .args([
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-fps_mode",
            "passthrough",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "{path:?}");
}

/// Write an MPEG-TS whose sample rate goes from 48000 Hz to 8000 Hz after 3 s. Its packets hold many frames
/// each, so FFmpeg calculates most of the times, and it does so with the first rate (ADR 098).
fn write_changed_media(ffmpeg: &Path, path: &Path) {
    let mut bytes = Vec::new();
    for (rate, offset) in [("48000", "0"), ("8000", "3.2")] {
        let part = path.with_extension("part.ts");
        let status = command_without_console(ffmpeg)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg("testsrc2=size=160x90:rate=25:duration=3")
            .args(["-f", "lavfi", "-i"])
            .arg(format!("aevalsrc=sin(2*PI*(300+50*t)*t):s={rate}:d=3"))
            .args(["-c:v", "libx264", "-preset", "ultrafast", "-g", "25"])
            .args(["-pix_fmt", "yuv420p", "-c:a", "aac", "-ac", "2"])
            .args(["-max_delay", "1250000", "-output_ts_offset", offset])
            .arg(&part)
            .stdin(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "{part:?}");
        bytes.extend(fs::read(&part).unwrap());
    }
    fs::write(path, bytes).unwrap();
}

/// The files of the tests that compare a copy with its source.
const SOURCES: [&str; 5] = [
    "source.mp4",
    "source.mkv",
    "source.ts",
    "source.flv",
    "changed.ts",
];

/// Write the file `name` of [`SOURCES`] into `directory`.
fn write_source(tools: &Tools, directory: &TestDirectory, name: &str) -> PathBuf {
    let path = directory.path.join(name);
    if name == "changed.ts" {
        write_changed_media(&tools.0, &path);
    } else {
        write_media(&tools.0, &path);
    }
    path
}

/// A request for the whole video of the file at `path`, as the page makes it, with its revision.
fn whole_request(tools: &Tools, path: &Path) -> StartRecognitionRequest {
    let probe = ffmpeg::probe_media(&tools.1, path).unwrap();
    let file = validate_media(text(path)).unwrap();
    let mut request = request_of(path, Engine::FunAsrNano);
    request.sources[0].path = file.path_text;
    request.sources[0].expected_revision = Some(ExpectedSourceRevisionWire {
        size: file.size,
        mtime: file.mtime,
    });
    request.pieces[0].in_pts = probe.video_start_pts.unwrap();
    request.pieces[0].out_pts = probe.video_end_pts.unwrap();
    request
}

/// Prepare `request` with the installed tools and the copier `copy`.
fn prepare_real(
    tools: &Tools,
    directory: &TestDirectory,
    request: &StartRecognitionRequest,
    copy: Option<&AudioCopier<'_>>,
) -> Result<PreparedAudio, ExportCommandError> {
    prepare_recognition_with(
        AudioPreparation {
            scope: request.plan_scope(),
            copy_audio: copy,
            app_data_directory: &directory.path.join("app"),
            cache_directory: &directory.path.join("cache"),
            cancel: &AtomicBool::new(false),
            preview_windows: &PreviewWindows::default(),
            stage: &PreparationStageCell::default(),
            graph_file: &probe_graph_file_option,
            front_graph: &probe_front_graphs,
        },
        |_| Ok(paths_of(tools)),
        ffmpeg::probe_media_until_canceled,
        ffmpeg::probe_first_audio_packet,
        ffmpeg::probe_audio_sample_rate_at,
        ffmpeg::probe_audio_gaps,
    )
}

/// The WAV that the audio process of `prepared` writes.
fn wav_of(prepared: &PreparedAudio) -> Vec<u8> {
    let output = command_without_console(&prepared.ffmpeg)
        .args(prepared.arguments.as_ref().unwrap())
        .current_dir(prepared.work.path())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{errors}");
    output.stdout
}

#[test]
fn a_recognition_reads_its_source_once_and_gets_the_same_audio() {
    let Some(tools) = real_tools() else { return };
    for name in SOURCES {
        let directory = TestDirectory::new();
        let source = write_source(&tools, &directory, name);
        let request = whole_request(&tools, &source);
        let direct = prepare_real(&tools, &directory, &request, None).unwrap();
        assert!(direct.copies.is_empty());
        let wanted = wav_of(&direct);
        // 6 s of two channels at 16 kHz with 4 bytes.
        assert!(wanted.len() > 5 * 16_000 * 8, "{name}: {}", wanted.len());

        // The source goes away when the copy is there, so nothing can read it a second time.
        let gone = directory.path.join("gone");
        let copy = |request: &CopyRequest<'_>| {
            let copied = copy_audio(request);
            fs::rename(request.source, &gone).unwrap();
            copied
        };
        let copied = prepare_real(&tools, &directory, &request, Some(&copy)).unwrap();
        assert_eq!(copied.copies.len(), 1, "{name}");
        assert!(copied.copies[0].copy.starts_with(copied.work.path()));
        let found = wav_of(&copied);
        assert!(wanted == found, "{name}: the audio differs");
        assert_eq!(copied.plan.total_duration, direct.plan.total_duration);

        // The copy goes with the work directory.
        let work = copied.work.path().to_path_buf();
        drop(copied);
        assert!(!work.exists());
    }
}

/// Prepare a request with the probe `probe` and no tool. The answer has the count of the copies that the
/// copier `copy` had to make, and the paths that the check of the audio read.
fn prepare_with(
    request: impl FnOnce(&Path) -> StartRecognitionRequest,
    probe: MediaProbe,
    cancel: bool,
    copy: impl Fn(&CopyRequest<'_>) -> Result<AudioCopy, CopyFailure> + Sync,
) -> (
    Result<PreparedAudio, ExportCommandError>,
    usize,
    Vec<PathBuf>,
) {
    let directory = TestDirectory::new();
    let source = source_in(&directory);
    let request = request(&source);
    let calls = Mutex::new(0);
    let read = Mutex::new(Vec::new());
    let stop = AtomicBool::new(false);
    let counted = |request: &CopyRequest<'_>| {
        *calls.lock().unwrap() += 1;
        stop.store(cancel, std::sync::atomic::Ordering::SeqCst);
        copy(request)
    };
    let prepared = prepare_recognition_with(
        AudioPreparation {
            scope: request.plan_scope(),
            copy_audio: Some(&counted),
            app_data_directory: &directory.path,
            cache_directory: &directory.path.join("cache"),
            cancel: &stop,
            preview_windows: &PreviewWindows::default(),
            stage: &PreparationStageCell::default(),
            graph_file: &slash_graph_file,
            front_graph: &no_front_graphs,
        },
        |_| {
            Ok(FfmpegPaths {
                ffmpeg: directory.path.join("ffmpeg"),
                ffprobe: directory.path.join("ffprobe"),
                origin: ExecutableOrigin::Path,
            })
        },
        move |_, _, _| Ok(probe.clone()),
        first_packet_unread,
        sample_rate_not_read,
        |ffprobe, path, request, cancel| {
            read.lock().unwrap().push(path.to_path_buf());
            no_audio_gaps(ffprobe, path, request, cancel)
        },
    );
    let calls = calls.into_inner().unwrap();
    (prepared, calls, read.into_inner().unwrap())
}

fn video_request(path: &Path) -> StartRecognitionRequest {
    request_of(path, Engine::FunAsrNano)
}

/// The probe of an MP4 with audio that a copy keeps.
fn mp4_probe() -> MediaProbe {
    let mut probe = sample_probe_with_a_missed_audio_start();
    probe.audio.as_mut().unwrap().time_base = crate::time::Rational::new(1, 48_000);
    probe
}

/// The probe of an FLV with audio.
fn flv_probe() -> MediaProbe {
    MediaProbe {
        format_names: vec!["flv".to_owned()],
        ..mp4_probe()
    }
}

#[test]
fn the_check_and_the_command_read_the_copy_in_place_of_the_source() {
    let (prepared, calls, read) = prepare_with(video_request, mp4_probe(), false, |request| {
        assert_eq!(request.size, None);
        // The later steps find space also when the copies fill the disk.
        let reserve = request.target.with_file_name("reserve");
        assert_eq!(fs::metadata(reserve).unwrap().len(), 1024 * 1024);
        let mut probe = request.probe.clone();
        probe.audio.as_mut().unwrap().index = 7;
        let path = request.target.with_extension("mov");
        fs::write(&path, b"the copy").unwrap();
        Ok(AudioCopy { path, probe })
    });
    let prepared = prepared.unwrap();
    assert_eq!(calls, 1);
    let copied = &prepared.copies[0];
    assert_eq!(copied.copy_stream, 7);
    assert_ne!(copied.probe.audio.as_ref().unwrap().index, 7);
    assert_eq!(copied.copy.parent(), Some(prepared.work.path()));
    assert!(!prepared.work.path().join("reserve").exists());
    assert_eq!(read, std::slice::from_ref(&copied.copy));
    let arguments = prepared.arguments.as_ref().unwrap();
    let inputs: Vec<&str> = arguments
        .windows(2)
        .filter(|pair| pair[0] == "-i")
        .map(|pair| pair[1].as_str())
        .collect();
    assert!(inputs.contains(&text(&copied.copy)), "{inputs:?}");
    assert!(!arguments.iter().any(|text| text.contains("source.mp4")));
}

#[test]
fn a_refused_copy_leaves_the_two_reads_of_the_source() {
    let (prepared, calls, read) = prepare_with(video_request, mp4_probe(), false, |_| {
        Err(CopyFailure::Refused("the test refused it".to_owned()))
    });
    let prepared = prepared.unwrap();
    assert_eq!(calls, 1);
    assert!(prepared.copies.is_empty());
    assert!(read[0].ends_with("source.mp4"), "{read:?}");
    let arguments = prepared.arguments.as_ref().unwrap();
    assert!(arguments.iter().any(|text| text.ends_with("source.mp4")));
}

#[test]
fn a_cancel_during_the_copy_ends_the_preparation_as_canceled() {
    let failures: [fn() -> CopyFailure; 2] = [
        || CopyFailure::Canceled,
        // An error that the cancel caused does not start the two reads.
        || CopyFailure::Refused("ffmpeg was killed".to_owned()),
    ];
    for failure in failures {
        let probe = mp4_probe();
        let (prepared, calls, read) = prepare_with(video_request, probe, true, |_| Err(failure()));
        assert_eq!(prepared.unwrap_err().code, ExportErrorCode::Canceled);
        assert_eq!((calls, read.len()), (1, 0));
    }
}

#[test]
fn an_audio_source_and_an_flv_that_needs_a_seek_are_not_copied() {
    let never = |_: &CopyRequest<'_>| panic!("no copy");
    let (prepared, ..) = prepare_with(audio_request_of, audio_probe(), false, never);
    assert!(prepared.unwrap().copies.is_empty());

    let refused = |_: &CopyRequest<'_>| Err(CopyFailure::Refused("counted".to_owned()));
    let late = |seconds: i64| {
        move |path: &Path| {
            let mut request = video_request(path);
            request.pieces[0].in_pts = Pts::new(seconds * 90_000);
            request.pieces[0].out_pts = Pts::new((seconds + 1) * 90_000);
            request
        }
    };
    // The first second needs no seek, and a piece at one minute does. Another container has an index.
    let mp4 = mp4_probe();
    assert_eq!(prepare_with(late(0), flv_probe(), false, refused).1, 1);
    assert_eq!(prepare_with(late(60), flv_probe(), false, refused).1, 0);
    assert_eq!(prepare_with(late(60), mp4, false, refused).1, 1);
}

/// The key of the envelope of the source of `request`, as the command of ADR 056 makes it.
fn key_of(tools: &Tools, request: &StartRecognitionRequest) -> (EnvelopeKey, MediaProbe) {
    let source = &request.sources[0];
    let probe = ffmpeg::probe_media(&tools.1, Path::new(&source.path)).unwrap();
    let revision = source.expected_revision.unwrap();
    let key = EnvelopeKey {
        revision: Revision {
            path: source.path.clone(),
            size: revision.size,
            mtime: revision.mtime,
        },
        audio_stream_index: probe.audio.as_ref().unwrap().index,
        origin_pts: probe.video_start_pts.unwrap(),
        time_base: probe.video_time_base,
    };
    (key, probe)
}

struct NoPage;

impl WaveformSink for NoPage {
    fn buckets(&self, _: u64, _: &[u8]) -> bool {
        true
    }

    fn progress(&self, _: &waveform::job::Progress) -> bool {
        true
    }

    fn end(&self, _: &EnvelopeEnd) {}
}

/// The envelope that the job of ADR 056 makes from the source itself.
fn envelope_of_the_source(
    tools: &Tools,
    request: &StartRecognitionRequest,
    root: &Path,
) -> Option<CachedEnvelope> {
    let (key, probe) = key_of(tools, request);
    let jobs = WaveformJobs::default();
    let handle = jobs.begin(1).unwrap();
    waveform::job::run(
        &jobs,
        handle,
        JobRequest {
            ffmpeg: tools.0.clone(),
            path: PathBuf::from(&key.revision.path),
            flv: probe.format_names.iter().any(|name| name == "flv"),
            audio_stream_index: key.audio_stream_index,
            origin: origin_samples(key.origin_pts, key.time_base).unwrap(),
            duration_seconds: probe.approximate_duration_seconds,
            total_bytes: key.revision.size,
            cache_root: Some(root.to_path_buf()),
            cache_key: key.clone(),
            still_same: Box::new(|| true),
        },
        Arc::new(NoPage),
    );
    cache::read(root, &key)
}

/// Prepare `request` with a copy, and run a recognition that ends with `finished` and makes the
/// envelopes in `root`.
fn recognize_beside(
    tools: &Tools,
    directory: &TestDirectory,
    request: &StartRecognitionRequest,
    root: &Path,
    finished: bool,
) {
    let prepared = prepare_real(tools, directory, request, Some(&copy_audio)).unwrap();
    assert_eq!(prepared.copies.len(), 1);
    let jobs = RecognitionJobs::default();
    let handle = jobs.begin(1).unwrap();
    run_beside(
        &handle,
        envelopes_of(&prepared.ffmpeg, &prepared.copies),
        Some(root.to_path_buf()),
        |&finished| finished,
        || finished,
    );
}

#[test]
fn a_recognition_leaves_the_envelope_that_the_source_itself_gives() {
    let Some(tools) = real_tools() else { return };
    for name in SOURCES {
        let directory = TestDirectory::new();
        let source = write_source(&tools, &directory, name);
        let request = whole_request(&tools, &source);
        let direct = directory.path.join("direct");
        let wanted = envelope_of_the_source(&tools, &request, &direct);

        let root = directory.path.join("beside");
        recognize_beside(&tools, &directory, &request, &root, true);
        let found = cache::read(&root, &key_of(&tools, &request).0);
        // The cache takes no envelope of a file that changes its audio format, because its times are not
        // certain (ADR 056).
        assert_eq!(wanted.is_none(), name == "changed.ts", "{name}");
        assert!(wanted
            .as_ref()
            .is_none_or(|wanted| wanted.bucket_count() > 500));
        assert!(found == wanted, "{name}: the envelope differs");
    }
}

#[test]
fn a_recording_that_grew_gets_a_copy_of_its_import_and_no_envelope() {
    let Some(tools) = real_tools() else { return };
    let directory = TestDirectory::new();
    let source = directory.path.join("source.flv");
    write_media(&tools.0, &source);
    let whole = fs::read(&source).unwrap();
    fs::write(&source, &whole[..whole.len() * 2 / 3]).unwrap();
    let request = whole_request(&tools, &source);
    let (key, _) = key_of(&tools, &request);
    growth::remember(&key.revision, &source);
    let wanted = wav_of(&prepare_real(&tools, &directory, &request, Some(&copy_audio)).unwrap());

    fs::write(&source, &whole).unwrap();
    let prepared = prepare_real(&tools, &directory, &request, Some(&copy_audio)).unwrap();
    assert_eq!(prepared.copies.len(), 1);
    assert!(wav_of(&prepared) == wanted, "the audio differs");
    // The probe has the length of the file now, and the envelope needs the one of the import.
    let root = directory.path.join("root");
    let envelopes = envelopes_of(&prepared.ffmpeg, &prepared.copies);
    assert_eq!(envelopes.len(), 1);
    let handle = RecognitionJobs::default().begin(1).unwrap();
    run_beside(&handle, envelopes, Some(root.clone()), |()| true, || ());
    assert_eq!(cache::read(&root, &key), None);
}

#[test]
fn a_relative_path_of_a_source_is_refused_as_without_a_copy() {
    let never = |_: &CopyRequest<'_>| panic!("no copy");
    let relative = |_: &Path| video_request(Path::new("Cargo.toml"));
    let (prepared, ..) = prepare_with(relative, mp4_probe(), false, never);
    assert_eq!(
        prepared.unwrap_err().code,
        ExportErrorCode::SourcePathInvalid
    );
}

#[test]
fn a_source_that_changed_gets_no_envelope() {
    let Some(tools) = real_tools() else { return };
    let directory = TestDirectory::new();
    let source = directory.path.join("source.mkv");
    write_media(&tools.0, &source);
    let request = whole_request(&tools, &source);
    let (key, _) = key_of(&tools, &request);
    let prepared = prepare_real(&tools, &directory, &request, Some(&copy_audio)).unwrap();
    let mut bytes = fs::read(&source).unwrap();
    bytes.push(0);
    fs::write(&source, bytes).unwrap();
    let jobs = RecognitionJobs::default();
    let handle = jobs.begin(1).unwrap();
    let root = directory.path.join("root");
    let envelopes = envelopes_of(&prepared.ffmpeg, &prepared.copies);
    assert_eq!(envelopes.len(), 1);
    run_beside(&handle, envelopes, Some(root.clone()), |()| true, || ());
    assert_eq!(cache::read(&root, &key), None);
}
