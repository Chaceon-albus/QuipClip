//! The PCM windows of the player of an audio source (ADR 109).
//!
//! The page plays an audio source through Web Audio. FFmpeg decodes the PCM for it in windows of
//! [`WINDOW_SECONDS`], one run for each window. The windows have fixed places, so the page can put them
//! next to each other.
//!
//! FFmpeg builds a filter graph again when the format of the audio changes, as in a file that a user
//! joined from two recordings. `aresample` then starts again at its `first_pts`. It writes silence from
//! the change on, and the audio behind it comes too late. So a graph of its own converts the format, and
//! a change builds only this one again. FFmpeg can feed one graph from another since version 7.1 (ADR
//! 098), and [`feeds_graph_from_graph`] finds out. With an older FFmpeg, a window has one graph.

use super::arguments::{push_seek, stream_map, PCM_HARD_COMPENSATION_SECONDS, PCM_SAMPLE_RATE};
use crate::ffmpeg::capabilities::smoke::{run_with_timeout_in, RunPlace};
use crate::ffmpeg::capabilities::{CommandOutcome, CommandStatus, StdoutCapture};
use crate::ffmpeg::export::front_graph::DROP_CALCULATED_TIMES;
use crate::ffmpeg::export::graph_file::{binary_key, BinaryKey};
use std::io;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

/// The media time from the start of one window to the start of the next one.
pub const WINDOW_SECONDS: u32 = 20;
/// The media time that a window has behind its end, in samples. The page blends the start of the next
/// window with it.
pub const OVERLAP_SAMPLES: u32 = PCM_SAMPLE_RATE / 2;
/// How far in front of its start a window reads, in seconds. A decoder and a resampler need some audio
/// before their output is right.
const LEAD_SECONDS: f64 = 1.0;
/// The time of the start of each window behind the graph that converts the format, in samples: 10 s.
/// FFmpeg removes the audio in front of the time 0 between two graphs, and a source can start there. So
/// that graph moves all times.
const PLACE: i64 = 10 * PCM_SAMPLE_RATE as i64;
/// How far behind the end of a window the graph that converts the format goes on, in samples: 0.1 s. A
/// timestamp can lie a little in front of its samples, and a cut at the end itself would then remove some.
const SLACK: i64 = PCM_SAMPLE_RATE as i64 / 10;

/// The longest time of the run that asks for the support of two graphs, and how often it is polled.
const SUPPORT_TIMEOUT: Duration = Duration::from_secs(10);
const SUPPORT_POLL: Duration = Duration::from_millis(10);

/// The number of the sample at `seconds`, at [`PCM_SAMPLE_RATE`]. The page gives the time of a whole
/// sample, so this is exact. `None` for a time that is so large that the rounding of an `f64` can reach a
/// half of a sample.
#[must_use]
pub fn sample_of(seconds: f64) -> Option<i64> {
    const LIMIT: f64 = (1_u64 << (f64::MANTISSA_DIGITS - 2)) as f64;
    let sample = (seconds * f64::from(PCM_SAMPLE_RATE)).round();
    (sample.abs() < LIMIT).then_some(sample as i64)
}

/// What a window reads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AudioWindow {
    /// The first sample of the window, on the timeline of the source at [`PCM_SAMPLE_RATE`].
    pub first: i64,
    /// The absolute index of the audio stream (ADR 070).
    pub audio_stream: u32,
    /// The PCM is mono for 1, and stereo otherwise.
    pub channels: u8,
    /// FFmpeg calculates the time of most frames of an MPEG-TS. Behind a change of the sample rate, these
    /// times are wrong, so [`DROP_CALCULATED_TIMES`] removes them.
    pub is_mpeg_ts: bool,
}

