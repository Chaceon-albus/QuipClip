//! The step of the cleanup at start that belongs to the speech model (ADR 057, amended by
//! ADR 085).
//!
//! While the cleanup holds the exclusive lock of the model, which it takes with no wait, it:
//!
//! - removes each `<cache>/work/speech-model-install-*` directory of at least 24 hours that this
//!   process does not use, and
//! - removes each temporary file of `fsutil` of at least 24 hours in the model directory, as
//!   ADR 059 does in `<local_data>/bin`.
//!
//! When another process holds the lock, the cleanup skips both, because a slow download of the
//! other process can be older than 24 hours. When the lock file does not exist, no install and
//! no removal of this local data directory ever ran, so the cleanup skips both too, and it makes
//! no file.

use super::install::{sweep_model_directory, STALE_TEMPORARY_FILE_AGE};
use super::lock::{LockError, ModelLock};
use super::manifest::{self, Model};
use super::ModelPaths;
use crate::app_cache::work::{remove_stale_work_directories, SPEECH_MODEL_INSTALL_WORK_DIRECTORY};
use std::path::Path;
use std::time::SystemTime;

/// What [`sweep`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sweep {
    /// The cleanup held the lock and ran the sweep of the model directory. It ran the sweep of
    /// the work directories too, when Tauri gives a cache directory. A failure in a sweep writes
    /// a log line and still counts as done.
    Done,
    /// No lock file exists, so nothing was there to clean.
    NoLockFile,
    /// Another lock holds the model, or the lock failed. The cleanup ran no sweep.
    Skipped,
}

/// The step at start for the model of `funAsrNano` of the embedded manifest. `local_data` is the
/// directory of `app_local_data_dir()`, and `cache_root` the cache directory. `None` stands for
/// a directory that Tauri gives no path for. The step needs the local data directory, because
/// the lock is there.
pub fn run_at_start(local_data: Option<&Path>, cache_root: Option<&Path>) {
    let (Some(local_data), Some(model)) = (local_data, manifest::fun_asr_nano()) else {
        return;
    };
    let paths = ModelPaths::new(local_data, model);
    let work_parent = cache_root.map(crate::app_cache::work_directory);
    sweep(model, &paths, work_parent.as_deref());
}

