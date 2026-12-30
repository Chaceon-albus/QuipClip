//! The copy of the audio of one source, which a recognition of speech reads in place of the source
//! (ADR 112).
//!
//! The copy holds the packets of the audio stream as they are, in the container of the source. A
//! source on a network share is then read once: the check of the audio, the audio process of the
//! recognition and the envelope read the copy.
//!
//! FFmpeg copies the stream of most containers. An FLV is read here, tag by tag, because the read must
//! stop at the size of the revision (ADR 058), and because a tag of its audio is a part of an FLV that
//! needs no change.
//!
//! A copy that is not surely right is no copy: [`copy_audio`] refuses it with the reason, and the caller
//! reads the source as without a copy. ADR 112 gives the measurements behind each refusal.

use super::capabilities::smoke::{read_capped_tail, start_drain};
use super::loudness::job::ProcessGuard;
use super::preview::mp4;
use super::probe::{probe_audio_copy, AudioProbe, MediaProbe, ProbeError};
use super::waveform::flv_runs::AUDIO_ONLY_HEADER;
use super::waveform::registry::JobHandle;
use crate::flv::scan::TagStream;
use crate::flv::tag::{parse_file_header, TagKind, FILE_HEADER_LEN};
use crate::procutil::{self, command_without_console};
use crate::time::Rational;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// The largest copy. PCM of two channels with 16 bits at 48 kHz reaches it after 3 hours.
const MOST_COPY_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// How often the wait for FFmpeg looks at the process, at the cancel flag and at the size of the copy.
const POLL: Duration = Duration::from_millis(50);
/// The buffer of the read of an FLV, and the bytes between two reports of it.
const FLV_READ_BYTES: usize = 1024 * 1024;
/// The bytes of a line of FFmpeg that the reader keeps.
const MOST_LINE_BYTES: u64 = 4 * 1024;
/// The codecs of an MPEG-TS that a copy keeps. FFmpeg writes some other codecs as a stream with no known
/// codec, and it finds that only at the end.
const MPEG_TS_CODECS: [&str; 6] = ["aac", "mp2", "mp3", "ac3", "eac3", "dts"];
/// The codecs of an MP4 or a MOV that a copy keeps, beside PCM. FFmpeg loses the length of the last packet,
/// and with other codecs that length tells how much of the last frame is sound.
const MP4_CODECS: [&str; 5] = ["aac", "mp2", "mp3", "alac", "flac"];
/// The codecs of a Matroska file that a copy keeps, beside PCM.
const MATROSKA_CODECS: [&str; 10] = [
    "aac", "mp2", "mp3", "ac3", "eac3", "dts", "alac", "flac", "opus", "vorbis",
];

/// What [`copy_audio`] needs.
pub struct CopyRequest<'a> {
    pub ffmpeg: &'a Path,
    pub ffprobe: &'a Path,
    pub source: &'a Path,
    /// The probe of the source. Its `audio` is the stream to copy.
    pub probe: &'a MediaProbe,
    /// The size of the revision of the source, or `None` for the file as it is. Only the read of an FLV
    /// stops there.
    pub size: Option<u64>,
    /// The path of the copy without its extension, in a directory that exists.
    pub target: &'a Path,
    /// The longest time in which FFmpeg can write nothing.
    pub idle_limit: Duration,
    /// The most time of the copy, also when it gets further.
    pub time_limit: Duration,
    /// The time that both limits count from. The clock of the caller starts there too, so the open of the
    /// source and the start of FFmpeg count.
    pub started: Instant,
    pub cancel: &'a AtomicBool,
    /// Gets how far the copy came, each time it gets further.
    pub reached: &'a dyn Fn(Reached),
}

/// How far a copy came.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Reached {
    /// The part of the bytes of the source, from 0 to 1.
    Bytes(f64),
    /// The time in microseconds that FFmpeg reports. It counts from the start of the audio, or from 0 in
    /// an older FFmpeg.
    Time(u64),
}

