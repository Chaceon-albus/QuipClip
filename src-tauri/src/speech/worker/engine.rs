//! The transcribe worker on macOS: the standard streams, the two models of transcribe.cpp, and
//! the loop of a recognition (ADR 085, "The workers").
//!
//! The loop reads a chunk of stdin, gives it to the stream form of the VAD, gives the
//! probabilities to the [`Segmenter`], recognizes each segment that became final, and then drops
//! the audio that no segment can need any more. The worker therefore keeps at most one open
//! segment, about 10 s, and one chunk of audio, whatever the length of the export.

use std::ffi::{c_char, c_int, c_void, CStr, OsString};
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::sync::atomic::{AtomicBool, Ordering};

use transcribe_cpp::{Backend, Error, Itn, Model, ModelOptions, RunOptions, Session, VadSession};
use transcribe_cpp_sys::transcribe_log_level;

use super::args::{self, Command, Request};
use super::input::{InputError, SampleReader};
use super::protocol::Output;
use super::segmenter::{Segment, Segmenter};
use super::{EXIT_FAILED, EXIT_FINISHED, EXIT_OUTPUT_FAILED, SAMPLE_RATE};

/// The failure codes of this target. The module comment of `speech::worker` explains each one.
const INVALID_ARGUMENTS: &str = "invalidArguments";
const MODEL_LOAD_FAILED: &str = "modelLoadFailed";
const READ_FAILED: &str = "readFailed";
const INVALID_AUDIO: &str = "invalidAudio";
const VAD_FAILED: &str = "vadFailed";
const RECOGNITION_FAILED: &str = "recognitionFailed";
const STDOUT_SETUP_FAILED: &str = "stdoutSetupFailed";

/// The growth of the finished audio that gives a `progress` line between segments.
///
/// The worker checks it once after each chunk of stdin, one read of at most 1 s of audio, and
/// writes `progress` when the finished audio has grown by this much or more since the last line.
/// While no segment is open or waits, the finished audio stops 30 ms (the padding) before the end
/// of the whole frames, so after the first chunk of silence it is still under 1 s, and the lines
/// come about every second chunk: with 1 s chunks of silence, at 1.954 s, 3.970 s and so on. Each
/// segment also gets a line after its own line, and the last line before `finished` is at the end
/// of the audio. A segment that is open or waits holds the finished audio at its padded start.
const PROGRESS_STEP: u64 = SAMPLE_RATE;

/// Runs the worker in this process, with the standard streams of the process.
pub(super) fn run(args: impl Iterator<Item = OsString>) -> i32 {
    remove_debug_variables();
    install_log_sink();
    let setup = set_up_stdout(copy_stdout, point_stdout_at_stderr);
    run_after_setup(setup, io::stdout(), args, io::stdin().lock())
}

/// The standard descriptors after [`set_up_stdout`].
enum StdoutSetup<P> {
    /// The protocol has a descriptor of its own, and descriptor 1 goes to stderr.
    Ready(P),
    /// Descriptor 1 cannot be copied. It still goes to stdout, and nothing protects it.
    NotCopied(io::Error),
    /// The protocol has a copy of descriptor 1, but descriptor 1 still goes to stdout too.
    NotRedirected(P, io::Error),
}

/// Gives the protocol a descriptor of its own with `copy`, and then points descriptor 1 at
/// stderr with `redirect`. The two steps are arguments so that the tests can make them fail.
fn set_up_stdout<P>(
    copy: impl FnOnce() -> io::Result<P>,
    redirect: impl FnOnce() -> io::Result<()>,
) -> StdoutSetup<P> {
    let protocol = match copy() {
        Ok(protocol) => protocol,
        Err(error) => return StdoutSetup::NotCopied(error),
    };
    match redirect() {
        Ok(()) => StdoutSetup::Ready(protocol),
        Err(error) => StdoutSetup::NotRedirected(protocol, error),
    }
}

/// Runs the worker when the setup of stdout worked. Otherwise the worker does not start the
/// recognition, because a message of the library could then reach stdout: it writes one `failed`
/// line to the descriptor that still reaches the parent, `stdout` (descriptor 1 as it was at the
/// start) or the copy. Returns the exit code: 1, or 2 when that write fails too.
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
        Ok(Command::Version) => output
            .version(&transcribe_cpp::version())
            .map_err(Stop::Output),
        Ok(Command::Recognize(request)) => recognize(&request, input, &mut output),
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

