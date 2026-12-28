//! The start of each piece in the audio of the export, and the length check of that audio
//! (ADR 085, "The start of each piece", and condition 3 of "The processes of a recognition").
//!
//! The audio process of an export with video (ADR 043) cuts the audio of each piece to its ticks,
//! gives each piece a stand-in video of its frame count, and joins them with `concat`. `concat`
//! makes a piece as long as the longer of its video and of the audio that its chain gave, and it
//! estimates the end of a video stream from the mean duration of its frames, so a video of one
//! frame lasts nothing. The rule of ADR 085 counts the length of a piece as the longer of these
//! two:
//!
//! - Its audio: its out tick less its in tick, divided by the rate of its ticks
//!   ([`ExportPlan::audio_tick_rate`]: the rate of its source, or the output rate for a source
//!   with no audio stream, whose ticks count its silence).
//! - Its video: its frame count divided by the frame rate of its stand-in, when the count is 2 or
//!   more, and 0 when the count is 1 or 0.
//!
//! The frame rate of the stand-in is the output frame rate of the plan as FFmpeg reads it from the
//! text of the graph ([`stand_in_rate`]). FFmpeg first reduces the rate to terms of at most
//! 1001000: a rate whose two terms are within that limit stays as it is, and another rate becomes
//! a near rate with smaller terms (2499999/100000 becomes 25/1). When that first reduce gives 0,
//! as for a rate below 1/2002000, FFmpeg reduces again to terms of at most 2147483647, so
//! 1/4194304 stays as it is.
//!
//! The start of a piece is the sum of the lengths of the pieces before it. The rule does not know
//! two effects, so each piece has a **bound**, the most that the piece can move the later starts.
//! In an export with video:
//!
//! - A chain that changes the sample rate can lose samples of a very short piece, up to all of
//!   them. A piece of fewer than 2 frames can then lose all of its length, so its bound is its
//!   audio. A piece of 2 frames or more stays at least as long as its video, so it loses at most
//!   its audio less its video, when that is more than 0.
//! - `concat` rounds the ends of a piece of 2 frames or more to whole microseconds, and the
//!   silence that it adds to whole samples. For that, the bound of such a piece adds one sample of
//!   the output rate and [`CONCAT_ROUNDING`] (2.25 µs).
//!
//! So the bound of a piece of fewer than 2 frames is its audio, and the bound of a piece of 2
//! frames or more is its audio less its video, when that is more than 0, plus one sample of the
//! output rate, plus 2.25 µs.
//!
//! The rounding comes from `concat` (libavfilter/avf_concat.c), which gives its output the time
//! base of 1 µs. It ends the audio that reaches it for a piece at the timestamp of the last frame
//! of that audio plus the duration of that frame, each rounded to a whole microsecond, so at most
//! 1 µs from the end of those samples. It ends a video of n frames at the timestamp of its last
//! frame, rounded to a whole microsecond, times n / (n - 1), rounded again: at most
//! 0.5 n / (n - 1) + 0.5 µs from n frames, which is 1 µs for 2 frames (the product needs no
//! second rounding), 1.25 µs for 3 frames, and less for more frames. When the video ends later
//! than the audio that reached `concat`, `concat` adds silence of the difference, rounded to whole
//! samples. So the piece ends less than 2.25 µs plus half a sample from the longer of its video and
//! of the audio that reached `concat`. That audio can be much shorter than the audio of the rule:
//! in a case of 20 samples at 8000 Hz to 48000 Hz at 960 frames per second, the rule counts no
//! silence, but the chain lost the audio and `concat` wrote 100 samples of silence. The first
//! effect holds that difference. A video of fewer than 2 frames ends at 0, so `concat` adds no
//! silence to such a piece, and the rounding does not change its samples.
//!
//! An export of audio sources has no video (ADR 109), so its pieces have no stand-in video, and the
//! length of a piece is its audio. The graph also keeps a very short piece whose sample rate
//! changes, and each piece came out less than one output sample longer or shorter than its audio
//! (ADR 109, measurement 7). So its bound is one sample of the output rate, plus 2.25 µs.
//!
//! The tests of `starts_measured` check that the real start of each measured piece differs from
//! the rule by at most the sum of the bounds of the pieces before it, plus one sample at
//! 16000 Hz.
//!
//! `concat` adds no silence after the last piece, so the expected length of the audio is the start
//! of the last piece plus the audio of the last piece. The audio that the job reads passes
//! condition 3 when it is at most 100 ms shorter than that length, less the sum of the bounds of
//! the pieces before the last piece.
//!
//! All values are exact [`Rational`] seconds. Nothing here rounds: the ticks and the frame
//! counts of the plan are integers, and the plan already rounded them. The sums use exact `i128`
//! arithmetic, so only a value that the result holds and that does not fit a [`Rational`] gives
//! [`TimingError::Overflow`]. A step of a sum, the length of a piece, or a sum of bounds that does
//! not fit an `i64` gives no error. The one value that is not always exact is the minimum of
//! condition 3 ([`PieceStarts::minimum_length`]).
//!
//! The minimum is computed as the sum of what the pieces before the last piece keep, less one
//! output sample and 2.25 µs for each piece that keeps something, plus the audio of the last
//! piece, less 100 ms. A piece keeps its video of 2 frames or more, or in an export of only audio
//! all of its audio. That is the same value: for each piece before the last, its length less its
//! bound is its part of that sum, because the rest of its audio cancels.

use super::frame_rate::stand_in_rate;
use crate::ffmpeg::export::{ExportPlan, OutputTiming};
use crate::time::Rational;

/// The tolerance of condition 3, in seconds: 100 ms, the tolerance of ADR 061.
const LENGTH_TOLERANCE: (i64, i64) = (1, 10);

/// The part of the bound of a piece of 2 frames or more that the microseconds of `concat` add,
/// in seconds: 2.25 µs. The module documentation gives the reason.
pub const CONCAT_ROUNDING: (i64, i64) = (9, 4_000_000);

