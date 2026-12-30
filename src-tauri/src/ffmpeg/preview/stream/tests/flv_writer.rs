//! The writer of an FLV window: where it stops, the silence that it adds, the configurations
//! that it passes and the damaged video that it leaves out.

use super::*;
use crate::flv::test_support::{nal_chain, FlvBuilder};

#[test]
fn the_writer_stops_in_front_of_the_first_keyframe_after_its_time_limit() {
    let recording =
        crate::flv::test_support::recording(&crate::flv::test_support::RecordingOptions {
            seconds: 20,
            ..Default::default()
        });
    let dir = TestDirectory::new();
    let source = write_file(&dir, &recording.bytes);
    let start = source.head().first_frame_offset;
    let mut video = Vec::new();
    let mut pcm = Vec::new();
    let outcome = write_slice(
        &slice(&source, start, 0, 5_000),
        &mut video,
        Some(&mut pcm),
        &AtomicBool::new(false),
        &AtomicBool::new(false),
    );
    let stop = recording.keyframes.iter().find(|k| k.dts >= 5_000).unwrap();
    assert_eq!(
        outcome.next,
        Some(ResumePoint {
            offset: stop.offset,
            pts_ms: stop.pts
        })
    );
    assert!(!outcome.reached_end);
    // The head, then every byte from the start up to the stop keyframe, and the PCM process
    // takes the same bytes.
    let head = source.head_bytes_at(start);
    assert_eq!(&video[..head.len()], head.as_slice());
    assert_eq!(
        &video[head.len()..],
        &recording.bytes[start as usize..stop.offset as usize]
    );
    assert_eq!(video, pcm);
    assert!(outcome.bytes_read >= stop.offset - start);
}

#[test]
fn the_writer_stops_at_the_byte_limit_and_at_the_end_of_the_file() {
    let recording =
        crate::flv::test_support::recording(&crate::flv::test_support::RecordingOptions::default());
    let dir = TestDirectory::new();
    let source = write_file(&dir, &recording.bytes);
    let start = source.head().first_frame_offset;
    let outcome = write_slice(
        &FlvSlice {
            limit_bytes: 100_000,
            ..slice(&source, start, 0, 60_000)
        },
        Vec::new(),
        None::<Vec<u8>>,
        &AtomicBool::new(false),
        &AtomicBool::new(false),
    );
    let next = outcome.next.unwrap();
    assert!(next.offset - start >= 100_000);
    assert!(recording.keyframes.iter().any(|k| k.offset == next.offset));

    let to_end = write_slice(
        &slice(&source, start, 0, 600_000),
        Vec::new(),
        None::<Vec<u8>>,
        &AtomicBool::new(false),
        &AtomicBool::new(false),
    );
    assert!(to_end.reached_end);
    assert_eq!(to_end.next, None);
}

#[test]
fn the_writer_stops_in_front_of_a_restart_and_names_the_keyframe_after_it() {
    let (bytes, keys) = crate::flv::test_support::restart_recording();
    let dir = TestDirectory::new();
    let source = write_file(&dir, &bytes);
    let start = source.head().first_frame_offset;
    let outcome = write_slice(
        &slice(&source, start, 0, 600_000),
        Vec::new(),
        None::<Vec<u8>>,
        &AtomicBool::new(false),
        &AtomicBool::new(false),
    );
    assert!(outcome.non_monotonic);
    assert!(source.non_monotonic());
    let restart = keys.iter().find(|(part, _, _)| *part == 1).unwrap();
    let next = outcome.next.unwrap();
    let keyframe = source
        .next_keyframe_from(next.offset, None)
        .unwrap()
        .unwrap();
    assert_eq!((keyframe.offset, keyframe.pts), (restart.1, restart.2));
}

/// The bytes of a recording and each keyframe as (offset, dts).
type Recorded = (Vec<u8>, Vec<(u64, i64)>);

/// A recording of `seconds` with a video frame each 40 ms, a keyframe each 2 s, and AAC frames of
/// 1024 samples at 48000 Hz, each where `has_audio` says so. The audio lies `late` ms
/// behind its video in the file, or in front of it. `config` is the time and the data of a new
/// audio configuration.
fn recorded(
    seconds: u32,
    late: i64,
    has_audio: impl Fn(u32) -> bool,
    config: Option<(u32, &[u8])>,
) -> Recorded {
    let end = seconds * 1000;
    // The place in the file, the order at one place, and the time.
    let mut frames: Vec<(i64, u32, u32)> = Vec::new();
    frames.extend(config.map(|(at, _)| (i64::from(at), 0, at)));
    frames.extend((0..end).step_by(40).map(|at| (i64::from(at), 1, at)));
    let times = (0..).map(|index: u32| (f64::from(index) * 1024.0 / 48.0).round() as u32);
    let times = times.take_while(|at| i64::from(*at) + late.max(0) < i64::from(end));
    frames.extend(
        times
            .filter(|at| has_audio(*at))
            .map(|at| (i64::from(at) + late, 2, at)),
    );
    frames.sort_unstable();
    let mut builder = FlvBuilder::new(true, true);
    builder.avc_config(0, 0);
    builder.aac_config(0);
    let mut keyframes = Vec::new();
    for (_, kind, at) in frames {
        match kind {
            0 => {
                builder.tag(8, at, config.unwrap().1);
            }
            1 => {
                let offset = builder.video(at, at % 2000 == 0, 0, 200);
                if at % 2000 == 0 {
                    keyframes.push((offset, i64::from(at)));
                }
            }
            _ => {
                builder.audio(at, 60);
            }
        }
    }
    (builder.finish(), keyframes)
}

