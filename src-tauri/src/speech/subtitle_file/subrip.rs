//! The SubRip format (ADR 085, "Save Subtitles…", and ADR 094, "A read of SubRip").
//!
//! SubRip has no standard. [`parse`] reads a file by these rules:
//!
//! 1. A line ends at CRLF, LF or CR ([`lines`]).
//! 2. A time line is `HH:MM:SS,mmm --> HH:MM:SS,mmm` ([`time_line`]).
//! 3. The text of a cue is each line after its time line, up to the next time line. A line that is
//!    directly before a time line and that has only digits is the number of a cue. The lines before
//!    the first time line belong to no cue.
//! 4. The tags that format a text go ([`without_tags`]).
//!
//! No text is an error: a text with no time line gives no cue.

use crate::speech::recognition::cues::Cue;
use std::fmt::Write as _;

/// The names of the tags of rule 4.
const TAGS: [&str; 5] = ["b", "i", "u", "s", "font"];

/// The spaces that a time line can have around its arrow and after its second time.
const SPACES: [char; 2] = [' ', '\t'];

/// The bytes of the SubRip file of `cues`, in UTF-8 with no byte order mark. Each line ends with
/// CRLF. For each cue: its number from 1, the line `HH:MM:SS,mmm --> HH:MM:SS,mmm`, the text, in
/// which each line feed becomes CRLF, and an empty line. No cue gives an empty file.
#[must_use]
pub fn subrip_file(cues: &[Cue]) -> Vec<u8> {
    let mut text = String::new();
    for (index, cue) in cues.iter().enumerate() {
        // A write to a `String` cannot fail.
        let _ = write!(
            text,
            "{}\r\n{} --> {}\r\n{}\r\n\r\n",
            index + 1,
            written_time(cue.start_ms),
            written_time(cue.end_ms),
            cue.text.replace('\n', "\r\n"),
        );
    }
    text.into_bytes()
}

/// A time of SubRip: `HH:MM:SS,mmm`. The hours have at least two digits, and more when they need
/// more.
pub(super) fn written_time(ms: u64) -> String {
    let hours = ms / 3_600_000;
    let minutes = ms / 60_000 % 60;
    let seconds = ms / 1_000 % 60;
    let millis = ms % 1_000;
    format!("{hours:02}:{minutes:02}:{seconds:02},{millis:03}")
}

/// The cues of `text`, in the order of the file. A cue has the times of its time line, and its lines
/// with no tags, each with a line feed at its end. It can have no text, and its end can be before its
/// start.
pub(super) fn parse(text: &str) -> Vec<Cue> {
    let mut cues: Vec<Cue> = Vec::new();
    // The last line, until the next one shows whether it is the number of a cue.
    let mut held: Option<&str> = None;
    for line in lines(text) {
        if let Some((start_ms, end_ms)) = time_line(line) {
            if let Some(before) = held.take().filter(|before| !is_number(before)) {
                add_line(&mut cues, before);
            }
            cues.push(Cue {
                start_ms,
                end_ms,
                text: String::new(),
            });
        } else if let Some(before) = held.replace(line) {
            add_line(&mut cues, before);
        }
    }
    if let Some(last) = held {
        add_line(&mut cues, last);
    }
    cues
}

/// Adds a line of text to the last cue. A line before the first cue goes.
fn add_line(cues: &mut [Cue], line: &str) {
    if let Some(cue) = cues.last_mut() {
        cue.text.push_str(&without_tags(line));
        cue.text.push('\n');
    }
}

/// Rule 1: the lines of `text`, without their ends.
fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.split('\n')
        .flat_map(|line| line.strip_suffix('\r').unwrap_or(line).split('\r'))
}

/// True for a line that has only digits. The white space at its ends does not count.
fn is_number(line: &str) -> bool {
    let line = line.trim();
    !line.is_empty() && line.bytes().all(|byte| byte.is_ascii_digit())
}

/// Rule 2: the start and the end of a time line in milliseconds, or `None` for another line. The
/// spaces around the arrow are optional. What follows the second time after a space is ignored.
fn time_line(line: &str) -> Option<(u64, u64)> {
    let (start, rest) = read_time(line)?;
    let rest = rest.trim_start_matches(SPACES).strip_prefix("-->")?;
    let (end, rest) = read_time(rest.trim_start_matches(SPACES))?;
    (rest.is_empty() || rest.starts_with(SPACES)).then_some((start, end))
}

/// The time at the start of `text` in milliseconds, and the text after it. The hours have one digit
/// or more, and a full stop can take the place of the comma. A time that a `u64` cannot hold gives
/// `u64::MAX`, which `check_cues` refuses.
fn read_time(text: &str) -> Option<(u64, &str)> {
    let after_hours = text.trim_start_matches(|ch: char| ch.is_ascii_digit());
    let hours = &text[..text.len() - after_hours.len()];
    if hours.is_empty() {
        return None;
    }
    let (minutes, rest) = digits_after(after_hours, &[':'], 2)?;
    let (seconds, rest) = digits_after(rest, &[':'], 2)?;
    let (millis, rest) = digits_after(rest, &[',', '.'], 3)?;
    let time = number(hours)
        .saturating_mul(3_600_000)
        .saturating_add(minutes * 60_000 + seconds * 1_000 + millis);
    Some((time, rest))
}

/// The number of the `count` digits after one of `marks` at the start of `text`, and the text after
/// them.
fn digits_after<'a>(text: &'a str, marks: &[char], count: usize) -> Option<(u64, &'a str)> {
    let (digits, rest) = text.strip_prefix(marks)?.split_at_checked(count)?;
    digits
        .bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| (number(digits), rest))
}

/// The number of the ASCII digits `digits`, or `u64::MAX` for a larger number.
fn number(digits: &str) -> u64 {
    digits.bytes().fold(0, |value: u64, digit| {
        value
            .saturating_mul(10)
            .saturating_add(u64::from(digit - b'0'))
    })
}

/// Rule 4: `line` without the opening and the closing tags of [`TAGS`], in any letter case, and
/// without each part `{\…}`. A part that does not end in the line stays, and so does each other tag.
fn without_tags(line: &str) -> String {
    let mut text = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(at) = rest.find(['<', '{']) {
        text.push_str(&rest[..at]);
        // With no tag here, the text keeps the mark, which has one byte.
        let length = tag_length(&rest[at..]).unwrap_or_else(|| {
            text.push_str(&rest[at..=at]);
            1
        });
        rest = &rest[at + length..];
    }
    text.push_str(rest);
    text
}

/// The number of bytes of the tag or of the part `{\…}` at the start of `text`, or `None` when there
/// is none. `text` starts with `<` or `{`.
///
/// Neither one holds a second opening mark of its kind. The search for the end stops there, so a line
/// with many marks and no end takes no long time.
fn tag_length(text: &str) -> Option<usize> {
    let marks = if let Some(inside) = text.strip_prefix('<') {
        let inside = inside.strip_prefix('/').unwrap_or(inside);
        let after_name = inside.trim_start_matches(|ch: char| ch.is_ascii_alphabetic());
        let name = &inside[..inside.len() - after_name.len()];
        if !TAGS.iter().any(|tag| name.eq_ignore_ascii_case(tag))
            || !after_name.starts_with(|ch: char| ch == '>' || ch.is_whitespace())
        {
            return None;
        }
        ['<', '>']
    } else if text.starts_with("{\\") {
        ['{', '}']
    } else {
        return None;
    };
    // The marks of a tag have one byte each.
    let end = 1 + text[1..].find(marks)?;
    text[end..].starts_with(marks[1]).then_some(end + 1)
}