/// What the rule reads of one piece of the plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PieceTiming {
    /// The length of the audio of the piece in ticks: its out tick less its in tick, or 0 when
    /// the out tick is not after the in tick. The audio chain of the audio process ends at this
    /// count of samples (`graph::audio_exact_end`).
    pub audio_ticks: i64,
    /// The rate of the ticks in hertz ([`ExportPlan::audio_tick_rate`]).
    pub tick_rate: u32,
    /// The frame count of the piece in the plan: the frames of its stand-in video. It is 0 in an
    /// export of only audio.
    pub frames: u64,
}

impl PieceTiming {
    /// The part of the piece that its chain cannot lose, in seconds as a numerator and a
    /// denominator more than 0, or `None` when the chain can lose all of the piece. With a
    /// `frame_rate`, the rate at which `concat` counts the frames, it is the video. Without one, it
    /// is the audio.
    fn kept(&self, frame_rate: Option<Rational>) -> Option<(i128, i128)> {
        let Some(frame_rate) = frame_rate else {
            return Some((i128::from(self.audio_ticks), i128::from(self.tick_rate)));
        };
        // A video of one frame lasts nothing in `concat`, so only 2 frames or more count. The
        // product is at most 2^64 * 2^31, so it fits.
        (self.frames >= 2).then(|| {
            (
                i128::from(self.frames) * i128::from(frame_rate.den()),
                i128::from(frame_rate.num()),
            )
        })
    }
}

/// What the rule reads of a plan: each piece in the order of the export, and the two output
/// rates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportTiming {
    /// The pieces, in the order of the export.
    pub pieces: Vec<PieceTiming>,
    /// The output frame rate, in frames per second, or `None` for an export of only audio.
    pub frame_rate: Option<Rational>,
    /// The output sample rate of the plan in hertz, before the conversion to the rate of a
    /// recognition.
    pub output_sample_rate: u32,
}

/// Why the rule gives no starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimingError {
    /// The plan has no audio part, or a piece has no audio ticks or no tick rate.
    NoAudio,
    /// The plan has a video part, and a piece has no frame count.
    NoVideo,
    /// The plan has no pieces.
    NoPieces,
    /// The output frame rate is not more than 0, or the `color` source of FFmpeg refuses it
    /// ([`stand_in_rate`]).
    FrameRate,
    /// A sample rate is 0, or a value that the result holds does not fit a [`Rational`].
    Overflow,
}

impl ExportTiming {
    /// Read the timing of `plan`: the plan of an export with video and audio or with only audio, as
    /// the preparation of the loudness measurement gives it
    /// (`commands::export::PreparedPlan::plan`).
    ///
    /// # Errors
    ///
    /// [`TimingError::NoAudio`] when the plan has no audio, [`TimingError::NoVideo`] when a piece of
    /// a plan with video has no frame count, and [`TimingError::NoPieces`] for a plan without
    /// pieces.
    pub fn from_plan(plan: &ExportPlan) -> Result<Self, TimingError> {
        let frame_rate = plan.video.as_ref().map(|video| {
            let OutputTiming::ConstantFrameRate(frame_rate) = video.timing;
            frame_rate
        });
        let audio = plan.audio.as_ref().ok_or(TimingError::NoAudio)?;
        if plan.segments.is_empty() {
            return Err(TimingError::NoPieces);
        }
        let pieces = plan
            .segments
            .iter()
            .enumerate()
            .map(|(index, segment)| {
                let (Some(in_tick), Some(out_tick)) =
                    (segment.audio_in_tick, segment.audio_out_tick)
                else {
                    return Err(TimingError::NoAudio);
                };
                Ok(PieceTiming {
                    // The count of samples that the audio chain ends at, as
                    // `graph::audio_exact_end` computes it.
                    audio_ticks: out_tick.saturating_sub(in_tick).max(0),
                    tick_rate: plan.audio_tick_rate(index).ok_or(TimingError::NoAudio)?,
                    frames: match frame_rate {
                        Some(_) => segment.frames.ok_or(TimingError::NoVideo)?,
                        None => 0,
                    },
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            pieces,
            frame_rate,
            output_sample_rate: audio.output_sample_rate,
        })
    }
}

/// The starts and the bounds of the pieces of one export, and the expected length of its audio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PieceStarts {
    /// The start of each piece in seconds, in the order of the export. The first is 0.
    starts: Vec<Rational>,
    /// The bound of each piece in seconds, in the same order.
    bounds: Vec<Rational>,
    /// The start of the last piece plus its audio, in seconds.
    expected_length: Rational,
    /// The shortest audio that passes condition 3, in seconds. It can be 0 or less.
    minimum_length: Rational,
}

impl PieceStarts {
    /// Apply the rule of "The start of each piece" to `timing`.
    ///
    /// # Errors
    ///
    /// [`TimingError::NoPieces`] when `timing` has no pieces, [`TimingError::FrameRate`] when FFmpeg
    /// cannot time the stand-in video with the frame rate, and [`TimingError::Overflow`] when a
    /// sample rate is 0 or a value that the result holds does not fit a [`Rational`].
    pub fn compute(timing: &ExportTiming) -> Result<Self, TimingError> {
        if timing.pieces.is_empty() {
            return Err(TimingError::NoPieces);
        }
        // The rate at which `concat` counts the frames of each stand-in. FFmpeg refuses a rate that
        // is not more than 0, so `stand_in_rate` gives `None` for it too.
        let frame_rate = timing
            .frame_rate
            .map(|rate| stand_in_rate(rate).ok_or(TimingError::FrameRate))
            .transpose()?;
        if timing.output_sample_rate == 0 || timing.pieces.iter().any(|piece| piece.tick_rate == 0)
        {
            return Err(TimingError::Overflow);
        }
        // Each length is a ratio of a numerator and a denominator more than 0, for `exact_sum`.
        let output_sample = (1, i128::from(timing.output_sample_rate));
        let rounding = (i128::from(CONCAT_ROUNDING.0), i128::from(CONCAT_ROUNDING.1));
        let last = timing.pieces.len() - 1;
        let mut starts = Vec::with_capacity(timing.pieces.len());
        let mut bounds = Vec::with_capacity(timing.pieces.len());
        let mut start = Rational::new(0, 1).ok_or(TimingError::Overflow)?;
        // What the pieces before the last piece keep, and the count of those that keep something.
        let mut minimum = Vec::new();
        let mut counted: i128 = 0;
        for (index, piece) in timing.pieces.iter().enumerate() {
            starts.push(start);
            let audio = (i128::from(piece.audio_ticks), i128::from(piece.tick_rate));
            let kept = piece.kept(frame_rate);
            let shortest = kept.unwrap_or((0, 1));
            // At most 2^63 * 2^32 against 2^95 * 2^32: each product fits.
            let audio_is_longer = audio.0 * shortest.1 > shortest.0 * audio.1;
            let bound = if kept.is_none() {
                exact_sum(&[audio])
            } else if audio_is_longer {
                exact_sum(&[audio, (-shortest.0, shortest.1), output_sample, rounding])
            } else {
                exact_sum(&[output_sample, rounding])
            };
            bounds.push(bound.ok_or(TimingError::Overflow)?);
            // No piece starts after the last one, so its length is not needed.
            if index != last {
                let length = if audio_is_longer { audio } else { shortest };
                start = exact_sum(&[(i128::from(start.num()), i128::from(start.den())), length])
                    .ok_or(TimingError::Overflow)?;
                if let Some(kept) = kept {
                    minimum.push(kept);
                    counted += 1;
                }
            }
        }
        let last_audio = Rational::new(
            timing.pieces[last].audio_ticks,
            i64::from(timing.pieces[last].tick_rate),
        )
        .ok_or(TimingError::Overflow)?;
        let expected_length = starts[last].add(last_audio).ok_or(TimingError::Overflow)?;
        // The expected length less the bounds of the pieces before the last, less the tolerance.
        // For each piece before the last, its length less its bound is what it keeps less one output
        // sample and the rounding, or 0 when it keeps nothing.
        minimum.extend([
            (-counted * output_sample.0, output_sample.1),
            (-counted * rounding.0, rounding.1),
            (i128::from(last_audio.num()), i128::from(last_audio.den())),
            (
                -i128::from(LENGTH_TOLERANCE.0),
                i128::from(LENGTH_TOLERANCE.1),
            ),
        ]);
        let minimum_length = sum_or_less(&minimum).ok_or(TimingError::Overflow)?;
        Ok(Self {
            starts,
            bounds,
            expected_length,
            minimum_length,
        })
    }

