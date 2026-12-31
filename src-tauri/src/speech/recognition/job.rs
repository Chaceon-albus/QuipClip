//! The run of one recognition of speech (ADR 085, "The processes of a recognition" and "The
//! audio of a recognition"): the audio process of FFmpeg, a worker, and the threads between them.
//!
//! `commands::speech_recognition` prepares the run as the measurement of loudness prepares its
//! process (ADR 061), with the output option `-ar 16000`, and makes the two commands with no
//! console window (ADR 018). This module starts the worker and then FFmpeg, and runs these
//! threads, so that no pipe can block another:
//!
//! - The pump reads the WAV of FFmpeg, checks its format, and writes the mono mix to the stdin of
//!   the worker ([`pump`]).
//! - The reader of the lines of the worker refuses a line longer than 1 MiB before it keeps more
//!   of it ([`lines`]).
//! - One thread for each process reads its stderr and keeps its last 64 KiB
//!   ([`process::Tail`]).
//! - The supervisor, the thread of [`run`], does these steps in this order at each turn: it waits
//!   at most [`POLL`] for an event of the threads, handles at most [`MAX_DRAIN`] events, the
//!   first one included, reads the cancel flag, sends at most one progress message, polls the
//!   two processes, and decides the verdict. So a worker that writes lines fast cannot keep the
//!   supervisor from its polls. The supervisor takes a lock only for one poll or one kill of a
//!   process, or for one look at the clock of the reads of the pump ([`Gauge`]). It holds no lock
//!   while it starts a process, and no lock that a thread needs while that thread reads or writes
//!   a pipe. The pump also takes the lock of the worker, for one poll ([`process::Probe`]).
//!
//! A recognition works only when all five conditions of ADR 085 hold: FFmpeg exits with 0, the
//! WAV is complete and has the format that the job asked for, the audio passes the length check
//! of [`PieceStarts::check_length`], the worker writes `finished` and exits with 0, and each line
//! of the worker is a line of the protocol. `Watch::verdict` gives the rules and their order.
//! When one is false, or a process fails, the supervisor kills both processes, so the other
//! process stops too, and the run ends failed.
//!
//! A `finished` line counts only when the pump completed the audio stream before the reader of
//! the lines read that line ([`Gauge::all_written`]), and the worker had not ended when the pump
//! looked at it, just before the pump closed the stdin of the worker
//! ([`Gauge::worker_ended_before_close`]). A worker that keeps to the protocol writes `finished`
//! and exits only after it read the end of its stdin, which comes after that close. A worker
//! that gives its stdin to a child and writes `finished` before the end of the audio fails, also
//! when the child then reads all of it, if the reader of the lines reads that line before the
//! pump completes the stream, or if the worker ends before the look of the pump. The two checks
//! do not find a worker that ends between that look and the close, or a worker that runs on
//! after the close when the reader of the lines reads its early line only after the pump
//! completed the stream ([`pump`]). After a fault of the audio, the pump closes the stdin of the
//! worker without the flag: rule 4 of the verdict then names the audio, and the `finished` line
//! of a worker that read that end does not count.
//!
//! The rules of control of ADR 061 hold for both processes:
//!
//! - After a cancel or a failure, the supervisor kills both processes and waits at most
//!   [`READER_WAIT`] for each reader thread. A wait that started in `Watch::verdict`, after the
//!   exit of a process, keeps its first deadline, and the reads of the pump after the exit of
//!   FFmpeg keep the rest of their time. A thread that reads or writes a pipe that a child of a
//!   process keeps open stays behind until the pipe moves or closes. It holds no slot and no
//!   lock.
//! - The run has no time limit of its own: a worker that reads the audio slowly, or a process that
//!   hangs, runs until it ends or a cancel comes. After the end of an output, after the last line
//!   of the worker, and after a failed write to the worker, the waits of `Watch::verdict` have the
//!   bounds [`READER_WAIT`] and [`EXIT_WAIT`]. After the exit of FFmpeg, the reads of the pump
//!   have the bound [`READER_WAIT`] in all, and the time of its writes to the worker does not
//!   count. A process that a kill did not end goes to a thread that reaps it later
//!   ([`process`]).
//! - The command reads the cancel flag one last time before it frees the slot and the model lock
//!   and sends the end (`commands::audio_job::spawn_job`).
//!
//! The progress messages give the seconds of the audio that the worker finished and the seconds
//! of the audio of the export, at most once each [`PROGRESS_INTERVAL`].

mod lines;
pub mod process;
mod pump;

#[cfg(all(test, unix))]
mod process_tests;

/// The header of a WAV of `pcm_f32le` that FFmpeg writes to a pipe, for a test of a command that
/// runs a shell script as FFmpeg.
#[cfg(all(test, unix))]
pub(crate) use self::pump::tests::header as wav_header;

use self::lines::{read_lines, LineEvent, WorkerLine};
use self::process::{Hooks, Polled, Supervised, Tail, Unreaped};
use self::pump::{pump, Gauge, PumpEnd};
use super::cues::{make_cues, Cue, Segment, MAX_TIME_MS};
use super::engine::bounded;
use super::starts::{audio_length, PieceStarts};
use super::SAMPLE_RATE;
use crate::ffmpeg::export::ExportErrorCode;
use crate::ffmpeg::waveform::registry::JobHandle;
use crate::ffmpeg::{AudioCheckProgress, AudioReadStep};
use serde::Serialize;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The least time between two progress messages: at most 4 messages each second (ADR 085, as
/// ADR 061).
pub const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

/// The longest wait of the supervisor for one event of the threads (ADR 056). After each wait,
/// the supervisor handles at most [`MAX_DRAIN`] events, reads the cancel flag, sends at most one
/// progress message, polls the two processes, and decides the verdict, in this order. So the
/// time between two polls is this wait plus the time of that work. A cancel that comes during a
/// progress send is read at the next turn, or by the last read of the command
/// (`commands::audio_job::spawn_job`).
pub const POLL: Duration = Duration::from_millis(50);

/// The longest wait for a reader thread: after a cancel or a failure (ADR 061, ADR 085), and after
/// the exit of a process whose pipe the thread reads or writes. One wait has one deadline: a wait
/// that starts at the exit of a process ends [`READER_WAIT`] after that exit, also when a failure
/// or a cancel comes before it ends. The reads of the pump after the exit of FFmpeg have this
/// bound in all, summed over the reads ([`Gauge::waited_after_exit`]).
pub const READER_WAIT: Duration = Duration::from_secs(2);

/// The longest wait for the exit of a process after the end of its output, or after the worker
/// wrote its last line or stopped reading the audio. The measurement of loudness waits as long
/// for FFmpeg.
pub const EXIT_WAIT: Duration = Duration::from_secs(5);

/// The most bytes of the code and of the detail of a `failed` line of the worker that the end
/// keeps, each.
const MAX_WORKER_TEXT: usize = 1024;

/// The most events that the supervisor handles after one wait for an event, the first event
/// included, before it polls the processes and reads the cancel flag. A worker that writes lines
/// faster than the supervisor handles them cannot keep the supervisor from its polls.
const MAX_DRAIN: usize = 256;

/// The names of the threads of a run. A test refuses one by its name.
const PUMP_THREAD: &str = "speech-recognition-pump";
const LINES_THREAD: &str = "speech-recognition-lines";
const FFMPEG_ERR_THREAD: &str = "speech-recognition-ffmpeg-err";
const WORKER_ERR_THREAD: &str = "speech-recognition-worker-err";

/// A progress message: the audio that the worker finished, and the audio of the export.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(tag = "type", rename = "progress", rename_all = "camelCase")]
pub struct Progress {
    /// The seconds of the audio that the worker finished, from 0 to `total_seconds`.
    pub done_seconds: f64,
    /// The seconds of the audio of the export: its expected length.
    pub total_seconds: f64,
}

/// What the preparation reads while it reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PreparingStep {
    /// The one read of the source, which copies its audio into the work directory (ADR 112).
    ReadingAudio,
    /// The check of the audio (ADR 097).
    CheckingAudio,
}

/// A message of the preparation: how much of the audio its step read (ADR 097, ADR 112). It comes only
/// before the first [`Progress`]. The steps come in the order of [`PreparingStep`], and each one can
/// be missing.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(tag = "type", rename = "preparing", rename_all = "camelCase")]
pub struct Preparing {
    pub step: PreparingStep,
    /// The seconds of the audio that the step read, from 0 to `total_seconds`.
    pub done_seconds: f64,
    /// The seconds of the audio that the step reads, above 0.
    pub total_seconds: f64,
}

impl From<AudioCheckProgress> for Preparing {
    fn from(progress: AudioCheckProgress) -> Self {
        // Both are whole microseconds below 2^53, so an equal pair stays equal.
        let seconds = |microseconds: u64| microseconds as f64 / 1_000_000.0;
        Self {
            step: match progress.step {
                AudioReadStep::Copy => PreparingStep::ReadingAudio,
                AudioReadStep::Check => PreparingStep::CheckingAudio,
            },
            done_seconds: seconds(progress.read_us),
            total_seconds: seconds(progress.total_us),
        }
    }
}

