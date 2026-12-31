//! The segments that wait for their recognition in the transcribe worker, and the lines that the
//! worker writes for them (ADR 085, "The workers"; ADR 092, "The batches").
//!
//! The queue keeps each final segment with its audio, in the order of the audio. It gives the
//! segments to a [`Transcribe`] in batches: a full batch as soon as it has one, and the rest at the
//! end of the audio. On macOS a full batch is one segment, so no segment ever waits there.
//!
//! The lines have the same form and order for each size of a batch: for each segment, its
//! `segment` line, when it has text, and then a `progress` line up to the start of the next
//! segment. So the value of `progress` is never after the start of the first segment that waits,
//! and it never goes back.
//!
//! The model can write [`SILENCE_MARKER`] in a text. The queue removes it, so a segment with only
//! markers has no text.
//!
//! Nothing here calls transcribe.cpp, so the tests run with a [`Transcribe`] of their own.

use std::collections::VecDeque;
use std::io::{self, Write};

use super::failure::{Failure, Stop};
use super::protocol::Output;
use super::segmenter::Segment;
use super::SAMPLE_RATE;

/// The growth of the finished audio that gives a `progress` line between segments.
///
/// The worker checks it once after each chunk of stdin, one read of at most 1 s of audio, and
/// writes `progress` when the finished audio has grown by this much or more since the last line.
/// While no segment is open or waits, the finished audio stops 30 ms (the padding) before the end
/// of the whole frames, so after the first chunk of silence it is still under 1 s, and the lines
/// come about every second chunk: with 1 s chunks of silence, at 1.954 s, 3.970 s and so on. Each
/// segment also gets a line after its own line, and the last line before `finished` is at the end
/// of the audio. A segment that is open or waits holds the finished audio at its padded start.
const PROGRESS_STEP: u64 = SAMPLE_RATE;

/// What Fun-ASR-Nano writes for silence. transcribe.cpp leaves it in the text.
const SILENCE_MARKER: &str = "/sil";

/// Recognizes segments. The recognizer of each platform is one.
pub(super) trait Transcribe {
    /// The number of segments in a full batch, at least 1. A call of [`Self::transcribe`] can make
    /// it smaller.
    fn largest_batch(&self) -> usize;

    /// The texts of the first segments of `audio`, which has at least one segment and at most
    /// [`Self::largest_batch`]. It gives at least one text. It gives fewer texts than there are
    /// segments when it had to take a smaller batch, and the caller then gives the other segments
    /// again.
    fn transcribe(&mut self, audio: &[&[f32]]) -> Result<Vec<String>, Failure>;
}

/// A final segment that waits, with its audio.
struct WaitingSegment {
    segment: Segment,
    audio: Vec<f32>,
}

/// The segments that wait, in the order of the audio, and the last `progress` line.
#[derive(Default)]
pub(super) struct SegmentQueue {
    waiting: VecDeque<WaitingSegment>,
    /// The value of the last `progress` line, so that each line is later than the one before.
    written: Option<u64>,
}

impl SegmentQueue {
    /// Adds a final segment. The segments come in the order of the audio and do not overlap.
    pub(super) fn push(&mut self, segment: Segment, audio: Vec<f32>) {
        self.waiting.push_back(WaitingSegment { segment, audio });
    }

    /// Recognizes each full batch, and writes the lines of its segments. `decided` is the sample
    /// before which all the audio is in a final segment or in no segment.
    pub(super) fn recognize_full_batches<W: Write>(
        &mut self,
        transcriber: &mut impl Transcribe,
        decided: u64,
        output: &mut Output<W>,
    ) -> Result<(), Stop> {
        // The size is read again for each batch, because a batch that failed can make it smaller.
        while self.waiting.len() >= transcriber.largest_batch() {
            self.recognize_batch(transcriber, decided, output)?;
        }
        Ok(())
    }

    /// Recognizes every segment that waits, at the end of the audio.
    pub(super) fn recognize_the_rest<W: Write>(
        &mut self,
        transcriber: &mut impl Transcribe,
        decided: u64,
        output: &mut Output<W>,
    ) -> Result<(), Stop> {
        while !self.waiting.is_empty() {
            self.recognize_batch(transcriber, decided, output)?;
        }
        Ok(())
    }