    /// The start of each piece in the audio of the export, in seconds, in the order of the
    /// export. The first is 0.
    #[must_use]
    pub fn starts(&self) -> &[Rational] {
        &self.starts
    }

    /// [`Self::starts`] as the numbers that the page gets, from a recognition and from the command
    /// `export_piece_starts`.
    #[must_use]
    pub fn start_seconds(&self) -> Vec<f64> {
        self.starts.iter().map(|start| start.to_f64()).collect()
    }

    /// The bound of each piece, in seconds, in the order of the export.
    #[must_use]
    pub fn bounds(&self) -> &[Rational] {
        &self.bounds
    }

    /// The expected length of the audio, in seconds: the start of the last piece plus its audio.
    #[must_use]
    pub fn expected_length(&self) -> Rational {
        self.expected_length
    }

    /// The shortest audio, in seconds, that passes condition 3: the expected length, less the sum
    /// of the bounds of the pieces before the last piece, less 100 ms. It can be 0 or less. When
    /// this value does not fit a [`Rational`], as with sources of several unusual sample rates, it
    /// is the last whole microsecond before it.
    #[must_use]
    pub fn minimum_length(&self) -> Rational {
        self.minimum_length
    }

    /// Check condition 3 for audio of `length` seconds.
    ///
    /// # Errors
    ///
    /// [`TooShort`] when `length` is less than [`Self::minimum_length`].
    pub fn check_length(&self, length: Rational) -> Result<(), TooShort> {
        if length < self.minimum_length {
            Err(TooShort {
                length,
                minimum: self.minimum_length,
            })
        } else {
            Ok(())
        }
    }

