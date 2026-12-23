//! The commands of the speech model (ADR 085, "The model download"). Only the Settings window
//! calls them.
//!
//! [`speech_model_offer`] gives what the consent dialog of the download shows, from the embedded
//! manifest and the place of the model directory. [`start_speech_model_install`] takes the one
//! slot of the model install, takes the exclusive lock of the model, and runs the install on an
//! OS thread of its own. The job sends its progress and its end through a channel, as the install
//! of `ffmpeg` does (ADR 059). [`cancel_speech_model_install`] cancels it.
//! [`remove_speech_model`] deletes the model directory while it holds the exclusive lock.
//!
//! When an install ends with success, and when a removal ends, Rust sends
//! [`ENGINES_CHANGED_EVENT`] to each window.
//!
//! On a target other than macOS and Windows, each command refuses with `unsupportedTarget` before
//! it reads or writes anything ([`crate::speech::SUPPORTED`]).

use crate::app_cache;
use crate::download::{Fetch, HttpFetch};
use crate::ffmpeg::install::registry::{InstallHandle, InstallJobs, Refusal};
use crate::speech;
use crate::speech::model::install::{
    self, prepare, Install, InstallFailure, ModelInstallErrorCode, ModelInstallJobs, Phase,
    Prepared,
};
use crate::speech::model::manifest::{self, License, Model};
use crate::speech::model::remove::{self, ModelRemoveErrorCode, RemoveFailure};
use crate::speech::model::ModelPaths;
use serde::Serialize;
use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Emitter, Manager, State};

/// The event that Rust sends to each window when an install of the model ends with success, and
/// when a removal of the model ends. A window then reads the state of the engines again.
pub const ENGINES_CHANGED_EVENT: &str = "speech:engines-changed";

/// The shortest time between two progress messages of the download, except before a message whose
/// count is the full size of the download, which always goes ([`Throttle`]).
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

/// The refusal of the start, and the failure of an install.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechModelInstallError {
    pub code: ModelInstallErrorCode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl From<InstallFailure> for SpeechModelInstallError {
    fn from(failure: InstallFailure) -> Self {
        Self {
            code: failure.code,
            detail: failure.detail,
        }
    }
}

fn install_error(code: ModelInstallErrorCode) -> SpeechModelInstallError {
    SpeechModelInstallError { code, detail: None }
}

fn install_error_with(
    code: ModelInstallErrorCode,
    detail: impl ToString,
) -> SpeechModelInstallError {
    SpeechModelInstallError {
        code,
        detail: Some(detail.to_string()),
    }
}

/// The failure of a removal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechModelRemoveError {
    pub code: ModelRemoveErrorCode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl From<RemoveFailure> for SpeechModelRemoveError {
    fn from(failure: RemoveFailure) -> Self {
        Self {
            code: failure.code,
            detail: failure.detail,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartSpeechModelInstallResult {
    pub job_id: u64,
}

/// The step of a progress message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PhaseName {
    Download,
    Install,
}

/// How an install ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Outcome {
    Installed,
    Failed,
    Canceled,
}

/// One message of the channel of an install.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum InstallMessage {
    Progress {
        phase: PhaseName,
        /// The bytes of both files so far, for the download.
        #[serde(skip_serializing_if = "Option::is_none")]
        received: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        total: Option<u64>,
    },
    End {
        outcome: Outcome,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<SpeechModelInstallError>,
    },
}

/// The page side of an install: a Tauri channel in the application, a list in the tests.
pub trait InstallSink: Send + Sync {
    fn send(&self, message: &InstallMessage);
}

struct ChannelSink(Channel<InvokeResponseBody>);

impl InstallSink for ChannelSink {
    fn send(&self, message: &InstallMessage) {
        if let Ok(json) = serde_json::to_string(message) {
            // A page that went away cannot read the message, and the job goes on to its end.
            let _ = self.0.send(InvokeResponseBody::Json(json));
        }
    }
}

/// Sends [`ENGINES_CHANGED_EVENT`]. The application sends it to each window, and the tests count.
pub type Notify = Arc<dyn Fn() + Send + Sync>;

fn engines_changed(app: &AppHandle) -> Notify {
    let app = app.clone();
    Arc::new(move || {
        if let Err(error) = app.emit(ENGINES_CHANGED_EVENT, ()) {
            eprintln!("speech: the event of the engines was not sent: {error}");
        }
    })
}

/// What a request needs, read from the application: the model of the manifest of this build,
/// and the local data and the cache directories. `None` stands for a value that this build or
/// Tauri does not give.
struct Request {
    supported: bool,
    model: Option<Model>,
    local_data: Option<PathBuf>,
    cache_root: Option<PathBuf>,
}

impl Request {
    fn of(app: &AppHandle) -> Self {
        Self {
            supported: speech::SUPPORTED,
            model: manifest::fun_asr_nano().cloned(),
            local_data: app.path().app_local_data_dir().ok(),
            cache_root: app.path().app_cache_dir().ok(),
        }
    }
}

/// What the consent dialog of the download shows (ADR 085, "The model download"): the model
/// name, the authors, the licence with the URL of its text, the download size, the hosts and the
/// model directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechModelOffer {
    /// The name that the user sees, such as `Fun-ASR-Nano-2512 Q8_0`.
    pub name: String,
    pub authors: String,
    /// The licence, with the fields of the manifest: `name` and `url`.
    pub license: License,
    /// The sizes of the two files in all, in bytes ([`Model::download_size`]).
    pub download_size: u64,
    /// The host of each URL of the files, each host once, in the order in which the download
    /// tries them ([`Model::hosts`]).
    pub hosts: Vec<String>,
    /// The model directory, `<local_data>/models/<id>`, as a display string.
    pub directory: String,
}

