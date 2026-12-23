//! The commands of the subtitle files: Save Subtitles (ADR 085, "Save Subtitles…"; ADR 094, "The
//! export"), which writes the cues of the result of a recognition as one file, and in [`open`] the
//! command that reads such a file (ADR 094, "The import").
//!
//! `speech::subtitle_file` holds the formats of the files, SubRip (`.srt`) and the JSON of QuipClip
//! (`.json`), and the rules of the cues.
//!
//! The page of the main window or of the subtitle window sends the cues, the format and a suggested
//! file name. It never sends a path. [`save_subtitles`] does these steps. Step 1 runs in the async
//! command, and steps 2 to 7 run on one thread of the blocking pool of the async runtime, never on
//! the main thread:
//!
//! 1. It refuses each request on a target other than macOS and Windows with `unsupportedTarget`,
//!    before it reads the request.
//! 2. It decodes the request, in which the request and each cue must be a JSON object, and checks
//!    it ([`check_request`]). A refusal is `invalidRequest`, with the fault as its diagnostic
//!    (ADR 011), and no dialog opens.
//! 3. It makes the bytes of the file ([`file_bytes`]).
//! 4. It takes the slot of the saves ([`SaveSlot`]), and holds it to its end. When another save has
//!    the slot, it gives `busy`, and no dialog opens.
//! 5. It opens the save dialog of the system ([`choose_with_system_dialog`]) on the window that calls
//!    the command, with the filter of the format, SubRip (`*.srt`) or JSON (`*.json`), and the
//!    suggested name. On Windows, the dialog gets a name that Windows takes ([`offered_name`]). No
//!    path from the dialog is `canceled` (see "The dialog").
//! 6. It adds the extension of the format to a chosen name that does not end with it in any letter
//!    case ([`with_extension`]).
//! 7. It writes the file with [`fsutil::write_bytes_atomically`] (ADR 015), so a failure leaves
//!    the file that was there before ([`write_error`]).
//!
//! # The times
//!
//! The times of a cue are integers of milliseconds, as the result of the page holds them, and as
//! the cues of a recognition are made (`speech::recognition::cues`). A time is at most
//! 2^53 − 1 ms (`MAX_TIME_MS`), the largest safe integer of JavaScript. So no time is rounded,
//! and no time can be other than finite. A negative time or a time that is not an integer fails
//! the decode of the request.
//!
//! # The dialog
//!
//! [`dialog::choose_path`] opens the dialog on the main thread, and then waits for the answer on the
//! thread that calls it. So that thread must not be the main thread, and it is not: the command runs
//! the steps with `spawn_blocking`. When the window that calls the command is gone by then, no dialog
//! opens, and the command gives `canceled`. When that window ends while the dialog shows, the command
//! also gives `canceled` a short time later, and the slot of the saves is free again.
//!
//! On macOS the panel is a sheet of the window that calls the command, because the dialog has that
//! window as its parent, as the save dialogs that the page opens through the plugin have. The sheet
//! stops the input to the window and not the event loop, so the application menu still works while it
//! shows. The page of the main window counts its call of this command as an open file dialog
//! (`trackSystemFileDialog`), so the items of that menu that send their action to the main page do
//! nothing until the command ends. Quit and Settings… do not send their action to the page, so that
//! rule does not apply to them.
//!
//! On Windows the dialog is a modal dialog that the window owns, so the window takes no input while
//! it shows. The dialog adds the first extension of the filter to a typed name that has no extension
//! of a known type: with the filter SubRip, a test gave `clip.srt` for `clip` and `clip.final.srt`
//! for `clip.final`. It leaves a name such as `clip.txt` as it is, and step 6 then adds `.srt`.
//!
//! A reload of the main page while the main window shows the sheet gives a page that does not count this
//! call, and the save dialogs that the page opens for Save As, Export Frame and the output path of the
//! export act the same on a reload, so a change of that rule belongs to all of them.
//!
//! The plugin gives `None` when the user cancels the panel, and also when the system could not
//! show the panel: `rfd`, which the plugin uses, gives a path only for the response OK, and `None`
//! for each other response. So the command cannot tell the two apart, and both give `canceled`.
//! The save dialogs that the page opens have the same limit, because the `save` command of the
//! plugin opens the same dialog of `rfd`.
//!
//! The filter of the dialog lists the extension of the format. Step 6 does not depend on what the
//! panel of the system does with a typed name that has another extension.
//!
//! # An exit during the write
//!
//! An exit does not wait for step 7, as it does not wait for the write of `save_project` or of
//! the settings file, and at the chosen path `fsutil` leaves either the old file or the new one. Its
//! temporary file can stay in the same folder.

mod dialog;
pub mod open;