fn recording_with_audio_where(seconds: u32, has_audio: impl Fn(u32) -> bool) -> Recorded {
    recorded(seconds, 0, has_audio, None)
}

/// The audio frames that `written` holds after its head of `head_len` bytes, as (time, whether the
/// frame is silence).
fn audio_frames(written: &[u8], head_len: usize) -> Vec<(i64, bool)> {
    let mut stream = TagStream::new(&written[head_len..], 0);
    let mut buffer = Vec::new();
    let mut frames = Vec::new();
    while let Some(tag) = stream.next_tag(&mut buffer).unwrap() {
        if tag.header.kind == TagKind::Audio && tag.role.is_frame() {
            let data = &buffer[TAG_HEADER_LEN..buffer.len() - PREVIOUS_TAG_SIZE_LEN];
            frames.push((tag.dts(), data == [0xAF, 1, 0x21, 0, 0, 0, 0, 0x1C]));
        }
    }
    frames
}

fn audio_times(written: &[u8], head_len: usize) -> Vec<i64> {
    let frames = audio_frames(written, head_len);
    frames.into_iter().map(|(at, _)| at).collect()
}

/// The audio of the windows of `source` from its start, each of `limit_ms`, in the order in which
/// they are written: the frames of each window. Fails when a time does not rise, also from one
/// window to the next one.
fn audio_of_windows(source: &Arc<FlvSource>, limit_ms: i64) -> Vec<Vec<(i64, bool)>> {
    let (mut offset, mut dts) = (source.head().first_frame_offset, 0);
    let mut windows = Vec::new();
    loop {
        let (outcome, written) = window_from(source, offset, dts, limit_ms);
        windows.push(audio_frames(&written, source.head_bytes_at(offset).len()));
        let Some(next) = outcome.next else {
            break;
        };
        (offset, dts) = (next.offset, next.pts_ms);
    }
    for pair in windows.concat().windows(2) {
        assert!(pair[0].0 < pair[1].0, "{pair:?}");
    }
    windows
}

#[test]
fn a_window_of_a_recording_with_no_missing_audio_holds_the_bytes_of_the_file() {
    // Short holes and late audio are no missing audio.
    let some: [fn(u32) -> bool; 3] = [
        |_| true,
        |at| at % 3000 > 100,
        |at| !(5_600..6_050).contains(&at) && at > 400,
    ];
    for has_audio in some {
        let (bytes, keyframes) = recording_with_audio_where(20, has_audio);
        let dir = TestDirectory::new();
        let source = write_file(&dir, &bytes);
        for (first, last) in [(0, 3), (3, 6), (6, 9), (9, 10)] {
            let (offset, dts) = keyframes[first];
            let head = source.head_bytes_at(offset).len();
            let (_, written) = window_from(&source, offset, dts, 6_000);
            let end = keyframes
                .get(last)
                .map_or(bytes.len(), |(end, _)| *end as usize);
            assert!(written[head..] == bytes[offset as usize..end], "{first}");
        }
    }
    // A file with video only, and one with another codec.
    let (video_only, _) = recording_with(false, |_, _| {});
    let mut other = FlvBuilder::new(true, true);
    other.avc_config(0, 0);
    for at in 0..200 {
        other.video(at * 40, at % 50 == 0, 0, 200);
        if at < 20 {
            other.tag(8, at * 40, &[0x2F, 0xFF, 0xFB, 0x90, 0x00]);
        }
    }
    for bytes in [video_only, other.finish()] {
        let dir = TestDirectory::new();
        let source = write_file(&dir, &bytes);
        let start = source.head().first_frame_offset as usize;
        let (_, written) = whole_window(&source);
        let head = source.head_bytes_at(start as u64).len();
        assert!(written[head..] == bytes[start..]);
    }
}

#[test]
fn two_windows_in_a_row_cover_a_hole_of_the_audio_at_each_place() {
    // The windows meet at the keyframe at 6000 ms.
    let holes = [
        (3_000, 9_000),
        (5_800, 9_000),
        (3_000, 6_300),
        (3_000, 6_000),
        (6_000, 9_000),
        (5_300, 6_700),
        (0, 7_000),
        (2_000, 90_000),
    ];
    for (from, to) in holes {
        let (bytes, _) = recording_with_audio_where(12, |at| !(from..to).contains(&at));
        let dir = TestDirectory::new();
        let source = write_file(&dir, &bytes);
        let windows = audio_of_windows(&source, 6_000);
        assert_eq!(windows.len(), 2);
        let covered = windows.concat();
        // The last picture starts at 11960 ms.
        assert_eq!(covered[0].0, 0, "{from} {to}");
        assert!(covered.last().is_some_and(|(last, _)| last + 21 > 11_960));
        for pair in covered.windows(2) {
            assert!(pair[1].0 - pair[0].0 <= 43, "{from} {to}: {pair:?}");
        }
        // The silence takes the place of no audio of the file.
        let real = covered
            .iter()
            .filter(|(_, silent)| !silent)
            .map(|(at, _)| *at);
        assert!(real.eq(audio_times(&bytes, 13)), "{from} {to}");
    }
}

