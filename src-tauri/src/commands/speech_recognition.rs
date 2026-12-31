//! The commands of the recognition of speech (ADR 085, "The commands").
//!
//! The main window asks for the subtitles of one whole video, as one piece of an export with a
//! preset that the page fixes (ADR 091). The command takes any pieces and any valid preset.
//! [`start_speech_recognition`] checks the request, takes the one slot of the recognitions ([`RecognitionJobs`]), checks the
//! engine of the request ([`crate::speech::recognition::engine`]), and returns at once. The job
//! then prepares the audio as the measurement of loudness prepares it (ADR 061), on a helper
//! thread with the time limits of ADR 050 ([`prepare_on_helper`]), with the output option
//! `-ar 16000`. The preparation first copies the audio of a video into the work directory, so it reads
//! the source once ([`audio_copy`], ADR 112). The job runs the audio process of FFmpeg and the worker
//! ([`job::run`]), and beside them it makes the envelope of the copied audio ([`envelopes`]). The
//! progress and the end go to the page through the channel of the request.
//!
//! The start refuses a request, and holds no slot after the refusal:
//!
//! - `unsupportedTarget` on a target other than macOS and Windows, for each request, before it
//!   reads it;
//! - `invalidRequest` for a request of the wrong shape, an invalid preset, or streams other than
//!   those of [`recognition_streams`];
//! - `busy`, `superseded` and `closed` from the slot, as for the measurement;
//! - `busy` when another task holds the exclusive lock of the model of `funAsrNano`;
//! - `engineUnavailable` when the engine of the request is not available now
//!   ([`crate::speech::recognition::engine`]), as `appleSpeech` never is on Windows (ADR 092).
//!
//! The job ends `finished`, `canceled`, or `failed` with a code of the export preparation or a
//! code of the run ([`job::RunCode`]). A plan that the starts of the pieces cannot represent
//! (`TimingError::Overflow` and `TimingError::FrameRate`) gives `invalidSegment`, the code that
//! the preparation gives for a plan that it cannot represent. A plan with no piece that reads an
//! audio stream gives `noAudio`.
//!
//! A recognition with `funAsrNano` holds a shared lock of the model from its start to its end.
//! The job frees the slot, then the lock, and then sends its end ([`spawn_job`]). After the end,
//! the job thread reaps a killed process that no thread reaps ([`Unreaped`]).
//!
//! [`cancel_speech_recognition`] sends the kill and does not wait. A page load of the main window,
//! a close of the main window and the exit of the application cancel the running recognition
//! (`lib.rs`).

use self::envelopes::{envelopes_of, run_beside};
use super::audio_job::{
    parse_object, prepare_audio_with, spawn_job, system_thread, AudioPreparation, JobEnds, Kept,
    Places, PreparedAudio, StartJobThread,
};
use super::export::{
    discover_for_export, prepare_on_helper, validate_request_preset, ExportCommandError,
    ExportPieceWire, ExportSourceWire, PlanScope, PreparationLimits, PreparationStageCell,
};
use crate::ffmpeg::audio_copy;
use crate::ffmpeg::export::front_graph::probe_front_graphs;
use crate::ffmpeg::export::graph_file::probe_graph_file_option;
use crate::ffmpeg::export::{ExportAudioMode, ExportErrorCode, ExportPlan, ExportStreams};
use crate::ffmpeg::preview::PreviewWindows;
use crate::ffmpeg::waveform::registry::{JobHandle, Refusal};
use crate::ffmpeg::{
    self, AudioCheckProgress, AudioFrames, AudioGapRead, FfmpegPaths, FirstAudioPacket,
    LocateError, MediaProbe, ProbeError,
};
use crate::procutil::command_without_console;
use crate::settings::Preset;
use crate::speech;
use crate::speech::apple::service::{ProbeOutcome, ProbeService};
use crate::speech::apple::version::{self, MacosVersion};
use crate::speech::model::lock::ModelLock;
use crate::speech::model::manifest::{self, Model};
use crate::speech::recognition::engine::{
    check_apple_speech, check_model, locate_model, lock_model, Engine, EngineRefusal, Worker,
};
use crate::speech::recognition::job::process::{reap_each, Hooks, Unreaped};
use crate::speech::recognition::job::{
    self, EndCode, EndMessage, Preparing, Progress, RecognitionSink, RunCode, RunOutcome,
    RunRequest,
};
use crate::speech::recognition::registry::RecognitionJobs;
use crate::speech::recognition::starts::{ExportTiming, PieceStarts, TimingError};
use crate::speech::recognition::SAMPLE_RATE;
use crate::speech::status::Language;
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Manager, State};

