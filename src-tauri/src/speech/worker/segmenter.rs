//! The speech segments of the transcribe worker (ADR 085, "The workers").
//!
//! The stream form of the Silero VAD gives one speech probability for each frame of the audio,
//! and the caller makes the segments. ADR 085 states the rules, and [`Segmenter`] applies them
//! one frame at a time:
//!
//! - A segment starts at the first frame with a probability of 0.5 or more.
//! - It ends when the probability stays under 0.35 for 300 ms. The end is the start of that run
//!   of frames. A frame of 0.35 or more inside the run starts the count again, so a segment that
//!   has started stays open between the two thresholds.
//! - A segment shorter than 250 ms is dropped.
//! - When a segment reaches 10 s, it ends at the frame with the lowest probability in its last
//!   3 s, and the next segment starts at the next frame.
//! - At the end of the audio, the last partial frame gets the probability that the flush of the
//!   stream gives, and an open segment ends at the last sample.
//! - Each segment gets 30 ms more at each end, but never past the middle of the gap to the
//!   neighbouring segment, and never past the ends of the audio.
//!
//! Each rule counts in samples, not in frames. A frame `i` covers the samples from `i * frame` up
//! to `(i + 1) * frame`, and the partial frame of the flush ends at the last sample. "Stays under
//! 0.35 for 300 ms" therefore means that the frames of the run cover at least 300 ms: 10 frames
//! of 512 samples (320 ms), because 9 frames cover only 288 ms. "Reaches 10 s" means that the
//! frames of the segment cover at least 10 s, which the 313th frame of 512 samples does.
//!
//! ADR 085 leaves one choice open, and this module makes it: the split segment ends at the
//! *start* of the frame with the lowest probability, as a segment that ends by silence ends at
//! the start of its quiet run. The next segment starts at the frame after it, so that frame lies
//! in the gap between the two. Their padding meets in the middle of the gap, which is the middle
//! of the frame with the lowest probability. With equal probabilities, the earliest frame wins,
//! as `min` does in Python.
//!
//! # When a segment is final
//!
//! The worker recognizes each segment as soon as nothing can change it any more, and keeps only
//! the audio that a segment can still need ([`Segmenter::needed_from`]). The start and its
//! padding are final when the segment opens, because the segment before it has already been kept
//! or dropped. The padding of the end depends on the next segment that is kept. That segment
//! starts at least 300 ms after a segment that ends by silence, so such a segment is final at
//! once. After a split, the next segment starts one frame later, and the middle of that gap
//! limits the padding only if the next segment is kept. The split segment therefore waits until
//! the next segment is surely longer than 250 ms, or until it ends shorter.

use super::SAMPLE_RATE;

/// A count of samples at 16000 Hz for a duration in milliseconds. Each duration of this module is
/// a whole number of samples.
const fn samples_of_ms(ms: u64) -> u64 {
    SAMPLE_RATE * ms / 1_000
}

/// A frame with this probability or more starts a segment.
const START_PROBABILITY: f32 = 0.5;

/// Inside a segment, a frame with a probability under this value is quiet.
const QUIET_PROBABILITY: f32 = 0.35;

/// How long the quiet frames must last to end a segment.
const QUIET_TO_END: u64 = samples_of_ms(300);

/// A segment shorter than this is dropped.
const SHORTEST_SEGMENT: u64 = samples_of_ms(250);

/// A segment that reaches this length is split.
const LONGEST_SEGMENT: u64 = samples_of_ms(10_000);

/// The split searches the frames that start in this last part of the segment.
const SPLIT_SEARCH: u64 = samples_of_ms(3_000);

/// The padding at each end of a segment.
const PADDING: u64 = samples_of_ms(30);

/// A final speech segment, in samples from the first sample of the audio, with its padding: the
/// samples from `start` up to `end`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Segment {
    pub(crate) start: u64,
    pub(crate) end: u64,
}

/// The segment that is open.
#[derive(Debug)]
struct OpenSegment {
    /// The index of its first frame.
    first_frame: u64,
    /// Its start with the padding, which is final when it opens.
    padded_start: u64,
    /// The probability of each of its frames, from `first_frame` on. A split searches the last 3 s
    /// of it, and passes the frames after the cut to the next segment. A segment holds at most
    /// 10 s and one frame: the frame that reaches 10 s is stored before the split, so with frames
    /// of 512 samples this holds up to 313 probabilities (160,256 samples, 10.016 s).
    probabilities: Vec<f32>,
    /// The first frame of the run of quiet frames that ends with the last frame, if the last
    /// frame is quiet.
    quiet_from: Option<u64>,
}

