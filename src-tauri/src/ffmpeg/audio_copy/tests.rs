use super::*;
use crate::commands::export::tests::{
    real_tools, sample_probe, sample_probe_with_a_missed_audio_start,
};
use crate::ffmpeg::probe_media;
use crate::ffmpeg::waveform::registry::WaveformJobs;
use crate::flv::test_support::{FlvBuilder, TestDirectory};
use crate::time::Rational;
use std::cell::RefCell;

fn audio(index: u32) -> AudioProbe {
    AudioProbe {
        index,
        codec: Some("aac".to_owned()),
        sample_rate: Some(48_000),
        channels: Some(2),
        channel_layout: Some("stereo".to_owned()),
        start_time: Rational::new(1, 2),
        time_base: Rational::new(1, 48_000),
        ..sample_probe_with_a_missed_audio_start().audio.unwrap()
    }
}

/// A probe of a file of the container `format` with the audio streams `streams`. The first one is the
/// stream of the job.
fn probe_of(format: &[&str], streams: &[AudioProbe]) -> MediaProbe {
    MediaProbe {
        format_names: format.iter().map(|&name| name.to_owned()).collect(),
        audio: streams.first().cloned(),
        audio_stream_probes: streams.to_vec(),
        ..sample_probe()
    }
}

#[test]
fn only_a_measured_container_and_codec_has_a_form() {
    let timed = |format: &[&str], codec: &str, units: i64| {
        let mut stream = audio(1);
        stream.codec = Some(codec.to_owned());
        stream.time_base = Rational::new(1, units);
        form_of(&probe_of(format, &[stream])).map(|form| match form {
            Form::Flv => "flv",
            Form::Ffmpeg { muxer, .. } => muxer,
        })
    };
    let form = |format: &[&str], codec: &str| timed(format, codec, 1_000);
    let mp4 = ["mov", "mp4", "m4a", "3gp", "3g2", "mj2"];
    let matroska = ["matroska", "webm"];
    assert_eq!(form(&["flv"], "aac"), Some("flv"));
    assert_eq!(form(&["mpegts"], "aac"), Some("mpegts"));
    assert_eq!(form(&["mpegts"], "aac_latm"), None);
    assert_eq!(form(&["mpegts"], "pcm_bluray"), None);
    assert_eq!(form(&mp4, "aac"), Some("mov"));
    assert_eq!(form(&mp4, "pcm_s24le"), Some("mov"));
    assert_eq!(form(&mp4, "flac"), Some("mp4"));
    // The copy would have more samples in its last frame.
    for codec in ["ac3", "eac3", "opus", "dts"] {
        assert_eq!(form(&mp4, codec), None, "{codec}");
    }
    assert_eq!(form(&matroska, "vorbis"), Some("matroska"));
    assert_eq!(form(&matroska, "truehd"), None);
    assert_eq!(form(&["avi"], "mp3"), None);
    // The copy would have other times. The audio has 48000 samples in a second.
    assert_eq!(timed(&mp4, "aac", 48_000), Some("mov"));
    assert_eq!(timed(&mp4, "aac", 90_000), None);
    assert_eq!(timed(&matroska, "aac", 2_000), None);
}

#[test]
fn a_source_with_no_audio_to_copy_is_left_out() {
    let source = probe_of(&["mov"], &[audio(1)]);
    assert!(can_copy(&source));
    assert!(!can_copy(&MediaProbe {
        audio_only: true,
        ..source.clone()
    }));
    assert!(!can_copy(&MediaProbe {
        audio: None,
        ..source.clone()
    }));
    let with = |change: fn(&mut AudioProbe)| {
        let mut stream = audio(1);
        change(&mut stream);
        can_copy(&probe_of(&["mov"], &[stream]))
    };
    assert!(!with(|stream| stream.holds_no_packets = true));
    assert!(!with(|stream| stream.sample_rate = None));
    assert!(!with(|stream| stream.codec = None));
}

