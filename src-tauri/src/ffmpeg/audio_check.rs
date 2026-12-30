//! The check of the audio: how much of the audio the reads of the audio gaps of one preparation
//! read so far (ADR 097).
//!
//! [`AudioCheck`] knows the ranges of all sources before the first read, so its total does not
//! change. The thread that drains the stdout of an ffprobe run only stores how far the run came
//! ([`RunCheck`]). The thread that watches the preparation reads the value
//! ([`AudioCheck::progress`]) and sends it, so a slow page never holds a read.

use super::probe::joined_ranges;
use crate::time::Rational;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

/// Microseconds in one second.
const MICROSECONDS_PER_SECOND: i128 = 1_000_000;

/// `Number.MAX_SAFE_INTEGER`. The two values cross as JavaScript numbers, and the page refuses a
/// larger one.
const JAVASCRIPT_MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

/// What a preparation reads while it reports progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioReadStep {
    /// The copy of the audio of a source into the work directory (ADR 112). Only a recognition of
    /// speech makes one.
    Copy,
    /// The check of the audio (ADR 097).
    Check,
}

/// How much of the audio the reads read, in whole microseconds of the timelines of the sources.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioCheckProgress {
    pub step: AudioReadStep,
    /// From 0 to [`Self::total_us`]. It is equal to the total only when no read is left.
    pub read_us: u64,
    /// Above 0.
    pub total_us: u64,
}

/// The ranges that the read of one source reads.
#[derive(Debug, Clone, Copy)]
pub struct CheckedRanges<'a> {
    /// The ranges of [`super::AudioGapRead::ranges`].
    pub ranges: &'a [(Option<Rational>, Rational)],
    /// The start of the container, in seconds. A range without a start counts from here.
    pub container_start: Rational,
}

/// The progress of the reads of the audio gaps of one preparation.
///
/// Each value that a read stores only grows, so [`Self::progress`] only grows too.
#[derive(Debug)]
pub struct AudioCheck {
    sources: Vec<CheckedSource>,
    total_us: u64,
}

/// One source of the preparation. A source whose audio the job does not read has no range.
#[derive(Debug)]
struct CheckedSource {
    /// In order of time. Two of them never overlap or touch.
    ranges: Vec<CheckedRange>,
    /// True when the read of the source ended, whatever its answer is.
    ended: AtomicBool,
}

impl CheckedSource {
    fn has_ended(&self) -> bool {
        self.ended.load(Ordering::SeqCst)
    }

    fn total_us(&self) -> u64 {
        saturating_sum(self.ranges.iter().map(|range| range.length_us))
    }

    /// The part that the runs read, for a source whose read did not end.
    fn read_us(&self) -> u64 {
        saturating_sum(
            self.ranges
                .iter()
                .map(|range| range.read_us.load(Ordering::SeqCst)),
        )
    }
}

#[derive(Debug)]
struct CheckedRange {
    /// The start on the timeline of the container, in seconds.
    start: Rational,
    /// The length in whole microseconds, rounded down.
    length_us: u64,
    /// The part in front of the end of the last frame, in whole microseconds, rounded down, and
    /// [`Self::length_us`] when the run that reads the range ended.
    read_us: AtomicU64,
}

impl CheckedRange {
    fn new(start: Rational, end: Rational) -> Self {
        Self {
            start,
            // A container whose reported start lies behind the end of the range gives no length.
            length_us: microseconds_between(start, end).min(JAVASCRIPT_MAX_SAFE_INTEGER),
            read_us: AtomicU64::new(0),
        }
    }

    /// Store that a frame ended at `end`.
    fn read_to(&self, end: Rational) {
        let read = microseconds_between(self.start, end).min(self.length_us);
        // A timestamp can go back, and the stored part must not.
        self.read_us.fetch_max(read, Ordering::SeqCst);
    }

    /// The run that reads the range ended, so the range is complete.
    fn end(&self) {
        self.read_us.store(self.length_us, Ordering::SeqCst);
    }
}