/// Why a recognition stopped before `finished`.
enum Stop {
    /// It failed, and the worker writes this as the last line.
    Failed(Failure),
    /// A write to stdout failed, and the worker writes nothing more.
    Output(io::Error),
}

impl From<Failure> for Stop {
    fn from(failure: Failure) -> Self {
        Self::Failed(failure)
    }
}

impl From<io::Error> for Stop {
    fn from(error: io::Error) -> Self {
        Self::Output(error)
    }
}

/// The code and the detail of a `failed` line.
#[derive(Debug)]
pub(super) struct Failure {
    code: &'static str,
    detail: String,
}

impl Failure {
    fn new(code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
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
    let mut progress = Progress::default();
    while reader
        .next_chunk(&mut samples)
        .map_err(|error| input_failure(error, reader.samples_read()))?
    {
        stream.feed(&samples, &mut finals)?;
        write_segments(&mut recognizer, &stream, &mut finals, &mut progress, output)?;
        stream.release();
        progress.step(stream.finished_until(), output)?;
    }
    stream.finish(&mut finals)?;
    write_segments(&mut recognizer, &stream, &mut finals, &mut progress, output)?;
    progress.advance(stream.samples(), output)?;
    output.finished()?;
    Ok(())
}

/// Recognizes each segment of `finals` in order, writes its line and a `progress` line, and
/// empties `finals`.
fn write_segments<W: Write>(
    recognizer: &mut Recognizer,
    stream: &SpeechStream,
    finals: &mut Vec<Segment>,
    progress: &mut Progress,
    output: &mut Output<W>,
) -> Result<(), Stop> {
    for (index, segment) in finals.iter().enumerate() {
        let audio = stream.audio_of(*segment).ok_or_else(|| {
            Failure::new(
                RECOGNITION_FAILED,
                format!(
                    "the audio of the segment from sample {} to {} is no longer kept",
                    segment.start, segment.end
                ),
            )
        })?;
        let text = recognizer.transcribe(audio)?;
        let text = text.trim();
        if !text.is_empty() {
            output.segment(segment.start, segment.end, text)?;
        }
        // The audio is finished up to the next segment of this batch, which has no line yet, or
        // else up to where the segmenter has decided.
        let finished = finals
            .get(index + 1)
            .map_or(stream.finished_until(), |next| next.start)
            .max(segment.end);
        progress.advance(finished, output)?;
    }
    finals.clear();
    Ok(())
}

/// The last `progress` line, so that each line is later than the one before.
#[derive(Default)]
struct Progress {
    written: Option<u64>,
}

impl Progress {
    /// Writes `progress` for `samples` when it is later than the last line, or when no line has
    /// been written.
    fn advance<W: Write>(&mut self, samples: u64, output: &mut Output<W>) -> io::Result<()> {
        if self.written.is_some_and(|written| samples <= written) {
            return Ok(());
        }
        output.progress(samples)?;
        self.written = Some(samples);
        Ok(())
    }

