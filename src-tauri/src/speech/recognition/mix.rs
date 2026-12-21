//! The mono mix of the audio of a recognition (ADR 085, "The audio of a recognition").
//!
//! The audio process writes 32-bit float PCM in WAV, with the channels of the export
//! (`crate::ffmpeg::loudness::wav`). A worker reads mono samples. [`MonoMix`] makes each mono
//! sample as the mean of the samples of the channels at that time, and limits it to the range from
//! -1 to 1, which transcribe.cpp requires. It refuses a sample that is NaN or infinite.
//!
//! The job reads the WAV in chunks of any size, so the mix keeps the bytes of a frame that a chunk
//! does not complete until the next chunk. It never holds more than one frame of earlier chunks.
//! For each whole frame it appends one mono sample, as 4 little-endian bytes, to a buffer of the
//! caller: those bytes are what the stdin of a worker carries.
//!
//! The job does not use `-ac 1` of FFmpeg, because the plan can let FFmpeg make that mix in each
//! chain, before `concat`, with a different level for each piece. This mean sees the audio after
//! `concat`, so each piece gets the same mix.

/// The bytes of one sample: 32-bit float, little-endian.
const SAMPLE_BYTES: usize = 4;

/// Why the mix cannot use the audio. The job maps both errors to `audioFailed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MixError {
    /// The sample of the channel `channel` (from 0) in the frame `frame` (from 0, counted from the
    /// first frame after the WAV header) is NaN or infinite.
    NotFinite { frame: u64, channel: u16 },
    /// The audio ended with `bytes` bytes of a frame that is not complete, 1 or more and fewer
    /// than the bytes of one frame.
    PartialFrame { bytes: usize },
}

impl std::fmt::Display for MixError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFinite { frame, channel } => write!(
                formatter,
                "the sample of channel {channel} in frame {frame} is not finite"
            ),
            Self::PartialFrame { bytes } => {
                write!(
                    formatter,
                    "the audio ends inside a frame, after {bytes} bytes"
                )
            }
        }
    }
}

/// The mono mix of one stream of interleaved 32-bit float frames.
#[derive(Debug)]
pub struct MonoMix {
    /// The number of channels, 1 or more.
    channels: u16,
    /// The bytes of the frame that the last chunk did not complete, fewer than one frame.
    pending: Vec<u8>,
    /// The whole frames that the mix has taken.
    frames: u64,
}

impl MonoMix {
    /// A mix of frames of `channels` channels, or `None` for 0 channels.
    #[must_use]
    pub fn new(channels: u16) -> Option<Self> {
        (channels > 0).then(|| Self {
            channels,
            pending: Vec::with_capacity(usize::from(channels) * SAMPLE_BYTES),
            frames: 0,
        })
    }

    /// The bytes of one frame.
    fn frame_bytes(&self) -> usize {
        usize::from(self.channels) * SAMPLE_BYTES
    }

    /// The whole frames that the mix has taken, which is the count of the mono samples that it has
    /// appended.
    #[must_use]
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Take the next bytes of the audio, and append one mono sample, as 4 little-endian bytes, to
    /// `output` for each frame that these bytes complete. A frame can start in one call and end in
    /// a later call.
    ///
    /// # Errors
    ///
    /// [`MixError::NotFinite`] for the first sample that is NaN or infinite. The mix then appended
    /// the samples of the frames before that frame in this call. The caller must stop: the mix is
    /// of no further use.
    pub fn push(&mut self, mut bytes: &[u8], output: &mut Vec<u8>) -> Result<(), MixError> {
        let frame_bytes = self.frame_bytes();
        if !self.pending.is_empty() {
            let taken = (frame_bytes - self.pending.len()).min(bytes.len());
            self.pending.extend_from_slice(&bytes[..taken]);
            bytes = &bytes[taken..];
            if self.pending.len() < frame_bytes {
                return Ok(());
            }
            let frame = std::mem::take(&mut self.pending);
            let result = self.mix_frames(&frame, output);
            self.pending = frame;
            self.pending.clear();
            result?;
        }
        let whole = bytes.len() - bytes.len() % frame_bytes;
        self.mix_frames(&bytes[..whole], output)?;
        self.pending.extend_from_slice(&bytes[whole..]);
        Ok(())
    }

