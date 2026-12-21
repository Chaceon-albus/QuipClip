//! The completion file of an install, and the check "the model is available" (ADR 085, "The
//! engines").
//!
//! The install writes `installed.json` last, after both files are in the model directory. It
//! holds the id of the model and the name, the size and the SHA-256 of each file:
//!
//! ```json
//! {
//!   "id": "fun-asr-nano-2512-q8_0",
//!   "files": {
//!     "model": { "name": "Fun-ASR-Nano-2512-Q8_0.gguf", "size": 891271072, "sha256": "..." },
//!     "vad": { "name": "silero-vad-v6.2-F32.gguf", "size": 1241056, "sha256": "..." }
//!   }
//! }
//! ```
//!
//! The model is available when the completion file names the two files and the SHA-256 of the
//! manifest, and each of the two files has the size of the manifest. The check computes no
//! SHA-256, because the model file is 891 MB. The install computes it, and only then writes the
//! completion file.
//!
//! The read ignores a field that it does not know, so a later version of QuipClip can add one
//! without making the model unavailable to this version.

use super::manifest::{Model, ModelFile};
use super::ModelPaths;
use crate::fsutil::{to_pretty_json_line, write_bytes_atomically};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Read};

/// The largest completion file that the check reads. A real one has some hundred bytes.
pub const MAX_COMPLETION_SIZE: u64 = 64 * 1024;

/// The content of the completion file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Completion {
    pub id: String,
    pub files: CompletionFiles,
}

/// The two files that the completion file names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompletionFiles {
    pub model: CompletionFile,
    pub vad: CompletionFile,
}

/// One file that the completion file names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompletionFile {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

impl CompletionFile {
    fn of(file: &ModelFile) -> Self {
        Self {
            name: file.name.clone(),
            size: file.size,
            sha256: file.sha256.clone(),
        }
    }
}

impl Completion {
    /// The completion file of an install of `model`.
    #[must_use]
    pub fn of(model: &Model) -> Self {
        Self {
            id: model.id.clone(),
            files: CompletionFiles {
                model: CompletionFile::of(&model.files.model),
                vad: CompletionFile::of(&model.files.vad),
            },
        }
    }
}

/// The state of a model on the disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ModelState {
    /// Nothing is at the place of the model directory.
    Missing,
    /// The model is not available, and QuipClip cannot confirm that nothing is at the place of
    /// the model directory: an install that did not end, a file that changed or went, a
    /// completion file that names another model, or a place that QuipClip cannot read, such as
    /// a folder above it that denies access. The Speech tab offers Remove Model for it (ADR 085).
    Incomplete,
    /// The model is available.
    Available,
}

/// The state of `model` at `paths`. Unit U4 reports it, and a recognition checks it again while
/// it holds the shared lock (ADR 085, "The model lock").
#[must_use]
pub fn model_state(paths: &ModelPaths, model: &Model) -> ModelState {
    match fs::symlink_metadata(paths.directory()) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => ModelState::Missing,
        _ if is_available(paths, model) => ModelState::Available,
        _ => ModelState::Incomplete,
    }
}

/// True when `model` is available at `paths`: the completion file names the two files and the
/// SHA-256 of the manifest, and each of the two files has the size of the manifest (ADR 085).
#[must_use]
pub fn is_available(paths: &ModelPaths, model: &Model) -> bool {
    let Some(completion) = read_completion(paths) else {
        return false;
    };
    completion == Completion::of(model)
        && model.files.install_order().iter().all(|file| {
            fs::metadata(paths.file(file))
                .is_ok_and(|metadata| metadata.is_file() && metadata.len() == file.size)
        })
}

