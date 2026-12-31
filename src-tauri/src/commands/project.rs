//! Tauri commands for loading and saving project files.

use crate::fsutil::new_file_destination;
use crate::mcp::paths;
use crate::project::{self, ProjectFile, ProjectFileError, ProjectValidationError};
use serde::Serialize;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

const JAVASCRIPT_MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

/// The end of the name of a project file. The test ignores the letter case (ADR 072).
const PROJECT_FILE_EXTENSION: &str = ".qcproj";

/// Stable error names translated by the frontend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ProjectCommandErrorCode {
    InvalidPath,
    PathNotFound,
    PathNotFile,
    PathNotUnicode,
    PermissionDenied,
    ReadFailed,
    WriteFailed,
    InvalidJson,
    InvalidProject,
    UnsafeProjectValue,
    FutureSchemaVersion,
    /// The project file, or the document that a save would write, is larger than
    /// `project::PROJECT_FILE_MAX_BYTES` (32 MiB).
    TooLarge,
    CommandExecutionFailed,
}

/// A command error with a localizable code and optional untranslated facts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCommandError {
    pub code: ProjectCommandErrorCode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub found_schema_version: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supported_schema_version: Option<u32>,
}

impl ProjectCommandError {
    fn new(code: ProjectCommandErrorCode) -> Self {
        Self {
            code,
            detail: None,
            field: None,
            value: None,
            found_schema_version: None,
            supported_schema_version: None,
        }
    }

    fn with_schema(code: ProjectCommandErrorCode, found: u64, supported: u32) -> Self {
        Self {
            found_schema_version: Some(found),
            supported_schema_version: Some(supported),
            ..Self::new(code)
        }
    }
}

/// The answer of [`load_project`] (ADR 072).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadedProject {
    /// The canonical path of the project file.
    pub path: String,
    /// The validated document.
    pub project: ProjectFile,
    /// The candidate paths of each source, in the order of `project.sources`: the `relPath`
    /// resolved against the directory of the project file when the entry has one, and then the
    /// `path`. Equal paths appear once.
    pub candidates: Vec<Vec<String>>,
    /// The revision of exactly the bytes that the load read (`project::file_revision`: their
    /// SHA-256 digest, 64 lowercase hexadecimal digits, ADR 089). The page keeps it to compare
    /// it with the revision of an autosave.
    pub revision: String,
}

/// The answer of [`save_project`] (ADR 072).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedProject {
    /// The canonical path of the written project file.
    pub path: String,
    /// The revision of exactly the bytes that the save wrote (`project::file_revision`, ADR 089).
    pub revision: String,
}

/// Load one validated project from an explicit file path.
///
/// `mcp` is true when an MCP client named the file (ADR 122). The project file and each candidate of
/// the answer must then pass the rules for such a client ([`load_client_project`]). Without it, the
/// user chose the file, and the load has no such limit.
#[tauri::command]
pub async fn load_project(
    path: String,
    mcp: Option<bool>,
) -> Result<LoadedProject, ProjectCommandError> {
    tauri::async_runtime::spawn_blocking(move || {
        if mcp.unwrap_or(false) {
            load_client_project(&path)
        } else {
            load_project_with(&path)
        }
    })
    .await
    .map_err(|_| generated_error(ProjectCommandErrorCode::CommandExecutionFailed))?
}

fn load_project_with(path: &str) -> Result<LoadedProject, ProjectCommandError> {
    read_project(&validate_load_path(path)?)
}

/// Load a project file that an MCP client named, and answer only the candidates that are existing
/// media files of this computer.
///
/// The sources can be in other folders and on other disks than the project file. But the text of a
/// document is not trusted: it can name another computer, a device, a link or a file that is no media
/// file. The page gets no such candidate, and a source with no candidate left refuses the whole load
/// with `pathNotFound` and its field. The `path` of each source stays in the answered document as the
/// identity of the source. The page must open the candidates only.
///
/// `crate::mcp::paths` has the rules. It refuses the text of a path before the file system sees it, so
/// a document cannot make Windows sign in to another computer.
fn load_client_project(path: &str) -> Result<LoadedProject, ProjectCommandError> {
    let refused = || ProjectCommandError::new(ProjectCommandErrorCode::InvalidPath);
    let checked = paths::input(path, true).ok_or_else(refused)?;
    let path = validate_load_path(&checked)?;
    // The checked path is canonical. Another result here means that a link took its place.
    if path != Path::new(&checked) {
        return Err(refused());
    }

    let mut loaded = read_project(&path)?;
    for (index, candidates) in loaded.candidates.iter_mut().enumerate() {
        let mut permitted: Vec<String> = Vec::with_capacity(candidates.len());
        for candidate in candidates.iter() {
            // Two spellings of one file have one canonical path.
            if let Some(checked) = paths::checked_media_candidate(candidate) {
                if !permitted.contains(&checked) {
                    permitted.push(checked);
                }
            }
        }
        if permitted.is_empty() {
            return Err(ProjectCommandError {
                field: Some(format!("sources[{index}].path")),
                ..ProjectCommandError::new(ProjectCommandErrorCode::PathNotFound)
            });
        }
        *candidates = permitted;
    }
    Ok(loaded)
}

/// Read the project file at the canonical path `path`.
fn read_project(path: &Path) -> Result<LoadedProject, ProjectCommandError> {
    let (document, revision) = project::load_with_revision(path)
        .map_err(|error| map_project_error(error, IoOperation::Read))?;
    let directory = path
        .parent()
        .ok_or_else(|| ProjectCommandError::new(ProjectCommandErrorCode::InvalidPath))?;
    let candidates = document
        .sources
        .iter()
        .map(|source| project::candidate_paths(directory, source))
        .collect();
    Ok(LoadedProject {
        path: unicode_text(path)?,
        project: document,
        candidates,
        revision,
    })
}

/// Save one validated project to an explicit file path. The backend writes the `relPath` of
/// each source, and ignores the value of the caller (ADR 072).
///
/// With `create_only`, the save creates the file and never replaces an entry with its name, also one
/// that appears during the save. It then fails with `writeFailed`, and nothing at the path changes.
/// The directory of the path must be canonical, so a link in its place gives `invalidPath`. Without
/// `create_only`, the save replaces the file.
#[tauri::command]
pub async fn save_project(
    path: String,
    project: ProjectFile,
    create_only: Option<bool>,
) -> Result<SavedProject, ProjectCommandError> {
    let create_only = create_only.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || save_project_with(&path, &project, create_only))
        .await
        .map_err(|_| generated_error(ProjectCommandErrorCode::CommandExecutionFailed))?
}

