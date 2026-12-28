//! Running a remux window: the processes, the stdin writer of an FLV window, and the readers that
//! send the output to the page (ADR 046).
//!
//! An FLV window reads the source once. The writer copies the head and then tag after tag into
//! the stdin of the remux process and, when the scrub cue needs it, into the stdin of the PCM
//! process. It records the keyframes and configurations that it passes, and it ends the slice
//! itself: in front of the first keyframe after the time or byte limit, and in front of a tag
//! whose timestamp decreases, so the mp4 muxer never sees a restart. At a decoder configuration
//! that differs from the one in the head, which one mp4 output cannot switch to, it stops writing
//! and reads on to the next keyframe, where the next window starts. A video frame whose NAL units
//! do not fill its data, as the last frame of a recording that was cut, fails the append of the
//! whole window in Chromium, so the writer leaves out the video from that frame up to the next
//! keyframe that passes, and it keeps the audio. Where the recording has video and no audio, the
//! writer adds silent frames, because a browser plays only where a window holds both
//! ([`crate::flv::silence`]). The reader of the remux output waits for the credit of the page, so a
//! page that does not append stops the whole chain down to the reads of the share.
//!
//! The video output goes through a [`HeaderFilter`], which adds a header where the size of the
//! pictures changes (ADR 103). The PCM of an audio source (ADR 109) does not.

use super::arguments::header_arguments;
use super::headers::HeaderFilter;
use super::registry::{reap_by, Lane, WindowHandle, CREDIT_LIMIT};
use crate::ffmpeg::capabilities::smoke::{read_capped, read_capped_tail, start_thread};
use crate::flv::locate::DECREASE_LIMIT_MS;
use crate::flv::scan::TagStream;
use crate::flv::silence::{Silence, SilentFrame, AUDIO_LAG_MS, VIDEO_STEP_LIMIT_MS};
use crate::flv::table::{ConfigTag, KeyframeEntry};
use crate::flv::tag::{
    frame_nal_units, nal_length_size, nal_units_fill, parse_tag_header, TagKind, TagRole,
    PREVIOUS_TAG_SIZE_LEN, TAG_HEADER_LEN,
};
use crate::flv::{FlvSource, Side};
use crate::procutil::{self, command_without_console, Child};
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::process::{ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// The largest piece of output that one message carries.
const CHUNK_LEN: usize = 256 * 1024;
/// The bytes of stderr that a failed window reports.
const STDERR_TAIL: usize = 4 * 1024;
/// How long a reader waits for a process to exit after its stdout closed, and for the writer to
/// report, before it reports what it knows.
const EXIT_WAIT: Duration = Duration::from_secs(5);
const EXIT_POLL: Duration = Duration::from_millis(10);
/// How long a window waits for the header of a new picture size. FFmpeg writes it in about 50 ms.
const HEADER_WAIT: Duration = Duration::from_secs(5);
/// The most bytes of the output for a header. It has some KiB.
const MOST_HEADER_BYTES: usize = 256 * 1024;

/// The page side of a window: a Tauri channel in the application, a recorder in the tests.
pub trait WindowSink: Send + Sync {
    /// Send one piece of output. Return false when the page is gone.
    fn chunk(&self, bytes: Vec<u8>) -> bool;
    /// Send the end message, after the last piece.
    fn end(&self, message: &EndMessage);
}

/// How a window ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum EndStatus {
    Complete,
    Canceled,
    Failed,
}

/// The keyframe tag where the next window of an FLV starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumePoint {
    pub offset: u64,
    pub pts_ms: i64,
}

/// The last message of a window.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EndMessage {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub status: EndStatus,
    /// True when an FLV window reached the end of the file. A seek-form window leaves it false:
    /// the page sees its end in the buffered data.
    pub reached_end: bool,
    /// Where the next window starts: the keyframe tag at the limit of this window or after a
    /// changed decoder configuration, or, after a restart of the timestamps, a damaged tag, or
    /// video left out for more than [`crate::flv::NEXT_KEYFRAME_REACH`] bytes, the place where
    /// this window stopped, from which the next request walks to the next keyframe. A complete
    /// window with neither `next` nor `reached_end` is one whose writer did not report within
    /// the wait of its reader, as when a read of a share stalls. The page then resumes by time
    /// from the last fragment that it appended, and never takes it as the end of the file.
    pub next: Option<ResumePoint>,
    /// The bytes that Rust read from the source for this window.
    pub bytes_read: u64,
    /// True when the window stopped in front of a timestamp that decreases. `next` then points
    /// at the restart.
    pub non_monotonic: bool,
    /// True when the window stopped at a damaged tag. `next` then points just past the start of
    /// the damage, where a resync begins.
    pub damaged: bool,
    /// The end of the stderr of a failed process.
    pub detail: Option<String>,
}

impl EndMessage {
    fn new(status: EndStatus) -> Self {
        Self {
            kind: "end",
            status,
            reached_end: false,
            next: None,
            bytes_read: 0,
            non_monotonic: false,
            damaged: false,
            detail: None,
        }
    }
}

/// The FLV part of a window: where it starts and where it must stop.
pub struct FlvSlice {
    pub source: Arc<FlvSource>,
    pub head: Vec<u8>,
    pub start_offset: u64,
    pub start_dts: i64,
    pub limit_ms: i64,
    pub limit_bytes: u64,
}

/// What the stdin writer found.
#[derive(Debug, Clone, Default, PartialEq)]
struct WriterOutcome {
    reached_end: bool,
    next: Option<ResumePoint>,
    bytes_read: u64,
    non_monotonic: bool,
    damaged: bool,
    /// A read of the source that failed, as on a share that stopped answering. It is not
    /// damage: a later window can read the same bytes.
    read_error: Option<String>,
}