/// The page side of a recognition: a Tauri channel in the application, a recorder in the tests.
pub trait RecognitionSink: Send + Sync {
    /// Send a message of the preparation. Return false when the page is gone.
    fn preparing(&self, preparing: &Preparing) -> bool;
    /// Send a progress message. Return false when the page is gone.
    fn progress(&self, progress: &Progress) -> bool;
    /// Send the end message.
    fn end(&self, message: &EndMessage);
}

/// Why the run of a recognition failed (ADR 011). A failure of the preparation has the code of
/// the export preparation ([`ExportErrorCode`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RunCode {
    /// No piece of the plan reads an audio stream.
    NoAudio,
    /// The worker wrote `failed` with `speechUnavailable`, `unsupportedLocale` or
    /// `assetsNotInstalled`.
    EngineUnavailable,
    /// The worker did not start.
    WorkerStartFailed,
    /// The worker failed, broke the protocol, or did not end as a recognition that worked ends.
    WorkerFailed,
    /// The worker wrote `failed` with `modelLoadFailed`.
    ModelLoadFailed,
    /// FFmpeg failed, or its audio is not the audio that the job asked for, or it is too short.
    AudioFailed,
}

/// The codes of the export preparation that the end of a recognition can carry, in the order of
/// [`ExportErrorCode`]. `types.test.ts` of the page reads this list, and the page refuses an end
/// with another code. A recognition has no destination and no copy of the audio, so the checks of
/// the output file and of the run of an export do not run for it. The code `sourceHasNoAudio` of an
/// export of only audio (ADR 109) is not in the list, because the command makes it
/// [`RunCode::NoAudio`]. The codes come from these steps:
///
/// - the directories of the application: `appDataUnavailable`, `workDirectoryUnavailable`;
/// - the check of the request and the plan: `noSegments`, `tooManySegments`, `invalidSources`,
///   `invalidSegmentCount`, `invalidSegment`, `sourcePathInvalid`, `sourceNotFound`,
///   `sourceNotFile`, `sourceFrameRateUnknown`, `sourceAudioRateUnknown`, `audioGapTooLong`,
///   `piecesOutOfOrder`, `tooManySources`;
/// - the discovery of FFmpeg, the revisions, the re-probes and the audio stream that the user
///   chose: `ffmpegPairMissing`, `sourceRevisionMismatch`, `ffprobeSpawnFailed`,
///   `ffprobeProcessFailed`, `ffprobeParseFailed`, `ffprobeTimedOut`, `sourceKindChanged`,
///   `audioStreamChanged`;
/// - the option probe of ADR 055, the probe of the graphs in front of ADR 098, and the command:
///   `ffmpegSpawnFailed`, `ffmpegProcessFailed`, `graphFileUnsupported`,
///   `audioFormatChangeUnsupported`;
/// - the helper of the preparation: `preparationTimedOut`, `commandExecutionFailed`;
/// - the starts of the pieces (`invalidSegment`, `commandExecutionFailed`), and the run
///   (`ffmpegSpawnFailed`, `commandExecutionFailed`).
///
/// [`EndMessage::failed`] gives `commandExecutionFailed` for any other code of the preparation.
pub const PREPARATION_END_CODES: [ExportErrorCode; 29] = [
    ExportErrorCode::AppDataUnavailable,
    ExportErrorCode::FfmpegPairMissing,
    ExportErrorCode::FfprobeSpawnFailed,
    ExportErrorCode::FfprobeProcessFailed,
    ExportErrorCode::FfprobeParseFailed,
    ExportErrorCode::FfprobeTimedOut,
    ExportErrorCode::PreparationTimedOut,
    ExportErrorCode::NoSegments,
    ExportErrorCode::TooManySegments,
    ExportErrorCode::InvalidSources,
    ExportErrorCode::InvalidSegmentCount,
    ExportErrorCode::InvalidSegment,
    ExportErrorCode::SourcePathInvalid,
    ExportErrorCode::SourceNotFound,
    ExportErrorCode::SourceNotFile,
    ExportErrorCode::SourceRevisionMismatch,
    ExportErrorCode::AudioStreamChanged,
    ExportErrorCode::SourceKindChanged,
    ExportErrorCode::SourceFrameRateUnknown,
    ExportErrorCode::SourceAudioRateUnknown,
    ExportErrorCode::AudioGapTooLong,
    ExportErrorCode::FfmpegSpawnFailed,
    ExportErrorCode::FfmpegProcessFailed,
    ExportErrorCode::CommandExecutionFailed,
    ExportErrorCode::WorkDirectoryUnavailable,
    ExportErrorCode::GraphFileUnsupported,
    ExportErrorCode::AudioFormatChangeUnsupported,
    ExportErrorCode::PiecesOutOfOrder,
    ExportErrorCode::TooManySources,
];

/// The detail of a failure of the preparation whose code the page does not know: the name of that
/// code, and then the detail of the failure. The failure has `commandExecutionFailed`.
#[must_use]
pub fn unlisted_code_detail(code: ExportErrorCode, detail: Option<String>) -> String {
    let name = format!("the preparation failed with the code {code:?}");
    match detail {
        Some(detail) => format!("{name}: {detail}"),
        None => name,
    }
}

/// The code of a failed recognition: a code of the export preparation, or a code of the run. Both
/// serialize as their stable name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum EndCode {
    Preparation(ExportErrorCode),
    Run(RunCode),
}

/// How a recognition ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum EndStatus {
    Finished,
    Canceled,
    Failed,
}

/// One cue on the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CueMessage {
    /// The start, in whole milliseconds from the first sample of the audio of the request. For the
    /// request of the page, that is the start of the video (ADR 091).
    pub start_ms: u64,
    /// The end, in whole milliseconds, at least 1 ms after the start.
    pub end_ms: u64,
    /// The text, not empty, with no space at either end (`make_cues`).
    pub text: String,
}

impl From<Cue> for CueMessage {
    fn from(cue: Cue) -> Self {
        Self {
            start_ms: cue.start_ms,
            end_ms: cue.end_ms,
            text: cue.text,
        }
    }
}

/// The last message of a recognition. Each field is present, with null where the status has no
/// value.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename = "end", rename_all = "camelCase")]
pub struct EndMessage {
    pub status: EndStatus,
    pub code: Option<EndCode>,
    /// The untranslated diagnostic of a failure (ADR 011).
    pub detail: Option<String>,
    /// The cues of a finished recognition, in the order of their starts.
    pub cues: Option<Vec<CueMessage>>,
    /// The start of each piece of the request in the audio of the export, in seconds, in the
    /// order of the pieces of the request.
    pub starts: Option<Vec<f64>>,
    /// The length of the audio that the job read, in seconds.
    pub length_seconds: Option<f64>,
}

impl EndMessage {
    /// A recognition that finished with `recognized`.
    #[must_use]
    pub fn finished(recognized: Recognized) -> Self {
        Self {
            status: EndStatus::Finished,
            code: None,
            detail: None,
            cues: Some(recognized.cues.into_iter().map(CueMessage::from).collect()),
            starts: Some(recognized.starts),
            length_seconds: Some(recognized.length_seconds),
        }
    }

    /// A recognition that the page or the application canceled.
    #[must_use]
    pub fn canceled() -> Self {
        Self {
            status: EndStatus::Canceled,
            code: None,
            detail: None,
            cues: None,
            starts: None,
            length_seconds: None,
        }
    }

    /// A recognition that failed with `code`. A code of the preparation that is not in
    /// [`PREPARATION_END_CODES`] is a fault of this program, which the page would refuse: the
    /// end has `commandExecutionFailed`, and the detail names that code.
    #[must_use]
    pub fn failed(code: EndCode, detail: Option<String>) -> Self {
        let (code, detail) = match code {
            EndCode::Preparation(other) if !PREPARATION_END_CODES.contains(&other) => (
                EndCode::Preparation(ExportErrorCode::CommandExecutionFailed),
                Some(unlisted_code_detail(other, detail)),
            ),
            code => (code, detail),
        };
        Self {
            status: EndStatus::Failed,
            code: Some(code),
            detail,
            cues: None,
            starts: None,
            length_seconds: None,
        }
    }
}

/// What a finished recognition gives.
#[derive(Debug, Clone, PartialEq)]
pub struct Recognized {
    pub cues: Vec<Cue>,
    /// The start of each piece, in seconds, in the order of the pieces.
    pub starts: Vec<f64>,
    /// The length of the audio that the job read, in seconds.
    pub length_seconds: f64,
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq)]
pub enum RunOutcome {
    Finished(Recognized),
    Canceled,
    Failed(EndCode, Option<String>),
}

impl RunOutcome {
    /// The end message of this outcome.
    #[must_use]
    pub fn into_end(self) -> EndMessage {
        match self {
            Self::Finished(recognized) => EndMessage::finished(recognized),
            Self::Canceled => EndMessage::canceled(),
            Self::Failed(code, detail) => EndMessage::failed(code, detail),
        }
    }
}

