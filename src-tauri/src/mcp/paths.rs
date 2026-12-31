//! The files and folders that an MCP client can name (ADR 121).
//!
//! The user chooses one folder for the files that a client can open and one for the files that it can
//! write. Each function here takes such a folder as `root` and gives the path of one file in it, or
//! `None`. It never says why: the reason could tell a client about files that it must not know.
//!
//! # The rules
//!
//! - The text is checked before the file system sees it. A path of another computer (`\\server\share`)
//!   makes Windows sign in there, so even a test of its existence is too late.
//! - Each component below `root` is read with no link followed. A symbolic link, a junction, each other
//!   reparse point and another volume are refused, also when the target is in `root`.
//! - A file with a second hard link is refused, because its other name can be outside of `root`.
//! - The answer is the path of `fs::canonicalize`, as `commands::media` and `commands::project` give
//!   it. On Windows it is a verbatim path (`\\?\C:\...`).
//!
//! The answer is a path and not an open file, so another program of the user can still change the file
//! behind it. A writer must create its file with an operation that fails when the name exists.
//!
//! These functions wait for the disk. Call them off the async runtime.

use serde_json::{json, Value};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf, Prefix};

/// The extensions of `VIDEO_FILE_EXTENSIONS` in `src/features/media/dialog.ts`.
const VIDEO_EXTENSIONS: [&str; 9] = [
    "mp4", "mov", "mkv", "webm", "m4v", "avi", "ts", "wmv", "flv",
];

/// The extensions of `AUDIO_FILE_EXTENSIONS` in `src/features/media/dialog.ts` (ADR 109).
const AUDIO_EXTENSIONS: [&str; 11] = [
    "m4a", "mp3", "wav", "flac", "aac", "ogg", "opus", "wma", "mka", "aiff", "aif",
];

/// The extensions that an export writes: the three containers of a preset, and the two audio files of
/// an export with no video (ADR 036, `exportOutputExtension` in `src/features/export`).
const EXPORT_EXTENSIONS: [&str; 5] = ["mp4", "mov", "mkv", "m4a", "mka"];

const PROJECT_EXTENSIONS: [&str; 1] = ["qcproj"];

/// The limit for the text of a path, in bytes.
const MAX_PATH_BYTES: usize = 4096;

/// The limit of Windows and macOS for one name, in UTF-16 units.
const MAX_NAME_UNITS: usize = 255;

/// The number of entries of one folder that [`list`] reads. It refuses a larger folder, because a part
/// of it would look like all of it.
const MAX_SCANNED: usize = 10_000;

/// The largest page of [`list`].
const MAX_LISTED: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Folder,
    File,
}

/// The canonical path of a media file that a project names with the absolute path `candidate`, when
/// the file is in `root`.
pub(crate) fn checked_media_candidate(root: &Path, candidate: &str) -> Option<String> {
    checked_candidate(root, candidate, false)
}

/// The canonical path of the project file with the absolute path `candidate`, when it is in `root`.
pub(crate) fn checked_project_candidate(root: &Path, candidate: &str) -> Option<String> {
    checked_candidate(root, candidate, true)
}

/// The canonical path of a folder of this computer that the user chose.
pub(super) fn folder(path: &str) -> Option<PathBuf> {
    if !is_path_text(path) {
        return None;
    }
    canonical_folder(Path::new(path))
}

/// The canonical path of the media file, or of the project file with `project`, that a client names
/// with a path relative to `root`. Its parts have `/` between them on each system.
pub(super) fn input(root: &Path, path: &str, project: bool) -> Option<String> {
    let parts = request_components(path)?;
    existing_file(&checked_root(root)?, &parts, project)
}

/// The path of a new export, or of a new project file with `project`, directly in `root`. The client
/// gives its name alone. A name that exists is refused, whatever has it.
pub(super) fn output(root: &Path, path: &str, project: bool) -> Option<String> {
    let extensions: &[&str] = if project {
        &PROJECT_EXTENSIONS
    } else {
        &EXPORT_EXTENSIONS
    };
    if !is_new_name(path) || !has_extension(path, extensions) {
        return None;
    }
    let destination = checked_root(root)?.join(path);
    // The read follows no link, so a link with no target counts as a name that exists.
    match fs::symlink_metadata(&destination) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            destination.to_str().map(str::to_owned)
        }
        _ => None,
    }
}

