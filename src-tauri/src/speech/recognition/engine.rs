//! The engine of a recognition (ADR 085, "The engines" and "The commands").
//!
//! A request names its engine and its language. The start refuses an engine that is not available
//! now with `engineUnavailable`, and never chooses the other engine:
//!
//! - `appleSpeech` is available when this target has the engine ([`apple::SUPPORTED`], macOS
//!   alone), this version of macOS runs the Apple worker, and the last result of the probe service
//!   says that the Speech framework is available and supports the locale of the language
//!   ([`check_apple_speech`]). The start starts no probe and waits for none: the Recognize Speech
//!   dialog asks for a new probe when it opens. A locale that macOS has not installed passes,
//!   because the worker asks macOS to install it. For a request that allows no download, the
//!   worker fails instead ([`Worker::local_only`]). On Windows, the start refuses each request
//!   that names this engine (ADR 092).
//! - `funAsrNano` is available when the manifest of this build names the model, the folder of
//!   the local data is known, the start takes a shared lock of the model, and the model is
//!   available while the start holds that lock ([`locate_model`], [`lock_model`],
//!   [`check_model`]). An exclusive lock of the model, which this process or another QuipClip
//!   process holds, gives `busy` ("The model lock").
//!   The recognition holds the shared lock until its end.
//!
//! [`Worker`] makes the command of the worker of the engine.

use crate::procutil::command_without_console;
use crate::speech::apple::service::ProbeOutcome;
use crate::speech::apple::version::MacosVersion;
use crate::speech::model::completion::{model_state, ModelState};
use crate::speech::model::lock::{LockError, ModelLock};
use crate::speech::model::manifest::Model;
use crate::speech::model::ModelPaths;
use crate::speech::status::Language;
use crate::speech::{apple, worker};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The most bytes of the detail of a failed probe that a refusal keeps.
const MAX_PROBE_DETAIL: usize = 1024;

/// The argument after the locale with which the Apple worker downloads nothing. `Worker.swift` has
/// the same text. A worker that does not know it refuses its command line, so it downloads nothing
/// either.
const LOCAL_ONLY_ARGUMENT: &str = "--local-only";

/// An engine of a recognition (ADR 085, "The engines").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Engine {
    AppleSpeech,
    FunAsrNano,
}

/// Why the start refuses the engine of a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineRefusal {
    /// Another task holds the exclusive lock of the model.
    Busy,
    /// The engine is not available now. The text says why.
    Unavailable(String),
}

/// The worker of a recognition, with what its command line names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Worker {
    /// The Apple worker, with the locale of the language. With `local_only`, it fails when macOS
    /// must install the assets of the locale, and downloads nothing.
    AppleSpeech {
        language: Language,
        local_only: bool,
    },
    /// The transcribe worker: the current executable with `--speech-worker`.
    FunAsrNano {
        model: PathBuf,
        vad: PathBuf,
        language: Language,
    },
}

/// The arguments of the Apple worker for a recognition.
fn apple_arguments(language: Language, local_only: bool) -> Vec<&'static str> {
    let mut arguments = vec![language.locale()];
    if local_only {
        arguments.push(LOCAL_ONLY_ARGUMENT);
    }
    arguments
}

impl Worker {
    /// This worker for a request that allows no download. The transcribe worker never downloads,
    /// so it does not change.
    pub fn local_only(self) -> Self {
        match self {
            Self::AppleSpeech { language, .. } => Self::AppleSpeech {
                language,
                local_only: true,
            },
            transcribe @ Self::FunAsrNano { .. } => transcribe,
        }
    }

    /// The command of the worker, with no console window (ADR 018). The run sets its standard
    /// streams.
    ///
    /// # Errors
    ///
    /// The error of the system when the place of the worker cannot be found or read. The start
    /// of the recognition reports it as `workerStartFailed`.
    pub fn command(&self) -> io::Result<Command> {
        match self {
            Self::AppleSpeech {
                language,
                local_only,
            } => {
                let mut command = command_without_console(apple::worker_path()?);
                command.args(apple_arguments(*language, *local_only));
                Ok(command)
            }
            Self::FunAsrNano {
                model,
                vad,
                language,
            } => {
                let executable = std::env::current_exe()?;
                let mut command = command_without_console(executable);
                command
                    .arg(worker::ARGUMENT)
                    .arg("--model")
                    .arg(model)
                    .arg("--vad")
                    .arg(vad)
                    .arg("--language")
                    .arg(language.code());
                Ok(command)
            }
        }
    }
}

