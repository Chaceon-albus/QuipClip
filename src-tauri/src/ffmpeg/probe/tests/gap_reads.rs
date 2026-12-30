//! The runs of ffprobe that read the gaps of the audio: their ranges, their slices, their
//! progress and their failures.

use super::*;

/// The interval and the offset of the slice of each run of a read of `ranges`, for the slices
/// from `offsets`.
fn runs_of(
    ranges: &[(Option<Rational>, Rational)],
    offsets: &[u64],
) -> Vec<(Option<String>, Option<u64>)> {
    let flv = FlvInput::with_one_head(0, 1_000, offsets);
    joined_slices(ranges, (!offsets.is_empty()).then_some(&flv))
        .into_iter()
        .map(|(start, end, slice)| {
            let interval = read_interval_argument((start, end));
            (interval, slice.map(|slice| slice.offset))
        })
        .collect()
}

fn run(interval: &str, offset: Option<u64>) -> (Option<String>, Option<u64>) {
    (Some(interval.to_owned()), offset)
}

#[test]
fn the_runs_join_overlapping_ranges_in_order_and_round_outward() {
    let ranges = [
        (Some(seconds("60")), seconds("62.5")),
        (Some(seconds("0")), seconds("2")),
        (Some(seconds("1")), seconds("3")),
        (Some(seconds("3")), seconds("4")),
        (Some(seconds("-1.5")), seconds("-1")),
        (
            Some(Rational::new(301, 3).unwrap()),
            Rational::new(302, 3).unwrap(),
        ),
    ];
    assert_eq!(
        runs_of(&ranges, &[]),
        vec![
            run("-1.500001%-0.999999", None),
            run("-0.000001%4.000001", None),
            run("59.999999%62.500001", None),
            run("100.333332%100.666668", None),
        ]
    );
}

#[test]
fn a_bound_of_a_request_is_a_whole_microsecond_for_each_time_base() {
    let time = |num, den| Rational::new(num, den).unwrap();
    for (start, end, interval) in [
        (time(5, 1), time(6, 1), "4.999999%6.000001"),
        (time(-7, 2), time(-1, 1), "-3.500001%-0.999999"),
        // No whole microseconds: 1/3 s and 2/3 s, on both sides of zero.
        (time(1, 3), time(2, 3), "0.333332%0.666668"),
        (time(-2, 3), time(-1, 3), "-0.666668%-0.333332"),
        // Exactly between two microseconds. The half rounds away from zero.
        (time(5, 2_000_000), time(5, 2_000_000), "0.000002%0.000004"),
        (
            time(-5, 2_000_000),
            time(-5, 2_000_000),
            "-0.000004%-0.000002",
        ),
        (
            time(1, 2_000_000),
            time(-1, 2_000_000),
            "-0.000001%0.000001",
        ),
        // A time base of 1/1000000007, 9228 s behind the start. The sum of this end and 1 µs
        // has a numerator above `i64::MAX`.
        (
            time(5, 1),
            time(9_228_033_397_930, 1_000_000_007),
            "4.999999%9228.033334",
        ),
    ] {
        let range = (Some(start), end);
        assert_eq!(read_interval_argument(range).as_deref(), Some(interval));
        // The bounds of the counted ranges are the same.
        let (start, end) = interval.split_once('%').unwrap();
        let bounds = (Some(seconds(start)), seconds(end));
        assert_eq!(requested_range(range), Some(bounds));
    }
    // More microseconds than an `i64` holds.
    assert_eq!(requested_range((None, time(i64::MAX, 1))), None);
    assert_eq!(requested_range((Some(time(i64::MIN, 1)), time(1, 1))), None);
}

#[test]
fn a_range_without_a_start_is_the_first_run() {
    let none = |end| (None, seconds(end));
    let some = |start, end| (Some(seconds(start)), seconds(end));
    // It joins what starts at or before its end, whatever the start: also in front of zero.
    let ranges = [
        some("20", "30"),
        some("7", "9"),
        none("7"),
        none("3"),
        some("-4", "-2"),
    ];
    assert_eq!(
        runs_of(&ranges, &[900, 70, 40, 13, 50]),
        vec![
            run("%9.000001", Some(13)),
            run("19.999999%30.000001", Some(900))
        ]
    );
    let apart = [some("7.1", "9"), none("7")];
    assert_eq!(
        runs_of(&apart, &[70, 13]),
        vec![
            run("%7.000001", Some(13)),
            run("7.099999%9.000001", Some(70))
        ]
    );
}

#[test]
fn two_ranges_that_touch_give_one_run_and_with_a_time_between_them_they_give_two() {
    for (second, runs) in [("30", 1), ("30.1", 2)] {
        let ranges = [
            (Some(seconds("15")), seconds("30")),
            (Some(seconds(second)), seconds("40")),
        ];
        assert_eq!(runs_of(&ranges, &[]).len(), runs);
        assert_eq!(runs_of(&ranges, &[100, 200]).len(), runs);
    }
}

