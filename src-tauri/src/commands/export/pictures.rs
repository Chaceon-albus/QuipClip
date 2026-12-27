//! The read of the pictures: where the picture format or the colors of a source change near its pieces
//! (ADR 101, ADR 105).

use super::{watch_flv_read, ExportCommandError, PreparationStageCell};
use crate::ffmpeg::export::flv_input::{
    FlvInputFallback, FlvInputRequest, InputSlice, LocatedFlvInput,
};
use crate::ffmpeg::export::{
    input_seek_seconds, ExportErrorCode, SegmentBoundary, FORMAT_MARGIN_SECONDS,
};
use crate::ffmpeg::pictures::{
    can_change, changing_runs, colors_change_inside, probe_file_pictures, probe_input_pictures,
    FileRead, PictureRange, PictureRun, Pictures, ReadTime,
};
use crate::ffmpeg::{FfmpegPaths, MediaProbe, ProbeError};
use crate::flv::SliceHeads;
use crate::time::{pts_seconds, Rational};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// The most different picture sizes of one source that an export fits. The chain of a piece can
/// hold two terms for each size.
const MOST_PICTURE_SIZES: usize = 64;

/// The plain data that [`read_pictures`] needs.
#[derive(Clone, Copy)]
pub(in crate::commands) struct PictureReadRequest<'a> {
    pub(in crate::commands) executables: &'a FfmpegPaths,
    pub(in crate::commands) source: &'a Path,
    pub(in crate::commands) probe: &'a MediaProbe,
    /// The pieces of each input of the source, in the order of the inputs.
    pub(in crate::commands) inputs: &'a [Vec<SegmentBoundary>],
    /// True for the Export Frame command, whose one piece holds one picture.
    pub(in crate::commands) for_frame: bool,
    /// The question of [`takes_the_shown_width`]. The read of an image does not ask it.
    pub(in crate::commands) crops_on_the_left: &'a dyn Fn() -> bool,
    pub(in crate::commands) cancel: &'a AtomicBool,
    /// The cell whose clock times the read, and which records a read that failed.
    pub(in crate::commands) stage: &'a PreparationStageCell,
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
    /// True when a slice did not pass its first check, so the scan wrote the heads again.
    pub(super) scanned: bool,
    /// True for the Export Frame command ([`super::FlvPlace::proves_heads`]).
    pub(super) for_frame: bool,
    /// The question of [`takes_the_shown_width`]. The read of an image does not ask it.
    pub(super) crops_on_the_left: &'a dyn Fn() -> bool,
    /// How long the read can take.
    pub(super) limit: Duration,
    pub(super) cancel: &'a AtomicBool,
    /// The cell whose clock times the read, and which records a read that failed.
    pub(super) stage: &'a PreparationStageCell,
}

/// Whether ffprobe must give the width that the stream with `probe` shows, also when a parameter set
/// crops the pictures on the left (ADR 101). An export needs the width that the filter graph of its
/// ffmpeg gets. `crops_on_the_left` tells whether that is the shown one, and only a codec with such
/// parameter sets asks it.
pub(super) fn takes_the_shown_width(
    probe: &MediaProbe,
    crops_on_the_left: &dyn Fn() -> bool,
) -> bool {
    matches!(&*probe.video_codec, "h264" | "hevc") && crops_on_the_left()
}

