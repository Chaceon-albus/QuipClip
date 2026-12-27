//! The tests of the read of the picture formats. The ones with a real source have parts of two
//! sizes, and each part has one keyframe in each second.

use super::*;
use crate::commands::export::tests::real_tools;
use crate::ffmpeg::export::plan::tests::sample_probe;
use crate::ffmpeg::probe::probe_media;
use crate::ffmpeg::ExecutableOrigin;
use crate::flv::test_support::TestDirectory;
#[cfg(unix)]
use std::path::PathBuf;

fn seconds(value: i64) -> Rational {
    Rational::new(value, 1).unwrap()
}

/// The format of a picture of `width` x `height` with square samples.
fn format(width: u32, height: u32) -> PictureFormat {
    PictureFormat {
        width,
        height,
        sample_aspect_ratio: seconds(1),
    }
}

fn run(start: i64, format: PictureFormat) -> PictureRun {
    PictureRun {
        start: Pts::new(start),
        format,
    }
}

fn soon() -> ReadTime {
    ReadTime::starting(Duration::from_secs(30))
}

#[test]
fn a_pause_takes_no_time_from_a_read() {
    let time = soon();
    let pause = Duration::from_millis(50);
    let (answer, later) = time.pausing(|| {
        std::thread::sleep(pause);
        7
    });
    assert_eq!(answer, 7);
    assert!(later.deadline >= time.deadline + pause);
}

/// What [`Keyframes`] knows of `lines`, one for each line of ffprobe.
fn keyframes(lines: &str) -> Result<Keyframes, ProbeParseError> {
    fold_lines(lines.as_bytes(), Keyframes::default(), Keyframes::push_line)
}

// -- the answer of ffprobe
// ---------------------------------------------------------------------------------

#[test]
fn a_line_gives_the_format_of_its_keyframe_in_any_order_of_the_fields() {
    let line = "best_effort_timestamp=900|width=320|height=180|sample_aspect_ratio=4:3\n";
    let mut fields: Vec<&str> = line.trim().split('|').collect();
    let wanted = PictureFormat {
        sample_aspect_ratio: Rational::new(4, 3).unwrap(),
        ..format(320, 180)
    };
    for _ in 0..fields.len() {
        fields.rotate_left(1);
        let found = keyframes(&fields.join("|")).unwrap();
        assert_eq!(found.runs, [run(900, wanted)]);
        assert_eq!(found.last, Some(Pts::new(900)));
    }
}

#[test]
fn an_unknown_aspect_ratio_is_square() {
    for unknown in ["unknown", "N/A", ""] {
        let line =
            format!("best_effort_timestamp=-5|width=64|height=48|sample_aspect_ratio={unknown}");
        assert_eq!(keyframes(&line).unwrap().runs, [run(-5, format(64, 48))]);
    }
    // FFprobe writes 0:1 for a stream without an aspect ratio.
    let line = "best_effort_timestamp=0|width=64|height=48|sample_aspect_ratio=0:1";
    assert_eq!(keyframes(line).unwrap().runs, [run(0, format(64, 48))]);
}

#[test]
fn only_a_change_of_the_format_starts_a_run() {
    let line =
        |at: i64, width: u32| format!("best_effort_timestamp={at}|width={width}|height=48\r\n");
    let lines = [
        line(0, 64),
        "\n".to_owned(),
        line(1, 64),
        line(2, 80),
        line(3, 80),
        line(4, 64),
        line(5, 64),
    ];
    let found = keyframes(lines.concat().trim_end()).unwrap();
    let wanted = [
        run(0, format(64, 48)),
        run(2, format(80, 48)),
        run(4, format(64, 48)),
    ];
    assert_eq!(found.runs, wanted);
    assert_eq!(found.last, Some(Pts::new(5)));
    assert_eq!(keyframes("").unwrap(), Keyframes::default());
}

/// The keyframes of H.264 with open groups, as ffprobe 9.1 gives them when it decodes nothing else: in
/// another order, and with a best time that is the one of another picture.
#[test]
fn a_part_starts_at_its_earliest_keyframe_by_pts() {
    let line = |(pts, best, width): (i64, i64, u32)| {
        format!("pts={pts}|best_effort_timestamp={best}|width={width}|height=48\n")
    };
    let pictures = [
        (14, 14, 64),
        (12, 17, 64),
        (10, 19, 64),
        (22, 21, 80),
        (20, 20, 80),
        (18, 18, 80),
    ];
    let found = keyframes(&pictures.map(line).concat()).unwrap();
    assert_eq!(
        found.runs,
        [run(10, format(64, 48)), run(18, format(80, 48))]
    );
    assert_eq!(found.last, Some(Pts::new(22)));
    // The times can also go up again behind the first pictures.
    let pictures = [(5, 5, 64), (3, 5, 64), (1, 5, 64), (7, 7, 64), (9, 9, 64)];
    let found = keyframes(&pictures.map(line).concat()).unwrap();
    assert_eq!(found.runs, [run(1, format(64, 48))]);
    // A picture without a time of its own.
    let line = "pts=N/A|best_effort_timestamp=7|width=64|height=48";
    assert_eq!(keyframes(line).unwrap().runs, [run(7, format(64, 48))]);
}

