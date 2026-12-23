//! The transcribe worker on macOS and on Windows: the standard streams, and the loop of a
//! recognition (ADR 085, "The workers"; ADR 092, "The worker").
//!
//! The loop reads a chunk of stdin, gives it to the stream form of the VAD (`stream`), and puts
//! each segment that became final into the queue with its audio (`queue`). The recognizer of the
//! platform takes the segments from there: `metal` one by one, and `vulkan` in batches. The loop
//! then drops the audio that no segment can need any more. The worker therefore keeps at most one
//! open segment, about 10 s, one chunk of audio, and the segments that wait for a batch, whatever
//! the length of the export. A batch has at most 16 segments, and no segment waits on macOS.

use std::ffi::OsString;
use std::io::{self, Read, Write};

use transcribe_cpp::{Backend, Model, ModelOptions};

use super::args::{self, Command, Request};
use super::failure::{
    diagnostic, Failure, Stop, INVALID_ARGUMENTS, INVALID_AUDIO, MODEL_LOAD_FAILED, READ_FAILED,
    RECOGNITION_FAILED, STDOUT_SETUP_FAILED,
};
use super::input::{InputError, SampleReader};
use super::library::remove_debug_variables;
#[cfg(target_os = "macos")]
use super::metal::Recognizer;
use super::model::load_failed;
use super::protocol::Output;
use super::queue::SegmentQueue;
use super::segmenter::Segment;
use super::stdout::{copy_stdout, point_stdout_at_stderr, set_up_stdout, StdoutSetup};
use super::stream::SpeechStream;
#[cfg(windows)]
use super::vulkan::Recognizer;
use super::{EXIT_FAILED, EXIT_FINISHED, EXIT_OUTPUT_FAILED, SAMPLE_RATE};

/// Runs the worker in this process, with the standard streams of the process.
pub(super) fn run(args: impl Iterator<Item = OsString>) -> i32 {
    remove_debug_variables();
    // On Windows, the library is not in the process yet, and the load installs the sink.
    #[cfg(target_os = "macos")]
    super::library::install_log_sink();
    let setup = set_up_stdout(copy_stdout, point_stdout_at_stderr);
    run_after_setup(setup, io::stdout(), args, io::stdin().lock())
}

/// Runs the worker when the setup of stdout worked. Otherwise the worker does not start the
/// recognition, because a message of the library could then reach stdout: it writes one `failed`
/// line to the stdout that still reaches the parent, `stdout` (as it was at the start) or the
/// copy. Returns the exit code: 1, or 2 when that write fails too.
fn run_after_setup<P: Write, S: Write>(
    setup: StdoutSetup<P>,
    stdout: S,
    args: impl Iterator<Item = OsString>,
    input: impl Read,
) -> i32 {
    match setup {
        StdoutSetup::Ready(protocol) => run_with(args, input, protocol),
        StdoutSetup::NotCopied(error) => report_failure(
            &mut Output::new(stdout),
            Failure::new(
                STDOUT_SETUP_FAILED,
                format!("stdout cannot be copied: {error}"),
            ),
        ),
        StdoutSetup::NotRedirected(protocol, error) => report_failure(
            &mut Output::new(protocol),
            Failure::new(
                STDOUT_SETUP_FAILED,
                format!("descriptor 1 cannot be pointed at stderr: {error}"),
            ),
        ),
    }
}

/// Runs the worker with `args` (the arguments after `--speech-worker`), reads the audio from
/// `input`, and writes the protocol to `output`. Returns the exit code.
pub(super) fn run_with(
    args: impl Iterator<Item = OsString>,
    input: impl Read,
    output: impl Write,
) -> i32 {
    let mut output = Output::new(output);
    let outcome = match args::parse(args) {
        Err(detail) => Err(Stop::Failed(Failure::new(INVALID_ARGUMENTS, detail))),
        Ok(command) => run_command(&command, input, &mut output),
    };
    match outcome {
        Ok(()) => EXIT_FINISHED,
        Err(Stop::Failed(failure)) => report_failure(&mut output, failure),
        // The parent closed the pipe, or it broke. No line can reach the parent any more.
        Err(Stop::Output(error)) => {
            diagnostic(format_args!("stdout failed: {error}"));
            EXIT_OUTPUT_FAILED
        }
    }
}

