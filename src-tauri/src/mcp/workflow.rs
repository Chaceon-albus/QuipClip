//! The tools for files and jobs: their permissions, their arguments and their results.
//!
//! The page of the main window does the work. It answers at once with a job, which goes on after the
//! call. A client reads the state of its job with `get_job`, and the page shows each access only its
//! own jobs.
//!
//! A client names a file with a path in a folder that the user chose. `paths` makes the absolute path
//! of it, which goes to the page alone. The answer of the page comes to the client only in the exact
//! form of [`Job`] or [`Presets`], so it cannot bring a path or a text of the system.
//!
//! As in `action`, no error of a parser leaves this file, and the types that hold a text of a client or
//! of the page have no `Debug`.

use super::access::Access;
use super::action::ActionError;
use super::paths;
use super::project::{McpPermissions, ProjectGrant};
use crate::ffmpeg::export::{ExportAudioMode, ExportStreams};
use crate::settings::{
    Container, MAX_AUDIO_BITRATE_KBPS, MAX_AUDIO_GAIN_TENTHS_DB, MAX_PRESETS,
    MAX_PRESET_NAME_CHARS, MAX_RESOLUTION_DIMENSION, MIN_AUDIO_BITRATE_KBPS,
    MIN_AUDIO_GAIN_TENTHS_DB,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Number, Value};
use std::path::{is_separator, Path, PathBuf};
use std::sync::Arc;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

/// The places for work on the disk at the same time. A folder on a slow network can keep a thread for
/// a long time, also when its client is gone, and the other commands of the app need threads too.
static DISK: Semaphore = Semaphore::const_new(4);

/// The largest integer that a number of the page holds exactly.
const MAX_SAFE_INTEGER: i64 = (1 << 53) - 1;

/// The most files of one answer of `list_files`, which is also the default.
const MAX_FILES: i64 = 50;

/// The most characters of a [`Word`]. [`WORD_PATTERN`] has the same number.
const MAX_WORD_CHARS: usize = 64;

const WORD_PATTERN: &str = "^[A-Za-z0-9_-]{1,64}$";

/// The most UTF-16 units of the name of a file.
const MAX_LEAF_UNITS: usize = 255;

/// The text of a refused value. Nobody sees it, because each parse drops its error.
const REFUSED: &str = "not valid";

/// Why a tool of this file gave no result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum WorkflowError {
    InvalidRequest,
    /// The request names a project or a revision that is not the current one.
    StaleProject,
    Busy,
    ActionUnavailable,
    /// No answer came in time. When the main window had the request already, the job can still run.
    Timeout,
    /// The access has no such job. It can be the job of another access.
    JobNotFound,
    NotCancellable,
    // The main window cannot send the codes from here on.
    #[serde(skip_deserializing)]
    FileAccessDisabled,
    #[serde(skip_deserializing)]
    ProjectSaveDisabled,
    #[serde(skip_deserializing)]
    TranscriptionDisabled,
    #[serde(skip_deserializing)]
    DirectExportDisabled,
    /// The user allowed nothing that starts a job.
    #[serde(skip_deserializing)]
    JobsDisabled,
    /// The input folder has no such file or subfolder, or the tool does not take it.
    #[serde(skip_deserializing)]
    InputUnavailable,
    /// The output folder cannot get a new file with this name.
    #[serde(skip_deserializing)]
    OutputUnavailable,
    /// The request could not go to the main window.
    #[serde(skip_deserializing)]
    Unavailable,
    /// The main window answered, but not with a result of this tool.
    #[serde(skip_deserializing)]
    InvalidResponse,
}

impl From<ActionError> for WorkflowError {
    fn from(error: ActionError) -> Self {
        match error {
            ActionError::InvalidRequest => Self::InvalidRequest,
            ActionError::StaleProject => Self::StaleProject,
            ActionError::Busy => Self::Busy,
            ActionError::ActionUnavailable => Self::ActionUnavailable,
            ActionError::Timeout => Self::Timeout,
            ActionError::ReaderDisposed | ActionError::Unavailable => Self::Unavailable,
            _ => Self::InvalidResponse,
        }
    }
}

