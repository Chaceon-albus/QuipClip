//! The command that writes an event of the frame step cue to its trace (ADR 077).

use crate::cue_trace;
use serde_json::Value;

/// Write one event of the page to the trace of the cue. An event that is not a JSON object with
/// a string `event`, or that is larger than `cue_trace::MAX_EVENT_BYTES`, writes nothing. The
/// trace never reports a failure to the page, so it can never change the preview. The write
/// runs off the main thread.
#[tauri::command(async)]
pub fn record_cue_trace(event: Value) {
    if let Ok(fields) = cue_trace::check_page_event(event) {
        cue_trace::record("page", fields);
    }
}
