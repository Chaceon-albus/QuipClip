//! The recovery directory of ADR 073, and the parts of the recovery that the autosave of ADR 089
//! keeps.
//!
//! The directory `recovery` of the application data directory holds these files:
//!
//! - `owner.lock`. A process is the **owner** while it holds an exclusive lock on this file,
//!   through one handle that it keeps. Only the owner reads, writes, renames or removes a file
//!   of the directory. No step removes `owner.lock`.
//! - `entry-<id>.json`, the autosave entries of ADR 089. The module [`autosave`] holds the
//!   entries and their commands.
//! - `offer-<id>.json` and `current.json`, the files of ADR 073 that an earlier build wrote. The
//!   first step of each command of the owner gives each of them the name of an entry.
//!
//! A page of the main window has a **session**. Each page load starts a new session with a new
//! token, and each command carries the token of its page. A command with another token changes
//! nothing.
//!
//! One lock of the backend puts the commands in an order. The page load and the end of the
//! recovery at a confirmed quit do not wait for that lock to change the session or to end it.
//! The end removes the entries that the quit names.
//!
//! This module holds no Tauri type, so its tests run it on a temporary directory.
//! `commands::recovery` gives it to the page.

pub mod autosave;
pub mod file;

#[cfg(test)]
mod tests;

use crate::commands::project::{map_document_error, ProjectCommandError};
use crate::project::PROJECT_FILE_MAX_BYTES;
use file::{InvalidRecoveryFile, OWNER_LOCK_FILE_NAME};
use serde::Serialize;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The time that the end of the recovery at a confirmed quit has in all: for the wait for the
/// command that runs, and for the removals of the entries that the system refuses and that it
/// tries again (ADR 073, ADR 089).
pub const END_BUDGET: Duration = Duration::from_secs(1);

/// The longest pause between two tries of the end of the recovery.
const END_POLL_INTERVAL: Duration = Duration::from_millis(5);

/// What the entry of `write_autosave` and `remove_autosave` holds after the command (ADR 089).
/// The commands of ADR 073 answered the same facts for `current.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CurrentFile {
    /// The work that this command wrote.
    Written,
    /// No file.
    Nothing,
    /// The backend cannot say: a step failed, or the process is not the owner.
    NotKnown,
}

/// How a command of the recovery ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RecoveryStatus {
    /// The command did its work.
    Done,
    /// The process is not the owner, or the data directory is not known or cannot be made. The
    /// command changed nothing.
    NotOwner,
    /// The token is not the token of the session, or the recovery of the session ended at a
    /// confirmed quit. The command changed nothing.
    StaleSession,
    /// The backend refused the document, by a rule of a project file or by the size limit.
    Refused,
    /// A step failed. `error` says which.
    Failed,
}

/// Stable error names translated by the frontend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RecoveryErrorCode {
    /// A file of ADR 073 could not get the name of an autosave entry (ADR 089).
    RenameFailed,
    /// The directory or an autosave entry could not be read.
    ReadFailed,
    /// An autosave entry could not be written.
    WriteFailed,
    /// An autosave entry could not be removed.
    RemoveFailed,
    /// The autosave entry is not valid. `project` holds the error of its document when the
    /// document is the cause.
    InvalidRecoveryFile,
    /// The autosave entry has a `recoveryVersion` that this build does not read.
    UnsupportedRecoveryVersion,
    /// The backend refused the document. `project` holds the error of the project rules.
    DocumentRefused,
    /// The command did not run to its end.
    CommandExecutionFailed,
    /// The identifier of an autosave entry does not have the form of 16 lowercase hexadecimal
    /// digits (ADR 089). The command changed nothing.
    InvalidEntryId,
    /// The autosave entry does not exist (ADR 089).
    EntryNotFound,
    /// The number of entries to keep of `write_autosave` is not in 1 to 100 (ADR 089). The
    /// command changed nothing.
    InvalidKeepCount,
}

/// A failure of a recovery command, with a stable code and the untranslated facts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryError {
    pub code: RecoveryErrorCode,
    /// The text of an error of the operating system, untranslated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// The error of the document, with the codes of the project commands.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<Box<ProjectCommandError>>,
}

impl RecoveryError {
    fn new(code: RecoveryErrorCode) -> Self {
        Self {
            code,
            detail: None,
            project: None,
        }
    }

    /// An error of a file step. Only the text of an error of the operating system is kept, as
    /// the other commands keep it (ADR 011).
    fn io(code: RecoveryErrorCode, error: &io::Error) -> Self {
        Self {
            detail: error.raw_os_error().map(|_| error.to_string()),
            ..Self::new(code)
        }
    }