/// The offer of the download of the model, for the consent dialog of the Speech tab. It reads
/// the embedded manifest and the places of Tauri, and no file, and it takes no lock. It does not
/// check whether the model is available. The start of the install takes the lock of the model
/// first, and then checks whether the model is available: an available model gives
/// `alreadyInstalled`. A lock that another task holds gives `busy`, also when the model is
/// available.
///
/// Tauri asks the system for the places of its directories, so the command reads them on a
/// blocking thread, as [`remove_speech_model`] does.
#[tauri::command]
pub async fn speech_model_offer(
    app: AppHandle,
) -> Result<SpeechModelOffer, SpeechModelInstallError> {
    if !speech::SUPPORTED {
        return Err(install_error(ModelInstallErrorCode::UnsupportedTarget));
    }
    tauri::async_runtime::spawn_blocking(move || offer(&Request::of(&app)))
        .await
        .map_err(|failure| {
            install_error_with(ModelInstallErrorCode::CommandExecutionFailed, failure)
        })?
}

/// The body of [`speech_model_offer`]: `unsupportedTarget` for a request of another target or
/// with no model in the manifest, and `appDataUnavailable` when Tauri gives no local data
/// directory.
fn offer(request: &Request) -> Result<SpeechModelOffer, SpeechModelInstallError> {
    let model = match (&request.model, request.supported) {
        (Some(model), true) => model,
        _ => return Err(install_error(ModelInstallErrorCode::UnsupportedTarget)),
    };
    let local_data = request
        .local_data
        .as_deref()
        .ok_or_else(|| install_error(ModelInstallErrorCode::AppDataUnavailable))?;
    Ok(SpeechModelOffer {
        name: model.name.clone(),
        authors: model.authors.clone(),
        license: model.license.clone(),
        download_size: model.download_size(),
        hosts: model.hosts(),
        directory: ModelPaths::new(local_data, model)
            .directory()
            .display()
            .to_string(),
    })
}

/// Start the install of the model. `sequence` is the time of the request in microseconds since
/// the Unix epoch, and it rises with each request of the page, as for the install of `ffmpeg`
/// (ADR 059). The start takes the lock and runs the sweeps before it gives the id of the job.
#[tauri::command]
pub async fn start_speech_model_install(
    app: AppHandle,
    jobs: State<'_, Arc<ModelInstallJobs>>,
    sequence: u64,
    channel: Channel<InvokeResponseBody>,
) -> Result<StartSpeechModelInstallResult, SpeechModelInstallError> {
    if !speech::SUPPORTED {
        return Err(install_error(ModelInstallErrorCode::UnsupportedTarget));
    }
    let jobs = jobs.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        start(
            &jobs,
            sequence,
            Request::of(&app),
            || {
                HttpFetch::new().map_err(|failure| {
                    install_error_with(ModelInstallErrorCode::NetworkFailed, failure)
                })
            },
            install::replace,
            Arc::new(ChannelSink(channel)),
            engines_changed(&app),
        )
    })
    .await
    .map_err(|failure| install_error_with(ModelInstallErrorCode::CommandExecutionFailed, failure))?
}

/// Cancel install `job_id`. The job ends soon and sends its end through its channel. A cancel
/// during the end steps is not seen, as in ADR 059: the end steps then decide the outcome, which
/// is `installed` when they succeed and `failed` when a move or the write of the completion file
/// fails, for example on a full disk.
#[tauri::command]
pub fn cancel_speech_model_install(
    jobs: State<'_, Arc<ModelInstallJobs>>,
    job_id: u64,
) -> Result<(), SpeechModelInstallError> {
    if !speech::SUPPORTED {
        return Err(install_error(ModelInstallErrorCode::UnsupportedTarget));
    }
    jobs.cancel(job_id);
    Ok(())
}

/// Delete the model directory (Remove Model). The removal refuses with `busy` while an install or
/// a recognition of any QuipClip process holds the model.
#[tauri::command]
pub async fn remove_speech_model(app: AppHandle) -> Result<(), SpeechModelRemoveError> {
    if !speech::SUPPORTED {
        return Err(SpeechModelRemoveError {
            code: ModelRemoveErrorCode::UnsupportedTarget,
            detail: None,
        });
    }
    tauri::async_runtime::spawn_blocking(move || {
        let request = Request::of(&app);
        remove_model(&request, engines_changed(&app).as_ref())
    })
    .await
    .map_err(|failure| SpeechModelRemoveError {
        code: ModelRemoveErrorCode::CommandExecutionFailed,
        detail: Some(failure.to_string()),
    })?
}

/// The body of [`remove_speech_model`]. It sends the event when the removal ends: with success,
/// or with a failure after it took the lock, because part of the directory can then be gone.
fn remove_model(
    request: &Request,
    notify: &(dyn Fn() + Send + Sync),
) -> Result<(), SpeechModelRemoveError> {
    let refused = |code| SpeechModelRemoveError { code, detail: None };
    let model = match (&request.model, request.supported) {
        (Some(model), true) => model,
        _ => return Err(refused(ModelRemoveErrorCode::UnsupportedTarget)),
    };
    let local_data = request
        .local_data
        .as_deref()
        .ok_or_else(|| refused(ModelRemoveErrorCode::AppDataUnavailable))?;
    match remove::remove(&ModelPaths::new(local_data, model)) {
        Ok(()) => {
            notify();
            Ok(())
        }
        Err(failure) => {
            eprintln!(
                "speech: the removal of the model failed: {:?} {}",
                failure.code,
                failure.detail.as_deref().unwrap_or_default()
            );
            if failure.after_lock {
                notify();
            }
            Err(failure.into())
        }
    }
}

