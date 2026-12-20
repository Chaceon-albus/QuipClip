//! The autosave entries of ADR 089.
//!
//! ADR 089 turns the recovery of ADR 073 into a library of entries. Each entry
//! `entry-<id>.json` of the recovery directory keeps the latest state of one work (see
//! [`entry`]). The page makes the identifier of each entry, and it writes the entry of its
//! project a short time after each change.
//!
//! The entries use the parts of ADR 073 that stay: the directory, `owner.lock` and the rule that
//! only the owner uses the directory, the session of a page and its token, the one lock of the
//! commands, and the end of the recovery at a confirmed quit. That end also removes the entries
//! that the quit names ([`Recovery::end_discarding`]).
//!
//! The first step of each command of this module is the migration of the files of ADR 073: each
//! offer `offer-<id>.json` and `current.json` get the name of an entry. The commands of ADR 073
//! do not run it, so a page that still calls them keeps its files.
//!
//! A step that reads a file outside the directory, such as the revision of the project file of
//! an entry or the file of a source, runs after the command lock is released. So a slow share cannot
//! hold the end of the recovery at a quit, which waits for that lock.

pub mod entry;

#[cfg(test)]
mod tests;

use super::file::{self, ReadRecoveryError, CURRENT_FILE_NAME};
use super::{
    random_u64, remove_if_present, unix_millis, ChangeAnswer, CurrentFile, Entered, Recovery,
    RecoveryError, RecoveryErrorCode, RecoveryStatus,
};
use crate::commands::project::map_document_error;
use crate::project::{self, ProjectFile, ProjectFileError, SourceFingerprint};
use entry::EntryContent;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::SystemTime;

/// The numbers of entries that `write_autosave` accepts as the number to keep (ADR 089). The
/// page sends 5, 10, 20, 50 or 100.
pub const KEEP_RANGE: RangeInclusive<u64> = 1..=100;

/// The summary of one entry, as the list, the read, the match and the find answer it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EntrySummary {
    /// The identifier of the entry: 16 lowercase hexadecimal digits.
    pub id: String,
    /// The time of the entry: the time of the last write of its file, in milliseconds since
    /// the Unix epoch.
    pub written_at_ms: u64,
    /// The canonical path of the project file of the work, or `None` when it had none.
    pub file: Option<String>,
    /// The revision of the project file `file` that the page last loaded or saved
    /// (`project::file_revision`), or `None`. Always `None` when `file` is `None`.
    pub file_revision: Option<String>,
    /// The proposed path of a project with no file (ADR 073), or `None`.
    pub proposed_path: Option<String>,
    /// True when the project had the file `file` and was not modified (ADR 072).
    pub saved: bool,
    /// The number of segments of the document.
    pub segment_count: u64,
    /// The `path` of each source of the document, in the order of the document.
    pub source_paths: Vec<String>,
}

/// One entry of the answer of `match_source_autosaves`: its summary, and whether its project
/// file holds it (ADR 089).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckedEntry {
    pub summary: EntrySummary,
    /// True when the entry has a `file` and a `fileRevision`, and the revision of the bytes of
    /// the file at `file` now (their SHA-256 digest, `project::file_revision`) is
    /// `fileRevision`: the file holds the bytes that the page last loaded or saved. False in
    /// each other case: no `file` or no `fileRevision`, a path that is not absolute or not a
    /// regular file, a file that is gone, cannot be read or is larger than the limit of a
    /// project file, or a file with other bytes. The document of the file is not validated.
    pub file_holds: bool,
}

/// The answer of `list_autosaves`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutosaveListAnswer {
    pub owner: bool,
    pub status: RecoveryStatus,
    /// False when the process is not the owner, or when a step failed: the migration failed,
    /// the directory could not be read, an entry could not be read, or an entry that is not
    /// valid could not be removed.
    pub complete: bool,
    /// The valid entries, the newest first.
    pub entries: Vec<EntrySummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<RecoveryError>,
}

impl AutosaveListAnswer {
    fn closed(owner: bool, status: RecoveryStatus) -> Self {
        Self {
            owner,
            status,
            complete: false,
            entries: Vec::new(),
            error: None,
        }
    }

    fn failed(error: RecoveryError) -> Self {
        Self {
            error: Some(error),
            ..Self::closed(true, RecoveryStatus::Failed)
        }
    }

