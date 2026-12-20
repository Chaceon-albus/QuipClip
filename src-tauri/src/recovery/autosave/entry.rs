//! The autosave entry file and the names of the entries (ADR 089).
//!
//! An entry is the file `entry-<id>.json` in the recovery directory. `<id>` is 16 lowercase
//! hexadecimal digits. The entry is one JSON object with no indentation:
//!
//! ```json
//! {"recoveryVersion":2,"file":"/Users/me/Cuts/Stream.qcproj","fileRevision":"e3b0c442…b855","proposedPath":null,"saved":false,"project":{...}}
//! ```
//!
//! - `file` is the canonical path of the project file when the project had one, else null.
//! - `fileRevision` is the revision of the project file `file` that the page last loaded or
//!   saved (`project::file_revision`: the SHA-256 digest of its bytes, as 64 lowercase
//!   hexadecimal digits; shortened in the example). It is null exactly when `file` is null.
//! - `proposedPath` is the proposed path of a project with no file (ADR 073), or null.
//! - `saved` is true when the project had the file `file` and was not modified (ADR 072). An
//!   entry with no `file` is not `saved`.
//!
//! [`check_fields`] holds these rules of the fields. A write refuses work that breaks one, and a
//! read takes an entry that breaks one as not valid. `file` and `proposedPath` are not checked
//! as paths, as the recovery file of ADR 073 does not check its `projectPath`.
//! - `project` is a project document of ADR 072 with no `relPath`, with the rules and the size
//!   limit of the recovery file of ADR 073.
//!
//! A read also accepts the recovery file of ADR 073 (`recoveryVersion` 1). Its `projectPath` is
//! then the proposed path, with no `file` and no `fileRevision`, and the entry is not `saved`.

use crate::project::{self, ProjectFile, ProjectFileError};
use crate::recovery::file::{self, InvalidRecoveryFile, ReadRecoveryError};
use serde::{Deserialize, Deserializer, Serialize};
use std::path::Path;
use std::time::SystemTime;

/// The version of the entry that this build writes. A read accepts this version and version 1.
pub const ENTRY_VERSION: u64 = 2;

const ENTRY_PREFIX: &str = "entry-";
const ENTRY_SUFFIX: &str = ".json";

/// True when `id` has the exact form of the identifier of an entry: 16 lowercase hexadecimal
/// digits, the form of the identifier of an offer of ADR 073. The backend checks each
/// identifier from the page with it before it makes a path.
#[must_use]
pub fn is_entry_id(id: &str) -> bool {
    file::is_offer_id(id)
}

/// The file name of the entry `id`. The caller checked `id` with [`is_entry_id`].
#[must_use]
pub fn entry_file_name(id: &str) -> String {
    format!("{ENTRY_PREFIX}{id}{ENTRY_SUFFIX}")
}

/// The identifier of an entry from its file name, or `None` for each other name.
#[must_use]
pub fn entry_id_of_file_name(name: &str) -> Option<&str> {
    name.strip_prefix(ENTRY_PREFIX)
        .and_then(|rest| rest.strip_suffix(ENTRY_SUFFIX))
        .filter(|id| is_entry_id(id))
}

/// True when `name` is the whole name of a temporary file that a write of an entry makes:
/// `.entry-<id>.json.tmp-<pid>-<sequence>`, with an identifier of the right form and the
/// numbers in the form of [`file::is_current_temporary_name`].
#[must_use]
pub fn is_entry_temporary_name(name: &str) -> bool {
    // The name of the entry is `entry-` and 16 digits and `.json`, all ASCII, so the length
    // cuts the name at a character boundary when the name starts with the prefix.
    let entry_name_len = ENTRY_PREFIX.len() + 16 + ENTRY_SUFFIX.len();
    let Some(rest) = name.strip_prefix('.') else {
        return false;
    };
    let Some(entry_name) = rest.get(..entry_name_len) else {
        return false;
    };
    entry_id_of_file_name(entry_name).is_some() && file::is_temporary_name_of(name, entry_name)
}

