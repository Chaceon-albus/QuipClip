//! The frames of an audio stream in the answer of [`super::probe_audio_gaps`]: the parse of a line,
//! the fold of the frames of one run, and the gaps that all runs give ([`AudioFrames`]).
//!
//! [`read_frame_lines`] takes the answer line by line, so its length has no limit (ADR 096).

use super::ranges::CountedRanges;
use super::{invalid_frames, time_out_of_range, times_do_not_go_on, zero_seconds, ProbeParseError};
use crate::ffmpeg::audio_formats::{FormatFold, FormatFrame, FrameTime, RangeFormats};
use crate::time::Rational;
use std::borrow::Cow;
use std::io::{BufRead, BufReader, Read};

/// The longest line, in bytes, that [`super::probe_audio_gaps`] takes for a frame.
///
/// The line end counts too. A line holds the six short values of a [`FrameLine`], and some empty
/// fields for the side data of the frame. A longer line is not an answer of ffprobe, and the read
/// fails, so it does not collect a line that has no end.
pub(in crate::ffmpeg) const FRAME_LINE_LIMIT: usize = 4096;

/// The most stretches of frames that one run of [`super::probe_audio_gaps`] can give, and the most
/// [`AudioFrames::fine_gaps`] that all runs of a read can give together. More of them fail the
/// read. The lists of the formats have the same limit (`audio_formats::check_length`).
///
/// The answer of the read has no limit, and a stream with a hole of 3 ms behind each frame has a
/// gap for each frame. So this bounds the memory of what a run keeps (ADR 096): up to 32 MB for
/// each of its two lists. A run fails at the first stretch above the limit, also when a later frame
/// would join two of the stretches.
///
/// The frames that wait for a timestamp ([`FrameFold`]), and the steps that wait for a block
/// (`audio_formats::FormatFold`), have this limit too.
pub(in crate::ffmpeg) const MOST_AUDIO_GAPS: usize = 1_000_000;

/// One stretch of the timeline in which [`super::probe_audio_gaps`] read no frame of an audio
/// stream.
///
/// Inside a range of [`super::AudioGapRead::counted`], a gap is time in which the stream holds no
/// frame. Between two ranges, a gap can also hold time whose frames do not count. A segment lies
/// inside one range, so the part of a gap after its In point holds no frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioGap {
    /// The end of the last frame in front of the gap, in seconds on the timeline of the container,
    /// or `None` when the read found no frame in front of it.
    ///
    /// Only frames that reach into a range of [`super::AudioGapRead::counted`] count, so a frame
    /// that ends in front of the first range is not here. When the read of a range starts at the
    /// start of that range or behind it, a decoder can drop the first frame after the seek. So when
    /// this is `None`, the stream holds no frame between the start of the range of [`Self::to`] and
    /// [`Self::to`], give or take one frame.
    pub from: Option<Rational>,
    /// The start of the first frame behind the gap, in seconds on the timeline of the container.
    pub to: Rational,
}

/// The answer of [`super::probe_audio_gaps`]: the gaps, and what the decision on a copy of the
/// audio reads about the frames (ADR 048).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioFrames {
    /// The gaps longer than the `min_gap` of the read, in order of time, with the stretch in front
    /// of the first frame. Empty when the read found no frame.
    pub gaps: Vec<AudioGap>,
    /// The gaps longer than [`FINE_GAP_MILLISECONDS`], in the form of [`Self::gaps`].
    ///
    /// The `min_gap` of the export joins the frames on the two sides of a gap of up to 0.1 s,
    /// because the fill of a chain writes no silence for such a gap. A copy writes no silence at
    /// all, so it needs the shorter gaps too.
    pub fine_gaps: Vec<AudioGap>,
    /// The end of the last frame that counts, in seconds on the timeline of the container, or
    /// `None` when none does.
    ///
    /// The read goes on behind the last range of [`super::AudioGapRead::counted`], and a frame that
    /// starts at its end still counts. So where the stream covers that end, this lies at it or
    /// after it. The stretch after the last frame is not a gap, so only this shows audio that ends
    /// inside a segment.
    pub end: Option<Rational>,
    /// The length of the longest frame that counts, in seconds, or `None` when none does: one
    /// packet of the stream, as the copy keeps it.
    pub longest_frame: Option<Rational>,
    /// The formats of the audio, one list for each joined range of the read, in the order of time
    /// (ADR 098). Empty when nothing was read.
    ///
    /// These lists hold each frame that ffprobe reported. The other values count only the frames of
    /// [`super::AudioGapRead::counted`].
    pub formats: Vec<RangeFormats>,
}