    /// The answer for a command whose blocking task did not end.
    #[must_use]
    pub fn execution_failed() -> Self {
        Self {
            error: Some(RecoveryError::execution_failed()),
            ..Self::closed(false, RecoveryStatus::Failed)
        }
    }
}

/// The answer of `match_source_autosaves` ([`MatchAnswer`]) and of `find_project_autosave`
/// ([`FindAnswer`]).
///
/// When a step failed, `status` is `failed` and `error` names the first failure. `entries` then
/// holds the entries that the command could read: an entry that could not be read is not in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EntriesAnswer<T> {
    pub owner: bool,
    pub status: RecoveryStatus,
    /// The entries of the answer, the newest first.
    pub entries: Vec<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<RecoveryError>,
}

/// The answer of `match_source_autosaves`.
pub type MatchAnswer = EntriesAnswer<CheckedEntry>;

/// The answer of `find_project_autosave`.
pub type FindAnswer = EntriesAnswer<EntrySummary>;

impl<T> EntriesAnswer<T> {
    fn closed(owner: bool, status: RecoveryStatus) -> Self {
        Self {
            owner,
            status,
            entries: Vec::new(),
            error: None,
        }
    }

    fn failed(error: RecoveryError) -> Self {
        Self {
            error: Some(error),
            ..Self::closed(true, RecoveryStatus::Failed)
        }
    }

    /// The answer for a command whose blocking task did not end.
    #[must_use]
    pub fn execution_failed() -> Self {
        Self {
            error: Some(RecoveryError::execution_failed()),
            ..Self::closed(false, RecoveryStatus::Failed)
        }
    }
}

/// The entry that `read_autosave` read. `candidates` has the shape of the candidates of
/// `load_project`: one list for each source, here with one path, the `path` of the source, as
/// `read_recovery` gives them (ADR 073).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutosaveEntry {
    pub summary: EntrySummary,
    pub project: ProjectFile,
    pub candidates: Vec<Vec<String>>,
}

/// The answer of `read_autosave`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutosaveReadAnswer {
    pub owner: bool,
    pub status: RecoveryStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<AutosaveEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<RecoveryError>,
}

impl AutosaveReadAnswer {
    fn closed(owner: bool, status: RecoveryStatus) -> Self {
        Self {
            owner,
            status,
            entry: None,
            error: None,
        }
    }

    fn failed(error: RecoveryError) -> Self {
        Self {
            error: Some(error),
            ..Self::closed(true, RecoveryStatus::Failed)
        }
    }

    /// The answer for a command whose blocking task did not end.
    #[must_use]
    pub fn execution_failed() -> Self {
        Self {
            error: Some(RecoveryError::execution_failed()),
            ..Self::closed(false, RecoveryStatus::Failed)
        }
    }
}

/// One check of `match_source_autosaves`: the revision that an entry records for a source whose
/// `path` is one of the paths of the request. The file at `path` holds it when the check of a
/// source of ADR 072 gives the verdict `Same` or `Grown`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SourceCheck {
    pub path: String,
    pub size: u64,
    pub mtime: i64,
    pub fingerprint: Option<SourceFingerprint>,
}

/// The first part of `match_source_autosaves`: the valid entries that have a source at one of
/// the paths, each with the checks of those sources.
///
/// The command reads the entries under the command lock. It checks the files of the sources
/// after the lock is released, with the check of a source of ADR 072 on one open file of each
/// path: a check can read 64 KiB of an FLV on a share, and the end of the recovery at a quit must
/// not wait for it.
/// [`SourceMatchPlan::finish`] then makes the answer from the results of the checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceMatchPlan {
    owner: bool,
    status: RecoveryStatus,
    error: Option<RecoveryError>,
    /// The entries with a source at one of the paths, the newest first.
    candidates: Vec<(CheckedEntry, Vec<SourceCheck>)>,
}

impl SourceMatchPlan {
    fn closed(owner: bool, status: RecoveryStatus) -> Self {
        Self {
            owner,
            status,
            error: None,
            candidates: Vec::new(),
        }
    }

    fn failed(error: RecoveryError) -> Self {
        Self {
            error: Some(error),
            ..Self::closed(true, RecoveryStatus::Failed)
        }
    }