/// The content of a valid entry.
#[derive(Debug, Clone, PartialEq)]
pub struct EntryContent {
    pub file: Option<String>,
    pub file_revision: Option<String>,
    pub proposed_path: Option<String>,
    pub saved: bool,
    pub project: ProjectFile,
}

/// The bytes of an entry that the backend made from the work of the page, and the `file` of
/// that work, which the pruning after the write needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedEntry {
    pub bytes: Vec<u8>,
    pub file: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EntryFileOut<'a> {
    recovery_version: u64,
    file: Option<&'a str>,
    file_revision: Option<&'a str>,
    proposed_path: Option<&'a str>,
    saved: bool,
    project: &'a ProjectFile,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EntryFileIn {
    /// [`decode`] checked the version before this read.
    #[serde(rename = "recoveryVersion")]
    _recovery_version: serde::de::IgnoredAny,
    /// A string or null. The field must be present: `deserialize_with` makes it required.
    #[serde(deserialize_with = "deserialize_nullable_string")]
    file: Option<String>,
    #[serde(deserialize_with = "deserialize_nullable_string")]
    file_revision: Option<String>,
    #[serde(deserialize_with = "deserialize_nullable_string")]
    proposed_path: Option<String>,
    saved: bool,
    project: serde_json::Value,
}

/// The work that `write_autosave` writes, as the page sends it: `{ file, fileRevision,
/// proposedPath, saved, project }`. The core reads it from the JSON of the page itself, so work of a wrong shape is a
/// refused document, as a state of a wrong shape is in `finish_restore` (ADR 073).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WorkIn {
    #[serde(deserialize_with = "deserialize_nullable_string")]
    file: Option<String>,
    #[serde(deserialize_with = "deserialize_nullable_string")]
    file_revision: Option<String>,
    #[serde(deserialize_with = "deserialize_nullable_string")]
    proposed_path: Option<String>,
    saved: bool,
    project: serde_json::Value,
}

fn deserialize_nullable_string<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer)
}

/// Checks the fields of an entry beside its document (ADR 089). The write and the read use it,
/// so a write never makes an entry that a read takes as not valid.
///
/// - `fileRevision` is null exactly when `file` is null, and otherwise it has the form of a
///   revision of a project file (`project::is_file_revision`).
/// - An entry that is `saved` has a `file`.
pub fn check_fields(
    file: Option<&str>,
    file_revision: Option<&str>,
    saved: bool,
) -> Result<(), &'static str> {
    match (file, file_revision) {
        (None, None) => {}
        (Some(_), Some(revision)) if project::is_file_revision(revision) => {}
        (Some(_), Some(_)) => {
            return Err("a fileRevision that is not 64 lowercase hexadecimal digits")
        }
        (None, Some(_)) => return Err("a fileRevision with no file"),
        (Some(_), None) => return Err("a file with no fileRevision"),
    }
    if saved && file.is_none() {
        return Err("a saved entry with no file");
    }
    Ok(())
}

/// Makes the bytes of an entry from the work that the page sent.
///
/// Only a JSON object with exactly the five fields is work, and its fields must pass
/// [`check_fields`]. The document has the steps of the recovery file of ADR 073: no `relPath`,
/// the rules of a project file, and the size limit `project_limit` with the measure of a save.
/// The whole entry must also fit in [`file::read_limit`], so that a read accepts it.
pub fn encode_work(
    work: serde_json::Value,
    project_limit: u64,
) -> Result<EncodedEntry, ProjectFileError> {
    // serde reads a sequence into a struct too, so `[file, revision, path, saved, project]`
    // would otherwise pass as the five fields.
    let fields = serde_json::Map::deserialize(work)?;
    let work = WorkIn::deserialize(serde_json::Value::Object(fields))?;
    check_fields(
        work.file.as_deref(),
        work.file_revision.as_deref(),
        work.saved,
    )
    .map_err(|message| ProjectFileError::Json(serde::de::Error::custom(message)))?;
    let document = file::prepare_document(work.project, project_limit)?;
    let bytes = serde_json::to_vec(&EntryFileOut {
        recovery_version: ENTRY_VERSION,
        file: work.file.as_deref(),
        file_revision: work.file_revision.as_deref(),
        proposed_path: work.proposed_path.as_deref(),
        saved: work.saved,
        project: &document,
    })?;
    file::check_read_limit(&bytes, project_limit)?;
    Ok(EncodedEntry {
        bytes,
        file: work.file,
    })
}

