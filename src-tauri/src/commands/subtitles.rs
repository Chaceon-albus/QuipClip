//! The Save Subtitles command (ADR 085, "Save Subtitles…"): write the cues of the result of a
//! recognition as one SubRip (`.srt`) file.
//!
//! The page sends the cues of the result and a suggested file name. It never sends a path.
//! [`save_subtitles`] does these steps. Step 1 runs in the async command, and steps 2 to 6 run on
//! one thread of the blocking pool of the async runtime, never on the main thread:
//!
//! 1. It refuses each request on a target other than macOS and Windows with `unsupportedTarget`,
//!    before it reads the request.
//! 2. It decodes the request, in which the request and each cue must be a JSON object, and checks
//!    it ([`check_request`]). A refusal is `invalidRequest`, with the fault as its diagnostic
//!    (ADR 011), and no dialog opens.
//! 3. It makes the text of the file ([`subrip_text`]).
//! 4. It opens the save dialog of the system ([`choose_with_system_dialog`]), with the filter
//!    SubRip (`*.srt`) and the suggested name. On Windows, the dialog gets a name that Windows takes
//!    ([`offered_name`]). No path from the dialog is `canceled` (see "The dialog").
//! 5. It adds `.srt` to a chosen name that does not end with `.srt` in any letter case
//!    ([`with_subrip_extension`]).
//! 6. It writes the file with [`fsutil::write_bytes_atomically`] (ADR 015), so a failure leaves
//!    the file that was there before ([`write_error`]).
//!
//! # The times
//!
//! The times of a cue are integers of milliseconds, as the result of the page holds them, and as
//! the cues of a recognition are made (`speech::recognition::cues`). A time is at most
//! 2^53 − 1 ms ([`MAX_TIME_MS`]), the largest safe integer of JavaScript. So no time is rounded,
//! and no time can be other than finite. A negative time or a time that is not an integer fails
//! the decode of the request.
//!
//! # The dialog
//!
//! `blocking_save_file` of the dialog plugin asks the main thread to build the panel, and then
//! waits for the answer on the thread that calls it. So that thread must not be the main thread,
//! and it is not: the command runs the steps with `spawn_blocking`. On macOS the panel is a
//! sheet of the main window, because the dialog has that window as its parent, as the save
//! dialogs that the page opens through the plugin have. The sheet stops the input to the window
//! and not the event loop, so the application menu still works while it shows. The page counts
//! the call of this command as an open file dialog (`trackSystemFileDialog`), so the items of
//! that menu that send their action to the main page do nothing until the command ends. Quit and
//! Settings… do not send their action to the page, so that rule does not apply to them.
//!
//! On Windows the dialog is a modal dialog that the main window owns, so the main window takes no
//! input while it shows. The dialog adds `.srt`, the first extension of the filter, to a typed name
//! that has no extension of a known type: a test gave `clip.srt` for `clip` and `clip.final.srt` for
//! `clip.final`. It leaves a name such as `clip.txt` as it is, and step 5 then adds `.srt`.
//!
//! A reload of the main page while the sheet shows gives a page that does not count this call,
//! and the save dialogs that the page opens for Save As, Export Frame and the output path of the
//! export act the same on a reload, so a change of that rule belongs to all of them.
//!
//! The plugin gives `None` when the user cancels the panel, and also when the system could not
//! show the panel: `rfd`, which the plugin uses, gives a path only for the response OK, and `None`
//! for each other response. So the command cannot tell the two apart, and both give `canceled`.
//! The save dialogs that the page opens have the same limit, because the `save` command of the
//! plugin calls the same `blocking_save_file`.
//!
//! The filter of the dialog lists the extension `srt`. Step 5 does not depend on what the panel of
//! the system does with a typed name that has another extension.
//!
//! # An exit during the write
//!
//! An exit does not wait for step 6, as it does not wait for the write of `save_project` or of
//! the settings file, and at the chosen path `fsutil` leaves either the old file or the new one. Its
//! temporary file can stay in the same folder.

use super::audio_job::parse_object;
use crate::fsutil;
use crate::speech;
use crate::speech::json::Object;
use crate::speech::recognition::cues::MAX_TIME_MS;
use serde::{Deserialize, Deserializer, Serialize};
use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};
use tauri::{Runtime, Window};
use tauri_plugin_dialog::DialogExt;

/// The most cues of one request (ADR 085).
pub const MAX_CUES: usize = 100_000;

/// The most characters (Unicode scalar values) of the text of one cue (ADR 085).
pub const MAX_TEXT_CHARS: usize = 1_000;

/// The most characters of the suggested name. It is a bound of the size of the request, as the
/// page makes it (`fileName.ts`), not a bound of a file system.
pub const MAX_SUGGESTED_NAME_CHARS: usize = 1_000;

