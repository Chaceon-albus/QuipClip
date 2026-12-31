//! The files and folders that an MCP client can name (ADR 121, ADR 122).
//!
//! A client gives the absolute path of each file and folder, and the permission of the user decides
//! what it can do there. No folder of the user limits the place, and no path has a default. Each
//! function here gives the path of one file or folder of this computer, or `None`. It never says why:
//! the reason could tell a client about files that it must not know.
//!
//! # The rules
//!
//! - The text is checked before the file system sees it. A path of another computer (`\\server\share`)
//!   makes Windows sign in there, so even a test of its existence is too late.
//! - Each component from the root of the disk on is read with no link followed. A symbolic link, a
//!   junction and each other reparse point are refused, wherever they lead. The links that macOS has in
//!   its root folder, such as `/tmp`, are the only exception ([`without_system_alias`]).
//! - A path can go from one volume to another, but each volume is a disk of this computer. A mapped
//!   drive of Windows and a mounted share of macOS are refused.
//! - A file with a second hard link is refused, because its other name can be the one that the user
//!   knows it by.
//! - The answer is the path of `fs::canonicalize`, as `commands::media` and `commands::project` give
//!   it. On Windows it is a verbatim path (`\\?\C:\...`).
//!
//! The answer is a path and not an open file, so another program of the user can still change the file
//! behind it. A writer must create its file with an operation that fails when the name exists.
//!
//! These functions wait for the disk. Call them off the async runtime.

use crate::fsutil::{is_local_volume, local_drive};
use serde_json::{json, Value};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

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

/// Count the same UTF-16 units in requests, directory entries and canonical paths.
pub(super) const MAX_PATH_UNITS: usize = 4096;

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

/// The canonical path of the media file, or of the project file with `project`, that a client names
/// with the absolute path `path`.
pub(crate) fn input(path: &str, project: bool) -> Option<String> {
    if !is_plain(path) {
        return None;
    }
    existing_file(path, project)
}

/// The canonical path of the media file that a project names with the absolute path `candidate`.
///
/// Another program can write a project, so the text can have a `.` or a `..`, which [`input`] refuses.
pub(crate) fn checked_media_candidate(candidate: &str) -> Option<String> {
    existing_file(candidate, false)
}

/// The path of a new export, or of a new project file with `project`, that a client names with the
/// absolute path `path`. Its folder must exist. A name that exists is refused, whatever has it.
pub(super) fn output(path: &str, project: bool) -> Option<String> {
    let extensions: &[&str] = if project {
        &PROJECT_EXTENSIONS
    } else {
        &EXPORT_EXTENSIONS
    };
    if !is_plain(path) {
        return None;
    }
    let path = Path::new(path);
    let name = last_name(path)?;
    if !is_new_name(name) || !has_extension(name, extensions) {
        return None;
    }
    let (folder, Kind::Folder) = resolve(path.parent()?)? else {
        return None;
    };
    let destination = folder.join(name);
    // The read follows no link, so a link with no target counts as a name that exists.
    match fs::symlink_metadata(&destination) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => canonical_text(&destination),
        _ => None,
    }
}

/// One page of the folders, media files and project files in the folder with the absolute path
/// `directory`. Each entry has its canonical path, and the entries are in the order of their names.
/// Files that [`input`] refuses, other files and hidden names are left out.
pub(super) fn list(directory: &str, offset: usize, limit: usize) -> Option<Value> {
    list_within(directory, offset, limit, MAX_SCANNED)
}