/// Frees the slot of an install when it drops, also after a panic.
struct Slot<'a> {
    jobs: &'a InstallJobs,
    id: u64,
    armed: bool,
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.jobs.finish(self.id);
        }
    }
}

fn refused(refusal: Refusal) -> SpeechModelInstallError {
    install_error(match refusal {
        Refusal::Busy => ModelInstallErrorCode::Busy,
        Refusal::Superseded | Refusal::Closed => ModelInstallErrorCode::Canceled,
    })
}

/// The body of [`start_speech_model_install`], with the request, the fetch, the move, the sink
/// and the event passed in.
///
/// The order: the target and the manifest, the slot, the directories, then [`prepare`], which
/// takes the lock, refuses a model that is available, runs the sweeps and makes the work
/// directory. A refusal frees the slot and the lock. `make_fetch` runs last, so its failure
/// hides no refusal.
fn start<F: Fetch + Send + 'static>(
    jobs: &Arc<ModelInstallJobs>,
    sequence: u64,
    request: Request,
    make_fetch: impl FnOnce() -> Result<F, SpeechModelInstallError>,
    replace: fn(&Path, &Path) -> io::Result<()>,
    sink: Arc<dyn InstallSink>,
    notify: Notify,
) -> Result<StartSpeechModelInstallResult, SpeechModelInstallError> {
    let Request {
        supported,
        model,
        local_data,
        cache_root,
    } = request;
    let model = match (model, supported) {
        (Some(model), true) => model,
        _ => return Err(install_error(ModelInstallErrorCode::UnsupportedTarget)),
    };
    let handle = jobs.begin(sequence).map_err(refused)?;
    let mut slot = Slot {
        jobs,
        id: handle.id,
        armed: true,
    };
    let local_data =
        local_data.ok_or_else(|| install_error(ModelInstallErrorCode::AppDataUnavailable))?;
    let cache_root =
        cache_root.ok_or_else(|| install_error(ModelInstallErrorCode::WorkDirectoryUnavailable))?;
    let paths = ModelPaths::new(&local_data, &model);
    let prepared = prepare(&model, &paths, &app_cache::work_directory(&cache_root))?;
    // A reload or a close of the Settings window during the sweeps.
    if handle.cancel().is_canceled() {
        return Err(install_error(ModelInstallErrorCode::Canceled));
    }
    let fetch = make_fetch()?;

    let job_id = handle.id;
    let spawned = {
        let jobs = jobs.clone();
        std::thread::Builder::new()
            .name("speech-model-install".to_owned())
            .spawn(move || {
                run_job(
                    &jobs,
                    &handle,
                    &Job {
                        model: &model,
                        paths: &paths,
                        fetch: &fetch,
                        replace,
                    },
                    prepared,
                    sink.as_ref(),
                    notify.as_ref(),
                );
            })
    };
    if let Err(failure) = spawned {
        return Err(install_error_with(
            ModelInstallErrorCode::CommandExecutionFailed,
            failure,
        ));
    }
    // The job thread owns the slot now, and frees it when the install ends.
    slot.armed = false;
    Ok(StartSpeechModelInstallResult { job_id })
}

/// What the thread of one install reads.
struct Job<'a, F: Fetch> {
    model: &'a Model,
    paths: &'a ModelPaths,
    fetch: &'a F,
    replace: fn(&Path, &Path) -> io::Result<()>,
}

/// The thread of one install: run it, try to remove its work directory, free the lock and the
/// slot, send the event after a success, and send the end last, so a page that starts again at
/// the end finds the slot and the lock free. A panic of the install ends it as failed, and the
/// slot and the lock are free in every case.
///
/// The removal of the work directory comes before the end message, but it can fail, for example
/// on a cache that becomes read-only. The job then logs the failure and still frees its guards
/// and sends its end. The directory stays for the sweep of the model, which removes it under the
/// lock once it is 24 hours old.
fn run_job<F: Fetch>(
    jobs: &InstallJobs,
    handle: &InstallHandle,
    job: &Job<'_, F>,
    prepared: Prepared,
    sink: &dyn InstallSink,
    notify: &(dyn Fn() + Send + Sync),
) {
    let slot = Slot {
        jobs,
        id: handle.id,
        armed: true,
    };
    let Prepared { work, lock } = prepared;
    let mut throttle = Throttle::default();
    let result = catch_unwind(AssertUnwindSafe(|| {
        install::run(
            &Install {
                fetch: job.fetch,
                model: job.model,
                paths: job.paths,
                work: &work,
                cancel: handle.cancel(),
                replace: &job.replace,
            },
            &mut |phase| {
                if let Some(message) = throttle.message(phase, Instant::now()) {
                    sink.send(&message);
                }
            },
        )
    }));
    // The result of the install, not the cancel flag: a cancel during the end steps is not seen,
    // and the end steps decide the outcome.
    let end = match result {
        Ok(Ok(())) => InstallMessage::End {
            outcome: Outcome::Installed,
            error: None,
        },
        Ok(Err(failure)) if failure.code == ModelInstallErrorCode::Canceled => {
            InstallMessage::End {
                outcome: Outcome::Canceled,
                error: None,
            }
        }
        Ok(Err(failure)) => {
            eprintln!(
                "speech: the model install failed: {:?} {}",
                failure.code,
                failure.detail.as_deref().unwrap_or_default()
            );
            InstallMessage::End {
                outcome: Outcome::Failed,
                error: Some(failure.into()),
            }
        }
        Err(_) => {
            eprintln!("speech: the model install stopped on a panic");
            InstallMessage::End {
                outcome: Outcome::Failed,
                error: Some(install_error_with(
                    ModelInstallErrorCode::CommandExecutionFailed,
                    "the install stopped on an internal error",
                )),
            }
        }
    };
    // Under the lock. A failure is logged, and the directory stays for the locked sweep
    // (function doc).
    work.remove();
    drop(lock);
    drop(slot);
    if matches!(
        end,
        InstallMessage::End {
            outcome: Outcome::Installed,
            ..
        }
    ) {
        notify();
    }
    sink.send(&end);
}

