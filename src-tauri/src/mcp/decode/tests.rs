use super::*;
use crate::ffmpeg::preview::audio::feeds_graph_from_graph;
use crate::procutil::command_without_console;
use serde_json::{json, Value};
use std::fs;
use std::sync::atomic::{AtomicU32, Ordering};

const LONG: Duration = Duration::from_secs(60);

/// A directory that goes away with this value. Its path is canonical, as the path of an import is.
struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::SeqCst);
        let name = format!("quipclip-mcp-decode-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        fs::create_dir_all(&path).unwrap();
        Self(fs::canonicalize(path).unwrap())
    }

    fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The reply of the main window for the file at `path`, in milliseconds from 10 s to 19 s.
pub(super) fn facts(path: &Path) -> Value {
    let media = validate_media(path.to_str().unwrap()).unwrap();
    json!({
        "path": media.path_text,
        "size": media.size,
        "mtime": media.mtime,
        "timeBase": { "n": 1, "d": 1000 },
        "startPts": "10000",
        "endPts": "19000",
        "formatStartTime": { "n": 10, "d": 1 },
        "videoStreamIndex": 0,
        "audioStreamIndex": 1,
    })
}

pub(super) fn source(facts: &Value) -> Source {
    serde_json::from_value(facts.clone()).unwrap()
}

/// `facts` with the values of `changes`.
pub(super) fn changed(mut facts: Value, changes: &Value) -> Value {
    for (name, value) in changes.as_object().unwrap() {
        facts[name] = value.clone();
    }
    facts
}

/// [`facts`] with other values, for a file that no test reads.
fn source_with(changes: Value) -> Source {
    let facts = json!({
        "path": "/missing/a.mkv",
        "size": 1,
        "mtime": 1,
        "timeBase": { "n": 1, "d": 1000 },
        "startPts": "10000",
        "endPts": "19000",
        "formatStartTime": null,
        "videoStreamIndex": 0,
        "audioStreamIndex": 1,
    });
    source(&changed(facts, &changes))
}

fn frames(times_ms: &[u64], max_edge: u32) -> Request {
    Request::Frames {
        times_ms: times_ms.to_vec(),
        max_edge,
    }
}

fn audio(start_ms: u64, duration_ms: u32) -> Request {
    Request::Audio {
        start_ms,
        duration_ms,
    }
}

/// The failure of a request that must not come as far as the search for FFmpeg.
fn refused(source: &Source, request: &Request) -> Failure {
    let cancel = AtomicBool::new(false);
    let recent = RecentRecording::default();
    let stop = Stop::new(&cancel, LONG);
    let output = decode_with(source, request, &recent, stop, || {
        panic!("the request came too far")
    });
    output.unwrap_err()
}

#[test]
fn a_request_outside_its_limits_is_refused() {
    let source = source_with(json!({}));
    for request in [
        frames(&[], 512),
        frames(&[0; 7], 512),
        frames(&[0], 0),
        frames(&[0], 1025),
        audio(0, 0),
        audio(0, 15_001),
    ] {
        assert_eq!(refused(&source, &request), Failure::InvalidRequest);
    }
}

#[test]
fn a_time_outside_the_source_is_refused() {
    let source = source_with(json!({}));
    for request in [
        frames(&[0, 9000], 512),
        frames(&[u64::MAX], 512),
        audio(9000, 100),
        audio(u64::MAX, 100),
    ] {
        assert_eq!(refused(&source, &request), Failure::OutOfRange);
    }
    // The last millisecond is in the source.
    assert_eq!(
        refused(&source, &frames(&[8999], 512)),
        Failure::SourceChanged
    );
    assert_eq!(refused(&source, &audio(8999, 100)), Failure::SourceChanged);
}

#[test]
fn a_source_without_the_stream_or_without_a_start_is_refused() {
    let sound = source_with(json!({ "videoStreamIndex": null }));
    assert_eq!(refused(&sound, &frames(&[0], 512)), Failure::NoVideo);
    let silent = source_with(json!({ "audioStreamIndex": null }));
    assert_eq!(refused(&silent, &audio(0, 100)), Failure::NoAudio);
    let unknown = source_with(json!({ "startPts": null }));
    assert_eq!(refused(&unknown, &frames(&[0], 512)), Failure::Unavailable);
    assert_eq!(refused(&unknown, &audio(0, 100)), Failure::Unavailable);
}