/// [`list`] with the scan limit `scanned`, so a test can use a small one.
fn list_within(directory: &str, offset: usize, limit: usize, scanned: usize) -> Option<Value> {
    // Clients often include a final separator when they name a directory. Keep the root intact.
    let plain = is_plain(directory)
        || directory
            .strip_suffix(std::path::is_separator)
            .is_some_and(|prefix| !prefix.ends_with(std::path::is_separator) && is_plain(prefix));
    if limit == 0 || !plain || !is_path_text(directory) {
        return None;
    }
    let (folder, Kind::Folder) = resolve(Path::new(directory))? else {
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
        let path = entry.path();
        // Every path in the answer must fit in the next request.
        let Some(text) = path.to_str().filter(|text| is_path_text(text)) else {
            continue;
        };
        let Some((entry_volume, entry_kind)) = inspect(&path) else {
            continue;
        };
        // A folder can be the root of another disk, as those of `/Volumes` are.
        if entry_volume != volume && !is_local_volume(&path) {
            continue;
        }
        let kind = match (entry_kind, file_kind) {
            (Kind::Folder, _) => "folder",
            (Kind::File, Some(kind)) => kind,
            (Kind::File, None) => continue,
        };
        found.push((text.to_owned(), kind));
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

/// The canonical path of the file with the absolute path `text`.
fn existing_file(text: &str, project: bool) -> Option<String> {
    // Unix would collapse a share-style prefix into the root of this computer.
    if text.starts_with("//") || !is_path_text(text) {
        return None;
    }
    let path = Path::new(text);
    let name = last_name(path)?;
    // `Path` drops a `/` or a `/.` at the end, which would make a file of a text that names none.
    if !text.ends_with(name) || !is_input_name(name, project) {
        return None;
    }
    let (path, Kind::File) = resolve(path)? else {
        return None;
    };
    // The short name of Windows for `clip.mp4x` can be `CLIP~1.MP4`, so the real name counts too.
    if !is_input_name(last_name(&path)?, project) {
        return None;
    }
    canonical_text(&path)
}

/// A verbatim prefix on Windows or the expansion of a system alias can lengthen the path.
fn canonical_text(path: &Path) -> Option<String> {
    path.to_str()
        .filter(|text| is_path_text(text))
        .map(str::to_owned)
}

fn last_name(path: &Path) -> Option<&str> {
    match path.components().next_back()? {
        Component::Normal(name) => name.to_str(),
        _ => None,
    }
}

/// The canonical path of the absolute path `path`, and what is there.
///
/// The first pass reads the text alone and refuses a `..` that leaves the root. In the second pass,
/// each name is a real folder of a disk of this computer before the next component applies. So a `..`
/// takes off a folder that is no link, the text of the path means the same as its place on the disk,
/// and nothing behind the folder of a share is read.
fn resolve(path: &Path) -> Option<(PathBuf, Kind)> {
    let path = without_system_alias(path);
    let root = local_root(&path)?;
    let rest = below(&path, &root)?;
    let mut depth = 0usize;
    for component in &rest {
        match component {
            Component::CurDir => {}
            Component::ParentDir => depth = depth.checked_sub(1)?,
            Component::Normal(name) if is_existing_name(name.to_str()?) => depth += 1,
            _ => return None,
        }
    }

    let root = canonical_root(&root)?;
    // The volume of the last entry. It always is a disk of this computer.
    let (mut volume, mut kind) = inspect(&root)?;
    let mut walked = root.clone();
    for component in rest {
        if kind != Kind::Folder {
            return None;
        }
        match component {
            Component::Normal(name) => {
                walked.push(name);
                let (found, next) = inspect(&walked)?;
                if found != volume && !is_local_volume(&walked) {
                    return None;
                }
                volume = found;
                kind = next;
            }
            Component::ParentDir => {
                walked.pop();
            }
            _ => {}
        }
    }

    // A link that another program put there after the walk leads to another place or depth.
    let canonical = fs::canonicalize(&walked).ok()?;
    let same = below(&canonical, &root)?.len() == depth && is_local_volume(&canonical);
    same.then_some((canonical, kind))
}

/// The root folder of `path`, or `None` for a path that is not absolute or that names a share or a
/// device of Windows. It reads the text alone.
fn local_root(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    match path.components().next()? {
        Component::RootDir => Some(PathBuf::from("/")),
        Component::Prefix(prefix) => {
            let letter = char::from(local_drive(prefix.kind())?);
            Some(PathBuf::from(format!("{letter}:\\")))
        }
        _ => None,
    }
}

/// The canonical path of the root folder `root`. A drive letter of Windows can stand for a folder of
/// another drive, so the path can have names. It can also stand for a share, so the test of the volume
/// comes before the first read, and again for the place that the read found.
fn canonical_root(root: &Path) -> Option<PathBuf> {
    if !is_local_volume(root) {
        return None;
    }
    let canonical = fs::canonicalize(root).ok()?;
    is_local_volume(&canonical).then_some(canonical)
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

/// True when each part of `path` behind the root is a name, so the text has no empty part, no `.` and
/// no `..`. The root alone is plain too. [`resolve`] tests the root itself.
fn is_plain(path: &str) -> bool {
    let rest = if cfg!(windows) {
        // The root is `C:\`, with or without `\\?\` in front.
        path.strip_prefix(r"\\?\").unwrap_or(path).get(3..)
    } else {
        path.strip_prefix('/')
    };
    is_path_text(path)
        && rest.is_some_and(|rest| {
            rest.is_empty() || rest.split(std::path::is_separator).all(is_existing_name)
        })
}

fn is_path_text(path: &str) -> bool {
    !path.is_empty()
        && path.encode_utf16().count() <= MAX_PATH_UNITS
        && !path.chars().any(char::is_control)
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

    /// Texts that name no file and no folder of this computer, on each system.
    const FOREIGN_PATHS: [&str; 13] = [
        "",
        "clip.mp4",
        "./clip.mp4",
        "../clip.mp4",
        "~/clip.mp4",
        "C:clip.mp4",
        "file:///clip.mp4",
        "\\\\server\\share\\clip.mp4",
        "//server/share/clip.mp4",
        "\\\\?\\UNC\\server\\share\\clip.mp4",
        "\\\\?\\Volume{0}\\clip.mp4",
        "\\\\.\\C:\\clip.mp4",
        "\\\\.\\pipe\\clip.mp4",
    ];

    /// The folders `root` and `other`, side by side, with files that a client can open.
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
                        fs::create_dir(directory.path.join("other")).unwrap();
                        for name in ["root/clip.mp4", "root/sub/inner.MOV", "root/cut.qcproj"] {
                            directory.write(name);
                        }
                        directory.write("other/second.mp4");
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

        /// The canonical path of the folder `name`.
        fn folder(&self, name: &str) -> PathBuf {
            fs::canonicalize(self.path.join(name)).unwrap()
        }

        fn root(&self) -> PathBuf {
            self.folder("root")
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

    /// The text of `rest` in `folder`, with the separator of the system for each `/`. `Path::join` of a
    /// verbatim path of Windows would resolve a `.` and a `..`.
    fn at(folder: &Path, rest: &str) -> String {
        let separator = std::path::MAIN_SEPARATOR_STR;
        format!(
            "{}{separator}{}",
            text(folder),
            rest.replace('/', separator)
        )
    }

    /// The names that a list of `folder` has.
    fn listed(folder: &Path) -> Vec<String> {
        list(&text(folder), 0, MAX_LISTED).unwrap()["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| {
                let path = Path::new(entry["path"].as_str().unwrap());
                assert_eq!(path.parent(), Some(folder));
                last_name(path).unwrap().to_owned()
            })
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
    fn an_input_is_a_file_of_the_wanted_type_in_any_folder() {
        let directory = TestDirectory::new();
        let root = directory.root();
        for path in [
            at(&root, "clip.mp4"),
            at(&root, "sub/inner.MOV"),
            at(&directory.folder("other"), "second.mp4"),
        ] {
            assert_eq!(input(&path, false).as_ref(), Some(&path));
            assert_eq!(checked_media_candidate(&path).as_ref(), Some(&path));
            assert_eq!(input(&path, true), None, "{path}");
        }
        let project = at(&root, "cut.qcproj");
        assert_eq!(input(&project, true).as_ref(), Some(&project));
        assert_eq!(input(&project, false), None);
        assert_eq!(checked_media_candidate(&project), None);
    }

    #[test]
    fn a_canonical_path_must_still_fit_in_a_request() {
        let prefix = "C:\\";
        let text = format!(
            "{prefix}{}🎬",
            "剪".repeat(MAX_PATH_UNITS - prefix.len() - 2)
        );
        assert_eq!(
            canonical_text(Path::new(&text)).as_deref(),
            Some(text.as_str())
        );
        assert!(canonical_text(Path::new(&format!(r"\\?\{text}"))).is_none());
    }

    #[test]
    fn a_path_must_be_absolute_and_of_this_computer() {
        for path in FOREIGN_PATHS {
            assert_eq!(input(path, false), None, "{path:?}");
            assert_eq!(output(path, false), None, "{path:?}");
            assert_eq!(list(path, 0, 10), None, "{path:?}");
            assert_eq!(checked_media_candidate(path), None, "{path:?}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_share_name_in_a_project_cannot_select_an_existing_local_file() {
        let directory = TestDirectory::new();
        let clip = at(&directory.root(), "clip.mp4");
        assert!(Path::new(&clip).is_file());
        assert_eq!(checked_media_candidate(&format!("/{clip}")), None);
    }

    #[test]
    fn an_input_refuses_each_text_that_names_no_media_file() {
        let directory = TestDirectory::new();
        let root = directory.root();
        directory.write("root/notes.txt");
        directory.write("root/.mp4");
        fs::create_dir(root.join("folder.mp4")).unwrap();
        for rest in [
            "",
            "sub",
            "missing.mp4",
            "missing/clip.mp4",
            "notes.txt",
            ".mp4",
            "folder.mp4",
            "clip.mp4/",
            "clip.mp4/.",
            "clip.mp4/clip.mp4",
            "clip.mp4:other.mp4",
            "clip.mp4::$DATA",
            "clip.mp4\0",
            "cl\nip.mp4",
        ] {
            let path = at(&root, rest);
            assert_eq!(input(&path, false), None, "{path:?}");
            assert_eq!(checked_media_candidate(&path), None, "{path:?}");
        }
        assert_eq!(input(&text(&root), false), None);
        let long = format!("{}clip.mp4", "sub/../".repeat(MAX_PATH_UNITS / 7));
        assert_eq!(checked_media_candidate(&at(&root, &long)), None);
        #[cfg(unix)]
        assert_eq!(input(&at(&root, "sub\\inner.MOV"), false), None);
    }

    #[test]
    fn only_a_project_can_name_a_file_with_a_parent_component() {
        let directory = TestDirectory::new();
        let root = directory.root();
        let clip = at(&root, "clip.mp4");
        let second = at(&directory.folder("other"), "second.mp4");
        for (rest, wanted) in [
            ("sub/../clip.mp4", Some(&clip)),
            ("../other/second.mp4", Some(&second)),
            ("sub/../../other/second.mp4", Some(&second)),
            // The system would refuse these two, or read them as the file.
            ("missing/../clip.mp4", None),
            ("clip.mp4/../clip.mp4", None),
        ] {
            let path = at(&root, rest);
            assert_eq!(checked_media_candidate(&path).as_ref(), wanted, "{rest}");
            assert_eq!(input(&path, false), None, "{rest}");
        }
        assert_eq!(input(&at(&root, "sub//inner.MOV"), false), None);
        assert_eq!(input(&at(&root, "./clip.mp4"), false), None);

        // One `..` too many. The system would stay in the root folder.
        let depth = root.components().count();
        let names: Vec<&str> = root
            .components()
            .filter_map(|component| match component {
                Component::Normal(name) => name.to_str(),
                _ => None,
            })
            .collect();
        let over = format!("{}{}/clip.mp4", "../".repeat(depth + 1), names.join("/"));
        assert_eq!(checked_media_candidate(&at(&root, &over)), None);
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
        let root = directory.root();
        let clip = Some(at(&root, "clip.mp4"));
        assert_eq!(input(&at(&short, "clip.mp4"), false), clip);
        assert_eq!(checked_media_candidate(&at(&short, "clip.mp4")), clip);
        assert_eq!(
            output(&at(&short, "new.mp4"), false),
            Some(at(&root, "new.mp4"))
        );
        assert_eq!(list(&text(&short), 0, 10), list(&text(&root), 0, 10));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_path_can_go_to_another_disk_of_this_computer() {
        // `/Users` is on the data volume, and its parent is on the volume of the system.
        let page = list("/", 0, MAX_LISTED).unwrap();
        let users = json!({ "path": "/Users", "kind": "folder" });
        assert!(page["entries"].as_array().unwrap().contains(&users));
        assert_eq!(
            resolve(Path::new("/Users")),
            Some((PathBuf::from("/Users"), Kind::Folder))
        );
        assert!(is_local_volume(Path::new("/")));
        assert!(!is_local_volume(Path::new("/missing/folder")));
    }

    #[cfg(unix)]
    #[test]
    fn a_symbolic_link_is_refused_wherever_it_leads() {
        use std::os::unix::fs::symlink;
        let directory = TestDirectory::new();
        let root = directory.root();
        let other = directory.folder("other");
        symlink(other.join("second.mp4"), root.join("file.mp4")).unwrap();
        symlink(&other, root.join("folder")).unwrap();
        symlink(root.join("clip.mp4"), root.join("inside.mp4")).unwrap();
        symlink(root.join("sub"), root.join("inside")).unwrap();
        for rest in [
            "file.mp4",
            "folder/second.mp4",
            "inside.mp4",
            "inside/inner.MOV",
        ] {
            let path = at(&root, rest);
            assert!(Path::new(&path).is_file(), "{rest}");
            assert_eq!(input(&path, false), None, "{rest}");
            assert_eq!(checked_media_candidate(&path), None, "{rest}");
        }
        // The system would read this path beside the target of the link.
        let through = at(&root, "folder/../clip.mp4");
        assert_eq!(checked_media_candidate(&through), None);
        assert_eq!(output(&at(&root, "folder/new.mp4"), false), None);
        assert_eq!(list(&at(&root, "folder"), 0, 10), None);
        assert_eq!(listed(&root), ["clip.mp4", "cut.qcproj", "sub"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_the_place_of_a_parent_folder_is_refused() {
        let directory = TestDirectory::new();
        let root = directory.root();
        let clip = at(&root, "clip.mp4");
        let inner = at(&root, "sub/inner.MOV");
        assert!(input(&clip, false).is_some());
        let moved = directory.folder("other").join("moved");
        fs::rename(&root, &moved).unwrap();
        std::os::unix::fs::symlink(&moved, &root).unwrap();
        assert!(Path::new(&clip).is_file());
        assert_eq!(input(&clip, false), None);
        assert_eq!(input(&inner, false), None);
        assert_eq!(output(&at(&root, "new.mp4"), false), None);
        assert_eq!(output(&at(&root, "sub/new.mp4"), false), None);
        assert_eq!(list(&text(&root), 0, 10), None);
        assert_eq!(list(&at(&root, "sub"), 0, 10), None);
    }

    #[test]
    fn a_file_with_a_second_hard_link_is_refused() {
        let directory = TestDirectory::new();
        let root = directory.root();
        let second = directory.path.join("other/second.mp4");
        fs::hard_link(second, root.join("linked.mp4")).unwrap();
        let linked = at(&root, "linked.mp4");
        assert_eq!(input(&linked, false), None);
        assert_eq!(checked_media_candidate(&linked), None);
        assert_eq!(listed(&root), ["clip.mp4", "cut.qcproj", "sub"]);
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_is_refused() {
        let directory = TestDirectory::new();
        let root = directory.root();
        let made = crate::procutil::command_without_console("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(directory.path.join("root").join("folder"))
            .arg(directory.path.join("other"))
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        assert!(root.join("folder").join("second.mp4").is_file());
        assert_eq!(input(&at(&root, "folder/second.mp4"), false), None);
        assert_eq!(output(&at(&root, "folder/new.mp4"), false), None);
        assert_eq!(list(&at(&root, "folder"), 0, 10), None);
        assert_eq!(listed(&root), ["clip.mp4", "cut.qcproj", "sub"]);
    }

    #[cfg(windows)]
    #[test]
    fn a_plain_drive_path_names_the_file_of_the_verbatim_path() {
        let directory = TestDirectory::new();
        let root = directory.root();
        let clip = at(&root, "clip.mp4");
        let plain = clip.strip_prefix("\\\\?\\").unwrap();
        for path in [
            plain.to_owned(),
            plain.to_ascii_lowercase(),
            plain.replace('\\', "/"),
        ] {
            assert_eq!(input(&path, false).as_ref(), Some(&clip), "{path}");
            assert_eq!(checked_media_candidate(&path).as_ref(), Some(&clip));
        }
        let plain_root = text(&root).strip_prefix("\\\\?\\").unwrap().to_owned();
        assert_eq!(
            output(&at(Path::new(&plain_root), "new.mp4"), false),
            Some(at(&root, "new.mp4"))
        );
        assert_eq!(list(&plain_root, 0, 10), list(&text(&root), 0, 10));
        // A path with no drive, and the path of a device.
        assert_eq!(input(&plain[2..], false), None);
        assert_eq!(input(&format!("\\\\.\\{plain}"), false), None);

        assert!(is_local_volume(&root));
        assert!(!is_local_volume(Path::new("\\\\server\\share\\")));
        assert!(!is_local_volume(Path::new("\\\\?\\UNC\\server\\share\\")));
    }

    #[test]
    fn an_output_is_a_new_name_with_the_extension_of_an_export_or_a_project() {
        let directory = TestDirectory::new();
        let root = directory.root();
        for name in [
            "a.mp4",
            "a.MOV",
            "a.mkv",
            "a.m4a",
            "a.mka",
            "剪辑 1.mp4",
            "sub/a.mp4",
        ] {
            let path = at(&root, name);
            assert_eq!(output(&path, false).as_ref(), Some(&path));
            assert_eq!(output(&path, true), None, "{name}");
        }
        let project = at(&directory.folder("other"), "new.qcproj");
        assert_eq!(output(&project, true).as_ref(), Some(&project));
        // An export writes none of these, and the first two are files that a client can open.
        for name in ["a.wav", "a.webm", "new.qcproj", "a.txt", "a"] {
            assert_eq!(output(&at(&root, name), false), None, "{name}");
        }
        // The answer alone creates nothing.
        assert_eq!(listed(&root), ["clip.mp4", "cut.qcproj", "sub"]);
    }

    #[test]
    fn an_output_needs_a_folder_that_exists_and_a_plain_name() {
        let directory = TestDirectory::new();
        let root = directory.root();
        for rest in [
            "",
            ".mp4",
            ".hidden.mp4",
            "missing/new.mp4",
            "clip.mp4/new.mp4",
            "../new.mp4",
            "sub/../new.mp4",
            "./new.mp4",
            "/new.mp4",
            "new.mp4/",
            "new.mp4/.",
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
            assert_eq!(output(&at(&root, rest), false), None, "{rest:?}");
        }
        let long = format!("{}.mp4", "a".repeat(MAX_NAME_UNITS));
        assert_eq!(output(&at(&root, &long), false), None);
        #[cfg(unix)]
        assert_eq!(output(&at(&root, "sub\\new.mp4"), false), None);
    }

    #[test]
    fn an_output_never_takes_a_name_that_exists() {
        let directory = TestDirectory::new();
        let root = directory.root();
        fs::create_dir(root.join("folder.mp4")).unwrap();
        assert_eq!(output(&at(&root, "clip.mp4"), false), None);
        assert_eq!(output(&at(&root, "folder.mp4"), false), None);
        assert_eq!(output(&at(&root, "cut.qcproj"), true), None);
        #[cfg(unix)]
        {
            let missing = directory.folder("other").join("new.mp4");
            std::os::unix::fs::symlink(missing, root.join("dangling.mp4")).unwrap();
            assert_eq!(output(&at(&root, "dangling.mp4"), false), None);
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
    fn a_list_has_sorted_pages_of_absolute_paths_and_no_other_file() {
        let directory = TestDirectory::new();
        let root = directory.root();
        for name in ["B.wav", "notes.txt", "._clip.mp4", ".hidden.mp4"] {
            directory.write(&format!("root/{name}"));
        }
        fs::create_dir(root.join(".git")).unwrap();
        let folder = text(&root);
        assert_eq!(
            list(&folder, 0, 3),
            Some(json!({
                "entries": [
                    { "path": at(&root, "B.wav"), "kind": "media" },
                    { "path": at(&root, "clip.mp4"), "kind": "media" },
                    { "path": at(&root, "cut.qcproj"), "kind": "project" },
                ],
                "nextOffset": 3,
            }))
        );
        let sub = at(&root, "sub");
        assert_eq!(
            list(&folder, 3, 3),
            Some(json!({
                "entries": [{ "path": sub, "kind": "folder" }],
                "nextOffset": null,
            }))
        );
        // A client can send each path of a list back.
        let inner = at(&root, "sub/inner.MOV");
        assert_eq!(
            list(&sub, 0, usize::MAX),
            Some(json!({
                "entries": [{ "path": inner, "kind": "media" }],
                "nextOffset": null,
            }))
        );
        assert_eq!(input(&inner, false), Some(inner));
        assert_eq!(
            list(&folder, usize::MAX, usize::MAX),
            Some(json!({ "entries": [], "nextOffset": null }))
        );
    }

    #[test]
    fn a_list_refuses_each_text_that_names_no_folder_and_a_scan_without_end() {
        let directory = TestDirectory::new();
        let root = directory.root();
        let sub = list(&at(&root, "sub"), 0, 10).unwrap();
        assert_eq!(list(&at(&root, "sub/"), 0, 10), Some(sub));
        for rest in [
            "..", "../other", "sub/..", "sub//", ".", "clip.mp4", "missing",
        ] {
            assert_eq!(list(&at(&root, rest), 0, 10), None, "{rest:?}");
        }
        let folder = text(&root);
        assert_eq!(list(&folder, 0, 0), None);
        // The folder of the test has three entries.
        assert!(list_within(&folder, 0, 10, 3).is_some());
        assert_eq!(list_within(&folder, 0, 10, 2), None);
    }

    #[test]
    fn a_page_has_a_largest_size() {
        let directory = TestDirectory::new();
        for index in 0..MAX_LISTED {
            directory.write(&format!("root/sub/{index:03}.mp3"));
        }
        let page = list(&at(&directory.root(), "sub"), 0, usize::MAX).unwrap();
        assert_eq!(page["entries"].as_array().unwrap().len(), MAX_LISTED);
        assert_eq!(page["nextOffset"], MAX_LISTED);
    }
}
