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
//! - The gaps and the jumps divide the audio of a range into **parts**. A part without a block has
//!   an unknown rate ([`has_unknown_rate`]). In a range without a gap and without a jump, no part
//!   has one.
//!
//! No row, no stretch and no change goes from one range into the next one.
//!
//! The list also holds how much audio lies behind the last Out point of each input ([`InputEnd`]),
//! which sample formats the frames have, and whether one of them has a calculated time.
//!
//! The times of the steps are whole microseconds, because ffprobe writes a time with six decimals.
//! So the rule compares whole numbers only.
//!
//! Each question to the list is a function of its own: [`source_layout`], [`holds_change`],
//! [`holds_other_format`], [`has_change`], [`has_unknown_rate`], [`has_open_end`],
//! [`has_misleading_times`], [`sample_formats`] and [`reads_change_after_writing`].

use super::export::plan::sample_at;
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

/// The least audio behind the last Out point of an input that ends the search of FFmpeg for more
/// audio. Less than this is an open end ([`has_open_end`]).
const OPEN_END_MICROSECONDS: i64 = 1_000_000;

/// The least time of a stretch that counts for [`reads_change_after_writing`]. A false sign of
/// another rate is shorter. The rate of a shorter stretch is also not sure ([`FormatFold::heard`]).
const LASTING_MICROSECONDS: i64 = 3_000_000;

/// How many samples earlier than its time a frame comes when FFmpeg converts it to another rate:
/// the least and the most. These are samples of the lower one of the two rates.
///
/// The resampler of FFmpeg holds some samples back. In a measurement with each pair of 15 rates
/// from 7350 Hz to 192000 Hz, it was 15.1 to 16.9 samples (ADR 098 measurement 18).
const RESAMPLER_SAMPLES: (u64, u64) = (15, 17);

/// The usual sample rates. The audio of a stretch can have one of them although its times go a
/// little faster ([`Pace::lowest_rate`]).
const USUAL_RATES: [u32; 15] = [
    7_350, 8_000, 11_025, 12_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000, 64_000, 88_200,
    96_000, 176_400, 192_000,
];

/// The most, in percent, that a usual rate can lie below the pace of a stretch and still count for
/// it. Two neighbours are at least 8.1 % apart, so at most one of them counts.
const USUAL_RATE_PERCENT: i128 = 5;

/// The codecs, as ffprobe names them, whose decoder gives the first frame of another rate the rate
/// of the frame in front of it. So FFmpeg builds the filter graph again one frame later.
///
/// In a measurement with FFmpeg 9.1, MP2 and MP3 did so, and AAC, AC-3, E-AC-3 and DTS did not. MP1
/// has the decoder of the first two. The refusal is for older versions. In the source code of 5.0,
/// 6.1 and 7.0, this decoder also sets its rate behind the decode of the frame, as in 9.1.
const LATE_RATE_CODECS: [&str; 3] = ["mp1", "mp2", "mp3"];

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
    /// How many of [`Self::stretches`] lie in front of the first part with an unknown rate, or
    /// `None` without such a part.
    unknown_behind: Option<usize>,
    /// Each change of the sample format, the channels or the layout, in the order of the frames.
    /// The changes at several frames with calculated times in one step are one entry.
    changes: Vec<Change>,
    /// The places of the frames, in the order of the frames.
    layouts: Vec<LayoutPlace>,
    /// The known sample formats, in the order of their first frames. This has no limit of its own,
    /// because a decoder knows only a few sample formats.
    sample_formats: Vec<String>,
    /// Whether a frame has a calculated time.
    calculated: bool,
    /// The end of each input of the export whose range this is.
    input_ends: Vec<InputEnd>,
}

/// The last Out point of an input of the export, and the audio behind it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct InputEnd {
    /// The last Out point, in microseconds, rounded up. The steps have whole microseconds, so the
    /// same steps start at or behind it.
    out: i64,
    /// The end of the range that holds this point, in seconds.
    range_end: Rational,
    /// The time of the steps that a block holds and that start at or behind the last Out point.
    /// Each step counts once.
    microseconds: i64,
}

