//! The speech of the audio stream in the transcribe worker: the stream form of the VAD, the
//! segmenter, and the audio that a segment can still need (ADR 085, "The workers").

use transcribe_cpp::VadSession;

use super::failure::{Failure, VAD_FAILED};
use super::segmenter::{Segment, Segmenter};

/// The stream form of the VAD, the segmenter, and the audio that a segment can still need.
pub(super) struct SpeechStream {
    vad: VadSession,
    frame: u64,
    segmenter: Segmenter,
    audio: AudioBuffer,
    /// The samples given to the VAD so far.
    fed: u64,
}

impl SpeechStream {
    pub(super) fn new(vad: VadSession, frame: u64) -> Self {
        Self {
            vad,
            frame,
            segmenter: Segmenter::new(frame),
            audio: AudioBuffer::default(),
            fed: 0,
        }
    }

    /// Gives `samples` to the VAD, and appends the segments that became final to `finals`.
    pub(super) fn feed(
        &mut self,
        samples: &[f32],
        finals: &mut Vec<Segment>,
    ) -> Result<(), Failure> {
        self.audio.extend(samples);
        let result = self
            .vad
            .stream_feed(samples)
            .map_err(|error| Failure::new(VAD_FAILED, format!("the VAD failed: {error}")))?;
        self.fed += samples.len() as u64;
        // The VAD keeps a partial frame for the next call, so it scores each whole frame once.
        self.push(
            &result.probs,
            result.first_frame,
            self.fed / self.frame,
            finals,
        )
    }

    /// Ends the audio: the flush of the VAD scores the last partial frame, if any, and the
    /// segmenter ends the open segment. Appends the remaining segments to `finals`.
    pub(super) fn finish(&mut self, finals: &mut Vec<Segment>) -> Result<(), Failure> {
        let result = self
            .vad
            .stream_flush()
            .map_err(|error| Failure::new(VAD_FAILED, format!("the VAD failed: {error}")))?;
        let frames = self.fed.div_ceil(self.frame);
        let whole = self.fed / self.frame;
        self.check_frames(result.probs.len(), result.first_frame, frames)?;
        let last_partial = if frames > whole {
            Some(probability(result.probs[0], whole)?)
        } else {
            None
        };
        self.segmenter.finish(last_partial, self.fed, finals);
        Ok(())
    }

    /// The audio of a final segment, if it is still kept.
    pub(super) fn audio_of(&self, segment: Segment) -> Option<&[f32]> {
        self.audio.range(segment.start, segment.end)
    }

    /// Drops the audio that no segment can need any more.
    pub(super) fn release(&mut self) {
        self.audio.discard_before(self.segmenter.needed_from());
    }

    /// The audio before this sample is decided: it is in a final segment or in no segment.
    pub(super) fn decided_until(&self) -> u64 {
        self.segmenter.needed_from()
    }

    /// The samples given so far.
    pub(super) fn samples(&self) -> u64 {
        self.fed
    }

    /// Gives the probabilities of whole frames to the segmenter, after a check that they are the
    /// next frames, up to frame `frames_after`.
    fn push(
        &mut self,
        probabilities: &[f32],
        first_frame: i64,
        frames_after: u64,
        finals: &mut Vec<Segment>,
    ) -> Result<(), Failure> {
        self.check_frames(probabilities.len(), first_frame, frames_after)?;
        for &value in probabilities {
            let frame = self.segmenter.next_frame();
            self.segmenter.push(probability(value, frame)?, finals);
        }
        Ok(())
    }

    /// The Silero VAD judges each frame when the frame is complete, with no lookahead, so a call
    /// gives the frames from the next one up to `frames_after`. Another count means that the
    /// times of the segments would be wrong.
    fn check_frames(
        &self,
        count: usize,
        first_frame: i64,
        frames_after: u64,
    ) -> Result<(), Failure> {
        let next = self.segmenter.next_frame();
        if u64::try_from(first_frame) == Ok(next) && next + count as u64 == frames_after {
            Ok(())
        } else {
            Err(Failure::new(
                VAD_FAILED,
                format!(
                    "the VAD gave {count} probabilities from frame {first_frame}, where frames \
                     {next} to {frames_after} were expected"
                ),
            ))
        }
    }
}

fn probability(value: f32, frame: u64) -> Result<f32, Failure> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(Failure::new(
            VAD_FAILED,
            format!("the VAD gave {value} for frame {frame}"),
        ))
    }
}

/// The samples from `first` on.
#[derive(Default)]
struct AudioBuffer {
    first: u64,
    samples: Vec<f32>,
}

impl AudioBuffer {
    fn extend(&mut self, samples: &[f32]) {
        self.samples.extend_from_slice(samples);
    }

    fn range(&self, start: u64, end: u64) -> Option<&[f32]> {
        let start = usize::try_from(start.checked_sub(self.first)?).ok()?;
        let end = usize::try_from(end.checked_sub(self.first)?).ok()?;
        self.samples.get(start..end)
    }

    fn discard_before(&mut self, sample: u64) {
        let count = usize::try_from(sample.saturating_sub(self.first))
            .unwrap_or(usize::MAX)
            .min(self.samples.len());
        self.samples.drain(..count);
        self.first += count as u64;
    }
}