/// The copy of the audio of a source.
#[derive(Debug)]
pub struct AudioCopy {
    pub path: PathBuf,
    /// The probe of the source with the container and the audio of the copy.
    pub probe: MediaProbe,
}

/// Why there is no copy.
#[derive(Debug)]
pub enum CopyFailure {
    Canceled,
    /// The caller must read the source itself. The text is for the log.
    Refused(String),
}

fn refused(reason: impl Into<String>) -> CopyFailure {
    CopyFailure::Refused(reason.into())
}

/// How a source is copied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    Flv,
    /// FFmpeg writes the container `muxer` into a file with `extension`.
    Ffmpeg {
        muxer: &'static str,
        extension: &'static str,
    },
}

impl Form {
    fn extension(self) -> &'static str {
        match self {
            Self::Flv => "flv",
            Self::Ffmpeg { extension, .. } => extension,
        }
    }
}

/// The form of the copy of the audio stream of `probe`, or `None` when no measurement shows that a copy
/// gives the same frames at the same times.
///
/// The muxer of MOV counts the times of the audio in samples, and the one of Matroska in milliseconds. A
/// source with a finer time has no copy, because its times would change.
fn form_of(probe: &MediaProbe) -> Option<Form> {
    let audio = probe.audio.as_ref()?;
    let codec = audio.codec.as_deref()?;
    let has_format = |wanted: &str| probe.format_names.iter().any(|name| name == wanted);
    let is_pcm = codec.starts_with("pcm_");
    // True when each time of the source is a whole count of `units` in a second.
    let counts_in = |units: u32| {
        Rational::new(i64::from(units), 1)
            .zip(audio.time_base)
            .and_then(|(units, time_base)| units.mul(time_base))
            .is_some_and(|ticks| ticks.den() == 1)
    };
    let ffmpeg = |muxer, extension| Some(Form::Ffmpeg { muxer, extension });
    if has_format("flv") {
        Some(Form::Flv)
    } else if has_format("mpegts") && MPEG_TS_CODECS.contains(&codec) {
        ffmpeg("mpegts", "ts")
    } else if has_format("mov") && (is_pcm || MP4_CODECS.contains(&codec)) {
        audio.sample_rate.filter(|rate| counts_in(*rate))?;
        // The MOV muxer refuses FLAC. MP4 has no place for the layout of PCM.
        if codec == "flac" {
            ffmpeg("mp4", "mp4")
        } else {
            ffmpeg("mov", "mov")
        }
    } else if has_format("matroska")
        && (is_pcm || MATROSKA_CODECS.contains(&codec))
        && counts_in(1_000)
    {
        ffmpeg("matroska", "mka")
    } else {
        None
    }
}

/// Whether [`copy_audio`] can copy the audio of a source with this probe. It reads no file, so a caller
/// asks it before it reports a copy.
#[must_use]
pub fn can_copy(probe: &MediaProbe) -> bool {
    !probe.audio_only
        && probe
            .audio
            .as_ref()
            .is_some_and(|audio| !audio.holds_no_packets && audio.sample_rate.is_some())
        && form_of(probe).is_some()
}