#[test]
fn the_probe_of_a_copy_has_the_audio_of_the_copy_and_the_video_of_the_source() {
    let source = probe_of(&["mov"], &[audio(2)]);
    let mut copy = probe_of(&["mov"], &[audio(0)]);
    copy.video_time_base = Rational::new(1, 48_000).unwrap();
    copy.format_start_time = Rational::new(1, 2);
    let probe = probe_of_copy(&source, copy).unwrap();
    assert_eq!(probe.audio.as_ref().unwrap().index, 0);
    assert_eq!(probe.format_start_time, Rational::new(1, 2));
    assert_eq!(probe.video_time_base, source.video_time_base);
    // The copy of an FLV has each stream of the source, and the job reads the one in the same place.
    let source = MediaProbe {
        audio: Some(audio(3)),
        ..probe_of(&["flv"], &[audio(1), audio(3)])
    };
    let copy = probe_of(&["flv"], &[audio(0), audio(1)]);
    let probe = probe_of_copy(&source, copy).unwrap();
    assert_eq!(probe.audio.unwrap().index, 1);
}

#[test]
fn a_copy_with_other_audio_is_refused() {
    let source = probe_of(&["mov"], &[audio(1)]);
    let with = |change: fn(&mut AudioProbe)| {
        let mut stream = audio(0);
        change(&mut stream);
        probe_of_copy(&source, probe_of(&["mov"], &[stream])).is_ok()
    };
    assert!(with(|_| {}));
    assert!(!with(|stream| stream.start_time = Rational::new(501, 1000)));
    assert!(!with(|stream| stream.start_time = None));
    assert!(!with(|stream| stream.codec = Some("mp3".to_owned())));
    assert!(!with(|stream| stream.sample_rate = Some(44_100)));
    assert!(!with(|stream| stream.channels = Some(1)));
    assert!(!with(|stream| stream.channel_layout = None));
    let two = probe_of(&["mov"], &[audio(0), audio(1)]);
    assert!(probe_of_copy(&source, two).is_err());
    let none = probe_of(&["mov"], &[]);
    assert!(probe_of_copy(&source, none).is_err());
}

#[test]
fn a_line_of_ffmpeg_refuses_the_copy_only_for_a_changed_time_or_an_error() {
    for line in [
        "[mpegts @ 0x1] [warning] Non-monotonic DTS; previous: 20, current: 10; changing to 21.",
        "[mov @ 0x1] [warning] Non-monotonous DTS in output stream 0:0",
        "[matroska,webm @ 0x1] [error] 0x00 at pos 9 (0x9) invalid as first byte of an EBML number",
        "[out#0/mov @ 0x1] [fatal] Error writing trailer: No space left on device",
    ] {
        assert_eq!(refusal_of(&format!("{line}\n")), Some(line));
    }
    for line in [
        "[mpegts @ 0x1] [warning] frame size not set",
        "[in#0/matroska,webm @ 0x1] [error] File ended prematurely",
        "",
    ] {
        assert_eq!(refusal_of(line), None, "{line}");
    }
}

#[test]
fn the_time_of_a_progress_line_is_in_microseconds_with_both_keys() {
    assert_eq!(progress_time("out_time_us=1500000\n"), Some(1_500_000));
    assert_eq!(progress_time("out_time_ms=1500000\n"), Some(1_500_000));
    for line in [
        "out_time_us=N/A",
        "out_time_us=-21333",
        "total_size=9",
        "progress=end",
    ] {
        assert_eq!(progress_time(line), None, "{line}");
    }
}

#[test]
fn each_line_reads_a_long_line_in_parts_and_goes_to_the_end() {
    let long = "a".repeat(2 * MOST_LINE_BYTES as usize + 10);
    let mut lengths = Vec::new();
    let read = each_line(format!("one\n{long}\ntwo").as_bytes(), |line| {
        lengths.push(line.len());
    });
    assert!(read.is_ok());
    let most = MOST_LINE_BYTES as usize;
    assert_eq!(lengths, [4, most, most, 11, 3]);
}

/// Copies the file `source` with [`copy_flv`], and gives the answer, the copy and the parts of the
/// progress.
fn flv_copy(
    directory: &TestDirectory,
    source: &[u8],
    size: Option<u64>,
    cancel: bool,
) -> (Result<(), CopyFailure>, Vec<u8>, Vec<f64>) {
    let path = directory.path.join("source.flv");
    fs::write(&path, source).unwrap();
    let target = directory.path.join("copy.flv");
    let parts = RefCell::new(Vec::new());
    let answer = copy_flv(
        &CopyRequest {
            ffmpeg: Path::new("unused"),
            ffprobe: Path::new("unused"),
            source: &path,
            probe: &probe_of(&["flv"], &[audio(1)]),
            size,
            target: &directory.path.join("copy"),
            idle_limit: Duration::from_secs(30),
            time_limit: Duration::from_secs(60),
            started: Instant::now(),
            cancel: &AtomicBool::new(cancel),
            reached: &|reached| match reached {
                Reached::Bytes(part) => parts.borrow_mut().push(part),
                Reached::Time(_) => panic!("no FFmpeg runs"),
            },
        },
        &target,
    );
    let copy = fs::read(&target).unwrap_or_default();
    (answer, copy, parts.into_inner())
}

