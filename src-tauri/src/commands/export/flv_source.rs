//! The FLV input of a source: the locate of its slices, the scan or the proof that finds their
//! right heads, and the watched reads of the file (ADR 046, ADR 058, ADR 098, ADR 104).
//!
//! `slice_checks` decides whether a slice decodes with its head. `pictures` reads the picture
//! formats.

use super::pictures::{fit_flv_pictures, FlvPictures};
use super::preparation_clock::PreparationStageCell;
use super::slice_checks::{check_slices, SliceCheck, SliceChecks};
use super::ExportCommandError;
use crate::app_cache::work::WorkDirectory;
use crate::ffmpeg::export::flv_input::{
    locate_flv_input, FlvInput, FlvInputFallback, FlvInputRequest, InputSlice, LocatedFlvInput,
};
use crate::ffmpeg::export::{
    ExportErrorCode, ExportStreams, SegmentBoundary, MAX_EXPORT_INPUTS, SEEK_MARGIN_SECONDS,
};
use crate::ffmpeg::preview::PreviewWindows;
use crate::ffmpeg::{self, MediaProbe};
use crate::time::{pts_seconds, Rational};
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The FLV input of `source` in an export (ADR 046), or `None` when the source keeps the input
/// seek of ADR 014. `inputs` holds the pieces of each input of that source ([`pieces_of_inputs`]).
/// The seek position of an input is the In point of its earliest piece less
/// [`SEEK_MARGIN_SECONDS`], as the input seek would use it.
///
/// The locate reads the file, which on a share that stopped answering can hold a read, so a
/// watcher copies the cancel flag of the run into the flag of the reader, which stops between two
/// reads ([`watch_flv_read`]). A cancel ends the run as canceled. Every other reason to keep the
/// input seek is not an error: the export runs with it, and the reason goes to the log.
///
/// Each slice has the head with the configurations that the reader knows at its start. The reader
/// does not know a change that no read passed. So these steps follow (ADR 098):
///
/// 1. ffprobe decodes the start of each slice ([`check_slices`] with [`SliceChecks::first`]). When
///    all of them pass, the input is ready.
/// 2. When a slice fails, the reader scans the tag headers in front of all slices, and the heads
///    are written again ([`scan_flv_heads`]). Without [`FlvPlace::scan_clock`], or without time for
///    the second check, the source keeps the input seek instead. It also keeps it when the check
///    gave no answer or the scan did not end. With [`FlvPlace::proves_heads`], a walk that proves
///    the heads takes the place of the scan (ADR 104).
/// 3. ffprobe looks at the slices that the first check did not accept, and at those whose head
///    changed ([`SliceChecks::second`]). When one of them fails, the source keeps the input seek.
/// 4. With [`FlvPlace::fits_pictures`], the reader looks for a change of the picture format near the
///    pieces, and it proves the heads when it finds one ([`fit_flv_pictures`], ADR 101).
///
/// [`pieces_of_inputs`]: super::plan_preparation::pieces_of_inputs
pub(in crate::commands) fn flv_input_for(
    ffprobe: &Path,
    source: &Path,
    probe: &MediaProbe,
    inputs: &[Vec<SegmentBoundary>],
    streams: ExportStreams,
    place: FlvPlace<'_>,
    preview_windows: &PreviewWindows,
    cancel: &AtomicBool,
) -> Result<Option<LocatedFlvInput>, ExportCommandError> {
    let scan = place.scan_clock.map(|stage| {
        move |located: &mut LocatedFlvInput, request: &FlvInputRequest<'_>| {
            let (limit, work) = if place.proves_heads {
                (FRAME_PROOF_LIMIT, HeadWork::Proof)
            } else {
                (flv_scan_limit(stage, located), HeadWork::Scan)
            };
            scan_flv_heads(located, request, stage, limit, work, cancel)
        }
    });
    flv_input_with(
        SliceChecks {
            ffprobe,
            work_directory: place.work_directory.path(),
            source,
            probe,
            // An export that writes no audio, or an audio stream with no packets, needs no check of
            // the audio. The read of the audio gaps leaves these out too (`gap_ranges`). It also
            // leaves out a stream whose sample rate is not known, but such a stream gets this
            // check.
            audio: probe
                .audio
                .as_ref()
                .filter(|audio| streams.writes_audio() && !audio.holds_no_packets)
                .map(|audio| audio.index),
            any_size_after_scan: place.fits_pictures,
            has_other_size: false,
            crops_on_the_left: place.crops_on_the_left,
            cancel,
            left: ffmpeg::PROBE_TIMEOUT,
        },
        inputs,
        place,
        preview_windows,
        scan,
    )
}

