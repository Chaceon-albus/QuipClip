//! The times of an audio source (ADR 109): its start, its exact end and its length.
//!
//! An audio source is a file with an audio stream and no pictures. The first run of ffprobe does not
//! give the right times for each of these files:
//!
//! - It gives no start for a WAV and for a raw AAC file. For a stream that starts late in a Matroska or
//!   an MPEG-TS, it gives the start of the container (ADR 014).
//! - It estimates the length of a raw AAC file from its bitrate, and that length can be twice the real
//!   one. A file that a web page recorded has no length.
//! - The end of the last packet is not the end of the sound. An encoder fills its last packet, and the
//!   decoder removes that part again. A WMA has one more frame behind its last packet.
//!
//! So [`take_times`] finds the end of the last packet, and then it decodes the last seconds of the
//! file. The end of the last frame is the end of the source.

use super::pictures::{read_lines, ReadTime};
use super::probe::{
    probe_first_audio_packet, time_out_of_range, video_tail_interval, video_tail_restart,
    video_tail_start, MediaProbe, ProbeDataError, ProbeError, ProbeParseError, PROBE_TIMEOUT,
};
use crate::time::{pts_seconds, Pts, Rational, TickCount};
use std::ffi::OsStr;
use std::path::Path;
use std::sync::atomic::AtomicBool;

/// How far in front of the end of the last packet the decode starts, in seconds. A decoder needs some
/// packets before it gives the right samples, and a packet of audio is much shorter than this.
const DECODED_SECONDS: i64 = 10;

/// Set the start, the exact end and the length of the audio source that `probe` describes.
///
/// Each run of ffprobe has [`PROBE_TIMEOUT`]. A video keeps an approximate end when its read fails,
/// but the ruler, the player and the export of an audio source need these times. So a file without one
/// of them fails here, and the import refuses it.
pub(super) fn take_times(
    ffprobe_path: &Path,
    media_path: &Path,
    probe: &mut MediaProbe,
) -> Result<(), ProbeError> {
    // A first packet in front of the start that ffprobe gives holds the samples that an encoder adds. The
    // start then stays, as in `AudioProbe::take_first_packet`.
    let first = first_packet_pts(ffprobe_path, media_path, probe)?;
    let start = first
        .max(probe.video_start_pts)
        .ok_or_else(|| missing("streams.audio.start_pts"))?;
    probe.video_start_pts = Some(start);
    let end = exact_end(ffprobe_path, media_path, probe)?;
    let length = end
        .and_then(|end| end.checked_sub(start.value()))
        .filter(|ticks| *ticks > 0);
    let seconds = length.and_then(|ticks| pts_seconds(Pts::new(ticks), probe.video_time_base));
    let (Some(end), Some(length), Some(seconds)) = (end, length, seconds) else {
        return Err(missing("streams.audio.end_pts"));
    };
    probe.video_end_pts = Some(Pts::new(end));
    probe.video_duration_ticks = TickCount::new(length);
    probe.approximate_duration_seconds = Some(seconds.to_f64());
    Ok(())
}

fn missing(field: &'static str) -> ProbeError {
    ProbeError::Parse {
        source: ProbeParseError::Invalid(ProbeDataError::MissingField { field }),
        stderr: Vec::new(),
    }
}

/// The PTS of the first packet of the time stream, or `None` when that packet has none.
fn first_packet_pts(
    ffprobe_path: &Path,
    media_path: &Path,
    probe: &MediaProbe,
) -> Result<Option<Pts>, ProbeError> {
    // The import has no cancel.
    let cancel = AtomicBool::new(false);
    let stream = probe.video_stream_index;
    let packet = probe_first_audio_packet(ffprobe_path, media_path, stream, &cancel)?;
    Ok(packet
        .and_then(|packet| packet.time)
        // The time is the PTS times the time base of the stream, so this gives the PTS again.
        .and_then(|time| time.div(probe.video_time_base))
        .filter(|ticks| ticks.den() == 1)
        .map(|ticks| Pts::new(ticks.num())))
}