/// The request of [`start_speech_recognition`]: the fields of a request of the measurement of
/// loudness (ADR 061), the engine and the language (ADR 085, "The audio of a recognition").
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartRecognitionRequest {
    /// See `ExportRequestWire::sources`.
    pub sources: Vec<ExportSourceWire>,
    /// See `ExportRequestWire::pieces`. The starts of the end message come in this order.
    pub pieces: Vec<ExportPieceWire>,
    /// See `ExportRequestWire::segment_count`.
    pub segment_count: u32,
    /// The preset of the plan, whole. The page sends one fixed preset (ADR 091). The recognition
    /// reads its sample rate, its channels and its frame rate. It does not apply its gain.
    pub preset: Preset,
    /// The streams of the export: `audioOnly` for audio sources (ADR 109), and `videoAndAudio` for
    /// other sources, also for one with no audio ([`recognition_streams`]).
    pub streams: ExportStreams,
    /// The engine of the recognition. The start never chooses the other engine.
    pub engine: Engine,
    /// The language of the speech.
    pub language: Language,
    /// Microseconds since the Unix epoch, rising with each request of the page. A page load sets
    /// a floor at its own time (ADR 056).
    pub sequence: u64,
    /// True for a recognition that must download nothing, as one that an MCP client starts (ADR
    /// 121). It then ends with `engineUnavailable` when macOS must install the assets of the
    /// language. A request without the field allows that installation.
    #[serde(default)]
    pub local_only: bool,
}

impl StartRecognitionRequest {
    /// The fields of this request that decide the plan: the plan of the measurement of loudness,
    /// which encodes the audio with a gain of 0.
    fn plan_scope(&self) -> PlanScope<'_> {
        recognition_scope(
            &self.sources,
            &self.pieces,
            self.segment_count,
            &self.preset,
        )
    }
}

/// The streams of the export whose audio a recognition of `sources` reads. Audio sources have no
/// video, so their export writes only audio (ADR 109). All sources of an export are of one kind, and
/// the preparation refuses a mix with `invalidSources`, because it asks here for the video too.
fn recognition_streams(sources: &[ExportSourceWire]) -> ExportStreams {
    if !sources.is_empty() && sources.iter().all(|source| source.audio_only) {
        ExportStreams::AudioOnly
    } else {
        ExportStreams::VideoAndAudio
    }
}

/// The plan of an export as a recognition reads it (ADR 085, "The audio of a recognition"): the
/// streams of [`recognition_streams`], the only ones that [`check_request`] passes, an encode of the
/// audio, and a gain of 0. `export_piece_starts` (ADR 091) reads the starts of the pieces from the
/// same plan.
pub(super) fn recognition_scope<'a>(
    sources: &'a [ExportSourceWire],
    pieces: &'a [ExportPieceWire],
    segment_count: u32,
    preset: &'a Preset,
) -> PlanScope<'a> {
    PlanScope {
        sources,
        pieces,
        segment_count,
        preset,
        streams: recognition_streams(sources),
        audio_mode: ExportAudioMode::Encode,
        adjusted_audio_gain_tenths_db: Some(0),
    }
}

/// The answer of [`start_speech_recognition`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartRecognitionResult {
    /// The id of the job, which [`cancel_speech_recognition`] names.
    pub job_id: u64,
}