    /// Each check of the plan once, so the command checks each file and revision one time.
    #[must_use]
    pub fn checks(&self) -> Vec<SourceCheck> {
        let mut seen: HashSet<&SourceCheck> = HashSet::new();
        self.candidates
            .iter()
            .flat_map(|(_, checks)| checks)
            .filter(|check| seen.insert(*check))
            .cloned()
            .collect()
    }

    /// The answer: each entry of the plan with a check for which `holds` is true, the newest
    /// first. The owner, the status and the error are those of the first part.
    pub fn finish(self, mut holds: impl FnMut(&SourceCheck) -> bool) -> MatchAnswer {
        let entries = self
            .candidates
            .into_iter()
            .filter(|(_, checks)| checks.iter().any(&mut holds))
            .map(|(entry, _)| entry)
            .collect();
        EntriesAnswer {
            owner: self.owner,
            status: self.status,
            entries,
            error: self.error,
        }
    }
}

/// A valid entry that a command read.
struct Found {
    time: SystemTime,
    id: String,
    content: EntryContent,
}

/// What a command kept of the valid entries of the directory, the newest first, and the first
/// failure of a step.
struct Scanned<T> {
    found: Vec<T>,
    error: Option<RecoveryError>,
}

/// The revisions of the project files of the entries that one command checks, each file read
/// once for each path.
#[derive(Default)]
struct ProjectRevisions {
    revisions: HashMap<String, Option<String>>,
}

impl ProjectRevisions {
    /// Whether the project file of the entry `summary` holds it (see [`CheckedEntry`]).
    fn holds(&mut self, summary: &EntrySummary) -> bool {
        let (Some(file), Some(expected)) =
            (summary.file.as_deref(), summary.file_revision.as_deref())
        else {
            return false;
        };
        self.revisions
            .entry(file.to_owned())
            .or_insert_with(|| revision_now(file))
            .as_deref()
            == Some(expected)
    }
}

impl Recovery {
    /// `list_autosaves`: removes the temporary files that a write leaves, of an entry or of
    /// `current.json`, removes each entry that is not valid, and lists the valid entries, the
    /// newest first.
    pub fn list_autosaves(&self, token: &str) -> AutosaveListAnswer {
        let mut entered = match self.enter(token) {
            Ok(entered) => entered,
            Err((owner, status)) => return AutosaveListAnswer::closed(owner, status),
        };
        if let Err(error) = migrate(&mut entered) {
            return AutosaveListAnswer::failed(error);
        }
        let scanned = scan_entries(entered.directory, self.project_limit, true, |found| {
            Some(summary_of(&found))
        });
        drop(entered);
        let Scanned {
            found: entries,
            error,
        } = match scanned {
            Ok(scanned) => scanned,
            Err(error) => return AutosaveListAnswer::failed(error),
        };
        let complete = error.is_none();
        AutosaveListAnswer {
            owner: true,
            status: status_of(error.as_ref()),
            complete,
            entries,
            error,
        }
    }

    /// `write_autosave`: validates the work and writes the entry `id`, which the page made. It
    /// makes the entry when it does not exist, and it replaces it otherwise. After a write that
    /// succeeded, it removes the oldest entries until the directory holds `keep` entries (see
    /// [`prune`]).
    ///
    /// `keep` is the value that the page sent, as JSON: only an integer from 1 to 100 is a
    /// number to keep. Each other value, such as `-1`, `1.5`, `5.0`, a string or `null` for a
    /// missing key, answers `failed` with `invalidKeepCount`.
    ///
    /// A document that breaks a rule or the size limit, and work of a wrong shape, are refused:
    /// the entry stays as it was, and the answer is `refused` with `notKnown` (ADR 089). A write
    /// that reaches its rename after the end of the recovery does not give its file the name of
    /// the entry.
    pub fn write_autosave(
        &self,
        token: &str,
        id: &str,
        keep: &serde_json::Value,
        work: serde_json::Value,
    ) -> ChangeAnswer {
        let mut entered = match self.enter(token) {
            Ok(entered) => entered,
            Err((owner, status)) => return ChangeAnswer::closed(owner, status),
        };
        if !entry::is_entry_id(id) {
            return ChangeAnswer::failed(
                CurrentFile::NotKnown,
                RecoveryError::new(RecoveryErrorCode::InvalidEntryId),
            );
        }
        let Some(keep) = keep_count(keep) else {
            return ChangeAnswer::failed(
                CurrentFile::NotKnown,
                RecoveryError::new(RecoveryErrorCode::InvalidKeepCount),
            );
        };
        if let Err(error) = migrate(&mut entered) {
            return ChangeAnswer::failed(CurrentFile::NotKnown, error);
        }
        match entry::encode_work(work, self.project_limit) {
            Ok(encoded) => self.write_entry(&entered, id, &encoded, keep),
            Err(error) => refused(error),
        }
    }

