//! The state of each engine, which the command `speech_engine_status` gives to both windows
//! (ADR 085, "The engines").
//!
//! The answer, in JSON:
//!
//! ```json
//! {
//!   "appleSpeech": {
//!     "available": true,
//!     "locales": [
//!       { "language": "zh", "locale": "zh-CN", "supported": true, "installed": true },
//!       { "language": "en", "locale": "en-US", "supported": true, "installed": false },
//!       { "language": "ja", "locale": "ja-JP", "supported": false, "installed": false }
//!     ]
//!   },
//!   "funAsrNano": { "model": "available" }
//! }
//! ```
//!
//! `appleSpeech` exists only on macOS. On Windows, `available` is false with the reason
//! `unsupportedTarget`, `locales` is empty, and QuipClip starts no worker (ADR 092).
//!
//! On macOS, `appleSpeech` is available when all three conditions of ADR 085 are true. The first
//! that is false gives the `reason`, a stable code (ADR 011), and `available` is then false:
//!
//! 1. `macosVersionUnknown`: `kern.osproductversion` gave no version. `macosTooOld`: the version is
//!    lower than 26.0. With either, QuipClip does not start the worker.
//! 2. `probeFailed`: the probe of the worker failed. `speechUnavailable`:
//!    `SpeechTranscriber.isAvailable` is false.
//! 3. `noSupportedLocale`: no locale of the three is supported.
//!
//! With `probeFailed`, `detail` gives the cause in English, such as the error of the system when
//! the worker did not start (ADR 011). It has at most [`MAX_DETAIL`] bytes, and no other reason
//! has it. The log line of the failure also has the end of the stderr of the worker.
//!
//! `locales` holds the three languages in the order Chinese, English, Japanese when the probe gave
//! a line, and it is empty when no probe ran or the probe failed. A locale that is `supported` and
//! not `installed` is one whose assets macOS downloads before a recognition.
//!
//! `funAsrNano` gives the state of the model on the disk: `missing` (nothing at the place of the
//! model directory), `incomplete` (the model is not available, and QuipClip cannot confirm that
//! nothing is at the place of the model directory; Remove Model is offered for it) or
//! `available`. The engine is available when the state is `available`.
//!
//! The model state is read after the request gets the result of the probe, so it is the state at
//! the end of the request. The state of `appleSpeech` can be older: a request without `refresh`
//! gets the kept result of an earlier probe, and a request that waited past the grace of the
//! probe service gets a failure while the probe can still run.

use super::apple::probe::{ProbeReport, LOCALES};
use super::apple::service::ProbeOutcome;
use super::apple::version::MacosVersion;
use super::model::completion::ModelState;
use serde::{Deserialize, Serialize};

/// The most bytes of the `detail` of `probeFailed`. A longer cause is cut at a character and
/// ends with `…`.
pub const MAX_DETAIL: usize = 1024;

/// A language of a recognition (ADR 085, "The engines"), with the code of its ISO 639-1 name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Language {
    Zh,
    En,
    Ja,
}

impl Language {
    /// The place of the language in [`LOCALES`] and in the locales of a probe report.
    #[must_use]
    pub fn index(self) -> usize {
        match self {
            Self::Zh => 0,
            Self::En => 1,
            Self::Ja => 2,
        }
    }

    /// The locale of the language that the Apple worker takes.
    #[must_use]
    pub fn locale(self) -> &'static str {
        LOCALES[self.index()]
    }

    /// The code of the language that the transcribe worker takes.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::Zh => "zh",
            Self::En => "en",
            Self::Ja => "ja",
        }
    }
}

/// The languages in the order of [`LOCALES`].
const LANGUAGES: [Language; 3] = [Language::Zh, Language::En, Language::Ja];

/// Why `appleSpeech` is not available. `src/features/speech/types.ts` lists the same names in the
/// same order, and a test there reads this enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AppleSpeechReason {
    /// The target does not have the engine: it is not macOS (ADR 092).
    UnsupportedTarget,
    /// `kern.osproductversion` gave no version of macOS.
    MacosVersionUnknown,
    /// The version of macOS is lower than 26.0.
    MacosTooOld,
    /// The probe of the Apple worker failed. `detail` and a line of the log give the cause.
    ProbeFailed,
    /// `SpeechTranscriber.isAvailable` is false.
    SpeechUnavailable,
    /// None of the three locales is supported.
    NoSupportedLocale,
}

/// The state of one language of `appleSpeech`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocaleStatus {
    pub language: Language,
    /// The locale that the worker takes, such as `zh-CN`.
    pub locale: &'static str,
    pub supported: bool,
    /// False for a supported locale whose assets macOS downloads before a recognition.
    pub installed: bool,
}