/// A recorder can start its times again. The part in front of that place must keep its start.
#[test]
fn a_time_that_starts_again_does_not_move_the_start_of_a_part() {
    for (times, start) in [
        (&[7, 8, 9, 2, 3][..], 7),
        // The part has one keyframe in front of the new times.
        (&[7, 2, 3], 7),
        // The new times lie behind the part before.
        (&[17, 18, 12], 17),
    ] {
        let picture = |time: i64, width: u32| format!("pts={time}|width={width}|height=48\n");
        let old: String = (1..7).map(|time| picture(time, 64)).collect();
        let new: String = times.iter().map(|&time| picture(time, 80)).collect();
        let found = keyframes(&(old + &new)).unwrap();
        assert_eq!(
            found.runs,
            [run(1, format(64, 48)), run(start, format(80, 48))],
            "{times:?}"
        );
    }
}

/// A part of pictures with these colors: the pixel format, the range and the matrix.
fn color_run(start: i64, [pixel_format, range, matrix]: [&str; 3]) -> ColorRun {
    ColorRun {
        start: Pts::new(start),
        colors: PictureColors::new(pixel_format, range, matrix),
    }
}

/// The line of the keyframe at `at` with the width `width` and with these colors.
fn color_line(at: i64, width: u32, [pixel_format, range, matrix]: [&str; 3]) -> String {
    format!(
        "pts={at}|width={width}|height=48|pix_fmt={pixel_format}|color_range={range}\
         |color_space={matrix}\n"
    )
}

#[test]
fn a_change_of_the_colors_starts_a_part_of_the_colors_alone() {
    let looks = [
        ["yuv420p", "tv", "smpte170m"],
        ["yuv420p", "tv", "smpte170m"],
        ["yuv420p10le", "tv", "smpte170m"],
        ["yuv420p10le", "tv", "bt709"],
        // Two names of one picture.
        ["yuv420p", "pc", "bt709"],
        ["yuvj420p", "pc", "bt709"],
    ];
    let lines = (0..).zip(looks).map(|(at, look)| color_line(at, 64, look));
    let found = keyframes(&lines.collect::<String>()).unwrap();
    let found = found.into_pictures();
    let wanted = [0, 2, 3, 4].map(|at| color_run(at as i64, looks[at]));
    assert_eq!(found.colors, wanted);
    assert_eq!(found.formats, [run(0, format(64, 48))]);
    // Open groups of pictures: the decoder gives the first pictures of the second part from the latest one
    // to the earliest one.
    let lines = [(0, 0), (30, 2), (20, 2), (10, 2), (40, 2)];
    let lines = lines.map(|(at, look): (i64, usize)| color_line(at, 64, looks[look]));
    let found = keyframes(&lines.concat()).unwrap();
    let wanted = [(0, 0), (10, 2)].map(|(at, look)| color_run(at, looks[look]));
    assert_eq!(found.colors, wanted);
    // The names are unknown in an answer without them.
    let found = keyframes("pts=0|width=64|height=48").unwrap();
    assert_eq!(found.colors, [color_run(0, ["unknown"; 3])]);
}

/// The size changes in open groups, and the names of the colors change at a keyframe that comes later in
/// the answer and earlier in time (ADR 104).
#[test]
fn the_colors_do_not_move_the_start_of_a_part_of_one_format() {
    let nameless = ["yuv420p", "unknown", "unknown"];
    let named = ["yuv420p", "tv", "bt709"];
    let times = [(1_000, 64), (11_400, 80), (10_200, 80), (9_000, 80)];
    let formats_with = |looks: [[&str; 3]; 4]| {
        let lines = times.iter().zip(looks);
        let lines = lines.map(|(&(at, width), look)| color_line(at, width, look));
        let found = keyframes(&lines.collect::<String>()).unwrap();
        found.into_pictures().formats
    };
    let wanted = [run(1_000, format(64, 48)), run(9_000, format(80, 48))];
    assert_eq!(formats_with([nameless; 4]), wanted);
    let changing = [nameless, nameless, named, named];
    assert_eq!(formats_with(changing), wanted);
}

#[test]
fn colors_that_change_too_often_are_dropped_and_the_formats_stay() {
    let looks = [["yuv420p", "tv", "bt709"], ["yuv422p", "tv", "bt709"]];
    // The size changes at the last keyframe.
    let lines = |count: i64| -> String {
        let width = |at| if at + 1 == count { 80 } else { 64 };
        (0..count)
            .map(|at| color_line(at, width(at), looks[usize::from(at % 2 == 1)]))
            .collect()
    };
    let most = i64::try_from(MOST_PICTURE_RUNS).unwrap();
    for (count, parts) in [
        (most + 1, MOST_PICTURE_RUNS + 1),
        (most + 2, 0),
        (most + 9, 0),
    ] {
        let found = keyframes(&lines(count)).unwrap().into_pictures();
        assert_eq!(found.colors.len(), parts, "{count}");
        let wanted = [run(0, format(64, 48)), run(count - 1, format(80, 48))];
        assert_eq!(found.formats, wanted, "{count}");
    }
    // One run with too many changes drops the colors of all runs.
    let mut all = keyframes(&lines(3)).unwrap();
    all.append(keyframes(&lines(most + 2)).unwrap());
    all.append(keyframes(&lines(3)).unwrap());
    assert!(all.into_pictures().colors.is_empty());
}

