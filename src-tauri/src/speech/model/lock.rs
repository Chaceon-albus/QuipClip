//! The lock of a model (ADR 085, "The model lock").
//!
//! Two processes of QuipClip can run at the same time (ADR 073). The lock of a model is therefore
//! a lock of the system on the file `<local_data>/models/<id>.lock`, outside the directory that
//! Remove Model deletes. QuipClip takes it with no wait and never deletes the file:
//!
//! - A model install and a removal take an exclusive lock from their start to their end.
//! - A recognition with `funAsrNano` takes a shared lock from its start to its end. It then checks
//!   again that the model is available.
//! - A lock that another lock holds gives `busy`. Any other failure of the lock (the lock file
//!   cannot be made or opened, or the system refuses the lock) is no `busy`: it gives
//!   `writeFailed` for an install and `removeFailed` for a removal.
//!
//! The lock is `File::try_lock` and `File::try_lock_shared` of the standard library: `flock` on
//! macOS and `LockFileEx` on Windows. Both tie the lock to the open file, not to the process, so
//! two opens of the file in one process exclude each other as two processes do.
//!
//! A [`ModelLock`] that drops first unlocks its file with `File::unlock`, and then closes it.
//! The unlock is necessary on macOS: a child process that another thread starts holds a copy of
//! each open file of the process from its fork to its exec, the lock file included. A close alone
//! frees an `flock` only when that copy closes too, so a request in that time would get `busy`.
//! The unlock acts on the open file that the copy shares, so it frees the lock at once. The close
//! stays as the fallback: the system frees the lock when the last copy of the open file closes,
//! also when the process ends in any way.

use super::ModelPaths;
use std::fmt;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::Path;

/// The kind of a lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockMode {
    /// An install or a removal. No other lock of any kind can exist at the same time.
    Exclusive,
    /// A recognition. Other shared locks can exist at the same time.
    Shared,
}

/// A lock of a model that this process holds. The lock goes when the value drops.
#[derive(Debug)]
pub struct ModelLock {
    // Held for its lock alone. The drop unlocks it, and the close that follows is the fallback.
    file: File,
    mode: LockMode,
}

impl Drop for ModelLock {
    fn drop(&mut self) {
        // Frees the lock also when a child process holds a copy of the open file (module doc).
        // A failure leaves the close of the file to free it.
        if let Err(error) = self.file.unlock() {
            eprintln!("speech: the lock of the model was not unlocked: {error}");
        }
    }
}

/// Why a lock could not be taken.
#[derive(Debug)]
pub enum LockError {
    /// Another lock of this process or of another process holds the model.
    Busy,
    /// The lock file could not be made or opened, or the system refused the lock for another
    /// reason, such as a file system with no locks.
    Io(io::Error),
}

impl fmt::Display for LockError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy => formatter.write_str("another lock holds the model"),
            Self::Io(error) => write!(formatter, "the lock file failed: {error}"),
        }
    }
}

impl std::error::Error for LockError {}

impl ModelLock {
    /// Take the exclusive lock of the model, with no wait, for an install or a removal. It
    /// makes `<local_data>/models` and the lock file when they are missing.
    pub fn exclusive(paths: &ModelPaths) -> Result<Self, LockError> {
        take(paths.lock(), LockMode::Exclusive, true)
    }

    /// Take a shared lock of the model, with no wait, for a recognition. It makes
    /// `<local_data>/models` and the lock file when they are missing. The caller then checks
    /// again that the model is available, because an install or a removal can have ended just
    /// before.
    pub fn shared(paths: &ModelPaths) -> Result<Self, LockError> {
        take(paths.lock(), LockMode::Shared, true)
    }

