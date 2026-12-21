//! The reader of the lines that a worker writes to its stdout (ADR 085, "The protocol of a
//! recognition", and condition 5 of "The processes of a recognition").
//!
//! Each line is one JSON object of the table of the protocol: `segment`, `progress`, `finished`
//! or `failed`, with exactly the fields of its kind. `finished` and `failed` are last lines: the
//! output must end after the first of them. The reader refuses the first line that breaks a rule,
//! and then stops reading, so the pipe closes and a worker that writes more gets an error:
//!
//! - a line longer than [`MAX_LINE`] bytes, without its line feed. The reader holds at most
//!   [`MAX_LINE`] + 1 bytes of a line: it refuses the line before it reads more of it;
//! - a line that is not a JSON object of the table. A JSON array in the place of an object, the
//!   line itself or a span of a segment, breaks the rule too ([`Object`]);
//! - a line after the last line;
//! - an output that ends inside a line, after bytes with no line feed.
//!
//! A JSON line may end with `\r` before its line feed, because JSON allows white space there.

use crate::speech::json::Object;
use crate::speech::recognition::cues::Segment;
use serde::Deserialize;
use std::io::{self, Read};

/// The longest line that the reader accepts, in bytes, without its line feed.
pub const MAX_LINE: usize = 1024 * 1024;

/// The bytes of one read of the stdout of the worker, at most.
const READ_CHUNK: usize = 64 * 1024;

/// One line of the protocol.
#[derive(Debug, Clone, PartialEq)]
pub enum WorkerLine {
    /// Recognized text, with times in seconds from the first sample of stdin.
    Segment(Segment),
    /// The worker has finished the audio up to this time, in seconds.
    Progress(f64),
    /// The last line of a recognition that worked.
    Finished,
    /// The last line of a recognition that failed, with the code and the detail of the worker.
    Failed { code: String, detail: String },
}

/// What the reader gives, in the order of the output.
#[derive(Debug, Clone, PartialEq)]
pub enum LineEvent {
    /// A line of the protocol.
    Line(WorkerLine),
    /// The output ended after its last line feed. No event follows.
    Ended,
    /// The output broke a rule of the module doc, which the text names. No event follows.
    Invalid(String),
    /// The output could not be read. No event follows.
    ReadFailed(String),
}

/// The fields of a `progress` line after `kind`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProgressFields {
    seconds: f64,
}

/// The fields of a `finished` line after `kind`: none.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FinishedFields {}

/// The fields of a `failed` line after `kind`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FailedFields {
    code: String,
    detail: String,
}

/// A line as JSON, by its `kind`.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum Wire {
    Segment(Segment),
    Progress(ProgressFields),
    Finished(FinishedFields),
    Failed(FailedFields),
}

/// Read one line of the protocol, without its line feed.
///
/// # Errors
///
/// The fault, when the line is not a JSON object of the table.
pub fn parse_line(line: &[u8]) -> Result<WorkerLine, String> {
    let Object(wire): Object<Wire> = serde_json::from_slice(line)
        .map_err(|error| format!("a line of the worker is not a line of the protocol: {error}"))?;
    Ok(match wire {
        Wire::Segment(segment) => WorkerLine::Segment(segment),
        Wire::Progress(ProgressFields { seconds }) => WorkerLine::Progress(seconds),
        Wire::Finished(FinishedFields {}) => WorkerLine::Finished,
        Wire::Failed(FailedFields { code, detail }) => WorkerLine::Failed { code, detail },
    })
}