#[test]
fn the_first_part_of_each_list_starts_at_the_start_of_its_range_or_in_front_of_it() {
    let look = ["yuv420p", "tv", "bt709"];
    for (start, wanted) in [(5, 5), (10, 10), (15, 10)] {
        let lines = [color_line(10, 64, look), color_line(20, 80, look)];
        let mut found = keyframes(&lines.concat()).unwrap();
        found.start_by(Pts::new(start));
        let formats = [run(wanted, format(64, 48)), run(20, format(80, 48))];
        assert_eq!(found.runs, formats);
        assert_eq!(found.colors, [color_run(wanted, look)]);
    }
}

#[test]
fn an_answer_that_cannot_be_right_is_refused() {
    for line in [
        "width=64|height=48",
        "best_effort_timestamp=N/A|width=64|height=48",
        "best_effort_timestamp=0|width=64",
        "best_effort_timestamp=0|width=0|height=48",
        "best_effort_timestamp=0|width=-1|height=48",
        "best_effort_timestamp=0|width=4294967296|height=48",
    ] {
        assert!(keyframes(line).is_err(), "{line}");
    }
    let long = "x".repeat(FRAME_LINE_LIMIT + 1);
    assert!(keyframes(&long).is_err());
    let read = fold_lines(&b"\xFF\n"[..], (), |(), _| Ok(()));
    assert!(read.is_err());
}

#[test]
fn a_format_that_changes_too_often_is_refused() {
    let lines = |count: usize| -> String {
        let line = |at| {
            format!(
                "best_effort_timestamp={at}|width={}|height=2\n",
                2 + at % 2 * 2
            )
        };
        (0..count).map(line).collect()
    };
    let most = keyframes(&lines(MOST_PICTURE_RUNS + 1)).unwrap();
    assert_eq!(most.runs.len(), MOST_PICTURE_RUNS + 1);
    count_changes(&AtomicUsize::new(0), &most).unwrap();
    assert!(keyframes(&lines(MOST_PICTURE_RUNS + 2)).is_err());

    // The runs of one read share the limit. A run without a change does not count.
    let changes = AtomicUsize::new(0);
    let half = keyframes(&lines(MOST_PICTURE_RUNS / 2)).unwrap();
    let steady = keyframes(&lines(1)).unwrap();
    for found in [&half, &steady, &half, &steady] {
        count_changes(&changes, found).unwrap();
    }
    // Each half has one change less than runs.
    let two = keyframes(&lines(3)).unwrap();
    count_changes(&changes, &two).unwrap();
    assert!(count_changes(&changes, &two).is_err());
}

// -- the parts of a read
// ---------------------------------------------------------------------------------

#[test]
fn the_chunks_of_a_range_overlap_and_cover_it() {
    let chunks = |start: Option<i64>, end, length| {
        let range = (start.map(seconds), seconds(end));
        chunks_of(range, seconds(10), length, seconds(12)).unwrap()
    };
    assert_eq!(chunks(None, 900, None), ["%900.000000"]);
    assert_eq!(chunks(Some(20), 900, None), ["20.000000%900.000000"]);
    assert_eq!(chunks(Some(20), 320, Some(300)), ["20.000000%320.000000"]);
    assert_eq!(
        chunks(Some(20), 700, Some(300)),
        [
            "20.000000%332.000000",
            "320.000000%632.000000",
            "620.000000%700.000000"
        ]
    );
    // Without a start, the first chunk starts with the container.
    assert_eq!(
        chunks(None, 400, Some(300)),
        ["%322.000000", "310.000000%400.000000"]
    );
    // The last chunk is not shorter than the overlap.
    assert_eq!(chunks(Some(20), 332, Some(300)), ["20.000000%332.000000"]);
    assert_eq!(chunks(Some(20), 333, Some(300)).len(), 2);
}

#[test]
fn a_range_with_a_damaged_end_gives_no_endless_list_of_chunks() {
    let most = i64::try_from(MOST_CHUNKS).unwrap();
    let chunks = |end| chunks_of((None, seconds(end)), seconds(0), Some(300), seconds(12));
    assert_eq!(chunks(300 * most).unwrap().len(), MOST_CHUNKS);
    assert_eq!(chunks(300 * (most + 1)), None);
    assert_eq!(chunks(100_000_000_000), None);
}

#[test]
fn the_dump_of_a_header_gives_its_bytes() {
    let bytes = |lines: &[&str]| {
        let mut bytes = Vec::new();
        let read = lines
            .iter()
            .try_for_each(|line| push_dump_line(&mut bytes, line));
        read.map(|()| bytes)
    };
    let first = "00000000: 0142 c01e ffe1 0018 6742 c01e da02 80bf  .B: ....gB......";
    let mut wanted = vec![0x01, 0x42, 0xC0, 0x1E, 0xFF, 0xE1, 0x00, 0x18];
    wanted.extend([0x67, 0x42, 0xC0, 0x1E, 0xDA, 0x02, 0x80, 0xBF]);
    let answer = ["[STREAM]", "extradata=", first, "[/STREAM]"];
    assert_eq!(bytes(&answer).unwrap(), wanted);
    // The last line is shorter. Its text can look like bytes.
    wanted.extend([0x61, 0x62, 0x63]);
    let last = format!("00000010: 6162 63{}abc", " ".repeat(35));
    assert_eq!(bytes(&[first, &last]).unwrap(), wanted);
    assert!(bytes(&["[STREAM]", "[/STREAM]"]).unwrap().is_empty());
    // A part that is missing, and one that is no number.
    assert!(bytes(&[&last]).is_err());
    assert!(bytes(&["00000000: 01zz"]).is_err());
}