#[test]
fn a_canceled_request_starts_nothing() {
    let cancel = AtomicBool::new(true);
    let source = source_with(json!({}));
    let failure = decode_with(
        &source,
        &frames(&[0], 512),
        &RecentRecording::default(),
        Stop::new(&cancel, LONG),
        || panic!("the request came too far"),
    );
    assert_eq!(failure, Err(Failure::Canceled));
}

#[test]
fn a_cancel_or_the_exit_ends_a_request_with_no_other_look_at_the_file() {
    let directory = TestDirectory::new();
    // The search for FFmpeg can also fail.
    for (exits, found) in [
        (false, None),
        (false, Some("ffmpeg")),
        (true, None),
        (true, Some("ffmpeg")),
    ] {
        let path = directory.write("a.flv", b"FLV");
        let film = source(&facts(&path));
        let cancel = AtomicBool::new(false);
        let slot: Arc<ProcessSlot> = Arc::default();
        let stop = Stop::new(&cancel, LONG).with_slot(Arc::clone(&slot));
        let recent = RecentRecording::default();
        let output = decode_with(&film, &frames(&[0], 512), &recent, stop, || {
            // A later look at the file would end with another failure.
            fs::remove_file(&path).unwrap();
            if exits {
                slot.close();
            } else {
                cancel.store(true, Ordering::SeqCst);
            }
            found.map(|name| directory.0.join(name))
        });
        assert_eq!(output, Err(Failure::Canceled));
    }

    // The check of the file runs also after the time limit, but not after a cancel.
    let missing = source_with(json!({})).revision();
    let cancel = AtomicBool::new(false);
    let stop = Stop::new(&cancel, Duration::ZERO);
    let checked = check_revision(&missing, &stop);
    assert_eq!(checked, Err(Failure::SourceChanged));
    cancel.store(true, Ordering::SeqCst);
    assert_eq!(check_revision(&missing, &stop), Err(Failure::Canceled));
}

#[test]
fn a_frame_target_is_the_first_tick_at_or_after_the_time() {
    // 1001/30000 s for each tick: 100 ms are 2.997 ticks.
    let source = source_with(json!({
        "timeBase": { "n": 1001, "d": 30_000 }, "startPts": "-5", "endPts": null,
    }));
    for (at_ms, target) in [(0, -5), (1, -4), (100, -2), (1001, 25), (1002, 26)] {
        assert_eq!(source.frame_target(at_ms), Ok(Pts::new(target)), "{at_ms}");
    }
}

#[test]
fn a_sound_stops_at_the_end_of_the_source() {
    let source = source_with(json!({}));
    let span = source.sound_span(8800, 1000).unwrap();
    assert_eq!((span.first, span.count), (18_800 * 16, 200 * 16));
    let span = source.sound_span(0, 15_000).unwrap();
    assert_eq!((span.first, span.count), (160_000, 9000 * 16));
    let open = source_with(json!({ "endPts": null }));
    assert_eq!(open.sound_span(8800, 1000).unwrap().count, 16_000);
}

#[test]
fn a_file_with_another_revision_or_path_is_refused() {
    let directory = TestDirectory::new();
    let path = directory.write("a.mkv", b"not a video");
    let facts = facts(&path);
    let mut others = vec![facts.clone(), facts.clone(), facts.clone(), facts.clone()];
    others[0]["size"] = json!(12);
    others[1]["mtime"] = json!(facts["mtime"].as_i64().unwrap() - 1);
    others[2]["path"] = json!("a.mkv");
    others[3]["path"] = json!(directory.0);
    #[cfg(unix)]
    {
        let link = directory.0.join("link.mkv");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        let mut linked = facts;
        linked["path"] = json!(link);
        others.push(linked);
    }
    for other in &others {
        let failure = refused(&source(other), &frames(&[0], 512));
        assert_eq!(failure, Failure::SourceChanged);
    }
}

#[test]
fn a_missing_ffmpeg_is_unavailable() {
    let directory = TestDirectory::new();
    let source = source(&facts(&directory.write("a.mkv", b"not a video")));
    let cancel = AtomicBool::new(false);
    let recent = RecentRecording::default();
    for found in [None, Some(directory.0.join("ffmpeg"))] {
        let stop = Stop::new(&cancel, LONG);
        let output = decode_with(&source, &frames(&[0], 512), &recent, stop, || found);
        assert_eq!(output, Err(Failure::Unavailable));
    }
}

