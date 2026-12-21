//! The recognition of the speech of the export as subtitles (ADR 085).
//!
//! This module holds the transcribe worker, the child process that runs Fun-ASR-Nano in
//! transcribe.cpp, and the model of that engine, which the user downloads in Settings.

pub mod model;
pub mod worker;

/// True on the targets where QuipClip recognizes speech: macOS only (ADR 085). On another target
/// the commands of the speech model refuse each request with `unsupportedTarget`.
pub const SUPPORTED: bool = cfg!(target_os = "macos");