impl AudioCheck {
    /// The check of the sources of one preparation, in their order there. `None` stands for a
    /// source whose audio the job does not read, and it counts nothing.
    pub fn new<'a>(sources: impl IntoIterator<Item = Option<CheckedRanges<'a>>>) -> Arc<Self> {
        let sources: Vec<CheckedSource> = sources
            .into_iter()
            .map(|source| CheckedSource {
                ended: AtomicBool::new(source.is_none()),
                ranges: source.map_or_else(Vec::new, |source| {
                    joined_ranges(source.ranges)
                        .into_iter()
                        .map(|(start, end)| {
                            CheckedRange::new(start.unwrap_or(source.container_start), end)
                        })
                        .collect()
                }),
            })
            .collect();
        let total_us = saturating_sum(sources.iter().map(CheckedSource::total_us));
        Arc::new(Self { sources, total_us })
    }

    /// How much the reads read so far, or `None` when they have no audio to read. The value never
    /// gets smaller.
    ///
    /// It is equal to the total only when the read of each source ended. The last frame of a read
    /// can end behind its last range, and ffprobe can then still read the file up to the next packet
    /// of the audio. The value stays 1 microsecond below the total for that time.
    ///
    /// A read can end while this looks at the sources. So this asks each source once whether its
    /// read ended, and uses that answer for its part and for the total. With a second question, the
    /// end of the last read could give 1 microsecond below the total, although each read ended.
    pub fn progress(&self) -> Option<AudioCheckProgress> {
        let total_us = self.total_us.min(JAVASCRIPT_MAX_SAFE_INTEGER);
        let below_total = total_us.checked_sub(1)?;
        let mut each_ended = true;
        let read_us = saturating_sum(self.sources.iter().map(|source| {
            if source.has_ended() {
                source.total_us()
            } else {
                each_ended = false;
                source.read_us()
            }
        }));
        let most = if each_ended { total_us } else { below_total };
        Some(AudioCheckProgress {
            step: AudioReadStep::Check,
            read_us: read_us.min(most),
            total_us,
        })
    }

    /// The part of the source `index`, in the order of [`Self::new`].
    pub fn source(self: &Arc<Self>, index: usize) -> SourceCheck {
        SourceCheck {
            check: Arc::clone(self),
            source: index,
        }
    }
}

/// The part of an [`AudioCheck`] that the read of one source fills.
#[derive(Debug, Clone)]
pub struct SourceCheck {
    check: Arc<AudioCheck>,
    source: usize,
}

impl SourceCheck {
    /// For the run of ffprobe that reads the range `index` of [`joined_ranges`].
    pub(super) fn run_of(&self, index: usize) -> RunCheck {
        RunCheck {
            source: self.clone(),
            range: index,
        }
    }

    /// The read of the source ended, so all of its ranges are done. That is also so when the read
    /// failed, and for the ranges of a run that did not start.
    pub fn end(&self) {
        self.source().ended.store(true, Ordering::SeqCst);
    }

    fn source(&self) -> &CheckedSource {
        &self.check.sources[self.source]
    }
}

/// The part of a [`SourceCheck`] that one run of ffprobe fills. The runs of one source can work at
/// the same time, because each one stores only into its own range.
#[derive(Debug, Clone)]
pub(super) struct RunCheck {
    source: SourceCheck,
    range: usize,
}

impl RunCheck {
    /// The run read a frame that ends at `end`, in seconds on the timeline of the container.
    pub(super) fn read_to(&self, end: Rational) {
        self.range().read_to(end);
    }

    /// The run ended, so its range is done. That is also so when the run failed or took too long,
    /// and when the audio ended in front of the end of the range. Other runs of the source can
    /// still work.
    pub(super) fn end(&self) {
        self.range().end();
    }

    fn range(&self) -> &CheckedRange {
        &self.source.source().ranges[self.range]
    }
}