/// Sends a progress message of the download at most once in [`PROGRESS_INTERVAL`], and each
/// other step at once.
///
/// Two kinds of messages go at once, whatever the time since the message before: the first
/// message, and each message of the download whose count is the full size, with
/// `received == total`. That is not only the last message of the download: when a mirror sends
/// all the bytes of the model file with a wrong SHA-256, the full count goes, the download tries
/// the next URL, and more progress follows. The message of the install step also goes at once.
#[derive(Default)]
struct Throttle {
    last: Option<Instant>,
}

impl Throttle {
    fn message(&mut self, phase: Phase, now: Instant) -> Option<InstallMessage> {
        let (name, received, total) = match phase {
            Phase::Download { received, total } => {
                let due = self
                    .last
                    .is_none_or(|last| now.duration_since(last) >= PROGRESS_INTERVAL);
                if !due && received != total {
                    return None;
                }
                (PhaseName::Download, Some(received), Some(total))
            }
            Phase::Install => (PhaseName::Install, None, None),
        };
        self.last = Some(now);
        Some(InstallMessage::Progress {
            phase: name,
            received,
            total,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::download::test_support::{not_found, ok, ok_head, serve, serve_with, TestServer};
    use crate::flv::test_support::TestDirectory;
    use crate::speech::model::completion::{is_available, model_state, ModelState};
    use crate::speech::model::lock::ModelLock;
    use crate::speech::model::test_support::{model, MODEL_BYTES, VAD_BYTES};
    use std::fs;
    use std::io::Write as _;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    #[derive(Default)]
    struct Recorder(Mutex<Vec<InstallMessage>>);

    impl Recorder {
        fn end(&self) -> Option<InstallMessage> {
            self.0
                .lock()
                .unwrap()
                .last()
                .filter(|message| matches!(message, InstallMessage::End { .. }))
                .cloned()
        }

        fn messages(&self) -> Vec<InstallMessage> {
            self.0.lock().unwrap().clone()
        }
    }

    impl InstallSink for Recorder {
        fn send(&self, message: &InstallMessage) {
            self.0.lock().unwrap().push(message.clone());
        }
    }

    /// Counts the events.
    #[derive(Default)]
    struct Events(AtomicUsize);

    impl Events {
        fn notify(self: &Arc<Self>) -> Notify {
            let events = self.clone();
            Arc::new(move || {
                events.0.fetch_add(1, Ordering::SeqCst);
            })
        }

        fn count(&self) -> usize {
            self.0.load(Ordering::SeqCst)
        }
    }

    /// The local data and the cache directories of a test, and the base URL of its server.
    struct Places {
        local: TestDirectory,
        cache: TestDirectory,
        server: TestServer,
    }

    impl Places {
        fn serving(respond: impl Fn(&str) -> Vec<u8> + Send + Sync + 'static) -> Self {
            Self::with_base(serve(respond))
        }

        fn with_base(server: TestServer) -> Self {
            Self {
                local: TestDirectory::new(),
                cache: TestDirectory::new(),
                server,
            }
        }

        fn model(&self) -> Model {
            model(&self.server)
        }

        fn paths(&self) -> ModelPaths {
            ModelPaths::new(&self.local.path, &self.model())
        }

        fn request(&self) -> Request {
            Request {
                supported: true,
                model: Some(self.model()),
                local_data: Some(self.local.path.clone()),
                cache_root: Some(self.cache.path.clone()),
            }
        }

        fn work_entries(&self) -> usize {
            fs::read_dir(app_cache::work_directory(&self.cache.path))
                .map(Iterator::count)
                .unwrap_or(0)
        }
    }

    /// The bytes of each file of the test model, by the path of the request line.
    fn file_bytes(line: &str) -> Option<&'static [u8]> {
        if line.contains("/model.gguf ") {
            Some(MODEL_BYTES)
        } else if line.contains("/vad.gguf ") {
            Some(VAD_BYTES)
        } else {
            None
        }
    }

    fn serving_both(line: &str) -> Vec<u8> {
        file_bytes(line).map_or_else(not_found, ok)
    }

    fn loopback() -> Result<HttpFetch, SpeechModelInstallError> {
        Ok(HttpFetch::for_loopback().unwrap())
    }

    fn wait_for_end(recorder: &Recorder) -> InstallMessage {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(end) = recorder.end() {
                return end;
            }
            assert!(Instant::now() < deadline, "the install did not end");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn start_in(
        places: &Places,
        jobs: &Arc<ModelInstallJobs>,
        replace: fn(&Path, &Path) -> io::Result<()>,
        events: &Arc<Events>,
    ) -> (
        Result<StartSpeechModelInstallResult, SpeechModelInstallError>,
        Arc<Recorder>,
    ) {
        let recorder = Arc::new(Recorder::default());
        let started = start(
            jobs,
            1,
            places.request(),
            loopback,
            replace,
            recorder.clone(),
            events.notify(),
        );
        (started, recorder)
    }

    /// Start an install in `places` and wait for its end message.
    fn install_in(
        places: &Places,
        replace: fn(&Path, &Path) -> io::Result<()>,
    ) -> (InstallMessage, Arc<Recorder>, usize) {
        let jobs = Arc::new(ModelInstallJobs::default());
        let events = Arc::new(Events::default());
        let (started, recorder) = start_in(places, &jobs, replace, &events);
        started.unwrap();
        let end = wait_for_end(&recorder);
        assert_eq!(jobs.running(), None, "the slot is free at the end");
        // The lock is free at the end.
        assert!(ModelLock::exclusive(&places.paths()).is_ok());
        assert_eq!(places.work_entries(), 0, "the work directory is gone");
        (end, recorder, events.count())
    }

    fn failed(code: ModelInstallErrorCode) -> impl Fn(&InstallMessage) -> bool {
        move |message| {
            matches!(
                message,
                InstallMessage::End {
                    outcome: Outcome::Failed,
                    error: Some(SpeechModelInstallError { code: actual, .. }),
                } if *actual == code
            )
        }
    }

    #[test]
    fn an_install_from_a_server_makes_the_model_available_and_sends_the_event() {
        let places = Places::serving(serving_both);
        let (end, recorder, events) = install_in(&places, install::replace);
        assert_eq!(
            end,
            InstallMessage::End {
                outcome: Outcome::Installed,
                error: None
            }
        );
        assert_eq!(events, 1);
        let model = places.model();
        assert!(is_available(&places.paths(), &model));
        let messages = recorder.messages();
        let total = model.download_size();
        assert_eq!(
            messages.first(),
            Some(&InstallMessage::Progress {
                phase: PhaseName::Download,
                received: Some(0),
                total: Some(total)
            })
        );
        assert!(messages.contains(&InstallMessage::Progress {
            phase: PhaseName::Download,
            received: Some(total),
            total: Some(total)
        }));
        assert_eq!(
            messages[messages.len() - 2],
            InstallMessage::Progress {
                phase: PhaseName::Install,
                received: None,
                total: None
            }
        );
    }

    #[test]
    fn the_second_url_serves_a_file_that_the_first_url_refuses() {
        let second = serve(serving_both);
        let first = serve(|_| not_found());
        let places = Places::with_base(first);
        let mut model = places.model();
        for file in [&mut model.files.model, &mut model.files.vad] {
            file.urls.push(format!("{second}/{}", file.name));
        }
        let jobs = Arc::new(ModelInstallJobs::default());
        let recorder = Arc::new(Recorder::default());
        let events = Arc::new(Events::default());
        start(
            &jobs,
            1,
            Request {
                model: Some(model.clone()),
                ..places.request()
            },
            loopback,
            install::replace,
            recorder.clone(),
            events.notify(),
        )
        .unwrap();
        assert!(matches!(
            wait_for_end(&recorder),
            InstallMessage::End {
                outcome: Outcome::Installed,
                ..
            }
        ));
        assert!(is_available(&places.paths(), &model));
    }

    #[test]
    fn each_failed_download_fails_with_its_code_and_installs_nothing() {
        let cases: [(ModelInstallErrorCode, fn(&str) -> Vec<u8>); 5] = [
            (ModelInstallErrorCode::HttpStatus, |_| not_found()),
            // A whole answer whose body is shorter than the size of the manifest.
            (ModelInstallErrorCode::SizeMismatch, |line| {
                let bytes = file_bytes(line).unwrap();
                ok(&bytes[..bytes.len() / 2])
            }),
            // A body that ends before its own length, as a connection that breaks does.
            (ModelInstallErrorCode::NetworkFailed, |line| {
                let bytes = file_bytes(line).unwrap();
                let mut response = ok_head(bytes.len());
                response.extend_from_slice(&bytes[..bytes.len() / 2]);
                response
            }),
            // A body longer than the size of the manifest.
            (ModelInstallErrorCode::SizeMismatch, |line| {
                ok(&[file_bytes(line).unwrap(), b"more"].concat())
            }),
            (ModelInstallErrorCode::HashMismatch, |line| {
                let bytes: Vec<u8> = file_bytes(line)
                    .unwrap()
                    .iter()
                    .map(|byte| byte ^ 0x5a)
                    .collect();
                ok(&bytes)
            }),
        ];
        for (code, respond) in cases {
            let places = Places::serving(respond);
            let (end, _, events) = install_in(&places, install::replace);
            assert!(failed(code)(&end), "{code:?}: {end:?}");
            assert_eq!(events, 0, "{code:?}");
            assert_eq!(
                model_state(&places.paths(), &places.model()),
                ModelState::Missing,
                "{code:?}"
            );
            assert!(places.paths().lock().is_file(), "the lock file stays");
        }
    }

    #[test]
    fn a_short_body_of_the_model_after_a_good_vad_leaves_no_model_directory() {
        let places = Places::serving(|line| {
            if line.contains("/model.gguf ") {
                ok(&MODEL_BYTES[..10])
            } else {
                serving_both(line)
            }
        });
        let (end, _, _) = install_in(&places, install::replace);
        assert!(failed(ModelInstallErrorCode::SizeMismatch)(&end), "{end:?}");
        // The VAD file moves only in the end steps, after both downloads.
        assert!(!places.paths().directory().exists());
    }

    fn refuses_to_move(_: &Path, _: &Path) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::PermissionDenied))
    }

