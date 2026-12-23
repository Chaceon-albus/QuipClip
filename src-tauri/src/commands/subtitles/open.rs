//! The command that opens a subtitle file (ADR 094, "The import").
//!
//! The page of the subtitle window calls [`open_subtitle_file`], and it sends no path. The command does
//! these steps. Step 1 runs in the async command, and the other steps run on one thread of the
//! blocking pool of the async runtime, never on the main thread:
//!
//! 1. It refuses a call on a target other than macOS and Windows with `unsupportedTarget`.
//! 2. It opens the open dialog of the system on the window that calls it
//!    ([`choose_with_system_dialog`]), for one file. The filter has the extensions `srt` and `json`.
//!    No path from the dialog is `canceled`, as the save has it (`commands::subtitles`, "The dialog").
//! 3. It reads the file ([`read_file`]). A file of more than [`MAX_FILE_BYTES`] bytes is refused, and
//!    the read stops one byte after that limit.
//! 4. It reads the cues in the format that the extension of the file gives
//!    (`speech::subtitle_file::read`).
//!
//! The answer has the name of the file and its cues. The command changes nothing: the page sends the
//! cues to the main window, which owns the results.

use super::dialog::choose_path;
use crate::speech;
use crate::speech::recognition::cues::Cue;
use crate::speech::subtitle_file::{self, ReadFault, SubtitleFormat};
use serde::Serialize;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use tauri::{Runtime, Window};
use tauri_plugin_dialog::DialogExt;

/// The most bytes of a file that the command reads (ADR 094): 64 MiB.
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// The name of the filter of the open dialog. The panel of macOS does not show it, and the dialog of
/// Windows does (see `filter_name` of the save).
const FILTER_NAME: &str = "SubRip, JSON";

/// The answer of [`open_subtitle_file`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenedSubtitles {
    /// The name of the file, for the text of the page. A part of the name that is not valid Unicode
    /// shows as U+FFFD.
    pub file_name: String,
    /// The cues of the file, at least one, with the times of the file.
    pub cues: Vec<Cue>,
}

/// The stable codes of a failed [`open_subtitle_file`] (ADR 011).
/// `src/features/speech/subtitles/types.ts` lists the same names in the same order, and its test
/// reads this enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum OpenSubtitleFileErrorCode {
    /// The target is neither macOS nor Windows (ADR 092, "Scope").
    UnsupportedTarget,
    /// The open dialog gave no path: the user canceled it, or the system could not show it.
    Canceled,
    /// The file could not be read. The diagnostic has the text of the error.
    ReadFailed,
    /// The file has more than [`MAX_FILE_BYTES`] bytes.
    FileTooLarge,
    /// The bytes of the file are not text in UTF-8, or in UTF-16 with a byte order mark.
    NotText,
    /// The file has the wrong shape, or its cues pass a limit. The diagnostic names the fault.
    InvalidFile,
    /// The JSON format has a later version. The diagnostic names the version.
    NewerVersion,
    /// The file has no cue with a text.
    NoSubtitles,
    /// The command could not complete in a way that has no code: its task stopped, or the open
    /// dialog gave an answer that is not a file path.
    CommandExecutionFailed,
}

/// A failed [`open_subtitle_file`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenSubtitleFileError {
    pub code: OpenSubtitleFileErrorCode,
    /// The untranslated diagnostic (ADR 011).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl From<OpenSubtitleFileErrorCode> for OpenSubtitleFileError {
    fn from(code: OpenSubtitleFileErrorCode) -> Self {
        Self { code, detail: None }
    }
}

impl From<ReadFault> for OpenSubtitleFileError {
    fn from(fault: ReadFault) -> Self {
        match fault {
            ReadFault::NotText => OpenSubtitleFileErrorCode::NotText.into(),
            ReadFault::Invalid(fault) => failure(OpenSubtitleFileErrorCode::InvalidFile, fault),
            ReadFault::NewerVersion(version) => failure(
                OpenSubtitleFileErrorCode::NewerVersion,
                format!("the version of the file is {version}"),
            ),
            ReadFault::NoSubtitles => OpenSubtitleFileErrorCode::NoSubtitles.into(),
        }
    }
}

fn failure(code: OpenSubtitleFileErrorCode, detail: String) -> OpenSubtitleFileError {
    OpenSubtitleFileError {
        code,
        detail: Some(detail),
    }
}