/// The length of the command of a read of the audio gaps, as the export measures a command
/// line.
fn gap_read_length(interval: &str, input: &str) -> usize {
    let arguments: Vec<String> = audio_gap_arguments("99", interval, OsStr::new(input))
        .iter()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    crate::ffmpeg::export::arguments::command_line_length(&arguments)
}

/// A path of 259 characters, the longest that Windows accepts without the extended-length
/// prefix, ending in `suffix`.
fn longest_windows_path(suffix: &str) -> String {
    let head = r"C:\Users\alexandra.whitfield\Videos\Captures\";
    format!(
        "{head}{}{suffix}",
        "a".repeat(259 - head.len() - suffix.len())
    )
}

#[test]
fn a_run_of_the_gap_read_fits_the_windows_budget() {
    use crate::ffmpeg::export::arguments::WINDOWS_COMMAND_LINE_BUDGET;
    use crate::ffmpeg::export::flv_input::head_name;
    use crate::ffmpeg::export::inputs::MAX_EXPORT_INPUTS;

    // The widest bounds that the code writes have thirteen integer digits, a sign and six
    // decimals. A bound with more integer digits does not survive the move of 1 microsecond in
    // an `i64` rational, so the code does not write it.
    let range_at = |start: Rational| {
        let end = start.add(Rational::new(1, 1).unwrap()).unwrap();
        read_interval_argument((Some(start), end))
    };
    let thirteen_digits = Rational::new(-9_200_000_000_000_000_001, 1_000_000).unwrap();
    let interval = range_at(thirteen_digits).unwrap();
    assert!(interval
        .split('%')
        .all(|bound| bound.len() == "-9200000000000.000000".len()));
    assert_eq!(
        range_at(Rational::new(-20_000_000_000_001, 2).unwrap()),
        None
    );
    // No bound is longer than an `i64` of seconds with six decimals, which is 27 characters, so
    // this measures at that width, whatever the rational.
    let widest_bound = format!("-{}.000000", i64::MAX);
    let widest = format!("{widest_bound}%{widest_bound}");
    assert!(interval.len() < widest.len());
    let source = longest_windows_path(".mkv");
    let length = gap_read_length(&widest, &source);
    // `cargo test -- --nocapture` prints the lengths.
    println!("gap read: {length} bytes");
    assert!(length <= WINDOWS_COMMAND_LINE_BUDGET, "{length} bytes");

    // A run on an FLV source opens a slice: the widest head in a work directory of 259
    // characters, the widest offsets and the widest source. Each input can have a head of its
    // own, whose number is then below the limit of inputs (ADR 098).
    let number = MAX_EXPORT_INPUTS - 1;
    let head = longest_windows_path(&format!("\\{}", head_name(number)));
    let flv = FlvInput::with_one_head(number, u64::MAX, &[u64::MAX - 1]);
    // The full path of the head stands in the place of its name, as in `preparation_url`.
    let slice = InputSlice {
        head_name: head,
        ..flv.slices[0].clone()
    };
    let url = flv.url(&slice, Path::new(&source));
    let length = gap_read_length(&format!("%{widest_bound}"), &url);
    println!("FLV gap read: {length} bytes");
    assert!(length <= WINDOWS_COMMAND_LINE_BUDGET, "{length} bytes");
}

#[test]
fn a_run_on_an_flv_opens_the_earliest_slice_of_its_ranges() {
    // The ranges and the slices have the order of the inputs. The ranges that overlap or touch
    // give one run, which reads from the earliest of their slices.
    let ranges = [
        (Some(seconds("60")), seconds("62.5")),
        (Some(seconds("0")), seconds("2")),
        (Some(seconds("1")), seconds("3")),
        (Some(seconds("3")), seconds("4")),
    ];
    let slice = |offset: u64, head: &str| InputSlice {
        offset,
        start_ms: None,
        head_name: head.to_owned(),
        other_audio_config: false,
    };
    // Each run has the head of its slice, wherever that slice is in the list, and whatever the
    // names of the heads are (ADR 098).
    let mut flv = FlvInput::with_one_head(0, 10_000, &[]);
    flv.slices = vec![
        slice(9_000, "h2.flv"),
        slice(500, "h1.flv"),
        slice(100, "h3.flv"),
        slice(800, "h1.flv"),
    ];
    let at = |start, end| (Some(seconds(start)), seconds(end));
    assert_eq!(
        joined_slices(&ranges, Some(&flv)),
        vec![
            (at("0", "4").0, at("0", "4").1, Some(&flv.slices[2])),
            (at("60", "62.5").0, at("60", "62.5").1, Some(&flv.slices[0])),
        ]
    );
    assert_eq!(joined_slices(&[], Some(&flv)), vec![]);
}

