//! The pump of a recognition (ADR 085, "The audio of a recognition"): the thread that reads the
//! WAV of the audio process of FFmpeg and writes the mono samples to the stdin of the worker.
//!
//! The pump reads the header with the reader of the measurement of loudness
//! ([`crate::ffmpeg::loudness::wav::read_header`]), which accepts only 32-bit float PCM, and
//! checks that the stream has the rate of a recognition and the channels of the export. Then it
//! mixes each chunk ([`MonoMix`]) and writes the samples of the chunk to the worker before it reads
//! the next one. At the end of the stream it closes the stdin of the worker, so the worker reads
//! the end of the audio.

use crate::ffmpeg::loudness::wav::{self, WavError};
use crate::speech::recognition::mix::MonoMix;
use crate::speech::recognition::SAMPLE_RATE;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// The bytes of one read of the WAV stream.
const READ_CHUNK: usize = 64 * 1024;

/// How the pump ended.
#[derive(Debug)]
pub enum PumpEnd {
    /// The stream ended, and each of its frames went to the worker, whose stdin is closed.
    Done {
        /// The mono samples that the worker got: the whole frames of the stream.
        frames: u64,
    },
    /// The stream is not the WAV that the job asked for, or a sample is not finite, or the
    /// stream ends inside a frame. The text names the fault.
    Invalid(String),
    /// The stream could not be read.
    ReadFailed(String),
    /// A write to the stdin of the worker failed: the worker closed it or ended.
    WriteFailed(String),
    /// The job asked the pump to stop.
    Stopped,
}

/// What the supervisor sees of a pump that runs:
///
/// - whether the pump completed the audio stream: the stream ended after whole frames, and each
///   write to the worker returned ([`Gauge::all_written`]);
/// - whether the worker had ended when the pump completed the stream, before the pump closed the
///   stdin of the worker ([`Gauge::worker_ended_before_close`]);
/// - how long the reads of the stream waited after the exit of FFmpeg, in all
///   ([`Gauge::waited_after_exit`]). Reads that wait long after that exit read a pipe that a
///   child of FFmpeg holds open, also when the child writes a little from time to time. The time
///   that the pump spends in its writes to the worker does not count, so a worker that reads
///   slowly does not make this time grow.
///
/// The pump takes the lock of the clock only between two reads, never during a read or a write.
#[derive(Debug, Default)]
pub struct Gauge {
    written: AtomicBool,
    worker_ended: AtomicBool,
    clock: Mutex<ReadClock>,
}

/// The time of the reads of the pump.
#[derive(Debug, Default)]
struct ReadClock {
    /// When the read that waits now started, or `None` between two reads.
    reading_since: Option<Instant>,
    /// When the supervisor saw the exit of FFmpeg.
    exited_at: Option<Instant>,
    /// The time that the reads that returned waited after `exited_at`, in all.
    waited: Duration,
    /// The count of reads that returned.
    reads: u64,
}

impl Gauge {
    fn clock(&self) -> MutexGuard<'_, ReadClock> {
        self.clock.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// True once the pump completed the audio stream: the stream ended after whole frames, and
    /// each write to the worker returned. The pump sets it before it closes the stdin of the
    /// worker, and only on that path ([`pump`]).
    pub fn all_written(&self) -> bool {
        self.written.load(Ordering::SeqCst)
    }

    /// True when the pump completed the audio stream and found that the worker had already
    /// ended, before the pump closed the stdin of the worker ([`pump`]). Read it after the end
    /// [`PumpEnd::Done`] of the pump.
    pub fn worker_ended_before_close(&self) -> bool {
        self.worker_ended.load(Ordering::SeqCst)
    }

    /// Note that the supervisor saw the exit of FFmpeg at `at`. A later call changes nothing.
    pub fn ffmpeg_exited(&self, at: Instant) {
        let mut clock = self.clock();
        if clock.exited_at.is_none() {
            clock.exited_at = Some(at);
        }
    }

