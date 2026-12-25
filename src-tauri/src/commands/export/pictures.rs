//! The read of the pictures: where the picture format of a source changes near its pieces (ADR 101).

use super::{watch_flv_read, ExportCommandError, PreparationStageCell};
use crate::ffmpeg::export::flv_input::{
    FlvInputFallback, FlvInputRequest, InputSlice, LocatedFlvInput,
};
use crate::ffmpeg::export::{
    input_seek_seconds, ExportErrorCode, SegmentBoundary, FORMAT_MARGIN_SECONDS,
};
use crate::ffmpeg::pictures::{
    can_change, changing_runs, probe_file_pictures, probe_input_pictures, FileRead, PictureRange,
    PictureRun, ReadTime,
};
use crate::ffmpeg::{FfmpegPaths, MediaProbe, ProbeError};
use crate::flv::SliceHeads;
use crate::time::{pts_seconds, Rational};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// The most different picture sizes of one source that an export fits. The chain of a piece can
/// hold two terms for each size.
const MOST_PICTURE_SIZES: usize = 64;

/// The plain data that [`read_pictures`] needs.
#[derive(Clone, Copy)]
pub(super) struct PictureReadRequest<'a> {
    pub(super) executables: &'a FfmpegPaths,
    pub(super) source: &'a Path,
    pub(super) probe: &'a MediaProbe,
    /// The pieces of each input of the source, in the order of the inputs.
    pub(super) inputs: &'a [Vec<SegmentBoundary>],
    pub(super) cancel: &'a AtomicBool,
    /// The cell whose clock times the read.
    pub(super) stage: &'a PreparationStageCell,
}

/// What [`fit_flv_pictures`] needs beside the input.
#[derive(Clone, Copy)]
pub(super) struct FlvPictures<'a> {
    pub(super) ffprobe: &'a Path,
    /// The request that made the input.
    pub(super) request: &'a FlvInputRequest<'a>,
    /// The pieces of each input of the source, in the order of the inputs.
    pub(super) inputs: &'a [Vec<SegmentBoundary>],
    /// True when a slice was accepted whose first picture has another size than the probe.
    pub(super) has_other_size: bool,
    pub(super) cancel: &'a AtomicBool,
    /// The cell whose clock times the read.
    pub(super) stage: &'a PreparationStageCell,
}

/// The parts of a source near its pieces when its picture format changes there ([`changing_runs`]).
/// Nothing when it does not change. The source opens no slices of an FLV, which
/// [`fit_flv_pictures`] reads.
///
/// There is no read, and the export runs as for a source without a change, when:
///
/// - The probe reports a rotation. FFmpeg then puts a `transpose` in front of the chain, which
///   cannot take another size.
/// - The source is an FLV, which then keeps the input seek.
///
/// A failure of the read does not fail the export. Its reason goes to the log, and the export runs
/// as for a source without a change. A cancel ends the run as canceled.
///
/// The read can need a whole file, so its limit grows with the size of the file. The limit of
/// preparation does not count its time (`LongReadClock`).
pub(super) fn read_pictures(
    request: PictureReadRequest<'_>,
    size_of: impl FnOnce(&Path) -> Option<u64>,
) -> Result<Vec<PictureRun>, ExportCommandError> {
    let PictureReadRequest {
        source,
        probe,
        cancel,
        stage,
        ..
    } = request;
    if probe.rotation != 0 || probe.format_names.iter().any(|name| name == "flv") {
        return Ok(Vec::new());
    }
    let size = size_of(source);
    // The look at the size can block on a share.
    if cancel.load(Ordering::SeqCst) {
        return Err(ExportCommandError::new(ExportErrorCode::Canceled));
    }
    let found = {
        let running = stage.start_picture_read(stage.long_read_limit(size));
        pictures_of_file(request, ReadTime::starting(running.limit))
    };
    usable_runs(found, probe, cancel)
}

/// The changes among the parts in `found`, or nothing when the export cannot use them. The reason
/// then goes to the log.
fn usable_runs(
    found: Result<Vec<PictureRun>, NoPictures>,
    probe: &MediaProbe,
    cancel: &AtomicBool,
) -> Result<Vec<PictureRun>, ExportCommandError> {
    let canceled = || ExportCommandError::new(ExportErrorCode::Canceled);
    let reason = match found {
        Ok(runs) => {
            let runs = changing_runs(runs, probe);
            let sizes: BTreeSet<_> = runs
                .iter()
                .map(|run| (run.format.width, run.format.height))
                .collect();
            if sizes.len() <= MOST_PICTURE_SIZES {
                return Ok(runs);
            }
            format!("they have {} different sizes", sizes.len())
        }
        Err(NoPictures::Canceled) => return Err(canceled()),
        // The process can fail in the poll in which the flag comes. That is a cancel too.
        Err(NoPictures::Unknown(_)) if cancel.load(Ordering::SeqCst) => return Err(canceled()),
        Err(NoPictures::Unknown(reason)) => reason,
    };
    eprintln!("export: the pictures of a source are not known: {reason}");
    Ok(Vec::new())
}