    /// Mix the whole frames of `bytes`.
    fn mix_frames(&mut self, bytes: &[u8], output: &mut Vec<u8>) -> Result<(), MixError> {
        let channels = f64::from(self.channels);
        output.reserve(bytes.len() / self.frame_bytes() * SAMPLE_BYTES);
        for frame in bytes.chunks_exact(self.frame_bytes()) {
            let mut sum = 0.0_f64;
            // A frame holds `channels` whole samples, so `as_chunks` leaves no remainder.
            let (samples, _) = frame.as_chunks::<SAMPLE_BYTES>();
            for (channel, sample) in (0..self.channels).zip(samples) {
                let value = f32::from_le_bytes(*sample);
                if !value.is_finite() {
                    return Err(MixError::NotFinite {
                        frame: self.frames,
                        channel,
                    });
                }
                sum += f64::from(value);
            }
            // The sum of up to 65535 finite `f32` values is finite in `f64`, so the mean is too.
            let mean = (sum / channels).clamp(-1.0, 1.0);
            // The conversion rounds to the nearest `f32`, and a value in the range from -1 to 1
            // stays in it.
            let mono = mean as f32;
            output.extend_from_slice(&mono.to_le_bytes());
            self.frames += 1;
        }
        Ok(())
    }

    /// End the audio, and give the count of the whole frames.
    ///
    /// # Errors
    ///
    /// [`MixError::PartialFrame`] when the audio ended inside a frame.
    pub fn finish(self) -> Result<u64, MixError> {
        if self.pending.is_empty() {
            Ok(self.frames)
        } else {
            Err(MixError::PartialFrame {
                bytes: self.pending.len(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bytes of interleaved frames.
    fn bytes_of(samples: &[f32]) -> Vec<u8> {
        samples
            .iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect()
    }

    /// The mono samples of little-endian bytes.
    fn samples_of(bytes: &[u8]) -> Vec<f32> {
        assert_eq!(bytes.len() % SAMPLE_BYTES, 0, "whole samples");
        let (samples, _) = bytes.as_chunks::<SAMPLE_BYTES>();
        samples
            .iter()
            .map(|sample| f32::from_le_bytes(*sample))
            .collect()
    }

    /// Mix `samples` of `channels` channels in one call.
    fn mix(channels: u16, samples: &[f32]) -> Result<Vec<f32>, MixError> {
        let mut mix = MonoMix::new(channels).expect("1 or more channels");
        let mut output = Vec::new();
        mix.push(&bytes_of(samples), &mut output)?;
        let frames = mix.finish()?;
        let mono = samples_of(&output);
        assert_eq!(frames, mono.len() as u64);
        Ok(mono)
    }

    #[test]
    fn a_mix_needs_a_channel() {
        assert!(MonoMix::new(0).is_none());
        assert!(MonoMix::new(1).is_some());
    }

    #[test]
    fn mono_passes_each_sample() {
        let samples = [0.0, 0.25, -0.5, 1.0, -1.0, 1e-30];
        assert_eq!(mix(1, &samples).unwrap(), samples);
    }

    #[test]
    fn stereo_gives_the_mean_of_the_two_channels() {
        assert_eq!(
            mix(2, &[0.5, 0.25, -1.0, 1.0, 0.75, -0.25]).unwrap(),
            [0.375, 0.0, 0.25]
        );
    }

    #[test]
    fn six_channels_give_the_mean_of_the_six() {
        let mono = mix(
            6,
            &[
                0.6, 0.0, 0.0, 0.0, 0.0, 0.0, // frame 0
                0.1, 0.2, 0.3, 0.4, 0.5, -0.3, // frame 1
            ],
        )
        .unwrap();
        assert_eq!(mono.len(), 2);
        assert!((mono[0] - 0.1).abs() < 1e-7, "{mono:?}");
        assert!((mono[1] - 0.2).abs() < 1e-7, "{mono:?}");
    }

    #[test]
    fn a_frame_split_across_chunks_mixes_once_it_is_whole() {
        // Three stereo frames, given in chunks that split the second frame inside its first
        // sample and the third frame between its two samples.
        let bytes = bytes_of(&[0.5, 0.25, -1.0, 1.0, 0.75, -0.25]);
        for splits in [
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23,
            ],
            vec![10, 20],
            vec![7],
            vec![8, 8, 16],
            vec![0, 0, 24],
        ] {
            let mut mix = MonoMix::new(2).unwrap();
            let mut output = Vec::new();
            let mut start = 0;
            for end in splits.iter().copied().chain([bytes.len()]) {
                mix.push(&bytes[start..end], &mut output).unwrap();
                // Only whole frames give a sample.
                assert_eq!(output.len(), end / 8 * SAMPLE_BYTES, "after byte {end}");
                start = end;
            }
            assert_eq!(mix.finish().unwrap(), 3);
            assert_eq!(samples_of(&output), [0.375, 0.0, 0.25], "{splits:?}");
        }
    }

    #[test]
    fn audio_that_ends_inside_a_frame_is_refused() {
        let bytes = bytes_of(&[0.5, 0.25, -1.0]);
        let mut mix = MonoMix::new(2).unwrap();
        let mut output = Vec::new();
        mix.push(&bytes, &mut output).unwrap();
        assert_eq!(samples_of(&output), [0.375]);
        assert_eq!(mix.frames(), 1);
        assert_eq!(mix.finish(), Err(MixError::PartialFrame { bytes: 4 }));

        let mut mix = MonoMix::new(1).unwrap();
        mix.push(&[0, 0, 0], &mut Vec::new()).unwrap();
        assert_eq!(mix.finish(), Err(MixError::PartialFrame { bytes: 3 }));
    }

    #[test]
    fn a_sample_that_is_not_finite_is_refused_in_each_channel() {
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            for channels in [1_u16, 2, 6] {
                for channel in 0..channels {
                    // Two good frames, then a frame with the bad sample in `channel`.
                    let width = usize::from(channels);
                    let mut samples = vec![0.25; width * 3];
                    samples[width * 2 + usize::from(channel)] = bad;
                    let mut mix = MonoMix::new(channels).unwrap();
                    let mut output = Vec::new();
                    assert_eq!(
                        mix.push(&bytes_of(&samples), &mut output),
                        Err(MixError::NotFinite { frame: 2, channel }),
                        "{bad} in channel {channel} of {channels}"
                    );
                    // The frames before the bad one were mixed.
                    assert_eq!(samples_of(&output), [0.25, 0.25]);
                }
            }
        }
    }

    #[test]
    fn the_frame_index_of_a_bad_sample_counts_across_chunks() {
        let mut mix = MonoMix::new(2).unwrap();
        let mut output = Vec::new();
        mix.push(&bytes_of(&[0.0, 0.0, 0.1, 0.1]), &mut output)
            .unwrap();
        // The third frame starts in this chunk and ends, bad, in the next one.
        let bytes = bytes_of(&[0.2, f32::NAN]);
        mix.push(&bytes[..6], &mut output).unwrap();
        assert_eq!(
            mix.push(&bytes[6..], &mut output),
            Err(MixError::NotFinite {
                frame: 2,
                channel: 1
            })
        );
    }

    #[test]
    fn the_same_signal_at_full_scale_in_both_channels_stays_in_range_and_in_count() {
        // A sine of 440 Hz at 16000 Hz with the peaks at exactly 1 and -1, the same in both
        // channels, as a stereo source of mono speech at full scale gives it.
        let frames = 16_000;
        let mut samples = Vec::with_capacity(frames * 2);
        for index in 0..frames {
            let phase = std::f64::consts::TAU * 440.0 * index as f64 / 16_000.0;
            let value = phase.sin() as f32;
            samples.extend([value, value]);
        }
        samples[0] = 1.0;
        samples[1] = 1.0;
        samples[2] = -1.0;
        samples[3] = -1.0;
        let mono = mix(2, &samples).unwrap();
        assert_eq!(mono.len(), frames);
        for (index, value) in mono.iter().enumerate() {
            assert!((-1.0..=1.0).contains(value), "sample {index} is {value}");
            // The mean of two equal values is that value.
            assert_eq!(*value, samples[index * 2], "sample {index}");
        }
        assert_eq!(mono[0], 1.0);
        assert_eq!(mono[1], -1.0);
    }

    #[test]
    fn a_mean_above_1_or_below_minus_1_is_limited() {
        assert_eq!(
            mix(2, &[1.5, 1.0, -3.0, -1.5, 1.0, 1.25, 4.0, -4.0]).unwrap(),
            [1.0, -1.0, 1.0, 0.0]
        );
        assert_eq!(mix(1, &[f32::MAX, f32::MIN]).unwrap(), [1.0, -1.0]);
        // The largest finite values of each channel sum to a finite mean in `f64`.
        assert_eq!(
            mix(6, &[f32::MAX; 6]).unwrap(),
            [1.0],
            "a sum past the range of f32"
        );
    }

    #[test]
    fn the_mean_comes_from_the_sum_of_all_channels_before_the_limit() {
        // A sum in `f32` in this order would overflow to positive infinity at the second value and
        // stay infinite, so the limit would give 1, not 0.
        assert_eq!(
            mix(4, &[f32::MAX, f32::MAX, -f32::MAX, -f32::MAX]).unwrap(),
            [0.0]
        );
        // A limit on each value before the mean would give 0, not 0.5.
        assert_eq!(mix(2, &[2.0, -1.0]).unwrap(), [0.5]);
    }
}
