//! Persistence for versioned QuipClip project files.

use crate::time::{FrameCount, Pts, Rational, TickCount};
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf, Prefix};

/// The project schema this build reads and writes.
pub const CURRENT_SCHEMA_VERSION: u32 = 1;

const JAVASCRIPT_MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

/// The largest number of characters (Unicode scalar values) in the name of a segment (ADR 065).
pub const SEGMENT_NAME_MAX_CHARS: usize = 80;

/// The most bytes in front of the size of a revision that the fingerprint of an FLV covers
/// (ADR 058). `crate::flv::growth::FINGERPRINT_LEN` has the same value.
pub const FINGERPRINT_MAX_LEN: u64 = 64 * 1024;

/// The largest project file in bytes that `load` reads and `save` writes (32 MiB). A larger file
/// is refused with [`ProjectFileError::TooLarge`], so a wrong or hostile file cannot fill the
/// memory of the process.
pub const PROJECT_FILE_MAX_BYTES: u64 = 32 * 1024 * 1024;

/// A project document stored in a `.qcproj` file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectFile {
    pub schema_version: u32,
    pub sources: Vec<Source>,
    /// The sequence: each clip places one source, and the array order is the sequence order
    /// (ADR 052).
    pub clips: Vec<Clip>,
    /// The segments in export order (ADR 007). Each boundary names a clip (ADR 052).
    pub segments: Vec<Segment>,
}

/// The output resolution in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resolution {
    pub w: u32,
    pub h: u32,
}

/// Durable identity, location, revision, and source video timing metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Source {
    pub id: String,
    pub path: String,
    /// The path of the source relative to the directory of the project file, with `/` between
    /// its parts, or `None` when the two paths have no common root (ADR 072). `save` writes it
    /// from `path` and ignores the value of the caller. The file has no `relPath` field for
    /// `None`, and the loader refuses `null` and a value that `is_valid_rel_path` refuses.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present"
    )]
    pub rel_path: Option<String>,
    pub size: u64,
    pub mtime: i64,
    pub video_stream_index: u32,
    pub video_time_base: Rational,
    pub video_start_pts: Option<Pts>,
    /// The PTS that follows the last presented frame, the end boundary of the clip range, or
    /// `None` when the probe could not read it (ADR 052).
    pub video_end_pts: Option<Pts>,
    pub video_duration_ticks: Option<TickCount>,
    pub approximate_duration_seconds: Option<f64>,
    pub avg_frame_rate: Option<Rational>,
    pub r_frame_rate: Option<Rational>,
    pub reported_frame_count: Option<FrameCount>,
    /// The absolute index of the audio stream that the user chose for this source, or `None`
    /// when the source has no override and uses its preferred audio stream (ADR 070). The file
    /// has no `audioStreamIndex` field for `None`: the field is not written for `None`, and the
    /// loader refuses `null`. A value is a non-negative integer that fits a `u32`, as the
    /// absolute stream index of ffprobe does.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present_stream_index"
    )]
    pub audio_stream_index: Option<u32>,
    /// The fingerprint of an FLV that the import kept, or `None` when it kept none (ADR 058,
    /// ADR 072). The file has no `fingerprint` field for `None`, and the loader refuses `null`.
    /// `validate_project` refuses a fingerprint that `parse_fingerprint` refuses.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present"
    )]
    pub fingerprint: Option<SourceFingerprint>,
}

/// The text form of the fingerprint of an FLV (ADR 058, ADR 072): the FNV-1a hash of the bytes
/// from `start` to the size of the revision.
///
/// - `start` is a canonical decimal string of a `u64`: digits only, and no leading zero but
///   `"0"` itself. It is smaller than the size of the revision, and the size less `start` is
///   [`FINGERPRINT_MAX_LEN`] at most.
/// - `fnv1a64` is the hash as exactly 16 lowercase hexadecimal digits.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct SourceFingerprint {
    pub start: String,
    pub fnv1a64: String,
}

/// The fields of [`SourceFingerprint`], read by the derived reader of serde. That reader also
/// takes a sequence (`["13", "9f3c5a7714e0b2d1"]`), so [`SourceFingerprint`] gives it a map only.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceFingerprintFields {
    start: String,
    fnv1a64: String,
}

impl<'de> Deserialize<'de> for SourceFingerprint {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct ObjectOnly;

        impl<'de> Visitor<'de> for ObjectOnly {
            type Value = SourceFingerprint;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an object with the fields start and fnv1a64")
            }

