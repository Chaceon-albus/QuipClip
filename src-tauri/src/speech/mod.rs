//! The recognition of the speech of the export as subtitles (ADR 085), on macOS and on Windows
//! (ADR 092).
//!
//! This module holds the transcribe worker, the child process that runs Fun-ASR-Nano in
//! transcribe.cpp, and the model of that engine, which the user downloads in Settings. [`apple`]
//! holds what the main process knows of the Apple worker: the version check, the place of the
//! worker and its probe. [`status`] gives the state of both engines. [`recognition`] holds a
//! recognition: its pure parts (the mono mix of the audio that a worker reads, the start of each
//! piece in that audio with the check of its length, and the cues from the segments of a worker),
//! the check of its engine, its slot, and the run of its two processes. [`subtitle_file`] writes and
//! reads the files of the subtitles (ADR 094).

pub mod apple;
pub mod json;
pub mod model;
pub mod recognition;
pub mod status;
pub mod subtitle_file;
pub mod worker;

/// True on the targets where QuipClip recognizes speech: macOS (ADR 085) and Windows (ADR 092). On
/// another target, each command of the feature refuses its requests with `unsupportedTarget`.
///
/// Windows has only the engine `funAsrNano`. [`apple::SUPPORTED`] names the target of `appleSpeech`.
///
/// `src/lib/platform.test.ts` reads the names of the targets in this constant.
pub const SUPPORTED: bool = cfg!(any(target_os = "macos", target_os = "windows"));