/// `unsupportedTarget` when `supported` is false: on each target other than macOS and Windows.
fn check_target(supported: bool) -> Result<(), OpenSubtitleFileError> {
    if supported {
        Ok(())
    } else {
        Err(OpenSubtitleFileErrorCode::UnsupportedTarget.into())
    }
}

/// Read the cues of a subtitle file that the user chooses in the open dialog of the system. See the
/// module comment for the steps.
///
/// # Errors
///
/// Each code of [`OpenSubtitleFileErrorCode`], as that enum describes it.
#[tauri::command]
pub async fn open_subtitle_file(window: Window) -> Result<OpenedSubtitles, OpenSubtitleFileError> {
    check_target(speech::SUPPORTED)?;
    tauri::async_runtime::spawn_blocking(move || {
        open_subtitle_file_with(
            || choose_with_system_dialog(&window),
            |path| read_file(path, MAX_FILE_BYTES),
        )
    })
    .await
    .map_err(|error| {
        failure(
            OpenSubtitleFileErrorCode::CommandExecutionFailed,
            error.to_string(),
        )
    })?
}

/// Steps 2 to 4 of the module comment. `choose` opens the open dialog and answers with the chosen
/// path, or with `None` when the dialog gave no path. `read` gives the bytes of the file at a path.
fn open_subtitle_file_with(
    choose: impl FnOnce() -> Result<Option<PathBuf>, OpenSubtitleFileError>,
    read: impl FnOnce(&Path) -> Result<Vec<u8>, OpenSubtitleFileError>,
) -> Result<OpenedSubtitles, OpenSubtitleFileError> {
    let Some(path) = choose()? else {
        return Err(OpenSubtitleFileErrorCode::Canceled.into());
    };
    let bytes = read(&path)?;
    let cues = subtitle_file::read(SubtitleFormat::of_file(&path), &bytes)?;
    Ok(OpenedSubtitles {
        file_name: path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        cues,
    })
}

/// Open the open dialog of the system on `window` for one file, and wait for the answer: the chosen
/// path, or `None` when the user canceled the dialog, the system could not show it, or the window is
/// gone. It blocks the thread that calls it, which must not be the main thread ([`choose_path`]).
fn choose_with_system_dialog<R: Runtime>(
    window: &Window<R>,
) -> Result<Option<PathBuf>, OpenSubtitleFileError> {
    let extensions = [SubtitleFormat::Srt, SubtitleFormat::Json].map(SubtitleFormat::extension);
    let dialog = window.dialog().file().add_filter(FILTER_NAME, &extensions);
    choose_path(window, dialog, |dialog, answer| dialog.pick_file(answer))
        .map_err(|detail| failure(OpenSubtitleFileErrorCode::CommandExecutionFailed, detail))
}