            fn visit_map<A>(self, map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let fields = SourceFingerprintFields::deserialize(
                    serde::de::value::MapAccessDeserializer::new(map),
                )?;
                Ok(SourceFingerprint {
                    start: fields.start,
                    fnv1a64: fields.fnv1a64,
                })
            }
        }

        deserializer.deserialize_map(ObjectOnly)
    }
}

impl SourceFingerprint {
    /// The text form of the fingerprint `[start, size)` with the hash `hash`.
    pub fn from_parts(start: u64, hash: u64) -> Self {
        Self {
            start: start.to_string(),
            fnv1a64: format!("{hash:016x}"),
        }
    }
}

/// The start and the hash of `fingerprint`, the fingerprint of a revision of `size` bytes, or
/// `None` when it breaks a rule of [`SourceFingerprint`].
pub fn parse_fingerprint(fingerprint: &SourceFingerprint, size: u64) -> Option<(u64, u64)> {
    let start = parse_canonical_u64(&fingerprint.start)?;
    if start >= size || size - start > FINGERPRINT_MAX_LEN {
        return None;
    }
    let hash_text = fingerprint.fnv1a64.as_bytes();
    if hash_text.len() != 16
        || !hash_text
            .iter()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte))
    {
        return None;
    }
    let hash = u64::from_str_radix(&fingerprint.fnv1a64, 16).ok()?;
    Some((start, hash))
}

/// The value of a canonical decimal string of a `u64`, or `None` for another text.
fn parse_canonical_u64(text: &str) -> Option<u64> {
    let bytes = text.as_bytes();
    if bytes.is_empty()
        || !bytes.iter().all(u8::is_ascii_digit)
        || (bytes.len() > 1 && bytes[0] == b'0')
    {
        return None;
    }
    text.parse().ok()
}

/// True when `rel_path` is a relative path of the project file (ADR 072): parts with `/` between
/// them, zero or more `..` parts first and then one or more names. Each part is exactly one path
/// component of the kind `ParentDir` or `Normal`. That refuses an empty text, an empty part, `.`,
/// a root, a drive, a NUL, a `..` after a name, and on Windows a part that holds a backslash. On
/// every host, the first part must not have the form of a drive (an ASCII letter and `:`), so a
/// file from Windows reads the same on macOS.
///
/// A `..` after a name is refused because the candidate builder resolves the parts by their text:
/// with only leading `..` parts, it never takes a named component off, so a symbolic link in the
/// path cannot change the file that the path names.
pub fn is_valid_rel_path(rel_path: &str) -> bool {
    if rel_path.contains('\0') || starts_with_drive(rel_path) {
        return false;
    }
    let mut parts = rel_path.split('/').peekable();
    while parts.peek() == Some(&"..") {
        parts.next();
    }
    let mut names = 0usize;
    for part in parts {
        if !is_rel_path_name(part) {
            return false;
        }
        names += 1;
    }
    names > 0
}

/// True when `text` starts with the form of a drive: an ASCII letter and `:`.
fn starts_with_drive(text: &str) -> bool {
    matches!(text.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic())
}

/// True when `part` is exactly one path component of the kind `Normal`, and the text of that
/// component is the whole part. `Path::components` drops a `.` after a name, so the last test
/// refuses a part such as `a\.` on Windows.
fn is_rel_path_name(part: &str) -> bool {
    let mut components = Path::new(part).components();
    match (components.next(), components.next()) {
        (Some(component @ Component::Normal(_)), None) => {
            component.as_os_str().to_str() == Some(part)
        }
        _ => false,
    }
}

/// True when `path` is a path text that a document can hold for a source: not empty, and with
/// no NUL (ADR 072).
pub fn is_valid_source_path(path: &str) -> bool {
    !path.is_empty() && !path.contains('\0')
}

/// The path of `source` relative to the directory `base`, with `/` between its parts (ADR
/// 072), or `None` when the two paths are not both absolute, when their prefixes or roots are
/// not equal (another drive or another share on Windows), when a component is not valid
/// Unicode, or when the result is not a valid `relPath`.
///
/// The comparison is by component, not by text: `fs::canonicalize` gives a verbatim path on
/// Windows (`\\?\C:\...`), and a verbatim drive and a plain drive of the same letter are one
/// root. The source file does not have to exist.
pub fn relative_path(base: &Path, source: &Path) -> Option<String> {
    if !base.is_absolute() || !source.is_absolute() {
        return None;
    }
    let base_components: Vec<Component<'_>> = base.components().collect();
    let source_components: Vec<Component<'_>> = source.components().collect();
    let (base_root, base_rest) = split_root(&base_components)?;
    let (source_root, source_rest) = split_root(&source_components)?;
    if !same_root(&base_root, &source_root) {
        return None;
    }
    let common = base_rest
        .iter()
        .zip(source_rest)
        .take_while(|(left, right)| left == right)
        .count();
    let mut parts: Vec<&str> = Vec::new();
    for component in &base_rest[common..] {
        component.as_os_str().to_str()?;
        parts.push("..");
    }
    for component in &source_rest[common..] {
        parts.push(component.as_os_str().to_str()?);
    }
    let joined = parts.join("/");
    is_valid_rel_path(&joined).then_some(joined)
}