    fn invalid_file(invalid: InvalidRecoveryFile) -> Self {
        match invalid {
            InvalidRecoveryFile::Version => {
                Self::new(RecoveryErrorCode::UnsupportedRecoveryVersion)
            }
            InvalidRecoveryFile::Document(error) => Self {
                project: Some(Box::new(map_document_error(error))),
                ..Self::new(RecoveryErrorCode::InvalidRecoveryFile)
            },
            InvalidRecoveryFile::TooLarge | InvalidRecoveryFile::Shape => {
                Self::new(RecoveryErrorCode::InvalidRecoveryFile)
            }
        }
    }

    /// The error for a command whose blocking task did not end.
    #[must_use]
    pub fn execution_failed() -> Self {
        Self::new(RecoveryErrorCode::CommandExecutionFailed)
    }
}

/// The answer of `start_recovery`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartAnswer {
    /// The token of the session, as a decimal string.
    pub token: String,
}

/// The answer of `write_autosave` and `remove_autosave` (ADR 089). It has the two facts also
/// when the command failed: whether the process is the owner, and what the entry holds after
/// the command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeAnswer {
    pub owner: bool,
    pub status: RecoveryStatus,
    pub current: CurrentFile,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<RecoveryError>,
}

impl ChangeAnswer {
    fn closed(owner: bool, status: RecoveryStatus) -> Self {
        Self {
            owner,
            status,
            current: CurrentFile::NotKnown,
            error: None,
        }
    }

    fn failed(current: CurrentFile, error: RecoveryError) -> Self {
        Self {
            owner: true,
            status: RecoveryStatus::Failed,
            current,
            error: Some(error),
        }
    }

    fn done(current: CurrentFile) -> Self {
        Self {
            owner: true,
            status: RecoveryStatus::Done,
            current,
            error: None,
        }
    }

    /// The answer for a command whose blocking task did not end.
    #[must_use]
    pub fn execution_failed() -> Self {
        Self {
            owner: false,
            status: RecoveryStatus::Failed,
            current: CurrentFile::NotKnown,
            error: Some(RecoveryError::execution_failed()),
        }
    }
}

/// What the end of the recovery at a confirmed quit did. The files to remove are the autosave
/// entries that the quit names (ADR 089).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndOutcome {
    /// The quit carried no token or another token. Nothing ended, and nothing was removed.
    NotTheSession,
    /// The recovery ended, and it had no file to remove: the quit named no entry, or the process
    /// is not the owner.
    NothingToRemove,
    /// The recovery ended, and each file to remove is gone.
    Removed,
    /// The recovery ended. A command still ran when the time ran out, so nothing was removed.
    CommandStillRan,
    /// The recovery ended. The system refused the removal of one or more files to remove until
    /// the time ran out. Each other file to remove is gone.
    RemoveFailed,
    /// The recovery ended. The worker did not answer in the time, for example because a
    /// removal blocked in the file system. It goes on alone, and the quit does not wait for it.
    TimedOut,
    /// The recovery ended. The worker thread did not start, so nothing was removed.
    WorkerNotStarted,
}

/// The state that the command lock guards.
#[derive(Debug, Default)]
struct CommandState {
    /// The handle that holds the lock on `owner.lock`, while the process is the owner.
    owner: Option<File>,
}

/// The recovery of one process.
#[derive(Debug)]
pub struct Recovery {
    /// The directory `recovery`, or `None` when the data directory is not known.
    directory: Option<PathBuf>,
    /// The size limit of a project file. A test uses a small one.
    project_limit: u64,
    /// The token of the session now.
    session: AtomicU64,
    /// The token of the next session. Tokens only grow, so none repeats.
    next_token: AtomicU64,
    /// Set by a confirmed quit of the session. It is never cleared: the application is ending.
    ended: AtomicBool,
    /// The one lock of the backend that puts the commands in an order.
    commands: Mutex<CommandState>,
}

/// The parts of a command that may change the directory. The command holds the command lock
/// while it holds this value.
struct Entered<'a> {
    /// The guard of the command lock.
    _state: MutexGuard<'a, CommandState>,
    directory: &'a Path,
}

impl Recovery {
    /// A recovery that uses `directory`, the directory `recovery` of the data directory, or no
    /// directory when the data directory is not known. The first session starts now.
    #[must_use]
    pub fn new(directory: Option<PathBuf>) -> Self {
        Self::with_project_limit(directory, PROJECT_FILE_MAX_BYTES)
    }