    /// Take the exclusive lock of the model only when its lock file exists, for the cleanup at
    /// start. `Ok(None)` means that no install and no removal of this local data directory ever
    /// ran, so the model has nothing to clean. The call makes no file and no directory.
    pub fn exclusive_if_present(paths: &ModelPaths) -> Result<Option<Self>, LockError> {
        match take(paths.lock(), LockMode::Exclusive, false) {
            Ok(lock) => Ok(Some(lock)),
            Err(LockError::Io(error)) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The kind of this lock.
    #[must_use]
    pub fn mode(&self) -> LockMode {
        self.mode
    }
}

/// Open the lock file at `path`, and lock it in `mode` with no wait. With `create`, it makes the
/// parent directory and the file first.
fn take(path: &Path, mode: LockMode, create: bool) -> Result<ModelLock, LockError> {
    if create {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(LockError::Io)?;
        }
    }
    // Read and write, so the lock of each kind is allowed on each platform. The file stays
    // empty: nothing reads it or writes it.
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(create)
        .truncate(false)
        .open(path)
        .map_err(LockError::Io)?;
    let locked = match mode {
        LockMode::Exclusive => file.try_lock(),
        LockMode::Shared => file.try_lock_shared(),
    };
    match locked {
        Ok(()) => Ok(ModelLock { file, mode }),
        // Only the contention with another lock is `Busy`. Each other error is `Io`, which the
        // install gives as `writeFailed` and the removal as `removeFailed`.
        Err(TryLockError::WouldBlock) => Err(LockError::Busy),
        Err(TryLockError::Error(error)) => Err(LockError::Io(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flv::test_support::TestDirectory;
    use crate::speech::model::test_support::model;

    fn paths_in(local: &TestDirectory) -> ModelPaths {
        ModelPaths::new(&local.path, &model("https://example.test"))
    }

    #[test]
    fn an_exclusive_lock_refuses_a_second_exclusive_lock_and_a_shared_lock() {
        let local = TestDirectory::new();
        let paths = paths_in(&local);
        let held = ModelLock::exclusive(&paths).unwrap();
        assert_eq!(held.mode(), LockMode::Exclusive);
        // A second open file of this process stands for another process (module doc).
        assert!(matches!(ModelLock::exclusive(&paths), Err(LockError::Busy)));
        assert!(matches!(ModelLock::shared(&paths), Err(LockError::Busy)));
        assert!(matches!(
            ModelLock::exclusive_if_present(&paths),
            Err(LockError::Busy)
        ));
        drop(held);
        assert_eq!(ModelLock::shared(&paths).unwrap().mode(), LockMode::Shared);
        assert_eq!(
            ModelLock::exclusive(&paths).unwrap().mode(),
            LockMode::Exclusive
        );
    }

    #[test]
    fn shared_locks_share_and_refuse_an_exclusive_lock() {
        let local = TestDirectory::new();
        let paths = paths_in(&local);
        let first = ModelLock::shared(&paths).unwrap();
        let second = ModelLock::shared(&paths).unwrap();
        assert_eq!(second.mode(), LockMode::Shared);
        assert!(matches!(ModelLock::exclusive(&paths), Err(LockError::Busy)));
        drop(first);
        assert!(matches!(ModelLock::exclusive(&paths), Err(LockError::Busy)));
        drop(second);
        assert!(ModelLock::exclusive(&paths).is_ok());
    }

    #[test]
    fn the_lock_file_is_made_once_and_stays() {
        let local = TestDirectory::new();
        let paths = paths_in(&local);
        assert!(!paths.lock().exists());
        drop(ModelLock::exclusive(&paths).unwrap());
        assert!(paths.lock().is_file());
        assert_eq!(fs::metadata(paths.lock()).unwrap().len(), 0);
        // The model directory is not made, and the lock file stays after the lock goes.
        assert!(!paths.directory().exists());
        drop(ModelLock::shared(&paths).unwrap());
        assert!(paths.lock().is_file());
    }

    #[test]
    fn the_lock_for_the_cleanup_makes_nothing() {
        let local = TestDirectory::new();
        let paths = paths_in(&local);
        assert!(ModelLock::exclusive_if_present(&paths).unwrap().is_none());
        assert!(!local.path.join("models").exists());
        drop(ModelLock::exclusive(&paths).unwrap());
        let lock = ModelLock::exclusive_if_present(&paths).unwrap().unwrap();
        assert_eq!(lock.mode(), LockMode::Exclusive);
        assert!(matches!(ModelLock::shared(&paths), Err(LockError::Busy)));
    }

    #[test]
    fn a_drop_frees_the_lock_while_a_copy_of_the_open_file_stays_open() {
        let local = TestDirectory::new();
        let paths = paths_in(&local);
        for take in [ModelLock::exclusive, ModelLock::shared] {
            let lock = take(&paths).unwrap();
            // A second handle of the same open file, as a child process holds between its fork
            // and its exec (module doc).
            let copy = lock.file.try_clone().unwrap();
            drop(lock);
            let next = ModelLock::exclusive(&paths);
            assert!(next.is_ok(), "{next:?}");
            drop(next);
            drop(copy);
        }
    }

    #[test]
    fn a_lock_file_that_cannot_be_made_is_an_io_error() {
        let local = TestDirectory::new();
        // A file where the directory `models` belongs.
        fs::write(local.path.join("models"), b"x").unwrap();
        let paths = paths_in(&local);
        assert!(matches!(
            ModelLock::exclusive(&paths),
            Err(LockError::Io(_))
        ));
        assert!(matches!(ModelLock::shared(&paths), Err(LockError::Io(_))));
    }
}
