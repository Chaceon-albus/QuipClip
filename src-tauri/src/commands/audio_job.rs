//! The steps that the measurement of loudness (ADR 061) and the recognition of speech (ADR 085)
//! share. Both read the audio of an export through the audio process of ADR 043, on a job that
//! holds one slot of a [`WaveformJobs`] registry and sends one end message.
//!
//! - [`parse_object`] decodes a request that the command takes as JSON, so a request of the
//!   wrong shape gets a stable code and not the text of the decoder of Tauri.
//! - [`Places`] holds the directories of the application that the preparation needs.
//! - [`spawn_job`] runs a job on a thread of its own and sends its end message exactly once, after
//!   the last read of the cancel flag and after the slot is free.
//! - [`prepare_audio_with`] prepares the plan of an export with no destination, the option probe
//!   of ADR 055, the graph file and the command of the process that writes the audio.

use super::export::{
    prepare_plan_with, probe_failure, settle_front_graphs, write_graph, AudioCopier, CopiedSource,
    ExportCommandError, FrontGraphProbe, FrontGraphStep, GraphFileProbe, PlanPreparation,
    PlanScope, PreparationStage, PreparationStageCell, PreparedPlan,
};
use crate::app_cache::work::WorkDirectory;
use crate::ffmpeg::export::graph_file::{GraphFile, AUDIO_GRAPH_FILE};
use crate::ffmpeg::export::{
    build_audio_arguments_at, build_audio_graph, build_measurement_arguments_at,
    check_command_line, encoder_graph, ExportErrorCode, ExportPlan,
};
use crate::ffmpeg::preview::PreviewWindows;
use crate::ffmpeg::waveform::registry::{JobHandle, WaveformJobs};
use crate::ffmpeg::{
    AudioFrames, AudioGapRead, FfmpegPaths, FirstAudioPacket, LocateError, MediaProbe, ProbeError,
};
use serde::de::DeserializeOwned;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use tauri::{AppHandle, Manager};

/// Decode `value`, the request of a command, as a `T`. No request, a value that is not a JSON
/// object, and an object of the wrong shape give the fault as text, for the diagnostic of the
/// refusal (ADR 011). The check of the object comes first, because serde also reads a struct
/// from an array of its fields in their order.
pub(super) fn parse_object<T: DeserializeOwned>(
    value: Option<serde_json::Value>,
) -> Result<T, String> {
    let Some(value) = value else {
        return Err("the command has no request".to_owned());
    };
    if !value.is_object() {
        return Err("the request is not a JSON object".to_owned());
    }
    serde_json::from_value(value).map_err(|error| error.to_string())
}

/// The directories of the application that the preparation needs. A directory that the
/// application cannot resolve ends the job with the code of the export preparation.
pub(super) struct Places {
    pub(super) app_data: Result<PathBuf, ExportErrorCode>,
    pub(super) cache: Result<PathBuf, ExportErrorCode>,
}

impl Places {
    /// The directories of `app`.
    pub(super) fn of(app: &AppHandle) -> Self {
        Self {
            app_data: app
                .path()
                .app_data_dir()
                .map_err(|_| ExportErrorCode::AppDataUnavailable),
            cache: app
                .path()
                .app_cache_dir()
                .map_err(|_| ExportErrorCode::WorkDirectoryUnavailable),
        }
    }
}

/// What a job holds beyond its slot. [`spawn_job`] frees it after the slot and before the end
/// message, and finishes it after the end message.
pub(super) trait Kept: Send + 'static {
    /// Free what must be free when the end message arrives, after the slot.
    fn free(&mut self);
    /// Finish what may still take time after the end message.
    fn after_end(self);
}

/// A job that holds nothing beyond its slot.
impl Kept for () {
    fn free(&mut self) {}

    fn after_end(self) {}
}

/// Starts the thread of a job. The commands start a thread of the system ([`system_thread`]), and
/// a test refuses it.
pub(super) type StartJobThread = fn(&str, Box<dyn FnOnce() + Send>) -> std::io::Result<()>;

/// Start `body` on a thread of the system named `name`.
pub(super) fn system_thread(name: &str, body: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(body)
        .map(|_| ())
}

/// The end messages that [`spawn_job`] makes itself.
pub(super) struct JobEnds<End> {
    /// The end of a job that a cancel reached before the last read of the flag.
    pub(super) canceled: fn() -> End,
    /// The end of a job that panicked, with the text of the panic, or whose thread the system
    /// refused, with the error of the system.
    pub(super) failed: fn(Option<String>) -> End,
}