    #[test]
    fn a_move_that_fails_is_write_failed_and_leaves_no_available_model() {
        let places = Places::serving(serving_both);
        let (end, _, events) = install_in(&places, refuses_to_move);
        assert!(failed(ModelInstallErrorCode::WriteFailed)(&end), "{end:?}");
        assert_eq!(events, 0);
        let paths = places.paths();
        assert_eq!(model_state(&paths, &places.model()), ModelState::Incomplete);
        assert!(!paths.completion().exists());
    }

    #[test]
    fn a_model_directory_that_cannot_be_written_is_write_failed() {
        let places = Places::serving(serving_both);
        // A file in the place of the model directory.
        let paths = places.paths();
        fs::create_dir_all(paths.directory().parent().unwrap()).unwrap();
        fs::write(paths.directory(), b"x").unwrap();
        let (end, _, _) = install_in(&places, install::replace);
        assert!(failed(ModelInstallErrorCode::WriteFailed)(&end), "{end:?}");
        assert_eq!(fs::read(paths.directory()).unwrap(), b"x");
    }

    #[test]
    fn a_cancel_stops_a_stalled_download_and_frees_everything() {
        let (stalled_sender, stalled) = std::sync::mpsc::channel::<()>();
        let stalled_sender = Mutex::new(stalled_sender);
        let places = Places::with_base(serve_with(move |line, stream| {
            if line.contains("/vad.gguf ") {
                // The head and some bytes, then nothing until the connection closes.
                let _ = stream.write_all(&ok_head(VAD_BYTES.len()));
                let _ = stream.write_all(&VAD_BYTES[..4]);
                let _ = stream.flush();
                let _ = stalled_sender.lock().unwrap().send(());
                std::thread::sleep(Duration::from_secs(30));
            } else {
                let _ = stream.write_all(&serving_both(line));
            }
        }));
        let jobs = Arc::new(ModelInstallJobs::default());
        let events = Arc::new(Events::default());
        let (started, recorder) = start_in(&places, &jobs, install::replace, &events);
        let job_id = started.unwrap().job_id;
        stalled.recv_timeout(Duration::from_secs(10)).unwrap();
        // A second start while the first runs is busy, and changes nothing.
        let (second, _) = start_in(&places, &jobs, install::replace, &events);
        assert_eq!(second, Err(install_error(ModelInstallErrorCode::Busy)));
        jobs.cancel(job_id);
        assert_eq!(
            wait_for_end(&recorder),
            InstallMessage::End {
                outcome: Outcome::Canceled,
                error: None
            }
        );
        assert_eq!(events.count(), 0);
        assert_eq!(jobs.running(), None);
        assert!(ModelLock::exclusive(&places.paths()).is_ok());
        assert_eq!(places.work_entries(), 0);
        assert!(!places.paths().directory().exists());
    }