/// The root of an absolute path. [`same_root`] compares two of them.
#[derive(Debug)]
enum RootKey<'a> {
    /// The root of a path with no prefix, as each absolute path on Unix has.
    Plain,
    /// A drive, by its letter.
    Disk(u8),
    /// A share, by its server and its name.
    Share(&'a str, &'a str),
    /// Each other prefix, by its text.
    Other(&'a str),
}

/// True when two roots are one root: a verbatim drive or share is equal to the plain one, and
/// the letter of a drive and the names of a share compare with ASCII case folding only. Two
/// names that differ outside ASCII are two roots.
fn same_root(left: &RootKey<'_>, right: &RootKey<'_>) -> bool {
    match (left, right) {
        (RootKey::Plain, RootKey::Plain) => true,
        (RootKey::Disk(left), RootKey::Disk(right)) => left.eq_ignore_ascii_case(right),
        (RootKey::Share(left_server, left_share), RootKey::Share(right_server, right_share)) => {
            left_server.eq_ignore_ascii_case(right_server)
                && left_share.eq_ignore_ascii_case(right_share)
        }
        (RootKey::Other(left), RootKey::Other(right)) => left == right,
        _ => false,
    }
}

/// The root of an absolute path, and the components after it, or `None` for a path with no
/// root or with a prefix that is not Unicode.
fn split_root<'a, 'b>(
    components: &'b [Component<'a>],
) -> Option<(RootKey<'a>, &'b [Component<'a>])> {
    match components {
        [Component::RootDir, rest @ ..] => Some((RootKey::Plain, rest)),
        [Component::Prefix(prefix), Component::RootDir, rest @ ..] => {
            let key = match prefix.kind() {
                Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => RootKey::Disk(letter),
                Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
                    RootKey::Share(server.to_str()?, share.to_str()?)
                }
                Prefix::Verbatim(_) | Prefix::DeviceNS(_) => {
                    RootKey::Other(prefix.as_os_str().to_str()?)
                }
            };
            Some((key, rest))
        }
        _ => None,
    }
}

/// The paths at which a project file in the directory `project_directory` looks for `source`,
/// in order (ADR 072): its `relPath` resolved against that directory when the entry has one,
/// and then its `path`. Equal paths appear once.
///
/// Each part of `relPath` is resolved by its text: a name is added as a component, and `..`
/// takes the last component off. A verbatim path of Windows (`\\?\C:\...`) does not resolve
/// `..` when the system reads it, and `project_directory` is canonical, so the result names the
/// file that `save` measured the path to. A valid `relPath` has its `..` parts first
/// ([`is_valid_rel_path`]), so a `..` only takes off a component of `project_directory`, never a
/// name of the `relPath`, and a symbolic link in the `relPath` cannot change the target.
pub fn candidate_paths(project_directory: &Path, source: &Source) -> Vec<String> {
    let mut candidates = Vec::with_capacity(2);
    if let Some(rel_path) = source.rel_path.as_deref() {
        let mut resolved = PathBuf::from(project_directory);
        for part in rel_path.split('/') {
            if part == ".." {
                resolved.pop();
            } else {
                resolved.push(part);
            }
        }
        if let Some(text) = resolved.to_str() {
            candidates.push(text.to_owned());
        }
    }
    if !candidates.contains(&source.path) {
        candidates.push(source.path.clone());
    }
    candidates
}

/// Reads an `audioStreamIndex` field that is present. Only a non-negative integer that fits a
/// `u32` is an index, so `null`, a fraction, a negative number and a string are JSON errors. An
/// absent field is `None` through `serde(default)`, and never reaches this function.
fn deserialize_present_stream_index<'de, D>(deserializer: D) -> Result<Option<u32>, D::Error>
where
    D: Deserializer<'de>,
{
    u32::deserialize(deserializer).map(Some)
}

/// One placement of a source on the sequence. It stores no sequence time (ADR 052).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Clip {
    pub id: String,
    pub source_id: String,
}