/// [`flv_input_for`] with its checks and its scan supplied, so a test can give the checks a short
/// limit and take the place of the scan.
pub(super) fn flv_input_with<Scan>(
    mut checks: SliceChecks<'_>,
    inputs: &[Vec<SegmentBoundary>],
    place: FlvPlace<'_>,
    preview_windows: &PreviewWindows,
    scan: Option<Scan>,
) -> Result<Option<LocatedFlvInput>, ExportCommandError>
where
    Scan: FnOnce(
        &mut LocatedFlvInput,
        &FlvInputRequest<'_>,
    ) -> Result<BTreeSet<u64>, FlvInputFallback>,
{
    let SliceChecks {
        ffprobe,
        source,
        probe,
        cancel,
        ..
    } = checks;
    // The assignment refuses a request with too many inputs, so the locates of such a request would
    // be wasted.
    if !probe.format_names.iter().any(|name| name == "flv")
        || inputs.is_empty()
        || inputs.len() > MAX_EXPORT_INPUTS
    {
        return Ok(None);
    }
    let margin = Rational::new(SEEK_MARGIN_SECONDS, 1)
        .expect("SEEK_MARGIN_SECONDS/1 always reduces to a valid Rational");
    let positions: Option<Vec<Rational>> = inputs
        .iter()
        .map(|pieces| {
            let earliest = pieces.iter().map(|piece| piece.in_pts).min()?;
            pts_seconds(earliest, probe.video_time_base)?.sub(margin)
        })
        .collect();
    let Some(positions) = positions else {
        return Ok(None);
    };
    let canceled = || ExportCommandError::new(ExportErrorCode::Canceled);
    let keeps_the_input_seek = |reason: &str| {
        eprintln!("export: the FLV source keeps the input seek: {reason}");
        Ok(None)
    };
    let request = FlvInputRequest {
        source,
        probe,
        seek_positions: &positions,
        cache_root: place.cache_directory,
        work_directory: place.work_directory,
        source_index: place.source_index,
        next_head: place.next_head,
        windows: preview_windows,
        // Each read gets the flag of its own watcher.
        cancel: None,
        expected: place.expected,
        strict_revision: place.strict_revision,
    };
    let (located, _) = watch_flv_read(cancel, None, |stop| {
        locate_flv_input(&FlvInputRequest {
            cancel: Some(Arc::clone(stop)),
            ..request.clone()
        })
    });
    let mut located = match located {
        // A locate that the table answers reads nothing, so it does not see a cancel.
        Ok(_) if cancel.load(Ordering::SeqCst) => return Err(canceled()),
        Ok(located) => located,
        Err(FlvInputFallback::Canceled) => return Err(canceled()),
        // Only a strict request gets this answer (`FlvPlace::strict_revision`).
        Err(FlvInputFallback::RevisionChanged) => {
            return Err(ExportCommandError::new(
                ExportErrorCode::SourceRevisionMismatch,
            ))
        }
        Err(reason) => return keeps_the_input_seek(&format!("{reason:?}")),
    };
    // Each slice once, in the order of the offsets.
    let every_slice = |input: &FlvInput| -> BTreeSet<InputSlice> {
        let slices = input.slices.iter();
        slices.cloned().collect()
    };
    let slices = every_slice(&located.input);
    let refusal = match check_slices(&located.input, &slices, |input, slice| {
        checks.first(input, slice)
    }) {
        Ok(()) => None,
        Err(SliceCheck::Canceled) => return Err(canceled()),
        Err(SliceCheck::NoAnswer(reason)) => return keeps_the_input_seek(&reason),
        Err(SliceCheck::Refused { offset, reason }) => {
            // Without time for the second check, a scan is of no use.
            let Some(scan) = scan.filter(|_| !checks.left.is_zero()) else {
                return keeps_the_input_seek(&reason);
            };
            eprintln!("export: the reader scans the FLV source for its configurations: {reason}");
            Some((offset, scan))
        }
    };
    let scanned = refusal.is_some();
    if let Some((refused, scan)) = refusal {
        let changed = match scan(&mut located, &request) {
            Ok(changed) => changed,
            Err(FlvInputFallback::Canceled) => return Err(canceled()),
            Err(reason) => return keeps_the_input_seek(&format!("{reason:?}")),
        };
        let mut again = every_slice(&located.input);
        // The first check looked at the slices in the order of their offsets, up to the refused one.
        again.retain(|slice| slice.offset >= refused || changed.contains(&slice.offset));
        match check_slices(&located.input, &again, |input, slice| {
            checks.second(input, slice)
        }) {
            Ok(()) => {}
            Err(SliceCheck::Canceled) => return Err(canceled()),
            Err(SliceCheck::NoAnswer(reason) | SliceCheck::Refused { reason, .. }) => {
                return keeps_the_input_seek(&reason)
            }
        }
    }
    let Some(stage) = place.scan_clock.filter(|_| place.fits_pictures) else {
        return Ok(Some(located));
    };
    let limit = if place.proves_heads {
        FRAME_PROOF_LIMIT
    } else {
        stage.long_read_limit(Some(located.revision_size()))
    };
    fit_flv_pictures(
        located,
        FlvPictures {
            ffprobe,
            request: &request,
            inputs,
            has_other_size: checks.has_other_size,
            scanned,
            for_frame: place.proves_heads,
            crops_on_the_left: place.crops_on_the_left,
            limit,
            cancel,
            stage,
        },
    )
}

