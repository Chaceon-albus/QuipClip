//! The command `speech_engine_status` (ADR 085, "The commands"). Both windows call it: the Speech
//! tab of the Settings window shows the state, and the Recognize Speech dialog of the main window
//! chooses the engine from it.
//!
//! [`speech_engine_status`] gives the state of each engine ([`crate::speech::status`]). With
//! `refresh`, it asks the probe service of the Apple worker for a new probe, which starts when no
//! probe runs. The dialog of Recognize Speech asks for a refresh each time it opens, because macOS
//! can install a locale at any time. Without `refresh`, it gives the last result of the probe,
//! and only the first request of the process starts one.
//!
//! A request can wait for a probe, at most some seconds more than its limit of 10 s. The command
//! is `async` and waits on a blocking task of the async runtime, as the commands of the speech
//! model do, so the wait holds neither the thread of the event loop nor another command.
//!
//! On Windows, the command gives the state of the model, and `appleSpeech` is not available with
//! the reason `unsupportedTarget` (ADR 092). No probe starts there, also with `refresh`, so a
//! request waits for nothing.
//!
//! On a target other than macOS and Windows, the command refuses each request with
//! `unsupportedTarget` before it reads anything ([`crate::speech::SUPPORTED`]).

use crate::speech;
use crate::speech::apple::service::ProbeService;
use crate::speech::apple::version::{self, MacosVersion};
use crate::speech::model::completion::{model_state, ModelState};
use crate::speech::model::manifest::{self, Model};
use crate::speech::model::ModelPaths;
use crate::speech::status::{engine_status, SpeechEngineStatus};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{AppHandle, Manager, State};

/// Stable error codes of [`speech_engine_status`] (ADR 011).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SpeechStatusErrorCode {
    /// The target is not macOS and not Windows (ADR 092, "Scope").
    UnsupportedTarget,
    /// The blocking task of the command did not end normally.
    CommandExecutionFailed,
}

/// The rejection of [`speech_engine_status`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechStatusError {
    pub code: SpeechStatusErrorCode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// What a request reads from the application. `None` stands for a value that this build, the
/// system or Tauri does not give.
struct Request<'a> {
    supported: bool,
    /// Whether the target has `appleSpeech` ([`speech::apple::SUPPORTED`]).
    apple_supported: bool,
    version: Option<MacosVersion>,
    model: Option<&'a Model>,
    local_data: Option<PathBuf>,
}

/// The state of each engine. `refresh` asks for a new probe of the Apple worker.
#[tauri::command]
pub async fn speech_engine_status(
    app: AppHandle,
    probes: State<'_, Arc<ProbeService>>,
    refresh: bool,
) -> Result<SpeechEngineStatus, SpeechStatusError> {
    if !speech::SUPPORTED {
        return Err(unsupported_target());
    }
    let probes = probes.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        status_of(
            &Request {
                supported: speech::SUPPORTED,
                apple_supported: speech::apple::SUPPORTED,
                version: version::current(),
                model: manifest::fun_asr_nano(),
                local_data: app.path().app_local_data_dir().ok(),
            },
            || probes.outcome(refresh),
        )
    })
    .await
    .map_err(|failure| SpeechStatusError {
        code: SpeechStatusErrorCode::CommandExecutionFailed,
        detail: Some(failure.to_string()),
    })?
}

fn unsupported_target() -> SpeechStatusError {
    SpeechStatusError {
        code: SpeechStatusErrorCode::UnsupportedTarget,
        detail: None,
    }
}

/// The body of [`speech_engine_status`], with the request and the probe passed in.
fn status_of(
    request: &Request<'_>,
    probe: impl FnOnce() -> speech::apple::service::ProbeOutcome,
) -> Result<SpeechEngineStatus, SpeechStatusError> {
    if !request.supported {
        return Err(unsupported_target());
    }
    Ok(engine_status(
        request.apple_supported,
        request.version,
        probe,
        || installed_model_state(request.model, request.local_data.as_deref()),
    ))
}

