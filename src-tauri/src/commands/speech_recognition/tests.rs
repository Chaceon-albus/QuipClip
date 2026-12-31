use super::*;
use crate::commands::export::tests::audio_source::audio_probe;
use crate::commands::export::tests::{
    check_in_two_steps, check_until_stopped, each_report, first_packet_unread, no_audio_gaps,
    no_front_graphs, sample_preset, sample_probe_with_a_missed_audio_start, sample_rate_not_read,
    slash_graph_file, TestDirectory,
};
use crate::ffmpeg::export::front_graph::probe_front_graphs;
use crate::ffmpeg::export::graph_file::AUDIO_GRAPH_FILE;
use crate::ffmpeg::ExecutableOrigin;
use crate::speech::apple::probe::{LocaleState, ProbeReport};
use crate::speech::model::completion::write_completion;
use crate::speech::model::lock::LockError;
use crate::speech::model::test_support::{model, MODEL_BYTES, VAD_BYTES};
use crate::speech::model::ModelPaths;
use crate::speech::recognition::job::{EndStatus, PreparingStep, Recognized};
use crate::time::Pts;
use std::fs;
use std::sync::mpsc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

mod copies;

/// A request for one second of the source `path`, with a preset whose gain is -1.0 dB.
fn request_of(path: &Path, engine: Engine) -> StartRecognitionRequest {
    let mut preset = sample_preset("active");
    preset.audio_gain_tenths_db = -10;
    StartRecognitionRequest {
        sources: vec![ExportSourceWire {
            id: "source".to_owned(),
            path: path.to_string_lossy().into_owned(),
            expected_revision: None,
            audio_stream: None,
            audio_only: false,
        }],
        pieces: vec![ExportPieceWire {
            source_id: "source".to_owned(),
            in_pts: Pts::new(0),
            out_pts: Pts::new(90_000),
        }],
        segment_count: 1,
        preset,
        streams: ExportStreams::VideoAndAudio,
        engine,
        language: Language::Zh,
        sequence: 1,
        local_only: false,
    }
}

#[test]
fn the_request_names_its_engine_its_language_and_its_number() {
    let request = request_of(Path::new("/media/a.mp4"), Engine::FunAsrNano);
    let value = serde_json::json!({
        "sources": [{ "id": "source", "path": "/media/a.mp4" }],
        "pieces": [{ "sourceId": "source", "inPts": "0", "outPts": "90000" }],
        "segmentCount": 1,
        "preset": serde_json::to_value(&request.preset).unwrap(),
        "streams": "videoAndAudio",
        "engine": "appleSpeech",
        "language": "ja",
        "sequence": 7,
    });
    let parsed = parse_request(Some(value.clone())).unwrap();
    assert_eq!(parsed.engine, Engine::AppleSpeech);
    assert_eq!(parsed.language, Language::Ja);
    assert_eq!(parsed.sequence, 7);
    // Only a request that says so forbids a download.
    assert!(!parsed.local_only);
    let mut local = value.clone();
    local["localOnly"] = serde_json::json!(true);
    assert!(parse_request(Some(local)).unwrap().local_only);
    let refused = |value: serde_json::Value| {
        let error = parse_request(Some(value)).unwrap_err();
        assert_eq!(error.code, RecognitionErrorCode::InvalidRequest);
        assert!(error.detail.is_some());
    };
    for (key, wrong) in [
        ("engine", serde_json::json!("whisper")),
        ("language", serde_json::json!("fr")),
        ("language", serde_json::json!("zh-CN")),
        ("outputPath", serde_json::json!("/out.mp4")),
        ("audioMode", serde_json::json!("encode")),
        ("sequence", serde_json::json!(-1)),
        ("localOnly", serde_json::json!("yes")),
    ] {
        let mut changed = value.clone();
        changed[key] = wrong;
        refused(changed);
    }
    for key in ["engine", "language", "sequence"] {
        let mut without = value.clone();
        without.as_object_mut().unwrap().remove(key);
        refused(without);
    }
    refused(serde_json::json!("a request"));
    assert_eq!(
        parse_request(None).unwrap_err().code,
        RecognitionErrorCode::InvalidRequest
    );
}

#[test]
fn a_request_of_other_streams_or_with_an_invalid_preset_is_refused_at_once() {
    let path = PathBuf::from("/media/a.mp4");
    assert!(check_request(&request_of(&path, Engine::AppleSpeech)).is_ok());
    // The sources decide the streams: an audio source has no video (ADR 109).
    for audio_only in [false, true] {
        let mut request = request_of(&path, Engine::AppleSpeech);
        request.sources[0].audio_only = audio_only;
        for streams in [
            ExportStreams::VideoAndAudio,
            ExportStreams::AudioOnly,
            ExportStreams::VideoOnly,
        ] {
            request.streams = streams;
            let checked = check_request(&request);
            if streams == recognition_streams(&request.sources) {
                assert_eq!(checked, Ok(()));
                assert_eq!(streams.writes_video(), !audio_only);
                assert_eq!(request.plan_scope().streams, streams);
            } else {
                let error = checked.unwrap_err();
                assert_eq!(error.code, RecognitionErrorCode::InvalidRequest);
                assert!(error.detail.is_some());
            }
        }
    }
    let mut invalid = request_of(&path, Engine::AppleSpeech);
    invalid.preset.audio_gain_tenths_db = 1_000;
    let error = check_request(&invalid).unwrap_err();
    assert_eq!(error.code, RecognitionErrorCode::InvalidRequest);
    assert!(error.detail.is_some());
    // The recognition encodes with a gain of 0, as the measurement does.
    let request = request_of(&path, Engine::AppleSpeech);
    let scope = request.plan_scope();
    assert_eq!(scope.audio_mode, ExportAudioMode::Encode);
    assert_eq!(scope.adjusted_audio_gain_tenths_db, Some(0));
}