/// Stable names of the refusals of the two commands (ADR 011).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RecognitionErrorCode {
    /// The target is neither macOS nor Windows (ADR 092, "Scope").
    UnsupportedTarget,
    /// The request has the wrong shape, its preset fails the rules of the settings file, or its
    /// streams are not those of its sources ([`recognition_streams`]).
    InvalidRequest,
    /// Another recognition runs, or another task holds the exclusive lock of the model.
    Busy,
    /// The request comes from a page before the last page load.
    Superseded,
    /// The application exits.
    Closed,
    /// The engine of the request is not available now.
    EngineUnavailable,
}

/// A refusal of [`start_speech_recognition`] or [`cancel_speech_recognition`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecognitionError {
    pub code: RecognitionErrorCode,
    /// The untranslated diagnostic (ADR 011).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

fn refusal(code: RecognitionErrorCode) -> RecognitionError {
    RecognitionError { code, detail: None }
}

fn slot_refusal(refused: Refusal) -> RecognitionError {
    refusal(match refused {
        Refusal::Busy => RecognitionErrorCode::Busy,
        Refusal::Superseded => RecognitionErrorCode::Superseded,
        Refusal::Closed => RecognitionErrorCode::Closed,
    })
}

fn engine_refusal(refused: EngineRefusal) -> RecognitionError {
    match refused {
        EngineRefusal::Busy => RecognitionError {
            code: RecognitionErrorCode::Busy,
            detail: Some("another task holds the model".to_owned()),
        },
        EngineRefusal::Unavailable(detail) => RecognitionError {
            code: RecognitionErrorCode::EngineUnavailable,
            detail: Some(detail),
        },
    }
}

/// `unsupportedTarget` when `supported` is false: on each target other than macOS and Windows.
fn check_target(supported: bool) -> Result<(), RecognitionError> {
    if supported {
        Ok(())
    } else {
        Err(refusal(RecognitionErrorCode::UnsupportedTarget))
    }
}

/// The page side of a recognition: a Tauri channel. Every message is JSON.
struct ChannelSink(Channel<InvokeResponseBody>);

impl RecognitionSink for ChannelSink {
    fn preparing(&self, preparing: &Preparing) -> bool {
        serde_json::to_string(preparing)
            .is_ok_and(|json| self.0.send(InvokeResponseBody::Json(json)).is_ok())
    }

    fn progress(&self, progress: &Progress) -> bool {
        serde_json::to_string(progress)
            .is_ok_and(|json| self.0.send(InvokeResponseBody::Json(json)).is_ok())
    }

    fn end(&self, message: &EndMessage) {
        if let Ok(json) = serde_json::to_string(message) {
            let _ = self.0.send(InvokeResponseBody::Json(json));
        }
    }
}

/// What the check of an engine reads from the application. `None` stands for a value that this
/// build, the system or Tauri does not give.
struct Environment<'a> {
    /// Whether this target has the engine `appleSpeech`.
    apple_supported: bool,
    version: Option<MacosVersion>,
    /// The last result of the probe service of the Apple worker.
    last_probe: Option<ProbeOutcome>,
    model: Option<&'a Model>,
    local_data: Option<PathBuf>,
}

/// A request that holds the slot and whose engine is available.
struct Admitted {
    handle: Arc<JobHandle>,
    worker: Worker,
    /// The shared lock of the model of `funAsrNano`.
    lock: Option<ModelLock>,
}