/// Reads and validates the bytes of an entry: an entry of version 2, or a recovery file of
/// ADR 073 (version 1).
pub fn decode(bytes: &[u8]) -> Result<EntryContent, InvalidRecoveryFile> {
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|_| InvalidRecoveryFile::Shape)?;
    let version = value
        .as_object()
        .ok_or(InvalidRecoveryFile::Shape)?
        .get("recoveryVersion")
        .and_then(serde_json::Value::as_u64);
    match version {
        Some(file::RECOVERY_VERSION) => {
            let content = file::decode_value(value)?;
            Ok(EntryContent {
                file: None,
                file_revision: None,
                proposed_path: content.project_path,
                saved: false,
                project: content.project,
            })
        }
        Some(ENTRY_VERSION) => {
            let raw = EntryFileIn::deserialize(value).map_err(|_| InvalidRecoveryFile::Shape)?;
            check_fields(raw.file.as_deref(), raw.file_revision.as_deref(), raw.saved)
                .map_err(|_| InvalidRecoveryFile::Shape)?;
            Ok(EntryContent {
                file: raw.file,
                file_revision: raw.file_revision,
                proposed_path: raw.proposed_path,
                saved: raw.saved,
                project: file::read_document(raw.project)?,
            })
        }
        _ => Err(InvalidRecoveryFile::Version),
    }
}

/// Reads and validates the entry at `path`, and answers its content and its time: the time of
/// the last write of its file. The read has the size limit of a recovery file.
///
/// Only a regular file at `path` is an entry (see [`open_entry`]). Each other kind of file, such
/// as a link or a named pipe, is an error of the kind `NotFound`, as the list does not show it.
pub fn read(
    path: &Path,
    project_limit: u64,
) -> Result<(EntryContent, SystemTime), ReadRecoveryError> {
    let opened = open_entry(path).map_err(ReadRecoveryError::Io)?;
    let (bytes, modified) = file::read_file_bytes(opened, project_limit)?;
    let content = decode(&bytes).map_err(ReadRecoveryError::Invalid)?;
    Ok((content, modified))
}

/// Opens the entry file at `path` for a read, never through a link, and never a file that is not
/// a regular file. A command reads an entry while it holds the command lock, so the open of a
/// named pipe, which waits for a writer, would hold the end of the recovery at a quit.
///
/// The type of `path` itself is checked first, with no link followed. On macOS the open then
/// does not follow a link (`O_NOFOLLOW`) and does not wait (`O_NONBLOCK`), so a file that
/// another program puts at `path` between the check and the open cannot make it wait or follow
/// a link either. On Windows the open takes a reparse point, such as a symbolic link or a
/// junction, as itself and not as its target (`FILE_FLAG_OPEN_REPARSE_POINT`). On each platform,
/// the type of the open file is checked again: the metadata of an open link is the metadata of
/// a link, not of a regular file, so the check refuses it.
fn open_entry(path: &Path) -> std::io::Result<std::fs::File> {
    let not_an_entry = || {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "not a regular file: not an entry",
        )
    };
    if !std::fs::symlink_metadata(path)?.file_type().is_file() {
        return Err(not_an_entry());
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NONBLOCK (0x0004) and O_NOFOLLOW (0x0100) of <sys/fcntl.h> on macOS. A read of a
        // regular file does not change with O_NONBLOCK.
        options.custom_flags(0x0004 | 0x0100);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT of <winbase.h>. `File::metadata` reads the reparse tag
        // of such a handle, so a handle to a link has the type of a link.
        options.custom_flags(0x0020_0000);
    }
    let opened = options.open(path)?;
    if !opened.metadata()?.file_type().is_file() {
        return Err(not_an_entry());
    }
    Ok(opened)
}
