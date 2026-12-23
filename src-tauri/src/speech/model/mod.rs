//! The model of the engine `funAsrNano`, which the user downloads in Settings (ADR 085, "The
//! model download").
//!
//! [`manifest`] pins the two files of the model. [`install`] downloads them into a work
//! directory, checks their sizes and their SHA-256, moves them into the model directory, and
//! writes the completion file last. [`completion`] holds the completion file and the check "the
//! model is available". [`lock`] holds the lock of the model, which keeps an install, a removal
//! and a recognition of each QuipClip process apart. [`remove`] deletes the model directory.
//! [`cleanup`] is the step of the cleanup at start that belongs to the model (ADR 057).
//!
//! # The places
//!
//! `<local_data>` is `app_local_data_dir()` of Tauri, as in ADR 059.
//!
//! - `<local_data>/models/<id>/`: the model directory. It holds the two files of the model and
//!   the completion file `installed.json`. Remove Model deletes it.
//! - `<local_data>/models/<id>.lock`: the lock file, outside the model directory. QuipClip never
//!   deletes it.
//! - `<cache>/work/speech-model-install-<pid>-<n>/`: the work directory of an install
//!   ([`crate::app_cache::work::SPEECH_MODEL_INSTALL_WORK_DIRECTORY`]).
//!
//! The module compiles on each target, so that the tests run on each target. On a target other
//! than macOS and Windows, the commands refuse each request with `unsupportedTarget` before they
//! use it ([`crate::speech::SUPPORTED`]).

pub mod cleanup;
pub mod completion;
pub mod install;
pub mod lock;
pub mod manifest;
pub mod remove;

use manifest::{Model, ModelFile, COMPLETION_FILE_NAME};
use std::path::{Path, PathBuf};

/// The directory in `<local_data>` that holds the model directories and their lock files.
pub const MODELS_DIR_NAME: &str = "models";

/// The places of one model in the local data directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelPaths {
    directory: PathBuf,
    lock: PathBuf,
}

impl ModelPaths {
    /// The places of `model` in `local_data`, the directory that `app_local_data_dir()` gives.
    #[must_use]
    pub fn new(local_data: &Path, model: &Model) -> Self {
        let models = local_data.join(MODELS_DIR_NAME);
        Self {
            directory: models.join(&model.id),
            lock: models.join(format!("{}.lock", model.id)),
        }
    }

    /// The model directory, `<local_data>/models/<id>`.
    #[must_use]
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// The lock file, `<local_data>/models/<id>.lock`.
    #[must_use]
    pub fn lock(&self) -> &Path {
        &self.lock
    }

    /// The completion file, `<local_data>/models/<id>/installed.json`.
    #[must_use]
    pub fn completion(&self) -> PathBuf {
        self.directory.join(COMPLETION_FILE_NAME)
    }

    /// The place of `file` in the model directory.
    #[must_use]
    pub fn file(&self, file: &ModelFile) -> PathBuf {
        self.directory.join(&file.name)
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::manifest::{Files, License, Model, ModelFile};
    use sha2::{Digest, Sha256};

    /// The bytes of the model file of [`model`].
    pub const MODEL_BYTES: &[u8] = b"the bytes of the model file, which are a few more";
    /// The bytes of the VAD file of [`model`].
    pub const VAD_BYTES: &[u8] = b"the bytes of the VAD";

    pub fn sha256_of(bytes: &[u8]) -> String {
        Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    /// A model with two small files, each at `<base>/<name>`.
    pub fn model(base: &str) -> Model {
        let file = |name: &str, bytes: &[u8]| ModelFile {
            name: name.to_owned(),
            size: bytes.len() as u64,
            sha256: sha256_of(bytes),
            urls: vec![format!("{base}/{name}")],
        };
        Model {
            id: "test-model".to_owned(),
            name: "Test Model".to_owned(),
            authors: "Test Authors".to_owned(),
            license: License {
                name: "Test Licence".to_owned(),
                url: "https://example.test/LICENSE".to_owned(),
            },
            files: Files {
                model: file("model.gguf", MODEL_BYTES),
                vad: file("vad.gguf", VAD_BYTES),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_places_of_a_model_follow_adr_085() {
        let model = test_support::model("https://example.test");
        let local = Path::new("local-data");
        let paths = ModelPaths::new(local, &model);
        assert_eq!(paths.directory(), local.join("models").join("test-model"));
        assert_eq!(paths.lock(), local.join("models").join("test-model.lock"));
        assert_eq!(
            paths.completion(),
            local
                .join("models")
                .join("test-model")
                .join("installed.json")
        );
        assert_eq!(
            paths.file(&model.files.vad),
            local.join("models").join("test-model").join("vad.gguf")
        );
        // The lock file is outside the directory that Remove Model deletes.
        assert!(!paths.lock().starts_with(paths.directory()));
    }
}