/// One page of the folders, media files and project files in `directory`, a path relative to `root`
/// with `/` between its parts, or `""` for `root`. The entries are in the order of their names. Files
/// that [`input`] refuses, other files and hidden names are left out.
pub(super) fn list(root: &Path, directory: &str, offset: usize, limit: usize) -> Option<Value> {
    list_within(root, directory, offset, limit, MAX_SCANNED)
}

/// [`list`] with the scan limit `scanned`, so a test can use a small one.
fn list_within(
    root: &Path,
    directory: &str,
    offset: usize,
    limit: usize,
    scanned: usize,
) -> Option<Value> {
    if limit == 0 {
        return None;
    }
    let parts = if directory.is_empty() {
        Vec::new()
    } else {
        request_components(directory)?
    };
    let (folder, Kind::Folder) = resolve(&checked_root(root)?, &parts)? else {
        return None;
    };
    let (volume, _) = inspect(&folder)?;

    let mut found = Vec::new();
    for (index, entry) in fs::read_dir(&folder).ok()?.enumerate() {
        if index >= scanned {
            return None;
        }
        let entry = entry.ok()?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.starts_with('.') || !is_existing_name(name) {
            continue;
        }
        let file_kind = if is_input_name(name, false) {
            Some("media")
        } else if is_input_name(name, true) {
            Some("project")
        } else {
            None
        };
        // The type in the entry costs no read of the file, and most other files end here.
        let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
        if !is_folder && file_kind.is_none() {
            continue;
        }
        let kind = match inspect(&entry.path()) {
            Some((found, Kind::Folder)) if found == volume => "folder",
            Some((found, Kind::File)) if found == volume => match file_kind {
                Some(kind) => kind,
                None => continue,
            },
            _ => continue,
        };
        let path = if directory.is_empty() {
            name.to_owned()
        } else {
            format!("{directory}/{name}")
        };
        found.push((path, kind));
    }
    found.sort_unstable();

    let start = offset.min(found.len());
    let end = start.saturating_add(limit.min(MAX_LISTED)).min(found.len());
    let entries: Vec<Value> = found[start..end]
        .iter()
        .map(|(path, kind)| json!({ "path": path, "kind": kind }))
        .collect();
    let next = (end < found.len()).then_some(end);
    Some(json!({ "entries": entries, "nextOffset": next }))
}

fn checked_candidate(root: &Path, candidate: &str, project: bool) -> Option<String> {
    if !is_path_text(candidate) || !is_local(Path::new(candidate)) {
        return None;
    }
    let path = without_system_alias(Path::new(candidate));
    let root = checked_root(root)?;
    let rest = below(&path, &root)?;
    // `Path` drops a `/` or a `/.` at the end, which would make a file of a text that names none.
    let Some(Component::Normal(name)) = rest.last() else {
        return None;
    };
    if !candidate.ends_with(name.to_str()?) {
        return None;
    }
    existing_file(&root, &rest, project)
}

