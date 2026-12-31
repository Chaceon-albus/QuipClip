//! The pictures and the sound that a client reads from the source of a clip.
//!
//! The caller names a source that the main window resolved, and times in milliseconds from the first
//! PTS of that source. The answer is one JPEG for each time, or one WAV with 16 kHz mono sound. No
//! answer and no failure holds a path or a message of FFmpeg.
//!
//! - `arguments`: the command lines.
//! - `process`: one run of FFmpeg, with the cancel, the time limit and the size limit.
//! - `recording`: the part of an FLV that a run reads, because FFmpeg cannot seek in one (ADR 046).
//!
//! The file must hold the revision of the import before the first run and after the last one. FFmpeg
//! opens only that file: it may use no network protocol, and no format that names other files, such
//! as a playlist.
//!
//! No step starts to read the file after a cancel. A share that does not answer could hold such a read
//! for a long time, and with it the one place of the decoder.

mod arguments;
mod process;
mod recording;
#[cfg(test)]
mod tests;

use crate::commands::media::validate_media;
use crate::ffmpeg::export::input_seek_seconds;
use crate::ffmpeg::{self, SEEK_MARGIN_SECONDS};
use crate::flv::cache::Revision;
use crate::flv::growth::{self, Verdict};
use crate::settings;
use crate::time::{pts_seconds, Pts, Rational};
use arguments::Input;
pub(super) use process::ProcessSlot;
use process::Stop;
pub(super) use recording::RecentRecording;
use recording::Recording;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

/// How long one request can take, with all its runs. It is below the limit of an HTTP request.
const TIME_LIMIT: Duration = Duration::from_secs(18);
/// The most bytes that one request gives.
const MAX_BYTES: u64 = 4 * 1024 * 1024;
/// The most pictures of one request.
const MAX_PICTURES: usize = 6;
/// The longest edge of a picture that a request can ask for.
const MAX_EDGE: u32 = 1024;
/// The longest sound of one request.
const MAX_SOUND_MS: u32 = 15_000;
/// The sample rate of the sound.
const SAMPLE_RATE: u32 = 16_000;
/// The bytes of one sample, which is mono and has 16 bits.
const SAMPLE_BYTES: u32 = 2;

/// The source of a clip, as the main window resolves it. It holds a path, so it has no `Debug`.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Source {
    /// The canonical path that the import read.
    path: String,
    size: u64,
    mtime: i64,
    /// The time base of [`Self::start_pts`] and [`Self::end_pts`].
    time_base: Rational,
    start_pts: Option<Pts>,
    /// The end of the last frame, which is not in the source any more.
    end_pts: Option<Pts>,
    format_start_time: Option<Rational>,
    /// `None` for an audio source.
    video_stream_index: Option<u32>,
    pub(super) audio_stream_index: Option<u32>,
    /// FFmpeg calculates the time of most audio frames of an MPEG-TS, and these times can be wrong (ADR
    /// 098).
    #[serde(default)]
    mpeg_ts: bool,
}

/// What to read. The times count from the first PTS of the source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Request {
    /// For each time, the first frame at or after it.
    Frames {
        times_ms: Vec<u64>,
        max_edge: u32,
    },
    Audio {
        start_ms: u64,
        duration_ms: u32,
    },
}