fn run_command<W: Write>(
    command: &Command,
    input: impl Read,
    output: &mut Output<W>,
) -> Result<(), Stop> {
    // The next line of each command calls the library. On macOS it is a part of the executable.
    #[cfg(windows)]
    super::dlls::load()?;
    match command {
        Command::Version => Ok(output.version(&transcribe_cpp::version())?),
        Command::Recognize(request) => recognize(request, input, output),
    }
}

/// Writes `failure` as the last line, and returns the exit code.
fn report_failure<W: Write>(output: &mut Output<W>, failure: Failure) -> i32 {
    diagnostic(format_args!("{}: {}", failure.code, failure.detail));
    match output.failed(failure.code, &failure.detail) {
        Ok(()) => EXIT_FAILED,
        Err(error) => {
            diagnostic(format_args!("stdout failed: {error}"));
            EXIT_OUTPUT_FAILED
        }
    }
}

/// The recognition of the audio of `input`.
fn recognize<R: Read, W: Write>(
    request: &Request,
    input: R,
    output: &mut Output<W>,
) -> Result<(), Stop> {
    let (mut recognizer, mut stream) = load(request)?;
    let mut reader = SampleReader::new(input);
    let mut samples = Vec::new();
    let mut finals = Vec::new();
    let mut queue = SegmentQueue::default();
    while reader
        .next_chunk(&mut samples)
        .map_err(|error| input_failure(error, reader.samples_read()))?
    {
        stream.feed(&samples, &mut finals)?;
        enqueue(&mut finals, &stream, &mut queue)?;
        queue.recognize_full_batches(&mut recognizer, stream.decided_until(), output)?;
        stream.release();
        queue.step(stream.decided_until(), output)?;
    }
    stream.finish(&mut finals)?;
    enqueue(&mut finals, &stream, &mut queue)?;
    queue.recognize_the_rest(&mut recognizer, stream.decided_until(), output)?;
    queue.advance(stream.samples(), output)?;
    output.finished()?;
    Ok(())
}

/// Puts each segment of `finals` into the queue with its audio, and empties `finals`.
fn enqueue(
    finals: &mut Vec<Segment>,
    stream: &SpeechStream,
    queue: &mut SegmentQueue,
) -> Result<(), Failure> {
    for segment in finals.drain(..) {
        let audio = stream.audio_of(segment).ok_or_else(|| {
            Failure::new(
                RECOGNITION_FAILED,
                format!(
                    "the audio of the segment from sample {} to {} is no longer kept",
                    segment.start, segment.end
                ),
            )
        })?;
        queue.push(segment, audio.to_vec());
    }
    Ok(())
}

fn input_failure(error: InputError, samples_read: u64) -> Failure {
    match error {
        InputError::Read(error) => Failure::new(
            READ_FAILED,
            format!("a read of stdin failed after {samples_read} samples: {error}"),
        ),
        InputError::PartialSample(bytes) => Failure::new(
            INVALID_AUDIO,
            format!("stdin ended after {samples_read} samples and {bytes} bytes of one more"),
        ),
        InputError::NotFinite(index) => {
            Failure::new(INVALID_AUDIO, format!("sample {index} is not finite"))
        }
    }
}