/// The longest gap, in milliseconds, between two frames that [`AudioFrames::fine_gaps`] joins.
///
/// Matroska and FLV store their timestamps in milliseconds. A frame of 1024 samples at 48000 Hz
/// lasts 21.333 ms, so the next frame can start up to a millisecond after the end of the one in
/// front of it, with no audio missing between them.
pub const FINE_GAP_MILLISECONDS: i64 = 2;

/// Read the answer of one run of [`super::probe_audio_gaps`] from `reader`, line by line to its
/// end, with the rules of `fold`. Only the line that arrives is in memory.
///
/// Behind each line, `read_to` gets the end of the last frame that has a place, in seconds on the
/// timeline of the container. So it gets nothing before the first timestamp. It gets the end of
/// each frame of the run, also of one that [`CountedRanges`] does not count.
///
/// These fail: an answer that `reader` cannot read to its end, a line longer than
/// [`FRAME_LINE_LIMIT`], and what [`FrameFold`] refuses. The last line can have no line end.
pub(super) fn read_frame_lines(
    reader: impl Read,
    mut fold: FrameFold,
    mut read_to: impl FnMut(Rational),
) -> Result<RangeFrames, ProbeParseError> {
    let mut reader = BufReader::new(reader);
    let mut line = Vec::new();
    loop {
        line.clear();
        let count = reader
            .by_ref()
            .take(FRAME_LINE_LIMIT as u64 + 1)
            .read_until(b'\n', &mut line)
            .map_err(|_| invalid_frames("the answer cannot be read to its end"))?;
        if count == 0 {
            return fold.finish();
        }
        if line.len() > FRAME_LINE_LIMIT {
            return Err(invalid_frames("a line is too long"));
        }
        fold.add_line(&line)?;
        if let Some(end) = fold.end_in_front {
            read_to(end);
        }
    }
}

/// One line of the answer of [`super::probe_audio_gaps`]: one decoded frame.
///
/// ffprobe writes the values that [`super::audio_gaps::audio_gap_arguments`] asks for in this
/// order, whatever the order of the request is: `pts_time`, `pkt_pos`, `sample_fmt`, `nb_samples`,
/// `channels`, and `channel_layout`. An example is `0.027000,2338,fltp,1536,6,5.1(side)`.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct FrameLine<'a> {
    /// `None` for `N/A`.
    pub(super) start: Option<Rational>,
    /// False for `N/A`: ffprobe knows no byte position of the packet.
    pub(super) has_position: bool,
    /// `None` for `N/A` and `unknown`.
    pub(super) sample_format: Option<&'a str>,
    /// 0 for `N/A`.
    pub(super) samples: u32,
    /// `None` for `N/A` and 0.
    pub(super) channels: Option<u32>,
    /// `None` for `N/A` and `unknown`.
    pub(super) layout: Option<Cow<'a, str>>,
}