/// The two processes of one recognition and what the run checks.
pub struct RunRequest<'a> {
    /// The command of the audio process, which writes the audio as `pcm_f32le` in WAV at
    /// [`SAMPLE_RATE`] on its stdout. The run sets its standard streams.
    pub ffmpeg: Command,
    /// The command of the worker. The run sets its standard streams.
    pub worker: Command,
    /// The count of channels of the export, or `None` when the plan does not give it.
    pub channels: Option<u16>,
    /// The starts of the pieces, from the plan.
    pub starts: &'a PieceStarts,
}

/// What a reader thread gives to the supervisor.
enum Event {
    Pump(PumpEnd),
    Line(LineEvent),
    /// The reader of the lines read `finished` before the pump completed the audio stream: the
    /// flag [`Gauge::all_written`] was not set. The `finished` line comes next. A pump that
    /// ended at a fault of the audio, a failed read or write, or a stop never sets the flag, so
    /// a worker that read the end of its stdin then also gives this event.
    EarlyFinished,
    /// A reader thread stopped on a panic, with no result.
    Stopped(Reader),
}

/// A reader thread that gives events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reader {
    Pump,
    Lines,
}

impl Reader {
    fn name(self) -> &'static str {
        match self {
            Self::Pump => "pump",
            Self::Lines => "reader of the worker",
        }
    }
}

/// The part whose error output a failure reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Audio,
    Worker,
    /// No process: the run itself.
    Run,
}

/// What the supervisor decided.
#[derive(Debug)]
enum Verdict {
    Finished,
    Failed {
        side: Side,
        code: EndCode,
        reason: String,
    },
}

fn failed(side: Side, code: RunCode, reason: impl Into<String>) -> Option<Verdict> {
    Some(Verdict::Failed {
        side,
        code: EndCode::Run(code),
        reason: reason.into(),
    })
}

/// The reason of reads of the pump that waited [`READER_WAIT`] in all after the exit of FFmpeg.
const OUTPUT_STAYED_OPEN: &str = "the output of ffmpeg stayed open after its exit";

/// What the supervisor knows of the run.
struct Watch<'a> {
    starts: &'a PieceStarts,
    pump: Option<(PumpEnd, Instant)>,
    /// The last event of the reader of the lines: `Ended`, `Invalid` or `ReadFailed`.
    lines: Option<(LineEvent, Instant)>,
    /// The last line of the worker: `finished` or `failed`.
    last: Option<(WorkerLine, Instant)>,
    segments: Vec<Segment>,
    ffmpeg_exit: Option<(Polled, Instant)>,
    worker_exit: Option<(Polled, Instant)>,
    /// The reader of the lines read `finished` before the pump completed the audio stream.
    finished_early: bool,
    stopped: Option<Reader>,
}