/// Each `Vec<u8>` is one complete file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Output {
    /// One JPEG for each time, in the order of the request.
    Frames(Vec<Vec<u8>>),
    /// One WAV. It is shorter than the request when the source ends first, and it holds silence where
    /// the source has no sound.
    Audio(Vec<u8>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Failure {
    InvalidRequest,
    /// The source has nothing at that time, or no frame at or after it.
    OutOfRange,
    NoVideo,
    NoAudio,
    /// The file is gone, or it does not hold the revision of the import.
    SourceChanged,
    /// FFmpeg is missing or does not start, or the source has no known start.
    Unavailable,
    Timeout,
    TooLarge,
    Canceled,
    DecodeFailed,
}

/// Read `request` from `source`. This blocks for [`TIME_LIMIT`] at most, apart from a file system that
/// does not answer. A set `cancel` ends a run and starts no other one. The close of `slot`, which holds
/// the process of each run, does the same. `recent` belongs to the grant of the client.
pub(super) fn decode(
    app_data: &Path,
    source: &Source,
    request: Request,
    recent: &RecentRecording,
    cancel: &AtomicBool,
    slot: &Arc<ProcessSlot>,
) -> Result<Output, Failure> {
    let stop = Stop::new(cancel, TIME_LIMIT).with_slot(Arc::clone(slot));
    decode_with(source, &request, recent, stop, || {
        let configured = settings::configured_ffmpeg_path(app_data);
        let found = ffmpeg::discover(configured.as_deref(), app_data).ok()?;
        Some(found.ffmpeg)
    })
}

/// [`decode`] with the limits in `stop`, and with the search for FFmpeg supplied.
fn decode_with(
    source: &Source,
    request: &Request,
    recent: &RecentRecording,
    stop: Stop<'_>,
    find_ffmpeg: impl FnOnce() -> Option<PathBuf>,
) -> Result<Output, Failure> {
    let plan = Plan::new(source, request)?;
    stop.check()?;
    let revision = source.revision();
    // Only `finish` puts it back, so each other way out forgets it.
    let mut recording = recent.take(&revision);
    check_revision(&revision, &stop)?;
    let output = read(source, &plan, &mut recording, &stop, find_ffmpeg);
    finish(revision, recording, recent, &stop, output)
}

/// End a request whose reads gave `output`: check the file again, and keep `recording` for the next
/// request. A cancel does neither.
fn finish(
    revision: Revision,
    recording: Option<Recording>,
    recent: &RecentRecording,
    stop: &Stop<'_>,
    output: Result<Output, Failure>,
) -> Result<Output, Failure> {
    // A file that changed explains each other failure, and it makes an answer worthless.
    check_revision(&revision, stop)?;
    // The cancel can also come during the check.
    stop.check_canceled()?;
    // A request that ran out of time leaves its progress to the next one. After a read that failed, the
    // next one starts again with the file, because a part of it can be damaged.
    if !matches!(output, Err(Failure::DecodeFailed)) {
        if let Some(recording) = recording {
            recent.keep(revision, recording);
        }
    }
    output
}

/// Read what `plan` names from a file that holds its revision. When the file is an FLV that `recording`
/// does not hold yet, this opens it there.
fn read(
    source: &Source,
    plan: &Plan,
    recording: &mut Option<Recording>,
    stop: &Stop<'_>,
    find_ffmpeg: impl FnOnce() -> Option<PathBuf>,
) -> Result<Output, Failure> {
    stop.check()?;
    let ffmpeg = find_ffmpeg().ok_or(Failure::Unavailable)?;
    // The search can take long, and it does not look at the cancel.
    stop.check()?;
    if recording.is_none() {
        *recording = Recording::open(Path::new(&source.path), source.size, stop)?;
    }
    let decoder = Decoder {
        ffmpeg,
        source,
        recording: recording.as_ref(),
        stop,
    };
    decoder.run(plan)
}

/// Check that the file is the one of the import, with the rules of an export (ADR 058, ADR 072). An FLV
/// that a recorder still writes holds its revision in front of the new bytes.
///
/// A cancel ends the check in front of its next step. The time limit does not, because the progress of a
/// request that ran out of time is only good for a file that did not change.
fn check_revision(revision: &Revision, stop: &Stop<'_>) -> Result<(), Failure> {
    stop.check_canceled()?;
    let media = validate_media(&revision.path).map_err(|_| Failure::SourceChanged)?;
    // The verdict can read the file.
    stop.check_canceled()?;
    // The path of the import is canonical. Another one means that a link replaced a part of it.
    if media.path_text != revision.path
        || growth::verdict(revision, &media.path, media.size, media.mtime) == Verdict::Changed
    {
        return Err(Failure::SourceChanged);
    }
    Ok(())
}

/// The checked form of a [`Request`], on the timeline of the source.
enum Plan {
    Pictures {
        stream: u32,
        targets: Vec<Pts>,
        max_edge: u32,
    },
    Sound {
        stream: u32,
        span: Span,
    },
}

/// The samples of a sound at [`SAMPLE_RATE`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Span {
    /// The time of the first sample in seconds.
    at: Rational,
    /// The same time in samples.
    first: i64,
    count: u32,
}

impl Plan {
    fn new(source: &Source, request: &Request) -> Result<Self, Failure> {
        match *request {
            Request::Frames {
                ref times_ms,
                max_edge,
            } => {
                if times_ms.is_empty()
                    || times_ms.len() > MAX_PICTURES
                    || !(1..=MAX_EDGE).contains(&max_edge)
                {
                    return Err(Failure::InvalidRequest);
                }
                let stream = source.video_stream_index.ok_or(Failure::NoVideo)?;
                let targets = times_ms.iter().map(|&at_ms| source.frame_target(at_ms));
                Ok(Self::Pictures {
                    stream,
                    targets: targets.collect::<Result<_, _>>()?,
                    max_edge,
                })
            }
            Request::Audio {
                start_ms,
                duration_ms,
            } => {
                if !(1..=MAX_SOUND_MS).contains(&duration_ms) {
                    return Err(Failure::InvalidRequest);
                }
                let stream = source.audio_stream_index.ok_or(Failure::NoAudio)?;
                let span = source.sound_span(start_ms, duration_ms)?;
                Ok(Self::Sound { stream, span })
            }
        }
    }
}

