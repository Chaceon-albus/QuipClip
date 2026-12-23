//! The recognition of the speech of the export as subtitles (ADR 085).
//!
//! This module holds the transcribe worker, the child process that runs Fun-ASR-Nano in
//! transcribe.cpp, and the model of that engine, which the user downloads in Settings. [`apple`]
//! holds what the main process knows of the Apple worker: the version check, the place of the
//! worker and its probe. [`status`] gives the state of both engines. [`recognition`] holds a
//! recognition: its pure parts (the mono mix of the audio that a worker reads, the start of each
//! piece in that audio with the check of its length, and the cues from the segments of a worker),
//! the check of its engine, its slot, and the run of its two processes.

pub mod apple;
pub mod json;
pub mod model;
pub mod recognition;
pub mod status;
pub mod worker;

/// True on the targets where QuipClip recognizes speech: macOS only (ADR 085). On another target
/// the commands of the speech model and `speech_engine_status` refuse each request with
/// `unsupportedTarget`.
///
/// The transcribe worker runs on Windows too (ADR 092), but no command starts it there yet.
pub const SUPPORTED: bool = cfg!(target_os = "macos");