    /// [`Recovery::new`] with the size limit `project_limit`, so a test can use a small one.
    #[must_use]
    pub fn with_project_limit(directory: Option<PathBuf>, project_limit: u64) -> Self {
        Self {
            directory,
            project_limit,
            session: AtomicU64::new(1),
            next_token: AtomicU64::new(2),
            ended: AtomicBool::new(false),
            commands: Mutex::new(CommandState::default()),
        }
    }

    /// Starts a new session, when a page of the main window starts to load. It does not wait
    /// for a command that runs: it only makes a new token the token of the session.
    pub fn start_session(&self) {
        let token = self.next_token.fetch_add(1, Ordering::SeqCst);
        self.session.store(token, Ordering::SeqCst);
    }

    /// `start_recovery`: the token of the session. It reads no file.
    #[must_use]
    pub fn start(&self) -> StartAnswer {
        StartAnswer {
            token: self.session.load(Ordering::SeqCst).to_string(),
        }
    }

    fn lock_commands(&self) -> MutexGuard<'_, CommandState> {
        self.commands.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes the command lock, checks the token, and tries to become the owner. The error is
    /// the answer of a command that changes nothing: whether the process is the owner, and why.
    fn enter(&self, token: &str) -> Result<Entered<'_>, (bool, RecoveryStatus)> {
        let mut state = self.lock_commands();
        let is_session = parse_token(token).is_some_and(|token| {
            !self.ended.load(Ordering::SeqCst) && token == self.session.load(Ordering::SeqCst)
        });
        if !is_session {
            return Err((state.owner.is_some(), RecoveryStatus::StaleSession));
        }
        let Some(directory) = self.directory.as_deref() else {
            return Err((false, RecoveryStatus::NotOwner));
        };
        if !ensure_owner(&mut state, directory) {
            return Err((false, RecoveryStatus::NotOwner));
        }
        Ok(Entered {
            _state: state,
            directory,
        })
    }

    /// The end of the recovery at a confirmed quit (ADR 073), which removes the autosave entries
    /// `discard` (ADR 089), with [`END_BUDGET`] for all the removals. An identifier that does
    /// not have the form of an entry names no file, and the end leaves it out.
    pub fn end_discarding(self: &Arc<Self>, token: Option<&str>, discard: &[String]) -> EndOutcome {
        self.end_with(token, discard, END_BUDGET, remove_if_present)
    }

    /// The end of the recovery with the removal `remove`, so a test can make it block.
    ///
    /// With the token of the session, it ends the recovery at once on the thread of the caller,
    /// with no wait for a command that runs: each later command changes nothing. A worker
    /// thread then waits for the command lock, and removes each autosave entry of `discard`.
    /// The caller waits for the worker until `budget` ends, and then returns in each case, also
    /// when a file stays. So the caller never waits longer than `budget`, also when a removal
    /// blocks in the file system.
    fn end_with(
        self: &Arc<Self>,
        token: Option<&str>,
        discard: &[String],
        budget: Duration,
        remove: fn(&Path) -> io::Result<()>,
    ) -> EndOutcome {
        let Some(token) = token.and_then(parse_token) else {
            return EndOutcome::NotTheSession;
        };
        if token != self.session.load(Ordering::SeqCst) {
            return EndOutcome::NotTheSession;
        }
        self.ended.store(true, Ordering::SeqCst);
        let deadline = Instant::now() + budget;
        // Only an identifier of the right form makes a path (ADR 089).
        let mut discard: Vec<String> = discard
            .iter()
            .filter(|id| autosave::entry::is_entry_id(id))
            .cloned()
            .collect();
        discard.sort();
        discard.dedup();
        let (sender, receiver) = mpsc::channel();
        let recovery = Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name("recovery-end".to_owned())
            .spawn(move || {
                let outcome = recovery.remove_at_end(&discard, deadline, remove);
                // The caller may have stopped to wait, so a failed send changes nothing.
                let _ = sender.send(outcome);
                // The log line comes from this thread, after the answer: a write to a standard
                // error stream that is a full pipe can block, and the thread of the quit must
                // not wait for it.
                if matches!(
                    outcome,
                    EndOutcome::CommandStillRan | EndOutcome::RemoveFailed
                ) {
                    eprintln!("recovery: a file was not removed at the quit: {outcome:?}");
                }
            });
        if spawned.is_err() {
            return EndOutcome::WorkerNotStarted;
        }
        match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(outcome) => outcome,
            Err(_) => EndOutcome::TimedOut,
        }
    }

    /// The work of the end on the worker thread: the wait for the command lock, and the
    /// removal of the autosave entries `discard`, with their tries. `discard` holds only
    /// identifiers of the right form. Each step tests `deadline` first.
    ///
    /// A write of an entry holds the command lock until after its rename, so an entry that got
    /// its name before the end is there when this step removes it. A write that reaches its
    /// rename after the end does not give its file the name.
    fn remove_at_end(
        &self,
        discard: &[String],
        deadline: Instant,
        remove: fn(&Path) -> io::Result<()>,
    ) -> EndOutcome {
        let Some(state) = self.lock_commands_until(deadline) else {
            return EndOutcome::CommandStillRan;
        };
        if state.owner.is_none() {
            return EndOutcome::NothingToRemove;
        }
        let Some(directory) = self.directory.as_deref() else {
            return EndOutcome::NothingToRemove;
        };
        let paths: Vec<PathBuf> = discard
            .iter()
            .map(|id| directory.join(autosave::entry::entry_file_name(id)))
            .collect();
        if paths.is_empty() {
            return EndOutcome::NothingToRemove;
        }
        let gone = remove_all_until(&paths, deadline, remove);
        if gone.iter().all(|gone| *gone) {
            EndOutcome::Removed
        } else {
            EndOutcome::RemoveFailed
        }
    }

    /// The command lock, or `None` when a command still holds it at `deadline`. The deadline is
    /// tested before each try, so the lock is never taken after it.
    fn lock_commands_until(&self, deadline: Instant) -> Option<MutexGuard<'_, CommandState>> {
        loop {
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            match self.commands.try_lock() {
                Ok(guard) => return Some(guard),
                Err(TryLockError::Poisoned(poisoned)) => return Some(poisoned.into_inner()),
                Err(TryLockError::WouldBlock) => {
                    std::thread::sleep(END_POLL_INTERVAL.min(deadline - now));
                }
            }
        }
    }
}