    /// Recognizes the first segments that wait, at most a full batch, and then writes their lines.
    fn recognize_batch<W: Write>(
        &mut self,
        transcriber: &mut impl Transcribe,
        decided: u64,
        output: &mut Output<W>,
    ) -> Result<(), Stop> {
        let audio: Vec<&[f32]> = self
            .waiting
            .iter()
            .take(transcriber.largest_batch())
            .map(|waiting| waiting.audio.as_slice())
            .collect();
        for text in transcriber.transcribe(&audio)? {
            let Some(WaitingSegment { segment, .. }) = self.waiting.pop_front() else {
                break;
            };
            let text = without_silence_markers(&text);
            let text = text.trim();
            if !text.is_empty() {
                output.segment(segment.start, segment.end, text)?;
            }
            // `decided` can be before the end of the last segment when the audio ends inside its
            // padding.
            let finished = self.finished_until(decided).max(segment.end);
            self.advance(finished, output)?;
        }
        Ok(())
    }

    /// The audio before this sample is finished: up to the first segment that waits, which has no
    /// line yet, or else up to `decided`.
    fn finished_until(&self, decided: u64) -> u64 {
        self.waiting
            .front()
            .map_or(decided, |waiting| waiting.segment.start)
    }

    /// Writes a `progress` line after a chunk of the audio, when the finished audio is at least
    /// [`PROGRESS_STEP`] later than the last line.
    pub(super) fn step<W: Write>(
        &mut self,
        decided: u64,
        output: &mut Output<W>,
    ) -> io::Result<()> {
        let finished = self.finished_until(decided);
        if finished >= self.written.unwrap_or(0) + PROGRESS_STEP {
            self.advance(finished, output)?;
        }
        Ok(())
    }

    /// Writes a `progress` line for `samples` when it is later than the last line, or when no line
    /// has been written.
    pub(super) fn advance<W: Write>(
        &mut self,
        samples: u64,
        output: &mut Output<W>,
    ) -> io::Result<()> {
        if self.written.is_some_and(|written| samples <= written) {
            return Ok(());
        }
        output.progress(samples)?;
        self.written = Some(samples);
        Ok(())
    }
}

/// `text` with a space in place of each [`SILENCE_MARKER`], as FunASR does, so that the words on
/// its two sides stay apart. Rule 1 of the cues then removes the spaces that are too many.
///
/// Before an ASCII letter it is the start of a word, such as `/silver`, and stays. A CJK character
/// or a digit can follow a marker with no space between them.
fn without_silence_markers(text: &str) -> String {
    let mut pieces = text.split(SILENCE_MARKER);
    let mut cleaned = pieces.next().unwrap_or_default().to_owned();
    for piece in pieces {
        let in_word = piece.starts_with(|next: char| next.is_ascii_alphabetic());
        cleaned.push_str(if in_word { SILENCE_MARKER } else { " " });
        cleaned.push_str(piece);
    }
    cleaned
}

#[cfg(test)]
mod tests {
    use super::super::failure::RECOGNITION_FAILED;
    use super::*;

    const SECOND: u64 = SAMPLE_RATE;

    /// Gives the text of each segment from the first sample of its audio, and records the size of
    /// each batch.
    struct Texts {
        largest: usize,
        batches: Vec<usize>,
        /// The size to which the next batch is cut, as after a batch that had no memory.
        cut: Option<usize>,
        fails: bool,
    }

    impl Texts {
        fn new(largest: usize) -> Self {
            Self {
                largest,
                batches: Vec::new(),
                cut: None,
                fails: false,
            }
        }
    }

    impl Transcribe for Texts {
        fn largest_batch(&self) -> usize {
            self.largest
        }

        fn transcribe(&mut self, audio: &[&[f32]]) -> Result<Vec<String>, Failure> {
            assert!(!audio.is_empty() && audio.len() <= self.largest);
            if self.fails {
                return Err(Failure::new(RECOGNITION_FAILED, "a test"));
            }
            if let Some(cut) = self.cut.take() {
                self.largest = cut;
            }
            let count = audio.len().min(self.largest);
            self.batches.push(count);
            Ok(audio[..count]
                .iter()
                .map(|audio| match audio[0] {
                    0.0 => "  ".to_owned(),
                    number => format!(" text {number} "),
                })
                .collect())
        }
    }

    /// The segment `number`, 2 s long, with a gap of 1 s before it. Segment 0 has no text.
    fn segment(number: u64) -> (Segment, Vec<f32>) {
        let start = number * 3 * SECOND + SECOND;
        let segment = Segment {
            start,
            end: start + 2 * SECOND,
        };
        (segment, vec![number as f32; 4])
    }

    fn push(queue: &mut SegmentQueue, numbers: std::ops::Range<u64>) {
        for number in numbers {
            let (segment, audio) = segment(number);
            queue.push(segment, audio);
        }
    }