    /// The end of each piece, in seconds, in the order of the export. The end of each piece but
    /// the last is the start of the next piece. The end of the last piece is `length`, the length
    /// of the audio that the job read, or the start of the last piece when that start is later
    /// than `length`. Audio that condition 3 passes can end before that start, because the chains
    /// of short pieces can lose samples, and an end before its start is not an interval that the
    /// preview can use.
    #[must_use]
    pub fn ends(&self, length: Rational) -> Vec<Rational> {
        let last = self.starts[self.starts.len() - 1];
        self.starts[1..]
            .iter()
            .copied()
            .chain([length.max(last)])
            .collect()
    }
}

/// The exact sum of `terms`, each a numerator and a denominator, or `None` when a denominator is
/// not more than 0 or the sum does not fit a [`Rational`].
fn exact_sum(terms: &[(i128, i128)]) -> Option<Rational> {
    let (whole, num, den) = wide_sum(terms)?;
    // `whole + num / den` in lowest terms keeps the denominator `den`.
    let den = i64::try_from(den).ok()?;
    let num = whole.checked_mul(i128::from(den))?.checked_add(num)?;
    Rational::new(i64::try_from(num).ok()?, den)
}

/// [`exact_sum`], or the last whole microsecond before the sum when the sum does not fit.
fn sum_or_less(terms: &[(i128, i128)]) -> Option<Rational> {
    exact_sum(terms).or_else(|| {
        const MICROSECONDS: i64 = 1_000_000;
        let (whole, num, den) = wide_sum(terms)?;
        let scale = i128::from(MICROSECONDS);
        let whole = whole.checked_add(num / den)?;
        let rest = (num % den).checked_mul(scale)? / den;
        let sum = whole.checked_mul(scale)?.checked_add(rest)?;
        Rational::new(i64::try_from(sum).ok()?, MICROSECONDS)
    })
}

/// The sum of `terms` as a whole part, and a remainder of 0 or more in lowest terms: its numerator
/// and its denominator. `None` when a denominator is not more than 0 or a step does not fit.
///
/// It adds the whole parts and the remainders apart, in `i128`, so a step that does not fit an
/// `i64` gives no error. Each remainder is less than 1, so a step needs less than the count of the
/// terms plus 1, times the least common multiple of the denominators. The terms of
/// [`PieceStarts::compute`] have the denominator of a start, or these: a rate in hertz, the
/// numerator of a frame rate, 4000000 for the rounding, and 10, a factor of 4000000. With video,
/// the minimum has four of them at most, each less than 2^32, so its steps need less than 2^121.
/// Without video, the first terms of the minimum are the lengths of the pieces, so their sums are
/// the starts. Each sum is in lowest terms before the next step, so it fits an `i64` when the start
/// does, also when the rates of all sources have no common multiple that fits.
fn wide_sum(terms: &[(i128, i128)]) -> Option<(i128, i128, i128)> {
    let mut whole: i128 = 0;
    // The sum of the remainders, `num / den` in lowest terms.
    let (mut num, mut den): (i128, i128) = (0, 1);
    for &(term_num, term_den) in terms {
        if term_den <= 0 {
            return None;
        }
        whole = whole.checked_add(term_num.div_euclid(term_den))?;
        let rest = term_num.rem_euclid(term_den);
        let common = wide_gcd(den, term_den);
        num = num
            .checked_mul(term_den / common)?
            .checked_add(rest.checked_mul(den / common)?)?;
        den = den.checked_mul(term_den / common)?;
        let divisor = wide_gcd(num, den);
        num /= divisor;
        den /= divisor;
    }
    Some((whole, num, den))
}

/// The greatest common divisor of two values that are not less than 0.
fn wide_gcd(mut a: i128, mut b: i128) -> i128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// The length of audio of `frames` frames at `sample_rate` hertz, in seconds, or `None` when
/// `sample_rate` is 0 or `frames` does not fit an `i64`.
#[must_use]
pub fn audio_length(frames: u64, sample_rate: u32) -> Option<Rational> {
    // `Rational::new` gives `None` for the denominator 0.
    Rational::new(i64::try_from(frames).ok()?, i64::from(sample_rate))
}

/// The failure of condition 3: the audio is shorter than the minimum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooShort {
    /// The length of the audio that the job read, in seconds.
    pub length: Rational,
    /// The shortest length that passes, in seconds.
    pub minimum: Rational,
}

impl std::fmt::Display for TooShort {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "the audio lasts {:.6} s, less than the minimum of {:.6} s",
            self.length.to_f64(),
            self.minimum.to_f64()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(num: i64, den: i64) -> Rational {
        Rational::new(num, den).unwrap()
    }

    fn piece(audio_ticks: i64, tick_rate: u32, frames: u64) -> PieceTiming {
        PieceTiming {
            audio_ticks,
            tick_rate,
            frames,
        }
    }

    fn timing(pieces: Vec<PieceTiming>, frame_rate: Rational, rate: u32) -> ExportTiming {
        ExportTiming {
            pieces,
            frame_rate: Some(frame_rate),
            output_sample_rate: rate,
        }
    }

    /// The timing of an export of only audio, with pieces of `(audio ticks, tick rate)`.
    fn audio_timing(pieces: &[(i64, u32)], rate: u32) -> ExportTiming {
        ExportTiming {
            pieces: pieces
                .iter()
                .map(|&(audio_ticks, tick_rate)| piece(audio_ticks, tick_rate, 0))
                .collect(),
            frame_rate: None,
            output_sample_rate: rate,
        }
    }

    fn starts_of(timing: &ExportTiming) -> PieceStarts {
        PieceStarts::compute(timing).expect("the rule applies")
    }

    /// The sum of `values`.
    fn sum(values: &[Rational]) -> Rational {
        values
            .iter()
            .fold(r(0, 1), |total, value| total.add(*value).unwrap())
    }

    /// The part of the bound that the microseconds of `concat` add: 2.25 µs.
    fn rounding() -> Rational {
        r(9, 4_000_000)
    }

    #[test]
    fn a_piece_is_as_long_as_the_longer_of_its_audio_and_its_video() {
        // 500 ms of audio at 48000 Hz with 13 frames at 25 frames per second: the video lasts
        // 520 ms (ADR 085, Facts).
        let starts = starts_of(&timing(
            vec![piece(24_000, 48_000, 13), piece(48_000, 48_000, 25)],
            r(25, 1),
            48_000,
        ));
        assert_eq!(starts.starts(), [r(0, 1), r(13, 25)]);
        // The audio is shorter than the video, so the bound is one sample and the rounding of
        // `concat`.
        assert_eq!(starts.bounds()[0], sum(&[r(1, 48_000), rounding()]));
        assert_eq!(rounding(), r(CONCAT_ROUNDING.0, CONCAT_ROUNDING.1));
        // A piece of 330 ms of audio with 8 frames (320 ms): the audio counts.
        let starts = starts_of(&timing(
            vec![piece(14_553, 44_100, 8), piece(1, 48_000, 0)],
            r(25, 1),
            48_000,
        ));
        assert_eq!(starts.starts()[1], r(33, 100));
        assert_eq!(
            starts.bounds()[0],
            sum(&[r(1, 100), r(1, 48_000), rounding()])
        );
    }