impl Watch<'_> {
    fn take(&mut self, event: Event, now: Instant) {
        match event {
            Event::Pump(end) => self.pump = Some((end, now)),
            Event::Line(LineEvent::Line(WorkerLine::Segment(segment))) => {
                self.segments.push(segment);
            }
            // The supervisor reads the progress as it comes ([`run`]).
            Event::Line(LineEvent::Line(WorkerLine::Progress(_))) => {}
            Event::Line(LineEvent::Line(last)) => self.last = Some((last, now)),
            Event::Line(end) => self.lines = Some((end, now)),
            Event::EarlyFinished => self.finished_early = true,
            Event::Stopped(which) => self.stopped = Some(which),
        }
    }

    /// The deadline of the wait for the pump in a cleanup that starts at `cleanup`:
    /// [`READER_WAIT`] after the earliest start of a wait of the verdict for the pump, or after
    /// `cleanup` when no such wait started. The verdict waits for the pump from the exit of the
    /// worker (rule 5) and from a failed exit of FFmpeg (rule 4). It also gives the reads of the
    /// pump after the exit of FFmpeg [`READER_WAIT`] in all (rule 4), so the cleanup gives them
    /// only the rest of that time.
    fn pump_deadline(&self, cleanup: Instant, gauge: &Gauge) -> Instant {
        let ffmpeg_failed = match &self.ffmpeg_exit {
            Some((Polled::Exited(status), _)) if status.success() => None,
            Some((_, at)) => Some(*at),
            None => None,
        };
        let started = [self.worker_exit.as_ref().map(|(_, at)| *at), ffmpeg_failed]
            .into_iter()
            .flatten()
            .fold(cleanup, Instant::min);
        let reads = cleanup + READER_WAIT.saturating_sub(gauge.waited_after_exit(cleanup));
        (started + READER_WAIT).min(reads)
    }

    /// The deadline of the wait for the end of the output of the worker in a cleanup that starts
    /// at `cleanup`: [`READER_WAIT`] after the exit of the worker, at which the verdict began
    /// that wait (rule 5), or after `cleanup` when the worker did not exit.
    fn lines_deadline(&self, cleanup: Instant) -> Instant {
        self.worker_exit
            .as_ref()
            .map_or(cleanup, |(_, at)| (*at).min(cleanup))
            + READER_WAIT
    }

    /// The frames of a pump that read the whole stream.
    fn frames(&self) -> Option<u64> {
        match self.pump {
            Some((PumpEnd::Done { frames }, _)) => Some(frames),
            _ => None,
        }
    }

    /// The verdict of the run at `now`, or `None` while it goes on. The first rule that matches
    /// decides:
    ///
    /// 1. A reader thread that stopped with no result is `commandExecutionFailed`.
    /// 2. A line that breaks the protocol (condition 5) is `workerFailed`.
    /// 3. A `failed` line of the worker gives the code of [`worker_code`].
    /// 4. The audio (conditions 1 to 3), all `audioFailed`:
    ///    - a WAV of another format, a sample that is not finite, or a partial frame, with the
    ///      fault of the pump alone: the pump stopped reading there, so a later exit of FFmpeg
    ///      on the closed pipe (`SIGPIPE`) says nothing about the audio;
    ///    - a read that failed, with the status of FFmpeg when the supervisor saw its exit, also
    ///      an exit with 0;
    ///    - after the pump read the whole stream: FFmpeg that exited with another status than 0,
    ///      whose status cannot be read, or that did not exit within [`EXIT_WAIT`]; reads of the
    ///      pump that waited [`READER_WAIT`] in all after the exit of FFmpeg, also when the last
    ///      of them then saw the end of the stream; and then audio shorter than the minimum of
    ///      [`PieceStarts::check_length`];
    ///    - before the pump ended: FFmpeg that exited with a failure [`READER_WAIT`] ago, or reads
    ///      of the pump that waited [`READER_WAIT`] in all after the exit of FFmpeg, on a pipe
    ///      that a child of FFmpeg holds open. The time of the writes of the pump to the worker
    ///      does not count.
    ///
    ///    A pump that stopped at a failed write to the worker closed the stdout of FFmpeg, so the
    ///    exit of FFmpeg then says nothing, and rule 5 decides.
    /// 5. The worker (condition 4), all `workerFailed`: its output cannot be read; the reader of
    ///    the lines read `finished` before the pump completed the audio stream, and the pump then
    ///    completed it; it exited, and its output stayed open [`READER_WAIT`] after; its output
    ///    ended, and it exited with another status than 0, or with 0 and no `finished`, or before
    ///    the pump closed its stdin ([`READER_WAIT`] after its exit, at once when the pump
    ///    stopped at a failed write, and at once when the pump completed the audio stream and
    ///    found the worker ended, [`Gauge::worker_ended_before_close`]); or it did not exit
    ///    within [`EXIT_WAIT`] after its output ended, after `finished`, or after the pump failed
    ///    to write to it.
    ///
    ///    A pump that ended at a fault of the audio closed the stdin of the worker before the end
    ///    of the audio, so a worker that reads that end and writes `finished` is not at fault:
    ///    rule 4 names the audio first.
    /// 6. When FFmpeg and the worker exited with 0, the pump read the whole stream, the output of
    ///    the worker ended after `finished`, and the audio is long enough, the run finished.
    #[allow(clippy::too_many_lines)]
    fn verdict(&self, now: Instant, gauge: &Gauge) -> Option<Verdict> {
        let since = |at: Instant| now.saturating_duration_since(at);
        // 1.
        if let Some(reader) = self.stopped {
            return Some(Verdict::Failed {
                side: Side::Run,
                code: EndCode::Preparation(ExportErrorCode::CommandExecutionFailed),
                reason: format!(
                    "the {} of the recognition stopped with no result",
                    reader.name()
                ),
            });
        }
        // 2.
        if let Some((LineEvent::Invalid(fault), _)) = &self.lines {
            return failed(Side::Worker, RunCode::WorkerFailed, fault.clone());
        }
        // 3.
        if let Some((WorkerLine::Failed { code, detail }, _)) = &self.last {
            return failed(
                Side::Worker,
                worker_code(code),
                format!(
                    "the worker failed with {}: {}",
                    bounded(code, MAX_WORKER_TEXT),
                    bounded(detail, MAX_WORKER_TEXT)
                ),
            );
        }
        // 4.
        let ffmpeg_status = |verb: &str| -> Option<String> {
            match &self.ffmpeg_exit {
                Some((Polled::Exited(status), _)) if !status.success() => {
                    Some(format!("ffmpeg {verb} with {status}"))
                }
                Some((Polled::Gone, _)) => Some("the status of ffmpeg is lost".to_owned()),
                Some((Polled::Unknown(error), _)) => {
                    Some(format!("the status of ffmpeg cannot be read: {error}"))
                }
                _ => None,
            }
        };
        match &self.pump {
            Some((PumpEnd::Invalid(fault), _)) => {
                return failed(Side::Audio, RunCode::AudioFailed, fault.clone());
            }
            Some((PumpEnd::ReadFailed(fault), _)) => {
                // Each status that the supervisor knows, also an exit with 0.
                let status = match &self.ffmpeg_exit {
                    Some((Polled::Exited(status), _)) => {
                        Some(format!("ffmpeg ended with {status}"))
                    }
                    _ => ffmpeg_status("ended"),
                };
                let reason = match status {
                    Some(status) => format!("{fault}; {status}"),
                    None => fault.clone(),
                };
                return failed(Side::Audio, RunCode::AudioFailed, reason);
            }
            Some((PumpEnd::Done { frames }, ended_at)) => {
                if let Some(status) = ffmpeg_status("ended") {
                    return failed(Side::Audio, RunCode::AudioFailed, status);
                }
                // The last read can pass the bound between two polls and then see the end of the
                // stream. The pump reads no more, so the time is final here.
                if gauge.waited_after_exit(now) >= READER_WAIT {
                    return failed(Side::Audio, RunCode::AudioFailed, OUTPUT_STAYED_OPEN);
                }
                if self.ffmpeg_exit.is_none() {
                    if since(*ended_at) >= EXIT_WAIT {
                        return failed(
                            Side::Audio,
                            RunCode::AudioFailed,
                            "ffmpeg did not exit after its output ended",
                        );
                    }
                } else {
                    // After the status of FFmpeg, so that a failure of FFmpeg, which also ends
                    // its audio early, is named first.
                    let length = audio_length(*frames, SAMPLE_RATE);
                    match length.map(|length| self.starts.check_length(length)) {
                        Some(Ok(())) => {}
                        Some(Err(short)) => {
                            return failed(Side::Audio, RunCode::AudioFailed, short.to_string())
                        }
                        None => {
                            return failed(
                                Side::Audio,
                                RunCode::AudioFailed,
                                format!("the audio of {frames} samples has no length"),
                            )
                        }
                    }
                }
            }
            Some((PumpEnd::WriteFailed(_) | PumpEnd::Stopped, _)) => {}
            None => {
                if let Some((_, exited_at)) = &self.ffmpeg_exit {
                    if since(*exited_at) >= READER_WAIT {
                        if let Some(status) = ffmpeg_status("exited") {
                            return failed(Side::Audio, RunCode::AudioFailed, status);
                        }
                    }
                    if gauge.waited_after_exit(now) >= READER_WAIT {
                        return failed(Side::Audio, RunCode::AudioFailed, OUTPUT_STAYED_OPEN);
                    }
                }
            }
        }
        // 5.
        if let Some((LineEvent::ReadFailed(error), _)) = &self.lines {
            return failed(Side::Worker, RunCode::WorkerFailed, error.clone());
        }
        // Only after a pump that completed the audio stream: after a fault of the audio, the
        // pump closed the stdin of the worker without the flag, and rule 4 decided.
        if self.finished_early && matches!(self.pump, Some((PumpEnd::Done { .. }, _))) {
            return failed(
                Side::Worker,
                RunCode::WorkerFailed,
                "the worker wrote finished before the audio of FFmpeg ended",
            );
        }
        let finished = matches!(self.last, Some((WorkerLine::Finished, _)));
        match &self.worker_exit {
            Some((exit, exited_at)) => {
                if self.lines.is_none() {
                    if since(*exited_at) >= READER_WAIT {
                        return failed(
                            Side::Worker,
                            RunCode::WorkerFailed,
                            "the output of the worker stayed open after its exit",
                        );
                    }
                    return None;
                }
                match exit {
                    Polled::Exited(status) if status.success() => {}
                    Polled::Exited(status) => {
                        return failed(
                            Side::Worker,
                            RunCode::WorkerFailed,
                            format!("the worker exited with {status} and wrote no failed line"),
                        )
                    }
                    Polled::Gone => {
                        return failed(
                            Side::Worker,
                            RunCode::WorkerFailed,
                            "the status of the worker is lost",
                        )
                    }
                    Polled::Unknown(error) => {
                        return failed(
                            Side::Worker,
                            RunCode::WorkerFailed,
                            format!("the status of the worker cannot be read: {error}"),
                        )
                    }
                    Polled::Running => return None,
                }
                if !finished {
                    return failed(
                        Side::Worker,
                        RunCode::WorkerFailed,
                        "the worker exited with 0 and wrote no finished line",
                    );
                }
                match &self.pump {
                    // The pump saw the worker ended before it closed the stdin of the worker.
                    // After the checks of the exit above, so that a status other than 0 is named.
                    Some((PumpEnd::Done { .. }, _)) if gauge.worker_ended_before_close() => {
                        return failed(
                            Side::Worker,
                            RunCode::WorkerFailed,
                            "the worker exited before the audio of FFmpeg ended",
                        )
                    }
                    Some((PumpEnd::Done { .. }, _)) => {}
                    Some((PumpEnd::WriteFailed(error), _)) => {
                        return failed(
                            Side::Worker,
                            RunCode::WorkerFailed,
                            format!("the worker ended before it read all of the audio: {error}"),
                        )
                    }
                    _ if since(*exited_at) >= READER_WAIT => {
                        return failed(
                            Side::Worker,
                            RunCode::WorkerFailed,
                            "the worker ended before it read all of the audio",
                        )
                    }
                    _ => return None,
                }
            }
            None => {
                let overdue = |at: Option<Instant>| at.is_some_and(|at| since(at) >= EXIT_WAIT);
                let reason = if overdue(self.lines.as_ref().map(|(_, at)| *at)) {
                    Some("the worker did not exit after its output ended".to_owned())
                } else if finished && overdue(self.last.as_ref().map(|(_, at)| *at)) {
                    Some("the worker did not exit after its last line".to_owned())
                } else {
                    match &self.pump {
                        Some((PumpEnd::WriteFailed(error), at)) if since(*at) >= EXIT_WAIT => {
                            Some(format!(
                                "the worker stopped reading the audio and did not exit: {error}"
                            ))
                        }
                        _ => None,
                    }
                };
                return reason
                    .and_then(|reason| failed(Side::Worker, RunCode::WorkerFailed, reason));
            }
        }
        // 6.
        let ffmpeg_ended_well = matches!(
            self.ffmpeg_exit,
            Some((Polled::Exited(status), _)) if status.success()
        );
        (ffmpeg_ended_well && self.frames().is_some()).then_some(Verdict::Finished)
    }
}

/// The run code of a `failed` line with `code` (see the module doc of
/// `commands::speech_recognition`): `modelLoadFailed` keeps its name, the two codes of the Apple
/// worker that say that the engine cannot run are `engineUnavailable`, and every other code,
/// known or not, is `workerFailed`.
#[must_use]
pub fn worker_code(code: &str) -> RunCode {
    match code {
        "modelLoadFailed" => RunCode::ModelLoadFailed,
        "speechUnavailable" | "unsupportedLocale" | "assetsNotInstalled" => {
            RunCode::EngineUnavailable
        }
        _ => RunCode::WorkerFailed,
    }
}

/// `reason`, with the end of the error output of the process when it has one (ADR 011).
fn with_stderr(reason: String, stderr: &str) -> String {
    let tail = stderr.trim();
    if tail.is_empty() {
        reason
    } else {
        format!("{reason}\n{tail}")
    }
}

/// Give `take` the event `first`, and then each event of `received` that is there now: at most
/// [`MAX_DRAIN`] events in all, `first` included. Give the count.
fn drain(first: Event, received: &mpsc::Receiver<Event>, take: &mut dyn FnMut(Event)) -> usize {
    take(first);
    let mut count = 1;
    while count < MAX_DRAIN {
        let Ok(event) = received.try_recv() else {
            break;
        };
        take(event);
        count += 1;
    }
    count
}

/// Start `body` on a thread named `name` with `hooks`, and give the error of a refusal as text.
fn start(hooks: &Hooks, name: &str, body: Box<dyn FnOnce() + Send>) -> Result<(), String> {
    (hooks.start_thread)(name, body)
        .map_err(|error| format!("the thread {name} did not start: {error}"))
}