/// The token of a page, or `None` for a text that is not the canonical decimal text of a token:
/// a leading zero, a sign or a space makes another token.
fn parse_token(token: &str) -> Option<u64> {
    file::parse_canonical_u64(token)
}

/// Makes the process the owner when it is not: it makes the directory and `owner.lock` when
/// they are absent, and takes an exclusive lock with no wait. It keeps the one handle while it
/// holds the lock, so it never opens a second handle on the file then.
fn ensure_owner(state: &mut CommandState, directory: &Path) -> bool {
    if state.owner.is_some() {
        return true;
    }
    if fs::create_dir_all(directory).is_err() {
        return false;
    }
    let Ok(lock_file) = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join(OWNER_LOCK_FILE_NAME))
    else {
        return false;
    };
    match lock_file.try_lock() {
        Ok(()) => {
            state.owner = Some(lock_file);
            true
        }
        // The handle closes here, and the process tries again at its next command.
        Err(_) => false,
    }
}

/// Removes the file at `path`. A file that is already gone is a success.
fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// `remove`, tried again while it fails, until `deadline`. The deadline is tested before each
/// try, so no try starts after it. True when the file is gone.
#[cfg(test)]
fn remove_until(path: &Path, deadline: Instant, remove: fn(&Path) -> io::Result<()>) -> bool {
    remove_all_until(&[path.to_path_buf()], deadline, remove)[0]
}

/// `remove` for each of `paths`, each tried again while it fails, until `deadline`. Each round
/// tries each file that is not gone yet once, so a file whose removal the system refuses does
/// not take the time of the others. The deadline is tested before each try, so no try starts
/// after it. The answer has one flag for each path: true when the file is gone.
fn remove_all_until(
    paths: &[PathBuf],
    deadline: Instant,
    remove: fn(&Path) -> io::Result<()>,
) -> Vec<bool> {
    let mut gone = vec![false; paths.len()];
    loop {
        for (path, gone) in paths.iter().zip(gone.iter_mut()) {
            if *gone {
                continue;
            }
            if Instant::now() >= deadline {
                break;
            }
            *gone = remove(path).is_ok();
        }
        if gone.iter().all(|gone| *gone) || Instant::now() >= deadline {
            return gone;
        }
        std::thread::sleep(
            END_POLL_INTERVAL.min(deadline.saturating_duration_since(Instant::now())),
        );
    }
}

/// A random number with no crate: the keyed hash of the standard library, with new random keys
/// for each call, over a counter and the time.
fn random_u64() -> u64 {
    use std::hash::{BuildHasher, Hasher, RandomState};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    hasher.write_u128(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0),
    );
    hasher.finish()
}

/// Milliseconds since the Unix epoch, or 0 for a time before it.
fn unix_millis(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}
