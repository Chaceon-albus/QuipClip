//! Tests of the worker with transcribe.cpp (ADR 085, ADR 092).
//!
//! The first two tests need no model. The `#[ignore]` tests need files that these variables give:
//! the end-to-end test needs the model, the VAD and a WAV of 16 kHz mono speech, and on macOS a
//! session in which Metal works (a sandbox that refuses Metal makes ggml abort). The comparison of
//! the two forms of the VAD needs only the VAD and the WAV.
//!
//! On Windows, three more tests run the end-to-end test again in a process of its own, with
//! variables of ggml that hide the GPU or limit its memory. They need a discrete GPU with 6 GiB of
//! free memory, and a WAV with at least 16 segments of speech, such as three minutes of a talk.
//!
//! - `QUIPCLIP_SPEECH_MODEL`: the GGUF of Fun-ASR-Nano.
//! - `QUIPCLIP_SPEECH_VAD`: the GGUF of the Silero VAD.
//! - `QUIPCLIP_SPEECH_WAV`: the audio, 16-bit PCM or 32-bit float.
//! - `QUIPCLIP_SPEECH_LANGUAGE`: optional, `zh` when it is not set.
//!
//! Run them from `src-tauri/` with `--ignored --nocapture`, so that their summaries show. They
//! run one at a time ([`NATIVE_DEBUG_STATE`]).

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use transcribe_cpp::{Backend, Model, ModelOptions, VadOptions};

use super::engine::run_with;
use super::segmenter::Segment;
use super::stream::SpeechStream;
use super::{EXIT_FAILED, EXIT_FINISHED, EXIT_OUTPUT_FAILED, SAMPLE_RATE};

fn os_args(args: &[&str]) -> impl Iterator<Item = OsString> {
    args.iter()
        .map(OsString::from)
        .collect::<Vec<_>>()
        .into_iter()
}

#[test]
fn version_names_the_library_and_loads_no_model() {
    let mut output = Vec::new();
    let code = run_with(os_args(&["--version"]), io::empty(), &mut output);
    assert_eq!(code, EXIT_FINISHED);
    assert_eq!(
        String::from_utf8(output).expect("UTF-8"),
        format!("transcribe.cpp {}\n", transcribe_cpp::version())
    );
    assert_eq!(transcribe_cpp::version(), "0.6.0");
}

#[test]
fn a_wrong_command_line_fails_before_a_model_loads() {
    let mut output = Vec::new();
    let code = run_with(
        os_args(&["--model", "/nonexistent/asr.gguf", "--language", "zh"]),
        io::empty(),
        &mut output,
    );
    assert_eq!(code, EXIT_FAILED);
    let line: serde_json::Value = serde_json::from_slice(&output).expect("one JSON line");
    assert_eq!(line["kind"], "failed");
    assert_eq!(line["code"], "invalidArguments");
    assert_eq!(line["detail"], "--vad is missing");

    struct Closed;
    impl Write for Closed {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    assert_eq!(
        run_with(os_args(&["--version"]), io::empty(), Closed),
        EXIT_OUTPUT_FAILED
    );
    assert_eq!(
        run_with(os_args(&["--bad"]), io::empty(), Closed),
        EXIT_OUTPUT_FAILED
    );
}

/// Held by each test that runs a model. Each run of the VAD and of Fun-ASR-Nano calls the debug
/// initialization of transcribe.cpp, whose one-shot state for the whole process (two booleans
/// and a string) has no lock, so two such tests must not run at the same time.
/// `--test-threads=1` would serialize the tests only when someone passes it; this lock does it
/// always.
static NATIVE_DEBUG_STATE: Mutex<()> = Mutex::new(());

/// Waits until no other test runs a model. A test that panicked while it held the lock leaves
/// nothing to repair, so a poisoned lock is still taken. On Windows this also loads the library,
/// for the test that calls it without the worker.
fn one_test_with_models() -> MutexGuard<'static, ()> {
    let guard = NATIVE_DEBUG_STATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    #[cfg(windows)]
    super::dlls::load().expect("the DLLs of the library");
    guard
}

fn path_from(variable: &str) -> PathBuf {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .unwrap_or_else(|| panic!("set {variable}; see the comment of this module"))
}

