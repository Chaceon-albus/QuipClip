//! The trace of the frame step cue (ADR 077): a small JSON Lines file in the log directory of the
//! application.
//!
//! The PCM cue of the frame step (ADR 046, ADR 062, ADR 064) can turn off or miss its PCM, and
//! the reason stays in no log: the page drops the detail, a release build has no console, and
//! macOS quarantines the unified log of the application when WebKit writes too much to it. This
//! module writes one line for each event of the cue, from the page and from the backend. Each
//! line holds the time at which the backend wrote it, the side that sent it, and the fields of
//! the event. A page event also holds `seq`, the order in which the page sent it, because two
//! page events can arrive in either order.
//!
//! A write never fails its caller. A trace that cannot be written changes nothing in the preview.

use serde_json::{Map, Value};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// The name of the file that the trace writes.
pub const TRACE_FILE: &str = "cue-trace.jsonl";
/// The name of the file that holds the lines before the last rotation.
pub const PREVIOUS_TRACE_FILE: &str = "cue-trace.1.jsonl";
/// The size at which the file rotates. The two files hold at most about twice this size.
pub const ROTATE_BYTES: u64 = 256 * 1024;
/// The largest event that the page can send, as compact JSON.
pub const MAX_EVENT_BYTES: usize = 2048;

/// The directory of the trace, `app_log_dir()` of Tauri. Only the first call of
/// [`set_directory`] counts.
static DIRECTORY: OnceLock<PathBuf> = OnceLock::new();
/// One write at a time, so two lines never mix and a rotation sees the whole file.
static WRITE: Mutex<()> = Mutex::new(());

/// Record the directory of the trace. Only the first call counts. Tests must not call it,
/// because the value cannot be reset.
pub fn set_directory(directory: PathBuf) {
    let _ = DIRECTORY.set(directory);
}

/// Write one event from `source` ("page" or "backend") with `fields`. Without a directory, as
/// in tests, it writes nothing.
pub fn record(source: &str, fields: Map<String, Value>) {
    if let Some(directory) = DIRECTORY.get() {
        // The trace never stops its caller.
        let _ = write_event(directory, SystemTime::now(), source, fields);
    }
}

/// Write the end of a PCM process of the preview: an FLV video window or an audio-lane window.
/// `detail` is the end of the stderr of FFmpeg when the process failed.
pub fn record_pcm_end(lane: &str, window_id: u64, status: &str, detail: Option<&str>) {
    record("backend", pcm_end_fields(lane, window_id, status, detail));
}

/// The fields of a `pcmEnd` event: the lane, the id of the window, the status, and the last 300
/// characters of the detail.
fn pcm_end_fields(
    lane: &str,
    window_id: u64,
    status: &str,
    detail: Option<&str>,
) -> Map<String, Value> {
    let mut fields = Map::new();
    fields.insert("event".to_owned(), Value::from("pcmEnd"));
    fields.insert("lane".to_owned(), Value::from(lane));
    fields.insert("window".to_owned(), Value::from(window_id));
    fields.insert("status".to_owned(), Value::from(status));
    if let Some(detail) = detail {
        fields.insert("detail".to_owned(), Value::from(tail(detail, 300)));
    }
    fields
}

/// Check an event of the page: a JSON object with a string `event`, at most
/// [`MAX_EVENT_BYTES`] as compact JSON. Returns its fields.
pub fn check_page_event(event: Value) -> Result<Map<String, Value>, &'static str> {
    let Value::Object(fields) = event else {
        return Err("the event is not an object");
    };
    if !matches!(fields.get("event"), Some(Value::String(name)) if !name.is_empty()) {
        return Err("the event has no name");
    }
    let size = serde_json::to_vec(&fields).map_or(usize::MAX, |bytes| bytes.len());
    if size > MAX_EVENT_BYTES {
        return Err("the event is too large");
    }
    Ok(fields)
}

/// Append one line to the trace in `directory`, and rotate the file first when the line would
/// take it past [`ROTATE_BYTES`].
fn write_event(
    directory: &Path,
    now: SystemTime,
    source: &str,
    fields: Map<String, Value>,
) -> io::Result<()> {
    let mut line = Map::new();
    line.insert("t".to_owned(), Value::from(utc_timestamp(now)));
    line.insert("src".to_owned(), Value::from(source));
    for (key, value) in fields {
        // The time and the side come from the backend, not from the event.
        if key != "t" && key != "src" {
            line.insert(key, value);
        }
    }
    let mut text = serde_json::to_string(&Value::Object(line)).map_err(io::Error::other)?;
    text.push('\n');

    let _guard = WRITE.lock().unwrap_or_else(|error| error.into_inner());
    fs::create_dir_all(directory)?;
    let path = directory.join(TRACE_FILE);
    let size = fs::metadata(&path).map_or(0, |metadata| metadata.len());
    if size > 0 && size + text.len() as u64 > ROTATE_BYTES {
        fs::rename(&path, directory.join(PREVIOUS_TRACE_FILE))?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(&path)?;
    file.write_all(text.as_bytes())
}

/// The last `limit` characters of `text`.
fn tail(text: &str, limit: usize) -> String {
    let count = text.chars().count();
    text.chars().skip(count.saturating_sub(limit)).collect()
}

/// `now` as UTC in the form `2026-11-28T21:22:52.123Z`. A time before 1970 gives the epoch.
fn utc_timestamp(now: SystemTime) -> String {
    let since = now.duration_since(UNIX_EPOCH).unwrap_or_default();
    let seconds = since.as_secs();
    let millis = since.subsec_millis();
    let days = i64::try_from(seconds / 86_400).unwrap_or(0);
    let of_day = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        of_day / 3600,
        of_day % 3600 / 60,
        of_day % 60
    )
}

