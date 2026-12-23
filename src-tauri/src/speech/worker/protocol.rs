//! The lines that the transcribe worker writes to stdout (ADR 085, "The protocol of a
//! recognition").
//!
//! Each line is one JSON object, and the worker flushes it at once, so the parent reads each
//! line as soon as it exists:
//!
//! - `{"kind":"segment","start":s,"end":s,"text":"…"}`: recognized text. The transcribe worker
//!   gives no `spans`.
//! - `{"kind":"progress","seconds":s}`: the worker has finished the audio up to there.
//! - `{"kind":"finished"}`: the last line of a recognition that worked.
//! - `{"kind":"failed","code":"…","detail":"…"}`: the last line of a recognition that failed.
//!
//! A time is in seconds from the first sample of stdin. The one exception to the JSON lines is
//! the answer to `--version`, a line of plain text that the check of the bundle reads.
//!
//! The lines are made by hand rather than through `serde_json::Value`, for two reasons: the
//! fields keep the order above, and a time is the exact decimal value of a count of samples
//! (see [`seconds`]) rather than a float. `serde_json` still escapes each string.

use std::io::{self, Write};

#[cfg(any(target_os = "macos", windows, test))]
use super::SAMPLE_RATE;

/// Writes the lines of the protocol to the parent.
pub(super) struct Output<W: Write> {
    inner: W,
}

impl<W: Write> Output<W> {
    pub(super) fn new(inner: W) -> Self {
        Self { inner }
    }

    /// A segment from sample `start` up to sample `end`, with its text.
    #[cfg(any(target_os = "macos", windows, test))]
    pub(super) fn segment(&mut self, start: u64, end: u64, text: &str) -> io::Result<()> {
        self.line(&format!(
            r#"{{"kind":"segment","start":{},"end":{},"text":{}}}"#,
            seconds(start),
            seconds(end),
            json_string(text)
        ))
    }

    /// The audio before sample `samples` is finished.
    #[cfg(any(target_os = "macos", windows, test))]
    pub(super) fn progress(&mut self, samples: u64) -> io::Result<()> {
        self.line(&format!(
            r#"{{"kind":"progress","seconds":{}}}"#,
            seconds(samples)
        ))
    }

