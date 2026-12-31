//! The part of an FLV that a run reads.
//!
//! FFmpeg cannot seek in an FLV with no keyframe index, and it would read a long recording from its
//! start (ADR 046). So the reader of the preview finds the keyframe in front of the time, and FFmpeg gets
//! a head and the file from that keyframe on.

use super::process::{Feed, Stop, POLL};
use super::Failure;
use crate::ffmpeg::SEEK_MARGIN_SECONDS;
use crate::flv::cache::Revision;
use crate::flv::locate::LocateMethod;
use crate::flv::tag::TagKind;
use crate::flv::{has_signature, FlvError, FlvSource};
use crate::time::Rational;
use std::collections::BTreeSet;
use std::fs::File;
use std::io::{Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;

#[cfg(test)]
mod tests;

/// The kinds whose configuration a scan looks for. One of them can start behind the part of the file
/// that the reader knows, so a scan always looks for both.
const KINDS: [TagKind; 2] = [TagKind::Video, TagKind::Audio];

pub(super) struct Recording {
    source: FlvSource,
}

/// The FLV that the last request of a grant read, so that the next one goes on with its scan.
///
/// The scan of a long recording can take longer than a request (ADR 098). The reader keeps what a scan
/// read in front of a timeout, and the next scan starts behind that. Only the scan for the
/// configurations goes on like this. When the times of a recording decrease, the search for the keyframe
/// reads the tags from the start of the file, and each request starts that search again.
///
/// It holds the head, the keyframes and the configurations of one recording at most, only in memory and
/// only up to [`MAX_HELD_BYTES`]. It holds no open file, no picture and no sound.
#[derive(Default)]
pub(in crate::mcp) struct RecentRecording(Mutex<Place>);

#[derive(Default)]
struct Place {
    /// Set by [`RecentRecording::clear`], and never taken back.
    cleared: bool,
    known: Option<(Revision, Recording)>,
}

/// The most memory that a recording can need to stay here, as [`FlvSource::holds_at_most`] counts it.
/// 24 h with an index, a keyframe each second and both configurations again at each keyframe still fit.
/// Each request reads a larger one from its start.
const MAX_HELD_BYTES: usize = 64 * 1024 * 1024;

impl RecentRecording {
    /// Takes the recording of `revision` out. Another one stays.
    pub(super) fn take(&self, revision: &Revision) -> Option<Recording> {
        let known = self.lock().known.take_if(|(known, _)| *known == *revision);
        known.map(|(_, recording)| recording)
    }

    /// Keeps `recording` in place of the last one. The caller checked that the file still holds
    /// `revision`. Nothing changes when `recording` is too large, or after [`Self::clear`].
    pub(super) fn keep(&self, revision: Revision, recording: Recording) {
        if !recording.source.holds_at_most(MAX_HELD_BYTES) {
            return;
        }
        let mut place = self.lock();
        if !place.cleared {
            place.known = Some((revision, recording));
        }
    }

    /// Forgets the recording for good. A request that took it out before cannot put it back, and no
    /// later one can keep another.
    pub(in crate::mcp) fn clear(&self) {
        let mut place = self.lock();
        place.cleared = true;
        place.known = None;
    }

    /// Locks the place, and never during a read. A panic cannot leave it half changed, so a poisoned
    /// lock is still good.
    fn lock(&self) -> MutexGuard<'_, Place> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The file from the tag at `offset` on, with the head that goes in front of it.
pub(super) struct Slice {
    head: Vec<u8>,
    offset: u64,
    /// The decode time of the keyframe at the start, or `None` for a slice from the first frame of the
    /// file.
    pub(super) start_ms: Option<i64>,
}

impl Recording {
    /// The file at `path` as one of `size` bytes, or `None` when it is no FLV.
    pub(super) fn open(path: &Path, size: u64, stop: &Stop<'_>) -> Result<Option<Self>, Failure> {
        if !has_signature(path).map_err(|_| Failure::DecodeFailed)? {
            return Ok(None);
        }
        let source = watched(stop, |cancel| {
            FlvSource::open_within(path, size, Some(cancel))
        })?;
        Ok(Some(Self { source }))
    }

    /// The slice for the time `at` in seconds. It starts at a keyframe that lies the seek margin of an
    /// export or more in front of `at`, or at the first frame of the file.
    ///
    /// A reconnect can change a configuration. With the old one, FFmpeg can give a wrong pitch or wrong
    /// colors and report no error (ADR 098), and the search for the keyframe can jump over the change.
    /// So a scan first reads all tags in front of the keyframe that no earlier scan read. When a damaged
    /// tag stops it, the configuration in force is not known, and the answer is
    /// [`Failure::DecodeFailed`].
    pub(super) fn slice(&self, at: Rational, stop: &Stop<'_>) -> Result<Slice, Failure> {
        let at_ms = (i128::from(at.num()) * 1000).div_euclid(i128::from(at.den()));
        let target = i64::try_from(at_ms)
            .ok()
            .and_then(|at_ms| at_ms.checked_sub(SEEK_MARGIN_SECONDS * 1000))
            .ok_or(Failure::OutOfRange)?;
        let slice = watched(stop, |cancel| {
            let file_start = (self.source.head().first_frame_offset, None);
            let (offset, start_ms) = match self.source.locate(target, Some(cancel.clone())) {
                Ok((located, _)) if located.method == LocateMethod::Start => file_start,
                Ok((located, _)) => (located.keyframe.offset, Some(located.keyframe.dts)),
                // An FLV with sound alone.
                Err(FlvError::NoKeyframe) => file_start,
                Err(error) => return Err(error),
            };
            // Each step opens the file, and an open does not look at the flag.
            let go_on = || stop.check().map_err(|_| FlvError::Canceled);
            // The head of the file has each configuration in front of the first frame.
            if start_ms.is_some() {
                go_on()?;
                let offsets = BTreeSet::from([offset]);
                let scan = self
                    .source
                    .scan_configs(&offsets, &KINDS, Some(cancel.clone()))?;
                if scan.unread.is_some() {
                    return Ok(None);
                }
            }
            go_on()?;
            Ok(Some(Slice {
                head: self.source.window_head(offset, Some(cancel))?,
                offset,
                start_ms,
            }))
        })?;
        slice.ok_or(Failure::DecodeFailed)
    }

    /// The bytes of `slice`, up to the end of the revision.
    pub(super) fn feed(&self, slice: &Slice) -> Result<Feed, Failure> {
        let mut file = File::open(self.source.path()).map_err(|_| Failure::DecodeFailed)?;
        file.seek(SeekFrom::Start(slice.offset))
            .map_err(|_| Failure::DecodeFailed)?;
        Ok(Feed {
            head: slice.head.clone(),
            file,
            length: self.source.limit().saturating_sub(slice.offset),
        })
    }
}

/// Call `read` with a cancel flag that a set `stop` sets too. The FLV reader shares its flag between
/// threads, and it knows no time limit.
fn watched<T>(
    stop: &Stop<'_>,
    read: impl FnOnce(Arc<AtomicBool>) -> Result<T, FlvError>,
) -> Result<T, Failure> {
    stop.check()?;
    let flag = Arc::new(AtomicBool::new(false));
    let (reading, over) = mpsc::channel::<()>();
    let result = thread::scope(|scope| {
        let watched_flag = Arc::clone(&flag);
        scope.spawn(move || {
            while over.recv_timeout(POLL) == Err(RecvTimeoutError::Timeout) {
                if stop.check().is_err() {
                    watched_flag.store(true, Ordering::SeqCst);
                    return;
                }
            }
        });
        // It drops at the end of the read, also on a panic, and that ends the watch at once.
        let _reading = reading;
        read(flag)
    });
    result.map_err(|error| match (error, stop.check()) {
        (FlvError::Canceled, Err(stopped)) => stopped,
        _ => Failure::DecodeFailed,
    })
}
