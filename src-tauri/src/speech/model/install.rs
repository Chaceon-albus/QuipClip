//! The install of a speech model (ADR 085, "The model download").
//!
//! The install follows the download of ADR 059, with the changes of ADR 085:
//!
//! 1. [`prepare`] takes the exclusive lock of the model with no wait, refuses a model that is
//!    available, runs the two sweeps of the model, and makes the work directory
//!    `<cache>/work/speech-model-install-<pid>-<n>/`.
//! 2. [`run`] downloads the VAD file and then the model file into the work directory. The
//!    download checks the size and the SHA-256 of each file while the bytes arrive, and at the
//!    end. The files are not archives, so nothing is extracted.
//! 3. [`finish`] deletes the completion file `installed.json` of the model directory, moves the
//!    VAD file and then the model file into the model directory with
//!    `fsutil::replace_file_within`, and last writes `installed.json` through `fsutil`. A stop
//!    between these steps leaves no completion file, so the model is not available. A
//!    read-only `installed.json` stops the install before the first move, as `fsutil` refuses
//!    to replace a read-only file (ADR 015).
//!
//! No version check runs. The SHA-256 is the check.
//!
//! The install holds the lock until it ends, and the caller removes the work directory. One
//! install runs at a time in the application, in the slot of [`ModelInstallJobs`]. That slot is
//! not the slot of the install of `ffmpeg`, so the two installs can run at the same time.

use super::completion::{
    delete_completion, model_state, write_completion, ModelState, ReadOnlyCompletion,
};
use super::lock::{LockError, ModelLock};
use super::manifest::{Model, ModelFile, COMPLETION_FILE_NAME};
use super::ModelPaths;
use crate::app_cache::work::{
    remove_stale_work_directories, WorkDirectory, SPEECH_MODEL_INSTALL_WORK_DIRECTORY,
};
use crate::download::{download_file, Cancel, DownloadError, Fetch};
use crate::ffmpeg::install::registry::InstallJobs;
use crate::fsutil::{replace_file_within, reserve_temporary_path, TemporaryFileCleanup};
use serde::Serialize;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The budget of each move into the model directory. It is the budget of the move of ADR 059,
/// because antivirus software can hold a large new file for a while after it closes.
pub const MOVE_BUDGET: Duration = Duration::from_secs(30);

/// How old a temporary file of `fsutil` in the model directory must be before
/// [`sweep_model_directory`] removes it. The sweep runs only while the sweeping process holds the
/// exclusive lock, so no other process can use the file. The age covers a process of an older
/// build that does not take the lock.
pub const STALE_TEMPORARY_FILE_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// The stable error codes of the install (ADR 085). The frontend mirrors them exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ModelInstallErrorCode {
    /// The target is neither macOS nor Windows, or the manifest of this build has no such model.
    UnsupportedTarget,
    /// Another model install of this process runs, or another lock holds the model: an install
    /// or a removal of another process, or a recognition.
    Busy,
    /// The model is available. QuipClip downloads nothing.
    AlreadyInstalled,
    /// Tauri gives no local data directory.
    AppDataUnavailable,
    /// Tauri gives no cache directory, or the install work directory cannot be made.
    WorkDirectoryUnavailable,
    NetworkFailed,
    HttpStatus,
    SizeMismatch,
    HashMismatch,
    /// A file could not be written: the lock file, a downloaded file, the model directory, a
    /// move into it, or the completion file.
    WriteFailed,
    Canceled,
    /// The install could not run: a thread did not start, or it stopped on an internal error.
    CommandExecutionFailed,
}

/// The failure of an install: a stable code for the interface and a diagnostic text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallFailure {
    pub code: ModelInstallErrorCode,
    pub detail: Option<String>,
}

impl InstallFailure {
    #[must_use]
    pub fn new(code: ModelInstallErrorCode, detail: impl Into<Option<String>>) -> Self {
        Self {
            code,
            detail: detail.into(),
        }
    }
}

impl From<DownloadError> for InstallFailure {
    fn from(error: DownloadError) -> Self {
        let code = match &error {
            DownloadError::Network(_) => ModelInstallErrorCode::NetworkFailed,
            DownloadError::HttpStatus(_) => ModelInstallErrorCode::HttpStatus,
            DownloadError::Size { .. } | DownloadError::TooLong { .. } => {
                ModelInstallErrorCode::SizeMismatch
            }
            DownloadError::Hash { .. } => ModelInstallErrorCode::HashMismatch,
            DownloadError::Write(_) => ModelInstallErrorCode::WriteFailed,
            DownloadError::Canceled => return Self::new(ModelInstallErrorCode::Canceled, None),
        };
        Self::new(code, error.to_string())
    }
}