impl WorkflowError {
    /// The text for a client, which can show it to its model.
    pub(super) fn message(self) -> &'static str {
        match self {
            Self::InvalidRequest => ActionError::InvalidRequest.message(),
            Self::StaleProject => ActionError::StaleProject.message(),
            Self::Busy => ActionError::Busy.message(),
            Self::ActionUnavailable => ActionError::ActionUnavailable.message(),
            Self::Timeout => ActionError::Timeout.message(),
            Self::Unavailable => ActionError::Unavailable.message(),
            Self::InvalidResponse => ActionError::InvalidResponse.message(),
            Self::JobNotFound => {
                "This access has no job with this ID. A new connection cannot see the jobs of an \
                 old one."
            }
            Self::NotCancellable => {
                "This job cannot be cancelled, or it has ended already. Call get_job to see its \
                 state."
            }
            Self::FileAccessDisabled => {
                "The user did not allow access to files. If you need it, ask the user to turn the \
                 access off and on again in the AI window of QuipClip with a folder to read from."
            }
            Self::ProjectSaveDisabled => {
                "The user did not allow you to save projects. If you need it, ask the user to turn \
                 the access off and on again in the AI window of QuipClip with this allowed."
            }
            Self::TranscriptionDisabled => {
                "The user did not allow you to start speech recognition. If you need it, ask the \
                 user to turn the access off and on again in the AI window of QuipClip with this \
                 allowed."
            }
            Self::DirectExportDisabled => {
                "The user did not allow you to export. If you need it, ask the user to turn the \
                 access off and on again in the AI window of QuipClip with this allowed."
            }
            Self::JobsDisabled => {
                "The user allowed no tool that starts a job, so there is none. The capabilities of \
                 get_status tell what the user allowed."
            }
            Self::InputUnavailable => {
                "The folder that the user chose has no such file or subfolder, or this tool does \
                 not take the file. Call list_files and give a path from its answer. import_media \
                 needs the kind media, and open_project the kind project."
            }
            Self::OutputUnavailable => {
                "QuipClip cannot make a file with this name. Give the name of a new file with no \
                 folder in it. An existing file is never replaced. A project needs the extension \
                 .qcproj, and an export needs one that fits its container."
            }
        }
    }
}

/// A tool for files or jobs. Its name on the wire is the one that a client calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum WorkflowTool {
    ListFiles,
    ImportMedia,
    OpenProject,
    SaveProject,
    StartTranscription,
    ListExportPresets,
    StartExport,
    GetJob,
    CancelJob,
}

impl WorkflowTool {
    /// Refuses the tool when the user did not allow it at the start.
    fn check(self, permissions: McpPermissions) -> Result<(), WorkflowError> {
        let McpPermissions {
            files,
            save,
            recognize,
            render,
            ..
        } = permissions;
        let (is_allowed, error) = match self {
            Self::ListFiles | Self::ImportMedia | Self::OpenProject => {
                (files, WorkflowError::FileAccessDisabled)
            }
            Self::SaveProject => (save, WorkflowError::ProjectSaveDisabled),
            Self::StartTranscription => (recognize, WorkflowError::TranscriptionDisabled),
            // The permission for the export panel opens neither of them.
            Self::ListExportPresets | Self::StartExport => {
                (render, WorkflowError::DirectExportDisabled)
            }
            Self::GetJob | Self::CancelJob => (
                files || save || recognize || render,
                WorkflowError::JobsDisabled,
            ),
        };
        if is_allowed {
            Ok(())
        } else {
            Err(error)
        }
    }

    /// The end of a job can make a new revision, so the tools for one job take none.
    fn needs_revision(self) -> bool {
        !matches!(self, Self::GetJob | Self::CancelJob)
    }