/// One half-open interval on the sequence, from `in_pts` on the In clip to `out_pts` on the Out
/// clip. Each PTS is in the video time base of its own clip's source (ADR 002, ADR 052).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Segment {
    pub id: String,
    pub in_clip_id: String,
    pub in_pts: Pts,
    pub out_clip_id: String,
    pub out_pts: Pts,
    /// The name of the segment, or `None` for a segment with no name (ADR 065). The file has no
    /// `name` field for a segment with no name: the field is not written for `None`, and the
    /// loader refuses `null`. `validate_project` refuses a name that `is_valid_segment_name`
    /// refuses, when a document is read and when one is written.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present_name"
    )]
    pub name: Option<String>,
}

/// Reads a `name` field that is present. Only a string is a name, so `null` is a JSON error. An
/// absent field is `None` through `serde(default)`, and never reaches this function.
fn deserialize_present_name<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    String::deserialize(deserializer).map(Some)
}

/// Reads an optional field that is present, such as `relPath` or `fingerprint`. Only a value of
/// the type is accepted, so `null` is a JSON error. An absent field is `None` through
/// `serde(default)`, and never reaches this function.
pub(crate) fn deserialize_present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

/// True when the text is a valid segment name by the rule of ADR 065, the rule of
/// `isValidSegmentName` in `src/features/timeline/segmentName.ts`:
///
/// - 1 to 80 characters, each one Unicode scalar value;
/// - no character with the Unicode property `White_Space` (`char::is_whitespace`) at the start or
///   at the end;
/// - no control character of the general category `Cc` (`char::is_control`), no U+2028 and no
///   U+2029.
///
/// A Rust string cannot hold a surrogate without its pair, so that condition needs no test here:
/// the JSON reader refuses such a string.
pub fn is_valid_segment_name(name: &str) -> bool {
    let count = name.chars().count();
    (1..=SEGMENT_NAME_MAX_CHARS).contains(&count)
        && !name.chars().next().is_some_and(char::is_whitespace)
        && !name.chars().next_back().is_some_and(char::is_whitespace)
        && !name
            .chars()
            .any(|character| character.is_control() || matches!(character, '\u{2028}' | '\u{2029}'))
}

/// A failure to read, validate, or save a project document.
#[derive(Debug)]
pub enum ProjectFileError {
    Io(io::Error),
    Json(serde_json::Error),
    Validation(ProjectValidationError),
    FutureSchemaVersion {
        found: u64,
        supported: u32,
    },
    /// The file, or the serialized document of a save, has more than `limit` bytes.
    TooLarge {
        limit: u64,
    },
}

/// A structurally valid project whose values violate project invariants.
#[derive(Debug, Clone, PartialEq)]
pub enum ProjectValidationError {
    SchemaVersion {
        found: u32,
        expected: u32,
    },
    NonPositiveTimebase {
        field: String,
    },
    InvalidFrameRate {
        field: String,
    },
    InvalidApproximateDuration {
        index: usize,
    },
    UnsafeInteger {
        field: String,
        value: i128,
    },
    EmptySourceId {
        index: usize,
    },
    DuplicateSourceId {
        index: usize,
    },
    EmptyClipId {
        index: usize,
    },
    DuplicateClipId {
        index: usize,
    },
    UnknownClipSource {
        index: usize,
        source_id: String,
    },
    EmptySegmentId {
        index: usize,
    },
    DuplicateSegmentId {
        index: usize,
    },
    UnknownSegmentClip {
        index: usize,
        field: &'static str,
        clip_id: String,
    },
    MissingSegmentStartPts {
        index: usize,
        source_id: String,
    },
    SegmentCrossesUnknownEnd {
        index: usize,
        clip_id: String,
    },
    InvalidSegmentRange {
        index: usize,
    },
    InvalidSegmentName {
        index: usize,
    },
    InvalidRelPath {
        index: usize,
    },
    InvalidFingerprint {
        index: usize,
    },
    InvalidSourcePath {
        index: usize,
    },
}