impl Source {
    /// The file as the import read it.
    fn revision(&self) -> Revision {
        Revision {
            path: self.path.clone(),
            size: self.size,
            mtime: self.mtime,
        }
    }

    /// The first PTS, or [`Failure::Unavailable`] when the times of a request have no origin.
    fn start(&self) -> Result<Pts, Failure> {
        self.start_pts
            .filter(|_| self.time_base.num() > 0)
            .ok_or(Failure::Unavailable)
    }

    /// The first PTS that is not before `at_ms`, and that lies in front of the end of the source.
    fn frame_target(&self, at_ms: u64) -> Result<Pts, Failure> {
        let start = self.start()?;
        let ticks = i128::from(at_ms) * i128::from(self.time_base.den());
        let per_tick = i128::from(self.time_base.num()) * 1000;
        let rounded_up = ticks.div_euclid(per_tick) + i128::from(ticks.rem_euclid(per_tick) != 0);
        i64::try_from(i128::from(start.value()) + rounded_up)
            .ok()
            .map(Pts::new)
            .filter(|target| self.end_pts.is_none_or(|end| *target < end))
            .ok_or(Failure::OutOfRange)
    }

    /// The samples from `start_ms` on, up to the end of the source at most.
    fn sound_span(&self, start_ms: u64, duration_ms: u32) -> Result<Span, Failure> {
        let start = pts_seconds(self.start()?, self.time_base).ok_or(Failure::Unavailable)?;
        let at = i64::try_from(start_ms)
            .ok()
            .and_then(|ms| Rational::new(ms, 1000))
            .and_then(|offset| start.add(offset))
            .ok_or(Failure::OutOfRange)?;
        let first = samples(at).ok_or(Failure::OutOfRange)?;
        let mut count = i64::from(duration_ms) * i64::from(SAMPLE_RATE) / 1000;
        if let Some(end) = self.end_pts {
            let end = pts_seconds(end, self.time_base)
                .and_then(samples)
                .ok_or(Failure::Unavailable)?;
            count = count.min(end.saturating_sub(first));
        }
        match u32::try_from(count) {
            Ok(count) if count > 0 => Ok(Span { at, first, count }),
            _ => Err(Failure::OutOfRange),
        }
    }
}

/// `seconds` in samples of [`SAMPLE_RATE`], rounded to the nearest one.
fn samples(seconds: Rational) -> Option<i64> {
    let scaled = i128::from(seconds.num()) * i128::from(SAMPLE_RATE);
    let den = i128::from(seconds.den());
    i64::try_from((2 * scaled + den).div_euclid(2 * den)).ok()
}

/// What one run reads.
struct Reading<'a> {
    input: Input<'a>,
    /// The time in seconds at which the input starts.
    from: Rational,
}

struct Decoder<'a> {
    ffmpeg: PathBuf,
    source: &'a Source,
    /// The source, when it is an FLV.
    recording: Option<&'a Recording>,
    stop: &'a Stop<'a>,
}