/// Copy the audio stream of the source into a new file, and probe that file. After a failure, no part of
/// the copy stays.
///
/// `handle` adopts the process that copies, so a cancel of the job and the exit of the application kill it.
pub fn copy_audio(request: &CopyRequest<'_>, handle: &JobHandle) -> Result<AudioCopy, CopyFailure> {
    let canceled = || request.cancel.load(Ordering::SeqCst) || handle.is_canceled();
    // The caller read the size of the source, and that can end long after the cancel.
    if canceled() {
        return Err(CopyFailure::Canceled);
    }
    let form = form_of(request.probe).ok_or_else(|| refused("no copy of this container"))?;
    let path = request.target.with_extension(form.extension());
    let copied = match form {
        Form::Flv => copy_flv(request, &path),
        Form::Ffmpeg { muxer, .. } => copy_with_ffmpeg(request, handle, muxer, &path),
    }
    .and_then(|()| {
        // The last packets came behind the last look at the size.
        match fs::metadata(&path) {
            Ok(metadata) if metadata.len() <= MOST_COPY_BYTES => {}
            Ok(_) => return Err(refused("the copy is too large")),
            Err(error) => return Err(refused(format!("the copy has no size: {error}"))),
        }
        // Each access of a file before this can end long after the cancel. No process starts then.
        if canceled() {
            return Err(CopyFailure::Canceled);
        }
        match probe_audio_copy(request.ffprobe, &path, request.cancel) {
            Ok(copy) => probe_of_copy(request.probe, copy).map_err(refused),
            Err(ProbeError::Canceled) => Err(CopyFailure::Canceled),
            Err(error) => Err(refused(format!("the copy cannot be read: {error}"))),
        }
    });
    match copied {
        Ok(probe) => Ok(AudioCopy { path, probe }),
        Err(failure) => {
            // The work directory goes later. The two reads of the source need no second copy beside them.
            let _ = fs::remove_file(&path);
            // A stop can also show as an error of a process or of a read.
            Err(if canceled() {
                CopyFailure::Canceled
            } else {
                failure
            })
        }
    }
}

/// The probe of the source with the container and the audio of `copy`, or the reason why the copy is not
/// the audio of the source.
fn probe_of_copy(source: &MediaProbe, copy: MediaProbe) -> Result<MediaProbe, String> {
    let wanted = source.audio.as_ref().ok_or("the source has no audio")?;
    let is_flv = source.format_names.iter().any(|name| name == "flv");
    // The copy of an FLV has the tags of each audio stream, in the order of the source.
    let (streams, place) = if is_flv {
        let place = source
            .audio_stream_probes
            .iter()
            .position(|stream| stream.index == wanted.index);
        (
            source.audio_stream_probes.len(),
            place.ok_or("the source does not list its audio")?,
        )
    } else {
        (1, 0)
    };
    if copy.audio_stream_probes.len() != streams {
        return Err(format!(
            "the copy has {} audio streams, not {streams}",
            copy.audio_stream_probes.len()
        ));
    }
    let audio = copy.audio_stream_probes[place].clone();
    check_audio(wanted, &audio)?;
    Ok(MediaProbe {
        format_names: copy.format_names,
        format_long_name: copy.format_long_name,
        format_start_time: copy.format_start_time,
        format_end_time: copy.format_end_time,
        audio: Some(audio),
        audio_streams: copy.audio_streams,
        audio_stream_probes: copy.audio_stream_probes,
        ..source.clone()
    })
}

/// Check that `copy` describes the audio of `source`.
fn check_audio(source: &AudioProbe, copy: &AudioProbe) -> Result<(), String> {
    let facts = |audio: &AudioProbe| {
        (
            audio.codec.clone(),
            audio.sample_rate,
            audio.channels,
            audio.channel_layout.clone(),
        )
    };
    if facts(source) != facts(copy) {
        return Err(format!(
            "the copy has other audio: {:?}, not {:?}",
            facts(copy),
            facts(source)
        ));
    }
    if source.start_time.is_some() && source.start_time == copy.start_time {
        Ok(())
    } else {
        Err(format!(
            "the copy starts at {:?}, not {:?}",
            copy.start_time, source.start_time
        ))
    }
}

