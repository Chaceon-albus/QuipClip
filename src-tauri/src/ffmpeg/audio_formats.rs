//! The list of the formats of the audio near the marked parts of a source (ADR 098).
//!
//! The read of the audio gaps ([`super::probe_audio_gaps`]) decodes each range of the audio in a
//! run of its own. A [`FormatFold`] takes the frames of one run and makes a [`RangeFormats`] of
//! them: the places where the format of the audio changes, and which layout the audio has at which
//! time.
//!
//! ffprobe reports the sample format, the channels and the layout of each frame, but not its sample
//! rate. A change of the rate shows only in the times of the frames. The rule for it has these
//! parts:
//!
//! - A **step** is the time from a frame with a time of its own to the next such frame
//!   ([`FrameTime::Own`]). It holds the samples of the frames in that time.
//! - A step that lasts more than 0.7 s longer than its samples is a **gap**, and one that goes back
//!   by more than 0.5 s is a **jump**. Steps that follow each other without a gap, a jump or a
//!   change of another value are a **row**.
//! - The steps of a row make **blocks** of at least 1 s and 3 steps. Each one starts in the middle
//!   of the block in front of it. When steps at the end of the row are in no block, they make a
//!   last one, which also takes steps in front of them until it has that size. A row that is too
//!   short for that is one block when it has at least 0.25 s and 4 steps, and otherwise none.
//! - A block **does not fit** when its time and its samples do not agree at the rate of the probe
//!   ([`BLOCK_PERCENT`], [`MEDIAN_PERCENT`]).
//! - Blocks that follow each other with one rate are a **stretch**. A change of the rate lies
//!   between two stretches.
//!
//! No row, no stretch and no change goes from one range into the next one.
//!
//! The times of the steps are whole microseconds, because ffprobe writes a time with six decimals.
//! So the rule compares whole numbers only.
//!
//! Each question to the list is a function of its own: [`source_layout`], [`holds_change`] and
//! [`holds_other_format`].

use super::probe::{
    invalid_frames, time_out_of_range, times_do_not_go_on, AudioProbe, ProbeParseError,
    MOST_AUDIO_GAPS,
};
use crate::time::Rational;
use std::cmp::{Ordering, Reverse};

/// A step that lasts longer than its samples by more than this is a gap.
///
/// An MPEG-TS must have a timestamp at least each 0.7 s. So another rate alone makes no gap.
const GAP_MICROSECONDS: i64 = 700_000;

/// A step that goes back by more than this is a jump.
const JUMP_MICROSECONDS: i64 = 500_000;

/// The least time of a block, and the fewest steps of it.
const BLOCK_MICROSECONDS: i64 = 1_000_000;
const BLOCK_STEPS: usize = 3;

/// The least time of a row that is too short for a block and counts as one, and the fewest steps of
/// it.
const SHORT_ROW_MICROSECONDS: i64 = 250_000;
const SHORT_ROW_STEPS: usize = 4;

/// The most, in percent, that the ratio of a block can differ from 1, and from the ratio of the
/// first block of its stretch.
const BLOCK_PERCENT: i128 = 3;

/// The most, in percent, that the median ratio of the steps of a block can differ from 1.
const MEDIAN_PERCENT: i128 = 4;

const MICROSECONDS_PER_SECOND: i64 = 1_000_000;

/// A time on the timeline of the container, from its start to its end, in seconds.
pub type Span = (Rational, Rational);

/// The layout of the channels: its name and their count. `None` is a value that ffprobe does not
/// know.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioLayout {
    pub name: Option<String>,
    pub channels: Option<u32>,
}

impl AudioLayout {
    /// The layout that the probe reports.
    pub fn of(audio: &AudioProbe) -> Self {
        Self {
            name: audio.channel_layout.clone(),
            channels: audio.channels,
        }
    }

    /// Whether the two have different names or different counts. A value that is not known makes no
    /// difference.
    fn differs(&self, other: &Self) -> bool {
        fn both_known<T: PartialEq>(one: &Option<T>, other: &Option<T>) -> bool {
            matches!((one, other), (Some(one), Some(other)) if one != other)
        }
        both_known(&self.name, &other.name) || both_known(&self.channels, &other.channels)
    }
}

/// What ffprobe says about the time of a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FrameTime {
    /// The timestamp of the packet of the frame.
    Own,
    /// A timestamp that FFmpeg calculated, from the time of a frame in front and from the first
    /// rate of the stream. A packet of an MPEG-TS can hold several frames, and only the first one
    /// has the timestamp of the packet. ffprobe gives the others no byte position.
    Calculated,
    /// No timestamp.
    Absent,
}