/// The end of the last sample that the decoder gives ([`Decoded`]). `None` when no frame there has a
/// time, or when the sample rate is not known.
fn exact_end(
    ffprobe_path: &Path,
    media_path: &Path,
    probe: &MediaProbe,
) -> Result<Option<i64>, ProbeError> {
    let time_base = probe.video_time_base;
    let decoded = probe
        .audio
        .as_ref()
        .and_then(|audio| audio.sample_rate)
        .and_then(|rate| Rational::new(1, i64::from(rate)))
        .and_then(|seconds| seconds.div(time_base))
        .map(Decoded::new);
    let start = probe
        .video_start_pts
        .and_then(|pts| pts_seconds(pts, time_base));
    let (Some(decoded), Some(begin)) =
        (decoded, video_tail_restart(probe.format_start_time, start))
    else {
        return Ok(None);
    };

    // The end of the last packet. The estimate of the length can lie behind the real end. ffprobe then
    // gives the last packet of most formats, but nothing of a WAV.
    let near = video_tail_start(
        probe.format_start_time,
        start,
        probe.approximate_duration_seconds,
    );
    let read_packets = |from| {
        let entries = "packet=pts,duration";
        read_to_end(
            ffprobe_path,
            media_path,
            probe,
            from,
            entries,
            None,
            take_packet,
        )
    };
    let packets = match near.map(read_packets).transpose()?.flatten() {
        Some(end) => Some(end),
        None => read_packets(begin)?,
    };

    let from = packets
        .and_then(|end| pts_seconds(Pts::new(end), time_base))
        .and_then(|end| end.sub(Rational::new(DECODED_SECONDS, 1)?));
    let Some(from) = from else {
        return Ok(None);
    };
    let is_in_file = from.sub(begin).is_some_and(|after| after.num() >= 0);
    let decoded = read_to_end(
        ffprobe_path,
        media_path,
        probe,
        if is_in_file { from } else { begin },
        "frame=pts,best_effort_timestamp,nb_samples",
        decoded,
        Decoded::take_frame,
    )?;
    Ok(decoded.latest_end().flatten())
}

/// Read `entries` of the time stream from `from` seconds to the end of the file, and fold the lines of
/// the answer into `found`. A file of some hours can have more packets than a captured answer can hold,
/// so no line stays in memory.
fn read_to_end<T: Send + 'static>(
    ffprobe_path: &Path,
    media_path: &Path,
    probe: &MediaProbe,
    from: Rational,
    entries: &str,
    found: T,
    fold: fn(&mut T, &str) -> Result<(), ProbeParseError>,
) -> Result<T, ProbeError> {
    let stream = probe.video_stream_index.to_string();
    let Some(interval) = video_tail_interval(from) else {
        return Ok(found);
    };
    let arguments = [
        OsStr::new("-v"),
        OsStr::new("error"),
        OsStr::new("-select_streams"),
        OsStr::new(&stream),
        OsStr::new("-show_entries"),
        OsStr::new(entries),
        OsStr::new("-read_intervals"),
        OsStr::new(&interval),
        OsStr::new("-of"),
        OsStr::new("compact=p=0"),
        OsStr::new("-i"),
        media_path.as_os_str(),
    ];
    let time = ReadTime::starting(PROBE_TIMEOUT);
    read_lines(ffprobe_path, &arguments, time, &[], found, fold)
}

/// The value of the field `name` in one line of ffprobe: `<name>=<value>` with a `|` between them.
fn field<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    line.split('|')
        .filter_map(|field| field.split_once('='))
        .find(|(found, _)| *found == name)
        .map(|(_, value)| value.trim())
}

/// The whole number in the field `name`, or `None` for `N/A`.
fn number(line: &str, name: &str) -> Option<i64> {
    field(line, name)?.parse().ok()
}

/// Take the end of the packet of `line` when it is the latest one.
fn take_packet(end: &mut Option<i64>, line: &str) -> Result<(), ProbeParseError> {
    if let Some(pts) = number(line, "pts") {
        let duration = number(line, "duration").unwrap_or(0);
        let packet = pts.checked_add(duration).ok_or_else(time_out_of_range)?;
        *end = (*end).max(Some(packet));
    }
    Ok(())
}

/// The end of the decoded audio.
///
/// The timestamp of a frame is its time at the nearest tick, so the time lies in a range of one tick
/// around it. In a container with a time base of 1 ms, that is 48 samples at 48 kHz. But frames that
/// follow each other share one count of samples. So all of them together give a smaller range. Both of its
/// ends belong to it, because a muxer can round half a tick up or down.
///
/// Each frame counts at the sample rate of the probe. ffprobe does not tell the rate of a frame. So in a
/// file whose rate changes, the end can be wrong by about 0.1 s or less (ADR 109). The duration of a frame
/// is no help: the last packet of a fragmented MP4 can have a shorter one than its samples.
struct Decoded {
    /// The ticks of one sample.
    sample: Rational,
    /// The last frames that follow each other. `None` before the first timestamp.
    run: Option<Run>,
    /// The latest end of the frames in front of them.
    end: Option<i64>,
}