/// The step of an install that runs now, for the progress of the interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// `received` of `total` bytes of both files. When a file goes on to its next URL,
    /// `received` goes back to the start of that file.
    Download { received: u64, total: u64 },
    /// The end steps of [`finish`].
    Install,
}

/// The slot of the model install: one install at a time in the application (ADR 085). It has
/// the rules of the slot of the install of `ffmpeg` (ADR 059): a page load of the Settings window
/// sets a floor and cancels the install, a close of that window cancels it, and the exit closes
/// the slot and does not wait. It is a type of its own, so Tauri manages it apart from the slot
/// of `ffmpeg`.
#[derive(Default)]
pub struct ModelInstallJobs(InstallJobs);

impl std::ops::Deref for ModelInstallJobs {
    type Target = InstallJobs;

    fn deref(&self) -> &InstallJobs {
        &self.0
    }
}

/// What an install holds from its start to its end. The fields drop in their order, so the work
/// directory goes before the lock: no sweep of another process can see it while it is in use.
#[derive(Debug)]
pub struct Prepared {
    /// The work directory of the install. It removes itself when it drops.
    pub work: WorkDirectory,
    /// The exclusive lock of the model.
    pub lock: ModelLock,
}

/// The start of an install of `model`, in this order:
///
/// 1. Take the exclusive lock with no wait. A lock that another holds gives `busy`, and a lock
///    file that cannot be made gives `writeFailed`.
/// 2. Refuse a model that is available with `alreadyInstalled`. The check runs under the lock,
///    so no install or removal of another process changes the model in the meantime.
/// 3. Remove each install work directory of at least 24 hours in `work_parent` that this process
///    does not use, and each temporary file of `fsutil` of at least 24 hours in the model
///    directory (ADR 057 and ADR 059, which run the sweeps also before each install).
/// 4. Make the work directory in `work_parent`, or give `workDirectoryUnavailable`.
pub fn prepare(
    model: &Model,
    paths: &ModelPaths,
    work_parent: &Path,
) -> Result<Prepared, InstallFailure> {
    // Only the contention with another lock is `busy`. A lock that fails for another reason is
    // `writeFailed`.
    let lock = ModelLock::exclusive(paths).map_err(|error| match error {
        LockError::Busy => InstallFailure::new(ModelInstallErrorCode::Busy, None),
        LockError::Io(_) => {
            InstallFailure::new(ModelInstallErrorCode::WriteFailed, error.to_string())
        }
    })?;
    if model_state(paths, model) == ModelState::Available {
        return Err(InstallFailure::new(
            ModelInstallErrorCode::AlreadyInstalled,
            None,
        ));
    }
    remove_stale_work_directories(work_parent, SPEECH_MODEL_INSTALL_WORK_DIRECTORY);
    sweep_model_directory(
        paths.directory(),
        model,
        SystemTime::now(),
        STALE_TEMPORARY_FILE_AGE,
    );
    let work = WorkDirectory::create(work_parent, SPEECH_MODEL_INSTALL_WORK_DIRECTORY).map_err(
        |error| {
            InstallFailure::new(
                ModelInstallErrorCode::WorkDirectoryUnavailable,
                error.to_string(),
            )
        },
    )?;
    Ok(Prepared { work, lock })
}

/// Moves one file over a destination. Tests give a fake.
pub type Replace<'a> = dyn Fn(&Path, &Path) -> io::Result<()> + 'a;

/// The move of the application: [`replace_file_within`] with [`MOVE_BUDGET`].
pub fn replace(source: &Path, destination: &Path) -> io::Result<()> {
    replace_file_within(source, destination, MOVE_BUDGET)
}

/// What [`run`] needs.
pub struct Install<'a, F: Fetch> {
    pub fetch: &'a F,
    pub model: &'a Model,
    pub paths: &'a ModelPaths,
    pub work: &'a WorkDirectory,
    pub cancel: &'a Cancel,
    pub replace: &'a Replace<'a>,
}