/// One decoded frame. `None` is a value that ffprobe does not know.
#[derive(Debug, Clone, Copy)]
pub(super) struct FormatFrame<'a> {
    /// In seconds. A frame without a timestamp starts at the end of the frame in front of it.
    pub(super) start: Rational,
    pub(super) time: FrameTime,
    pub(super) samples: u32,
    pub(super) sample_format: Option<&'a str>,
    pub(super) channels: Option<u32>,
    pub(super) layout: Option<&'a str>,
}

/// The formats of the audio in one range of the read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RangeFormats {
    /// In the order of the frames. Two that follow each other have different rates.
    stretches: Vec<Stretch>,
    /// The place of each change of the sample format, the channels or the layout, in the order of
    /// the frames. The changes at several frames with calculated times in one step have one place.
    changes: Vec<Span>,
    /// The places of the frames, in the order of the frames.
    layouts: Vec<LayoutPlace>,
}

/// Blocks of one range that follow each other with one rate.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stretch {
    /// The first block, or `None` when the blocks fit the rate of the probe.
    misfit: Option<Pace>,
    first: Span,
    last: Span,
    /// From the earliest start to the latest end of its blocks. That is not always from the start
    /// of the first one to the end of the last one, because a jump can go back inside a stretch.
    whole: Span,
}

/// A time and the samples in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Pace {
    microseconds: i64,
    samples: u64,
}

/// The time in which frames with one layout lie.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LayoutPlace {
    layout: AudioLayout,
    place: Span,
}

/// The fold over the frames of one run, in the order in which ffprobe reports them.
#[derive(Debug)]
pub(super) struct FormatFold {
    /// The sample rate that the probe reports.
    sample_rate: u32,
    /// The last known value of each kind.
    sample_format: Option<String>,
    channels: Option<u32>,
    layout: Option<String>,
    /// The step of the last frame.
    open: Option<OpenStep>,
    row: Row,
    found: RangeFormats,
}

/// A step whose end is not known yet.
#[derive(Debug)]
struct OpenStep {
    start: Rational,
    /// False when the first frame of the step has no time of its own. That is so only for the first
    /// step of a range. Such a step is in no row.
    own: bool,
    samples: u64,
    /// The layouts of its frames, each once. This has no limit of its own: a decoder knows only a
    /// few layouts, so the list stays short, whatever the count of the frames is.
    layouts: Vec<AudioLayout>,
    /// Whether the sample format, the channels or the layout change behind its first frame.
    changes: bool,
    /// Whether they change at a frame with a calculated time.
    changes_at_calculated: bool,
}

/// A step of a row.
#[derive(Debug, Clone, Copy)]
struct Step {
    /// In microseconds.
    start: i64,
    pace: Pace,
}

/// The steps of the row that the rule can still need: those of the last full block, and those
/// behind it.
#[derive(Debug, Default)]
struct Row {
    steps: Vec<Step>,
    /// The first step of the next block.
    next: usize,
    /// The time of the steps from [`Self::next`] on, in microseconds.
    next_microseconds: i64,
    /// How many of the steps are in a block.
    held: usize,
}

