//! The audio that the parent writes to the stdin of the transcribe worker (ADR 085, "The
//! protocol of a recognition"): 32-bit float samples, little-endian, mono, at 16000 Hz, with no
//! header, until the end of stdin.
//!
//! [`SampleReader`] reads it in chunks and keeps no more than one chunk. A pipe can end a read
//! inside a sample, so up to three bytes wait for the next read. The input fails when stdin ends
//! inside a sample, when a sample is not finite (transcribe.cpp refuses NaN and infinity), and
//! when a read fails.

use std::io::{self, Read};

/// The bytes of one sample.
const SAMPLE_BYTES: usize = 4;

/// The bytes of one read: one second of audio.
const CHUNK_BYTES: usize = 16_000 * SAMPLE_BYTES;

/// Why the audio on stdin cannot be used.
#[derive(Debug)]
pub(super) enum InputError {
    /// A read of stdin failed.
    Read(io::Error),
    /// Stdin ended with this many bytes of a sample, 1 to 3.
    PartialSample(usize),
    /// The sample with this index, from 0, is NaN or infinite.
    NotFinite(u64),
}

/// Reads the samples of stdin in chunks.
pub(super) struct SampleReader<R: Read> {
    inner: R,
    buffer: Vec<u8>,
    /// The bytes at the start of `buffer` that are the start of a sample from the last read.
    carried: usize,
    /// The samples read so far.
    samples_read: u64,
}

impl<R: Read> SampleReader<R> {
    pub(super) fn new(inner: R) -> Self {
        Self {
            inner,
            buffer: vec![0; CHUNK_BYTES],
            carried: 0,
            samples_read: 0,
        }
    }

    /// The count of the samples read so far.
    pub(super) fn samples_read(&self) -> u64 {
        self.samples_read
    }

    /// Replaces the content of `samples` with the next samples, at least one. Returns `false` at
    /// the end of stdin.
    pub(super) fn next_chunk(&mut self, samples: &mut Vec<f32>) -> Result<bool, InputError> {
        samples.clear();
        loop {
            let read = match self.inner.read(&mut self.buffer[self.carried..]) {
                Ok(0) if self.carried == 0 => return Ok(false),
                Ok(0) => return Err(InputError::PartialSample(self.carried)),
                Ok(read) => read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(InputError::Read(error)),
            };
            let available = self.carried + read;
            let whole = available - available % SAMPLE_BYTES;
            for bytes in self.buffer[..whole].as_chunks::<SAMPLE_BYTES>().0 {
                let sample = f32::from_le_bytes(*bytes);
                if !sample.is_finite() {
                    return Err(InputError::NotFinite(
                        self.samples_read + samples.len() as u64,
                    ));
                }
                samples.push(sample);
            }
            self.buffer.copy_within(whole..available, 0);
            self.carried = available - whole;
            self.samples_read += samples.len() as u64;
            if !samples.is_empty() {
                return Ok(true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gives its bytes in reads of at most `step` bytes, and then the error, if any.
    struct Trickle {
        bytes: Vec<u8>,
        position: usize,
        step: usize,
        error_at_end: Option<io::ErrorKind>,
        interrupted_once: bool,
    }

    impl Trickle {
        fn new(bytes: Vec<u8>, step: usize) -> Self {
            Self {
                bytes,
                position: 0,
                step,
                error_at_end: None,
                interrupted_once: false,
            }
        }
    }

    impl Read for Trickle {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            if !self.interrupted_once {
                self.interrupted_once = true;
                return Err(io::ErrorKind::Interrupted.into());
            }
            let count = self
                .step
                .min(out.len())
                .min(self.bytes.len() - self.position);
            if count == 0 {
                if let Some(kind) = self.error_at_end {
                    return Err(kind.into());
                }
            }
            out[..count].copy_from_slice(&self.bytes[self.position..self.position + count]);
            self.position += count;
            Ok(count)
        }
    }

    fn bytes_of(samples: &[f32]) -> Vec<u8> {
        samples
            .iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect()
    }

    fn read_all<R: Read>(reader: &mut SampleReader<R>) -> Result<Vec<f32>, InputError> {
        let mut all = Vec::new();
        let mut chunk = Vec::new();
        while reader.next_chunk(&mut chunk)? {
            assert!(!chunk.is_empty());
            all.extend_from_slice(&chunk);
        }
        Ok(all)
    }

    #[test]
    fn samples_split_across_reads_are_joined() {
        let samples: Vec<f32> = (0..50_000)
            .map(|index| (index as f32 / 50_000.0) - 0.5)
            .collect();
        for step in [1, 3, 5, 4_097, CHUNK_BYTES + 3] {
            let mut reader = SampleReader::new(Trickle::new(bytes_of(&samples), step));
            assert_eq!(
                read_all(&mut reader).expect("valid audio"),
                samples,
                "step {step}"
            );
            assert_eq!(reader.samples_read(), samples.len() as u64);
        }
    }

    #[test]
    fn empty_input_has_no_samples() {
        let mut reader = SampleReader::new(Trickle::new(Vec::new(), 8));
        assert_eq!(
            read_all(&mut reader).expect("valid audio"),
            Vec::<f32>::new()
        );
    }

    #[test]
    fn input_that_ends_inside_a_sample_fails() {
        for extra in 1..=3 {
            let mut bytes = bytes_of(&[0.25, -0.25]);
            bytes.extend(std::iter::repeat_n(0, extra));
            let mut reader = SampleReader::new(Trickle::new(bytes, 3));
            match read_all(&mut reader) {
                Err(InputError::PartialSample(trailing)) => assert_eq!(trailing, extra),
                other => panic!("expected a partial sample, got {other:?}"),
            }
        }
    }

    #[test]
    fn a_sample_that_is_not_finite_fails_with_its_index() {
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut samples = vec![0.0; 20_000];
            samples[17_123] = bad;
            let mut reader = SampleReader::new(Trickle::new(bytes_of(&samples), 7_001));
            match read_all(&mut reader) {
                Err(InputError::NotFinite(index)) => assert_eq!(index, 17_123),
                other => panic!("expected a sample that is not finite, got {other:?}"),
            }
        }
    }

    #[test]
    fn a_read_error_fails() {
        let mut trickle = Trickle::new(bytes_of(&[0.5; 10]), 12);
        trickle.error_at_end = Some(io::ErrorKind::ConnectionReset);
        let mut reader = SampleReader::new(trickle);
        match read_all(&mut reader) {
            Err(InputError::Read(error)) => {
                assert_eq!(error.kind(), io::ErrorKind::ConnectionReset)
            }
            other => panic!("expected a read error, got {other:?}"),
        }
    }
}