#[test]
fn the_start_of_a_slice_answers_its_picture_and_its_audio_frames() {
    let csv = b"audio,1,2.008000,1024\n\
                audio,1,N/A,1024\n\
                video,0,2.067000,1280,720\n\
                video,0,2.100000,640,360\n\
                audio,1,2.051000,1024\n\
                audio,2,2.051000,1024\n\
                data,3,2.0,,\n\
                0,video\n\
                1,audio,44100\n\
                2,audio,48000\n";
    let start = parse_slice_start(csv, 0, Some(1), true).unwrap();
    assert!(start.clean);
    // The first frame of the video stream counts.
    assert_eq!(start.picture, Some((1280, 720)));
    assert_eq!(
        start.audio,
        vec![
            DecodedAudioFrame {
                pts: Some(seconds("2.008")),
                nb_samples: 1024,
            },
            DecodedAudioFrame {
                pts: None,
                nb_samples: 1024,
            },
            DecodedAudioFrame {
                pts: Some(seconds("2.051")),
                nb_samples: 1024,
            },
        ]
    );
    // The rate of the audio stream of the question, not of another one.
    assert_eq!(start.audio_rate, Some(44_100));
    for unknown in [&b"1,audio,0\n"[..], b"1,audio,N/A\n", b"0,video\n"] {
        let start = parse_slice_start(unknown, 0, Some(1), true).unwrap();
        assert_eq!(start.audio_rate, None);
    }
    let video_only = parse_slice_start(csv, 0, None, false).unwrap();
    assert!(video_only.audio.is_empty());
    assert_eq!(video_only.audio_rate, None);
    assert!(!video_only.clean);
    assert_eq!(
        parse_slice_start(b"", 0, Some(1), true).unwrap(),
        SliceStart {
            picture: None,
            audio: vec![],
            audio_rate: None,
            clean: true,
        }
    );
    assert!(parse_slice_start(b"video,0,2.0,N/A,N/A\n", 0, None, true).is_err());
    assert!(parse_slice_start(b"audio,1,2.0,many\n", 0, Some(1), true).is_err());
    assert!(parse_slice_start(b"audio,x,2.0,1024\n", 0, Some(1), true).is_err());
}

#[test]
fn a_frames_probe_run_reports_the_failures_of_every_probe() {
    let run_of = |end, csv: &str| ProbeRun {
        end,
        stdout: Some(run_of_lines(&frame_lines(csv), 1000)),
        stderr: b"a warning".to_vec(),
    };
    let run = |end| run_of(end, "1,1000\n3,1000\n");
    let exited = |code| {
        ProbeEnd::Exited(ProbeExit {
            code: Some(code),
            success: code == 0,
        })
    };
    assert_eq!(
        finish_frames_run(run(exited(0)), PROBE_TIMEOUT)
            .map(|run| without_formats(answer_of(run).unwrap()))
            .unwrap(),
        AudioFrames {
            gaps: vec![gap(None, "1"), gap(Some("2"), "3")],
            fine_gaps: vec![gap(None, "1"), gap(Some("2"), "3")],
            end: Some(seconds("4")),
            longest_frame: Some(seconds("1")),
            formats: vec![],
        }
    );
    assert!(matches!(
        finish_frames_run(run(ProbeEnd::TimedOut), PROBE_TIMEOUT),
        Err(ProbeError::TimedOut {
            timeout: PROBE_TIMEOUT,
            ..
        })
    ));
    assert!(matches!(
        finish_frames_run(run(ProbeEnd::Canceled), PROBE_TIMEOUT),
        Err(ProbeError::Canceled)
    ));
    // A process that failed reports that, also when its last line cannot be read.
    assert!(matches!(
        finish_frames_run(run_of(exited(1), "1,10"), PROBE_TIMEOUT),
        Err(ProbeError::ProcessFailed { code: Some(1), .. })
    ));
    assert!(matches!(
        finish_frames_run(run_of(exited(1), "no frame"), PROBE_TIMEOUT),
        Err(ProbeError::ProcessFailed { code: Some(1), .. })
    ));
    for end in [exited(0), ProbeEnd::Refused] {
        assert!(matches!(
            finish_frames_run(run_of(end, "no frame"), PROBE_TIMEOUT),
            Err(ProbeError::Parse { stderr, .. }) if stderr == b"a warning"
        ));
    }
    // A reader that panicked read no answer.
    let panicked = ProbeRun {
        end: exited(0),
        stdout: None,
        stderr: Vec::new(),
    };
    assert!(matches!(
        finish_frames_run(panicked, PROBE_TIMEOUT),
        Err(ProbeError::Parse { .. })
    ));
}