/// The limit of the scan of `located`: the one of a read of the audio gaps of a file with the size
/// of the revision ([`LongReadClock::limit`], ADR 098). The scan reads no byte behind that size.
///
/// [`LongReadClock::limit`]: super::preparation_clock::LongReadClock::limit
pub(super) fn flv_scan_limit(stage: &PreparationStageCell, located: &LocatedFlvInput) -> Duration {
    stage.long_read_limit(Some(located.revision_size()))
}

/// How long the walk that proves the head of the slice of Export Frame can take (ADR 104), and then
/// the read of its pictures. It is the time that the command gives its FFmpeg process.
const FRAME_PROOF_LIMIT: Duration = crate::ffmpeg::export::frame::FRAME_FFMPEG_LIMIT;

/// How [`scan_flv_heads`] finds the heads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HeadWork {
    /// From the last configurations that the reader knows in front of the slices (ADR 098).
    Scan,
    /// From all tags in front of the slices, which must prove the heads
    /// ([`LocatedFlvInput::proven_heads`], ADR 101).
    Proof,
}

/// Scan the tag headers in front of the slices of `located`, and write their heads again from the
/// configurations that the reader then knows (ADR 098), or from those that the walk of
/// [`HeadWork::Proof`] proves. The answer holds the offsets of the slices whose head changed.
///
/// The scan can read the whole file, so it has `limit`, which is that of [`flv_scan_limit`] in an
/// export. The clock of `stage` runs until the heads are written, so the limit of preparation does
/// not count this time. A scan that finishes just behind `limit` is taken, because its heads are
/// complete: the limit is there to end a scan that does not finish.
///
/// # Errors
///
/// [`FlvInputFallback::Canceled`] when a Stop ended the scan, and
/// [`FlvInputFallback::ScanTimedOut`] when the limit did. [`FlvInputFallback::HeadsNotProven`] when
/// the walk of [`HeadWork::Proof`] proves nothing. Each other failure is the one of the reader.
pub(super) fn scan_flv_heads(
    located: &mut LocatedFlvInput,
    request: &FlvInputRequest<'_>,
    stage: &PreparationStageCell,
    limit: Duration,
    work: HeadWork,
    cancel: &AtomicBool,
) -> Result<BTreeSet<u64>, FlvInputFallback> {
    let running = stage.start_flv_scan(limit);
    let (answer, late) = watch_flv_read(cancel, Some(running.limit), |stop| {
        let request = FlvInputRequest {
            cancel: Some(Arc::clone(stop)),
            ..request.clone()
        };
        match work {
            HeadWork::Scan => {
                located.scan(stop)?;
                located.make_heads_again(&request)
            }
            HeadWork::Proof => {
                let heads = located.proven_heads(stop)?;
                located.write_heads(&request, heads.ok_or(FlvInputFallback::HeadsNotProven)?)
            }
        }
    });
    match answer {
        // The reader has one flag for the Stop and for the limit.
        Err(FlvInputFallback::Canceled) if late => Err(FlvInputFallback::ScanTimedOut(limit)),
        answer => answer,
    }
}