impl fmt::Display for ProjectValidationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SchemaVersion { found, expected } => write!(
                formatter,
                "schemaVersion must be {expected} when saving, but was {found}"
            ),
            Self::NonPositiveTimebase { field } => write!(formatter, "{field} must be positive"),
            Self::InvalidFrameRate { field } => write!(formatter, "{field} must be positive"),
            Self::InvalidApproximateDuration { index } => write!(
                formatter,
                "sources[{index}].approximateDurationSeconds must be finite and non-negative"
            ),
            Self::UnsafeInteger { field, value } => write!(
                formatter,
                "{field} value {value} is outside the JavaScript safe integer range"
            ),
            Self::EmptySourceId { index } => write!(formatter, "sources[{index}].id is empty"),
            Self::DuplicateSourceId { index } => {
                write!(formatter, "sources[{index}].id is duplicated")
            }
            Self::EmptyClipId { index } => write!(formatter, "clips[{index}].id is empty"),
            Self::DuplicateClipId { index } => write!(formatter, "clips[{index}].id is duplicated"),
            Self::UnknownClipSource { index, source_id } => write!(
                formatter,
                "clips[{index}].sourceId {source_id:?} does not name a source"
            ),
            Self::EmptySegmentId { index } => write!(formatter, "segments[{index}].id is empty"),
            Self::DuplicateSegmentId { index } => {
                write!(formatter, "segments[{index}].id is duplicated")
            }
            Self::UnknownSegmentClip {
                index,
                field,
                clip_id,
            } => write!(
                formatter,
                "segments[{index}].{field} {clip_id:?} does not name a clip"
            ),
            Self::MissingSegmentStartPts { index, source_id } => write!(
                formatter,
                "segments[{index}] references source {source_id:?} without videoStartPts"
            ),
            Self::SegmentCrossesUnknownEnd { index, clip_id } => write!(
                formatter,
                "segments[{index}] crosses the end of clip {clip_id:?}, whose source has no videoEndPts"
            ),
            Self::InvalidSegmentRange { index } => write!(
                formatter,
                "segments[{index}] must lie in its clip ranges, in sequence order, in the one form of ADR 052"
            ),
            Self::InvalidSegmentName { index } => write!(
                formatter,
                "segments[{index}].name must have 1 to {SEGMENT_NAME_MAX_CHARS} characters, no white space at either end, and no control character or line separator (ADR 065)"
            ),
            Self::InvalidRelPath { index } => write!(
                formatter,
                "sources[{index}].relPath must be `..` parts and then names, with `/` between them, no drive and no NUL (ADR 072)"
            ),
            Self::InvalidSourcePath { index } => write!(
                formatter,
                "sources[{index}].path must not be empty and must have no NUL (ADR 072)"
            ),
            Self::InvalidFingerprint { index } => write!(
                formatter,
                "sources[{index}].fingerprint must have a canonical decimal start below the size, at most {FINGERPRINT_MAX_LEN} bytes in front of the size, and 16 lowercase hexadecimal digits (ADR 072)"
            ),
        }
    }
}

impl Error for ProjectValidationError {}

impl fmt::Display for ProjectFileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "project file I/O failed: {error}"),
            Self::Json(error) => write!(formatter, "project JSON is invalid: {error}"),
            Self::Validation(error) => write!(formatter, "project values are invalid: {error}"),
            Self::FutureSchemaVersion { found, supported } => write!(
                formatter,
                "project schema version {found} is newer than supported version {supported}"
            ),
            Self::TooLarge { limit } => {
                write!(formatter, "project file has more than {limit} bytes")
            }
        }
    }
}

impl Error for ProjectFileError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Json(error) => Some(error),
            Self::Validation(error) => Some(error),
            Self::FutureSchemaVersion { .. } | Self::TooLarge { .. } => None,
        }
    }
}

impl From<io::Error> for ProjectFileError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for ProjectFileError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

impl From<ProjectValidationError> for ProjectFileError {
    fn from(error: ProjectValidationError) -> Self {
        Self::Validation(error)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SchemaEnvelope {
    schema_version: u64,
}

/// Load and validate a project document from disk. A file of more than
/// [`PROJECT_FILE_MAX_BYTES`] bytes is refused, and no more than one byte past that limit is read.
pub fn load(path: impl AsRef<Path>) -> Result<ProjectFile, ProjectFileError> {
    load_with_revision(path).map(|(project, _)| project)
}

/// [`load`] that also answers the revision of the file that it read (see [`file_revision`]).
pub fn load_with_revision(
    path: impl AsRef<Path>,
) -> Result<(ProjectFile, String), ProjectFileError> {
    load_within(path.as_ref(), PROJECT_FILE_MAX_BYTES)
}

/// The revision of the bytes `bytes` of a project file (ADR 089): their SHA-256 digest, as 64
/// lowercase hexadecimal digits. The page keeps it and compares two revisions for equality only:
/// two revisions are equal exactly when the bytes are equal. This is the one place that makes
/// the text.
#[must_use]
pub fn file_revision(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write as _;
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        })
}