impl<'a> FrameLine<'a> {
    /// Read `line`, which has no line end.
    ///
    /// The frame of a codec with side data, such as the downmix information of AC-3, can have empty
    /// fields behind the six. These fail: a line with fewer fields, such as one of ffprobe 4.4,
    /// which knows no `pts_time`, a line with another field that is not empty, and a field that is
    /// not of its kind.
    pub(super) fn parse(line: &'a str) -> Result<Self, ProbeParseError> {
        let no_line = || invalid_frames("a line is not six fields");
        let mut fields = line.splitn(6, ',').map(str::trim);
        let mut field = || fields.next().ok_or_else(no_line);
        let start = match field()? {
            "N/A" => None,
            text => Some(
                Rational::from_decimal_str(text)
                    .ok_or_else(|| invalid_frames("a pts_time is not a decimal"))?,
            ),
        };
        let has_position = match field()? {
            "N/A" => false,
            text => text
                .parse::<u64>()
                .map(|_| true)
                .map_err(|_| invalid_frames("a pkt_pos is not a position"))?,
        };
        let sample_format = field()?;
        let samples = match field()? {
            "N/A" => 0,
            text => text
                .parse::<u32>()
                .map_err(|_| invalid_frames("an nb_samples is not a count"))?,
        };
        let channels = match field()? {
            "N/A" => None,
            text => text
                .parse::<u32>()
                .map(|count| (count > 0).then_some(count))
                .map_err(|_| invalid_frames("a count of channels is not a count"))?,
        };
        let (layout, rest) = first_csv_field(field()?).ok_or_else(no_line)?;
        if layout.is_empty() || rest.split(',').any(|field| !field.trim().is_empty()) {
            return Err(no_line());
        }
        let known = |name: &str| !matches!(name, "N/A" | "unknown");
        Ok(Self {
            start,
            has_position,
            sample_format: Some(sample_format).filter(|name| known(name)),
            samples,
            channels,
            layout: Some(layout).filter(|name| known(name)),
        })
    }
}

/// The first field of `text`, and what follows its comma. `None` when a quote has no end, or
/// something other than a comma follows the end.
///
/// `-of csv` writes a value with a comma or a quote between two quotes, and it writes each quote
/// inside twice. The name of a layout can be such a value, because a file can give a channel a name
/// of its own.
fn first_csv_field(text: &str) -> Option<(Cow<'_, str>, &str)> {
    let Some(quoted) = text.strip_prefix('"') else {
        let (field, rest) = text.split_once(',').unwrap_or((text, ""));
        return Some((Cow::Borrowed(field.trim()), rest));
    };
    let mut value = String::new();
    let mut left = quoted;
    loop {
        let (part, behind) = left.split_once('"')?;
        value.push_str(part);
        match behind.strip_prefix('"') {
            Some(more) => {
                value.push('"');
                left = more;
            }
            None if behind.is_empty() => return Some((Cow::Owned(value), "")),
            None => return Some((Cow::Owned(value), behind.strip_prefix(',')?)),
        }
    }
}

/// The fold over the answer of one run of [`super::probe_audio_gaps`]: one [`FrameLine`] for each
/// decoded frame, in the order of the read.
///
/// A frame lasts its samples at `sample_rate`. The length that the container gives the packet is
/// not read, because an MP4 file stores a gap as the length of the packet in front of it. A frame
/// without a timestamp starts where the frame in front of it ends, as FFmpeg times it. A frame in
/// front of the first timestamp of the answer ends where the next frame with a timestamp starts.
/// [`FrameStretches`] joins the frames that [`CountedRanges`] counts, and [`FormatFold`] takes all
/// frames.
///
/// These fail: a line that is not UTF-8, a line that [`FrameLine`] refuses, a `sample_rate` of 0, a
/// time that a [`Rational`] cannot hold, a list of the formats that is too long, times that do not
/// go on ([`times_do_not_go_on`]), and more than [`MOST_AUDIO_GAPS`] stretches of frames with a gap
/// or a step back in time between them, also when a later frame would join two of them. A frame
/// without a sample count lasts no time.
#[derive(Debug)]
pub(super) struct FrameFold {
    sample_rate: u32,
    counted: CountedRanges,
    found: FrameStretches,
    formats: FormatFold,
    /// The end of the frame in front, which a frame without a timestamp starts at.
    end_in_front: Option<Rational>,
    /// The frames in front of the first timestamp: the samples of a frame, and how many frames with
    /// these samples follow each other.
    pub(super) unplaced: Vec<(u32, u64)>,
    /// The length of these frames together.
    unplaced_length: Rational,
}

/// What one run of [`super::probe_audio_gaps`] found.
#[derive(Debug)]
pub(super) struct RangeFrames {
    pub(super) found: FrameStretches,
    pub(super) formats: RangeFormats,
}