/// The FLV input `located` with its [`LocatedFlvInput::pictures`] (ADR 101), or `None` when the
/// source keeps the input seek.
///
/// 1. A walk of the tags near the pieces, which is much quicker than a decode of the keyframes.
///    Mostly it proves that the picture format does not change ([`LocatedFlvInput::video_walk`]), and
///    then nothing follows.
/// 2. A walk of all tags in front of the slices, which gives the right heads or no answer
///    ([`LocatedFlvInput::proven_heads`]). FFmpeg can decode pictures through a head of another size
///    with no error, so no decode can prove a head. A head that was wrong is written again.
/// 3. The decode of the keyframes through these heads.
///
/// When a step gives no answer or finds no change, the export runs as if there were no such read. The
/// slices then get their first heads again, and the source keeps the input seek when a slice has
/// another size than the probe.
pub(super) fn fit_flv_pictures(
    mut located: LocatedFlvInput,
    read: FlvPictures<'_>,
) -> Result<Option<LocatedFlvInput>, ExportCommandError> {
    let probe = read.request.probe;
    // True when the slices are of no use without the pictures.
    let mut needs_pictures = read.has_other_size;
    let first_heads = located.heads().clone();
    let mut wrote_heads = false;
    if probe.rotation == 0 {
        let found = {
            let stage = read.stage;
            let limit = stage.long_read_limit(Some(located.revision_size()));
            let running = stage.start_picture_read(limit);
            let time = ReadTime::starting(running.limit);
            pictures_of_slices(&mut located, read, time, &mut wrote_heads)
        };
        located.pictures = usable_runs(found, probe, read.cancel)?;
    }
    if located.pictures.is_empty() && wrote_heads {
        match write_heads(&mut located, read, first_heads) {
            Ok(()) => {}
            Err(FlvInputFallback::Canceled) => {
                return Err(ExportCommandError::new(ExportErrorCode::Canceled))
            }
            Err(_) => needs_pictures = true,
        }
    }
    if needs_pictures && located.pictures.is_empty() {
        eprintln!("export: the FLV source keeps the input seek: its slices need the pictures");
        return Ok(None);
    }
    Ok(Some(located))
}

/// Why a read knows no pictures.
#[derive(Debug)]
enum NoPictures {
    Canceled,
    Unknown(String),
}

impl From<ProbeError> for NoPictures {
    fn from(error: ProbeError) -> Self {
        match error {
            ProbeError::Canceled => Self::Canceled,
            error => Self::Unknown(error.to_string()),
        }
    }
}

fn out_of_range() -> NoPictures {
    NoPictures::Unknown("a time is out of range".to_owned())
}

/// The time around the pieces that the read of an input takes too, in front of its seek point and
/// behind its last Out point. The read of the audio takes the same time (ADR 098), because a seek
/// can land in front of its point, and a decoder reads some packets more than a piece holds.
fn margin() -> Rational {
    Rational::new(FORMAT_MARGIN_SECONDS, 1)
        .expect("FORMAT_MARGIN_SECONDS/1 always reduces to a valid Rational")
}

/// The last Out point of `pieces` in seconds.
fn last_out(pieces: &[SegmentBoundary], probe: &MediaProbe) -> Option<Rational> {
    let out = pieces.iter().map(|piece| piece.out_pts).max()?;
    pts_seconds(out, probe.video_time_base)
}

/// The pictures of a source that is no FLV.
///
/// An MPEG-TS has no header for the parameter sets, so its packets hold them, and they can change.
/// Another file mostly holds one set in its header and none in its packets, and then there is no
/// change ([`can_change`]).
fn pictures_of_file(
    request: PictureReadRequest<'_>,
    time: ReadTime,
) -> Result<Vec<PictureRun>, NoPictures> {
    let PictureReadRequest {
        executables,
        source,
        probe,
        inputs,
        cancel,
        ..
    } = request;
    let container_start = probe
        .format_start_time
        .unwrap_or_else(|| Rational::new(0, 1).expect("0/1 always reduces to a valid Rational"));
    let range_of = |pieces: &Vec<SegmentBoundary>| {
        let first = pieces.iter().map(|piece| piece.in_pts).min()?;
        let first = pts_seconds(first, probe.video_time_base)?;
        let start = match input_seek_seconds(first, container_start)? {
            Some(seek) => Some(seek.add(container_start)?.sub(margin())?),
            None => None,
        };
        Some(PictureRange {
            start: start.filter(|start| *start > container_start),
            out: last_out(pieces, probe)?,
        })
    };
    let ranges = inputs.iter().map(range_of).collect::<Option<Vec<_>>>();
    let read = FileRead {
        source,
        probe,
        ranges: &ranges.ok_or_else(out_of_range)?,
        behind: margin(),
        time,
    };
    let is_mpegts = probe.format_names.iter().any(|name| name == "mpegts");
    if !is_mpegts && !can_change(executables, &read, cancel)? {
        return Ok(Vec::new());
    }
    Ok(probe_file_pictures(&executables.ffprobe, &read, cancel)?)
}