    /// The write of `write_autosave` after its checks: writes `encoded` as the entry `id`, and
    /// then prunes. The caller holds the command lock through `entered`, so the end of the
    /// recovery at a quit waits for the rename and for the pruning.
    fn write_entry(
        &self,
        entered: &Entered<'_>,
        id: &str,
        encoded: &entry::EncodedEntry,
        keep: u64,
    ) -> ChangeAnswer {
        let path = entered.directory.join(entry::entry_file_name(id));
        match crate::fsutil::write_bytes_atomically_unless(&path, &encoded.bytes, || {
            self.ended.load(Ordering::SeqCst)
        }) {
            Ok(true) => {}
            Ok(false) => return ChangeAnswer::closed(true, RecoveryStatus::StaleSession),
            Err(error) => {
                return ChangeAnswer::failed(
                    CurrentFile::NotKnown,
                    RecoveryError::io(RecoveryErrorCode::WriteFailed, &error),
                )
            }
        }
        // After the end of the recovery, no command changes the directory any more, so the
        // pruning stops at the end. The entry got its name before the end, so the end removes it
        // when the quit names it.
        prune(
            entered.directory,
            self.project_limit,
            &Written {
                id,
                file: encoded.file.as_deref(),
                keep,
            },
            || self.ended.load(Ordering::SeqCst),
            remove_if_present,
        );
        ChangeAnswer::done(CurrentFile::Written)
    }

    /// `remove_autosave`: removes the entry `id`. An entry that is already gone is a success.
    pub fn remove_autosave(&self, token: &str, id: &str) -> ChangeAnswer {
        let mut entered = match self.enter(token) {
            Ok(entered) => entered,
            Err((owner, status)) => return ChangeAnswer::closed(owner, status),
        };
        if !entry::is_entry_id(id) {
            return ChangeAnswer::failed(
                CurrentFile::NotKnown,
                RecoveryError::new(RecoveryErrorCode::InvalidEntryId),
            );
        }
        if let Err(error) = migrate(&mut entered) {
            return ChangeAnswer::failed(CurrentFile::NotKnown, error);
        }
        match remove_if_present(&entered.directory.join(entry::entry_file_name(id))) {
            Ok(()) => ChangeAnswer::done(CurrentFile::Nothing),
            Err(error) => ChangeAnswer::failed(
                CurrentFile::NotKnown,
                RecoveryError::io(RecoveryErrorCode::RemoveFailed, &error),
            ),
        }
    }

    /// `read_autosave`: reads and validates the entry `id`, and answers its summary, its
    /// document and the candidates of its sources.
    pub fn read_autosave(&self, token: &str, id: &str) -> AutosaveReadAnswer {
        let mut entered = match self.enter(token) {
            Ok(entered) => entered,
            Err((owner, status)) => return AutosaveReadAnswer::closed(owner, status),
        };
        if !entry::is_entry_id(id) {
            return AutosaveReadAnswer::failed(RecoveryError::new(
                RecoveryErrorCode::InvalidEntryId,
            ));
        }
        if let Err(error) = migrate(&mut entered) {
            return AutosaveReadAnswer::failed(error);
        }
        let read = entry::read(
            &entered.directory.join(entry::entry_file_name(id)),
            self.project_limit,
        );
        drop(entered);
        match read {
            Ok((content, time)) => {
                let found = Found {
                    time,
                    id: id.to_owned(),
                    content,
                };
                let summary = summary_of(&found);
                let candidates = found
                    .content
                    .project
                    .sources
                    .iter()
                    .map(|source| vec![source.path.clone()])
                    .collect();
                AutosaveReadAnswer {
                    owner: true,
                    status: RecoveryStatus::Done,
                    entry: Some(AutosaveEntry {
                        summary,
                        project: found.content.project,
                        candidates,
                    }),
                    error: None,
                }
            }
            Err(ReadRecoveryError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
                AutosaveReadAnswer::failed(RecoveryError::new(RecoveryErrorCode::EntryNotFound))
            }
            Err(ReadRecoveryError::Io(error)) => {
                AutosaveReadAnswer::failed(RecoveryError::io(RecoveryErrorCode::ReadFailed, &error))
            }
            Err(ReadRecoveryError::Invalid(invalid)) => {
                AutosaveReadAnswer::failed(RecoveryError::invalid_file(invalid))
            }
        }
    }

