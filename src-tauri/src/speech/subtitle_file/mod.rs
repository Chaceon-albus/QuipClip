//! The subtitle files that QuipClip writes and reads (ADR 085, "Save Subtitles…", and ADR 094, "The
//! files").
//!
//! There are two formats ([`SubtitleFormat`]): SubRip (`.srt`) in `subrip`, and the JSON of QuipClip
//! (`.json`) in `json`. [`subrip_file`] and [`json_file`] make the bytes of a file, and [`read`]
//! reads the bytes of one. This module holds no dialog and no command: `commands::subtitles` has
//! them.
//!
//! [`check_cues`] holds the rules of a list of cues. The save refuses each list that breaks one, and
//! [`read`] gives only lists that keep them.
//!
//! # A read
//!
//! 1. The bytes become text ([`decode`]).
//! 2. The reader of the format gives the cues in the order of the file. Each cue has the times and
//!    the text that the file has.
//! 3. [`tidy`] applies the rules that the two formats share:
//!    - It cleans each text ([`clean_text`]), and leaves out a cue with no text.
//!    - It joins the cues that have the same start and the same end.
//!    - It applies the part of rule 6 of the cues of a recognition for the times ([`order_times`]).
//!    - It checks the list ([`check_cues`]).
//!
//! Apart from the sort of the cues, each step takes a time in proportion to the length of the file,
//! whatever the file holds. The command that reads the file bounds that length.

mod json;
mod subrip;

#[cfg(test)]
mod tests;

pub use json::{json_file, JsonFacts};
pub use subrip::subrip_file;

use super::recognition::cues::{order_times, Cue, MAX_TIME_MS};
use serde::Deserialize;
use std::borrow::Cow;
use std::collections::hash_map::{Entry, HashMap};
use std::path::Path;

/// The most cues of one file (ADR 085).
pub const MAX_CUES: usize = 100_000;

/// The most characters (Unicode scalar values) of the text of one cue (ADR 085).
pub const MAX_TEXT_CHARS: usize = 1_000;

/// The format of a subtitle file. `src/features/speech/subtitles/types.ts` lists the same names in
/// the same order, and its test reads this enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SubtitleFormat {
    /// SubRip.
    Srt,
    /// The JSON of QuipClip.
    Json,
}

impl SubtitleFormat {
    /// The extension of a file of this format, without its dot.
    #[must_use]
    pub fn extension(self) -> &'static str {
        match self {
            Self::Srt => "srt",
            Self::Json => "json",
        }
    }

    /// True when the file name of `path` ends with a dot and the extension of this format, in any
    /// letter case of ASCII. A name of only these characters, such as `.srt`, counts too.
    #[must_use]
    pub fn is_named_by(self, path: &Path) -> bool {
        let Some(name) = path.file_name() else {
            return false;
        };
        let name = name.as_encoded_bytes();
        let extension = self.extension().as_bytes();
        name.len()
            .checked_sub(extension.len())
            .is_some_and(|start| {
                name[start..].eq_ignore_ascii_case(extension) && name[..start].ends_with(b".")
            })
    }

    /// The format in which QuipClip reads the file at `path`: JSON for the extension `.json`, and
    /// SubRip for each other file.
    #[must_use]
    pub fn of_file(path: &Path) -> Self {
        if Self::Json.is_named_by(path) {
            Self::Json
        } else {
            Self::Srt
        }
    }
}

/// Why [`read`] refuses a file. `commands::subtitles` gives each one a code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadFault {
    /// The bytes are not text in an encoding that QuipClip reads.
    NotText,
    /// The file has the wrong shape, or its list breaks a rule of [`check_cues`]. The text names the
    /// fault.
    Invalid(String),
    /// A JSON file of a later version of the format, with its version.
    NewerVersion(u64),
    /// The file has no cue with a text.
    NoSubtitles,
}

/// Read the cues of a file of the format `format` from its bytes. The list has at least one cue, and
/// [`check_cues`] accepts it.
///
/// # Errors
///
/// A [`ReadFault`].
pub fn read(format: SubtitleFormat, bytes: &[u8]) -> Result<Vec<Cue>, ReadFault> {
    let text = decode(bytes)?;
    let cues = match format {
        SubtitleFormat::Srt => subrip::parse(&text),
        SubtitleFormat::Json => json::parse(&text)?,
    };
    tidy(cues)
}