    /// The time that the reads of the stream waited after the exit of FFmpeg until `now`, in all:
    /// the reads that returned, and the read that waits now. Zero before
    /// [`Gauge::ffmpeg_exited`].
    pub fn waited_after_exit(&self, now: Instant) -> Duration {
        let clock = self.clock();
        let Some(exited_at) = clock.exited_at else {
            return Duration::ZERO;
        };
        let waiting = clock.reading_since.map_or(Duration::ZERO, |since| {
            now.saturating_duration_since(since.max(exited_at))
        });
        clock.waited + waiting
    }

    /// Note that a read of the stream starts at `at`.
    pub(super) fn begin_read(&self, at: Instant) {
        self.clock().reading_since = Some(at);
    }

    /// Note that the read that started ends at `at`, and count its time after the exit of FFmpeg.
    pub(super) fn end_read(&self, at: Instant) {
        let mut clock = self.clock();
        if let (Some(since), Some(exited_at)) = (clock.reading_since, clock.exited_at) {
            clock.waited += at.saturating_duration_since(since.max(exited_at));
        }
        clock.reading_since = None;
        clock.reads += 1;
    }

    /// The count of reads that returned.
    #[cfg(test)]
    pub(super) fn reads(&self) -> u64 {
        self.clock().reads
    }
}

/// A reader that marks each of its reads on a [`Gauge`].
struct Gauged<'a, R> {
    inner: R,
    gauge: &'a Gauge,
}

impl<R: Read> Read for Gauged<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.gauge.begin_read(Instant::now());
        // No lock is held during the read.
        let read = self.inner.read(buffer);
        self.gauge.end_read(Instant::now());
        read
    }
}