/// Check that `appleSpeech` is available for `language` now: this target has the engine
/// (`supported`, [`apple::SUPPORTED`] in the application), `version` runs the Apple worker, and
/// `last`, the last result of the probe service, is a report that says that the Speech framework
/// is available and supports the locale of the language.
///
/// # Errors
///
/// [`EngineRefusal::Unavailable`] with the first condition that is false.
pub fn check_apple_speech(
    supported: bool,
    version: Option<MacosVersion>,
    last: Option<&ProbeOutcome>,
    language: Language,
) -> Result<Worker, EngineRefusal> {
    let unavailable = |reason: String| Err(EngineRefusal::Unavailable(reason));
    if !supported {
        return unavailable("this system does not have the engine appleSpeech".to_owned());
    }
    match version {
        None => return unavailable("the version of macOS cannot be read".to_owned()),
        Some(version) if !version.runs_apple_worker() => {
            return unavailable(format!(
                "macOS {}.{}.{} does not run the Apple worker",
                version.major, version.minor, version.patch
            ))
        }
        Some(_) => {}
    }
    match last {
        None => unavailable("no probe of the Apple worker ended".to_owned()),
        Some(ProbeOutcome::Failed(failure)) => unavailable(format!(
            "the last probe of the Apple worker failed: {}",
            bounded(&failure.detail, MAX_PROBE_DETAIL)
        )),
        Some(ProbeOutcome::Report(report)) if !report.available => {
            unavailable("the Speech framework is not available".to_owned())
        }
        Some(ProbeOutcome::Report(report)) if !report.locales[language.index()].supported => {
            unavailable(format!(
                "the Speech framework does not support {}",
                language.locale()
            ))
        }
        Some(ProbeOutcome::Report(_)) => Ok(Worker::AppleSpeech {
            language,
            local_only: false,
        }),
    }
}

/// The places of the model of `funAsrNano`.
///
/// # Errors
///
/// [`EngineRefusal::Unavailable`] when the manifest of this build names no such model, or when
/// the folder of the local data of the application is not known.
pub fn locate_model<'a>(
    model: Option<&'a Model>,
    local_data: Option<&Path>,
) -> Result<(&'a Model, ModelPaths), EngineRefusal> {
    let model = model.ok_or_else(|| {
        EngineRefusal::Unavailable("this build names no model of the engine".to_owned())
    })?;
    let local_data = local_data.ok_or_else(|| {
        EngineRefusal::Unavailable(
            "the folder of the local data of the application is not known".to_owned(),
        )
    })?;
    Ok((model, ModelPaths::new(local_data, model)))
}

/// Take a shared lock of the model at `paths`, with no wait.
///
/// # Errors
///
/// [`EngineRefusal::Busy`] when another task holds the exclusive lock, and
/// [`EngineRefusal::Unavailable`] when the lock fails for another reason.
pub fn lock_model(paths: &ModelPaths) -> Result<ModelLock, EngineRefusal> {
    ModelLock::shared(paths).map_err(|error| match error {
        LockError::Busy => EngineRefusal::Busy,
        LockError::Io(_) => {
            EngineRefusal::Unavailable(format!("the model cannot be locked: {error}"))
        }
    })
}

/// Check that `model` is available at `paths`, while the caller holds its shared lock, and give
/// its worker for `language`.
///
/// # Errors
///
/// [`EngineRefusal::Unavailable`] when the model is missing or incomplete.
pub fn check_model(
    model: &Model,
    paths: &ModelPaths,
    language: Language,
) -> Result<Worker, EngineRefusal> {
    match model_state(paths, model) {
        ModelState::Available => Ok(Worker::FunAsrNano {
            model: paths.file(&model.files.model),
            vad: paths.file(&model.files.vad),
            language,
        }),
        ModelState::Missing => Err(EngineRefusal::Unavailable(
            "the model is not installed".to_owned(),
        )),
        ModelState::Incomplete => Err(EngineRefusal::Unavailable(
            "the model is incomplete".to_owned(),
        )),
    }
}