#[test]
fn each_request_on_another_target_is_unsupported() {
    assert_eq!(
        check_target(false),
        Err(refusal(RecognitionErrorCode::UnsupportedTarget))
    );
    assert_eq!(check_target(true), Ok(()));
    assert_eq!(
        serde_json::to_value(refusal(RecognitionErrorCode::UnsupportedTarget)).unwrap(),
        serde_json::json!({ "code": "unsupportedTarget" })
    );
}

/// A test model, installed in `local` when `installed` is true.
fn model_in(local: &TestDirectory, installed: bool) -> (Model, ModelPaths) {
    let model = model("https://example.test");
    let paths = ModelPaths::new(&local.path, &model);
    if installed {
        fs::create_dir_all(paths.directory()).unwrap();
        fs::write(paths.file(&model.files.model), MODEL_BYTES).unwrap();
        fs::write(paths.file(&model.files.vad), VAD_BYTES).unwrap();
        write_completion(&paths, &model).unwrap();
    }
    (model, paths)
}

fn environment<'a>(model: Option<&'a Model>, local: Option<&TestDirectory>) -> Environment<'a> {
    Environment {
        apple_supported: true,
        version: Some(MacosVersion {
            major: 26,
            minor: 0,
            patch: 0,
        }),
        last_probe: Some(ProbeOutcome::Report(ProbeReport {
            available: true,
            locales: [LocaleState {
                supported: true,
                installed: false,
            }; 3],
        })),
        model,
        local_data: local.map(|local| local.path.clone()),
    }
}

fn refused_with(result: Result<Admitted, RecognitionError>) -> RecognitionError {
    match result {
        Ok(_) => panic!("the request was admitted"),
        Err(error) => error,
    }
}

#[test]
fn the_slot_refuses_as_it_refuses_a_measurement() {
    let jobs = RecognitionJobs::default();
    let request = request_of(Path::new("/media/a.mp4"), Engine::AppleSpeech);
    let running = admit(&jobs, &request, &environment(None, None)).unwrap();
    assert!(running.lock.is_none());
    assert_eq!(
        refused_with(admit(&jobs, &request, &environment(None, None))).code,
        RecognitionErrorCode::Busy
    );
    jobs.finish(running.handle.id);
    jobs.cancel_all(10);
    assert_eq!(
        refused_with(admit(&jobs, &request, &environment(None, None))).code,
        RecognitionErrorCode::Superseded
    );
    jobs.close_for_exit();
    let mut later = request.clone();
    later.sequence = 20;
    assert_eq!(
        refused_with(admit(&jobs, &later, &environment(None, None))).code,
        RecognitionErrorCode::Closed
    );
}

#[test]
fn a_request_that_allows_no_download_gives_an_apple_worker_that_downloads_nothing() {
    let jobs = RecognitionJobs::default();
    for local_only in [false, true] {
        let mut request = request_of(Path::new("/media/a.mp4"), Engine::AppleSpeech);
        request.local_only = local_only;
        let admitted = admit(&jobs, &request, &environment(None, None)).unwrap();
        assert_eq!(
            admitted.worker,
            Worker::AppleSpeech {
                language: Language::Zh,
                local_only,
            }
        );
        jobs.finish(admitted.handle.id);
    }
}

#[test]
fn an_engine_that_is_not_available_is_refused_and_frees_the_slot() {
    let jobs = RecognitionJobs::default();
    let local = TestDirectory::new();
    let (model, _) = model_in(&local, false);
    let apple = request_of(Path::new("/media/a.mp4"), Engine::AppleSpeech);
    let fun = request_of(Path::new("/media/a.mp4"), Engine::FunAsrNano);
    let mut no_probe = environment(Some(&model), Some(&local));
    no_probe.last_probe = None;
    // Windows has no Apple worker and no version of macOS (ADR 092).
    let mut windows = environment(Some(&model), Some(&local));
    windows.apple_supported = false;
    windows.version = None;
    windows.last_probe = None;
    for (request, environment, detail) in [
        (&apple, no_probe, "no probe of the Apple worker ended"),
        (
            &apple,
            windows,
            "this system does not have the engine appleSpeech",
        ),
        (
            &fun,
            environment(None, Some(&local)),
            "this build names no model of the engine",
        ),
        (
            &fun,
            environment(Some(&model), None),
            "the folder of the local data of the application is not known",
        ),
        (
            &fun,
            environment(Some(&model), Some(&local)),
            "the model is not installed",
        ),
    ] {
        let error = refused_with(admit(&jobs, request, &environment));
        assert_eq!(
            error,
            RecognitionError {
                code: RecognitionErrorCode::EngineUnavailable,
                detail: Some(detail.to_owned()),
            }
        );
        // The slot is free.
        let handle = jobs.begin(1).unwrap();
        jobs.finish(handle.id);
    }
}

