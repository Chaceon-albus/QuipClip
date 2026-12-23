//! What the recognizers of the two platforms share in the transcribe worker: the check of the
//! model, the options of a recognition, and the text of a result (ADR 085, "The workers").

use std::fmt::Display;

use transcribe_cpp::{Error, Itn, Model, RunOptions, Transcript};

use super::args::Language;
use super::failure::{diagnostic, Failure, MODEL_LOAD_FAILED};

/// The failure of a load. `what` is `model` or `VAD`.
pub(super) fn load_failed(what: &str, error: impl Display) -> Failure {
    Failure::new(
        MODEL_LOAD_FAILED,
        format!("the {what} cannot be loaded: {error}"),
    )
}

/// Fails when the model does not list `language`.
///
/// The model of the manifest lists `zh`, `en` and `ja`. A model that does not list the language is
/// another model, so it fails here, before the worker reads any audio. An empty list fails too:
/// transcribe.cpp gives one when the GGUF has no `general.languages`, and then skips its own check
/// of the language at each run.
pub(super) fn check_language(model: &Model, language: Language) -> Result<(), Failure> {
    let languages = model
        .capabilities()
        .map_err(|error| load_failed("model", error))?
        .languages;
    let code = language.code();
    if languages.iter().any(|language| language == code) {
        return Ok(());
    }
    let listed = if languages.is_empty() {
        "no language".to_owned()
    } else {
        format!("only {}", languages.join(", "))
    };
    Err(Failure::new(
        MODEL_LOAD_FAILED,
        format!("the model does not list the language {code}: it lists {listed}"),
    ))
}

/// The options of each run: the language, with the inverse text normalization on.
pub(super) fn run_options(language: Language) -> RunOptions {
    RunOptions {
        language: Some(language.code().to_owned()),
        itn: Itn::On,
        ..RunOptions::default()
    }
}

/// The text of the result of one segment.
///
/// A decode that reached its budget, or that transcribe.cpp stopped because the text began to
/// repeat, keeps the text before that point. One such segment must not fail the recognition of the
/// whole export, so the worker keeps that text and notes the fault on stderr.
pub(super) fn text_of(result: Result<Transcript, Error>) -> Result<String, Error> {
    match result {
        Ok(transcript) => Ok(transcript.text),
        Err(error @ (Error::OutputTruncated { .. } | Error::OutputRepetition { .. })) => {
            diagnostic(format_args!(
                "{error}; the segment keeps the text before it"
            ));
            Ok(error
                .partial()
                .map(|transcript| transcript.text.clone())
                .unwrap_or_default())
        }
        Err(error) => Err(error),
    }
}