/// The proleptic Gregorian date of `days` since 1970-01-01 (the algorithm of Howard Hinnant).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_index + 2) / 5 + 1) as u32;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    } as u32;
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn temp_directory(name: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!(
            "quipclip-cue-trace-{name}-{}-{:?}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&directory);
        directory
    }

    fn event(name: &str) -> Map<String, Value> {
        let Value::Object(fields) = serde_json::json!({"event": name}) else {
            unreachable!()
        };
        fields
    }

    #[test]
    fn the_time_is_utc_with_milliseconds() {
        assert_eq!(utc_timestamp(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
        let time = UNIX_EPOCH + Duration::from_millis(1_795_900_972_123);
        assert_eq!(utc_timestamp(time), "2026-11-28T21:22:52.123Z");
        // 29 February of a leap year.
        let leap = UNIX_EPOCH + Duration::from_secs(951_782_400);
        assert_eq!(utc_timestamp(leap), "2000-02-29T00:00:00.000Z");
    }

    #[test]
    fn each_event_is_one_line_with_the_time_and_the_side() {
        let directory = temp_directory("line");
        let mut fields = event("off");
        fields.insert("reason".to_owned(), Value::from("laneFailed"));
        // An event cannot set the time or the side.
        fields.insert("src".to_owned(), Value::from("backend"));
        write_event(&directory, UNIX_EPOCH, "page", fields).unwrap();
        write_event(&directory, UNIX_EPOCH, "backend", event("on")).unwrap();
        let text = fs::read_to_string(directory.join(TRACE_FILE)).unwrap();
        let lines: Vec<Value> = text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["t"], "1970-01-01T00:00:00.000Z");
        assert_eq!(lines[0]["src"], "page");
        assert_eq!(lines[0]["event"], "off");
        assert_eq!(lines[0]["reason"], "laneFailed");
        assert_eq!(lines[1]["src"], "backend");
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn the_file_rotates_before_it_passes_its_size() {
        let directory = temp_directory("rotate");
        let mut fields = event("miss");
        fields.insert("pad".to_owned(), Value::from("x".repeat(1000)));
        let line_length = {
            write_event(&directory, UNIX_EPOCH, "page", fields.clone()).unwrap();
            fs::metadata(directory.join(TRACE_FILE)).unwrap().len()
        };
        let lines_per_file = ROTATE_BYTES / line_length;
        for _ in 1..lines_per_file {
            write_event(&directory, UNIX_EPOCH, "page", fields.clone()).unwrap();
        }
        assert!(!directory.join(PREVIOUS_TRACE_FILE).exists());
        write_event(&directory, UNIX_EPOCH, "page", fields.clone()).unwrap();
        let previous = fs::metadata(directory.join(PREVIOUS_TRACE_FILE))
            .unwrap()
            .len();
        let current = fs::metadata(directory.join(TRACE_FILE)).unwrap().len();
        assert_eq!(previous, lines_per_file * line_length);
        assert!(previous <= ROTATE_BYTES);
        assert_eq!(current, line_length);
        // A second rotation replaces the older file, so the trace stays within two files.
        for _ in 0..lines_per_file {
            write_event(&directory, UNIX_EPOCH, "page", fields.clone()).unwrap();
        }
        assert!(
            fs::metadata(directory.join(PREVIOUS_TRACE_FILE))
                .unwrap()
                .len()
                <= ROTATE_BYTES
        );
        assert!(fs::metadata(directory.join(TRACE_FILE)).unwrap().len() <= ROTATE_BYTES);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn a_page_event_must_be_a_small_object_with_a_name() {
        assert!(check_page_event(serde_json::json!({"event": "off", "reason": "x"})).is_ok());
        assert!(check_page_event(serde_json::json!("off")).is_err());
        assert!(check_page_event(serde_json::json!({"reason": "x"})).is_err());
        assert!(check_page_event(serde_json::json!({"event": ""})).is_err());
        assert!(check_page_event(serde_json::json!({"event": 1})).is_err());
        let large = serde_json::json!({"event": "off", "detail": "x".repeat(MAX_EVENT_BYTES)});
        assert!(check_page_event(large).is_err());
    }

    #[test]
    fn a_pcm_end_names_its_lane_window_status_and_the_end_of_its_detail() {
        let detail = format!(
            "{}Invalid data found when processing input",
            "x".repeat(400)
        );
        let fields = pcm_end_fields("flv", 42, "failed", Some(&detail));
        assert_eq!(fields["event"], "pcmEnd");
        assert_eq!(fields["lane"], "flv");
        assert_eq!(fields["window"], 42);
        assert_eq!(fields["status"], "failed");
        let kept = fields["detail"].as_str().unwrap();
        assert_eq!(kept.chars().count(), 300);
        assert!(kept.ends_with("Invalid data found when processing input"));
        let complete = pcm_end_fields("audio", 7, "complete", None);
        assert!(!complete.contains_key("detail"));
    }

    #[test]
    fn the_detail_of_a_pcm_end_keeps_its_end() {
        assert_eq!(tail("abcdef", 3), "def");
        assert_eq!(tail("ab", 3), "ab");
        assert_eq!(tail("ééé", 2), "éé");
    }
}