impl FrameFold {
    pub(super) fn new(
        sample_rate: u32,
        min_gap: Rational,
        counted: CountedRanges,
        formats: FormatFold,
    ) -> Result<Self, ProbeParseError> {
        if sample_rate == 0 {
            return Err(invalid_frames("the sample rate is 0"));
        }
        Ok(Self {
            sample_rate,
            counted,
            found: FrameStretches::new(min_gap),
            formats,
            end_in_front: None,
            unplaced: Vec::new(),
            unplaced_length: zero_seconds(),
        })
    }

    /// Add the frame of `line`. An empty line adds nothing.
    pub(super) fn add_line(&mut self, line: &[u8]) -> Result<(), ProbeParseError> {
        let line =
            std::str::from_utf8(line).map_err(|_| invalid_frames("the answer is not UTF-8"))?;
        let line = line.trim();
        if line.is_empty() {
            return Ok(());
        }
        let line = FrameLine::parse(line)?;
        if let (Some(start), None) = (line.start, self.end_in_front) {
            self.place_the_first_frames(start)?;
        }
        // Until the first timestamp, the times count from the first frame.
        let in_front = self.end_in_front.unwrap_or(self.unplaced_length);
        let start = line.start.unwrap_or(in_front);
        self.formats.add(&FormatFrame {
            start,
            time: match (line.start, line.has_position) {
                (Some(_), true) => FrameTime::Own,
                (Some(_), false) => FrameTime::Calculated,
                (None, _) => FrameTime::Absent,
            },
            samples: line.samples,
            sample_format: line.sample_format,
            channels: line.channels,
            layout: line.layout.as_deref(),
        })?;
        let end = self.end_of(start, line.samples)?;
        if line.start.is_none() && self.end_in_front.is_none() {
            self.unplaced_length = end;
            match self.unplaced.last_mut() {
                Some((samples, frames)) if *samples == line.samples => *frames += 1,
                _ => self.unplaced.push((line.samples, 1)),
            }
            if self.unplaced.len() > MOST_AUDIO_GAPS {
                return Err(times_do_not_go_on());
            }
            return Ok(());
        }
        self.end_in_front = Some(end);
        self.count(start, end)
    }

    /// Give the frames in front of the first timestamp their places: the last one ends at `end`.
    fn place_the_first_frames(&mut self, end: Rational) -> Result<(), ProbeParseError> {
        let mut start = end
            .sub(self.unplaced_length)
            .ok_or_else(time_out_of_range)?;
        self.formats.move_by(start)?;
        for (samples, frames) in std::mem::take(&mut self.unplaced) {
            for _ in 0..frames {
                let end = self.end_of(start, samples)?;
                self.count(start, end)?;
                start = end;
            }
        }
        Ok(())
    }

    /// The end of a frame with `samples` samples that starts at `start`.
    fn end_of(&self, start: Rational, samples: u32) -> Result<Rational, ProbeParseError> {
        Rational::new(i64::from(samples), i64::from(self.sample_rate))
            .and_then(|length| start.add(length))
            .ok_or_else(time_out_of_range)
    }

    /// Count the frame from `start` to `end` when it reaches into one of the ranges.
    fn count(&mut self, start: Rational, end: Rational) -> Result<(), ProbeParseError> {
        if !self.counted.reached_by(start, end) {
            return Ok(());
        }
        self.found.add(start, end).ok_or_else(time_out_of_range)?;
        if self.found.fine.stretches.len() > MOST_AUDIO_GAPS {
            return Err(too_many_gaps());
        }
        Ok(())
    }

    /// What the lines say about the frames.
    pub(super) fn finish(self) -> Result<RangeFrames, ProbeParseError> {
        Ok(RangeFrames {
            found: self.found,
            // Frames without a timestamp and nothing behind them have no place.
            formats: match self.end_in_front {
                Some(_) => self.formats.finish()?,
                None => self.formats.finish_without_a_place(),
            },
        })
    }
}

/// What the runs of [`super::probe_audio_gaps`] found: the stretches that the frames cover, and the
/// longest frame.
///
/// Frames that overlap, or lie at most `min_gap` apart, join. The gaps are the stretches between
/// the joined frames, and the stretch in front of the first frame, which has no `from`. The fine
/// gaps are the same with frames joined across [`FINE_GAP_MILLISECONDS`] only. The end is the end
/// of the last joined stretch. Without a frame there is no gap, no end and no longest frame. All
/// of them count only the frames of [`CountedRanges`].
#[derive(Debug)]
pub(super) struct FrameStretches {
    covered: CoveredStretches,
    fine: CoveredStretches,
    longest_frame: Option<Rational>,
}