#[test]
fn the_source_of_the_main_window_has_no_unknown_field() {
    let mut facts = json!({
        "path": "/a", "size": 1, "mtime": -1, "timeBase": { "n": 1, "d": 90_000 },
        "startPts": "9007199254740993", "endPts": null, "formatStartTime": null,
        "videoStreamIndex": null, "audioStreamIndex": 2, "mpegTs": true,
    });
    let source = source(&facts);
    assert_eq!(source.start_pts, Some(Pts::new(9_007_199_254_740_993)));
    assert_eq!(source.audio_stream_index, Some(2));
    assert!(source.mpeg_ts);
    facts["url"] = json!("http://example.com");
    assert!(serde_json::from_value::<Source>(facts).is_err());
}

#[test]
fn a_file_input_allows_no_other_file_and_no_network() {
    let input = Input::File {
        path: "/media/a b.ts",
        seek: Rational::new(51, 2),
    };
    let line = arguments::picture(&input, 3, Pts::new(-7), Some(Pts::new(9)), 512).join(" ");
    assert!(line.contains("-copyts -ss 25.500000 -protocol_whitelist file -format_whitelist mov,"));
    assert!(line.contains(" -i /media/a b.ts -filter_complex [0:3]trim=start_pts=-7:end_pts=9,"));
    for format in ["hls", "concat", "dash", "image2", "sdp"] {
        assert!(!line.contains(format), "{format}");
    }
}

/// The command line of a sound of the stream 2, with `count` samples from the sample `first` on.
fn sound_line(first: i64, count: u32, mpeg_ts: bool) -> Option<String> {
    let input = Input::File {
        path: "/media/a.ts",
        seek: Rational::new(51, 2),
    };
    let at = Rational::new(first, i64::from(SAMPLE_RATE)).unwrap();
    let span = Span { at, first, count };
    let length = Rational::new(10, 1).unwrap();
    arguments::sound(&input, 2, &span, length, mpeg_ts).map(|arguments| arguments.join(" "))
}

#[test]
fn a_sound_is_converted_in_a_graph_of_its_own() {
    let line = sound_line(484_000, 4800, false).unwrap();
    assert!(line.contains(" -ss 25.500000 -t 10.000000 "), "{line}");
    assert!(
        line.ends_with(
            " -i /media/a.ts \
             -filter_complex [0:2]aresample=16000,aformat=sample_fmts=s16:channel_layouts=mono,\
             asetpts=PTS-324000,atrim=end_pts=166400,apad=pad_len=1[converted] \
             -filter_complex [converted]aresample=async=1:min_hard_comp=0.005:first_pts=160000,\
             atrim=end_pts=164800[sound] \
             -map [sound] -f s16le pipe:1"
        ),
        "{line}"
    );
    // A source can start in front of the time 0.
    let negative = sound_line(-16_000, 4800, false).unwrap();
    assert!(negative.contains(",asetpts=PTS+176000,"), "{negative}");
    assert_eq!(sound_line(i64::MIN, 4800, false), None);
}

#[test]
fn a_sound_of_an_mpeg_ts_reads_no_calculated_times() {
    let line = sound_line(0, 4800, true).unwrap();
    let (input, _) = line.split_once(" -i ").unwrap();
    assert!(
        input.contains("-bsf:2 setts=ts='if(lt(POS,0),NOPTS,TS)' "),
        "{line}"
    );
    assert!(!sound_line(0, 4800, false).unwrap().contains("-bsf"));
}

#[test]
fn a_wav_states_its_length() {
    let file = wav(&[1, 2, 3, 4]);
    assert_eq!(file.len(), 48);
    assert_eq!(&file[..4], b"RIFF");
    assert_eq!(file[4..8], 40_u32.to_le_bytes());
    assert_eq!(file[24..28], 16_000_u32.to_le_bytes());
    assert_eq!(file[28..32], 32_000_u32.to_le_bytes());
    assert_eq!(file[40..44], 4_u32.to_le_bytes());
    assert_eq!(file[44..], [1, 2, 3, 4]);
}