/// A segment that is kept, and whose padded end is not final yet.
#[derive(Debug, Clone, Copy)]
struct KeptSegment {
    padded_start: u64,
    /// The end without the padding.
    end: u64,
}

/// Makes the speech segments from the probabilities of the frames, as the module comment states.
#[derive(Debug)]
pub(crate) struct Segmenter {
    /// The samples of one frame.
    frame: u64,
    /// The index of the next frame.
    next_frame: u64,
    /// The end of the last frame so far, in samples.
    scored_end: u64,
    open: Option<OpenSegment>,
    /// The last kept segment, while its padded end waits for the next kept segment.
    waiting: Option<KeptSegment>,
    /// The end without the padding of the last kept segment. The padding of the next segment
    /// stops at the middle of the gap to it.
    last_kept_end: Option<u64>,
}

impl Segmenter {
    /// A segmenter for frames of `frame_samples` samples, 512 for the Silero VAD.
    pub(crate) fn new(frame_samples: u64) -> Self {
        assert!(frame_samples > 0, "a VAD frame has at least one sample");
        Self {
            frame: frame_samples,
            next_frame: 0,
            scored_end: 0,
            open: None,
            waiting: None,
            last_kept_end: None,
        }
    }

    /// The index of the frame that the next probability is for.
    pub(crate) fn next_frame(&self) -> u64 {
        self.next_frame
    }

    /// Takes the probability of the next whole frame, and appends each segment that becomes
    /// final to `finals`, in the order of the audio.
    pub(crate) fn push(&mut self, probability: f32, finals: &mut Vec<Segment>) {
        let frame = self.next_frame;
        self.step(frame, probability, (frame + 1) * self.frame, finals);
    }

    /// Ends the audio after `total_samples` samples, and appends the remaining segments to
    /// `finals`. `last_partial` is the probability that the flush of the stream gave for the last
    /// partial frame, if the audio ends inside a frame.
    pub(crate) fn finish(
        &mut self,
        last_partial: Option<f32>,
        total_samples: u64,
        finals: &mut Vec<Segment>,
    ) {
        if let Some(probability) = last_partial {
            let frame = self.next_frame;
            self.step(frame, probability, total_samples, finals);
        }
        self.scored_end = total_samples;
        if let Some(open) = self.open.take() {
            // An open segment ends at the last sample (ADR 085). A segment that a split started
            // after the last sample has no audio, and the length rule drops it.
            let start = open.first_frame * self.frame;
            self.close(start, open.padded_start, total_samples.max(start), finals);
        }
        if let Some(waiting) = self.waiting.take() {
            finals.push(Segment {
                start: waiting.padded_start,
                end: (waiting.end + PADDING).min(total_samples),
            });
        }
    }

    /// The first sample that a segment can still need: the padded start of the segment that waits
    /// or is open, or else the padding before the next frame. The audio before it is finished:
    /// it is in a final segment or in no segment.
    pub(crate) fn needed_from(&self) -> u64 {
        let needed = match (&self.waiting, &self.open) {
            (Some(waiting), _) => waiting.padded_start,
            (None, Some(open)) => open.padded_start,
            (None, None) => self.scored_end.saturating_sub(PADDING),
        };
        needed.min(self.scored_end)
    }

    /// Applies the rules to frame `frame`, which ends at sample `frame_end`.
    fn step(&mut self, frame: u64, probability: f32, frame_end: u64, finals: &mut Vec<Segment>) {
        self.next_frame = frame + 1;
        self.scored_end = frame_end;
        match self.open.take() {
            None => {
                if probability >= START_PROBABILITY {
                    self.open_segment(frame, vec![probability], None);
                }
            }
            Some(mut open) => {
                open.probabilities.push(probability);
                if probability < QUIET_PROBABILITY {
                    open.quiet_from.get_or_insert(frame);
                } else {
                    open.quiet_from = None;
                }
                let start = open.first_frame * self.frame;
                match open.quiet_from {
                    Some(quiet) if frame_end - quiet * self.frame >= QUIET_TO_END => {
                        self.close(start, open.padded_start, quiet * self.frame, finals);
                    }
                    _ if frame_end - start >= LONGEST_SEGMENT => {
                        self.split(open, frame_end, finals)
                    }
                    _ => self.open = Some(open),
                }
            }
        }
        self.settle_waiting(finals);
    }

