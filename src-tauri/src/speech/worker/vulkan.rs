//! The recognizer of the transcribe worker on Windows: Fun-ASR-Nano on a discrete GPU with Vulkan
//! or on the CPU, in batches of segments (ADR 092, "The worker"). `batch` has the rules, and this
//! module does what they say with the library.

use std::path::{Path, PathBuf};

use transcribe_cpp::{Backend, Device, Error, Model, ModelOptions, RunOptions, Session};

use super::args::Request;
use super::batch::{choose_device, BatchError, Batches, Choice, DeviceFacts, LoadedModel};
use super::failure::{diagnostic, Failure};
use super::model::{check_language, load_failed, run_options, text_of};
use super::queue::Transcribe;

/// The model on its device, and the size of its batches.
pub(super) struct Recognizer {
    loaded: Loaded,
    batches: Batches,
}

impl Recognizer {
    /// Loads the model on the discrete GPU. When there is none, or when the load or the session
    /// fails there for any reason, it loads the model on the CPU.
    pub(super) fn load(request: &Request) -> Result<Self, Failure> {
        let options = run_options(request.language);
        let devices = transcribe_cpp::devices();
        let facts: Vec<DeviceFacts> = devices
            .iter()
            .map(|device| DeviceFacts {
                kind: &device.kind,
                device_type: device.device_type,
                memory_free: device.memory_free,
            })
            .collect();
        let on_gpu = match choose_device(&facts) {
            Choice::Gpu { index, largest } => {
                let device = &devices[index];
                match Loaded::open(&request.model, Some(device), &options) {
                    Ok(loaded) => {
                        diagnostic(format_args!(
                            "the recognition runs on {} ({}, {} MiB free) in batches of at most \
                             {largest}",
                            device.description,
                            device.name,
                            device.memory_free >> 20
                        ));
                        Some(Self {
                            loaded,
                            batches: Batches::on_gpu(largest),
                        })
                    }
                    Err(error) => {
                        diagnostic(format_args!(
                            "the model cannot be used on {} ({}), so the CPU takes it: {error}",
                            device.description, device.name
                        ));
                        None
                    }
                }
            }
            Choice::Cpu => None,
        };
        let recognizer = match on_gpu {
            Some(recognizer) => recognizer,
            None => {
                let loaded = Loaded::open(&request.model, None, &options)
                    .map_err(|error| load_failed("model", error))?;
                let batches = Batches::on_cpu();
                diagnostic(format_args!(
                    "the recognition runs on the CPU in batches of at most {}",
                    batches.largest()
                ));
                Self { loaded, batches }
            }
        };
        // Another device cannot help a model that lacks the language, so this fails at once on each
        // device.
        check_language(recognizer.model(), request.language)?;
        Ok(recognizer)
    }

    /// The model, for the diagnostics.
    pub(super) fn model(&self) -> &Model {
        &self.loaded.model
    }
}

impl Transcribe for Recognizer {
    fn largest_batch(&self) -> usize {
        self.batches.largest()
    }

    fn transcribe(&mut self, audio: &[&[f32]]) -> Result<Vec<String>, Failure> {
        self.batches.transcribe(&mut self.loaded, audio)
    }
}

/// The model on one device, with the session of its runs.
struct Loaded {
    path: PathBuf,
    options: RunOptions,
    model: Model,
    /// `None` only after a new session could not be made. No batch runs then.
    session: Option<Session>,
}

impl Loaded {
    /// Loads the model on `device`, or on the CPU when it is `None`, and makes a session.
    fn open(path: &Path, device: Option<&Device>, options: &RunOptions) -> Result<Self, Error> {
        let model = Model::load_with(
            path,
            &ModelOptions {
                backend: if device.is_some() {
                    Backend::Vulkan
                } else {
                    Backend::Cpu
                },
                device: device.cloned(),
                ..ModelOptions::default()
            },
        )?;
        match model.session() {
            Ok(session) => Ok(Self {
                path: path.to_owned(),
                options: options.clone(),
                model,
                session: Some(session),
            }),
            Err(error) => {
                if device.is_some() {
                    abandon(model);
                }
                Err(error)
            }
        }
    }
}

/// Leaves what the worker had on a GPU in memory until the process ends.
///
/// The worker does this when it leaves the GPU. The device can be lost then, and the end of a
/// session or of a model on a lost device can stop the process. The worker needs no memory of the
/// GPU after that, and Windows takes the memory back when the process ends.
fn abandon<T>(value: T) {
    std::mem::forget(value);
}

impl LoadedModel for Loaded {
    fn run_batch(&mut self, audio: &[&[f32]]) -> Result<Vec<String>, BatchError> {
        let Some(session) = &mut self.session else {
            return Err(BatchError::Other("there is no session".to_owned()));
        };
        // The call can have an error, and each segment has a result of its own, so this reads both.
        // An exception in the library, such as the one after a lost GPU, is the error of the call
        // for each number of segments. For the other errors, the place depends on that number:
        //
        // - One segment: the result of the segment has the error.
        // - More segments: the call has an error of the decoder. After an error of the encoder, the
        //   call works, and the result of the segment has the error, always as an invalid argument.
        //
        // With more than one segment, an encoder that finds no memory can also stop the process:
        // the call goes on to the next segment with a scheduler that the failure broke. The parent
        // then reports `workerFailed`. The encoder needs at most 6.5 MB for the longest segment, so
        // this happens only when the memory is full right after the session was made (ADR 092).
        let results = session
            .run_batch(audio, &self.options)
            .map_err(|error| match error {
                Error::OutOfMemory(_) => BatchError::OutOfMemory(error.to_string()),
                _ => BatchError::Other(error.to_string()),
            })?;
        results
            .into_iter()
            .enumerate()
            .map(|(index, result)| {
                text_of(result).map_err(|error| {
                    BatchError::Other(format!("segment {} of the batch: {error}", index + 1))
                })
            })
            .collect()
    }

    fn renew_session(&mut self) -> Result<(), String> {
        // The library frees the old session, with its decoder cache, before it makes the new one.
        // With the other order, both would need memory at the same time.
        self.session = None;
        let session = self.model.session().map_err(|error| error.to_string())?;
        self.session = Some(session);
        Ok(())
    }

    fn move_to_cpu(&mut self) -> Result<(), Failure> {
        // This comes before the load, so that it also covers a load that fails: the worker must
        // still write its last line then. The second handle keeps the model of the GPU, although
        // the first one is dropped below.
        if let Some(session) = self.session.take() {
            abandon(session);
        }
        abandon(self.model.clone());
        *self = Self::open(&self.path, None, &self.options)
            .map_err(|error| load_failed("model", error))?;
        Ok(())
    }
}