/// The time from `start` to `end` in whole microseconds, rounded down, or 0 when `end` lies in front
/// of `start`.
///
/// The exact time does not always fit a [`Rational`]. So this rounds each bound down and compares the
/// rests: the time is 1 microsecond shorter when the rest of `end` is smaller than that of `start`.
fn microseconds_between(start: Rational, end: Rational) -> u64 {
    // The whole microseconds, and the rest as a numerator over the denominator.
    let split = |seconds: Rational| {
        let denominator = i128::from(seconds.den());
        let microseconds = i128::from(seconds.num()) * MICROSECONDS_PER_SECOND;
        (
            microseconds.div_euclid(denominator),
            microseconds.rem_euclid(denominator),
            denominator,
        )
    };
    let (start, start_rest, start_denominator) = split(start);
    let (end, end_rest, end_denominator) = split(end);
    // Each rest is smaller than its denominator, so both products are below 2^126.
    let end_rest_is_smaller = end_rest * start_denominator < start_rest * end_denominator;
    let time = end - start - i128::from(end_rest_is_smaller);
    u64::try_from(time.max(0)).unwrap_or(u64::MAX)
}

fn saturating_sum(values: impl Iterator<Item = u64>) -> u64 {
    values.fold(0, u64::saturating_add)
}

#[cfg(test)]
impl SourceCheck {
    /// The check of a read of `ranges` alone, in a container that starts at 0.
    pub(crate) fn alone(ranges: &[(Option<Rational>, Rational)]) -> Self {
        AudioCheck::new([Some(CheckedRanges {
            ranges,
            container_start: Rational::new(0, 1).unwrap(),
        })])
        .source(0)
    }

    /// Store that the run of each range of the source read a frame that ends at `seconds`.
    pub(crate) fn read_to(&self, seconds: i64) {
        for range in 0..self.source().ranges.len() {
            self.run_of(range)
                .read_to(Rational::new(seconds, 1).unwrap());
        }
    }