/// Run `work` on a thread named `name`, which `start` starts, and send its end message with
/// `deliver` exactly once.
///
/// - A panic in `work` ends the job with `ends.failed` and the text of the panic.
/// - The thread reads the cancel flag one last time after `work`. A cancel that came before that
///   read wins: the job ends with `ends.canceled`, whatever `work` gave. A cancel after it cannot
///   change the message, as a cancel at the end of an export cannot (ADR 016).
/// - Then, in this order: the slot is freed, `kept` is freed ([`Kept::free`]), the end message
///   goes, and [`Kept::after_end`] runs. The page starts its next job when the end arrives, and
///   that start must find the slot and what `kept` held free.
/// - When `start` refuses the thread, this reads the cancel flag one last time, frees the slot and
///   `kept` in the same order, and ends the job before it returns: with `ends.canceled` when a
///   cancel came before that read, else with `ends.failed` and the error of the system.
///
/// `work` gets `kept`, and can put in it what the job holds until its end. A panic drops the
/// values of `work` itself while it unwinds, so a value that must stay until the slot is free
/// belongs in `kept`.
#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_job<J, End, K, Deliver, Work>(
    start: StartJobThread,
    name: &str,
    jobs: Arc<J>,
    handle: Arc<JobHandle>,
    ends: JobEnds<End>,
    kept: K,
    deliver: Deliver,
    work: Work,
) where
    J: Deref<Target = WaveformJobs> + Send + Sync + 'static,
    End: 'static,
    K: Kept,
    Deliver: Fn(&End) + Send + Sync + 'static,
    Work: FnOnce(&JobHandle, &mut K) -> End + Send + 'static,
{
    let JobEnds { canceled, failed } = ends;
    // Shared with the thread, so that a thread that the system refuses leaves both here, and the
    // refusal frees them in the order above.
    let kept = Arc::new(Mutex::new(Some(kept)));
    let deliver = Arc::new(deliver);
    let spawned = {
        let jobs = Arc::clone(&jobs);
        let handle = Arc::clone(&handle);
        let kept = Arc::clone(&kept);
        let deliver = Arc::clone(&deliver);
        start(
            name,
            Box::new(move || {
                let Some(mut held) = kept.lock().unwrap_or_else(PoisonError::into_inner).take()
                else {
                    return;
                };
                let end = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    work(&handle, &mut held)
                }))
                .unwrap_or_else(|payload| {
                    let detail = payload
                        .downcast_ref::<&str>()
                        .map(|text| (*text).to_owned())
                        .or_else(|| payload.downcast_ref::<String>().cloned());
                    failed(detail)
                });
                // The last read of the cancel flag.
                let end = if handle.is_canceled() {
                    canceled()
                } else {
                    end
                };
                jobs.finish(handle.id);
                held.free();
                deliver(&end);
                held.after_end();
            }),
        )
    };
    if let Err(error) = spawned {
        // The last read of the cancel flag, as on the thread.
        let end = if handle.is_canceled() {
            canceled()
        } else {
            failed(Some(error.to_string()))
        };
        jobs.finish(handle.id);
        let held = kept.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(mut held) = held {
            held.free();
            deliver(&end);
            held.after_end();
        }
    }
}

/// The plain data [`prepare_audio_with`] needs. The fields mean what the fields of
/// `PrepareRequest` with the same names mean.
#[derive(Clone, Copy)]
pub(super) struct AudioPreparation<'a> {
    pub(super) scope: PlanScope<'a>,
    /// See [`PlanPreparation::copy_audio`].
    pub(super) copy_audio: Option<&'a AudioCopier<'a>>,
    pub(super) app_data_directory: &'a Path,
    pub(super) cache_directory: &'a Path,
    pub(super) cancel: &'a AtomicBool,
    pub(super) preview_windows: &'a PreviewWindows,
    pub(super) stage: &'a PreparationStageCell,
    pub(super) graph_file: &'a GraphFileProbe<'a>,
    pub(super) front_graph: &'a FrontGraphProbe<'a>,
}

/// What a job runs after the preparation of the audio of an export.
#[derive(Debug)]
pub(super) struct PreparedAudio {
    /// The located `ffmpeg`.
    pub(super) ffmpeg: PathBuf,
    /// The plan of the export.
    pub(super) plan: ExportPlan,
    /// The command of the process that writes the audio as `pcm_f32le` in WAV on its stdout, or
    /// `None` when no process filters audio: a plan with video in which no piece reads an audio
    /// stream, or a plan without audio.
    pub(super) arguments: Option<Vec<String>>,
    /// The sources whose audio [`Self::arguments`] reads from a copy in [`Self::work`] (ADR 112).
    pub(super) copies: Vec<CopiedSource>,
    /// The work directory, which holds the graph file, the FLV heads and the copies of the audio. It
    /// removes itself when it drops, after the run.
    pub(super) work: WorkDirectory,
}