impl FrameStretches {
    pub(super) fn new(min_gap: Rational) -> Self {
        Self {
            covered: CoveredStretches::new(min_gap),
            fine: CoveredStretches::new(
                Rational::new(FINE_GAP_MILLISECONDS, 1000)
                    .expect("FINE_GAP_MILLISECONDS/1000 always reduces to a valid Rational"),
            ),
            longest_frame: None,
        }
    }

    /// Add the frame from `start` to `end`, or `None` when a time overflows.
    pub(super) fn add(&mut self, start: Rational, end: Rational) -> Option<()> {
        self.longest_frame = self.longest_frame.max(Some(end.sub(start)?));
        self.covered.add(start, end)?;
        self.fine.add(start, end)
    }

    /// Add what another run found, or `None` when a time overflows. The runs can overlap, and
    /// their order does not change the answer.
    pub(super) fn join(&mut self, other: Self) -> Option<()> {
        for (start, end) in other.covered.stretches {
            self.covered.add(start, end)?;
        }
        for (start, end) in other.fine.stretches {
            self.fine.add(start, end)?;
        }
        self.longest_frame = self.longest_frame.max(other.longest_frame);
        Some(())
    }

    /// The answer of the read, with the formats of each range. It fails when a time overflows, and
    /// when the runs together found more than [`MOST_AUDIO_GAPS`] gaps.
    pub(super) fn into_frames(
        self,
        formats: Vec<RangeFormats>,
    ) -> Result<AudioFrames, ProbeParseError> {
        let (gaps, end) = self.covered.gaps_and_end().ok_or_else(time_out_of_range)?;
        let (fine_gaps, _) = self.fine.gaps_and_end().ok_or_else(time_out_of_range)?;
        if fine_gaps.len() > MOST_AUDIO_GAPS {
            return Err(too_many_gaps());
        }
        Ok(AudioFrames {
            gaps,
            fine_gaps,
            end,
            longest_frame: self.longest_frame,
            formats,
        })
    }
}

/// [`invalid_frames`] for more than [`MOST_AUDIO_GAPS`] gaps.
fn too_many_gaps() -> ProbeParseError {
    invalid_frames("the audio has too many gaps")
}

/// The stretches of a timeline that frames cover, joined across gaps of at most `min_gap`.
#[derive(Debug)]
struct CoveredStretches {
    min_gap: Rational,
    stretches: Vec<(Rational, Rational)>,
}

impl CoveredStretches {
    fn new(min_gap: Rational) -> Self {
        Self {
            min_gap,
            stretches: Vec::new(),
        }
    }

    /// Add the frame from `start` to `end`, or `None` when the time overflows.
    ///
    /// The frames of one read come in order, so most of them join the last stretch here. The
    /// others are joined by [`Self::gaps_and_end`].
    fn add(&mut self, start: Rational, end: Rational) -> Option<()> {
        if let Some(last) = self.stretches.last_mut() {
            if start >= last.0 && start <= last.1.add(self.min_gap)? {
                last.1 = last.1.max(end);
                return Some(());
            }
        }
        self.stretches.push((start, end));
        Some(())
    }

    /// The gaps between the stretches, in order of time, and the end of the last stretch, or
    /// `None` when the time overflows.
    fn gaps_and_end(mut self) -> Option<(Vec<AudioGap>, Option<Rational>)> {
        self.stretches.sort_unstable();
        let mut joined: Vec<(Rational, Rational)> = Vec::with_capacity(self.stretches.len());
        for (start, end) in self.stretches {
            match joined.last_mut() {
                Some(last) if start <= last.1.add(self.min_gap)? => last.1 = last.1.max(end),
                _ => joined.push((start, end)),
            }
        }
        let mut from = None;
        let gaps = joined
            .into_iter()
            .map(|(start, end)| {
                let gap = AudioGap { from, to: start };
                from = Some(end);
                gap
            })
            .collect();
        // `from` now holds the end of the last stretch.
        Some((gaps, from))
    }
}