/// The extension of a SubRip file, without its dot.
const SUBRIP_EXTENSION: &str = "srt";

/// The name of the one filter of the save dialog. The panel of macOS does not show it: it reads
/// only the extensions of a filter. The dialog of Windows shows it in its list of file types.
const SUBRIP_FILTER_NAME: &str = "SubRip";

/// The characters that a file name of Windows cannot hold, except for `/` and the control
/// characters, which [`check_suggested_name`] refuses on each target.
const WINDOWS_REFUSED_CHARACTERS: [char; 8] = ['\\', ':', '*', '?', '"', '<', '>', '|'];

/// One cue of the request, as the result of the page holds it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubtitleCue {
    /// The start, in whole milliseconds from the first sample of the audio of the export.
    pub start_ms: u64,
    /// The end, in whole milliseconds. It must be after the start.
    pub end_ms: u64,
    /// The text. A line feed starts a new line of the cue.
    pub text: String,
}

/// The request of [`save_subtitles`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveSubtitlesRequest {
    /// The cues, in the order of their starts.
    #[serde(deserialize_with = "cue_objects")]
    pub cues: Vec<SubtitleCue>,
    /// The name that the save dialog offers, or `None` for no name. It is a file name, not a
    /// path. A request with no such field has no name.
    pub suggested_name: Option<String>,
}

/// Read the cues, each one from a JSON object only: the derived reader of serde also takes a cue
/// from an array of its fields in their order.
fn cue_objects<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<SubtitleCue>, D::Error> {
    let cues = Vec::<Object<SubtitleCue>>::deserialize(deserializer)?;
    Ok(cues.into_iter().map(|Object(cue)| cue).collect())
}

/// The answer of [`save_subtitles`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedSubtitles {
    /// The path of the file that the command wrote, for the text of the page. A part of the path
    /// that is not valid Unicode shows as U+FFFD.
    pub path: String,
}

/// The stable codes of a failed [`save_subtitles`] (ADR 011).
/// `src/features/speech/subtitles/types.ts` lists the same names in the same order, and its test
/// reads this enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SubtitlesErrorCode {
    /// The target is neither macOS nor Windows (ADR 092, "Scope").
    UnsupportedTarget,
    /// The request has the wrong shape, or it fails a rule of [`check_request`]. The diagnostic
    /// names the fault.
    InvalidRequest,
    /// The save dialog gave no path: the user canceled it, or the system could not show it. The
    /// dialog plugin does not tell the two apart (see the module comment).
    Canceled,
    /// The write was refused for a lack of permission: `fsutil` refuses a read-only destination
    /// (ADR 015), or the system refused the access.
    PermissionDenied,
    /// Another failure of the write.
    WriteFailed,
    /// The command could not complete in a way that has no code: its task stopped, or the save
    /// dialog gave an answer that is not a file path.
    CommandExecutionFailed,
}

/// A failed [`save_subtitles`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtitlesError {
    pub code: SubtitlesErrorCode,
    /// The untranslated diagnostic (ADR 011).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

fn refusal(code: SubtitlesErrorCode) -> SubtitlesError {
    SubtitlesError { code, detail: None }
}

fn invalid_request(detail: String) -> SubtitlesError {
    SubtitlesError {
        code: SubtitlesErrorCode::InvalidRequest,
        detail: Some(detail),
    }
}

/// `unsupportedTarget` when `supported` is false: on each target other than macOS and Windows.
fn check_target(supported: bool) -> Result<(), SubtitlesError> {
    if supported {
        Ok(())
    } else {
        Err(refusal(SubtitlesErrorCode::UnsupportedTarget))
    }
}

/// Write the cues of the request as one SubRip file at a path that the user chooses in the save
/// dialog of the system. See the module comment for the steps.
///
/// # Errors
///
/// `unsupportedTarget`, `invalidRequest`, `canceled`, `permissionDenied`, `writeFailed` and
/// `commandExecutionFailed`, as [`SubtitlesErrorCode`] describes them.
#[tauri::command]
pub async fn save_subtitles(
    window: Window,
    request: Option<serde_json::Value>,
) -> Result<SavedSubtitles, SubtitlesError> {
    check_target(speech::SUPPORTED)?;
    tauri::async_runtime::spawn_blocking(move || {
        save_subtitles_with(
            request,
            |suggested_name| choose_with_system_dialog(&window, suggested_name),
            fsutil::write_bytes_atomically,
        )
    })
    .await
    .map_err(|error| SubtitlesError {
        code: SubtitlesErrorCode::CommandExecutionFailed,
        detail: Some(error.to_string()),
    })?
}