/// Run [`probe_audio_gaps`] with the script `script` as ffprobe, on one range, within
/// `timeout`, and give its answer and the time it took.
#[cfg(unix)]
fn gaps_from_script(
    script: &str,
    timeout: Duration,
    cancel: &AtomicBool,
) -> (Result<AudioFrames, ProbeError>, Duration) {
    let (directory, program) = fake_ffprobe(script);
    let range = (Some(seconds("0")), seconds("20000"));
    let started = Instant::now();
    let answer = probe_audio_gaps(
        &program,
        &directory.path.join("source.mkv"),
        &AudioGapRead {
            stream_index: 1,
            sample_rate: 1000,
            ranges: &[range],
            counted: &[range],
            input_ends: &[],
            min_gap: seconds("0.1"),
            flv: None,
            timeout,
            check: &SourceCheck::alone(&[range]),
        },
        cancel,
    );
    (answer, started.elapsed())
}

#[cfg(unix)]
#[test]
fn each_run_measures_the_audio_behind_the_last_out_points_of_its_own_range() {
    use crate::ffmpeg::audio_formats::has_open_end;
    // Two joined ranges. The audio of the first one goes on up to 20 s. The one of the second
    // one stops at 108 s, or it has no frame.
    let script = |second: &str| {
        format!(
            "#!/bin/sh\ncase \"$*\" in\n*' 0.999999%'*) seconds='1 19' ;;\n\
             *) seconds='{second}' ;;\nesac\n\
             [ -z \"$seconds\" ] || for at in $(seq $seconds); do\n\
             echo \"$at,0,fltp,1000,2,stereo\"\ndone\n"
        )
    };
    let range = |start, end| (Some(seconds(start)), seconds(end));
    let ranges = [range("95", "122"), range("1", "17"), range("5", "20")];
    for (second, outs, open) in [
        ("95 107", ["8", "110", "5"], [false, true]),
        ("95 107", ["8", "106", "5"], [false, false]),
        ("95 107", ["8", "107.5", "20"], [true, true]),
        ("", ["8", "110", "5"], [false, true]),
    ] {
        let (directory, program) = fake_ffprobe(&script(second));
        let frames = probe_audio_gaps(
            &program,
            &directory.path.join("source.ts"),
            &AudioGapRead {
                stream_index: 1,
                sample_rate: 1000,
                ranges: &ranges,
                counted: &ranges,
                input_ends: &outs.map(seconds),
                min_gap: seconds("0.1"),
                flv: None,
                timeout: PROBE_TIMEOUT,
                check: &SourceCheck::alone(&ranges),
            },
            &AtomicBool::new(false),
        )
        .unwrap();
        let found = [0, 1].map(|range| has_open_end(&frames.formats[range..=range], None));
        assert_eq!(found, open, "{second} {outs:?}");
        // The file ends at the end of the second range.
        let end = Some(seconds("122"));
        assert!(!has_open_end(&frames.formats[1..], end));
    }
}

#[cfg(unix)]
#[test]
fn a_read_of_the_gaps_takes_an_answer_longer_than_the_capture_limit() {
    // 5000 frames of 1 s with a gap of 1 s behind each, on lines of 4000 bytes: 20 MB. The last
    // line has no line end.
    let script = "#!/bin/sh\nexec awk 'BEGIN { \
                  pad = sprintf(\"%3980s\", \"\"); gsub(/ /, \",\", pad); \
                  for (i = 0; i < 5000; i++) printf \"%d,0,fltp,1000,2,stereo%s\\n\", 2 * i, pad; \
                  printf \"10000,0,fltp,1000,2,stereo\" }'\n";
    let (answer, _) = gaps_from_script(script, PROBE_TIMEOUT, &AtomicBool::new(false));
    let frames = answer.unwrap();
    const { assert!(5000 * 3980 > STDOUT_CAPTURE_LIMIT) };
    assert_eq!(frames.gaps.len(), 5001);
    assert_eq!(frames.fine_gaps, frames.gaps);
    assert_eq!(frames.gaps[5000], gap(Some("9999"), "10000"));
    assert_eq!(frames.end, Some(seconds("10001")));
    assert_eq!(frames.longest_frame, Some(seconds("1")));
}

#[cfg(unix)]
#[test]
fn a_read_of_the_gaps_ends_at_its_deadline_and_at_a_stop() {
    // A process that writes more than a pipe holds and then waits, as an ffprobe on a share
    // that stops answering does.
    let script = "#!/bin/sh\ni=0\nwhile [ $i -lt 20000 ]; do\n  \
                  echo \"$i.000000,0,fltp,1000,2,stereo\"\n  i=$((i + 1))\ndone\nexec /bin/sleep 20\n";
    let limit = Duration::from_millis(1500);
    let (answer, took) = gaps_from_script(script, limit, &AtomicBool::new(false));
    assert!(
        matches!(answer, Err(ProbeError::TimedOut { timeout, .. }) if timeout == limit),
        "{answer:?}"
    );
    assert!(took >= limit && took < Duration::from_secs(8), "{took:?}");

    let cancel = AtomicBool::new(false);
    let (answer, took) = thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(Duration::from_millis(300));
            cancel.store(true, Ordering::SeqCst);
        });
        gaps_from_script(script, Duration::from_secs(3600), &cancel)
    });
    assert!(matches!(answer, Err(ProbeError::Canceled)), "{answer:?}");
    assert!(took < Duration::from_secs(8), "{took:?}");
}

