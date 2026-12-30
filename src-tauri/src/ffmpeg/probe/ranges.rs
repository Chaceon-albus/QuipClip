//! The ranges of the timeline that a read takes: their join, their bounds in a request to ffprobe,
//! and the frames that reach into them.
//!
//! A range is a start and an end in seconds. Without a start, it begins at the start of the file.

use crate::time::{format_seconds, Rational};

/// `ranges` in order of time, where those that overlap or touch are one range. One run of ffprobe
/// reads each of them, and the check of the audio counts them (ADR 097).
///
/// A range without a start comes first, and it touches each range that starts at or before its end.
pub(in crate::ffmpeg) fn joined_ranges(
    ranges: &[(Option<Rational>, Rational)],
) -> Vec<(Option<Rational>, Rational)> {
    join_ranges(ranges.iter().map(|&(start, end)| (start, end, ())))
        .into_iter()
        .map(|(start, end, ())| (start, end))
        .collect()
}

/// [`joined_ranges`] with a mark for each range. A joined range has the smallest mark of its ranges.
pub(in crate::ffmpeg) fn join_ranges<Mark: Ord>(
    ranges: impl Iterator<Item = (Option<Rational>, Rational, Mark)>,
) -> Vec<(Option<Rational>, Rational, Mark)> {
    let mut sorted: Vec<(Option<Rational>, Rational, Mark)> = ranges.collect();
    // `None` sorts in front of each `Some`.
    sorted.sort_unstable();
    let mut joined: Vec<(Option<Rational>, Rational, Mark)> = Vec::with_capacity(sorted.len());
    for (start, end, mark) in sorted {
        match joined.last_mut() {
            Some(last) if start <= Some(last.1) => {
                last.1 = last.1.max(end);
                if mark < last.2 {
                    last.2 = mark;
                }
            }
            _ => joined.push((start, end, mark)),
        }
    }
    joined
}

/// `range` with the bounds that a request to ffprobe names, or `None` when one of them cannot be
/// written in microseconds.
///
/// The start moves 1 µs earlier and the end 1 µs later, and then each is rounded to a whole
/// microsecond. So each bound moves outward by at least 0.5 µs, and the rounding loses no part of
/// the range.
pub(super) fn requested_range(
    (start, end): (Option<Rational>, Rational),
) -> Option<(Option<Rational>, Rational)> {
    let bound = |seconds, by| Rational::new(moved_microseconds(seconds, by)?, 1_000_000);
    let start = match start {
        Some(start) => Some(bound(start, -1)?),
        None => None,
    };
    Some((start, bound(end, 1)?))
}

/// `seconds` moved by `by` microseconds and then rounded to whole microseconds, or `None` when the
/// count does not fit. A half rounds away from zero, as in [`format_seconds`].
///
/// A sum of two [`Rational`]s can overflow although its rounded value fits, for example at a time
/// base of 1/1000000007. So this calculates in `i128`.
fn moved_microseconds(seconds: Rational, by: i128) -> Option<i64> {
    let den = i128::from(seconds.den());
    let moved = i128::from(seconds.num()) * 1_000_000 + by * den;
    let magnitude = (2 * moved.abs() + den) / (2 * den);
    i64::try_from(moved.signum() * magnitude).ok()
}

/// Spell `range` for `-read_intervals`, or `None` when [`requested_range`] has none.
///
/// A range without a start is the interval `%<end>`, which ffprobe reads from the start of its
/// input with no seek.
pub(super) fn read_interval_argument(range: (Option<Rational>, Rational)) -> Option<String> {
    let (start, end) = requested_range(range)?;
    let start = match start {
        Some(start) => format_seconds(start, 6)?,
        None => String::new(),
    };
    Some(format!("{start}%{}", format_seconds(end, 6)?))
}

/// The ranges whose frames the gaps, the end and the longest frame count
/// ([`super::AudioGapRead::counted`]), in order of time.
///
/// A frame reaches into a range when its end lies behind the start of the range, and its start lies
/// at or in front of the end of the range. The bounds are those of [`requested_range`].
#[derive(Debug, Clone)]
pub(super) struct CountedRanges(Vec<(Option<Rational>, Rational)>);

impl CountedRanges {
    /// `None` when [`requested_range`] has no bounds for a range.
    pub(super) fn new(ranges: &[(Option<Rational>, Rational)]) -> Option<Self> {
        let joined = joined_ranges(ranges).into_iter();
        joined.map(requested_range).collect::<Option<_>>().map(Self)
    }

    /// Whether the frame from `start` to `end` reaches into one of the ranges.
    pub(super) fn reached_by(&self, start: Rational, end: Rational) -> bool {
        // The first range that does not end in front of the frame. Each later one starts later.
        let first = self.0.partition_point(|(_, to)| *to < start);
        self.0
            .get(first)
            .is_some_and(|(from, _)| from.is_none_or(|from| from < end))
    }
}