/// Take the slot for `request`, then check its engine ([`crate::speech::recognition::engine`]).
/// A refusal of the engine frees the slot, and then the lock that the check took.
fn admit(
    jobs: &RecognitionJobs,
    request: &StartRecognitionRequest,
    environment: &Environment<'_>,
) -> Result<Admitted, RecognitionError> {
    let handle = jobs.begin(request.sequence).map_err(slot_refusal)?;
    let refuse = |refused: EngineRefusal| {
        jobs.finish(handle.id);
        engine_refusal(refused)
    };
    match request.engine {
        Engine::AppleSpeech => {
            let worker = check_apple_speech(
                environment.apple_supported,
                environment.version,
                environment.last_probe.as_ref(),
                request.language,
            )
            .map_err(refuse)?;
            Ok(Admitted {
                handle,
                worker: if request.local_only {
                    worker.local_only()
                } else {
                    worker
                },
                lock: None,
            })
        }
        Engine::FunAsrNano => {
            let (model, paths) = locate_model(environment.model, environment.local_data.as_deref())
                .map_err(refuse)?;
            let lock = lock_model(&paths).map_err(refuse)?;
            match check_model(model, &paths, request.language) {
                Ok(worker) => Ok(Admitted {
                    handle,
                    worker,
                    lock: Some(lock),
                }),
                Err(refused) => {
                    let error = refuse(refused);
                    drop(lock);
                    Err(error)
                }
            }
        }
    }
}

/// What a recognition holds beyond its slot ([`Kept`]): the shared lock of the model, and the
/// killed processes that no thread reaps.
struct Held {
    lock: Option<ModelLock>,
    unreaped: Unreaped,
    hooks: Arc<Hooks>,
}

impl Kept for Held {
    /// Free the lock of the model, after the slot and before the end message.
    fn free(&mut self) {
        self.lock = None;
    }

    /// Reap the killed processes that no thread reaps, after the end message.
    fn after_end(self) {
        reap_each(&self.unreaped, &*self.hooks.kill);
    }
}

/// Everything that the job of one recognition owns.
struct RecognitionJob {
    request: StartRecognitionRequest,
    places: Places,
    preview_windows: Arc<PreviewWindows>,
    worker: Worker,
}

/// Start the recognition of the speech of an export, and return its id at once.
///
/// The command takes the request as JSON and decodes it itself ([`parse_request`]), so a request
/// of the wrong shape gets the stable code `invalidRequest`.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn start_speech_recognition(
    app: AppHandle,
    jobs: State<'_, Arc<RecognitionJobs>>,
    probes: State<'_, Arc<ProbeService>>,
    preview_windows: State<'_, Arc<PreviewWindows>>,
    request: Option<serde_json::Value>,
    channel: Channel<InvokeResponseBody>,
) -> Result<StartRecognitionResult, RecognitionError> {
    check_target(speech::SUPPORTED)?;
    let request = parse_request(request)?;
    check_request(&request)?;
    let places = Places::of(&app);
    let admitted = admit(
        &jobs,
        &request,
        &Environment {
            apple_supported: speech::apple::SUPPORTED,
            version: version::current(),
            last_probe: probes.last_outcome(),
            model: manifest::fun_asr_nano(),
            local_data: app.path().app_local_data_dir().ok(),
        },
    )?;
    let job_id = admitted.handle.id;
    let job = RecognitionJob {
        request,
        places,
        preview_windows: preview_windows.inner().clone(),
        worker: admitted.worker,
    };
    spawn_recognition(
        system_thread,
        jobs.inner().clone(),
        admitted.handle,
        admitted.lock,
        Arc::new(ChannelSink(channel)),
        move |handle, held, sink| run_recognition(handle, job, held, sink),
    );
    Ok(StartRecognitionResult { job_id })
}

/// Run `recognize` on a thread that `start` starts, and send its end message exactly once, with
/// the rules of [`spawn_job`]: a panic ends the recognition as failed with
/// `commandExecutionFailed`, a cancel before the last read of the flag wins, also when `start`
/// refuses the thread, and the slot and then the lock are free before the end message goes.
fn spawn_recognition<Recognize>(
    start: StartJobThread,
    jobs: Arc<RecognitionJobs>,
    handle: Arc<JobHandle>,
    lock: Option<ModelLock>,
    sink: Arc<dyn RecognitionSink>,
    recognize: Recognize,
) where
    Recognize: FnOnce(&JobHandle, &Held, &dyn RecognitionSink) -> EndMessage + Send + 'static,
{
    let ender = Arc::clone(&sink);
    spawn_job(
        start,
        "speech-recognition",
        jobs,
        handle,
        JobEnds {
            canceled: EndMessage::canceled,
            failed: |detail| {
                EndMessage::failed(
                    EndCode::Preparation(ExportErrorCode::CommandExecutionFailed),
                    detail,
                )
            },
        },
        Held {
            lock,
            unreaped: Unreaped::default(),
            hooks: Hooks::system(),
        },
        move |message: &EndMessage| ender.end(message),
        move |handle, held| recognize(handle, held, sink.as_ref()),
    );
}