/// The text of `bytes`: UTF-8, or UTF-16 with a byte order mark. The text does not have the mark.
///
/// A file in UTF-16 with no mark, or in UTF-32, can also be valid here. Such a file has a NUL in its
/// first two characters when it starts with a character of ASCII, as a subtitle file does. So a text
/// with a NUL there is not accepted.
fn decode(bytes: &[u8]) -> Result<Cow<'_, str>, ReadFault> {
    let text = if let Some(units) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        Cow::Owned(decode_utf16(units, u16::from_le_bytes)?)
    } else if let Some(units) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        Cow::Owned(decode_utf16(units, u16::from_be_bytes)?)
    } else {
        let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
        Cow::Borrowed(std::str::from_utf8(bytes).map_err(|_| ReadFault::NotText)?)
    };
    if text.chars().take(2).any(|ch| ch == '\0') {
        return Err(ReadFault::NotText);
    }
    Ok(text)
}

/// The text of the bytes `units` of UTF-16. `unit` makes one unit from its two bytes. Half a unit,
/// and half a surrogate pair, are refused.
fn decode_utf16(units: &[u8], unit: fn([u8; 2]) -> u16) -> Result<String, ReadFault> {
    let (pairs, half) = units.as_chunks::<2>();
    if !half.is_empty() {
        return Err(ReadFault::NotText);
    }
    char::decode_utf16(pairs.iter().copied().map(unit))
        .collect::<Result<String, _>>()
        .map_err(|_| ReadFault::NotText)
}

/// The rules that the two formats share (ADR 094, "The files"), for the cues of a file in its order.
/// See the module comment.
fn tidy(cues: Vec<Cue>) -> Result<Vec<Cue>, ReadFault> {
    let mut tidied: Vec<Cue> = Vec::new();
    // The place in `tidied` of the cue with each start and end.
    let mut places: HashMap<(u64, u64), usize> = HashMap::new();
    for cue in cues {
        let text = clean_text(&cue.text);
        if text.is_empty() {
            continue;
        }
        match places.entry((cue.start_ms, cue.end_ms)) {
            Entry::Occupied(place) => {
                let joined = &mut tidied[*place.get()].text;
                joined.push('\n');
                joined.push_str(&text);
            }
            Entry::Vacant(place) => {
                place.insert(tidied.len());
                tidied.push(Cue { text, ..cue });
            }
        }
    }
    if tidied.is_empty() {
        return Err(ReadFault::NoSubtitles);
    }
    order_times(&mut tidied);
    check_cues(&tidied).map_err(ReadFault::Invalid)?;
    Ok(tidied)
}

/// `text` as each part of QuipClip accepts it. Each tab becomes a space, and each other control
/// character that is not a line feed goes. Then the white space at the two ends of each line goes,
/// and each empty line goes.
///
/// `cleanSubtitleText` in `src/features/speech/subtitles/text.ts` applies the same rule to the text of
/// an edit (ADR 095). The tests of the two run the same samples.
fn clean_text(text: &str) -> String {
    let mut clean = String::new();
    for line in text.split('\n') {
        let line: String = line
            .chars()
            .map(|ch| if ch == '\t' { ' ' } else { ch })
            .filter(|ch| !ch.is_control())
            .collect();
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if !clean.is_empty() {
            clean.push('\n');
        }
        clean.push_str(line);
    }
    clean
}

/// The rules of a list of cues (ADR 085). The error names the first fault, for a diagnostic (ADR
/// 011):
///
/// - more than [`MAX_CUES`] cues;
/// - a time later than [`MAX_TIME_MS`];
/// - a cue that does not end after its start;
/// - a cue that starts before the end of the cue before it;
/// - a text of more than [`MAX_TEXT_CHARS`] characters, or with a control character other than a
///   line feed.
///
/// # Errors
///
/// The fault as text.
pub fn check_cues(cues: &[Cue]) -> Result<(), String> {
    if cues.len() > MAX_CUES {
        return Err(format!(
            "there are {} cues, more than {MAX_CUES}",
            cues.len()
        ));
    }
    let mut previous_end: Option<u64> = None;
    for (index, cue) in cues.iter().enumerate() {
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
        // The number counts the cues of `cues`, and a file can hold more. The time finds the cue
        // there.
        check_text(&cue.text).map_err(|fault| {
            let start = subrip::written_time(cue.start_ms);
            format!("the text of cue {number} ({start}) {fault}")
        })?;
        previous_end = Some(cue.end_ms);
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