use super::audio_job::parse_object;
use crate::fsutil;
use crate::speech;
use crate::speech::json::object_list;
use crate::speech::recognition::cues::Cue;
use crate::speech::recognition::engine::Engine;
use crate::speech::status::Language;
use crate::speech::subtitle_file::{check_cues, json_file, subrip_file, JsonFacts, SubtitleFormat};
use dialog::choose_path;
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{Manager, Runtime, Window};
use tauri_plugin_dialog::DialogExt;

/// The most characters of the suggested name. It is a bound of the size of the request, as the
/// page makes it (`fileName.ts`), not a bound of a file system.
pub const MAX_SUGGESTED_NAME_CHARS: usize = 1_000;

/// The most characters of the name of the video in a request for a JSON file. It is a bound of the size
/// of the request, not a bound of a file system.
const MAX_VIDEO_CHARS: usize = 1_000;

/// The characters that a file name of Windows cannot hold, except for `/` and the control
/// characters, which [`check_suggested_name`] refuses on each target.
const WINDOWS_REFUSED_CHARACTERS: [char; 8] = ['\\', ':', '*', '?', '"', '<', '>', '|'];

/// The request of [`save_subtitles`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveSubtitlesRequest {
    /// The format of the file.
    pub format: SubtitleFormat,
    /// The cues, in the order of their starts. A line feed starts a new line of a cue.
    #[serde(deserialize_with = "object_list")]
    pub cues: Vec<Cue>,
    /// The name that the save dialog offers, or `None` for no name. It is a file name, not a
    /// path. A request with no such field has no name.
    pub suggested_name: Option<String>,
    /// The name of the file of the video. The format JSON needs it, and SubRip has no place for it.
    pub video: Option<String>,
    /// The engine of the recognition, for the format JSON only. A result that comes from a file has
    /// none.
    pub engine: Option<Engine>,
    /// The language of the recognition, for the format JSON only. A result that comes from a file has
    /// none.
    pub language: Option<Language>,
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
    /// Another save runs, from this window or from the other one (ADR 094, "The export").
    Busy,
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

/// The slot of the saves: at most one save runs in the application at a time (ADR 094, "The export").
/// It is managed state. A save has the slot while its dialog shows, so the wait for the dialog must have
/// an end in each case, also when the window of the dialog ends ([`dialog`]).
#[derive(Debug, Default)]
pub struct SaveSlot(AtomicBool);

/// The save that has the [`SaveSlot`]. A drop frees the slot, also after a panic.
struct RunningSave<'a>(&'a SaveSlot);

impl SaveSlot {
    /// Takes the slot, or gives `None` when a save has it.
    fn take(&self) -> Option<RunningSave<'_>> {
        // The guard is made only for a slot that was free, because its drop frees the slot.
        (!self.0.swap(true, Ordering::AcqRel)).then(|| RunningSave(self))
    }
}

impl Drop for RunningSave<'_> {
    fn drop(&mut self) {
        self.0 .0.store(false, Ordering::Release);
    }
}

/// Write the cues of the request as one file of the format of the request, at a path that the user
/// chooses in the save dialog of the system. See the module comment for the steps.
///
/// # Errors
///
/// Each code of [`SubtitlesErrorCode`], as that enum describes it.
#[tauri::command]
pub async fn save_subtitles(
    window: Window,
    request: Option<serde_json::Value>,
) -> Result<SavedSubtitles, SubtitlesError> {
    check_target(speech::SUPPORTED)?;
    tauri::async_runtime::spawn_blocking(move || {
        save_subtitles_with(
            request,
            &window.state::<SaveSlot>(),
            |format, suggested_name| choose_with_system_dialog(&window, format, suggested_name),
            fsutil::write_bytes_atomically,
        )
    })
    .await
    .map_err(|error| SubtitlesError {
        code: SubtitlesErrorCode::CommandExecutionFailed,
        detail: Some(error.to_string()),
    })?
}

/// Steps 2 to 7 of the module comment. `choose` opens the save dialog for a format with the suggested
/// name. It answers with the chosen path, or with `None` when the dialog gave no path, which is `canceled`
/// ([`choose_with_system_dialog`] in the application). `write` writes the bytes at the path
/// ([`fsutil::write_bytes_atomically`] in the application).
fn save_subtitles_with(
    request: Option<serde_json::Value>,
    slot: &SaveSlot,
    choose: impl FnOnce(SubtitleFormat, Option<&str>) -> Result<Option<PathBuf>, SubtitlesError>,
    write: impl FnOnce(&Path, &[u8]) -> io::Result<()>,
) -> Result<SavedSubtitles, SubtitlesError> {
    let request: SaveSubtitlesRequest = parse_object(request).map_err(invalid_request)?;
    check_request(&request).map_err(invalid_request)?;
    let bytes = file_bytes(&request)?;
    let Some(_running) = slot.take() else {
        return Err(refusal(SubtitlesErrorCode::Busy));
    };
    let Some(chosen) = choose(request.format, request.suggested_name.as_deref())? else {
        return Err(refusal(SubtitlesErrorCode::Canceled));
    };
    let path = with_extension(chosen, request.format);
    write(&path, &bytes).map_err(write_error)?;
    Ok(SavedSubtitles {
        path: path.to_string_lossy().into_owned(),
    })
}