#[cfg(unix)]
#[test]
fn a_read_of_the_gaps_ends_at_once_at_a_line_that_is_no_frame() {
    for script in [
        // A process that goes on for a long time behind the line.
        "#!/bin/sh\necho 1.0,1000\necho no frame\nexec /bin/sleep 20\n",
        // A process that writes one line for good.
        "#!/bin/sh\nexec tr '\\0' a < /dev/zero\n",
    ] {
        let (answer, took) =
            gaps_from_script(script, Duration::from_secs(3600), &AtomicBool::new(false));
        assert!(
            matches!(answer, Err(ProbeError::Parse { .. })),
            "{answer:?}"
        );
        assert!(took < Duration::from_secs(8), "{took:?}");
    }
}

#[cfg(unix)]
#[test]
fn a_run_that_fails_ends_the_runs_that_work() {
    // The run for the first range goes on for 60 s. The others fail after half a second: with
    // their exit code, and with a line that is no frame.
    let answer_after = |failure: &str| {
        let started = Instant::now();
        let answer = gaps_from_slices(
            &format!(
                "case $interval in\n\
                 %10.*) exec /bin/sleep 60 ;;\n\
                 *) /bin/sleep 0.5; {failure} ;;\nesac\n"
            ),
            Duration::from_secs(3600),
        );
        let took = started.elapsed();
        assert!(took < Duration::from_secs(20), "{took:?}");
        answer
    };
    let exit = answer_after("exit 3");
    assert!(
        matches!(exit, Err(ProbeError::ProcessFailed { code: Some(3), .. })),
        "{exit:?}"
    );
    let line = answer_after("echo no frame; exec /bin/sleep 60");
    assert!(matches!(line, Err(ProbeError::Parse { .. })), "{line:?}");
}

#[cfg(unix)]
#[test]
fn a_reader_of_stdout_that_panics_ends_a_child_that_goes_on() {
    let (_directory, program) = fake_ffprobe("#!/bin/sh\nexec /bin/sleep 20\n");
    let started = Instant::now();
    let run = run_probe_process_with(
        &program,
        &[],
        Duration::from_secs(3600),
        PROBE_POLL_INTERVAL,
        &[],
        |_, _| -> Result<RangeFrames, ProbeParseError> {
            panic!("the panic of the test of the reader")
        },
    )
    .unwrap();
    let took = started.elapsed();
    assert!(took < Duration::from_secs(8), "{took:?}");
    assert!(matches!(run.end, ProbeEnd::Refused), "{:?}", run.end);
    assert!(run.stdout.is_none());
    assert!(matches!(
        finish_frames_run(run, PROBE_TIMEOUT),
        Err(ProbeError::Parse { .. })
    ));
}

/// Run [`probe_audio_gaps`] on the slices of three ranges that do not touch, with the script
/// `script` as ffprobe, which finds the interval of its run in `$interval`.
#[cfg(unix)]
fn gaps_from_slices(script: &str, timeout: Duration) -> Result<AudioFrames, ProbeError> {
    gaps_and_check_from_slices(script, timeout, &AtomicBool::new(false), |_| ()).0
}

/// [`gaps_from_slices`], and what `watch` answers. It gets the check of the read and runs at the
/// same time as the read.
#[cfg(unix)]
fn gaps_and_check_from_slices<T>(
    script: &str,
    timeout: Duration,
    cancel: &AtomicBool,
    watch: impl FnOnce(&SourceCheck) -> T,
) -> (Result<AudioFrames, ProbeError>, T) {
    let (directory, program) = fake_ffprobe(&format!(
        "#!/bin/sh\nwhile [ \"$1\" != -read_intervals ]; do shift; done\ninterval=$2\n{script}"
    ));
    let flv = FlvInput::with_one_head(0, 9000, &[100, 200, 300]);
    let ranges = [
        (Some(seconds("0")), seconds("10")),
        (Some(seconds("20")), seconds("30")),
        (Some(seconds("40")), seconds("50")),
    ];
    let check = SourceCheck::alone(&ranges);
    thread::scope(|scope| {
        let read = scope.spawn(|| {
            probe_audio_gaps(
                &program,
                &directory.path.join("source.flv"),
                &AudioGapRead {
                    stream_index: 1,
                    sample_rate: 1000,
                    ranges: &ranges,
                    counted: &ranges,
                    input_ends: &[],
                    min_gap: seconds("0.1"),
                    flv: Some((&flv, &directory.path)),
                    timeout,
                    check: &check,
                },
                cancel,
            )
        });
        let watched = watch(&check);
        (read.join().unwrap(), watched)
    })
}