/// Steps 2 to 6 of the module comment. `choose` opens the save dialog with the suggested name and
/// answers with the chosen path, or with `None` when the dialog gave no path, which is `canceled`
/// ([`choose_with_system_dialog`] in the application). `write` writes the bytes at the path
/// ([`fsutil::write_bytes_atomically`] in the application).
fn save_subtitles_with(
    request: Option<serde_json::Value>,
    choose: impl FnOnce(Option<&str>) -> Result<Option<PathBuf>, SubtitlesError>,
    write: impl FnOnce(&Path, &[u8]) -> io::Result<()>,
) -> Result<SavedSubtitles, SubtitlesError> {
    let request: SaveSubtitlesRequest = parse_object(request).map_err(invalid_request)?;
    check_request(&request).map_err(invalid_request)?;
    let text = subrip_text(&request.cues);
    let Some(chosen) = choose(request.suggested_name.as_deref())? else {
        return Err(refusal(SubtitlesErrorCode::Canceled));
    };
    let path = with_subrip_extension(chosen);
    write(&path, text.as_bytes()).map_err(write_error)?;
    Ok(SavedSubtitles {
        path: path.to_string_lossy().into_owned(),
    })
}

/// The name that the save dialog offers for the suggested `name`, or `None` for no name.
///
/// On macOS, that is `name`. With `windows`, each character that a file name of Windows cannot hold
/// becomes `_`, and the spaces and the full stops at the end go. The proposed name of an export
/// follows the same rule for the name of a segment (`segmentFileName.ts`, ADR 067). A video or a
/// project that Windows holds has such a name already. But the name can come from the proposed path
/// of a project from another system (ADR 073). The dialog opens with each name, and it refuses a
/// name with one of these characters only when the user saves.
///
/// A name that Windows reserves, such as `CON.srt`, and a name that is too long stay as they are.
/// The dialog names the fault, and the user can change the name there.
fn offered_name(name: &str, windows: bool) -> Option<String> {
    if !windows {
        return Some(name.to_owned());
    }
    let name = name.replace(WINDOWS_REFUSED_CHARACTERS, "_");
    let name = name.trim_end_matches([' ', '.']);
    (!name.is_empty()).then(|| name.to_owned())
}

/// Open the save dialog of the system on `window`, with the filter SubRip and the name that
/// [`offered_name`] makes from `suggested_name`, and wait for the answer: the chosen path, or
/// `None` when the user canceled the dialog or the system could not show it. It blocks the thread
/// that calls it, which must not be the main thread (see the module comment).
fn choose_with_system_dialog<R: Runtime>(
    window: &Window<R>,
    suggested_name: Option<&str>,
) -> Result<Option<PathBuf>, SubtitlesError> {
    let mut dialog = window
        .dialog()
        .file()
        .set_parent(window)
        .add_filter(SUBRIP_FILTER_NAME, &[SUBRIP_EXTENSION]);
    if let Some(name) = suggested_name.and_then(|name| offered_name(name, cfg!(windows))) {
        dialog = dialog.set_file_name(name);
    }
    match dialog.blocking_save_file() {
        None => Ok(None),
        Some(chosen) => chosen
            .into_path()
            .map(Some)
            .map_err(|error| SubtitlesError {
                code: SubtitlesErrorCode::CommandExecutionFailed,
                detail: Some(format!("the save dialog gave no file path: {error}")),
            }),
    }
}

/// The rules of a request (ADR 085). The answer names the first fault, for the diagnostic of
/// `invalidRequest`:
///
/// - more than [`MAX_CUES`] cues;
/// - a time later than [`MAX_TIME_MS`];
/// - a cue that does not end after its start;
/// - a cue that starts before the end of the cue before it;
/// - a text of more than [`MAX_TEXT_CHARS`] characters, or with a control character other than a
///   line feed;
/// - a suggested name that is empty, that is `.` or `..`, that has more than
///   [`MAX_SUGGESTED_NAME_CHARS`] characters, or that holds a `/` or a control character.
///
/// A negative time and a time that is not an integer fail the decode of the request before this
/// check.
fn check_request(request: &SaveSubtitlesRequest) -> Result<(), String> {
    if request.cues.len() > MAX_CUES {
        return Err(format!(
            "the request has {} cues, more than {MAX_CUES}",
            request.cues.len()
        ));
    }
    let mut previous_end: Option<u64> = None;
    for (index, cue) in request.cues.iter().enumerate() {
        let number = index + 1;
        if cue.start_ms > MAX_TIME_MS || cue.end_ms > MAX_TIME_MS {
            return Err(format!(
                "a time of cue {number} is later than {MAX_TIME_MS} ms"
            ));
        }
        if cue.end_ms <= cue.start_ms {
            return Err(format!("cue {number} does not end after its start"));
        }
        if previous_end.is_some_and(|end| cue.start_ms < end) {
            return Err(format!(
                "cue {number} starts before the end of cue {}",
                number - 1
            ));
        }
        check_text(&cue.text).map_err(|fault| format!("the text of cue {number} {fault}"))?;
        previous_end = Some(cue.end_ms);
    }
    if let Some(name) = &request.suggested_name {
        check_suggested_name(name).map_err(|fault| format!("the suggested name {fault}"))?;
    }
    Ok(())
}