/// Read the WAV of `stream`, and write its mono samples to `worker`.
///
/// `channels` is the count of channels of the export, or `None` when the plan cannot give it
/// (`commands::speech_recognition`). `stop` is read before the read of the header, before each
/// read of the stream after the header, and before the write of each chunk, and a true value
/// ends the pump with [`PumpEnd::Stopped`]. The read of the header can make more than one read of
/// the stream, and the write of one chunk can make more than one write to the worker, with no
/// read of `stop` between them.
///
/// A read or a write that waits ends only when the pipe moves or closes. The kill of a process
/// closes its end of the pipe, but a child of that process can hold the same end open: the pump
/// then stays in the read or the write, after the supervisor ended the run, until that child
/// writes, reads, or ends.
///
/// `gauge` shows each read to the supervisor. When the stream ends after whole frames and each
/// write returned, the pump calls `worker_ended` once and notes its answer
/// ([`Gauge::worker_ended_before_close`]), then marks [`Gauge::all_written`], and then closes the
/// stdin of the worker. `worker_ended` must not wait on a pipe. On each other path the pump
/// calls nothing and marks nothing. The pump drops `worker` when it returns, which closes the
/// stdin of the worker, and it drops `stream`, so a FFmpeg that still writes gets an error and
/// not a pipe that nobody reads.
pub fn pump(
    stream: impl Read,
    mut worker: impl Write,
    channels: Option<u16>,
    stop: &AtomicBool,
    gauge: &Gauge,
    worker_ended: impl FnOnce() -> bool,
) -> PumpEnd {
    let mut stream = Gauged {
        inner: stream,
        gauge,
    };
    let stopped = || stop.load(Ordering::SeqCst);
    if stopped() {
        return PumpEnd::Stopped;
    }
    let format = match wav::read_header(&mut stream) {
        Ok(format) => format,
        Err(WavError::Read(error)) => {
            return PumpEnd::ReadFailed(format!("the audio cannot be read: {error}"))
        }
        Err(WavError::Invalid(fault)) => return PumpEnd::Invalid(fault),
    };
    if format.sample_rate != SAMPLE_RATE {
        return PumpEnd::Invalid(format!(
            "the audio has {} Hz, not {SAMPLE_RATE} Hz",
            format.sample_rate
        ));
    }
    if let Some(expected) = channels.filter(|expected| *expected != format.channels) {
        return PumpEnd::Invalid(format!(
            "the audio has {} channels, not the {expected} of the export",
            format.channels
        ));
    }
    let Some(mut mix) = MonoMix::new(format.channels) else {
        // `read_header` gives at least one channel.
        return PumpEnd::Invalid("the audio has no channel".to_owned());
    };
    let mut buffer = vec![0u8; READ_CHUNK];
    let mut samples = Vec::with_capacity(READ_CHUNK);
    loop {
        if stopped() {
            return PumpEnd::Stopped;
        }
        let count = match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return PumpEnd::ReadFailed(format!("the audio cannot be read: {error}")),
        };
        samples.clear();
        if let Err(error) = mix.push(&buffer[..count], &mut samples) {
            return PumpEnd::Invalid(error.to_string());
        }
        if samples.is_empty() {
            continue;
        }
        if stopped() {
            return PumpEnd::Stopped;
        }
        // One `write_all` can make more than one write: the flag is read again before the next
        // chunk.
        if let Err(error) = worker.write_all(&samples) {
            return PumpEnd::WriteFailed(format!(
                "the audio cannot be written to the worker: {error}"
            ));
        }
    }
    match mix.finish() {
        Ok(frames) => {
            // The pump completed the audio stream: the stream ended after whole frames, and each
            // write returned. Only this path sets the flag and the note below. A fault of the
            // audio, a failed read or write, and a stop close the stdin of the worker without
            // the flag, so a worker that reads that end and writes `finished` finds no flag. The
            // verdict counts such a `finished` only after a pump that ended `Done`, and rule 4
            // names a fault of the audio first (`super::Watch::verdict`).
            //
            // First, the pump asks once whether the worker already ended. A worker that keeps to
            // the protocol cannot end before the close below, because it writes `finished` and
            // exits only after it read the end of its stdin. So this finds a worker that gave its
            // stdin to a child, wrote `finished` and exited, also when the reader of the lines
            // reads that line only after the flag is set. A worker that ends between this call
            // and the close is not found here. That interval holds only the store of the flag and
            // the close, with no wait on a pipe, so it is short unless the system delays this
            // thread.
            gauge.worker_ended.store(worker_ended(), Ordering::SeqCst);
            // Then the flag, and then the end of the audio for the worker. The reader of the
            // lines reads the flag when it reads `finished` (`super::run`). On this path, a
            // worker that writes `finished` after it read the end of its stdin always finds the
            // flag set, because each step comes after the step before it: the store of the flag,
            // this close, the read of the end of stdin by the worker, its write of the line, the
            // read of the line, and the load of the flag. A pipe gives the end of its stream only
            // after each holder of its write end closed it, this pump included, and the system
            // orders the reads and the writes of one pipe. A system call also orders the memory
            // of its thread before and after it. So a `finished` line that the reader reads
            // before the flag is set came before the pump completed the audio stream, and so
            // before the worker could read the end of its stdin. The line does not prove that a
            // sample was not written yet: FFmpeg can write each sample and keep its stdout open,
            // and the worker can read each sample before the pump reads the end of the stream.
            gauge.written.store(true, Ordering::SeqCst);
            drop(worker);
            PumpEnd::Done { frames }
        }
        Err(error) => PumpEnd::Invalid(error.to_string()),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::ffmpeg::loudness::wav::tests::hex;
    use std::cell::Cell;

    /// The `LIST` chunk that FFmpeg 9.1 (libavformat 63.16.100) writes after the `fmt ` chunk, at
    /// byte 38, with the name of the encoder, and the head of the `data` chunk, at byte 72, with
    /// the size of a pipe.
    const LIST_AND_DATA: &str =
        "4c4953541a000000494e464f495346540e0000004c61766636332e31362e3130300064617461ffffffff";

    /// The header that FFmpeg 9.1 writes to a pipe for
    /// `-map_metadata -1 -c:a pcm_f32le -ar <rate> -f wav pipe:1` with 1 or 2 channels, at the
    /// two rates of these tests, 16000 Hz and 48000 Hz: the `fmt ` chunk of 18 bytes with no
    /// layout mask, the `LIST` chunk and the `data` chunk. At other rates FFmpeg can write
    /// another header: at 96000 Hz, FFmpeg 9.1 writes an extensible `fmt ` chunk of 40 bytes.
    /// `the_header_has_the_bytes_of_ffmpeg` holds the bytes that FFmpeg 9.1 wrote at the two
    /// rates.
    pub(crate) fn header(channels: u16, rate: u32) -> Vec<u8> {
        let block = u32::from(channels) * 4;
        let mut bytes = hex("52494646ffffffff57415645");
        bytes.extend_from_slice(b"fmt ");
        bytes.extend_from_slice(&18u32.to_le_bytes());
        bytes.extend_from_slice(&3u16.to_le_bytes());
        bytes.extend_from_slice(&channels.to_le_bytes());
        bytes.extend_from_slice(&rate.to_le_bytes());
        bytes.extend_from_slice(&(rate * block).to_le_bytes());
        bytes.extend_from_slice(&(block as u16).to_le_bytes());
        bytes.extend_from_slice(&32u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend(hex(LIST_AND_DATA));
        bytes
    }

    #[test]
    fn the_header_has_the_bytes_of_ffmpeg() {
        // `ffmpeg -f lavfi -i anullsrc=r=16000:cl=mono -t 0.001 -map_metadata -1
        // -c:a pcm_f32le -ar 16000 -f wav pipe:1`, and the same with `cl=stereo` and with 48000
        // for each 16000.
        let fmts = [
            (
                1,
                SAMPLE_RATE,
                "666d74201200000003000100803e000000fa0000040020000000",
            ),
            (
                2,
                SAMPLE_RATE,
                "666d74201200000003000200803e000000f40100080020000000",
            ),
            (
                1,
                48_000,
                "666d7420120000000300010080bb000000ee0200040020000000",
            ),
            (
                2,
                48_000,
                "666d7420120000000300020080bb000000dc0500080020000000",
            ),
        ];
        for (channels, rate, fmt) in fmts {
            assert_eq!(
                header(channels, rate),
                hex(&format!("52494646ffffffff57415645{fmt}{LIST_AND_DATA}"))
            );
        }
        let bytes = header(1, SAMPLE_RATE);
        assert_eq!(&bytes[38..42], b"LIST");
        assert_eq!(&bytes[72..76], b"data");
        assert_eq!(bytes.len(), 80);
    }

    fn frames(values: &[[f32; 2]]) -> Vec<u8> {
        values
            .iter()
            .flat_map(|frame| frame.iter().flat_map(|value| value.to_le_bytes()))
            .collect()
    }

    fn run(stream: &[u8], channels: Option<u16>) -> (PumpEnd, Vec<u8>) {
        let mut written = Vec::new();
        let end = pump(
            stream,
            &mut written,
            channels,
            &AtomicBool::new(false),
            &Gauge::default(),
            || false,
        );
        (end, written)
    }

    fn mono(bytes: &[u8]) -> Vec<f32> {
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|sample| f32::from_le_bytes(*sample))
            .collect()
    }

    #[test]
    fn a_whole_stream_gives_the_mean_of_its_channels_to_the_worker() {
        let mut stream = header(2, SAMPLE_RATE);
        stream.extend(frames(&[[0.5, 0.25], [1.0, 1.0], [-2.0, -2.0]]));
        let (end, written) = run(&stream, Some(2));
        assert!(matches!(end, PumpEnd::Done { frames: 3 }), "{end:?}");
        assert_eq!(mono(&written), [0.375, 1.0, -1.0]);
        // Any count of channels passes when the plan gives none.
        let (end, _) = run(&stream, None);
        assert!(matches!(end, PumpEnd::Done { frames: 3 }), "{end:?}");
    }

    #[test]
    fn a_stream_of_another_format_is_refused_before_any_sample_goes() {
        let mut other_rate = header(2, 48_000);
        other_rate.extend(frames(&[[0.0, 0.0]]));
        let (end, written) = run(&other_rate, Some(2));
        assert!(
            matches!(&end, PumpEnd::Invalid(fault) if fault == "the audio has 48000 Hz, not 16000 Hz"),
            "{end:?}"
        );
        assert!(written.is_empty());

        let mut other_channels = header(2, SAMPLE_RATE);
        other_channels.extend(frames(&[[0.0, 0.0]]));
        let (end, written) = run(&other_channels, Some(1));
        assert!(
            matches!(&end, PumpEnd::Invalid(fault) if fault == "the audio has 2 channels, not the 1 of the export"),
            "{end:?}"
        );
        assert!(written.is_empty());

        // 16-bit PCM is not the WAV of the audio process.
        let mut pcm16 = header(1, SAMPLE_RATE);
        pcm16[20] = 1;
        pcm16[34] = 16;
        let (end, _) = run(&pcm16, Some(1));
        assert!(matches!(end, PumpEnd::Invalid(_)), "{end:?}");

        // A stream that ends in its header.
        let (end, _) = run(&header(1, SAMPLE_RATE)[..20], Some(1));
        assert!(matches!(end, PumpEnd::Invalid(_)), "{end:?}");
    }

    #[test]
    fn a_partial_frame_and_a_sample_that_is_not_finite_are_refused() {
        let mut partial = header(2, SAMPLE_RATE);
        partial.extend(frames(&[[0.1, 0.1]]));
        partial.extend_from_slice(&0.5f32.to_le_bytes());
        let (end, written) = run(&partial, Some(2));
        assert!(matches!(end, PumpEnd::Invalid(_)), "{end:?}");
        assert_eq!(mono(&written).len(), 1);

        let mut nan = header(2, SAMPLE_RATE);
        nan.extend(frames(&[[0.1, f32::NAN]]));
        let (end, _) = run(&nan, Some(2));
        assert!(matches!(end, PumpEnd::Invalid(_)), "{end:?}");
    }

    #[test]
    fn a_failed_write_and_a_stop_end_the_pump() {
        struct Closed;
        impl Write for Closed {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::Error::from(io::ErrorKind::BrokenPipe))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut stream = header(1, SAMPLE_RATE);
        stream.extend_from_slice(&0.5f32.to_le_bytes());
        let gauge = Gauge::default();
        let end = pump(
            &stream[..],
            Closed,
            Some(1),
            &AtomicBool::new(false),
            &gauge,
            || unreachable!("only a completed stream asks for the worker"),
        );
        assert!(matches!(end, PumpEnd::WriteFailed(_)), "{end:?}");
        assert!(!gauge.all_written());

        // A stop before the start: the pump reads not even the header.
        let gauge = Gauge::default();
        let end = pump(
            &stream[..],
            Vec::new(),
            Some(1),
            &AtomicBool::new(true),
            &gauge,
            || unreachable!("only a completed stream asks for the worker"),
        );
        assert!(matches!(end, PumpEnd::Stopped), "{end:?}");
        assert_eq!(gauge.reads(), 0);
        assert!(!gauge.all_written());
    }

    #[test]
    fn the_pump_asks_for_the_worker_and_marks_the_audio_written_before_it_closes_the_stdin() {
        /// A stdin of a worker that notes, when it closes, whether the gauge says that all of the
        /// audio is written.
        struct Stdin<'a> {
            gauge: &'a Gauge,
            seen: &'a Cell<Option<bool>>,
        }
        impl Write for Stdin<'_> {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        impl Drop for Stdin<'_> {
            fn drop(&mut self) {
                self.seen.set(Some(self.gauge.all_written()));
            }
        }
        let mut whole = header(1, SAMPLE_RATE);
        whole.extend_from_slice(&0.5f32.to_le_bytes());
        let mut partial = header(2, SAMPLE_RATE);
        partial.extend_from_slice(&0.5f32.to_le_bytes());
        for (stream, channels, written) in [(whole, 1, true), (partial, 2, false)] {
            let gauge = Gauge::default();
            let seen = Cell::new(None);
            // What the gauge and the stdin showed when the pump asked whether the worker ended.
            let asked = Cell::new(None);
            let worker = Stdin {
                gauge: &gauge,
                seen: &seen,
            };
            let end = pump(
                &stream[..],
                worker,
                Some(channels),
                &AtomicBool::new(false),
                &gauge,
                || {
                    asked.set(Some((gauge.all_written(), seen.get())));
                    true
                },
            );
            assert_eq!(matches!(end, PumpEnd::Done { .. }), written, "{end:?}");
            assert_eq!(seen.get(), Some(written));
            assert_eq!(gauge.all_written(), written);
            // Only a completed stream asks, once, before the flag and before the close, and the
            // gauge keeps the answer.
            assert_eq!(asked.get(), written.then_some((false, None)));
            assert_eq!(gauge.worker_ended_before_close(), written);
        }
    }

    #[test]
    fn the_gauge_counts_only_the_time_of_the_reads_after_the_exit_of_ffmpeg() {
        let gauge = Gauge::default();
        let at = Instant::now();
        let ms = Duration::from_millis;
        // Before the exit, nothing counts.
        gauge.begin_read(at);
        gauge.end_read(at + ms(100));
        assert_eq!(gauge.waited_after_exit(at + ms(100)), Duration::ZERO);
        // A read that waits at the exit counts from the exit.
        gauge.begin_read(at + ms(150));
        gauge.ffmpeg_exited(at + ms(200));
        assert_eq!(gauge.waited_after_exit(at + ms(250)), ms(50));
        gauge.end_read(at + ms(300));
        // The time between two reads, in which the pump writes, does not count.
        assert_eq!(gauge.waited_after_exit(at + ms(900)), ms(100));
        // Each read adds its time: a read that returns starts no new count.
        gauge.begin_read(at + ms(900));
        assert_eq!(gauge.waited_after_exit(at + ms(1000)), ms(200));
        gauge.end_read(at + ms(1000));
        assert_eq!(gauge.waited_after_exit(at + ms(2000)), ms(200));
        // A later note of the exit changes nothing.
        gauge.ffmpeg_exited(at + ms(950));
        assert_eq!(gauge.waited_after_exit(at + ms(2000)), ms(200));
        assert_eq!(gauge.reads(), 3);
    }

    #[test]
    fn the_time_of_a_slow_write_to_the_worker_is_no_time_of_a_read() {
        struct Slow;
        impl Write for Slow {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                std::thread::sleep(Duration::from_millis(300));
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let gauge = Gauge::default();
        gauge.ffmpeg_exited(Instant::now());
        let mut stream = header(1, SAMPLE_RATE);
        stream.extend_from_slice(&0.5f32.to_le_bytes());
        let started = Instant::now();
        let end = pump(
            &stream[..],
            Slow,
            Some(1),
            &AtomicBool::new(false),
            &gauge,
            || false,
        );
        assert!(matches!(end, PumpEnd::Done { frames: 1 }), "{end:?}");
        assert!(started.elapsed() >= Duration::from_millis(300));
        assert!(gauge.reads() >= 2);
        let waited = gauge.waited_after_exit(Instant::now());
        assert!(waited < Duration::from_millis(100), "{waited:?}");
    }
}