    #[test]
    fn a_page_load_and_the_exit_cancel_the_install_and_refuse_late_requests() {
        let places = Places::with_base(serve_with(|line, stream| {
            if line.contains("/vad.gguf ") {
                let _ = stream.write_all(&ok_head(VAD_BYTES.len()));
                let _ = stream.flush();
                std::thread::sleep(Duration::from_secs(30));
            }
        }));
        let jobs = Arc::new(ModelInstallJobs::default());
        let events = Arc::new(Events::default());
        let (started, recorder) = start_in(&places, &jobs, install::replace, &events);
        started.unwrap();
        // A reload of the Settings window sets a floor above the sequence 1 of the old page.
        jobs.cancel_all(2);
        assert!(matches!(
            wait_for_end(&recorder),
            InstallMessage::End {
                outcome: Outcome::Canceled,
                ..
            }
        ));
        let (late, _) = start_in(&places, &jobs, install::replace, &events);
        assert_eq!(late, Err(install_error(ModelInstallErrorCode::Canceled)));
        jobs.close_for_exit();
        let recorder = Arc::new(Recorder::default());
        let after_exit = start(
            &jobs,
            3,
            places.request(),
            loopback,
            install::replace,
            recorder,
            events.notify(),
        );
        assert_eq!(
            after_exit,
            Err(install_error(ModelInstallErrorCode::Canceled))
        );
    }

    #[test]
    fn the_start_refuses_an_installed_model_a_held_lock_and_missing_directories() {
        let places = Places::serving(serving_both);
        let (end, _, _) = install_in(&places, install::replace);
        assert!(matches!(
            end,
            InstallMessage::End {
                outcome: Outcome::Installed,
                ..
            }
        ));
        let jobs = Arc::new(ModelInstallJobs::default());
        let events = Arc::new(Events::default());
        let (installed, _) = start_in(&places, &jobs, install::replace, &events);
        assert_eq!(
            installed,
            Err(install_error(ModelInstallErrorCode::AlreadyInstalled))
        );
        assert_eq!(jobs.running(), None, "a refusal frees the slot");

        let places = Places::serving(serving_both);
        for take in [ModelLock::shared, ModelLock::exclusive] {
            let held = take(&places.paths()).unwrap();
            let (busy, _) = start_in(&places, &jobs, install::replace, &events);
            assert_eq!(busy, Err(install_error(ModelInstallErrorCode::Busy)));
            drop(held);
        }
        assert_eq!(
            places.work_entries(),
            0,
            "a refusal makes no work directory"
        );

        let refusals = [
            (
                Request {
                    supported: false,
                    ..places.request()
                },
                ModelInstallErrorCode::UnsupportedTarget,
            ),
            (
                Request {
                    model: None,
                    ..places.request()
                },
                ModelInstallErrorCode::UnsupportedTarget,
            ),
            (
                Request {
                    local_data: None,
                    ..places.request()
                },
                ModelInstallErrorCode::AppDataUnavailable,
            ),
            (
                Request {
                    cache_root: None,
                    ..places.request()
                },
                ModelInstallErrorCode::WorkDirectoryUnavailable,
            ),
        ];
        for (request, code) in refusals {
            let refused = start(
                &jobs,
                1,
                request,
                loopback,
                install::replace,
                Arc::new(Recorder::default()),
                events.notify(),
            );
            assert_eq!(refused, Err(install_error(code)));
            assert_eq!(jobs.running(), None, "{code:?}");
        }
        assert!(!places.paths().directory().exists());
        assert_eq!(events.count(), 0);
    }

