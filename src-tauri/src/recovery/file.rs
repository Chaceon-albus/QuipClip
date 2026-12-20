//! The recovery file of ADR 073 and the names of the files in the recovery directory.
//!
//! A recovery file is one JSON object with no indentation:
//!
//! ```json
//! {"recoveryVersion":1,"projectPath":"/Users/me/Cuts/Stream.qcproj","project":{...}}
//! ```
//!
//! `project` is a project document of ADR 072 with no `relPath`. It has the rules of a project
//! file, and the size limit of a project file applies to it with the measure of a save. A read
//! accepts a file of that limit plus [`READ_MARGIN_BYTES`].
//!
//! This build writes no recovery file. An earlier build left `current.json` and the offers
//! `offer-<id>.json`, and the autosave of ADR 089 gives each of them the name of an entry. An
//! entry of version 1 is such a file, and the autosave entry of version 2 keeps the rules of its
//! document (`autosave::entry`).

use crate::project::{self, ProjectFile, ProjectFileError};
use serde::{Deserialize, Deserializer};
use std::fs;
use std::io::{self, Read};
use std::time::SystemTime;

/// The version of the recovery file of ADR 073, which a read of an entry accepts (ADR 089).
pub const RECOVERY_VERSION: u64 = 1;

/// The bytes that a recovery file can have above the size limit of a project file: the fields
/// around the document, and its `projectPath`.
pub const READ_MARGIN_BYTES: u64 = 64 * 1024;

/// The recovery file of the session of the owner of an earlier build.
pub const CURRENT_FILE_NAME: &str = "current.json";

/// The file whose lock makes a process the owner. No step removes it.
pub const OWNER_LOCK_FILE_NAME: &str = "owner.lock";

const OFFER_PREFIX: &str = "offer-";
const OFFER_SUFFIX: &str = ".json";
const OFFER_ID_LEN: usize = 16;

/// The start of the name of a temporary file that a write of `current.json` of an earlier build
/// made (`fsutil::write_bytes_atomically`).
const CURRENT_TEMPORARY_PREFIX: &str = ".current.json.tmp-";

/// True when `id` has the exact form of the identifier of an offer: 16 lowercase hexadecimal
/// digits. An autosave entry has the same form (ADR 089).
#[must_use]
pub fn is_offer_id(id: &str) -> bool {
    id.len() == OFFER_ID_LEN
        && id
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// The file name of the offer `id`. The caller checked `id` with [`is_offer_id`]. A test makes
/// the offer of an earlier build with it.
#[cfg(test)]
#[must_use]
pub fn offer_file_name(id: &str) -> String {
    format!("{OFFER_PREFIX}{id}{OFFER_SUFFIX}")
}

/// The identifier of an offer from its file name, or `None` for each other name.
#[must_use]
pub fn offer_id_of_file_name(name: &str) -> Option<&str> {
    name.strip_prefix(OFFER_PREFIX)
        .and_then(|rest| rest.strip_suffix(OFFER_SUFFIX))
        .filter(|id| is_offer_id(id))
}

/// True when `name` is the whole name of a temporary file of a write of `current.json`, in the
/// exact form that `fsutil::create_temporary_file` gives: `.current.json.tmp-<pid>-<sequence>`.
/// `list_autosaves` removes such a file that an earlier build left (ADR 089).
/// The process id is the canonical decimal text of a `u32`, and the sequence that of a `u64`:
/// digits only, no sign, no leading zero but `0` itself, and in range.
#[must_use]
pub fn is_current_temporary_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix(CURRENT_TEMPORARY_PREFIX) else {
        return false;
    };
    is_temporary_suffix(rest)
}

/// True when `name` is the whole name of a temporary file of a write of the file `file_name`,
/// in the form `.<file_name>.tmp-<pid>-<sequence>` of [`is_current_temporary_name`]. The autosave
/// entries of ADR 089 use it for their own names.
#[must_use]
pub(crate) fn is_temporary_name_of(name: &str, file_name: &str) -> bool {
    name.strip_prefix('.')
        .and_then(|rest| rest.strip_prefix(file_name))
        .and_then(|rest| rest.strip_prefix(".tmp-"))
        .is_some_and(is_temporary_suffix)
}

/// True when `rest` is `<pid>-<sequence>`, the end of the name of a temporary file.
fn is_temporary_suffix(rest: &str) -> bool {
    let Some((pid, sequence)) = rest.split_once('-') else {
        return false;
    };
    is_canonical_decimal::<u32>(pid) && is_canonical_decimal::<u64>(sequence)
}

/// True when `text` is the canonical decimal text of a value of `T`: the text that `to_string`
/// gives for the value that it reads as.
fn is_canonical_decimal<T>(text: &str) -> bool
where
    T: std::str::FromStr + ToString,
{
    !text.is_empty()
        && text.bytes().all(|byte| byte.is_ascii_digit())
        && text
            .parse::<T>()
            .is_ok_and(|value| value.to_string() == text)
}

/// The canonical decimal value of a `u64`, or `None` for each other text. The token of a
/// recovery session has this form.
#[must_use]
pub fn parse_canonical_u64(text: &str) -> Option<u64> {
    if is_canonical_decimal::<u64>(text) {
        text.parse().ok()
    } else {
        None
    }
}

/// The largest recovery file that a read accepts.
#[must_use]
pub fn read_limit(project_limit: u64) -> u64 {
    project_limit.saturating_add(READ_MARGIN_BYTES)
}

/// The content of a valid recovery file.
#[derive(Debug, Clone, PartialEq)]
pub struct RecoveryContent {
    pub project_path: Option<String>,
    pub project: ProjectFile,
}