    /// Writes `progress` for `samples` when it is at least [`PROGRESS_STEP`] later than the last
    /// line.
    fn step<W: Write>(&mut self, samples: u64, output: &mut Output<W>) -> io::Result<()> {
        if samples >= self.written.unwrap_or(0) + PROGRESS_STEP {
            self.advance(samples, output)?;
        }
        Ok(())
    }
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

/// Loads the model with Metal and the VAD with the CPU (ADR 085). The documentation of the VAD
/// model says that Metal can change its probabilities, so the VAD stays on the CPU, where the
/// stream form gives the same probabilities as the whole-clip form.
fn load(request: &Request) -> Result<(Recognizer, SpeechStream), Failure> {
    let load_failed = |what: &str, error: Error| {
        Failure::new(
            MODEL_LOAD_FAILED,
            format!("the {what} cannot be loaded: {error}"),
        )
    };

    let model = Model::load_with(
        &request.model,
        &ModelOptions {
            backend: Backend::Metal,
            ..ModelOptions::default()
        },
    )
    .map_err(|error| load_failed("model", error))?;
    // The model of the manifest lists `zh`, `en` and `ja`. A model that does not list the
    // language is another model, so it fails here, before the worker reads any audio. An empty
    // list fails too: transcribe.cpp gives one when the GGUF has no `general.languages`, and then
    // skips its own check of the language at each run.
    let languages = model
        .capabilities()
        .map_err(|error| load_failed("model", error))?
        .languages;
    let code = request.language.code();
    if !languages.iter().any(|language| language == code) {
        let listed = if languages.is_empty() {
            "no language".to_owned()
        } else {
            format!("only {}", languages.join(", "))
        };
        return Err(Failure::new(
            MODEL_LOAD_FAILED,
            format!("the model does not list the language {code}: it lists {listed}"),
        ));
    }
    let session = model
        .session()
        .map_err(|error| load_failed("model", error))?;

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

    diagnostic(format_args!(
        "model {} {} on {}; VAD {} on {}, frames of {frame} samples",
        model.arch(),
        model.variant(),
        model.backend(),
        vad_model.arch(),
        vad_model.backend()
    ));
    let options = RunOptions {
        language: Some(code.to_owned()),
        itn: Itn::On,
        ..RunOptions::default()
    };
    Ok((
        Recognizer { session, options },
        SpeechStream::new(vad, frame),
    ))
}

/// The session of the model, with the options of each run.
struct Recognizer {
    session: Session,
    options: RunOptions,
}

impl Recognizer {
    /// The text of one segment.
    fn transcribe(&mut self, audio: &[f32]) -> Result<String, Failure> {
        match self.session.run(audio, &self.options) {
            Ok(transcript) => Ok(transcript.text),
            // A decode that reached its budget, or that transcribe.cpp stopped because the text
            // began to repeat, keeps the text before that point. One such segment must not fail
            // the recognition of the whole export, so the worker keeps that text and notes the
            // fault on stderr.
            Err(error @ (Error::OutputTruncated { .. } | Error::OutputRepetition { .. })) => {
                diagnostic(format_args!(
                    "{error}; the segment keeps the text before it"
                ));
                Ok(error
                    .partial()
                    .map(|transcript| transcript.text.clone())
                    .unwrap_or_default())
            }
            Err(error) => Err(Failure::new(
                RECOGNITION_FAILED,
                format!("the recognition of a segment failed: {error}"),
            )),
        }
    }
}

/// The stream form of the VAD, the segmenter, and the audio that a segment can still need.
pub(super) struct SpeechStream {
    vad: VadSession,
    frame: u64,
    segmenter: Segmenter,
    audio: AudioBuffer,
    /// The samples given to the VAD so far.
    fed: u64,
}

impl SpeechStream {
    pub(super) fn new(vad: VadSession, frame: u64) -> Self {
        Self {
            vad,
            frame,
            segmenter: Segmenter::new(frame),
            audio: AudioBuffer::default(),
            fed: 0,
        }
    }

    /// Gives `samples` to the VAD, and appends the segments that became final to `finals`.
    pub(super) fn feed(
        &mut self,
        samples: &[f32],
        finals: &mut Vec<Segment>,
    ) -> Result<(), Failure> {
        self.audio.extend(samples);
        let result = self
            .vad
            .stream_feed(samples)
            .map_err(|error| Failure::new(VAD_FAILED, format!("the VAD failed: {error}")))?;
        self.fed += samples.len() as u64;
        // The VAD keeps a partial frame for the next call, so it scores each whole frame once.
        self.push(
            &result.probs,
            result.first_frame,
            self.fed / self.frame,
            finals,
        )
    }

    /// Ends the audio: the flush of the VAD scores the last partial frame, if any, and the
    /// segmenter ends the open segment. Appends the remaining segments to `finals`.
    pub(super) fn finish(&mut self, finals: &mut Vec<Segment>) -> Result<(), Failure> {
        let result = self
            .vad
            .stream_flush()
            .map_err(|error| Failure::new(VAD_FAILED, format!("the VAD failed: {error}")))?;
        let frames = self.fed.div_ceil(self.frame);
        let whole = self.fed / self.frame;
        self.check_frames(result.probs.len(), result.first_frame, frames)?;
        let last_partial = if frames > whole {
            Some(probability(result.probs[0], whole)?)
        } else {
            None
        };
        self.segmenter.finish(last_partial, self.fed, finals);
        Ok(())
    }

    /// The audio of a final segment, if it is still kept.
    pub(super) fn audio_of(&self, segment: Segment) -> Option<&[f32]> {
        self.audio.range(segment.start, segment.end)
    }

    /// Drops the audio that no segment can need any more.
    pub(super) fn release(&mut self) {
        self.audio.discard_before(self.segmenter.needed_from());
    }

    /// The audio before this sample is finished: it is in a final segment or in no segment.
    pub(super) fn finished_until(&self) -> u64 {
        self.segmenter.needed_from()
    }

    /// The samples given so far.
    pub(super) fn samples(&self) -> u64 {
        self.fed
    }