/// Cancel the recognition `job_id`. The cancel sends the kill and does not wait. The job still
/// sends its one end message: `canceled` when the cancel came before the last read of the flag,
/// else the end that the job had, `finished` or `failed`. The page ignores the end of a job that
/// it canceled.
///
/// # Errors
///
/// `unsupportedTarget` on a target other than macOS and Windows.
#[tauri::command(async)]
pub fn cancel_speech_recognition(
    jobs: State<'_, Arc<RecognitionJobs>>,
    job_id: u64,
) -> Result<(), RecognitionError> {
    check_target(speech::SUPPORTED)?;
    jobs.cancel(job_id);
    Ok(())
}

/// Decode the request of [`start_speech_recognition`] ([`parse_object`]). No request, a value
/// that is not a JSON object, and an object of the wrong shape are `invalidRequest`, with the
/// fault as its diagnostic (ADR 011).
fn parse_request(
    value: Option<serde_json::Value>,
) -> Result<StartRecognitionRequest, RecognitionError> {
    parse_object(value).map_err(|detail| RecognitionError {
        code: RecognitionErrorCode::InvalidRequest,
        detail: Some(detail),
    })
}

/// The checks of a request that need no read outside the process. A request that fails one holds
/// no slot.
fn check_request(request: &StartRecognitionRequest) -> Result<(), RecognitionError> {
    validate_request_preset(&request.preset).map_err(|error| RecognitionError {
        code: RecognitionErrorCode::InvalidRequest,
        detail: error.detail,
    })?;
    let streams = recognition_streams(&request.sources);
    if request.streams != streams {
        return Err(RecognitionError {
            code: RecognitionErrorCode::InvalidRequest,
            detail: Some(format!(
                "a recognition of these sources reads {streams:?}, not {:?}",
                request.streams
            )),
        });
    }
    Ok(())
}

/// Prepare and run one recognition, and give its end message.
fn run_recognition(
    handle: &JobHandle,
    job: RecognitionJob,
    held: &Held,
    sink: &dyn RecognitionSink,
) -> EndMessage {
    let limits = PreparationLimits::PRODUCTION.for_sources(job.request.sources.len());
    let pieces = job.request.pieces.len();
    let worker = job.worker;
    let request = job.request;
    let places = job.places;
    let preview_windows = job.preview_windows;
    let cache_root = places.cache.clone().ok();
    // The exit of the application and a cancel end the process of the copy through this handle.
    let copying = handle.part();
    let prepared = prepare_and_report(handle, sink, limits, move |stop, stage| {
        let app_data = places.app_data.clone().map_err(ExportCommandError::new)?;
        let cache = places.cache.clone().map_err(ExportCommandError::new)?;
        prepare_recognition_with(
            AudioPreparation {
                scope: request.plan_scope(),
                copy_audio: Some(&|request| audio_copy::copy_audio(request, &copying)),
                app_data_directory: &app_data,
                cache_directory: &cache,
                cancel: stop,
                preview_windows: &preview_windows,
                stage,
                graph_file: &probe_graph_file_option,
                front_graph: &probe_front_graphs,
            },
            discover_for_export,
            ffmpeg::probe_media_until_canceled,
            ffmpeg::probe_first_audio_packet,
            ffmpeg::probe_audio_sample_rate_at,
            ffmpeg::probe_audio_gaps,
        )
    });
    let envelopes = prepared.as_ref().map_or_else(
        |_| Vec::new(),
        |prepared| envelopes_of(&prepared.ffmpeg, &prepared.copies),
    );
    // The work directory with the copies goes when `finish_recognition` returns, and the envelopes end
    // inside its run.
    finish_recognition(
        handle,
        prepared,
        pieces,
        || worker.command(),
        held,
        sink,
        |handle, run, hooks, unreaped, sink| {
            run_beside(
                handle,
                envelopes,
                cache_root,
                |outcome| matches!(outcome, RunOutcome::Finished(_)),
                || job::run(handle, run, hooks, unreaped, sink),
            )
        },
    )
}