#[test]
fn a_time_goes_down_to_its_tick() {
    let milliseconds = Rational::new(1, 1000).unwrap();
    let ticks = |num, den| floor_ticks(Rational::new(num, den).unwrap(), milliseconds);
    assert_eq!(ticks(1, 3), Some(Pts::new(333)));
    assert_eq!(ticks(-1, 3), Some(Pts::new(-334)));
    assert_eq!(ticks(2, 1), Some(Pts::new(2000)));
}

#[test]
fn the_runs_of_two_reads_join_where_the_format_does_not_change() {
    let (small, large) = (format(64, 48), format(80, 48));
    let runs = vec![
        run(300, large),
        run(0, small),
        run(400, small),
        run(100, small),
        run(350, large),
    ];
    assert_eq!(
        joined_runs(runs),
        [run(0, small), run(300, large), run(400, small)]
    );
}

#[test]
fn the_first_failure_wins_over_the_runs_that_stopped_for_it() {
    let running = AtomicBool::new(false);
    let failure = || ProbeError::ProcessFailed {
        code: Some(1),
        stderr: b"broken".to_vec(),
    };
    let answers = vec![
        Some(Ok(1)),
        Some(Err(ProbeError::Canceled)),
        Some(Err(failure())),
        None,
    ];
    let error = all_answers(answers, &running).unwrap_err();
    assert_eq!(error.to_string(), failure().to_string());
    let answers = vec![Some(Ok(1)), Some(Ok(2))];
    assert_eq!(all_answers(answers, &running).unwrap(), [1, 2]);
    let answers = vec![Some(Ok(1)), None];
    let error = all_answers(answers, &running).unwrap_err();
    assert!(matches!(error, ProbeError::Canceled));
    let canceled = AtomicBool::new(true);
    let error = all_answers(vec![Some(Ok(1))], &canceled).unwrap_err();
    assert!(matches!(error, ProbeError::Canceled));
}

// -- the decision
// ---------------------------------------------------------------------------------

#[test]
fn a_source_changes_when_the_export_reads_two_formats_or_one_that_the_probe_does_not_know() {
    // The probe has 1920x1080 and no aspect ratio.
    let probe = sample_probe();
    let as_probed = format(1920, 1080);
    let changes = |formats: &[PictureFormat]| {
        let runs = (0..).zip(formats).map(|(at, &one)| run(at, one));
        let kept = changing_runs(runs.collect(), &probe);
        assert!(kept.is_empty() || kept.len() == formats.len());
        !kept.is_empty()
    };
    assert!(!changes(&[]));
    assert!(!changes(std::slice::from_ref(&as_probed)));
    assert!(changes(&[format(1280, 720)]));
    assert!(changes(&[format(1920, 1088)]));
    assert!(changes(&[as_probed, format(1280, 720)]));
    let anamorphic = PictureFormat {
        sample_aspect_ratio: Rational::new(4, 3).unwrap(),
        ..as_probed
    };
    assert!(changes(&[anamorphic]));
    assert!(changes(&[as_probed, anamorphic]));
}

#[test]
fn colors_change_inside_a_piece_from_its_in_point_to_its_out_point() {
    let plain = ["yuv420p", "tv", "smpte170m"];
    let full = ["yuvj420p", "pc", "smpte170m"];
    let inside = |runs: &[(i64, [&str; 3])], from: i64, until: i64| {
        let runs: Vec<_> = runs.iter().map(|&(at, look)| color_run(at, look)).collect();
        colors_change_inside(&runs, Pts::new(from), Pts::new(until))
    };
    for other in [
        ["yuv420p10le", "tv", "smpte170m"],
        ["yuv420p", "tv", "bt709"],
        full,
    ] {
        let runs = [(0, plain), (100, other), (200, plain)];
        for (from, until, wanted) in [
            (50, 99, false),
            (50, 100, true),
            (50, 150, true),
            (99, 101, true),
            (100, 199, false),
            (100, 200, true),
            (200, 300, false),
        ] {
            let name = format!("{other:?} {from} {until}");
            assert_eq!(inside(&runs, from, until), wanted, "{name}");
        }
    }
    // The first part starts inside the piece, and that is no change.
    assert!(!inside(&[(60, plain)], 50, 150));
    // Behind the full range, the decoder keeps the name of it. FFmpeg then converts these pictures wrong,
    // also when the piece itself holds none of them.
    let runs = [
        (0, full),
        (100, ["yuvj420p", "tv", "smpte170m"]),
        (200, full),
    ];
    assert!(!inside(&runs, 50, 150));
    assert!(!inside(&runs, 150, 250));
}

/// One part names its range or its matrix, and the part beside it does not (ADR 105 measurements 5 and 9).
#[test]
fn a_change_between_a_part_with_a_name_and_one_without_it_does_not_count() {
    let inside = |looks: [[&str; 3]; 3], from: i64| {
        let runs: Vec<_> = (0..)
            .zip(looks)
            .map(|(index, look)| color_run(100 * index, look))
            .collect();
        colors_change_inside(&runs, Pts::new(from), Pts::new(from + 100))
    };
    let named = ["yuv420p", "tv", "bt709"];
    let ten = ["yuv420p10le", "tv", "bt709"];
    for (nameless, other) in [
        (["yuv420p", "tv", "unknown"], ["yuv422p", "tv", "unknown"]),
        (
            ["yuv420p", "unknown", "bt709"],
            ["yuv422p", "unknown", "bt709"],
        ),
        (
            ["yuv420p", "unknown", "unknown"],
            ["yuv422p", "unknown", "unknown"],
        ),
    ] {
        // Also for the piece whose own change is one between parts that name the same.
        for looks in [
            [nameless, named, ten],
            [ten, named, nameless],
            [named, nameless, other],
            [other, nameless, named],
        ] {
            assert!(!inside(looks, 50), "{looks:?}");
            assert!(!inside(looks, 150), "{looks:?}");
        }
        // No part names the value.
        assert!(inside([nameless, other, nameless], 50));
    }
}

