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
mod tests;