    #[test]
    fn a_video_of_one_frame_or_none_counts_nothing() {
        // 1/30 s of audio with one frame at 25 frames per second: the start of the next piece is
        // the audio alone, and the bound of the piece is its audio.
        let starts = starts_of(&timing(
            vec![piece(1_600, 48_000, 1), piece(48_000, 48_000, 25)],
            r(25, 1),
            48_000,
        ));
        assert_eq!(starts.starts()[1], r(1, 30));
        assert_eq!(starts.bounds()[0], r(1, 30));
        // No frame.
        let starts = starts_of(&timing(
            vec![piece(720, 48_000, 0), piece(48_000, 48_000, 25)],
            r(25, 1),
            48_000,
        ));
        assert_eq!(starts.starts()[1], r(15, 1000));
        assert_eq!(starts.bounds()[0], r(15, 1000));
        // Two frames count: 2 frames at 24 frames per second last 1/12 s, more than 10 ms of
        // audio.
        let starts = starts_of(&timing(
            vec![piece(480, 48_000, 2), piece(48_000, 48_000, 24)],
            r(24, 1),
            48_000,
        ));
        assert_eq!(starts.starts()[1], r(1, 12));
        assert_eq!(starts.bounds()[0], sum(&[r(1, 48_000), rounding()]));
    }

    #[test]
    fn a_piece_without_video_is_as_long_as_its_audio() {
        // ADR 109: 10 ms at 44100 Hz, 330 ms at 48000 Hz, and one second at 8000 Hz.
        let starts = starts_of(&audio_timing(
            &[(441, 44_100), (15_840, 48_000), (8_000, 8_000)],
            48_000,
        ));
        assert_eq!(starts.starts(), [r(0, 1), r(1, 100), r(17, 50)]);
        assert_eq!(starts.expected_length(), r(67, 50));
        let bound = sum(&[r(1, 48_000), rounding()]);
        assert_eq!(starts.bounds(), [bound, bound, bound]);
        // The bounds of the two pieces before the last, and 100 ms.
        let minimum = r(67, 50).sub(sum(&[bound, bound, r(1, 10)])).unwrap();
        assert_eq!(starts.minimum_length(), minimum);
    }

    #[test]
    fn a_short_piece_without_video_has_the_same_bound() {
        // The graph keeps such a piece. One sample at 192000 Hz is less than one at 8000 Hz.
        for (ticks, tick_rate, rate) in [
            (480, 48_000, 48_000),
            (16, 8_000, 48_000),
            (1, 192_000, 8_000),
            (0, 48_000, 48_000),
        ] {
            let starts = starts_of(&audio_timing(
                &[(ticks, tick_rate), (i64::from(tick_rate), tick_rate)],
                rate,
            ));
            let audio = r(ticks, i64::from(tick_rate));
            let bound = sum(&[r(1, i64::from(rate)), rounding()]);
            assert_eq!(starts.starts()[1], audio);
            assert_eq!(
                starts.bounds()[0],
                bound,
                "{ticks} at {tick_rate} to {rate}"
            );
            let minimum = audio.add(r(9, 10)).and_then(|length| length.sub(bound));
            assert_eq!(starts.minimum_length(), minimum.unwrap());
        }
    }

    #[test]
    fn sources_of_unusual_sample_rates_have_starts_and_a_minimum() {
        // Three pieces of 40 s at 44100, 44101 and 48001 Hz. The common denominator of the starts
        // is 93354941654100. With the bounds it is 40000 times that, and the sum does not fit.
        let starts = starts_of(&audio_timing(
            &[
                (1_764_001, 44_100),
                (1_764_041, 44_101),
                (1_920_041, 48_001),
                (48_001, 48_001),
            ],
            48_000,
        ));
        let exact = sum(&[
            r(1_764_001, 44_100),
            r(1_764_041, 44_101),
            r(1_920_041, 48_001),
        ]);
        assert_eq!(starts.starts()[3], exact);
        assert_eq!(starts.expected_length(), exact.add(r(1, 1)).unwrap());
        let bound = sum(&[r(1, 48_000), rounding()]).to_f64();
        let minimum = exact.to_f64() + 0.9 - 3.0 * bound;
        assert!(starts.minimum_length().den() <= 1_000_000);
        let less = minimum - starts.minimum_length().to_f64();
        assert!((0.0..1.1e-6).contains(&less), "{less}");
    }

    #[test]
    fn thirty_pieces_of_one_frame_start_the_next_at_one_second() {
        let mut pieces = vec![piece(1_600, 48_000, 1); 30];
        pieces.push(piece(48_000, 48_000, 25));
        let starts = starts_of(&timing(pieces, r(25, 1), 48_000));
        assert_eq!(starts.starts()[30], r(1, 1));
        assert_eq!(starts.starts()[15], r(1, 2));
    }

    #[test]
    fn a_frame_rate_of_ntsc_counts_exactly() {
        // 100 ms at 48000 Hz and 30000/1001 frames per second: 3 frames last 100.1 ms.
        let starts = starts_of(&timing(
            vec![piece(4_800, 48_000, 3), piece(48_000, 48_000, 30)],
            r(30_000, 1_001),
            48_000,
        ));
        assert_eq!(starts.starts()[1], r(1_001, 10_000));
    }

    #[test]
    fn the_expected_length_ends_with_the_audio_of_the_last_piece() {
        // One piece of 1.6 s at 1 frame per second: 2 frames last 2 s, but `concat` adds no
        // silence after the last piece, so the audio ends at 1.6 s.
        let starts = starts_of(&timing(vec![piece(76_800, 48_000, 2)], r(1, 1), 48_000));
        assert_eq!(starts.starts(), [r(0, 1)]);
        assert_eq!(starts.expected_length(), r(8, 5));
        // No piece before the last, so no bound: the minimum is 100 ms less.
        assert_eq!(starts.minimum_length(), r(3, 2));
        // The last piece of 500 ms with 13 frames ends at 500 ms.
        let starts = starts_of(&timing(vec![piece(24_000, 48_000, 13)], r(25, 1), 48_000));
        assert_eq!(starts.expected_length(), r(1, 2));
        // After a piece of 520 ms.
        let starts = starts_of(&timing(
            vec![piece(24_000, 48_000, 13), piece(24_000, 48_000, 13)],
            r(25, 1),
            48_000,
        ));
        assert_eq!(starts.expected_length(), r(51, 50));
    }