/// Write `heads` for the slices of `located`. This reads no byte of the source, so only a cancel can
/// stop it.
fn write_heads(
    located: &mut LocatedFlvInput,
    read: FlvPictures<'_>,
    heads: SliceHeads,
) -> Result<(), FlvInputFallback> {
    let (written, _) = watch_flv_read(read.cancel, None, |stop| {
        let request = FlvInputRequest {
            cancel: Some(Arc::clone(stop)),
            ..read.request.clone()
        };
        located.write_heads(&request, heads)
    });
    written.map(|_| ())
}

/// The pictures of the slices of `located` ([`fit_flv_pictures`]). It sets `wrote_heads` in front of a
/// write of the heads, because a write that fails can leave some of them changed.
fn pictures_of_slices(
    located: &mut LocatedFlvInput,
    read: FlvPictures<'_>,
    time: ReadTime,
    wrote_heads: &mut bool,
) -> Result<Vec<PictureRun>, NoPictures> {
    let FlvPictures {
        ffprobe,
        request,
        inputs,
        cancel,
        ..
    } = read;
    let FlvInputRequest { source, probe, .. } = *request;
    let milliseconds = Rational::new(1000, 1).ok_or_else(out_of_range)?;
    let goal_of = |pieces: &Vec<SegmentBoundary>| {
        let goal = last_out(pieces, probe)?.add(margin())?.mul(milliseconds)?;
        goal.num().div_euclid(goal.den()).checked_add(1)
    };
    let goals = inputs.iter().map(goal_of).collect::<Option<Vec<i64>>>();
    let goals = goals.ok_or_else(out_of_range)?;
    let walk = within(cancel, time, |stop| located.video_walk(&goals, stop))?;
    if walk.steady {
        return Ok(Vec::new());
    }
    let Some(heads) = within(cancel, time, |stop| located.proven_heads(stop))? else {
        let reason = "the tags do not prove that each slice decodes as in the whole file";
        return Err(NoPictures::Unknown(reason.to_owned()));
    };
    *wrote_heads = true;
    write_heads(located, read, heads).map_err(|reason| match reason {
        FlvInputFallback::Canceled => NoPictures::Canceled,
        reason => NoPictures::Unknown(format!("{reason:?}")),
    })?;
    let flv = &located.input;
    let work_directory = request.work_directory.path();
    let slices = flv.slices.iter().zip(goals.iter().zip(&walk.ends));
    let inputs = slices.map(|(slice, (&goal, &end))| {
        let url = flv.preparation_url(slice, work_directory, source);
        // The read stops in front of its end, and it must decode the keyframe that ended the walk.
        let end = end.unwrap_or(goal).checked_add(1)?;
        Some((OsString::from(url), Rational::new(end, 1000)?))
    });
    let inputs = inputs
        .collect::<Option<Vec<_>>>()
        .ok_or_else(out_of_range)?;
    let index = probe.video_stream_index;
    let runs = probe_input_pictures(ffprobe, &inputs, index, time, cancel)?;
    let starts_later = |slice: &InputSlice| slice.offset != flv.first_frame_offset;
    if flv.slices.iter().any(starts_later) && can_keep_a_size(&runs, probe) {
        let reason = "a decoder that starts at a slice can keep the size of its first picture";
        return Err(NoPictures::Unknown(reason.to_owned()));
    }
    Ok(runs)
}

/// True for H.264 when two sizes of `runs` and `probe` are the same after a round up to 16 pixels.
///
/// The H.264 decoder of FFmpeg starts with the size of its container. While a new parameter set has a
/// size that is the same after this round up, and that is not smaller, the decoder keeps the first
/// one. So a decoder that starts at a slice can remove rows that a decoder of the whole file shows.
pub(super) fn can_keep_a_size(runs: &[PictureRun], probe: &MediaProbe) -> bool {
    if probe.video_codec != "h264" {
        return false;
    }
    let sizes = runs.iter().map(|run| (run.format.width, run.format.height));
    let sizes: BTreeSet<_> = sizes.chain([(probe.width, probe.height)]).collect();
    let rounded = |&(width, height): &(u32, u32)| (width.div_ceil(16), height.div_ceil(16));
    sizes.iter().map(rounded).collect::<BTreeSet<_>>().len() < sizes.len()
}

/// Run `read`, which reads an FLV source, in the time that is left ([`watch_flv_read`]).
fn within<T>(
    cancel: &AtomicBool,
    time: ReadTime,
    read: impl FnOnce(&Arc<AtomicBool>) -> Result<T, FlvInputFallback>,
) -> Result<T, NoPictures> {
    let (answer, late) = watch_flv_read(cancel, Some(time.left()?), read);
    answer.map_err(|reason| match reason {
        // The reader has one flag for the Stop and for the limit.
        FlvInputFallback::Canceled if !late => NoPictures::Canceled,
        reason => NoPictures::Unknown(format!("{reason:?}")),
    })
}
