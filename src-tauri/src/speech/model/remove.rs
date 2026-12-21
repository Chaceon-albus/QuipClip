//! Remove Model of the Speech tab (ADR 085, "The model download").
//!
//! The removal takes the exclusive lock of the model with no wait, deletes what is at the place
//! of the completion file (the file, also when it is read-only, or a directory), and then deletes
//! the model directory with all its content. The first delete makes the model unavailable, so a
//! removal that stops part of the way leaves a model that is not available, and the tab offers
//! Remove Model again. The lock file stays.

use super::completion::{delete_completion, ReadOnlyCompletion};
use super::lock::{LockError, ModelLock};
use super::ModelPaths;
use serde::Serialize;
use std::fs;
use std::io;

/// The stable error codes of the removal. The frontend mirrors them exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ModelRemoveErrorCode {
    /// The target is not macOS, or the manifest of this build has no such model.
    UnsupportedTarget,
    /// Another lock holds the model: an install of this process or of another process, a
    /// removal of another process, or a recognition. Nothing was deleted.
    Busy,
    /// Tauri gives no local data directory.
    AppDataUnavailable,
    /// The lock file could not be made or opened, or a file of the model directory could not be
    /// deleted. The detail names the failure. Part of the directory can be gone, and the model
    /// is then not available.
    RemoveFailed,
    /// The removal could not run: its thread stopped on an internal error.
    CommandExecutionFailed,
}

/// The failure of a removal: a stable code for the interface and a diagnostic text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoveFailure {
    pub code: ModelRemoveErrorCode,
    pub detail: Option<String>,
    /// True when the removal failed after it took the lock, so part of the model directory can
    /// be gone. The removal then ended, and the command sends `speech:engines-changed`.
    pub after_lock: bool,
}

impl RemoveFailure {
    /// A refusal or a failure before the removal took the lock. Nothing changed.
    #[must_use]
    pub fn before_lock(code: ModelRemoveErrorCode, detail: impl Into<Option<String>>) -> Self {
        Self {
            code,
            detail: detail.into(),
            after_lock: false,
        }
    }
}