/// Loads the model with the recognizer of the platform, and the VAD with the CPU (ADR 085). The
/// documentation of the VAD model says that Metal can change its probabilities, so the VAD stays
/// on the CPU, where the stream form gives the same probabilities as the whole-clip form. ADR 092
/// keeps the CPU on Windows.
fn load(request: &Request) -> Result<(Recognizer, SpeechStream), Failure> {
    let recognizer = Recognizer::load(request)?;

    let vad_model = Model::load_with(
        &request.vad,
        &ModelOptions {
            backend: Backend::Cpu,
            ..ModelOptions::default()
        },
    )
    .map_err(|error| load_failed("VAD", error))?;
    let info = vad_model
        .vad_info()
        .map_err(|error| load_failed("VAD", error))?;
    let frame = u64::try_from(info.frame_samples)
        .ok()
        .filter(|&frame| frame > 0 && u64::try_from(info.sample_rate) == Ok(SAMPLE_RATE));
    let Some(frame) = frame else {
        return Err(Failure::new(
            MODEL_LOAD_FAILED,
            format!(
                "the VAD takes frames of {} samples at {} Hz, not 16000 Hz",
                info.frame_samples, info.sample_rate
            ),
        ));
    };
    let vad = vad_model
        .vad_session()
        .map_err(|error| load_failed("VAD", error))?;

    let model = recognizer.model();
    diagnostic(format_args!(
        "model {} {} on {}; VAD {} on {}, frames of {frame} samples",
        model.arch(),
        model.variant(),
        model.backend(),
        vad_model.arch(),
        vad_model.backend()
    ));
    Ok((recognizer, SpeechStream::new(vad, frame)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os_args(args: &[&str]) -> std::vec::IntoIter<OsString> {
        args.iter()
            .map(OsString::from)
            .collect::<Vec<_>>()
            .into_iter()
    }

    /// A writer whose pipe the parent has closed.
    struct Closed;

    impl Write for Closed {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn failure_line(written: &[u8]) -> serde_json::Value {
        let text = std::str::from_utf8(written).expect("UTF-8");
        assert_eq!(text.lines().count(), 1, "one line: {text:?}");
        let line: serde_json::Value = serde_json::from_str(text).expect("a JSON line");
        assert_eq!(line["kind"], "failed");
        assert_eq!(line["code"], STDOUT_SETUP_FAILED);
        line
    }

    #[test]
    fn a_setup_that_worked_runs_the_worker_on_the_copy() {
        let mut protocol = Vec::new();
        let mut stdout = Vec::new();
        let code = run_after_setup(
            StdoutSetup::Ready(&mut protocol),
            &mut stdout,
            os_args(&["--version"]),
            io::empty(),
        );
        assert_eq!(code, EXIT_FINISHED);
        assert_eq!(
            String::from_utf8(protocol).expect("UTF-8"),
            format!("transcribe.cpp {}\n", transcribe_cpp::version())
        );
        assert!(stdout.is_empty());
    }

    #[test]
    fn a_copy_that_failed_gives_failed_on_descriptor_1() {
        let mut stdout = Vec::new();
        let code = run_after_setup(
            StdoutSetup::<Vec<u8>>::NotCopied(io::Error::from(io::ErrorKind::OutOfMemory)),
            &mut stdout,
            os_args(&["--version"]),
            io::empty(),
        );
        assert_eq!(code, EXIT_FAILED);
        let line = failure_line(&stdout);
        assert!(line["detail"]
            .as_str()
            .expect("a detail")
            .starts_with("stdout cannot be copied: "));

        // Descriptor 1 cannot carry the line either.
        let code = run_after_setup(
            StdoutSetup::<Vec<u8>>::NotCopied(io::Error::from(io::ErrorKind::OutOfMemory)),
            Closed,
            os_args(&["--version"]),
            io::empty(),
        );
        assert_eq!(code, EXIT_OUTPUT_FAILED);
    }

    #[test]
    fn a_redirect_that_failed_gives_failed_on_the_copy_and_no_recognition() {
        let mut protocol = Vec::new();
        let mut stdout = Vec::new();
        // The arguments are valid, but the worker does not start the recognition.
        let code = run_after_setup(
            StdoutSetup::NotRedirected(&mut protocol, io::Error::from(io::ErrorKind::Other)),
            &mut stdout,
            os_args(&["--version"]),
            io::empty(),
        );
        assert_eq!(code, EXIT_FAILED);
        let line = failure_line(&protocol);
        assert!(line["detail"]
            .as_str()
            .expect("a detail")
            .starts_with("descriptor 1 cannot be pointed at stderr: "));
        assert!(stdout.is_empty());

        let code = run_after_setup(
            StdoutSetup::NotRedirected(Closed, io::Error::from(io::ErrorKind::Other)),
            Vec::new(),
            os_args(&["--version"]),
            io::empty(),
        );
        assert_eq!(code, EXIT_OUTPUT_FAILED);
    }
}
