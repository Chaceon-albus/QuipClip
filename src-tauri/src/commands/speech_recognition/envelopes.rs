//! The envelopes that a recognition makes from its copies of the audio (ADR 112).
//!
//! The recognition reads the audio of each source once, into its work directory. The envelope of ADR 056
//! comes from the same copy, so a later request for it finds an entry in the cache and decodes no audio.
//!
//! The jobs run beside the recognition, one after another, on one thread. They hold no slot of the
//! application, and nothing goes to the page. An envelope that fails changes nothing for the recognition.
//! They are a part of the job of the recognition ([`JobHandle::part`]), so a cancel and the exit of the
//! application end their processes too.

use crate::commands::export::CopiedSource;
use crate::commands::media::validate_media;
use crate::ffmpeg::waveform::cache::{self, EnvelopeKey};
use crate::ffmpeg::waveform::job::{
    self, EndMessage, EndStatus, JobRequest, Progress, WaveformSink, CANCEL_WAIT,
};
use crate::ffmpeg::waveform::origin_samples;
use crate::ffmpeg::waveform::registry::JobHandle;
use crate::flv::cache::Revision;
use crate::time::{Pts, Rational};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

/// How long a recognition that finished waits for its envelopes.
const FINISH_WAIT: Duration = Duration::from_secs(10);
/// How long a job that got the stop may take to end. It is more than the wait of the job for its own
/// threads, so the job has closed the copy when the work directory goes.
const STOP_WAIT: Duration = CANCEL_WAIT.saturating_add(Duration::from_secs(1));
/// How often the wait for the envelopes looks at the cancel flag of the recognition.
const POLL: Duration = Duration::from_millis(50);

/// The envelope of one copied source.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Envelope {
    ffmpeg: PathBuf,
    /// The copy of the audio, and the absolute index of its audio stream.
    copy: PathBuf,
    copy_stream: u32,
    flv: bool,
    /// The path of the source in the request, and its revision.
    source: String,
    size: u64,
    mtime: i64,
    /// The key of the cache names the audio stream of the source, not the one of the copy.
    source_stream: u32,
    origin_pts: Pts,
    time_base: Rational,
    duration_seconds: Option<f64>,
}

impl Envelope {
    /// The envelope of `copied`, or `None` for a source with no known revision. An entry of the cache
    /// needs one.
    fn new(ffmpeg: &Path, copied: &CopiedSource) -> Option<Self> {
        let revision = copied.expected_revision?;
        let probe = &copied.probe;
        Some(Self {
            ffmpeg: ffmpeg.to_path_buf(),
            copy: copied.copy.clone(),
            copy_stream: copied.copy_stream,
            flv: probe.format_names.iter().any(|name| name == "flv"),
            source: copied.path.clone(),
            size: revision.size,
            mtime: revision.mtime,
            source_stream: probe.audio.as_ref()?.index,
            origin_pts: probe.video_start_pts?,
            time_base: probe.video_time_base,
            duration_seconds: probe.approximate_duration_seconds,
        })
    }

    /// The request of the job, or `None` when no job is needed or possible. This reads the facts of the
    /// source, which can wait for a share.
    fn request(self, cache_root: &Path) -> Option<JobRequest> {
        let origin = origin_samples(self.origin_pts, self.time_base)?;
        // The page names the source by this path, also in its request for the envelope.
        let source = validate_media(&self.source).ok()?;
        let revision = Revision {
            path: source.path_text,
            size: self.size,
            mtime: self.mtime,
        };
        let is_same = is_same_source(revision.clone());
        let key = EnvelopeKey {
            revision,
            audio_stream_index: self.source_stream,
            origin_pts: self.origin_pts,
            time_base: self.time_base,
        };
        if !is_same() || cache::read(cache_root, &key).is_some() {
            return None;
        }
        Some(JobRequest {
            total_bytes: fs::metadata(&self.copy).ok()?.len(),
            ffmpeg: self.ffmpeg,
            path: self.copy,
            flv: self.flv,
            audio_stream_index: self.copy_stream,
            origin,
            duration_seconds: self.duration_seconds,
            cache_root: Some(cache_root.to_path_buf()),
            cache_key: key,
            still_same: Box::new(is_same),
        })
    }
}