/// True when `text` has the form of a [`file_revision`]: exactly 64 lowercase hexadecimal
/// digits.
#[must_use]
pub fn is_file_revision(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// The revision of the project file that `file` reads now: the [`file_revision`] of its bytes,
/// read with the size limit of [`load`]. The caller opens the file, so it can check what it
/// opened before the read (ADR 089). The file is not validated: only its bytes count. A file
/// that cannot be read, or that is larger than the limit, is an error.
pub fn read_file_revision(file: fs::File) -> Result<String, ProjectFileError> {
    read_limited_from(file, PROJECT_FILE_MAX_BYTES).map(|bytes| file_revision(&bytes))
}

/// The bytes of the file at `path`. A file of more than `limit` bytes is refused, and no more
/// than one byte past that limit is read.
fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>, ProjectFileError> {
    read_limited_from(fs::File::open(path)?, limit)
}

/// The bytes that `reader` reads. More than `limit` bytes are refused, and no more than one
/// byte past that limit is read.
fn read_limited_from(reader: impl Read, limit: u64) -> Result<Vec<u8>, ProjectFileError> {
    let mut bytes = Vec::new();
    reader
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(ProjectFileError::TooLarge { limit });
    }
    Ok(bytes)
}

/// [`load_with_revision`] with the limit `limit`, so a test can use a small one.
///
/// The revision is the digest of exactly the bytes that the load read and validated, so a
/// writer that changes the file during the read cannot give the document one revision and the
/// bytes another.
fn load_within(path: &Path, limit: u64) -> Result<(ProjectFile, String), ProjectFileError> {
    let bytes = read_limited(path, limit)?;
    check_schema_envelope(serde_json::from_slice(&bytes)?)?;
    let project: ProjectFile = serde_json::from_slice(&bytes)?;
    validate_project(&project)?;
    Ok((project, file_revision(&bytes)))
}

/// Refuses a schema version that is newer than this build reads, before the document is read
/// with the fields of this build.
fn check_schema_envelope(envelope: SchemaEnvelope) -> Result<(), ProjectFileError> {
    if envelope.schema_version > u64::from(CURRENT_SCHEMA_VERSION) {
        return Err(ProjectFileError::FutureSchemaVersion {
            found: envelope.schema_version,
            supported: CURRENT_SCHEMA_VERSION,
        });
    }
    Ok(())
}

/// Reads a document from a JSON value with the steps of [`load`] before the validation: the
/// schema version first, and then the fields. The caller validates the result with
/// [`validate_project`]. The recovery file holds its document as such a value (ADR 073).
pub(crate) fn document_from_value(
    value: serde_json::Value,
) -> Result<ProjectFile, ProjectFileError> {
    check_schema_envelope(SchemaEnvelope::deserialize(&value)?)?;
    Ok(ProjectFile::deserialize(value)?)
}

/// The bytes that a save writes for the document `written`: readable JSON with one final
/// newline. A result of more than `limit` bytes is refused. This is the measure of a save, which
/// the recovery file also applies to its document (ADR 073).
pub(crate) fn serialize_for_save(
    written: &ProjectFile,
    limit: u64,
) -> Result<Vec<u8>, ProjectFileError> {
    let json = crate::fsutil::to_pretty_json_line(written)?;
    if json.len() as u64 > limit {
        return Err(ProjectFileError::TooLarge { limit });
    }
    Ok(json)
}

/// Save a project as readable UTF-8 JSON and atomically replace the destination.
///
/// The `relPath` of each source is written here, from the canonical directory of `path` to the
/// `path` of the source (ADR 072). The values of the caller are ignored. The result is the
/// written document. A serialized document of more than [`PROJECT_FILE_MAX_BYTES`] bytes is
/// refused before the write.
pub fn save(
    path: impl AsRef<Path>,
    project: &ProjectFile,
) -> Result<ProjectFile, ProjectFileError> {
    save_within(path.as_ref(), project, PROJECT_FILE_MAX_BYTES)
}

/// [`save`] that also answers the revision of the file that it wrote: the [`file_revision`] of
/// exactly the bytes of the write, not of a second read of `path`, which another writer can
/// change after the rename.
pub fn save_with_revision(
    path: impl AsRef<Path>,
    project: &ProjectFile,
) -> Result<(ProjectFile, String), ProjectFileError> {
    save_revision_within(
        path.as_ref(),
        project,
        PROJECT_FILE_MAX_BYTES,
        crate::fsutil::write_bytes_atomically,
    )
}

/// [`save_with_revision`] for a `path` that must not exist. An entry with that name, a symbolic link
/// included, is never replaced or followed: the save is then an I/O error of the kind
/// `AlreadyExists` ([`crate::fsutil::write_new_bytes_atomically`]).
pub fn save_new_with_revision(
    path: impl AsRef<Path>,
    project: &ProjectFile,
) -> Result<(ProjectFile, String), ProjectFileError> {
    save_revision_within(
        path.as_ref(),
        project,
        PROJECT_FILE_MAX_BYTES,
        crate::fsutil::write_new_bytes_atomically,
    )
}