/// Run `prepare` on the helper thread of preparation ([`prepare_on_helper`]), and send the progress
/// of its copy of the audio (ADR 112) and of its check of the audio (ADR 097) to `sink`. A page that
/// is gone cancels the job, as for a progress message of the run.
fn prepare_and_report<T: Send + 'static>(
    handle: &JobHandle,
    sink: &dyn RecognitionSink,
    limits: PreparationLimits,
    prepare: impl FnOnce(&AtomicBool, &PreparationStageCell) -> Result<T, ExportCommandError>
        + Send
        + 'static,
) -> Result<T, ExportCommandError> {
    let report = |progress: AudioCheckProgress| {
        if !sink.preparing(&Preparing::from(progress)) {
            handle.signal();
        }
    };
    prepare_on_helper(
        "speech-recognition-prepare",
        &handle.cancel_flag(),
        limits,
        report,
        prepare,
    )
}

/// Do every step that a recognition needs before its processes start ([`prepare_audio_with`]),
/// with the output option `-ar 16000` (ADR 085, "The audio of a recognition").
fn prepare_recognition_with<Discover, Probe, FirstPacket, RateAt, Gaps>(
    preparation: AudioPreparation<'_>,
    discover: Discover,
    probe: Probe,
    first_audio_packet: FirstPacket,
    audio_sample_rate_at: RateAt,
    audio_gaps: Gaps,
) -> Result<PreparedAudio, ExportCommandError>
where
    Discover: FnOnce(&Path) -> Result<FfmpegPaths, LocateError>,
    Probe: FnMut(&Path, &Path, &AtomicBool) -> Result<MediaProbe, ProbeError>,
    FirstPacket:
        FnMut(&Path, &Path, u32, &AtomicBool) -> Result<Option<FirstAudioPacket>, ProbeError>,
    RateAt: FnMut(&Path, &Path, u64, u32, &AtomicBool) -> Result<Option<u32>, ProbeError>,
    Gaps: FnMut(&Path, &Path, &AudioGapRead<'_>, &AtomicBool) -> Result<AudioFrames, ProbeError>,
{
    prepare_audio_with(
        preparation,
        Some(SAMPLE_RATE),
        discover,
        probe,
        first_audio_packet,
        audio_sample_rate_at,
        audio_gaps,
    )
}

/// Run a prepared recognition with `run` ([`job::run`] in the application), and give its end
/// message. `worker` makes the command of the worker.
fn finish_recognition(
    handle: &JobHandle,
    prepared: Result<PreparedAudio, ExportCommandError>,
    pieces: usize,
    worker: impl FnOnce() -> io::Result<Command>,
    held: &Held,
    sink: &dyn RecognitionSink,
    run: impl FnOnce(
        &JobHandle,
        RunRequest<'_>,
        &Arc<Hooks>,
        &Unreaped,
        &dyn RecognitionSink,
    ) -> RunOutcome,
) -> EndMessage {
    let prepared = match prepared {
        Ok(prepared) => prepared,
        Err(error) if error.code == ExportErrorCode::Canceled => return EndMessage::canceled(),
        // The plan of an export of only audio refuses this. With video, the export is silent.
        Err(error) if error.code == ExportErrorCode::SourceHasNoAudio => {
            return starts_end(StartsFailure::no_audio_stream())
        }
        Err(error) => return EndMessage::failed(EndCode::Preparation(error.code), error.detail),
    };
    let Some(arguments) = prepared.arguments.as_deref() else {
        return starts_end(StartsFailure::no_audio_stream());
    };
    let starts = match piece_starts(&prepared.plan, pieces) {
        Ok(starts) => starts,
        Err(failure) => return starts_end(failure),
    };
    let worker = match worker() {
        Ok(worker) => worker,
        Err(error) => {
            return EndMessage::failed(
                EndCode::Run(RunCode::WorkerStartFailed),
                Some(format!("the worker cannot be found: {error}")),
            )
        }
    };
    let audio = prepared.plan.audio.as_ref();
    let mut ffmpeg = command_without_console(&prepared.ffmpeg);
    ffmpeg.args(arguments).current_dir(prepared.work.path());
    run(
        handle,
        RunRequest {
            ffmpeg,
            worker,
            channels: export_channels(audio.and_then(|audio| audio.channel_count)),
            starts: &starts,
        },
        &held.hooks,
        &held.unreaped,
        sink,
    )
    .into_end()
}

/// The count of channels that the pump checks in the WAV: the count of the plan
/// ([`crate::ffmpeg::export::PlannedAudio::channel_count`]). `None` when the plan does not know it,
/// or for a count that the WAV cannot hold: the pump then takes any count that the WAV reader
/// takes.
fn export_channels(count: Option<u32>) -> Option<u16> {
    count.and_then(|count| u16::try_from(count).ok())
}

/// Why a plan gives no starts of its pieces, each with its diagnostic (ADR 011).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum StartsFailure {
    /// No piece reads an audio stream: `noAudio`.
    NoAudio(String),
    /// A code of the preparation.
    Preparation(ExportErrorCode, String),
}