    /// Ends a segment of 10 s or more at the frame with the lowest probability in its last 3 s,
    /// and opens the next segment at the frame after it.
    fn split(&mut self, open: OpenSegment, frame_end: u64, finals: &mut Vec<Segment>) {
        // The first frame that starts in the last 3 s. The segment covers at least 10 s, so the
        // subtraction cannot pass the start of the audio, and the frame is inside the segment.
        // The bounds keep the search inside the frames of the segment for any frame size.
        let last_frame = open.first_frame + open.probabilities.len() as u64 - 1;
        let search_from = (frame_end - SPLIT_SEARCH)
            .div_ceil(self.frame)
            .clamp(open.first_frame, last_frame);
        let offset = to_index(search_from - open.first_frame);
        let mut lowest = offset;
        for (index, &probability) in open.probabilities.iter().enumerate().skip(offset + 1) {
            if probability < open.probabilities[lowest] {
                lowest = index;
            }
        }
        let cut = open.first_frame + lowest as u64;
        self.close(
            open.first_frame * self.frame,
            open.padded_start,
            cut * self.frame,
            finals,
        );
        // The frames after the cut belong to the next segment, which starts whatever their
        // probability is. Its quiet run is the run that ends its frames.
        let rest = open.probabilities[lowest + 1..].to_vec();
        let quiet = rest
            .iter()
            .rev()
            .take_while(|&&probability| probability < QUIET_PROBABILITY)
            .count();
        let next_first = cut + 1;
        let quiet_from = (quiet > 0).then(|| next_first + (rest.len() - quiet) as u64);
        self.open_segment(next_first, rest, quiet_from);
    }

    /// Opens a segment at frame `first_frame`, and fixes its padded start.
    fn open_segment(&mut self, first_frame: u64, probabilities: Vec<f32>, quiet_from: Option<u64>) {
        let start = first_frame * self.frame;
        let mut padded_start = start.saturating_sub(PADDING);
        if let Some(previous_end) = self.last_kept_end {
            padded_start = padded_start.max(middle(previous_end, start));
        }
        self.open = Some(OpenSegment {
            first_frame,
            padded_start,
            probabilities,
            quiet_from,
        });
    }

    /// Ends the segment from `start` to `end`, both without padding. It drops a segment shorter
    /// than 250 ms. A kept segment fixes the padded end of the segment that waits, and then
    /// waits itself.
    fn close(&mut self, start: u64, padded_start: u64, end: u64, finals: &mut Vec<Segment>) {
        if end - start < SHORTEST_SEGMENT {
            return;
        }
        if let Some(previous) = self.waiting.take() {
            finals.push(Segment {
                start: previous.padded_start,
                end: padded_end(previous.end, start),
            });
        }
        self.waiting = Some(KeptSegment { padded_start, end });
        self.last_kept_end = Some(end);
    }

    /// Makes the segment that waits final when the next kept segment can no longer limit its
    /// padding, or when that segment is known.
    fn settle_waiting(&mut self, finals: &mut Vec<Segment>) {
        let Some(waiting) = self.waiting else {
            return;
        };
        // A kept segment that starts here or later leaves the whole padding.
        let clear = waiting.end + 2 * PADDING;
        let end = match &self.open {
            Some(open) => {
                let start = open.first_frame * self.frame;
                if start >= clear {
                    Some(waiting.end + PADDING)
                } else if self.surely_kept(open) {
                    Some(padded_end(waiting.end, start))
                } else {
                    None
                }
            }
            // The next segment can open at the next frame at the earliest.
            None => (self.scored_end >= clear).then_some(waiting.end + PADDING),
        };
        if let Some(end) = end {
            finals.push(Segment {
                start: waiting.padded_start,
                end,
            });
            self.waiting = None;
        }
    }

    /// Whether the open segment will be 250 ms or longer however it ends. It ends at the start of
    /// its quiet run, at a later frame, at a split 7 s or more after its start, or at the last
    /// sample, so the start of the quiet run, or else the end of the frames so far, is the
    /// earliest end it can have.
    fn surely_kept(&self, open: &OpenSegment) -> bool {
        let start = open.first_frame * self.frame;
        let earliest_end = open
            .quiet_from
            .map_or(self.scored_end, |quiet| quiet * self.frame);
        earliest_end.saturating_sub(start) >= SHORTEST_SEGMENT
    }
}

/// The middle of the gap from `end` to `next_start`, rounded down to a whole sample. The padding
/// of the two segments meets there.
fn middle(end: u64, next_start: u64) -> u64 {
    end + (next_start - end) / 2
}

/// The padded end of a segment that ends at `end` when the next kept segment starts at
/// `next_start`.
fn padded_end(end: u64, next_start: u64) -> u64 {
    (end + PADDING).min(middle(end, next_start))
}