// -- the processes
// ---------------------------------------------------------------------------------

/// Write `script` as an executable program in a new directory.
#[cfg(unix)]
fn program(script: &str) -> (TestDirectory, PathBuf) {
    use std::os::unix::fs::PermissionsExt;

    let directory = TestDirectory::new();
    let path = directory.path.join("program");
    std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    (directory, path)
}

#[cfg(unix)]
#[test]
fn a_line_that_cannot_be_read_ends_the_process_at_once() {
    let (_directory, program) = program("echo 'width=64'\nexec sleep 20");
    let started = Instant::now();
    let inputs = [(OsString::from("input"), seconds(1))];
    let running = AtomicBool::new(false);
    let error = probe_input_pictures(&program, &inputs, 0, false, soon(), &running).unwrap_err();
    assert!(matches!(error, ProbeError::Parse { .. }), "{error:?}");
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[cfg(unix)]
#[test]
fn an_input_without_a_picture_fails_the_read() {
    let (_directory, program) = program(
        "case \"$*\" in *-empty*) ;; *) echo 'best_effort_timestamp=0|width=64|height=48|\
         sample_aspect_ratio=1:1' ;; esac",
    );
    let running = AtomicBool::new(false);
    let read = |names: &[&str]| {
        let inputs: Vec<_> = names
            .iter()
            .map(|name| (OsString::from(name), seconds(1)))
            .collect();
        probe_input_pictures(&program, &inputs, 0, false, soon(), &running)
    };
    let found = read(&["first", "second"]).unwrap();
    assert_eq!(found.formats.len(), 1);
    let error = read(&["first", "second-empty"]).unwrap_err();
    assert!(matches!(error, ProbeError::Parse { .. }), "{error:?}");
}

/// The runs of one read share the limit for the changes of the colors, as the one for the formats.
#[cfg(unix)]
#[test]
fn too_many_changes_of_the_colors_in_all_runs_leave_the_formats() {
    let half = MOST_PICTURE_RUNS / 2 + 2;
    let line = "pts=$i|width=64|height=48|pix_fmt=yuv42$((i % 2 * 2))p";
    let (_directory, program) = program(&format!(
        "i=0; while [ $i -lt {half} ]; do echo \"{line}\"; i=$((i + 1)); done"
    ));
    for (count, parts) in [(1, half), (2, 0)] {
        let inputs = vec![(OsString::from("input"), seconds(1)); count];
        let running = AtomicBool::new(false);
        let found = probe_input_pictures(&program, &inputs, 0, false, soon(), &running).unwrap();
        assert_eq!((found.formats.len(), found.colors.len()), (1, parts));
    }
}

#[cfg(unix)]
#[test]
fn a_read_ends_at_its_limit_and_at_a_cancel() {
    let (_directory, program) = program("exec sleep 20");
    let inputs = vec![(OsString::from("input"), seconds(1)); 20];
    let started = Instant::now();
    let limit = ReadTime::starting(Duration::from_millis(200));
    let running = AtomicBool::new(false);
    // The limit counts for all runs together, although only some of them work at the same time.
    let error = probe_input_pictures(&program, &inputs, 0, false, limit, &running).unwrap_err();
    assert!(matches!(error, ProbeError::TimedOut { .. }), "{error:?}");
    let error = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(100));
            running.store(true, Ordering::SeqCst);
        });
        probe_input_pictures(&program, &inputs, 0, false, soon(), &running).unwrap_err()
    });
    assert!(matches!(error, ProbeError::Canceled), "{error:?}");
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn the_pictures_of_another_codec_than_h264_and_hevc_count_as_unchanged() {
    let look = |codec: &str| {
        let mut probe = sample_probe();
        probe.video_codec = codec.to_owned();
        let read = FileRead {
            source: Path::new("source.mkv"),
            probe: &probe,
            ranges: &[PictureRange {
                start: None,
                out: seconds(1),
            }],
            behind: seconds(1),
            for_frame: false,
            time: soon(),
        };
        // A look starts one of these programs, which are not there.
        let absent = FfmpegPaths {
            ffmpeg: "/no/such/program".into(),
            ffprobe: "/no/such/program".into(),
            origin: ExecutableOrigin::Path,
        };
        can_change(&absent, &read, &AtomicBool::new(false))
    };
    assert!(!look("vp9").unwrap());
    for codec in ["h264", "hevc"] {
        let error = look(codec).unwrap_err();
        assert!(matches!(error, ProbeError::Spawn { .. }), "{error:?}");
    }
}

// -- real sources
// ---------------------------------------------------------------------------------

/// Run `ffmpeg` with `arguments` and the output `path`.
fn run_ffmpeg(ffmpeg: &Path, arguments: &[&str], path: &Path) {
    let status = crate::procutil::command_without_console(ffmpeg)
        .args(["-nostdin", "-v", "error", "-y"])
        .args(arguments)
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
}