    #[test]
    fn condition_3_passes_at_the_edge_of_the_tolerance_without_bounds() {
        // One piece: the expected length is 1.6 s, and the minimum 1.5 s.
        let starts = starts_of(&timing(vec![piece(76_800, 48_000, 2)], r(1, 1), 48_000));
        assert_eq!(
            starts.check_length(audio_length(24_000, 16_000).unwrap()),
            Ok(())
        );
        assert_eq!(
            starts.check_length(audio_length(25_600, 16_000).unwrap()),
            Ok(())
        );
        // Longer audio passes: the condition has no upper limit.
        assert_eq!(
            starts.check_length(audio_length(99_999, 16_000).unwrap()),
            Ok(())
        );
        assert_eq!(
            starts.check_length(audio_length(23_999, 16_000).unwrap()),
            Err(TooShort {
                length: r(23_999, 16_000),
                minimum: r(3, 2),
            })
        );
    }

    #[test]
    fn condition_3_takes_off_the_bounds_of_the_pieces_before_the_last() {
        // Two pieces of 20 samples at 8000 Hz with 2 frames at 960 frames per second, then one
        // second. Each short piece has 2.5 ms of audio and 2.0833 ms of video, so its bound is
        // 1/2400 s, plus one sample at 48000 Hz, plus 2.25 µs.
        let starts = starts_of(&timing(
            vec![
                piece(20, 8_000, 2),
                piece(20, 8_000, 2),
                piece(8_000, 8_000, 960),
            ],
            r(960, 1),
            48_000,
        ));
        let bound = sum(&[r(1, 2_400), r(1, 48_000), rounding()]);
        assert_eq!(starts.bounds()[0], bound);
        assert_eq!(starts.starts()[2], r(5, 1000));
        assert_eq!(starts.expected_length(), r(1_005, 1_000));
        // The bound of the last piece does not count: 1.005 s, less two bounds, less 100 ms.
        let minimum = r(1_005, 1_000).sub(sum(&[bound, bound, r(1, 10)])).unwrap();
        assert_eq!(starts.minimum_length(), minimum);
        assert_eq!(minimum, r(10_849_446, 12_000_000));
        assert_eq!(starts.check_length(minimum), Ok(()));
        assert!(starts
            .check_length(minimum.sub(r(1, 12_000_000)).unwrap())
            .is_err());
        // At 16000 Hz, 14466 samples pass and 14465 fail. Without the bounds, 14466 would fail.
        assert_eq!(starts.check_length(r(14_466, 16_000)), Ok(()));
        assert!(starts.check_length(r(14_465, 16_000)).is_err());
        assert!(r(14_466, 16_000) < r(1_005, 1_000).sub(r(1, 10)).unwrap());
    }

    #[test]
    fn condition_3_takes_off_the_audio_of_the_pieces_of_one_frame() {
        // Three pieces of 1/30 s at 48000 Hz with one frame each, then one second at 25 frames
        // per second. The expected length is 1.1 s, and the bound of each short piece is its
        // audio, so the minimum is 1.1 s less 0.1 s less 100 ms: 14400 samples at 16000 Hz.
        let mut pieces = vec![piece(1_600, 48_000, 1); 3];
        pieces.push(piece(48_000, 48_000, 25));
        let starts = starts_of(&timing(pieces, r(25, 1), 48_000));
        assert_eq!(starts.expected_length(), r(11, 10));
        assert_eq!(starts.minimum_length(), r(9, 10));
        assert_eq!(starts.check_length(r(14_400, 16_000)), Ok(()));
        assert!(starts.check_length(r(14_399, 16_000)).is_err());
    }

    #[test]
    fn no_length_is_computed_after_the_last_piece() {
        // Three pieces of 30 ms at three rates near 96000 Hz, then 98879 ticks with 31 frames at
        // 30000/1001 frames per second. The video of the last piece is longer than its audio, and
        // the start after it would not fit a `Rational`, but no piece starts there.
        let pieces = vec![
            piece(2_880, 95_999, 0),
            piece(2_880, 95_989, 0),
            piece(2_880, 95_987, 0),
            piece(98_879, 95_999, 31),
        ];
        let starts = starts_of(&timing(pieces, r(30_000, 1_001), 95_999));
        let audio = |ticks: i64, rate: i64| r(ticks, rate);
        let start = sum(&[
            audio(2_880, 95_999),
            audio(2_880, 95_989),
            audio(2_880, 95_987),
        ]);
        assert_eq!(starts.starts()[3], start);
        assert_eq!(
            starts.expected_length(),
            start.add(audio(98_879, 95_999)).unwrap()
        );
        assert!(start.add(r(31, 1).div(r(30_000, 1_001)).unwrap()).is_none());
    }

    #[test]
    fn the_end_of_each_piece_is_the_start_of_the_next_and_then_the_audio() {
        let starts = starts_of(&timing(
            vec![piece(24_000, 48_000, 13), piece(48_000, 48_000, 25)],
            r(25, 1),
            48_000,
        ));
        assert_eq!(starts.ends(r(3, 2)), [r(13, 25), r(3, 2)]);
        // Audio that ends before the start of the last piece ends the last piece at its start.
        assert_eq!(starts.ends(r(1, 2)), [r(13, 25), r(13, 25)]);
        let one = starts_of(&timing(vec![piece(24_000, 48_000, 13)], r(25, 1), 48_000));
        assert_eq!(one.ends(r(1, 2)), [r(1, 2)]);
    }