    fn starts_job(self) -> bool {
        matches!(
            self,
            Self::ImportMedia
                | Self::OpenProject
                | Self::SaveProject
                | Self::StartTranscription
                | Self::StartExport
        )
    }

    /// The arguments of the tool for a client, with no reference (`ActionTool::input_schema`).
    /// [`Call::parse`] is the real check.
    pub(super) fn input_schema(self) -> Map<String, Value> {
        let (mut properties, own): (Value, &[&str]) = match self {
            Self::ListFiles => (
                json!({
                    "directory": Directory::schema(
                        "A subfolder, as the path of an entry with the kind folder. Leave it out \
                         for the folder that the user chose.",
                    ),
                    "offset": Offset::schema("The first entry, from 0. Default: 0."),
                    "limit": FileLimit::schema("The most entries. Default: 50."),
                }),
                &[],
            ),
            Self::ImportMedia => (
                json!({
                    "path": FilePath::schema("The path of an entry of list_files with the kind media."),
                }),
                &["path"],
            ),
            Self::OpenProject => (
                json!({
                    "path": FilePath::schema(
                        "The path of an entry of list_files with the kind project.",
                    ),
                }),
                &["path"],
            ),
            Self::SaveProject => (
                json!({
                    "path": FilePath::schema(
                        "The name of a new file with the extension .qcproj and with no folder.",
                    ),
                }),
                &["path"],
            ),
            Self::StartTranscription => (
                json!({ "clipId": Id::schema("The ID of a clip from get_project.") }),
                &["clipId"],
            ),
            Self::ListExportPresets => (json!({}), &[]),
            Self::StartExport => (
                json!({
                    "path": FilePath::schema(
                        "The name of a new file with no folder. Its extension must fit the \
                         container of the preset.",
                    ),
                    "scope": {
                        "type": "string",
                        "enum": ["all", "selected"],
                        "description": "all is each segment of the export. selected is only the \
                                        ones that are selected in QuipClip. Default: all.",
                    },
                    "presetId": Id::schema(
                        "The ID of a preset from list_export_presets. Leave it out for the active \
                         one.",
                    ),
                    "streams": {
                        "type": "string",
                        "enum": ["videoAndAudio", "audioOnly", "videoOnly"],
                        "description": "What the file has. Leave it out for the defaultStreams of \
                                        the preset.",
                    },
                    "audioMode": {
                        "type": "string",
                        "enum": ["encode", "copy"],
                        "description": "encode uses the audio settings of the preset. copy keeps \
                                        the audio of the source where that is possible.",
                    },
                    "audioGainTenthsDb": Gain::schema(
                        "The change of the volume in tenths of a decibel. -30 is -3 dB.",
                    ),
                    "width": Side::schema("The width in pixels. It needs height."),
                    "height": Side::schema("The height in pixels. It needs width."),
                    "fps": FrameRate::schema("The frames in a second."),
                    "audioBitrate": AudioBitrate::schema(
                        "The bitrate of the audio in kilobits in a second.",
                    ),
                }),
                &["path"],
            ),
            Self::GetJob | Self::CancelJob => (
                json!({
                    "jobId": {
                        "type": "string",
                        "pattern": WORD_PATTERN,
                        "description": "The jobId from the tool that started the job.",
                    },
                }),
                &["jobId"],
            ),
        };
        properties["projectId"] = Id::schema("The projectId from get_project.");
        let mut required = vec!["projectId"];
        if self.needs_revision() {
            properties["revision"] = Revision::schema(
                "The revision from get_project, or from the answer of the last edit.",
            );
            required.push("revision");
        }
        required.extend(own);
        Map::from_iter([
            ("type".to_owned(), json!("object")),
            ("properties".to_owned(), properties),
            ("required".to_owned(), json!(required)),
            ("additionalProperties".to_owned(), json!(false)),
        ])
    }
}