    #[test]
    fn a_fetch_that_cannot_be_made_frees_the_slot_and_the_lock() {
        let places = Places::serving(serving_both);
        let jobs = Arc::new(ModelInstallJobs::default());
        let events = Arc::new(Events::default());
        let refused = start(
            &jobs,
            1,
            places.request(),
            || -> Result<HttpFetch, _> {
                Err(install_error_with(
                    ModelInstallErrorCode::NetworkFailed,
                    "no client",
                ))
            },
            install::replace,
            Arc::new(Recorder::default()),
            events.notify(),
        );
        assert_eq!(
            refused.unwrap_err().code,
            ModelInstallErrorCode::NetworkFailed
        );
        assert_eq!(jobs.running(), None);
        assert!(ModelLock::exclusive(&places.paths()).is_ok());
        assert_eq!(places.work_entries(), 0);
    }

    fn panics(_: &Path, _: &Path) -> io::Result<()> {
        panic!("a fault in the move");
    }

    #[test]
    fn a_panic_in_the_install_ends_it_as_failed_and_frees_everything() {
        let places = Places::serving(serving_both);
        let (end, _, events) = install_in(&places, panics);
        assert!(
            failed(ModelInstallErrorCode::CommandExecutionFailed)(&end),
            "{end:?}"
        );
        assert_eq!(events, 0);
    }

    #[test]
    fn a_removal_deletes_the_model_and_sends_the_event() {
        let places = Places::serving(serving_both);
        install_in(&places, install::replace);
        let events = Arc::new(Events::default());
        let notify = events.notify();
        remove_model(&places.request(), notify.as_ref()).unwrap();
        assert_eq!(events.count(), 1);
        assert_eq!(
            model_state(&places.paths(), &places.model()),
            ModelState::Missing
        );
        // A removal that finds nothing still ends, and still sends the event.
        remove_model(&places.request(), notify.as_ref()).unwrap();
        assert_eq!(events.count(), 2);
    }

    #[test]
    fn a_removal_is_busy_while_an_install_or_a_recognition_holds_the_model() {
        let places = Places::serving(serving_both);
        install_in(&places, install::replace);
        let events = Arc::new(Events::default());
        let notify = events.notify();
        for take in [ModelLock::shared, ModelLock::exclusive] {
            let held = take(&places.paths()).unwrap();
            let busy = remove_model(&places.request(), notify.as_ref()).unwrap_err();
            assert_eq!(
                busy,
                SpeechModelRemoveError {
                    code: ModelRemoveErrorCode::Busy,
                    detail: None
                }
            );
            drop(held);
        }
        assert_eq!(events.count(), 0, "a busy removal changed nothing");
        assert!(is_available(&places.paths(), &places.model()));
    }

    #[test]
    fn a_removal_during_an_install_is_busy() {
        let (stalled_sender, stalled) = std::sync::mpsc::channel::<()>();
        let stalled_sender = Mutex::new(stalled_sender);
        let places = Places::with_base(serve_with(move |_, stream| {
            let _ = stream.write_all(&ok_head(VAD_BYTES.len()));
            let _ = stream.flush();
            let _ = stalled_sender.lock().unwrap().send(());
            std::thread::sleep(Duration::from_secs(30));
        }));
        let jobs = Arc::new(ModelInstallJobs::default());
        let events = Arc::new(Events::default());
        let (started, recorder) = start_in(&places, &jobs, install::replace, &events);
        let job_id = started.unwrap().job_id;
        stalled.recv_timeout(Duration::from_secs(10)).unwrap();
        let notify = events.notify();
        let busy = remove_model(&places.request(), notify.as_ref()).unwrap_err();
        assert_eq!(busy.code, ModelRemoveErrorCode::Busy);
        jobs.cancel(job_id);
        wait_for_end(&recorder);
        remove_model(&places.request(), notify.as_ref()).unwrap();
        assert_eq!(events.count(), 1);
    }

    #[test]
    fn a_removal_refuses_an_unsupported_target_and_a_missing_directory() {
        let places = Places::serving(serving_both);
        let events = Arc::new(Events::default());
        let notify = events.notify();
        for (request, code) in [
            (
                Request {
                    supported: false,
                    ..places.request()
                },
                ModelRemoveErrorCode::UnsupportedTarget,
            ),
            (
                Request {
                    model: None,
                    ..places.request()
                },
                ModelRemoveErrorCode::UnsupportedTarget,
            ),
            (
                Request {
                    local_data: None,
                    ..places.request()
                },
                ModelRemoveErrorCode::AppDataUnavailable,
            ),
        ] {
            assert_eq!(
                remove_model(&request, notify.as_ref()).unwrap_err().code,
                code
            );
        }
        assert_eq!(events.count(), 0);
        assert!(!places.paths().lock().exists(), "nothing was made");
    }

    #[test]
    fn the_messages_have_the_shapes_of_the_page() {
        let progress = InstallMessage::Progress {
            phase: PhaseName::Download,
            received: Some(5),
            total: Some(9),
        };
        assert_eq!(
            serde_json::to_value(&progress).unwrap(),
            serde_json::json!({"type": "progress", "phase": "download", "received": 5, "total": 9})
        );
        let install = InstallMessage::Progress {
            phase: PhaseName::Install,
            received: None,
            total: None,
        };
        assert_eq!(
            serde_json::to_value(&install).unwrap(),
            serde_json::json!({"type": "progress", "phase": "install"})
        );
        let failed = InstallMessage::End {
            outcome: Outcome::Failed,
            error: Some(install_error_with(ModelInstallErrorCode::HashMismatch, "x")),
        };
        assert_eq!(
            serde_json::to_value(&failed).unwrap(),
            serde_json::json!({
                "type": "end",
                "outcome": "failed",
                "error": {"code": "hashMismatch", "detail": "x"}
            })
        );
        assert_eq!(
            serde_json::to_value(StartSpeechModelInstallResult { job_id: 3 }).unwrap(),
            serde_json::json!({"jobId": 3})
        );
        assert_eq!(
            serde_json::to_value(SpeechModelRemoveError {
                code: ModelRemoveErrorCode::Busy,
                detail: None
            })
            .unwrap(),
            serde_json::json!({"code": "busy"})
        );
        assert_eq!(ENGINES_CHANGED_EVENT, "speech:engines-changed");
    }