/// Download both files of the model into the work directory, and then run [`finish`]. `report`
/// gets each step, and the progress of the download after each chunk, which the caller must
/// throttle.
///
/// The download runs with `block_on` on this thread, so call this on an OS thread of its own,
/// never on a worker of the async runtime. The caller holds the lock of [`prepare`] until this
/// returns, and removes the work directory. A cancel during [`finish`] is not seen, so the caller
/// reports the result of this function and not the cancel flag.
pub fn run<F: Fetch>(
    install: &Install<'_, F>,
    report: &mut dyn FnMut(Phase),
) -> Result<(), InstallFailure> {
    let total = install.model.download_size();
    let mut done: u64 = 0;
    for file in install.model.files.install_order() {
        let staged = install.work.file_path(&file.name);
        let offset = done;
        tauri::async_runtime::block_on(download_file(
            install.fetch,
            file.pinned(),
            &staged,
            install.cancel,
            &mut |received| {
                report(Phase::Download {
                    received: offset + received,
                    total,
                });
            },
        ))?;
        // On the disk before the move, so a completion file never names a file whose bytes a
        // crash of the system could lose.
        sync_file(&staged).map_err(|error| {
            InstallFailure::new(
                ModelInstallErrorCode::WriteFailed,
                format!("{} could not be written: {error}", file.name),
            )
        })?;
        done += file.size;
    }
    if install.cancel.is_canceled() {
        return Err(InstallFailure::new(ModelInstallErrorCode::Canceled, None));
    }
    report(Phase::Install);
    finish(install.replace, install.paths, install.model, &|file| {
        install.work.file_path(&file.name)
    })
    .map_err(|detail| InstallFailure::new(ModelInstallErrorCode::WriteFailed, detail))
}

/// The end of an install (ADR 085): make the model directory, delete `installed.json`, move the
/// VAD file and then the model file into the directory, and write `installed.json` last.
/// `staged` gives the downloaded file of each file of the model. The text of an error is the
/// diagnostic, and the steps after a failed step do not run.
///
/// The delete clears a directory in the place of `installed.json` too, and it refuses a
/// read-only `installed.json`, as each step of `fsutil` refuses to replace a read-only file
/// (ADR 015).
pub fn finish(
    replace: &Replace<'_>,
    paths: &ModelPaths,
    model: &Model,
    staged: &dyn Fn(&ModelFile) -> PathBuf,
) -> Result<(), String> {
    let directory = paths.directory();
    fs::create_dir_all(directory).map_err(|error| {
        format!(
            "the directory {} cannot be made: {error}",
            directory.display()
        )
    })?;
    delete_completion(paths, ReadOnlyCompletion::Refuse)
        .map_err(|error| format!("the completion file could not be deleted: {error}"))?;
    for file in model.files.install_order() {
        move_file(replace, &staged(file), &paths.file(file))
            .map_err(|error| format!("{} could not be moved into place: {error}", file.name))?;
    }
    write_completion(paths, model)
        .map_err(|error| format!("the completion file could not be written: {error}"))
}

/// Move `source` over `destination`. A move between two volumes copies `source` into a
/// temporary file beside `destination` first, and then replaces `destination` with it.
fn move_file(replace: &Replace<'_>, source: &Path, destination: &Path) -> io::Result<()> {
    match replace(source, destination) {
        // `ERROR_NOT_SAME_DEVICE` on Windows and `EXDEV` on Unix.
        Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {
            let mut temporary = TemporaryFileCleanup::new(reserve_temporary_path(destination)?);
            fs::copy(source, temporary.path())?;
            sync_file(temporary.path())?;
            replace(temporary.path(), destination)?;
            temporary.disarm();
            Ok(())
        }
        result => result,
    }
}

/// Write the bytes of the file at `path` to the disk.
fn sync_file(path: &Path) -> io::Result<()> {
    fs::OpenOptions::new().write(true).open(path)?.sync_all()
}

/// Remove each temporary file of `fsutil` in the model directory whose modification time is at
/// least `min_age` before `now`: a name of the form `.<name>.tmp-<pid>-<n>`, where `<name>` is a
/// file of `model` or the completion file. Such a file comes from a process that ended during a
/// move or a write. Gives the number of files that it removed.
///
/// Call it only while this process holds the exclusive lock of the model (ADR 085).
///
/// A failure writes a log line (ADR 057), and the sweep goes on with the next entry. A model
/// directory that does not exist is no failure, and neither is an entry that goes during the
/// sweep.
pub fn sweep_model_directory(
    directory: &Path,
    model: &Model,
    now: SystemTime,
    min_age: Duration,
) -> usize {
    sweep_model_directory_with(directory, model, now, min_age, &mut |line| {
        eprintln!("speech: {line}");
    })
}