/// The canonical path of the file at `rest` below the canonical folder `root`.
fn existing_file(root: &Path, rest: &[Component<'_>], project: bool) -> Option<String> {
    let Some(Component::Normal(name)) = rest.last() else {
        return None;
    };
    if !is_input_name(name.to_str()?, project) {
        return None;
    }
    let (path, Kind::File) = resolve(root, rest)? else {
        return None;
    };
    // The short name of Windows for `clip.mp4x` can be `CLIP~1.MP4`, so the real name counts too.
    if !is_input_name(path.file_name()?.to_str()?, project) {
        return None;
    }
    path.to_str().map(str::to_owned)
}

/// The canonical path at `rest` below the canonical folder `root`, and what is there.
///
/// The first pass reads the text alone and refuses a `..` that leaves `root`. In the second pass, each
/// name is a real folder of the volume of `root` before the next component applies. So a `..` takes off
/// a folder that is no link, and the text of the path means the same as its place on the disk.
fn resolve(root: &Path, rest: &[Component<'_>]) -> Option<(PathBuf, Kind)> {
    let mut depth = 0usize;
    for component in rest {
        match component {
            Component::CurDir => {}
            Component::ParentDir => depth = depth.checked_sub(1)?,
            Component::Normal(name) if is_existing_name(name.to_str()?) => depth += 1,
            _ => return None,
        }
    }

    let (volume, mut kind) = inspect(root)?;
    let mut path = root.to_path_buf();
    for component in rest {
        if kind != Kind::Folder {
            return None;
        }
        match component {
            Component::Normal(name) => {
                path.push(name);
                let (found, next) = inspect(&path)?;
                if found != volume {
                    return None;
                }
                kind = next;
            }
            Component::ParentDir => {
                path.pop();
            }
            _ => {}
        }
    }

    // A link that another program put there after the walk leads to another place or depth.
    let canonical = fs::canonicalize(&path).ok()?;
    let found = below(&canonical, root)?.len();
    (found == depth).then_some((canonical, kind))
}

/// The canonical path of `root`, when `root` still is the folder that [`folder`] found. A link that
/// took its place since then is refused.
fn checked_root(root: &Path) -> Option<PathBuf> {
    let root = without_system_alias(root);
    let canonical = canonical_folder(&root)?;
    let same = below(&root, &canonical)?.is_empty();
    same.then_some(canonical)
}

fn canonical_folder(path: &Path) -> Option<PathBuf> {
    if !is_local(path) {
        return None;
    }
    // A drive letter of Windows for a share becomes the path of the share here, so the test repeats.
    let canonical = fs::canonicalize(path).ok()?;
    let usable = is_local(&canonical)
        && canonical.to_str().is_some()
        && matches!(inspect(&canonical), Some((_, Kind::Folder)));
    usable.then_some(canonical)
}

/// The components of `path` after those of `root`, or `None` when `path` does not start with `root`.
/// It reads the text alone. A plain drive and a verbatim drive of the same letter are equal.
fn below<'a>(path: &'a Path, root: &Path) -> Option<Vec<Component<'a>>> {
    let mut rest = path.components();
    for wanted in root.components() {
        let same = match (rest.next()?, wanted) {
            (Component::Prefix(found), Component::Prefix(wanted)) => {
                let drive = local_drive(found.kind());
                drive.is_some() && drive == local_drive(wanted.kind())
            }
            // The caller goes on with the text of `root`, so a name that only looks equal on a volume
            // with exact letter case opens nothing outside of `root`.
            (Component::Normal(found), Component::Normal(wanted)) => {
                found == wanted || (cfg!(windows) && found.eq_ignore_ascii_case(wanted))
            }
            (found, wanted) => found == wanted,
        };
        if !same {
            return None;
        }
    }
    Some(rest.collect())
}

/// `path` with `/private` in front when it starts with a link that macOS has in its root folder, such
/// as `/tmp`. Paths of these folders are common, and `fs::canonicalize` gives the long form.
fn without_system_alias(path: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        if let Ok(rest) = path.strip_prefix("/") {
            if ["tmp", "var", "etc"]
                .iter()
                .any(|name| rest.starts_with(name))
            {
                return Path::new("/private").join(rest);
            }
        }
    }
    path.to_path_buf()
}

/// True for an absolute path that names no share and no device of Windows. It reads the text alone.
fn is_local(path: &Path) -> bool {
    path.is_absolute()
        && match path.components().next() {
            Some(Component::Prefix(prefix)) => local_drive(prefix.kind()).is_some(),
            Some(Component::RootDir) => true,
            _ => false,
        }
}

fn local_drive(prefix: Prefix<'_>) -> Option<u8> {
    match prefix {
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => Some(letter.to_ascii_uppercase()),
        _ => None,
    }
}

/// The components of the relative path of a client. Each part is a name, so the text has no root, no
/// drive, no `.` and no `..`.
fn request_components(path: &str) -> Option<Vec<Component<'_>>> {
    let valid = is_path_text(path) && path.split('/').all(is_existing_name);
    valid.then(|| Path::new(path).components().collect())
}

fn is_path_text(path: &str) -> bool {
    !path.is_empty() && path.len() <= MAX_PATH_BYTES && !path.chars().any(char::is_control)
}

/// True for a name that a client can use for a file or a folder that exists. macOS allows names that
/// Windows does not, such as `Why?.mp4`, so the rules of Windows apply only there. A `\` and a `:`,
/// which starts a stream of a file or follows a drive, are refused on each system.
fn is_existing_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && !name
            .chars()
            .any(|letter| letter.is_control() || matches!(letter, '/' | '\\' | ':'))
        && (!cfg!(windows) || is_windows_name(name))
}

/// True for a name that a client can give to a new file: one that each system can hold, that is not
/// hidden, and that shows its letters in their real order.
fn is_new_name(name: &str) -> bool {
    is_existing_name(name)
        && is_windows_name(name)
        && !name.starts_with('.')
        && name.encode_utf16().count() <= MAX_NAME_UNITS
        && !name.chars().any(is_direction_or_line_mark)
}