    /// The first part of `match_source_autosaves`: reads the valid entries, and keeps each
    /// entry that has a source whose `path` is one of `paths`, with the checks of those
    /// sources and whether its project file holds it (by the revision of the file, see
    /// [`CheckedEntry`]). The caller checks the files of the sources, and
    /// [`SourceMatchPlan::finish`] makes the answer.
    pub fn plan_source_match(&self, token: &str, paths: &[String]) -> SourceMatchPlan {
        let mut entered = match self.enter(token) {
            Ok(entered) => entered,
            Err((owner, status)) => return SourceMatchPlan::closed(owner, status),
        };
        if let Err(error) = migrate(&mut entered) {
            return SourceMatchPlan::failed(error);
        }
        let wanted: HashSet<&str> = paths.iter().map(String::as_str).collect();
        // The scan keeps the summary and the checks of each entry with a source at one of the
        // paths, and drops its document before it reads the next entry.
        let scanned = scan_entries(entered.directory, self.project_limit, false, |found| {
            let checks: Vec<SourceCheck> = found
                .content
                .project
                .sources
                .iter()
                .filter(|source| wanted.contains(source.path.as_str()))
                .map(|source| SourceCheck {
                    path: source.path.clone(),
                    size: source.size,
                    mtime: source.mtime,
                    fingerprint: source.fingerprint.clone(),
                })
                .collect();
            (!checks.is_empty()).then(|| (summary_of(&found), checks))
        });
        drop(entered);
        let Scanned { found, error } = match scanned {
            Ok(scanned) => scanned,
            Err(error) => return SourceMatchPlan::failed(error),
        };
        let mut files = ProjectRevisions::default();
        let candidates = found
            .into_iter()
            .map(|(summary, checks)| {
                let file_holds = files.holds(&summary);
                (
                    CheckedEntry {
                        summary,
                        file_holds,
                    },
                    checks,
                )
            })
            .collect();
        SourceMatchPlan {
            owner: true,
            status: status_of(error.as_ref()),
            error,
            candidates,
        }
    }

    /// `find_project_autosave`: the valid entries whose `file` is `file`, the newest first. The
    /// page compares the `fileRevision` of each with the revision that `load_project` answered.
    /// The command reads no file outside the directory.
    pub fn find_project_autosave(&self, token: &str, file: &str) -> FindAnswer {
        let mut entered = match self.enter(token) {
            Ok(entered) => entered,
            Err((owner, status)) => return EntriesAnswer::closed(owner, status),
        };
        if let Err(error) = migrate(&mut entered) {
            return EntriesAnswer::failed(error);
        }
        let scanned = scan_entries(entered.directory, self.project_limit, false, |found| {
            (found.content.file.as_deref() == Some(file)).then(|| summary_of(&found))
        });
        drop(entered);
        let Scanned {
            found: entries,
            error,
        } = match scanned {
            Ok(scanned) => scanned,
            Err(error) => return EntriesAnswer::failed(error),
        };
        EntriesAnswer {
            owner: true,
            status: status_of(error.as_ref()),
            entries,
            error,
        }
    }
}

/// `done` when no step failed, else `failed`.
fn status_of(error: Option<&RecoveryError>) -> RecoveryStatus {
    if error.is_none() {
        RecoveryStatus::Done
    } else {
        RecoveryStatus::Failed
    }
}

/// The answer to a refused document (ADR 089): the entry stays as it was, and the page takes
/// what it holds as not known.
fn refused(error: ProjectFileError) -> ChangeAnswer {
    ChangeAnswer {
        owner: true,
        status: RecoveryStatus::Refused,
        current: CurrentFile::NotKnown,
        error: Some(RecoveryError {
            project: Some(Box::new(map_document_error(error))),
            ..RecoveryError::new(RecoveryErrorCode::DocumentRefused)
        }),
    }
}

