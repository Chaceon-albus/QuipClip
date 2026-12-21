//! The transcribe worker (ADR 085, "The workers").
//!
//! A recognition with `funAsrNano` runs in a child process, so that a failure of ggml or of Metal
//! stops the worker and not QuipClip. The worker is the QuipClip executable, started with the
//! first argument [`ARGUMENT`]. `main` checks that argument before it starts Tauri, and then
//! runs only [`run`] and exits with its code. Only the worker calls transcribe.cpp. The main
//! process never does.
//!
//! # The command line
//!
//! - `quipclip --speech-worker --version` writes one line of plain text that names the version of
//!   the library, such as `transcribe.cpp 0.6.0`, and exits with 0. It loads no model.
//! - `quipclip --speech-worker --model <file> --vad <file> --language <zh|en|ja>` recognizes the
//!   audio of stdin (`args` gives the rules).
//!
//! # The protocol
//!
//! Stdin carries 32-bit float samples, little-endian, mono, at 16000 Hz, with no header, until it
//! closes (`input`). Stdout carries one JSON object on each line (`protocol`): a `segment` for
//! each segment with text, `progress` after each segment and between segments, and then exactly
//! one last line, `finished` or `failed`. Nothing else goes to stdout. The diagnostics of the
//! worker, of transcribe.cpp and of ggml go to stderr.
//!
//! On macOS, before it reads the command line, the worker gives the protocol a copy of
//! descriptor 1 and points descriptor 1 at stderr, so that a message of a library cannot reach
//! stdout. When either step fails, the worker does not start: it writes `failed` with
//! `stdoutSetupFailed` to the descriptor that still reaches stdout.
//!
//! # The failure codes
//!
//! The `code` of a `failed` line is one of these:
//!
//! - `invalidArguments`: the command line has another form than the two above.
//! - `unsupportedTarget`: the target is not macOS (ADR 085 recognizes speech on macOS only).
//! - `stdoutSetupFailed`: descriptor 1 cannot be copied, or it cannot be pointed at stderr.
//! - `modelLoadFailed`: the model or the VAD cannot be loaded, or a file is not the model that
//!   the worker expects: the model does not list the language (a model that lists no language
//!   fails too), or the VAD does not take 16000 Hz.
//! - `readFailed`: a read of stdin failed.
//! - `invalidAudio`: stdin ended inside a sample, or a sample is NaN or infinite.
//! - `vadFailed`: the VAD failed, or it gave probabilities that are not those of the next frames.
//! - `recognitionFailed`: the recognition of a segment failed.
//!
//! # The exit codes
//!
//! - 0 (`EXIT_FINISHED`): the last line of a recognition is `finished`, or `--version` wrote its
//!   one line, such as `transcribe.cpp 0.6.0`.
//! - 1 (`EXIT_FAILED`): the last line is `failed`.
//! - 2 (`EXIT_OUTPUT_FAILED`): a write to stdout failed, for example because the parent closed
//!   the pipe. The worker writes nothing more to stdout, and the last line can be any line.
//!
//! An abort of ggml, or a signal, ends the worker with no last line.

#[cfg(any(target_os = "macos", test))]
mod args;
#[cfg(target_os = "macos")]
mod engine;
#[cfg(any(target_os = "macos", test))]
mod input;
mod protocol;
#[cfg(any(target_os = "macos", test))]
mod segmenter;

#[cfg(all(test, target_os = "macos"))]
mod library_tests;

use std::ffi::OsString;

/// The first argument that makes the QuipClip executable the transcribe worker.
pub const ARGUMENT: &str = "--speech-worker";

/// The sample rate of the audio on stdin, of the VAD and of the model.
#[cfg(any(target_os = "macos", test))]
const SAMPLE_RATE: u64 = 16_000;

/// The exit code after `finished`.
#[cfg(target_os = "macos")]
const EXIT_FINISHED: i32 = 0;

/// The exit code after `failed`.
const EXIT_FAILED: i32 = 1;

/// The exit code after a write to stdout failed.
const EXIT_OUTPUT_FAILED: i32 = 2;

/// Runs the worker with the arguments after [`ARGUMENT`] and the standard streams of the process,
/// and returns the exit code of the process.
#[cfg(target_os = "macos")]
pub fn run(args: impl Iterator<Item = OsString>) -> i32 {
    engine::run(args)
}

/// Runs the worker on a target with no recognition: it writes `failed` with `unsupportedTarget`
/// for every command line, `--version` included, because this executable holds no library.
#[cfg(not(target_os = "macos"))]
pub fn run(_args: impl Iterator<Item = OsString>) -> i32 {
    let mut output = protocol::Output::new(std::io::stdout().lock());
    match output.failed(
        "unsupportedTarget",
        "QuipClip recognizes speech only on macOS",
    ) {
        Ok(()) => EXIT_FAILED,
        Err(_) => EXIT_OUTPUT_FAILED,
    }
}