impl FormatFold {
    pub(super) fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate,
            sample_format: None,
            channels: None,
            layout: None,
            open: None,
            row: Row::default(),
            found: RangeFormats::default(),
        }
    }

    /// Add the next frame. This fails when a time overflows, when the list gets too long
    /// ([`check_length`]), and when the row keeps more than [`MOST_AUDIO_GAPS`] steps. Without that
    /// limit, a file whose times do not go on would keep each of its steps in memory.
    pub(super) fn add(&mut self, frame: &FormatFrame<'_>) -> Result<(), ProbeParseError> {
        self.place(frame).ok_or_else(time_out_of_range)?;
        if self.row.steps.len() > MOST_AUDIO_GAPS {
            return Err(times_do_not_go_on());
        }
        check_length(std::slice::from_ref(&self.found))
    }

    /// [`Self::add`] without the limits. `None` when a time overflows.
    fn place(&mut self, frame: &FormatFrame<'_>) -> Option<()> {
        let changed = self.take_format(frame);
        let own = frame.time == FrameTime::Own;
        // The first frame of a range starts a step in any case.
        if own || self.open.is_none() {
            self.end_step(Some(frame.start), changed)?;
            self.open = Some(OpenStep {
                start: frame.start,
                own,
                samples: 0,
                layouts: Vec::new(),
                changes: false,
                changes_at_calculated: false,
            });
        }
        let step = self.open.as_mut()?;
        if changed {
            step.changes |= !own;
            if frame.time == FrameTime::Calculated {
                step.changes_at_calculated = true;
            } else {
                self.found.changes.push((frame.start, frame.start));
            }
        }
        step.samples += u64::from(frame.samples);
        let known = step.layouts.iter().any(|layout| {
            layout.name.as_deref() == frame.layout && layout.channels == frame.channels
        });
        if !known {
            step.layouts.push(AudioLayout {
                name: frame.layout.map(str::to_owned),
                channels: frame.channels,
            });
        }
        Some(())
    }

    /// Take the known values of `frame`, and tell whether one of them is not the last known one.
    fn take_format(&mut self, frame: &FormatFrame<'_>) -> bool {
        fn take_name(known: &mut Option<String>, name: Option<&str>) -> bool {
            match name {
                Some(name) if known.as_deref() != Some(name) => {
                    known.replace(name.to_owned()).is_some()
                }
                _ => false,
            }
        }
        let sample_format = take_name(&mut self.sample_format, frame.sample_format);
        let layout = take_name(&mut self.layout, frame.layout);
        let channels = match frame.channels {
            Some(count) => self.channels.replace(count).is_some_and(|old| old != count),
            None => false,
        };
        sample_format || layout || channels
    }

    /// Move all frames so far by `by`. The caller does this when the first timestamp of the run
    /// shows where the frames in front of it lie. Until then, no step ended.
    pub(super) fn move_by(&mut self, by: Rational) -> Result<(), ProbeParseError> {
        let moved = |time: &mut Rational| -> Option<()> {
            *time = time.add(by)?;
            Some(())
        };
        let starts = self.open.iter_mut().map(|step| &mut step.start);
        let changes = self.found.changes.iter_mut();
        starts
            .chain(changes.flat_map(|(start, end)| [start, end]))
            .try_for_each(moved)
            .ok_or_else(time_out_of_range)
    }

    /// End the open step at `next`, the start of the next frame with a time of its own, or without
    /// one at the end of the range. `changed` tells whether the format changes at that frame.
    /// `None` when a time overflows.
    fn end_step(&mut self, next: Option<Rational>, changed: bool) -> Option<()> {
        let Some(step) = self.open.take() else {
            return Some(());
        };
        let end = match next {
            Some(next) => {
                let pace = Pace {
                    microseconds: microseconds(next)?.checked_sub(microseconds(step.start)?)?,
                    samples: step.samples,
                };
                let apart = self.is_gap(pace) || pace.microseconds < -JUMP_MICROSECONDS;
                if apart || changed || step.changes {
                    self.end_row()?;
                } else if step.own && pace.samples > 0 {
                    let start = microseconds(step.start)?;
                    self.add_step(Step { start, pace })?;
                }
                (!apart).then_some(next.max(step.start))
            }
            None => None,
        };
        let end = match end {
            Some(end) => end,
            // In a gap, in a jump and at the end of a range, only the samples tell how long the
            // frames last, and their rate can be another one than that of the probe.
            None => {
                let samples = i64::try_from(step.samples).ok()?;
                let length = Rational::new(samples, i64::from(self.sample_rate))?;
                let least = Rational::new(GAP_MICROSECONDS, MICROSECONDS_PER_SECOND)?;
                step.start.add(length.max(least))?
            }
        };
        let place = (step.start, end);
        if step.changes_at_calculated {
            self.found.changes.push(place);
        }
        for layout in step.layouts {
            self.found.add_layout(layout, place);
        }
        Some(())
    }

    /// Whether a step lasts longer than its samples by more than [`GAP_MICROSECONDS`].
    fn is_gap(&self, step: Pace) -> bool {
        let rate = i128::from(self.sample_rate);
        let longer = i128::from(step.microseconds) - i128::from(GAP_MICROSECONDS);
        longer * rate > i128::from(step.samples) * i128::from(MICROSECONDS_PER_SECOND)
    }

    /// Add a step to the row, and make a block when the steps are enough for one. `None` when a
    /// time overflows.
    fn add_step(&mut self, step: Step) -> Option<()> {
        let row = &mut self.row;
        row.next_microseconds = row.next_microseconds.checked_add(step.pace.microseconds)?;
        row.steps.push(step);
        if row.next_microseconds < BLOCK_MICROSECONDS || row.steps.len() - row.next < BLOCK_STEPS {
            return Some(());
        }
        // The rule needs no step in front of this block any more.
        row.steps.drain(..row.next);
        row.held = row.steps.len();
        row.next = row.held / 2;
        row.next_microseconds = Pace::of(&row.steps[row.next..])?.microseconds;
        let steps = std::mem::take(&mut self.row.steps);
        self.add_block(&steps)?;
        self.row.steps = steps;
        Some(())
    }

    /// End the row. Its steps that are in no block make a last block. It also takes steps in front
    /// of them until it is long enough. `None` when a time overflows.
    fn end_row(&mut self) -> Option<()> {
        let row = std::mem::take(&mut self.row);
        if row.held == row.steps.len() {
            return Some(());
        }
        let mut first = row.steps.len();
        let mut time = 0_i64;
        while first > 0 && !is_block(time, row.steps.len() - first) {
            first -= 1;
            time = time.checked_add(row.steps[first].pace.microseconds)?;
        }
        let steps = &row.steps[first..];
        let short_row = time >= SHORT_ROW_MICROSECONDS && steps.len() >= SHORT_ROW_STEPS;
        if is_block(time, steps.len()) || short_row {
            self.add_block(steps)?;
        }
        Some(())
    }

    /// Add the block of `steps` to the last stretch when it has the rate of that stretch, and start
    /// a stretch with it otherwise. `None` when a time overflows.
    fn add_block(&mut self, steps: &[Step]) -> Option<()> {
        let (first, last) = (steps.first()?, steps.last()?);
        let seconds = |microseconds| Rational::new(microseconds, MICROSECONDS_PER_SECOND);
        let end = last.start.checked_add(last.pace.microseconds)?;
        let place = (seconds(first.start)?, seconds(end)?);
        let pace = Pace::of(steps)?;
        let misfit = (!self.fits(pace, steps)?).then_some(pace);
        if let Some(stretch) = self.found.stretches.last_mut() {
            let one_rate = match (stretch.misfit, misfit) {
                (None, None) => true,
                (Some(first), Some(pace)) => pace.has_rate_of(first)?,
                _ => false,
            };
            if one_rate {
                stretch.last = place;
                stretch.whole = hull(stretch.whole, place);
                return Some(());
            }
        }
        self.found.stretches.push(Stretch {
            misfit,
            first: place,
            last: place,
            whole: place,
        });
        Some(())
    }

    /// Whether the block of `steps`, which has the pace `block`, fits the rate of the probe. It
    /// does not when the ratio of its time to the time of its samples and the median ratio of its
    /// steps both differ from 1, to the same side. `None` when a number overflows.
    fn fits(&self, block: Pace, steps: &[Step]) -> Option<bool> {
        let rate = i128::from(self.sample_rate);
        let second = i128::from(MICROSECONDS_PER_SECOND);
        let whole = side_of_one(
            i128::from(block.microseconds) * rate,
            i128::from(block.samples) * second,
            BLOCK_PERCENT,
        )?;
        if whole == Ordering::Equal {
            return Some(true);
        }
        let mut paces: Vec<Pace> = steps.iter().map(|step| step.pace).collect();
        paces.sort_unstable_by(|one, other| {
            let (left, right) = one.crossed(*other);
            left.cmp(&right)
        });
        // The median of an even count is the mean of the two in the middle.
        let (low, high) = (paces[(paces.len() - 1) / 2], paces[paces.len() / 2]);
        let (left, right) = low.crossed(high);
        let samples = i128::from(low.samples).checked_mul(i128::from(high.samples))?;
        let median = side_of_one(
            left.checked_add(right)?.checked_mul(rate)?,
            samples.checked_mul(2 * second)?,
            MEDIAN_PERCENT,
        )?;
        Some(whole != median)
    }

    /// The list, when no more frame follows.
    pub(super) fn finish(mut self) -> Result<RangeFormats, ProbeParseError> {
        self.end_step(None, false)
            .and_then(|()| self.end_row())
            .ok_or_else(time_out_of_range)?;
        check_length(std::slice::from_ref(&self.found))?;
        Ok(self.found)
    }
}