/// The bytes of the file of a request that [`check_request`] accepts.
fn file_bytes(request: &SaveSubtitlesRequest) -> Result<Vec<u8>, SubtitlesError> {
    match request.format {
        SubtitleFormat::Srt => Ok(subrip_file(&request.cues)),
        SubtitleFormat::Json => json_file(
            &request.cues,
            &JsonFacts {
                video: request.video.as_deref().unwrap_or_default(),
                engine: request.engine,
                language: request.language,
            },
        )
        .map_err(|error| SubtitlesError {
            code: SubtitlesErrorCode::CommandExecutionFailed,
            detail: Some(error.to_string()),
        }),
    }
}

/// The name of the one filter of the save dialog for `format`. The panel of macOS does not show it: it
/// reads only the extensions of a filter. The dialog of Windows shows it in its list of file types.
fn filter_name(format: SubtitleFormat) -> &'static str {
    match format {
        SubtitleFormat::Srt => "SubRip",
        SubtitleFormat::Json => "JSON",
    }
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

/// Open the save dialog of the system on `window`, with the filter of `format` and the name that
/// [`offered_name`] makes from `suggested_name`, and wait for the answer: the chosen path, or
/// `None` when the user canceled the dialog, the system could not show it, or the window is gone. It
/// blocks the thread that calls it, which must not be the main thread ([`dialog::choose_path`]).
fn choose_with_system_dialog<R: Runtime>(
    window: &Window<R>,
    format: SubtitleFormat,
    suggested_name: Option<&str>,
) -> Result<Option<PathBuf>, SubtitlesError> {
    let mut dialog = window
        .dialog()
        .file()
        .add_filter(filter_name(format), &[format.extension()]);
    if let Some(name) = suggested_name.and_then(|name| offered_name(name, cfg!(windows))) {
        dialog = dialog.set_file_name(name);
    }
    choose_path(window, dialog, |dialog, answer| dialog.save_file(answer)).map_err(|detail| {
        SubtitlesError {
            code: SubtitlesErrorCode::CommandExecutionFailed,
            detail: Some(detail),
        }
    })
}

/// The rules of a request (ADR 085, ADR 094). The answer names the first fault, for the diagnostic of
/// `invalidRequest`:
///
/// - a list of cues that breaks a rule of [`check_cues`];
/// - a request for JSON with no name of the video, or with a name of more than [`MAX_VIDEO_CHARS`]
///   characters;
/// - a request for SubRip with a fact that only JSON has;
/// - a suggested name that is empty, that is `.` or `..`, that has more than
///   [`MAX_SUGGESTED_NAME_CHARS`] characters, or that holds a `/` or a control character.
///
/// A negative time and a time that is not an integer fail the decode of the request before this
/// check.
fn check_request(request: &SaveSubtitlesRequest) -> Result<(), String> {
    check_cues(&request.cues)?;
    match (request.format, &request.video) {
        (SubtitleFormat::Json, None) => {
            return Err("the format json needs the name of the video".to_owned());
        }
        (SubtitleFormat::Json, Some(video)) => {
            let count = video.chars().count();
            if count > MAX_VIDEO_CHARS {
                return Err(format!(
                    "the name of the video has {count} characters, more than {MAX_VIDEO_CHARS}"
                ));
            }
        }
        (SubtitleFormat::Srt, video) => {
            if video.is_some() || request.engine.is_some() || request.language.is_some() {
                return Err("the format srt has no video, no engine and no language".to_owned());
            }
        }
    }
    if let Some(name) = &request.suggested_name {
        check_suggested_name(name).map_err(|fault| format!("the suggested name {fault}"))?;
    }
    Ok(())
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

/// `path` with the extension of `format` added to its file name, unless the file name ends with that
/// extension in any letter case of ASCII. A path with no file name stays as it is, and the write then
/// fails.
fn with_extension(path: PathBuf, format: SubtitleFormat) -> PathBuf {
    if path.file_name().is_none() || format.is_named_by(&path) {
        return path;
    }
    let mut text = path.into_os_string();
    text.push(".");
    text.push(format.extension());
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