/// Why a recovery file or an autosave entry (ADR 089) is not valid.
#[derive(Debug)]
pub enum InvalidRecoveryFile {
    /// The file has more bytes than [`read_limit`].
    TooLarge,
    /// The file is not JSON, or it does not have the fields of a recovery file.
    Shape,
    /// `recoveryVersion` is absent or another value than [`RECOVERY_VERSION`].
    Version,
    /// The document does not have the rules of a project file.
    Document(ProjectFileError),
}

/// A failure to read a recovery file or an autosave entry (ADR 089).
#[derive(Debug)]
pub enum ReadRecoveryError {
    /// The file could not be read. The caller leaves it.
    Io(io::Error),
    /// The file was read and is not valid.
    Invalid(InvalidRecoveryFile),
}

#[cfg(test)]
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct RecoveryFileOut<'a> {
    recovery_version: u64,
    project_path: Option<&'a str>,
    project: &'a ProjectFile,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RecoveryFileIn {
    /// [`decode_value`] checked the version before this read.
    #[serde(rename = "recoveryVersion")]
    _recovery_version: serde::de::IgnoredAny,
    /// A string or null. The field must be present: `deserialize_with` makes it required.
    #[serde(deserialize_with = "deserialize_nullable_string")]
    project_path: Option<String>,
    project: serde_json::Value,
}

fn deserialize_nullable_string<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer)
}

/// Makes the bytes of a recovery file, as an earlier build wrote it. A test makes the files of
/// ADR 073 with it.
///
/// The document has the steps of [`prepare_document`]. The whole file must also fit in
/// [`read_limit`], so that a read accepts it.
#[cfg(test)]
pub fn encode(
    project_path: Option<&str>,
    project: serde_json::Value,
    project_limit: u64,
) -> Result<Vec<u8>, ProjectFileError> {
    let document = prepare_document(project, project_limit)?;
    let bytes = serde_json::to_vec(&RecoveryFileOut {
        recovery_version: RECOVERY_VERSION,
        project_path,
        project: &document,
    })?;
    check_read_limit(&bytes, project_limit)?;
    Ok(bytes)
}

/// The document that an autosave entry (ADR 089) holds, made from the document that the page
/// sent, with the steps of the recovery file of ADR 073. The document is read with the steps of
/// a project file. Its `relPath` values go, as a save ignores those of the caller, and the
/// document then has the rules of a project file and the size limit `project_limit` with the
/// measure of a save. So a document that a save accepts is never refused here.
pub(crate) fn prepare_document(
    project: serde_json::Value,
    project_limit: u64,
) -> Result<ProjectFile, ProjectFileError> {
    let mut document = project::document_from_value(project)?;
    for source in &mut document.sources {
        source.rel_path = None;
    }
    project::validate_project(&document)?;
    project::serialize_for_save(&document, project_limit)?;
    Ok(document)
}

/// Refuses the bytes of a whole file that a read would not accept: more than [`read_limit`].
pub(crate) fn check_read_limit(bytes: &[u8], project_limit: u64) -> Result<(), ProjectFileError> {
    let limit = read_limit(project_limit);
    if bytes.len() as u64 > limit {
        return Err(ProjectFileError::TooLarge { limit });
    }
    Ok(())
}

/// Reads and validates a recovery file that was already read as JSON. An autosave entry of
/// version 1 is such a file (ADR 089).
pub(crate) fn decode_value(
    value: serde_json::Value,
) -> Result<RecoveryContent, InvalidRecoveryFile> {
    let version = value
        .as_object()
        .ok_or(InvalidRecoveryFile::Shape)?
        .get("recoveryVersion")
        .and_then(serde_json::Value::as_u64);
    if version != Some(RECOVERY_VERSION) {
        return Err(InvalidRecoveryFile::Version);
    }
    let raw = RecoveryFileIn::deserialize(value).map_err(|_| InvalidRecoveryFile::Shape)?;
    Ok(RecoveryContent {
        project_path: raw.project_path,
        project: read_document(raw.project)?,
    })
}

/// Reads and validates the document of a recovery file or of an autosave entry (ADR 089) with
/// the rules of a project file.
pub(crate) fn read_document(value: serde_json::Value) -> Result<ProjectFile, InvalidRecoveryFile> {
    let document = project::document_from_value(value).map_err(InvalidRecoveryFile::Document)?;
    // No writer of a recovery file or of an entry writes `relPath`, so a file that has one is
    // neither.
    if document
        .sources
        .iter()
        .any(|source| source.rel_path.is_some())
    {
        return Err(InvalidRecoveryFile::Shape);
    }
    project::validate_project(&document)
        .map_err(|error| InvalidRecoveryFile::Document(error.into()))?;
    Ok(document)
}

/// The bytes of a file that the caller opened, and the time of its last write. The read stops
/// one byte after [`read_limit`], and a larger file is not valid. An autosave entry opens its
/// file itself, with no link followed (ADR 089).
pub(crate) fn read_file_bytes(
    file: fs::File,
    project_limit: u64,
) -> Result<(Vec<u8>, SystemTime), ReadRecoveryError> {
    let limit = read_limit(project_limit);
    let modified = file
        .metadata()
        .and_then(|metadata| metadata.modified())
        .map_err(ReadRecoveryError::Io)?;
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(ReadRecoveryError::Io)?;
    if bytes.len() as u64 > limit {
        return Err(ReadRecoveryError::Invalid(InvalidRecoveryFile::TooLarge));
    }
    Ok((bytes, modified))
}