fn save_project_with(
    path: &str,
    project: &ProjectFile,
    create_only: bool,
) -> Result<SavedProject, ProjectCommandError> {
    let path = validate_save_path(path, create_only)?;
    let saved = if create_only {
        project::save_new_with_revision(&path, project)
    } else {
        project::save_with_revision(&path, project)
    };
    let (_, revision) = saved.map_err(|error| map_project_error(error, IoOperation::Write))?;
    Ok(SavedProject {
        path: unicode_text(&path)?,
        revision,
    })
}

/// The text of a path that `ensure_unicode_path` accepted.
fn unicode_text(path: &Path) -> Result<String, ProjectCommandError> {
    ensure_unicode_path(path)?;
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| ProjectCommandError::new(ProjectCommandErrorCode::PathNotUnicode))
}

/// True when the path text `path` ends in `.qcproj`, with ASCII case folding (ADR 072). The
/// test reads the text as the caller sent it, before `Path` reads components: `Path` drops a
/// final `.`, so `/work/cut.qcproj/.` would otherwise pass.
fn has_project_extension(path: &str) -> bool {
    path.len() >= PROJECT_FILE_EXTENSION.len()
        && path.is_char_boundary(path.len() - PROJECT_FILE_EXTENSION.len())
        && path[path.len() - PROJECT_FILE_EXTENSION.len()..]
            .eq_ignore_ascii_case(PROJECT_FILE_EXTENSION)
}

fn validate_load_path(path: &str) -> Result<PathBuf, ProjectCommandError> {
    validate_path_text(path)?;
    let canonical =
        fs::canonicalize(path).map_err(|error| map_io_error(error, IoOperation::Read))?;
    ensure_unicode_path(&canonical)?;
    let metadata =
        fs::metadata(&canonical).map_err(|error| map_io_error(error, IoOperation::Read))?;
    if !metadata.is_file() {
        return Err(ProjectCommandError::new(
            ProjectCommandErrorCode::PathNotFile,
        ));
    }
    Ok(canonical)
}

