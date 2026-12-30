//! The checks that the slices of an FLV source decode with their heads (ADR 046, ADR 098).
//! `flv_source` runs them, and decides what follows from a refusal.

use super::pictures::takes_the_shown_width;
use crate::ffmpeg::export::flv_input::{FlvInput, InputSlice};
use crate::ffmpeg::{self, MediaProbe, ProbeError};
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Why [`check_slices`] did not accept each slice.
#[derive(Debug)]
pub(super) enum SliceCheck {
    Canceled,
    /// ffprobe gave no answer on a slice: it did not start, or the time of the checks is over. That
    /// says nothing about the slice.
    NoAnswer(String),
    /// The slice at `offset` does not decode as it must. The slices in front of it passed.
    Refused {
        offset: u64,
        reason: String,
    },
}

/// The packets of all streams that [`SliceChecks::first`] decodes from the start of each slice when
/// it checks the audio: enough for the first video frame and for about 15 to 40 audio frames of a
/// recording.
const CHECKED_PACKETS: u32 = 64;

/// The video packets that [`SliceChecks`] decodes from the start of each slice when it does not
/// decode the audio.
pub(super) const CHECKED_VIDEO_PACKETS: u32 = 8;

/// The fewest steps between two audio frames that [`audio_matches`] needs to compare.
const CHECKED_AUDIO_STEPS: usize = 4;

/// A step between two audio frames longer than this many times the time of the samples of the
/// first frame is a gap in the audio, which the export fills, and [`audio_matches`] skips it.
const AUDIO_GAP_FACTOR: f64 = 1.5;

/// The difference that [`audio_matches`] accepts between the time that the compared steps span
/// and the time of their samples at the rate of the slice: this share of that time, and at least
/// [`AUDIO_TIMING_TOLERANCE_SECONDS`]. FLV timestamps are whole milliseconds, and some encoders
/// give the audio a few milliseconds of jitter. A change from 44100 Hz to 48000 Hz moves the
/// timestamps by 8 %.
const AUDIO_TIMING_TOLERANCE_SHARE: f64 = 0.02;

/// See [`AUDIO_TIMING_TOLERANCE_SHARE`].
const AUDIO_TIMING_TOLERANCE_SECONDS: f64 = 0.003;

/// Look at each of `slices` of `input` with `look`, one of the two checks of [`SliceChecks`], in
/// the order of their offsets, up to the first one that fails.
///
/// The slice from the first frame of the file needs no check: its head holds the configurations of
/// the start of the file, and the first frame of a recording that starts in the middle of a GOP
/// does not decode on its own.
///
/// A check is a heuristic. A frame can decode at the right size with no error and still use a wrong
/// parameter of the head. A slice that fails costs a scan of the file, or the slices. The input
/// seek that then opens the source reads more, and it decodes a part behind a change with the
/// configurations of the file start, as an FFmpeg without slices does.
pub(super) fn check_slices(
    input: &FlvInput,
    slices: &BTreeSet<InputSlice>,
    mut look: impl FnMut(&FlvInput, &InputSlice) -> Result<(), SliceCheck>,
) -> Result<(), SliceCheck> {
    slices
        .iter()
        .filter(|slice| slice.offset != input.first_frame_offset)
        .try_for_each(|slice| look(input, slice))
}

/// The two checks of the slices of one FLV source, which share one limit (ADR 046, ADR 098).
///
/// ffprobe keeps the working directory of this process, so the inputs name the head by its full
/// path in [`Self::work_directory`].
pub(super) struct SliceChecks<'a> {
    pub(super) ffprobe: &'a Path,
    /// The work directory of the export, which holds the heads.
    pub(super) work_directory: &'a Path,
    pub(super) source: &'a Path,
    pub(super) probe: &'a MediaProbe,
    /// The index of the audio stream when the job reads the audio of the source.
    pub(super) audio: Option<u32>,
    /// True when the first picture of a slice can have another size than the probe in the second
    /// check, because the caller reads the sizes behind these checks ([`FlvPlace::fits_pictures`]).
    ///
    /// [`FlvPlace::fits_pictures`]: super::flv_source::FlvPlace::fits_pictures
    pub(super) any_size_after_scan: bool,
    /// True when the second check accepted a slice with another size.
    pub(super) has_other_size: bool,
    /// The question of [`takes_the_shown_width`].
    pub(super) crops_on_the_left: &'a dyn Fn() -> bool,
    pub(super) cancel: &'a AtomicBool,
    /// The time that is left for the runs of ffprobe of both checks. Only those runs take from it,
    /// so the time of a scan between the checks does not count.
    pub(super) left: Duration,
}