/// Whether steps that last `time` microseconds together are enough for a block.
fn is_block(time: i64, steps: usize) -> bool {
    time >= BLOCK_MICROSECONDS && steps >= BLOCK_STEPS
}

impl Pace {
    /// The time and the samples of `steps` together, or `None` when the time overflows.
    fn of(steps: &[Step]) -> Option<Self> {
        let none = Self {
            microseconds: 0,
            samples: 0,
        };
        steps.iter().try_fold(none, |sum, step| {
            Some(Self {
                microseconds: sum.microseconds.checked_add(step.pace.microseconds)?,
                samples: sum.samples + step.pace.samples,
            })
        })
    }

    /// The time of each of the two, times the samples of the other one. The first one has less time
    /// for each sample when its product is smaller.
    fn crossed(self, other: Self) -> (i128, i128) {
        (
            i128::from(self.microseconds) * i128::from(other.samples),
            i128::from(other.microseconds) * i128::from(self.samples),
        )
    }

    /// Whether the ratio of this block differs from the one of `first`, the first block of a
    /// stretch, by at most [`BLOCK_PERCENT`] of the ratio of `first`. `None` when a number
    /// overflows.
    fn has_rate_of(self, first: Self) -> Option<bool> {
        let (own, of_first) = self.crossed(first);
        Some(side_of_one(own, of_first, BLOCK_PERCENT)? == Ordering::Equal)
    }
}