/// The rule of the text of a cue: at most [`MAX_TEXT_CHARS`] characters, and no control
/// character (`char::is_control`) other than a line feed.
fn check_text(text: &str) -> Result<(), String> {
    let count = text.chars().count();
    if count > MAX_TEXT_CHARS {
        return Err(format!(
            "has {count} characters, more than {MAX_TEXT_CHARS}"
        ));
    }
    match text.chars().find(|ch| ch.is_control() && *ch != '\n') {
        Some(ch) => Err(format!(
            "holds the control character U+{:04X}",
            u32::from(ch)
        )),
        None => Ok(()),
    }
}

/// The rule of the suggested name: not empty, not `.` or `..`, at most
/// [`MAX_SUGGESTED_NAME_CHARS`] characters, and no `/` or control character, so that it is one
/// file name and not a path.
fn check_suggested_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("is empty".to_owned());
    }
    if name == "." || name == ".." {
        return Err(format!("is {name}, which names a folder"));
    }
    let count = name.chars().count();
    if count > MAX_SUGGESTED_NAME_CHARS {
        return Err(format!(
            "has {count} characters, more than {MAX_SUGGESTED_NAME_CHARS}"
        ));
    }
    if name.contains('/') {
        return Err("holds a /".to_owned());
    }
    match name.chars().find(|ch| ch.is_control()) {
        Some(ch) => Err(format!(
            "holds the control character U+{:04X}",
            u32::from(ch)
        )),
        None => Ok(()),
    }
}

/// The text of the SubRip file of `cues`, in UTF-8 with no byte order mark. Each line ends with
/// CRLF. For each cue: its number from 1, the line `HH:MM:SS,mmm --> HH:MM:SS,mmm`, the text, in
/// which each line feed becomes CRLF, and an empty line. No cue gives an empty text.
fn subrip_text(cues: &[SubtitleCue]) -> String {
    let mut text = String::new();
    for (index, cue) in cues.iter().enumerate() {
        // A write to a `String` cannot fail.
        let _ = write!(
            text,
            "{}\r\n{} --> {}\r\n{}\r\n\r\n",
            index + 1,
            subrip_time(cue.start_ms),
            subrip_time(cue.end_ms),
            cue.text.replace('\n', "\r\n"),
        );
    }
    text
}

/// A time of SubRip: `HH:MM:SS,mmm`. The hours have at least two digits, and more when they need
/// more.
fn subrip_time(ms: u64) -> String {
    let hours = ms / 3_600_000;
    let minutes = ms / 60_000 % 60;
    let seconds = ms / 1_000 % 60;
    let millis = ms % 1_000;
    format!("{hours:02}:{minutes:02}:{seconds:02},{millis:03}")
}

/// `path` with `.srt` added to its file name, unless the file name ends with `.srt` in any letter
/// case of ASCII. A path with no file name stays as it is, and the write then fails.
fn with_subrip_extension(path: PathBuf) -> PathBuf {
    let Some(name) = path.file_name() else {
        return path;
    };
    let suffix = b".srt";
    let bytes = name.as_encoded_bytes();
    if bytes.len() >= suffix.len()
        && bytes[bytes.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
    {
        return path;
    }
    let mut text = path.into_os_string();
    text.push(".");
    text.push(SUBRIP_EXTENSION);
    PathBuf::from(text)
}

/// The error of a failed write (ADR 011, ADR 015).
///
/// - `fsutil` reports a read-only destination as `PermissionDenied`, as the system reports a
///   refused access, and both give `permissionDenied`, with the rule of `map_io_error` of the
///   settings commands (`commands/settings.rs`): the diagnostic is the text of the error only
///   when the error holds a code of the operating system. On Unix, `fsutil` refuses a read-only
///   destination with an error that it makes itself, after it wrote the temporary file and
///   before the rename. That refusal holds no such code, so it gives no diagnostic, and the code
///   says all of it.
/// - Every other failure gives `writeFailed`, with the text of the error as its diagnostic, also
///   when the error holds no code of the operating system, as the two errors that `fsutil` makes
///   when it cannot name a temporary file.
fn write_error(error: io::Error) -> SubtitlesError {
    if error.kind() == io::ErrorKind::PermissionDenied {
        SubtitlesError {
            code: SubtitlesErrorCode::PermissionDenied,
            detail: error.raw_os_error().map(|_| error.to_string()),
        }
    } else {
        SubtitlesError {
            code: SubtitlesErrorCode::WriteFailed,
            detail: Some(error.to_string()),
        }
    }
}

#[cfg(test)]
mod tests;