impl StartsFailure {
    /// The failure of a plan in which no piece reads an audio stream
    /// ([`ExportPlan::reads_audio_stream`]).
    pub(super) fn no_audio_stream() -> Self {
        Self::NoAudio("no piece reads an audio stream".to_owned())
    }
}

/// The end of a recognition whose plan gives no starts.
fn starts_end(failure: StartsFailure) -> EndMessage {
    match failure {
        StartsFailure::NoAudio(detail) => {
            EndMessage::failed(EndCode::Run(RunCode::NoAudio), Some(detail))
        }
        StartsFailure::Preparation(code, detail) => {
            EndMessage::failed(EndCode::Preparation(code), Some(detail))
        }
    }
}

/// The starts of the pieces of `plan`, one for each of the `pieces` pieces of the request, in
/// their order. A recognition and `export_piece_starts` (ADR 091) share it.
pub(super) fn piece_starts(plan: &ExportPlan, pieces: usize) -> Result<PieceStarts, StartsFailure> {
    let starts = ExportTiming::from_plan(plan)
        .and_then(|timing| PieceStarts::compute(&timing))
        .map_err(timing_failure)?;
    if starts.starts().len() != pieces {
        return Err(StartsFailure::Preparation(
            ExportErrorCode::CommandExecutionFailed,
            format!(
                "the plan has {} pieces and the request {pieces}",
                starts.starts().len()
            ),
        ));
    }
    Ok(starts)
}

/// The failure of a plan to which the rule of the starts does not apply.
fn timing_failure(error: TimingError) -> StartsFailure {
    let detail = format!("the starts of the pieces failed: {error:?}");
    match error {
        TimingError::NoAudio => StartsFailure::NoAudio(detail),
        TimingError::Overflow | TimingError::FrameRate => {
            StartsFailure::Preparation(ExportErrorCode::InvalidSegment, detail)
        }
        TimingError::NoVideo | TimingError::NoPieces => {
            StartsFailure::Preparation(ExportErrorCode::CommandExecutionFailed, detail)
        }
    }
}

mod envelopes;

#[cfg(test)]
mod tests;