/// `text` cut to at most `max` bytes at a character, with `…` at the end of a cut text.
pub(crate) fn bounded(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut end = max - '…'.len_utf8();
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::speech::apple::probe::{LocaleState, ProbeReport};
    use crate::speech::apple::service::{ProbeFailure, ProbeFailureKind};

    const TAHOE: MacosVersion = MacosVersion {
        major: 26,
        minor: 1,
        patch: 0,
    };

    fn report(available: bool, supported: [bool; 3]) -> ProbeOutcome {
        ProbeOutcome::Report(ProbeReport {
            available,
            locales: supported.map(|supported| LocaleState {
                supported,
                installed: false,
            }),
        })
    }

    fn reason(result: Result<Worker, EngineRefusal>) -> String {
        match result {
            Err(EngineRefusal::Unavailable(reason)) => reason,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn apple_speech_needs_the_version_and_a_report_that_supports_the_locale() {
        let good = report(true, [true, false, true]);
        assert_eq!(
            check_apple_speech(true, Some(TAHOE), Some(&good), Language::Zh),
            Ok(Worker::AppleSpeech {
                language: Language::Zh,
                local_only: false,
            })
        );
        assert_eq!(
            reason(check_apple_speech(
                true,
                Some(TAHOE),
                Some(&good),
                Language::En
            )),
            "the Speech framework does not support en-US"
        );
        assert_eq!(
            reason(check_apple_speech(true, None, Some(&good), Language::Zh)),
            "the version of macOS cannot be read"
        );
        // A target without the engine refuses it before it looks at the version (ADR 092).
        for version in [None, Some(TAHOE)] {
            assert_eq!(
                reason(check_apple_speech(
                    false,
                    version,
                    Some(&good),
                    Language::Zh
                )),
                "this system does not have the engine appleSpeech"
            );
        }
        let sequoia = MacosVersion {
            major: 15,
            minor: 7,
            patch: 2,
        };
        assert_eq!(
            reason(check_apple_speech(
                true,
                Some(sequoia),
                Some(&good),
                Language::Zh
            )),
            "macOS 15.7.2 does not run the Apple worker"
        );
        assert_eq!(
            reason(check_apple_speech(true, Some(TAHOE), None, Language::Zh)),
            "no probe of the Apple worker ended"
        );
        assert_eq!(
            reason(check_apple_speech(
                true,
                Some(TAHOE),
                Some(&report(false, [true; 3])),
                Language::Ja
            )),
            "the Speech framework is not available"
        );
        let failed = ProbeOutcome::Failed(ProbeFailure {
            kind: ProbeFailureKind::StartFailed,
            detail: "é".repeat(4000),
            stderr: String::new(),
        });
        let text = reason(check_apple_speech(
            true,
            Some(TAHOE),
            Some(&failed),
            Language::Ja,
        ));
        assert!(text.starts_with("the last probe of the Apple worker failed: é"));
        assert!(text.len() <= 60 + MAX_PROBE_DETAIL, "{}", text.len());
        assert!(text.ends_with('…'));
    }

    #[test]
    fn the_worker_commands_name_their_arguments() {
        let transcribe = Worker::FunAsrNano {
            model: PathBuf::from("/m/model.gguf"),
            vad: PathBuf::from("/m/vad.gguf"),
            language: Language::Ja,
        }
        .command()
        .unwrap();
        assert_eq!(
            transcribe.get_program(),
            std::env::current_exe().unwrap().as_os_str()
        );
        let arguments: Vec<_> = transcribe.get_args().collect();
        assert_eq!(
            arguments,
            [
                "--speech-worker",
                "--model",
                "/m/model.gguf",
                "--vad",
                "/m/vad.gguf",
                "--language",
                "ja"
            ]
        );
    }

    #[test]
    fn the_apple_worker_gets_the_argument_that_forbids_a_download_only_when_asked() {
        assert_eq!(apple_arguments(Language::Ja, false), ["ja-JP"]);
        assert_eq!(
            apple_arguments(Language::Ja, true),
            ["ja-JP", "--local-only"]
        );
        // The worker is another program, so its source must know the argument and the refusal.
        let worker = include_str!("../../../speech-apple/Worker.swift");
        let declared = format!("let localOnlyArgument = \"{LOCAL_ONLY_ARGUMENT}\"");
        assert!(worker.contains(&declared));
        let output = include_str!("../../../speech-apple/Output.swift");
        assert!(output.contains("case assetsNotInstalled"));
    }

    #[test]
    fn the_engines_have_their_wire_names() {
        assert_eq!(
            serde_json::from_str::<Engine>(r#""appleSpeech""#).unwrap(),
            Engine::AppleSpeech
        );
        assert_eq!(
            serde_json::from_str::<Engine>(r#""funAsrNano""#).unwrap(),
            Engine::FunAsrNano
        );
        assert!(serde_json::from_str::<Engine>(r#""whisper""#).is_err());
    }
}