/// The arguments that give the samples of `window` in the file at `path`, as `f32le` at
/// [`PCM_SAMPLE_RATE`].
///
/// `container_start` is the start of the container in seconds, from which `-ss` counts (ADR 014
/// measurement 8). `two_graphs` is the answer of [`feeds_graph_from_graph`].
///
/// The filter that places the samples is the one of the scrub cue (ADR 079). The conversion of the rate
/// is an `aresample` of its own: the one that an `aformat` with a rate adds gave other samples than a
/// decode of the whole file.
///
/// FFmpeg also gives the graph the first frame behind the window. When a track starts hours later, the
/// filter that places the samples cannot fill the time up to that frame, and it puts the frame into the
/// window. So an `atrim` in front of this filter removes the frame.
///
/// A window can have no audio, for example in a long gap. FFmpeg fails when the second graph gets no
/// frame, so the first one adds one sample of silence at its end. Such a window then has no samples and
/// is complete.
#[must_use]
pub fn window_arguments(
    path: &Path,
    window: AudioWindow,
    container_start: f64,
    two_graphs: bool,
) -> Vec<String> {
    let samples = i64::from(WINDOW_SECONDS * PCM_SAMPLE_RATE + OVERLAP_SAMPLES);
    let start = window.first as f64 / f64::from(PCM_SAMPLE_RATE) - container_start;
    let seek = (start - LEAD_SECONDS).max(0.0);
    let length = start + samples as f64 / f64::from(PCM_SAMPLE_RATE) - seek;
    let mut arguments: Vec<String> = ["-hide_banner", "-loglevel", "error", "-nostdin", "-copyts"]
        .map(str::to_owned)
        .to_vec();
    if window.is_mpeg_ts && two_graphs {
        let option = format!("-bsf:{}", window.audio_stream);
        arguments.extend([option, DROP_CALCULATED_TIMES.to_owned()]);
    }
    push_seek(&mut arguments, Some(seek), length, path);

    let layout = match window.channels {
        1 => "mono",
        _ => "stereo",
    };
    let end = PLACE + samples;
    let convert = format!(
        "[{}]aresample={PCM_SAMPLE_RATE},aformat=sample_fmts=fltp:channel_layouts={layout},\
         asetpts=PTS{:+},atrim=end_pts={}",
        stream_map(window.audio_stream),
        PLACE - window.first,
        end + SLACK
    );
    let place = format!(
        "aresample=async=1:min_hard_comp={PCM_HARD_COMPENSATION_SECONDS}:first_pts={PLACE},\
         atrim=end_pts={end}[pcm]"
    );
    let graphs = if two_graphs {
        vec![
            format!("{convert},apad=pad_len=1[converted]"),
            format!("[converted]{place}"),
        ]
    } else {
        vec![format!("{convert},{place}")]
    };
    for graph in graphs {
        arguments.extend(["-filter_complex".to_owned(), graph]);
    }
    arguments.extend(["-map", "[pcm]", "-f", "f32le", "pipe:1"].map(str::to_owned));
    arguments
}

/// The answers of [`feeds_graph_from_graph`] in this process, one for each binary.
static SUPPORT: Mutex<Vec<(BinaryKey, bool)>> = Mutex::new(Vec::new());

/// True when `ffmpeg` can feed one filter graph from another and has [`DROP_CALCULATED_TIMES`].
///
/// A short run of `ffmpeg` answers it, one time for each binary. When the run does not start, when it does
/// not end in time, or when `stop` ends it, the answer is no for this window only.
#[must_use]
pub fn feeds_graph_from_graph(ffmpeg: &Path, stop: &AtomicBool) -> bool {
    support_with(ffmpeg, &SUPPORT, |arguments| {
        run_with_timeout_in(
            ffmpeg,
            arguments,
            SUPPORT_TIMEOUT,
            SUPPORT_POLL,
            StdoutCapture::Discard,
            RunPlace {
                stop: Some(stop),
                ..RunPlace::default()
            },
        )
    })
}