/// [`sweep_model_directory`] with the log supplied, so a test reads the lines.
fn sweep_model_directory_with(
    directory: &Path,
    model: &Model,
    now: SystemTime,
    min_age: Duration,
    log: &mut dyn FnMut(&str),
) -> usize {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return 0,
        Err(error) => {
            log(&format!(
                "the model directory {} could not be read: {error}",
                directory.display()
            ));
            return 0;
        }
    };
    let targets = [
        model.files.vad.name.as_str(),
        model.files.model.name.as_str(),
        COMPLETION_FILE_NAME,
    ];
    let mut removed = 0;
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                log(&format!(
                    "an entry of the model directory {} could not be read: {error}",
                    directory.display()
                ));
                continue;
            }
        };
        let is_temporary = entry
            .file_name()
            .to_str()
            .is_some_and(|name| is_temporary_name(name, &targets));
        if !is_temporary {
            continue;
        }
        let path = entry.path();
        let modified = match entry.metadata().and_then(|metadata| {
            if metadata.is_file() {
                metadata.modified().map(Some)
            } else {
                Ok(None)
            }
        }) {
            Ok(Some(modified)) => modified,
            // Not a file, so no temporary file of `fsutil`.
            Ok(None) => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                log(&format!(
                    "the temporary file {} could not be read: {error}",
                    path.display()
                ));
                continue;
            }
        };
        let old_enough = now.duration_since(modified).is_ok_and(|age| age >= min_age);
        if !old_enough {
            continue;
        }
        match fs::remove_file(&path) {
            Ok(()) => removed += 1,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => log(&format!(
                "the temporary file {} was not removed: {error}",
                path.display()
            )),
        }
    }
    removed
}

/// True for `.<target>.tmp-<digits>-<digits>`, the name of a temporary file of `fsutil` for one
/// of `targets`.
fn is_temporary_name(name: &str, targets: &[&str]) -> bool {
    targets.iter().any(|target| {
        name.strip_prefix('.')
            .and_then(|rest| rest.strip_prefix(target))
            .and_then(|rest| rest.strip_prefix(".tmp-"))
            .and_then(|rest| rest.split_once('-'))
            .is_some_and(|(process, number)| is_digits(process) && is_digits(number))
    })
}