/// The state of the model on the disk. With no manifest or no local data directory, no model can
/// be installed, so the state is `missing`.
fn installed_model_state(
    model: Option<&Model>,
    local_data: Option<&std::path::Path>,
) -> ModelState {
    match (model, local_data) {
        (Some(model), Some(local_data)) => model_state(&ModelPaths::new(local_data, model), model),
        _ => ModelState::Missing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flv::test_support::TestDirectory;
    use crate::speech::apple::probe::{LocaleState, ProbeReport};
    use crate::speech::apple::service::ProbeOutcome;
    use crate::speech::model::completion::write_completion;
    use crate::speech::model::test_support::{model, MODEL_BYTES, VAD_BYTES};
    use crate::speech::status::AppleSpeechReason;
    use std::cell::Cell;
    use std::fs;

    fn report() -> ProbeOutcome {
        let state = LocaleState {
            supported: true,
            installed: true,
        };
        ProbeOutcome::Report(ProbeReport {
            available: true,
            locales: [state; 3],
        })
    }

    #[test]
    fn a_target_without_the_feature_is_refused_before_any_read() {
        let model = model("https://example.test");
        let probed = Cell::new(false);
        let request = Request {
            supported: false,
            apple_supported: false,
            version: MacosVersion::parse("26.1"),
            model: Some(&model),
            local_data: Some(PathBuf::from("local-data")),
        };
        let result = status_of(&request, || {
            probed.set(true);
            report()
        });
        assert_eq!(result, Err(unsupported_target()));
        assert!(!probed.get());
        assert_eq!(
            serde_json::to_value(unsupported_target()).unwrap(),
            serde_json::json!({ "code": "unsupportedTarget" })
        );
    }

    #[test]
    fn windows_gives_the_state_of_the_model_and_never_probes() {
        let directory = TestDirectory::new();
        let model = model("https://example.test");
        let request = Request {
            supported: true,
            apple_supported: false,
            version: None,
            model: Some(&model),
            local_data: Some(directory.path.clone()),
        };
        let paths = ModelPaths::new(&directory.path, &model);
        fs::create_dir_all(paths.directory()).unwrap();
        fs::write(paths.file(&model.files.model), MODEL_BYTES).unwrap();
        fs::write(paths.file(&model.files.vad), VAD_BYTES).unwrap();
        write_completion(&paths, &model).unwrap();
        // The command passes `refresh` only to the probe, which never runs here.
        let status = status_of(&request, || panic!("a probe ran")).unwrap();
        assert_eq!(
            serde_json::to_value(&status).unwrap(),
            serde_json::json!({
                "appleSpeech": {
                    "available": false,
                    "reason": "unsupportedTarget",
                    "locales": []
                },
                "funAsrNano": { "model": "available" }
            })
        );
    }

    #[test]
    fn this_build_has_apple_speech_on_macos_only() {
        assert_eq!(speech::apple::SUPPORTED, cfg!(target_os = "macos"));
        // The feature is on each target that has an engine.
        assert_eq!(
            speech::SUPPORTED,
            cfg!(any(target_os = "macos", target_os = "windows"))
        );
    }

    #[test]
    fn the_command_gives_the_state_of_both_engines() {
        let directory = TestDirectory::new();
        let model = model("https://example.test");
        let request = Request {
            supported: true,
            apple_supported: true,
            version: MacosVersion::parse("26.1"),
            model: Some(&model),
            local_data: Some(directory.path.clone()),
        };
        let status = status_of(&request, report).unwrap();
        assert!(status.apple_speech.available);
        assert_eq!(status.fun_asr_nano.model, ModelState::Missing);

        // A directory with no completion file is incomplete.
        let paths = ModelPaths::new(&directory.path, &model);
        fs::create_dir_all(paths.directory()).unwrap();
        let status = status_of(&request, report).unwrap();
        assert_eq!(status.fun_asr_nano.model, ModelState::Incomplete);

        // Both files with the completion file make the model available.
        fs::write(paths.file(&model.files.model), MODEL_BYTES).unwrap();
        fs::write(paths.file(&model.files.vad), VAD_BYTES).unwrap();
        write_completion(&paths, &model).unwrap();
        let status = status_of(&request, report).unwrap();
        assert_eq!(status.fun_asr_nano.model, ModelState::Available);
    }

    #[test]
    fn macos_before_26_gives_no_probe() {
        let probed = Cell::new(false);
        let request = Request {
            supported: true,
            apple_supported: true,
            version: MacosVersion::parse("15.7"),
            model: None,
            local_data: None,
        };
        let status = status_of(&request, || {
            probed.set(true);
            report()
        })
        .unwrap();
        assert!(!probed.get());
        assert_eq!(
            status.apple_speech.reason,
            Some(AppleSpeechReason::MacosTooOld)
        );
        // No manifest and no local data: no model can be there.
        assert_eq!(status.fun_asr_nano.model, ModelState::Missing);
    }

    #[test]
    fn the_embedded_manifest_names_the_model_of_the_engine() {
        // The command reads the model of the embedded manifest, which must parse.
        assert!(manifest::fun_asr_nano().is_some());
    }
}