/// [`save`] with the limit `limit`, so a test can use a small one.
pub(crate) fn save_within(
    path: &Path,
    project: &ProjectFile,
    limit: u64,
) -> Result<ProjectFile, ProjectFileError> {
    save_revision_within(path, project, limit, crate::fsutil::write_bytes_atomically)
        .map(|(written, _)| written)
}

/// [`save_with_revision`] with the limit `limit`, and with `write`, which puts the bytes at the
/// path in one atomic step.
fn save_revision_within(
    path: &Path,
    project: &ProjectFile,
    limit: u64,
    write: impl FnOnce(&Path, &[u8]) -> io::Result<()>,
) -> Result<(ProjectFile, String), ProjectFileError> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let directory = fs::canonicalize(parent)?;
    let mut written = project.clone();
    for source in &mut written.sources {
        source.rel_path = relative_path(&directory, Path::new(&source.path));
    }
    validate_project(&written)?;
    let json = serialize_for_save(&written, limit)?;
    write(path, &json)?;
    Ok((written, file_revision(&json)))
}

/// Checks the rules of a project document (ADR 010, ADR 052, ADR 072). [`load`] and [`save`]
/// apply them, and so does the recovery file (ADR 073).
pub(crate) fn validate_project(project: &ProjectFile) -> Result<(), ProjectValidationError> {
    if project.schema_version != CURRENT_SCHEMA_VERSION {
        return Err(ProjectValidationError::SchemaVersion {
            found: project.schema_version,
            expected: CURRENT_SCHEMA_VERSION,
        });
    }

    let mut source_ids = HashSet::new();
    for (index, source) in project.sources.iter().enumerate() {
        if source.id.is_empty() {
            return Err(ProjectValidationError::EmptySourceId { index });
        }
        if !source_ids.insert(source.id.as_str()) {
            return Err(ProjectValidationError::DuplicateSourceId { index });
        }
        validate_unsigned_integer(&format!("sources[{index}].size"), source.size)?;
        validate_signed_integer(&format!("sources[{index}].mtime"), source.mtime)?;
        if !is_valid_source_path(&source.path) {
            return Err(ProjectValidationError::InvalidSourcePath { index });
        }
        if source
            .rel_path
            .as_deref()
            .is_some_and(|rel_path| !is_valid_rel_path(rel_path))
        {
            return Err(ProjectValidationError::InvalidRelPath { index });
        }
        if source
            .fingerprint
            .as_ref()
            .is_some_and(|fingerprint| parse_fingerprint(fingerprint, source.size).is_none())
        {
            return Err(ProjectValidationError::InvalidFingerprint { index });
        }
        validate_positive_rational(
            &format!("sources[{index}].videoTimeBase"),
            source.video_time_base,
        )?;
        for (name, rate) in [
            ("avgFrameRate", source.avg_frame_rate),
            ("rFrameRate", source.r_frame_rate),
        ] {
            if let Some(rate) = rate {
                let field = format!("sources[{index}].{name}");
                validate_rational_numbers(&field, rate)?;
                if rate.num() <= 0 {
                    return Err(ProjectValidationError::InvalidFrameRate {
                        field: format!("sources[{index}].{name}"),
                    });
                }
            }
        }
        if source
            .approximate_duration_seconds
            .is_some_and(|value| !value.is_finite() || value < 0.0)
        {
            return Err(ProjectValidationError::InvalidApproximateDuration { index });
        }
    }

    let sources_by_id: HashMap<&str, &Source> = project
        .sources
        .iter()
        .map(|source| (source.id.as_str(), source))
        .collect();
    let mut clip_indexes = HashMap::new();
    let mut clip_sources = Vec::with_capacity(project.clips.len());
    for (index, clip) in project.clips.iter().enumerate() {
        if clip.id.is_empty() {
            return Err(ProjectValidationError::EmptyClipId { index });
        }
        if clip_indexes.insert(clip.id.as_str(), index).is_some() {
            return Err(ProjectValidationError::DuplicateClipId { index });
        }
        let source = sources_by_id
            .get(clip.source_id.as_str())
            .copied()
            .ok_or_else(|| ProjectValidationError::UnknownClipSource {
                index,
                source_id: clip.source_id.clone(),
            })?;
        clip_sources.push(source);
    }

    let mut segment_ids = HashSet::new();
    for (index, segment) in project.segments.iter().enumerate() {
        if segment.id.is_empty() {
            return Err(ProjectValidationError::EmptySegmentId { index });
        }
        if !segment_ids.insert(segment.id.as_str()) {
            return Err(ProjectValidationError::DuplicateSegmentId { index });
        }
        if segment
            .name
            .as_deref()
            .is_some_and(|name| !is_valid_segment_name(name))
        {
            return Err(ProjectValidationError::InvalidSegmentName { index });
        }
        validate_segment(index, segment, &clip_indexes, &clip_sources, &project.clips)?;
    }
    Ok(())
}