#[cfg(unix)]
#[test]
fn each_read_of_the_gaps_opens_its_slice_with_the_head_of_that_slice() {
    let (directory, program) =
        fake_ffprobe("#!/bin/sh\necho \"$*\" >> \"$0.runs\"\necho 1,0,fltp,1000,2,stereo\n");
    // The second and the third range overlap, and the earliest slice of the two is the one of
    // the second range. No run takes the head of the slice at byte 200 (ADR 098).
    let ranges = [
        (Some(seconds("40")), seconds("50")),
        (Some(seconds("0")), seconds("10")),
        (Some(seconds("8")), seconds("12")),
    ];
    let mut flv = FlvInput::with_one_head(0, 9000, &[300, 100, 200]);
    flv.slices[0].head_name = "h4.flv".to_owned();
    flv.slices[2].head_name = "h3.flv".to_owned();
    let source = directory.path.join("source.flv");
    probe_audio_gaps(
        &program,
        &source,
        &AudioGapRead {
            stream_index: 1,
            sample_rate: 1000,
            ranges: &ranges,
            counted: &ranges,
            input_ends: &[],
            min_gap: seconds("0.1"),
            flv: Some((&flv, &directory.path)),
            timeout: Duration::from_secs(20),
            check: &SourceCheck::alone(&ranges),
        },
        &AtomicBool::new(false),
    )
    .unwrap();
    let mut name = program.into_os_string();
    name.push(".runs");
    let runs = std::fs::read_to_string(name).unwrap();
    assert_eq!(runs.lines().count(), 2, "{runs}");
    // The two runs work at the same time.
    for (end, head, offset) in [("%12.000001", "h0.flv", 100), ("%50.000001", "h4.flv", 300)] {
        let input = format!(
            "concat:{}|subfile,,start,{offset},end,9000,,:{}",
            directory.path.join(head).display(),
            source.display()
        );
        let run = runs.lines().find(|run| run.contains(end)).unwrap();
        assert!(run.ends_with(&input), "{run}");
    }
}

#[test]
fn the_lines_of_the_frames_tell_how_far_the_read_came() {
    let ends = |csv: &str| {
        let mut ends = Vec::new();
        let lines = frame_lines(csv);
        let fold = fold_at(1000).unwrap();
        read_frame_lines(lines.as_bytes(), fold, |end| ends.push(end)).unwrap();
        ends
    };
    let times = |texts: &[&str]| texts.iter().map(|text| seconds(text)).collect::<Vec<_>>();
    assert_eq!(ends("1,1000\n2,500\n5,1000"), times(&["2", "2.5", "6"]));
    // A frame without a timestamp lies behind the frame in front of it. Before the first
    // timestamp, no frame has a place.
    assert_eq!(
        ends("N/A,1000\nN/A,1000\n3,1000\nN/A,1000\n"),
        times(&["4", "5"])
    );
    assert_eq!(ends(""), []);
}

#[cfg(unix)]
#[test]
fn a_read_of_the_gaps_stores_how_far_it_came_while_it_runs() {
    let (directory, program) =
        fake_ffprobe("#!/bin/sh\nprintf '%s,0,fltp,1000,2,stereo\\n' 0 3 1\nexec /bin/sleep 20\n");
    let ranges = [(Some(seconds("0")), seconds("10"))];
    let check = SourceCheck::alone(&ranges);
    let cancel = AtomicBool::new(false);
    let answer = thread::scope(|scope| {
        let read = scope.spawn(|| {
            probe_audio_gaps(
                &program,
                &directory.path.join("source.mkv"),
                &AudioGapRead {
                    stream_index: 1,
                    sample_rate: 1000,
                    ranges: &ranges,
                    counted: &ranges,
                    input_ends: &[],
                    min_gap: seconds("0.1"),
                    flv: None,
                    timeout: PROBE_TIMEOUT,
                    check: &check,
                },
                &cancel,
            )
        });
        // The process still runs when the value is there.
        let deadline = Instant::now() + Duration::from_secs(10);
        while check.progress() != Some((4_000_000, 10_000_000)) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        let while_it_runs = (check.progress(), read.is_finished());
        cancel.store(true, Ordering::SeqCst);
        (while_it_runs, read.join().unwrap())
    });
    assert_eq!(answer.0, (Some((4_000_000, 10_000_000)), false));
    assert!(matches!(answer.1, Err(ProbeError::Canceled)), "{answer:?}");
}