/// Read the lines of `output` until its end or until the first fault, and give each event to
/// `emit` in order. A false answer of `emit`, for a job that no longer listens, stops the read.
/// The read stops after [`LineEvent::Ended`], [`LineEvent::Invalid`] and
/// [`LineEvent::ReadFailed`], so each of them is the last event.
pub fn read_lines(mut output: impl Read, emit: &mut dyn FnMut(LineEvent) -> bool) {
    // The bytes of the line that has no line feed yet: at most `MAX_LINE` + 1.
    let mut pending: Vec<u8> = Vec::new();
    let mut buffer = vec![0u8; READ_CHUNK];
    let mut last_line_seen = false;
    loop {
        // Never more than one byte past the longest line, so a longer line is refused before the
        // reader keeps more of it.
        let room = (MAX_LINE + 1 - pending.len()).min(READ_CHUNK);
        let count = match output.read(&mut buffer[..room]) {
            Ok(0) => {
                let _ = emit(if pending.is_empty() {
                    LineEvent::Ended
                } else {
                    LineEvent::Invalid(format!(
                        "the output of the worker ended inside a line, after {} bytes",
                        pending.len()
                    ))
                });
                return;
            }
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => {
                let _ = emit(LineEvent::ReadFailed(format!(
                    "the output of the worker cannot be read: {error}"
                )));
                return;
            }
        };
        let mut rest = &buffer[..count];
        while let Some(end) = rest.iter().position(|byte| *byte == b'\n') {
            pending.extend_from_slice(&rest[..end]);
            rest = &rest[end + 1..];
            let event = if pending.len() > MAX_LINE {
                LineEvent::Invalid(too_long())
            } else if last_line_seen {
                LineEvent::Invalid("the worker wrote a line after its last line".to_owned())
            } else {
                match parse_line(&pending) {
                    Ok(line) => {
                        last_line_seen =
                            matches!(line, WorkerLine::Finished | WorkerLine::Failed { .. });
                        LineEvent::Line(line)
                    }
                    Err(fault) => LineEvent::Invalid(fault),
                }
            };
            pending.clear();
            let stop = matches!(event, LineEvent::Invalid(_));
            if !emit(event) || stop {
                return;
            }
        }
        pending.extend_from_slice(rest);
        if pending.len() > MAX_LINE {
            let _ = emit(LineEvent::Invalid(too_long()));
            return;
        }
    }
}