#[cfg(unix)]
mod processes {
    use super::*;
    use crate::mcp::decode::process::Feed;
    use std::time::Instant;

    /// Run `script` in the shell in place of FFmpeg.
    fn shell(
        script: &str,
        feed: Option<Feed>,
        limit: u64,
        stop: &Stop<'_>,
    ) -> Result<Vec<u8>, Failure> {
        let arguments = ["-c", script].map(str::to_owned);
        process::run(Path::new("/bin/sh"), &arguments, feed, limit, stop)
    }

    /// A shell that waits for another process, which keeps the pipe after a kill of the shell.
    const HANGS: &str = "sleep 8 & wait";

    #[test]
    fn a_cancel_ends_a_run_that_hangs() {
        let cancel = AtomicBool::new(false);
        let started = Instant::now();
        let output = std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(200));
                cancel.store(true, Ordering::SeqCst);
            });
            shell(HANGS, None, 10, &Stop::new(&cancel, LONG))
        });
        assert_eq!(output, Err(Failure::Canceled));
        assert!(started.elapsed() < Duration::from_secs(6));
    }

    #[test]
    fn the_time_limit_ends_a_run_that_hangs() {
        let cancel = AtomicBool::new(false);
        let started = Instant::now();
        let stop = Stop::new(&cancel, Duration::from_millis(200));
        assert_eq!(shell(HANGS, None, 10, &stop), Err(Failure::Timeout));
        // The process can also close its stdout and run on.
        let stop = Stop::new(&cancel, Duration::from_millis(200));
        let closed = shell("exec sleep 8 >&-", None, 10, &stop);
        assert_eq!(closed, Err(Failure::Timeout));
        assert!(started.elapsed() < Duration::from_secs(6));
    }

    #[test]
    fn an_output_over_the_limit_ends_the_run() {
        let cancel = AtomicBool::new(false);
        let stop = Stop::new(&cancel, LONG);
        let endless = "while :; do echo 0123456789; done";
        assert_eq!(shell(endless, None, 1000, &stop), Err(Failure::TooLarge));
        assert_eq!(shell("printf 1234", None, 4, &stop), Ok(b"1234".to_vec()));
    }

    #[test]
    fn a_run_that_fails_gives_no_output() {
        let cancel = AtomicBool::new(false);
        let stop = Stop::new(&cancel, LONG);
        let output = shell("printf 1234; exit 3", None, 10, &stop);
        assert_eq!(output, Err(Failure::DecodeFailed));
    }

    #[test]
    fn a_run_reads_the_head_and_a_part_of_the_file() {
        let directory = TestDirectory::new();
        let path = directory.write("a", &[b'x'; 300_000]);
        let feed = |length| Feed {
            head: b"head".to_vec(),
            file: fs::File::open(&path).unwrap(),
            length,
        };
        let cancel = AtomicBool::new(false);
        let stop = Stop::new(&cancel, LONG);
        let output = shell("cat", Some(feed(3)), 100, &stop);
        assert_eq!(output, Ok(b"headxxx".to_vec()));
        // A process that reads nothing ends as usual.
        let output = shell("printf 1", Some(feed(300_000)), 100, &stop);
        assert_eq!(output, Ok(b"1".to_vec()));
    }
}

/// Files that the FFmpeg of this computer makes. Each picture shows its number, and each 100 ms of the
/// sound have a level of their own. Without an FFmpeg that can feed one graph from another, the tests that
/// need it pass without a check.
struct Studio {
    ffmpeg: PathBuf,
    directory: TestDirectory,
    /// All requests share it, as those of one grant do.
    recent: RecentRecording,
}

/// 9 s with 10 pictures in each second.
const PICTURES: usize = 90;
const WIDTH: usize = 64;
const HEIGHT: usize = 32;

fn level(tenth: usize) -> i16 {
    200 * (tenth as i16 + 1)
}

impl Studio {
    fn open() -> Option<Self> {
        let directory = TestDirectory::new();
        let ffmpeg = ffmpeg::discover(None, &directory.0).ok()?.ffmpeg;
        if !feeds_graph_from_graph(&ffmpeg, &AtomicBool::new(false)) {
            return None;
        }
        let mut pictures = Vec::new();
        for number in 0..PICTURES {
            // The left half shows the tens, and the right half the ones.
            let halves = [number / 10, number % 10].map(|digit| [16 + 20 * digit as u8; WIDTH / 2]);
            pictures.extend(halves.concat().repeat(HEIGHT));
            pictures.extend([128; WIDTH * HEIGHT / 2]);
        }
        directory.write("pictures", &pictures);
        Some(Self {
            ffmpeg,
            directory,
            recent: RecentRecording::default(),
        })
    }