#[cfg(unix)]
#[test]
fn the_runs_for_the_slices_add_up_and_a_run_that_ended_is_done() {
    // The audio of the first slice ends at 2 s. The run for the second slice reads the slice in
    // front again, and the run for the third one also starts in front of its range. These two
    // go on until the Stop.
    let cancel = AtomicBool::new(false);
    let (answer, progress) = gaps_and_check_from_slices(
        "case $interval in\n\
         %10.*) printf '0,0,fltp,1000,2,stereo\\n1,0,fltp,1000,2,stereo\\n' ;;\n\
         %30.*) printf '9,0,fltp,1000,2,stereo\\n19,0,fltp,2000,2,stereo\\n21,0,fltp,2000,2,stereo\\n'; exec /bin/sleep 20 ;;\n\
         *) printf '20,0,fltp,1000,2,stereo\\n45,0,fltp,1000,2,stereo\\n'; exec /bin/sleep 20 ;;\nesac\n",
        PROBE_TIMEOUT,
        &cancel,
        |check| {
            let expected = Some((10_000_000 + 3_000_000 + 6_000_000, 30_000_000));
            let deadline = Instant::now() + Duration::from_secs(10);
            while check.progress() != expected && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            // Before the Stop, because the Stop ends the other two runs.
            let progress = check.progress();
            cancel.store(true, Ordering::SeqCst);
            (progress, expected)
        },
    );
    assert!(matches!(answer, Err(ProbeError::Canceled)), "{answer:?}");
    assert_eq!(progress.0, progress.1);
}

#[cfg(unix)]
#[test]
fn a_run_that_failed_or_took_too_long_is_done_too() {
    let check_after = |script: &str, timeout| {
        let (directory, program) = fake_ffprobe(script);
        let ranges = [(Some(seconds("0")), seconds("10"))];
        let check = SourceCheck::alone(&ranges);
        let answer = probe_audio_gaps(
            &program,
            &directory.path.join("source.mkv"),
            &AudioGapRead {
                stream_index: 1,
                sample_rate: 1000,
                ranges: &ranges,
                counted: &ranges,
                input_ends: &[],
                min_gap: seconds("0.1"),
                flv: None,
                timeout,
                check: &check,
            },
            &AtomicBool::new(false),
        );
        (answer, check.progress())
    };
    // The read of the source did not end here, so the value stays below the total.
    let done = Some((9_999_999, 10_000_000));
    let failed = check_after(
        "#!/bin/sh\necho 1,0,fltp,1000,2,stereo\nexit 1\n",
        PROBE_TIMEOUT,
    );
    assert!(
        matches!(failed.0, Err(ProbeError::ProcessFailed { .. })),
        "{failed:?}"
    );
    assert_eq!(failed.1, done);
    let late = check_after(
        "#!/bin/sh\necho 1,0,fltp,1000,2,stereo\nexec /bin/sleep 20\n",
        Duration::from_millis(300),
    );
    assert!(
        matches!(late.0, Err(ProbeError::TimedOut { .. })),
        "{late:?}"
    );
    assert_eq!(late.1, done);
}

#[cfg(unix)]
#[test]
fn each_run_for_a_slice_folds_its_own_answer() {
    // The run for the second slice ends last. It starts with a frame that has no timestamp, and
    // it reads one frame of the slice in front again.
    let frames = gaps_from_slices(
        "case $interval in\n\
         %10.*) printf '0,0,fltp,1000,2,stereo\\n1,0,fltp,1000,2,stereo\\n9,0,fltp,1000,2,stereo' ;;\n\
         %30.*) sleep 0.3; printf 'N/A,0,fltp,500,2,stereo\\n9.5,0,fltp,1000,2,stereo\\n20,0,fltp,2000,2,stereo\\n' ;;\n\
         *) printf '20,0,fltp,1000,2,stereo\\n45,0,fltp,1000,2,stereo\\n' ;;\nesac\n",
        PROBE_TIMEOUT,
    )
    .unwrap();
    assert_eq!(
        frames.gaps,
        vec![
            gap(None, "0"),
            gap(Some("2"), "9"),
            gap(Some("10.5"), "20"),
            gap(Some("22"), "45"),
        ]
    );
    assert_eq!(frames.end, Some(seconds("46")));
    assert_eq!(frames.longest_frame, Some(seconds("2")));
}

#[cfg(unix)]
#[test]
fn the_runs_of_a_read_share_one_deadline() {
    // Each run ends inside the limit. But one range more than there are workers waits for a run
    // to end, and then too little time is left.
    let (directory, program) =
        fake_ffprobe("#!/bin/sh\necho 1,0,fltp,1000,2,stereo\nexec /bin/sleep 0.6\n");
    let ranges: Vec<(Option<Rational>, Rational)> = (0..=RANGE_READ_WORKERS as i64)
        .map(|at| {
            (
                Rational::new(20 * at, 1),
                Rational::new(20 * at + 10, 1).unwrap(),
            )
        })
        .collect();
    let read_within = |limit: Duration| {
        let read = AudioGapRead {
            stream_index: 1,
            sample_rate: 1000,
            ranges: &ranges,
            counted: &ranges,
            input_ends: &[],
            min_gap: seconds("0.1"),
            flv: None,
            timeout: limit,
            check: &SourceCheck::alone(&ranges),
        };
        let source = directory.path.join("source.mp4");
        probe_audio_gaps(&program, &source, &read, &AtomicBool::new(false))
    };
    let limit = Duration::from_secs(1);
    let answer = read_within(limit);
    assert!(
        matches!(answer, Err(ProbeError::TimedOut { timeout, .. }) if timeout == limit),
        "{answer:?}"
    );
    // With enough time, all of them give an answer.
    assert_eq!(
        read_within(PROBE_TIMEOUT).unwrap().formats.len(),
        ranges.len()
    );
}