/// The bytes of the file at `path`. A file of more than `limit` bytes is refused, and no more than one
/// byte past that limit is read. A path that names something other than a file is refused before it is
/// opened, because the open of a named pipe can wait without an end.
fn read_file(path: &Path, limit: u64) -> Result<Vec<u8>, OpenSubtitleFileError> {
    let read_failed =
        |error: io::Error| failure(OpenSubtitleFileErrorCode::ReadFailed, error.to_string());
    if !std::fs::metadata(path).map_err(read_failed)?.is_file() {
        return Err(failure(
            OpenSubtitleFileErrorCode::ReadFailed,
            "the path does not name a file".to_owned(),
        ));
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(read_failed)?
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(read_failed)?;
    if bytes.len() as u64 > limit {
        return Err(failure(
            OpenSubtitleFileErrorCode::FileTooLarge,
            format!("the file has more than {limit} bytes"),
        ));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::export::tests::TestDirectory;
    use serde_json::json;
    use std::fs;

    const SUBRIP: &str = "1\r\n00:00:01,000 --> 00:00:02,000\r\nHello\r\n\r\n";
    const JSON: &str = r#"{"format":"quipclip-subtitles","version":1,"cues":[{"startMs":1000,"endMs":2000,"text":"Hello"}]}"#;

    /// Opens the file `name` with `bytes`, through a file on the disk.
    fn opened(name: &str, bytes: &[u8]) -> Result<OpenedSubtitles, OpenSubtitleFileError> {
        let directory = TestDirectory::new();
        let path = directory.path.join(name);
        fs::write(&path, bytes).unwrap();
        open_subtitle_file_with(
            || Ok(Some(path.clone())),
            |path| read_file(path, MAX_FILE_BYTES),
        )
    }

    fn code_of(name: &str, bytes: &[u8]) -> OpenSubtitleFileErrorCode {
        opened(name, bytes).unwrap_err().code
    }

    #[test]
    fn a_file_of_each_format_gives_its_name_and_its_cues() {
        for (name, text) in [
            ("a.srt", SUBRIP),
            ("a.json", JSON),
            ("a.JSON", JSON),
            // Each name with another extension is read as SubRip.
            ("a.txt", SUBRIP),
            ("json", SUBRIP),
        ] {
            assert_eq!(
                serde_json::to_value(opened(name, text.as_bytes()).unwrap()).unwrap(),
                json!({
                    "fileName": name,
                    "cues": [{ "startMs": 1_000, "endMs": 2_000, "text": "Hello" }],
                }),
                "{name}"
            );
        }
        // The extension decides, not the text of the file.
        assert_eq!(
            code_of("a.srt", JSON.as_bytes()),
            OpenSubtitleFileErrorCode::NoSubtitles
        );
        assert_eq!(
            code_of("a.json", SUBRIP.as_bytes()),
            OpenSubtitleFileErrorCode::InvalidFile
        );
    }

    #[test]
    fn each_fault_of_a_file_has_its_code_and_its_diagnostic() {
        assert_eq!(
            opened("a.srt", b"\xC0\xAF").unwrap_err(),
            OpenSubtitleFileErrorCode::NotText.into()
        );
        assert_eq!(
            opened("a.srt", b"").unwrap_err(),
            OpenSubtitleFileErrorCode::NoSubtitles.into()
        );
        assert_eq!(
            opened("a.json", br#"{"format":"quipclip-subtitles","version":2}"#).unwrap_err(),
            failure(
                OpenSubtitleFileErrorCode::NewerVersion,
                "the version of the file is 2".to_owned()
            )
        );
        let invalid = opened("a.json", b"{}").unwrap_err();
        assert_eq!(invalid.code, OpenSubtitleFileErrorCode::InvalidFile);
        assert!(invalid.detail.is_some_and(|detail| !detail.is_empty()));
    }

    #[test]
    fn no_path_from_the_dialog_is_canceled_and_reads_nothing() {
        let error =
            open_subtitle_file_with(|| Ok(None), |_| panic!("a cancel must not read")).unwrap_err();
        assert_eq!(
            serde_json::to_value(&error).unwrap(),
            json!({ "code": "canceled" })
        );
    }

    #[test]
    fn a_failed_dialog_ends_the_command_with_its_error() {
        let expected = failure(
            OpenSubtitleFileErrorCode::CommandExecutionFailed,
            "the open dialog gave no file path".to_owned(),
        );
        let error = open_subtitle_file_with(
            || Err(expected.clone()),
            |_| panic!("a failed dialog must not read"),
        )
        .unwrap_err();
        assert_eq!(error, expected);
    }

    #[test]
    fn a_file_one_byte_past_the_limit_is_refused() {
        let directory = TestDirectory::new();
        let path = directory.path.join("a.srt");
        fs::write(&path, b"12345").unwrap();
        assert_eq!(read_file(&path, 5).unwrap(), b"12345");
        assert_eq!(
            read_file(&path, 4).unwrap_err(),
            failure(
                OpenSubtitleFileErrorCode::FileTooLarge,
                "the file has more than 4 bytes".to_owned()
            )
        );
        assert_eq!(MAX_FILE_BYTES, 67_108_864);
    }

    #[test]
    fn a_file_that_cannot_be_read_and_a_folder_are_read_failed() {
        let directory = TestDirectory::new();
        for path in [directory.path.join("missing.srt"), directory.path.clone()] {
            let error = read_file(&path, 5).unwrap_err();
            assert_eq!(error.code, OpenSubtitleFileErrorCode::ReadFailed);
            assert!(error.detail.is_some_and(|detail| !detail.is_empty()));
        }
    }

    #[test]
    fn only_macos_and_windows_take_a_call() {
        assert_eq!(check_target(true), Ok(()));
        assert_eq!(
            check_target(false),
            Err(OpenSubtitleFileErrorCode::UnsupportedTarget.into())
        );
    }
}