/// The state of `appleSpeech`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppleSpeechStatus {
    pub available: bool,
    /// Present exactly when `available` is false.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<AppleSpeechReason>,
    /// The cause of `probeFailed`, at most [`MAX_DETAIL`] bytes. Absent with each other reason.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// The three languages when the probe gave a line, else empty.
    pub locales: Vec<LocaleStatus>,
}

/// The state of `funAsrNano`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FunAsrNanoStatus {
    pub model: ModelState,
}

/// The answer of `speech_engine_status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechEngineStatus {
    pub apple_speech: AppleSpeechStatus,
    pub fun_asr_nano: FunAsrNanoStatus,
}

/// The state of both engines. `apple_supported` says whether the target has `appleSpeech`
/// ([`super::apple::SUPPORTED`]). `probe` runs only on macOS 26.0 or later, and `model_state` runs
/// after it.
pub fn engine_status(
    apple_supported: bool,
    version: Option<MacosVersion>,
    probe: impl FnOnce() -> ProbeOutcome,
    model_state: impl FnOnce() -> ModelState,
) -> SpeechEngineStatus {
    let apple_speech = apple_speech_status(apple_supported, version, probe);
    SpeechEngineStatus {
        apple_speech,
        fun_asr_nano: FunAsrNanoStatus {
            model: model_state(),
        },
    }
}

/// The state of `appleSpeech`: the target first (ADR 092), and then the conditions of ADR 085 in
/// their order.
fn apple_speech_status(
    supported: bool,
    version: Option<MacosVersion>,
    probe: impl FnOnce() -> ProbeOutcome,
) -> AppleSpeechStatus {
    let not_available = |reason, locales| AppleSpeechStatus {
        available: false,
        reason: Some(reason),
        detail: None,
        locales,
    };
    if !supported {
        return not_available(AppleSpeechReason::UnsupportedTarget, Vec::new());
    }
    match version {
        None => return not_available(AppleSpeechReason::MacosVersionUnknown, Vec::new()),
        Some(version) if !version.runs_apple_worker() => {
            return not_available(AppleSpeechReason::MacosTooOld, Vec::new())
        }
        Some(_) => {}
    }
    let report = match probe() {
        ProbeOutcome::Report(report) => report,
        ProbeOutcome::Failed(failure) => {
            return AppleSpeechStatus {
                detail: Some(bounded_detail(&failure.detail)),
                ..not_available(AppleSpeechReason::ProbeFailed, Vec::new())
            }
        }
    };
    let locales = locale_statuses(&report);
    if !report.available {
        not_available(AppleSpeechReason::SpeechUnavailable, locales)
    } else if !report.supports_a_locale() {
        not_available(AppleSpeechReason::NoSupportedLocale, locales)
    } else {
        AppleSpeechStatus {
            available: true,
            reason: None,
            detail: None,
            locales,
        }
    }
}

/// `detail` cut to at most [`MAX_DETAIL`] bytes at a character, with `…` at the end of a cut text.
fn bounded_detail(detail: &str) -> String {
    if detail.len() <= MAX_DETAIL {
        return detail.to_owned();
    }
    let mut end = MAX_DETAIL - '…'.len_utf8();
    while !detail.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &detail[..end])
}