#[test]
fn windows_in_a_row_keep_the_audio_that_lies_behind_its_video_in_the_file() {
    for late in [1_000, 5_500, 7_000, 9_500] {
        let (bytes, _) = recorded(60, late, |_| true, None);
        let dir = TestDirectory::new();
        let windows = audio_of_windows(&write_file(&dir, &bytes), 20_000);
        assert_eq!(windows.len(), 3);
        for (index, window) in windows.iter().enumerate() {
            let silent = window.iter().filter(|(_, silent)| *silent);
            // Only the start of the recording loses audio, and the end of the file has none left.
            let kept = match index {
                0 => silent.clone().all(|(at, _)| *at <= late - 5_000),
                1 => silent.clone().count() == 0,
                _ => silent.clone().all(|(at, _)| *at >= 60_000 - late - 21),
            };
            assert!(kept, "{late} {index}: {:?}", silent.collect::<Vec<_>>());
        }
    }
}

#[test]
fn a_configuration_keeps_the_order_of_late_audio_in_two_windows() {
    // The configuration lies in front of the keyframe at 12000 ms, or in the middle of a GOP.
    for at in [12_000, 13_000] {
        for late in [1_000, 7_000] {
            let config = Some((at, &OTHER_AAC[..]));
            // The audio goes on, or its last frames lie in front of the configuration.
            for audio_end in [99_000, i64::from(at) - late - 100] {
                let (bytes, _) = recorded(30, late, |time| i64::from(time) < audio_end, config);
                let dir = TestDirectory::new();
                let windows = audio_of_windows(&write_file(&dir, &bytes), 60_000);
                assert_eq!(windows.len(), 2, "{at} {late} {audio_end}");
                if audio_end == 99_000 && late == 1_000 {
                    assert!(windows[0].iter().all(|(_, silent)| !silent));
                }
            }
        }
    }
}

#[test]
fn a_hole_of_both_tracks_keeps_the_order_of_late_audio_in_two_windows() {
    // The window ends at the keyframe behind the hole, and the last second of the audio in front of
    // the hole lies behind that keyframe.
    let present = |at: u32| !(6_000..30_000).contains(&at);
    let mut builder = FlvBuilder::new(true, true);
    builder.avc_config(0, 0);
    builder.aac_config(0);
    let mut audio = (0..).map(|index: u32| (f64::from(index) * 1024.0 / 48.0).round() as u32);
    let mut audio = audio.by_ref().filter(|at| present(*at)).peekable();
    for (index, at) in (0..40_000)
        .step_by(40)
        .filter(|at| present(*at))
        .enumerate()
    {
        builder.video(at, index % 50 == 0, 0, 200);
        // 25 frames of 40 ms.
        let last = (index as u32).saturating_sub(25) * 40;
        let last = if last < 6_000 { last } else { last + 24_000 };
        while audio.peek().is_some_and(|time| *time < last) {
            builder.audio(audio.next().unwrap(), 60);
        }
    }
    let dir = TestDirectory::new();
    let windows = audio_of_windows(&write_file(&dir, &builder.finish()), 6_000);
    assert!(windows.len() > 1);
    let silent = |(at, silent): &&(i64, bool)| *silent && *at < 30_000;
    assert_eq!(windows.concat().iter().filter(silent).count(), 0);
}

#[test]
fn audio_that_lies_in_front_of_its_video_gets_no_silence_in_two_windows() {
    for early in [1_000, 6_000, 9_500] {
        let (bytes, _) = recorded(40, -early, |_| true, None);
        let dir = TestDirectory::new();
        let windows = audio_of_windows(&write_file(&dir, &bytes), 20_000);
        assert_eq!(windows.len(), 2);
        assert!(
            windows.concat().iter().all(|(_, silent)| !silent),
            "{early}"
        );
    }
}

#[test]
fn late_audio_that_comes_back_close_to_a_border_is_kept() {
    let (bytes, _) = recorded(80, 7_000, |at| !(45_000..58_240).contains(&at), None);
    let dir = TestDirectory::new();
    let windows = audio_of_windows(&write_file(&dir, &bytes), 20_000);
    assert_eq!(windows.len(), 4);
    // The start of the recording loses its first 2 s.
    let real = |frames: Vec<(i64, bool)>| {
        let kept = |(at, silent): &(i64, bool)| !silent && *at > 2_100;
        frames.into_iter().filter(kept).collect::<Vec<_>>()
    };
    assert_eq!(real(windows.concat()), real(audio_frames(&bytes, 13)));
}