#[test]
fn the_gaps_of_a_real_source_do_not_depend_on_the_ranges_of_the_read() {
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    // The audio has no samples from 3 s to 4 s, from 30 s to 32 s, and behind 58 s.
    let dir = crate::flv::test_support::TestDirectory::new();
    let sound = "sine=440:r=48000:d=58,\
                 aselect='not(between(t,3,4)+between(t,30,32))'";
    let sound = ["-f", "lavfi", "-i", sound];
    let pictures = ["-f", "lavfi", "-i", "testsrc2=s=64x48:r=5:d=60"];
    let both = [&sound[..], &pictures, &["-map", "0", "-map", "1"]].concat();
    // The Matroska file with pictures has no index for its audio.
    for (name, input, codec) in [
        ("sound.mkv", &sound[..], "aac"),
        ("pictures.mkv", &both, "aac"),
        ("sound.ts", &sound, "mp2"),
    ] {
        let path = dir.path.join(name);
        run_real_ffmpeg(&ffmpeg, &[input, &["-c:a", codec]].concat(), &path);
        // The timeline of the MPEG-TS starts later.
        let start = probe_media_start(&ffprobe, &path);
        let at = |text: &str| start.add(seconds(text)).unwrap();
        let counted = [
            (None, at("5")),
            (Some(at("29.5")), at("33")),
            (Some(at("50")), at("70")),
        ];
        // The ranges of the export go 12 s farther. The last two then overlap.
        let read = [
            (None, at("17")),
            (Some(at("17.5")), at("45")),
            (Some(at("38")), at("82")),
        ];
        // With the range from the start of the file, and without it.
        for (first, runs) in [(0, (3, 2)), (1, (2, 1))] {
            let (counted, read) = (&counted[first..], &read[first..]);
            let answer = |ranges: &[(Option<Rational>, Rational)]| {
                let read = AudioGapRead {
                    stream_index: 0,
                    sample_rate: 48_000,
                    ranges,
                    counted,
                    input_ends: &[],
                    min_gap: seconds("0.1"),
                    flv: None,
                    timeout: PROBE_TIMEOUT,
                    check: &SourceCheck::alone(ranges),
                };
                probe_audio_gaps(&ffprobe, &path, &read, &AtomicBool::new(false)).unwrap()
            };
            let (near, far) = (answer(counted), answer(read));
            assert_eq!((near.formats.len(), far.formats.len()), runs, "{name}");
            // One range for all, as the export reads a Matroska file.
            let together = answer(&[(read[0].0, at("82"))]);
            assert_eq!(together.formats.len(), 1, "{name}");

            // One run that reads all ranges, as before ADR 098.
            let intervals: Vec<String> = counted
                .iter()
                .map(|&range| read_interval_argument(range).unwrap())
                .collect();
            let output = crate::procutil::command_without_console(&ffprobe)
                .args(audio_gap_arguments(
                    "0",
                    &intervals.join(","),
                    path.as_os_str(),
                ))
                .output()
                .unwrap();
            assert!(output.status.success());
            let ranges = CountedRanges::new(counted).unwrap();
            let fold = FrameFold::new(48_000, seconds("0.1"), ranges, formats_at(48_000)).unwrap();
            let run = read_frame_lines(&output.stdout[..], fold, |_| {}).unwrap();
            let one_run = without_formats(answer_of(run).unwrap());

            // The audio in front of the first In point, a hole, and the time between the
            // ranges.
            assert!(one_run.gaps.len() >= 3, "{name}: {:?}", one_run.gaps);
            for (kind, answer) in [("near", near), ("far", far), ("together", together)] {
                assert_eq!(without_formats(answer), one_run, "{name} {kind} {first}");
            }
        }
    }
}

/// The start of the container of `path`, which holds no video.
fn probe_media_start(ffprobe: &Path, path: &Path) -> Rational {
    let output = crate::procutil::command_without_console(ffprobe)
        .args(["-v", "error", "-show_entries", "format=start_time"])
        .args(["-of", "csv=p=0"])
        .arg(path)
        .output()
        .unwrap();
    seconds(std::str::from_utf8(&output.stdout).unwrap().trim())
}