/// The end of the range of a clip of `source`: its `videoEndPts`, or `None` when it is unknown.
/// An end that is not after the start is metadata that cannot be right, and it reads as unknown,
/// as `clipRange` reads it in `src/features/timeline/sequence.ts`.
fn clip_end(source: &Source) -> Option<Pts> {
    match (source.video_start_pts, source.video_end_pts) {
        (Some(start), Some(end)) if end > start => Some(end),
        _ => None,
    }
}

/// Check one segment against the rules of ADR 052. The In lies in the range of its clip and
/// before its end, the Out after the start and at or before the end, an end that is not known
/// bounds nothing, the In clip does not come after the Out clip, and on one clip `in < out`.
/// Every clip from the In clip to the Out clip needs a `videoStartPts`, and every clip before the
/// Out clip needs a `videoEndPts`, because QuipClip cannot name the last frame of a clip without it.
/// Raw PTS values are compared only on one clip (ADR 002).
fn validate_segment(
    index: usize,
    segment: &Segment,
    clip_indexes: &HashMap<&str, usize>,
    clip_sources: &[&Source],
    clips: &[Clip],
) -> Result<(), ProjectValidationError> {
    let clip_index = |field: &'static str, clip_id: &str| {
        clip_indexes.get(clip_id).copied().ok_or_else(|| {
            ProjectValidationError::UnknownSegmentClip {
                index,
                field,
                clip_id: clip_id.to_owned(),
            }
        })
    };
    let in_index = clip_index("inClipId", &segment.in_clip_id)?;
    let out_index = clip_index("outClipId", &segment.out_clip_id)?;
    if in_index > out_index {
        return Err(ProjectValidationError::InvalidSegmentRange { index });
    }
    for clip in in_index..=out_index {
        let source = clip_sources[clip];
        if source.video_start_pts.is_none() {
            return Err(ProjectValidationError::MissingSegmentStartPts {
                index,
                source_id: source.id.clone(),
            });
        }
        if clip < out_index && clip_end(source).is_none() {
            return Err(ProjectValidationError::SegmentCrossesUnknownEnd {
                index,
                clip_id: clips[clip].id.clone(),
            });
        }
    }
    let in_source = clip_sources[in_index];
    let out_source = clip_sources[out_index];
    let in_inside = in_source
        .video_start_pts
        .is_some_and(|start| segment.in_pts >= start)
        && clip_end(in_source).is_none_or(|end| segment.in_pts < end);
    let out_inside = out_source
        .video_start_pts
        .is_some_and(|start| segment.out_pts > start)
        && clip_end(out_source).is_none_or(|end| segment.out_pts <= end);
    let ordered = in_index < out_index || segment.in_pts < segment.out_pts;
    if !(in_inside && out_inside && ordered) {
        return Err(ProjectValidationError::InvalidSegmentRange { index });
    }
    Ok(())
}

fn validate_positive_rational(field: &str, value: Rational) -> Result<(), ProjectValidationError> {
    validate_rational_numbers(field, value)?;
    if value.num() <= 0 {
        return Err(ProjectValidationError::NonPositiveTimebase {
            field: field.to_owned(),
        });
    }
    Ok(())
}

fn validate_rational_numbers(field: &str, value: Rational) -> Result<(), ProjectValidationError> {
    validate_signed_integer(&format!("{field}.n"), value.num())?;
    validate_signed_integer(&format!("{field}.d"), value.den())?;
    Ok(())
}

fn validate_signed_integer(field: &str, value: i64) -> Result<(), ProjectValidationError> {
    if !(-JAVASCRIPT_MAX_SAFE_INTEGER..=JAVASCRIPT_MAX_SAFE_INTEGER).contains(&value) {
        return Err(ProjectValidationError::UnsafeInteger {
            field: field.to_owned(),
            value: i128::from(value),
        });
    }
    Ok(())
}

fn validate_unsigned_integer(field: &str, value: u64) -> Result<(), ProjectValidationError> {
    if value > JAVASCRIPT_MAX_SAFE_INTEGER as u64 {
        return Err(ProjectValidationError::UnsafeInteger {
            field: field.to_owned(),
            value: i128::from(value),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests;