/// Write an MPEG-TS of `parts`, each a size and the seconds of its start and of its end. It has B
/// pictures, so a keyframe decodes earlier than it shows.
fn write_ts(ffmpeg: &Path, path: &Path, parts: &[(&str, u32, u32)]) {
    write_ts_at("5", ffmpeg, path, parts);
}

/// [`write_ts`] with `rate` pictures in a second.
fn write_ts_at(rate: &str, ffmpeg: &Path, path: &Path, parts: &[(&str, u32, u32)]) {
    let encoder = ["-c:v", "libx264", "-preset", "ultrafast", "-g", "5"];
    write_ts_with(&encoder, rate, ffmpeg, path, parts);
}

/// [`write_ts_at`] with the options `encoder`.
fn write_ts_with(
    encoder: &[&str],
    rate: &str,
    ffmpeg: &Path,
    path: &Path,
    parts: &[(&str, u32, u32)],
) {
    let mut joined = Vec::new();
    for (index, (size, from, to)) in parts.iter().enumerate() {
        let own = path.with_extension(format!("{index}.ts"));
        let input = format!("color=gray:s={size}:r={rate}:d={}", to - from);
        let offset = from.to_string();
        let mut arguments = vec!["-f", "lavfi", "-i", &input];
        arguments.extend(encoder);
        arguments.extend(["-bf", "2", "-pix_fmt", "yuv420p"]);
        arguments.extend(["-output_ts_offset", &offset]);
        arguments.extend(["-muxdelay", "0", "-muxpreload", "0", "-f", "mpegts"]);
        run_ffmpeg(ffmpeg, &arguments, &own);
        joined.extend(std::fs::read(&own).unwrap());
    }
    std::fs::write(path, joined).unwrap();
}

/// The sizes that [`probe_file_pictures`] finds in `ranges` of `path`, each with the second where
/// it starts.
fn sizes(ffprobe: &Path, path: &Path, ranges: &[(Option<i64>, i64)], behind: i64) -> Vec<Size> {
    let probe = probe_media(ffprobe, path).unwrap();
    let ranges: Vec<_> = ranges
        .iter()
        .map(|&(start, out)| PictureRange {
            start: start.map(seconds),
            out: seconds(out),
        })
        .collect();
    let read = FileRead {
        source: path,
        probe: &probe,
        ranges: &ranges,
        behind: seconds(behind),
        for_frame: false,
        time: soon(),
    };
    let found = probe_file_pictures(ffprobe, &read, false, &AtomicBool::new(false)).unwrap();
    let start = |run: &PictureRun| pts_seconds(run.start, probe.video_time_base).unwrap();
    let runs = found.formats.iter();
    runs.map(|run| (start(run).to_f64(), run.format.width))
        .collect()
}

/// A time in seconds, and a width.
type Size = (f64, u32);

#[test]
fn a_real_source_shows_each_size_near_its_ranges_and_the_first_one_behind_a_gap() {
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let path = directory.path.join("source.ts");
    // A gap of 60 s lies behind the second part.
    let parts = [("64x48", 1, 11), ("80x48", 11, 21), ("96x48", 81, 91)];
    write_ts(&ffmpeg, &path, &parts);
    let sizes = |ranges: &[_], behind| sizes(&ffprobe, &path, ranges, behind);

    // The range goes on for 2 s behind its end.
    assert_eq!(sizes(&[(None, 5)], 2), [(1.0, 64)]);
    assert_eq!(sizes(&[(None, 10)], 2), [(1.0, 64), (11.0, 80)]);
    // The first keyframe of a range counts from its start on.
    assert_eq!(sizes(&[(Some(14), 17)], 2), [(14.0, 80)]);
    // Ranges that touch are one read, and the others join when their size is the same.
    let two = [(Some(13), 15), (Some(3), 6), (Some(5), 7)];
    assert_eq!(sizes(&two, 1), [(3.0, 64), (13.0, 80)]);
    // The gap is longer than the time behind the end, so the second read passes it.
    assert_eq!(sizes(&[(Some(15), 21)], 5), [(15.0, 80), (81.0, 96)]);
    // The first read has a keyframe behind the end here, so there is no second one.
    assert_eq!(sizes(&[(Some(15), 18)], 5), [(15.0, 80)]);
    // A range that starts in the gap has no part in front of its first keyframe. So a piece there
    // does not get the size of the range in front.
    let two = [(Some(13), 15), (Some(40), 85)];
    assert_eq!(sizes(&two, 1), [(13.0, 80), (40.0, 96)]);
    // There is nothing behind the end of the file.
    assert_eq!(sizes(&[(Some(85), 91)], 5), [(85.0, 96)]);
}

#[test]
fn the_chunks_of_a_real_source_give_the_same_answer_as_one_read() {
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let path = directory.path.join("source.ts");
    // The first change lies in the second chunk, and the second one at the end of the third one.
    let parts = [("64x48", 1, 420), ("80x48", 420, 901), ("64x48", 901, 960)];
    write_ts(&ffmpeg, &path, &parts);
    let wanted = [(1.0, 64), (420.0, 80), (901.0, 64)];
    assert_eq!(sizes(&ffprobe, &path, &[(None, 950)], 5), wanted);
    // An MP4 has chunks too, and a Matroska file is one read. Both have the sets in their packets.
    for name in ["copy.mp4", "copy.mkv"] {
        let copy = directory.path.join(name);
        let input = ["-copyts", "-i", path.to_str().unwrap(), "-c", "copy"];
        run_ffmpeg(&ffmpeg, &input, &copy);
        let found = sizes(&ffprobe, &copy, &[(None, 950)], 5);
        assert_eq!(found, wanted, "{name}");
    }
}