    /// A request for `model` on a target that has the feature, with a local data directory and no
    /// cache directory, which the offer does not read.
    fn offer_request(model: Option<Model>, local_data: &Path) -> Request {
        Request {
            supported: true,
            model,
            local_data: Some(local_data.to_path_buf()),
            cache_root: None,
        }
    }

    #[test]
    fn the_offer_names_the_model_of_the_embedded_manifest() {
        let local = TestDirectory::new();
        let model = manifest::fun_asr_nano().cloned();
        assert!(model.is_some(), "the embedded manifest has the model");
        let offer = offer(&offer_request(model, &local.path)).unwrap();
        assert_eq!(offer.name, "Fun-ASR-Nano-2512 Q8_0");
        assert_eq!(offer.authors, "Tongyi Lab, Alibaba Group");
        assert_eq!(
            offer.license,
            License {
                name: "FunASR Model Open Source License Agreement 1.1".to_owned(),
                url: "https://github.com/modelscope/FunASR/blob/main/MODEL_LICENSE".to_owned(),
            }
        );
        // The sizes of the model file and of the VAD file of the record.
        assert_eq!(offer.download_size, 891_271_072 + 1_241_056);
        assert_eq!(offer.hosts, ["hf-mirror.com", "huggingface.co"]);
        assert_eq!(
            offer.directory,
            local
                .path
                .join("models")
                .join("fun-asr-nano-2512-q8_0")
                .display()
                .to_string()
        );
        // The offer reads nothing and makes nothing.
        assert_eq!(fs::read_dir(&local.path).unwrap().count(), 0);
    }

    #[test]
    fn the_offer_sums_the_sizes_and_names_each_host_once_in_the_order_of_the_download() {
        let local = TestDirectory::new();
        let mut test_model = model("https://a.test/r");
        test_model.files.vad.urls = vec![
            "https://b.test/r/vad.gguf".to_owned(),
            "https://a.test/r/vad.gguf".to_owned(),
        ];
        test_model.files.model.urls = vec![
            "https://a.test/r/model.gguf".to_owned(),
            "https://c.test/r/model.gguf".to_owned(),
            "https://b.test/s/model.gguf".to_owned(),
        ];
        let offer = offer(&offer_request(Some(test_model), &local.path)).unwrap();
        assert_eq!(
            offer.download_size,
            (MODEL_BYTES.len() + VAD_BYTES.len()) as u64
        );
        // The VAD file comes first in the download, then the model file.
        assert_eq!(offer.hosts, ["b.test", "a.test", "c.test"]);
    }

    #[test]
    fn the_offer_refuses_another_target_first_and_then_a_missing_directory() {
        let local = TestDirectory::new();
        let test_model = Some(model("https://a.test/r"));
        for (request, code) in [
            (
                Request {
                    supported: false,
                    local_data: None,
                    ..offer_request(test_model.clone(), &local.path)
                },
                ModelInstallErrorCode::UnsupportedTarget,
            ),
            (
                Request {
                    local_data: None,
                    ..offer_request(None, &local.path)
                },
                ModelInstallErrorCode::UnsupportedTarget,
            ),
            (
                Request {
                    local_data: None,
                    ..offer_request(test_model.clone(), &local.path)
                },
                ModelInstallErrorCode::AppDataUnavailable,
            ),
        ] {
            assert_eq!(offer(&request), Err(install_error(code)));
        }
    }

    #[test]
    fn the_offer_has_the_shape_of_the_page() {
        let offer = SpeechModelOffer {
            name: "Test Model".to_owned(),
            authors: "Test Authors".to_owned(),
            license: License {
                name: "Test Licence".to_owned(),
                url: "https://example.test/LICENSE".to_owned(),
            },
            download_size: 892_512_128,
            hosts: vec!["hf-mirror.com".to_owned(), "huggingface.co".to_owned()],
            directory: "/data/models/test-model".to_owned(),
        };
        assert_eq!(
            serde_json::to_value(&offer).unwrap(),
            serde_json::json!({
                "name": "Test Model",
                "authors": "Test Authors",
                "license": { "name": "Test Licence", "url": "https://example.test/LICENSE" },
                "downloadSize": 892_512_128,
                "hosts": ["hf-mirror.com", "huggingface.co"],
                "directory": "/data/models/test-model"
            })
        );
        assert_eq!(
            serde_json::to_value(install_error(ModelInstallErrorCode::AppDataUnavailable)).unwrap(),
            serde_json::json!({ "code": "appDataUnavailable" })
        );
    }

    #[test]
    fn the_throttle_sends_the_first_and_the_last_download_message_and_each_step() {
        let mut throttle = Throttle::default();
        let start = Instant::now();
        let download = |received| Phase::Download {
            received,
            total: 10,
        };
        assert!(throttle.message(download(0), start).is_some());
        assert!(throttle.message(download(5), start).is_none());
        assert!(throttle
            .message(download(6), start + PROGRESS_INTERVAL)
            .is_some());
        assert!(throttle
            .message(download(10), start + PROGRESS_INTERVAL)
            .is_some());
        assert!(throttle
            .message(Phase::Install, start + PROGRESS_INTERVAL)
            .is_some());
    }
}