    fn ffmpeg(&self, arguments: &[&str]) -> std::process::Output {
        command_without_console(&self.ffmpeg)
            .current_dir(&self.directory.0)
            .args(["-nostdin", "-v", "error", "-y"])
            .args(arguments)
            .output()
            .unwrap()
    }

    /// [`Self::ffmpeg`] for a run that must succeed.
    fn build(&self, arguments: &[&str]) {
        let made = self.ffmpeg(arguments);
        let text = String::from_utf8_lossy(&made.stderr);
        assert!(made.status.success(), "{text}");
    }

    /// Make the file `name` from a tone of 5 s with 300 Hz and one with 600 Hz. The two files of them stand
    /// one behind the other. Each of the `parts` has its sample rate, its channels and its options.
    fn joined_tones(&self, name: &str, parts: [(u32, usize, &str); 2]) -> PathBuf {
        let mut bytes = Vec::new();
        for (tone, (rate, channels, options)) in [300, 600].into_iter().zip(parts) {
            let sound = format!("0.4*sin(2*PI*{tone}*t)");
            let sound = vec![sound; channels].join("|");
            let sound = format!("aevalsrc='{sound}':s={rate}:d=5");
            let mut arguments = vec!["-f", "lavfi", "-i", &sound];
            arguments.extend(options.split(' '));
            arguments.push("part");
            self.build(&arguments);
            bytes.extend(fs::read(self.directory.0.join("part")).unwrap());
        }
        self.directory.write(name, &bytes)
    }

    /// Make the file `name` with the pictures and with `tenths` × 100 ms of sound.
    fn make(&self, name: &str, tenths: usize, options: &[&str]) -> PathBuf {
        let samples = (0..tenths).flat_map(|tenth| [level(tenth); 4800]);
        let sound: Vec<u8> = samples.flat_map(i16::to_le_bytes).collect();
        self.directory.write("sound", &sound);
        #[rustfmt::skip]
        let mut arguments = vec![
            "-f", "rawvideo", "-pix_fmt", "yuv420p", "-s", "64x32", "-r", "10", "-i", "pictures",
            "-f", "s16le", "-ar", "48000", "-i", "sound", "-map", "0:v", "-map", "1:a",
            "-q:v", "2", "-g", "10", "-c:a", "pcm_s16le",
        ];
        arguments.extend(options);
        arguments.push(name);
        self.build(&arguments);
        self.directory.0.join(name)
    }

    /// The file whose times start at 10 s.
    fn matroska(&self, tenths: usize) -> PathBuf {
        let options = ["-c:v", "mpeg4", "-output_ts_offset", "10"];
        self.make("a.mkv", tenths, &options)
    }

    fn decode(&self, facts: &Value, request: &Request) -> Result<Output, Failure> {
        let cancel = AtomicBool::new(false);
        let stop = Stop::new(&cancel, LONG);
        let ffmpeg = self.ffmpeg.clone();
        decode_with(&source(facts), request, &self.recent, stop, || Some(ffmpeg))
    }

    fn pictures(&self, facts: &Value, request: &Request) -> Vec<Vec<u8>> {
        match self.decode(facts, request) {
            Ok(Output::Frames(pictures)) => pictures,
            other => panic!("{:?}", other.err()),
        }
    }

    fn samples(&self, facts: &Value, request: &Request) -> Vec<i16> {
        let file = match self.decode(facts, request) {
            Ok(Output::Audio(file)) => file,
            other => panic!("{:?}", other.err()),
        };
        file[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| i16::from_le_bytes(*pair))
            .collect()
    }