#[test]
fn fun_asr_nano_holds_a_shared_lock_from_its_start() {
    let jobs = RecognitionJobs::default();
    let local = TestDirectory::new();
    let (model, paths) = model_in(&local, true);
    let request = request_of(Path::new("/media/a.mp4"), Engine::FunAsrNano);
    // The engine needs nothing of macOS: it is available also where `appleSpeech` is not, as on
    // Windows (ADR 092).
    let mut environment = environment(Some(&model), Some(&local));
    environment.apple_supported = false;
    environment.version = None;
    environment.last_probe = None;
    let admitted = admit(&jobs, &request, &environment).unwrap();
    assert_eq!(
        admitted.worker,
        Worker::FunAsrNano {
            model: paths.file(&model.files.model),
            vad: paths.file(&model.files.vad),
            language: Language::Zh,
        }
    );
    // An install or a removal cannot start while the recognition runs.
    assert!(matches!(ModelLock::exclusive(&paths), Err(LockError::Busy)));
    drop(admitted.lock);
    assert!(ModelLock::exclusive(&paths).is_ok());
}

#[test]
fn an_exclusive_lock_of_the_model_makes_the_start_busy_and_frees_the_slot() {
    // A removal, an install, or the cleanup at the start of another QuipClip process.
    let jobs = RecognitionJobs::default();
    let local = TestDirectory::new();
    let (model, paths) = model_in(&local, true);
    let removal = ModelLock::exclusive(&paths).unwrap();
    let request = request_of(Path::new("/media/a.mp4"), Engine::FunAsrNano);
    let error = refused_with(admit(
        &jobs,
        &request,
        &environment(Some(&model), Some(&local)),
    ));
    assert_eq!(
        error,
        RecognitionError {
            code: RecognitionErrorCode::Busy,
            detail: Some("another task holds the model".to_owned()),
        }
    );
    let handle = jobs.begin(2).unwrap();
    jobs.finish(handle.id);
    drop(removal);
}

#[test]
fn a_model_that_a_removal_took_before_the_lock_is_not_available_and_its_lock_is_free() {
    // A removal deletes the completion file first: the files stay, and the model is no longer
    // available. The start takes the lock, checks again, and refuses.
    let jobs = RecognitionJobs::default();
    let local = TestDirectory::new();
    let (model, paths) = model_in(&local, true);
    fs::remove_file(paths.completion()).unwrap();
    let request = request_of(Path::new("/media/a.mp4"), Engine::FunAsrNano);
    let error = refused_with(admit(
        &jobs,
        &request,
        &environment(Some(&model), Some(&local)),
    ));
    assert_eq!(
        error,
        RecognitionError {
            code: RecognitionErrorCode::EngineUnavailable,
            detail: Some("the model is incomplete".to_owned()),
        }
    );
    assert!(ModelLock::exclusive(&paths).is_ok());
    let handle = jobs.begin(2).unwrap();
    jobs.finish(handle.id);
}

/// A sink that keeps each message, and runs `on_end` when the end comes.
struct Recorder {
    progress: Mutex<Vec<Progress>>,
    ends: mpsc::Sender<EndMessage>,
    on_end: Box<dyn Fn() + Send + Sync>,
}

impl RecognitionSink for Recorder {
    fn preparing(&self, _: &Preparing) -> bool {
        true
    }

    fn progress(&self, progress: &Progress) -> bool {
        self.progress.lock().unwrap().push(*progress);
        true
    }

    fn end(&self, message: &EndMessage) {
        (self.on_end)();
        let _ = self.ends.send(message.clone());
    }
}

/// Run `recognize` as the job of a recognition of `jobs`, with the shared lock of `paths`, and
/// give the end message and what the sink found free when the end came: the slot, and the model.
fn end_of(
    recognize: impl FnOnce(&JobHandle) -> EndMessage + Send + 'static,
) -> (EndMessage, bool, bool) {
    end_with(system_thread, false, recognize)
}

/// [`end_of`], with the threads of `start`, and with a cancel before the start when `cancel` is
/// true.
fn end_with(
    start: StartJobThread,
    cancel: bool,
    recognize: impl FnOnce(&JobHandle) -> EndMessage + Send + 'static,
) -> (EndMessage, bool, bool) {
    let local = TestDirectory::new();
    let (_, paths) = model_in(&local, true);
    let jobs = Arc::new(RecognitionJobs::default());
    let handle = jobs.begin(1).unwrap();
    if cancel {
        handle.signal();
    }
    let lock = ModelLock::shared(&paths).unwrap();
    let free = Arc::new(Mutex::new((false, false)));
    let (ends, received) = mpsc::channel();
    let sink = Recorder {
        progress: Mutex::new(Vec::new()),
        ends,
        on_end: {
            let jobs = Arc::clone(&jobs);
            let free = Arc::clone(&free);
            let paths = paths.clone();
            Box::new(move || {
                let slot = jobs.begin(2).map(|handle| jobs.finish(handle.id)).is_ok();
                let model = ModelLock::exclusive(&paths).is_ok();
                *free.lock().unwrap() = (slot, model);
            })
        },
    };
    spawn_recognition(
        start,
        Arc::clone(&jobs),
        handle,
        Some(lock),
        Arc::new(sink),
        move |handle, _, _| recognize(handle),
    );
    let end = received.recv_timeout(Duration::from_secs(10)).unwrap();
    // One end message only.
    assert!(received.recv_timeout(Duration::from_millis(200)).is_err());
    let (slot, model) = *free.lock().unwrap();
    (end, slot, model)
}