    /// Gives the probabilities of whole frames to the segmenter, after a check that they are the
    /// next frames, up to frame `frames_after`.
    fn push(
        &mut self,
        probabilities: &[f32],
        first_frame: i64,
        frames_after: u64,
        finals: &mut Vec<Segment>,
    ) -> Result<(), Failure> {
        self.check_frames(probabilities.len(), first_frame, frames_after)?;
        for &value in probabilities {
            let frame = self.segmenter.next_frame();
            self.segmenter.push(probability(value, frame)?, finals);
        }
        Ok(())
    }

    /// The Silero VAD judges each frame when the frame is complete, with no lookahead, so a call
    /// gives the frames from the next one up to `frames_after`. Another count means that the
    /// times of the segments would be wrong.
    fn check_frames(
        &self,
        count: usize,
        first_frame: i64,
        frames_after: u64,
    ) -> Result<(), Failure> {
        let next = self.segmenter.next_frame();
        if u64::try_from(first_frame) == Ok(next) && next + count as u64 == frames_after {
            Ok(())
        } else {
            Err(Failure::new(
                VAD_FAILED,
                format!(
                    "the VAD gave {count} probabilities from frame {first_frame}, where frames \
                     {next} to {frames_after} were expected"
                ),
            ))
        }
    }
}

fn probability(value: f32, frame: u64) -> Result<f32, Failure> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(Failure::new(
            VAD_FAILED,
            format!("the VAD gave {value} for frame {frame}"),
        ))
    }
}

/// The samples from `first` on.
#[derive(Default)]
struct AudioBuffer {
    first: u64,
    samples: Vec<f32>,
}

impl AudioBuffer {
    fn extend(&mut self, samples: &[f32]) {
        self.samples.extend_from_slice(samples);
    }

    fn range(&self, start: u64, end: u64) -> Option<&[f32]> {
        let start = usize::try_from(start.checked_sub(self.first)?).ok()?;
        let end = usize::try_from(end.checked_sub(self.first)?).ok()?;
        self.samples.get(start..end)
    }

    fn discard_before(&mut self, sample: u64) {
        let count = usize::try_from(sample.saturating_sub(self.first))
            .unwrap_or(usize::MAX)
            .min(self.samples.len());
        self.samples.drain(..count);
        self.first += count as u64;
    }
}

/// Writes a diagnostic line to stderr. The parent keeps the end of stderr for the report of a
/// failure (ADR 085). A failed write is ignored: stderr is the last channel the worker has.
fn diagnostic(message: fmt::Arguments<'_>) {
    let _ = writeln!(io::stderr().lock(), "speech worker: {message}");
}

/// The first step of the setup of stdout: a copy of descriptor 1 for the protocol.
///
/// Only the lines of the protocol may go to stdout. transcribe.cpp and ggml write their messages
/// to stderr or to the log sink, but ggml has `printf` calls in code paths that a recognition
/// does not take today (the search of the IQ quantizations), the abort of ggml on macOS runs
/// `gdb` or `lldb` when `GGML_BACKTRACE_LLDB` is set, and that debugger prints its backtrace to
/// descriptor 1, and the system frameworks under Metal are not ours to check. The protocol
/// therefore writes to a copy of descriptor 1, and [`point_stdout_at_stderr`] sends each other
/// write to stderr.
///
/// `try_clone_to_owned` sets close-on-exec on the copy, so a program that an `exec` starts does
/// not get it. A child that `fork` makes still holds the copy until its `exec` succeeds or it
/// exits: the abort of ggml forks, and its child then tries `execlp` with `gdb` and with `lldb`.
/// Until then, the child could write to the protocol. It writes nothing there, and the worker
/// aborts after the child ends, so the parent gets no last line in that case anyway.
fn copy_stdout() -> io::Result<File> {
    Ok(File::from(io::stdout().as_fd().try_clone_to_owned()?))
}