/// The summary of `found`.
fn summary_of(found: &Found) -> EntrySummary {
    let project = &found.content.project;
    EntrySummary {
        id: found.id.clone(),
        written_at_ms: unix_millis(found.time),
        file: found.content.file.clone(),
        file_revision: found.content.file_revision.clone(),
        proposed_path: found.content.proposed_path.clone(),
        saved: found.content.saved,
        segment_count: project.segments.len() as u64,
        source_paths: project
            .sources
            .iter()
            .map(|source| source.path.clone())
            .collect(),
    }
}

/// The revision of the bytes of the file at `file` now (`project::read_file_revision`, with the
/// size limit of a project file), or `None` when `file` is not an absolute path of a regular
/// file, or when the file cannot be read or is larger than the limit.
///
/// The match reads the file under the command lock, so the read must not wait: the open of a
/// named pipe waits for a writer, and a read of it waits for bytes. The file is opened once, and
/// the revision is read through that open file only when the open file is a regular file. On
/// macOS the open does not wait (`O_NONBLOCK`), so a named pipe that another program puts at the
/// path cannot make it wait. On the other platforms the type of the path is checked before the
/// open too.
fn revision_now(file: &str) -> Option<String> {
    let path = Path::new(file);
    if !path.is_absolute() {
        return None;
    }
    #[cfg(not(target_os = "macos"))]
    if !fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NONBLOCK (0x0004) of <sys/fcntl.h> on macOS. A read of a regular file does not
        // change with it.
        options.custom_flags(0x0004);
    }
    let opened = options.open(path).ok()?;
    if !opened.metadata().ok()?.is_file() {
        return None;
    }
    project::read_file_revision(opened).ok()
}

/// Gives the files of ADR 073 the names of entries (ADR 089). It is the first step of each
/// command of this module, in place of the step of ADR 073 that gives `current.json` the name of
/// an offer.
///
/// - Each offer `offer-<id>.json` gets the name `entry-<id>.json`, or the name of an entry with
///   a new identifier when that name exists.
/// - `current.json` gets the name of an entry with a new identifier.
///
/// A rename keeps the time of the last write of the file, so the time of the entry is the time
/// of the offer. Only a file is a file of ADR 073. When a step fails, the migration stops, and
/// the command changes nothing more and answers `renameFailed`.
fn migrate(entered: &mut Entered<'_>) -> Result<(), RecoveryError> {
    let rename_failed =
        |error: &io::Error| RecoveryError::io(RecoveryErrorCode::RenameFailed, error);
    let directory = entered.directory;
    let mut offers = Vec::new();
    for item in fs::read_dir(directory).map_err(|error| rename_failed(&error))? {
        let item = item.map_err(|error| rename_failed(&error))?;
        let name = item.file_name();
        // A name that is not Unicode is not a name of this record.
        let Some(id) = name.to_str().and_then(file::offer_id_of_file_name) else {
            continue;
        };
        // The type of the entry itself, so a link is not followed.
        if item
            .file_type()
            .map_err(|error| rename_failed(&error))?
            .is_file()
        {
            offers.push((id.to_owned(), item.path()));
        }
    }
    for (id, offer) in offers {
        let own = directory.join(entry::entry_file_name(&id));
        let target = match fs::symlink_metadata(&own) {
            Ok(_) => new_entry_path(directory).map_err(|error| rename_failed(&error))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => own,
            Err(error) => return Err(rename_failed(&error)),
        };
        fs::rename(&offer, &target).map_err(|error| rename_failed(&error))?;
    }
    let current = directory.join(CURRENT_FILE_NAME);
    match fs::symlink_metadata(&current) {
        Ok(metadata) if metadata.is_file() => {
            let target = new_entry_path(directory).map_err(|error| rename_failed(&error))?;
            fs::rename(&current, &target).map_err(|error| rename_failed(&error))?;
            // The file is an entry now, so the end of the recovery has no `current.json` of
            // this session to remove.
            entered.state.writer = None;
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(rename_failed(&error)),
    }
    Ok(())
}

/// A path for an entry with a new identifier of 16 lowercase hexadecimal digits that is not the
/// name of a file that exists. The owner alone makes files in the directory, so the name stays
/// free until the rename.
fn new_entry_path(directory: &Path) -> io::Result<PathBuf> {
    for _ in 0..100 {
        let id = format!("{:016x}", random_u64());
        let path = directory.join(entry::entry_file_name(&id));
        match fs::symlink_metadata(&path) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(path),
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not find a free entry name",
    ))
}