    #[cfg(any(target_os = "macos", windows, test))]
    pub(super) fn finished(&mut self) -> io::Result<()> {
        self.line(r#"{"kind":"finished"}"#)
    }

    pub(super) fn failed(&mut self, code: &str, detail: &str) -> io::Result<()> {
        self.line(&format!(
            r#"{{"kind":"failed","code":{},"detail":{}}}"#,
            json_string(code),
            json_string(detail)
        ))
    }

    /// The answer to `--version`: the name and the version of the library on one line of plain
    /// text, for the check of the bundle (ADR 085, "Checks of the bundle").
    #[cfg(any(target_os = "macos", windows, test))]
    pub(super) fn version(&mut self, library_version: &str) -> io::Result<()> {
        self.line(&format!("transcribe.cpp {library_version}"))
    }

    /// Assembles `line` and a line feed in one buffer, gives the buffer to `write_all`, and then
    /// flushes. `write_all` calls `write` again after a short write, so a line can take more than
    /// one system call. Only this writer writes to the protocol, from one thread, so nothing else
    /// comes between the parts of a line.
    fn line(&mut self, line: &str) -> io::Result<()> {
        let mut bytes = Vec::with_capacity(line.len() + 1);
        bytes.extend_from_slice(line.as_bytes());
        bytes.push(b'\n');
        self.inner.write_all(&bytes)?;
        self.inner.flush()
    }
}

/// A JSON string. `serde_json` escapes the quote, the backslash and each control character, and
/// writes every other character as UTF-8.
fn json_string(text: &str) -> String {
    serde_json::Value::from(text).to_string()
}

/// The seconds of `samples` samples at 16000 Hz, as a JSON number.
///
/// One sample is exactly 0.0000625 s, so each count has a finite decimal form with at most seven
/// digits after the point. The worker writes that form, with no trailing zero. A parser then gets
/// the nearest double to the exact time, and two different counts never print the same.
#[cfg(any(target_os = "macos", windows, test))]
fn seconds(samples: u64) -> String {
    let whole = samples / SAMPLE_RATE;
    let fraction = samples % SAMPLE_RATE;
    if fraction == 0 {
        return whole.to_string();
    }
    // fraction / 16000 = fraction * 625 / 10^7.
    let digits = format!("{:07}", fraction * 625);
    format!("{whole}.{}", digits.trim_end_matches('0'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(write: impl FnOnce(&mut Output<&mut Vec<u8>>) -> io::Result<()>) -> String {
        let mut bytes = Vec::new();
        write(&mut Output::new(&mut bytes)).expect("a write to memory works");
        String::from_utf8(bytes).expect("the protocol is UTF-8")
    }

    #[test]
    fn seconds_are_the_exact_decimal_value_of_the_samples() {
        assert_eq!(seconds(0), "0");
        assert_eq!(seconds(1), "0.0000625");
        assert_eq!(seconds(8), "0.0005");
        assert_eq!(seconds(480), "0.03");
        assert_eq!(seconds(8_000), "0.5");
        assert_eq!(seconds(16_000), "1");
        assert_eq!(seconds(24_000), "1.5");
        assert_eq!(seconds(160_256), "10.016");
        assert_eq!(seconds(46_376_000), "2898.5");
        assert_eq!(seconds(46_376_001), "2898.5000625");
        assert_eq!(seconds(u64::MAX), "1152921504606846.9759375");
        for samples in [1, 3, 7_999, 15_999, 123_456_789] {
            let parsed: f64 = seconds(samples).parse().expect("a number");
            assert_eq!(parsed, samples as f64 / 16_000.0);
        }
    }

    #[test]
    fn each_line_is_one_json_object_with_a_line_feed() {
        assert_eq!(
            written(|output| output.segment(480, 24_000, "你好，世界。")),
            "{\"kind\":\"segment\",\"start\":0.03,\"end\":1.5,\"text\":\"你好，世界。\"}\n"
        );
        assert_eq!(
            written(|output| output.progress(80_000)),
            "{\"kind\":\"progress\",\"seconds\":5}\n"
        );
        assert_eq!(
            written(|output| output.finished()),
            "{\"kind\":\"finished\"}\n"
        );
        assert_eq!(
            written(|output| output.failed("invalidAudio", "sample 3 is not finite")),
            "{\"kind\":\"failed\",\"code\":\"invalidAudio\",\"detail\":\"sample 3 is not finite\"}\n"
        );
    }

    #[test]
    fn text_is_escaped_and_reads_back_the_same() {
        let text =
            "a \"quote\", a back\\slash,\na line feed, a tab\t, \u{1} \u{7f}, 日本語, 😀, \u{2028}";
        let line = written(|output| output.segment(0, 16_000, text));
        assert!(line.ends_with("}\n"));
        assert_eq!(line.matches('\n').count(), 1, "one line: {line}");
        assert!(line.contains(r#"a \"quote\", a back\\slash,\na line feed, a tab\t, \u0001"#));
        // Non-ASCII text stays UTF-8.
        assert!(line.contains("日本語, 😀"));
        let value: serde_json::Value = serde_json::from_str(&line).expect("valid JSON");
        assert_eq!(value["kind"], "segment");
        assert_eq!(value["start"], 0);
        assert_eq!(value["end"], 1);
        assert_eq!(value["text"], text);

        let detail = "the model at \"/tmp/a\nb\" failed";
        let value: serde_json::Value =
            serde_json::from_str(&written(|output| output.failed("modelLoadFailed", detail)))
                .expect("valid JSON");
        assert_eq!(value["code"], "modelLoadFailed");
        assert_eq!(value["detail"], detail);
    }

    #[test]
    fn the_version_is_one_line_of_plain_text() {
        assert_eq!(
            written(|output| output.version("0.6.0")),
            "transcribe.cpp 0.6.0\n"
        );
    }

    #[test]
    fn a_failed_write_is_an_error() {
        struct Closed;
        impl Write for Closed {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::Error::from(io::ErrorKind::BrokenPipe))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let error = Output::new(Closed)
            .finished()
            .expect_err("the pipe is closed");
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    }
}