/// Reads `raw` only when it has the one form that `T` writes, as the function of `action` does. So a
/// value that passes has no field and no null that `T` does not have.
fn read_exact<T: DeserializeOwned + Serialize>(raw: &Value) -> Option<T> {
    let value = T::deserialize(raw).ok()?;
    let is_exact = serde_json::to_value(&value).is_ok_and(|written| written == *raw);
    is_exact.then_some(value)
}

/// A text with `MIN` to `MAX` UTF-16 units, which is how the page counts them.
#[derive(PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
struct Text<const MIN: usize, const MAX: usize>(String);

impl<const MIN: usize, const MAX: usize> TryFrom<String> for Text<MIN, MAX> {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let is_valid = (MIN..=MAX).contains(&text.encode_utf16().count());
        is_valid.then_some(Self(text)).ok_or(REFUSED)
    }
}

impl<const MIN: usize, const MAX: usize> Text<MIN, MAX> {
    fn schema(description: &str) -> Value {
        json!({
            "type": "string",
            "minLength": MIN,
            "maxLength": MAX,
            "description": description,
        })
    }
}

/// An integer from `MIN` to `MAX`.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "i64")]
struct Integer<const MIN: i64, const MAX: i64>(i64);

impl<const MIN: i64, const MAX: i64> TryFrom<i64> for Integer<MIN, MAX> {
    type Error = &'static str;

    fn try_from(number: i64) -> Result<Self, Self::Error> {
        let is_valid = (MIN..=MAX).contains(&number);
        is_valid.then_some(Self(number)).ok_or(REFUSED)
    }
}

impl<const MIN: i64, const MAX: i64> Integer<MIN, MAX> {
    fn schema(description: &str) -> Value {
        json!({
            "type": "integer",
            "minimum": MIN,
            "maximum": MAX,
            "description": description,
        })
    }
}

type Id = Text<1, 200>;
type FilePath = Text<1, 4096>;
type Directory = Text<0, 4096>;
type Revision = Integer<1, MAX_SAFE_INTEGER>;
type Offset = Integer<0, MAX_SAFE_INTEGER>;
type FileLimit = Integer<1, MAX_FILES>;
type Side = Integer<2, { MAX_RESOLUTION_DIMENSION as i64 }>;
type FrameRate = Integer<1, 240>;
type Gain = Integer<{ MIN_AUDIO_GAIN_TENTHS_DB as i64 }, { MAX_AUDIO_GAIN_TENTHS_DB as i64 }>;
type AudioBitrate = Integer<{ MIN_AUDIO_BITRATE_KBPS as i64 }, { MAX_AUDIO_BITRATE_KBPS as i64 }>;

/// The ID of a job, or the code of its failure. A path or a sentence is no word.
#[derive(PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
struct Word(String);

impl TryFrom<String> for Word {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let is_valid = (1..=MAX_WORD_CHARS).contains(&text.len())
            && text
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
        is_valid.then_some(Self(text)).ok_or(REFUSED)
    }
}

/// The name of a file with no folder.
#[derive(Serialize, Deserialize)]
#[serde(try_from = "String")]
struct Leaf(String);

impl TryFrom<String> for Leaf {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let is_valid = (1..=MAX_LEAF_UNITS).contains(&text.encode_utf16().count())
            && !text
                .chars()
                .any(|character| is_separator(character) || character.is_control());
        is_valid.then_some(Self(text)).ok_or(REFUSED)
    }
}

/// A part of the whole, from 0 to 1. It keeps the number of the page, which writes 1 as an integer.
#[derive(Serialize, Deserialize)]
#[serde(try_from = "Number")]
struct Fraction(Number);

impl TryFrom<Number> for Fraction {
    type Error = &'static str;

    fn try_from(number: Number) -> Result<Self, Self::Error> {
        let is_valid = number
            .as_f64()
            .is_some_and(|fraction| (0.0..=1.0).contains(&fraction));
        is_valid.then_some(Self(number)).ok_or(REFUSED)
    }
}