/// The samples of a WAV of 16000 Hz, mono, in 16-bit PCM or 32-bit float.
fn read_wav(path: &Path) -> Vec<f32> {
    let bytes = std::fs::read(path).expect("read the WAV");
    let u16_at = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
    let u32_at =
        |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    assert!(
        bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WAVE",
        "not a RIFF WAVE file"
    );
    let mut format = None;
    let mut position = 12;
    while position + 8 <= bytes.len() {
        let id = &bytes[position..position + 4];
        let size = u32_at(position + 4) as usize;
        let body = position + 8;
        if id == b"fmt " {
            let mut tag = u16_at(body);
            if tag == 0xfffe {
                // WAVE_FORMAT_EXTENSIBLE: the format is the start of the sub-format GUID.
                tag = u16_at(body + 24);
            }
            format = Some((tag, u16_at(body + 2), u32_at(body + 4), u16_at(body + 14)));
        } else if id == b"data" {
            let (tag, channels, rate, bits) = format.expect("a fmt chunk before the data");
            assert_eq!(
                (channels, rate),
                (1, 16_000),
                "the WAV must be mono at 16000 Hz"
            );
            // A WAV that FFmpeg streamed to a pipe can give a data size past the end of the file.
            let data = &bytes[body..body.saturating_add(size).min(bytes.len())];
            return match (tag, bits) {
                (1, 16) => data
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|sample| f32::from(i16::from_le_bytes(*sample)) / 32_768.0)
                    .collect(),
                (3, 32) => data
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|sample| f32::from_le_bytes(*sample))
                    .collect(),
                other => {
                    panic!("the WAV format (tag, bits) {other:?} is not 16-bit PCM or 32-bit float")
                }
            };
        }
        position = body + size + (size & 1);
    }
    panic!("the WAV has no data chunk");
}

/// Gives samples as the parent writes them to the worker: 32-bit float, little-endian, in reads
/// that end inside a sample, as a pipe can.
struct WorkerStdin<'a> {
    samples: &'a [f32],
    position: usize,
}

impl Read for WorkerStdin<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let count = out
            .len()
            .min(49_999)
            .min(self.samples.len() * 4 - self.position);
        for (offset, byte) in out[..count].iter_mut().enumerate() {
            let at = self.position + offset;
            *byte = self.samples[at / 4].to_le_bytes()[at % 4];
        }
        self.position += count;
        Ok(count)
    }
}

fn seconds(samples: u64) -> f64 {
    samples as f64 / SAMPLE_RATE as f64
}

#[test]
#[ignore = "needs the model, the VAD, a WAV, and Metal on macOS; see the module comment"]
fn the_worker_recognizes_a_wav_end_to_end() {
    let _one_at_a_time = one_test_with_models();
    let model = path_from("QUIPCLIP_SPEECH_MODEL");
    let vad = path_from("QUIPCLIP_SPEECH_VAD");
    let samples = read_wav(&path_from("QUIPCLIP_SPEECH_WAV"));
    let language = std::env::var("QUIPCLIP_SPEECH_LANGUAGE").unwrap_or_else(|_| "zh".to_owned());
    let duration = samples.len() as f64 / SAMPLE_RATE as f64;
    let args = vec![
        OsString::from("--model"),
        model.into_os_string(),
        OsString::from("--vad"),
        vad.into_os_string(),
        OsString::from("--language"),
        OsString::from(language),
    ];

    let started = Instant::now();
    let mut output = Vec::new();
    let code = run_with(
        args.into_iter(),
        WorkerStdin {
            samples: &samples,
            position: 0,
        },
        &mut output,
    );
    let elapsed = started.elapsed().as_secs_f64();
    let output = String::from_utf8(output).expect("the protocol is UTF-8");
    let lines: Vec<serde_json::Value> = output
        .lines()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|error| panic!("{error}: {line}")))
        .collect();
    assert_eq!(code, EXIT_FINISHED, "last line: {:?}", lines.last());
    assert_eq!(
        lines.last().map(|line| line["kind"].clone()),
        Some("finished".into())
    );

    let mut previous_end = 0.0;
    let mut finished_to = 0.0;
    let mut segments = Vec::new();
    for line in &lines[..lines.len() - 1] {
        match line["kind"].as_str() {
            Some("segment") => {
                let start = line["start"].as_f64().expect("start");
                let end = line["end"].as_f64().expect("end");
                let text = line["text"].as_str().expect("text");
                assert!(line.get("spans").is_none(), "{line}");
                assert!(start >= previous_end, "overlap: {line}");
                assert!(
                    start >= finished_to,
                    "before the progress {finished_to}: {line}"
                );
                assert!(start < end && end <= duration, "{line}");
                assert!(!text.is_empty() && text.trim() == text, "{line}");
                previous_end = end;
                segments.push((start, end, text.to_owned()));
            }
            Some("progress") => {
                let to = line["seconds"].as_f64().expect("seconds");
                assert!(to > finished_to && to <= duration, "{line}");
                assert!(
                    to >= previous_end,
                    "progress before a written segment: {line}"
                );
                finished_to = to;
            }
            _ => panic!("unexpected line {line}"),
        }
    }
    assert_eq!(
        finished_to, duration,
        "the last progress is the end of the audio"
    );
    assert!(!segments.is_empty(), "no text in {duration} s of audio");

    let speech: f64 = segments.iter().map(|(start, end, _)| end - start).sum();
    let longest = segments
        .iter()
        .map(|(start, end, _)| end - start)
        .fold(0.0, f64::max);
    println!(
        "{} segments with text, {speech:.1} s of {duration:.1} s, longest {longest:.3} s, \
         {} lines, {elapsed:.1} s ({:.1} x realtime)",
        segments.len(),
        lines.len(),
        duration / elapsed
    );
    for (start, end, text) in segments.iter().take(8) {
        println!("  {start:9.3} {end:9.3} {text}");
    }
}

