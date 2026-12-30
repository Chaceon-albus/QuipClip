//! The list of the subtitle window on the wire (ADR 091, "The messages").
//!
//! The main window makes the list, because it is the only owner of the results. It sends the list
//! with `open_subtitles_window` and `update_subtitles_window`, and the page of the subtitle window
//! gets the same JSON from `read_subtitle_list`:
//!
//! ```json
//! {
//!   "revision": 1798020000000000,
//!   "truncated": false,
//!   "groups": [
//!     {
//!       "clipId": "clip-1",
//!       "subtitles": 3,
//!       "videoName": "a.mp4",
//!       "rows": [[1200, 2500, "00:00:01:06", "Hello"]]
//!     }
//!   ],
//!   "videos": [
//!     { "sourceId": "source-1", "name": "a.mp4", "hasSubtitles": true, "canRecognize": true }
//!   ]
//! }
//! ```
//!
//! - `revision` is a number of microseconds since the Unix epoch. Each list of the main window has
//!   a higher one than the list before it.
//! - `truncated` is true when the main window left out rows because of [`MAX_ROWS`].
//! - A group is one clip that has a result with a cue. The groups come in the order of the
//!   timeline, and each one has at least one row. `subtitles` is the number of the subtitles of the
//!   clip: each recognition and each import gives another number, and an edit keeps it (ADR 095).
//!   `videoName` is the name to show above the rows, or null when the window shows no name, because
//!   the timeline has one clip.
//! - A row is an array of four values, in this order: the start and the end of the cue in whole
//!   milliseconds from the start PTS of the video, the start of the cue on the timeline as text in
//!   the timecode format of the ruler, and the text of the cue. A line feed starts a new line of
//!   the text.
//! - `videos` holds each video of the timeline one time, in the order of the first clips, also a video
//!   with no subtitle (ADR 094). `name` is the name that the dialog Save Subtitles shows.
//!   `hasSubtitles` is true when the video has a result with a cue. The groups do not say that when
//!   `truncated` is true. `canRecognize` is true when the video has an audio track that a recognition
//!   can read (ADR 111).
//!
//! A list can have 100,000 rows, so a row is an array and does not repeat the names of its fields.
//! Tauri reads the JSON of a call on the main thread, before the command gets it, so a short JSON
//! text also keeps that thread free sooner.
//!
//! # The identity and the number of a row
//!
//! The clip of the group, the number of its subtitles, the start and the end identify a cue, because
//! the cues of one result do not overlap. The page keeps its selection with these four values, and an
//! edit names its cue with them. The label does not identify a cue: it changes with the place of the
//! clip and with the timecode format.
//!
//! The number of a row counts the rows of all groups in their order, from 0. `jump_to_subtitle` and
//! `set_current_subtitle` send it with the revision of the list that has the row.
//!
//! # The limits
//!
//! [`SubtitleList::check`] refuses a list that passes a limit of ADR 091: more than [`MAX_ROWS`]
//! rows, or a text of more than [`MAX_TEXT_CHARS`] characters. The other limits bound the size of
//! a list, and they are far above the values that the main window sends.

use crate::speech::json::object_list;
use serde::{Deserialize, Serialize};

/// The most rows of one list (ADR 091). `src/features/speech/subtitlesWindow/types.ts` holds the
/// same number, and its test reads this line.
pub const MAX_ROWS: usize = 100_000;

/// The most characters (Unicode scalar values) of the text of one row (ADR 091). `types.ts` holds
/// the same number, and its test reads this line.
pub const MAX_TEXT_CHARS: usize = 1_000;

/// The most characters of the time label of a row.
const MAX_LABEL_CHARS: usize = 100;

/// The most videos of one list.
const MAX_VIDEOS: usize = 100_000;

/// The most characters of the id of a clip or of a source, and of the name of a video.
pub(super) const MAX_NAME_CHARS: usize = 1_000;

