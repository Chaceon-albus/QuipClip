//! A recognition of the speech of the export (ADR 085).
//!
//! The pure parts need no process, no thread, no file and no command:
//!
//! - [`mix`] makes the mono samples that a worker reads from the WAV of the audio process: the mean
//!   of the channels at each time, limited to the range from -1 to 1 ("The audio of a
//!   recognition").
//! - [`starts`] computes the start, the bound and the end of each piece in the audio of the export
//!   from the plan, and checks the length of that audio (condition 3 of "The processes of a
//!   recognition", and "The start of each piece"), with the frame rate that FFmpeg reads from the
//!   stand-in video of each piece ([`frame_rate`]).
//! - [`cues`] makes the cues from the segments of a worker ("The cues"), with the punctuation of
//!   Unicode from [`punctuation`].
//!
//! The other parts run a recognition, which `commands::speech_recognition` starts:
//!
//! - [`engine`] checks that the engine of a request is available, and makes the command of its
//!   worker.
//! - [`registry`] holds the one slot of the recognitions.
//! - [`job`] runs the audio process of FFmpeg and the worker, and checks the conditions of a
//!   recognition that worked.
//!
//! The production code of the pure parts holds no platform code. [`job`] has one path for each
//! platform: the end of a process that the system holds no more (`ECHILD`) exists only on Unix.

pub mod cues;
pub mod engine;
pub mod frame_rate;
pub mod job;
pub mod mix;
pub mod punctuation;
pub mod registry;
pub mod starts;

#[cfg(test)]
mod starts_measured;

/// The sample rate of the audio that a worker reads, in hertz (ADR 085, "The protocol of a
/// recognition"). ADR 085 has the job add the output option `-ar 16000` to the command of the
/// audio process, so the WAV that the job reads has this rate.
pub const SAMPLE_RATE: u32 = 16_000;