/// Runs the end-to-end test in a process of its own with `variables`, checks that it passes, and
/// gives what it wrote to stderr. ggml reads its variables when it registers the devices, one time
/// in each process, so another process is the only way to change them.
#[cfg(windows)]
fn stderr_of_the_end_to_end_test_with(variables: &[(&str, &str)]) -> String {
    let (_crate_name, module) = module_path!()
        .split_once("::")
        .expect("this module is in a crate");
    let executable = std::env::current_exe().expect("the executable of the tests");
    let output = crate::procutil::command_without_console(executable)
        .args(["--ignored", "--nocapture", "--exact"])
        .arg(format!("{module}::the_worker_recognizes_a_wav_end_to_end"))
        .envs(variables.iter().copied())
        .output()
        .expect("the executable of the tests runs");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    println!("{stdout}\n{stderr}");
    assert!(output.status.success(), "{}", output.status);
    assert!(stdout.contains("1 passed"), "the test did not run");
    stderr.into_owned()
}

#[cfg(windows)]
#[test]
#[ignore = "needs the model, the VAD and a WAV; see the module comment"]
fn the_worker_recognizes_on_the_cpu_when_there_is_no_gpu() {
    let _one_at_a_time = one_test_with_models();
    let stderr = stderr_of_the_end_to_end_test_with(&[("GGML_VK_VISIBLE_DEVICES", "none")]);
    assert!(stderr.contains("the recognition runs on the CPU in batches of at most 8"));
}

#[cfg(windows)]
#[test]
#[ignore = "needs the model, the VAD, a WAV and a discrete GPU; see the module comment"]
fn a_batch_with_too_little_memory_is_tried_again_with_half_the_size() {
    let _one_at_a_time = one_test_with_models();
    // Bytes of one buffer. A batch of 16 needs a larger one, and a batch of 8 does not.
    let limit = "600000000";
    let stderr = stderr_of_the_end_to_end_test_with(&[
        ("GGML_VK_FORCE_MAX_BUFFER_SIZE", limit),
        ("GGML_VK_FORCE_MAX_ALLOCATION_SIZE", limit),
    ]);
    assert!(stderr
        .contains("a batch of 16 segments has too little memory, so the largest batch is now 8"));
    assert!(!stderr.contains("continues on the CPU"));
}

#[cfg(windows)]
#[test]
#[ignore = "needs the model, the VAD, a WAV and a discrete GPU; see the module comment"]
fn a_gpu_that_cannot_hold_the_model_leaves_the_recognition_to_the_cpu() {
    let _one_at_a_time = one_test_with_models();
    let limit = "60000000";
    let stderr = stderr_of_the_end_to_end_test_with(&[
        ("GGML_VK_FORCE_MAX_BUFFER_SIZE", limit),
        ("GGML_VK_FORCE_MAX_ALLOCATION_SIZE", limit),
    ]);
    assert!(stderr.contains("so the CPU takes it"));
    assert!(stderr.contains("the recognition runs on the CPU in batches of at most 8"));
}

/// The samples that both lists of segments cover. Each list is in order and has no overlap.
fn overlap(first: &[Segment], second: &[Segment]) -> u64 {
    let (mut a, mut b, mut shared) = (0, 0, 0);
    while a < first.len() && b < second.len() {
        let start = first[a].start.max(second[b].start);
        let end = first[a].end.min(second[b].end);
        shared += end.saturating_sub(start);
        if first[a].end <= second[b].end {
            a += 1;
        } else {
            b += 1;
        }
    }
    shared
}

fn total(segments: &[Segment]) -> u64 {
    segments
        .iter()
        .map(|segment| segment.end - segment.start)
        .sum()
}

fn assert_ordered(segments: &[Segment], samples: u64, name: &str) {
    let mut previous_end = 0;
    for segment in segments {
        assert!(
            segment.start >= previous_end && segment.start < segment.end,
            "{name}: {segment:?}"
        );
        assert!(
            segment.end <= samples,
            "{name}: {segment:?} after the audio"
        );
        previous_end = segment.end;
    }
}