    /// The number that the JPEG `picture` shows.
    fn number(&self, picture: &[u8]) -> usize {
        self.directory.write("a.jpg", picture);
        let input = ["-f", "mjpeg", "-i", "a.jpg"];
        let output = ["-f", "rawvideo", "-pix_fmt", "rgb24", "pipe:1"];
        let pixels = self.ffmpeg(&[&input[..], &output[..]].concat()).stdout;
        let (width, height) = size(picture);
        assert_eq!(pixels.len(), width * height * 3);
        let digit = |x: usize| {
            // 20 levels of the limited range are 23.3 levels of the full one.
            let red = pixels[(height / 2 * width + x) * 3];
            (f64::from(red) / 23.3).round() as usize
        };
        digit(width / 4) * 10 + digit(width * 3 / 4)
    }

    fn numbers(&self, facts: &Value, times_ms: &[u64]) -> Vec<usize> {
        let pictures = self.pictures(facts, &frames(times_ms, 512));
        pictures
            .iter()
            .map(|picture| self.number(picture))
            .collect()
    }
}

/// The width and the height in the frame header of a JPEG.
fn size(picture: &[u8]) -> (usize, usize) {
    let number = |at: usize| usize::from(u16::from_be_bytes([picture[at], picture[at + 1]]));
    let mut at = 2;
    while !matches!(picture[at + 1], 0xC0..=0xC2) {
        at += 2 + number(at + 2);
    }
    (number(at + 7), number(at + 5))
}

/// Check that `samples` hold the sound from the tenth `first` on, near both ends of each 100 ms.
fn assert_levels(samples: &[i16], first: usize) {
    for (index, tenth) in samples.as_chunks::<1600>().0.iter().enumerate() {
        let expected = level(first + index);
        for at in [100, 800, 1500] {
            let found = tenth[at];
            assert!(
                (found - expected).abs() < 60,
                "{index}: {found}, not {expected}"
            );
        }
    }
}

/// Check the seconds of `samples` that `tones` names with their tone of [`Studio::joined_tones`] in Hz.
/// Each one must have its tone from its start to its end, and at its level.
fn assert_tones(samples: &[i16], tones: &[(usize, usize)]) {
    let second = SAMPLE_RATE as usize;
    for &(from, tone) in tones {
        let sound = &samples[from * second..][..second];
        // The number of the times at which the sound goes up through 0.
        let ups = sound.windows(2).filter(|pair| pair[0] < 0 && pair[1] >= 0);
        let ups = ups.count();
        assert!(ups.abs_diff(tone) <= 1, "{ups} Hz at {from} s");
        // 0.4 of the full scale is 13107. A sum of two channels that is too loud has 18536.
        let peak = sound.iter().map(|sample| sample.unsigned_abs()).max();
        let peak = peak.unwrap();
        assert!((11_500..14_500).contains(&peak), "{peak} at {from} s");
    }
}

#[test]
fn a_picture_is_the_first_frame_at_or_after_its_time() {
    let Some(studio) = Studio::open() else {
        return;
    };
    let facts = facts(&studio.matroska(90));
    // The first one needs a seek, and the times are in no order.
    assert_eq!(
        studio.numbers(&facts, &[8050, 0, 150, 200, 8900]),
        [81, 0, 2, 2, 89]
    );
    // The last frame starts at 8900 ms, and the source ends at 9000 ms.
    let behind = studio.decode(&facts, &frames(&[8950], 512));
    assert!(matches!(
        behind,
        Err(Failure::OutOfRange | Failure::DecodeFailed)
    ));
}

#[test]
fn a_picture_has_the_display_size_up_to_the_longest_edge() {
    let Some(studio) = Studio::open() else {
        return;
    };
    let options = [
        "-vf",
        "setsar=2",
        "-c:v",
        "mpeg4",
        "-output_ts_offset",
        "10",
    ];
    let wide = facts(&studio.make("wide.mkv", 90, &options));
    for (max_edge, expected) in [(1024, (128, 32)), (64, (64, 16))] {
        let pictures = studio.pictures(&wide, &frames(&[0], max_edge));
        assert_eq!(size(&pictures[0]), expected);
    }

    studio.make("flat.mov", 90, &["-c:v", "mpeg4"]);
    let turn = [
        "-display_rotation",
        "90",
        "-i",
        "flat.mov",
        "-c",
        "copy",
        "turned.mov",
    ];
    // FFmpeg 5 and older have no such option.
    if studio.ffmpeg(&turn).status.success() {
        let mut turned = facts(&studio.directory.0.join("turned.mov"));
        turned["startPts"] = json!("0");
        turned["endPts"] = json!(null);
        turned["formatStartTime"] = json!(null);
        let pictures = studio.pictures(&turned, &frames(&[0], 1024));
        assert_eq!(size(&pictures[0]), (32, 64));
    }
}