/// A change of the format, and what lies in front of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Change {
    /// From the earliest to the latest point where the change can be.
    place: Span,
    /// The latest start is that of the frames in front of the earliest point, and the latest end is
    /// that of the frames in front of the latest point.
    in_front: InFront,
}

/// The frames in front of a point, in the order in which ffprobe reports them. FFmpeg decodes them
/// in this order too, and a later frame of the file can have an earlier time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct InFront {
    /// The start of a frame is the earliest one that FFmpeg can give it, and its end is the latest
    /// one ([`FormatFold::heard`]).
    latest_start: Rational,
    /// Where the rate of a frame is not sure, the end of its place counts too.
    latest_end: Rational,
}

/// The first frame of a row, or of a step that is in no row, with other frames in front of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AudioStart {
    /// The change of the rate at this frame, if there is one.
    change: Change,
    /// The frame itself, when it has the rate of the frame in front of it.
    frame: InFront,
}

/// Blocks of one range that follow each other with one rate.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stretch {
    /// The start of the first audio behind the last block of the stretch in front of it. That is
    /// [`Self::row_start`], or the start of audio without a block between the two.
    audio_start: Option<AudioStart>,
    /// The start of the row that starts with [`Self::first`]. `None` when that block is not the
    /// first one of its row, and when the range has no frame in front of the row.
    row_start: Option<AudioStart>,
    /// The frames in front of the row that holds [`Self::first`], if there are any.
    in_front_of_row: Option<InFront>,
    /// The first block, or `None` when the blocks fit the rate of the probe.
    misfit: Option<Pace>,
    first: Span,
    last: Span,
    /// From the earliest start to the latest end of its blocks. That is not always from the start
    /// of the first one to the end of the last one, because a jump can go back inside a stretch.
    whole: Span,
    /// The time and the samples of its steps. A step that several blocks hold counts once, for the
    /// first of these blocks. So a gap inside the stretch does not count. The times can go faster
    /// or slower than the rate of the audio ([`Pace::lowest_rate`]).
    pace: Pace,
    /// The time and the samples of its last block.
    last_pace: Pace,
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
    /// All frames so far, or `None` in front of the first one.
    in_front: Option<InFront>,
    /// The step of the last frame.
    open: Option<OpenStep>,
    row: Row,
    /// Whether a gap or a jump came.
    divided: bool,
    /// Whether the open part has a block.
    has_block: bool,
    /// The start of the first audio without a block since the last block: a row that is too short
    /// for one, or a single step between two ends of a row. A part with an unknown rate that has no
    /// stretch in front of it does not count, because no change goes to its start.
    without_block: Option<AudioStart>,
    found: RangeFormats,
}

/// A step whose end is not known yet.
#[derive(Debug)]
struct OpenStep {
    start: Rational,
    /// False when the first frame of the step has no time of its own. That is so only for the first
    /// step of a range. Such a step is in no row.
    own: bool,
    /// The frames in front of the step.
    in_front: Option<InFront>,
    /// Its first frame, when that has the rate of the frame in front of it.
    first: InFront,
    samples: u64,
    /// The layouts of its frames, each once. This has no limit of its own: a decoder knows only a
    /// few layouts, so the list stays short, whatever the count of the frames is.
    layouts: Vec<AudioLayout>,
    /// Whether the sample format, the channels or the layout change behind its first frame.
    changes: bool,
    /// The frames in front of its last frame with a calculated time at which they change.
    changes_at_calculated: Option<InFront>,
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
    /// `None` when no frame lies in front of the row.
    start: Option<AudioStart>,
    steps: Vec<Step>,
    /// The first step of the next block.
    next: usize,
    /// The time of the steps from [`Self::next`] on, in microseconds.
    next_microseconds: i64,
    /// How many of the steps are in a block. This is 0 only until the row has a block.
    held: usize,
}