#[test]
#[ignore = "needs the VAD and a WAV; see the module comment"]
fn the_stream_segments_compared_with_the_whole_clip_vad() {
    let _one_at_a_time = one_test_with_models();
    let samples = read_wav(&path_from("QUIPCLIP_SPEECH_WAV"));
    let count = samples.len() as u64;
    let vad_model = Model::load_with(
        path_from("QUIPCLIP_SPEECH_VAD"),
        &ModelOptions {
            backend: Backend::Cpu,
            ..ModelOptions::default()
        },
    )
    .expect("load the VAD");
    let frame =
        u64::try_from(vad_model.vad_info().expect("VAD info").frame_samples).expect("a frame size");

    // The stream form with the segmenter, as the worker runs it, in chunks of one second.
    let mut stream = SpeechStream::new(vad_model.vad_session().expect("a VAD session"), frame);
    let mut stream_segments = Vec::new();
    let started = Instant::now();
    for chunk in samples.chunks(SAMPLE_RATE as usize) {
        stream.feed(chunk, &mut stream_segments).expect("feed");
        stream.release();
    }
    stream.finish(&mut stream_segments).expect("finish");
    let stream_time = started.elapsed().as_secs_f64();

    // The whole-clip form, with the rules of ADR 085 where they map. Its `max_speech_ms` counts
    // the frame and the two paddings, so 10092 ms is a limit of 10 s without them
    // (16000 * 10.092 - 512 - 2 * 480 = 160000 samples). It splits at the longest pause of more
    // than 98 ms, or else at the start of the frame that passes the limit, and not at the lowest
    // frame.
    // During sustained silence it decides one frame later than the stream form, because it
    // measures the silence up to the start of the frame and not to its end. The end it gives the
    // segment is still the start of the quiet run, as in the stream form: ten speech frames and
    // then eleven quiet frames give a padded end of 5600 samples in both forms.
    let options = VadOptions {
        threshold: 0.5,
        neg_threshold: 0.35,
        min_speech_ms: 250,
        min_silence_ms: 300,
        speech_pad_ms: 30,
        max_speech_ms: 10_092,
    };
    let mut session = vad_model.vad_session().expect("a VAD session");
    let started = Instant::now();
    let clip = session.run(&samples, &options).expect("the whole-clip VAD");
    let clip_time = started.elapsed().as_secs_f64();
    let clip_segments: Vec<Segment> = clip
        .segments
        .iter()
        .map(|segment| Segment {
            start: u64::try_from(segment.start_sample).expect("a sample"),
            end: u64::try_from(segment.end_sample).expect("a sample"),
        })
        .collect();

    assert_ordered(&stream_segments, count, "stream");
    assert_ordered(&clip_segments, count, "whole clip");
    assert!(!stream_segments.is_empty() && !clip_segments.is_empty());

    // The same frames must get the same probabilities, or the frame arithmetic of the stream is
    // wrong. The feed and the run score different numbers of frames at a time, so the floats can
    // differ a little.
    let mut probe = vad_model.vad_session().expect("a VAD session");
    let mut stream_probabilities = Vec::new();
    for chunk in samples.chunks(SAMPLE_RATE as usize) {
        stream_probabilities.extend(probe.stream_feed(chunk).expect("feed").probs);
    }
    stream_probabilities.extend(probe.stream_flush().expect("flush").probs);
    assert_eq!(stream_probabilities.len(), clip.probs.len());
    let largest_difference = stream_probabilities
        .iter()
        .zip(&clip.probs)
        .map(|(stream, clip)| (stream - clip).abs())
        .fold(0.0_f32, f32::max);
    assert!(
        largest_difference < 1e-3,
        "the probabilities differ by {largest_difference}"
    );

    let longest = |segments: &[Segment]| {
        segments
            .iter()
            .map(|segment| segment.end - segment.start)
            .max()
            .unwrap_or(0)
    };
    let shared = overlap(&stream_segments, &clip_segments);
    let percent = |part: u64, whole: u64| 100.0 * part as f64 / whole.max(1) as f64;
    println!(
        "audio: {:.1} s, {} frames",
        seconds(count),
        clip.probs.len()
    );
    println!("largest difference of a probability: {largest_difference:e}");
    println!(
        "stream:     {:5} segments, {:8.1} s of speech, longest {:6.3} s, {stream_time:.1} s",
        stream_segments.len(),
        seconds(total(&stream_segments)),
        seconds(longest(&stream_segments))
    );
    println!(
        "whole clip: {:5} segments, {:8.1} s of speech, longest {:6.3} s, {clip_time:.1} s",
        clip_segments.len(),
        seconds(total(&clip_segments)),
        seconds(longest(&clip_segments))
    );
    println!(
        "the whole clip covers {:.1} % of the stream segments; the stream covers {:.1} % of the \
         whole-clip segments",
        percent(shared, total(&stream_segments)),
        percent(shared, total(&clip_segments))
    );
}