impl Decoder<'_> {
    fn run(&self, plan: &Plan) -> Result<Output, Failure> {
        match plan {
            Plan::Pictures {
                stream,
                targets,
                max_edge,
            } => {
                let mut left = MAX_BYTES;
                let mut pictures = Vec::with_capacity(targets.len());
                for &target in targets {
                    let picture = self.picture(*stream, target, *max_edge, left)?;
                    left = left.saturating_sub(picture.len() as u64);
                    pictures.push(picture);
                }
                Ok(Output::Frames(pictures))
            }
            Plan::Sound { stream, span } => self.sound(*stream, *span).map(Output::Audio),
        }
    }

    /// The JPEG of the first frame at or after `target`, with `limit` bytes at most.
    fn picture(
        &self,
        stream: u32,
        target: Pts,
        max_edge: u32,
        limit: u64,
    ) -> Result<Vec<u8>, Failure> {
        let at = pts_seconds(target, self.source.time_base).ok_or(Failure::OutOfRange)?;
        self.read(at, |reading| {
            let end = self.source.end_pts;
            let arguments = arguments::picture(&reading.input, stream, target, end, max_edge);
            let picture = self.ffmpeg(&reading.input, &arguments, limit)?;
            // FFmpeg succeeds and writes nothing when no frame is left.
            if picture.is_empty() {
                return Err(Failure::OutOfRange);
            }
            if !picture.starts_with(&[0xFF, 0xD8, 0xFF]) || !picture.ends_with(&[0xFF, 0xD9]) {
                return Err(Failure::DecodeFailed);
            }
            Ok(picture)
        })
    }

    /// The WAV of `span`.
    fn sound(&self, stream: u32, span: Span) -> Result<Vec<u8>, Failure> {
        let length = span.count * SAMPLE_BYTES;
        // The input ends a while after the last sample. Without an end, FFmpeg would search the rest
        // of the file for sound. The graphs remove a later sound that still comes.
        let end = Rational::new(i64::from(span.count), i64::from(SAMPLE_RATE))
            .and_then(|sound| sound.add(Rational::new(SEEK_MARGIN_SECONDS, 1)?))
            .and_then(|sound| sound.add(span.at))
            .ok_or(Failure::OutOfRange)?;
        let mut pcm = self.read(span.at, |reading| {
            let input_length = end.sub(reading.from).ok_or(Failure::OutOfRange)?;
            let mpeg_ts = self.source.mpeg_ts;
            let arguments = arguments::sound(&reading.input, stream, &span, input_length, mpeg_ts)
                .ok_or(Failure::OutOfRange)?;
            self.ffmpeg(&reading.input, &arguments, u64::from(length))
        })?;
        if self.source.end_pts.is_some() {
            // The source goes on up to here, so the rest is silence.
            pcm.resize(length as usize, 0);
        } else if pcm.len() < length as usize {
            // The sound ended first, and the last sample is the silence that the graphs add.
            let samples = (pcm.len() / SAMPLE_BYTES as usize).saturating_sub(1);
            pcm.truncate(samples * SAMPLE_BYTES as usize);
        }
        if pcm.is_empty() {
            return Err(Failure::OutOfRange);
        }
        Ok(wav(&pcm))
    }

    /// Call `run` for the part of the source around `at`, which starts some seconds before it.
    ///
    /// A part of an FLV has the configurations in force at its start ([`Recording::slice`]), so a run that
    /// fails gets no second try.
    fn read(
        &self,
        at: Rational,
        run: impl Fn(&Reading<'_>) -> Result<Vec<u8>, Failure>,
    ) -> Result<Vec<u8>, Failure> {
        let start = match self.source.format_start_time {
            Some(start) => start,
            None => Rational::new(0, 1).ok_or(Failure::OutOfRange)?,
        };
        let Some(recording) = self.recording else {
            let seek = input_seek_seconds(at, start).ok_or(Failure::OutOfRange)?;
            let from = seek
                .map_or(Some(start), |seek| start.add(seek))
                .ok_or(Failure::OutOfRange)?;
            let path = &self.source.path;
            let input = Input::File { path, seek };
            return run(&Reading { input, from });
        };
        let slice = recording.slice(at, self.stop)?;
        let from = slice.start_ms.and_then(|ms| Rational::new(ms, 1000));
        run(&Reading {
            input: Input::Slice(&slice),
            from: from.unwrap_or(start),
        })
    }

    fn ffmpeg(
        &self,
        input: &Input<'_>,
        arguments: &[String],
        limit: u64,
    ) -> Result<Vec<u8>, Failure> {
        // The feed opens the file in front of the first check of the run.
        self.stop.check()?;
        let feed = match (input, self.recording) {
            (Input::Slice(slice), Some(recording)) => Some(recording.feed(slice)?),
            _ => None,
        };
        process::run(&self.ffmpeg, arguments, feed, limit, self.stop)
    }
}

/// The WAV file with the samples `pcm`. FFmpeg cannot write the lengths of its header into a pipe.
fn wav(pcm: &[u8]) -> Vec<u8> {
    let length = u32::try_from(pcm.len()).expect("the length of a sound has a limit");
    let mut file = Vec::with_capacity(44 + pcm.len());
    file.extend(b"RIFF");
    file.extend((36 + length).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16_u32.to_le_bytes());
    // PCM, one channel.
    file.extend(1_u16.to_le_bytes());
    file.extend(1_u16.to_le_bytes());
    file.extend(SAMPLE_RATE.to_le_bytes());
    file.extend((SAMPLE_RATE * SAMPLE_BYTES).to_le_bytes());
    file.extend((SAMPLE_BYTES as u16).to_le_bytes());
    file.extend((SAMPLE_BYTES as u16 * 8).to_le_bytes());
    file.extend(b"data");
    file.extend(length.to_le_bytes());
    file.extend(pcm);
    file
}
