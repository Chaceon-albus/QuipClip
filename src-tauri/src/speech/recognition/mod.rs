//! The pure parts of a recognition (ADR 085): the parts that need no process, no thread, no file
//! and no command. The job of a recognition calls them.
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
//! The production code of the module holds no platform code, so it compiles on each target. Only
//! the test code of `starts_measured` has a path for each platform.

pub mod cues;
pub mod frame_rate;
pub mod mix;
pub mod punctuation;
pub mod starts;

#[cfg(test)]
mod starts_measured;

/// The sample rate of the audio that a worker reads, in hertz (ADR 085, "The protocol of a
/// recognition"). ADR 085 has the job add the output option `-ar 16000` to the command of the
/// audio process, so the WAV that the job reads has this rate.
pub const SAMPLE_RATE: u32 = 16_000;