/// Frames that follow each other with no gap and no overlap.
struct Run {
    /// The range for the time of the first frame.
    first: (Rational, Rational),
    /// The samples of all frames.
    samples: i64,
}

impl Decoded {
    fn new(sample: Rational) -> Self {
        Self {
            sample,
            run: None,
            end: None,
        }
    }

    /// Take the frame of `line`. FFprobe 4.4 has no field `pts` for a frame.
    fn take_frame(&mut self, line: &str) -> Result<(), ProbeParseError> {
        let pts = match field(line, "pts") {
            Some(text) => text.parse().ok(),
            None => number(line, "best_effort_timestamp"),
        };
        let samples = number(line, "nb_samples").unwrap_or(0);
        self.add_frame(pts, samples).ok_or_else(time_out_of_range)
    }

    /// Add a frame, or `None` when a number overflows.
    ///
    /// A frame with no PTS follows the frame in front of it, as FFmpeg itself does it. The last frame of a
    /// WMA is one.
    fn add_frame(&mut self, pts: Option<i64>, samples: i64) -> Option<()> {
        let range = match pts {
            Some(pts) => Some((halves(pts, -1)?, halves(pts, 1)?)),
            None => None,
        };
        let Some(run) = &mut self.run else {
            self.run = range.map(|first| Run { first, samples });
            return Some(());
        };
        if let Some((low, high)) = range {
            let before = Rational::new(run.samples, 1)?.mul(self.sample)?;
            let low_of_first = low.sub(before)?.max(run.first.0);
            let high_of_first = high.sub(before)?.min(run.first.1);
            if low_of_first >= high_of_first {
                // The frame does not follow the run: there is a gap or an overlap.
                self.end = self.latest_end()?;
                self.run = Some(Run {
                    first: (low, high),
                    samples,
                });
                return Some(());
            }
            run.first = (low_of_first, high_of_first);
        }
        run.samples = run.samples.checked_add(samples)?;
        Some(())
    }

    /// The latest end of a frame, `Some(None)` when no frame has a time, or `None` when a number
    /// overflows.
    ///
    /// The first whole tick in the range for the end of the last frame is the end, because most sounds end
    /// on a whole millisecond. With no whole tick there, it is the last tick in front of the range, so that
    /// the source has no silence at its end.
    fn latest_end(&self) -> Option<Option<i64>> {
        let Some(run) = &self.run else {
            return Some(self.end);
        };
        let length = Rational::new(run.samples, 1)?.mul(self.sample)?;
        let (low, high) = (run.first.0.add(length)?, run.first.1.add(length)?);
        let next = low.num().div_euclid(low.den()) + i64::from(low.den() != 1);
        let is_in_range = Rational::new(next, 1)? <= high;
        let end = if is_in_range { next } else { next - 1 };
        Some(self.end.max(Some(end)))
    }
}