/// True when Windows takes `name` as it is. It drops a dot or a space at the end, so such a name would
/// be the name of another file.
fn is_windows_name(name: &str) -> bool {
    !name.contains(['<', '>', '"', '|', '?', '*'])
        && !name.ends_with(['.', ' '])
        && !is_windows_device(name)
}

/// True for the name of a device of Windows, with or without an extension: `nul` and `NUL.mp4`.
fn is_windows_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    let stem = stem.to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    let Some(port) = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
    else {
        return false;
    };
    let mut letters = port.chars();
    matches!(
        (letters.next(), letters.next()),
        (Some('0'..='9' | '¹' | '²' | '³'), None)
    )
}

/// True for a character with no shape that changes the order of the text or its line. With one, the
/// name `clip\u{202e}4pm.mov` looks like `clipvom.mp4`.
fn is_direction_or_line_mark(letter: char) -> bool {
    matches!(
        letter,
        '\u{061c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
    )
}

fn is_input_name(name: &str, project: bool) -> bool {
    if project {
        has_extension(name, &PROJECT_EXTENSIONS)
    } else {
        has_extension(name, &VIDEO_EXTENSIONS) || has_extension(name, &AUDIO_EXTENSIONS)
    }
}

/// The test of `hasMediaFileExtension` in `src/features/media/dialog.ts`: in any letter case, and a
/// name whose only dot is its first character has no extension.
fn has_extension(name: &str, extensions: &[&str]) -> bool {
    name.rsplit_once('.').is_some_and(|(stem, extension)| {
        !stem.is_empty()
            && extensions
                .iter()
                .any(|wanted| extension.eq_ignore_ascii_case(wanted))
    })
}

/// The volume of `path` and what is there, with no link followed, or `None` for a link, for a file with
/// another hard link and for each thing that is no file and no folder.
#[cfg(unix)]
fn inspect(path: &Path) -> Option<(u64, Kind)> {
    use std::os::unix::fs::MetadataExt;
    let found = fs::symlink_metadata(path).ok()?;
    if found.is_dir() {
        Some((found.dev(), Kind::Folder))
    } else if found.is_file() && found.nlink() == 1 {
        Some((found.dev(), Kind::File))
    } else {
        None
    }
}

/// The same answer on Windows. The metadata of the standard library has no stable number of links, so
/// this reads all the facts from one handle. The handle has no right to the data of the file, and it is
/// the handle of a reparse point itself and not of its target.
#[cfg(windows)]
fn inspect(path: &Path) -> Option<(u64, Kind)> {
    use std::ffi::c_void;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;

    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
    const FILE_ATTRIBUTE_DEVICE: u32 = 0x40;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

    /// Win32 `BY_HANDLE_FILE_INFORMATION`. The fields have the types of the declaration in
    /// `ffmpeg::export::fsinspect`, because the compiler warns when two declarations of one function
    /// differ.
    #[repr(C)]
    #[derive(Default)]
    struct ByHandleFileInformation {
        file_attributes: u32,
        _creation_time: [u32; 2],
        _last_access_time: [u32; 2],
        _last_write_time: [u32; 2],
        volume_serial_number: u32,
        _file_size_high: u32,
        _file_size_low: u32,
        number_of_links: u32,
        _file_index_high: u32,
        _file_index_low: u32,
    }

    #[link(name = "Kernel32")]
    extern "system" {
        fn GetFileInformationByHandle(
            file: *mut c_void,
            information: *mut ByHandleFileInformation,
        ) -> i32;
    }

    let file = fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .ok()?;
    let mut information = ByHandleFileInformation::default();
    // SAFETY: `file` keeps the handle open during the call, and the pointer addresses a whole and
    // aligned structure of this frame.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut information) } == 0 {
        return None;
    }
    let attributes = information.file_attributes;
    if attributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DEVICE) != 0 {
        return None;
    }
    let volume = u64::from(information.volume_serial_number);
    if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
        Some((volume, Kind::Folder))
    } else if information.number_of_links == 1 {
        Some((volume, Kind::File))
    } else {
        None
    }
}