/// The two sweeps of `model` at `paths`, while this call holds the exclusive lock. `work_parent`
/// is `<cache>/work`, or `None` when Tauri gives no cache directory.
pub fn sweep(model: &Model, paths: &ModelPaths, work_parent: Option<&Path>) -> Sweep {
    let _lock = match ModelLock::exclusive_if_present(paths) {
        Ok(Some(lock)) => lock,
        Ok(None) => return Sweep::NoLockFile,
        Err(LockError::Busy) => {
            eprintln!("speech: the model is in use, so the cleanup skips it");
            return Sweep::Skipped;
        }
        Err(error) => {
            eprintln!("speech: the cleanup skips the model: {error}");
            return Sweep::Skipped;
        }
    };
    if let Some(work_parent) = work_parent {
        remove_stale_work_directories(work_parent, SPEECH_MODEL_INSTALL_WORK_DIRECTORY);
    }
    sweep_model_directory(
        paths.directory(),
        model,
        SystemTime::now(),
        STALE_TEMPORARY_FILE_AGE,
    );
    Sweep::Done
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_cache::cleanup::test_support::age_directory;
    use crate::app_cache::work::WorkDirectory;
    use crate::app_cache::work_directory;
    use crate::flv::test_support::TestDirectory;
    use crate::speech::model::test_support::model;
    use std::fs;
    use std::path::PathBuf;
    use std::time::Duration;

    /// Writes `path` with a modification time of `age` back.
    fn write_aged(path: &Path, age: Duration) {
        fs::write(path, b"left by a kill").unwrap();
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::now() - age)
            .unwrap();
    }

    /// The leftovers of a kill: an old and a young install work directory, a live one of this
    /// process, and an old and a young temporary file in the model directory.
    struct Leftovers {
        old_work: PathBuf,
        young_work: PathBuf,
        live_work: WorkDirectory,
        old_temporary: PathBuf,
        young_temporary: PathBuf,
        model_file: PathBuf,
    }

    fn leftovers(paths: &ModelPaths, work_parent: &Path) -> Leftovers {
        let model = model("https://example.test");
        let old_work = work_parent.join("speech-model-install-1-0");
        let young_work = work_parent.join("speech-model-install-1-1");
        for path in [&old_work, &young_work] {
            fs::create_dir_all(path).unwrap();
            fs::write(path.join("model.gguf"), b"part").unwrap();
        }
        age_directory(&old_work);
        let live_work =
            WorkDirectory::create(work_parent, SPEECH_MODEL_INSTALL_WORK_DIRECTORY).unwrap();
        age_directory(live_work.path());
        fs::create_dir_all(paths.directory()).unwrap();
        let old_temporary = paths.directory().join(".model.gguf.tmp-1-0");
        let young_temporary = paths.directory().join(".vad.gguf.tmp-1-1");
        write_aged(&old_temporary, Duration::from_secs(25 * 60 * 60));
        write_aged(&young_temporary, Duration::from_secs(23 * 60 * 60));
        let model_file = paths.file(&model.files.model);
        write_aged(&model_file, Duration::from_secs(25 * 60 * 60));
        Leftovers {
            old_work,
            young_work,
            live_work,
            old_temporary,
            young_temporary,
            model_file,
        }
    }

    #[test]
    fn the_cleanup_removes_only_old_leftovers_that_this_process_does_not_use() {
        let local = TestDirectory::new();
        let cache = TestDirectory::new();
        let model = model("https://example.test");
        let paths = ModelPaths::new(&local.path, &model);
        let work_parent = work_directory(&cache.path);
        let left = leftovers(&paths, &work_parent);
        // An earlier install made the lock file.
        drop(ModelLock::exclusive(&paths).unwrap());

        assert_eq!(sweep(&model, &paths, Some(&work_parent)), Sweep::Done);

        assert!(!left.old_work.exists());
        assert!(!left.old_temporary.exists());
        assert!(left.young_work.is_dir(), "a young work directory stays");
        assert!(
            left.young_temporary.is_file(),
            "a young temporary file stays"
        );
        assert!(
            left.live_work.path().is_dir(),
            "a live work directory stays"
        );
        assert!(left.model_file.is_file(), "the files of the model stay");
        // The lock is free again.
        assert!(ModelLock::exclusive(&paths).is_ok());
    }

    #[test]
    fn the_cleanup_skips_both_sweeps_while_another_open_file_holds_the_lock() {
        let local = TestDirectory::new();
        let cache = TestDirectory::new();
        let model = model("https://example.test");
        let paths = ModelPaths::new(&local.path, &model);
        let work_parent = work_directory(&cache.path);
        let left = leftovers(&paths, &work_parent);
        // Another process installs (exclusive) or recognizes (shared). A second open file of
        // this process stands for it.
        for take in [ModelLock::exclusive, ModelLock::shared] {
            let held = take(&paths).unwrap();
            assert_eq!(sweep(&model, &paths, Some(&work_parent)), Sweep::Skipped);
            assert!(left.old_work.is_dir());
            assert!(left.old_temporary.is_file());
            drop(held);
        }
    }

    #[test]
    fn the_cleanup_with_no_lock_file_skips_both_sweeps_and_makes_nothing() {
        let local = TestDirectory::new();
        let cache = TestDirectory::new();
        let model = model("https://example.test");
        let paths = ModelPaths::new(&local.path, &model);
        let work_parent = work_directory(&cache.path);
        let old_work = work_parent.join("speech-model-install-1-0");
        fs::create_dir_all(&old_work).unwrap();
        age_directory(&old_work);

        assert_eq!(sweep(&model, &paths, Some(&work_parent)), Sweep::NoLockFile);

        assert!(old_work.is_dir());
        assert!(!local.path.join("models").exists());
    }

    #[test]
    fn the_cleanup_with_no_cache_directory_still_sweeps_the_model_directory() {
        let local = TestDirectory::new();
        let model = model("https://example.test");
        let paths = ModelPaths::new(&local.path, &model);
        drop(ModelLock::exclusive(&paths).unwrap());
        fs::create_dir_all(paths.directory()).unwrap();
        let old_temporary = paths.directory().join(".installed.json.tmp-1-0");
        write_aged(&old_temporary, Duration::from_secs(25 * 60 * 60));
        assert_eq!(sweep(&model, &paths, None), Sweep::Done);
        assert!(!old_temporary.exists());
    }

    #[test]
    fn the_step_at_start_needs_the_local_data_directory() {
        let cache = TestDirectory::new();
        // With no local data directory, it reads nothing and makes nothing.
        run_at_start(None, Some(&cache.path));
        assert_eq!(fs::read_dir(&cache.path).unwrap().count(), 0);
        let local = TestDirectory::new();
        run_at_start(Some(&local.path), Some(&cache.path));
        assert_eq!(fs::read_dir(&local.path).unwrap().count(), 0);
    }
}