impl FormatFold {
    /// The fold for a range that ends at `range_end`. `outs` holds the last Out point of each input
    /// of the export whose range this is. `None` when such a point does not fit in microseconds.
    pub(super) fn new(sample_rate: u32, range_end: Rational, outs: &[Rational]) -> Option<Self> {
        let input_ends = outs.iter().map(|&out| {
            Some(InputEnd {
                out: microseconds_up(out)?,
                range_end,
                microseconds: 0,
            })
        });
        Some(Self {
            sample_rate,
            sample_format: None,
            channels: None,
            layout: None,
            in_front: None,
            open: None,
            row: Row::default(),
            divided: false,
            has_block: false,
            without_block: None,
            found: RangeFormats {
                input_ends: input_ends.collect::<Option<_>>()?,
                ..RangeFormats::default()
            },
        })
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
        let samples = u64::from(frame.samples);
        // The first frame of a range starts a step in any case.
        if own || self.open.is_none() {
            let has_block = self.row.held > 0;
            self.end_step(Some(frame.start), changed)?;
            self.open = Some(OpenStep {
                start: frame.start,
                own,
                in_front: self.in_front,
                first: self.heard(frame.start, samples, has_block)?,
                samples: 0,
                layouts: Vec::new(),
                changes: false,
                changes_at_calculated: None,
            });
        }
        // A block at the end of the row in front can have shown another rate.
        let this = self.heard(frame.start, samples, self.row.held > 0)?;
        let calculated = frame.time == FrameTime::Calculated;
        self.found.calculated |= calculated;
        let step = self.open.as_mut()?;
        // A change always has a frame in front of it.
        if let Some(in_front) = self.in_front.filter(|_| changed) {
            step.changes |= !own;
            if calculated {
                step.changes_at_calculated = Some(in_front);
            } else {
                self.found.changes.push(Change {
                    place: (frame.start, frame.start),
                    in_front,
                });
            }
        }
        self.in_front = Some(self.in_front.map_or(this, |others| others.and(this)));
        step.samples += samples;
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

    /// Whether a frame in the open row surely belongs to the last stretch, when that stretch does
    /// not fit the rate of the probe: the stretch lasts, and the row has a block, as `has_block`
    /// tells. `None` when the stretch fits, or when there is none.
    fn misfit(&self, has_block: bool) -> Option<bool> {
        let stretch = self.found.stretches.last()?;
        stretch.misfit?;
        Some(has_block && stretch.lasts())
    }

    /// The earliest start and the latest end that FFmpeg can give to `samples` of audio that start
    /// at `start`, as far as [`Pace::lowest_rate`] is a limit. `has_block` tells whether their row
    /// has a block. `None` when a time overflows.
    ///
    /// The last stretch can hold two near rates, and its last block can have times that are too
    /// fast. So the slower one of the two paces counts.
    ///
    /// Also audio that fits the rate of the probe can have another rate. FFmpeg then converts it,
    /// so it comes earlier ([`RESAMPLER_SAMPLES`]). So the start comes earlier in each case. When
    /// FFmpeg converts nothing, that refuses a right job whose last Out point lies less than these
    /// samples in front of the start.
    ///
    /// The audio can also have the rate of the probe, and then FFmpeg converts nothing. So the end
    /// at that rate counts too, unless the audio surely has a higher rate ([`Self::misfit`]).
    fn heard(&self, start: Rational, samples: u64, has_block: bool) -> Option<InFront> {
        let probed = Pace::of_rate(self.sample_rate);
        let lowest = match self.found.stretches.last() {
            Some(stretch) => stretch.pace.slower(stretch.last_pace).lowest_rate(),
            None => probed,
        };
        let lower = lowest.slower(probed);
        let (least, most) = RESAMPLER_SAMPLES;
        let seconds = |time: i64| Rational::new(time, MICROSECONDS_PER_SECOND);
        let length = lowest
            .time_of(samples)?
            .checked_sub(lower.time_of(least)?)?;
        let mut latest_end = start.add(seconds(length)?)?;
        if lower == lowest || self.misfit(has_block) != Some(true) {
            let samples = i64::try_from(samples).ok()?;
            let length = Rational::new(samples, i64::from(self.sample_rate))?;
            latest_end = latest_end.max(start.add(length)?);
        }
        Some(InFront {
            latest_start: start.sub(seconds(lower.time_of(most)?)?)?,
            latest_end,
        })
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
        if let Some(name) = frame.sample_format {
            if !self.found.sample_formats.iter().any(|known| known == name) {
                self.found.sample_formats.push(name.to_owned());
            }
        }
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
        // The step has no frame in front of it, so nothing reads [`OpenStep::first`]. It has no
        // change at a calculated time either.
        let in_front = self.in_front.iter_mut().flat_map(InFront::times);
        let changes = self.found.changes.iter_mut().flat_map(|change| {
            let [latest_start, latest_end] = change.in_front.times();
            let (start, end) = (&mut change.place.0, &mut change.place.1);
            [start, end, latest_start, latest_end]
        });
        starts
            .chain(in_front)
            .chain(changes)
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
        let has_block = self.row.held > 0;
        let end = match next {
            Some(next) => {
                let pace = Pace {
                    microseconds: microseconds(next)?.checked_sub(microseconds(step.start)?)?,
                    samples: step.samples,
                };
                let audio_start = step.in_front.map(|in_front| AudioStart {
                    change: Change {
                        place: (step.start, step.start),
                        in_front,
                    },
                    frame: step.first,
                });
                let first = self.row.steps.is_empty();
                let apart = self.is_gap(pace) || pace.microseconds < -JUMP_MICROSECONDS;
                if apart || changed || step.changes {
                    self.end_row()?;
                    // The step ends the row in front of it and is in no row. When it is a gap or a
                    // jump, its frames belong to the part in front of it.
                    if first {
                        self.without_block = self.without_block.or(audio_start);
                    }
                } else if step.own && pace.samples > 0 {
                    if first {
                        self.row.start = audio_start;
                    }
                    let start = microseconds(step.start)?;
                    self.add_step(Step { start, pace })?;
                }
                if apart {
                    self.divided = true;
                    self.end_part();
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
        if self.misfit(has_block) == Some(false) {
            // The block at the end of the row can be the first one that shows the rate, and the
            // frames of the step came before it. So the end at this rate counts here too.
            let heard = self.heard(step.start, step.samples, has_block)?;
            let of_the_step = InFront {
                latest_end: heard.latest_end.max(end),
                ..heard
            };
            self.in_front = self.in_front.map(|others| others.and(of_the_step));
        }
        if let Some(in_front) = step.changes_at_calculated {
            // The change can be at each point of the step, also directly behind its first frame.
            let heard = self.heard(step.start, step.samples, has_block)?;
            let of_the_step = InFront {
                latest_end: in_front.latest_end.max(end),
                ..heard
            };
            let others = step.in_front;
            self.found.changes.push(Change {
                place,
                in_front: others.map_or(of_the_step, |others| others.and(of_the_step)),
            });
        }
        for layout in step.layouts {
            self.found.add_layout(layout, place);
        }
        Some(())
    }

    /// End the part in front of a gap or a jump, or the last part of a range that has one. Its rate
    /// is unknown when it has no block.
    fn end_part(&mut self) {
        let has_block = std::mem::take(&mut self.has_block);
        if has_block || self.found.unknown_behind.is_some() {
            return;
        }
        let stretches = self.found.stretches.len();
        self.found.unknown_behind = Some(stretches);
        if stretches == 0 {
            self.without_block = None;
        }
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
        let (start, is_first) = (row.start, row.held == 0);
        // The rule needs no step in front of this block any more.
        row.steps.drain(..row.next);
        let held = row.held - row.next;
        row.held = row.steps.len();
        row.next = row.held / 2;
        row.next_microseconds = Pace::of(&row.steps[row.next..])?.microseconds;
        let steps = std::mem::take(&mut self.row.steps);
        self.add_block(&steps, held, start, is_first)?;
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
        let is_first = row.held == 0;
        if is_block(time, steps.len()) || short_row {
            self.add_block(steps, row.held.saturating_sub(first), row.start, is_first)?;
        } else {
            self.without_block = self.without_block.or(row.start.filter(|_| is_first));
        }
        Some(())
    }

    /// Add the block of `steps` to the last stretch when it has the rate of that stretch, and start
    /// a stretch with it otherwise. The block in front of it holds its first `held` steps too.
    /// `row` is [`Row::start`], and `is_first` tells whether the block is the first one of its row.
    /// `None` when a time overflows.
    fn add_block(
        &mut self,
        steps: &[Step],
        held: usize,
        row: Option<AudioStart>,
        is_first: bool,
    ) -> Option<()> {
        self.has_block = true;
        let row_start = row.filter(|_| is_first);
        let audio_start = self.without_block.take().or(row_start);
        let (first, last) = (steps.first()?, steps.last()?);
        for step in &steps[held..] {
            for end in &mut self.found.input_ends {
                if step.start >= end.out {
                    end.microseconds = end.microseconds.checked_add(step.pace.microseconds)?;
                }
            }
        }
        let seconds = |microseconds| Rational::new(microseconds, MICROSECONDS_PER_SECOND);
        let end = last.start.checked_add(last.pace.microseconds)?;
        let place = (seconds(first.start)?, seconds(end)?);
        let (pace, new) = (Pace::of(steps)?, Pace::of(&steps[held..])?);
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
                stretch.pace = stretch.pace.plus(new)?;
                stretch.last_pace = pace;
                return Some(());
            }
        }
        self.found.stretches.push(Stretch {
            audio_start,
            row_start,
            in_front_of_row: row.map(|row| row.change.in_front),
            misfit,
            first: place,
            last: place,
            whole: place,
            pace: new,
            last_pace: pace,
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
        if self.divided {
            self.end_part();
        }
        check_length(std::slice::from_ref(&self.found))?;
        Ok(self.found)
    }

    /// The list when no frame has a place. Then it holds only the ends of the inputs.
    pub(super) fn finish_without_a_place(self) -> RangeFormats {
        RangeFormats {
            input_ends: self.found.input_ends,
            ..RangeFormats::default()
        }
    }
}

/// Whether steps that last `time` microseconds together are enough for a block.
fn is_block(time: i64, steps: usize) -> bool {
    time >= BLOCK_MICROSECONDS && steps >= BLOCK_STEPS
}

impl Pace {
    /// The pace of a rate in hertz.
    fn of_rate(rate: u32) -> Self {
        Self {
            microseconds: MICROSECONDS_PER_SECOND,
            samples: u64::from(rate),
        }
    }

    /// The pace of the lowest rate that audio with these times can have. This is a usual rate that
    /// is lower by at most [`USUAL_RATE_PERCENT`], or this pace when there is none.
    ///
    /// FFmpeg decodes a frame at the rate of its codec. The times can go faster than that, for
    /// example when another tool changed them. Then the frame lasts longer than its time here. The
    /// lowest rate gives the longest frame. So a rate that is too low can refuse a right job, but
    /// it lets no wrong one run.
    ///
    /// The rate can be still lower when the times go too fast by more than that, or when they go
    /// too fast and the rate is not a usual one. Times in whole milliseconds can reach that limit a
    /// little earlier.
    ///
    /// The time and the samples have at most 64 bits, so each product here stays below 2^92.
    fn lowest_rate(self) -> Self {
        let samples = i128::from(self.samples) * i128::from(MICROSECONDS_PER_SECOND);
        let usual = USUAL_RATES.into_iter().find(|&rate| {
            let below = samples - i128::from(self.microseconds) * i128::from(rate);
            below >= 0 && below * 100 <= samples * USUAL_RATE_PERCENT
        });
        usual.map_or(self, Self::of_rate)
    }

    /// The time and the samples of `steps` together, or `None` when the time overflows.
    fn of(steps: &[Step]) -> Option<Self> {
        let none = Self {
            microseconds: 0,
            samples: 0,
        };
        steps.iter().try_fold(none, |sum, step| sum.plus(step.pace))
    }

    /// The two together, or `None` when the time overflows.
    fn plus(self, other: Self) -> Option<Self> {
        Some(Self {
            microseconds: self.microseconds.checked_add(other.microseconds)?,
            samples: self.samples + other.samples,
        })
    }

    /// The time of `samples` in this pace, in microseconds, or `None` when a number overflows.
    fn time_of(self, samples: u64) -> Option<i64> {
        let time = i128::from(self.microseconds).checked_mul(i128::from(samples))?;
        i64::try_from(time.checked_div(i128::from(self.samples))?).ok()
    }

    /// The time of each of the two, times the samples of the other one. The first one has less time
    /// for each sample when its product is smaller.
    fn crossed(self, other: Self) -> (i128, i128) {
        (
            i128::from(self.microseconds) * i128::from(other.samples),
            i128::from(other.microseconds) * i128::from(self.samples),
        )
    }

    /// The one with more time for each sample, or this one when the two are equal.
    fn slower(self, other: Self) -> Self {
        let (own, others) = self.crossed(other);
        if others > own {
            other
        } else {
            self
        }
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

/// `seconds` in whole microseconds, rounded up, or `None` when the number overflows.
fn microseconds_up(seconds: Rational) -> Option<i64> {
    let (num, den) = (i128::from(seconds.num()), i128::from(seconds.den()));
    let scaled = num * i128::from(MICROSECONDS_PER_SECOND);
    i64::try_from(-(-scaled).div_euclid(den)).ok()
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

impl InFront {
    /// The frames of the two together.
    fn and(self, other: Self) -> Self {
        Self {
            latest_start: self.latest_start.max(other.latest_start),
            latest_end: self.latest_end.max(other.latest_end),
        }
    }

    fn times(&mut self) -> [&mut Rational; 2] {
        [&mut self.latest_start, &mut self.latest_end]
    }
}

impl Change {
    /// The change between two blocks of one row. It can be at each point of `place`. `in_front`
    /// holds the frames in front of the row. When the time goes back in front of the row, one of
    /// them can start or end behind this place.
    fn inside_a_row(place: Span, in_front: Option<InFront>) -> Self {
        let (latest_start, latest_end) = place;
        let of_the_row = InFront {
            latest_start,
            latest_end,
        };
        Self {
            place,
            in_front: in_front.map_or(of_the_row, |others| others.and(of_the_row)),
        }
    }

    /// The change of the rate between two stretches of a range. `last` is the last block of the
    /// first one, `next` is the stretch directly behind it, and `to` is the second one. Without
    /// `last`, audio with an unknown rate lies in front of `next`.
    ///
    /// Other audio can lie between the two: shorter stretches, and audio without a block. Its rate
    /// can be the one of either side, or a third one. So the change can be at the start of each
    /// part of that audio, and at the start of `to`.
    ///
    /// - The earliest point is the start of the first audio behind `last`. When `next` goes on in
    ///   the row of `last`, it is the start of `last`, because that block can hold both rates.
    /// - The latest point is the start of `to` when `to` starts a row, and the end of its first
    ///   block otherwise.
    fn of_the_rate(last: Option<Span>, next: &Stretch, to: &Stretch, late_rate: bool) -> Self {
        let change_at = |start: Option<AudioStart>, stretch: &Stretch| match start {
            Some(start) => start.change(late_rate),
            None => {
                let first = stretch.first;
                let place = last.map_or(first, |last| hull(last, first));
                Self::inside_a_row(place, stretch.in_front_of_row)
            }
        };
        let earliest = change_at(next.audio_start, next);
        let latest = change_at(to.row_start, to);
        Self {
            place: (earliest.place.0, latest.place.1),
            in_front: InFront {
                latest_start: earliest.in_front.latest_start,
                latest_end: latest.in_front.latest_end,
            },
        }
    }

    /// Whether FFmpeg reads the change in the input `read`, after it wrote audio of the job. `None`
    /// when a number overflows.
    ///
    /// The tolerance of `read` counts at the In point of the first piece and at the last Out point,
    /// but not at the start of a later input ([`InputStart::At`]).
    fn counts(&self, read: InputRead) -> Option<bool> {
        let InFront {
            latest_start,
            latest_end,
        } = self.in_front;
        let sample = |time: Rational| sample_at(time, read.sample_rate);
        let wrote = match read.start {
            InputStart::FirstPiece(in_point) => sample(latest_end.add(read.tolerance)?)? > in_point,
            InputStart::At(Some(start)) => sample(self.place.1.max(latest_end))? > start,
            InputStart::At(None) => true,
        };
        Some(wrote && sample(latest_start.sub(read.tolerance)?)? < read.last_out)
    }
}

impl AudioStart {
    /// The change of the rate at this frame. With `late_rate`, for one of [`LATE_RATE_CODECS`], the
    /// frame also counts as one in front of the change. So it can end the read of an input before
    /// FFmpeg reads the change.
    fn change(self, late_rate: bool) -> Change {
        let Self { mut change, frame } = self;
        if late_rate {
            change.in_front = change.in_front.and(frame);
        }
        change
    }
}

impl Stretch {
    /// Whether it lasts too long for a false sign of another rate.
    fn lasts(&self) -> bool {
        self.pace.microseconds >= LASTING_MICROSECONDS
    }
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

    /// Each change of the sample rate between two stretches that last. A shorter stretch between
    /// two such stretches makes no change of its own, but the change can be at its start
    /// ([`Change::of_the_rate`]).
    ///
    /// The stretch in front of a short one can have the rate of the one behind it. That is no
    /// change. Two stretches that do not fit have one rate when their first blocks have it.
    fn lasting_rate_changes(&self, late_rate: bool) -> impl Iterator<Item = Change> + '_ {
        let stretches = self.stretches.iter().enumerate();
        let mut lasting = stretches.filter(|(_, stretch)| stretch.lasts());
        let mut in_front = lasting.next();
        std::iter::from_fn(move || {
            let behind = lasting.next()?;
            Some((in_front.replace(behind)?, behind))
        })
        .filter(|((_, in_front), (_, behind))| {
            // When the numbers are too large to compare, the two count as two rates.
            !match (in_front.misfit, behind.misfit) {
                (None, None) => true,
                (Some(first), Some(pace)) => pace.has_rate_of(first).unwrap_or(false),
                _ => false,
            }
        })
        .map(move |((index, in_front), (_, behind))| {
            let next = &self.stretches[index + 1];
            Change::of_the_rate(Some(in_front.last), next, behind, late_rate)
        })
    }

    /// The change to the first stretch that lasts, when that stretch does not fit the rate of the
    /// probe, and the range has other audio in front of it. That is a shorter stretch that fits, or
    /// a part with an unknown rate. The range can start shortly in front of a change, and the file
    /// starts with the rate of the probe. So this audio probably has that rate too.
    fn change_to_the_first_lasting_rate(&self, late_rate: bool) -> Option<Change> {
        let index = self.stretches.iter().position(Stretch::lasts)?;
        let first = &self.stretches[index];
        first.misfit?;
        let mut in_front = self.stretches[..index].iter();
        let fits = in_front.rposition(|stretch| stretch.misfit.is_none());
        let next = match fits {
            Some(fits) => fits + 1,
            None => self.unknown_behind.filter(|&count| count <= index)?,
        };
        let last = fits.map(|fits| self.stretches[fits].last);
        let next = &self.stretches[next];
        Some(Change::of_the_rate(last, next, first, late_rate))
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
    /// Whether the marked parts of the source hold another layout than the probe reports.
    pub other: bool,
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
    let other = marked.iter().any(|found| found.layout.differs(probed));
    let widest = marked
        .iter()
        .filter(|_| varies || other)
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
        other,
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
        let at_frames = range.changes.iter().map(|change| change.place);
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

/// Whether the list of a source holds a change of the format, also one that lies in no marked part.
/// `formats` holds the list of each range of the source.
#[must_use]
pub fn has_change(formats: &[RangeFormats]) -> bool {
    formats
        .iter()
        .any(|range| !range.changes.is_empty() || range.stretches.len() > 1)
}

/// Whether the list of a source holds audio with an unknown rate: a part of a range between two
/// gaps or jumps, or between one of them and an end of the range, that is too short for a block.
/// `formats` holds the list of each range of the source.
///
/// Such audio can have another rate than the audio on the other side of the gap. An example is a
/// range that starts in a gap. A seek can then give the last frame in front of the gap first.
///
/// This is no sign of a change. So it refuses no copy, and alone it refuses no job.
#[must_use]
pub fn has_unknown_rate(formats: &[RangeFormats]) -> bool {
    formats.iter().any(|range| range.unknown_behind.is_some())
}

/// Whether an input of a source has an open end: there is less than 1 s of audio behind its last
/// Out point in its range, and the audio can go on behind the range. FFmpeg then reads on until it
/// finds the next audio, and that audio can have another format.
///
/// Only a step that a block holds counts, because the list does not know the rate of another step.
/// `formats` holds the list of each range of the source. `audio_end` is the end of the audio in
/// seconds, or `None` when the audio can always go on.
#[must_use]
pub fn has_open_end(formats: &[RangeFormats], audio_end: Option<Rational>) -> bool {
    let mut ends = formats.iter().flat_map(|range| &range.input_ends);
    ends.any(|end| {
        end.microseconds < OPEN_END_MICROSECONDS
            && audio_end.is_none_or(|audio_end| audio_end > end.range_end)
    })
}

/// Whether the calculated times of a source are wrong: a block does not fit the rate of the probe,
/// and a frame has a calculated time. FFmpeg calculates such a time with the rate of the probe. The
/// two signs can be in two of the ranges. `formats` holds the list of each range of the source.
#[must_use]
pub fn has_misleading_times(formats: &[RangeFormats]) -> bool {
    let misfits = |range: &RangeFormats| {
        let mut stretches = range.stretches.iter();
        stretches.any(|stretch| stretch.misfit.is_some())
    };
    formats.iter().any(misfits) && formats.iter().any(|range| range.calculated)
}

/// The known sample formats of the audio of a source, each once, in the order of their first
/// frames. `formats` holds the list of each range of the source, in the order of time.
#[must_use]
pub fn sample_formats(formats: &[RangeFormats]) -> Vec<&str> {
    let mut names: Vec<&str> = Vec::new();
    for name in formats.iter().flat_map(|range| &range.sample_formats) {
        if !names.contains(&name.as_str()) {
            names.push(name);
        }
    }
    names
}

/// Where FFmpeg starts to write the audio of an input, in samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputStart {
    /// The input of the first piece of the job, with the In point of that piece. FFmpeg writes
    /// nothing before a frame ends behind this point.
    FirstPiece(i64),
    /// Each other input, with the point where it starts, or `None` for the start of the file.
    /// FFmpeg wrote audio of another input before. [`InputRead::tolerance`] does not count here. A
    /// caller whose times are less exact than the samples moves this point instead. The two
    /// together would refuse right jobs.
    At(Option<i64>),
}

/// What one input of a command reads of the audio of its source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputRead {
    pub start: InputStart,
    /// The last Out point of the pieces of the input, in samples. A frame that starts at or behind
    /// it ends the read.
    pub last_out: i64,
    /// The rate of the samples here, which is the one that the probe reports.
    pub sample_rate: u32,
    /// How far from its time in the list FFmpeg can place a frame, in seconds. This goes to each
    /// side: the frame can start earlier, and it can end later.
    pub tolerance: Rational,
}

/// Whether FFmpeg reads a change of the format in the input `read` after it wrote audio of the job.
/// The output is then wrong without a graph in front of the input. `formats` holds the list of each
/// range of the source.
///
/// The frames in front of the change, in the order of the file, decide this. A time alone does not:
/// in a recording that started again, the new audio can start before the old audio ends.
///
/// FFmpeg and the plan round each time to a sample, and ffprobe rounds it to a microsecond. So a
/// frame that ends exactly at the In point can end 0.3 us behind it in the list. The rule must not
/// count such a frame, so it compares samples and rounds as the plan ([`sample_at`]). For about 1 %
/// of the times of 44100 Hz audio in an MPEG-TS, the two roundings still give two samples that
/// follow each other. A time that is too large to compare counts.
///
/// For a change of the sample rate, only the stretches of 3 s or more count. So a short false sign
/// is no change. A range can start shortly in front of a change, so the first such stretch can be a
/// change alone. `codec` is the codec of the audio, as ffprobe names it.
#[must_use]
pub fn reads_change_after_writing(
    formats: &[RangeFormats],
    codec: Option<&str>,
    read: InputRead,
) -> bool {
    let late_rate = codec.is_some_and(|codec| LATE_RATE_CODECS.contains(&codec));
    formats.iter().any(|range| {
        let at_frames = range.changes.iter().copied();
        let mut changes = at_frames
            .chain(range.lasting_rate_changes(late_rate))
            .chain(range.change_to_the_first_lasting_rate(late_rate));
        changes.any(|change| change.counts(read) != Some(false))
    })
}

#[cfg(test)]
mod tests;