    #[test]
    fn a_timing_without_pieces_or_with_a_rate_of_0_gives_no_starts() {
        assert_eq!(
            PieceStarts::compute(&timing(Vec::new(), r(25, 1), 48_000)),
            Err(TimingError::NoPieces)
        );
        assert_eq!(
            PieceStarts::compute(&timing(vec![piece(1, 48_000, 1)], r(25, 1), 0)),
            Err(TimingError::Overflow)
        );
        assert_eq!(
            PieceStarts::compute(&timing(vec![piece(1, 0, 1)], r(25, 1), 48_000)),
            Err(TimingError::Overflow)
        );
        // A tick rate of 0 before the last piece, where no value of the result divides by it.
        assert_eq!(
            PieceStarts::compute(&timing(
                vec![piece(0, 0, 2), piece(48_000, 48_000, 25)],
                r(25, 1),
                48_000
            )),
            Err(TimingError::Overflow)
        );
        assert_eq!(
            PieceStarts::compute(&timing(vec![piece(1, 48_000, 1)], r(0, 1), 48_000)),
            Err(TimingError::FrameRate)
        );
        assert_eq!(
            PieceStarts::compute(&timing(vec![piece(1, 48_000, 1)], r(-25, 1), 48_000)),
            Err(TimingError::FrameRate)
        );
        // A rate that the `color` source of FFmpeg refuses.
        assert_eq!(
            PieceStarts::compute(&timing(
                vec![piece(1, 48_000, 1)],
                r(3_000_000_000, 1),
                48_000
            )),
            Err(TimingError::FrameRate)
        );
        // Without video.
        for (pieces, rate, error) in [
            (&[][..], 48_000, TimingError::NoPieces),
            (&[(1, 48_000)], 0, TimingError::Overflow),
            (&[(1, 0)], 48_000, TimingError::Overflow),
        ] {
            assert_eq!(
                PieceStarts::compute(&audio_timing(pieces, rate)),
                Err(error)
            );
        }
        assert_eq!(audio_length(1, 0), None);
        assert_eq!(audio_length(u64::MAX, 16_000), None);
        assert_eq!(audio_length(8_000, 16_000), Some(r(1, 2)));
    }

    #[test]
    fn the_video_counts_at_the_rate_that_ffmpeg_reads_from_the_stand_in() {
        // The review: a piece of 299.99 s of a source with no audio stream, 7500 frames at
        // 2499999/100000 frames per second, then one second. The stand-in reads the rate as 25/1,
        // so the video lasts 300 s, not 300.00012 s, and the second piece starts at 300 s
        // (FFmpeg 9.1: sample 4799999.947 at 16000 Hz).
        let starts = starts_of(&timing(
            vec![piece(14_399_520, 48_000, 7_500), piece(48_000, 48_000, 25)],
            r(2_499_999, 100_000),
            48_000,
        ));
        assert_eq!(starts.starts()[1], r(300, 1));
        assert_eq!(
            starts.bounds()[0],
            sum(&[r(1, 48_000), rounding()]),
            "the audio is shorter than the video"
        );
        // A rate with small terms counts exactly.
        let starts = starts_of(&timing(
            vec![piece(480, 48_000, 2), piece(48_000, 48_000, 24)],
            r(30_000, 1_001),
            48_000,
        ));
        assert_eq!(starts.starts()[1], r(1_001, 15_000));
    }

    #[test]
    fn the_minimum_needs_no_sum_of_the_bounds() {
        // The review: three pieces of 4320 ticks at 48001, 47999 and 47998 Hz with 2 frames each
        // at 25 frames per second, then one second at 48000 Hz. The sum of the bounds of the first
        // three pieces does not fit a `Rational`, but each value of the result does. FFmpeg 9.1
        // wrote 20321 samples at 16000 Hz.
        let pieces = vec![
            piece(4_320, 48_001, 2),
            piece(4_320, 47_999, 2),
            piece(4_320, 47_998, 2),
            piece(48_000, 48_000, 25),
        ];
        let starts = starts_of(&timing(pieces, r(25, 1), 48_000));
        let first_three = sum(&[r(4_320, 48_001), r(4_320, 47_999), r(4_320, 47_998)]);
        assert_eq!(starts.starts()[3], first_three);
        assert_eq!(starts.expected_length(), first_three.add(r(1, 1)).unwrap());
        // Each piece gives its video less one output sample and the rounding: 3 * (2/25 -
        // 1/48000 - 9/4000000) + 1 - 1/10.
        assert_eq!(starts.minimum_length(), r(4_559_723, 4_000_000));
        let bounds = starts.bounds();
        assert!(bounds[0]
            .add(bounds[1])
            .and_then(|two| two.add(bounds[2]))
            .is_none());
        assert_eq!(starts.check_length(r(20_321, 16_000)), Ok(()));
        assert!(starts.check_length(r(18_238, 16_000)).is_err());
        assert_eq!(starts.check_length(r(18_239, 16_000)), Ok(()));
    }