/// Write each audio tag of an FLV behind the header of an FLV that holds only audio.
///
/// A recording that was killed ends inside its last tag, and one that still grows does so at the size of
/// its revision. Both end the copy as the end of the file does. FFmpeg reads a file behind a damaged tag in
/// its own way, so such a tag refuses the copy.
fn copy_flv(request: &CopyRequest<'_>, path: &Path) -> Result<(), CopyFailure> {
    let reading = |error: io::Error| refused(format!("the source cannot be read: {error}"));
    let writing = |error: io::Error| refused(format!("the copy cannot be written: {error}"));
    let mut source = File::open(request.source).map_err(reading)?;
    let length = source.metadata().map_err(reading)?.len();
    let length = length.min(request.size.unwrap_or(u64::MAX));
    let mut header = [0; FILE_HEADER_LEN];
    source.read_exact(&mut header).map_err(reading)?;
    let first_tag = parse_file_header(&header)
        .ok_or_else(|| refused("the source is no FLV"))?
        .first_tag_offset();
    source.seek(SeekFrom::Start(first_tag)).map_err(reading)?;
    let source = source.take(length.saturating_sub(first_tag));
    let mut tags = TagStream::new(BufReader::with_capacity(FLV_READ_BYTES, source), first_tag);
    let mut copy = BufWriter::new(File::create(path).map_err(writing)?);
    copy.write_all(&AUDIO_ONLY_HEADER).map_err(writing)?;
    let mut written = AUDIO_ONLY_HEADER.len() as u64;
    let mut reported = 0;
    let mut bytes = Vec::new();
    loop {
        if request.cancel.load(Ordering::SeqCst) {
            return Err(CopyFailure::Canceled);
        }
        if request.started.elapsed() >= request.time_limit {
            return Err(refused(TOO_SLOW));
        }
        let tag = match tags.next_tag(&mut bytes) {
            Ok(Some(tag)) => tag,
            Ok(None) => break,
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(error) => return Err(reading(error)),
        };
        if tag.header.kind == TagKind::Audio {
            written += bytes.len() as u64;
            if written > MOST_COPY_BYTES {
                return Err(refused("the copy is too large"));
            }
            copy.write_all(&bytes).map_err(writing)?;
        }
        if tags.offset() >= reported + FLV_READ_BYTES as u64 {
            reported = tags.offset();
            (request.reached)(Reached::Bytes(reported as f64 / length as f64));
        }
    }
    copy.flush().map_err(writing)
}

/// The reason of a copy that reached [`CopyRequest::time_limit`].
const TOO_SLOW: &str = "the copy took all the time of the long reads";

/// Gives a packet with no time a time far before the other ones: half of the range of the times of MPEG-TS. FFmpeg would give it a time that it guesses,
/// and it writes no message about that. Now it reports a time that goes back, and [`refusal_of`] finds it. When
/// it is the first packet, no time goes back, and [`check_audio`] finds the wrong start. For that, no muxer
/// can move the times to 0, so the copy has the option `-avoid_negative_ts disabled`.
const MARK_MISSING_TIMES: &str = "setts=ts='if(eq(PTS,NOPTS),-4294967296,PTS)'";

/// The arguments of the FFmpeg process that copies the audio stream `stream` of `source` into `path`.
///
/// `level+warning` writes the level in front of each message, and [`refusal_of`] reads it.
///
/// A PES packet of an MPEG-TS can hold many frames, and only the first one has a time of its own. The read of
/// the frames must know which times FFmpeg calculated (ADR 098). So no parser takes these packets apart, and
/// the muxer puts no two of them together. The two options of the delay keep the times as they are.
fn copy_arguments(source: &Path, stream: u32, muxer: &str, path: &Path) -> Vec<std::ffi::OsString> {
    let map = format!("0:{stream}");
    let mut arguments: Vec<std::ffi::OsString> = [
        "-hide_banner",
        "-nostats",
        "-loglevel",
        "level+warning",
        "-progress",
        "pipe:1",
        "-y",
        "-copyts",
    ]
    .map(Into::into)
    .to_vec();
    if muxer == "mpegts" {
        arguments.extend(["-fflags", "noparse+nofillin"].map(Into::into));
        // Without a parser, FFmpeg looks for the length of the file in up to 16 MB at its end.
        arguments.extend(["-skip_estimate_duration_from_pts", "1"].map(Into::into));
    }
    arguments.extend(["-bsf:a", MARK_MISSING_TIMES, "-i"].map(Into::into));
    arguments.push(source.into());
    arguments.extend(
        [
            "-map",
            &map,
            "-c",
            "copy",
            "-copyinkf",
            "-map_metadata",
            "-1",
            "-map_chapters",
            "-1",
            "-avoid_negative_ts",
            "disabled",
        ]
        .map(Into::into),
    );
    if muxer == "mpegts" {
        let whole = [
            "-pes_payload_size",
            "0",
            "-muxdelay",
            "0",
            "-muxpreload",
            "0",
        ];
        arguments.extend(whole.map(Into::into));
    }
    arguments.extend(["-f", muxer].map(Into::into));
    arguments.push(path.into());
    arguments
}