fn too_long() -> String {
    format!("the worker wrote a line longer than {MAX_LINE} bytes")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::speech::recognition::cues::Span;

    fn events_of(output: &[u8]) -> Vec<LineEvent> {
        let mut events = Vec::new();
        read_lines(output, &mut |event| {
            events.push(event);
            true
        });
        events
    }

    /// A reader that gives its bytes in reads of at most `step` bytes, and counts the bytes that
    /// were read.
    struct Trickle<'a> {
        bytes: &'a [u8],
        step: usize,
        read: usize,
    }

    impl Read for Trickle<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let count = buffer
                .len()
                .min(self.step)
                .min(self.bytes.len() - self.read);
            buffer[..count].copy_from_slice(&self.bytes[self.read..self.read + count]);
            self.read += count;
            Ok(count)
        }
    }

    #[test]
    fn each_kind_of_the_table_is_a_line() {
        let output = concat!(
            r#"{"kind":"segment","start":0.5,"end":1.25,"text":"你好"}"#,
            "\n",
            r#"{"kind":"segment","start":1,"end":2,"text":"a b","spans":[{"start":1,"end":1.5,"text":"a"}]}"#,
            "\r\n",
            r#"{"kind":"progress","seconds":2.5}"#,
            "\n",
            r#"{"kind":"finished"}"#,
            "\n",
        );
        assert_eq!(
            events_of(output.as_bytes()),
            [
                LineEvent::Line(WorkerLine::Segment(Segment {
                    start: 0.5,
                    end: 1.25,
                    text: "你好".to_owned(),
                    spans: None,
                })),
                LineEvent::Line(WorkerLine::Segment(Segment {
                    start: 1.0,
                    end: 2.0,
                    text: "a b".to_owned(),
                    spans: Some(vec![Span {
                        start: 1.0,
                        end: 1.5,
                        text: "a".to_owned(),
                    }]),
                })),
                LineEvent::Line(WorkerLine::Progress(2.5)),
                LineEvent::Line(WorkerLine::Finished),
                LineEvent::Ended,
            ]
        );
        assert_eq!(
            events_of(
                b"{\"kind\":\"failed\",\"code\":\"modelLoadFailed\",\"detail\":\"no file\"}\n"
            ),
            [
                LineEvent::Line(WorkerLine::Failed {
                    code: "modelLoadFailed".to_owned(),
                    detail: "no file".to_owned(),
                }),
                LineEvent::Ended,
            ]
        );
        assert_eq!(events_of(b""), [LineEvent::Ended]);
    }

    #[test]
    fn a_line_that_is_not_an_object_of_the_table_is_refused_and_ends_the_read() {
        for line in [
            "not json",
            "",
            "[1]",
            r#""finished""#,
            r#"{"kind":"finished","extra":1}"#,
            r#"{"kind":"progress"}"#,
            r#"{"kind":"progress","seconds":"1"}"#,
            r#"{"kind":"progress","seconds":1,"total":2}"#,
            r#"{"kind":"segment","start":0,"end":1}"#,
            r#"{"kind":"segment","start":0,"end":1,"text":"a","words":[]}"#,
            r#"{"kind":"failed","code":"x"}"#,
            r#"{"kind":"probe","available":true}"#,
            r#"{"start":0,"end":1,"text":"a"}"#,
            r#"{"kind":"finished"} {"kind":"finished"}"#,
            // A JSON array in the place of an object, at each level. The derived readers of serde
            // take each of them.
            r#"["finished"]"#,
            r#"["progress",1]"#,
            r#"["segment",0,1,"a",null]"#,
            r#"{"kind":"segment","start":0,"end":1,"text":"a","spans":[[0,1,"a"]]}"#,
            r#"{"kind":"segment","start":0,"end":1,"text":"a","spans":[{"start":0,"end":1,"text":"a"},[0,1,"a"]]}"#,
            r#"{"kind":"segment","start":0,"end":1,"text":"a","spans":{"start":0,"end":1,"text":"a"}}"#,
        ] {
            let output = format!("{line}\n{{\"kind\":\"finished\"}}\n");
            let events = events_of(output.as_bytes());
            assert_eq!(events.len(), 1, "{line}: {events:?}");
            assert!(
                matches!(events[0], LineEvent::Invalid(_)),
                "{line}: {events:?}"
            );
        }
    }

    #[test]
    fn a_line_after_the_last_line_is_refused() {
        for last in [
            r#"{"kind":"finished"}"#,
            r#"{"kind":"failed","code":"readFailed","detail":""}"#,
        ] {
            let output = format!("{last}\n{{\"kind\":\"progress\",\"seconds\":1}}\n");
            let events = events_of(output.as_bytes());
            assert_eq!(events.len(), 2, "{events:?}");
            assert_eq!(
                events[1],
                LineEvent::Invalid("the worker wrote a line after its last line".to_owned())
            );
        }
    }

    #[test]
    fn an_output_that_ends_inside_a_line_is_refused() {
        assert_eq!(
            events_of(br#"{"kind":"finished"}"#),
            [LineEvent::Invalid(
                "the output of the worker ended inside a line, after 19 bytes".to_owned()
            )]
        );
    }

    #[test]
    fn a_line_of_the_longest_length_passes_and_a_longer_one_is_refused_before_more_is_read() {
        // A segment line of exactly `MAX_LINE` bytes.
        let head = r#"{"kind":"segment","start":0,"end":1,"text":""#;
        let tail = r#""}"#;
        let text = "a".repeat(MAX_LINE - head.len() - tail.len());
        let longest = format!("{head}{text}{tail}\n{{\"kind\":\"finished\"}}\n");
        let events = events_of(longest.as_bytes());
        assert!(matches!(events[0], LineEvent::Line(WorkerLine::Segment(_))));
        assert_eq!(
            events[1..],
            [LineEvent::Line(WorkerLine::Finished), LineEvent::Ended]
        );

        // One byte more, then far more: the reader stops one byte past the longest line.
        let longer = format!("{head}a{text}{}{tail}\n", "b".repeat(4 * MAX_LINE));
        for step in [1, 7, 4096, READ_CHUNK, 3 * READ_CHUNK] {
            let mut reader = Trickle {
                bytes: longer.as_bytes(),
                step,
                read: 0,
            };
            let mut events = Vec::new();
            read_lines(&mut reader, &mut |event| {
                events.push(event);
                true
            });
            assert_eq!(events, [LineEvent::Invalid(too_long())], "{step}");
            assert_eq!(reader.read, MAX_LINE + 1, "{step}");
        }

        // A long line with its line feed in the same read is refused too.
        let fed = format!("{head}a{text}{tail}\n");
        assert_eq!(events_of(fed.as_bytes()), [LineEvent::Invalid(too_long())]);
    }

    #[test]
    fn a_job_that_no_longer_listens_stops_the_read() {
        let output = "{\"kind\":\"progress\",\"seconds\":1}\n".repeat(3);
        let mut events = Vec::new();
        read_lines(output.as_bytes(), &mut |event| {
            events.push(event);
            false
        });
        assert_eq!(events, [LineEvent::Line(WorkerLine::Progress(1.0))]);
    }

    #[test]
    fn a_read_that_fails_ends_the_read() {
        struct Failing;
        impl Read for Failing {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("broken"))
            }
        }
        assert_eq!(
            events_of_reader(Failing),
            [LineEvent::ReadFailed(
                "the output of the worker cannot be read: broken".to_owned()
            )]
        );
    }

    fn events_of_reader(reader: impl Read) -> Vec<LineEvent> {
        let mut events = Vec::new();
        read_lines(reader, &mut |event| {
            events.push(event);
            true
        });
        events
    }
}
