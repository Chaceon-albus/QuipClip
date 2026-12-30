//! The length and the end of an FLV from its tags, which are better than those of ffprobe
//! (ADR 046, ADR 052).

use super::video_tail::{ceil_to_ticks, nominal_interval_ticks};
use super::MediaProbe;
use crate::time::{pts_seconds, Pts, Rational};
use std::path::Path;

/// Correct the length of an FLV with what the tags of the file show (ADR 046).
///
/// The length counts from the first video frame to the end of the last one: the latest video
/// presentation time, plus one frame interval, less the video start. ffprobe's `format.duration`
/// is the end timestamp of an FLV without `onMetaData` and the length that the metadata gives
/// otherwise, so it serves neither case exactly. A length below 0, as timestamps that restart
/// give, keeps the probe as it is.
pub fn correct_flv_probe(probe: &mut MediaProbe, extent: Option<crate::flv::locate::Extent>) {
    let Some(extent) = extent else {
        return;
    };
    let Some(last_ms) = extent.last_video_pts else {
        return;
    };
    let start_ms = probe
        .video_start_pts
        .and_then(|pts| pts_seconds(pts, probe.video_time_base))
        .map(|seconds| seconds.to_f64() * 1000.0)
        .or(extent.first_video_pts.map(|pts| pts as f64));
    let Some(start_ms) = start_ms else {
        return;
    };
    // The average rate first: after `flv_average_rate` it is the real rate of a constant-rate
    // file, and on a variable-rate file `r_frame_rate` can be a much higher guess.
    let interval_ms = probe
        .avg_frame_rate
        .or(probe.r_frame_rate)
        .map(|rate| 1000.0 / rate.to_f64())
        .filter(|interval| interval.is_finite() && *interval > 0.0)
        .unwrap_or(0.0);
    let length = (last_ms as f64 + interval_ms - start_ms) / 1000.0;
    if length.is_finite() && length >= 0.0 {
        probe.approximate_duration_seconds = Some(length);
    }
}

/// The exclusive end of the video of an FLV whose latest video frame shows at `last_ms`
/// milliseconds (ADR 052): that time plus the nominal frame interval, in ticks of the video time
/// base and rounded up to a whole tick.
///
/// The tags of an FLV carry no duration of a frame, so the nominal interval stands in for the
/// duration of the last frame, as it does for a packet without one in
/// [`super::video_end_from_packets`]. ffprobe gives an FLV the time base 1/1000, so the time of the
/// tag is already a whole number of ticks; the exact arithmetic serves any other time base as well.
/// `None` without a rate, and when the end is not after the video start.
pub(super) fn flv_video_end(probe: &MediaProbe, last_ms: i64) -> Option<Pts> {
    let interval = nominal_interval_ticks(
        probe.avg_frame_rate.or(probe.r_frame_rate),
        probe.video_time_base,
    )?;
    let last = Rational::new(last_ms, 1000)?.div(probe.video_time_base)?;
    let end = ceil_to_ticks(last.add(interval)?);
    match probe.video_start_pts {
        Some(start) if end <= start.value() => None,
        _ => Some(Pts::new(end)),
    }
}

/// Correct the probe of the FLV at `path` with its tags in its first `size` bytes, when it is an
/// FLV that the reader can read, and return the extent that the tags gave. Any other file keeps
/// the probe as ffprobe gave it and gives no extent.
pub(super) fn correct_flv_file(
    probe: &mut MediaProbe,
    path: &Path,
    size: u64,
) -> Option<crate::flv::locate::Extent> {
    if !probe.format_names.iter().any(|name| name == "flv")
        || !crate::flv::has_signature(path).unwrap_or(false)
    {
        return None;
    }
    let extent = crate::flv::FlvSource::open_within(path, size, None)
        .and_then(|source| source.extent())
        .ok();
    correct_flv_probe(probe, extent);
    extent
}