/// `tick` and `count` halves of a tick.
fn halves(tick: i64, count: i64) -> Option<Rational> {
    Rational::new(tick, 1)?.add(Rational::new(count, 2)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn end_of(lines: &[&str], rate: i64, time_base: (i64, i64)) -> Option<i64> {
        let time_base = Rational::new(time_base.0, time_base.1).unwrap();
        let sample = Rational::new(1, rate).unwrap().div(time_base).unwrap();
        let mut decoded = Decoded::new(sample);
        for line in lines {
            decoded.take_frame(line).unwrap();
        }
        decoded.latest_end().unwrap()
    }

    #[test]
    fn the_end_of_the_last_frame_counts_its_samples() {
        // The decoder removed the padding of the last packet of this MP3, which has 1152 samples.
        let mp3 = [
            "pts=423198720|best_effort_timestamp=423198720|nb_samples=1152",
            "pts=423567360|best_effort_timestamp=423567360|nb_samples=457",
        ];
        assert_eq!(
            end_of(&mp3, 44_100, (1, 14_112_000)),
            Some(423_567_360 + 457 * 320)
        );
        // The latest end counts, and not the end of the last line.
        let back = ["pts=100|nb_samples=100", "pts=50|nb_samples=100"];
        assert_eq!(end_of(&back, 48_000, (1, 48_000)), Some(200));
        assert_eq!(end_of(&[], 44_100, (1, 1000)), None);
        // An ffprobe that names no `pts` for a frame.
        let old = ["best_effort_timestamp=48000|nb_samples=960"];
        assert_eq!(end_of(&old, 48_000, (1, 48_000)), Some(48_960));
    }

    /// The end that the timestamps of the last `count` frames of a sound give. The sound has frames of
    /// `frame` samples at 48000 Hz and ends at `end` samples. Its first frame has only `first` samples.
    fn end_in_milliseconds(first: i64, frame: i64, end: i64, count: usize, half: i64) -> i64 {
        let mut lines = Vec::new();
        let (mut at, mut samples) = (0, first);
        while at < end {
            // FFmpeg writes the nearest millisecond. `half` is 48 when a half goes up, and 47 when it goes
            // down, as in a file whose timestamps were moved to start at 0.
            let pts = (at * 2 + half).div_euclid(96);
            samples = samples.min(end - at);
            lines.push(format!("pts={pts}|nb_samples={samples}"));
            (at, samples) = (at + samples, frame);
        }
        let last = &lines[lines.len() - count..];
        let last: Vec<&str> = last.iter().map(String::as_str).collect();
        end_of(&last, 48_000, (1, 1000)).unwrap()
    }

    #[test]
    fn a_time_base_of_one_millisecond_gives_the_end_of_the_sound() {
        // Opus: all packets lie half a millisecond in front of their timestamps, so the last frame alone
        // ends at 20000.5 ms.
        assert_eq!(end_in_milliseconds(648, 960, 960_000, 500, 48), 20_000);
        for (first, frame, half) in [
            (648, 960, 48),
            (1024, 1024, 48),
            (1152, 1152, 48),
            (2048, 2048, 48),
            (576, 1024, 48),
            (264, 264, 48),
            (264, 264, 47),
        ] {
            for end in 960_000..960_200 {
                let found = end_in_milliseconds(first, frame, end, 200, half);
                let off = found * 48 - end;
                let case = format!("{found} for {end} in frames of {frame}, half {half}");
                assert!(off.abs() < 48, "{case}");
                assert!(end % 48 != 0 || off == 0, "{case}");
            }
        }
        // Each timestamp is a half that went down. An end 1 ms earlier then agrees with them too.
        assert_eq!(end_in_milliseconds(648, 960, 960_000, 500, 47), 19_999);
    }

    #[test]
    fn a_gap_starts_the_count_again() {
        let lines = [
            "pts=0|nb_samples=1024",
            "pts=21|nb_samples=1024",
            // 40 ms are missing in front of this frame.
            "pts=83|nb_samples=960",
        ];
        assert_eq!(end_of(&lines, 48_000, (1, 1000)), Some(103));
    }

    #[test]
    fn each_frame_counts_at_the_rate_of_the_probe() {
        // The end of an MP3 in a fragmented MP4. The duration of its last packet has fewer samples than the
        // decoder gives.
        let short = [
            "pts=42624|duration=1152|nb_samples=1152",
            "pts=43776|duration=1152|nb_samples=1152",
            "pts=44928|duration=277|nb_samples=1152",
        ];
        assert_eq!(end_of(&short, 44_100, (1, 44_100)), Some(46_080));
        // PCM of 48000 Hz in a Matroska, with a gap behind each of the last frames. The times of these
        // frames would also fit 24000 Hz.
        let gaps = [
            "pts=80|duration=20|nb_samples=960",
            "pts=100|duration=20|nb_samples=960",
            "pts=140|duration=20|nb_samples=960",
            "pts=180|duration=20|nb_samples=960",
        ];
        assert_eq!(end_of(&gaps, 48_000, (1, 1000)), Some(200));
    }

    #[test]
    fn a_frame_with_no_pts_follows_the_frame_in_front_of_it() {
        // The end of a WMA. A frame has 46.44 ms.
        let wma = [
            "pts=N/A|best_effort_timestamp=N/A|nb_samples=2048",
            "pts=29907|best_effort_timestamp=29907|nb_samples=2048",
            "pts=29953|best_effort_timestamp=29953|nb_samples=2048",
            "pts=N/A|best_effort_timestamp=29953|nb_samples=2048",
        ];
        assert_eq!(end_of(&wma, 44_100, (1, 1000)), Some(30_046));
        assert_eq!(end_of(&wma[..1], 44_100, (1, 1000)), None);
    }

    #[test]
    fn a_time_out_of_range_fails() {
        let mut decoded = Decoded::new(Rational::new(1, 1).unwrap());
        let line = format!("pts={}|nb_samples=2", i64::MAX - 1);
        assert!(decoded.take_frame(&line).is_err());
        let line = format!("pts={}|duration=2", i64::MAX - 1);
        assert!(take_packet(&mut None, &line).is_err());
    }
}