/// Whether `numerator / denominator` is more than `percent` below 1, more than `percent` above 1,
/// or neither. `denominator` must be above 0. `None` when a number overflows.
fn side_of_one(numerator: i128, denominator: i128, percent: i128) -> Option<Ordering> {
    let difference = numerator.checked_sub(denominator)?.checked_mul(100)?;
    let limit = denominator.checked_mul(percent)?;
    Some(if difference > limit {
        Ordering::Greater
    } else if difference < -limit {
        Ordering::Less
    } else {
        Ordering::Equal
    })
}

/// `seconds` in whole microseconds, or `None` when the number overflows. ffprobe writes a time with
/// six decimals, so the start of a frame with a timestamp loses nothing.
fn microseconds(seconds: Rational) -> Option<i64> {
    let scaled = i128::from(seconds.num()) * i128::from(MICROSECONDS_PER_SECOND);
    i64::try_from(scaled.div_euclid(i128::from(seconds.den()))).ok()
}

/// From the earlier start to the later end.
fn hull(one: Span, other: Span) -> Span {
    (one.0.min(other.0), one.1.max(other.1))
}

/// Whether a part of `place` lies inside `part`. A place without a length must lie behind the start
/// of `part` and in front of its end.
fn reaches_into(place: Span, part: Span) -> bool {
    place.0 < part.1 && place.1 > part.0
}

/// Refuse the lists of a read that together have more than [`MOST_AUDIO_GAPS`] stretches, places of
/// a change at a frame, or places of a layout.
///
/// The limit is there for the memory, so it counts the entries of the lists and not the changes in
/// the audio. Several changes in one step can have one place.
pub(super) fn check_length(formats: &[RangeFormats]) -> Result<(), ProbeParseError> {
    let too_many = |count: fn(&RangeFormats) -> usize| {
        formats.iter().map(count).sum::<usize>() > MOST_AUDIO_GAPS
    };
    if too_many(|range| range.stretches.len())
        || too_many(|range| range.changes.len())
        || too_many(|range| range.layouts.len())
    {
        return Err(invalid_frames("the format of the audio changes too often"));
    }
    Ok(())
}

impl RangeFormats {
    /// Add the place of frames with `layout`. It joins the place in front of it when the two have
    /// one layout and touch.
    fn add_layout(&mut self, layout: AudioLayout, place: Span) {
        match self.layouts.last_mut() {
            Some(last)
                if last.layout == layout && place.0 <= last.place.1 && place.1 >= last.place.0 =>
            {
                last.place = hull(last.place, place);
            }
            _ => self.layouts.push(LayoutPlace { layout, place }),
        }
    }

    /// The place of each change of the sample rate: from the start of the last block of a stretch
    /// to the end of the first block of the next one. The change can be in each of the two blocks.
    /// When the times go back between the two, the place still holds both.
    fn rate_changes(&self) -> impl Iterator<Item = Span> + '_ {
        let pairs = self.stretches.windows(2);
        pairs.map(|pair| hull(pair[0].last, pair[1].first))
    }

    /// Whether a block that does not fit the rate of the probe reaches into `part`, which must lie
    /// in this range.
    ///
    /// Such a block also stands for the audio beside it that is in no block, such as the last
    /// packets in front of a gap. That is the audio up to the next block on each side, or up to the
    /// end of the range.
    fn holds_misfit(&self, part: Span) -> bool {
        self.stretches.iter().enumerate().any(|(index, stretch)| {
            let in_front = index.checked_sub(1).map(|index| self.stretches[index].last);
            let behind = self.stretches.get(index + 1).map(|next| next.first);
            stretch.misfit.is_some()
                && in_front.is_none_or(|(_, end)| end.min(stretch.whole.0) < part.1)
                && behind.is_none_or(|(start, _)| start.max(stretch.whole.1) > part.0)
        })
    }
}