fn is_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_cache::work_directory;
    use crate::download::Body;
    use crate::flv::test_support::TestDirectory;
    use crate::speech::model::completion::is_available;
    use crate::speech::model::test_support::{model, MODEL_BYTES, VAD_BYTES};
    use std::cell::RefCell;
    use std::collections::{HashMap, VecDeque};

    /// Serves fixed bytes for each URL from memory.
    struct MemoryFetch(HashMap<String, Vec<u8>>);

    struct MemoryBody(VecDeque<Vec<u8>>);

    impl Body for MemoryBody {
        type Chunk = Vec<u8>;

        async fn chunk(&mut self) -> Result<Option<Vec<u8>>, DownloadError> {
            Ok(self.0.pop_front())
        }
    }

    impl Fetch for MemoryFetch {
        type Body = MemoryBody;

        async fn get(&self, url: &str) -> Result<MemoryBody, DownloadError> {
            let bytes = self.0.get(url).ok_or(DownloadError::HttpStatus(404))?;
            Ok(MemoryBody(bytes.chunks(7).map(<[u8]>::to_vec).collect()))
        }
    }

    const BASE: &str = "https://example.test";

    fn serving_both() -> MemoryFetch {
        MemoryFetch(HashMap::from([
            (format!("{BASE}/model.gguf"), MODEL_BYTES.to_vec()),
            (format!("{BASE}/vad.gguf"), VAD_BYTES.to_vec()),
        ]))
    }

    /// The places of a test: the local data directory and the cache directory.
    struct Places {
        local: TestDirectory,
        cache: TestDirectory,
    }

    impl Places {
        fn new() -> Self {
            Self {
                local: TestDirectory::new(),
                cache: TestDirectory::new(),
            }
        }

        fn paths(&self, model: &Model) -> ModelPaths {
            ModelPaths::new(&self.local.path, model)
        }

        fn work_parent(&self) -> PathBuf {
            work_directory(&self.cache.path)
        }
    }

    /// Writes `bytes` to `path` with a modification time 25 hours back.
    fn write_old(path: &Path, bytes: &[u8]) {
        fs::write(path, bytes).unwrap();
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(25 * 60 * 60))
            .unwrap();
    }

    #[test]
    fn an_install_puts_both_files_and_the_completion_file_into_the_model_directory() {
        let places = Places::new();
        let model = model(BASE);
        let paths = places.paths(&model);
        let prepared = prepare(&model, &paths, &places.work_parent()).unwrap();
        let mut phases = Vec::new();
        run(
            &Install {
                fetch: &serving_both(),
                model: &model,
                paths: &paths,
                work: &prepared.work,
                cancel: &Cancel::new(),
                replace: &replace,
            },
            &mut |phase| phases.push(phase),
        )
        .unwrap();
        assert_eq!(
            fs::read(paths.file(&model.files.model)).unwrap(),
            MODEL_BYTES
        );
        assert_eq!(fs::read(paths.file(&model.files.vad)).unwrap(), VAD_BYTES);
        assert!(is_available(&paths, &model));
        let total = model.download_size();
        assert_eq!(
            phases.first(),
            Some(&Phase::Download { received: 0, total })
        );
        assert!(phases.contains(&Phase::Download {
            received: total,
            total
        }));
        // The VAD file comes first, so the model file starts at the size of the VAD file.
        assert!(phases.contains(&Phase::Download {
            received: VAD_BYTES.len() as u64,
            total
        }));
        assert_eq!(phases.last(), Some(&Phase::Install));
        // The staged files moved, so only the work directory itself is left to remove.
        assert_eq!(fs::read_dir(prepared.work.path()).unwrap().count(), 0);
    }

    #[test]
    fn the_end_deletes_the_completion_moves_the_vad_then_the_model_and_writes_the_completion_last()
    {
        let places = Places::new();
        let model = model(BASE);
        let paths = places.paths(&model);
        let staged = TestDirectory::new();
        fs::write(staged.path.join("model.gguf"), MODEL_BYTES).unwrap();
        fs::write(staged.path.join("vad.gguf"), VAD_BYTES).unwrap();
        // An earlier install that is complete except for a file that changed.
        fs::create_dir_all(paths.directory()).unwrap();
        fs::write(paths.file(&model.files.model), b"old").unwrap();
        write_completion(&paths, &model).unwrap();
        let steps = RefCell::new(Vec::new());
        let recording = |source: &Path, destination: &Path| {
            // The completion file is gone before the first move, and comes back only after the
            // last.
            assert!(!paths.completion().exists());
            steps.borrow_mut().push(
                destination
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
            );
            replace(source, destination)
        };
        finish(&recording, &paths, &model, &|file| {
            staged.path.join(&file.name)
        })
        .unwrap();
        assert_eq!(*steps.borrow(), ["vad.gguf", "model.gguf"]);
        assert!(paths.completion().is_file());
        assert!(is_available(&paths, &model));
    }

    #[test]
    fn a_stop_between_two_end_steps_leaves_no_completion_file_and_no_available_model() {
        // Each case stops the end at another step, as a kill or a failure would.
        for stop_at in ["vad.gguf", "model.gguf", "installed.json"] {
            let places = Places::new();
            let model = model(BASE);
            let paths = places.paths(&model);
            let staged = TestDirectory::new();
            fs::write(staged.path.join("model.gguf"), MODEL_BYTES).unwrap();
            fs::write(staged.path.join("vad.gguf"), VAD_BYTES).unwrap();
            // An earlier install that was complete.
            fs::create_dir_all(paths.directory()).unwrap();
            fs::write(paths.file(&model.files.model), MODEL_BYTES).unwrap();
            fs::write(paths.file(&model.files.vad), VAD_BYTES).unwrap();
            write_completion(&paths, &model).unwrap();
            // A move of `stop_at` fails. For the completion file, which no move writes, a
            // directory takes its place after the last move, so its write fails.
            let stopping = |source: &Path, destination: &Path| {
                let name = destination.file_name().unwrap().to_string_lossy();
                if name == stop_at {
                    return Err(io::Error::other("stopped"));
                }
                replace(source, destination)?;
                if stop_at == "installed.json" && name == "model.gguf" {
                    fs::create_dir(paths.completion())?;
                }
                Ok(())
            };
            let error = finish(&stopping, &paths, &model, &|file| {
                staged.path.join(&file.name)
            })
            .unwrap_err();
            assert!(
                error.contains(stop_at) || error.contains("completion file"),
                "{stop_at}: {error}"
            );
            assert!(!paths.completion().is_file(), "{stop_at}");
            assert!(!is_available(&paths, &model), "{stop_at}");
            assert_eq!(
                model_state(&paths, &model),
                ModelState::Incomplete,
                "{stop_at}"
            );
            // A second install repairs each of these states, the directory in the place of the
            // completion file included.
            let staged = staged_files();
            finish(&replace, &paths, &model, &|file| {
                staged.path.join(&file.name)
            })
            .unwrap();
            assert!(is_available(&paths, &model), "{stop_at}");
        }
    }

    #[test]
    fn a_move_between_two_volumes_copies_into_the_model_directory_first() {
        let places = Places::new();
        let model = model(BASE);
        let paths = places.paths(&model);
        let staged = TestDirectory::new();
        fs::write(staged.path.join("model.gguf"), MODEL_BYTES).unwrap();
        fs::write(staged.path.join("vad.gguf"), VAD_BYTES).unwrap();
        let cross_device = |source: &Path, destination: &Path| {
            if source.starts_with(&staged.path) {
                Err(io::Error::from(io::ErrorKind::CrossesDevices))
            } else {
                replace(source, destination)
            }
        };
        finish(&cross_device, &paths, &model, &|file| {
            staged.path.join(&file.name)
        })
        .unwrap();
        assert!(is_available(&paths, &model));
        let mut names: Vec<String> = fs::read_dir(paths.directory())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["installed.json", "model.gguf", "vad.gguf"]);
    }

    #[test]
    fn a_model_directory_that_cannot_be_made_fails_before_any_move() {
        let places = Places::new();
        let model = model(BASE);
        let paths = places.paths(&model);
        fs::create_dir_all(paths.directory().parent().unwrap()).unwrap();
        fs::write(paths.directory(), b"a file in the place of the directory").unwrap();
        let moved = RefCell::new(0);
        let counting = |source: &Path, destination: &Path| {
            *moved.borrow_mut() += 1;
            replace(source, destination)
        };
        let error = finish(&counting, &paths, &model, &|file| {
            places.cache.path.join(&file.name)
        })
        .unwrap_err();
        assert!(error.starts_with("the directory"), "{error}");
        assert_eq!(*moved.borrow(), 0);
    }

    /// The staged files of a test of [`finish`], in a directory of their own.
    fn staged_files() -> TestDirectory {
        let staged = TestDirectory::new();
        fs::write(staged.path.join("model.gguf"), MODEL_BYTES).unwrap();
        fs::write(staged.path.join("vad.gguf"), VAD_BYTES).unwrap();
        staged
    }

    #[test]
    fn the_end_clears_a_directory_in_the_place_of_the_completion_file() {
        let places = Places::new();
        let model = model(BASE);
        let paths = places.paths(&model);
        fs::create_dir_all(paths.completion().join("inner")).unwrap();
        assert_eq!(model_state(&paths, &model), ModelState::Incomplete);
        let staged = staged_files();
        finish(&replace, &paths, &model, &|file| {
            staged.path.join(&file.name)
        })
        .unwrap();
        assert!(paths.completion().is_file());
        assert!(is_available(&paths, &model));
    }

    #[test]
    fn a_read_only_completion_file_stops_the_end_before_the_first_move() {
        let places = Places::new();
        let model = model(BASE);
        let paths = places.paths(&model);
        fs::create_dir_all(paths.directory()).unwrap();
        write_completion(&paths, &model).unwrap();
        let mut permissions = fs::metadata(paths.completion()).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(paths.completion(), permissions).unwrap();
        let staged = staged_files();
        let moved = RefCell::new(0);
        let counting = |source: &Path, destination: &Path| {
            *moved.borrow_mut() += 1;
            replace(source, destination)
        };
        let error = finish(&counting, &paths, &model, &|file| {
            staged.path.join(&file.name)
        })
        .unwrap_err();
        assert!(
            error.starts_with("the completion file could not be deleted"),
            "{error}"
        );
        assert_eq!(*moved.borrow(), 0);
        assert!(paths.completion().is_file(), "the read-only file stays");
        assert!(staged.path.join("model.gguf").is_file());
    }

    #[test]
    fn a_wrong_hash_a_short_file_and_a_cancel_each_stop_the_install_before_the_end() {
        let model = model(BASE);
        let cases: [(MemoryFetch, bool, ModelInstallErrorCode); 4] = [
            (
                MemoryFetch(HashMap::from([
                    (format!("{BASE}/vad.gguf"), VAD_BYTES.to_vec()),
                    (
                        format!("{BASE}/model.gguf"),
                        MODEL_BYTES.iter().map(|byte| byte ^ 1).collect(),
                    ),
                ])),
                false,
                ModelInstallErrorCode::HashMismatch,
            ),
            (
                MemoryFetch(HashMap::from([
                    (format!("{BASE}/vad.gguf"), VAD_BYTES[..3].to_vec()),
                    (format!("{BASE}/model.gguf"), MODEL_BYTES.to_vec()),
                ])),
                false,
                ModelInstallErrorCode::SizeMismatch,
            ),
            (
                MemoryFetch(HashMap::from([(
                    format!("{BASE}/vad.gguf"),
                    VAD_BYTES.to_vec(),
                )])),
                false,
                ModelInstallErrorCode::HttpStatus,
            ),
            (serving_both(), true, ModelInstallErrorCode::Canceled),
        ];
        for (fetch, canceled, code) in cases {
            let places = Places::new();
            let paths = places.paths(&model);
            let prepared = prepare(&model, &paths, &places.work_parent()).unwrap();
            let cancel = Cancel::new();
            if canceled {
                cancel.cancel();
            }
            let failure = run(
                &Install {
                    fetch: &fetch,
                    model: &model,
                    paths: &paths,
                    work: &prepared.work,
                    cancel: &cancel,
                    replace: &replace,
                },
                &mut |_| {},
            )
            .unwrap_err();
            assert_eq!(failure.code, code);
            assert!(!paths.directory().exists(), "{code:?}");
        }
    }

    #[test]
    fn the_start_refuses_a_held_lock_and_an_available_model() {
        let places = Places::new();
        let model = model(BASE);
        let paths = places.paths(&model);
        // A recognition holds a shared lock.
        let recognition = ModelLock::shared(&paths).unwrap();
        let busy = prepare(&model, &paths, &places.work_parent()).unwrap_err();
        assert_eq!(busy.code, ModelInstallErrorCode::Busy);
        drop(recognition);
        // A removal or an install of another process holds the exclusive lock.
        let other = ModelLock::exclusive(&paths).unwrap();
        let busy = prepare(&model, &paths, &places.work_parent()).unwrap_err();
        assert_eq!(busy.code, ModelInstallErrorCode::Busy);
        drop(other);
        assert!(!places.work_parent().exists(), "no work directory");

        let prepared = prepare(&model, &paths, &places.work_parent()).unwrap();
        run(
            &Install {
                fetch: &serving_both(),
                model: &model,
                paths: &paths,
                work: &prepared.work,
                cancel: &Cancel::new(),
                replace: &replace,
            },
            &mut |_| {},
        )
        .unwrap();
        // While the install holds the lock, a second start is busy.
        let busy = prepare(&model, &paths, &places.work_parent()).unwrap_err();
        assert_eq!(busy.code, ModelInstallErrorCode::Busy);
        drop(prepared);
        let installed = prepare(&model, &paths, &places.work_parent()).unwrap_err();
        assert_eq!(installed.code, ModelInstallErrorCode::AlreadyInstalled);
        // The refusal freed the lock.
        assert!(ModelLock::exclusive(&paths).is_ok());
    }

    #[test]
    fn the_start_gives_write_failed_for_a_lock_file_and_work_directory_unavailable() {
        let places = Places::new();
        let model = model(BASE);
        let paths = places.paths(&model);
        fs::write(places.local.path.join("models"), b"x").unwrap();
        let failure = prepare(&model, &paths, &places.work_parent()).unwrap_err();
        assert_eq!(failure.code, ModelInstallErrorCode::WriteFailed);
        assert!(failure.detail.unwrap().starts_with("the lock file failed"));

        let places = Places::new();
        let paths = places.paths(&model);
        // A file where the directory `work` belongs.
        fs::write(places.work_parent(), b"x").unwrap();
        let failure = prepare(&model, &paths, &places.work_parent()).unwrap_err();
        assert_eq!(
            failure.code,
            ModelInstallErrorCode::WorkDirectoryUnavailable
        );
        assert!(ModelLock::exclusive(&paths).is_ok());
    }

    #[test]
    fn the_start_sweeps_old_work_directories_and_old_temporary_files() {
        let places = Places::new();
        let model = model(BASE);
        let paths = places.paths(&model);
        let old_work = places.work_parent().join("speech-model-install-1-0");
        fs::create_dir_all(&old_work).unwrap();
        crate::app_cache::cleanup::test_support::age_directory(&old_work);
        fs::create_dir_all(paths.directory()).unwrap();
        let old_temporary = paths.directory().join(".model.gguf.tmp-1-0");
        write_old(&old_temporary, b"left by a kill");
        let prepared = prepare(&model, &paths, &places.work_parent()).unwrap();
        assert!(!old_work.exists());
        assert!(!old_temporary.exists());
        assert!(prepared.work.path().is_dir());
    }

    #[test]
    fn the_sweep_removes_only_old_temporary_files_of_the_model() {
        let directory = TestDirectory::new();
        let model = model(BASE);
        let temporary = [
            ".model.gguf.tmp-12-3",
            ".vad.gguf.tmp-4-0",
            ".installed.json.tmp-1-9",
        ];
        let kept = [
            "model.gguf",
            "installed.json",
            ".other.gguf.tmp-1-2",
            ".model.gguf.tmp-1",
            ".model.gguf.tmp-a-1",
            ".model.gguf.tmp-1-2.part",
        ];
        for name in temporary.iter().chain(&kept) {
            fs::write(directory.path.join(name), b"x").unwrap();
        }
        let now = SystemTime::now();
        assert_eq!(
            sweep_model_directory(&directory.path, &model, now, STALE_TEMPORARY_FILE_AGE),
            0,
            "young files stay"
        );
        let later = now + STALE_TEMPORARY_FILE_AGE + Duration::from_secs(60);
        assert_eq!(
            sweep_model_directory(&directory.path, &model, later, STALE_TEMPORARY_FILE_AGE),
            3
        );
        assert!(temporary
            .iter()
            .all(|name| !directory.path.join(name).exists()));
        assert!(kept.iter().all(|name| directory.path.join(name).exists()));
        assert_eq!(
            sweep_model_directory(
                &directory.path.join("missing"),
                &model,
                later,
                Duration::ZERO
            ),
            0
        );
    }

    #[test]
    fn the_sweep_logs_a_model_directory_that_cannot_be_read_and_not_a_missing_one() {
        let root = TestDirectory::new();
        let model = model(BASE);
        let mut lines = Vec::new();
        let mut log = |line: &str| lines.push(line.to_owned());
        let missing = root.path.join("missing");
        let now = SystemTime::now();
        assert_eq!(
            sweep_model_directory_with(&missing, &model, now, Duration::ZERO, &mut log),
            0
        );
        // A file in the place of the model directory cannot be listed.
        let file = root.path.join("file");
        fs::write(&file, b"x").unwrap();
        assert_eq!(
            sweep_model_directory_with(&file, &model, now, Duration::ZERO, &mut log),
            0
        );
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].starts_with("the model directory") && lines[0].contains("could not be read"),
            "{lines:?}"
        );
    }

    #[test]
    fn each_download_error_has_its_code_and_the_codes_have_the_names_of_adr_085() {
        let code = |error: DownloadError| InstallFailure::from(error).code;
        assert_eq!(
            code(DownloadError::Network(String::new())),
            ModelInstallErrorCode::NetworkFailed
        );
        assert_eq!(
            code(DownloadError::HttpStatus(404)),
            ModelInstallErrorCode::HttpStatus
        );
        assert_eq!(
            code(DownloadError::Size {
                expected: 2,
                actual: 1
            }),
            ModelInstallErrorCode::SizeMismatch
        );
        assert_eq!(
            code(DownloadError::TooLong { expected: 1 }),
            ModelInstallErrorCode::SizeMismatch
        );
        assert_eq!(
            code(DownloadError::Hash {
                actual: String::new()
            }),
            ModelInstallErrorCode::HashMismatch
        );
        assert_eq!(
            code(DownloadError::Write(String::new())),
            ModelInstallErrorCode::WriteFailed
        );
        assert_eq!(
            InstallFailure::from(DownloadError::Canceled),
            InstallFailure::new(ModelInstallErrorCode::Canceled, None)
        );
        let names = [
            (
                ModelInstallErrorCode::UnsupportedTarget,
                "unsupportedTarget",
            ),
            (ModelInstallErrorCode::Busy, "busy"),
            (ModelInstallErrorCode::AlreadyInstalled, "alreadyInstalled"),
            (
                ModelInstallErrorCode::AppDataUnavailable,
                "appDataUnavailable",
            ),
            (
                ModelInstallErrorCode::WorkDirectoryUnavailable,
                "workDirectoryUnavailable",
            ),
            (ModelInstallErrorCode::NetworkFailed, "networkFailed"),
            (ModelInstallErrorCode::HttpStatus, "httpStatus"),
            (ModelInstallErrorCode::SizeMismatch, "sizeMismatch"),
            (ModelInstallErrorCode::HashMismatch, "hashMismatch"),
            (ModelInstallErrorCode::WriteFailed, "writeFailed"),
            (ModelInstallErrorCode::Canceled, "canceled"),
            (
                ModelInstallErrorCode::CommandExecutionFailed,
                "commandExecutionFailed",
            ),
        ];
        for (code, name) in names {
            assert_eq!(serde_json::to_value(code).unwrap(), name);
        }
    }
}