/// Reads the valid entries of `directory`, and answers what `keep` kept of each, the newest
/// first.
///
/// `keep` gets each valid entry when the scan read it, and answers what the command needs of
/// it, or `None` to drop the entry. The document of the entry is dropped then, before the scan
/// reads the next entry, so a command never holds the documents of all the entries at once.
///
/// With `clean`, as `list_autosaves` does, it also removes each temporary file that a write of
/// an entry or of `current.json` left, and each entry that is not valid. It removes no other
/// file that it does not know. Without `clean`, it changes no file.
///
/// The outer error is a directory that could not be read. A failure of one entry goes to
/// [`Scanned::error`], and the scan goes on: an entry that could not be read stays, and so does
/// an entry that is not valid and whose removal failed.
fn scan_entries<T>(
    directory: &Path,
    project_limit: u64,
    clean: bool,
    mut keep: impl FnMut(Found) -> Option<T>,
) -> Result<Scanned<T>, RecoveryError> {
    let listing = fs::read_dir(directory)
        .map_err(|error| RecoveryError::io(RecoveryErrorCode::ReadFailed, &error))?;
    let mut found: Vec<(SystemTime, String, T)> = Vec::new();
    let mut first_error = None;
    for item in listing {
        let item = match item {
            Ok(item) => item,
            Err(error) => {
                first_error.get_or_insert(RecoveryError::io(RecoveryErrorCode::ReadFailed, &error));
                continue;
            }
        };
        let name = item.file_name();
        // A name that is not Unicode is not a name of this record.
        let Some(name) = name.to_str() else {
            continue;
        };
        let is_temporary = clean
            && (entry::is_entry_temporary_name(name) || file::is_current_temporary_name(name));
        let id = entry::entry_id_of_file_name(name);
        if !is_temporary && id.is_none() {
            continue;
        }
        // Only a file is a file of this record. The type of the entry itself, so a link is not
        // followed.
        match item.file_type() {
            Ok(file_type) if file_type.is_file() => {}
            Ok(_) => continue,
            Err(error) => {
                if id.is_some() {
                    first_error
                        .get_or_insert(RecoveryError::io(RecoveryErrorCode::ReadFailed, &error));
                }
                continue;
            }
        }
        let path = item.path();
        if is_temporary {
            // A removal that fails leaves the file for the next list.
            let _ = fs::remove_file(&path);
            continue;
        }
        let Some(id) = id else {
            continue;
        };
        match entry::read(&path, project_limit) {
            Ok((content, time)) => {
                let kept = keep(Found {
                    time,
                    id: id.to_owned(),
                    content,
                });
                if let Some(kept) = kept {
                    found.push((time, id.to_owned(), kept));
                }
            }
            Err(ReadRecoveryError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {}
            Err(ReadRecoveryError::Io(error)) => {
                first_error.get_or_insert(RecoveryError::io(RecoveryErrorCode::ReadFailed, &error));
            }
            Err(ReadRecoveryError::Invalid(_)) => {
                if clean {
                    if let Err(error) = remove_if_present(&path) {
                        first_error.get_or_insert(RecoveryError::io(
                            RecoveryErrorCode::RemoveFailed,
                            &error,
                        ));
                    }
                }
            }
        }
    }
    // The full time of the file system orders the entries, the newest first, and the larger
    // identifier first for the same time. So the order is the reverse of the order of the
    // pruning, and the last entry of a list is the first that a write removes.
    found.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| right.1.cmp(&left.1)));
    Ok(Scanned {
        found: found.into_iter().map(|(_, _, kept)| kept).collect(),
        error: first_error,
    })
}

/// The number to keep that the page sent to `write_autosave`: an integer JSON number in
/// [`KEEP_RANGE`], or `None` for each other value.
fn keep_count(keep: &serde_json::Value) -> Option<u64> {
    keep.as_u64().filter(|keep| KEEP_RANGE.contains(keep))
}

/// The entry that a write wrote, and the number of entries to keep, for [`prune`].
struct Written<'a> {
    id: &'a str,
    file: Option<&'a str>,
    keep: u64,
}