/// Run `read`, which reads an FLV source, with a flag that stops it at its next block read. A
/// watcher sets the flag when `cancel` is set, or when `read` runs for longer than `limit`. The
/// answer is the one of `read`, and whether the limit was the first of the two.
pub(in crate::commands) fn watch_flv_read<T>(
    cancel: &AtomicBool,
    limit: Option<Duration>,
    read: impl FnOnce(&Arc<AtomicBool>) -> T,
) -> (T, bool) {
    let started = Instant::now();
    let late = AtomicBool::new(false);
    // True when the read must stop.
    let look = || {
        if cancel.load(Ordering::SeqCst) {
            return true;
        }
        let over = limit.is_some_and(|limit| started.elapsed() >= limit);
        late.fetch_or(over, Ordering::SeqCst);
        over
    };
    // A cancel that came first stops the first read, before the watcher looks.
    let stop = Arc::new(AtomicBool::new(look()));
    let done = AtomicBool::new(false);
    let answer = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::SeqCst) {
                if look() {
                    stop.store(true, Ordering::SeqCst);
                    return;
                }
                std::thread::sleep(FLV_CANCEL_POLL);
            }
        });
        // The watcher stops also when the read panics.
        let _done = SetOnDrop(&done);
        read(&stop)
    });
    (answer, late.load(Ordering::SeqCst))
}

/// Where the FLV input of a source keeps its files: the reader keeps its keyframe table in the
/// application cache directory (ADR 046, ADR 057), and the export writes the heads into its work
/// directory (ADR 055).
#[derive(Clone, Copy)]
pub(in crate::commands) struct FlvPlace<'a> {
    /// The application cache directory, which holds the cache of the FLV reader.
    pub(in crate::commands) cache_directory: &'a Path,
    /// The work directory of the export, which receives the heads.
    pub(in crate::commands) work_directory: &'a WorkDirectory,
    /// The index of the source in the plan, which names the head of its earliest slice.
    pub(in crate::commands) source_index: usize,
    /// The number of the first head of the source behind that one ([`FlvInputRequest::next_head`]).
    pub(in crate::commands) next_head: usize,
    /// The size and the modification time of the revision that the pieces were marked against,
    /// when the request names one (ADR 058).
    pub(in crate::commands) expected: Option<(u64, i64)>,
    /// True to end the run with `sourceRevisionMismatch` when the file no longer holds
    /// [`Self::expected`] at the locate, instead of taking the file as it is now. The Export Frame
    /// command sets it (ADR 069). A video export does not.
    pub(in crate::commands) strict_revision: bool,
    /// The clock of the preparation, which times the scan of the source when a slice does not pass
    /// its check, or `None` for a caller that scans no file.
    pub(in crate::commands) scan_clock: Option<&'a PreparationStageCell>,
    /// True for an export that writes video, which fits each picture of a source whose picture size
    /// changes (ADR 101), and for the Export Frame command. It needs [`Self::scan_clock`].
    pub(in crate::commands) fits_pictures: bool,
    /// True for the Export Frame command (ADR 104). When its slice does not pass the first check, the
    /// scan must prove the head ([`HeadWork::Proof`]). The read of the pictures must give an answer. It
    /// needs [`Self::fits_pictures`].
    pub(in crate::commands) proves_heads: bool,
    /// The question of [`takes_the_shown_width`] for the checks of the slices and for the read of their
    /// pictures. The Export Frame command answers no, because its image has a size of its own.
    ///
    /// [`takes_the_shown_width`]: super::pictures::takes_the_shown_width
    pub(in crate::commands) crops_on_the_left: &'a dyn Fn() -> bool,
}

/// Sets its flag when it drops, also during the unwind of a panic.
pub(in crate::commands) struct SetOnDrop<'a>(pub(in crate::commands) &'a AtomicBool);

impl Drop for SetOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// How often the watcher of [`watch_flv_read`] looks at the cancel flag of the run and at the limit
/// of the read.
const FLV_CANCEL_POLL: std::time::Duration = std::time::Duration::from_millis(20);