/// The completion file at `paths`, or `None` when it is missing, not a regular file, larger than
/// [`MAX_COMPLETION_SIZE`], or not a completion file.
fn read_completion(paths: &ModelPaths) -> Option<Completion> {
    let place = paths.completion();
    // Checked before the open: the open of a FIFO with no writer would block, and the caller can
    // hold the exclusive lock of the model.
    if !fs::metadata(&place).ok()?.is_file() {
        return None;
    }
    let file = fs::File::open(&place).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_COMPLETION_SIZE + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_COMPLETION_SIZE {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

/// Write the completion file of `model` through `fsutil`, so a reader sees no part of it.
pub fn write_completion(paths: &ModelPaths, model: &Model) -> io::Result<()> {
    let bytes = to_pretty_json_line(&Completion::of(model)).map_err(io::Error::other)?;
    write_bytes_atomically(&paths.completion(), &bytes)
}

/// What [`delete_completion`] does with a completion file that is read-only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadOnlyCompletion {
    /// Refuse it with `PermissionDenied`, as `fsutil` refuses to replace a read-only file
    /// (ADR 015). On macOS, a delete ignores the mode of the file, so the check comes first. The
    /// install does this.
    Refuse,
    /// Delete it. Remove Model does this, because the user asked to delete the whole directory.
    Delete,
}

/// Delete what is at the place of the completion file: the file, or a directory with all its
/// content, so a damaged place can always be cleared. Nothing at the place counts as deleted.
pub fn delete_completion(paths: &ModelPaths, read_only: ReadOnlyCompletion) -> io::Result<()> {
    let place = paths.completion();
    let metadata = match fs::symlink_metadata(&place) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        result => result?,
    };
    let deleted = if metadata.is_dir() {
        fs::remove_dir_all(&place)
    } else if metadata.is_file()
        && metadata.permissions().readonly()
        && read_only == ReadOnlyCompletion::Refuse
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the completion file is read-only",
        ));
    } else {
        fs::remove_file(&place)
    };
    match deleted {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flv::test_support::TestDirectory;
    use crate::speech::model::test_support::{model, MODEL_BYTES, VAD_BYTES};

    /// A complete install of the test model in `local`.
    fn installed(local: &TestDirectory) -> (Model, ModelPaths) {
        let model = model("https://example.test");
        let paths = ModelPaths::new(&local.path, &model);
        fs::create_dir_all(paths.directory()).unwrap();
        fs::write(paths.file(&model.files.model), MODEL_BYTES).unwrap();
        fs::write(paths.file(&model.files.vad), VAD_BYTES).unwrap();
        write_completion(&paths, &model).unwrap();
        (model, paths)
    }

    #[test]
    fn a_complete_install_is_available() {
        let local = TestDirectory::new();
        let (model, paths) = installed(&local);
        assert!(is_available(&paths, &model));
        assert_eq!(model_state(&paths, &model), ModelState::Available);
        let written: serde_json::Value =
            serde_json::from_slice(&fs::read(paths.completion()).unwrap()).unwrap();
        assert_eq!(
            written,
            serde_json::json!({
                "id": "test-model",
                "files": {
                    "model": {
                        "name": "model.gguf",
                        "size": MODEL_BYTES.len(),
                        "sha256": model.files.model.sha256,
                    },
                    "vad": {
                        "name": "vad.gguf",
                        "size": VAD_BYTES.len(),
                        "sha256": model.files.vad.sha256,
                    },
                }
            })
        );
    }

    #[test]
    fn no_directory_is_missing() {
        let local = TestDirectory::new();
        let model = model("https://example.test");
        let paths = ModelPaths::new(&local.path, &model);
        assert_eq!(model_state(&paths, &model), ModelState::Missing);
        assert!(!is_available(&paths, &model));
    }

    #[test]
    fn a_missing_file_makes_the_model_unavailable() {
        for missing in ["model", "vad", "completion"] {
            let local = TestDirectory::new();
            let (model, paths) = installed(&local);
            let path = match missing {
                "model" => paths.file(&model.files.model),
                "vad" => paths.file(&model.files.vad),
                _ => paths.completion(),
            };
            fs::remove_file(path).unwrap();
            assert_eq!(
                model_state(&paths, &model),
                ModelState::Incomplete,
                "{missing}"
            );
        }
    }

    #[test]
    fn a_file_of_another_size_makes_the_model_unavailable() {
        for (file, bytes) in [
            ("model", &b"short"[..]),
            ("vad", &[VAD_BYTES, b"x"].concat()[..]),
        ] {
            let local = TestDirectory::new();
            let (model, paths) = installed(&local);
            let target = if file == "model" {
                &model.files.model
            } else {
                &model.files.vad
            };
            fs::write(paths.file(target), bytes).unwrap();
            assert_eq!(
                model_state(&paths, &model),
                ModelState::Incomplete,
                "{file}"
            );
        }
        // A directory in the place of a file has no size of a file.
        let local = TestDirectory::new();
        let (model, paths) = installed(&local);
        let place = paths.file(&model.files.vad);
        fs::remove_file(&place).unwrap();
        fs::create_dir(&place).unwrap();
        assert!(!is_available(&paths, &model));
    }

    #[test]
    fn a_completion_file_that_names_another_hash_or_file_or_model_makes_the_model_unavailable() {
        let local = TestDirectory::new();
        let (model, paths) = installed(&local);
        // The manifest of a later version names another SHA-256 for the same file.
        let mut later = model.clone();
        later.files.model.sha256 = "0".repeat(64);
        assert!(!is_available(&paths, &later));
        // Another file name, another size and another id, each with files of the right size.
        let mut renamed = model.clone();
        renamed.files.vad.name = "other.gguf".to_owned();
        fs::copy(paths.file(&model.files.vad), paths.file(&renamed.files.vad)).unwrap();
        assert!(!is_available(&paths, &renamed));
        let mut other = model.clone();
        other.id = "other-model".to_owned();
        assert!(!is_available(&paths, &other));
        let mut completion = Completion::of(&model);
        completion.files.vad.size += 1;
        fs::write(
            paths.completion(),
            to_pretty_json_line(&completion).unwrap(),
        )
        .unwrap();
        assert!(!is_available(&paths, &model));
        // The files did not change, so the model is available again with its own completion.
        write_completion(&paths, &model).unwrap();
        assert!(is_available(&paths, &model));
    }

    #[test]
    fn a_damaged_completion_file_makes_the_model_unavailable() {
        let local = TestDirectory::new();
        let (model, paths) = installed(&local);
        let good = fs::read(paths.completion()).unwrap();
        let mut too_long = good.clone();
        too_long.resize(usize::try_from(MAX_COMPLETION_SIZE).unwrap() + 1, b' ');
        let cases: [&[u8]; 6] = [
            &good[..good.len() / 2],
            b"",
            b"{}",
            b"null",
            b"\xff\xfe",
            &too_long,
        ];
        for damaged in cases {
            fs::write(paths.completion(), damaged).unwrap();
            assert_eq!(
                model_state(&paths, &model),
                ModelState::Incomplete,
                "{}",
                String::from_utf8_lossy(damaged)
            );
        }
        // A directory in the place of the completion file.
        fs::remove_file(paths.completion()).unwrap();
        fs::create_dir(paths.completion()).unwrap();
        assert!(!is_available(&paths, &model));
    }

    #[test]
    fn a_completion_file_with_a_field_of_a_later_version_still_counts() {
        let local = TestDirectory::new();
        let (model, paths) = installed(&local);
        let mut value: serde_json::Value =
            serde_json::from_slice(&fs::read(paths.completion()).unwrap()).unwrap();
        value["installedBy"] = serde_json::json!("a later QuipClip");
        value["files"]["model"]["extra"] = serde_json::json!(1);
        fs::write(paths.completion(), serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(is_available(&paths, &model));
    }

    // A FIFO exists only on Unix.
    #[cfg(unix)]
    #[test]
    fn a_fifo_in_the_place_of_the_completion_file_is_no_completion_file_and_does_not_block() {
        let local = TestDirectory::new();
        let (model, paths) = installed(&local);
        fs::remove_file(paths.completion()).unwrap();
        let made = crate::procutil::command_without_console("mkfifo")
            .arg(paths.completion())
            .status()
            .unwrap();
        assert!(made.success());
        // On a thread, so a read that blocks fails the test instead of stopping the run.
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(model_state(&paths, &model));
        });
        let state = receiver
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the read of the completion file blocks");
        assert_eq!(state, ModelState::Incomplete);
    }

    #[test]
    fn a_completion_file_can_be_deleted_twice() {
        for read_only in [ReadOnlyCompletion::Refuse, ReadOnlyCompletion::Delete] {
            let local = TestDirectory::new();
            let (model, paths) = installed(&local);
            delete_completion(&paths, read_only).unwrap();
            delete_completion(&paths, read_only).unwrap();
            assert!(!paths.completion().exists());
            assert_eq!(model_state(&paths, &model), ModelState::Incomplete);
        }
    }

    #[test]
    fn a_directory_in_the_place_of_the_completion_file_is_deleted_with_its_content() {
        for read_only in [ReadOnlyCompletion::Refuse, ReadOnlyCompletion::Delete] {
            let local = TestDirectory::new();
            let (model, paths) = installed(&local);
            fs::remove_file(paths.completion()).unwrap();
            fs::create_dir(paths.completion()).unwrap();
            fs::write(paths.completion().join("inner"), b"x").unwrap();
            assert_eq!(model_state(&paths, &model), ModelState::Incomplete);
            delete_completion(&paths, read_only).unwrap();
            assert!(!paths.completion().exists());
            // The files of the model stay.
            assert!(paths.file(&model.files.model).is_file());
        }
    }

    #[test]
    fn a_read_only_completion_file_is_refused_by_the_install_and_deleted_by_a_removal() {
        let local = TestDirectory::new();
        let (_, paths) = installed(&local);
        let mut permissions = fs::metadata(paths.completion()).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(paths.completion(), permissions).unwrap();
        let refused = delete_completion(&paths, ReadOnlyCompletion::Refuse).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
        assert!(paths.completion().is_file());
        delete_completion(&paths, ReadOnlyCompletion::Delete).unwrap();
        assert!(!paths.completion().exists());
    }
}