/// Run the two processes of one recognition, and give how the run ended (see the module doc).
///
/// `handle` adopts each process, so a cancel and the exit of the application kill it. A guard
/// kills and reaps each process on every path out of this function, a panic included, and a
/// process that a kill does not end goes to a thread that reaps it, or to `unreaped` when the
/// system refuses that thread.
#[allow(clippy::too_many_lines)]
pub fn run(
    handle: &JobHandle,
    request: RunRequest<'_>,
    hooks: &Arc<Hooks>,
    unreaped: &Unreaped,
    sink: &dyn RecognitionSink,
) -> RunOutcome {
    let RunRequest {
        ffmpeg: mut ffmpeg_command,
        worker: mut worker_command,
        channels,
        starts,
    } = request;
    if handle.is_canceled() {
        return RunOutcome::Canceled;
    }
    // The worker first, so a worker that cannot start costs no run of FFmpeg.
    let spawned = (hooks.spawn)(
        worker_command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    );
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => {
            return RunOutcome::Failed(
                EndCode::Run(RunCode::WorkerStartFailed),
                Some(format!("the worker did not start: {error}")),
            )
        }
    };
    let (Some(worker_in), Some(worker_out), Some(worker_err)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        unreachable!("the three streams of the worker were requested as piped");
    };
    let mut worker = Supervised::adopt(child, handle, hooks, unreaped);
    // A cancel that came while the worker started: FFmpeg does not start, and the guard of the
    // worker kills it and reaps it.
    if handle.is_canceled() {
        return RunOutcome::Canceled;
    }
    let spawned = (hooks.spawn)(
        ffmpeg_command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    );
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => {
            // The guard of the worker kills it and reaps it.
            return RunOutcome::Failed(
                EndCode::Preparation(ExportErrorCode::FfmpegSpawnFailed),
                Some(format!("ffmpeg did not start: {error}")),
            );
        }
    };
    let (Some(ffmpeg_out), Some(ffmpeg_err)) = (child.stdout.take(), child.stderr.take()) else {
        unreachable!("the stdout and the stderr of ffmpeg were requested as piped");
    };
    let mut ffmpeg = Supervised::adopt(child, handle, hooks, unreaped);

    let ffmpeg_tail = Arc::new(Tail::default());
    let worker_tail = Arc::new(Tail::default());
    let stop = Arc::new(AtomicBool::new(false));
    let gauge = Arc::new(Gauge::default());
    let (events, received) = mpsc::channel::<Event>();
    let started = (|| {
        let tail = Arc::clone(&worker_tail);
        start(
            hooks,
            WORKER_ERR_THREAD,
            Box::new(move || tail.read(worker_err)),
        )?;
        let tail = Arc::clone(&ffmpeg_tail);
        start(
            hooks,
            FFMPEG_ERR_THREAD,
            Box::new(move || tail.read(ffmpeg_err)),
        )?;
        let sender = events.clone();
        let lines_gauge = Arc::clone(&gauge);
        start(
            hooks,
            LINES_THREAD,
            Box::new(move || {
                let read = catch_unwind(AssertUnwindSafe(|| {
                    read_lines(worker_out, &mut |event| {
                        // The flag is read after the line was read. `pump` says why a worker
                        // that read the end of its stdin after a pump that completed the audio
                        // stream always finds the flag set.
                        if matches!(event, LineEvent::Line(WorkerLine::Finished))
                            && !lines_gauge.all_written()
                        {
                            let _ = sender.send(Event::EarlyFinished);
                        }
                        sender.send(Event::Line(event)).is_ok()
                    });
                }));
                if read.is_err() {
                    let _ = sender.send(Event::Stopped(Reader::Lines));
                }
            }),
        )?;
        let sender = events.clone();
        let stop = Arc::clone(&stop);
        let pump_gauge = Arc::clone(&gauge);
        let probe = worker.probe();
        start(
            hooks,
            PUMP_THREAD,
            Box::new(move || {
                let end = catch_unwind(AssertUnwindSafe(|| {
                    pump(ffmpeg_out, worker_in, channels, &stop, &pump_gauge, || {
                        probe.ended()
                    })
                }));
                let _ = sender.send(match end {
                    Ok(end) => Event::Pump(end),
                    Err(_) => Event::Stopped(Reader::Pump),
                });
            }),
        )
    })();
    if let Err(error) = started {
        // A thread did not start, so the run cannot go on, and the processes must not run on: the
        // guards end them. The threads before the refused one started, and they can read their
        // pipes until the processes end. The refused thread dropped the pipes that it would use.
        return RunOutcome::Failed(
            EndCode::Preparation(ExportErrorCode::CommandExecutionFailed),
            Some(error),
        );
    }

    let total_seconds = starts.expected_length().to_f64().max(0.0);
    let mut watch = Watch {
        starts,
        pump: None,
        lines: None,
        last: None,
        segments: Vec::new(),
        ffmpeg_exit: None,
        worker_exit: None,
        finished_early: false,
        stopped: None,
    };
    let mut progress: Option<f64> = None;
    let mut progress_sent: Option<Instant> = None;
    let verdict = loop {
        let first = received.recv_timeout(POLL);
        let received_at = Instant::now();
        let mut take = |event: Event| {
            if let Event::Line(LineEvent::Line(WorkerLine::Progress(seconds))) = &event {
                progress = Some(*seconds);
            }
            watch.take(event, received_at);
        };
        match first {
            Ok(event) => {
                drain(event, &received, &mut take);
            }
            Err(RecvTimeoutError::Timeout) => {}
            // `events` stays here, so the channel never disconnects.
            Err(RecvTimeoutError::Disconnected) => {
                unreachable!("the supervisor holds a sender of the channel")
            }
        }
        if handle.is_canceled() {
            break None;
        }
        if let Some(seconds) = progress {
            // A fresh time against the time after the last send, so two messages are never less
            // than `PROGRESS_INTERVAL` apart, also when a send takes time.
            if progress_sent.is_none_or(|sent| sent.elapsed() >= PROGRESS_INTERVAL) {
                progress = None;
                let message = Progress {
                    done_seconds: seconds.clamp(0.0, total_seconds),
                    total_seconds,
                };
                // A page that is gone cancels the job.
                if !sink.progress(&message) {
                    handle.signal();
                    break None;
                }
                progress_sent = Some(Instant::now());
            }
        }
        // The polls and the verdict at a fresh time, after the work above.
        let now = Instant::now();
        if watch.ffmpeg_exit.is_none() {
            match ffmpeg.poll() {
                Polled::Running => {}
                exit => {
                    gauge.ffmpeg_exited(now);
                    watch.ffmpeg_exit = Some((exit, now));
                }
            }
        }
        if watch.worker_exit.is_none() {
            match worker.poll() {
                Polled::Running => {}
                exit => watch.worker_exit = Some((exit, now)),
            }
        }
        if let Some(verdict) = watch.verdict(now, &gauge) {
            break Some(verdict);
        }
    };

    let (side, code, reason) = match verdict {
        Some(Verdict::Finished) => {
            let cues = make_cues(&watch.segments);
            // Rule 6 of `make_cues` can end a cue after the cap: a cue with n cues before it by
            // n + 1 ms at most. The page cannot read such a time. The run fails, so the page
            // keeps its last result.
            match cues.iter().map(|cue| cue.end_ms).max() {
                Some(end) if end > MAX_TIME_MS => (
                    Some(Side::Worker),
                    EndCode::Run(RunCode::WorkerFailed),
                    format!(
                        "a time of the worker is too large: a cue ends at {end} ms, after \
                         {MAX_TIME_MS} ms"
                    ),
                ),
                _ => {
                    let frames = watch.frames().unwrap_or_default();
                    let length_seconds =
                        audio_length(frames, SAMPLE_RATE).map_or(0.0, |length| length.to_f64());
                    return RunOutcome::Finished(Recognized {
                        cues,
                        starts: starts.start_seconds(),
                        length_seconds,
                    });
                }
            }
        }
        Some(Verdict::Failed { side, code, reason }) => (Some(side), code, reason),
        None => (
            None,
            EndCode::Preparation(ExportErrorCode::Canceled),
            String::new(),
        ),
    };
    // A cancel or a failure: both processes stop, and each reader thread gets at most
    // `READER_WAIT`. A wait that the verdict started keeps its deadline, so a pipe that stays open
    // holds the slot and the lock for one `READER_WAIT` and not two. A failure also waits, from
    // now, for the end of the error output of the process that it reports. The cleanup reads the
    // cancel flag at each turn, and a cancel ends that wait at once.
    stop.store(true, Ordering::SeqCst);
    ffmpeg.kill();
    worker.kill();
    let cleanup = Instant::now();
    let pump_deadline = watch.pump_deadline(cleanup, &gauge);
    let lines_deadline = watch.lines_deadline(cleanup);
    let tail_deadline = cleanup + READER_WAIT;
    let mut pump_ended = watch.pump.is_some();
    let mut lines_ended = watch.lines.is_some();
    loop {
        let now = Instant::now();
        // A thread that reads or writes a pipe that stays open stays behind after its deadline.
        let pump_done = pump_ended || now >= pump_deadline;
        let lines_done = lines_ended || now >= lines_deadline;
        let tail_done = now >= tail_deadline
            || handle.is_canceled()
            || match side {
                Some(Side::Audio) => ffmpeg_tail.ended(),
                Some(Side::Worker) => worker_tail.ended(),
                Some(Side::Run) | None => true,
            };
        if pump_done && lines_done && tail_done {
            break;
        }
        let next = [
            (!pump_done).then_some(pump_deadline),
            (!lines_done).then_some(lines_deadline),
            (!tail_done).then_some(tail_deadline),
        ]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(now);
        match received.recv_timeout(next.saturating_duration_since(now).min(POLL)) {
            Ok(Event::Pump(_) | Event::Stopped(Reader::Pump)) => pump_ended = true,
            Ok(Event::Line(LineEvent::Line(_)) | Event::EarlyFinished) => {}
            Ok(Event::Line(_) | Event::Stopped(Reader::Lines)) => lines_ended = true,
            Err(_) => {}
        }
    }
    match side {
        None => RunOutcome::Canceled,
        Some(side) => {
            let stderr = match side {
                Side::Audio => ffmpeg_tail.text(),
                Side::Worker => worker_tail.text(),
                Side::Run => String::new(),
            };
            if handle.is_canceled() {
                return RunOutcome::Canceled;
            }
            RunOutcome::Failed(code, Some(with_stderr(reason, &stderr)))
        }
    }
}