/// QuipClip ships on Windows and macOS only. Another system opens nothing until it has its own arm.
#[cfg(not(any(unix, windows)))]
fn inspect(_path: &Path) -> Option<(u64, Kind)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_DIRECTORY_COUNTER: AtomicU64 = AtomicU64::new(0);

    /// A folder `root` for the client, and beside it the folder `root-private` that it must not reach.
    struct TestDirectory {
        path: PathBuf,
    }

    impl TestDirectory {
        fn new() -> Self {
            for _ in 0..1000 {
                let sequence = TEST_DIRECTORY_COUNTER.fetch_add(1, Ordering::Relaxed);
                let path = std::env::temp_dir().join(format!(
                    "quipclip-mcp-paths-test-{}-{sequence}",
                    std::process::id()
                ));
                match fs::create_dir(&path) {
                    Ok(()) => {
                        let directory = Self { path };
                        fs::create_dir_all(directory.path.join("root/sub")).unwrap();
                        fs::create_dir(directory.path.join("root-private")).unwrap();
                        for name in ["root/clip.mp4", "root/sub/inner.MOV", "root/cut.qcproj"] {
                            directory.write(name);
                        }
                        directory.write("root-private/secret.mp4");
                        return directory;
                    }
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(error) => panic!("could not create test directory: {error}"),
                }
            }
            panic!("could not create a unique test directory")
        }

        fn write(&self, name: &str) {
            fs::write(self.path.join(name), b"data").unwrap();
        }

        fn canonical(&self) -> PathBuf {
            fs::canonicalize(&self.path).unwrap()
        }

        fn root(&self) -> PathBuf {
            folder(text(&self.path.join("root")).as_str()).unwrap()
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn text(path: &Path) -> String {
        path.to_str().unwrap().to_owned()
    }

    fn listed(root: &Path, directory: &str) -> Vec<String> {
        list(root, directory, 0, MAX_LISTED).unwrap()["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["path"].as_str().unwrap().to_owned())
            .collect()
    }

    /// The extensions between the brackets of one constant of `dialog.ts`.
    fn dialog_extensions(constant: &str) -> Vec<&'static str> {
        let source = include_str!("../../../src/features/media/dialog.ts");
        let start = format!("export const {constant} = [");
        let (_, rest) = source.split_once(start.as_str()).unwrap();
        let (list, _) = rest.split_once(']').unwrap();
        list.split('"').skip(1).step_by(2).collect()
    }

    #[test]
    fn the_media_extensions_are_those_of_the_file_dialog() {
        assert_eq!(dialog_extensions("VIDEO_FILE_EXTENSIONS"), VIDEO_EXTENSIONS);
        assert_eq!(dialog_extensions("AUDIO_FILE_EXTENSIONS"), AUDIO_EXTENSIONS);
    }

    #[test]
    fn a_folder_is_canonical_and_exists_on_this_computer() {
        let directory = TestDirectory::new();
        let root = directory.path.join("root");
        assert_eq!(folder(&text(&root)), Some(fs::canonicalize(&root).unwrap()));
        assert_eq!(folder(&text(&root.join("clip.mp4"))), None);
        assert_eq!(folder(&text(&root.join("missing"))), None);
        for path in [
            "",
            "root",
            "..",
            "C:root",
            "\\\\server\\share",
            "\\\\?\\UNC\\server\\share",
            "\\\\.\\C:\\",
            "/\0",
        ] {
            assert_eq!(folder(path), None, "{path:?}");
        }
    }

    #[test]
    fn an_input_is_a_file_of_the_wanted_type_below_the_root() {
        let directory = TestDirectory::new();
        let root = directory.root();
        assert_eq!(
            input(&root, "clip.mp4", false),
            Some(text(&root.join("clip.mp4")))
        );
        assert_eq!(
            input(&root, "sub/inner.MOV", false),
            Some(text(&root.join("sub").join("inner.MOV")))
        );
        assert_eq!(
            input(&root, "cut.qcproj", true),
            Some(text(&root.join("cut.qcproj")))
        );
        assert_eq!(input(&root, "cut.qcproj", false), None);
        assert_eq!(input(&root, "clip.mp4", true), None);
    }

    #[test]
    fn an_input_refuses_each_text_that_is_no_plain_relative_path() {
        let directory = TestDirectory::new();
        let root = directory.root();
        directory.write("root/notes.txt");
        directory.write("root/.mp4");
        fs::create_dir(root.join("folder.mp4")).unwrap();
        let absolute = text(&root.join("clip.mp4"));
        for path in [
            "",
            ".",
            "..",
            "sub",
            "missing.mp4",
            "notes.txt",
            ".mp4",
            "folder.mp4",
            "clip.mp4/",
            "clip.mp4/clip.mp4",
            "./clip.mp4",
            "sub//inner.MOV",
            "sub/../clip.mp4",
            "../root-private/secret.mp4",
            "sub\\inner.MOV",
            "..\\root-private\\secret.mp4",
            "clip.mp4:other.mp4",
            "clip.mp4::$DATA",
            "C:clip.mp4",
            "C:/clip.mp4",
            "\\\\server\\share\\clip.mp4",
            "//server/share/clip.mp4",
            "clip.mp4\0",
            "cl\nip.mp4",
            absolute.as_str(),
        ] {
            assert_eq!(input(&root, path, false), None, "{path:?}");
        }
        assert_eq!(input(&root, &"a/".repeat(MAX_PATH_BYTES), false), None);
    }

    #[test]
    fn a_candidate_must_be_absolute_and_in_the_root() {
        let directory = TestDirectory::new();
        let root = directory.root();
        let clip = text(&root.join("clip.mp4"));
        let project = text(&root.join("cut.qcproj"));
        assert_eq!(checked_media_candidate(&root, &clip), Some(clip.clone()));
        assert_eq!(
            checked_project_candidate(&root, &project),
            Some(project.clone())
        );
        assert_eq!(checked_media_candidate(&root, &project), None);
        assert_eq!(checked_project_candidate(&root, &clip), None);

        // The name of this sibling starts with the name of the root.
        let sibling = directory.canonical().join("root-private");
        let secret = text(&sibling.join("secret.mp4"));
        assert!(Path::new(&secret).is_file());
        for candidate in [
            secret.as_str(),
            "clip.mp4",
            "\\\\server\\share\\clip.mp4",
            "\\\\?\\UNC\\server\\share\\clip.mp4",
            text(&root).as_str(),
            text(&root.join("missing.mp4")).as_str(),
            format!("{clip}/").as_str(),
            format!("{clip}/.").as_str(),
            format!("{clip}:other.mp4").as_str(),
            format!("{clip}\0").as_str(),
        ] {
            assert_eq!(
                checked_media_candidate(&root, candidate),
                None,
                "{candidate:?}"
            );
        }
    }

    #[test]
    fn a_parent_component_of_a_candidate_stays_in_the_root() {
        let directory = TestDirectory::new();
        let root = directory.root();
        // `Path::join` of a verbatim path of Windows would resolve the components.
        let candidate = |parts: &[&str]| {
            let separator = std::path::MAIN_SEPARATOR_STR;
            format!("{}{separator}{}", text(&root), parts.join(separator))
        };
        assert_eq!(
            checked_media_candidate(&root, &candidate(&["sub", "..", "clip.mp4"])),
            Some(text(&root.join("clip.mp4")))
        );
        for parts in [
            &["..", "root-private", "secret.mp4"][..],
            &["..", "root", "clip.mp4"],
            &["sub", "..", "..", "root-private", "secret.mp4"],
            &["missing", "..", "clip.mp4"],
            &["clip.mp4", "..", "clip.mp4"],
        ] {
            assert_eq!(
                checked_media_candidate(&root, &candidate(parts)),
                None,
                "{parts:?}"
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_short_form_of_a_system_folder_names_the_same_file() {
        assert_eq!(
            without_system_alias(Path::new("/tmp/a.mp4")),
            Path::new("/private/tmp/a.mp4")
        );
        for path in ["/tmpfile/a.mp4", "/Users/tmp/a.mp4", "/private/tmp/a.mp4"] {
            assert_eq!(without_system_alias(Path::new(path)), Path::new(path));
        }

        // The temporary folder of a user is below `/var`, which is a link.
        let directory = TestDirectory::new();
        let short = directory.path.join("root");
        let clip = Some(text(&directory.root().join("clip.mp4")));
        let candidate = text(&short.join("clip.mp4"));
        assert_eq!(checked_media_candidate(&directory.root(), &candidate), clip);
        assert_eq!(checked_media_candidate(&short, &candidate), clip);
        assert_eq!(input(&short, "clip.mp4", false), clip);
    }

    #[cfg(unix)]
    #[test]
    fn a_symbolic_link_is_refused_wherever_it_leads() {
        use std::os::unix::fs::symlink;
        let directory = TestDirectory::new();
        let root = directory.root();
        let outside = directory.canonical().join("root-private");
        symlink(outside.join("secret.mp4"), root.join("file.mp4")).unwrap();
        symlink(&outside, root.join("folder")).unwrap();
        symlink(root.join("clip.mp4"), root.join("inside.mp4")).unwrap();
        symlink(root.join("sub"), root.join("inside")).unwrap();
        for path in [
            "file.mp4",
            "folder/secret.mp4",
            "inside.mp4",
            "inside/inner.MOV",
        ] {
            assert_eq!(input(&root, path, false), None, "{path}");
            let candidate = text(&root.join(path));
            assert_eq!(checked_media_candidate(&root, &candidate), None, "{path}");
        }
        // The system would read this path beside the target of the link.
        let through = format!("{}/folder/../clip.mp4", text(&root));
        assert_eq!(checked_media_candidate(&root, &through), None);
        assert_eq!(list(&root, "folder", 0, 10), None);
        assert_eq!(listed(&root, ""), ["clip.mp4", "cut.qcproj", "sub"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_the_place_of_the_root_is_refused() {
        let directory = TestDirectory::new();
        let root = directory.root();
        assert!(input(&root, "clip.mp4", false).is_some());
        fs::rename(&root, directory.canonical().join("moved")).unwrap();
        std::os::unix::fs::symlink(directory.canonical().join("moved"), &root).unwrap();
        assert!(root.join("clip.mp4").is_file());
        assert_eq!(input(&root, "clip.mp4", false), None);
        assert_eq!(output(&root, "new.mp4", false), None);
        assert_eq!(list(&root, "", 0, 10), None);
    }

    #[test]
    fn a_file_with_a_second_hard_link_is_refused() {
        let directory = TestDirectory::new();
        let root = directory.root();
        let secret = directory.path.join("root-private/secret.mp4");
        fs::hard_link(secret, root.join("linked.mp4")).unwrap();
        assert_eq!(input(&root, "linked.mp4", false), None);
        let candidate = text(&root.join("linked.mp4"));
        assert_eq!(checked_media_candidate(&root, &candidate), None);
        assert_eq!(listed(&root, ""), ["clip.mp4", "cut.qcproj", "sub"]);
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_is_refused() {
        let directory = TestDirectory::new();
        let root = directory.root();
        let made = crate::procutil::command_without_console("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(directory.path.join("root").join("folder"))
            .arg(directory.path.join("root-private"))
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        assert!(root.join("folder").join("secret.mp4").is_file());
        assert_eq!(input(&root, "folder/secret.mp4", false), None);
        assert_eq!(list(&root, "folder", 0, 10), None);
        assert_eq!(listed(&root, ""), ["clip.mp4", "cut.qcproj", "sub"]);
    }

    #[cfg(windows)]
    #[test]
    fn a_plain_drive_path_names_the_file_of_the_verbatim_path() {
        let directory = TestDirectory::new();
        let root = directory.root();
        let clip = text(&root.join("clip.mp4"));
        let plain = clip.strip_prefix("\\\\?\\").unwrap();
        for candidate in [
            plain.to_owned(),
            plain.to_ascii_lowercase(),
            plain.replace('\\', "/"),
        ] {
            assert_eq!(
                checked_media_candidate(&root, &candidate).as_ref(),
                Some(&clip),
                "{candidate}"
            );
        }
        let device = format!("\\\\.\\{plain}");
        assert_eq!(checked_media_candidate(&root, &device), None);
    }

    #[test]
    fn an_output_is_a_new_name_with_the_extension_of_an_export_or_a_project() {
        let directory = TestDirectory::new();
        let root = directory.root();
        for name in ["a.mp4", "a.MOV", "a.mkv", "a.m4a", "a.mka", "剪辑 1.mp4"] {
            assert_eq!(
                output(&root, name, false),
                Some(text(&root.join(name))),
                "{name}"
            );
            assert_eq!(output(&root, name, true), None, "{name}");
        }
        assert_eq!(
            output(&root, "new.qcproj", true),
            Some(text(&root.join("new.qcproj")))
        );
        // An export writes none of these, and the first two are files that a client can open.
        for name in ["a.wav", "a.webm", "new.qcproj", "a.txt", "a"] {
            assert_eq!(output(&root, name, false), None, "{name}");
        }
    }

    #[test]
    fn an_output_refuses_each_text_that_is_no_plain_name() {
        let directory = TestDirectory::new();
        let root = directory.root();
        for name in [
            "",
            ".mp4",
            ".hidden.mp4",
            "sub/new.mp4",
            "../new.mp4",
            "/new.mp4",
            "sub\\new.mp4",
            "C:new.mp4",
            "new.txt:new.mp4",
            "new.mp4:stream",
            "new.mp4.",
            "new.mp4 ",
            "new\0.mp4",
            "new\n.mp4",
            "new?.mp4",
            "NUL.mp4",
            "com1.mp4",
            "new\u{202e}4pm.mov",
        ] {
            assert_eq!(output(&root, name, false), None, "{name:?}");
        }
        let long = format!("{}.mp4", "a".repeat(MAX_NAME_UNITS));
        assert_eq!(output(&root, &long, false), None);
    }

    #[test]
    fn an_output_never_takes_a_name_that_exists() {
        let directory = TestDirectory::new();
        let root = directory.root();
        fs::create_dir(root.join("folder.mp4")).unwrap();
        assert_eq!(output(&root, "clip.mp4", false), None);
        assert_eq!(output(&root, "folder.mp4", false), None);
        assert_eq!(output(&root, "cut.qcproj", true), None);
        #[cfg(unix)]
        {
            let missing = directory.canonical().join("root-private/new.mp4");
            std::os::unix::fs::symlink(missing, root.join("dangling.mp4")).unwrap();
            assert_eq!(output(&root, "dangling.mp4", false), None);
        }
    }

    #[test]
    fn the_names_of_windows_devices_are_known_on_each_system() {
        for name in [
            "con",
            "NUL.mp4",
            "nul.tar.mp4",
            "Aux .mp4",
            "COM1",
            "lpt9.mkv",
            "COM².mp4",
            "CONIN$",
        ] {
            assert!(is_windows_device(name), "{name}");
        }
        for name in ["concert.mp4", "COM.mp4", "COM10.mp4", "my nul.mp4", "é.mp4"] {
            assert!(!is_windows_device(name), "{name}");
        }
    }

    #[test]
    fn a_list_has_sorted_pages_of_relative_paths_and_no_other_file() {
        let directory = TestDirectory::new();
        let root = directory.root();
        for name in ["B.wav", "notes.txt", "._clip.mp4", ".hidden.mp4"] {
            directory.write(&format!("root/{name}"));
        }
        fs::create_dir(root.join(".git")).unwrap();
        assert_eq!(
            list(&root, "", 0, 3),
            Some(json!({
                "entries": [
                    { "path": "B.wav", "kind": "media" },
                    { "path": "clip.mp4", "kind": "media" },
                    { "path": "cut.qcproj", "kind": "project" },
                ],
                "nextOffset": 3,
            }))
        );
        assert_eq!(
            list(&root, "", 3, 3),
            Some(json!({
                "entries": [{ "path": "sub", "kind": "folder" }],
                "nextOffset": null,
            }))
        );
        assert_eq!(
            list(&root, "sub", 0, usize::MAX),
            Some(json!({
                "entries": [{ "path": "sub/inner.MOV", "kind": "media" }],
                "nextOffset": null,
            }))
        );
        assert_eq!(
            list(&root, "", usize::MAX, usize::MAX),
            Some(json!({ "entries": [], "nextOffset": null }))
        );
        // A client can send each path of a list back.
        assert!(input(&root, "sub/inner.MOV", false).is_some());
    }

    #[test]
    fn a_list_refuses_another_folder_and_a_scan_without_end() {
        let directory = TestDirectory::new();
        let root = directory.root();
        for path in [
            "..",
            "../root-private",
            "sub/..",
            "sub/",
            "/",
            ".",
            "sub\\..",
            "clip.mp4",
            "missing",
        ] {
            assert_eq!(list(&root, path, 0, 10), None, "{path:?}");
        }
        assert_eq!(list(&root, "", 0, 0), None);
        // The root of the test has three entries.
        assert!(list_within(&root, "", 0, 10, 3).is_some());
        assert_eq!(list_within(&root, "", 0, 10, 2), None);
    }

    #[test]
    fn a_page_has_a_largest_size() {
        let directory = TestDirectory::new();
        let root = directory.root();
        for index in 0..MAX_LISTED {
            directory.write(&format!("root/sub/{index:03}.mp3"));
        }
        let page = list(&root, "sub", 0, usize::MAX).unwrap();
        assert_eq!(page["entries"].as_array().unwrap().len(), MAX_LISTED);
        assert_eq!(page["nextOffset"], MAX_LISTED);
    }
}