/// The layout of a source in the plan of an export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceLayout {
    pub layout: AudioLayout,
    /// Whether the marked parts of the source hold more than one layout.
    pub varies: bool,
    /// Whether all audio in front of the last Out point of the source has [`Self::layout`], also
    /// the audio in no marked part, or `None` when the list has no audio there.
    ///
    /// FFmpeg also decodes the audio in front of a marked part. An output whose graph names no
    /// layout keeps the one of the first frame that reaches the graph, so another layout there can
    /// become the layout of the output.
    pub alone: Option<bool>,
}

/// The layout of a source in the plan: `probed`, the one that the probe reports, or the widest one
/// in the marked parts `parts` of the source. `formats` holds the list of each range of the source.
///
/// It is the widest one when the marked parts hold another layout than `probed`, or more than one.
/// A value that is not known makes no difference. The widest layout is the one with the most
/// channels, and an unknown count is 0. Of two with the same count, it is the one with a known
/// name, and then the one that comes first in the file, as `formats` lists them. The order of
/// `parts` does not matter.
///
/// A frame is in a marked part when a part of its place is inside. The place of a frame is its
/// step, because a calculated time does not say where in the step the frame lies.
#[must_use]
pub fn source_layout(
    formats: &[RangeFormats],
    probed: &AudioLayout,
    parts: &[Span],
) -> SourceLayout {
    let marked: Vec<&LayoutPlace> = formats
        .iter()
        .flat_map(|range| &range.layouts)
        .filter(|found| parts.iter().any(|&part| reaches_into(found.place, part)))
        .collect();
    let first = first_layout(&marked);
    let varies = marked.iter().any(|found| found.layout.differs(&first));
    let widest = marked
        .iter()
        .filter(|_| varies || first.differs(probed))
        .min_by_key(|found| {
            let AudioLayout { name, channels } = &found.layout;
            // On a tie, `min_by_key` gives the first one.
            (Reverse(channels.unwrap_or(0)), name.is_none())
        });
    let layout = widest.map_or_else(|| probed.clone(), |found| found.layout.clone());
    let end = parts.iter().map(|&(_, out)| out).max();
    let mut in_front = formats
        .iter()
        .flat_map(|range| &range.layouts)
        .filter(|found| end.is_some_and(|end| found.place.0 < end))
        .peekable();
    let has_audio = in_front.peek().is_some();
    let alone = has_audio.then(|| !in_front.any(|found| found.layout.differs(&layout)));
    SourceLayout {
        layout,
        varies,
        alone,
    }
}

/// The first known name and the first known count in `places`.
fn first_layout(places: &[&LayoutPlace]) -> AudioLayout {
    let mut layouts = places.iter().map(|found| &found.layout);
    AudioLayout {
        name: layouts.clone().find_map(|layout| layout.name.clone()),
        channels: layouts.find_map(|layout| layout.channels),
    }
}

/// Whether the place of a change of the format reaches into `part`, the marked part of an export
/// that copies the audio. `formats` holds the list of each range of the source.
#[must_use]
pub fn holds_change(formats: &[RangeFormats], part: Span) -> bool {
    formats.iter().any(|range| {
        let at_frames = range.changes.iter().copied();
        let mut places = at_frames.chain(range.rate_changes());
        places.any(|place| reaches_into(place, part))
    })
}

/// Whether `part`, the marked part of an export that copies the audio, holds audio with another
/// format than the probe reports: a frame with another layout than `probed`, or a block that does
/// not fit the rate of the probe. Such an export has one segment, so its source has one input and
/// one range, and `part` lies in it. `formats` holds the list of that range, or none.
#[must_use]
pub fn holds_other_format(formats: &[RangeFormats], probed: &AudioLayout, part: Span) -> bool {
    formats.iter().any(|range| {
        let other_layout = range
            .layouts
            .iter()
            .any(|found| reaches_into(found.place, part) && found.layout.differs(probed));
        other_layout || range.holds_misfit(part)
    })
}

#[cfg(test)]
mod tests;
