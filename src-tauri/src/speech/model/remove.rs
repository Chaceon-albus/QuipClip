//! Remove Model of the Speech tab (ADR 085, "The model download").
//!
//! The removal takes the exclusive lock of the model with no wait, deletes what is at the place
//! of the completion file (the file, also when it is read-only, or a directory), and then deletes
//! the model directory with all its content. The first delete makes the model unavailable, so a
//! removal that stops part of the way leaves a model that is not available, and the tab offers
//! Remove Model again. The lock file stays.
//!
//! On Windows, a file that a process has open or mapped cannot be deleted. The lock keeps each
//! recognition out, but a canceled recognition frees its lock before the system has ended the
//! worker that it killed. A worker that was killed during its start or its load of the model kept
//! the file for up to 250 milliseconds in a measurement. An antivirus program can hold a file too.
//! So the removal tries again for at most [`DELETE_BUDGET`] ([`retry_while_held`]). macOS deletes a
//! file that a process uses, so the removal makes one attempt there.

use super::completion::{delete_completion, ReadOnlyCompletion};
use super::lock::{LockError, ModelLock};
use super::ModelPaths;
use serde::Serialize;
use std::fs;
use std::io;
use std::time::Duration;

/// The longest total wait of a removal for a file that another process holds. Windows only. A
/// recognition waits as long for the exit of its worker (`recognition::job::EXIT_WAIT`).
pub const DELETE_BUDGET: Duration = Duration::from_secs(5);

/// The stable error codes of the removal. The frontend mirrors them exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ModelRemoveErrorCode {
    /// The target is neither macOS nor Windows, or the manifest of this build has no such model.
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
/// deleted as well, so a damaged place can always be cleared. The target of a link stays.
pub fn remove(paths: &ModelPaths) -> Result<(), RemoveFailure> {
    remove_within(paths, DELETE_BUDGET)
}

/// [`remove`] with the wait of Windows supplied, so a test controls it.
fn remove_within(paths: &ModelPaths, budget: Duration) -> Result<(), RemoveFailure> {
    // Only the contention with another lock is `busy`. A lock that fails for another reason is
    // `removeFailed`.
    let _lock = ModelLock::exclusive(paths).map_err(|error| match error {
        LockError::Busy => RemoveFailure::before_lock(ModelRemoveErrorCode::Busy, None),
        LockError::Io(_) => {
            RemoveFailure::before_lock(ModelRemoveErrorCode::RemoveFailed, error.to_string())
        }
    })?;
    retry_while_held(budget, || delete_model(paths)).map_err(|error| RemoveFailure {
        code: ModelRemoveErrorCode::RemoveFailed,
        detail: Some(format!(
            "the model directory {} was not deleted: {error}",
            paths.directory().display()
        )),
        after_lock: true,
    })
}

/// One attempt to delete the model directory, or what is in its place, with no wait.
fn delete_model(paths: &ModelPaths) -> io::Result<()> {
    let directory = paths.directory();
    match fs::symlink_metadata(directory) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Ok(metadata) if metadata.is_dir() => delete_completion(paths, ReadOnlyCompletion::Delete)
            .and_then(|()| fs::remove_dir_all(directory)),
        Ok(metadata) if is_directory_link(&metadata) => fs::remove_dir(directory),
        _ => fs::remove_file(directory),
    }
}

/// True for a link to a directory of Windows: a symbolic link or a junction, with which a user can
/// put the model on another drive. `remove_file` refuses such a link, and `remove_dir` deletes the
/// link alone.
#[cfg(windows)]
fn is_directory_link(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::FileTypeExt;
    metadata.file_type().is_symlink_dir()
}

/// On Unix, `remove_file` deletes each link.
#[cfg(not(windows))]
fn is_directory_link(_metadata: &fs::Metadata) -> bool {
    false
}

/// Runs `delete`, and on Windows runs it again while it fails because another process holds a
/// file, with the waits of `fsutil::retry_waits` within `budget`. Each other failure ends it at
/// once.
#[cfg(windows)]
fn retry_while_held(
    budget: Duration,
    mut delete: impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    /// `ERROR_DIR_NOT_EMPTY`: a file of the directory waits for the end of its last handle.
    const ERROR_DIR_NOT_EMPTY: i32 = 145;
    let mut waits = crate::fsutil::retry_waits(budget);
    loop {
        match delete() {
            Err(error)
                if crate::fsutil::is_transient_sharing_error(&error)
                    || error.raw_os_error() == Some(ERROR_DIR_NOT_EMPTY) =>
            {
                match waits.next() {
                    Some(wait) => std::thread::sleep(wait),
                    None => return Err(error),
                }
            }
            result => return result,
        }
    }
}