#[test]
fn a_sound_starts_at_its_time_and_ends_with_the_source() {
    let Some(studio) = Studio::open() else {
        return;
    };
    let facts = facts(&studio.matroska(90));
    for (start_ms, duration_ms, length) in [(0, 300, 300), (8000, 500, 500), (8800, 1000, 200)] {
        let samples = studio.samples(&facts, &audio(start_ms, duration_ms));
        assert_eq!(samples.len(), length * 16);
        assert_levels(&samples, start_ms as usize / 100);
    }
}

#[test]
fn a_sound_is_silent_where_the_source_has_none() {
    let Some(studio) = Studio::open() else {
        return;
    };
    // The sound ends at 6 s, and the pictures at 9 s.
    let facts = facts(&studio.matroska(60));
    let samples = studio.samples(&facts, &audio(5900, 300));
    assert_eq!(samples.len(), 300 * 16);
    assert_levels(&samples[..1600], 59);
    assert!(samples[1700..].iter().all(|sample| *sample == 0));
    let samples = studio.samples(&facts, &audio(8000, 100));
    assert_eq!(samples, [0; 1600]);
}

#[test]
fn a_sound_that_starts_later_stays_at_its_time() {
    let Some(studio) = Studio::open() else {
        return;
    };
    studio.matroska(60);
    // The source starts at 10 s. The stream 2 starts 3 s behind that, and the stream 3 13 h behind it.
    // Filters move the sounds, because FFmpeg ignores `-itsoffset` for these raw inputs.
    #[rustfmt::skip]
    let arguments = [
        "-copyts", "-i", "a.mkv",
        "-f", "s16le", "-ar", "48000", "-i", "sound",
        "-f", "s16le", "-ar", "48000", "-i", "sound",
        "-map", "0", "-map", "1", "-map", "2", "-c:v", "copy", "-c:a", "pcm_s16le",
        "-filter:a:1", "asetpts=PTS+13/TB", "-filter:a:2", "asetpts=PTS+46810/TB", "late.mkv",
    ];
    studio.build(&arguments);
    let first = facts(&studio.directory.0.join("late.mkv"));

    let delayed = changed(first.clone(), &json!({ "audioStreamIndex": 2 }));
    let samples = studio.samples(&delayed, &audio(2900, 300));
    assert_eq!(samples.len(), 300 * 16);
    assert!(samples[..1500].iter().all(|sample| *sample == 0));
    assert_levels(&samples[1600..], 0);

    // FFmpeg gives the first frame of this stream also to a run that ends hours in front of it.
    let late = changed(first, &json!({ "audioStreamIndex": 3 }));
    let open = changed(late.clone(), &json!({ "endPts": null }));
    for start_ms in [0, 8000] {
        let samples = studio.samples(&late, &audio(start_ms, 300));
        assert_eq!(samples.len(), 300 * 16);
        assert!(samples.iter().all(|sample| *sample == 0), "{start_ms}");
        let output = studio.decode(&open, &audio(start_ms, 300));
        assert_eq!(output, Err(Failure::OutOfRange), "{start_ms}");
    }
}

#[test]
fn a_short_sound_without_a_known_end_stops_at_its_last_sample() {
    let Some(studio) = Studio::open() else {
        return;
    };
    // The sound has 100 ms.
    let open = changed(facts(&studio.matroska(1)), &json!({ "endPts": null }));
    let samples = studio.samples(&open, &audio(0, 1000));
    assert!(samples.len().abs_diff(1600) <= 2, "{}", samples.len());
    assert!((samples[800] - level(0)).abs() < 60, "{}", samples[800]);
    let behind = studio.decode(&open, &audio(200, 100));
    assert_eq!(behind, Err(Failure::OutOfRange));
}

/// The seconds of a whole file of [`Studio::joined_tones`] that [`assert_tones`] checks.
const JOINED: [(usize, usize); 6] = [(1, 300), (2, 300), (3, 300), (6, 600), (7, 600), (8, 600)];
/// The samples that such a file can have: 9.9 s to 10.3 s. The encoders add some.
const JOINED_LENGTH: std::ops::Range<usize> = 158_400..164_800;