/// Do every step that a job needs before the process that writes the audio starts.
///
/// The steps up to the plan are the steps of an export, with no destination
/// ([`prepare_plan_with`]). Then the option probe of ADR 055, the graphs in front of the inputs
/// ([`settle_front_graphs`]), the graph file, and the command, which [`check_command_line`] checks
/// as the export checks its commands:
///
/// - With video, the audio process of ADR 043, with its graph and its command.
/// - Without video, the graph of the one process, with `[a]` mapped to the WAV output of the
///   audio process ([`build_measurement_arguments_at`]). The graph of an export to `libmp3lame`
///   can name another layout
///   ([`build_measurement_arguments`](crate::ffmpeg::export::build_measurement_arguments)).
///
/// `sample_rate` adds the output option `-ar` to the WAV output ([`build_audio_arguments_at`]).
/// With video and no piece that reads an audio stream, or with no audio, the preparation stops
/// after the plan and gives no command.
pub(super) fn prepare_audio_with<Discover, Probe, FirstPacket, RateAt, Gaps>(
    preparation: AudioPreparation<'_>,
    sample_rate: Option<u32>,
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
    let AudioPreparation {
        scope,
        copy_audio,
        app_data_directory,
        cache_directory,
        cancel,
        preview_windows,
        stage,
        graph_file,
        front_graph,
    } = preparation;
    let canceled = || cancel.load(Ordering::SeqCst);
    let PreparedPlan {
        mut plan,
        inputs,
        format_changes,
        executables,
        copies,
        work,
        ..
    } = prepare_plan_with(
        PlanPreparation {
            scope,
            destination: None,
            reads_pictures: false,
            copy_audio,
            app_data_directory,
            cache_directory,
            cancel,
            preview_windows,
            stage,
        },
        discover,
        probe,
        first_audio_packet,
        audio_sample_rate_at,
        audio_gaps,
    )?;
    let with_video = plan.video.is_some();
    // A plan with video in which no piece reads an audio stream has no audio process here, because its
    // audio is all silence. A plan without video always has audio, because check 13 of the plan
    // refuses one without an audio stream that holds packets.
    if (with_video && !plan.separate_audio_process()) || plan.audio.is_none() {
        return Ok(PreparedAudio {
            ffmpeg: executables.ffmpeg,
            plan,
            arguments: None,
            copies,
            work,
        });
    }

    // Before the option probe of ADR 055. The probe gives the answer that it keeps for this binary
    // with no process, or runs at most two attempts, each with the time limit `PROBE_TIMEOUT` of
    // 10 s. The probe of ADR 098 behind it runs at most one more.
    if canceled() {
        return Err(ExportCommandError::new(ExportErrorCode::Canceled));
    }
    stage.enter(PreparationStage::GraphFile);
    let option = graph_file(&executables.ffmpeg, &work, cancel).map_err(probe_failure)?;
    settle_front_graphs(
        FrontGraphStep {
            probe: front_graph,
            ffmpeg: &executables.ffmpeg,
            option,
            work: &work,
            inputs: &inputs,
            format_changes,
            cancel,
        },
        &mut plan,
    )?;
    stage.enter(PreparationStage::Arguments);
    let file = GraphFile {
        option,
        name: AUDIO_GRAPH_FILE,
    };
    let (graph, arguments) = if with_video {
        (
            build_audio_graph(&plan, &inputs),
            build_audio_arguments_at(&plan, &inputs, file, sample_rate),
        )
    } else {
        (
            encoder_graph(&plan, &inputs),
            build_measurement_arguments_at(&plan, &inputs, file, sample_rate),
        )
    };
    write_graph(&work, AUDIO_GRAPH_FILE, &graph)?;
    check_command_line(&arguments).map_err(|detail| {
        ExportCommandError::with_detail(ExportErrorCode::FfmpegSpawnFailed, detail)
    })?;
    Ok(PreparedAudio {
        ffmpeg: executables.ffmpeg,
        plan,
        arguments: Some(arguments),
        copies,
        work,
    })
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::ffmpeg::loudness::registry::LoudnessJobs;
    use std::sync::mpsc;
    use std::time::Duration;

    #[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Shape {
        a: u32,
    }

    #[test]
    fn a_request_must_be_a_json_object_of_its_shape() {
        assert_eq!(
            parse_object::<Shape>(Some(serde_json::json!({ "a": 1 }))),
            Ok(Shape { a: 1 })
        );
        assert_eq!(
            parse_object::<Shape>(None).unwrap_err(),
            "the command has no request"
        );
        // serde would read the array as the fields in their order.
        assert_eq!(
            parse_object::<Shape>(Some(serde_json::json!([1]))).unwrap_err(),
            "the request is not a JSON object"
        );
        assert!(parse_object::<Shape>(Some(serde_json::json!({ "a": 1, "b": 2 }))).is_err());
    }

    /// What a test job holds: it records when it is freed and when it is finished, with the job
    /// that held the slot then.
    struct Recorded {
        jobs: Arc<LoudnessJobs>,
        events: mpsc::Sender<(String, Option<u64>)>,
    }

    impl Kept for Recorded {
        fn free(&mut self) {
            let _ = self.events.send(("free".to_owned(), self.jobs.running()));
        }

        fn after_end(self) {
            let _ = self.events.send(("after".to_owned(), self.jobs.running()));
        }
    }

    fn ends() -> JobEnds<String> {
        JobEnds {
            canceled: || "canceled".to_owned(),
            failed: |detail| format!("failed: {}", detail.unwrap_or_default()),
        }
    }

    /// Run `work` as a job, and give the events in their order: the free, the end with the
    /// job that held the slot then, and the step after the end.
    fn events_of(
        work: impl FnOnce(&JobHandle, &mut Recorded) -> String + Send + 'static,
    ) -> Vec<(String, Option<u64>)> {
        events_with(system_thread, false, work)
    }

    /// [`events_of`], with the threads of `start`, and with a cancel before the start when
    /// `cancel` is true.
    fn events_with(
        start: StartJobThread,
        cancel: bool,
        work: impl FnOnce(&JobHandle, &mut Recorded) -> String + Send + 'static,
    ) -> Vec<(String, Option<u64>)> {
        let jobs = Arc::new(LoudnessJobs::default());
        let handle = jobs.begin(1).unwrap();
        if cancel {
            handle.signal();
        }
        let (sender, receiver) = mpsc::channel();
        let ended = sender.clone();
        let slot = Arc::clone(&jobs);
        spawn_job(
            start,
            "audio-job-test",
            Arc::clone(&jobs),
            handle,
            ends(),
            Recorded {
                jobs: Arc::clone(&jobs),
                events: sender,
            },
            move |end: &String| {
                let _ = ended.send((format!("end {end}"), slot.running()));
            },
            work,
        );
        let mut events = Vec::new();
        while let Ok(event) = receiver.recv_timeout(Duration::from_secs(10)) {
            events.push(event);
        }
        events
    }

    #[test]
    fn the_job_frees_its_slot_then_what_it_holds_then_sends_its_one_end() {
        assert_eq!(
            events_of(|_, _| "done".to_owned()),
            [
                ("free".to_owned(), None),
                ("end done".to_owned(), None),
                ("after".to_owned(), None),
            ]
        );
    }

    #[test]
    fn a_panic_ends_the_job_as_failed_in_the_same_order() {
        assert_eq!(
            events_of(|_, _| panic!("broken")),
            [
                ("free".to_owned(), None),
                ("end failed: broken".to_owned(), None),
                ("after".to_owned(), None),
            ]
        );
    }

    /// A start of a thread that the system refuses.
    pub(in crate::commands) fn refused(
        _: &str,
        _: Box<dyn FnOnce() + Send>,
    ) -> std::io::Result<()> {
        Err(std::io::Error::other("no thread"))
    }

    #[test]
    fn a_refused_thread_ends_the_job_with_the_last_read_of_the_cancel_flag() {
        let work = |_: &JobHandle, _: &mut Recorded| -> String { unreachable!("no thread") };
        assert_eq!(
            events_with(refused, false, work),
            [
                ("free".to_owned(), None),
                ("end failed: no thread".to_owned(), None),
                ("after".to_owned(), None),
            ]
        );
        assert_eq!(
            events_with(refused, true, work),
            [
                ("free".to_owned(), None),
                ("end canceled".to_owned(), None),
                ("after".to_owned(), None),
            ]
        );
    }

    #[test]
    fn a_cancel_before_the_last_read_wins() {
        assert_eq!(
            events_of(|handle, _| {
                handle.signal();
                "done".to_owned()
            }),
            [
                ("free".to_owned(), None),
                ("end canceled".to_owned(), None),
                ("after".to_owned(), None),
            ]
        );
    }
}