/// An object with no field.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileList {
    #[serde(skip_serializing_if = "Option::is_none")]
    directory: Option<Directory>,
    #[serde(skip_serializing_if = "Option::is_none")]
    offset: Option<Offset>,
    #[serde(skip_serializing_if = "Option::is_none")]
    limit: Option<FileLimit>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileArgument {
    path: FilePath,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ClipArgument {
    clip_id: Id,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct JobArgument {
    job_id: Word,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Scope {
    All,
    Selected,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Export {
    path: FilePath,
    #[serde(skip_serializing_if = "Option::is_none")]
    scope: Option<Scope>,
    #[serde(skip_serializing_if = "Option::is_none")]
    preset_id: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    streams: Option<ExportStreams>,
    #[serde(skip_serializing_if = "Option::is_none")]
    audio_mode: Option<ExportAudioMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    audio_gain_tenths_db: Option<Gain>,
    #[serde(skip_serializing_if = "Option::is_none")]
    width: Option<Side>,
    #[serde(skip_serializing_if = "Option::is_none")]
    height: Option<Side>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fps: Option<FrameRate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    audio_bitrate: Option<AudioBitrate>,
}

/// The arguments of a tool beside the project and the revision.
enum Arguments {
    None,
    List(FileList),
    File(FileArgument),
    Clip(ClipArgument),
    Export(Export),
    Job(JobArgument),
}

/// The folders that the user chose for the clients.
struct Folders {
    input: Option<PathBuf>,
    output: Option<PathBuf>,
}

// These methods read the file system, so they can block.
impl Folders {
    fn list(&self, list: &FileList) -> Result<Value, WorkflowError> {
        let directory = list.directory.as_ref().map_or("", |path| path.0.as_str());
        let offset = list.offset.map_or(0, |offset| offset.0);
        let limit = list.limit.map_or(MAX_FILES, |limit| limit.0);
        self.input
            .as_deref()
            .zip(usize::try_from(offset).ok())
            .zip(usize::try_from(limit).ok())
            .and_then(|((root, offset), limit)| paths::list(root, directory, offset, limit))
            .ok_or(WorkflowError::InputUnavailable)
    }

    fn input(&self, path: &FilePath, is_project: bool) -> Result<String, WorkflowError> {
        self.input
            .as_deref()
            .and_then(|root| paths::input(root, &path.0, is_project))
            .ok_or(WorkflowError::InputUnavailable)
    }

    fn output(&self, path: &FilePath, is_project: bool) -> Result<String, WorkflowError> {
        self.output
            .as_deref()
            .and_then(|root| paths::output(root, &path.0, is_project))
            .ok_or(WorkflowError::OutputUnavailable)
    }
}

/// One valid call of a [`WorkflowTool`].
struct Call {
    tool: WorkflowTool,
    project_id: Id,
    revision: Option<Revision>,
    arguments: Arguments,
}

impl Call {
    /// Reads the arguments of a client. It gives none for a missing field, for a field that the tool
    /// does not have, and for a value of another form or outside its limits.
    fn parse(tool: WorkflowTool, mut arguments: Map<String, Value>) -> Option<Self> {
        let project_id = read_exact(&arguments.remove("projectId")?)?;
        let revision = if tool.needs_revision() {
            Some(read_exact(&arguments.remove("revision")?)?)
        } else {
            None
        };
        let own = Value::Object(arguments);
        let arguments = match tool {
            WorkflowTool::ListFiles => Arguments::List(read_exact(&own)?),
            WorkflowTool::ImportMedia | WorkflowTool::OpenProject | WorkflowTool::SaveProject => {
                Arguments::File(read_exact(&own)?)
            }
            WorkflowTool::StartTranscription => Arguments::Clip(read_exact(&own)?),
            WorkflowTool::ListExportPresets => {
                read_exact::<Empty>(&own)?;
                Arguments::None
            }
            WorkflowTool::StartExport => {
                let export: Export = read_exact(&own)?;
                if export.width.is_some() != export.height.is_some() {
                    return None;
                }
                Arguments::Export(export)
            }
            WorkflowTool::GetJob | WorkflowTool::CancelJob => Arguments::Job(read_exact(&own)?),
        };
        Some(Self {
            tool,
            project_id,
            revision,
            arguments,
        })
    }

    /// Whether [`Self::page_arguments`] looks for a file, so that it can block and its error tells what
    /// is on the disk.
    fn names_file(&self) -> bool {
        matches!(self.arguments, Arguments::File(_) | Arguments::Export(_))
    }

    /// The arguments for the page, with the absolute paths. It reads the file system only for a call
    /// that [names a file](Self::names_file).
    fn page_arguments(&self, folders: &Folders) -> Result<Value, WorkflowError> {
        Ok(match &self.arguments {
            // The page only checks the project of a list.
            Arguments::None | Arguments::List(_) => json!({}),
            Arguments::File(FileArgument { path }) => match self.tool {
                WorkflowTool::SaveProject => {
                    json!({ "path": folders.output(path, true)?, "name": path })
                }
                WorkflowTool::OpenProject => {
                    let file = folders.input(path, true)?;
                    let root = folders.input.as_deref().and_then(Path::to_str);
                    let root = root.ok_or(WorkflowError::InputUnavailable)?;
                    json!({ "path": file, "inputRoot": root })
                }
                _ => json!({ "path": folders.input(path, false)? }),
            },
            Arguments::Clip(clip) => json!(clip),
            Arguments::Export(export) => {
                let output = folders.output(&export.path, false)?;
                let mut arguments = json!(export);
                if let Some(fields) = arguments.as_object_mut() {
                    fields.remove("path");
                }
                arguments["outputPath"] = json!(output);
                arguments["name"] = json!(export.path);
                arguments
            }
            Arguments::Job(job) => json!(job),
        })
    }

    /// The request for the page to do `operation` in the project and the revision of this call. The
    /// grant adds the access and the end of the wait.
    fn request(&self, operation: WorkflowTool, arguments: Value) -> Value {
        let mut request = json!({
            "tool": "workflow",
            "operation": operation,
            "projectId": self.project_id,
            "args": arguments,
        });
        if let Some(revision) = self.revision {
            request["revision"] = json!(revision);
        }
        request
    }

    /// The value of the page, when it has exactly the form of a result of this tool. Everything else is
    /// an error with no text of the page.
    fn value_of(&self, answer: &Value) -> Result<Value, WorkflowError> {
        let value = accepted(answer)?;
        let is_valid = match &self.arguments {
            Arguments::List(_) => read_exact::<Empty>(&value).is_some(),
            Arguments::None => read_exact::<Presets>(&value)
                .is_some_and(|answer| answer.presets.len() <= MAX_PRESETS),
            Arguments::Job(JobArgument { job_id }) => read_exact::<Job>(&value)
                .is_some_and(|job| job.job_id == *job_id && job.operation.starts_job()),
            Arguments::File(_) | Arguments::Clip(_) | Arguments::Export(_) => {
                read_exact::<Job>(&value).is_some_and(|job| job.operation == self.tool)
            }
        };
        is_valid
            .then_some(value)
            .ok_or(WorkflowError::InvalidResponse)
    }
}

/// The result of the page for a request that it took.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<WorkflowError>,
}

/// The value of an `answer` that is no refusal. The form of the value still needs a check.
fn accepted(answer: &Value) -> Result<Value, WorkflowError> {
    match read_exact(answer) {
        Some(Answer {
            ok: true,
            value: Some(value),
            error: None,
        }) => Ok(value),
        Some(Answer {
            ok: false,
            value: None,
            error: Some(error),
        }) => Err(error),
        _ => Err(WorkflowError::InvalidResponse),
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum JobState {
    Running,
    Succeeded,
    Failed,
    Cancelling,
    Cancelled,
}

/// What a client learns about a job.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Job {
    job_id: Word,
    /// The tool that started the job.
    operation: WorkflowTool,
    state: JobState,
    #[serde(skip_serializing_if = "Option::is_none")]
    progress: Option<Fraction>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<Word>,
    /// The name of the output, and never its path.
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<Leaf>,
    cancellable: bool,
}

/// What a client learns about the presets of the export.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Presets {
    /// Null when no preset is active. The page always writes it.
    active_preset_id: Option<Id>,
    presets: Vec<PresetSummary>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PresetSummary {
    id: Id,
    /// A character has at most two UTF-16 units.
    name: Text<1, { 2 * MAX_PRESET_NAME_CHARS }>,
    container: Container,
    default_streams: ExportStreams,
    video_encoder: Text<1, 200>,
    audio_encoder: Text<1, 200>,
}

/// Runs `work`, which reads the file system, on a thread that can block. It does not wait for one of
/// the `places`. The work keeps its place until it returns, also when nobody waits for it any more.
async fn on_disk<T: Send + 'static>(
    places: &'static Semaphore,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, WorkflowError> {
    let place = places.try_acquire().map_err(|_| WorkflowError::Busy)?;
    let done = tokio::task::spawn_blocking(move || {
        let _place = place;
        work()
    });
    // The work panicked.
    done.await.map_err(|_| WorkflowError::Unavailable)
}

/// Calls `tool` with the `arguments` of the client that has `access`. `closed` comes when the
/// connection of that client closes.
///
/// Only a call with the permission and with valid arguments for the project of the grant reads the file
/// system or comes to the main window. As for an action, an error after the main window took the request
/// does not tell whether the job started.
///
/// A call that names a file comes to the main window twice. The first request only checks the project
/// and the revision, so a stale call cannot learn from its error whether the file is there. The second
/// one starts the job and checks them again, because they can change between the two.
pub(super) async fn run(
    tool: WorkflowTool,
    arguments: Map<String, Value>,
    project: &ProjectGrant,
    access: &Arc<Access>,
    closed: &CancellationToken,
) -> Result<Value, WorkflowError> {
    run_with(&DISK, tool, arguments, project, access, closed).await
}

/// [`run`] with the places for its work on the disk.
async fn run_with(
    disk: &'static Semaphore,
    tool: WorkflowTool,
    arguments: Map<String, Value>,
    project: &ProjectGrant,
    access: &Arc<Access>,
    closed: &CancellationToken,
) -> Result<Value, WorkflowError> {
    tool.check(project.permissions())?;
    let call = Call::parse(tool, arguments).ok_or(WorkflowError::InvalidRequest)?;
    if !project.owns_project(&call.project_id.0) {
        return Err(WorkflowError::StaleProject);
    }
    let folders = Folders {
        input: project.input_folder().map(Path::to_path_buf),
        output: project.output_folder().map(Path::to_path_buf),
    };
    let (call, folders, arguments) = if call.names_file() {
        // For a list, the page does nothing but this check. No permission for files is necessary,
        // because this lists none.
        let check = call.request(WorkflowTool::ListFiles, json!({}));
        let answer = project.workflow_request(check, access, closed).await?;
        read_exact::<Empty>(&accepted(&answer)?).ok_or(WorkflowError::InvalidResponse)?;
        on_disk(disk, move || {
            let arguments = call.page_arguments(&folders);
            (call, folders, arguments)
        })
        .await?
    } else {
        let arguments = call.page_arguments(&folders);
        (call, folders, arguments)
    };
    let request = call.request(tool, arguments?);
    let answer = project.workflow_request(request, access, closed).await?;
    let value = call.value_of(&answer)?;
    match call.arguments {
        Arguments::List(list) => on_disk(disk, move || folders.list(&list)).await?,
        _ => Ok(value),
    }
}

#[cfg(test)]
mod tests;