    /// [`AudioCheck::progress`] as the read part and the total, or `None` without a total.
    ///
    /// Only tests that start a shell script use it, so Windows has none.
    #[cfg(unix)]
    pub(crate) fn progress(&self) -> Option<(u64, u64)> {
        self.check
            .progress()
            .map(|progress| (progress.read_us, progress.total_us))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seconds(text: &str) -> Rational {
        Rational::from_decimal_str(text).unwrap()
    }

    fn range(start: &str, end: &str) -> (Option<Rational>, Rational) {
        (Some(seconds(start)), seconds(end))
    }

    fn check_from(
        container_start: &str,
        sources: &[&[(Option<Rational>, Rational)]],
    ) -> Arc<AudioCheck> {
        AudioCheck::new(sources.iter().map(|ranges| {
            (!ranges.is_empty()).then(|| CheckedRanges {
                ranges,
                container_start: seconds(container_start),
            })
        }))
    }

    /// The read part and the total, in microseconds.
    fn value(check: &AudioCheck) -> (u64, u64) {
        let progress = check.progress().expect("the check has audio to read");
        (progress.read_us, progress.total_us)
    }

    #[test]
    fn the_total_counts_ranges_that_overlap_or_touch_once() {
        let check = check_from(
            "0",
            &[&[
                range("60", "62.5"),
                range("0", "2"),
                range("1", "3"),
                range("3", "4"),
                range("1", "1.5"),
            ]],
        );
        assert_eq!(value(&check), (0, 6_500_000));
    }

    #[test]
    fn a_range_without_a_start_counts_from_the_start_of_the_container() {
        let none = |end| (None, seconds(end));
        assert_eq!(value(&check_from("0", &[&[none("20")]])).1, 20_000_000);
        assert_eq!(value(&check_from("12", &[&[none("20")]])).1, 8_000_000);
        assert_eq!(value(&check_from("-1.5", &[&[none("20")]])).1, 21_500_000);
        // It joins the range that starts in front of its end.
        assert_eq!(
            value(&check_from("12", &[&[range("19", "25"), none("20")]])).1,
            13_000_000
        );
        // It has no part when it ends in front of the start that the container reports.
        assert_eq!(
            value(&check_from("12", &[&[none("10"), range("19", "25")]])).1,
            6_000_000
        );
    }

    #[test]
    fn a_source_that_the_job_does_not_read_counts_nothing() {
        let read = [range("0", "10")];
        assert_eq!(value(&check_from("0", &[&[], &read, &[]])), (0, 10_000_000));
        assert_eq!(check_from("0", &[&[], &[]]).progress(), None);
        assert_eq!(check_from("0", &[]).progress(), None);
        // A range that rounds to nothing.
        assert_eq!(
            check_from("0", &[&[range("1", "1.0000001")]]).progress(),
            None
        );
    }

    #[test]
    fn the_read_part_is_the_part_of_a_range_in_front_of_the_end_of_the_last_frame() {
        let check = check_from("0", &[&[range("10", "20"), range("40", "50")]]);
        let source = check.source(0);
        // ffprobe can start in front of a range and read behind its end.
        for (run, end, read) in [
            (0, "4", 0),
            (0, "10", 0),
            (0, "12.5", 2_500_000),
            // A timestamp that goes back.
            (0, "11", 2_500_000),
            (0, "-3", 2_500_000),
            // The other run. Its range counts alone.
            (1, "39.9", 2_500_000),
            (1, "41", 3_500_000),
            (1, "15", 3_500_000),
            (0, "30", 11_000_000),
            (0, "45", 11_000_000),
            (1, "49.5", 19_500_000),
        ] {
            source.run_of(run).read_to(seconds(end));
            assert_eq!(value(&check), (read, 20_000_000), "{run} {end}");
        }
    }

    #[test]
    fn the_read_part_stays_below_the_total_until_the_last_read_ended() {
        // The last frame ends behind the last range, and the next packet comes much later. ffprobe
        // still reads the file up to that packet.
        let ranges = [range("0", "60")];
        let check = check_from("0", &[&ranges, &[], &ranges]);
        for source in [0, 2] {
            check.source(source).run_of(0).read_to(seconds("60.011"));
        }
        assert_eq!(value(&check), (119_999_999, 120_000_000));
        check.source(0).end();
        assert_eq!(value(&check), (119_999_999, 120_000_000));
        check.source(2).end();
        assert_eq!(value(&check), (120_000_000, 120_000_000));
    }

    #[test]
    fn the_ranges_of_a_run_that_ended_are_done_while_other_runs_work() {
        // The audio of the first run has a gap from 60 s up to behind the range.
        let ranges = [range("0", "600"), range("1000", "1600")];
        let check = check_from("0", &[&ranges]);
        let first = check.source(0).run_of(0);
        let second = check.source(0).run_of(1);
        first.read_to(seconds("60"));
        second.read_to(seconds("1120"));
        assert_eq!(value(&check), (180_000_000, 1_200_000_000));
        first.end();
        assert_eq!(value(&check), (720_000_000, 1_200_000_000));
        // The value never gets smaller.
        first.read_to(seconds("61"));
        assert_eq!(value(&check), (720_000_000, 1_200_000_000));
        // The last run ended, and the read of the source did not.
        second.end();
        assert_eq!(value(&check), (1_199_999_999, 1_200_000_000));
        check.source(0).end();
        assert_eq!(value(&check), (1_200_000_000, 1_200_000_000));
    }

    #[test]
    fn the_read_of_a_source_whose_ranges_have_no_length_is_a_read_too() {
        let check = check_from("0", &[&[range("0", "60")], &[range("1", "1.0000001")]]);
        check.source(0).end();
        assert_eq!(value(&check), (59_999_999, 60_000_000));
        check.source(1).end();
        assert_eq!(value(&check), (60_000_000, 60_000_000));
    }

    #[test]
    fn the_length_of_a_range_rounds_down_and_a_frame_that_ends_at_its_end_completes_it() {
        // In thirds of a second, no bound is a whole microsecond. The end rounds down to 1333333
        // microseconds and the start to 666666, which is 1 microsecond more than the length.
        let third = |count| Rational::new(count, 3).unwrap();
        let ranges = [(Some(third(2)), third(4)), (Some(third(5)), third(9))];
        let check = check_from("0", &[&ranges, &[range("0", "1")]]);
        assert_eq!(value(&check), (0, 666_666 + 1_333_333 + 1_000_000));
        let first = check.source(0).run_of(0);
        first.read_to(third(3));
        assert_eq!(value(&check).0, 333_333);
        first.read_to(third(4));
        assert_eq!(value(&check).0, 666_666);
        let second = check.source(0).run_of(1);
        second.read_to(third(8));
        assert_eq!(value(&check).0, 1_666_666);
        second.read_to(third(9));
        assert_eq!(value(&check).0, 1_999_999);
        check.source(0).end();
        assert_eq!(value(&check).0, 1_999_999);
    }

    #[test]
    fn a_time_that_does_not_fit_a_rational_rounds_down_too() {
        let start = Rational::new(200_000_001, 1_000_000_007).unwrap();
        let end = seconds("22.278639")
            .add(Rational::new(1024, 44_100).unwrap())
            .unwrap();
        assert_eq!(end.sub(start), None);
        assert_eq!(microseconds_between(start, end), 22_101_858);
        assert_eq!(microseconds_between(end, start), 0);
    }

    #[test]
    fn the_time_between_two_bounds_is_the_exact_time_rounded_down() {
        // Small bounds, whose exact time is easy to calculate: in thirds, sevenths and ninths of a
        // second, most of them have a rest. Bounds in front of 0 and equal rests are among them.
        let bounds: Vec<(i128, i128)> = [1, 3, 7, 9]
            .into_iter()
            .flat_map(|den| (-20..=20).map(move |num| (num, den)))
            .collect();
        let rational = |(num, den): (i128, i128)| {
            Rational::new(i64::try_from(num).unwrap(), i64::try_from(den).unwrap()).unwrap()
        };
        for &start in &bounds {
            for &end in &bounds {
                let exact = (end.0 * start.1 - start.0 * end.1) * MICROSECONDS_PER_SECOND;
                let expected = u64::try_from(exact.div_euclid(start.1 * end.1)).unwrap_or(0);
                assert_eq!(
                    microseconds_between(rational(start), rational(end)),
                    expected,
                    "{start:?} {end:?}"
                );
            }
        }
        // The same rest at both bounds takes nothing away.
        let third = |count| Rational::new(count, 3).unwrap();
        assert_eq!(microseconds_between(third(-1), third(2)), 1_000_000);
        // An end that lies in front of the start by less than 1 microsecond.
        assert_eq!(microseconds_between(seconds("1.0000001"), seconds("1")), 0);
    }

    #[test]
    fn the_time_between_the_extreme_bounds_of_a_rational_does_not_overflow() {
        let bound = |num, den| Rational::new(num, den).unwrap();
        let (lowest, highest) = (bound(-i64::MAX, 1), bound(i64::MAX, 1));
        assert_eq!(microseconds_between(lowest, highest), u64::MAX);
        assert_eq!(microseconds_between(highest, lowest), 0);
        // The largest denominators, with the largest rests: less than 1 microsecond lies between
        // the two bounds, and a whole microsecond lies there too.
        let below_one = bound(i64::MAX - 1, i64::MAX);
        let above_one = bound(i64::MAX, i64::MAX - 1);
        assert_eq!(microseconds_between(below_one, above_one), 0);
        assert_eq!(microseconds_between(below_one, below_one), 0);
        let smallest = bound(1, i64::MAX);
        assert_eq!(microseconds_between(smallest, below_one), 999_999);
        assert_eq!(microseconds_between(smallest, above_one), 1_000_000);
    }

    #[test]
    fn a_range_without_a_start_reads_from_the_start_of_the_container() {
        let check = check_from("12", &[&[(None, seconds("20"))]]);
        let run = check.source(0).run_of(0);
        run.read_to(seconds("12"));
        assert_eq!(value(&check), (0, 8_000_000));
        run.read_to(seconds("14"));
        assert_eq!(value(&check), (2_000_000, 8_000_000));
    }

    #[test]
    fn the_parts_of_the_sources_add_up_and_a_read_that_ended_is_done() {
        let first = [range("0", "10")];
        let second = [range("100", "120"), range("200", "210")];
        let check = check_from("0", &[&first, &[], &second]);
        check.source(0).run_of(0).read_to(seconds("4"));
        assert_eq!(value(&check), (4_000_000, 40_000_000));
        // The audio ended in front of the end of the range, or the read failed.
        check.source(0).end();
        assert_eq!(value(&check), (10_000_000, 40_000_000));
        // A frame behind the end of the read changes nothing.
        check.source(0).run_of(0).read_to(seconds("5"));
        assert_eq!(value(&check), (10_000_000, 40_000_000));
        check.source(2).run_of(0).read_to(seconds("110"));
        assert_eq!(value(&check), (20_000_000, 40_000_000));
        check.source(1).end();
        assert_eq!(value(&check), (20_000_000, 40_000_000));
        check.source(2).end();
        assert_eq!(value(&check), (40_000_000, 40_000_000));
    }

    #[test]
    fn runs_at_the_same_time_lose_no_part_and_the_value_never_gets_smaller() {
        // Eight runs of one source, each with a range of 1000 s that its frames reach out of.
        let ranges: Vec<(Option<Rational>, Rational)> = (0..8)
            .map(|index| {
                let start = index * 2000;
                (
                    Some(Rational::new(start, 1).unwrap()),
                    Rational::new(start + 1000, 1).unwrap(),
                )
            })
            .collect();
        let check = check_from("0", &[&ranges]);
        let ended = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let watcher = scope.spawn(|| {
                let mut last = 0;
                while !ended.load(Ordering::SeqCst) {
                    let (read, total) = value(&check);
                    assert!(read >= last && read <= total, "{last} {read} {total}");
                    last = read;
                }
            });
            let runs: Vec<_> = (0..8)
                .map(|index| {
                    let run = check.source(0).run_of(index);
                    scope.spawn(move || {
                        let start = i64::try_from(index).unwrap() * 2000;
                        for frame in -5_000..99_950 {
                            run.read_to(Rational::new(start * 100 + frame, 100).unwrap());
                        }
                    })
                })
                .collect();
            for run in runs {
                run.join().unwrap();
            }
            ended.store(true, Ordering::SeqCst);
            watcher.join().unwrap();
        });
        // Each run stopped 0.51 s in front of the end of its range.
        assert_eq!(value(&check), (8 * 999_490_000, 8_000_000_000));
        check.source(0).end();
        assert_eq!(value(&check), (8_000_000_000, 8_000_000_000));
    }

    #[test]
    fn a_look_during_the_end_of_the_last_read_gives_the_value_before_it_or_the_total() {
        // One look at this many sources takes long enough for an end in the middle of it.
        const SOURCES: usize = 1000;
        let read = [range("0", "1")];
        for round in 0..300 {
            let check = check_from("0", &[&read[..]; SOURCES]);
            for source in 0..SOURCES - 1 {
                check.source(source).end();
            }
            let looking = AtomicBool::new(false);
            std::thread::scope(|scope| {
                let end = scope.spawn(|| {
                    while !looking.load(Ordering::SeqCst) {
                        std::hint::spin_loop();
                    }
                    // The end comes at another place of a look in each round.
                    for _ in 0..round * 10 {
                        std::hint::spin_loop();
                    }
                    check.source(SOURCES - 1).end();
                });
                looking.store(true, Ordering::SeqCst);
                while !end.is_finished() {
                    let (read, _) = value(&check);
                    assert!([999_000_000, 1_000_000_000].contains(&read), "{read}");
                }
            });
            assert_eq!(value(&check), (1_000_000_000, 1_000_000_000));
        }
    }

    #[test]
    fn the_values_fit_a_safe_integer_of_the_page() {
        let huge = [
            (Some(Rational::new(i64::MIN + 1, 1).unwrap()), seconds("0")),
            (Some(seconds("1")), Rational::new(i64::MAX, 1).unwrap()),
        ];
        let check = check_from("0", &[&huge, &[range("0", "1")]]);
        assert_eq!(value(&check), (0, JAVASCRIPT_MAX_SAFE_INTEGER));
        check.source(0).end();
        check.source(1).end();
        assert_eq!(
            value(&check),
            (JAVASCRIPT_MAX_SAFE_INTEGER, JAVASCRIPT_MAX_SAFE_INTEGER)
        );
    }
}