#[test]
fn a_change_of_the_format_makes_no_silence_and_no_delay() {
    let Some(studio) = Studio::open() else {
        return;
    };
    // The sample rate and the channels change at 5 s.
    let options = "-c:a mp2 -f mp2";
    let parts = [(44_100, 1, options), (48_000, 2, options)];
    let changes = json!({
        "startPts": "0", "endPts": null, "formatStartTime": null,
        "videoStreamIndex": null, "audioStreamIndex": 0,
    });
    let joined = changed(facts(&studio.joined_tones("joined.mp2", parts)), &changes);
    let samples = studio.samples(&joined, &audio(0, 15_000));
    assert!(JOINED_LENGTH.contains(&samples.len()), "{}", samples.len());
    assert_tones(&samples, &JOINED);

    // The change lies in the sound, and then in the part that a run reads in front of it.
    let samples = studio.samples(&joined, &audio(3000, 4000));
    assert_eq!(samples.len(), 4000 * 16);
    assert_tones(&samples, &[(0, 300), (1, 300), (3, 600)]);
    let samples = studio.samples(&joined, &audio(7000, 2000));
    assert_eq!(samples.len(), 2000 * 16);
    assert_tones(&samples, &[(0, 600), (1, 600)]);
}

#[test]
fn a_change_of_the_rate_in_an_mpeg_ts_makes_no_silence() {
    let Some(studio) = Studio::open() else {
        return;
    };
    // The file starts 1024 samples in front of -4 s. The muxer moves each time by 1.4 s, and the encoder
    // puts 1024 samples in front of the sound.
    let options = |offset: &str| {
        format!("-c:a aac -output_ts_offset {offset} -avoid_negative_ts disabled -f mpegts")
    };
    let (first, second) = (options("-5.4"), options("-0.4"));
    let parts = [(48_000, 1, first.as_str()), (24_000, 1, second.as_str())];
    let changes = json!({
        "timeBase": { "n": 1, "d": 48_000 }, "startPts": "-193024", "endPts": null,
        "formatStartTime": { "n": -193_024, "d": 48_000 },
        "videoStreamIndex": null, "audioStreamIndex": 0, "mpegTs": true,
    });
    let joined = changed(facts(&studio.joined_tones("joined.ts", parts)), &changes);
    let samples = studio.samples(&joined, &audio(0, 15_000));
    assert!(JOINED_LENGTH.contains(&samples.len()), "{}", samples.len());
    assert_tones(&samples, &JOINED);
}

#[test]
fn an_flv_is_read_from_a_keyframe() {
    let Some(studio) = Studio::open() else {
        return;
    };
    let options = ["-c:v", "flv", "-ar", "44100", "-output_ts_offset", "10"];
    let path = studio.make("a.flv", 90, &options);
    let facts = facts(&path);
    assert_eq!(studio.numbers(&facts, &[8050, 0, 150]), [81, 0, 2]);
    // This request reads with what the last one learned.
    assert!(!studio.recent.is_empty());
    assert_levels(&studio.samples(&facts, &audio(8000, 500)), 80);

    let cancel = AtomicBool::new(false);
    let stop = Stop::new(&cancel, LONG);
    let recording = Recording::open(&path, fs::metadata(&path).unwrap().len(), &stop);
    let recording = recording.ok().flatten().unwrap();
    let slice = recording.slice(Rational::new(18, 1).unwrap(), &stop).ok();
    // The keyframe 5 s in front of the time, and not the start of the file.
    assert_eq!(slice.unwrap().start_ms, Some(13_000));
}

#[test]
fn a_file_that_holds_no_media_or_names_another_file_fails() {
    let Some(studio) = Studio::open() else {
        return;
    };
    let media = studio.matroska(90);
    let list = format!("ffconcat version 1.0\nfile '{}'\n", media.display());
    let playlist = "#EXTM3U\n#EXT-X-TARGETDURATION:9\n#EXTINF:9,\na.mkv\n#EXT-X-ENDLIST\n";
    for bytes in ["not a video", &list, playlist] {
        let path = studio.directory.write("b.mkv", bytes.as_bytes());
        for request in [frames(&[0], 512), audio(0, 100)] {
            let output = studio.decode(&facts(&path), &request);
            assert_eq!(output, Err(Failure::DecodeFailed));
        }
    }
}