fn finished() -> EndMessage {
    EndMessage::finished(Recognized {
        cues: Vec::new(),
        starts: vec![0.0],
        length_seconds: 1.0,
    })
}

#[cfg(unix)]
#[test]
fn the_job_thread_reaps_after_the_end_each_process_that_no_thread_reaps() {
    let mut command = crate::procutil::command_without_console("/bin/sleep");
    let child = crate::procutil::spawn(command.arg("30")).unwrap();
    let child = Arc::new(Mutex::new(child));
    let held = held();
    let unreaped = Arc::clone(&held.unreaped);
    unreaped.lock().unwrap().push(Arc::clone(&child));
    let started = Instant::now();
    held.after_end();
    // The kill and the reap, not the 30 s of the process.
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(unreaped.lock().unwrap().is_empty());
    assert!(child.lock().unwrap().try_wait().unwrap().is_some());
}

#[test]
fn the_end_goes_once_after_the_slot_and_then_the_lock_are_free() {
    let (end, slot, model) = end_of(|_| finished());
    assert_eq!(end.status, EndStatus::Finished);
    assert!(slot, "the slot was held when the end came");
    assert!(model, "the lock was held when the end came");
}

#[test]
fn a_cancel_before_the_last_read_wins_and_a_panic_fails() {
    let (end, slot, model) = end_of(|handle| {
        handle.signal();
        finished()
    });
    assert_eq!(end, EndMessage::canceled());
    assert!(slot && model);
    let (end, slot, model) = end_of(|_| panic!("the job broke"));
    assert_eq!(
        end,
        EndMessage::failed(
            EndCode::Preparation(ExportErrorCode::CommandExecutionFailed),
            Some("the job broke".to_owned())
        )
    );
    assert!(slot && model);
}

#[test]
fn a_refused_thread_ends_the_recognition_canceled_after_a_cancel() {
    use crate::commands::audio_job::tests::refused;
    let recognize = |_: &JobHandle| -> EndMessage { unreachable!("no thread") };
    let (end, slot, model) = end_with(refused, false, recognize);
    assert_eq!(
        end,
        EndMessage::failed(
            EndCode::Preparation(ExportErrorCode::CommandExecutionFailed),
            Some("no thread".to_owned())
        )
    );
    assert!(slot && model);
    let (end, slot, model) = end_with(refused, true, recognize);
    assert_eq!(end, EndMessage::canceled());
    assert!(slot && model);
}

/// A source file in its own folder of `directory`.
fn source_in(directory: &TestDirectory) -> PathBuf {
    let media = directory.path.join("media");
    fs::create_dir_all(&media).unwrap();
    let source = media.join("source.mp4");
    fs::write(&source, b"media").unwrap();
    source
}