#[test]
fn a_part_that_starts_at_the_limit_of_two_chunks_is_in_the_answer() {
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let path = directory.path.join("source.ts");
    // The first keyframe of the middle part shows at the end of the first chunk, and it decodes in
    // front of it. The part has no other keyframe.
    let parts = [("64x48", 1, 301), ("80x48", 301, 302), ("64x48", 302, 330)];
    write_ts(&ffmpeg, &path, &parts);
    let wanted = [(1.0, 64), (301.0, 80), (302.0, 64)];
    assert_eq!(sizes(&ffprobe, &path, &[(None, 325)], 5), wanted);
}

#[test]
fn a_part_with_one_keyframe_is_in_the_answer_when_the_decoder_holds_pictures_back() {
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    for codec in ["mpeg1video", "mpeg2video", "mpeg4"] {
        let path = directory.path.join(format!("{codec}.ts"));
        // The middle part has 25 pictures.
        let encoder = ["-c:v", codec, "-g", "30"];
        let parts = [("64x48", 1, 6), ("80x48", 6, 7), ("64x48", 7, 12)];
        write_ts_with(&encoder, "25", &ffmpeg, &path, &parts);
        let found = sizes(&ffprobe, &path, &[(None, 10)], 1);
        assert_eq!(found, [(1.0, 64), (6.0, 80), (7.0, 64)], "{codec}");
    }
}

/// A parameter set can crop the pictures on each side. Without the flag `unaligned`, ffprobe can give some
/// of the columns on the left too ([`decoder_options`]).
#[test]
fn only_an_unaligned_read_gives_the_width_that_a_stream_with_a_crop_on_the_left_shows() {
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    // The columns on the left, the rows at the top, the columns on the right, the rows at the bottom.
    for (crop, size) in [
        ("2,0,0,0", (78, 48)),
        ("8,0,8,0", (64, 48)),
        ("18,0,0,0", (62, 48)),
        ("0,4,6,10", (74, 34)),
    ] {
        let path = directory.path.join(format!("{crop}.ts"));
        let x264 = format!("crop-rect={crop}:keyint=5");
        let encoder = ["-c:v", "libx264", "-preset", "ultrafast", "-x264-params"];
        let encoder = [&encoder[..], &[&x264]].concat();
        write_ts_with(&encoder, "5", &ffmpeg, &path, &[("80x48", 1, 5)]);
        let probe = probe_media(&ffprobe, &path).unwrap();
        assert_eq!((probe.width, probe.height), size, "{crop}");
        let range = PictureRange {
            start: None,
            out: seconds(3),
        };
        let read = FileRead {
            source: &path,
            probe: &probe,
            ranges: &[range],
            behind: seconds(1),
            for_frame: false,
            time: soon(),
        };
        let size_with = |unaligned: bool| {
            let running = AtomicBool::new(false);
            let found = probe_file_pictures(&ffprobe, &read, unaligned, &running).unwrap();
            let format = found.formats[0].format;
            (format.width, format.height)
        };
        assert_eq!(size_with(true), size, "{crop}");
        let (width, height) = size_with(false);
        let is_wider = !crop.starts_with('0');
        assert_eq!((width > size.0, height), (is_wider, size.1), "{crop}");
    }
}

/// With only the keyframes of open groups, the decoder gives the last ones first, and only `pts` has
/// their times ([`Keyframes::push_line`]).
#[test]
fn a_part_with_open_groups_starts_at_its_first_keyframe() {
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let path = directory.path.join("open.ts");
    let parts = [("64x48", 1, 9), ("80x48", 9, 17), ("64x48", 17, 25)];
    let open = "keyint=25:min-keyint=25:scenecut=0:open-gop=1:b-adapt=0:b-pyramid=normal:bframes=3";
    let encoder = ["-c:v", "libx264", "-preset", "ultrafast", "-x264-params"];
    write_ts_with(
        &[&encoder[..], &[open]].concat(),
        "25",
        &ffmpeg,
        &path,
        &parts,
    );
    let wanted = vec![(1.0, 64), (9.0, 80), (17.0, 64)];
    assert_eq!(sizes(&ffprobe, &path, &[(None, 25)], 5), wanted);
}

#[test]
fn a_part_of_a_time_lapse_at_the_limit_of_two_chunks_is_in_the_answer() {
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let path = directory.path.join("source.ts");
    // One picture lasts 15 s, so a keyframe decodes 30 s before it shows. That is more than the time
    // behind the range.
    let parts = [("64x48", 31, 346), ("80x48", 346, 391), ("64x48", 391, 691)];
    write_ts_at("1/15", &ffmpeg, &path, &parts);
    let wanted = [(31.0, 64), (346.0, 80), (391.0, 64)];
    assert_eq!(sizes(&ffprobe, &path, &[(None, 571)], 12), wanted);
}