#[test]
fn an_audio_configuration_behind_silence_alone_passes() {
    // AAC-LC at 48000 Hz: two channels with the mark of an extension that is not in use, and one
    // channel. No keyframe comes behind the configuration.
    let same: &[u8] = &[0xAF, 0, 0x11, 0x90, 0x56, 0xE5, 0x00];
    let mono: &[u8] = &[0xAF, 0, 0x11, 0x88];
    let dir = TestDirectory::new();
    for config in [same, mono] {
        let (bytes, _) = recorded(10, 0, |at| at > 9_100, Some((9_000, config)));
        let source = write_file(&dir, &bytes);
        let (outcome, written) = whole_window(&source);
        assert!(outcome.reached_end);
        assert_eq!(outcome.next, None);
        let head = source.head_bytes_at(source.head().first_frame_offset).len();
        assert_eq!(
            written_frames(&written, head).0,
            written_frames(&bytes, 13).0
        );
        let audio = audio_frames(&written, head);
        assert!(audio[0].1, "silence comes first");
        let real = audio
            .iter()
            .filter(|(_, silent)| !silent)
            .map(|(at, _)| *at);
        assert!(real.eq(audio_times(&bytes, 13)));
        // Behind real audio, it ends the window.
        let (bytes, _) = recorded(12, 0, |_| true, Some((9_000, config)));
        let (outcome, _) = whole_window(&write_file(&dir, &bytes));
        assert_eq!(outcome.next.map(|next| next.pts_ms), Some(10_000));
    }
}

/// A writer that cancels its window when it holds `at` bytes.
struct Canceling<'a> {
    bytes: Vec<u8>,
    at: usize,
    cancel: &'a AtomicBool,
}