/// Prepare `request` against the probe `probe`, with injected reads and no `ffmpeg`.
fn prepare(
    directory: &TestDirectory,
    request: &StartRecognitionRequest,
    probe: MediaProbe,
) -> Result<PreparedAudio, ExportCommandError> {
    prepare_recognition_with(
        AudioPreparation {
            scope: request.plan_scope(),
            copy_audio: None,
            app_data_directory: &directory.path,
            cache_directory: &directory.path.join("cache"),
            cancel: &AtomicBool::new(false),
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
        no_audio_gaps,
    )
}

fn held() -> Held {
    Held {
        lock: None,
        unreaped: Unreaped::default(),
        hooks: Hooks::system(),
    }
}

/// A sink that keeps each message of the preparation, and tells whether the page is there.
struct Preparations {
    messages: Mutex<Vec<Preparing>>,
    page: bool,
}

impl Preparations {
    fn with_page(page: bool) -> Self {
        Self {
            messages: Mutex::default(),
            page,
        }
    }
}

impl RecognitionSink for Preparations {
    fn preparing(&self, preparing: &Preparing) -> bool {
        self.messages.lock().unwrap().push(*preparing);
        self.page
    }

    fn progress(&self, _: &Progress) -> bool {
        unreachable!("the preparation sends no progress of the run")
    }

    fn end(&self, _: &EndMessage) {}
}

#[test]
fn a_recognition_sends_the_check_of_the_audio_in_seconds() {
    let jobs = RecognitionJobs::default();
    let handle = jobs.begin(1).unwrap();
    let sink = Preparations::with_page(true);
    let prepared = prepare_and_report(&handle, &sink, each_report(), check_in_two_steps);
    assert!(prepared.is_ok(), "{prepared:?}");
    let preparing = |done_seconds| Preparing {
        step: PreparingStep::CheckingAudio,
        done_seconds,
        total_seconds: 10.0,
    };
    assert_eq!(
        *sink.messages.lock().unwrap(),
        [preparing(0.0), preparing(4.0), preparing(10.0)]
    );
    assert!(!handle.is_canceled());
}

#[test]
fn a_page_that_is_gone_during_the_check_of_the_audio_cancels_the_recognition() {
    let jobs = RecognitionJobs::default();
    let handle = jobs.begin(1).unwrap();
    let sink = Preparations::with_page(false);
    let error = prepare_and_report(&handle, &sink, each_report(), check_until_stopped).unwrap_err();
    assert_eq!(error.code, ExportErrorCode::Canceled);
    assert!(handle.is_canceled());
    assert_eq!(sink.messages.lock().unwrap().len(), 1);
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

fn never(
    _: &JobHandle,
    _: RunRequest<'_>,
    _: &Arc<Hooks>,
    _: &Unreaped,
    _: &dyn RecognitionSink,
) -> RunOutcome {
    panic!("the run must not start")
}

fn no_worker() -> io::Result<Command> {
    panic!("the worker must not be looked up")
}

#[test]
fn the_audio_process_converts_to_16000_hz_with_no_gain() {
    let directory = TestDirectory::new();
    let source = source_in(&directory);
    let request = request_of(&source, Engine::FunAsrNano);
    let prepared = prepare(
        &directory,
        &request,
        sample_probe_with_a_missed_audio_start(),
    )
    .unwrap();
    let arguments = prepared.arguments.as_ref().unwrap();
    // The WAV output on stdout, at 16000 Hz, and the stand-in video to the `null` muxer.
    assert!(
        arguments
            .windows(7)
            .any(|window| window == ["-c:a", "pcm_f32le", "-ar", "16000", "-f", "wav", "pipe:1"]),
        "{arguments:?}"
    );
    assert!(arguments.windows(2).any(|pair| pair == ["-map", "[pv]"]));
    assert!(!arguments.iter().any(|argument| argument == "-ac"));
    let graph = fs::read_to_string(prepared.work.file_path(AUDIO_GRAPH_FILE)).unwrap();
    assert!(!graph.contains("volume="), "{graph}");
    // The preset of the test asks for stereo.
    let audio = prepared.plan.audio.as_ref().unwrap();
    assert_eq!(audio.channel_count, Some(2));
}

/// A request for one second of an audio source.
fn audio_request_of(path: &Path) -> StartRecognitionRequest {
    let mut request = request_of(path, Engine::FunAsrNano);
    request.sources[0].audio_only = true;
    request.pieces[0].out_pts = Pts::new(48_000);
    request.streams = ExportStreams::AudioOnly;
    request
}

#[test]
fn the_one_process_of_an_audio_source_converts_to_16000_hz_with_no_gain() {
    let directory = TestDirectory::new();
    let source = source_in(&directory);
    let request = audio_request_of(&source);
    let prepared = prepare(&directory, &request, audio_probe()).unwrap();
    let arguments = prepared.arguments.as_ref().unwrap();
    // The WAV output on stdout at 16000 Hz, and no video.
    assert!(
        arguments
            .windows(7)
            .any(|window| window == ["-c:a", "pcm_f32le", "-ar", "16000", "-f", "wav", "pipe:1"]),
        "{arguments:?}"
    );
    let maps = arguments.windows(2).filter(|pair| pair[0] == "-map");
    assert_eq!(maps.map(|pair| &pair[1]).collect::<Vec<_>>(), ["[a]"]);
    let graph = fs::read_to_string(prepared.work.file_path(AUDIO_GRAPH_FILE)).unwrap();
    assert!(!graph.contains("volume="), "{graph}");
    assert!(!graph.contains("color="), "{graph}");
    // The run gets the start of the piece.
    let jobs = RecognitionJobs::default();
    let handle = jobs.begin(1).unwrap();
    let end = finish_recognition(
        &handle,
        Ok(prepared),
        1,
        || Ok(command_without_console("worker")),
        &held(),
        &Quiet,
        |_, run, _, _, _| {
            assert_eq!(run.channels, Some(2));
            assert_eq!(run.starts.start_seconds(), [0.0]);
            assert_eq!(run.starts.expected_length().to_f64(), 1.0);
            RunOutcome::Failed(EndCode::Run(RunCode::ModelLoadFailed), None)
        },
    );
    assert_eq!(end.code, Some(EndCode::Run(RunCode::ModelLoadFailed)));
}

#[test]
fn a_mix_of_audio_and_video_sources_is_refused_by_the_preparation() {
    // One sequence has sources of one kind (ADR 109), so the page never asks for a mix.
    let directory = TestDirectory::new();
    let source = source_in(&directory);
    let mut request = audio_request_of(&source);
    request.sources.push(ExportSourceWire {
        id: "video".to_owned(),
        audio_only: false,
        ..request.sources[0].clone()
    });
    request.pieces.push(ExportPieceWire {
        source_id: "video".to_owned(),
        ..request.pieces[0].clone()
    });
    request.segment_count = 2;
    request.streams = ExportStreams::VideoAndAudio;
    assert_eq!(check_request(&request), Ok(()));
    let error = prepare(&directory, &request, audio_probe()).unwrap_err();
    assert_eq!(error.code, ExportErrorCode::InvalidSources);
}

#[test]
fn a_count_that_the_plan_does_not_give_or_that_a_wav_cannot_hold_checks_no_count() {
    assert_eq!(export_channels(Some(6)), Some(6));
    assert_eq!(export_channels(None), None);
    assert_eq!(export_channels(Some(70_000)), None);
}

#[cfg(unix)]
#[test]
fn a_source_preset_checks_the_count_of_the_plan_and_fails_a_wav_of_another_count() {
    use crate::settings::AudioChannels;
    use std::os::unix::fs::PermissionsExt;
    let directory = TestDirectory::new();
    let media = directory.path.join("media");
    fs::create_dir_all(&media).unwrap();
    let (mono_path, stereo_path) = (media.join("mono.mp4"), media.join("stereo.mp4"));
    fs::write(&mono_path, b"media").unwrap();
    fs::write(&stereo_path, b"media").unwrap();
    // A piece of a mono source and a piece of a stereo source, with the preset value `source`:
    // the plan names stereo, the layout of the widest source.
    let mut request = request_of(&mono_path, Engine::FunAsrNano);
    request.preset.audio_channels = AudioChannels::Source;
    request.sources.push(ExportSourceWire {
        id: "stereo".to_owned(),
        path: stereo_path.to_string_lossy().into_owned(),
        expected_revision: None,
        audio_stream: None,
        audio_only: false,
    });
    request.pieces.push(ExportPieceWire {
        source_id: "stereo".to_owned(),
        in_pts: Pts::new(0),
        out_pts: Pts::new(90_000),
    });
    request.segment_count = 2;
    let probe_of = |channels: u32, layout: &str| {
        let mut probe = sample_probe_with_a_missed_audio_start();
        let audio = probe.audio.as_mut().unwrap();
        audio.channels = Some(channels);
        audio.channel_layout = Some(layout.to_owned());
        probe
    };
    let (mono, stereo) = (probe_of(1, "mono"), probe_of(2, "stereo"));
    // A stand-in for FFmpeg that writes a WAV of one channel at 16000 Hz.
    let wav = directory.path.join("mono.wav");
    let mut bytes = crate::speech::recognition::job::wav_header(1, 16_000);
    bytes.extend(std::iter::repeat_n(0u8, 4 * 16_000));
    fs::write(&wav, bytes).unwrap();
    let ffmpeg = directory.path.join("ffmpeg");
    fs::write(
        &ffmpeg,
        format!("#!/bin/sh\nexec cat '{}'\n", wav.display()),
    )
    .unwrap();
    fs::set_permissions(&ffmpeg, fs::Permissions::from_mode(0o755)).unwrap();
    let prepared = prepare_recognition_with(
        AudioPreparation {
            scope: request.plan_scope(),
            copy_audio: None,
            app_data_directory: &directory.path,
            cache_directory: &directory.path.join("cache"),
            cancel: &AtomicBool::new(false),
            preview_windows: &PreviewWindows::default(),
            stage: &PreparationStageCell::default(),
            graph_file: &slash_graph_file,
            front_graph: &no_front_graphs,
        },
        |_| {
            Ok(FfmpegPaths {
                ffmpeg: ffmpeg.clone(),
                ffprobe: directory.path.join("ffprobe"),
                origin: ExecutableOrigin::Path,
            })
        },
        move |_, path, _| {
            Ok(if path.ends_with("mono.mp4") {
                mono.clone()
            } else {
                stereo.clone()
            })
        },
        first_packet_unread,
        sample_rate_not_read,
        no_audio_gaps,
    )
    .unwrap();
    let audio = prepared.plan.audio.as_ref().unwrap();
    assert_eq!(audio.output_channels, AudioChannels::Source);
    assert_eq!(audio.output_layout.as_deref(), Some("stereo"));
    assert_eq!(audio.channel_count, Some(2));
    let jobs = RecognitionJobs::default();
    let handle = jobs.begin(1).unwrap();
    let end = finish_recognition(
        &handle,
        Ok(prepared),
        2,
        || {
            let mut worker = command_without_console("/bin/sh");
            worker.args(["-c", r#"cat > /dev/null; echo '{"kind":"finished"}'"#]);
            Ok(worker)
        },
        &held(),
        &Quiet,
        job::run,
    );
    jobs.finish(handle.id);
    assert_eq!(
        end,
        EndMessage::failed(
            EndCode::Run(RunCode::AudioFailed),
            Some("the audio has 1 channels, not the 2 of the export".to_owned())
        )
    );
}

#[test]
fn the_end_message_follows_the_preparation_the_plan_and_the_run() {
    let directory = TestDirectory::new();
    let jobs = RecognitionJobs::default();
    let handle = jobs.begin(1).unwrap();
    let held = held();
    // A canceled preparation, and a failed one.
    let canceled = finish_recognition(
        &handle,
        Err(ExportCommandError::new(ExportErrorCode::Canceled)),
        1,
        no_worker,
        &held,
        &Quiet,
        never,
    );
    assert_eq!(canceled, EndMessage::canceled());
    let failed = finish_recognition(
        &handle,
        Err(ExportCommandError::with_detail(
            ExportErrorCode::SourceNotFound,
            "x",
        )),
        1,
        no_worker,
        &held,
        &Quiet,
        never,
    );
    assert_eq!(
        failed,
        EndMessage::failed(
            EndCode::Preparation(ExportErrorCode::SourceNotFound),
            Some("x".to_owned())
        )
    );
    // No piece reads an audio stream.
    let source = source_in(&directory);
    let request = request_of(&source, Engine::FunAsrNano);
    let mut silent = sample_probe_with_a_missed_audio_start();
    silent.audio.as_mut().unwrap().holds_no_packets = true;
    let end = finish_recognition(
        &handle,
        prepare(&directory, &request, silent),
        1,
        no_worker,
        &held,
        &Quiet,
        never,
    );
    assert_eq!(end.code, Some(EndCode::Run(RunCode::NoAudio)));
    // The same in an export of only audio, whose plan refuses it.
    let mut silent = audio_probe();
    silent.audio.as_mut().unwrap().holds_no_packets = true;
    let refused = prepare(&directory, &audio_request_of(&source), silent);
    let code = refused.as_ref().unwrap_err().code;
    assert_eq!(code, ExportErrorCode::SourceHasNoAudio);
    let silent = finish_recognition(&handle, refused, 1, no_worker, &held, &Quiet, never);
    assert_eq!(silent, end);
    // A plan whose pieces are not the pieces of the request.
    let end = finish_recognition(
        &handle,
        prepare(
            &directory,
            &request,
            sample_probe_with_a_missed_audio_start(),
        ),
        2,
        no_worker,
        &held,
        &Quiet,
        never,
    );
    assert_eq!(
        end.code,
        Some(EndCode::Preparation(
            ExportErrorCode::CommandExecutionFailed
        ))
    );
    // A worker that cannot be found.
    let end = finish_recognition(
        &handle,
        prepare(
            &directory,
            &request,
            sample_probe_with_a_missed_audio_start(),
        ),
        1,
        || Err(io::Error::from(io::ErrorKind::NotFound)),
        &held,
        &Quiet,
        never,
    );
    assert_eq!(end.code, Some(EndCode::Run(RunCode::WorkerStartFailed)));
    // A run: its request, and its outcome.
    let prepared = prepare(
        &directory,
        &request,
        sample_probe_with_a_missed_audio_start(),
    )
    .unwrap();
    let work = prepared.work.path().to_path_buf();
    let end = finish_recognition(
        &handle,
        Ok(prepared),
        1,
        || Ok(command_without_console("worker")),
        &held,
        &Quiet,
        |_, run, _, _, _| {
            assert_eq!(run.ffmpeg.get_current_dir(), Some(work.as_path()));
            assert_eq!(run.worker.get_program(), "worker");
            assert_eq!(run.channels, Some(2));
            assert_eq!(run.starts.starts().len(), 1);
            RunOutcome::Failed(
                EndCode::Run(RunCode::ModelLoadFailed),
                Some("the model".to_owned()),
            )
        },
    );
    assert_eq!(
        end,
        EndMessage::failed(
            EndCode::Run(RunCode::ModelLoadFailed),
            Some("the model".to_owned())
        )
    );
    // The work directory goes with the recognition.
    assert!(!work.exists());
}

/// The end of a recognition whose plan fails the rule of the starts with `error`.
fn timing_end_of(error: TimingError) -> EndMessage {
    starts_end(timing_failure(error))
}

#[test]
fn a_plan_that_the_starts_cannot_represent_is_an_invalid_segment() {
    assert_eq!(
        timing_end_of(TimingError::Overflow).code,
        Some(EndCode::Preparation(ExportErrorCode::InvalidSegment))
    );
    assert_eq!(
        timing_end_of(TimingError::FrameRate).code,
        Some(EndCode::Preparation(ExportErrorCode::InvalidSegment))
    );
    assert_eq!(
        timing_end_of(TimingError::NoAudio).code,
        Some(EndCode::Run(RunCode::NoAudio))
    );
    for error in [TimingError::NoVideo, TimingError::NoPieces] {
        assert_eq!(
            timing_end_of(error).code,
            Some(EndCode::Preparation(
                ExportErrorCode::CommandExecutionFailed
            ))
        );
    }
}

/// One real recognition of a short export of a real file, with each engine, through the real
/// preparation, FFmpeg and the real workers. It needs:
///
/// - `QUIPCLIP_FFMPEG`: an `ffmpeg` with an `ffprobe` beside it;
/// - `QUIPCLIP_SPEECH_MEDIA`: a file with video and speech, at least 70 s long, whose audio a copy keeps
///   (ADR 112), such as an MP4 with AAC;
/// - `QUIPCLIP_SPEECH_APP`: the executable of QuipClip, for the transcribe worker;
/// - `QUIPCLIP_SPEECH_MODELS`: a folder with the model and the VAD of Fun-ASR-Nano;
/// - `QUIPCLIP_SPEECH_APPLE`: the Apple worker (optional; without it, no Apple recognition);
/// - `QUIPCLIP_SPEECH_LANGUAGE`: `zh`, `en` or `ja` (optional, `zh` by default);
/// - `QUIPCLIP_SPEECH_PIECES`: the pieces of the export in whole seconds of the media, as
///   `start-end,start-end` (optional, `5-35,50-70` by default).
#[test]
#[ignore = "needs FFmpeg, the workers, the model and a media file; see the comment"]
fn a_real_recognition_with_each_engine() {
    let variable = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let ffmpeg = variable("QUIPCLIP_FFMPEG").expect("QUIPCLIP_FFMPEG");
    let ffprobe = ffmpeg.with_file_name("ffprobe");
    let media = variable("QUIPCLIP_SPEECH_MEDIA").expect("QUIPCLIP_SPEECH_MEDIA");
    let app = variable("QUIPCLIP_SPEECH_APP").expect("QUIPCLIP_SPEECH_APP");
    let models = variable("QUIPCLIP_SPEECH_MODELS").expect("QUIPCLIP_SPEECH_MODELS");
    let language = match std::env::var("QUIPCLIP_SPEECH_LANGUAGE").as_deref() {
        Ok("en") => Language::En,
        Ok("ja") => Language::Ja,
        _ => Language::Zh,
    };
    let manifest = manifest::fun_asr_nano().expect("the manifest of the build");
    let model = models.join(&manifest.files.model.name);
    let vad = models.join(&manifest.files.vad.name);
    // The command of `Worker::FunAsrNano`, with the executable of QuipClip in the place of the
    // executable of the tests.
    let transcribe: Box<dyn Fn() -> io::Result<Command>> = Box::new(move || {
        let mut command = command_without_console(&app);
        command
            .arg(speech::worker::ARGUMENT)
            .arg("--model")
            .arg(&model)
            .arg("--vad")
            .arg(&vad)
            .arg("--language")
            .arg(language.code());
        Ok(command)
    });
    let mut engines = vec![("funAsrNano", transcribe)];
    if let Some(apple) = variable("QUIPCLIP_SPEECH_APPLE") {
        engines.push((
            "appleSpeech",
            Box::new(move || {
                let mut command = command_without_console(&apple);
                command.arg(language.locale());
                Ok(command)
            }),
        ));
    }
    let probe = ffmpeg::probe_media(&ffprobe, &media).unwrap();
    let tb = probe.video_time_base;
    let at = |millis: i64| Pts::new(millis * tb.den() / (1_000 * tb.num()));
    let mut request = request_of(&media, Engine::FunAsrNano);
    request.preset.container = crate::settings::Container::Mkv;
    let pieces = std::env::var("QUIPCLIP_SPEECH_PIECES").unwrap_or_else(|_| "5-35,50-70".into());
    request.pieces = pieces
        .split(',')
        .map(|piece| {
            let (start, end) = piece.split_once('-').expect("start-end");
            let seconds = |text: &str| text.trim().parse::<i64>().expect("whole seconds");
            ExportPieceWire {
                source_id: "source".to_owned(),
                in_pts: at(seconds(start) * 1_000),
                out_pts: at(seconds(end) * 1_000),
            }
        })
        .collect();
    let count = request.pieces.len();
    request.segment_count = u32::try_from(count).unwrap();
    let directory = TestDirectory::new();
    for (name, worker) in engines {
        let jobs = RecognitionJobs::default();
        let handle = jobs.begin(1).unwrap();
        let (ends, _received) = mpsc::channel();
        let sink = Recorder {
            progress: Mutex::new(Vec::new()),
            ends,
            on_end: Box::new(|| {}),
        };
        let started = Instant::now();
        let prepared = prepare_recognition_with(
            AudioPreparation {
                scope: request.plan_scope(),
                copy_audio: Some(&|request| audio_copy::copy_audio(request, &handle)),
                app_data_directory: &directory.path.join("app"),
                cache_directory: &directory.path.join("cache"),
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &PreparationStageCell::default(),
                graph_file: &probe_graph_file_option,
                front_graph: &probe_front_graphs,
            },
            |_| {
                Ok(FfmpegPaths {
                    ffmpeg: ffmpeg.clone(),
                    ffprobe: ffprobe.clone(),
                    origin: ExecutableOrigin::Path,
                })
            },
            ffmpeg::probe_media_until_canceled,
            ffmpeg::probe_first_audio_packet,
            ffmpeg::probe_audio_sample_rate_at,
            ffmpeg::probe_audio_gaps,
        );
        println!("{name}: prepared in {:.2?}", started.elapsed());
        // The recognition reads the copy of the audio (ADR 112).
        assert_eq!(prepared.as_ref().unwrap().copies.len(), 1);
        let held = held();
        let end = finish_recognition(&handle, prepared, count, worker, &held, &sink, job::run);
        let elapsed = started.elapsed();
        jobs.finish(handle.id);
        println!("{name}: {:?} in {elapsed:.2?}", end.status);
        if let Some(detail) = &end.detail {
            println!("{name}: {detail}");
        }
        assert_eq!(end.status, EndStatus::Finished, "{name}: {end:?}");
        let cues = end.cues.as_ref().unwrap();
        println!(
            "{name}: {} cues, starts {:?}, length {:?} s, {} progress messages",
            cues.len(),
            end.starts,
            end.length_seconds,
            sink.progress.lock().unwrap().len()
        );
        for cue in cues.iter().take(4).chain(cues.iter().rev().take(2).rev()) {
            println!("{name}: {} → {} {}", cue.start_ms, cue.end_ms, cue.text);
        }
        assert!(!cues.is_empty());
        assert_eq!(end.starts.as_ref().unwrap().len(), count);
        // Both processes ended and were reaped.
        assert_eq!(handle.adopted(), 0);
        assert!(held.unreaped.lock().unwrap().is_empty());
    }
}