/// A frame offset inside one segment as an index. A segment holds at most 10 s and one frame.
fn to_index(frames: u64) -> usize {
    usize::try_from(frames).expect("a segment holds at most 10 s and one frame")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The frame of the Silero VAD.
    const FRAME: u64 = 512;

    /// Runs the segmenter over `probabilities`, one for each frame of `FRAME` samples. When
    /// `total` ends inside the last frame, the last probability is the one of the flush.
    fn segments_of(probabilities: &[f32], total: u64) -> Vec<Segment> {
        segments_with_frame(FRAME, probabilities, total)
    }

    /// As [`segments_of`], with frames of `frame` samples. Frames of one sample give a segment
    /// any length, so that a test can reach each limit to the sample.
    fn segments_with_frame(frame: u64, probabilities: &[f32], total: u64) -> Vec<Segment> {
        let whole = to_index(total / frame);
        assert_eq!(
            probabilities.len(),
            whole + usize::from(!total.is_multiple_of(frame)),
            "one probability for each frame"
        );
        let mut segmenter = Segmenter::new(frame);
        let mut finals = Vec::new();
        for &probability in &probabilities[..whole] {
            segmenter.push(probability, &mut finals);
        }
        segmenter.finish(probabilities.get(whole).copied(), total, &mut finals);
        finals
    }

    /// The probabilities of whole frames only.
    fn segments(probabilities: &[f32]) -> Vec<Segment> {
        segments_of(probabilities, probabilities.len() as u64 * FRAME)
    }

    /// `count` frames of `probability`.
    fn frames(probability: f32, count: usize) -> Vec<f32> {
        vec![probability; count]
    }

    fn concat(parts: &[Vec<f32>]) -> Vec<f32> {
        parts.concat()
    }

    fn segment(start: u64, end: u64) -> Segment {
        Segment { start, end }
    }

    #[test]
    fn the_durations_are_whole_samples() {
        assert_eq!(QUIET_TO_END, 4_800);
        assert_eq!(SHORTEST_SEGMENT, 4_000);
        assert_eq!(LONGEST_SEGMENT, 160_000);
        assert_eq!(SPLIT_SEARCH, 48_000);
        assert_eq!(PADDING, 480);
    }

    #[test]
    fn a_segment_starts_at_the_first_frame_of_one_half_or_more() {
        // Frames 0 and 1 are under 0.5. Frame 2 is exactly 0.5 and starts the segment, frames 2
        // to 22 are speech, and frames 23 to 32 end it by silence at the start of frame 23.
        let probabilities = concat(&[vec![0.2, 0.49, 0.5], frames(0.9, 20), frames(0.0, 20)]);
        assert_eq!(
            segments(&probabilities),
            vec![segment(2 * FRAME - PADDING, 23 * FRAME + PADDING)]
        );
    }

    #[test]
    fn a_probability_between_the_two_thresholds_neither_starts_nor_ends_a_segment() {
        // 0.4 never starts a segment. Inside a segment it is not quiet, and it starts the count
        // of the quiet frames again: two runs of 9 quiet frames (288 ms) with a 0.4 between them
        // do not end the segment.
        let probabilities = concat(&[
            frames(0.4, 5),
            frames(0.6, 10),
            frames(0.4, 30),
            frames(0.1, 9),
            vec![0.4],
            frames(0.1, 9),
            frames(0.6, 5),
            frames(0.1, 12),
        ]);
        // The segment starts at frame 5 and ends at the start of the last quiet run, frame 69.
        assert_eq!(
            segments(&probabilities),
            vec![segment(5 * FRAME - PADDING, 69 * FRAME + PADDING)]
        );
        assert_eq!(segments(&frames(0.49, 100)), vec![]);
    }

    #[test]
    fn a_segment_ends_when_the_quiet_frames_cover_300_ms() {
        // 9 quiet frames are 288 ms, and the segment goes on. 10 quiet frames are 320 ms, and
        // the segment ends at the start of the run.
        let nine = concat(&[
            frames(0.9, 10),
            frames(0.1, 9),
            frames(0.9, 10),
            frames(0.1, 30),
        ]);
        assert_eq!(segments(&nine), vec![segment(0, 29 * FRAME + PADDING)]);
        let ten = concat(&[
            frames(0.9, 10),
            frames(0.1, 10),
            frames(0.9, 10),
            frames(0.1, 30),
        ]);
        assert_eq!(
            segments(&ten),
            vec![
                segment(0, 10 * FRAME + PADDING),
                segment(20 * FRAME - PADDING, 30 * FRAME + PADDING),
            ]
        );
    }

    #[test]
    fn a_quiet_segment_is_final_at_the_frame_that_ends_it() {
        let mut segmenter = Segmenter::new(FRAME);
        let mut finals = Vec::new();
        for probability in concat(&[frames(0.9, 10), frames(0.1, 9)]) {
            segmenter.push(probability, &mut finals);
        }
        assert_eq!(finals, vec![]);
        segmenter.push(0.1, &mut finals);
        assert_eq!(finals, vec![segment(0, 10 * FRAME + PADDING)]);
    }

    #[test]
    fn a_segment_shorter_than_250_ms_is_dropped() {
        // 7 frames are 224 ms, and 8 frames are 256 ms.
        let seven = concat(&[frames(0.0, 20), frames(0.9, 7), frames(0.0, 20)]);
        assert_eq!(segments(&seven), vec![]);
        let eight = concat(&[frames(0.0, 20), frames(0.9, 8), frames(0.0, 20)]);
        assert_eq!(
            segments(&eight),
            vec![segment(20 * FRAME - PADDING, 28 * FRAME + PADDING)]
        );
    }

    #[test]
    fn a_segment_of_4000_samples_is_kept_and_one_of_3999_is_dropped() {
        // Frames of one sample: 1,000 quiet samples, the speech, and 4,800 quiet samples, which
        // end the segment by silence at the end of the speech.
        for speech in [3_999, 4_000] {
            let probabilities =
                concat(&[frames(0.0, 1_000), frames(0.9, speech), frames(0.0, 4_800)]);
            let found = segments_with_frame(1, &probabilities, probabilities.len() as u64);
            if speech == 4_000 {
                assert_eq!(
                    found,
                    vec![segment(1_000 - PADDING, 1_000 + 4_000 + PADDING)]
                );
            } else {
                assert_eq!(found, vec![], "{speech} samples");
            }
        }

        // Frames of the Silero VAD: an open segment from frame 4 that ends at the last sample,
        // inside a partial frame that the flush scores.
        for speech in [3_999, 4_000] {
            let total = 4 * FRAME + speech;
            let count = to_index(total.div_ceil(FRAME));
            let probabilities = concat(&[frames(0.0, 4), frames(0.9, count - 4)]);
            let found = segments_of(&probabilities, total);
            if speech == 4_000 {
                assert_eq!(found, vec![segment(4 * FRAME - PADDING, total)]);
            } else {
                assert_eq!(found, vec![], "{speech} samples");
            }
        }
    }

    #[test]
    fn a_dropped_segment_does_not_limit_the_padding_of_its_neighbours() {
        let probabilities = concat(&[
            frames(0.9, 20),
            frames(0.0, 10),
            frames(0.9, 3),
            frames(0.0, 10),
            frames(0.9, 20),
            frames(0.0, 10),
        ]);
        assert_eq!(
            segments(&probabilities),
            vec![
                segment(0, 20 * FRAME + PADDING),
                segment(43 * FRAME - PADDING, 63 * FRAME + PADDING),
            ]
        );
    }

    #[test]
    fn a_segment_that_reaches_10_s_ends_at_the_lowest_frame_of_its_last_3_s() {
        // The segment starts at frame 0 and covers 10 s with frame 312 (313 * 512 = 160256). Its
        // last 3 s start at sample 112256, so the search starts at frame 220 (112640).
        let mut probabilities = frames(0.9, 400);
        probabilities[200] = 0.36; // before the last 3 s
        probabilities[250] = 0.45;
        probabilities[290] = 0.40; // the lowest in the last 3 s
        probabilities[330] = 0.37; // after the split
        probabilities.extend(frames(0.0, 10));
        // The split segment ends at the start of frame 290, and the next one starts at frame 291.
        // Their padding meets in the middle of frame 290. The next segment goes on to frame 399,
        // which is under 10 s, and ends by silence.
        assert_eq!(
            segments(&probabilities),
            vec![
                segment(0, 290 * FRAME + FRAME / 2),
                segment(290 * FRAME + FRAME / 2, 400 * FRAME + PADDING),
            ]
        );
    }

    #[test]
    fn the_search_of_a_split_starts_at_the_first_frame_inside_the_last_3_s() {
        let mut probabilities = frames(0.9, 330);
        probabilities[219] = 0.36; // starts before the last 3 s
        probabilities[220] = 0.37; // the first frame inside them
        probabilities.extend(frames(0.0, 10));
        assert_eq!(
            segments(&probabilities)[0],
            segment(0, 220 * FRAME + FRAME / 2)
        );
    }

    #[test]
    fn the_earliest_of_equal_lowest_frames_is_the_cut() {
        let mut probabilities = frames(0.9, 330);
        probabilities[240] = 0.4;
        probabilities[260] = 0.4;
        probabilities.extend(frames(0.0, 10));
        assert_eq!(
            segments(&probabilities)[0],
            segment(0, 240 * FRAME + FRAME / 2)
        );
    }

    #[test]
    fn long_speech_splits_again_and_each_part_is_at_most_10_s_and_one_frame() {
        // 25 s of speech with no low frame. All frames are equal, so each split cuts at the
        // first frame of its search, about 7 s after the start of its segment.
        let probabilities = concat(&[frames(0.9, 782), frames(0.0, 12)]);
        let found = segments(&probabilities);
        // The first split cuts at frame 220, as above. The second segment starts at frame 221
        // and reaches 10 s with frame 533 (534 * 512 - 221 * 512 >= 160000), so its search
        // starts at frame ceil(534 - 48000 / 512) = 441. The third starts at frame 442, reaches
        // 10 s with frame 754, and its search starts at frame 662. The fourth starts at frame 663
        // and ends by silence at frame 782.
        assert_eq!(
            found,
            vec![
                segment(0, 220 * FRAME + FRAME / 2),
                segment(220 * FRAME + FRAME / 2, 441 * FRAME + FRAME / 2),
                segment(441 * FRAME + FRAME / 2, 662 * FRAME + FRAME / 2),
                segment(662 * FRAME + FRAME / 2, 782 * FRAME + PADDING),
            ]
        );
        for part in &found {
            assert!(part.end - part.start <= LONGEST_SEGMENT + FRAME + 2 * PADDING);
        }

        // With the lowest frame last in the search, the split segment is as long as it can be:
        // the segment covers frames 0 to 312 when it reaches 10 s, and the split ends it at the
        // start of frame 312, after 312 frames (9.984 s).
        let mut probabilities = frames(0.9, 313);
        probabilities[312] = 0.4;
        probabilities.extend(frames(0.9, 20));
        probabilities.extend(frames(0.0, 12));
        let found = segments(&probabilities);
        assert_eq!(found[0], segment(0, 312 * FRAME + FRAME / 2));
        assert_eq!(
            found[1],
            segment(312 * FRAME + FRAME / 2, 333 * FRAME + PADDING)
        );
    }

    #[test]
    fn speech_of_160000_samples_splits_and_speech_of_159999_does_not() {
        // Frames of one sample, with the speech up to the last sample. 159,999 samples are under
        // 10 s, so the open segment ends at the last sample.
        let speech = frames(0.9, 159_999);
        assert_eq!(
            segments_with_frame(1, &speech, 159_999),
            vec![segment(0, 159_999)]
        );
        // The last of 160,000 samples reaches 10 s. All samples are equal, so the split cuts at
        // the first sample of the last 3 s, 112,000. The next segment starts at sample 112,001,
        // the two paddings meet at 112,000, and that segment ends at the last sample.
        let speech = frames(0.9, 160_000);
        assert_eq!(
            segments_with_frame(1, &speech, 160_000),
            vec![segment(0, 112_000), segment(112_000, 160_000)]
        );
    }

    #[test]
    fn the_last_partial_frame_can_split_a_segment_at_the_end_of_the_audio() {
        // 312 whole frames (159,744 samples) of speech, and a partial frame of speech that the
        // flush scores. With 255 samples in it, the segment covers 159,999 samples, under 10 s,
        // and ends at the last sample.
        let speech = frames(0.9, 313);
        let total = 312 * FRAME + 255;
        assert_eq!(segments_of(&speech, total), vec![segment(0, total)]);
        // With 256 samples, the partial frame makes the segment 160,000 samples long, and the
        // split cuts at the first frame that starts in the last 3 s: frame 219, at 112,128,
        // after sample 112,000. The next segment holds frames 220 to 312 and ends at the last
        // sample.
        let total = 312 * FRAME + 256;
        assert_eq!(total, LONGEST_SEGMENT);
        assert_eq!(
            segments_of(&speech, total),
            vec![
                segment(0, 219 * FRAME + FRAME / 2),
                segment(219 * FRAME + FRAME / 2, total),
            ]
        );
    }

    #[test]
    fn a_split_segment_waits_until_the_next_segment_is_surely_kept() {
        let mut segmenter = Segmenter::new(FRAME);
        let mut finals = Vec::new();
        let mut speech = frames(0.9, 313);
        speech[300] = 0.4;
        for probability in speech {
            segmenter.push(probability, &mut finals);
        }
        // Frame 312 split the segment at frame 300. The next segment starts at frame 301 and
        // holds frames 301 to 312, 384 ms, so it is surely kept, and the split segment is final.
        assert_eq!(finals, vec![segment(0, 300 * FRAME + FRAME / 2)]);
        assert_eq!(segmenter.needed_from(), 300 * FRAME + FRAME / 2);
    }

    #[test]
    fn a_split_segment_waits_while_the_next_segment_can_still_be_dropped() {
        let mut segmenter = Segmenter::new(FRAME);
        let mut finals = Vec::new();
        let mut speech = frames(0.9, 313);
        speech[310] = 0.4;
        for probability in speech {
            segmenter.push(probability, &mut finals);
        }
        // The next segment holds frames 311 and 312, 64 ms: it can still end shorter than 250 ms.
        assert_eq!(finals, vec![]);
        assert_eq!(segmenter.needed_from(), 0);
        for _ in 0..6 {
            segmenter.push(0.9, &mut finals);
        }
        // Frames 311 to 318 are 256 ms.
        assert_eq!(finals, vec![segment(0, 310 * FRAME + FRAME / 2)]);
    }

    #[test]
    fn a_quiet_part_after_a_split_is_dropped_and_the_split_segment_gets_its_whole_padding() {
        // Speech to frame 304, then silence. When frame 312 reaches 10 s, the quiet run from
        // frame 305 covers only 256 ms. The split cuts at frame 305, the first of the lowest
        // frames, and the next segment starts at frame 306 in the quiet run. It ends by silence
        // at its own start, so it is dropped, and nothing limits the padding of the split segment.
        let probabilities = concat(&[frames(0.9, 305), frames(0.1, 30)]);
        assert_eq!(
            segments(&probabilities),
            vec![segment(0, 305 * FRAME + PADDING)]
        );
    }

    #[test]
    fn the_flush_probability_scores_the_last_partial_frame() {
        // 20 whole quiet frames and a partial frame of 100 samples. A flush probability of 0.9
        // starts a segment of 100 samples, which is dropped.
        let total = 20 * FRAME + 100;
        let mut probabilities = frames(0.0, 20);
        probabilities.push(0.9);
        assert_eq!(segments_of(&probabilities, total), vec![]);

        // Speech, then 9 quiet whole frames and a quiet partial frame. With 100 samples in the
        // partial frame the run covers 4708 samples, under 300 ms, and the open segment ends at
        // the last sample. With 300 samples it covers 4908 samples, and the segment ends by
        // silence at the start of the run.
        let quiet_tail = concat(&[frames(0.9, 20), frames(0.1, 9), vec![0.1]]);
        let total = 29 * FRAME + 100;
        assert_eq!(segments_of(&quiet_tail, total), vec![segment(0, total)]);
        let total = 29 * FRAME + 300;
        assert_eq!(
            segments_of(&quiet_tail, total),
            vec![segment(0, 20 * FRAME + PADDING)]
        );
    }

    #[test]
    fn an_open_segment_ends_at_the_last_sample() {
        let probabilities = concat(&[frames(0.0, 4), frames(0.9, 20)]);
        let total = 23 * FRAME + 7;
        assert_eq!(
            segments_of(&probabilities, total),
            vec![segment(4 * FRAME - PADDING, total)]
        );
        // With no partial frame, too, and with a quiet run that has not ended it yet.
        let probabilities = concat(&[frames(0.9, 20), frames(0.1, 5)]);
        assert_eq!(segments(&probabilities), vec![segment(0, 25 * FRAME)]);
    }

    #[test]
    fn the_padding_stops_at_the_ends_of_the_audio() {
        // A segment at frame 0 starts at sample 0, not 30 ms before it. A segment at frame 1
        // keeps the 32 samples before its padding.
        assert_eq!(
            segments(&concat(&[frames(0.9, 10), frames(0.0, 10)]))[0].start,
            0
        );
        assert_eq!(
            segments(&concat(&[frames(0.0, 1), frames(0.9, 10), frames(0.0, 10)]))[0].start,
            FRAME - PADDING
        );
        // A segment that ends by silence exactly at the end of the audio: the quiet run starts
        // at frame 10, and the audio ends 4,800 samples (300 ms) later, inside frame 19. The
        // flush probability of that partial frame completes the 300 ms, so the segment ends by
        // silence at the start of the run, and its padding of 30 ms fits inside the run.
        let probabilities = concat(&[frames(0.9, 10), frames(0.1, 9), vec![0.1]]);
        let total = 10 * FRAME + QUIET_TO_END;
        assert_eq!(
            segments_of(&probabilities, total),
            vec![segment(0, 10 * FRAME + PADDING)]
        );
    }

    #[test]
    fn the_padding_stops_at_the_middle_of_the_gap() {
        assert_eq!(middle(1_000, 1_100), 1_050);
        assert_eq!(padded_end(1_000, 1_100), 1_050);
        // An odd gap: both paddings meet at the same sample, rounded down.
        assert_eq!(middle(1_000, 1_101), 1_050);
        assert_eq!(padded_end(1_000, 1_959), 1_479);
        assert_eq!(padded_end(1_000, 1_960), 1_480);
        assert_eq!(padded_end(1_000, 9_000), 1_480);

        // The padded start of the segment after a split stops at the same middle.
        let mut segmenter = Segmenter::new(FRAME);
        let mut finals = Vec::new();
        let mut speech = frames(0.9, 320);
        speech[250] = 0.4;
        for probability in speech {
            segmenter.push(probability, &mut finals);
        }
        let open = segmenter.open.as_ref().expect("the next segment is open");
        assert_eq!(open.first_frame, 251);
        assert_eq!(open.padded_start, 250 * FRAME + FRAME / 2);
    }

    #[test]
    fn needed_from_holds_the_padding_before_the_next_frame() {
        let mut segmenter = Segmenter::new(FRAME);
        let mut finals = Vec::new();
        assert_eq!(segmenter.needed_from(), 0);
        segmenter.push(0.0, &mut finals);
        assert_eq!(segmenter.needed_from(), FRAME - PADDING);
        segmenter.push(0.9, &mut finals);
        assert_eq!(segmenter.needed_from(), FRAME - PADDING);
        assert_eq!(segmenter.next_frame(), 2);
    }

    /// A pseudo-random sequence with runs of speech and silence, so the property test needs no
    /// crate.
    fn noisy_probabilities(seed: u64, count: usize) -> Vec<f32> {
        let mut state = seed;
        let mut next = move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) as u32
        };
        let mut probabilities = Vec::with_capacity(count);
        while probabilities.len() < count {
            let run = 1 + (next() % 400) as usize;
            let speech = next() % 2 == 0;
            for _ in 0..run {
                let jitter = (next() % 1_000) as f32 / 1_000.0;
                probabilities.push(if speech {
                    0.3 + 0.7 * jitter
                } else {
                    0.6 * jitter
                });
            }
        }
        probabilities.truncate(count);
        probabilities
    }

    #[test]
    fn segments_are_ordered_padded_and_never_before_the_audio_that_was_kept() {
        for seed in 1..=40 {
            let count = 3_000 + (seed as usize * 97) % 1_000;
            let probabilities = noisy_probabilities(seed, count);
            let total = (count as u64 - 1) * FRAME + 1 + seed % FRAME;
            let mut segmenter = Segmenter::new(FRAME);
            let mut finals = Vec::new();
            let mut kept_from = 0;
            for &probability in &probabilities[..count - 1] {
                let before = finals.len();
                segmenter.push(probability, &mut finals);
                for found in &finals[before..] {
                    assert!(
                        found.start >= kept_from,
                        "seed {seed}: {found:?} before {kept_from}"
                    );
                }
                let needed = segmenter.needed_from();
                assert!(needed >= kept_from, "seed {seed}: needed_from went back");
                kept_from = needed;
            }
            let before = finals.len();
            segmenter.finish(probabilities.last().copied(), total, &mut finals);
            for found in &finals[before..] {
                assert!(
                    found.start >= kept_from,
                    "seed {seed}: {found:?} before {kept_from}"
                );
            }
            assert!(!finals.is_empty(), "seed {seed}: no segment");
            let mut previous_end = 0;
            for found in &finals {
                assert!(
                    found.start >= previous_end,
                    "seed {seed}: overlap at {found:?}"
                );
                assert!(found.end > found.start, "seed {seed}: empty {found:?}");
                assert!(found.end <= total, "seed {seed}: {found:?} after the audio");
                // A segment is at least 250 ms, and at most 10 s and one frame before its padding.
                let length = found.end - found.start;
                assert!(length >= SHORTEST_SEGMENT, "seed {seed}: short {found:?}");
                assert!(
                    length <= LONGEST_SEGMENT + FRAME + 2 * PADDING,
                    "seed {seed}: long {found:?}"
                );
                previous_end = found.end;
            }
        }
    }
}