impl Write for Canceling<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.bytes.extend_from_slice(bytes);
        if self.bytes.len() >= self.at {
            self.cancel.store(true, Ordering::SeqCst);
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_canceled_window_ends_with_no_silence() {
    let (bytes, _) = recording_with_audio_where(12, |_| false);
    let dir = TestDirectory::new();
    let source = write_file(&dir, &bytes);
    let start = source.head().first_frame_offset;
    let cancel = AtomicBool::new(false);
    let mut video = Canceling {
        bytes: Vec::new(),
        at: bytes.len() * 3 / 4,
        cancel: &cancel,
    };
    write_slice(
        &slice(&source, start, 0, 60_000),
        &mut video,
        None::<Vec<u8>>,
        &cancel,
        &AtomicBool::new(false),
    );
    let head = source.head_bytes_at(start).len();
    let (frames, audio) = (
        written_frames(&video.bytes, head).0,
        audio_times(&video.bytes, head),
    );
    // `written_frames` counts in steps of 33 ms.
    let last = i64::from(*frames.last().unwrap()) * 33;
    assert!((6_000..11_000).contains(&last), "{last}");
    assert!(audio
        .last()
        .is_some_and(|at| (last - 5_100..last - 4_900).contains(at)));
}

#[test]
fn the_pcm_process_gets_the_silence_too() {
    let (bytes, _) = recording_with_audio_where(12, |at| at < 5_000);
    let dir = TestDirectory::new();
    let source = write_file(&dir, &bytes);
    let start = source.head().first_frame_offset;
    let mut video = Vec::new();
    let mut pcm = Vec::new();
    write_slice(
        &slice(&source, start, 0, 60_000),
        &mut video,
        Some(&mut pcm),
        &AtomicBool::new(false),
        &AtomicBool::new(false),
    );
    let times = audio_times(&video, source.head_bytes_at(start).len());
    assert!(times.last().is_some_and(|last| *last > 11_900));
    assert_eq!(video, pcm);
}

#[test]
fn a_real_window_with_missing_audio_has_audio_for_its_whole_video() {
    let Some(ffmpeg) = ffmpeg() else {
        return;
    };
    let dir = TestDirectory::new();
    let sample = std::fs::read(sample_flv(&ffmpeg, &dir)).unwrap();
    for missing in [0..4_000, 4_000..60_000, 0..60_000] {
        // The sample without the audio frames of that time.
        let mut bytes = sample[..13].to_vec();
        let mut stream = TagStream::new(&sample[13..], 13);
        let mut buffer = Vec::new();
        while let Some(tag) = stream.next_tag(&mut buffer).unwrap() {
            let audio = tag.header.kind == TagKind::Audio && tag.role.is_frame();
            if !(audio && missing.contains(&tag.dts())) {
                bytes.extend_from_slice(&buffer);
            }
        }
        let source = write_file(&dir, &bytes);
        let handle = handle();
        let sink = Recorder::new();
        *sink.handle.lock().unwrap() = Some(handle.clone());
        start_flv_window(
            &ffmpeg,
            slice(&source, source.head().first_frame_offset, 0, 60_000),
            &flv_remux_arguments(AudioMode::Copy),
            None,
            handle,
            sink.clone(),
            Box::new(|| {}),
            Box::new(|| {}),
        )
        .unwrap();
        let end = sink.wait_end();
        assert_eq!(end.status, EndStatus::Complete, "{:?}", end.detail);
        let window = dir.path.join("window.mp4");
        std::fs::write(&window, &*sink.bytes.lock().unwrap()).unwrap();
        let decoded = command_without_console(&ffmpeg)
            .args(["-v", "error", "-i"])
            .arg(&window)
            .args(["-map", "0:a", "-ac", "1", "-f", "s16le", "-"])
            .output()
            .unwrap();
        assert!(
            decoded.stderr.is_empty(),
            "{:?}",
            String::from_utf8_lossy(&decoded.stderr)
        );
        let (pairs, _) = decoded.stdout.as_chunks::<2>();
        let samples: Vec<_> = pairs.iter().map(|pair| i16::from_le_bytes(*pair)).collect();
        let seconds = samples.len() as f64 / 48_000.0;
        assert!(
            (11.95..12.15).contains(&seconds),
            "{missing:?}: {seconds} s"
        );
        // The part in the middle of the hole is silent, and the rest has its tone.
        for second in [2, 8] {
            let part = &samples[second * 48_000..second * 48_000 + 24_000];
            let loud = part.iter().any(|sample| sample.unsigned_abs() > 1000);
            assert_eq!(
                loud,
                !missing.contains(&(second as i64 * 1000)),
                "{missing:?}"
            );
        }
    }
}

/// The data of a configuration of AAC at 44100 Hz, which differs from the one of
/// `FlvBuilder::aac_config` at 48000 Hz.
const OTHER_AAC: [u8; 4] = [0xAF, 0, 0x12, 0x10];

/// A recording of 120 frames, 33 ms apart, with a keyframe each 30 frames and, with `audio`, an
/// audio frame after each video frame. In front of frame 60, `reconnect` writes its tags. The
/// answer holds the bytes and the offset of each keyframe.
fn recording_with(audio: bool, reconnect: impl Fn(&mut FlvBuilder, u32)) -> (Vec<u8>, Vec<u64>) {
    let mut builder = FlvBuilder::new(audio, true);
    if audio {
        builder.aac_config(0);
    }
    builder.avc_config(0, 0);
    let mut keyframes = Vec::new();
    for frame in 0..120u32 {
        if frame == 60 {
            reconnect(&mut builder, frame * 33);
        }
        let offset = builder.video(frame * 33, frame % 30 == 0, 0, 500);
        if frame % 30 == 0 {
            keyframes.push(offset);
        }
        if audio {
            builder.audio(frame * 33 + 10, 100);
        }
    }
    (builder.finish(), keyframes)
}

/// A video-only recording of 120 frames with a configuration at frame 60 with `marker`, and
/// the offset of that configuration.
fn recording_with_a_config_at_frame_60(marker: u8) -> (Vec<u8>, u64) {
    let config = std::cell::Cell::new(0);
    let (bytes, _) = recording_with(false, |builder, at| {
        config.set(builder.avc_config(at, marker));
    });
    (bytes, config.get())
}

/// Write the window of `source` from its first frame, with no limit.
fn whole_window(source: &Arc<FlvSource>) -> (WriterOutcome, Vec<u8>) {
    window_from(source, source.head().first_frame_offset, 0, 600_000)
}

#[test]
fn the_writer_stops_writing_at_a_new_configuration_and_names_the_keyframe_after_it() {
    let dir = TestDirectory::new();
    let (bytes, config) = recording_with_a_config_at_frame_60(1);
    let source = write_file(&dir, &bytes);
    let start = source.head().first_frame_offset;
    let (outcome, video) = whole_window(&source);
    assert!(!outcome.reached_end);
    assert!(!outcome.non_monotonic);
    // The window holds the head and the tags up to the new configuration, and nothing after.
    let head = source.head_bytes_at(start);
    assert_eq!(&video[..head.len()], head.as_slice());
    assert_eq!(
        &video[head.len()..],
        &bytes[start as usize..config as usize]
    );
    // The next window starts at the keyframe after it, with a head that holds it.
    let next = outcome.next.unwrap();
    let keyframe = source.tag_at(next.offset).unwrap().unwrap();
    assert!(keyframe.is_keyframe());
    assert_eq!((keyframe.dts(), next.pts_ms), (60 * 33, 60 * 33));
    assert!(source.has_config_change());
    assert_ne!(source.window_head(next.offset, None).unwrap(), head);
}

#[test]
fn a_reconnect_that_changes_both_configurations_gives_the_next_window_both() {
    let dir = TestDirectory::new();
    let (bytes, keyframes) = recording_with(true, |builder, at| {
        builder.tag(8, at, &OTHER_AAC);
        builder.avc_config(at, 1);
    });
    let source = write_file(&dir, &bytes);
    let (outcome, _) = whole_window(&source);
    // The writer stops at the configuration of the audio, and it records the one of the
    // video on its way to the keyframe.
    let next = outcome.next.unwrap();
    assert_eq!(next.offset, keyframes[2]);
    let head = source.window_head(next.offset, None).unwrap();
    let configs = head_configs(&head);
    assert!(configs.contains(&(TagKind::Audio, OTHER_AAC.to_vec())));
    assert!(configs.contains(&(TagKind::Video, vec![0x17, 0, 0, 0, 0, 1, 0x64, 0, 1])));
}

#[test]
fn a_configuration_of_the_audio_after_the_keyframe_goes_into_the_head_of_its_window() {
    let dir = TestDirectory::new();
    // FFmpeg's flv muxer writes the new configuration of a stream in front of its next
    // packet, so the one of the audio can follow the keyframe.
    let (mut bytes, keyframes) = recording_with(true, |builder, at| {
        builder.avc_config(at, 1);
    });
    // Put the new configuration of the audio right after the keyframe at frame 60.
    let keyframe = keyframes[2] as usize;
    let after = keyframe + 11 + 500 + 4;
    let mut audio_config = FlvBuilder::new(false, false);
    audio_config.tag(8, 60 * 33, &OTHER_AAC);
    let tag = audio_config.finish()[13..].to_vec();
    bytes.splice(after..after, tag);
    let source = write_file(&dir, &bytes);
    let (outcome, _) = whole_window(&source);
    let next = outcome.next.unwrap();
    assert_eq!(next.offset, keyframes[2]);
    let head = source.window_head(next.offset, None).unwrap();
    assert!(head_configs(&head).contains(&(TagKind::Audio, OTHER_AAC.to_vec())));
}

#[test]
fn a_new_configuration_with_no_keyframe_after_it_reaches_the_end() {
    let dir = TestDirectory::new();
    let mut builder = FlvBuilder::new(false, true);
    builder.avc_config(0, 0);
    for frame in 0..120u32 {
        if frame == 100 {
            builder.avc_config(frame * 33, 1);
        }
        builder.video(frame * 33, frame % 30 == 0, 0, 500);
    }
    let source = write_file(&dir, &builder.finish());
    let (outcome, _) = whole_window(&source);
    assert!(outcome.reached_end);
    assert_eq!(outcome.next, None);
}

#[test]
fn a_restart_after_a_new_configuration_is_found() {
    let dir = TestDirectory::new();
    let mut builder = FlvBuilder::new(false, true);
    builder.avc_config(0, 0);
    for frame in 0..120u32 {
        // A reconnect writes a new configuration and starts its timestamps again.
        if frame == 60 {
            builder.avc_config(0, 1);
        }
        // The restart lies more than the 10 s of `DECREASE_LIMIT_MS` back.
        let dts = if frame < 60 {
            20_000 + frame * 33
        } else {
            (frame - 60) * 33
        };
        builder.video(dts, frame % 30 == 0, 0, 500);
    }
    let source = write_file(&dir, &builder.finish());
    let (outcome, _) = whole_window(&source);
    assert!(outcome.non_monotonic);
    assert!(source.non_monotonic());
    // The next window walks from the restart to the keyframe there.
    let next = outcome.next.unwrap();
    let keyframe = source
        .next_keyframe_from(next.offset, None)
        .unwrap()
        .unwrap();
    assert_eq!(keyframe.dts, 0);
}

#[test]
fn the_reader_waits_for_a_writer_that_reads_on_to_the_next_keyframe() {
    let (sender, receiver) = mpsc::channel();
    let draining = AtomicBool::new(true);
    let window = handle();
    thread::spawn(move || {
        thread::sleep(EXIT_WAIT + Duration::from_millis(200));
        let _ = sender.send(WriterOutcome {
            reached_end: true,
            ..WriterOutcome::default()
        });
    });
    let outcome = wait_for_writer(&receiver, &draining, &window).unwrap();
    assert!(outcome.reached_end);
}

#[test]
fn the_writer_passes_a_copy_of_the_configuration_of_its_head() {
    let dir = TestDirectory::new();
    let source = write_file(&dir, &recording_with_a_config_at_frame_60(0).0);
    let start = source.head().first_frame_offset;
    let outcome = write_slice(
        &slice(&source, start, 0, 600_000),
        Vec::new(),
        None::<Vec<u8>>,
        &AtomicBool::new(false),
        &AtomicBool::new(false),
    );
    assert!(outcome.reached_end);
    assert_eq!(outcome.next, None);
}

#[test]
fn the_configurations_of_a_head_are_its_tags_after_the_header() {
    let dir = TestDirectory::new();
    let source = write_file(&dir, &recording_with_a_config_at_frame_60(1).0);
    let head = source.head_bytes_at(source.head().first_frame_offset);
    let configs = head_configs(&head);
    assert_eq!(configs.len(), 1);
    assert_eq!(configs[0].0, TagKind::Video);
    assert!(head_configs(&head[..20]).is_empty());
    assert!(head_configs(&[]).is_empty());
}

#[test]
fn the_writer_stops_at_a_damaged_tag_and_a_truncated_end() {
    let recording =
        crate::flv::test_support::recording(&crate::flv::test_support::RecordingOptions::default());
    let start = recording.first_frame_offset;
    let damaged_at = recording.frames[100].0;
    let mut damaged = recording.bytes.clone();
    // A wrong stream id makes the tag header invalid.
    damaged[damaged_at as usize + 9] = 7;
    let dir = TestDirectory::new();
    let source = write_file(&dir, &damaged);
    let outcome = write_slice(
        &slice(&source, start, 0, 600_000),
        Vec::new(),
        None::<Vec<u8>>,
        &AtomicBool::new(false),
        &AtomicBool::new(false),
    );
    assert!(outcome.damaged);
    let after = recording
        .keyframes
        .iter()
        .find(|k| k.offset > damaged_at)
        .unwrap();
    let next = outcome.next.unwrap();
    let keyframe = source
        .next_keyframe_from(next.offset, None)
        .unwrap()
        .unwrap();
    assert_eq!(keyframe.offset, after.offset);

    let mut truncated = recording.bytes.clone();
    truncated.truncate(truncated.len() - 40);
    let other = TestDirectory::new();
    let source = write_file(&other, &truncated);
    let outcome = write_slice(
        &slice(&source, start, 0, 600_000),
        Vec::new(),
        None::<Vec<u8>>,
        &AtomicBool::new(false),
        &AtomicBool::new(false),
    );
    assert!(outcome.reached_end);
    assert!(!outcome.damaged);
}

#[test]
fn the_writer_reads_a_grown_file_as_the_file_cut_at_the_limit_of_its_source() {
    let recording =
        crate::flv::test_support::recording(&crate::flv::test_support::RecordingOptions::default());
    let start = recording.first_frame_offset;
    // Inside the last tag, as the size of a recording that a recorder still writes.
    let cut = recording.bytes.len() - 40;
    let write = |source: &Arc<FlvSource>| {
        let mut video = Vec::new();
        let outcome = write_slice(
            &slice(source, start, 0, 600_000),
            &mut video,
            None::<Vec<u8>>,
            &AtomicBool::new(false),
            &AtomicBool::new(false),
        );
        (outcome, video)
    };

    let dir = TestDirectory::new();
    let path = dir.path.join("growing.flv");
    std::fs::write(&path, &recording.bytes).unwrap();
    let grown = Arc::new(FlvSource::open_within(&path, cut as u64, None).unwrap());
    let (outcome, video) = write(&grown);

    let other = TestDirectory::new();
    let (cut_outcome, cut_video) = write(&write_file(&other, &recording.bytes[..cut]));

    assert!(outcome.reached_end);
    assert!(!outcome.damaged);
    assert_eq!(outcome, cut_outcome);
    assert_eq!(video, cut_video);
}

/// The data of the frame that a recording that was cut ends with: a NAL unit length of 202
/// and no unit after it.
const CUT_FRAME: [u8; 4] = [0, 0, 0, 0xCA];

/// A recording of 120 frames, 33 ms apart, whose NAL units carry a length of 4 bytes, with a
/// keyframe each 30 frames and an audio frame after each video frame. The frames in
/// `malformed` hold [`CUT_FRAME`]. With `config_at_50`, another configuration comes in front
/// of frame 50. The answer holds the bytes and the offset of each video frame.
fn checked_recording(malformed: &[u32], config_at_50: bool) -> (Vec<u8>, Vec<u64>) {
    let mut builder = FlvBuilder::new(true, true);
    builder.aac_config(0);
    builder.avcc_config(0, 4, 0);
    let mut frames = Vec::new();
    for frame in 0..120u32 {
        if config_at_50 && frame == 50 {
            builder.avcc_config(frame * 33, 4, 1);
        }
        let units = if malformed.contains(&frame) {
            CUT_FRAME.to_vec()
        } else {
            nal_chain(4, &[12, 300])
        };
        frames.push(builder.video_units(frame * 33, frame % 30 == 0, 0, &units));
        builder.audio(frame * 33 + 10, 100);
    }
    (builder.finish(), frames)
}

/// The video frames that `video` holds after its head of `head_len` bytes, as their index in
/// a recording of frames 33 ms apart, and the number of its audio frames.
fn written_frames(video: &[u8], head_len: usize) -> (Vec<u32>, usize) {
    let mut stream = TagStream::new(&video[head_len..], 0);
    let mut buffer = Vec::new();
    let mut frames = Vec::new();
    let mut audio = 0;
    while let Some(tag) = stream.next_tag(&mut buffer).unwrap() {
        if tag.header.kind == TagKind::Video && tag.role.is_frame() {
            frames.push(u32::try_from(tag.dts()).unwrap() / 33);
        } else if tag.header.kind == TagKind::Audio && tag.role.is_frame() {
            audio += 1;
        }
    }
    (frames, audio)
}

#[test]
fn the_writer_leaves_out_the_video_from_a_cut_frame_up_to_the_next_keyframe() {
    let dir = TestDirectory::new();
    let source = write_file(&dir, &checked_recording(&[40], false).0);
    let start = source.head().first_frame_offset;
    let mut video = Vec::new();
    let mut pcm = Vec::new();
    let outcome = write_slice(
        &slice(&source, start, 0, 600_000),
        &mut video,
        Some(&mut pcm),
        &AtomicBool::new(false),
        &AtomicBool::new(false),
    );
    assert!(outcome.reached_end);
    assert_eq!(outcome.next, None);
    let (frames, audio) = written_frames(&video, source.head_bytes_at(start).len());
    assert_eq!(frames, (0..40).chain(60..120).collect::<Vec<_>>());
    assert_eq!(audio, 120);
    // The PCM process takes the same bytes, so its audio goes on through the stretch.
    assert_eq!(video, pcm);
}

#[test]
fn video_left_out_does_not_count_toward_the_byte_limit() {
    let dir = TestDirectory::new();
    let (bytes, offsets) = checked_recording(&[40], false);
    let source = write_file(&dir, &bytes);
    let start = source.head().first_frame_offset;
    // Counted with frames 40 to 59, the bytes in front of keyframe 90 would reach the limit.
    let outcome = write_slice(
        &FlvSlice {
            limit_bytes: offsets[90] - start - 1,
            ..slice(&source, start, 0, 600_000)
        },
        Vec::new(),
        None::<Vec<u8>>,
        &AtomicBool::new(false),
        &AtomicBool::new(false),
    );
    assert!(outcome.reached_end);
    assert_eq!(outcome.next, None);
}

#[test]
fn a_cut_last_frame_leaves_the_rest_of_the_window_whole() {
    // A recording that was cut: only its last frame goes, and the audio after it stays.
    let dir = TestDirectory::new();
    let source = write_file(&dir, &checked_recording(&[119], false).0);
    let start = source.head().first_frame_offset;
    let (outcome, video) = whole_window(&source);
    assert!(outcome.reached_end);
    assert_eq!(outcome.next, None);
    let (frames, audio) = written_frames(&video, source.head_bytes_at(start).len());
    assert_eq!(frames, (0..119).collect::<Vec<_>>());
    assert_eq!(audio, 120);
}

#[test]
fn a_window_whose_start_keyframe_is_cut_starts_its_video_at_the_next_keyframe() {
    let dir = TestDirectory::new();
    let (bytes, offsets) = checked_recording(&[30], false);
    let source = write_file(&dir, &bytes);
    let (outcome, video) = window_from(&source, offsets[30], 30 * 33, 600_000);
    assert!(outcome.reached_end);
    let (frames, audio) = written_frames(&video, source.head_bytes_at(offsets[30]).len());
    assert_eq!(frames, (60..120).collect::<Vec<_>>());
    assert_eq!(audio, 90);
}

#[test]
fn a_window_ends_neither_at_a_cut_keyframe_nor_at_the_keyframe_after_a_cut() {
    // The time limit of 900 ms lies at keyframe 30.
    let dir = TestDirectory::new();
    let (bytes, offsets) = checked_recording(&[30], false);
    let source = write_file(&dir, &bytes);
    let start = source.head().first_frame_offset;
    let (outcome, _) = window_from(&source, start, 0, 900);
    assert_eq!(outcome.next.map(|next| next.offset), Some(offsets[90]));

    let other = TestDirectory::new();
    let (bytes, offsets) = checked_recording(&[20], false);
    let source = write_file(&other, &bytes);
    let start = source.head().first_frame_offset;
    let (outcome, _) = window_from(&source, start, 0, 900);
    assert_eq!(outcome.next.map(|next| next.offset), Some(offsets[60]));
}

#[test]
fn a_new_configuration_after_a_cut_frame_still_ends_the_window_at_the_next_keyframe() {
    let dir = TestDirectory::new();
    let (bytes, offsets) = checked_recording(&[40], true);
    let source = write_file(&dir, &bytes);
    let (outcome, _) = whole_window(&source);
    assert_eq!(outcome.next.map(|next| next.offset), Some(offsets[60]));
    assert!(source.has_config_change());

    // The window after a new configuration checks with its own head, so the read on after
    // the configuration ends at a cut keyframe too.
    let other = TestDirectory::new();
    let (bytes, offsets) = checked_recording(&[40, 60], true);
    let source = write_file(&other, &bytes);
    let (outcome, _) = whole_window(&source);
    assert_eq!(outcome.next.map(|next| next.offset), Some(offsets[60]));
}

#[test]
fn the_frames_of_a_real_encoder_split_into_nal_units() {
    let Some(ffmpeg) = ffmpeg() else {
        return;
    };
    let dir = TestDirectory::new();
    let path = sample_flv(&ffmpeg, &dir);
    let source = Arc::new(FlvSource::open(&path, None).unwrap());
    let start = source.head().first_frame_offset;
    let head = source.head_bytes_at(start);
    let (_, config) = head_configs(&head)
        .into_iter()
        .find(|(kind, _)| *kind == TagKind::Video)
        .unwrap();
    assert_eq!(nal_length_size(&config), Some(4));
    let (outcome, video) = window_from(&source, start, 0, 600_000);
    assert!(outcome.reached_end);
    // Every frame passed the check, so the window holds every byte of the file.
    let len = std::fs::metadata(&path).unwrap().len() as usize;
    assert_eq!(video.len(), head.len() + len - start as usize);
}

#[test]
fn a_scan_for_configurations_skips_what_a_window_read() {
    let recording =
        crate::flv::test_support::recording(&crate::flv::test_support::RecordingOptions::default());
    let dir = TestDirectory::new();
    let source = write_file(&dir, &recording.bytes);
    let (outcome, _) = whole_window(&source);
    assert!(outcome.reached_end);
    let last = recording.keyframes.last().unwrap();
    let nothing = crate::flv::ConfigScan {
        found: 0,
        bytes_read: 0,
        unread: None,
    };
    assert_eq!(source.rescan_configs(last.offset, None).unwrap(), nothing);

    // A window that read on past a new configuration recorded it and the tags up to the next
    // keyframe, so the scan in front of that keyframe reads nothing either.
    let other = TestDirectory::new();
    let (bytes, config) = recording_with_a_config_at_frame_60(1);
    let source = write_file(&other, &bytes);
    let (outcome, _) = whole_window(&source);
    let next = outcome.next.unwrap();
    assert_eq!(source.rescan_configs(next.offset, None).unwrap(), nothing);
    assert_eq!(source.configs_at(next.offset)[0].offset, config);
}