/// What the two threads that read the pipes of FFmpeg tell the thread that waits for it.
#[derive(Default)]
struct Heard {
    /// The last time that FFmpeg reported, in microseconds.
    time_us: AtomicU64,
    /// The first reason why the copy is wrong ([`refusal_of`]).
    refusal: Mutex<Option<String>>,
}

impl Heard {
    fn refuse(&self, reason: String) {
        self.refusal().get_or_insert(reason);
    }

    fn refusal(&self) -> MutexGuard<'_, Option<String>> {
        self.refusal.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The reason in one line of the output of FFmpeg why the copy is not right, or `None`.
///
/// - The muxer changes a time that goes back, also one of [`MARK_MISSING_TIMES`]. The two spellings are those
///   of FFmpeg 9.1 and of older ones.
/// - An error can mean that packets are missing. The one exception is a Matroska file that ends early, as
///   a recording that was killed does: the copy then has each whole packet.
fn refusal_of(line: &str) -> Option<&str> {
    let is_error = ["[error]", "[fatal]", "[panic]"]
        .iter()
        .any(|level| line.contains(level));
    let time_goes_back = line.contains("on-monoton");
    let ends_early = line.contains("File ended prematurely");
    (time_goes_back || (is_error && !ends_early)).then(|| line.trim())
}

/// The time in one line of `-progress`, in microseconds. An FFmpeg without the key `out_time_us` writes
/// the same microseconds with the key `out_time_ms`.
fn progress_time(line: &str) -> Option<u64> {
    let (key, value) = line.trim().split_once('=')?;
    matches!(key, "out_time_us" | "out_time_ms")
        .then(|| value.parse().ok())
        .flatten()
}

/// Give each line of `reader` to `take`, up to the end. A line longer than [`MOST_LINE_BYTES`] comes in
/// parts. The read always goes to the end, because a full pipe holds FFmpeg.
fn each_line(reader: impl Read, mut take: impl FnMut(&str)) -> io::Result<()> {
    let mut reader = BufReader::new(reader);
    let mut line = Vec::new();
    loop {
        line.clear();
        match (&mut reader)
            .take(MOST_LINE_BYTES)
            .read_until(b'\n', &mut line)
        {
            Ok(0) => return Ok(()),
            Ok(_) => take(&String::from_utf8_lossy(&line)),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => {
                // The pipe is broken. The rest has no use, but it must not stay in the pipe.
                let _ = read_capped_tail(&mut reader, 0);
                return Err(error);
            }
        }
    }
}

/// Whether FFmpeg gets a pipe to its stdin. A kill then also writes the key `q` to it, and FFmpeg stops by
/// itself ([`procutil::Child`]).
///
/// `ffmpeg` can be a script that runs the real one in the foreground. On macOS, a kill ends only the script
/// (ADR 093), and the real one would copy the source up to its end beside the next reads. On Windows, a kill
/// ends both.
const QUITS_ON_STDIN: bool = cfg!(not(windows));

/// Copy the audio stream with FFmpeg. The process ends at the first sign that the copy is wrong
/// ([`refusal_of`]), so a source with such a sign near its start is not read to its end.
fn copy_with_ffmpeg(
    request: &CopyRequest<'_>,
    handle: &JobHandle,
    muxer: &str,
    path: &Path,
) -> Result<(), CopyFailure> {
    let audio = request.probe.audio.as_ref();
    let stream = audio.ok_or_else(|| refused("no audio"))?.index;
    let canceled = || request.cancel.load(Ordering::SeqCst) || handle.is_canceled();
    if matches!(muxer, "mov" | "mp4")
        && mp4::sample_entries(request.source, stream as usize, &canceled) != Some(1)
    {
        return Err(refused("the audio track has not one sample entry"));
    }
    if canceled() {
        return Err(CopyFailure::Canceled);
    }
    let starting = |error: io::Error| refused(format!("ffmpeg did not start: {error}"));
    let mut child = procutil::spawn(
        command_without_console(request.ffmpeg)
            .arg(if QUITS_ON_STDIN { "-stdin" } else { "-nostdin" })
            .args(copy_arguments(request.source, stream, muxer, path))
            .stdin(if QUITS_ON_STDIN {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )
    .map_err(starting)?;
    let heard = Arc::new(Heard::default());
    let stdout = child.stdout.take().expect("stdout was requested as piped");
    let stderr = child.stderr.take().expect("stderr was requested as piped");
    let progress = start_drain(&mut child, "audio-copy-progress", {
        let heard = Arc::clone(&heard);
        move || {
            // Without the progress, the copy still gets further in its size.
            let _ = each_line(stdout, |line| {
                if let Some(time) = progress_time(line) {
                    heard.time_us.fetch_max(time, Ordering::SeqCst);
                }
            });
        }
    })
    .map_err(starting)?;
    let messages = start_drain(&mut child, "audio-copy-messages", {
        let heard = Arc::clone(&heard);
        move || {
            let read = each_line(stderr, |line| {
                if let Some(reason) = refusal_of(line) {
                    heard.refuse(reason.to_owned());
                }
            });
            if let Err(error) = read {
                heard.refuse(format!("the messages of ffmpeg cannot be read: {error}"));
            }
        }
    })
    .map_err(starting)?;
    let process = ProcessGuard::adopt(child, handle);
    match wait_for_copy(
        request,
        &process,
        &heard,
        [progress, messages],
        path,
        &canceled,
    ) {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(refused(format!("ffmpeg ended with {status}"))),
        // The guard kills the process, and it waits for nothing.
        Err(CopyFailure::Canceled) => Err(CopyFailure::Canceled),
        Err(failure) => {
            // The caller deletes the copy next, and Windows deletes no file that a process holds open.
            process.wait(Duration::ZERO);
            Err(failure)
        }
    }
}

/// Wait for the end of the process and of the two threads that read its pipes.
///
/// A program that a launcher left behind can hold the pipes open behind the end of the process
/// (`procutil::Child`). So the wait for the threads has the same limits as the wait for the process, and
/// no caller waits for them after an error.
fn wait_for_copy(
    request: &CopyRequest<'_>,
    process: &ProcessGuard<'_>,
    heard: &Heard,
    pipes: [JoinHandle<()>; 2],
    path: &Path,
    canceled: &dyn Fn() -> bool,
) -> Result<ExitStatus, CopyFailure> {
    let mut last = (0, 0);
    let mut moved = request.started;
    loop {
        if canceled() {
            return Err(CopyFailure::Canceled);
        }
        let status = process
            .try_wait()
            .map_err(|error| refused(format!("ffmpeg cannot be watched: {error}")))?;
        let has_all_lines = pipes.iter().all(JoinHandle::is_finished);
        if let Some(reason) = heard.refusal().take() {
            return Err(refused(reason));
        }
        if let Some(status) = status.filter(|_| has_all_lines) {
            // A thread that panicked did not read each line.
            return if pipes.into_iter().all(|pipe| pipe.join().is_ok()) {
                Ok(status)
            } else {
                Err(refused("the output of ffmpeg was not read to its end"))
            };
        }
        let size = fs::metadata(path).map_or(0, |metadata| metadata.len());
        if size > MOST_COPY_BYTES {
            return Err(refused("the copy is too large"));
        }
        if request.started.elapsed() >= request.time_limit {
            return Err(refused(TOO_SLOW));
        }
        let now = (heard.time_us.load(Ordering::SeqCst), size);
        if now != last {
            last = now;
            moved = Instant::now();
            (request.reached)(Reached::Time(now.0));
        } else if moved.elapsed() >= request.idle_limit {
            return Err(refused("ffmpeg wrote nothing for too long"));
        }
        thread::sleep(POLL);
    }
}

#[cfg(test)]
mod tests;