/// The status of a process that exited with `code`, for a test of [`Watch::verdict`].
#[cfg(test)]
fn exited(code: i32) -> std::process::ExitStatus {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        std::process::ExitStatus::from_raw(code << 8)
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::ExitStatusExt;
        std::process::ExitStatus::from_raw(code as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::speech::recognition::starts::{ExportTiming, PieceTiming};
    use crate::time::Rational;

    /// The starts of one piece of `seconds` of audio at 16000 Hz and 25 frames per second.
    pub(super) fn starts_of(seconds: i64) -> PieceStarts {
        PieceStarts::compute(&ExportTiming {
            pieces: vec![PieceTiming {
                audio_ticks: seconds * 16_000,
                tick_rate: 16_000,
                frames: u64::try_from(seconds * 25).unwrap(),
            }],
            frame_rate: Rational::new(25, 1),
            output_sample_rate: 16_000,
        })
        .unwrap()
    }

    fn watch(starts: &PieceStarts) -> Watch<'_> {
        Watch {
            starts,
            pump: None,
            lines: None,
            last: None,
            segments: Vec::new(),
            ffmpeg_exit: None,
            worker_exit: None,
            finished_early: false,
            stopped: None,
        }
    }

    /// A watch of a run that worked: 2 s of audio, both processes exited with 0.
    fn worked(starts: &PieceStarts, at: Instant) -> Watch<'_> {
        let mut watch = watch(starts);
        watch.pump = Some((PumpEnd::Done { frames: 32_000 }, at));
        watch.lines = Some((LineEvent::Ended, at));
        watch.last = Some((WorkerLine::Finished, at));
        watch.ffmpeg_exit = Some((Polled::Exited(exited(0)), at));
        watch.worker_exit = Some((Polled::Exited(exited(0)), at));
        watch
    }

    fn code_of(verdict: Option<Verdict>) -> Option<EndCode> {
        match verdict {
            Some(Verdict::Failed { code, .. }) => Some(code),
            Some(Verdict::Finished) => None,
            None => panic!("no verdict"),
        }
    }

    fn reason_of(verdict: Option<Verdict>) -> String {
        match verdict {
            Some(Verdict::Failed { reason, .. }) => reason,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_five_conditions_together_finish_the_run() {
        let starts = starts_of(2);
        let now = Instant::now();
        let gauge = Gauge::default();
        assert!(matches!(
            worked(&starts, now).verdict(now, &gauge),
            Some(Verdict::Finished)
        ));
        // Each part that is missing holds the verdict back.
        for missing in 0..5 {
            let mut watch = worked(&starts, now);
            match missing {
                0 => watch.pump = None,
                1 => watch.lines = None,
                2 => watch.ffmpeg_exit = None,
                3 => watch.worker_exit = None,
                _ => watch.last = None,
            }
            let verdict = watch.verdict(now, &gauge);
            assert!(
                !matches!(verdict, Some(Verdict::Finished)),
                "{missing}: {verdict:?}"
            );
        }
    }

    #[test]
    fn each_condition_that_is_false_fails_the_run_with_its_code() {
        let starts = starts_of(2);
        let now = Instant::now();
        let gauge = Gauge::default();
        let audio = EndCode::Run(RunCode::AudioFailed);
        let worker = EndCode::Run(RunCode::WorkerFailed);

        // 1. FFmpeg exits with another status.
        let mut watch = worked(&starts, now);
        watch.ffmpeg_exit = Some((Polled::Exited(exited(1)), now));
        assert_eq!(code_of(watch.verdict(now, &gauge)), Some(audio));

        // 2. The WAV is not complete or not of the format.
        let mut watch = worked(&starts, now);
        watch.pump = Some((PumpEnd::Invalid("partial".to_owned()), now));
        assert_eq!(code_of(watch.verdict(now, &gauge)), Some(audio));

        // 3. The audio is short: 1.8 s of 2 s, more than 100 ms less.
        let mut watch = worked(&starts, now);
        watch.pump = Some((PumpEnd::Done { frames: 28_800 }, now));
        assert_eq!(code_of(watch.verdict(now, &gauge)), Some(audio));
        // 1.9 s passes.
        watch.pump = Some((PumpEnd::Done { frames: 30_400 }, now));
        assert!(matches!(
            watch.verdict(now, &gauge),
            Some(Verdict::Finished)
        ));

        // 4. The worker exits with 0 and no finished, or with 1 after finished.
        let mut watch = worked(&starts, now);
        watch.last = None;
        assert_eq!(code_of(watch.verdict(now, &gauge)), Some(worker));
        let mut watch = worked(&starts, now);
        watch.worker_exit = Some((Polled::Exited(exited(1)), now));
        assert_eq!(code_of(watch.verdict(now, &gauge)), Some(worker));

        // 5. A line that breaks the protocol.
        let mut watch = worked(&starts, now);
        watch.lines = Some((LineEvent::Invalid("not json".to_owned()), now));
        assert_eq!(code_of(watch.verdict(now, &gauge)), Some(worker));
    }

    #[test]
    fn a_failed_line_gives_the_code_of_the_decisions() {
        let starts = starts_of(2);
        let now = Instant::now();
        for (code, expected) in [
            ("modelLoadFailed", RunCode::ModelLoadFailed),
            ("speechUnavailable", RunCode::EngineUnavailable),
            ("unsupportedLocale", RunCode::EngineUnavailable),
            ("assetsNotInstalled", RunCode::EngineUnavailable),
            ("assetInstallFailed", RunCode::WorkerFailed),
            ("recognitionFailed", RunCode::WorkerFailed),
            ("invalidAudio", RunCode::WorkerFailed),
            ("readFailed", RunCode::WorkerFailed),
            ("invalidArguments", RunCode::WorkerFailed),
            ("stdoutSetupFailed", RunCode::WorkerFailed),
            ("vadFailed", RunCode::WorkerFailed),
            ("unsupportedTarget", RunCode::WorkerFailed),
            ("somethingNew", RunCode::WorkerFailed),
        ] {
            let mut watch = watch(&starts);
            watch.last = Some((
                WorkerLine::Failed {
                    code: code.to_owned(),
                    detail: "why".to_owned(),
                },
                now,
            ));
            let verdict = watch.verdict(now, &Gauge::default());
            match verdict {
                Some(Verdict::Failed {
                    side,
                    code: actual,
                    reason,
                }) => {
                    assert_eq!(side, Side::Worker);
                    assert_eq!(actual, EndCode::Run(expected), "{code}");
                    assert_eq!(reason, format!("the worker failed with {code}: why"));
                }
                other => panic!("{code}: {other:?}"),
            }
        }
        // The code and the detail of the worker are bounded.
        let mut watch = watch(&starts);
        watch.last = Some((
            WorkerLine::Failed {
                code: "c".repeat(5000),
                detail: "é".repeat(5000),
            },
            now,
        ));
        let reason = reason_of(watch.verdict(now, &Gauge::default()));
        assert!(reason.len() <= 2 * MAX_WORKER_TEXT + 40, "{}", reason.len());
        assert!(reason.ends_with('…'));
    }

    #[test]
    fn a_line_that_breaks_the_protocol_comes_before_a_failed_line_and_the_audio() {
        let starts = starts_of(2);
        let now = Instant::now();
        let mut watch = worked(&starts, now);
        watch.last = Some((
            WorkerLine::Failed {
                code: "modelLoadFailed".to_owned(),
                detail: String::new(),
            },
            now,
        ));
        watch.pump = Some((PumpEnd::Invalid("x".to_owned()), now));
        assert_eq!(
            code_of(watch.verdict(now, &Gauge::default())),
            Some(EndCode::Run(RunCode::ModelLoadFailed))
        );
        watch.lines = Some((LineEvent::Invalid("bad".to_owned()), now));
        assert_eq!(reason_of(watch.verdict(now, &Gauge::default())), "bad");
    }

    #[test]
    fn the_exit_of_ffmpeg_after_a_failed_write_says_nothing() {
        // The worker died, the pump failed to write and closed the stdout of FFmpeg, which then
        // failed: the worker is the cause.
        let starts = starts_of(2);
        let now = Instant::now();
        let mut watch = watch(&starts);
        watch.pump = Some((PumpEnd::WriteFailed("broken pipe".to_owned()), now));
        watch.ffmpeg_exit = Some((Polled::Exited(exited(1)), now));
        assert!(watch.verdict(now, &Gauge::default()).is_none());
        watch.worker_exit = Some((Polled::Exited(exited(9)), now));
        watch.lines = Some((LineEvent::Ended, now));
        assert_eq!(
            code_of(watch.verdict(now, &Gauge::default())),
            Some(EndCode::Run(RunCode::WorkerFailed))
        );
        // A worker that stopped reading and does not exit fails after the wait.
        let mut watch = super::tests::watch(&starts);
        watch.pump = Some((PumpEnd::WriteFailed("broken pipe".to_owned()), now));
        assert!(watch
            .verdict(now + EXIT_WAIT / 2, &Gauge::default())
            .is_none());
        assert_eq!(
            code_of(watch.verdict(now + EXIT_WAIT, &Gauge::default())),
            Some(EndCode::Run(RunCode::WorkerFailed))
        );
    }

    #[test]
    fn a_code_of_the_preparation_outside_the_list_ends_as_command_execution_failed() {
        let listed = EndMessage::failed(
            EndCode::Preparation(ExportErrorCode::SourceNotFound),
            Some("x".to_owned()),
        );
        assert_eq!(
            listed.code,
            Some(EndCode::Preparation(ExportErrorCode::SourceNotFound))
        );
        assert_eq!(listed.detail.as_deref(), Some("x"));
        let other = EndMessage::failed(
            EndCode::Preparation(ExportErrorCode::OutputReadOnly),
            Some("x".to_owned()),
        );
        assert_eq!(
            other.code,
            Some(EndCode::Preparation(
                ExportErrorCode::CommandExecutionFailed
            ))
        );
        assert_eq!(
            other.detail.as_deref(),
            Some("the preparation failed with the code OutputReadOnly: x")
        );
        let run = EndMessage::failed(EndCode::Run(RunCode::AudioFailed), None);
        assert_eq!(run.code, Some(EndCode::Run(RunCode::AudioFailed)));
        // A canceled recognition has its own status, never the code.
        assert!(!PREPARATION_END_CODES.contains(&ExportErrorCode::Canceled));
        for (index, code) in PREPARATION_END_CODES.iter().enumerate() {
            assert!(
                !PREPARATION_END_CODES[index + 1..].contains(code),
                "{code:?}"
            );
        }
    }

    #[test]
    fn one_drain_takes_at_most_its_bound_with_the_first_event_and_leaves_the_rest() {
        let (events, received) = mpsc::channel();
        for _ in 0..MAX_DRAIN + 44 {
            events.send(Event::Stopped(Reader::Lines)).unwrap();
        }
        let first = || received.try_recv().unwrap();
        let mut taken = 0;
        assert_eq!(drain(first(), &received, &mut |_| taken += 1), MAX_DRAIN);
        assert_eq!(taken, MAX_DRAIN);
        assert_eq!(drain(first(), &received, &mut |_| {}), 44);
        assert!(received.try_recv().is_err());
    }

    #[test]
    fn the_cleanup_keeps_the_deadline_of_a_wait_that_the_verdict_started() {
        let starts = starts_of(2);
        let ms = Duration::from_millis;
        let at = Instant::now();
        let cleanup = at + Duration::from_secs(1);
        let fresh = cleanup + READER_WAIT;
        let gauge = Gauge::default();
        let mut audio = watch(&starts);
        assert_eq!(audio.pump_deadline(cleanup, &gauge), fresh);
        assert_eq!(audio.lines_deadline(cleanup), fresh);
        // FFmpeg that exited with 0 starts no wait for the pump.
        audio.ffmpeg_exit = Some((Polled::Exited(exited(0)), at));
        gauge.ffmpeg_exited(at);
        assert_eq!(audio.pump_deadline(cleanup, &gauge), fresh);
        // The reads after that exit used 300 ms of their time, and then 100 ms more in the read
        // that waits at the cleanup. The time between them does not count.
        gauge.begin_read(at + ms(200));
        gauge.end_read(at + ms(500));
        assert_eq!(audio.pump_deadline(cleanup, &gauge), fresh - ms(300));
        gauge.begin_read(cleanup - ms(100));
        assert_eq!(audio.pump_deadline(cleanup, &gauge), fresh - ms(400));
        // A failed exit starts the wait at the exit.
        audio.ffmpeg_exit = Some((Polled::Exited(exited(1)), at));
        assert_eq!(audio.pump_deadline(cleanup, &gauge), at + READER_WAIT);
        // The exit of the worker starts the wait for the pump and for its output.
        let mut worker = watch(&starts);
        worker.worker_exit = Some((Polled::Exited(exited(0)), at));
        assert_eq!(
            worker.pump_deadline(cleanup, &Gauge::default()),
            at + READER_WAIT
        );
        assert_eq!(worker.lines_deadline(cleanup), at + READER_WAIT);
    }

    #[test]
    fn a_finished_line_before_the_end_of_the_audio_fails_after_the_faults_of_the_audio() {
        let starts = starts_of(2);
        let now = Instant::now();
        let gauge = Gauge::default();
        let mut watch = worked(&starts, now);
        watch.finished_early = true;
        assert_eq!(
            reason_of(watch.verdict(now, &gauge)),
            "the worker wrote finished before the audio of FFmpeg ended"
        );
        // Before the worker exits, as soon as the pump completed the audio stream.
        watch.worker_exit = None;
        watch.lines = None;
        assert_eq!(
            code_of(watch.verdict(now, &gauge)),
            Some(EndCode::Run(RunCode::WorkerFailed))
        );
        // A pump that ended at a fault of the audio closed the stdin of the worker early: the
        // audio is the fault.
        let mut watch = worked(&starts, now);
        watch.finished_early = true;
        watch.pump = Some((PumpEnd::Invalid("partial".to_owned()), now));
        assert_eq!(reason_of(watch.verdict(now, &gauge)), "partial");
        // A pump that has not ended gives no verdict at once.
        let mut watch = worked(&starts, now);
        watch.finished_early = true;
        watch.pump = None;
        assert!(watch.verdict(now, &gauge).is_none());
    }

    /// The gauge of a pump that completed a stream of one sample, and that found the worker
    /// ended when `ended`.
    fn gauge_of_a_completed_pump(ended: bool) -> Gauge {
        let gauge = Gauge::default();
        let mut stream = pump::tests::header(1, SAMPLE_RATE);
        stream.extend_from_slice(&0.0f32.to_le_bytes());
        let end = pump(
            &stream[..],
            std::io::sink(),
            Some(1),
            &AtomicBool::new(false),
            &gauge,
            || ended,
        );
        assert!(matches!(end, PumpEnd::Done { frames: 1 }), "{end:?}");
        gauge
    }

    #[test]
    fn a_worker_that_ended_before_the_pump_closed_its_stdin_fails_after_the_checks_of_its_exit() {
        let starts = starts_of(2);
        let now = Instant::now();
        let ended = gauge_of_a_completed_pump(true);
        assert!(ended.worker_ended_before_close());
        // Also when the reader of the lines read `finished` only after the flag.
        assert_eq!(
            reason_of(worked(&starts, now).verdict(now, &ended)),
            "the worker exited before the audio of FFmpeg ended"
        );
        // A worker that did not end then finishes the run.
        let running = gauge_of_a_completed_pump(false);
        assert!(!running.worker_ended_before_close());
        assert!(matches!(
            worked(&starts, now).verdict(now, &running),
            Some(Verdict::Finished)
        ));
        // A status other than 0 is named first.
        let mut watch = worked(&starts, now);
        watch.worker_exit = Some((Polled::Exited(exited(3)), now));
        assert_eq!(
            reason_of(watch.verdict(now, &ended)),
            format!(
                "the worker exited with {} and wrote no failed line",
                exited(3)
            )
        );
        // A fault of the audio is named first.
        let mut watch = worked(&starts, now);
        watch.ffmpeg_exit = Some((Polled::Exited(exited(1)), now));
        assert_eq!(
            code_of(watch.verdict(now, &ended)),
            Some(EndCode::Run(RunCode::AudioFailed))
        );
    }

    #[test]
    fn a_completed_pump_whose_last_read_passed_the_bound_fails_the_audio() {
        let starts = starts_of(2);
        let at = Instant::now();
        let ms = Duration::from_millis;
        for (read_end, passed) in [(ms(2025), true), (ms(1990), false)] {
            let gauge = Gauge::default();
            gauge.ffmpeg_exited(at);
            gauge.begin_read(at);
            // A poll at 1990 ms: the read waits, under the bound.
            let mut watch = super::tests::watch(&starts);
            watch.ffmpeg_exit = Some((Polled::Exited(exited(0)), at));
            assert!(watch.verdict(at + ms(1990), &gauge).is_none());
            // The read then sees the end of the stream, and the pump completes the stream
            // before the next poll. The worker then finishes.
            gauge.end_read(at + read_end);
            let mut watch = worked(&starts, at + read_end);
            watch.ffmpeg_exit = Some((Polled::Exited(exited(0)), at));
            let verdict = watch.verdict(at + read_end + ms(5), &gauge);
            if passed {
                assert_eq!(reason_of(verdict), OUTPUT_STAYED_OPEN);
            } else {
                assert!(matches!(verdict, Some(Verdict::Finished)), "{verdict:?}");
            }
        }
    }

    #[test]
    fn a_refused_audio_is_its_fault_alone_and_a_failed_read_names_ffmpeg() {
        // The pump stopped reading at the refusal, so FFmpeg got `SIGPIPE`: that exit, seen in
        // the same poll or not, is no part of the reason.
        let starts = starts_of(2);
        let now = Instant::now();
        let mut watch = watch(&starts);
        watch.pump = Some((PumpEnd::Invalid("the audio has 2 channels".to_owned()), now));
        watch.ffmpeg_exit = Some((Polled::Exited(exited(141)), now));
        assert_eq!(
            reason_of(watch.verdict(now, &Gauge::default())),
            "the audio has 2 channels"
        );
        // A read that failed names the status of FFmpeg, which can be its cause, also an exit
        // with 0.
        watch.pump = Some((PumpEnd::ReadFailed("the read failed".to_owned()), now));
        assert_eq!(
            reason_of(watch.verdict(now, &Gauge::default())),
            format!("the read failed; ffmpeg ended with {}", exited(141))
        );
        watch.ffmpeg_exit = Some((Polled::Exited(exited(0)), now));
        assert_eq!(
            reason_of(watch.verdict(now, &Gauge::default())),
            format!("the read failed; ffmpeg ended with {}", exited(0))
        );
        watch.ffmpeg_exit = Some((Polled::Gone, now));
        assert_eq!(
            reason_of(watch.verdict(now, &Gauge::default())),
            "the read failed; the status of ffmpeg is lost"
        );
        // Before the supervisor saw the exit, the fault alone.
        watch.ffmpeg_exit = None;
        assert_eq!(
            reason_of(watch.verdict(now, &Gauge::default())),
            "the read failed"
        );
    }

    #[test]
    fn each_wait_of_the_supervisor_has_its_bound() {
        let starts = starts_of(2);
        let now = Instant::now();
        let gauge = Gauge::default();
        let audio = Some(EndCode::Run(RunCode::AudioFailed));
        let worker = Some(EndCode::Run(RunCode::WorkerFailed));

        // FFmpeg that does not exit after its output ended.
        let mut watch = worked(&starts, now);
        watch.ffmpeg_exit = None;
        assert!(watch.verdict(now + EXIT_WAIT / 2, &gauge).is_none());
        assert_eq!(code_of(watch.verdict(now + EXIT_WAIT, &gauge)), audio);

        // FFmpeg that failed while the pump still writes to a slow worker.
        let mut watch = super::tests::watch(&starts);
        watch.ffmpeg_exit = Some((Polled::Exited(exited(1)), now));
        assert!(watch.verdict(now + READER_WAIT / 2, &gauge).is_none());
        assert_eq!(code_of(watch.verdict(now + READER_WAIT, &gauge)), audio);

        // Reads of the pump that wait after FFmpeg exited with 0, in all.
        let mut watch = super::tests::watch(&starts);
        watch.ffmpeg_exit = Some((Polled::Exited(exited(0)), now));
        let waiting = Gauge::default();
        waiting.ffmpeg_exited(now);
        waiting.begin_read(now);
        assert!(watch.verdict(now + READER_WAIT / 2, &waiting).is_none());
        assert_eq!(code_of(watch.verdict(now + READER_WAIT, &waiting)), audio);
        // A read that returns starts no new count: half of the time in a read that returned, a
        // pause in which the pump writes, and the other half in the read that waits now.
        let waiting = Gauge::default();
        waiting.ffmpeg_exited(now);
        waiting.begin_read(now);
        waiting.end_read(now + READER_WAIT / 2);
        waiting.begin_read(now + READER_WAIT);
        assert!(watch.verdict(now + READER_WAIT, &waiting).is_none());
        assert!(watch
            .verdict(now + READER_WAIT + READER_WAIT / 4, &waiting)
            .is_none());
        assert_eq!(
            code_of(watch.verdict(now + READER_WAIT + READER_WAIT / 2, &waiting)),
            audio
        );

        // The worker exited and its output stays open.
        let mut watch = worked(&starts, now);
        watch.lines = None;
        assert!(watch.verdict(now + READER_WAIT / 2, &gauge).is_none());
        assert_eq!(code_of(watch.verdict(now + READER_WAIT, &gauge)), worker);

        // The output of the worker ended, and it does not exit.
        let mut watch = worked(&starts, now);
        watch.worker_exit = None;
        assert!(watch.verdict(now + EXIT_WAIT / 2, &gauge).is_none());
        assert_eq!(code_of(watch.verdict(now + EXIT_WAIT, &gauge)), worker);

        // The worker wrote finished and keeps its output open and runs on.
        let mut watch = worked(&starts, now);
        watch.worker_exit = None;
        watch.lines = None;
        assert!(watch.verdict(now + EXIT_WAIT / 2, &gauge).is_none());
        assert_eq!(code_of(watch.verdict(now + EXIT_WAIT, &gauge)), worker);

        // The worker ended with finished before the pump closed its stdin.
        let mut watch = worked(&starts, now);
        watch.pump = None;
        assert!(watch.verdict(now + READER_WAIT / 2, &gauge).is_none());
        assert_eq!(code_of(watch.verdict(now + READER_WAIT, &gauge)), worker);
    }

    #[test]
    fn a_reader_that_stopped_is_an_internal_failure() {
        let starts = starts_of(2);
        let now = Instant::now();
        let mut watch = worked(&starts, now);
        watch.stopped = Some(Reader::Pump);
        assert_eq!(
            code_of(watch.verdict(now, &Gauge::default())),
            Some(EndCode::Preparation(
                ExportErrorCode::CommandExecutionFailed
            ))
        );
    }

    #[test]
    fn the_end_messages_have_each_field() {
        let finished = serde_json::to_value(EndMessage::finished(Recognized {
            cues: vec![Cue {
                start_ms: 0,
                end_ms: 1500,
                text: "你好".to_owned(),
            }],
            starts: vec![0.0, 1.5],
            length_seconds: 3.25,
        }))
        .unwrap();
        assert_eq!(
            finished,
            serde_json::json!({
                "type": "end",
                "status": "finished",
                "code": null,
                "detail": null,
                "cues": [{ "startMs": 0, "endMs": 1500, "text": "你好" }],
                "starts": [0.0, 1.5],
                "lengthSeconds": 3.25,
            })
        );
        assert_eq!(
            serde_json::to_value(EndMessage::canceled()).unwrap(),
            serde_json::json!({
                "type": "end",
                "status": "canceled",
                "code": null,
                "detail": null,
                "cues": null,
                "starts": null,
                "lengthSeconds": null,
            })
        );
        for (code, name) in [
            (EndCode::Run(RunCode::NoAudio), "noAudio"),
            (
                EndCode::Run(RunCode::EngineUnavailable),
                "engineUnavailable",
            ),
            (
                EndCode::Run(RunCode::WorkerStartFailed),
                "workerStartFailed",
            ),
            (EndCode::Run(RunCode::WorkerFailed), "workerFailed"),
            (EndCode::Run(RunCode::ModelLoadFailed), "modelLoadFailed"),
            (EndCode::Run(RunCode::AudioFailed), "audioFailed"),
            (
                EndCode::Preparation(ExportErrorCode::InvalidSegment),
                "invalidSegment",
            ),
        ] {
            assert_eq!(
                serde_json::to_value(EndMessage::failed(code, Some("why".to_owned()))).unwrap(),
                serde_json::json!({
                    "type": "end",
                    "status": "failed",
                    "code": name,
                    "detail": "why",
                    "cues": null,
                    "starts": null,
                    "lengthSeconds": null,
                })
            );
        }
        assert_eq!(
            serde_json::to_value(Progress {
                done_seconds: 1.5,
                total_seconds: 3.0
            })
            .unwrap(),
            serde_json::json!({ "type": "progress", "doneSeconds": 1.5, "totalSeconds": 3.0 })
        );
        for (step, name) in [
            (AudioReadStep::Copy, "readingAudio"),
            (AudioReadStep::Check, "checkingAudio"),
        ] {
            assert_eq!(
                serde_json::to_value(Preparing::from(AudioCheckProgress {
                    step,
                    read_us: 1_500_000,
                    total_us: 3_000_000,
                }))
                .unwrap(),
                serde_json::json!({
                    "type": "preparing",
                    "step": name,
                    "doneSeconds": 1.5,
                    "totalSeconds": 3.0
                })
            );
        }
    }
}