/// An FLV with video, script data and audio, and the FLV of its audio tags alone.
fn mixed_flv(tags: u32, picture: usize) -> (Vec<u8>, Vec<u8>) {
    let mut whole = FlvBuilder::new(true, true);
    let mut sound = FlvBuilder::new(true, false);
    whole.metadata_with_index(3);
    whole.avc_config(0, 1);
    for builder in [&mut whole, &mut sound] {
        builder.aac_config(0);
    }
    for index in 0..tags {
        whole.video(index * 40, index == 0, 0, picture);
        // The data differ between two tags, and are the same in both files.
        let data: Vec<u8> = [0xAF, 1]
            .into_iter()
            .chain((0..50).map(|byte| (byte * 7 + index) as u8))
            .collect();
        for builder in [&mut whole, &mut sound] {
            builder.tag(8, index * 40 + 5, &data);
        }
    }
    (whole.finish(), sound.finish())
}

#[test]
fn the_copy_of_an_flv_has_each_audio_tag_unchanged_and_nothing_else() {
    let directory = TestDirectory::new();
    let (whole, sound) = mixed_flv(30, 100_000);
    let (answer, copy, parts) = flv_copy(&directory, &whole, None, false);
    assert!(answer.is_ok(), "{answer:?}");
    assert!(copy == sound);
    // One report for each MiB.
    assert_eq!(parts.len(), whole.len() / FLV_READ_BYTES);
    assert!(parts.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(parts.iter().all(|&part| 0.0 < part && part <= 1.0));
}

#[test]
fn the_copy_of_an_flv_stops_at_the_size_of_the_revision_and_at_a_cut_last_tag() {
    let directory = TestDirectory::new();
    let (whole, sound) = mixed_flv(4, 100);
    let (longer, _) = mixed_flv(9, 100);
    // The recorder went on behind the revision.
    let size = whole.len() as u64;
    let (answer, copy, _) = flv_copy(&directory, &longer, Some(size), false);
    assert!(answer.is_ok(), "{answer:?}");
    assert!(copy == sound);
    // The last audio tag has 63 bytes and the 4 bytes of its size behind it.
    let (answer, copy, _) = flv_copy(&directory, &whole[..whole.len() - 10], None, false);
    assert!(answer.is_ok(), "{answer:?}");
    assert!(copy == sound[..sound.len() - 67]);
}

#[test]
fn a_damaged_tag_a_file_of_another_kind_and_a_cancel_end_the_copy_of_an_flv() {
    let directory = TestDirectory::new();
    let (mut whole, _) = mixed_flv(4, 100);
    let refused = |bytes: &[u8]| {
        let (answer, ..) = flv_copy(&directory, bytes, None, false);
        matches!(answer, Err(CopyFailure::Refused(_)))
    };
    assert!(refused(b"no FLV, but long enough for a header"));
    assert!(refused(b""));
    let (answer, ..) = flv_copy(&directory, &whole, None, true);
    assert!(matches!(answer, Err(CopyFailure::Canceled)), "{answer:?}");
    // The size behind the first tag does not match the tag.
    let first = 13 + 11 + u32::from_be_bytes([0, whole[14], whole[15], whole[16]]) as usize;
    whole[first + 3] ^= 0xFF;
    assert!(refused(&whole));
}

fn run(program: &Path, arguments: &[&str]) -> Vec<u8> {
    let output = command_without_console(program)
        .args(arguments)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{arguments:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

/// Write 3 s of video with a tone in the codec `codec`. The tone ends inside a frame. The container comes
/// from the extension of `path`.
fn write_media(ffmpeg: &Path, path: &Path, codec: &[&str]) {
    let input = [
        "-v",
        "error",
        "-y",
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=160x90:rate=25:duration=3",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:sample_rate=48000:duration=2.963",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-pix_fmt",
        "yuv420p",
        "-ac",
        "2",
        "-c:a",
    ];
    run(ffmpeg, &[&input, codec, &[text(path)]].concat());
}

/// The time in samples, the length and the MD5 of the samples of each decoded frame of the audio stream
/// `stream`.
fn frames(ffmpeg: &Path, path: &Path, stream: u32) -> Vec<String> {
    let map = format!("0:{stream}");
    let output = run(
        ffmpeg,
        &[
            "-v",
            "error",
            "-copyts",
            "-i",
            text(path),
            "-map",
            &map,
            "-f",
            "framemd5",
            "-",
        ],
    );
    let output = String::from_utf8(output).unwrap();
    assert!(
        output.contains("#tb 0: 1/48000") || output.contains("#tb 0: 1/44100"),
        "{output}"
    );
    let lines = output.lines().filter(|line| !line.starts_with('#'));
    lines.map(str::to_owned).collect()
}

/// The facts of each frame that the check of the audio reads (the probe's `FrameLine`): its time,
/// whether it has a position, and its samples. A frame with a time and no position has a time
/// that FFmpeg calculated.
fn checked_frames(ffprobe: &Path, path: &Path, stream: u32) -> Vec<(String, bool, String)> {
    let stream = stream.to_string();
    let output = run(
        ffprobe,
        &[
            "-v",
            "error",
            "-select_streams",
            &stream,
            "-show_entries",
            "frame=pts_time,pkt_pos,nb_samples",
            "-of",
            "csv=p=0",
            "-i",
            text(path),
        ],
    );
    let output = String::from_utf8(output).unwrap();
    let lines = output.lines().filter(|line| !line.is_empty());
    lines
        .map(|line| {
            let fields: Vec<&str> = line.split(',').collect();
            (
                fields[0].to_owned(),
                fields[1] != "N/A",
                fields[2].to_owned(),
            )
        })
        .collect()
}

/// Copies `source` into `directory` with the installed tools.
fn real_copy(
    tools: &(PathBuf, PathBuf),
    directory: &TestDirectory,
    source: &Path,
    cancel: &AtomicBool,
) -> (MediaProbe, Result<AudioCopy, CopyFailure>) {
    let probe = probe_media(&tools.1, source).unwrap();
    assert!(can_copy(&probe), "{source:?}");
    let handle = WaveformJobs::default().begin(1).unwrap();
    let answer = copy_audio(
        &CopyRequest {
            ffmpeg: &tools.0,
            ffprobe: &tools.1,
            source,
            probe: &probe,
            size: None,
            target: &directory.path.join("copy"),
            idle_limit: Duration::from_secs(30),
            time_limit: Duration::from_secs(60),
            started: Instant::now(),
            cancel,
            reached: &|_| {},
        },
        &handle,
    );
    assert_eq!(handle.adopted(), 0);
    (probe, answer)
}

/// The names of the files whose name starts with "copy".
fn copies(directory: &TestDirectory) -> Vec<String> {
    let entries = fs::read_dir(&directory.path).unwrap();
    entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with("copy"))
        .collect()
}

#[test]
fn a_real_copy_decodes_to_the_frames_of_the_source_in_each_container() {
    let Some(tools) = real_tools() else { return };
    let directory = TestDirectory::new();
    for (name, codec, copied) in [
        ("aac.mp4", &["aac"][..], "copy.mov"),
        ("s16.mov", &["pcm_s16le"], "copy.mov"),
        ("flac.mp4", &["flac", "-strict", "-2"], "copy.mp4"),
        ("alac.mov", &["alac"], "copy.mov"),
        ("aac.mkv", &["aac"], "copy.mka"),
        ("flac.mkv", &["flac"], "copy.mka"),
        ("ac3.mkv", &["ac3"], "copy.mka"),
        ("aac.ts", &["aac"], "copy.ts"),
        ("mp2.ts", &["mp2"], "copy.ts"),
        ("ac3.ts", &["ac3"], "copy.ts"),
        ("aac.flv", &["aac"], "copy.flv"),
        ("mp3.flv", &["libmp3lame", "-ar", "44100"], "copy.flv"),
    ] {
        let source = directory.path.join(name);
        write_media(&tools.0, &source, codec);
        let (probe, answer) = real_copy(&tools, &directory, &source, &AtomicBool::new(false));
        let copy = answer.unwrap_or_else(|failure| panic!("{name}: {failure:?}"));
        assert_eq!(copies(&directory), [copied], "{name}");
        let (from, to) = (probe.audio.unwrap().index, copy.probe.audio.unwrap().index);
        let wanted = frames(&tools.0, &source, from);
        assert!(wanted.len() > 30, "{name}");
        assert_eq!(wanted, frames(&tools.0, &copy.path, to), "{name}");
        let wanted = checked_frames(&tools.1, &source, from);
        // A packet of an MPEG-TS holds many frames.
        let is_ts = name.ends_with(".ts");
        assert_eq!(wanted.iter().any(|frame| !frame.1), is_ts, "{name}");
        assert_eq!(wanted, checked_frames(&tools.1, &copy.path, to), "{name}");
        fs::remove_file(&copy.path).unwrap();
    }
}

#[test]
fn a_real_copy_is_refused_when_the_times_go_back_and_leaves_no_file() {
    let Some(tools) = real_tools() else { return };
    let directory = TestDirectory::new();
    let part = directory.path.join("part.ts");
    write_media(&tools.0, &part, &["aac"]);
    let source = directory.path.join("restart.ts");
    let bytes = fs::read(&part).unwrap();
    fs::write(&source, [&bytes[..], &bytes[..]].concat()).unwrap();
    let (_, answer) = real_copy(&tools, &directory, &source, &AtomicBool::new(false));
    let Err(CopyFailure::Refused(reason)) = answer else {
        panic!("{answer:?}")
    };
    assert!(reason.contains("on-monoton"), "{reason}");
    assert_eq!(copies(&directory), Vec::<String>::new());
}

#[test]
fn a_real_copy_is_refused_when_one_packet_has_no_time() {
    let Some(tools) = real_tools() else { return };
    let directory = TestDirectory::new();
    let source = directory.path.join("source.ts");
    // The audio starts at 0, so a muxer that moves the first time to 0 would give the right start.
    let zero = ["mp2", "-muxdelay", "0", "-muxpreload", "0"];
    // The audio starts at -14.5 s, in some long packets. The muxer adds the delay two times.
    let negative = [
        &zero[..],
        &["-avoid_negative_ts", "disabled"],
        &["-output_ts_offset", "-54.5", "-max_delay", "20000000"],
        &["-pes_payload_size", "20000"],
    ]
    .concat();
    // With no packet in front of it, FFmpeg writes no message.
    for (codec, start, place, wanted) in [
        (&zero[..], 0.0, 0.0, "the copy starts at"),
        (&zero, 0.0, 0.5, "on-monoton"),
        (&negative, -14.5, 1.0, "on-monoton"),
    ] {
        write_media(&tools.0, &source, codec);
        let probe = probe_media(&tools.1, &source).unwrap();
        let found = probe.audio.unwrap().start_time.unwrap().to_f64();
        let most = if start == 0.0 { 0.0 } else { 0.1 };
        assert!((found - start).abs() <= most, "{found}");
        let mut bytes = fs::read(&source).unwrap();
        // The first packets of the PES packets of the audio, which has the PID 0x101.
        let starts: Vec<usize> = (0..bytes.len())
            .step_by(188)
            .filter(|&at| bytes[at + 1] & 0x5F == 0x41 && bytes[at + 2] == 1)
            .collect();
        let at = starts[((starts.len() - 1) as f64 * place) as usize];
        let adaptation = if bytes[at + 3] & 0x20 == 0 {
            0
        } else {
            1 + usize::from(bytes[at + 4])
        };
        let pes = at + 4 + adaptation;
        assert_eq!(bytes[pes..pes + 3], [0, 0, 1]);
        // Clear the flags that tell that the header has a time.
        assert_eq!(bytes[pes + 7] & 0xC0, 0x80);
        bytes[pes + 7] &= 0x3F;
        fs::write(&source, bytes).unwrap();
        let (_, answer) = real_copy(&tools, &directory, &source, &AtomicBool::new(false));
        let Err(CopyFailure::Refused(reason)) = answer else {
            panic!("{answer:?}")
        };
        assert!(reason.contains(wanted), "{reason}");
        assert_eq!(copies(&directory), Vec::<String>::new());
    }
}

#[test]
fn a_real_copy_takes_a_matroska_file_that_ends_early() {
    let Some(tools) = real_tools() else { return };
    let directory = TestDirectory::new();
    let whole = directory.path.join("whole.mkv");
    write_media(&tools.0, &whole, &["aac"]);
    let source = directory.path.join("cut.mkv");
    let bytes = fs::read(&whole).unwrap();
    fs::write(&source, &bytes[..bytes.len() * 2 / 3]).unwrap();
    let (_, answer) = real_copy(&tools, &directory, &source, &AtomicBool::new(false));
    let copy = answer.unwrap();
    let audio = |path: &Path, stream| frames(&tools.0, path, stream).len();
    assert_eq!(audio(&source, 1), audio(&copy.path, 0));
}

#[test]
fn a_cancel_ends_a_real_copy_as_canceled_and_leaves_no_file() {
    let Some(tools) = real_tools() else { return };
    let directory = TestDirectory::new();
    for name in ["source.mp4", "source.flv"] {
        let source = directory.path.join(name);
        write_media(&tools.0, &source, &["aac"]);
        let (_, answer) = real_copy(&tools, &directory, &source, &AtomicBool::new(true));
        assert!(matches!(answer, Err(CopyFailure::Canceled)), "{answer:?}");
        assert_eq!(copies(&directory), Vec::<String>::new());
    }
}

/// A script that takes the arguments of FFmpeg and runs `body` with the path of the copy in `$copy`.
#[cfg(unix)]
fn fake_ffmpeg(directory: &TestDirectory, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = directory.path.join("fake-ffmpeg");
    let script = format!("#!/bin/sh\nfor copy in \"$@\"; do :; done\n{body}\n");
    fs::write(&path, script).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// The most time of a script ([`CopyRequest::time_limit`]).
#[cfg(unix)]
const SCRIPT_TIME: Duration = Duration::from_secs(4);

/// Runs [`copy_audio`] for a Matroska source with a script in the place of FFmpeg and with no ffprobe. The
/// answer has the reason of the refusal, or `None` after a cancel.
#[cfg(unix)]
fn scripted(
    body: &str,
    idle_limit: Duration,
    handle: &JobHandle,
) -> (Option<String>, Vec<u64>, Duration) {
    scripted_in(
        &TestDirectory::new(),
        body,
        idle_limit,
        handle,
        Duration::ZERO,
    )
}

/// [`scripted`] with the script and the copy in `directory`. The caller used the time `before` already.
#[cfg(unix)]
fn scripted_in(
    directory: &TestDirectory,
    body: &str,
    idle_limit: Duration,
    handle: &JobHandle,
    before: Duration,
) -> (Option<String>, Vec<u64>, Duration) {
    let mut stream = audio(1);
    stream.time_base = Rational::new(1, 1_000);
    let times = RefCell::new(Vec::new());
    let started = Instant::now();
    let answer = copy_audio(
        &CopyRequest {
            ffmpeg: &fake_ffmpeg(directory, body),
            ffprobe: &directory.path.join("no-ffprobe"),
            source: Path::new("source.mkv"),
            probe: &probe_of(&["matroska"], &[stream]),
            size: None,
            target: &directory.path.join("copy"),
            idle_limit,
            time_limit: SCRIPT_TIME,
            started: started.checked_sub(before).unwrap(),
            cancel: &AtomicBool::new(false),
            reached: &|reached| match reached {
                Reached::Time(time) => times.borrow_mut().push(time),
                Reached::Bytes(_) => panic!("FFmpeg gives a time"),
            },
        },
        handle,
    );
    let time = started.elapsed();
    assert_eq!(handle.adopted(), 0);
    assert_eq!(copies(directory), Vec::<String>::new());
    let reason = match answer {
        Err(CopyFailure::Refused(reason)) => Some(reason),
        Err(CopyFailure::Canceled) => None,
        Ok(copy) => panic!("no ffprobe read {copy:?}"),
    };
    (reason, times.into_inner(), time)
}

/// [`scripted`] in a job that nothing cancels: the reason, the reports and the time.
#[cfg(unix)]
fn refusal(body: &str, idle_limit: Duration) -> (String, Vec<u64>, Duration) {
    let handle = WaveformJobs::default().begin(1).unwrap();
    let (reason, times, time) = scripted(body, idle_limit, &handle);
    (reason.expect("no cancel"), times, time)
}

#[cfg(unix)]
#[test]
fn the_time_limit_of_a_copy_starts_again_with_each_progress() {
    // Four steps of 0.4 s are longer than the limit of 1 s, and no pause between them is.
    let (reason, times, _) = refusal(
        ": > \"$copy\"; for time in 1 2 3 4; do echo out_time_us=$time; sleep 0.4; done",
        Duration::from_secs(1),
    );
    // The copy itself worked.
    assert!(reason.contains("the copy cannot be read"), "{reason}");
    assert_eq!(times, [1, 2, 3, 4]);
    let (reason, _, time) = refusal("exec sleep 30", Duration::from_millis(300));
    assert!(reason.contains("too long"), "{reason}");
    assert!(time < Duration::from_secs(10), "{time:?}");
}

#[cfg(unix)]
#[test]
fn a_copy_that_always_gets_further_ends_at_its_time_limit() {
    let body = "time=0; while :; do time=$((time + 1)); echo out_time_us=$time; sleep 0.1; done";
    let (reason, times, time) = refusal(body, Duration::from_secs(2));
    assert_eq!(reason, TOO_SLOW);
    assert!(times.len() > 5, "{times:?}");
    assert!(time >= SCRIPT_TIME, "{time:?}");
}

#[cfg(unix)]
#[test]
fn both_limits_of_a_copy_count_the_time_before_ffmpeg_starts() {
    let run = |idle_limit: Duration, before: Duration| {
        let handle = WaveformJobs::default().begin(1).unwrap();
        let directory = TestDirectory::new();
        let (reason, _, time) =
            scripted_in(&directory, "exec sleep 30", idle_limit, &handle, before);
        assert!(time < Duration::from_secs(3), "{time:?}");
        reason.unwrap()
    };
    let long = Duration::from_secs(60);
    assert_eq!(run(long, SCRIPT_TIME), TOO_SLOW);
    let idle = run(SCRIPT_TIME / 2, SCRIPT_TIME / 2);
    assert!(idle.contains("wrote nothing"), "{idle}");
}

#[cfg(unix)]
#[test]
fn a_bad_line_ends_ffmpeg_at_once_and_a_failed_exit_refuses_the_copy() {
    let line = "[mpegts] [warning] Non-monotonic DTS";
    for end in ["exec sleep 30", ""] {
        let body = format!("echo '{line}' >&2; {end}");
        let (reason, _, time) = refusal(&body, Duration::from_secs(60));
        assert_eq!(reason, line);
        assert!(time < Duration::from_secs(10), "{time:?}");
    }
    let (reason, ..) = refusal("exit 3", Duration::from_secs(60));
    assert!(reason.contains("ffmpeg ended with"), "{reason}");
}

#[cfg(unix)]
#[test]
fn a_program_that_a_launcher_left_behind_does_not_hold_the_copy() {
    let (reason, _, time) = refusal("sleep 30 & exit 0", Duration::from_millis(500));
    assert!(reason.contains("too long"), "{reason}");
    assert!(time < Duration::from_secs(10), "{time:?}");
}

#[cfg(unix)]
#[test]
fn a_refused_copy_also_ends_the_program_that_a_launcher_waits_for() {
    // The script waits for a second shell. Its first line refuses the copy, and it ends at the key `q`.
    let directory = TestDirectory::new();
    let ended = directory.path.join("ended");
    let program = r#"echo "[error] no" >&2; [ "$(dd bs=1 count=1 2>/dev/null)" = q ] && : > "$0""#;
    let body = format!("sh -c '{program}' '{}'\nexit 1", ended.display());
    let handle = WaveformJobs::default().begin(1).unwrap();
    let (reason, ..) = scripted_in(
        &directory,
        &body,
        Duration::from_secs(60),
        &handle,
        Duration::ZERO,
    );
    assert_eq!(reason.as_deref(), Some("[error] no"));
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ended.exists() {
        assert!(Instant::now() < deadline, "the program runs on");
        thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(unix)]
#[test]
fn a_copy_over_the_limit_is_refused_also_when_ffmpeg_ended_already() {
    // The file has a hole, so it takes no space.
    let most = MOST_COPY_BYTES;
    let body = format!(
        "dd if=/dev/null of=\"$copy\" bs=1 count=0 seek={}",
        most + 1
    );
    let (reason, ..) = refusal(&body, Duration::from_secs(60));
    assert!(reason.contains("too large"), "{reason}");
}

#[cfg(unix)]
#[test]
fn the_exit_of_the_application_kills_the_process_of_a_copy() {
    let jobs = Arc::new(WaveformJobs::default());
    let handle = jobs.begin(1).unwrap().part();
    let exit = thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        jobs.close_for_exit();
    });
    let (reason, _, time) = scripted("exec sleep 30", Duration::from_secs(60), &handle);
    exit.join().unwrap();
    assert_eq!(reason, None);
    assert!(time < Duration::from_secs(10), "{time:?}");
}