/// Runs `delete` once: on Unix, a process that holds a file does not stop its delete.
#[cfg(not(windows))]
fn retry_while_held(
    _budget: Duration,
    mut delete: impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    delete()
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

        // A read-only file of the model goes too.
        let (model, paths) = installed(&local);
        let mut permissions = fs::metadata(paths.file(&model.files.model))
            .unwrap()
            .permissions();
        permissions.set_readonly(true);
        fs::set_permissions(paths.file(&model.files.model), permissions).unwrap();
        remove(&paths).unwrap();
        assert!(!paths.directory().exists());
    }

    /// Opens the model file as a worker holds it: other processes can read it and cannot delete it.
    #[cfg(windows)]
    fn hold(paths: &ModelPaths, model: &crate::speech::model::manifest::Model) -> fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(paths.file(&model.files.model))
            .unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn a_removal_waits_for_a_killed_worker_that_still_holds_the_model_file() {
        let local = TestDirectory::new();
        let (model, paths) = installed(&local);
        let held = hold(&paths, &model);
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(held);
        });
        remove(&paths).unwrap();
        assert!(!paths.directory().exists());
        release.join().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_file_that_a_process_keeps_is_remove_failed_after_the_wait() {
        let local = TestDirectory::new();
        let (model, paths) = installed(&local);
        let held = hold(&paths, &model);
        let failure = remove_within(&paths, Duration::from_millis(20)).unwrap_err();
        assert_eq!(failure.code, ModelRemoveErrorCode::RemoveFailed);
        assert!(failure.after_lock, "{failure:?}");
        // The completion file went first, so what is left is not available, and the tab offers
        // Remove Model again.
        assert_eq!(model_state(&paths, &model), ModelState::Incomplete);
        drop(held);
        remove(&paths).unwrap();
        assert!(!paths.directory().exists());
    }

    #[cfg(windows)]
    #[test]
    fn a_directory_that_is_not_empty_yet_is_deleted_again() {
        const ERROR_DIR_NOT_EMPTY: i32 = 145;
        let mut calls = 0;
        let result = retry_while_held(Duration::from_millis(20), || {
            calls += 1;
            if calls < 3 {
                Err(io::Error::from_raw_os_error(ERROR_DIR_NOT_EMPTY))
            } else {
                Ok(())
            }
        });
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(calls, 3);
    }

    /// The budget has room for more attempts, so only the kind of the failure ends the delete.
    #[cfg(windows)]
    #[test]
    fn a_failure_that_no_other_process_causes_ends_the_delete_after_one_call() {
        const ERROR_NOT_READY: i32 = 21;
        let failures: [fn() -> io::Error; 2] = [
            || io::Error::from_raw_os_error(ERROR_NOT_READY),
            // An error of the standard library has no code of the system.
            || io::Error::other("no code"),
        ];
        for failure in failures {
            let mut calls = 0;
            let error = retry_while_held(Duration::from_millis(20), || {
                calls += 1;
                Err(failure())
            })
            .unwrap_err();
            assert_eq!(error.raw_os_error(), failure().raw_os_error());
            assert_eq!(calls, 1, "{error:?}");
        }
    }

    /// A user of Windows can put the model on another drive with a junction.
    #[cfg(windows)]
    #[test]
    fn a_junction_in_the_place_of_the_directory_is_removed_and_its_target_stays() {
        let local = TestDirectory::new();
        let (model, paths) = installed(&local);
        let target = local.path.join("moved");
        fs::rename(paths.directory(), &target).unwrap();
        let made = crate::procutil::command_without_console("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(paths.directory())
            .arg(&target)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        assert!(is_available(&paths, &model));
        remove(&paths).unwrap();
        assert_eq!(model_state(&paths, &model), ModelState::Missing);
        assert!(target.join(&model.files.model.name).is_file());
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