    /// The lines as `s<start>-<end> <text>` and `p<seconds>`.
    fn lines(output: &[u8]) -> Vec<String> {
        std::str::from_utf8(output)
            .expect("UTF-8")
            .lines()
            .map(|line| {
                let line: serde_json::Value = serde_json::from_str(line).expect("a JSON line");
                match line["kind"].as_str() {
                    Some("segment") => format!(
                        "s{}-{} {}",
                        line["start"],
                        line["end"],
                        line["text"].as_str().expect("a text")
                    ),
                    Some("progress") => format!("p{}", line["seconds"]),
                    _ => panic!("unexpected line {line}"),
                }
            })
            .collect()
    }

    #[test]
    fn with_a_batch_of_one_each_segment_gets_its_lines_at_once() {
        let mut queue = SegmentQueue::default();
        let mut transcriber = Texts::new(1);
        let mut bytes = Vec::new();
        let mut output = Output::new(&mut bytes);

        // Three segments became final in one chunk, and the audio is decided up to 13 s.
        push(&mut queue, 1..4);
        queue
            .recognize_full_batches(&mut transcriber, 13 * SECOND, &mut output)
            .expect("the batches work");
        queue.step(13 * SECOND, &mut output).expect("a write");
        assert_eq!(transcriber.batches, [1, 1, 1]);
        assert_eq!(
            lines(&bytes),
            [
                "s4-6 text 1",
                "p7",
                "s7-9 text 2",
                "p10",
                "s10-12 text 3",
                "p13"
            ]
        );
    }

    #[test]
    fn a_segment_waits_until_its_batch_is_full_and_holds_the_progress() {
        let mut queue = SegmentQueue::default();
        let mut transcriber = Texts::new(3);
        let mut bytes = Vec::new();
        let mut output = Output::new(&mut bytes);

        // Before the first segment, the progress follows the audio.
        queue.step(SECOND - 1, &mut output).expect("a write");
        queue.step(2 * SECOND, &mut output).expect("a write");
        // Segment 1 starts at 4 s. While it waits, the progress stops there.
        for (number, decided) in [(1, 6), (2, 9)] {
            push(&mut queue, number..number + 1);
            queue
                .recognize_full_batches(&mut transcriber, decided * SECOND, &mut output)
                .expect("nothing to recognize");
            queue.step(decided * SECOND, &mut output).expect("a write");
        }
        assert!(transcriber.batches.is_empty());
        // The third segment fills the batch, and a fourth one waits again.
        push(&mut queue, 3..5);
        queue
            .recognize_full_batches(&mut transcriber, 15 * SECOND, &mut output)
            .expect("the batch works");
        queue.step(15 * SECOND, &mut output).expect("a write");
        assert_eq!(transcriber.batches, [3]);
        // The end of the audio gives the rest, although the batch is not full.
        queue
            .recognize_the_rest(&mut transcriber, 20 * SECOND, &mut output)
            .expect("the batch works");
        queue.advance(20 * SECOND, &mut output).expect("a write");
        assert_eq!(transcriber.batches, [3, 1]);
        assert_eq!(
            lines(&bytes),
            [
                "p2",
                "p4",
                "s4-6 text 1",
                "p7",
                "s7-9 text 2",
                "p10",
                "s10-12 text 3",
                "p13",
                "s13-15 text 4",
                "p20"
            ]
        );
    }

    #[test]
    fn a_smaller_batch_keeps_the_order_and_loses_no_segment() {
        let mut queue = SegmentQueue::default();
        let mut transcriber = Texts::new(4);
        transcriber.cut = Some(2);
        let mut bytes = Vec::new();
        let mut output = Output::new(&mut bytes);

        push(&mut queue, 1..6);
        queue
            .recognize_full_batches(&mut transcriber, 20 * SECOND, &mut output)
            .expect("the batches work");
        // The batch of four was cut to two, and two more segments then make a full batch.
        assert_eq!(transcriber.batches, [2, 2]);
        queue
            .recognize_the_rest(&mut transcriber, 20 * SECOND, &mut output)
            .expect("the batch works");
        assert_eq!(transcriber.batches, [2, 2, 1]);
        let texts: Vec<String> = lines(&bytes)
            .into_iter()
            .filter(|line| line.starts_with('s'))
            .collect();
        assert_eq!(
            texts,
            [
                "s4-6 text 1",
                "s7-9 text 2",
                "s10-12 text 3",
                "s13-15 text 4",
                "s16-18 text 5"
            ]
        );
    }