/// Delete the model directory at `paths` while this call holds the exclusive lock. A directory
/// that does not exist counts as deleted. A file or a link in the place of the directory is
/// deleted as well, so a damaged place can always be cleared.
pub fn remove(paths: &ModelPaths) -> Result<(), RemoveFailure> {
    // Only the contention with another lock is `busy`. A lock that fails for another reason is
    // `removeFailed`.
    let _lock = ModelLock::exclusive(paths).map_err(|error| match error {
        LockError::Busy => RemoveFailure::before_lock(ModelRemoveErrorCode::Busy, None),
        LockError::Io(_) => {
            RemoveFailure::before_lock(ModelRemoveErrorCode::RemoveFailed, error.to_string())
        }
    })?;
    let directory = paths.directory();
    let removed = match fs::symlink_metadata(directory) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Ok(metadata) if metadata.is_dir() => delete_completion(paths, ReadOnlyCompletion::Delete)
            .and_then(|()| fs::remove_dir_all(directory)),
        _ => fs::remove_file(directory),
    };
    removed.map_err(|error| RemoveFailure {
        code: ModelRemoveErrorCode::RemoveFailed,
        detail: Some(format!(
            "the model directory {} was not deleted: {error}",
            directory.display()
        )),
        after_lock: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flv::test_support::TestDirectory;
    use crate::speech::model::completion::{
        is_available, model_state, write_completion, ModelState,
    };
    use crate::speech::model::test_support::{model, MODEL_BYTES, VAD_BYTES};

    fn installed(local: &TestDirectory) -> (crate::speech::model::manifest::Model, ModelPaths) {
        let model = model("https://example.test");
        let paths = ModelPaths::new(&local.path, &model);
        fs::create_dir_all(paths.directory()).unwrap();
        fs::write(paths.file(&model.files.model), MODEL_BYTES).unwrap();
        fs::write(paths.file(&model.files.vad), VAD_BYTES).unwrap();
        write_completion(&paths, &model).unwrap();
        (model, paths)
    }

    #[test]
    fn a_removal_deletes_the_model_directory_and_keeps_the_lock_file() {
        let local = TestDirectory::new();
        let (model, paths) = installed(&local);
        fs::write(paths.directory().join(".model.gguf.tmp-1-0"), b"x").unwrap();
        assert!(is_available(&paths, &model));
        remove(&paths).unwrap();
        assert!(!paths.directory().exists());
        assert!(paths.lock().is_file());
        assert_eq!(model_state(&paths, &model), ModelState::Missing);
        // A second removal finds nothing and succeeds.
        remove(&paths).unwrap();
    }

    #[test]
    fn a_damaged_install_and_a_file_in_the_place_of_the_directory_are_removed() {
        let local = TestDirectory::new();
        let (model, paths) = installed(&local);
        fs::remove_file(paths.completion()).unwrap();
        assert_eq!(model_state(&paths, &model), ModelState::Incomplete);
        remove(&paths).unwrap();
        assert!(!paths.directory().exists());

        fs::write(paths.directory(), b"not a directory").unwrap();
        assert_eq!(model_state(&paths, &model), ModelState::Incomplete);
        remove(&paths).unwrap();
        assert!(!paths.directory().exists());
    }

    #[test]
    fn a_directory_or_a_read_only_file_in_the_place_of_the_completion_file_is_removed() {
        let local = TestDirectory::new();
        let (model, paths) = installed(&local);
        fs::remove_file(paths.completion()).unwrap();
        fs::create_dir_all(paths.completion().join("inner")).unwrap();
        assert_eq!(model_state(&paths, &model), ModelState::Incomplete);
        remove(&paths).unwrap();
        assert!(!paths.directory().exists());

        let (model, paths) = installed(&local);
        let mut permissions = fs::metadata(paths.completion()).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(paths.completion(), permissions).unwrap();
        assert!(is_available(&paths, &model));
        remove(&paths).unwrap();
        assert!(!paths.directory().exists());
    }

    #[test]
    fn a_removal_is_busy_while_another_lock_holds_the_model() {
        let local = TestDirectory::new();
        let (model, paths) = installed(&local);
        for take in [ModelLock::shared, ModelLock::exclusive] {
            let lock = take(&paths).unwrap();
            let busy = remove(&paths).unwrap_err();
            assert_eq!(
                busy,
                RemoveFailure::before_lock(ModelRemoveErrorCode::Busy, None)
            );
            assert!(!busy.after_lock);
            assert!(is_available(&paths, &model), "nothing was deleted");
            drop(lock);
        }
        remove(&paths).unwrap();
    }

    #[test]
    fn a_lock_file_that_cannot_be_made_fails_before_the_lock() {
        let local = TestDirectory::new();
        fs::write(local.path.join("models"), b"x").unwrap();
        let model = model("https://example.test");
        let paths = ModelPaths::new(&local.path, &model);
        let failure = remove(&paths).unwrap_err();
        assert_eq!(failure.code, ModelRemoveErrorCode::RemoveFailed);
        assert!(!failure.after_lock, "{failure:?}");
    }

    // A delete that fails needs a directory that the owner cannot change, which Unix gives
    // through its permissions.
    #[cfg(unix)]
    #[test]
    fn a_delete_that_fails_is_remove_failed_after_the_lock() {
        use std::os::unix::fs::PermissionsExt;
        let local = TestDirectory::new();
        let (model, paths) = installed(&local);
        let inner = paths.directory().join("inner");
        fs::create_dir(&inner).unwrap();
        fs::write(inner.join("held"), b"x").unwrap();
        fs::set_permissions(&inner, fs::Permissions::from_mode(0o500)).unwrap();
        let result = remove(&paths);
        // A process with the right to ignore permissions deleted the directory.
        if inner.exists() {
            fs::set_permissions(&inner, fs::Permissions::from_mode(0o700)).unwrap();
        }
        // A process with the right to ignore permissions removes it anyway.
        if let Err(failure) = result {
            assert_eq!(failure.code, ModelRemoveErrorCode::RemoveFailed);
            assert!(failure.after_lock, "{failure:?}");
            // The completion file went first, so what is left is not available.
            assert!(!is_available(&paths, &model));
        }
    }

    #[test]
    fn the_codes_have_their_names() {
        for (code, name) in [
            (ModelRemoveErrorCode::UnsupportedTarget, "unsupportedTarget"),
            (ModelRemoveErrorCode::Busy, "busy"),
            (
                ModelRemoveErrorCode::AppDataUnavailable,
                "appDataUnavailable",
            ),
            (ModelRemoveErrorCode::RemoveFailed, "removeFailed"),
            (
                ModelRemoveErrorCode::CommandExecutionFailed,
                "commandExecutionFailed",
            ),
        ] {
            assert_eq!(serde_json::to_value(code).unwrap(), name);
        }
    }
}