/// The path that a save writes: the canonical directory of `path` and its file name. With
/// `create_only`, an entry with that name is refused before anything follows it, a symbolic link
/// with no target included, and `path` must name the canonical directory itself.
fn validate_save_path(path: &str, create_only: bool) -> Result<PathBuf, ProjectCommandError> {
    validate_path_text(path)?;
    if !has_project_extension(path) {
        return Err(ProjectCommandError::new(
            ProjectCommandErrorCode::InvalidPath,
        ));
    }
    let requested = Path::new(path);
    let file_name = requested
        .file_name()
        .ok_or_else(|| ProjectCommandError::new(ProjectCommandErrorCode::InvalidPath))?;
    if matches!(
        requested.components().next_back(),
        Some(Component::CurDir | Component::ParentDir)
    ) {
        return Err(ProjectCommandError::new(
            ProjectCommandErrorCode::InvalidPath,
        ));
    }

    let destination = if create_only {
        // Check the drive before a lookup of a directory that can now be on a share.
        new_file_destination(requested).map_err(|error| map_io_error(error, IoOperation::Write))?
    } else {
        let parent = requested
            .parent()
            .filter(|value| !value.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let canonical_parent =
            fs::canonicalize(parent).map_err(|error| map_io_error(error, IoOperation::Write))?;
        canonical_parent.join(file_name)
    };
    let canonical_parent = destination
        .parent()
        .ok_or_else(|| ProjectCommandError::new(ProjectCommandErrorCode::InvalidPath))?;
    ensure_unicode_path(&destination)?;
    if !fs::metadata(canonical_parent)
        .map_err(|error| map_io_error(error, IoOperation::Write))?
        .is_dir()
    {
        return Err(ProjectCommandError::new(
            ProjectCommandErrorCode::InvalidPath,
        ));
    }

    if create_only {
        return match fs::symlink_metadata(&destination) {
            // The code of the refusal that the write makes for an entry that appears later.
            Ok(_) => Err(ProjectCommandError::new(
                ProjectCommandErrorCode::WriteFailed,
            )),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(destination),
            Err(error) => Err(map_io_error(error, IoOperation::Write)),
        };
    }
    match fs::metadata(&destination) {
        Ok(metadata) if !metadata.is_file() => Err(ProjectCommandError::new(
            ProjectCommandErrorCode::PathNotFile,
        )),
        Ok(_) => Ok(destination),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(destination),
        Err(error) => Err(map_io_error(error, IoOperation::Write)),
    }
}

fn validate_path_text(path: &str) -> Result<(), ProjectCommandError> {
    if path.trim().is_empty() || path.contains('\0') {
        Err(ProjectCommandError::new(
            ProjectCommandErrorCode::InvalidPath,
        ))
    } else {
        Ok(())
    }
}

fn ensure_unicode_path(path: &Path) -> Result<(), ProjectCommandError> {
    if path.to_str().is_some() {
        Ok(())
    } else {
        Err(ProjectCommandError::new(
            ProjectCommandErrorCode::PathNotUnicode,
        ))
    }
}

fn generated_error(code: ProjectCommandErrorCode) -> ProjectCommandError {
    ProjectCommandError::new(code)
}

#[derive(Debug, Clone, Copy)]
enum IoOperation {
    Read,
    Write,
}

fn map_io_error(error: io::Error, operation: IoOperation) -> ProjectCommandError {
    let code = match error.kind() {
        io::ErrorKind::NotFound => ProjectCommandErrorCode::PathNotFound,
        io::ErrorKind::PermissionDenied => ProjectCommandErrorCode::PermissionDenied,
        io::ErrorKind::InvalidInput => ProjectCommandErrorCode::InvalidPath,
        _ => match operation {
            IoOperation::Read => ProjectCommandErrorCode::ReadFailed,
            IoOperation::Write => ProjectCommandErrorCode::WriteFailed,
        },
    };
    let detail = error.raw_os_error().map(|_| error.to_string());
    ProjectCommandError {
        detail,
        ..ProjectCommandError::new(code)
    }
}

fn map_project_error(error: ProjectFileError, operation: IoOperation) -> ProjectCommandError {
    match error {
        ProjectFileError::Io(error) => map_io_error(error, operation),
        ProjectFileError::Json(_) => ProjectCommandError::new(ProjectCommandErrorCode::InvalidJson),
        ProjectFileError::Validation(error) => map_validation_error(error),
        ProjectFileError::FutureSchemaVersion { found, supported } => map_schema_version(
            ProjectCommandErrorCode::FutureSchemaVersion,
            found,
            supported,
        ),
        ProjectFileError::TooLarge { .. } => {
            ProjectCommandError::new(ProjectCommandErrorCode::TooLarge)
        }
    }
}

/// The error of a project document that is not valid, with the codes and the facts of the
/// project commands. The recovery commands report a refused or broken document with it
/// (ADR 073).
pub(crate) fn map_document_error(error: ProjectFileError) -> ProjectCommandError {
    map_project_error(error, IoOperation::Read)
}

fn map_schema_version(
    code: ProjectCommandErrorCode,
    found: u64,
    supported: u32,
) -> ProjectCommandError {
    if found > JAVASCRIPT_MAX_SAFE_INTEGER {
        ProjectCommandError {
            field: Some("schemaVersion".to_owned()),
            value: Some(found.to_string()),
            ..ProjectCommandError::new(ProjectCommandErrorCode::UnsafeProjectValue)
        }
    } else {
        ProjectCommandError::with_schema(code, found, supported)
    }
}

fn map_validation_error(error: ProjectValidationError) -> ProjectCommandError {
    match error {
        ProjectValidationError::SchemaVersion { found, expected } if found > expected => {
            ProjectCommandError::with_schema(
                ProjectCommandErrorCode::FutureSchemaVersion,
                u64::from(found),
                expected,
            )
        }
        ProjectValidationError::SchemaVersion { .. } => {
            ProjectCommandError::new(ProjectCommandErrorCode::InvalidProject)
        }
        ProjectValidationError::UnsafeInteger { field, value } => ProjectCommandError {
            field: Some(field),
            value: Some(value.to_string()),
            ..ProjectCommandError::new(ProjectCommandErrorCode::UnsafeProjectValue)
        },
        ProjectValidationError::NonPositiveTimebase { field }
        | ProjectValidationError::InvalidFrameRate { field } => ProjectCommandError {
            field: Some(field),
            ..ProjectCommandError::new(ProjectCommandErrorCode::InvalidProject)
        },
        ProjectValidationError::InvalidApproximateDuration { index } => ProjectCommandError {
            field: Some(format!("sources[{index}].approximateDurationSeconds")),
            ..ProjectCommandError::new(ProjectCommandErrorCode::InvalidProject)
        },
        ProjectValidationError::InvalidSegmentRange { index } => ProjectCommandError {
            field: Some(format!("segments[{index}]")),
            ..ProjectCommandError::new(ProjectCommandErrorCode::InvalidProject)
        },
        ProjectValidationError::InvalidSegmentName { index } => ProjectCommandError {
            field: Some(format!("segments[{index}].name")),
            ..ProjectCommandError::new(ProjectCommandErrorCode::InvalidProject)
        },
        ProjectValidationError::InvalidSourcePath { index } => ProjectCommandError {
            field: Some(format!("sources[{index}].path")),
            ..ProjectCommandError::new(ProjectCommandErrorCode::InvalidProject)
        },
        ProjectValidationError::InvalidRelPath { index } => ProjectCommandError {
            field: Some(format!("sources[{index}].relPath")),
            ..ProjectCommandError::new(ProjectCommandErrorCode::InvalidProject)
        },
        ProjectValidationError::InvalidFingerprint { index } => ProjectCommandError {
            field: Some(format!("sources[{index}].fingerprint")),
            ..ProjectCommandError::new(ProjectCommandErrorCode::InvalidProject)
        },
        ProjectValidationError::EmptySourceId { index }
        | ProjectValidationError::DuplicateSourceId { index } => ProjectCommandError {
            field: Some(format!("sources[{index}].id")),
            ..ProjectCommandError::new(ProjectCommandErrorCode::InvalidProject)
        },
        ProjectValidationError::EmptySegmentId { index }
        | ProjectValidationError::DuplicateSegmentId { index } => ProjectCommandError {
            field: Some(format!("segments[{index}].id")),
            ..ProjectCommandError::new(ProjectCommandErrorCode::InvalidProject)
        },
        ProjectValidationError::EmptyClipId { index }
        | ProjectValidationError::DuplicateClipId { index } => ProjectCommandError {
            field: Some(format!("clips[{index}].id")),
            ..ProjectCommandError::new(ProjectCommandErrorCode::InvalidProject)
        },
        ProjectValidationError::UnknownClipSource { index, .. } => ProjectCommandError {
            field: Some(format!("clips[{index}].sourceId")),
            ..ProjectCommandError::new(ProjectCommandErrorCode::InvalidProject)
        },
        ProjectValidationError::UnknownSegmentClip { index, field, .. } => ProjectCommandError {
            field: Some(format!("segments[{index}].{field}")),
            ..ProjectCommandError::new(ProjectCommandErrorCode::InvalidProject)
        },
        ProjectValidationError::MissingSegmentStartPts { index, .. }
        | ProjectValidationError::SegmentCrossesUnknownEnd { index, .. } => ProjectCommandError {
            field: Some(format!("segments[{index}]")),
            ..ProjectCommandError::new(ProjectCommandErrorCode::InvalidProject)
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{Clip, Segment, Source, SourceFingerprint};
    use crate::time::{FrameCount, Pts, Rational, TickCount};
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_DIRECTORY_COUNTER: AtomicU64 = AtomicU64::new(0);

    /// The command as the page calls it for a file that the user chose, with no `mcp`.
    async fn load_project(path: String) -> Result<LoadedProject, ProjectCommandError> {
        super::load_project(path, None).await
    }

    /// The command as the page calls it for a save of the user, with no `createOnly`.
    async fn save_project(
        path: String,
        project: ProjectFile,
    ) -> Result<SavedProject, ProjectCommandError> {
        super::save_project(path, project, None).await
    }

    /// The names of the entries of `directory`, sorted.
    fn entry_names(directory: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort_unstable();
        names
    }

    #[test]
    fn a_save_that_must_create_its_file_writes_a_new_file_as_each_save_does() {
        let directory = TestDirectory::new();
        let root = fs::canonicalize(&directory.path).unwrap();
        let text = |name: &str| root.join(name).to_str().unwrap().to_owned();
        let created = run(super::save_project(
            text("new.qcproj"),
            example_project(),
            Some(true),
        ))
        .unwrap();
        let usual = run(save_project(text("usual.qcproj"), example_project())).unwrap();

        // The same bytes: the relative paths, the validation and the revision are those of a save.
        assert_eq!(created.revision, usual.revision);
        let loaded = run(load_project(text("new.qcproj"))).unwrap();
        assert_eq!(loaded.path, created.path);
        assert_eq!(loaded.revision, created.revision);
        assert_eq!(entry_names(&directory.path), ["new.qcproj", "usual.qcproj"]);

        // `false` is the default: the save replaces the file.
        let mut other = example_project();
        other.segments[0].out_pts = Pts::new(30);
        let replaced = run(super::save_project(text("new.qcproj"), other, Some(false))).unwrap();
        assert_ne!(replaced.revision, created.revision);
    }

    #[test]
    fn a_save_that_must_create_its_file_replaces_nothing() {
        let directory = TestDirectory::new();
        let root = fs::canonicalize(&directory.path).unwrap();
        let file = root.join("file.qcproj");
        fs::write(&file, b"old project contents").unwrap();
        let folder = root.join("folder.qcproj");
        fs::create_dir(&folder).unwrap();

        for path in [&file, &folder] {
            let error = run(super::save_project(
                path.to_str().unwrap().to_owned(),
                example_project(),
                Some(true),
            ))
            .unwrap_err();
            assert_eq!(error.code, ProjectCommandErrorCode::WriteFailed);
        }

        // A document that is not valid creates no file.
        let mut invalid = example_project();
        invalid.segments[0].out_pts = invalid.segments[0].in_pts;
        let fresh = root.join("fresh.qcproj");
        let error = run(super::save_project(
            fresh.to_str().unwrap().to_owned(),
            invalid,
            Some(true),
        ))
        .unwrap_err();
        assert_eq!(error.code, ProjectCommandErrorCode::InvalidProject);

        assert_eq!(fs::read(&file).unwrap(), b"old project contents");
        assert_eq!(
            entry_names(&directory.path),
            ["file.qcproj", "folder.qcproj"]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_save_that_must_create_its_file_refuses_a_symbolic_link() {
        // A default save replaces the link. The target with no file is the case that a test which
        // follows the link would report as free.
        let directory = TestDirectory::new();
        let root = fs::canonicalize(&directory.path).unwrap();
        let target = root.join("target.qcproj");
        fs::write(&target, b"target contents").unwrap();
        let missing = root.join("missing.qcproj");
        for (name, target) in [("link.qcproj", &target), ("dangling.qcproj", &missing)] {
            let link = root.join(name);
            std::os::unix::fs::symlink(target, &link).unwrap();
            let error = run(super::save_project(
                link.to_str().unwrap().to_owned(),
                example_project(),
                Some(true),
            ))
            .unwrap_err();
            assert_eq!(error.code, ProjectCommandErrorCode::WriteFailed, "{name}");
            assert_eq!(&fs::read_link(&link).unwrap(), target, "{name}");
        }
        assert_eq!(fs::read(&target).unwrap(), b"target contents");
        assert!(!missing.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_save_that_must_create_its_file_refuses_a_link_in_the_place_of_its_folder() {
        let directory = TestDirectory::new();
        let root = fs::canonicalize(&directory.path).unwrap();
        let (output, private) = (root.join("output"), root.join("private"));
        fs::create_dir(&output).unwrap();
        fs::create_dir(&private).unwrap();
        let path = output.join("new.qcproj").to_str().unwrap().to_owned();
        fs::rename(&output, root.join("moved")).unwrap();
        std::os::unix::fs::symlink(&private, &output).unwrap();

        let error = run(super::save_project(
            path.clone(),
            example_project(),
            Some(true),
        ))
        .unwrap_err();
        assert_eq!(error.code, ProjectCommandErrorCode::InvalidPath);
        assert!(entry_names(&private).is_empty());

        // The user can still save to a folder behind a link.
        let saved = run(save_project(path, example_project())).unwrap();
        assert_eq!(saved.path, private.join("new.qcproj").to_str().unwrap());
    }

    /// The folders `root` and `other`, side by side. Each holds `clip.mp4`.
    struct Input {
        _directory: TestDirectory,
        root: PathBuf,
        other: PathBuf,
    }

    impl Input {
        fn new() -> Self {
            let directory = TestDirectory::new();
            let base = fs::canonicalize(&directory.path).unwrap();
            let (root, other) = (base.join("root"), base.join("other"));
            for folder in [&root, &other] {
                fs::create_dir(folder).unwrap();
                fs::write(folder.join("clip.mp4"), b"media").unwrap();
            }
            Self {
                _directory: directory,
                root,
                other,
            }
        }

        /// Write a project at `path` whose sources have the paths and the relative paths of
        /// `sources`. The save of the application would write its own relative paths.
        fn write_project(&self, path: &Path, sources: &[(&Path, Option<&str>)]) {
            let mut project = example_project();
            let source = project.sources.remove(0);
            for (index, (path, rel_path)) in sources.iter().enumerate() {
                project.sources.push(Source {
                    id: format!("s{}", index + 1),
                    path: path.to_str().unwrap().to_owned(),
                    rel_path: rel_path.map(str::to_owned),
                    ..source.clone()
                });
            }
            fs::write(path, serde_json::to_vec(&project).unwrap()).unwrap();
        }

        /// Open the project at `path` as an MCP client does.
        fn open(&self, path: &Path) -> Result<LoadedProject, ProjectCommandError> {
            run(super::load_project(
                path.to_str().unwrap().to_owned(),
                Some(true),
            ))
        }
    }

    #[test]
    fn a_client_load_answers_the_media_files_of_each_folder() {
        let input = Input::new();
        let project = input.root.join("cut.qcproj");
        let clip = input.root.join("clip.mp4");
        let dotted = input.root.join(".").join("clip.mp4");
        let other = input.other.join("clip.mp4");
        let missing = input.other.join("missing.mp4");
        let share = Path::new(r"\\server\share\clip.mp4");
        input.write_project(
            &project,
            &[
                // The relative path comes first, wherever the two files are.
                (other.as_path(), Some("clip.mp4")),
                (clip.as_path(), Some("../other/clip.mp4")),
                // No relative path, as for a source on another drive.
                (other.as_path(), None),
                // Two spellings of one file.
                (dotted.as_path(), Some("clip.mp4")),
                // One of the two is no file of this computer.
                (missing.as_path(), Some("../other/clip.mp4")),
                (other.as_path(), Some("missing.mp4")),
                (share, Some("clip.mp4")),
            ],
        );

        let loaded = input.open(&project).unwrap();
        let [clip, other] = [&clip, &other].map(|path| path.to_str().unwrap().to_owned());
        assert_eq!(
            loaded.candidates,
            [
                vec![clip.clone(), other.clone()],
                vec![other.clone(), clip.clone()],
                vec![other.clone()],
                vec![clip.clone()],
                vec![other.clone()],
                vec![other],
                vec![clip],
            ]
        );
        assert_eq!(loaded.path, project.to_str().unwrap());
        // The path of the document stays, as the identity of the source.
        assert_eq!(loaded.project.sources[4].path, missing.to_str().unwrap());

        // The user gets each candidate, also one that is no file.
        let unlimited = run(load_project(project.to_str().unwrap().to_owned())).unwrap();
        assert_eq!(unlimited.revision, loaded.revision);
        assert_eq!(unlimited.candidates[4].len(), 2);
    }

    #[test]
    fn a_client_load_refuses_a_document_with_a_source_that_has_no_permitted_file() {
        let input = Input::new();
        let project = input.root.join("cut.qcproj");
        let clip = input.root.join("clip.mp4");
        fs::write(input.root.join("notes.txt"), b"text").unwrap();
        fs::create_dir(input.root.join("folder.mp4")).unwrap();
        let hard_link = input.root.join("hard.mp4");
        fs::hard_link(input.other.join("clip.mp4"), &hard_link).unwrap();
        let notes = input.root.join("notes.txt");
        let missing = input.root.join("missing.mp4");
        let folder = input.root.join("folder.mp4");
        for (path, rel_path) in [
            (hard_link.as_path(), Some("hard.mp4")),
            (hard_link.as_path(), None),
            (notes.as_path(), Some("notes.txt")),
            (missing.as_path(), Some("missing.mp4")),
            (folder.as_path(), Some("folder.mp4")),
            (Path::new(r"\\server\share\clip.mp4"), None),
            (Path::new(r"\\?\UNC\server\share\clip.mp4"), None),
            (Path::new("//server/share/clip.mp4"), None),
            // The import would read this one from the current directory of the process.
            (Path::new("clip.mp4"), None),
        ] {
            input.write_project(&project, &[(&clip, None), (path, rel_path)]);
            let error = input.open(&project).unwrap_err();
            let found = (error.code, error.field.as_deref());
            let wanted = (
                ProjectCommandErrorCode::PathNotFound,
                Some("sources[1].path"),
            );
            assert_eq!(found, wanted, "{path:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_client_load_follows_no_link() {
        use std::os::unix::fs::symlink;
        let input = Input::new();
        let project = input.root.join("cut.qcproj");
        let link = input.root.join("link.mp4");
        symlink(input.other.join("clip.mp4"), &link).unwrap();
        let folder = input.root.join("folder");
        symlink(&input.other, &folder).unwrap();
        for (path, rel_path) in [
            (link, "link.mp4"),
            (folder.join("clip.mp4"), "folder/clip.mp4"),
        ] {
            input.write_project(&project, &[(&path, Some(rel_path))]);
            assert_eq!(
                input.open(&project).unwrap_err().code,
                ProjectCommandErrorCode::PathNotFound,
                "{rel_path}"
            );
        }

        // The project file itself is a link.
        let target = input.other.join("cut.qcproj");
        input.write_project(&target, &[(&input.root.join("clip.mp4"), None)]);
        assert!(input.open(&target).is_ok());
        let linked = input.root.join("linked.qcproj");
        symlink(&target, &linked).unwrap();
        assert_eq!(
            input.open(&linked).unwrap_err().code,
            ProjectCommandErrorCode::InvalidPath
        );

        // A link that took the place of the folder of the project.
        input.write_project(&project, &[(&input.root.join("clip.mp4"), None)]);
        assert!(input.open(&project).is_ok());
        fs::rename(&input.root, input.other.join("moved")).unwrap();
        symlink(input.other.join("moved"), &input.root).unwrap();
        assert_eq!(
            input.open(&project).unwrap_err().code,
            ProjectCommandErrorCode::InvalidPath
        );
    }

    #[test]
    fn a_client_load_refuses_each_path_that_names_no_project_file() {
        let input = Input::new();
        let clip = input.root.join("clip.mp4");
        input.write_project(&input.other.join("cut.qcproj"), &[(&clip, None)]);
        // A project with another name is no project file for an MCP client.
        let renamed = input.root.join("cut.json");
        input.write_project(&renamed, &[(&clip, None)]);
        let through = format!(
            "{}{separator}..{separator}other{separator}cut.qcproj",
            input.root.to_str().unwrap(),
            separator = std::path::MAIN_SEPARATOR
        );
        for path in [
            renamed.as_path(),
            Path::new(&through),
            Path::new("cut.qcproj"),
            Path::new(r"\\server\share\cut.qcproj"),
            &input.root.join("missing.qcproj"),
            &input.root,
            Path::new(""),
        ] {
            let error = input.open(path).unwrap_err();
            assert_eq!(error.code, ProjectCommandErrorCode::InvalidPath, "{path:?}");
        }

        // The rules are for a client only. `false` is a load for the user, as is no value.
        for path in [renamed.to_str().unwrap(), through.as_str()] {
            // A verbatim path of Windows has no `..`, so the system finds no file there.
            if cfg!(windows) && path == through {
                continue;
            }
            assert!(run(super::load_project(path.to_owned(), Some(false))).is_ok());
            assert!(run(load_project(path.to_owned())).is_ok());
        }
    }

    #[test]
    fn serializes_project_and_error_command_contracts_in_camel_case() {
        let project = example_project();
        let project_value = serde_json::to_value(project).unwrap();
        assert_eq!(project_value["schemaVersion"], 1);
        assert!(project_value.get("renderSettings").is_none());
        assert_eq!(project_value["sources"][0]["relPath"], "clip.mp4");
        assert_eq!(project_value["segments"][0]["outPts"], "20");
        assert!(project_value.get("schema_version").is_none());

        let error =
            ProjectCommandError::with_schema(ProjectCommandErrorCode::FutureSchemaVersion, 2, 1);
        let error_value = serde_json::to_value(error).unwrap();
        assert_eq!(error_value["code"], "futureSchemaVersion");
        assert_eq!(error_value["foundSchemaVersion"], 2);
        assert_eq!(error_value["supportedSchemaVersion"], 1);
        assert!(error_value.get("detail").is_none());
        assert!(error_value.get("found_schema_version").is_none());
    }

    #[test]
    fn public_commands_save_and_load_a_project_atomically() {
        let directory = TestDirectory::new();
        let path = directory.path.join("round-trip.qcproj");
        fs::write(&path, b"old project contents").unwrap();
        let project = example_project();
        let canonical = fs::canonicalize(&path).unwrap();

        let saved = run(save_project(
            path.to_str().unwrap().to_owned(),
            project.clone(),
        ))
        .unwrap();
        assert_eq!(saved.path, canonical.to_str().unwrap());

        let loaded = run(load_project(path.to_str().unwrap().to_owned())).unwrap();
        assert_eq!(loaded.path, canonical.to_str().unwrap());
        // The save wrote the relative path itself: `/clips/clip.mp4` from the test directory.
        let mut expected = project;
        expected.sources[0].rel_path = loaded.project.sources[0].rel_path.clone();
        assert_eq!(loaded.project, expected);
        // `/clips/clip.mp4` has no drive, so it is not absolute on Windows and gets no relative
        // path there.
        if cfg!(unix) {
            assert!(loaded.project.sources[0]
                .rel_path
                .as_deref()
                .is_some_and(
                    |rel_path| rel_path.starts_with("../") && rel_path.ends_with("clips/clip.mp4")
                ));
        }
        assert_eq!(loaded.candidates, vec![vec!["/clips/clip.mp4".to_owned()]]);
        assert_eq!(fs::read(&path).unwrap().last(), Some(&b'\n'));
        let entries = fs::read_dir(&directory.path)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>();
        assert_eq!(entries, vec![std::ffi::OsString::from("round-trip.qcproj")]);

        // The save and the load answer the same revision for the same file, and it is the
        // revision of the file at the path (ADR 089).
        assert_eq!(saved.revision, loaded.revision);
        assert_eq!(
            saved.revision,
            project::file_revision(&fs::read(&path).unwrap())
        );
        let value = serde_json::to_value(&saved).unwrap();
        assert_eq!(value["revision"], saved.revision.as_str());
        assert_eq!(value.as_object().unwrap().len(), 2);
        let value = serde_json::to_value(&loaded).unwrap();
        assert_eq!(value["revision"], loaded.revision.as_str());
    }

    #[test]
    fn the_revision_of_a_project_file_follows_its_bytes() {
        let directory = TestDirectory::new();
        let path = directory.path.join("revision.qcproj");
        let text = path.to_str().unwrap().to_owned();
        let first = run(save_project(text.clone(), example_project())).unwrap();
        // The same document writes the same bytes: the same revision.
        let again = run(save_project(text.clone(), example_project())).unwrap();
        assert_eq!(again.revision, first.revision);
        assert_eq!(
            run(load_project(text.clone())).unwrap().revision,
            first.revision
        );

        // Another document writes other bytes: another revision.
        let mut other = example_project();
        other.segments[0].out_pts = Pts::new(30);
        let second = run(save_project(text.clone(), other)).unwrap();
        assert_ne!(second.revision, first.revision);
        assert_eq!(
            run(load_project(text.clone())).unwrap().revision,
            second.revision
        );

        // Another program changes one byte of the file in place: another revision.
        let mut bytes = fs::read(&path).unwrap();
        let last = bytes.len() - 1;
        bytes[last] = b' ';
        bytes.push(b'\n');
        fs::write(&path, &bytes).unwrap();
        let loaded = run(load_project(text)).unwrap();
        assert_ne!(loaded.revision, second.revision);
        assert_eq!(loaded.revision, project::file_revision(&bytes));
    }

    #[test]
    fn failed_public_save_preserves_the_existing_project() {
        let directory = TestDirectory::new();
        let path = directory.path.join("preserve.qcproj");
        fs::write(&path, b"old project contents").unwrap();
        let mut project = example_project();
        project.segments[0].out_pts = project.segments[0].in_pts;

        let error = run(save_project(path.to_str().unwrap().to_owned(), project)).unwrap_err();

        assert_eq!(error.code, ProjectCommandErrorCode::InvalidProject);
        assert_eq!(fs::read(&path).unwrap(), b"old project contents");
        assert_eq!(fs::read_dir(&directory.path).unwrap().count(), 1);

        let mut unsafe_project = example_project();
        unsafe_project.sources[0].size = JAVASCRIPT_MAX_SAFE_INTEGER + 1;
        let unsafe_error = run(save_project(
            path.to_str().unwrap().to_owned(),
            unsafe_project,
        ))
        .unwrap_err();
        assert_eq!(
            unsafe_error.code,
            ProjectCommandErrorCode::UnsafeProjectValue
        );
        assert_eq!(unsafe_error.field.as_deref(), Some("sources[0].size"));
        assert_eq!(unsafe_error.value.as_deref(), Some("9007199254740992"));
        assert_eq!(fs::read(&path).unwrap(), b"old project contents");
    }

    #[test]
    fn public_load_maps_malformed_future_and_legacy_projects() {
        let directory = TestDirectory::new();
        let path = directory.path.join("version.qcproj");

        fs::write(&path, b"{").unwrap();
        let malformed = run(load_project(path.to_str().unwrap().to_owned())).unwrap_err();
        assert_eq!(malformed.code, ProjectCommandErrorCode::InvalidJson);
        assert_eq!(malformed.detail, None);

        let mut value = serde_json::to_value(example_project()).unwrap();
        value["schemaVersion"] = serde_json::json!(2);
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        let future = run(load_project(path.to_str().unwrap().to_owned())).unwrap_err();
        assert_eq!(future.code, ProjectCommandErrorCode::FutureSchemaVersion);
        assert_eq!(future.found_schema_version, Some(2));
        assert_eq!(future.supported_schema_version, Some(1));

        value["schemaVersion"] = serde_json::json!(9_007_199_254_740_992_u64);
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        let unsafe_version = run(load_project(path.to_str().unwrap().to_owned())).unwrap_err();
        assert_eq!(
            unsafe_version.code,
            ProjectCommandErrorCode::UnsafeProjectValue
        );
        assert_eq!(unsafe_version.field.as_deref(), Some("schemaVersion"));
        assert_eq!(unsafe_version.value.as_deref(), Some("9007199254740992"));
        assert_eq!(unsafe_version.found_schema_version, None);

        value["schemaVersion"] = serde_json::json!(0);
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        let legacy = run(load_project(path.to_str().unwrap().to_owned())).unwrap_err();
        assert_eq!(legacy.code, ProjectCommandErrorCode::InvalidProject);
        assert_eq!(legacy.found_schema_version, None);
    }

    #[test]
    fn public_commands_reject_empty_missing_and_directory_paths() {
        let directory = TestDirectory::new();
        let missing = directory.path.join("missing.qcproj");

        for path in ["", "  ", "bad\0path"] {
            assert_eq!(
                run(load_project(path.to_owned())).unwrap_err().code,
                ProjectCommandErrorCode::InvalidPath
            );
            assert_eq!(
                run(save_project(path.to_owned(), example_project()))
                    .unwrap_err()
                    .code,
                ProjectCommandErrorCode::InvalidPath
            );
        }
        assert_eq!(
            run(load_project(missing.to_str().unwrap().to_owned()))
                .unwrap_err()
                .code,
            ProjectCommandErrorCode::PathNotFound
        );
        assert_eq!(
            run(load_project(directory.path.to_str().unwrap().to_owned()))
                .unwrap_err()
                .code,
            ProjectCommandErrorCode::PathNotFile
        );
        let folder = directory.path.join("folder.qcproj");
        fs::create_dir(&folder).unwrap();
        assert_eq!(
            run(save_project(
                folder.to_str().unwrap().to_owned(),
                example_project()
            ))
            .unwrap_err()
            .code,
            ProjectCommandErrorCode::PathNotFile
        );
    }

    #[test]
    fn the_save_refuses_a_name_that_does_not_end_in_the_project_extension() {
        let directory = TestDirectory::new();
        for name in ["cut.json", "cut", "cut.qcproj.bak", "cut.qcpro", "qcproj"] {
            let path = directory.path.join(name);
            let error = run(save_project(
                path.to_str().unwrap().to_owned(),
                example_project(),
            ))
            .unwrap_err();
            assert_eq!(error.code, ProjectCommandErrorCode::InvalidPath, "{name}");
            assert!(!path.exists(), "{name}");
        }
        // The test ignores the letter case.
        for name in ["cut.QCPROJ", "cut.QcProj", "片段.qcproj", ".qcproj"] {
            let path = directory.path.join(name);
            let saved = run(save_project(
                path.to_str().unwrap().to_owned(),
                example_project(),
            ))
            .unwrap();
            assert!(saved.path.ends_with(name), "{name}");
            assert!(path.is_file(), "{name}");
        }
        // The directory of the file is a directory, not a name with the extension.
        assert_eq!(
            run(save_project(
                directory
                    .path
                    .join("cut.qcproj")
                    .join("..")
                    .to_str()
                    .unwrap()
                    .to_owned(),
                example_project(),
            ))
            .unwrap_err()
            .code,
            ProjectCommandErrorCode::InvalidPath
        );
        // The test reads the text as the caller sent it: `Path` drops a final `.`, so these
        // would otherwise write `fresh.qcproj`. (`cut.qcproj` exists already on a file system that
        // ignores the letter case, from `cut.QCPROJ` above.)
        let target = directory.path.join("fresh.qcproj");
        let target_text = target.to_str().unwrap();
        let separator = std::path::MAIN_SEPARATOR;
        for text in [
            format!("{target_text}/."),
            format!("{target_text}{separator}."),
            format!("{target_text}/"),
            format!("{target_text} "),
        ] {
            assert_eq!(
                run(save_project(text.clone(), example_project()))
                    .unwrap_err()
                    .code,
                ProjectCommandErrorCode::InvalidPath,
                "{text}"
            );
            assert!(!target.exists(), "{text}");
        }
    }

    #[test]
    fn the_load_answers_the_relative_candidate_and_then_the_path_after_a_move() {
        let directory = TestDirectory::new();
        let root = fs::canonicalize(&directory.path).unwrap();
        let old = root.join("old");
        fs::create_dir_all(old.join("clips")).unwrap();
        let mut project = example_project();
        let old_clip = old.join("clips").join("a.mp4").to_str().unwrap().to_owned();
        project.sources[0].path = old_clip.clone();
        run(save_project(
            old.join("cut.qcproj").to_str().unwrap().to_owned(),
            project,
        ))
        .unwrap();
        // The folder of the project moves with its clips.
        let new = root.join("new");
        fs::rename(&old, &new).unwrap();

        let loaded = run(load_project(
            new.join("cut.qcproj").to_str().unwrap().to_owned(),
        ))
        .unwrap();
        assert_eq!(
            loaded.project.sources[0].rel_path.as_deref(),
            Some("clips/a.mp4")
        );
        assert_eq!(
            loaded.candidates,
            vec![vec![
                new.join("clips").join("a.mp4").to_str().unwrap().to_owned(),
                old_clip,
            ]]
        );
    }

    #[test]
    fn a_project_file_larger_than_the_limit_is_too_large() {
        let directory = TestDirectory::new();
        let path = directory.path.join("large.qcproj");
        // A sparse file: the load reads the limit and one byte more, and no further.
        fs::File::create(&path)
            .unwrap()
            .set_len(project::PROJECT_FILE_MAX_BYTES + 1)
            .unwrap();
        let error = run(load_project(path.to_str().unwrap().to_owned())).unwrap_err();
        assert_eq!(error.code, ProjectCommandErrorCode::TooLarge);
        assert_eq!(
            serde_json::to_value(&error).unwrap()["code"],
            serde_json::json!("tooLarge")
        );
        assert_eq!(
            map_project_error(ProjectFileError::TooLarge { limit: 1 }, IoOperation::Write).code,
            ProjectCommandErrorCode::TooLarge
        );
    }

    #[test]
    fn the_load_answers_the_candidates_of_each_source_in_order() {
        let directory = TestDirectory::new();
        let root = fs::canonicalize(&directory.path).unwrap();
        let path = root.join("cut.qcproj");
        let mut project = example_project();
        let mut second = project.sources[0].clone();
        second.id = "s2".to_owned();
        second.path = root
            .join("media")
            .join("b.mp4")
            .to_str()
            .unwrap()
            .to_owned();
        project.sources.push(second);
        run(save_project(path.to_str().unwrap().to_owned(), project)).unwrap();

        let loaded = run(load_project(path.to_str().unwrap().to_owned())).unwrap();
        assert_eq!(
            loaded.project.sources[1].rel_path.as_deref(),
            Some("media/b.mp4")
        );
        let b = root
            .join("media")
            .join("b.mp4")
            .to_str()
            .unwrap()
            .to_owned();
        assert_eq!(
            loaded.candidates,
            vec![vec!["/clips/clip.mp4".to_owned()], vec![b]]
        );
        let value = serde_json::to_value(&loaded).unwrap();
        assert!(value["candidates"].is_array());
        assert!(value["project"]["sources"].is_array());
        assert!(value["path"].is_string());
        // The revision of the file (ADR 089).
        assert!(value["revision"].is_string());
        assert_eq!(value.as_object().unwrap().len(), 4);
    }

    #[test]
    fn the_commands_carry_the_fingerprint_and_map_the_new_fields() {
        let directory = TestDirectory::new();
        let path = directory.path.join("fingerprint.qcproj");
        let mut project = example_project();
        project.sources[0].fingerprint = Some(SourceFingerprint {
            start: "0".to_owned(),
            fnv1a64: "00000000000000ff".to_owned(),
        });
        run(save_project(
            path.to_str().unwrap().to_owned(),
            project.clone(),
        ))
        .unwrap();
        let loaded = run(load_project(path.to_str().unwrap().to_owned())).unwrap();
        assert_eq!(
            loaded.project.sources[0].fingerprint,
            project.sources[0].fingerprint
        );

        // A start that is not smaller than the size of the source (100).
        project.sources[0].fingerprint = Some(SourceFingerprint {
            start: "100".to_owned(),
            fnv1a64: "00000000000000ff".to_owned(),
        });
        let error = run(save_project(path.to_str().unwrap().to_owned(), project)).unwrap_err();
        assert_eq!(error.code, ProjectCommandErrorCode::InvalidProject);
        assert_eq!(error.field.as_deref(), Some("sources[0].fingerprint"));

        // A relative path with a root, written by another program.
        let mut value: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        value["sources"][0]["relPath"] = serde_json::json!("/clips/clip.mp4");
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        let error = run(load_project(path.to_str().unwrap().to_owned())).unwrap_err();
        assert_eq!(error.code, ProjectCommandErrorCode::InvalidProject);
        assert_eq!(error.field.as_deref(), Some("sources[0].relPath"));
    }

    #[test]
    fn maps_io_and_validation_failures_without_generated_english_details() {
        for (kind, expected) in [
            (
                io::ErrorKind::NotFound,
                ProjectCommandErrorCode::PathNotFound,
            ),
            (
                io::ErrorKind::PermissionDenied,
                ProjectCommandErrorCode::PermissionDenied,
            ),
            (io::ErrorKind::Other, ProjectCommandErrorCode::ReadFailed),
        ] {
            let error = map_io_error(
                io::Error::new(kind, "generated diagnostic"),
                IoOperation::Read,
            );
            assert_eq!(error.code, expected);
            assert_eq!(error.detail, None);
        }

        let json = map_project_error(
            ProjectFileError::Json(serde_json::from_slice::<serde_json::Value>(b"{").unwrap_err()),
            IoOperation::Read,
        );
        assert_eq!(json.code, ProjectCommandErrorCode::InvalidJson);
        assert_eq!(json.detail, None);

        let unsafe_value = map_validation_error(ProjectValidationError::UnsafeInteger {
            field: "sources[0].size".to_owned(),
            value: 9_007_199_254_740_992,
        });
        assert_eq!(
            unsafe_value.code,
            ProjectCommandErrorCode::UnsafeProjectValue
        );
        assert_eq!(unsafe_value.field.as_deref(), Some("sources[0].size"));
        assert_eq!(unsafe_value.value.as_deref(), Some("9007199254740992"));
        assert_eq!(unsafe_value.detail, None);

        let command = generated_error(ProjectCommandErrorCode::CommandExecutionFailed);
        assert_eq!(command.detail, None);
    }

    #[cfg(unix)]
    #[test]
    fn preserves_only_raw_operating_system_io_diagnostics() {
        let error = map_io_error(io::Error::from_raw_os_error(13), IoOperation::Write);

        assert_eq!(error.code, ProjectCommandErrorCode::PermissionDenied);
        assert!(error.detail.is_some());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_non_unicode_paths_before_project_io() {
        use std::os::unix::ffi::OsStringExt;

        let path = PathBuf::from(std::ffi::OsString::from_vec(vec![b'n', 0xff]));
        assert_eq!(
            ensure_unicode_path(&path).unwrap_err().code,
            ProjectCommandErrorCode::PathNotUnicode
        );
    }

    fn run<Output>(future: impl std::future::Future<Output = Output>) -> Output {
        tauri::async_runtime::block_on(future)
    }

    #[test]
    fn maps_the_clip_and_segment_validation_errors_to_fields() {
        let cases = [
            (
                ProjectValidationError::EmptyClipId { index: 1 },
                "clips[1].id",
            ),
            (
                ProjectValidationError::DuplicateClipId { index: 2 },
                "clips[2].id",
            ),
            (
                ProjectValidationError::UnknownClipSource {
                    index: 0,
                    source_id: "s9".to_owned(),
                },
                "clips[0].sourceId",
            ),
            (
                ProjectValidationError::UnknownSegmentClip {
                    index: 3,
                    field: "inClipId",
                    clip_id: "c9".to_owned(),
                },
                "segments[3].inClipId",
            ),
            (
                ProjectValidationError::MissingSegmentStartPts {
                    index: 4,
                    source_id: "s1".to_owned(),
                },
                "segments[4]",
            ),
            (
                ProjectValidationError::SegmentCrossesUnknownEnd {
                    index: 5,
                    clip_id: "c1".to_owned(),
                },
                "segments[5]",
            ),
            (
                ProjectValidationError::InvalidSegmentName { index: 6 },
                "segments[6].name",
            ),
            (
                ProjectValidationError::InvalidRelPath { index: 7 },
                "sources[7].relPath",
            ),
            (
                ProjectValidationError::InvalidFingerprint { index: 8 },
                "sources[8].fingerprint",
            ),
            (
                ProjectValidationError::InvalidSourcePath { index: 9 },
                "sources[9].path",
            ),
        ];
        for (error, field) in cases {
            let mapped = map_validation_error(error);
            assert_eq!(mapped.code, ProjectCommandErrorCode::InvalidProject);
            assert_eq!(mapped.field.as_deref(), Some(field));
        }
    }

    fn example_project() -> ProjectFile {
        ProjectFile {
            schema_version: 1,
            sources: vec![Source {
                id: "s1".to_owned(),
                path: "/clips/clip.mp4".to_owned(),
                rel_path: Some("clip.mp4".to_owned()),
                size: 100,
                mtime: 1_700_000_000,
                video_stream_index: 0,
                video_time_base: Rational::new(1, 90_000).unwrap(),
                video_start_pts: Some(Pts::new(0)),
                video_end_pts: Some(Pts::new(900_000)),
                video_duration_ticks: Some(TickCount::new(900_000).unwrap()),
                approximate_duration_seconds: Some(10.0),
                avg_frame_rate: Some(Rational::new(30, 1).unwrap()),
                r_frame_rate: Some(Rational::new(30, 1).unwrap()),
                reported_frame_count: Some(FrameCount::new(300).unwrap()),
                audio_stream_index: None,
                fingerprint: None,
            }],
            clips: vec![Clip {
                id: "c1".to_owned(),
                source_id: "s1".to_owned(),
            }],
            segments: vec![Segment {
                id: "g1".to_owned(),
                in_clip_id: "c1".to_owned(),
                in_pts: Pts::new(10),
                out_clip_id: "c1".to_owned(),
                out_pts: Pts::new(20),
                name: None,
            }],
        }
    }

    struct TestDirectory {
        path: PathBuf,
    }

    impl TestDirectory {
        fn new() -> Self {
            for _ in 0..1000 {
                let sequence = TEST_DIRECTORY_COUNTER.fetch_add(1, Ordering::Relaxed);
                let path = std::env::temp_dir().join(format!(
                    "quipclip-project-command-test-{}-{sequence}",
                    std::process::id()
                ));
                match fs::create_dir(&path) {
                    Ok(()) => return Self { path },
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(error) => panic!("could not create test directory: {error}"),
                }
            }
            panic!("could not create a unique test directory")
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}
