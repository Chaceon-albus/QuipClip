//! The transcribe worker (ADR 085, "The workers"; ADR 092, "The worker").
//!
//! A recognition with `funAsrNano` runs in a child process, so that a failure of ggml, of Metal or
//! of a Vulkan driver stops the worker and not QuipClip. The worker is the QuipClip executable,
//! started with the first argument [`ARGUMENT`]. `main` checks that argument before it starts
//! Tauri, and then runs only [`run`] and exits with its code. Only the worker calls
//! transcribe.cpp. The main process never does.
//!
//! On macOS the library is a part of the executable, and the model runs on Metal. On Windows the
//! library is a set of DLLs in the folder `speech` beside the executable, which only the worker
//! loads (`dlls`), and the model runs on a discrete GPU with Vulkan or else on the CPU (`vulkan`).
//! The VAD runs on the CPU on both.
//!
//! # The command line
//!
//! - `quipclip --speech-worker --version` writes one line of plain text that names the version of
//!   the library, such as `transcribe.cpp 0.6.0`, and exits with 0. It loads no model. On Windows
//!   it first loads the library with its modules, and it fails when they give no CPU device. So the
//!   command finds a bundle that lacks one of the DLLs that each recognition needs.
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
//! The lines are in the order of the audio. On Windows the worker recognizes the segments in
//! batches (`queue`), so the lines of a batch come together, and `progress` stops at the start of
//! the first segment that waits for its batch.
//!
//! Before it reads the command line, the worker gives the protocol a copy of its stdout and points
//! stdout at stderr, so that a message of a library cannot reach the protocol (`stdout`). When
//! either step fails, the worker does not start: it writes `failed` with `stdoutSetupFailed` to
//! the stdout that still reaches the parent.
//!
//! # The failure codes
//!
//! The `code` of a `failed` line is one of these:
//!
//! - `invalidArguments`: the command line has another form than the two above.
//! - `unsupportedTarget`: the target is not macOS and not Windows.
//! - `stdoutSetupFailed`: stdout cannot be copied, or it cannot be pointed at stderr.
//! - `libraryLoadFailed`: only on Windows. The library or its modules cannot be loaded, or they give
//!   no CPU device. Both commands can give it.
//! - `modelLoadFailed`: the model or the VAD cannot be loaded, or a file is not the model that
//!   the worker expects: the model does not list the language (a model that lists no language
//!   fails too), or the VAD does not take 16000 Hz. On Windows, a model that cannot be loaded on
//!   the GPU is loaded on the CPU, so this code means that the load on the CPU failed. It can then
//!   come in the middle of a recognition that leaves the GPU.
//! - `readFailed`: a read of stdin failed.
//! - `invalidAudio`: stdin ended inside a sample, or a sample is NaN or infinite.
//! - `vadFailed`: the VAD failed, or it gave probabilities that are not those of the next frames.
//! - `recognitionFailed`: the recognition of a segment or of a batch failed. On Windows, a batch
//!   that fails on the GPU is tried again (`batch`), so this code means that the CPU failed.
//!
//! # The exit codes
//!
//! - 0 (`EXIT_FINISHED`): the last line of a recognition is `finished`, or `--version` wrote its
//!   one line, such as `transcribe.cpp 0.6.0`.
//! - 1 (`EXIT_FAILED`): the last line is `failed`.
//! - 2 (`EXIT_OUTPUT_FAILED`): a write to stdout failed, for example because the parent closed
//!   the pipe. The worker writes nothing more to stdout, and the last line can be any line.
//!
//! An abort of ggml, a crash of a driver, or a signal ends the worker with no last line.

#[cfg(any(target_os = "macos", windows, test))]
mod args;
// The rules of the batches are for Windows. macOS compiles them only for their tests, which need
// no GPU.
#[cfg(any(windows, all(target_os = "macos", test)))]
mod batch;
#[cfg(windows)]
mod dlls;
#[cfg(any(target_os = "macos", windows))]
mod engine;
#[cfg(any(target_os = "macos", windows))]
mod failure;
#[cfg(any(target_os = "macos", windows, test))]
mod input;
#[cfg(any(target_os = "macos", windows))]
mod library;
#[cfg(target_os = "macos")]
mod metal;
#[cfg(any(target_os = "macos", windows))]
mod model;
mod protocol;
#[cfg(any(target_os = "macos", windows))]
mod queue;
#[cfg(any(target_os = "macos", windows, test))]
mod segmenter;
#[cfg(any(target_os = "macos", windows))]
mod stdout;
#[cfg(any(target_os = "macos", windows))]
mod stream;
#[cfg(windows)]
mod vulkan;

#[cfg(all(test, any(target_os = "macos", windows)))]
mod library_tests;

use std::ffi::OsString;

/// The first argument that makes the QuipClip executable the transcribe worker.
pub const ARGUMENT: &str = "--speech-worker";

/// The sample rate of the audio on stdin, of the VAD and of the model.
#[cfg(any(target_os = "macos", windows, test))]
const SAMPLE_RATE: u64 = 16_000;

/// The exit code after `finished`.
#[cfg(any(target_os = "macos", windows))]
const EXIT_FINISHED: i32 = 0;

/// The exit code after `failed`.
const EXIT_FAILED: i32 = 1;

/// The exit code after a write to stdout failed.
const EXIT_OUTPUT_FAILED: i32 = 2;

/// Runs the worker with the arguments after [`ARGUMENT`] and the standard streams of the process,
/// and returns the exit code of the process.
#[cfg(any(target_os = "macos", windows))]
pub fn run(args: impl Iterator<Item = OsString>) -> i32 {
    engine::run(args)
}

/// Runs the worker on a target with no recognition: it writes `failed` with `unsupportedTarget`
/// for every command line, `--version` included, because this executable holds no library.
#[cfg(not(any(target_os = "macos", windows)))]
pub fn run(_args: impl Iterator<Item = OsString>) -> i32 {
    let mut output = protocol::Output::new(std::io::stdout().lock());
    match output.failed(
        "unsupportedTarget",
        "QuipClip recognizes speech only on macOS and on Windows",
    ) {
        Ok(()) => EXIT_FAILED,
        Err(_) => EXIT_OUTPUT_FAILED,
    }
}