/// The second step of the setup of stdout: descriptor 1 refers to the file of descriptor 2.
fn point_stdout_at_stderr() -> io::Result<()> {
    extern "C" {
        fn dup2(source: c_int, target: c_int) -> c_int;
    }
    loop {
        // SAFETY: dup2 reads and writes no memory of this process; it only makes descriptor 1
        // refer to the file of descriptor 2. The runtime of Rust opens /dev/null for a standard
        // descriptor that is closed when the process starts, so both descriptors exist.
        if unsafe { dup2(io::stderr().as_raw_fd(), io::stdout().as_raw_fd()) } != -1 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// Debugging variables of transcribe.cpp 0.6.0 and of its ggml that change what a recognition
/// does. A user can set one for another tool, and it must not reach an export:
///
/// - `TRANSCRIBE_DUMP_DIR` makes transcribe.cpp dump tensors. The Silero VAD then keeps the
///   tensors of each frame until its stream ends, about 555 MiB more for a recording of 48
///   minutes, and Fun-ASR-Nano writes files for each segment and builds a larger prefill graph.
/// - `GGML_SCHED_DEBUG_REALLOC` makes the scheduler of ggml abort when it allocates a graph again
///   (`GGML_ABORT`).
/// - `GGML_METAL_CAPTURE_COMPUTE` makes the Metal backend capture a graph to
///   `/tmp/perf-metal-<pid>.gputrace`.
const DEBUG_VARIABLES: [&str; 3] = [
    "TRANSCRIBE_DUMP_DIR",
    "GGML_SCHED_DEBUG_REALLOC",
    "GGML_METAL_CAPTURE_COMPUTE",
];

/// Removes [`DEBUG_VARIABLES`] from the environment of the worker.
fn remove_debug_variables() {
    // `remove_var` is sound only when no other thread writes the environment at the same time,
    // and no other thread reads it through anything but `std::env`, such as `getenv` in C or
    // C++. `run` calls this first, from `main`, while the worker has one thread: the runtime of
    // Rust starts no thread before `main`, and transcribe.cpp and ggml start their threads, and
    // read these variables, only when the worker loads or runs a model, after this call.
    for variable in DEBUG_VARIABLES {
        std::env::remove_var(variable);
    }
}

/// Sends the messages of transcribe.cpp and of ggml to stderr, without the debug messages.
///
/// With no sink, transcribe.cpp writes each of its messages to stderr, warnings included, and
/// ggml writes each of its messages to stderr, debug messages included. A few messages of
/// transcribe.cpp go only to a sink: a debug message for each backend that its mask excludes,
/// and an information message that lists the devices after the scan of the backends. The parent
/// keeps only the last 64 KiB of stderr, so the sink keeps the errors, the warnings and the
/// information, and drops the debug messages and the fragments that continue them.
fn install_log_sink() {
    // SAFETY: transcribe.cpp supports one call at the start of the process, before a model
    // exists and before another thread uses the library. `run` calls this from `main`, before
    // the worker loads a model.
    unsafe { transcribe_cpp_sys::transcribe_log_set(Some(log_to_stderr), std::ptr::null_mut()) };
}

/// Whether the sink dropped the last message, so that it also drops the fragments that continue
/// it.
static DROPPING: AtomicBool = AtomicBool::new(false);

extern "C" fn log_to_stderr(
    level: transcribe_log_level,
    message: *const c_char,
    _userdata: *mut c_void,
) {
    let dropped = match level {
        transcribe_log_level::TRANSCRIBE_LOG_LEVEL_CONT => DROPPING.load(Ordering::Relaxed),
        transcribe_log_level::TRANSCRIBE_LOG_LEVEL_DEBUG
        | transcribe_log_level::TRANSCRIBE_LOG_LEVEL_NONE => true,
        _ => false,
    };
    DROPPING.store(dropped, Ordering::Relaxed);
    if dropped || message.is_null() {
        return;
    }
    // SAFETY: transcribe.cpp passes a NUL-terminated string that stays valid during the call,
    // and the check above excludes a null pointer.
    let text = unsafe { CStr::from_ptr(message) }.to_bytes();
    let mut stderr = io::stderr().lock();
    let _ = stderr.write_all(text);
    let _ = stderr.write_all(b"\n");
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
    fn the_setup_stops_at_the_first_step_that_fails() {
        let redirected = std::cell::Cell::new(false);
        let setup = set_up_stdout(
            || Err::<Vec<u8>, _>(io::Error::from(io::ErrorKind::OutOfMemory)),
            || {
                redirected.set(true);
                Ok(())
            },
        );
        assert!(matches!(setup, StdoutSetup::NotCopied(_)));
        assert!(!redirected.get(), "no redirect without a copy");

        let setup = set_up_stdout(
            || Ok(vec![1_u8]),
            || Err(io::Error::from(io::ErrorKind::Other)),
        );
        assert!(matches!(setup, StdoutSetup::NotRedirected(copy, _) if copy == [1]));

        let setup = set_up_stdout(|| Ok(vec![1_u8]), || Ok(()));
        assert!(matches!(setup, StdoutSetup::Ready(copy) if copy == [1]));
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