impl SliceChecks<'_> {
    /// Decode the start of `slice` with one run of ffprobe. The first video frame must decode with
    /// no error at the picture size of the probe. When the job reads the audio, the audio frames must
    /// also fit the sample rate that ffprobe reports for the slice ([`audio_matches`]): a raw AAC
    /// frame does not carry its rate, so audio behind a change of the rate that no read has seen
    /// decodes with no error at the rate of the head.
    ///
    /// The size of the head proves nothing here either. When the reader knows one change and not a
    /// later one, the pictures can decode with no error at the size of the known one: two sizes that
    /// differ only in the rows that the decoder cuts off have the same coded pictures. So another
    /// size than the one of the probe asks for a scan.
    pub(super) fn first(&mut self, input: &FlvInput, slice: &InputSlice) -> Result<(), SliceCheck> {
        let packets = match self.audio {
            Some(_) => CHECKED_PACKETS,
            None => CHECKED_VIDEO_PACKETS,
        };
        let start = self.decode(input, slice, self.audio, packets)?;
        let picture = start.clean && start.picture == Some(self.probed_size());
        let sound = self.audio.is_none() || audio_matches(&start.audio, start.audio_rate);
        if picture && sound {
            return Ok(());
        }
        Err(SliceCheck::Refused {
            offset: slice.offset,
            reason: format!(
                "the slice at byte {} does not decode as it must (picture {picture}, audio \
                 {sound}): {start:?}",
                slice.offset
            ),
        })
    }

    /// Look at `slice` with a head from a complete scan. That head holds the configurations in
    /// force at the slice, so this check asks only what a command needs from it. The first video
    /// frame must decode, at the picture size of the probe unless [`Self::any_size_after_scan`] is
    /// set. When the job reads the audio, the slice must have an audio stream at the index of the
    /// probe. An irregular time of the audio, or an error that ffprobe reports, no longer refuses the
    /// slice. Such an error can come from a damaged audio packet, also in the run that asks for the
    /// video alone.
    pub(super) fn second(
        &mut self,
        input: &FlvInput,
        slice: &InputSlice,
    ) -> Result<(), SliceCheck> {
        let offset = slice.offset;
        let start = self.decode(input, slice, None, CHECKED_VIDEO_PACKETS)?;
        let size = self.probed_size();
        let matches = |picture| self.any_size_after_scan || picture == size;
        self.has_other_size |= start.picture.is_some_and(|picture| picture != size);
        if !start.picture.is_some_and(matches) {
            return Err(SliceCheck::Refused {
                offset,
                reason: format!(
                    "the first picture of the slice at byte {offset} does not decode as it must \
                     with the head of the scan: {start:?}"
                ),
            });
        }
        let Some(index) = self.audio else {
            return Ok(());
        };
        let has_stream = self.run(input, slice, |checks, url, left| {
            ffmpeg::probe_has_audio_stream(checks.ffprobe, url, index, left, checks.cancel)
        })?;
        if has_stream {
            return Ok(());
        }
        Err(SliceCheck::Refused {
            offset,
            reason: format!("the slice at byte {offset} has no audio stream {index}"),
        })
    }

    fn probed_size(&self) -> (u32, u32) {
        (self.probe.width, self.probe.height)
    }

    pub(super) fn decode(
        &mut self,
        input: &FlvInput,
        slice: &InputSlice,
        audio: Option<u32>,
        packets: u32,
    ) -> Result<ffmpeg::SliceStart, SliceCheck> {
        let unaligned = takes_the_shown_width(self.probe, self.crops_on_the_left);
        self.run(input, slice, |checks, url, left| {
            ffmpeg::probe_slice_start(
                checks.ffprobe,
                url,
                checks.probe.video_stream_index,
                audio,
                packets,
                unaligned,
                left,
                checks.cancel,
            )
        })
    }

    /// Run `probe` on `slice`, within the time that is left, and take the time of the run from it.
    pub(super) fn run<T>(
        &mut self,
        input: &FlvInput,
        slice: &InputSlice,
        probe: impl FnOnce(&Self, &std::ffi::OsStr, Duration) -> Result<T, ProbeError>,
    ) -> Result<T, SliceCheck> {
        if self.cancel.load(Ordering::SeqCst) {
            return Err(SliceCheck::Canceled);
        }
        let url = input.preparation_url(slice, self.work_directory, self.source);
        if self.left.is_zero() {
            return Err(SliceCheck::NoAnswer(
                "the check of the slices timed out".to_owned(),
            ));
        }
        let started = Instant::now();
        let answer = probe(self, std::ffi::OsStr::new(&url), self.left);
        self.left = self.left.saturating_sub(started.elapsed());
        // A run that ended by itself can give an answer after a Stop.
        if self.cancel.load(Ordering::SeqCst) {
            return Err(SliceCheck::Canceled);
        }
        answer.map_err(|error| {
            let offset = slice.offset;
            let reason = format!("the slice at byte {offset} was not read: {error:?}");
            match error {
                ProbeError::Canceled => SliceCheck::Canceled,
                ProbeError::TimedOut { .. } | ProbeError::Spawn { .. } => {
                    SliceCheck::NoAnswer(reason)
                }
                ProbeError::ProcessFailed { .. } | ProbeError::Parse { .. } => {
                    SliceCheck::Refused { offset, reason }
                }
            }
        })
    }
}

/// True when the audio frames at the start of a slice fit `rate`, the sample rate that ffprobe
/// reports for the slice: each has a time, and their samples at that rate fill the steps between
/// them. The rule skips the steps of gaps ([`AUDIO_GAP_FACTOR`]), and it needs
/// [`CHECKED_AUDIO_STEPS`] others. Without a rate, it compares no steps.
pub(super) fn audio_matches(frames: &[ffmpeg::DecodedAudioFrame], rate: Option<u32>) -> bool {
    let mut times = Vec::with_capacity(frames.len());
    for frame in frames {
        let Some(pts) = frame.pts else {
            return false;
        };
        times.push(pts.num() as f64 / pts.den() as f64);
    }
    if times.len() < 2 {
        return false;
    }
    let Some(rate) = rate else {
        return true;
    };
    let mut spanned = 0.0;
    let mut expected = 0.0;
    let mut steps = 0;
    for (index, pair) in times.windows(2).enumerate() {
        let step = pair[1] - pair[0];
        let samples = f64::from(frames[index].nb_samples) / f64::from(rate);
        if step <= 0.0 {
            return false;
        }
        if step > samples * AUDIO_GAP_FACTOR {
            continue;
        }
        spanned += step;
        expected += samples;
        steps += 1;
    }
    let tolerance = (expected * AUDIO_TIMING_TOLERANCE_SHARE).max(AUDIO_TIMING_TOLERANCE_SECONDS);
    steps >= CHECKED_AUDIO_STEPS && (spanned - expected).abs() <= tolerance
}