fn locale_statuses(report: &ProbeReport) -> Vec<LocaleStatus> {
    LANGUAGES
        .into_iter()
        .zip(LOCALES)
        .zip(report.locales)
        .map(|((language, locale), state)| LocaleStatus {
            language,
            locale,
            supported: state.supported,
            installed: state.installed,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::speech::apple::probe::LocaleState;
    use crate::speech::apple::service::{ProbeFailure, ProbeFailureKind};
    use serde_json::json;
    use std::cell::Cell;

    fn version(text: &str) -> Option<MacosVersion> {
        Some(MacosVersion::parse(text).unwrap())
    }

    fn report(available: bool, supported: [bool; 3], installed: [bool; 3]) -> ProbeOutcome {
        let state = |index: usize| LocaleState {
            supported: supported[index],
            installed: installed[index],
        };
        ProbeOutcome::Report(ProbeReport {
            available,
            locales: [state(0), state(1), state(2)],
        })
    }

    fn probe_failure() -> ProbeOutcome {
        ProbeOutcome::Failed(ProbeFailure {
            kind: ProbeFailureKind::TimedOut,
            detail: "the probe ran longer than 10000 ms".to_owned(),
            stderr: String::new(),
        })
    }

    /// The state of `appleSpeech` on macOS, and whether the probe ran.
    fn apple(version: Option<MacosVersion>, outcome: ProbeOutcome) -> (AppleSpeechStatus, bool) {
        let probed = Cell::new(false);
        let status = engine_status(
            true,
            version,
            || {
                probed.set(true);
                outcome
            },
            || ModelState::Missing,
        );
        (status.apple_speech, probed.get())
    }

    #[test]
    fn each_language_has_its_place_its_locale_its_code_and_its_name() {
        for (place, language) in LANGUAGES.into_iter().enumerate() {
            assert_eq!(language.index(), place);
            assert_eq!(language.locale(), LOCALES[place]);
            let name = serde_json::to_value(language).unwrap();
            assert_eq!(name, language.code());
            assert_eq!(serde_json::from_value::<Language>(name).unwrap(), language);
        }
        assert!(serde_json::from_value::<Language>(serde_json::json!("de")).is_err());
    }

    #[test]
    fn a_target_without_the_engine_gives_its_reason_and_no_probe() {
        // The target decides first, whatever the version and the probe would give (ADR 092).
        for version in [None, version("15.7.1"), version("26.1")] {
            let status = engine_status(
                false,
                version,
                || -> ProbeOutcome { panic!("a probe ran") },
                || ModelState::Available,
            );
            assert_eq!(
                serde_json::to_value(&status).unwrap(),
                json!({
                    "appleSpeech": {
                        "available": false,
                        "reason": "unsupportedTarget",
                        "locales": []
                    },
                    "funAsrNano": { "model": "available" }
                }),
                "{version:?}"
            );
        }
    }

    #[test]
    fn the_worker_does_not_start_before_macos_26_or_with_no_version() {
        for (version, reason) in [
            (None, AppleSpeechReason::MacosVersionUnknown),
            (version("15.7.1"), AppleSpeechReason::MacosTooOld),
            (version("25.9"), AppleSpeechReason::MacosTooOld),
        ] {
            let (status, probed) = apple(version, report(true, [true; 3], [true; 3]));
            assert!(!probed, "{version:?}");
            assert_eq!(
                status,
                AppleSpeechStatus {
                    available: false,
                    reason: Some(reason),
                    detail: None,
                    locales: Vec::new(),
                }
            );
        }
    }

    #[test]
    fn apple_speech_is_available_with_a_probe_line_that_supports_a_locale() {
        for text in ["26.0", "26.1", "27.3"] {
            let (status, probed) = apple(
                version(text),
                report(true, [true, true, false], [true, false, false]),
            );
            assert!(probed);
            assert!(status.available, "{text}");
            assert_eq!(status.reason, None);
            assert_eq!(
                status.locales,
                vec![
                    LocaleStatus {
                        language: Language::Zh,
                        locale: "zh-CN",
                        supported: true,
                        installed: true,
                    },
                    LocaleStatus {
                        language: Language::En,
                        locale: "en-US",
                        supported: true,
                        installed: false,
                    },
                    LocaleStatus {
                        language: Language::Ja,
                        locale: "ja-JP",
                        supported: false,
                        installed: false,
                    },
                ]
            );
        }
        // One supported locale is enough, also when it is not installed.
        let (status, _) = apple(
            version("26.0"),
            report(true, [false, false, true], [false; 3]),
        );
        assert!(status.available);
    }

    #[test]
    fn each_condition_that_is_false_gives_its_reason() {
        let (status, _) = apple(version("26.0"), probe_failure());
        assert_eq!(status.reason, Some(AppleSpeechReason::ProbeFailed));
        assert!(!status.available);
        assert!(status.locales.is_empty());
        assert_eq!(
            status.detail.as_deref(),
            Some("the probe ran longer than 10000 ms")
        );

        let (status, _) = apple(version("26.0"), report(false, [true; 3], [true; 3]));
        assert_eq!(status.reason, Some(AppleSpeechReason::SpeechUnavailable));
        assert_eq!(status.detail, None);
        assert!(!status.available);
        // The probe gave the locales, so the tab can still show them.
        assert_eq!(status.locales.len(), 3);

        let (status, _) = apple(version("26.0"), report(true, [false; 3], [false; 3]));
        assert_eq!(status.reason, Some(AppleSpeechReason::NoSupportedLocale));
        assert!(!status.available);
        assert_eq!(status.locales.len(), 3);

        // `isAvailable` comes before the locales.
        let (status, _) = apple(version("26.0"), report(false, [false; 3], [false; 3]));
        assert_eq!(status.reason, Some(AppleSpeechReason::SpeechUnavailable));
    }

    #[test]
    fn a_failed_probe_gives_its_cause_with_a_bound() {
        // The error of the system when the worker did not start (ADR 011).
        let start = ProbeOutcome::Failed(ProbeFailure {
            kind: ProbeFailureKind::StartFailed,
            detail: "the worker did not start: Permission denied (os error 13)".to_owned(),
            stderr: "the stderr goes to the log only".to_owned(),
        });
        let (status, _) = apple(version("26.0"), start);
        assert_eq!(
            status.detail.as_deref(),
            Some("the worker did not start: Permission denied (os error 13)")
        );

        // A cause at the bound stays whole. A longer one is cut at a character.
        let whole = "a".repeat(MAX_DETAIL);
        assert_eq!(bounded_detail(&whole), whole);
        let long = format!("{}{}", "a".repeat(MAX_DETAIL - 4), "語".repeat(10));
        let cut = bounded_detail(&long);
        assert!(cut.len() <= MAX_DETAIL, "{}", cut.len());
        assert!(cut.ends_with('…'));
        assert_eq!(cut, format!("{}…", "a".repeat(MAX_DETAIL - 4)));
        let failure = ProbeOutcome::Failed(ProbeFailure {
            kind: ProbeFailureKind::InvalidOutput,
            detail: long,
            stderr: String::new(),
        });
        let (status, _) = apple(version("26.0"), failure);
        assert_eq!(status.detail, Some(cut));
    }

    #[test]
    fn the_model_state_is_read_after_the_probe() {
        let order = std::cell::RefCell::new(Vec::new());
        let status = engine_status(
            true,
            version("26.0"),
            || {
                order.borrow_mut().push("probe");
                report(true, [true; 3], [true; 3])
            },
            || {
                order.borrow_mut().push("model");
                ModelState::Incomplete
            },
        );
        assert_eq!(*order.borrow(), vec!["probe", "model"]);
        assert_eq!(status.fun_asr_nano.model, ModelState::Incomplete);
    }

    #[test]
    fn the_answer_has_the_shape_that_the_page_reads() {
        let status = engine_status(
            true,
            version("26.1"),
            || report(true, [true, true, false], [true, false, false]),
            || ModelState::Available,
        );
        assert_eq!(
            serde_json::to_value(&status).unwrap(),
            json!({
                "appleSpeech": {
                    "available": true,
                    "locales": [
                        { "language": "zh", "locale": "zh-CN", "supported": true, "installed": true },
                        { "language": "en", "locale": "en-US", "supported": true, "installed": false },
                        { "language": "ja", "locale": "ja-JP", "supported": false, "installed": false }
                    ]
                },
                "funAsrNano": { "model": "available" }
            })
        );
        let status = engine_status(true, None, probe_failure, || ModelState::Missing);
        assert_eq!(
            serde_json::to_value(&status).unwrap(),
            json!({
                "appleSpeech": {
                    "available": false,
                    "reason": "macosVersionUnknown",
                    "locales": []
                },
                "funAsrNano": { "model": "missing" }
            })
        );
        let status = engine_status(true, version("26.0"), probe_failure, || {
            ModelState::Incomplete
        });
        assert_eq!(
            serde_json::to_value(&status).unwrap(),
            json!({
                "appleSpeech": {
                    "available": false,
                    "reason": "probeFailed",
                    "detail": "the probe ran longer than 10000 ms",
                    "locales": []
                },
                "funAsrNano": { "model": "incomplete" }
            })
        );
    }

    #[test]
    fn each_reason_and_model_state_has_its_stable_code() {
        for (reason, code) in [
            (AppleSpeechReason::UnsupportedTarget, "unsupportedTarget"),
            (
                AppleSpeechReason::MacosVersionUnknown,
                "macosVersionUnknown",
            ),
            (AppleSpeechReason::MacosTooOld, "macosTooOld"),
            (AppleSpeechReason::ProbeFailed, "probeFailed"),
            (AppleSpeechReason::SpeechUnavailable, "speechUnavailable"),
            (AppleSpeechReason::NoSupportedLocale, "noSupportedLocale"),
        ] {
            assert_eq!(serde_json::to_value(reason).unwrap(), json!(code));
        }
        for (state, code) in [
            (ModelState::Missing, "missing"),
            (ModelState::Incomplete, "incomplete"),
            (ModelState::Available, "available"),
        ] {
            assert_eq!(serde_json::to_value(state).unwrap(), json!(code));
        }
    }
}