    #[test]
    fn a_step_of_the_minimum_that_does_not_fit_an_i64_gives_no_overflow() {
        // The third review, at 999999/40000 frames per second and 48001 Hz: pieces of 50, 1 and
        // 1 s with 1250, 25 and 25 frames. The length less the bound of the first piece has the
        // numerator 9600195567995432009, more than an `i64`, but the minimum fits. FFmpeg 9.1
        // wrote 832001 samples at 16000 Hz.
        let frame_rate = r(999_999, 40_000);
        let pieces = vec![
            piece(2_400_050, 48_001, 1_250),
            piece(48_001, 48_001, 25),
            piece(48_001, 48_001, 25),
        ];
        let starts = starts_of(&timing(pieces, frame_rate, 48_001));
        assert_eq!(
            starts.starts(),
            [r(0, 1), r(50_000_000, 999_999), r(17_000_000, 333_333)]
        );
        assert_eq!(starts.expected_length(), r(17_333_333, 333_333));
        assert_eq!(
            starts.minimum_length(),
            r(1_660_833_093_864_544_003, 32_000_634_666_000_000)
        );
        let bound = sum(&[r(1, 48_001), rounding()]);
        assert_eq!(starts.bounds(), [bound, bound, bound]);
        assert!(r(50_000_000, 999_999).sub(bound).is_none());
        assert_eq!(starts.check_length(r(832_001, 16_000)), Ok(()));
        // The second input: (2256047 ticks, 1175 frames) and (51841 ticks, 27 frames). The sum
        // with the audio of the last piece, before the tolerance, has the numerator
        // 9231547360631432009. FFmpeg 9.1 wrote 769281 samples at 16000 Hz.
        let pieces = vec![piece(2_256_047, 48_001, 1_175), piece(51_841, 48_001, 27)];
        let starts = starts_of(&timing(pieces, frame_rate, 48_001));
        assert_eq!(starts.starts(), [r(0, 1), r(47_000_000, 999_999)]);
        assert_eq!(
            starts.minimum_length(),
            r(9_212_346_979_831_832_009, 192_003_807_996_000_000)
        );
        assert!(starts.minimum_length().add(r(1, 10)).is_none());
        assert_eq!(starts.check_length(r(769_281, 16_000)), Ok(()));
    }

    #[test]
    fn a_video_that_does_not_fit_an_i64_gives_no_overflow() {
        // At 1000999 frames per second, a piece of 9223372036854854060 frames, more than an
        // `i64`, lasts 9223372036854854060/1000999 s, which does not fit a `Rational`. With the
        // 2 frames of the piece before it, the start of the last piece is a whole number of
        // seconds, and each value of the result fits.
        let pieces = vec![
            piece(0, 4_000_000, 2),
            piece(0, 4_000_000, 9_223_372_036_854_854_060),
            piece(4_000_000, 4_000_000, 0),
        ];
        let frame_rate = r(1_000_999, 1);
        assert!(i64::try_from(9_223_372_036_854_854_060_u64).is_err());
        let starts = starts_of(&timing(pieces, frame_rate, 4_000_000));
        assert_eq!(
            starts.starts(),
            [r(0, 1), r(2, 1_000_999), r(9_214_167_083_938, 1)]
        );
        assert_eq!(starts.bounds(), [r(1, 400_000), r(1, 400_000), r(1, 1)]);
        assert_eq!(starts.expected_length(), r(9_214_167_083_939, 1));
        assert_eq!(
            starts.minimum_length(),
            r(1_842_833_416_787_779_999, 200_000)
        );
    }

    #[test]
    fn the_exact_sum_gives_none_only_for_a_sum_that_does_not_fit() {
        assert_eq!(exact_sum(&[]), Some(r(0, 1)));
        assert_eq!(exact_sum(&[(1, 3), (2, 3)]), Some(r(1, 1)));
        // The whole parts are rounded down, so a term less than 0 keeps a remainder of at least 0.
        assert_eq!(exact_sum(&[(-1, 10), (7, 4)]), Some(r(33, 20)));
        assert_eq!(exact_sum(&[(-7, 4)]), Some(r(-7, 4)));
        // Terms that do not fit an `i64` and cancel.
        let big = i128::from(i64::MAX) * 4;
        assert_eq!(exact_sum(&[(big + 1, 3), (-big, 3)]), Some(r(1, 3)));
        // A sum that does not fit: its denominator and its numerator.
        assert_eq!(
            exact_sum(&[(1, 999_983), (1, 999_979), (1, 999_961), (1, 999_959)]),
            None
        );
        assert_eq!(exact_sum(&[(i128::from(i64::MAX), 1), (1, 1)]), None);
        assert_eq!(
            exact_sum(&[(i128::from(i64::MAX), 1)]),
            Some(r(i64::MAX, 1))
        );
        assert_eq!(exact_sum(&[(1, 0)]), None);
        assert_eq!(exact_sum(&[(1, -2)]), None);
        // The sum that can be less: the exact one when it fits, or else a whole microsecond.
        assert_eq!(sum_or_less(&[(1, 3), (-1, 10)]), Some(r(7, 30)));
        let small = [(1, 999_983), (1, 999_979), (1, 999_961), (1, 999_959)];
        assert_eq!(sum_or_less(&small), Some(r(1, 250_000)));
        let less = [&small[..], &[(-1, 1)]].concat();
        assert_eq!(sum_or_less(&less), Some(r(-249_999, 250_000)));
        assert_eq!(sum_or_less(&[(i128::from(i64::MAX), 1), (1, 1)]), None);
        assert_eq!(sum_or_less(&[(1, 0)]), None);
        // Each step reduces the sum: 1/2^40 + 1/3^25 - 1/3^25 has the denominator 2^40 * 3^25,
        // more than an `i64`, before the last reduce.
        let thirds = 3_i128.pow(25);
        assert_eq!(
            exact_sum(&[(1, 1 << 40), (1, thirds), (-1, thirds)]),
            Some(r(1, 1 << 40))
        );
        // Each step uses the common factor of the denominators: 2^100 * 2^100 does not fit.
        assert_eq!(
            exact_sum(&[(1, 1 << 100), ((1 << 100) - 1, 1 << 100)]),
            Some(r(1, 1))
        );
    }

    #[test]
    fn a_sum_that_does_not_fit_gives_overflow() {
        // Each piece has a prime tick rate, so the denominator of the sum grows past an i64.
        let pieces = [999_983_u32, 999_979, 999_961, 999_959]
            .into_iter()
            .map(|rate| piece(i64::from(rate) - 1, rate, 0))
            .collect();
        assert_eq!(
            PieceStarts::compute(&timing(pieces, r(25, 1), 48_000)),
            Err(TimingError::Overflow)
        );
    }
}
