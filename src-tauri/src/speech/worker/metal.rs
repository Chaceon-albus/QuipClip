//! The recognizer of the transcribe worker on macOS: Fun-ASR-Nano on Metal, one segment at a time
//! (ADR 085, "The workers").

use transcribe_cpp::{Backend, Model, ModelOptions, RunOptions, Session};

use super::args::Request;
use super::failure::{Failure, RECOGNITION_FAILED};
use super::model::{check_language, load_failed, run_options, text_of};
use super::queue::Transcribe;

/// The session of the model, with the options of each run.
pub(super) struct Recognizer {
    session: Session,
    options: RunOptions,
}

impl Recognizer {
    /// Loads the model with Metal.
    pub(super) fn load(request: &Request) -> Result<Self, Failure> {
        let model = Model::load_with(
            &request.model,
            &ModelOptions {
                backend: Backend::Metal,
                ..ModelOptions::default()
            },
        )
        .map_err(|error| load_failed("model", error))?;
        check_language(&model, request.language)?;
        let session = model
            .session()
            .map_err(|error| load_failed("model", error))?;
        Ok(Self {
            session,
            options: run_options(request.language),
        })
    }

    /// The model, for the diagnostics.
    pub(super) fn model(&self) -> Model {
        self.session.model()
    }
}

impl Transcribe for Recognizer {
    /// One segment: no test of batches ran on macOS (ADR 092, "Out of scope").
    fn largest_batch(&self) -> usize {
        1
    }

    fn transcribe(&mut self, audio: &[&[f32]]) -> Result<Vec<String>, Failure> {
        audio
            .iter()
            .map(|audio| {
                text_of(self.session.run(audio, &self.options)).map_err(|error| {
                    Failure::new(
                        RECOGNITION_FAILED,
                        format!("the recognition of a segment failed: {error}"),
                    )
                })
            })
            .collect()
    }
}