/// Removes the oldest entries, so that `directory` holds `written.keep` entries after the write
/// of the entry `written.id` (ADR 089).
///
/// The pruning first chooses the entries to remove, and then removes them. The order is the
/// oldest first: the time of the entry, and then the identifier. It goes through no more
/// entries to remove than the number over `keep`. It never chooses the entry `written.id`. When
/// the written entry has the project file `written.file`, it never chooses an entry that is not
/// `saved` and has that same `file`, because such an entry holds changes that no open chose to
/// drop.
///
/// The pruning reads each entry before it chooses it, also for a write with no `file`. An entry
/// that cannot be read is not removed, as nothing shows what it holds, but it uses one of the
/// places over `keep`, as an entry that the pruning removes does: the pruning does not remove a
/// newer entry in its place, which can be the only copy of unsaved work. So a read that fails
/// for a short time removes fewer entries, and a later write removes the rest.
///
/// A removal that fails leaves its entry for a later write. The pruning does not choose a newer
/// entry in its place, so a file that a reader holds open never costs the work of a newer entry.
///
/// The pruning is not a step of the write: a removal that fails, an entry whose type or time
/// cannot be read, and an entry that cannot be read leave more entries, and the write still
/// succeeded. An entry that is not valid holds no work, so the pruning can remove it. An entry
/// that is gone when the pruning reads it uses a place too: the directory holds one entry less.
///
/// `ended` tells whether the recovery ended. The pruning tests it first, after the list of the
/// directory, after each read of an entry, and directly before each removal, and it stops when
/// the recovery ended: the end can come while a read or a removal waits for the file system, and
/// after the end no command changes the directory. `remove` removes one file.
fn prune(
    directory: &Path,
    project_limit: u64,
    written: &Written<'_>,
    ended: impl Fn() -> bool,
    mut remove: impl FnMut(&Path) -> io::Result<()>,
) {
    if ended() {
        return;
    }
    let Ok(listing) = fs::read_dir(directory) else {
        return;
    };
    let mut present: Vec<(SystemTime, String, PathBuf)> = Vec::new();
    for item in listing.flatten() {
        let name = item.file_name();
        let Some(id) = name.to_str().and_then(entry::entry_id_of_file_name) else {
            continue;
        };
        if !item.file_type().is_ok_and(|file_type| file_type.is_file()) {
            continue;
        }
        let Ok(time) = item.metadata().and_then(|metadata| metadata.modified()) else {
            continue;
        };
        present.push((time, id.to_owned(), item.path()));
    }
    if ended() {
        return;
    }
    let excess = (present.len() as u64).saturating_sub(written.keep);
    if excess == 0 {
        return;
    }
    present.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
    let mut chosen: Vec<PathBuf> = Vec::new();
    let mut places = 0;
    for (_, id, path) in present {
        if places >= excess {
            break;
        }
        if id == written.id {
            continue;
        }
        let kind = kind_beside(&path, project_limit, written.file);
        if ended() {
            return;
        }
        match kind {
            Beside::UnsavedWork => continue,
            Beside::NotKnown => {
                places += 1;
                continue;
            }
            Beside::Other => {}
        }
        chosen.push(path);
        places += 1;
    }
    for path in chosen {
        if ended() {
            return;
        }
        // A failed removal is not an error of the write, and it chooses no other entry.
        let _ = remove(&path);
    }
}

/// What the entry at `path` is beside the written entry, for the pruning.
enum Beside {
    /// The written entry has a `file`, and this entry is not `saved` and has the same `file`: it
    /// must stay.
    UnsavedWork,
    /// The entry cannot be read: it stays, and it uses a place of the pruning.
    NotKnown,
    /// Each other entry: a valid entry of another work, an entry that is not valid, or an entry
    /// that is gone.
    Other,
}

/// What the entry at `path` is beside a written entry whose project file is `written_file`.
fn kind_beside(path: &Path, project_limit: u64, written_file: Option<&str>) -> Beside {
    match entry::read(path, project_limit) {
        Ok((content, _))
            if written_file.is_some()
                && !content.saved
                && content.file.as_deref() == written_file =>
        {
            Beside::UnsavedWork
        }
        Ok(_) | Err(ReadRecoveryError::Invalid(_)) => Beside::Other,
        Err(ReadRecoveryError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
            Beside::Other
        }
        Err(ReadRecoveryError::Io(_)) => Beside::NotKnown,
    }
}