/// True when the source is still the file of `revision`. This reads no byte of the source.
///
/// An FLV that a recorder still writes can keep its revision (ADR 058), but it gets no envelope here. Its probe
/// has the length of the file now, and the length of the revision bounds the envelope.
fn is_same_source(revision: Revision) -> impl Fn() -> bool + Send {
    move || {
        validate_media(&revision.path)
            .is_ok_and(|now| now.size == revision.size && now.mtime == revision.mtime)
    }
}

/// The envelopes of `copies`, which `ffmpeg` decodes.
pub(super) fn envelopes_of(ffmpeg: &Path, copies: &[CopiedSource]) -> Vec<Envelope> {
    copies
        .iter()
        .filter_map(|copied| Envelope::new(ffmpeg, copied))
        .collect()
}

/// Takes the messages of the job. Nothing goes to the page.
struct NoPage;

impl WaveformSink for NoPage {
    fn buckets(&self, _: u64, _: &[u8]) -> bool {
        true
    }

    fn progress(&self, _: &Progress) -> bool {
        true
    }

    fn end(&self, _: &EndMessage) {}
}

/// The thread that makes the envelopes. A drop stops it, also in a panic of the recognition, so no job reads
/// a copy in a work directory that goes.
struct Running {
    part: Arc<JobHandle>,
    /// Disconnects when the thread ends.
    ended: Receiver<()>,
}

impl Running {
    /// Start the thread for a part of the job `handle`, or give `None` when there is nothing to do or the
    /// system refuses it.
    fn start(handle: &JobHandle, envelopes: Vec<Envelope>, cache_root: PathBuf) -> Option<Self> {
        if envelopes.is_empty() {
            return None;
        }
        let part = handle.part();
        let (guard, ended) = mpsc::channel();
        let job = Arc::clone(&part);
        thread::Builder::new()
            .name("speech-envelopes".to_owned())
            .spawn(move || {
                let _guard: mpsc::Sender<()> = guard;
                for envelope in envelopes {
                    let Some(request) = envelope.request(&cache_root) else {
                        continue;
                    };
                    if job.is_canceled() {
                        return;
                    }
                    let end = job::run_job(&job, request, &NoPage);
                    if end.status == EndStatus::Failed {
                        let detail = end.detail.unwrap_or_default();
                        eprintln!("speech: an envelope failed: {:?} {detail}", end.code);
                    }
                }
            })
            .ok()?;
        Some(Self { part, ended })
    }

    /// Wait for the end of the thread for at most `wait`, or until `stop` gives true.
    fn wait(&self, wait: Duration, stop: impl Fn() -> bool) {
        let start = Instant::now();
        while !stop() && start.elapsed() < wait {
            if self.ended.recv_timeout(POLL) == Err(RecvTimeoutError::Disconnected) {
                return;
            }
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.part.signal();
        self.wait(STOP_WAIT, || false);
    }
}

/// Run `recognize` and make `envelopes` beside it.
///
/// `finished` tells whether the recognition worked. Then this waits at most [`FINISH_WAIT`] for the
/// envelopes, or until a cancel of `handle`. After each other end, it stops them at once.
pub(super) fn run_beside<T>(
    handle: &JobHandle,
    envelopes: Vec<Envelope>,
    cache_root: Option<PathBuf>,
    finished: impl FnOnce(&T) -> bool,
    recognize: impl FnOnce() -> T,
) -> T {
    let running = cache_root.and_then(|root| Running::start(handle, envelopes, root));
    let outcome = recognize();
    if let Some(running) = &running {
        if finished(&outcome) {
            running.wait(FINISH_WAIT, || handle.is_canceled());
        }
    }
    outcome
}

#[cfg(test)]
mod tests;