/// The parts of a source near its pieces: those of one format when its picture format changes there
/// ([`changing_runs`]), and those of one kind of colors when they change inside a piece
/// ([`colors_change_inside`]). A list is empty in each other case. The source opens no slices of an FLV,
/// which [`fit_flv_pictures`] reads.
///
/// There is no read, and the export runs as for a source without a change, when:
///
/// - The probe reports a rotation. FFmpeg then puts a `transpose` in front of the chain, which
///   cannot take another size.
/// - The source is an FLV, which then keeps the input seek. Its pictures are then not known.
///
/// A failure of the read does not fail the export. Its reason goes to the log, and the export runs
/// as for a source without a change. The cell of the preparation records it
/// ([`PreparationStageCell::has_unknown_pictures`]). A cancel ends the run as canceled.
///
/// The read can need a whole file, so its limit grows with the size of the file. The limit of
/// preparation does not count its time (`LongReadClock`).
pub(in crate::commands) fn read_pictures(
    request: PictureReadRequest<'_>,
    size_of: impl FnOnce(&Path) -> Option<u64>,
) -> Result<Pictures, ExportCommandError> {
    let PictureReadRequest {
        source,
        probe,
        inputs,
        cancel,
        stage,
        ..
    } = request;
    if probe.rotation != 0 {
        return Ok(Pictures::default());
    }
    if probe.format_names.iter().any(|name| name == "flv") {
        stage.record_unknown_pictures();
        return Ok(Pictures::default());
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
    Ok(usable_pictures(found, probe, inputs, cancel, stage)?.unwrap_or_default())
}

/// The lists in `found`, each empty when the export must do nothing about it ([`read_pictures`]), or
/// `None` when the export cannot use them. The reason then goes to the log, and `stage` records it.
/// `inputs` has the pieces of each input of the source.
fn usable_pictures(
    found: Result<Pictures, NoPictures>,
    probe: &MediaProbe,
    inputs: &[Vec<SegmentBoundary>],
    cancel: &AtomicBool,
    stage: &PreparationStageCell,
) -> Result<Option<Pictures>, ExportCommandError> {
    let canceled = || ExportCommandError::new(ExportErrorCode::Canceled);
    let reason = match found {
        Ok(Pictures {
            formats,
            mut colors,
        }) => {
            let formats = changing_runs(formats, probe);
            let sizes: BTreeSet<_> = formats
                .iter()
                .map(|run| (run.format.width, run.format.height))
                .collect();
            if sizes.len() <= MOST_PICTURE_SIZES {
                let is_across = |piece: &SegmentBoundary| {
                    colors_change_inside(&colors, piece.in_pts, piece.out_pts)
                };
                if !inputs.iter().flatten().any(is_across) {
                    colors.clear();
                }
                return Ok(Some(Pictures { formats, colors }));
            }
            format!("they have {} different sizes", sizes.len())
        }
        Err(NoPictures::Canceled) => return Err(canceled()),
        // The process can fail in the poll in which the flag comes. That is a cancel too.
        Err(NoPictures::Unknown(_)) if cancel.load(Ordering::SeqCst) => return Err(canceled()),
        Err(NoPictures::Unknown(reason)) => reason,
    };
    eprintln!("export: the pictures of a source are not known: {reason}");
    stage.record_unknown_pictures();
    Ok(None)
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
///
/// With [`FlvPictures::for_frame`], there is no step 2 (ADR 104). The FFmpeg process of the image
/// decodes the slice with the head that passed its check, so step 3 decodes with that head too. It
/// then finds the size that this process gives, and [`can_keep_a_size`] does not count. When step 3
/// gives no answer, the size of the image is not known. The answer is then `None`, and the command
/// fails with `flvInputUnavailable`.
/// After a scan, step 1 does not end the read: the table of the reader does not know what the proof
/// found, so the walk can miss the change.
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
            let running = read.stage.start_picture_read(read.limit);
            let time = ReadTime::starting(running.limit);
            pictures_of_slices(&mut located, read, time, &mut wrote_heads)
        };
        let found = usable_pictures(found, probe, read.inputs, read.cancel, read.stage)?;
        if read.for_frame {
            // The second check can see a wider picture than this read, which gives the shown width.
            needs_pictures = found.is_none();
        }
        located.pictures = found.unwrap_or_default();
    }
    if located.pictures == Pictures::default() && wrote_heads {
        match write_heads(&mut located, read, first_heads) {
            Ok(()) => {}
            Err(FlvInputFallback::Canceled) => {
                return Err(ExportCommandError::new(ExportErrorCode::Canceled))
            }
            Err(_) => needs_pictures = true,
        }
    }
    if needs_pictures && located.pictures.formats.is_empty() {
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

/// The time behind the last Out point that the read takes. An image needs no picture there, so one
/// second is enough (ADR 104). With less, an Out point that a rounded time cuts could hide the
/// keyframe at the position.
fn margin_behind(for_frame: bool) -> Rational {
    if for_frame {
        Rational::new(1, 1).expect("1/1 is a valid Rational")
    } else {
        margin()
    }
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
) -> Result<Pictures, NoPictures> {
    let PictureReadRequest {
        executables,
        source,
        probe,
        inputs,
        for_frame,
        crops_on_the_left,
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
        behind: margin_behind(for_frame),
        for_frame,
        time,
    };
    let is_mpegts = probe.format_names.iter().any(|name| name == "mpegts");
    if !is_mpegts && !can_change(executables, &read, cancel)? {
        return Ok(Pictures::default());
    }
    // The question about ffmpeg has a time limit of its own, so it takes nothing from this one.
    let (unaligned, time) =
        time.pausing(|| for_frame || takes_the_shown_width(probe, crops_on_the_left));
    let read = FileRead { time, ..read };
    let found = probe_file_pictures(&executables.ffprobe, &read, unaligned, cancel)?;
    Ok(found)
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
) -> Result<Pictures, NoPictures> {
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
        let goal = last_out(pieces, probe)?.add(margin_behind(read.for_frame))?;
        let goal = goal.mul(milliseconds)?;
        goal.num().div_euclid(goal.den()).checked_add(1)
    };
    let goals = inputs.iter().map(goal_of).collect::<Option<Vec<i64>>>();
    let goals = goals.ok_or_else(out_of_range)?;
    let walk = within(cancel, time, |stop| located.video_walk(&goals, stop))?;
    if walk.steady && !(read.for_frame && read.scanned) {
        return Ok(Pictures::default());
    }
    if !read.for_frame {
        let Some(heads) = within(cancel, time, |stop| located.proven_heads(stop))? else {
            let reason = "the tags do not prove that each slice decodes as in the whole file";
            return Err(NoPictures::Unknown(reason.to_owned()));
        };
        *wrote_heads = true;
        write_heads(located, read, heads).map_err(|reason| match reason {
            FlvInputFallback::Canceled => NoPictures::Canceled,
            reason => NoPictures::Unknown(format!("{reason:?}")),
        })?;
    }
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
    // As in `pictures_of_file`.
    let (unaligned, time) =
        time.pausing(|| read.for_frame || takes_the_shown_width(probe, read.crops_on_the_left));
    let found = probe_input_pictures(ffprobe, &inputs, index, unaligned, time, cancel)?;
    let starts_later = |slice: &InputSlice| slice.offset != flv.first_frame_offset;
    let starts_later = !read.for_frame && flv.slices.iter().any(starts_later);
    if starts_later && can_keep_a_size(&found.formats, probe) {
        let reason = "a decoder that starts at a slice can keep the size of its first picture";
        return Err(NoPictures::Unknown(reason.to_owned()));
    }
    Ok(found)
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