/// [`feeds_graph_from_graph`] with the memo and the runner passed in, so a test needs no `ffmpeg`.
fn support_with(
    ffmpeg: &Path,
    memo: &Mutex<Vec<(BinaryKey, bool)>>,
    run: impl FnOnce(&[String]) -> io::Result<CommandOutcome>,
) -> bool {
    let key = binary_key(ffmpeg);
    let lock = || memo.lock().unwrap_or_else(PoisonError::into_inner);
    let known = key.as_ref().and_then(|key| {
        lock()
            .iter()
            .find(|(known, _)| known == key)
            .map(|(_, answer)| *answer)
    });
    if let Some(answer) = known {
        return answer;
    }
    let arguments = [
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostdin",
        "-bsf:0",
        DROP_CALCULATED_TIMES,
        "-f",
        "lavfi",
        "-i",
        "anullsrc=r=8000:cl=mono:d=0.1",
        "-filter_complex",
        "[0:0]anull[converted]",
        "-filter_complex",
        "[converted]anull[pcm]",
        "-map",
        "[pcm]",
        "-f",
        "null",
        "-",
    ]
    .map(str::to_owned);
    let answer = match run(&arguments).map(|outcome| outcome.status) {
        Ok(CommandStatus::Exited { success, .. }) => success,
        Ok(CommandStatus::TimedOut) | Err(_) => return false,
    };
    if let Some(key) = key {
        let mut known = lock();
        known.retain(|(known, _)| known.0 != key.0);
        known.push((key, answer));
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flv::test_support::TestDirectory;
    use crate::procutil::command_without_console;
    use std::path::PathBuf;

    const SECOND: i64 = PCM_SAMPLE_RATE as i64;

    /// A window of the first stream of a file, in mono.
    fn window(first: i64) -> AudioWindow {
        AudioWindow {
            first,
            audio_stream: 0,
            channels: 1,
            is_mpeg_ts: false,
        }
    }

    fn joined(window: AudioWindow, container_start: f64, two_graphs: bool) -> String {
        let path = Path::new("/media/a.m4a");
        window_arguments(path, window, container_start, two_graphs).join(" ")
    }

    #[test]
    fn a_window_reads_a_second_in_front_of_it_and_converts_in_a_graph_of_its_own() {
        // The file starts at 25 ms, as many MP3 files do. This is its second window.
        let second = AudioWindow {
            audio_stream: 1,
            channels: 2,
            ..window(1200 + 20 * SECOND)
        };
        assert_eq!(
            joined(second, 0.025, true),
            "-hide_banner -loglevel error -nostdin -copyts -ss 19.000000 -t 21.500000 \
             -i /media/a.m4a \
             -filter_complex [0:1]aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo,\
             asetpts=PTS-481200,atrim=end_pts=1468800,apad=pad_len=1[converted] \
             -filter_complex [converted]aresample=async=1:min_hard_comp=0.005:first_pts=480000,\
             atrim=end_pts=1464000[pcm] \
             -map [pcm] -f f32le pipe:1"
        );
    }

    #[test]
    fn a_window_at_the_start_of_the_file_reads_from_its_start() {
        let first = joined(window(1200), 0.025, true);
        assert!(!first.contains("-ss"));
        assert!(first.contains("-t 20.500000 -i"), "{first}");
        assert!(first.contains("channel_layouts=mono,asetpts=PTS+478800,"));
        // The file starts at 1000 s, so the seek counts from there.
        let later = joined(window(1020 * SECOND), 1000.0, true);
        assert!(later.contains("-ss 19.000000 -t 21.500000"), "{later}");
        // A file can also start in front of the time 0.
        let negative = joined(window(-SECOND), -1.0, true);
        assert!(!negative.contains("-ss"));
        assert!(negative.contains("-t 20.500000 -i"), "{negative}");
        assert!(negative.contains("asetpts=PTS+528000,"), "{negative}");
    }

    #[test]
    fn a_window_has_one_graph_with_an_ffmpeg_that_cannot_feed_one_from_another() {
        let source = AudioWindow {
            is_mpeg_ts: true,
            ..window(0)
        };
        let old = joined(source, 0.0, false);
        assert!(old.contains(
            "-filter_complex [0:0]aresample=48000,aformat=sample_fmts=fltp:channel_layouts=mono,\
             asetpts=PTS+480000,atrim=end_pts=1468800,\
             aresample=async=1:min_hard_comp=0.005:first_pts=480000,atrim=end_pts=1464000[pcm]"
        ));
        assert_eq!(old.matches("-filter_complex").count(), 1);
        // Such an FFmpeg does not have the option of an input either.
        assert!(!old.contains("-bsf"));
    }

    #[test]
    fn a_window_of_an_mpeg_ts_reads_no_calculated_times() {
        let source = AudioWindow {
            audio_stream: 2,
            is_mpeg_ts: true,
            ..window(0)
        };
        assert!(joined(source, 0.0, true)
            .contains("-bsf:2 setts=ts='if(lt(POS,0),NOPTS,TS)' -t 20.500000 -i"));
        assert!(!joined(window(0), 0.0, true).contains("-bsf"));
    }

    #[test]
    fn a_window_fits_into_the_credit_of_the_page() {
        let samples = u64::from(WINDOW_SECONDS * PCM_SAMPLE_RATE + OVERLAP_SAMPLES);
        assert!(samples * 2 * 4 < crate::ffmpeg::preview::registry::CREDIT_LIMIT);
    }

    #[test]
    fn a_time_gives_its_sample() {
        assert_eq!(sample_of(1203.0 / 48_000.0), Some(1203));
        assert_eq!(sample_of(-0.5), Some(-24_000));
        let far = 5 * 3600 * SECOND + 1;
        assert_eq!(sample_of(far as f64 / 48_000.0), Some(far));
        for seconds in [1e20, -1e20, f64::INFINITY, f64::NAN] {
            assert_eq!(sample_of(seconds), None);
        }
    }

    #[test]
    fn the_support_of_two_graphs_is_asked_once_for_each_binary() {
        let directory = TestDirectory::new();
        let ffmpeg = directory.path.join("ffmpeg");
        std::fs::write(&ffmpeg, b"stand-in").unwrap();
        let memo = Mutex::new(Vec::new());
        let ask = |status: Option<CommandStatus>| {
            let mut runs = 0;
            let answer = support_with(&ffmpeg, &memo, |arguments| {
                runs += 1;
                let line = arguments.join(" ");
                assert_eq!(line.matches("-filter_complex").count(), 2);
                assert!(line.contains("-bsf:0 setts="));
                let status = status.ok_or_else(|| io::Error::other("no start"))?;
                Ok(CommandOutcome {
                    status,
                    stdout: Vec::new(),
                    stderr: Vec::new(),
                })
            });
            (answer, runs)
        };
        let exit = |success: bool| {
            Some(CommandStatus::Exited {
                code: Some(i32::from(!success)),
                success,
            })
        };
        // A run that gives no answer is asked again.
        assert_eq!(ask(None), (false, 1));
        assert_eq!(ask(Some(CommandStatus::TimedOut)), (false, 1));
        assert_eq!(ask(exit(false)), (false, 1));
        assert_eq!(ask(exit(true)), (false, 0));
        // The user installs another ffmpeg at the same path.
        std::fs::write(&ffmpeg, b"another stand-in").unwrap();
        assert_eq!(ask(exit(true)), (true, 1));
        assert_eq!(ask(exit(false)), (true, 0));
        assert_eq!(memo.lock().unwrap().len(), 1);
    }

    /// The `ffmpeg` that this machine has, or `None`, and the test that needs it passes without a check.
    fn real_ffmpeg() -> Option<PathBuf> {
        let mut directories: Vec<PathBuf> = std::env::var_os("PATH")
            .map(|path| std::env::split_paths(&path).collect())
            .unwrap_or_default();
        directories.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
        let name = if cfg!(windows) {
            "ffmpeg.exe"
        } else {
            "ffmpeg"
        };
        directories
            .into_iter()
            .map(|directory| directory.join(name))
            .find(|ffmpeg| ffmpeg.is_file())
    }

    /// The answer of [`feeds_graph_from_graph`], with no stop.
    fn has_two_graphs(ffmpeg: &Path) -> bool {
        feeds_graph_from_graph(ffmpeg, &AtomicBool::new(false))
    }

    /// The samples that `ffmpeg` writes to stdout.
    fn samples<S: AsRef<std::ffi::OsStr>>(ffmpeg: &Path, arguments: &[S]) -> Vec<f32> {
        let output = command_without_console(ffmpeg)
            .args(arguments)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{text}");
        output
            .stdout
            .as_chunks::<4>()
            .0
            .iter()
            .map(|bytes| f32::from_le_bytes(*bytes))
            .collect()
    }

    /// Write a mono sound of the `expression` with `seconds` at `rate` to a file. `options` name its
    /// encoder and its container.
    fn write_sound(
        ffmpeg: &Path,
        expression: &str,
        rate: u32,
        seconds: u32,
        options: &[&str],
        path: &Path,
    ) {
        let source = format!("aevalsrc='{expression}':s={rate}:d={seconds}");
        let status = command_without_console(ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y"])
            .args(["-f", "lavfi", "-i", &source])
            .args(options)
            .arg(path)
            .status()
            .unwrap();
        assert!(status.success());
    }

    /// The bytes of a tone of 5 s with 300 Hz at the first rate, and of one with 600 Hz at the second one.
    /// `options` give the options of the encoder for the number of the part.
    fn joined_tones(ffmpeg: &Path, rates: [u32; 2], options: impl Fn(usize) -> String) -> Vec<u8> {
        let directory = TestDirectory::new();
        let part = directory.path.join("part");
        let mut bytes = Vec::new();
        for (number, (rate, tone)) in rates.into_iter().zip([300, 600]).enumerate() {
            let sound = format!("0.4*sin(2*PI*{tone}*t)");
            let options = options(number);
            let options: Vec<&str> = options.split(' ').collect();
            write_sound(ffmpeg, &sound, rate, 5, &options, &part);
            bytes.extend(std::fs::read(&part).unwrap());
        }
        bytes
    }

    /// Check that a window has the two tones of [`joined_tones`], the second one from 5 s on, with no
    /// silence in them.
    fn assert_joined_tones(found: &[f32]) {
        let second = PCM_SAMPLE_RATE as usize;
        for (from, tone) in [(1, 300), (2, 300), (3, 300), (6, 600), (7, 600), (8, 600)] {
            let sound = &found[from * second..][..second];
            // The number of the times at which the sound goes up through 0.
            let ups = sound
                .windows(2)
                .filter(|pair| pair[0] < 0.0 && pair[1] >= 0.0);
            let ups = ups.count();
            assert!(ups.abs_diff(tone) <= 1, "{ups} Hz at {from} s");
        }
        let seconds = found.len() as f64 / f64::from(PCM_SAMPLE_RATE);
        assert!((9.9..10.3).contains(&seconds), "{seconds}");
    }

    #[test]
    fn the_windows_of_a_real_file_join_like_a_decode_of_the_whole_file() {
        let Some(ffmpeg) = real_ffmpeg() else {
            return;
        };
        let directory = TestDirectory::new();
        let path = directory.path.join("sound.flac");
        // A tone that rises, so each place of the file has its own samples.
        let sound = "0.4*sin(2*PI*(200*t+5*t*t))";
        write_sound(&ffmpeg, sound, 44_100, 45, &["-c:a", "flac"], &path);
        let text = path.to_string_lossy().into_owned();
        let whole = ["-loglevel", "error", "-i", &text, "-af", "aresample=48000"];
        let whole = samples(&ffmpeg, &[&whole[..], &["-f", "f32le", "-"]].concat());
        let length = (WINDOW_SECONDS * PCM_SAMPLE_RATE) as usize;
        let with_overlap = length + OVERLAP_SAMPLES as usize;
        assert_eq!(whole.len(), 45 * PCM_SAMPLE_RATE as usize);

        let two_graphs = has_two_graphs(&ffmpeg);
        for start in [0, length, 2 * length] {
            let arguments = window_arguments(&path, window(start as i64), 0.0, two_graphs);
            let found = samples(&ffmpeg, &arguments);
            let expected = &whole[start..whole.len().min(start + with_overlap)];
            // Two graphs add one sample at the end of the file.
            let end = usize::from(two_graphs && expected.len() < with_overlap);
            assert_eq!(found.len(), expected.len() + end, "window at {start}");
            let differs = found
                .iter()
                .zip(expected)
                .map(|(found, expected)| (found - expected).abs())
                .fold(0.0, f32::max);
            assert!(differs < 0.004, "window at {start}: {differs}");
        }
    }

    #[test]
    fn a_window_without_audio_is_complete_and_has_no_samples() {
        let Some(ffmpeg) = real_ffmpeg() else {
            return;
        };
        let directory = TestDirectory::new();
        let path = directory.path.join("gap.mka");
        // The sound of the first track stops at 2 s and goes on at 62 s. The second track starts at 13 h.
        let status = command_without_console(&ffmpeg)
            .args(["-loglevel", "error", "-f", "lavfi", "-i"])
            .arg("sine=f=440:r=48000:d=5,asetpts='if(gte(T,2),PTS+60*SR,PTS)'")
            .args(["-itsoffset", "46800", "-f", "lavfi", "-i", "sine=d=1"])
            .args(["-map", "0", "-map", "1", "-c:a", "pcm_s16le"])
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        for two_graphs in [false, has_two_graphs(&ffmpeg)] {
            let read = |audio_stream: u32, number: i64| {
                let window = AudioWindow {
                    audio_stream,
                    ..window(number * i64::from(WINDOW_SECONDS) * SECOND)
                };
                samples(&ffmpeg, &window_arguments(&path, window, 0.0, two_graphs))
            };
            for (track, number) in [(0, 1), (0, 2), (0, 4), (1, 0), (1, 1), (1, 2338)] {
                let found = read(track, number).len();
                assert_eq!(found, 0, "window {number} of track {track}");
            }
            assert_eq!(
                read(1, 2340).len(),
                PCM_SAMPLE_RATE as usize + usize::from(two_graphs)
            );
            let last = read(0, 3);
            let silence = last.iter().take_while(|sample| **sample == 0.0).count();
            assert!(silence.abs_diff(96_000) < 480, "{silence}");
        }
    }

    #[test]
    fn a_change_of_the_format_makes_no_silence_and_no_delay() {
        let Some(ffmpeg) = real_ffmpeg().filter(|ffmpeg| has_two_graphs(ffmpeg)) else {
            return;
        };
        let directory = TestDirectory::new();
        let path = directory.path.join("joined");
        let read = |window: AudioWindow, container_start: f64| {
            let arguments = window_arguments(&path, window, container_start, true);
            samples(&ffmpeg, &arguments)
        };

        let mp2 = joined_tones(&ffmpeg, [44_100, 48_000], |_| "-c:a mp2 -f mp2".into());
        std::fs::write(&path, mp2).unwrap();
        assert_joined_tones(&read(window(0), 0.0));

        // An MPEG-TS that starts 1024 samples in front of -4 s. The muxer moves each time by 1.4 s, and the
        // encoder puts 1024 samples in front of the sound.
        let mpeg_ts = joined_tones(&ffmpeg, [48_000, 24_000], |part| {
            let offset = ["-5.4", "-0.4"][part];
            format!("-c:a aac -output_ts_offset {offset} -avoid_negative_ts disabled -f mpegts")
        });
        std::fs::write(&path, mpeg_ts).unwrap();
        let first = -4 * SECOND - 1024;
        let start = first as f64 / f64::from(PCM_SAMPLE_RATE);
        let without = window(first);
        let with = AudioWindow {
            is_mpeg_ts: true,
            ..without
        };
        assert_joined_tones(&read(with, start));
        // Its packets hold several frames, so FFmpeg calculates the times of most of them. The second rate
        // makes these times wrong, and the window has silences without the option.
        let found = read(without, start);
        let behind = &found[6 * PCM_SAMPLE_RATE as usize..][..3 * PCM_SAMPLE_RATE as usize];
        let silent = behind.iter().filter(|sample| **sample == 0.0).count();
        assert!(silent > PCM_SAMPLE_RATE as usize, "{silent}");
    }
}