#[test]
fn a_copy_of_a_transport_stream_can_change_and_an_encoded_file_cannot() {
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    let executables = FfmpegPaths {
        ffmpeg: ffmpeg.clone(),
        ffprobe: ffprobe.clone(),
        origin: ExecutableOrigin::Path,
    };
    let directory = TestDirectory::new();
    let source = directory.path.join("source.ts");
    write_ts(&ffmpeg, &source, &[("64x48", 0, 40), ("80x48", 40, 50)]);
    let input = ["-i", source.to_str().unwrap()];
    let copy = [&input[..], &["-c", "copy"]].concat();
    let encode = ["-c:v", "libx264", "-preset", "ultrafast", "-g", "5"];
    let encode = [&input[..], &encode].concat();
    for (name, arguments, holds) in [
        ("copy.mp4", &copy, true),
        ("copy.mkv", &copy, true),
        ("encoded.mp4", &encode, false),
        ("encoded.mkv", &encode, false),
    ] {
        let path = directory.path.join(name);
        run_ffmpeg(&ffmpeg, arguments, &path);
        let probe = probe_media(&ffprobe, &path).unwrap();
        for ranges in [&[(None, 5)][..], &[(Some(12), 15), (Some(45), 48)]] {
            let ranges: Vec<_> = ranges
                .iter()
                .map(|&(start, out)| PictureRange {
                    start: start.map(seconds),
                    out: seconds(out),
                })
                .collect();
            let read = FileRead {
                source: &path,
                probe: &probe,
                ranges: &ranges,
                behind: seconds(1),
                for_frame: false,
                time: soon(),
            };
            let running = AtomicBool::new(false);
            // Each header holds one set, so the packets decide.
            assert!(header_holds_one_set(&ffprobe, &read, false, &running).unwrap());
            let found = can_change(&executables, &read, &running).unwrap();
            assert_eq!(found, holds, "{name} {ranges:?}");
        }
    }
}

#[test]
fn a_file_with_two_parameter_sets_in_its_header_can_change() {
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    // The set of the second part has another number, so both can be in force at the same time.
    let part = |name: &str, size: &str, number: &str| {
        let path = directory.path.join(name);
        let input = format!("color=gray:s={size}:r=5:d=5");
        let encoder = ["-c:v", "libx264", "-preset", "ultrafast", "-g", "5"];
        let set = ["-pix_fmt", "yuv420p", "-x264-params", number];
        let arguments = [&["-f", "lavfi", "-i", &input], &encoder[..], &set].concat();
        run_ffmpeg(&ffmpeg, &arguments, &path);
        std::fs::read(path).unwrap()
    };
    let first = part("first.h264", "64x48", "sps-id=0");
    let second = part("second.h264", "80x48", "sps-id=1");
    // The two sets of the second part, which stand in front of its first other unit, come in front
    // of the first picture too. So they are in the header of a copy.
    let start_of = |unit: u8| {
        let mut windows = second.windows(5);
        windows.position(|bytes| bytes[..4] == [0, 0, 0, 1] && bytes[4] & 0x1F == unit)
    };
    let other = second
        .windows(4)
        .position(|bytes| bytes[..3] == [0, 0, 1] && !matches!(bytes[3] & 0x1F, 7 | 8))
        .unwrap();
    assert!(start_of(7) == Some(0) && start_of(8).unwrap() < other);
    let source = directory.path.join("source.h264");
    std::fs::write(&source, [&second[..other], &first, &second].concat()).unwrap();

    let executables = FfmpegPaths {
        ffmpeg: ffmpeg.clone(),
        ffprobe: ffprobe.clone(),
        origin: ExecutableOrigin::Path,
    };
    for name in ["copy.mp4", "copy.mkv"] {
        let path = directory.path.join(name);
        let input = ["-framerate", "5", "-i", source.to_str().unwrap()];
        // This filter removes the sets from the packets, and it leaves the header as it is.
        let copy = ["-c", "copy", "-bsf:v", "remove_extra"];
        run_ffmpeg(&ffmpeg, &[&input[..], &copy].concat(), &path);
        let probe = probe_media(&ffprobe, &path).unwrap();
        let read = FileRead {
            source: &path,
            probe: &probe,
            ranges: &[PictureRange {
                start: None,
                out: seconds(8),
            }],
            behind: seconds(1),
            for_frame: false,
            time: soon(),
        };
        let running = AtomicBool::new(false);
        assert!(!packets_hold_sets(&ffmpeg, &read, false, &running).unwrap());
        assert!(can_change(&executables, &read, &running).unwrap(), "{name}");
        let found = sizes(&ffprobe, &path, &[(None, 8)], 1);
        assert_eq!(found, [(0.0, 64), (5.0, 80)], "{name}");
    }
}

#[test]
fn the_read_of_an_input_goes_from_its_start_to_its_end() {
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let path = directory.path.join("source.ts");
    write_ts(&ffmpeg, &path, &[("64x48", 1, 5), ("80x48", 5, 9)]);
    let widths = |ends: &[i64]| -> Vec<u32> {
        let inputs = ends.iter().map(|&end| (path.clone().into(), seconds(end)));
        let inputs: Vec<(OsString, Rational)> = inputs.collect();
        let running = AtomicBool::new(false);
        let found = probe_input_pictures(&ffprobe, &inputs, 0, false, soon(), &running).unwrap();
        let runs = found.formats;
        runs.iter().map(|run| run.format.width).collect()
    };
    assert_eq!(widths(&[4]), [64]);
    assert_eq!(widths(&[8]), [64, 80]);
    assert_eq!(widths(&[4, 8]), [64, 80]);
}
