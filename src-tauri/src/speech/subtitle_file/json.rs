//! The JSON format of QuipClip (ADR 094, "The JSON file"):
//!
//! ```json
//! {
//!   "format": "quipclip-subtitles",
//!   "version": 1,
//!   "video": "recording.flv",
//!   "engine": "funAsrNano",
//!   "language": "zh",
//!   "cues": [{ "startMs": 1200, "endMs": 3400, "text": "…" }]
//! }
//! ```
//!
//! The times are the times of the form Original video, in whole milliseconds. `video`, `engine` and
//! `language` ([`JsonFacts`]) are for people and scripts. A read does not use them, so it does not
//! check them either. It ignores each field that it does not know, also in a cue.

use super::ReadFault;
use crate::fsutil;
use crate::speech::json::{object_list, Object};
use crate::speech::recognition::cues::Cue;
use crate::speech::recognition::engine::Engine;
use crate::speech::status::Language;
use serde::{Deserialize, Serialize};

/// The value of `format`.
const FORMAT: &str = "quipclip-subtitles";

/// The version of the format that QuipClip writes, and the latest one that it reads.
const VERSION: u64 = 1;

/// The facts of a JSON file beside its cues.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JsonFacts<'a> {
    /// The name of the file of the video.
    pub video: &'a str,
    /// The engine of the recognition, or `None` when the result has none.
    pub engine: Option<Engine>,
    /// The language of the recognition, or `None` when the result has none.
    pub language: Option<Language>,
}

/// The file as QuipClip writes it.
#[derive(Debug, Serialize)]
struct WrittenFile<'a> {
    format: &'static str,
    version: u64,
    video: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    engine: Option<Engine>,
    #[serde(skip_serializing_if = "Option::is_none")]
    language: Option<Language>,
    cues: &'a [Cue],
}

/// The bytes of the JSON file of `cues`, in UTF-8 with no byte order mark, with an indent, and with
/// one line feed at the end.
///
/// # Errors
///
/// The error of the encoder.
pub fn json_file(cues: &[Cue], facts: &JsonFacts<'_>) -> serde_json::Result<Vec<u8>> {
    fsutil::to_pretty_json_line(&WrittenFile {
        format: FORMAT,
        version: VERSION,
        video: facts.video,
        engine: facts.engine,
        language: facts.language,
        cues,
    })
}

/// The fields that say what a file is. [`parse`] reads them first, because a later version can have
/// another shape.
#[derive(Debug, Deserialize)]
struct Head {
    format: String,
    version: u64,
}

/// The field of version 1 that a read uses.
#[derive(Debug, Deserialize)]
struct Body {
    #[serde(deserialize_with = "object_list")]
    cues: Vec<FileCue>,
}

/// One cue of a file. A [`Cue`] refuses a field that it does not know, and a file can have one.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileCue {
    start_ms: u64,
    end_ms: u64,
    text: String,
}

/// The cues of the JSON `text`, in the order of the file.
///
/// # Errors
///
/// [`ReadFault::NewerVersion`] for a version above [`VERSION`], and [`ReadFault::Invalid`] for JSON
/// of another shape.
pub(super) fn parse(text: &str) -> Result<Vec<Cue>, ReadFault> {
    let invalid = |error: serde_json::Error| ReadFault::Invalid(error.to_string());
    let Object(head): Object<Head> = serde_json::from_str(text).map_err(invalid)?;
    if head.format != FORMAT {
        return Err(ReadFault::Invalid(format!("the format is not {FORMAT}")));
    }
    match head.version {
        VERSION => {}
        0 => return Err(ReadFault::Invalid("the version is 0".to_owned())),
        newer => return Err(ReadFault::NewerVersion(newer)),
    }
    let Object(body): Object<Body> = serde_json::from_str(text).map_err(invalid)?;
    Ok(body
        .cues
        .into_iter()
        .map(|cue| Cue {
            start_ms: cue.start_ms,
            end_ms: cue.end_ms,
            text: cue.text,
        })
        .collect())
}
