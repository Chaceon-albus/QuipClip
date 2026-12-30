//! The headers that a window gets where the size of its picture changes.

use super::*;
use crate::ffmpeg::preview::boxes::boxes;
use crate::ffmpeg::preview::mp4::read_facts;
use crate::ffmpeg::MediaProbe;
use crate::time::{Pts, Rational, TickCount};

/// An MPEG-TS with a keyframe each second and 4 s of each size.
fn ts_with_sizes(ffmpeg: &Path, dir: &TestDirectory, sizes: &[&str]) -> PathBuf {
    let parts: Vec<_> = sizes.iter().map(|size| (*size, "")).collect();
    ts_with_parts(ffmpeg, dir, &parts)
}

/// The same for parts that are each a size and more options of the encoder.
fn ts_with_parts(ffmpeg: &Path, dir: &TestDirectory, parts: &[(&str, &str)]) -> PathBuf {
    let mut bytes = Vec::new();
    for (part, (size, options)) in parts.iter().enumerate() {
        let path = dir.path.join(format!("part{part}.ts"));
        let video = format!("testsrc2=size={size}:rate=30:duration=4");
        let offset = (part * 4 + 1).to_string();
        let status = command_without_console(ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y"])
            .args(["-f", "lavfi", "-i", &video])
            .args(["-f", "lavfi", "-i", "sine=sample_rate=48000:duration=4"])
            .args(["-c:v", "libx264", "-preset", "ultrafast"])
            .args(options.split_whitespace())
            .args(["-bf", "2", "-g", "30", "-c:a", "aac"])
            .args(["-output_ts_offset", &offset])
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        bytes.extend(std::fs::read(&path).unwrap());
    }
    let path = dir.path.join("sizes.ts");
    std::fs::write(&path, bytes).unwrap();
    path
}

/// An FLV with the pictures of [`ts_with_sizes`], where each size starts with a configuration tag.
fn flv_with_sizes(ffmpeg: &Path, dir: &TestDirectory, sizes: &[&str]) -> PathBuf {
    let mut bytes = Vec::new();
    for (part, size) in sizes.iter().enumerate() {
        let path = dir.path.join(format!("part{part}.flv"));
        let video = format!("testsrc2=size={size}:rate=30:duration=4");
        let status = command_without_console(ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y"])
            .args(["-f", "lavfi", "-i", &video])
            .args(["-f", "lavfi", "-i", "sine=sample_rate=48000:duration=4"])
            .args(["-c:v", "libx264", "-preset", "ultrafast"])
            .args(["-bf", "2", "-g", "30", "-c:a", "aac"])
            .args(["-output_ts_offset", &(part * 4 + 1).to_string()])
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        let file = std::fs::read(&path).unwrap();
        let (head, mut tags) = file.split_at(9 + PREVIOUS_TAG_SIZE_LEN);
        if part == 0 {
            bytes.extend(head);
        }
        while tags.len() > TAG_HEADER_LEN {
            let size = u32::from_be_bytes([0, tags[1], tags[2], tags[3]]) as usize;
            let (tag, rest) = tags.split_at(TAG_HEADER_LEN + size + PREVIOUS_TAG_SIZE_LEN);
            // A second script tag has no place in the middle.
            if part == 0 || tag[0] != 18 {
                bytes.extend(tag);
            }
            tags = rest;
        }
    }
    let path = dir.path.join("sizes.flv");
    std::fs::write(&path, bytes).unwrap();
    path
}

/// The copy of `recording` in an MP4, with its probe.
fn mp4_copy(ffmpeg: &Path, recording: &Path) -> (PathBuf, MediaProbe) {
    let path = recording.with_extension("mp4");
    let status = command_without_console(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(recording)
        .args(["-c", "copy"])
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    let size = std::fs::metadata(&path).unwrap().len();
    let ffprobe = ffmpeg.with_file_name(if cfg!(windows) {
        "ffprobe.exe"
    } else {
        "ffprobe"
    });
    let probe = crate::ffmpeg::probe_media_up_to(&ffprobe, &path, size).unwrap();
    (path, probe)
}

/// A copy of an FLV has a sample entry for each size, and a copy of an MPEG-TS has the new sets in
/// its keyframes.
#[test]
fn a_change_in_an_mp4_is_found_and_its_windows_get_a_header() {
    let Some(ffmpeg) = ffmpeg() else {
        return;
    };
    let dir = TestDirectory::new();
    let make: [fn(&Path, &TestDirectory, &[&str]) -> PathBuf; 2] = [flv_with_sizes, ts_with_sizes];
    for (form, make) in make.into_iter().enumerate() {
        for (sizes, second) in [
            (["320x180", "320x240"], Some([320, 240])),
            (["320x180", "320x180"], None),
        ] {
            let (path, probe) = mp4_copy(&ffmpeg, &make(&ffmpeg, &dir, &sizes));
            let what = format!("form {form}, {sizes:?}");
            let changes = |probe: &MediaProbe| {
                read_facts(&ffmpeg, &path, probe, HEADER_WAIT * 4).changes_picture
            };
            assert_eq!(changes(&probe), second.is_some(), "{what}");
            // The page plays another codec or container as before, so it needs no answer.
            let mut other = probe.clone();
            other.video_codec = "hevc".to_owned();
            assert!(!changes(&other));
            other = probe.clone();
            other.format_names = vec!["matroska".to_owned()];
            assert!(!changes(&other));
            // The windows do not turn a picture, and they need audio beside the pictures.
            other = probe.clone();
            other.has_display_matrix = true;
            assert!(!changes(&other));
            // The start of a video of 20 s, and the start and the length of an audio stream, in
            // milliseconds.
            for (start, audio_start, length, fits) in [
                (0, Some(900), Some(19_100), true),
                (200, Some(1100), Some(19_100), true),
                (200, Some(1101), Some(19_100), false),
                (200, None, Some(19_100), false),
                (200, Some(200), Some(15_000), true),
                (200, Some(1100), Some(14_100), true),
                (200, Some(200), Some(14_999), false),
                (200, Some(200), None, false),
            ] {
                let time = |milliseconds| Rational::new(milliseconds, 1000);
                let ticks = |milliseconds| milliseconds * probe.video_time_base.den() / 1000;
                other = probe.clone();
                other.video_start_pts = Some(Pts::new(ticks(start)));
                other.video_duration_ticks = TickCount::new(ticks(20_000));
                // The first stream goes with the video, and the second one tells the answer.
                let audio = &mut other.audio_stream_probes;
                audio[0].start_time = time(start);
                audio[0].duration = time(20_000);
                audio.push(audio[0].clone());
                audio[1].start_time = audio_start.and_then(time);
                audio[1].duration = length.and_then(time);
                let what = format!("{what}, {start}: {audio_start:?} {length:?}");
                assert_eq!(changes(&other), fits && second.is_some(), "{what}");
            }
            let video_stream = probe.video_stream_index;
            for seek in [None, Some(5.5)] {
                let arguments = seek_remux_arguments(
                    &path,
                    SeekContainer::Mp4 { video_stream },
                    seek,
                    65.0,
                    AudioMode::Copy,
                    probe.audio.as_ref().map(|audio| audio.index),
                    true,
                );
                let window = handle();
                let sink = Recorder::new();
                *sink.handle.lock().unwrap() = Some(window.clone());
                start_seek_window(&ffmpeg, &arguments, window, sink.clone(), Box::new(|| {}))
                    .unwrap();
                let end = sink.wait_end();
                assert_eq!(end.status, EndStatus::Complete, "{:?}", end.detail);
                without_second_header(&sink, second, &format!("{what} from {seek:?}"));
            }
        }
    }
}

/// FFmpeg cuts a copy at any time, also inside of a picture, and starts it at the keyframe in front.
#[test]
fn a_cut_mp4_gives_the_time_of_its_first_picture() {
    let Some(ffmpeg) = ffmpeg() else {
        return;
    };
    let dir = TestDirectory::new();
    let run = |arguments: &[&str], output: &Path| {
        let status = command_without_console(&ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y"])
            .args(arguments)
            .arg(output)
            .status()
            .unwrap();
        assert!(status.success());
    };
    let recording = dir.path.join("recording.ts");
    let video = "testsrc2=size=320x180:rate=30:duration=4";
    let encoder = "-c:v libx264 -preset ultrafast -bf 2 -g 30";
    let encoder: Vec<_> = encoder.split(' ').collect();
    run(
        &[&["-f", "lavfi", "-i", video][..], &encoder].concat(),
        &recording,
    );
    let (whole, probe) = mp4_copy(&ffmpeg, &recording);
    let first = |path: &Path, codec: &str| {
        let mut probe = probe.clone();
        probe.video_codec = codec.to_owned();
        read_facts(&ffmpeg, path, &probe, HEADER_WAIT * 4).first_picture
    };
    assert_eq!(first(&whole, "h264"), None);
    let path = dir.path.join("cut.mp4");
    // The cut at 2 s is at a keyframe and hides nothing. The other ones lie in the pictures 45 and 69.
    for (cut, codec, behind_cut) in [
        ("1.51", "h264", Some(46.0 / 30.0 - 1.51)),
        ("1.51", "hevc", Some(46.0 / 30.0 - 1.51)),
        ("2.32", "h264", Some(70.0 / 30.0 - 2.32)),
        ("2", "h264", None),
    ] {
        let input = whole.to_str().unwrap();
        run(&["-ss", cut, "-i", input, "-c", "copy"], &path);
        let found = first(&path, codec).map(Rational::to_f64);
        let right = match (found, behind_cut) {
            (Some(found), Some(behind_cut)) => (found - behind_cut).abs() < 1e-3,
            (found, behind_cut) => found == behind_cut,
        };
        assert!(right, "{cut}, {codec}: {found:?}, not {behind_cut:?}");
    }
}

#[cfg(unix)]
#[test]
fn a_check_of_an_mp4_that_takes_too_long_says_no_and_ends_its_process() {
    use crate::ffmpeg::capabilities::smoke::pid_child;
    use crate::ffmpeg::preview::mp4::Facts;
    let Some(ffmpeg) = ffmpeg() else {
        return;
    };
    let dir = TestDirectory::new();
    let recording = ts_with_sizes(&ffmpeg, &dir, &["320x180", "320x240"]);
    let (path, probe) = mp4_copy(&ffmpeg, &recording);
    let pid = dir.path.join("process.pid");
    let program = hanging_program(&dir, &pid, "");
    let wait = Duration::from_secs(1);
    let began = Instant::now();
    assert_eq!(read_facts(&program, &path, &probe, wait), Facts::default());
    assert!(began.elapsed() >= wait);
    assert!(began.elapsed() < Duration::from_secs(10));
    assert_reaped_soon(pid_child::wait_for_pid(&pid));
}

/// Check the headers of a window that the page got, and return the window without its second
/// header. `second` is the width and the height that this header states. It is a piece of its own.
fn without_second_header(sink: &Recorder, second: Option<[u16; 2]>, what: &str) -> Vec<u8> {
    let mut bytes = sink.bytes.lock().unwrap().clone();
    let places: Vec<_> = boxes(&bytes, 0..bytes.len()).collect();
    assert_eq!(places.last().unwrap().end, bytes.len(), "{what}");
    let headers: Vec<_> = places
        .windows(2)
        .filter(|pair| [pair[0].kind, pair[1].kind] == [*b"ftyp", *b"moov"])
        .map(|pair| pair[0].start..pair[1].end)
        .collect();
    assert_eq!(headers.len(), 1 + usize::from(second.is_some()), "{what}");
    if let Some([width, height]) = second {
        let header = headers[1].clone();
        let starts = sink.starts.lock().unwrap();
        let at = starts.iter().position(|start| *start == header.start);
        assert_eq!(starts[at.expect(what) + 1], header.end, "{what}");
        // The size of the track, each number with a fraction of 16 bits.
        let [width, height] = [width, height].map(u16::to_be_bytes);
        let size = [width, [0, 0], height, [0, 0]].concat();
        assert!(bytes[header.clone()].windows(8).any(|part| part == size));
        bytes.drain(header);
    }
    bytes
}

/// Gives at most `size` bytes with each read.
struct SmallReads<'a> {
    bytes: &'a [u8],
    size: usize,
}

impl Read for SmallReads<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.size.min(buffer.len());
        self.bytes.read(&mut buffer[..count])
    }
}

#[test]
fn a_window_gets_a_header_where_the_size_changes_and_only_there() {
    let Some(ffmpeg) = ffmpeg() else {
        return;
    };
    let dir = TestDirectory::new();
    for (sizes, seek, second) in [
        (["320x180", "320x240"], None, Some([320, 240])),
        // The header of a window behind the change still describes the start of the file.
        (["320x180", "320x240"], Some(5.5), Some([320, 240])),
        (["320x180", "320x180"], None, None),
    ] {
        let path = ts_with_sizes(&ffmpeg, &dir, &sizes);
        let arguments = seek_remux_arguments(
            &path,
            SeekContainer::MpegTs,
            seek,
            65.0,
            AudioMode::Copy,
            Some(1),
            true,
        );
        let direct = command_without_console(&ffmpeg)
            .args(&arguments)
            .output()
            .unwrap();
        let what = format!("{sizes:?} from {seek:?}");

        let window = handle();
        let sink = Recorder::new();
        *sink.handle.lock().unwrap() = Some(window.clone());
        start_seek_window(&ffmpeg, &arguments, window, sink.clone(), Box::new(|| {})).unwrap();
        let end = sink.wait_end();
        assert_eq!(end.status, EndStatus::Complete, "{:?}", end.detail);
        let rest = without_second_header(&sink, second, &what);
        assert!(rest == direct.stdout, "{what}: not what FFmpeg wrote");

        for size in [7, 997] {
            let window = handle();
            let sink = Recorder::new();
            *sink.handle.lock().unwrap() = Some(window.clone());
            let output = SmallReads {
                bytes: &direct.stdout,
                size,
            };
            let headers = header_filter(&ffmpeg, &window);
            drain(output, &*sink, Some(&window.credit), &window, Some(headers));
            let what = format!("{what}, reads of {size} bytes");
            let rest = without_second_header(&sink, second, &what);
            assert!(rest == direct.stdout, "{what}: not what FFmpeg wrote");
        }
    }
}

/// FFmpeg keeps the sets in the frames when it copies an MPEG-TS into an FLV, and it writes no
/// configuration tag for the second size. So the window does not end in front of it. A window that
/// starts behind the change gets a first header with the size of its frames and the sets of the
/// tag.
#[test]
fn an_flv_window_gets_a_header_for_each_size_that_only_its_frames_state() {
    let Some(ffmpeg) = ffmpeg() else {
        return;
    };
    check_flv_windows(&ffmpeg, "");
    // The new sets can have another number, so a picture that uses them finds no other set. They
    // can also state another depth.
    check_flv_windows(&ffmpeg, "-x264-params sps-id=1");
    check_flv_windows(&ffmpeg, "-pix_fmt yuv420p10le");
}

/// Check a window of an FLV with three parts from its start, and one that starts in the second part.
/// `options` are more options of the encoder for that part.
fn check_flv_windows(ffmpeg: &Path, options: &str) {
    let dir = TestDirectory::new();
    let parts = [("320x180", ""), ("320x240", options), ("320x180", "")];
    let recording = ts_with_parts(ffmpeg, &dir, &parts);
    let path = dir.path.join("sizes.flv");
    let status = command_without_console(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(&recording)
        .args(["-c", "copy"])
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    let source = Arc::new(FlvSource::open(&path, None).unwrap());
    let mut bytes = Vec::new();
    let mut window_from = |offset: u64, dts: i64| {
        let window = handle();
        let sink = Recorder::new();
        *sink.handle.lock().unwrap() = Some(window.clone());
        start_flv_window(
            ffmpeg,
            slice(&source, offset, dts, 60_000),
            &flv_remux_arguments(AudioMode::Copy),
            None,
            window,
            sink.clone(),
            Box::new(|| {}),
            Box::new(|| {}),
        )
        .unwrap();
        let end = sink.wait_end();
        assert_eq!(end.status, EndStatus::Complete, "{:?}", end.detail);
        assert!(end.reached_end);
        bytes = sink.bytes.lock().unwrap().clone();
        headers_of(&bytes)
    };
    let whole = window_from(source.head().first_frame_offset, 0);
    let [first, second, third] = &whole[..] else {
        panic!("{} headers", whole.len());
    };
    assert_eq!(
        [first.0, second.0, third.0],
        [[320, 180], [320, 240], [320, 180]]
    );
    assert_eq!(first.1, third.1);
    assert_ne!(first.1, second.1);

    let (located, _) = source.locate(5_500, None).unwrap();
    let behind = window_from(located.keyframe.offset, located.keyframe.dts);
    assert_eq!(behind[0], ([320, 240], first.1.clone()));
    assert_eq!(behind[1..], [second.clone(), third.clone()]);
}

/// The picture size and the decoder configuration that each header in `bytes` states.
fn headers_of(bytes: &[u8]) -> Vec<([u16; 2], Vec<u8>)> {
    let headers = boxes(bytes, 0..bytes.len()).filter(|place| &place.kind == b"moov");
    let headers = headers.map(|moov| {
        let bytes = &bytes[moov.body()];
        let entry = bytes.windows(4).position(|kind| kind == b"avc1").unwrap() + 4;
        let size =
            [24, 26].map(|at| u16::from_be_bytes([bytes[entry + at], bytes[entry + at + 1]]));
        let record = boxes(bytes, entry + 78..bytes.len()).next().unwrap();
        assert_eq!(&record.kind, b"avcC");
        (size, bytes[record.body()].to_vec())
    });
    headers.collect()
}

/// The page acknowledges an added header as each other piece, so the credit must count it.
#[test]
fn the_credit_counts_an_added_header() {
    let Some(ffmpeg) = ffmpeg() else {
        return;
    };
    let dir = TestDirectory::new();
    let path = ts_with_sizes(&ffmpeg, &dir, &["320x180", "320x240"]);
    let arguments = seek_remux_arguments(
        &path,
        SeekContainer::MpegTs,
        None,
        65.0,
        AudioMode::Omit,
        None,
        false,
    );
    let window = handle();
    // This sink has no handle, so it acknowledges nothing.
    let sink = Recorder::new();
    start_seek_window(
        &ffmpeg,
        &arguments,
        window.clone(),
        sink.clone(),
        Box::new(|| {}),
    )
    .unwrap();
    assert_eq!(sink.wait_end().status, EndStatus::Complete);
    let sent = sink.bytes.lock().unwrap().len() as u64;
    assert_eq!(window.credit.in_flight(), sent);
}

/// A program that writes its process id into the file `pid`, runs `then`, and does nothing for a
/// long time.
#[cfg(unix)]
fn hanging_program(dir: &TestDirectory, pid: &Path, then: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.path.join("hanging");
    let script = format!(
        "#!/bin/sh\necho $$ > '{0}.part'\nmv '{0}.part' '{0}'\n{then}\nexec sleep 30\n",
        pid.display()
    );
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// Wait until the thread of the process `pid` reaped it.
#[cfg(unix)]
fn assert_reaped_soon(pid: u32) {
    use crate::ffmpeg::capabilities::smoke::pid_child;
    let deadline = Instant::now() + Duration::from_secs(10);
    while pid_child::is_known(pid) {
        assert!(Instant::now() < deadline, "process {pid} stays");
        thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(unix)]
#[test]
fn a_header_that_does_not_come_in_time_ends_its_process_and_not_the_window() {
    use crate::ffmpeg::capabilities::smoke::pid_child;
    let dir = TestDirectory::new();
    let pid = dir.path.join("process.pid");
    let program = hanging_program(&dir, &pid, "");
    let window = handle();
    let began = Instant::now();
    // More bytes than a pipe takes, so the thread that writes them waits too.
    let keyframe = vec![0; 1 << 20];
    let wait = Duration::from_secs(1);
    let answer = write_header(&program, false, keyframe, &window, wait);
    assert_eq!(answer, None);
    assert!(began.elapsed() >= wait);
    assert!(began.elapsed() < Duration::from_secs(10));
    assert_reaped_soon(pid_child::wait_for_pid(&pid));
    assert!(!window.is_canceled());
}

/// A program can close its output and run on.
#[cfg(unix)]
#[test]
fn the_process_of_a_header_ends_with_its_output() {
    use crate::ffmpeg::capabilities::smoke::pid_child;
    let dir = TestDirectory::new();
    let pid = dir.path.join("process.pid");
    let program = hanging_program(&dir, &pid, "echo header\nexec >&-");
    let window = handle();
    let answer = write_header(&program, false, vec![0; 100], &window, HEADER_WAIT * 5);
    assert_eq!(answer.as_deref(), Some(&b"header\n"[..]));
    assert_reaped_soon(pid_child::wait_for_pid(&pid));
    assert!(!window.is_canceled());
}

/// Another process can hold the output open, so the end of the output can come much later.
#[cfg(unix)]
#[test]
fn a_process_that_ended_is_reaped_while_its_output_stays_open() {
    use crate::ffmpeg::capabilities::smoke::pid_child;
    let dir = TestDirectory::new();
    for stopped in [false, true] {
        let pid = dir.path.join(format!("process-{stopped}.pid"));
        let program = hanging_program(&dir, &pid, "sleep 20 &\nexit 0");
        let window = handle();
        let of_writer = window.clone();
        let wait = Duration::from_secs(1);
        let writer =
            thread::spawn(move || write_header(&program, false, vec![0; 100], &of_writer, wait));
        let pid = pid_child::wait_for_pid(&pid);
        if stopped {
            window.signal();
        }
        assert_eq!(writer.join().unwrap(), None);
        assert_reaped_soon(pid);
    }
}

/// The start of a process can take long, and the window does not wait for it.
#[cfg(unix)]
#[test]
fn a_process_that_starts_behind_the_limit_ends_at_once() {
    let dir = TestDirectory::new();
    let program = hanging_program(&dir, &dir.path.join("process.pid"), "");
    let (allow, allowed) = mpsc::channel::<()>();
    let (report, reported) = mpsc::channel();
    let start = move || {
        let _ = allowed.recv();
        let spawned = spawn(&program, &[], true)?;
        let _ = report.send(spawned.child.lock().unwrap().id());
        Ok(spawned)
    };
    // The start waits for the end of this call.
    let answer = answer_of(start, vec![0; 100], &handle(), Duration::from_millis(100));
    assert_eq!(answer, None);
    allow.send(()).unwrap();
    assert_reaped_soon(reported.recv().unwrap());
}

#[cfg(unix)]
#[test]
fn a_stop_of_the_window_ends_the_wait_for_a_header() {
    use crate::ffmpeg::capabilities::smoke::pid_child;
    let dir = TestDirectory::new();
    let pid = dir.path.join("process.pid");
    let program = hanging_program(&dir, &pid, "");
    let window = handle();
    let of_writer = window.clone();
    let writer = thread::spawn(move || {
        write_header(&program, false, vec![0; 100], &of_writer, HEADER_WAIT * 5)
    });
    let pid = pid_child::wait_for_pid(&pid);
    let began = Instant::now();
    window.signal();
    assert_eq!(writer.join().unwrap(), None);
    assert!(began.elapsed() < Duration::from_secs(5));
    assert_reaped_soon(pid);
}

#[cfg(unix)]
#[test]
fn a_header_without_a_thread_starts_no_process() {
    let _refusal = refuse_after_pids("preview-header", &[]);
    let started = Arc::new(AtomicBool::new(false));
    let of_start = started.clone();
    let start = move || {
        of_start.store(true, Ordering::SeqCst);
        Err(io::Error::other("no program"))
    };
    assert_eq!(answer_of(start, Vec::new(), &handle(), HEADER_WAIT), None);
    assert!(!started.load(Ordering::SeqCst));
}