    #[test]
    fn a_smaller_batch_at_the_end_of_the_audio_loses_no_segment() {
        let mut queue = SegmentQueue::default();
        let mut transcriber = Texts::new(4);
        transcriber.cut = Some(2);
        let mut bytes = Vec::new();
        let mut output = Output::new(&mut bytes);

        push(&mut queue, 1..4);
        queue
            .recognize_the_rest(&mut transcriber, 12 * SECOND, &mut output)
            .expect("the batches work");
        // The three segments that were left did not fit into the smaller batch.
        assert_eq!(transcriber.batches, [2, 1]);
        assert_eq!(
            lines(&bytes),
            [
                "s4-6 text 1",
                "p7",
                "s7-9 text 2",
                "p10",
                "s10-12 text 3",
                "p12"
            ]
        );
    }

    #[test]
    fn a_segment_with_no_text_gives_only_progress() {
        let mut queue = SegmentQueue::default();
        let mut bytes = Vec::new();
        let mut output = Output::new(&mut bytes);
        push(&mut queue, 0..2);
        queue
            .recognize_the_rest(&mut Texts::new(8), 6 * SECOND, &mut output)
            .expect("the batch works");
        assert_eq!(lines(&bytes), ["p4", "s4-6 text 1", "p6"]);
    }

    /// Gives `texts` to the segments in their order, as the model wrote them.
    struct RawTexts {
        largest: usize,
        texts: Vec<&'static str>,
    }

    impl Transcribe for RawTexts {
        fn largest_batch(&self) -> usize {
            self.largest
        }

        fn transcribe(&mut self, audio: &[&[f32]]) -> Result<Vec<String>, Failure> {
            let texts = self.texts.drain(..audio.len());
            Ok(texts.map(str::to_owned).collect())
        }
    }

    #[test]
    fn a_segment_with_only_silence_markers_gives_only_progress() {
        for largest in [1, 16] {
            let mut queue = SegmentQueue::default();
            let mut transcriber = RawTexts {
                largest,
                texts: vec![
                    "before",
                    "/sil",
                    " /sil /sil\n",
                    "/sil/sil",
                    "/sil你好/sil世界 /sil",
                ],
            };
            let mut bytes = Vec::new();
            let mut output = Output::new(&mut bytes);
            push(&mut queue, 1..6);
            queue
                .recognize_full_batches(&mut transcriber, 19 * SECOND, &mut output)
                .expect("the batches work");
            queue
                .recognize_the_rest(&mut transcriber, 19 * SECOND, &mut output)
                .expect("the batch works");
            assert_eq!(
                lines(&bytes),
                [
                    "s4-6 before",
                    "p7",
                    "p10",
                    "p13",
                    "p16",
                    "s16-18 你好 世界",
                    "p19"
                ],
                "batches of {largest}"
            );
        }
    }

    #[test]
    fn a_silence_marker_becomes_a_space_and_other_text_stays() {
        for (raw, cleaned) in [
            ("one/sil two", "one  two"),
            ("one/sil/sil2", "one  2"),
            ("你好/sil世界", "你好 世界"),
            ("你好/sil。", "你好 。"),
            ("/sil/silver/sil", " /silver "),
        ] {
            assert_eq!(without_silence_markers(raw), cleaned, "{raw:?}");
        }
        for text in ["", "你好，  世界。", "a silver/silk and/or sil / 1/2"] {
            assert_eq!(without_silence_markers(text), text);
        }
    }

    #[test]
    fn the_progress_never_goes_back_and_never_stops_inside_a_written_segment() {
        let mut queue = SegmentQueue::default();
        let mut bytes = Vec::new();
        let mut output = Output::new(&mut bytes);
        // The audio ends with the segment, so it is decided only up to 30 ms before its end.
        push(&mut queue, 1..2);
        queue
            .recognize_the_rest(&mut Texts::new(1), 6 * SECOND - 480, &mut output)
            .expect("the batch works");
        queue.advance(5 * SECOND, &mut output).expect("a write");
        queue.advance(6 * SECOND, &mut output).expect("a write");
        assert_eq!(lines(&bytes), ["s4-6 text 1", "p6"]);
    }

    #[test]
    fn a_batch_that_fails_writes_no_line() {
        let mut queue = SegmentQueue::default();
        let mut transcriber = Texts::new(2);
        transcriber.fails = true;
        let mut bytes = Vec::new();
        let mut output = Output::new(&mut bytes);
        push(&mut queue, 1..3);
        let stop = queue
            .recognize_full_batches(&mut transcriber, 9 * SECOND, &mut output)
            .expect_err("the batch fails");
        assert!(matches!(stop, Stop::Failed(failure) if failure.code == RECOGNITION_FAILED));
        assert!(bytes.is_empty());
    }
}