/// The largest safe integer of JavaScript: the largest revision, the largest number of subtitles and
/// the largest time.
pub(super) const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// The list of the subtitle window. See the module comment.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubtitleList {
    pub revision: u64,
    pub truncated: bool,
    #[serde(deserialize_with = "object_list")]
    pub groups: Vec<SubtitleGroup>,
    #[serde(deserialize_with = "object_list")]
    pub videos: Vec<SubtitleVideo>,
}

/// The rows of one clip.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubtitleGroup {
    pub clip_id: String,
    pub subtitles: u64,
    pub video_name: Option<String>,
    pub rows: Vec<SubtitleRow>,
}

/// One video of the timeline.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubtitleVideo {
    pub source_id: String,
    pub name: String,
    pub has_subtitles: bool,
    pub can_recognize: bool,
}

/// One row: the start and the end of the cue in milliseconds, the time label, and the text. It is
/// an array on the wire.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct SubtitleRow(pub u64, pub u64, pub String, pub String);

impl SubtitleList {
    /// The rules of a list. The answer names the first fault, for the diagnostic of
    /// `invalidRequest` (ADR 011):
    ///
    /// - a revision, a number of subtitles or a time above [`MAX_SAFE_INTEGER`];
    /// - more than [`MAX_ROWS`] rows in all groups;
    /// - more than [`MAX_VIDEOS`] videos;
    /// - a group with no row, so the limit of the rows is also a limit of the groups;
    /// - a text, a label, an id or a name with more characters than its limit.
    ///
    /// # Errors
    ///
    /// The fault as text.
    pub fn check(&self) -> Result<(), String> {
        if self.revision > MAX_SAFE_INTEGER {
            return Err(format!("the revision is more than {MAX_SAFE_INTEGER}"));
        }
        // The count comes first, so a list that is too long is refused before a read of its texts.
        let count: usize = self.groups.iter().map(|group| group.rows.len()).sum();
        if count > MAX_ROWS {
            return Err(format!("the list has {count} rows, more than {MAX_ROWS}"));
        }
        if self.videos.len() > MAX_VIDEOS {
            return Err(format!(
                "the list has {} videos, more than {MAX_VIDEOS}",
                self.videos.len()
            ));
        }
        for (index, video) in self.videos.iter().enumerate() {
            check_length(&video.source_id, MAX_NAME_CHARS)
                .map_err(|fault| format!("the source id of video {index} {fault}"))?;
            check_length(&video.name, MAX_NAME_CHARS)
                .map_err(|fault| format!("the name of video {index} {fault}"))?;
        }
        let mut number = 0;
        for (index, group) in self.groups.iter().enumerate() {
            if group.rows.is_empty() {
                return Err(format!("group {index} has no row"));
            }
            check_length(&group.clip_id, MAX_NAME_CHARS)
                .map_err(|fault| format!("the clip id of group {index} {fault}"))?;
            if group.subtitles > MAX_SAFE_INTEGER {
                return Err(format!(
                    "the number of the subtitles of group {index} is more than {MAX_SAFE_INTEGER}"
                ));
            }
            if let Some(name) = &group.video_name {
                check_length(name, MAX_NAME_CHARS)
                    .map_err(|fault| format!("the video name of group {index} {fault}"))?;
            }
            for SubtitleRow(start_ms, end_ms, label, text) in &group.rows {
                if *start_ms > MAX_SAFE_INTEGER || *end_ms > MAX_SAFE_INTEGER {
                    return Err(format!(
                        "a time of row {number} is later than {MAX_SAFE_INTEGER} ms"
                    ));
                }
                check_length(label, MAX_LABEL_CHARS)
                    .map_err(|fault| format!("the label of row {number} {fault}"))?;
                check_length(text, MAX_TEXT_CHARS)
                    .map_err(|fault| format!("the text of row {number} {fault}"))?;
                number += 1;
            }
        }
        Ok(())
    }
}

/// Accepts a text of at most `most` characters.
pub(super) fn check_length(text: &str, most: usize) -> Result<(), String> {
    // A character takes at least one byte, so a text of few bytes needs no count.
    if text.len() <= most {
        return Ok(());
    }
    let count = text.chars().count();
    if count > most {
        Err(format!("has {count} characters, more than {most}"))
    } else {
        Ok(())
    }
}