/// Runs an action once, after each of a number of parts reported that it ended.
struct Finisher {
    remaining: std::sync::atomic::AtomicUsize,
    action: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Finisher {
    fn new(parts: usize, action: Box<dyn FnOnce() + Send>) -> Arc<Self> {
        Arc::new(Self {
            remaining: std::sync::atomic::AtomicUsize::new(parts),
            action: Mutex::new(Some(action)),
        })
    }

    fn part_done(&self) {
        if self.remaining.fetch_sub(1, Ordering::SeqCst) == 1 {
            let action = self
                .action
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .take();
            if let Some(action) = action {
                action();
            }
        }
    }
}

struct Spawned {
    child: Arc<Mutex<Child>>,
    stdin: Option<ChildStdin>,
    stdout: std::process::ChildStdout,
    stderr: thread::JoinHandle<Vec<u8>>,
}

fn spawn(ffmpeg: &Path, arguments: &[String], piped_stdin: bool) -> io::Result<Spawned> {
    let mut child = procutil::spawn(
        command_without_console(ffmpeg)
            .args(arguments)
            .stdin(if piped_stdin {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )?;
    let stdin = child.stdin.take();
    let stdout = child.stdout.take().expect("stdout was requested as piped");
    let stderr = child.stderr.take().expect("stderr was requested as piped");
    let child = Arc::new(Mutex::new(child));
    let stderr = match start_thread("preview-stderr", move || {
        read_capped_tail(stderr, STDERR_TAIL)
    }) {
        Ok(stderr) => stderr,
        Err(error) => {
            // No reader will reap the process, so it ends here, as in `start_window_thread`. Its
            // pipes close first, so a process that the kill does not end cannot wait on them.
            let deadline = Instant::now() + EXIT_WAIT;
            drop(stdin);
            drop(stdout);
            let killed = child
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .kill();
            if let Err(kill) = killed {
                eprintln!("preview: the kill of a window process failed: {kill}");
            }
            report_unended(reap_by(vec![child], deadline, EXIT_POLL));
            return Err(error);
        }
    };
    Ok(Spawned {
        child,
        stdin,
        stdout,
        stderr,
    })
}

/// Report the processes of a window that were not reaped in [`EXIT_WAIT`]. A thread of their own
/// reaps them later ([`reap_by`]).
fn report_unended(count: usize) {
    if count > 0 {
        eprintln!(
            "preview: {count} window processes were not reaped in time; a thread reaps them later"
        );
    }
}

/// Start an FLV window. The remux process takes `remux_arguments`, and the PCM process, when
/// `pcm` is given, takes its arguments and sends to its own sink. `release` runs after the end
/// message of the remux output, and `on_finish` runs once, after the writer and both processes
/// ended.
///
/// When this returns an error because a thread of the window did not start, the window ended its
/// processes first (`start_window_thread`). `release` and `on_finish` then do not run, so the
/// keyframe sidecar is not saved, and the caller closes the window. A PCM process whose own
/// reader of stderr does not start only ends the PCM of the window, as any PCM process that does
/// not start (ADR 064).
#[allow(clippy::too_many_arguments)]
pub fn start_flv_window(
    ffmpeg: &Path,
    slice: FlvSlice,
    remux_arguments: &[String],
    pcm: Option<(Vec<String>, Arc<dyn WindowSink>)>,
    handle: Arc<WindowHandle>,
    sink: Arc<dyn WindowSink>,
    release: Box<dyn FnOnce() + Send>,
    on_finish: Box<dyn FnOnce() + Send>,
) -> io::Result<()> {
    let mut remux = spawn(ffmpeg, remux_arguments, true)?;
    handle.adopt(remux.child.clone());
    let video_stdin = remux.stdin.take().expect("stdin was requested as piped");

    // A PCM process that does not start only ends the PCM of this window (ADR 064).
    let pcm = pcm.and_then(
        |(arguments, pcm_sink)| match spawn(ffmpeg, &arguments, true) {
            Ok(mut spawned) => {
                handle.adopt(spawned.child.clone());
                let stdin = spawned.stdin.take();
                Some((spawned, stdin, pcm_sink))
            }
            Err(error) => {
                let mut message = EndMessage::new(EndStatus::Failed);
                message.detail = Some(error.to_string());
                trace_pcm_end("flv", handle.id, &message);
                pcm_sink.end(&message);
                None
            }
        },
    );
    let (pcm_reader, pcm_stdin) = match pcm {
        Some((spawned, stdin, pcm_sink)) => (Some((spawned, pcm_sink)), stdin),
        None => (None, None),
    };
    // The writer, the remux reader and the PCM reader each report their end.
    let finisher = Finisher::new(2 + usize::from(pcm_reader.is_some()), on_finish);

    let (outcome_sender, outcome_receiver) = mpsc::channel();
    let cancel = handle.cancel.clone();
    let draining = Arc::new(AtomicBool::new(false));
    let writer_draining = draining.clone();
    let writer_finisher = finisher.clone();
    start_window_thread(&handle, "preview-writer", move || {
        let outcome = write_slice(&slice, video_stdin, pcm_stdin, &cancel, &writer_draining);
        let _ = outcome_sender.send(outcome);
        writer_finisher.part_done();
    })?;

    if let Some((spawned, pcm_sink)) = pcm_reader {
        let reader_handle = handle.clone();
        let finisher = finisher.clone();
        start_window_thread(&handle, "preview-pcm", move || {
            drain(spawned.stdout, &*pcm_sink, None, &reader_handle, None);
            let message = finish_process(spawned.child, spawned.stderr, &reader_handle, None);
            trace_pcm_end("flv", reader_handle.id, &message);
            pcm_sink.end(&message);
            finisher.part_done();
        })?;
    }

    let reader_handle = handle.clone();
    let ffmpeg = ffmpeg.to_path_buf();
    start_window_thread(&handle, "preview-remux", move || {
        drain(
            remux.stdout,
            &*sink,
            Some(&reader_handle.credit),
            &reader_handle,
            Some(header_filter(&ffmpeg, &reader_handle)),
        );
        let outcome = wait_for_writer(&outcome_receiver, &draining, &reader_handle);
        let message = finish_process(remux.child, remux.stderr, &reader_handle, outcome);
        sink.end(&message);
        release();
        finisher.part_done();
    })
}

/// Start the thread `name` of the window of `handle`. When the thread does not start, end the
/// processes of the window before the error returns: send the kill to each, and reap each one
/// that ends within [`EXIT_WAIT`] ([`WindowHandle::end_within`]).
///
/// The readers of a window reap its processes, and a reader that does not start reaps nothing.
/// The caller closes the window after the error, and that close only sends the kill
/// ([`WindowHandle::signal`]), so without this reap a process would stay as a zombie. The reap
/// polls and holds no lock while it waits, so a process that waits for a share delays the error
/// by about [`EXIT_WAIT`] at most. Such a process goes to a thread that reaps it later, and the
/// log names it. A thread of the window that already started ends on its own: a reader at the
/// end of its closed pipe, the writer at its next write or its next check of the cancel flag.
fn start_window_thread(
    handle: &WindowHandle,
    name: &str,
    body: impl FnOnce() + Send + 'static,
) -> io::Result<()> {
    start_thread(name, body)
        .map(|_| ())
        .inspect_err(|_| report_unended(handle.end_within(EXIT_WAIT, EXIT_POLL)))
}

/// The outcome of the writer of a window: within [`EXIT_WAIT`] after the remux output closed,
/// or, while the writer reads on to the keyframe after a changed configuration, until it reports
/// or the window is canceled. That read can take longer than the wait on a slow share, and an
/// end message without its keyframe would make the page run the same window again.
fn wait_for_writer(
    receiver: &mpsc::Receiver<WriterOutcome>,
    draining: &AtomicBool,
    handle: &WindowHandle,
) -> Option<WriterOutcome> {
    match receiver.recv_timeout(EXIT_WAIT) {
        Ok(outcome) => return Some(outcome),
        Err(mpsc::RecvTimeoutError::Disconnected) => return None,
        Err(mpsc::RecvTimeoutError::Timeout) => {}
    }
    while draining.load(Ordering::SeqCst) && !handle.is_canceled() {
        match receiver.recv_timeout(EXIT_POLL) {
            Ok(outcome) => return Some(outcome),
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    receiver.try_recv().ok()
}

/// Start a window of a container that FFmpeg seeks in: one process and one sink. The output of a
/// window of the video lane is an MP4 with pictures.
pub fn start_seek_window(
    ffmpeg: &Path,
    arguments: &[String],
    handle: Arc<WindowHandle>,
    sink: Arc<dyn WindowSink>,
    on_finish: Box<dyn FnOnce() + Send>,
) -> io::Result<()> {
    let pictures = handle.lane == Lane::Video;
    start_process_window(ffmpeg, arguments, pictures, handle, sink, on_finish)
}

/// Start a window of the player of an audio source (ADR 109): one process, whose output is PCM, and one
/// sink.
pub fn start_audio_window(
    ffmpeg: &Path,
    arguments: &[String],
    handle: Arc<WindowHandle>,
    sink: Arc<dyn WindowSink>,
    on_finish: Box<dyn FnOnce() + Send>,
) -> io::Result<()> {
    start_process_window(ffmpeg, arguments, false, handle, sink, on_finish)
}

/// Start a window of one process and one sink. `pictures` says that the output is an MP4 with pictures,
/// which goes through a [`HeaderFilter`].
fn start_process_window(
    ffmpeg: &Path,
    arguments: &[String],
    pictures: bool,
    handle: Arc<WindowHandle>,
    sink: Arc<dyn WindowSink>,
    on_finish: Box<dyn FnOnce() + Send>,
) -> io::Result<()> {
    let spawned = spawn(ffmpeg, arguments, false)?;
    handle.adopt(spawned.child.clone());
    let reader_handle = handle.clone();
    let ffmpeg = ffmpeg.to_path_buf();
    start_window_thread(&handle, "preview-seek", move || {
        drain(
            spawned.stdout,
            &*sink,
            Some(&reader_handle.credit),
            &reader_handle,
            pictures.then(|| header_filter(&ffmpeg, &reader_handle)),
        );
        let message = finish_process(spawned.child, spawned.stderr, &reader_handle, None);
        if reader_handle.lane == Lane::Audio {
            trace_pcm_end("audio", reader_handle.id, &message);
        }
        sink.end(&message);
        on_finish();
    })
}

/// Write the end of a PCM process to the trace of the frame step cue (ADR 077). The backend
/// writes it, so the trace also holds the end of a window whose session the page closed.
fn trace_pcm_end(lane: &str, window_id: u64, message: &EndMessage) {
    let status = match message.status {
        EndStatus::Complete => "complete",
        EndStatus::Canceled => "canceled",
        EndStatus::Failed => "failed",
    };
    crate::cue_trace::record_pcm_end(lane, window_id, status, message.detail.as_deref());
}

/// The filter of the video output of the window of `handle`.
fn header_filter<'a>(ffmpeg: &'a Path, handle: &'a Arc<WindowHandle>) -> HeaderFilter<'a> {
    HeaderFilter::new(Box::new(|hevc, keyframe| {
        write_header(ffmpeg, hevc, keyframe, handle, HEADER_WAIT)
    }))
}

/// The MP4 that FFmpeg writes for `keyframe`, or `None` when it does not come within `wait`.
pub(super) fn write_header(
    ffmpeg: &Path,
    hevc: bool,
    keyframe: Vec<u8>,
    handle: &Arc<WindowHandle>,
    wait: Duration,
) -> Option<Vec<u8>> {
    let ffmpeg = ffmpeg.to_path_buf();
    let start = move || spawn(&ffmpeg, &header_arguments(hevc), true);
    answer_of(start, keyframe, handle, wait)
}

/// The output of the process of `start` for the input `keyframe`.
///
/// A thread of its own starts the process and serves its pipes, so the window waits only for the
/// output. The process ends when its output is complete, at the end of `wait`, or with the window.
/// The end does not wait for its pipes, which another process can hold open.
fn answer_of(
    start: impl FnOnce() -> io::Result<Spawned> + Send + 'static,
    keyframe: Vec<u8>,
    handle: &Arc<WindowHandle>,
    wait: Duration,
) -> Option<Vec<u8>> {
    // A handle for the process alone: the end of `wait` ends the process and not the window. It
    // also ends a process that starts later.
    let question = Arc::new(WindowHandle::new(handle.id, handle.lane, Arc::default()));
    let (sender, receiver) = mpsc::channel();
    let (of_window, of_process) = (handle.clone(), question.clone());
    let started = start_thread("preview-header", move || {
        let mut spawned = match start() {
            Ok(spawned) => spawned,
            Err(error) => {
                let _ = sender.send(Err(error));
                return;
            }
        };
        // The handle of the process comes first. When it already ended, its wait for the process does not
        // hold up the window.
        of_process.adopt(spawned.child.clone());
        of_window.adopt(spawned.child);
        if let Some(mut stdin) = spawned.stdin.take() {
            let _ = stdin.write_all(&keyframe);
        }
        let _ = sender.send(Ok(read_capped(spawned.stdout, MOST_HEADER_BYTES)));
        // The output is complete, so the process has nothing left to do.
        report_unended(of_process.end_within(EXIT_WAIT, EXIT_POLL));
    });
    let answer = started.and_then(|_| {
        receiver
            .recv_timeout(wait)
            .unwrap_or_else(|error| Err(io::Error::other(error)))
    });
    let error = match answer {
        Ok(output) if !handle.is_canceled() => return Some(output),
        answer => answer.err(),
    };
    report_unended(question.end_within(EXIT_WAIT, EXIT_POLL));
    if let Some(error) = error.filter(|_| !handle.is_canceled()) {
        eprintln!("preview: FFmpeg gave no header for a new picture size: {error}");
    }
    None
}

/// Send the output of a process to `sink` until its stdout closes, under `credit` when one is
/// given, and through `headers` when it is a video.
fn drain(
    mut stdout: impl Read,
    sink: &dyn WindowSink,
    credit: Option<&super::registry::Credit>,
    handle: &WindowHandle,
    mut headers: Option<HeaderFilter<'_>>,
) {
    // The credit counts the bytes that the page gets, and an added header is among them.
    let mut send = |bytes: Vec<u8>| {
        if credit.is_some_and(|credit| !credit.reserve(bytes.len() as u64, CREDIT_LIMIT)) {
            return false;
        }
        let taken = sink.chunk(bytes);
        if !taken {
            // The page is gone, so nothing will read the rest.
            handle.kill();
        }
        taken
    };
    let mut buffer = vec![0u8; CHUNK_LEN];
    loop {
        let count = match stdout.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        let goes_on = match &mut headers {
            Some(headers) => headers.pass(&buffer[..count], &mut send),
            None => send(buffer[..count].to_vec()),
        };
        if !goes_on {
            return;
        }
    }
    if let Some(headers) = headers {
        headers.finish(&mut send);
    }
}

/// Wait for a process whose stdout closed, and build its end message.
fn finish_process(
    child: Arc<Mutex<Child>>,
    stderr: thread::JoinHandle<Vec<u8>>,
    handle: &WindowHandle,
    outcome: Option<WriterOutcome>,
) -> EndMessage {
    // A short poll, not a blocking wait: the registry locks the child to kill it.
    let deadline = Instant::now() + EXIT_WAIT;
    let status = loop {
        let polled = child
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .try_wait();
        match polled {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < deadline => thread::sleep(EXIT_POLL),
            _ => {
                handle.kill();
                break None;
            }
        }
    };
    let stderr = stderr.join().unwrap_or_default();
    let canceled = handle.is_canceled();
    let read_error = outcome.as_ref().and_then(|o| o.read_error.clone());
    let succeeded = status.is_some_and(|status| status.success()) && read_error.is_none();
    let mut message = EndMessage::new(if canceled {
        EndStatus::Canceled
    } else if succeeded {
        EndStatus::Complete
    } else {
        EndStatus::Failed
    });
    if !canceled && !succeeded {
        let text = String::from_utf8_lossy(&stderr).trim().to_owned();
        message.detail = Some(match read_error {
            Some(error) => format!("the source could not be read: {error}"),
            None if text.is_empty() => format!("ffmpeg ended with {status:?}"),
            None => text,
        });
    }
    if let Some(outcome) = outcome {
        message.reached_end = outcome.reached_end;
        message.next = outcome.next;
        message.bytes_read = outcome.bytes_read;
        message.non_monotonic = outcome.non_monotonic;
        message.damaged = outcome.damaged;
    }
    message
}

/// A reader that counts its bytes.
struct Counting<R> {
    inner: R,
    count: u64,
}

impl<R: Read> Read for Counting<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let count = self.inner.read(buf)?;
        self.count += count as u64;
        Ok(count)
    }
}

/// Copy the head and then the tags of the slice into the stdin of the remux process and of the
/// PCM process, and record what the tags show.
fn write_slice<V: Write, P: Write>(
    slice: &FlvSlice,
    mut video: V,
    mut pcm: Option<P>,
    cancel: &AtomicBool,
    draining: &AtomicBool,
) -> WriterOutcome {
    let mut outcome = WriterOutcome::default();
    // The read stops at the limit of the source, the size of its revision. A recording that still
    // grows then ends inside its last tag there, as a recording that was cut (ADR 058).
    let opened = File::open(slice.source.path()).and_then(|mut file| {
        file.seek(SeekFrom::Start(slice.start_offset))?;
        Ok(file.take(slice.source.limit().saturating_sub(slice.start_offset)))
    });
    let file = match opened {
        Ok(file) => file,
        Err(error) => {
            outcome.read_error = Some(error.to_string());
            return outcome;
        }
    };
    // The count sits under the buffer, so it reports the bytes that left the file, read-ahead
    // included, and not only the bytes that the tags used.
    let mut stream = TagStream::new(
        BufReader::with_capacity(
            1024 * 1024,
            Counting {
                inner: file,
                count: 0,
            },
        ),
        slice.start_offset,
    );

    if video.write_all(&slice.head).is_err() {
        return outcome;
    }
    if pcm
        .as_mut()
        .is_some_and(|stdin| stdin.write_all(&slice.head).is_err())
    {
        pcm = None;
    }

    let held_configs = head_configs(&slice.head);
    // The init segment of the window carries the video configuration of the head, and the web
    // view splits each video sample of the window into NAL units with its length size. Without a
    // length size, as for another codec, no frame is checked.
    let nal_length = held_configs
        .iter()
        .find(|(kind, _)| *kind == TagKind::Video)
        .and_then(|(_, data)| nal_length_size(data));
    // The bytes that the looks for the audio beside a tag read.
    let looked = Cell::new(0);
    let audio_beside = |offset, times, side| {
        let source = &slice.source;
        let (audio, read) = source.audio_beside(offset, times, side, cancel).ok()?;
        looked.set(looked.get() + read);
        audio
    };
    let mut silence = held_configs
        .iter()
        .find(|(kind, _)| *kind == TagKind::Audio)
        .and_then(|(_, data)| SilentFrame::of(data))
        .map(|frame| {
            let (offset, dts) = (slice.start_offset, slice.start_dts);
            // Audio that lies in front of its video in the file is later than the keyframe.
            let times = dts - AUDIO_LAG_MS..=dts + VIDEO_STEP_LIMIT_MS;
            Silence::new(frame, move || audio_beside(offset, times, Side::InFront))
        });
    let mut video = Some(video);
    let mut buffer = Vec::new();
    let mut run = Vec::new();
    let mut latest_dts: Option<i64> = None;
    let mut written: u64 = 0;
    let mut audio_written = false;
    // The offset of a configuration that differs from the head, after which the window writes
    // no more: the writer reads on to the next keyframe, where the next window starts with a head
    // that holds the configurations that it passed.
    let mut drain_from: Option<u64> = None;
    // Where a window that stops at a restart or at damage resumes from.
    let mut resume_from = None;
    // The offset of a video frame whose NAL units do not fill its data, while the writer leaves
    // out the video from it up to the next keyframe whose NAL units do. Chromium fails the append
    // of the whole window at such a frame. The audio goes on. For a stretch of up to 10 s, the
    // interleave limit of FFmpeg, the mp4 muxer then lines up the last video sample with the next
    // frame that it gets, and the web view keeps one buffered range. A longer stretch leaves a
    // hole, which the page seeks over (ADR 046).
    let mut dropped_from: Option<u64> = None;
    loop {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        let at = stream.offset();
        let tag = match stream.next_tag(&mut buffer) {
            Ok(Some(tag)) => tag,
            Ok(None) => {
                outcome.reached_end = true;
                break;
            }
            // A recording that was killed, or that still grows, ends inside its last tag.
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
                outcome.reached_end = true;
                break;
            }
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                outcome.damaged = true;
                resume_from = Some((at + 1, latest_dts.unwrap_or(slice.start_dts)));
                break;
            }
            Err(error) => {
                outcome.read_error = Some(error.to_string());
                break;
            }
        };
        if tag.role.is_frame() {
            if latest_dts.is_some_and(|latest| tag.dts() < latest - DECREASE_LIMIT_MS) {
                // The mp4 muxer would refuse the decreasing time and lose the fragment that it
                // holds, so the window ends in front of the restart.
                outcome.non_monotonic = true;
                resume_from = Some((tag.offset, tag.pts()));
                break;
            }
            latest_dts = latest_dts.max(Some(tag.dts()));
        }
        let video_frame = tag.header.kind == TagKind::Video && tag.role.is_frame();
        let whole = !video_frame
            || nal_length.is_none_or(|length_size| {
                frame_nal_units(&buffer[TAG_HEADER_LEN..buffer.len() - PREVIOUS_TAG_SIZE_LEN])
                    .is_none_or(|units| nal_units_fill(units, length_size))
            });
        let keyframe = tag.header.kind == TagKind::Video && tag.is_keyframe();
        if keyframe {
            let entry = KeyframeEntry {
                offset: tag.offset,
                dts: tag.dts(),
                pts: tag.pts(),
            };
            run.push(entry);
            let past_limit = tag.dts() >= slice.start_dts.saturating_add(slice.limit_ms)
                || written >= slice.limit_bytes;
            // The limit ends the window only at a keyframe that it writes and that does not end
            // video left out. Otherwise the next window would start with no video there, or the
            // last sample in front of the stretch would get no later frame in its own window to
            // line up with.
            let ends_at_limit = past_limit && whole && dropped_from.is_none();
            if tag.offset != slice.start_offset && (ends_at_limit || drain_from.is_some()) {
                outcome.next = Some(ResumePoint {
                    offset: tag.offset,
                    pts_ms: tag.pts(),
                });
                if let Some(mut silence) = silence.take() {
                    let look = |times| audio_beside(tag.offset, times, Side::Behind);
                    let silent_tags = silence.at_keyframe(tag.dts(), look);
                    write_both(&silent_tags, &mut video, &mut pcm);
                }
                break;
            }
        }
        if tag.role == TagRole::Config {
            let config = ConfigTag {
                offset: tag.offset,
                kind: tag.header.kind,
                bytes: buffer.clone(),
            };
            // A reconnect writes a new configuration, as for another picture size. The mp4
            // muxer keeps the configuration of the head for the whole output, so the window
            // writes nothing from the new one on. It closes the stdin of both processes, so
            // they finish the output, and reads on to the next keyframe. On the way it records
            // the configurations, as the one of the audio that a reconnect writes too, and it
            // checks the timestamps. The page appends the init segment of the next window. A
            // copy of the configuration of the head changes nothing and passes, and so does a
            // configuration in front of the first frame of its kind, which the head of the
            // window took (`FlvSource::window_head`). Silence is no frame of the recording, so it
            // does not count there.
            let changes = held_configs
                .iter()
                .any(|(kind, held)| *kind == tag.header.kind && held.as_slice() != config.data());
            let framed = match tag.header.kind {
                TagKind::Video => !run.is_empty(),
                TagKind::Audio => audio_written,
                TagKind::Script => false,
            };
            slice.source.record_config(config);
            if changes && framed && drain_from.is_none() {
                drain_from = Some(tag.offset);
                draining.store(true, Ordering::SeqCst);
                if let Some(mut silence) = silence.take() {
                    let look = |times| audio_beside(tag.offset, times, Side::Behind);
                    write_both(&silence.at_config(look), &mut video, &mut pcm);
                }
                video = None;
                pcm = None;
            }
        }
        if let Some(from) = drain_from {
            // A tail with no keyframe within the reach of a walk to the next keyframe ends
            // the read there, and the next request walks on from it.
            if tag.offset.saturating_sub(from) > crate::flv::NEXT_KEYFRAME_REACH {
                resume_from = Some((tag.offset, tag.pts()));
                break;
            }
            continue;
        }
        if video_frame {
            if !whole && dropped_from.is_none() {
                eprintln!(
                    "preview: the video frame at byte {} ({} ms) does not split into NAL units; \
                     the window leaves out the video up to the next keyframe that does",
                    tag.offset,
                    tag.dts()
                );
                dropped_from = Some(tag.offset);
            } else if whole && keyframe {
                dropped_from = None;
            }
        }
        if let Some(from) = dropped_from {
            // A stretch with no keyframe that passes within the reach of a walk to the next
            // keyframe ends the read there, as the drain does.
            if tag.offset.saturating_sub(from) > crate::flv::NEXT_KEYFRAME_REACH {
                resume_from = Some((tag.offset, tag.pts()));
                break;
            }
            if video_frame {
                continue;
            }
        }
        let audio_frame = tag.header.kind == TagKind::Audio && tag.role.is_frame();
        let silent_tags = match &mut silence {
            Some(silence) if video_frame => silence.before_video(&tag),
            Some(silence) if audio_frame => match silence.before_audio(tag.dts()) {
                Some(silent_tags) => silent_tags,
                None => continue,
            },
            _ => Vec::new(),
        };
        audio_written |= audio_frame;
        if !write_both(&silent_tags, &mut video, &mut pcm)
            || !write_both(&buffer, &mut video, &mut pcm)
        {
            // The remux process ended or was killed.
            break;
        }
        written += buffer.len() as u64;
    }
    if let Some(mut silence) = silence.filter(|_| !cancel.load(Ordering::SeqCst)) {
        write_both(&silence.at_end(), &mut video, &mut pcm);
    }
    drop(video);
    drop(pcm);
    outcome.bytes_read = stream_count(&stream) + looked.get();
    slice.source.record_run(&run, outcome.reached_end);
    // The stream stands at the end of the last tag that it read whole, and the loop recorded
    // every configuration up to there, so a later scan for configurations skips this range.
    slice
        .source
        .record_walked(slice.start_offset, stream.offset());
    if outcome.non_monotonic {
        slice.source.record_non_monotonic();
    }
    if let Some((offset, pts_ms)) = resume_from {
        // The page cannot resume by time past a restart, where a time occurs twice, or past
        // damage. The window names where it stopped, and the next request walks from there to
        // the next keyframe, where a newer request can cancel the walk.
        outcome.next = Some(ResumePoint { offset, pts_ms });
    }
    outcome
}

/// Write `bytes` to the remux process and to the PCM process. False when the remux process takes no
/// more. A PCM process that failed only ends the PCM of its window (ADR 064).
fn write_both<V: Write, P: Write>(
    bytes: &[u8],
    video: &mut Option<V>,
    pcm: &mut Option<P>,
) -> bool {
    if video
        .as_mut()
        .is_none_or(|stdin| stdin.write_all(bytes).is_err())
    {
        return false;
    }
    if pcm
        .as_mut()
        .is_some_and(|stdin| stdin.write_all(bytes).is_err())
    {
        *pcm = None;
    }
    true
}

/// The data of each decoder configuration in `head`, the head of a window: the FLV header, its
/// `PreviousTagSize0`, and the configuration tags.
fn head_configs(head: &[u8]) -> Vec<(TagKind, Vec<u8>)> {
    let mut configs = Vec::new();
    let Some(mut position) = head
        .get(5..9)
        .and_then(|offset| usize::try_from(u32::from_be_bytes(offset.try_into().ok()?)).ok())
        .map(|offset| offset + PREVIOUS_TAG_SIZE_LEN)
    else {
        return configs;
    };
    while let Some(header) = head.get(position..).and_then(parse_tag_header) {
        let start = position + TAG_HEADER_LEN;
        let Some(end) = usize::try_from(header.data_size)
            .ok()
            .and_then(|size| start.checked_add(size))
        else {
            break;
        };
        let Some(data) = head.get(start..end) else {
            break;
        };
        configs.push((header.kind, data.to_vec()));
        position = end + PREVIOUS_TAG_SIZE_LEN;
    }
    configs
}

fn stream_count<R: Read>(stream: &TagStream<BufReader<Counting<R>>>) -> u64 {
    stream.reader().get_ref().count
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffmpeg::preview::arguments::{
        flv_pcm_arguments, flv_remux_arguments, seek_pcm_arguments, seek_remux_arguments,
        AudioMode, SeekContainer, PCM_SAMPLE_RATE,
    };
    use crate::ffmpeg::preview::boxes::boxes;
    use crate::ffmpeg::preview::mp4::read_facts;
    use crate::ffmpeg::preview::registry::Lane;
    use crate::ffmpeg::MediaProbe;
    use crate::flv::test_support::TestDirectory;
    use crate::time::{Pts, Rational, TickCount};
    use std::path::PathBuf;

    /// A sink that keeps what it receives and acknowledges each piece at once.
    struct Recorder {
        bytes: Mutex<Vec<u8>>,
        /// Where each piece starts in `bytes`.
        starts: Mutex<Vec<usize>>,
        end: Mutex<Option<EndMessage>>,
        handle: Mutex<Option<Arc<WindowHandle>>>,
    }

    impl Recorder {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                bytes: Mutex::new(Vec::new()),
                starts: Mutex::new(Vec::new()),
                end: Mutex::new(None),
                handle: Mutex::new(None),
            })
        }

        fn wait_end(&self) -> EndMessage {
            let deadline = Instant::now() + Duration::from_secs(60);
            loop {
                if let Some(message) = self.end.lock().unwrap().clone() {
                    return message;
                }
                assert!(Instant::now() < deadline, "the window did not end");
                thread::sleep(Duration::from_millis(10));
            }
        }
    }

    impl WindowSink for Recorder {
        fn chunk(&self, bytes: Vec<u8>) -> bool {
            let len = bytes.len() as u64;
            let mut all = self.bytes.lock().unwrap();
            self.starts.lock().unwrap().push(all.len());
            all.extend(bytes);
            if let Some(handle) = &*self.handle.lock().unwrap() {
                handle.credit.release(len);
            }
            true
        }

        fn end(&self, message: &EndMessage) {
            *self.end.lock().unwrap() = Some(message.clone());
        }
    }

    /// The ffmpeg of this machine, or `None`, in which case the test does nothing.
    fn ffmpeg() -> Option<PathBuf> {
        let mut directories: Vec<PathBuf> = std::env::var_os("PATH")
            .map(|path| std::env::split_paths(&path).collect())
            .unwrap_or_default();
        directories.push(PathBuf::from("/opt/homebrew/bin"));
        directories.push(PathBuf::from("/usr/local/bin"));
        let name = if cfg!(windows) {
            "ffmpeg.exe"
        } else {
            "ffmpeg"
        };
        directories
            .into_iter()
            .map(|directory| directory.join(name))
            .find(|candidate| candidate.is_file())
    }

    /// A 12 s FLV of 30 fps H.264 with a GOP of 2 s and AAC, made by ffmpeg.
    fn sample_flv(ffmpeg: &Path, dir: &TestDirectory) -> PathBuf {
        let path = dir.path.join("sample.flv");
        let status = command_without_console(ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=30",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000",
                "-t",
                "12",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-bf",
                "2",
                "-g",
                "60",
                "-c:a",
                "aac",
                "-f",
                "flv",
            ])
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        path
    }

    fn slice(source: &Arc<FlvSource>, offset: u64, dts: i64, limit_ms: i64) -> FlvSlice {
        FlvSlice {
            source: source.clone(),
            head: source.head_bytes_at(offset),
            start_offset: offset,
            start_dts: dts,
            limit_ms,
            limit_bytes: 64 * 1024 * 1024,
        }
    }

    fn handle() -> Arc<WindowHandle> {
        Arc::new(WindowHandle::new(
            1,
            Lane::Video,
            Arc::new(AtomicBool::new(false)),
        ))
    }

    #[test]
    fn an_flv_window_streams_fragments_and_stops_at_the_keyframe_after_its_limit() {
        let Some(ffmpeg) = ffmpeg() else {
            return;
        };
        let dir = TestDirectory::new();
        let path = sample_flv(&ffmpeg, &dir);
        let source = Arc::new(FlvSource::open(&path, None).unwrap());
        let start = source.head().first_frame_offset;
        let handle = handle();
        let sink = Recorder::new();
        *sink.handle.lock().unwrap() = Some(handle.clone());
        let pcm = Recorder::new();
        let finished = Arc::new(AtomicBool::new(false));
        let done = finished.clone();
        start_flv_window(
            &ffmpeg,
            slice(&source, start, 0, 4_000),
            &flv_remux_arguments(AudioMode::Copy),
            Some((flv_pcm_arguments(0), pcm.clone() as Arc<dyn WindowSink>)),
            handle,
            sink.clone(),
            Box::new(|| {}),
            Box::new(move || done.store(true, Ordering::SeqCst)),
        )
        .unwrap();
        let end = sink.wait_end();
        assert_eq!(end.status, EndStatus::Complete, "{:?}", end.detail);
        assert!(!end.reached_end);
        let next = end.next.unwrap();
        assert!(next.pts_ms >= 4_000);
        assert!(source.is_keyframe_at(next.offset).unwrap());
        assert!(end.bytes_read > 0);
        let bytes = sink.bytes.lock().unwrap().clone();
        assert_eq!(&bytes[4..8], b"ftyp");
        assert!(bytes.windows(4).any(|w| w == b"moof"));
        // The keyframes of the window entered the table as one run.
        let (located, read) = source.locate(3_000, None).unwrap();
        assert_eq!(read, 0);
        assert!(located.keyframe.pts <= 3_000);
        // The PCM of the same slice: mono 16-bit at 48 kHz from the first tag.
        let pcm_end = pcm.wait_end();
        assert_eq!(pcm_end.status, EndStatus::Complete, "{:?}", pcm_end.detail);
        // The finish runs after both processes ended.
        let deadline = Instant::now() + Duration::from_secs(10);
        while !finished.load(Ordering::SeqCst) {
            assert!(Instant::now() < deadline, "the finish did not run");
            thread::sleep(Duration::from_millis(5));
        }
        let samples = pcm.bytes.lock().unwrap().len() / 2;
        let seconds = samples as f64 / 48_000.0;
        let expected = next.pts_ms as f64 / 1000.0;
        assert!(
            (seconds - expected).abs() < 0.2,
            "{seconds} s of PCM, {expected} s of video"
        );
    }

    /// Refuse the start of the thread `name` once both pid files exist, so each process is known
    /// before the error path ends it.
    #[cfg(unix)]
    fn refuse_after_pids(
        name: &str,
        pids: &[PathBuf],
    ) -> crate::ffmpeg::capabilities::smoke::refused::Refusal {
        use crate::ffmpeg::capabilities::smoke::{pid_child, refused};
        let pids = pids.to_vec();
        refused::refuse(name, move || {
            for pid in &pids {
                let _ = pid_child::await_pid(pid);
            }
        })
    }

    #[cfg(unix)]
    fn assert_reaped(pid: &Path, what: &str) {
        use crate::ffmpeg::capabilities::smoke::pid_child;
        let pid = pid_child::wait_for_pid(pid);
        assert!(
            !pid_child::is_known(pid),
            "{what} left process {pid} behind"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_stderr_reader_that_does_not_start_kills_and_reaps_the_process() {
        use crate::ffmpeg::capabilities::smoke::pid_child;
        let dir = TestDirectory::new();
        let pid = pid_child::pid_file(&dir.path, "process");
        let _refusals = refuse_after_pids("preview-stderr", std::slice::from_ref(&pid));

        let error = spawn(
            Path::new(pid_child::SHELL),
            &pid_child::arguments(&pid),
            true,
        )
        .err()
        .expect("a reader that does not start fails the spawn");

        assert!(error.to_string().contains("preview-stderr"), "{error}");
        assert_reaped(&pid, "the refused stderr reader");
    }

    #[cfg(unix)]
    #[test]
    fn a_seek_reader_that_does_not_start_kills_and_reaps_the_process() {
        use crate::ffmpeg::capabilities::smoke::pid_child;
        let dir = TestDirectory::new();
        let pid = pid_child::pid_file(&dir.path, "process");
        let _refusals = refuse_after_pids("preview-seek", std::slice::from_ref(&pid));
        let handle = handle();

        let error = start_seek_window(
            Path::new(pid_child::SHELL),
            &pid_child::arguments(&pid),
            handle.clone(),
            Recorder::new(),
            Box::new(|| {}),
        )
        .expect_err("a reader that does not start fails the window");

        assert!(error.to_string().contains("preview-seek"), "{error}");
        assert!(handle.is_canceled());
        assert_reaped(&pid, "the refused seek reader");
    }

    #[cfg(unix)]
    #[test]
    fn a_window_of_an_audio_source_passes_its_bytes_as_they_are() {
        // These bytes are no MP4, and the lane is the one of the video windows.
        let handle = handle();
        assert_eq!(handle.lane, Lane::Video);
        let sink = Recorder::new();
        *sink.handle.lock().unwrap() = Some(handle.clone());
        let print = ["-c", "printf 'not an mp4, only samples'"].map(str::to_owned);

        start_audio_window(
            Path::new("/bin/sh"),
            &print,
            handle,
            sink.clone(),
            Box::new(|| {}),
        )
        .unwrap();

        assert_eq!(sink.wait_end().status, EndStatus::Complete);
        assert_eq!(*sink.bytes.lock().unwrap(), b"not an mp4, only samples");
    }

    #[cfg(unix)]
    #[test]
    fn an_flv_reader_that_does_not_start_kills_and_reaps_both_processes() {
        use crate::ffmpeg::capabilities::smoke::pid_child;
        let recording = crate::flv::test_support::recording(
            &crate::flv::test_support::RecordingOptions::default(),
        );
        let dir = TestDirectory::new();
        let source = write_file(&dir, &recording.bytes);
        let start = source.head().first_frame_offset;
        let remux = pid_child::pid_file(&dir.path, "remux");
        let pcm = pid_child::pid_file(&dir.path, "pcm");
        // The remux reader starts last, after the writer and the PCM reader.
        let _refusals = refuse_after_pids("preview-remux", &[remux.clone(), pcm.clone()]);
        let handle = handle();
        let pcm_sink = Recorder::new();

        let error = start_flv_window(
            Path::new(pid_child::SHELL),
            slice(&source, start, 0, 60_000),
            &pid_child::arguments(&remux),
            Some((
                pid_child::arguments(&pcm),
                pcm_sink.clone() as Arc<dyn WindowSink>,
            )),
            handle.clone(),
            Recorder::new(),
            Box::new(|| {}),
            Box::new(|| {}),
        )
        .expect_err("a reader that does not start fails the window");

        assert!(error.to_string().contains("preview-remux"), "{error}");
        assert!(handle.is_canceled());
        assert_reaped(&remux, "the refused remux reader");
        assert_reaped(&pcm, "the refused remux reader");
        // The PCM reader had started, so it still reports the end of its process.
        assert_eq!(pcm_sink.wait_end().status, EndStatus::Canceled);
    }

    #[test]
    fn a_failed_pcm_process_does_not_stop_the_video() {
        let Some(ffmpeg) = ffmpeg() else {
            return;
        };
        let dir = TestDirectory::new();
        let path = sample_flv(&ffmpeg, &dir);
        let source = Arc::new(FlvSource::open(&path, None).unwrap());
        let start = source.head().first_frame_offset;
        let handle = handle();
        let sink = Recorder::new();
        *sink.handle.lock().unwrap() = Some(handle.clone());
        let pcm = Recorder::new();
        // A PCM process that maps a stream that does not exist ends at once.
        let broken = vec![
            "-hide_banner".to_owned(),
            "-loglevel".to_owned(),
            "error".to_owned(),
            "-f".to_owned(),
            "flv".to_owned(),
            "-i".to_owned(),
            "pipe:0".to_owned(),
            "-map".to_owned(),
            "0:s:9".to_owned(),
            "-f".to_owned(),
            "s16le".to_owned(),
            "pipe:1".to_owned(),
        ];
        start_flv_window(
            &ffmpeg,
            slice(&source, start, 0, 60_000),
            &flv_remux_arguments(AudioMode::Copy),
            Some((broken, pcm.clone() as Arc<dyn WindowSink>)),
            handle,
            sink.clone(),
            Box::new(|| {}),
            Box::new(|| {}),
        )
        .unwrap();
        let end = sink.wait_end();
        assert_eq!(end.status, EndStatus::Complete, "{:?}", end.detail);
        assert!(end.reached_end);
        assert_eq!(pcm.wait_end().status, EndStatus::Failed);
    }

    fn write_file(dir: &TestDirectory, bytes: &[u8]) -> Arc<FlvSource> {
        let path = dir.path.join("synthetic.flv");
        std::fs::write(&path, bytes).unwrap();
        Arc::new(FlvSource::open(&path, None).unwrap())
    }

    /// A writer that fails at once, as the stdin of a process that died does.
    struct Broken;

    impl Write for Broken {
        fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
            Err(io::Error::from(io::ErrorKind::BrokenPipe))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn the_writer_stops_in_front_of_the_first_keyframe_after_its_time_limit() {
        let recording =
            crate::flv::test_support::recording(&crate::flv::test_support::RecordingOptions {
                seconds: 20,
                ..Default::default()
            });
        let dir = TestDirectory::new();
        let source = write_file(&dir, &recording.bytes);
        let start = source.head().first_frame_offset;
        let mut video = Vec::new();
        let mut pcm = Vec::new();
        let outcome = write_slice(
            &slice(&source, start, 0, 5_000),
            &mut video,
            Some(&mut pcm),
            &AtomicBool::new(false),
            &AtomicBool::new(false),
        );
        let stop = recording.keyframes.iter().find(|k| k.dts >= 5_000).unwrap();
        assert_eq!(
            outcome.next,
            Some(ResumePoint {
                offset: stop.offset,
                pts_ms: stop.pts
            })
        );
        assert!(!outcome.reached_end);
        // The head, then every byte from the start up to the stop keyframe, and the PCM process
        // takes the same bytes.
        let head = source.head_bytes_at(start);
        assert_eq!(&video[..head.len()], head.as_slice());
        assert_eq!(
            &video[head.len()..],
            &recording.bytes[start as usize..stop.offset as usize]
        );
        assert_eq!(video, pcm);
        assert!(outcome.bytes_read >= stop.offset - start);
    }

    #[test]
    fn the_writer_stops_at_the_byte_limit_and_at_the_end_of_the_file() {
        let recording = crate::flv::test_support::recording(
            &crate::flv::test_support::RecordingOptions::default(),
        );
        let dir = TestDirectory::new();
        let source = write_file(&dir, &recording.bytes);
        let start = source.head().first_frame_offset;
        let outcome = write_slice(
            &FlvSlice {
                limit_bytes: 100_000,
                ..slice(&source, start, 0, 60_000)
            },
            Vec::new(),
            None::<Vec<u8>>,
            &AtomicBool::new(false),
            &AtomicBool::new(false),
        );
        let next = outcome.next.unwrap();
        assert!(next.offset - start >= 100_000);
        assert!(recording.keyframes.iter().any(|k| k.offset == next.offset));

        let to_end = write_slice(
            &slice(&source, start, 0, 600_000),
            Vec::new(),
            None::<Vec<u8>>,
            &AtomicBool::new(false),
            &AtomicBool::new(false),
        );
        assert!(to_end.reached_end);
        assert_eq!(to_end.next, None);
    }

    #[test]
    fn the_writer_stops_in_front_of_a_restart_and_names_the_keyframe_after_it() {
        let (bytes, keys) = crate::flv::test_support::restart_recording();
        let dir = TestDirectory::new();
        let source = write_file(&dir, &bytes);
        let start = source.head().first_frame_offset;
        let outcome = write_slice(
            &slice(&source, start, 0, 600_000),
            Vec::new(),
            None::<Vec<u8>>,
            &AtomicBool::new(false),
            &AtomicBool::new(false),
        );
        assert!(outcome.non_monotonic);
        assert!(source.non_monotonic());
        let restart = keys.iter().find(|(part, _, _)| *part == 1).unwrap();
        let next = outcome.next.unwrap();
        let keyframe = source
            .next_keyframe_from(next.offset, None)
            .unwrap()
            .unwrap();
        assert_eq!((keyframe.offset, keyframe.pts), (restart.1, restart.2));
    }

    use crate::flv::test_support::{nal_chain, FlvBuilder};

    /// The bytes of a recording and each keyframe as (offset, dts).
    type Recorded = (Vec<u8>, Vec<(u64, i64)>);

    /// A recording of `seconds` with a video frame each 40 ms, a keyframe each 2 s, and AAC frames of
    /// 1024 samples at 48000 Hz, each where `has_audio` says so. The audio lies `late` ms
    /// behind its video in the file, or in front of it. `config` is the time and the data of a new
    /// audio configuration.
    fn recorded(
        seconds: u32,
        late: i64,
        has_audio: impl Fn(u32) -> bool,
        config: Option<(u32, &[u8])>,
    ) -> Recorded {
        let end = seconds * 1000;
        // The place in the file, the order at one place, and the time.
        let mut frames: Vec<(i64, u32, u32)> = Vec::new();
        frames.extend(config.map(|(at, _)| (i64::from(at), 0, at)));
        frames.extend((0..end).step_by(40).map(|at| (i64::from(at), 1, at)));
        let times = (0..).map(|index: u32| (f64::from(index) * 1024.0 / 48.0).round() as u32);
        let times = times.take_while(|at| i64::from(*at) + late.max(0) < i64::from(end));
        frames.extend(
            times
                .filter(|at| has_audio(*at))
                .map(|at| (i64::from(at) + late, 2, at)),
        );
        frames.sort_unstable();
        let mut builder = FlvBuilder::new(true, true);
        builder.avc_config(0, 0);
        builder.aac_config(0);
        let mut keyframes = Vec::new();
        for (_, kind, at) in frames {
            match kind {
                0 => {
                    builder.tag(8, at, config.unwrap().1);
                }
                1 => {
                    let offset = builder.video(at, at % 2000 == 0, 0, 200);
                    if at % 2000 == 0 {
                        keyframes.push((offset, i64::from(at)));
                    }
                }
                _ => {
                    builder.audio(at, 60);
                }
            }
        }
        (builder.finish(), keyframes)
    }

    fn recording_with_audio_where(seconds: u32, has_audio: impl Fn(u32) -> bool) -> Recorded {
        recorded(seconds, 0, has_audio, None)
    }

    /// The audio frames that `written` holds after its head of `head_len` bytes, as (time, whether the
    /// frame is silence).
    fn audio_frames(written: &[u8], head_len: usize) -> Vec<(i64, bool)> {
        let mut stream = TagStream::new(&written[head_len..], 0);
        let mut buffer = Vec::new();
        let mut frames = Vec::new();
        while let Some(tag) = stream.next_tag(&mut buffer).unwrap() {
            if tag.header.kind == TagKind::Audio && tag.role.is_frame() {
                let data = &buffer[TAG_HEADER_LEN..buffer.len() - PREVIOUS_TAG_SIZE_LEN];
                frames.push((tag.dts(), data == [0xAF, 1, 0x21, 0, 0, 0, 0, 0x1C]));
            }
        }
        frames
    }

    fn audio_times(written: &[u8], head_len: usize) -> Vec<i64> {
        let frames = audio_frames(written, head_len);
        frames.into_iter().map(|(at, _)| at).collect()
    }

    /// The audio of the windows of `source` from its start, each of `limit_ms`, in the order in which
    /// they are written: the frames of each window. Fails when a time does not rise, also from one
    /// window to the next one.
    fn audio_of_windows(source: &Arc<FlvSource>, limit_ms: i64) -> Vec<Vec<(i64, bool)>> {
        let (mut offset, mut dts) = (source.head().first_frame_offset, 0);
        let mut windows = Vec::new();
        loop {
            let (outcome, written) = window_from(source, offset, dts, limit_ms);
            windows.push(audio_frames(&written, source.head_bytes_at(offset).len()));
            let Some(next) = outcome.next else {
                break;
            };
            (offset, dts) = (next.offset, next.pts_ms);
        }
        for pair in windows.concat().windows(2) {
            assert!(pair[0].0 < pair[1].0, "{pair:?}");
        }
        windows
    }

    #[test]
    fn a_window_of_a_recording_with_no_missing_audio_holds_the_bytes_of_the_file() {
        // Short holes and late audio are no missing audio.
        let some: [fn(u32) -> bool; 3] = [
            |_| true,
            |at| at % 3000 > 100,
            |at| !(5_600..6_050).contains(&at) && at > 400,
        ];
        for has_audio in some {
            let (bytes, keyframes) = recording_with_audio_where(20, has_audio);
            let dir = TestDirectory::new();
            let source = write_file(&dir, &bytes);
            for (first, last) in [(0, 3), (3, 6), (6, 9), (9, 10)] {
                let (offset, dts) = keyframes[first];
                let head = source.head_bytes_at(offset).len();
                let (_, written) = window_from(&source, offset, dts, 6_000);
                let end = keyframes
                    .get(last)
                    .map_or(bytes.len(), |(end, _)| *end as usize);
                assert!(written[head..] == bytes[offset as usize..end], "{first}");
            }
        }
        // A file with video only, and one with another codec.
        let (video_only, _) = recording_with(false, |_, _| {});
        let mut other = FlvBuilder::new(true, true);
        other.avc_config(0, 0);
        for at in 0..200 {
            other.video(at * 40, at % 50 == 0, 0, 200);
            if at < 20 {
                other.tag(8, at * 40, &[0x2F, 0xFF, 0xFB, 0x90, 0x00]);
            }
        }
        for bytes in [video_only, other.finish()] {
            let dir = TestDirectory::new();
            let source = write_file(&dir, &bytes);
            let start = source.head().first_frame_offset as usize;
            let (_, written) = whole_window(&source);
            let head = source.head_bytes_at(start as u64).len();
            assert!(written[head..] == bytes[start..]);
        }
    }

    #[test]
    fn two_windows_in_a_row_cover_a_hole_of_the_audio_at_each_place() {
        // The windows meet at the keyframe at 6000 ms.
        let holes = [
            (3_000, 9_000),
            (5_800, 9_000),
            (3_000, 6_300),
            (3_000, 6_000),
            (6_000, 9_000),
            (5_300, 6_700),
            (0, 7_000),
            (2_000, 90_000),
        ];
        for (from, to) in holes {
            let (bytes, _) = recording_with_audio_where(12, |at| !(from..to).contains(&at));
            let dir = TestDirectory::new();
            let source = write_file(&dir, &bytes);
            let windows = audio_of_windows(&source, 6_000);
            assert_eq!(windows.len(), 2);
            let covered = windows.concat();
            // The last picture starts at 11960 ms.
            assert_eq!(covered[0].0, 0, "{from} {to}");
            assert!(covered.last().is_some_and(|(last, _)| last + 21 > 11_960));
            for pair in covered.windows(2) {
                assert!(pair[1].0 - pair[0].0 <= 43, "{from} {to}: {pair:?}");
            }
            // The silence takes the place of no audio of the file.
            let real = covered
                .iter()
                .filter(|(_, silent)| !silent)
                .map(|(at, _)| *at);
            assert!(real.eq(audio_times(&bytes, 13)), "{from} {to}");
        }
    }

    #[test]
    fn windows_in_a_row_keep_the_audio_that_lies_behind_its_video_in_the_file() {
        for late in [1_000, 5_500, 7_000, 9_500] {
            let (bytes, _) = recorded(60, late, |_| true, None);
            let dir = TestDirectory::new();
            let windows = audio_of_windows(&write_file(&dir, &bytes), 20_000);
            assert_eq!(windows.len(), 3);
            for (index, window) in windows.iter().enumerate() {
                let silent = window.iter().filter(|(_, silent)| *silent);
                // Only the start of the recording loses audio, and the end of the file has none left.
                let kept = match index {
                    0 => silent.clone().all(|(at, _)| *at <= late - 5_000),
                    1 => silent.clone().count() == 0,
                    _ => silent.clone().all(|(at, _)| *at >= 60_000 - late - 21),
                };
                assert!(kept, "{late} {index}: {:?}", silent.collect::<Vec<_>>());
            }
        }
    }

    #[test]
    fn a_configuration_keeps_the_order_of_late_audio_in_two_windows() {
        // The configuration lies in front of the keyframe at 12000 ms, or in the middle of a GOP.
        for at in [12_000, 13_000] {
            for late in [1_000, 7_000] {
                let config = Some((at, &OTHER_AAC[..]));
                // The audio goes on, or its last frames lie in front of the configuration.
                for audio_end in [99_000, i64::from(at) - late - 100] {
                    let (bytes, _) = recorded(30, late, |time| i64::from(time) < audio_end, config);
                    let dir = TestDirectory::new();
                    let windows = audio_of_windows(&write_file(&dir, &bytes), 60_000);
                    assert_eq!(windows.len(), 2, "{at} {late} {audio_end}");
                    if audio_end == 99_000 && late == 1_000 {
                        assert!(windows[0].iter().all(|(_, silent)| !silent));
                    }
                }
            }
        }
    }

    #[test]
    fn a_hole_of_both_tracks_keeps_the_order_of_late_audio_in_two_windows() {
        // The window ends at the keyframe behind the hole, and the last second of the audio in front of
        // the hole lies behind that keyframe.
        let present = |at: u32| !(6_000..30_000).contains(&at);
        let mut builder = FlvBuilder::new(true, true);
        builder.avc_config(0, 0);
        builder.aac_config(0);
        let mut audio = (0..).map(|index: u32| (f64::from(index) * 1024.0 / 48.0).round() as u32);
        let mut audio = audio.by_ref().filter(|at| present(*at)).peekable();
        for (index, at) in (0..40_000)
            .step_by(40)
            .filter(|at| present(*at))
            .enumerate()
        {
            builder.video(at, index % 50 == 0, 0, 200);
            // 25 frames of 40 ms.
            let last = (index as u32).saturating_sub(25) * 40;
            let last = if last < 6_000 { last } else { last + 24_000 };
            while audio.peek().is_some_and(|time| *time < last) {
                builder.audio(audio.next().unwrap(), 60);
            }
        }
        let dir = TestDirectory::new();
        let windows = audio_of_windows(&write_file(&dir, &builder.finish()), 6_000);
        assert!(windows.len() > 1);
        let silent = |(at, silent): &&(i64, bool)| *silent && *at < 30_000;
        assert_eq!(windows.concat().iter().filter(silent).count(), 0);
    }

    #[test]
    fn audio_that_lies_in_front_of_its_video_gets_no_silence_in_two_windows() {
        for early in [1_000, 6_000, 9_500] {
            let (bytes, _) = recorded(40, -early, |_| true, None);
            let dir = TestDirectory::new();
            let windows = audio_of_windows(&write_file(&dir, &bytes), 20_000);
            assert_eq!(windows.len(), 2);
            assert!(
                windows.concat().iter().all(|(_, silent)| !silent),
                "{early}"
            );
        }
    }

    #[test]
    fn late_audio_that_comes_back_close_to_a_border_is_kept() {
        let (bytes, _) = recorded(80, 7_000, |at| !(45_000..58_240).contains(&at), None);
        let dir = TestDirectory::new();
        let windows = audio_of_windows(&write_file(&dir, &bytes), 20_000);
        assert_eq!(windows.len(), 4);
        // The start of the recording loses its first 2 s.
        let real = |frames: Vec<(i64, bool)>| {
            let kept = |(at, silent): &(i64, bool)| !silent && *at > 2_100;
            frames.into_iter().filter(kept).collect::<Vec<_>>()
        };
        assert_eq!(real(windows.concat()), real(audio_frames(&bytes, 13)));
    }

    #[test]
    fn an_audio_configuration_behind_silence_alone_passes() {
        // AAC-LC at 48000 Hz: two channels with the mark of an extension that is not in use, and one
        // channel. No keyframe comes behind the configuration.
        let same: &[u8] = &[0xAF, 0, 0x11, 0x90, 0x56, 0xE5, 0x00];
        let mono: &[u8] = &[0xAF, 0, 0x11, 0x88];
        let dir = TestDirectory::new();
        for config in [same, mono] {
            let (bytes, _) = recorded(10, 0, |at| at > 9_100, Some((9_000, config)));
            let source = write_file(&dir, &bytes);
            let (outcome, written) = whole_window(&source);
            assert!(outcome.reached_end);
            assert_eq!(outcome.next, None);
            let head = source.head_bytes_at(source.head().first_frame_offset).len();
            assert_eq!(
                written_frames(&written, head).0,
                written_frames(&bytes, 13).0
            );
            let audio = audio_frames(&written, head);
            assert!(audio[0].1, "silence comes first");
            let real = audio
                .iter()
                .filter(|(_, silent)| !silent)
                .map(|(at, _)| *at);
            assert!(real.eq(audio_times(&bytes, 13)));
            // Behind real audio, it ends the window.
            let (bytes, _) = recorded(12, 0, |_| true, Some((9_000, config)));
            let (outcome, _) = whole_window(&write_file(&dir, &bytes));
            assert_eq!(outcome.next.map(|next| next.pts_ms), Some(10_000));
        }
    }

    /// A writer that cancels its window when it holds `at` bytes.
    struct Canceling<'a> {
        bytes: Vec<u8>,
        at: usize,
        cancel: &'a AtomicBool,
    }

    impl Write for Canceling<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.bytes.extend_from_slice(bytes);
            if self.bytes.len() >= self.at {
                self.cancel.store(true, Ordering::SeqCst);
            }
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_canceled_window_ends_with_no_silence() {
        let (bytes, _) = recording_with_audio_where(12, |_| false);
        let dir = TestDirectory::new();
        let source = write_file(&dir, &bytes);
        let start = source.head().first_frame_offset;
        let cancel = AtomicBool::new(false);
        let mut video = Canceling {
            bytes: Vec::new(),
            at: bytes.len() * 3 / 4,
            cancel: &cancel,
        };
        write_slice(
            &slice(&source, start, 0, 60_000),
            &mut video,
            None::<Vec<u8>>,
            &cancel,
            &AtomicBool::new(false),
        );
        let head = source.head_bytes_at(start).len();
        let (frames, audio) = (
            written_frames(&video.bytes, head).0,
            audio_times(&video.bytes, head),
        );
        // `written_frames` counts in steps of 33 ms.
        let last = i64::from(*frames.last().unwrap()) * 33;
        assert!((6_000..11_000).contains(&last), "{last}");
        assert!(audio
            .last()
            .is_some_and(|at| (last - 5_100..last - 4_900).contains(at)));
    }

    #[test]
    fn the_pcm_process_gets_the_silence_too() {
        let (bytes, _) = recording_with_audio_where(12, |at| at < 5_000);
        let dir = TestDirectory::new();
        let source = write_file(&dir, &bytes);
        let start = source.head().first_frame_offset;
        let mut video = Vec::new();
        let mut pcm = Vec::new();
        write_slice(
            &slice(&source, start, 0, 60_000),
            &mut video,
            Some(&mut pcm),
            &AtomicBool::new(false),
            &AtomicBool::new(false),
        );
        let times = audio_times(&video, source.head_bytes_at(start).len());
        assert!(times.last().is_some_and(|last| *last > 11_900));
        assert_eq!(video, pcm);
    }

    #[test]
    fn a_real_window_with_missing_audio_has_audio_for_its_whole_video() {
        let Some(ffmpeg) = ffmpeg() else {
            return;
        };
        let dir = TestDirectory::new();
        let sample = std::fs::read(sample_flv(&ffmpeg, &dir)).unwrap();
        for missing in [0..4_000, 4_000..60_000, 0..60_000] {
            // The sample without the audio frames of that time.
            let mut bytes = sample[..13].to_vec();
            let mut stream = TagStream::new(&sample[13..], 13);
            let mut buffer = Vec::new();
            while let Some(tag) = stream.next_tag(&mut buffer).unwrap() {
                let audio = tag.header.kind == TagKind::Audio && tag.role.is_frame();
                if !(audio && missing.contains(&tag.dts())) {
                    bytes.extend_from_slice(&buffer);
                }
            }
            let source = write_file(&dir, &bytes);
            let handle = handle();
            let sink = Recorder::new();
            *sink.handle.lock().unwrap() = Some(handle.clone());
            start_flv_window(
                &ffmpeg,
                slice(&source, source.head().first_frame_offset, 0, 60_000),
                &flv_remux_arguments(AudioMode::Copy),
                None,
                handle,
                sink.clone(),
                Box::new(|| {}),
                Box::new(|| {}),
            )
            .unwrap();
            let end = sink.wait_end();
            assert_eq!(end.status, EndStatus::Complete, "{:?}", end.detail);
            let window = dir.path.join("window.mp4");
            std::fs::write(&window, &*sink.bytes.lock().unwrap()).unwrap();
            let decoded = command_without_console(&ffmpeg)
                .args(["-v", "error", "-i"])
                .arg(&window)
                .args(["-map", "0:a", "-ac", "1", "-f", "s16le", "-"])
                .output()
                .unwrap();
            assert!(
                decoded.stderr.is_empty(),
                "{:?}",
                String::from_utf8_lossy(&decoded.stderr)
            );
            let (pairs, _) = decoded.stdout.as_chunks::<2>();
            let samples: Vec<_> = pairs.iter().map(|pair| i16::from_le_bytes(*pair)).collect();
            let seconds = samples.len() as f64 / 48_000.0;
            assert!(
                (11.95..12.15).contains(&seconds),
                "{missing:?}: {seconds} s"
            );
            // The part in the middle of the hole is silent, and the rest has its tone.
            for second in [2, 8] {
                let part = &samples[second * 48_000..second * 48_000 + 24_000];
                let loud = part.iter().any(|sample| sample.unsigned_abs() > 1000);
                assert_eq!(
                    loud,
                    !missing.contains(&(second as i64 * 1000)),
                    "{missing:?}"
                );
            }
        }
    }

    /// The data of a configuration of AAC at 44100 Hz, which differs from the one of
    /// `FlvBuilder::aac_config` at 48000 Hz.
    const OTHER_AAC: [u8; 4] = [0xAF, 0, 0x12, 0x10];

    /// A recording of 120 frames, 33 ms apart, with a keyframe each 30 frames and, with `audio`, an
    /// audio frame after each video frame. In front of frame 60, `reconnect` writes its tags. The
    /// answer holds the bytes and the offset of each keyframe.
    fn recording_with(
        audio: bool,
        reconnect: impl Fn(&mut FlvBuilder, u32),
    ) -> (Vec<u8>, Vec<u64>) {
        let mut builder = FlvBuilder::new(audio, true);
        if audio {
            builder.aac_config(0);
        }
        builder.avc_config(0, 0);
        let mut keyframes = Vec::new();
        for frame in 0..120u32 {
            if frame == 60 {
                reconnect(&mut builder, frame * 33);
            }
            let offset = builder.video(frame * 33, frame % 30 == 0, 0, 500);
            if frame % 30 == 0 {
                keyframes.push(offset);
            }
            if audio {
                builder.audio(frame * 33 + 10, 100);
            }
        }
        (builder.finish(), keyframes)
    }

    /// A video-only recording of 120 frames with a configuration at frame 60 with `marker`, and
    /// the offset of that configuration.
    fn recording_with_a_config_at_frame_60(marker: u8) -> (Vec<u8>, u64) {
        let config = std::cell::Cell::new(0);
        let (bytes, _) = recording_with(false, |builder, at| {
            config.set(builder.avc_config(at, marker));
        });
        (bytes, config.get())
    }

    /// Write the window of `source` from its first frame, with no limit.
    fn whole_window(source: &Arc<FlvSource>) -> (WriterOutcome, Vec<u8>) {
        window_from(source, source.head().first_frame_offset, 0, 600_000)
    }

    #[test]
    fn the_writer_stops_writing_at_a_new_configuration_and_names_the_keyframe_after_it() {
        let dir = TestDirectory::new();
        let (bytes, config) = recording_with_a_config_at_frame_60(1);
        let source = write_file(&dir, &bytes);
        let start = source.head().first_frame_offset;
        let (outcome, video) = whole_window(&source);
        assert!(!outcome.reached_end);
        assert!(!outcome.non_monotonic);
        // The window holds the head and the tags up to the new configuration, and nothing after.
        let head = source.head_bytes_at(start);
        assert_eq!(&video[..head.len()], head.as_slice());
        assert_eq!(
            &video[head.len()..],
            &bytes[start as usize..config as usize]
        );
        // The next window starts at the keyframe after it, with a head that holds it.
        let next = outcome.next.unwrap();
        let keyframe = source.tag_at(next.offset).unwrap().unwrap();
        assert!(keyframe.is_keyframe());
        assert_eq!((keyframe.dts(), next.pts_ms), (60 * 33, 60 * 33));
        assert!(source.has_config_change());
        assert_ne!(source.window_head(next.offset, None).unwrap(), head);
    }

    #[test]
    fn a_reconnect_that_changes_both_configurations_gives_the_next_window_both() {
        let dir = TestDirectory::new();
        let (bytes, keyframes) = recording_with(true, |builder, at| {
            builder.tag(8, at, &OTHER_AAC);
            builder.avc_config(at, 1);
        });
        let source = write_file(&dir, &bytes);
        let (outcome, _) = whole_window(&source);
        // The writer stops at the configuration of the audio, and it records the one of the
        // video on its way to the keyframe.
        let next = outcome.next.unwrap();
        assert_eq!(next.offset, keyframes[2]);
        let head = source.window_head(next.offset, None).unwrap();
        let configs = head_configs(&head);
        assert!(configs.contains(&(TagKind::Audio, OTHER_AAC.to_vec())));
        assert!(configs.contains(&(TagKind::Video, vec![0x17, 0, 0, 0, 0, 1, 0x64, 0, 1])));
    }

    #[test]
    fn a_configuration_of_the_audio_after_the_keyframe_goes_into_the_head_of_its_window() {
        let dir = TestDirectory::new();
        // FFmpeg's flv muxer writes the new configuration of a stream in front of its next
        // packet, so the one of the audio can follow the keyframe.
        let (mut bytes, keyframes) = recording_with(true, |builder, at| {
            builder.avc_config(at, 1);
        });
        // Put the new configuration of the audio right after the keyframe at frame 60.
        let keyframe = keyframes[2] as usize;
        let after = keyframe + 11 + 500 + 4;
        let mut audio_config = FlvBuilder::new(false, false);
        audio_config.tag(8, 60 * 33, &OTHER_AAC);
        let tag = audio_config.finish()[13..].to_vec();
        bytes.splice(after..after, tag);
        let source = write_file(&dir, &bytes);
        let (outcome, _) = whole_window(&source);
        let next = outcome.next.unwrap();
        assert_eq!(next.offset, keyframes[2]);
        let head = source.window_head(next.offset, None).unwrap();
        assert!(head_configs(&head).contains(&(TagKind::Audio, OTHER_AAC.to_vec())));
    }

    #[test]
    fn a_new_configuration_with_no_keyframe_after_it_reaches_the_end() {
        let dir = TestDirectory::new();
        let mut builder = FlvBuilder::new(false, true);
        builder.avc_config(0, 0);
        for frame in 0..120u32 {
            if frame == 100 {
                builder.avc_config(frame * 33, 1);
            }
            builder.video(frame * 33, frame % 30 == 0, 0, 500);
        }
        let source = write_file(&dir, &builder.finish());
        let (outcome, _) = whole_window(&source);
        assert!(outcome.reached_end);
        assert_eq!(outcome.next, None);
    }

    #[test]
    fn a_restart_after_a_new_configuration_is_found() {
        let dir = TestDirectory::new();
        let mut builder = FlvBuilder::new(false, true);
        builder.avc_config(0, 0);
        for frame in 0..120u32 {
            // A reconnect writes a new configuration and starts its timestamps again.
            if frame == 60 {
                builder.avc_config(0, 1);
            }
            // The restart lies more than the 10 s of `DECREASE_LIMIT_MS` back.
            let dts = if frame < 60 {
                20_000 + frame * 33
            } else {
                (frame - 60) * 33
            };
            builder.video(dts, frame % 30 == 0, 0, 500);
        }
        let source = write_file(&dir, &builder.finish());
        let (outcome, _) = whole_window(&source);
        assert!(outcome.non_monotonic);
        assert!(source.non_monotonic());
        // The next window walks from the restart to the keyframe there.
        let next = outcome.next.unwrap();
        let keyframe = source
            .next_keyframe_from(next.offset, None)
            .unwrap()
            .unwrap();
        assert_eq!(keyframe.dts, 0);
    }

    #[test]
    fn the_reader_waits_for_a_writer_that_reads_on_to_the_next_keyframe() {
        let (sender, receiver) = mpsc::channel();
        let draining = AtomicBool::new(true);
        let window = handle();
        thread::spawn(move || {
            thread::sleep(EXIT_WAIT + Duration::from_millis(200));
            let _ = sender.send(WriterOutcome {
                reached_end: true,
                ..WriterOutcome::default()
            });
        });
        let outcome = wait_for_writer(&receiver, &draining, &window).unwrap();
        assert!(outcome.reached_end);
    }

    #[test]
    fn the_writer_passes_a_copy_of_the_configuration_of_its_head() {
        let dir = TestDirectory::new();
        let source = write_file(&dir, &recording_with_a_config_at_frame_60(0).0);
        let start = source.head().first_frame_offset;
        let outcome = write_slice(
            &slice(&source, start, 0, 600_000),
            Vec::new(),
            None::<Vec<u8>>,
            &AtomicBool::new(false),
            &AtomicBool::new(false),
        );
        assert!(outcome.reached_end);
        assert_eq!(outcome.next, None);
    }

    #[test]
    fn the_configurations_of_a_head_are_its_tags_after_the_header() {
        let dir = TestDirectory::new();
        let source = write_file(&dir, &recording_with_a_config_at_frame_60(1).0);
        let head = source.head_bytes_at(source.head().first_frame_offset);
        let configs = head_configs(&head);
        assert_eq!(configs.len(), 1);
        assert_eq!(configs[0].0, TagKind::Video);
        assert!(head_configs(&head[..20]).is_empty());
        assert!(head_configs(&[]).is_empty());
    }

    #[test]
    fn the_writer_stops_at_a_damaged_tag_and_a_truncated_end() {
        let recording = crate::flv::test_support::recording(
            &crate::flv::test_support::RecordingOptions::default(),
        );
        let start = recording.first_frame_offset;
        let damaged_at = recording.frames[100].0;
        let mut damaged = recording.bytes.clone();
        // A wrong stream id makes the tag header invalid.
        damaged[damaged_at as usize + 9] = 7;
        let dir = TestDirectory::new();
        let source = write_file(&dir, &damaged);
        let outcome = write_slice(
            &slice(&source, start, 0, 600_000),
            Vec::new(),
            None::<Vec<u8>>,
            &AtomicBool::new(false),
            &AtomicBool::new(false),
        );
        assert!(outcome.damaged);
        let after = recording
            .keyframes
            .iter()
            .find(|k| k.offset > damaged_at)
            .unwrap();
        let next = outcome.next.unwrap();
        let keyframe = source
            .next_keyframe_from(next.offset, None)
            .unwrap()
            .unwrap();
        assert_eq!(keyframe.offset, after.offset);

        let mut truncated = recording.bytes.clone();
        truncated.truncate(truncated.len() - 40);
        let other = TestDirectory::new();
        let source = write_file(&other, &truncated);
        let outcome = write_slice(
            &slice(&source, start, 0, 600_000),
            Vec::new(),
            None::<Vec<u8>>,
            &AtomicBool::new(false),
            &AtomicBool::new(false),
        );
        assert!(outcome.reached_end);
        assert!(!outcome.damaged);
    }

    #[test]
    fn the_writer_reads_a_grown_file_as_the_file_cut_at_the_limit_of_its_source() {
        let recording = crate::flv::test_support::recording(
            &crate::flv::test_support::RecordingOptions::default(),
        );
        let start = recording.first_frame_offset;
        // Inside the last tag, as the size of a recording that a recorder still writes.
        let cut = recording.bytes.len() - 40;
        let write = |source: &Arc<FlvSource>| {
            let mut video = Vec::new();
            let outcome = write_slice(
                &slice(source, start, 0, 600_000),
                &mut video,
                None::<Vec<u8>>,
                &AtomicBool::new(false),
                &AtomicBool::new(false),
            );
            (outcome, video)
        };

        let dir = TestDirectory::new();
        let path = dir.path.join("growing.flv");
        std::fs::write(&path, &recording.bytes).unwrap();
        let grown = Arc::new(FlvSource::open_within(&path, cut as u64, None).unwrap());
        let (outcome, video) = write(&grown);

        let other = TestDirectory::new();
        let (cut_outcome, cut_video) = write(&write_file(&other, &recording.bytes[..cut]));

        assert!(outcome.reached_end);
        assert!(!outcome.damaged);
        assert_eq!(outcome, cut_outcome);
        assert_eq!(video, cut_video);
    }

    /// The data of the frame that a recording that was cut ends with: a NAL unit length of 202
    /// and no unit after it.
    const CUT_FRAME: [u8; 4] = [0, 0, 0, 0xCA];

    /// A recording of 120 frames, 33 ms apart, whose NAL units carry a length of 4 bytes, with a
    /// keyframe each 30 frames and an audio frame after each video frame. The frames in
    /// `malformed` hold [`CUT_FRAME`]. With `config_at_50`, another configuration comes in front
    /// of frame 50. The answer holds the bytes and the offset of each video frame.
    fn checked_recording(malformed: &[u32], config_at_50: bool) -> (Vec<u8>, Vec<u64>) {
        let mut builder = FlvBuilder::new(true, true);
        builder.aac_config(0);
        builder.avcc_config(0, 4, 0);
        let mut frames = Vec::new();
        for frame in 0..120u32 {
            if config_at_50 && frame == 50 {
                builder.avcc_config(frame * 33, 4, 1);
            }
            let units = if malformed.contains(&frame) {
                CUT_FRAME.to_vec()
            } else {
                nal_chain(4, &[12, 300])
            };
            frames.push(builder.video_units(frame * 33, frame % 30 == 0, 0, &units));
            builder.audio(frame * 33 + 10, 100);
        }
        (builder.finish(), frames)
    }

    /// The video frames that `video` holds after its head of `head_len` bytes, as their index in
    /// a recording of frames 33 ms apart, and the number of its audio frames.
    fn written_frames(video: &[u8], head_len: usize) -> (Vec<u32>, usize) {
        let mut stream = TagStream::new(&video[head_len..], 0);
        let mut buffer = Vec::new();
        let mut frames = Vec::new();
        let mut audio = 0;
        while let Some(tag) = stream.next_tag(&mut buffer).unwrap() {
            if tag.header.kind == TagKind::Video && tag.role.is_frame() {
                frames.push(u32::try_from(tag.dts()).unwrap() / 33);
            } else if tag.header.kind == TagKind::Audio && tag.role.is_frame() {
                audio += 1;
            }
        }
        (frames, audio)
    }

    /// Write the window of `source` from `offset` at `dts`, up to `limit_ms`.
    fn window_from(
        source: &Arc<FlvSource>,
        offset: u64,
        dts: i64,
        limit_ms: i64,
    ) -> (WriterOutcome, Vec<u8>) {
        let mut video = Vec::new();
        let outcome = write_slice(
            &slice(source, offset, dts, limit_ms),
            &mut video,
            None::<Vec<u8>>,
            &AtomicBool::new(false),
            &AtomicBool::new(false),
        );
        (outcome, video)
    }

    #[test]
    fn the_writer_leaves_out_the_video_from_a_cut_frame_up_to_the_next_keyframe() {
        let dir = TestDirectory::new();
        let source = write_file(&dir, &checked_recording(&[40], false).0);
        let start = source.head().first_frame_offset;
        let mut video = Vec::new();
        let mut pcm = Vec::new();
        let outcome = write_slice(
            &slice(&source, start, 0, 600_000),
            &mut video,
            Some(&mut pcm),
            &AtomicBool::new(false),
            &AtomicBool::new(false),
        );
        assert!(outcome.reached_end);
        assert_eq!(outcome.next, None);
        let (frames, audio) = written_frames(&video, source.head_bytes_at(start).len());
        assert_eq!(frames, (0..40).chain(60..120).collect::<Vec<_>>());
        assert_eq!(audio, 120);
        // The PCM process takes the same bytes, so its audio goes on through the stretch.
        assert_eq!(video, pcm);
    }

    #[test]
    fn video_left_out_does_not_count_toward_the_byte_limit() {
        let dir = TestDirectory::new();
        let (bytes, offsets) = checked_recording(&[40], false);
        let source = write_file(&dir, &bytes);
        let start = source.head().first_frame_offset;
        // Counted with frames 40 to 59, the bytes in front of keyframe 90 would reach the limit.
        let outcome = write_slice(
            &FlvSlice {
                limit_bytes: offsets[90] - start - 1,
                ..slice(&source, start, 0, 600_000)
            },
            Vec::new(),
            None::<Vec<u8>>,
            &AtomicBool::new(false),
            &AtomicBool::new(false),
        );
        assert!(outcome.reached_end);
        assert_eq!(outcome.next, None);
    }

    #[test]
    fn a_cut_last_frame_leaves_the_rest_of_the_window_whole() {
        // A recording that was cut: only its last frame goes, and the audio after it stays.
        let dir = TestDirectory::new();
        let source = write_file(&dir, &checked_recording(&[119], false).0);
        let start = source.head().first_frame_offset;
        let (outcome, video) = whole_window(&source);
        assert!(outcome.reached_end);
        assert_eq!(outcome.next, None);
        let (frames, audio) = written_frames(&video, source.head_bytes_at(start).len());
        assert_eq!(frames, (0..119).collect::<Vec<_>>());
        assert_eq!(audio, 120);
    }

    #[test]
    fn a_window_whose_start_keyframe_is_cut_starts_its_video_at_the_next_keyframe() {
        let dir = TestDirectory::new();
        let (bytes, offsets) = checked_recording(&[30], false);
        let source = write_file(&dir, &bytes);
        let (outcome, video) = window_from(&source, offsets[30], 30 * 33, 600_000);
        assert!(outcome.reached_end);
        let (frames, audio) = written_frames(&video, source.head_bytes_at(offsets[30]).len());
        assert_eq!(frames, (60..120).collect::<Vec<_>>());
        assert_eq!(audio, 90);
    }

    #[test]
    fn a_window_ends_neither_at_a_cut_keyframe_nor_at_the_keyframe_after_a_cut() {
        // The time limit of 900 ms lies at keyframe 30.
        let dir = TestDirectory::new();
        let (bytes, offsets) = checked_recording(&[30], false);
        let source = write_file(&dir, &bytes);
        let start = source.head().first_frame_offset;
        let (outcome, _) = window_from(&source, start, 0, 900);
        assert_eq!(outcome.next.map(|next| next.offset), Some(offsets[90]));

        let other = TestDirectory::new();
        let (bytes, offsets) = checked_recording(&[20], false);
        let source = write_file(&other, &bytes);
        let start = source.head().first_frame_offset;
        let (outcome, _) = window_from(&source, start, 0, 900);
        assert_eq!(outcome.next.map(|next| next.offset), Some(offsets[60]));
    }

    #[test]
    fn a_new_configuration_after_a_cut_frame_still_ends_the_window_at_the_next_keyframe() {
        let dir = TestDirectory::new();
        let (bytes, offsets) = checked_recording(&[40], true);
        let source = write_file(&dir, &bytes);
        let (outcome, _) = whole_window(&source);
        assert_eq!(outcome.next.map(|next| next.offset), Some(offsets[60]));
        assert!(source.has_config_change());

        // The window after a new configuration checks with its own head, so the read on after
        // the configuration ends at a cut keyframe too.
        let other = TestDirectory::new();
        let (bytes, offsets) = checked_recording(&[40, 60], true);
        let source = write_file(&other, &bytes);
        let (outcome, _) = whole_window(&source);
        assert_eq!(outcome.next.map(|next| next.offset), Some(offsets[60]));
    }

    #[test]
    fn the_frames_of_a_real_encoder_split_into_nal_units() {
        let Some(ffmpeg) = ffmpeg() else {
            return;
        };
        let dir = TestDirectory::new();
        let path = sample_flv(&ffmpeg, &dir);
        let source = Arc::new(FlvSource::open(&path, None).unwrap());
        let start = source.head().first_frame_offset;
        let head = source.head_bytes_at(start);
        let (_, config) = head_configs(&head)
            .into_iter()
            .find(|(kind, _)| *kind == TagKind::Video)
            .unwrap();
        assert_eq!(nal_length_size(&config), Some(4));
        let (outcome, video) = window_from(&source, start, 0, 600_000);
        assert!(outcome.reached_end);
        // Every frame passed the check, so the window holds every byte of the file.
        let len = std::fs::metadata(&path).unwrap().len() as usize;
        assert_eq!(video.len(), head.len() + len - start as usize);
    }

    #[test]
    fn a_scan_for_configurations_skips_what_a_window_read() {
        let recording = crate::flv::test_support::recording(
            &crate::flv::test_support::RecordingOptions::default(),
        );
        let dir = TestDirectory::new();
        let source = write_file(&dir, &recording.bytes);
        let (outcome, _) = whole_window(&source);
        assert!(outcome.reached_end);
        let last = recording.keyframes.last().unwrap();
        let nothing = crate::flv::ConfigScan {
            found: 0,
            bytes_read: 0,
            unread: None,
        };
        assert_eq!(source.rescan_configs(last.offset, None).unwrap(), nothing);

        // A window that read on past a new configuration recorded it and the tags up to the next
        // keyframe, so the scan in front of that keyframe reads nothing either.
        let other = TestDirectory::new();
        let (bytes, config) = recording_with_a_config_at_frame_60(1);
        let source = write_file(&other, &bytes);
        let (outcome, _) = whole_window(&source);
        let next = outcome.next.unwrap();
        assert_eq!(source.rescan_configs(next.offset, None).unwrap(), nothing);
        assert_eq!(source.configs_at(next.offset)[0].offset, config);
    }

    #[test]
    fn a_broken_pcm_writer_does_not_stop_the_video() {
        let recording = crate::flv::test_support::recording(
            &crate::flv::test_support::RecordingOptions::default(),
        );
        let dir = TestDirectory::new();
        let source = write_file(&dir, &recording.bytes);
        let start = source.head().first_frame_offset;
        let mut video = Vec::new();
        let outcome = write_slice(
            &slice(&source, start, 0, 600_000),
            &mut video,
            Some(Broken),
            &AtomicBool::new(false),
            &AtomicBool::new(false),
        );
        assert!(outcome.reached_end);
        let head = source.head_bytes_at(start);
        assert_eq!(
            video.len(),
            head.len() + recording.bytes.len() - start as usize
        );
    }

    /// A sink whose first piece waits until the test lets it go, so the window is still running
    /// when the test kills it.
    struct Held {
        released: AtomicBool,
        end: Mutex<Option<EndMessage>>,
    }

    impl WindowSink for Held {
        fn chunk(&self, _bytes: Vec<u8>) -> bool {
            let deadline = Instant::now() + Duration::from_secs(30);
            while !self.released.load(Ordering::SeqCst) && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            true
        }

        fn end(&self, message: &EndMessage) {
            *self.end.lock().unwrap() = Some(message.clone());
        }
    }

    #[test]
    fn a_killed_window_ends_as_canceled() {
        let Some(ffmpeg) = ffmpeg() else {
            return;
        };
        let dir = TestDirectory::new();
        let path = sample_flv(&ffmpeg, &dir);
        let source = Arc::new(FlvSource::open(&path, None).unwrap());
        let start = source.head().first_frame_offset;
        let handle = handle();
        let sink = Arc::new(Held {
            released: AtomicBool::new(false),
            end: Mutex::new(None),
        });
        start_flv_window(
            &ffmpeg,
            slice(&source, start, 0, 60_000),
            &flv_remux_arguments(AudioMode::Copy),
            None,
            handle.clone(),
            sink.clone(),
            Box::new(|| {}),
            Box::new(|| {}),
        )
        .unwrap();
        thread::sleep(Duration::from_millis(300));
        handle.kill();
        sink.released.store(true, Ordering::SeqCst);
        let deadline = Instant::now() + Duration::from_secs(30);
        let end = loop {
            if let Some(end) = sink.end.lock().unwrap().clone() {
                break end;
            }
            assert!(Instant::now() < deadline, "the window did not end");
            thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(end.status, EndStatus::Canceled);
    }

    #[test]
    fn a_seek_window_reads_its_part_of_a_matroska_file() {
        let Some(ffmpeg) = ffmpeg() else {
            return;
        };
        let dir = TestDirectory::new();
        let flv = sample_flv(&ffmpeg, &dir);
        let mkv = dir.path.join("sample.mkv");
        let status = command_without_console(&ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
            .arg(&flv)
            .args(["-c", "copy"])
            .arg(&mkv)
            .status()
            .unwrap();
        assert!(status.success());
        let handle = handle();
        let sink = Recorder::new();
        *sink.handle.lock().unwrap() = Some(handle.clone());
        start_seek_window(
            &ffmpeg,
            &seek_remux_arguments(
                &mkv,
                SeekContainer::Matroska,
                Some(5.0),
                3.0,
                AudioMode::Copy,
                Some(1),
                true,
            ),
            handle,
            sink.clone(),
            Box::new(|| {}),
        )
        .unwrap();
        let end = sink.wait_end();
        assert_eq!(end.status, EndStatus::Complete, "{:?}", end.detail);
        let bytes = sink.bytes.lock().unwrap().clone();
        assert_eq!(&bytes[4..8], b"ftyp");
    }

    /// An MPEG-TS with a keyframe each second and 4 s of each size.
    fn ts_with_sizes(ffmpeg: &Path, dir: &TestDirectory, sizes: &[&str]) -> PathBuf {
        let parts: Vec<_> = sizes.iter().map(|size| (*size, "")).collect();
        ts_with_parts(ffmpeg, dir, &parts)
    }

    /// The same for parts that are each a size and more options of the encoder.
    fn ts_with_parts(ffmpeg: &Path, dir: &TestDirectory, parts: &[(&str, &str)]) -> PathBuf {
        let mut bytes = Vec::new();
        for (part, (size, options)) in parts.iter().enumerate() {
            let path = dir.path.join(format!("part{part}.ts"));
            let video = format!("testsrc2=size={size}:rate=30:duration=4");
            let offset = (part * 4 + 1).to_string();
            let status = command_without_console(ffmpeg)
                .args(["-hide_banner", "-loglevel", "error", "-y"])
                .args(["-f", "lavfi", "-i", &video])
                .args(["-f", "lavfi", "-i", "sine=sample_rate=48000:duration=4"])
                .args(["-c:v", "libx264", "-preset", "ultrafast"])
                .args(options.split_whitespace())
                .args(["-bf", "2", "-g", "30", "-c:a", "aac"])
                .args(["-output_ts_offset", &offset])
                .arg(&path)
                .status()
                .unwrap();
            assert!(status.success());
            bytes.extend(std::fs::read(&path).unwrap());
        }
        let path = dir.path.join("sizes.ts");
        std::fs::write(&path, bytes).unwrap();
        path
    }

    /// An FLV with the pictures of [`ts_with_sizes`], where each size starts with a configuration tag.
    fn flv_with_sizes(ffmpeg: &Path, dir: &TestDirectory, sizes: &[&str]) -> PathBuf {
        let mut bytes = Vec::new();
        for (part, size) in sizes.iter().enumerate() {
            let path = dir.path.join(format!("part{part}.flv"));
            let video = format!("testsrc2=size={size}:rate=30:duration=4");
            let status = command_without_console(ffmpeg)
                .args(["-hide_banner", "-loglevel", "error", "-y"])
                .args(["-f", "lavfi", "-i", &video])
                .args(["-f", "lavfi", "-i", "sine=sample_rate=48000:duration=4"])
                .args(["-c:v", "libx264", "-preset", "ultrafast"])
                .args(["-bf", "2", "-g", "30", "-c:a", "aac"])
                .args(["-output_ts_offset", &(part * 4 + 1).to_string()])
                .arg(&path)
                .status()
                .unwrap();
            assert!(status.success());
            let file = std::fs::read(&path).unwrap();
            let (head, mut tags) = file.split_at(9 + PREVIOUS_TAG_SIZE_LEN);
            if part == 0 {
                bytes.extend(head);
            }
            while tags.len() > TAG_HEADER_LEN {
                let size = u32::from_be_bytes([0, tags[1], tags[2], tags[3]]) as usize;
                let (tag, rest) = tags.split_at(TAG_HEADER_LEN + size + PREVIOUS_TAG_SIZE_LEN);
                // A second script tag has no place in the middle.
                if part == 0 || tag[0] != 18 {
                    bytes.extend(tag);
                }
                tags = rest;
            }
        }
        let path = dir.path.join("sizes.flv");
        std::fs::write(&path, bytes).unwrap();
        path
    }

    /// The copy of `recording` in an MP4, with its probe.
    fn mp4_copy(ffmpeg: &Path, recording: &Path) -> (PathBuf, MediaProbe) {
        let path = recording.with_extension("mp4");
        let status = command_without_console(ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
            .arg(recording)
            .args(["-c", "copy"])
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        let size = std::fs::metadata(&path).unwrap().len();
        let ffprobe = ffmpeg.with_file_name(if cfg!(windows) {
            "ffprobe.exe"
        } else {
            "ffprobe"
        });
        let probe = crate::ffmpeg::probe_media_up_to(&ffprobe, &path, size).unwrap();
        (path, probe)
    }

    /// A copy of an FLV has a sample entry for each size, and a copy of an MPEG-TS has the new sets in
    /// its keyframes.
    #[test]
    fn a_change_in_an_mp4_is_found_and_its_windows_get_a_header() {
        let Some(ffmpeg) = ffmpeg() else {
            return;
        };
        let dir = TestDirectory::new();
        let make: [fn(&Path, &TestDirectory, &[&str]) -> PathBuf; 2] =
            [flv_with_sizes, ts_with_sizes];
        for (form, make) in make.into_iter().enumerate() {
            for (sizes, second) in [
                (["320x180", "320x240"], Some([320, 240])),
                (["320x180", "320x180"], None),
            ] {
                let (path, probe) = mp4_copy(&ffmpeg, &make(&ffmpeg, &dir, &sizes));
                let what = format!("form {form}, {sizes:?}");
                let changes = |probe: &MediaProbe| {
                    read_facts(&ffmpeg, &path, probe, HEADER_WAIT * 4).changes_picture
                };
                assert_eq!(changes(&probe), second.is_some(), "{what}");
                // The page plays another codec or container as before, so it needs no answer.
                let mut other = probe.clone();
                other.video_codec = "hevc".to_owned();
                assert!(!changes(&other));
                other = probe.clone();
                other.format_names = vec!["matroska".to_owned()];
                assert!(!changes(&other));
                // The windows do not turn a picture, and they need audio beside the pictures.
                other = probe.clone();
                other.has_display_matrix = true;
                assert!(!changes(&other));
                // The start of a video of 20 s, and the start and the length of an audio stream, in
                // milliseconds.
                for (start, audio_start, length, fits) in [
                    (0, Some(900), Some(19_100), true),
                    (200, Some(1100), Some(19_100), true),
                    (200, Some(1101), Some(19_100), false),
                    (200, None, Some(19_100), false),
                    (200, Some(200), Some(15_000), true),
                    (200, Some(1100), Some(14_100), true),
                    (200, Some(200), Some(14_999), false),
                    (200, Some(200), None, false),
                ] {
                    let time = |milliseconds| Rational::new(milliseconds, 1000);
                    let ticks = |milliseconds| milliseconds * probe.video_time_base.den() / 1000;
                    other = probe.clone();
                    other.video_start_pts = Some(Pts::new(ticks(start)));
                    other.video_duration_ticks = TickCount::new(ticks(20_000));
                    // The first stream goes with the video, and the second one tells the answer.
                    let audio = &mut other.audio_stream_probes;
                    audio[0].start_time = time(start);
                    audio[0].duration = time(20_000);
                    audio.push(audio[0].clone());
                    audio[1].start_time = audio_start.and_then(time);
                    audio[1].duration = length.and_then(time);
                    let what = format!("{what}, {start}: {audio_start:?} {length:?}");
                    assert_eq!(changes(&other), fits && second.is_some(), "{what}");
                }
                let video_stream = probe.video_stream_index;
                for seek in [None, Some(5.5)] {
                    let arguments = seek_remux_arguments(
                        &path,
                        SeekContainer::Mp4 { video_stream },
                        seek,
                        65.0,
                        AudioMode::Copy,
                        probe.audio.as_ref().map(|audio| audio.index),
                        true,
                    );
                    let window = handle();
                    let sink = Recorder::new();
                    *sink.handle.lock().unwrap() = Some(window.clone());
                    start_seek_window(&ffmpeg, &arguments, window, sink.clone(), Box::new(|| {}))
                        .unwrap();
                    let end = sink.wait_end();
                    assert_eq!(end.status, EndStatus::Complete, "{:?}", end.detail);
                    without_second_header(&sink, second, &format!("{what} from {seek:?}"));
                }
            }
        }
    }

    /// FFmpeg cuts a copy at any time, also inside of a picture, and starts it at the keyframe in front.
    #[test]
    fn a_cut_mp4_gives_the_time_of_its_first_picture() {
        let Some(ffmpeg) = ffmpeg() else {
            return;
        };
        let dir = TestDirectory::new();
        let run = |arguments: &[&str], output: &Path| {
            let status = command_without_console(&ffmpeg)
                .args(["-hide_banner", "-loglevel", "error", "-y"])
                .args(arguments)
                .arg(output)
                .status()
                .unwrap();
            assert!(status.success());
        };
        let recording = dir.path.join("recording.ts");
        let video = "testsrc2=size=320x180:rate=30:duration=4";
        let encoder = "-c:v libx264 -preset ultrafast -bf 2 -g 30";
        let encoder: Vec<_> = encoder.split(' ').collect();
        run(
            &[&["-f", "lavfi", "-i", video][..], &encoder].concat(),
            &recording,
        );
        let (whole, probe) = mp4_copy(&ffmpeg, &recording);
        let first = |path: &Path, codec: &str| {
            let mut probe = probe.clone();
            probe.video_codec = codec.to_owned();
            read_facts(&ffmpeg, path, &probe, HEADER_WAIT * 4).first_picture
        };
        assert_eq!(first(&whole, "h264"), None);
        let path = dir.path.join("cut.mp4");
        // The cut at 2 s is at a keyframe and hides nothing. The other ones lie in the pictures 45 and 69.
        for (cut, codec, behind_cut) in [
            ("1.51", "h264", Some(46.0 / 30.0 - 1.51)),
            ("1.51", "hevc", Some(46.0 / 30.0 - 1.51)),
            ("2.32", "h264", Some(70.0 / 30.0 - 2.32)),
            ("2", "h264", None),
        ] {
            let input = whole.to_str().unwrap();
            run(&["-ss", cut, "-i", input, "-c", "copy"], &path);
            let found = first(&path, codec).map(Rational::to_f64);
            let right = match (found, behind_cut) {
                (Some(found), Some(behind_cut)) => (found - behind_cut).abs() < 1e-3,
                (found, behind_cut) => found == behind_cut,
            };
            assert!(right, "{cut}, {codec}: {found:?}, not {behind_cut:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_check_of_an_mp4_that_takes_too_long_says_no_and_ends_its_process() {
        use crate::ffmpeg::capabilities::smoke::pid_child;
        use crate::ffmpeg::preview::mp4::Facts;
        let Some(ffmpeg) = ffmpeg() else {
            return;
        };
        let dir = TestDirectory::new();
        let recording = ts_with_sizes(&ffmpeg, &dir, &["320x180", "320x240"]);
        let (path, probe) = mp4_copy(&ffmpeg, &recording);
        let pid = dir.path.join("process.pid");
        let program = hanging_program(&dir, &pid, "");
        let wait = Duration::from_secs(1);
        let began = Instant::now();
        assert_eq!(read_facts(&program, &path, &probe, wait), Facts::default());
        assert!(began.elapsed() >= wait);
        assert!(began.elapsed() < Duration::from_secs(10));
        assert_reaped_soon(pid_child::wait_for_pid(&pid));
    }

    /// Check the headers of a window that the page got, and return the window without its second
    /// header. `second` is the width and the height that this header states. It is a piece of its own.
    fn without_second_header(sink: &Recorder, second: Option<[u16; 2]>, what: &str) -> Vec<u8> {
        let mut bytes = sink.bytes.lock().unwrap().clone();
        let places: Vec<_> = boxes(&bytes, 0..bytes.len()).collect();
        assert_eq!(places.last().unwrap().end, bytes.len(), "{what}");
        let headers: Vec<_> = places
            .windows(2)
            .filter(|pair| [pair[0].kind, pair[1].kind] == [*b"ftyp", *b"moov"])
            .map(|pair| pair[0].start..pair[1].end)
            .collect();
        assert_eq!(headers.len(), 1 + usize::from(second.is_some()), "{what}");
        if let Some([width, height]) = second {
            let header = headers[1].clone();
            let starts = sink.starts.lock().unwrap();
            let at = starts.iter().position(|start| *start == header.start);
            assert_eq!(starts[at.expect(what) + 1], header.end, "{what}");
            // The size of the track, each number with a fraction of 16 bits.
            let [width, height] = [width, height].map(u16::to_be_bytes);
            let size = [width, [0, 0], height, [0, 0]].concat();
            assert!(bytes[header.clone()].windows(8).any(|part| part == size));
            bytes.drain(header);
        }
        bytes
    }

    /// Gives at most `size` bytes with each read.
    struct SmallReads<'a> {
        bytes: &'a [u8],
        size: usize,
    }

    impl Read for SmallReads<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let count = self.size.min(buffer.len());
            self.bytes.read(&mut buffer[..count])
        }
    }

    #[test]
    fn a_window_gets_a_header_where_the_size_changes_and_only_there() {
        let Some(ffmpeg) = ffmpeg() else {
            return;
        };
        let dir = TestDirectory::new();
        for (sizes, seek, second) in [
            (["320x180", "320x240"], None, Some([320, 240])),
            // The header of a window behind the change still describes the start of the file.
            (["320x180", "320x240"], Some(5.5), Some([320, 240])),
            (["320x180", "320x180"], None, None),
        ] {
            let path = ts_with_sizes(&ffmpeg, &dir, &sizes);
            let arguments = seek_remux_arguments(
                &path,
                SeekContainer::MpegTs,
                seek,
                65.0,
                AudioMode::Copy,
                Some(1),
                true,
            );
            let direct = command_without_console(&ffmpeg)
                .args(&arguments)
                .output()
                .unwrap();
            let what = format!("{sizes:?} from {seek:?}");

            let window = handle();
            let sink = Recorder::new();
            *sink.handle.lock().unwrap() = Some(window.clone());
            start_seek_window(&ffmpeg, &arguments, window, sink.clone(), Box::new(|| {})).unwrap();
            let end = sink.wait_end();
            assert_eq!(end.status, EndStatus::Complete, "{:?}", end.detail);
            let rest = without_second_header(&sink, second, &what);
            assert!(rest == direct.stdout, "{what}: not what FFmpeg wrote");

            for size in [7, 997] {
                let window = handle();
                let sink = Recorder::new();
                *sink.handle.lock().unwrap() = Some(window.clone());
                let output = SmallReads {
                    bytes: &direct.stdout,
                    size,
                };
                let headers = header_filter(&ffmpeg, &window);
                drain(output, &*sink, Some(&window.credit), &window, Some(headers));
                let what = format!("{what}, reads of {size} bytes");
                let rest = without_second_header(&sink, second, &what);
                assert!(rest == direct.stdout, "{what}: not what FFmpeg wrote");
            }
        }
    }

    /// FFmpeg keeps the sets in the frames when it copies an MPEG-TS into an FLV, and it writes no
    /// configuration tag for the second size. So the window does not end in front of it. A window that
    /// starts behind the change gets a first header with the size of its frames and the sets of the
    /// tag.
    #[test]
    fn an_flv_window_gets_a_header_for_each_size_that_only_its_frames_state() {
        let Some(ffmpeg) = ffmpeg() else {
            return;
        };
        check_flv_windows(&ffmpeg, "");
        // The new sets can have another number, so a picture that uses them finds no other set. They
        // can also state another depth.
        check_flv_windows(&ffmpeg, "-x264-params sps-id=1");
        check_flv_windows(&ffmpeg, "-pix_fmt yuv420p10le");
    }

    /// Check a window of an FLV with three parts from its start, and one that starts in the second part.
    /// `options` are more options of the encoder for that part.
    fn check_flv_windows(ffmpeg: &Path, options: &str) {
        let dir = TestDirectory::new();
        let parts = [("320x180", ""), ("320x240", options), ("320x180", "")];
        let recording = ts_with_parts(ffmpeg, &dir, &parts);
        let path = dir.path.join("sizes.flv");
        let status = command_without_console(ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-i"])
            .arg(&recording)
            .args(["-c", "copy"])
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        let source = Arc::new(FlvSource::open(&path, None).unwrap());
        let mut bytes = Vec::new();
        let mut window_from = |offset: u64, dts: i64| {
            let window = handle();
            let sink = Recorder::new();
            *sink.handle.lock().unwrap() = Some(window.clone());
            start_flv_window(
                ffmpeg,
                slice(&source, offset, dts, 60_000),
                &flv_remux_arguments(AudioMode::Copy),
                None,
                window,
                sink.clone(),
                Box::new(|| {}),
                Box::new(|| {}),
            )
            .unwrap();
            let end = sink.wait_end();
            assert_eq!(end.status, EndStatus::Complete, "{:?}", end.detail);
            assert!(end.reached_end);
            bytes = sink.bytes.lock().unwrap().clone();
            headers_of(&bytes)
        };
        let whole = window_from(source.head().first_frame_offset, 0);
        let [first, second, third] = &whole[..] else {
            panic!("{} headers", whole.len());
        };
        assert_eq!(
            [first.0, second.0, third.0],
            [[320, 180], [320, 240], [320, 180]]
        );
        assert_eq!(first.1, third.1);
        assert_ne!(first.1, second.1);

        let (located, _) = source.locate(5_500, None).unwrap();
        let behind = window_from(located.keyframe.offset, located.keyframe.dts);
        assert_eq!(behind[0], ([320, 240], first.1.clone()));
        assert_eq!(behind[1..], [second.clone(), third.clone()]);
    }

    /// The picture size and the decoder configuration that each header in `bytes` states.
    fn headers_of(bytes: &[u8]) -> Vec<([u16; 2], Vec<u8>)> {
        let headers = boxes(bytes, 0..bytes.len()).filter(|place| &place.kind == b"moov");
        let headers = headers.map(|moov| {
            let bytes = &bytes[moov.body()];
            let entry = bytes.windows(4).position(|kind| kind == b"avc1").unwrap() + 4;
            let size =
                [24, 26].map(|at| u16::from_be_bytes([bytes[entry + at], bytes[entry + at + 1]]));
            let record = boxes(bytes, entry + 78..bytes.len()).next().unwrap();
            assert_eq!(&record.kind, b"avcC");
            (size, bytes[record.body()].to_vec())
        });
        headers.collect()
    }

    /// The page acknowledges an added header as each other piece, so the credit must count it.
    #[test]
    fn the_credit_counts_an_added_header() {
        let Some(ffmpeg) = ffmpeg() else {
            return;
        };
        let dir = TestDirectory::new();
        let path = ts_with_sizes(&ffmpeg, &dir, &["320x180", "320x240"]);
        let arguments = seek_remux_arguments(
            &path,
            SeekContainer::MpegTs,
            None,
            65.0,
            AudioMode::Omit,
            None,
            false,
        );
        let window = handle();
        // This sink has no handle, so it acknowledges nothing.
        let sink = Recorder::new();
        start_seek_window(
            &ffmpeg,
            &arguments,
            window.clone(),
            sink.clone(),
            Box::new(|| {}),
        )
        .unwrap();
        assert_eq!(sink.wait_end().status, EndStatus::Complete);
        let sent = sink.bytes.lock().unwrap().len() as u64;
        assert_eq!(window.credit.in_flight(), sent);
    }

    /// A program that writes its process id into the file `pid`, runs `then`, and does nothing for a
    /// long time.
    #[cfg(unix)]
    fn hanging_program(dir: &TestDirectory, pid: &Path, then: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.path.join("hanging");
        let script = format!(
            "#!/bin/sh\necho $$ > '{0}.part'\nmv '{0}.part' '{0}'\n{then}\nexec sleep 30\n",
            pid.display()
        );
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// Wait until the thread of the process `pid` reaped it.
    #[cfg(unix)]
    fn assert_reaped_soon(pid: u32) {
        use crate::ffmpeg::capabilities::smoke::pid_child;
        let deadline = Instant::now() + Duration::from_secs(10);
        while pid_child::is_known(pid) {
            assert!(Instant::now() < deadline, "process {pid} stays");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_header_that_does_not_come_in_time_ends_its_process_and_not_the_window() {
        use crate::ffmpeg::capabilities::smoke::pid_child;
        let dir = TestDirectory::new();
        let pid = dir.path.join("process.pid");
        let program = hanging_program(&dir, &pid, "");
        let window = handle();
        let began = Instant::now();
        // More bytes than a pipe takes, so the thread that writes them waits too.
        let keyframe = vec![0; 1 << 20];
        let wait = Duration::from_secs(1);
        let answer = write_header(&program, false, keyframe, &window, wait);
        assert_eq!(answer, None);
        assert!(began.elapsed() >= wait);
        assert!(began.elapsed() < Duration::from_secs(10));
        assert_reaped_soon(pid_child::wait_for_pid(&pid));
        assert!(!window.is_canceled());
    }

    /// A program can close its output and run on.
    #[cfg(unix)]
    #[test]
    fn the_process_of_a_header_ends_with_its_output() {
        use crate::ffmpeg::capabilities::smoke::pid_child;
        let dir = TestDirectory::new();
        let pid = dir.path.join("process.pid");
        let program = hanging_program(&dir, &pid, "echo header\nexec >&-");
        let window = handle();
        let answer = write_header(&program, false, vec![0; 100], &window, HEADER_WAIT * 5);
        assert_eq!(answer.as_deref(), Some(&b"header\n"[..]));
        assert_reaped_soon(pid_child::wait_for_pid(&pid));
        assert!(!window.is_canceled());
    }

    /// Another process can hold the output open, so the end of the output can come much later.
    #[cfg(unix)]
    #[test]
    fn a_process_that_ended_is_reaped_while_its_output_stays_open() {
        use crate::ffmpeg::capabilities::smoke::pid_child;
        let dir = TestDirectory::new();
        for stopped in [false, true] {
            let pid = dir.path.join(format!("process-{stopped}.pid"));
            let program = hanging_program(&dir, &pid, "sleep 20 &\nexit 0");
            let window = handle();
            let of_writer = window.clone();
            let wait = Duration::from_secs(1);
            let writer = thread::spawn(move || {
                write_header(&program, false, vec![0; 100], &of_writer, wait)
            });
            let pid = pid_child::wait_for_pid(&pid);
            if stopped {
                window.signal();
            }
            assert_eq!(writer.join().unwrap(), None);
            assert_reaped_soon(pid);
        }
    }

    /// The start of a process can take long, and the window does not wait for it.
    #[cfg(unix)]
    #[test]
    fn a_process_that_starts_behind_the_limit_ends_at_once() {
        let dir = TestDirectory::new();
        let program = hanging_program(&dir, &dir.path.join("process.pid"), "");
        let (allow, allowed) = mpsc::channel::<()>();
        let (report, reported) = mpsc::channel();
        let start = move || {
            let _ = allowed.recv();
            let spawned = spawn(&program, &[], true)?;
            let _ = report.send(spawned.child.lock().unwrap().id());
            Ok(spawned)
        };
        // The start waits for the end of this call.
        let answer = answer_of(start, vec![0; 100], &handle(), Duration::from_millis(100));
        assert_eq!(answer, None);
        allow.send(()).unwrap();
        assert_reaped_soon(reported.recv().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn a_stop_of_the_window_ends_the_wait_for_a_header() {
        use crate::ffmpeg::capabilities::smoke::pid_child;
        let dir = TestDirectory::new();
        let pid = dir.path.join("process.pid");
        let program = hanging_program(&dir, &pid, "");
        let window = handle();
        let of_writer = window.clone();
        let writer = thread::spawn(move || {
            write_header(&program, false, vec![0; 100], &of_writer, HEADER_WAIT * 5)
        });
        let pid = pid_child::wait_for_pid(&pid);
        let began = Instant::now();
        window.signal();
        assert_eq!(writer.join().unwrap(), None);
        assert!(began.elapsed() < Duration::from_secs(5));
        assert_reaped_soon(pid);
    }

    #[cfg(unix)]
    #[test]
    fn a_header_without_a_thread_starts_no_process() {
        let _refusal = refuse_after_pids("preview-header", &[]);
        let started = Arc::new(AtomicBool::new(false));
        let of_start = started.clone();
        let start = move || {
            of_start.store(true, Ordering::SeqCst);
            Err(io::Error::other("no program"))
        };
        assert_eq!(answer_of(start, Vec::new(), &handle(), HEADER_WAIT), None);
        assert!(!started.load(Ordering::SeqCst));
    }

    /// The PCM of the audio stream `stream` in a seek window from `start_seconds`, as
    /// `seek_pcm_arguments` makes it.
    fn seek_pcm(
        ffmpeg: &Path,
        path: &Path,
        seek: Option<f64>,
        start_seconds: f64,
        stream: u32,
    ) -> Vec<i16> {
        let handle = Arc::new(WindowHandle::new(
            1,
            Lane::Audio,
            Arc::new(AtomicBool::new(false)),
        ));
        let sink = Recorder::new();
        *sink.handle.lock().unwrap() = Some(handle.clone());
        start_seek_window(
            ffmpeg,
            &seek_pcm_arguments(path, seek, 10.0, start_seconds, stream),
            handle,
            sink.clone(),
            Box::new(|| {}),
        )
        .unwrap();
        let end = sink.wait_end();
        assert_eq!(end.status, EndStatus::Complete, "{:?}", end.detail);
        let bytes = sink.bytes.lock().unwrap().clone();
        let (pairs, _) = bytes.as_chunks::<2>();
        pairs.iter().map(|pair| i16::from_le_bytes(*pair)).collect()
    }

    /// The source time of the first sample of a tone in PCM whose sample 0 is at `start_seconds`.
    fn tone_onset(samples: &[i16], start_seconds: f64) -> f64 {
        let index = samples
            .iter()
            .position(|sample| sample.unsigned_abs() > 3000)
            .expect("the PCM holds the tone");
        start_seconds + index as f64 / f64::from(PCM_SAMPLE_RATE)
    }

    /// An FLV whose audio timestamps jump by `jump_ms` at 3 s while its samples stay continuous,
    /// with a tone that starts at 4 s of the samples.
    fn flv_with_audio_jump(ffmpeg: &Path, dir: &TestDirectory, jump_ms: u32) -> PathBuf {
        let path = dir.path.join(format!("jump-{jump_ms}.flv"));
        let mut command = command_without_console(ffmpeg);
        command.args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=30",
            "-f",
            "lavfi",
            "-i",
            "aevalsrc=if(gte(t\\,4)\\,0.5*sin(2*PI*440*t)\\,0):s=48000",
            "-t",
            "8",
        ]);
        if jump_ms > 0 {
            command.args([
                "-af".to_owned(),
                format!("asetpts='if(gte(T\\,3)\\,PTS+{jump_ms}/1000/TB\\,PTS)'"),
            ]);
        }
        let status = command
            .args([
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-g",
                "60",
                "-c:a",
                "aac",
                "-f",
                "flv",
            ])
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        path
    }

    #[test]
    fn the_pcm_follows_a_jump_of_the_audio_timestamps_inside_a_window() {
        // A live FLV recording can hold jumps of 20 to 60 ms of its audio timestamps (ADR 079).
        // The PCM places the samples after the jump by their timestamps, as the preview plays
        // them, so the tone of the file with a jump of 40 ms comes 40 ms later.
        let Some(ffmpeg) = ffmpeg() else {
            return;
        };
        let dir = TestDirectory::new();
        let steady = flv_with_audio_jump(&ffmpeg, &dir, 0);
        let jumped = flv_with_audio_jump(&ffmpeg, &dir, 40);
        let steady_onset = tone_onset(&seek_pcm(&ffmpeg, &steady, Some(2.0), 2.0, 1), 2.0);
        let jumped_onset = tone_onset(&seek_pcm(&ffmpeg, &jumped, Some(2.0), 2.0, 1), 2.0);
        let moved = jumped_onset - steady_onset;
        assert!(
            (moved - 0.040).abs() < 0.002,
            "the tone moved by {moved} s, not by the 0.040 s of the jump"
        );
    }

    #[test]
    fn a_pcm_window_of_an_mp4_places_its_samples_at_their_source_time() {
        // The scrub cue of a native source on macOS reads these windows (ADR 062). An MP4 that
        // ffmpeg writes starts at 0, so the seek is the source time of sample 0.
        let Some(ffmpeg) = ffmpeg() else {
            return;
        };
        let dir = TestDirectory::new();
        let mp4 = dir.path.join("tone.mp4");
        let status = command_without_console(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=60",
                "-f",
                "lavfi",
                "-i",
                "aevalsrc=if(gte(t\\,3)\\,0.5*sin(2*PI*440*t)\\,0):s=44100",
                "-t",
                "8",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-bf",
                "2",
                "-g",
                "120",
                "-c:a",
                "aac",
            ])
            .arg(&mp4)
            .status()
            .unwrap();
        assert!(status.success());
        let whole = tone_onset(&seek_pcm(&ffmpeg, &mp4, None, 0.0, 1), 0.0);
        assert!((whole - 3.0).abs() < 0.005, "the tone starts at {whole}");
        for seek in [1.5, 2.9] {
            let onset = tone_onset(&seek_pcm(&ffmpeg, &mp4, Some(seek), seek, 1), seek);
            assert!(
                (onset - whole).abs() < 0.001,
                "the window from {seek} places the tone at {onset}, not {whole}"
            );
        }
    }

    /// The frequency of a tone in PCM at [`PCM_SAMPLE_RATE`], from the rising zero crossings of
    /// its second second.
    fn tone_frequency(samples: &[i16]) -> f64 {
        let rate = PCM_SAMPLE_RATE as usize;
        let second = &samples[rate..2 * rate];
        let rising = second
            .windows(2)
            .filter(|pair| pair[0] < 0 && pair[1] >= 0)
            .count();
        rising as f64
    }

    /// The ffprobe beside `ffmpeg`, or `None`, in which case the test does nothing.
    fn ffprobe_beside(ffmpeg: &Path) -> Option<PathBuf> {
        let ffprobe = ffmpeg.with_file_name(if cfg!(windows) {
            "ffprobe.exe"
        } else {
            "ffprobe"
        });
        ffprobe.is_file().then_some(ffprobe)
    }

    /// Write `path`, a 6 s Matroska file, from three inputs: 0 is H.264 video, 1 is a tone at
    /// 440 Hz, and 2 is a tone at 1000 Hz. `layout` holds further inputs and the maps, codecs and
    /// dispositions of the output.
    fn write_tracks(ffmpeg: &Path, path: &Path, layout: &[String]) {
        let status = command_without_console(ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=30",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=1000:sample_rate=48000",
            ])
            .args(layout)
            .args([
                "-t",
                "6",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-g",
                "30",
            ])
            .arg(path)
            .status()
            .unwrap();
        assert!(status.success());
    }

    /// The audio streams of the probe of `path`, as (index, codec, default), and the index of its
    /// preferred stream.
    fn listed_streams(ffprobe: &Path, path: &Path) -> (Vec<(u32, String, bool)>, u32) {
        let probe = crate::ffmpeg::probe::probe_media(ffprobe, path).unwrap();
        let listed = probe
            .audio_streams
            .iter()
            .map(|stream| {
                (
                    stream.index,
                    stream.codec.clone().unwrap_or_default(),
                    stream.default,
                )
            })
            .collect();
        (listed, probe.audio.unwrap().index)
    }

    /// Check that the remux window and the PCM window of `path` deliver the stream that they
    /// name: the AC-3 stream at 1000 Hz at index `ac3`, and the AAC stream at 440 Hz at index
    /// `aac` (ADR 070).
    fn assert_windows_deliver_the_named_stream(ffmpeg: &Path, path: &Path, ac3: u32, aac: u32) {
        let remux = |stream: u32| {
            let handle = handle();
            let sink = Recorder::new();
            *sink.handle.lock().unwrap() = Some(handle.clone());
            start_seek_window(
                ffmpeg,
                &seek_remux_arguments(
                    path,
                    SeekContainer::Matroska,
                    Some(1.0),
                    3.0,
                    AudioMode::Copy,
                    Some(stream),
                    false,
                ),
                handle,
                sink.clone(),
                Box::new(|| {}),
            )
            .unwrap();
            let end = sink.wait_end();
            assert_eq!(end.status, EndStatus::Complete, "{:?}", end.detail);
            let bytes = sink.bytes.lock().unwrap().clone();
            // Only the moov is searched, so the bytes of a sample cannot match by chance.
            let at = bytes.windows(4).position(|w| w == b"moov").unwrap() - 4;
            let len = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
            let moov = &bytes[at..at + len];
            let count = |entry: &[u8]| moov.windows(entry.len()).filter(|w| *w == entry).count();
            // One video track and one audio track: no other stream entered the window.
            (count(b"ac-3") > 0, count(b"mp4a") > 0, count(b"trak"))
        };
        // The sample entry of the audio track names the codec of the stream that it copied.
        assert_eq!(remux(ac3), (true, false, 2));
        assert_eq!(remux(aac), (false, true, 2));

        let tone = |stream: u32| tone_frequency(&seek_pcm(ffmpeg, path, None, 0.0, stream));
        let ac3_tone = tone(ac3);
        assert!(
            (ac3_tone - 1000.0).abs() < 5.0,
            "the PCM of stream {ac3} is a tone of {ac3_tone} Hz"
        );
        let aac_tone = tone(aac);
        assert!(
            (aac_tone - 440.0).abs() < 5.0,
            "the PCM of stream {aac} is a tone of {aac_tone} Hz"
        );
    }

    fn strings_of(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn the_windows_of_a_file_read_its_preferred_audio_stream_when_it_is_not_the_first() {
        // A Matroska file with two audio streams: AAC at 440 Hz first, and AC-3 at 1000 Hz second
        // with the `default` disposition. The probe prefers the second, and the remux window and
        // the PCM window read it by its absolute index (ADR 070).
        let Some(ffmpeg) = ffmpeg() else {
            return;
        };
        let Some(ffprobe) = ffprobe_beside(&ffmpeg) else {
            return;
        };
        let dir = TestDirectory::new();
        let mkv = dir.path.join("two-tracks.mkv");
        write_tracks(
            &ffmpeg,
            &mkv,
            &strings_of(&[
                "-map",
                "0:v",
                "-map",
                "1:a",
                "-map",
                "2:a",
                "-c:a:0",
                "aac",
                "-c:a:1",
                "ac3",
                "-disposition:a:0",
                "0",
                "-disposition:a:1",
                "default",
                "-metadata:s:a:1",
                "language=jpn",
                "-metadata:s:a:1",
                "title=Microphone",
            ]),
        );

        let probe = crate::ffmpeg::probe::probe_media(&ffprobe, &mkv).unwrap();
        let second = &probe.audio_streams[1];
        assert_eq!(
            (second.language.as_deref(), second.title.as_deref()),
            (Some("jpn"), Some("Microphone"))
        );
        assert_eq!(
            listed_streams(&ffprobe, &mkv),
            (
                vec![(1, "aac".to_owned(), false), (2, "ac3".to_owned(), true)],
                2
            )
        );
        assert_windows_deliver_the_named_stream(&ffmpeg, &mkv, 2, 1);
    }

    #[test]
    fn the_windows_read_an_audio_stream_at_index_0_in_front_of_the_video() {
        // AC-3 at index 0 with the `default` disposition, the video at 1, and AAC at 2.
        let Some(ffmpeg) = ffmpeg() else {
            return;
        };
        let Some(ffprobe) = ffprobe_beside(&ffmpeg) else {
            return;
        };
        let dir = TestDirectory::new();
        let mkv = dir.path.join("audio-first.mkv");
        write_tracks(
            &ffmpeg,
            &mkv,
            &strings_of(&[
                "-map",
                "2:a",
                "-map",
                "0:v",
                "-map",
                "1:a",
                "-c:a:0",
                "ac3",
                "-c:a:1",
                "aac",
                "-disposition:a:0",
                "default",
                "-disposition:a:1",
                "0",
            ]),
        );
        let probe = crate::ffmpeg::probe::probe_media(&ffprobe, &mkv).unwrap();
        assert_eq!(probe.video_stream_index, 1);
        assert_eq!(
            listed_streams(&ffprobe, &mkv),
            (
                vec![(0, "ac3".to_owned(), true), (2, "aac".to_owned(), false)],
                0
            )
        );
        assert_windows_deliver_the_named_stream(&ffmpeg, &mkv, 0, 2);
    }

    #[test]
    fn the_windows_read_an_audio_stream_after_a_subtitle_stream() {
        // The video at 0, AAC at 1, a subtitle stream at 2, and AC-3 at 3 with the `default`
        // disposition.
        let Some(ffmpeg) = ffmpeg() else {
            return;
        };
        let Some(ffprobe) = ffprobe_beside(&ffmpeg) else {
            return;
        };
        let dir = TestDirectory::new();
        let subtitles = dir.path.join("words.srt");
        std::fs::write(&subtitles, "1\n00:00:00,500 --> 00:00:02,000\nWords\n\n").unwrap();
        let mkv = dir.path.join("subtitle-between.mkv");
        let mut layout = strings_of(&["-i"]);
        layout.push(subtitles.to_string_lossy().into_owned());
        layout.extend(strings_of(&[
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-map",
            "3:s",
            "-map",
            "2:a",
            "-c:a:0",
            "aac",
            "-c:a:1",
            "ac3",
            "-c:s",
            "srt",
            "-disposition:a:0",
            "0",
            "-disposition:a:1",
            "default",
        ]));
        write_tracks(&ffmpeg, &mkv, &layout);
        assert_eq!(
            listed_streams(&ffprobe, &mkv),
            (
                vec![(1, "aac".to_owned(), false), (3, "ac3".to_owned(), true)],
                3
            )
        );
        assert_windows_deliver_the_named_stream(&ffmpeg, &mkv, 3, 1);
    }
}
