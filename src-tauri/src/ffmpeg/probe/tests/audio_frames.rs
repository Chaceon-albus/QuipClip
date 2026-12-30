//! The fold of the audio frames that ffprobe lists: the gaps between them, the end of the
//! last one and the changes of their format.

use super::*;
use crate::ffmpeg::audio_formats::{holds_change, source_layout, AudioLayout};

/// The gaps of [`frames_of`].
fn gaps_of(csv: &str, sample_rate: u32) -> Vec<AudioGap> {
    frames_of(csv, sample_rate).gaps
}

/// The answer of a read whose one run gives the frames of `csv` ([`frame_lines`]), without the
/// formats.
fn frames_of(csv: &str, sample_rate: u32) -> AudioFrames {
    let run = run_of_lines(&frame_lines(csv), sample_rate).unwrap();
    without_formats(answer_of(run).unwrap())
}

#[test]
fn the_end_is_the_end_of_the_last_frame_after_the_frames_join() {
    // The last frame starts at 9.984 s and lasts 1024 samples at 48000 Hz.
    let csv = "9.920000,1024\n9.941000,1024\n9.963000,1024\n9.984000,1024\n";
    assert_eq!(
        frames_of(csv, 48_000).end,
        Some(
            seconds("9.984")
                .add(Rational::new(1024, 48_000).unwrap())
                .unwrap()
        )
    );
    // Frames that arrive out of order: the end is that of the latest stretch, not of the last
    // line.
    assert_eq!(
        frames_of("5,1000\n1,1000\n", 1000),
        AudioFrames {
            gaps: vec![gap(None, "1"), gap(Some("2"), "5")],
            fine_gaps: vec![gap(None, "1"), gap(Some("2"), "5")],
            end: Some(seconds("6")),
            longest_frame: Some(seconds("1")),
            formats: vec![],
        }
    );
    // An answer without frames has no end, and frames without a place have no length.
    assert_eq!(frames_of("", 48_000), AudioFrames::default());
    assert_eq!(frames_of("N/A,1000\n", 1000), AudioFrames::default());
}

#[test]
fn the_fine_gaps_show_the_gaps_that_the_bound_joins_and_not_the_rounding_of_milliseconds() {
    // Frames of 1024 samples at 48000 Hz timed to the millisecond, as Matroska and FLV store
    // them, with a hole of 85 ms after the second frame and one of 0.5 s later.
    let csv = "10.000,1024\n10.021,1024\n10.128,1024\n10.149,1024\n11.000,1024\n";
    let frames = frames_of(csv, 48_000);
    // The bound joins the frames across 0.1 s, so it sees only the hole of 0.5 s.
    assert_eq!(
        frames.gaps,
        vec![
            gap(None, "10"),
            AudioGap {
                from: Some(
                    seconds("10.149")
                        .add(Rational::new(1024, 48_000).unwrap())
                        .unwrap()
                ),
                to: seconds("11"),
            }
        ]
    );
    // The fine gaps join only across 2 ms: the 1/3 ms of rounding between the first two
    // frames is no gap, and the hole of 85 ms is one.
    assert_eq!(frames.fine_gaps.len(), 3);
    assert_eq!(
        frames.fine_gaps[1],
        AudioGap {
            from: Some(
                seconds("10.021")
                    .add(Rational::new(1024, 48_000).unwrap())
                    .unwrap()
            ),
            to: seconds("10.128"),
        }
    );
    assert_eq!(frames.longest_frame, Rational::new(1024, 48_000));
    // The longest frame is the longest line.
    assert_eq!(
        frames_of("0,1024\n0.5,2048\n", 48_000).longest_frame,
        Rational::new(2048, 48_000)
    );
}

#[test]
fn frames_without_a_gap_leave_only_the_stretch_in_front_of_the_first_frame() {
    // Frames of 1024 samples at 48000 Hz, as ffprobe 9.0.2 timed them in a Matroska source,
    // to the millisecond: each frame ends a third of a millisecond after the next one starts.
    let csv = "9.920000,1024\n9.941000,1024\n9.963000,1024\n9.984000,1024\n";
    assert_eq!(gaps_of(csv, 48_000), vec![gap(None, "9.92")]);
    assert_eq!(gaps_of("", 48_000), vec![]);
    // Lines that end in a carriage return, as on Windows.
    assert_eq!(
        gaps_of("1,1000\r\n3,1000\r\n", 1000),
        vec![gap(None, "1"), gap(Some("2"), "3")]
    );
    // An AC-3 frame carries side data, and ffprobe 9.0.2 writes an empty field for it.
    assert_eq!(
        gaps_of("0.000000,1280,\n0.029000,1536,\n0.061000,1536,\n", 48_000),
        vec![gap(None, "0")]
    );
}

#[test]
fn a_frame_lasts_its_samples_and_not_the_length_of_its_packet() {
    // ffprobe 9.0.2 on an MP4 copy of a source whose audio stops at 10.0055 s and resumes at
    // 100.011 s. The packet in front of the gap lasts 90 s in the file, and it decodes to 1024
    // samples. The second read lands on that packet again.
    let csv = "9.962500,16\n9.962833,1024\n9.984167,1024\n9.984167,1024\n\
               100.011000,1024\n100.032333,1024\n";
    let end = seconds("9.984167")
        .add(Rational::new(1024, 48_000).unwrap())
        .unwrap();
    assert_eq!(
        gaps_of(csv, 48_000),
        vec![
            gap(None, "9.9625"),
            AudioGap {
                from: Some(end),
                to: seconds("100.011"),
            },
        ]
    );
}

#[test]
fn a_gap_of_at_most_the_minimum_joins_its_frames() {
    // Frames of 1 s. 0.1 s between the first two joins them, and 0.2 s is a gap.
    assert_eq!(
        gaps_of("0,1000\n1.1,1000\n2.3,1000\n", 1000),
        vec![gap(None, "0"), gap(Some("2.1"), "2.3")]
    );
    // A frame without a sample count lasts no time.
    assert_eq!(
        gaps_of("5,N/A\n6,1000\n", 1000),
        vec![gap(None, "5"), gap(Some("5"), "6")]
    );
}

#[test]
fn a_frame_without_a_timestamp_follows_the_frame_in_front_of_it() {
    // The AAC of an MPEG-TS source whose audio the analysis missed: only the first frame of
    // each PES packet has a timestamp. The two frames in front of the first timestamp end at
    // it, and a frame behind a frame starts where that one ends.
    let csv = "N/A,1000\nN/A,1000\n10,1000\nN/A,1000\nN/A,1000\n13,1000\n20,1000\nN/A,1000\n";
    assert_eq!(
        gaps_of(csv, 1000),
        vec![gap(None, "8"), gap(Some("14"), "20")]
    );
    // A timestamp in front of the start of the file.
    assert_eq!(
        gaps_of("-0.5,1000\n0.5,1000\n2,1000\n", 1000),
        vec![gap(None, "-0.5"), gap(Some("1.5"), "2")]
    );
    // Frames without a timestamp and nothing behind them have no place.
    assert_eq!(gaps_of("N/A,1000\nN/A,1000\n", 1000), vec![]);
}

#[test]
fn the_frames_of_each_read_join_where_they_belong_in_time() {
    // The second read lands in front of the end of the first one and repeats two frames.
    assert_eq!(
        gaps_of(
            "10,1000\n11,1000\n12,1000\n11,1000\n12,1000\n30,1000\n",
            1000
        ),
        vec![gap(None, "10"), gap(Some("13"), "30")]
    );
    // The seek of an MPEG-TS source can land far in front of its target.
    assert_eq!(
        gaps_of("10,1000\n11,1000\n5,1000\n6,1000\n40,1000\n", 1000),
        vec![gap(None, "5"), gap(Some("7"), "10"), gap(Some("12"), "40")]
    );
}

#[test]
fn a_line_of_a_frame_gives_the_six_values_of_ffprobe() {
    let line = |start: Option<&str>, has_position, samples, channels, layout| FrameLine {
        start: start.map(seconds),
        has_position,
        sample_format: Some("fltp"),
        samples,
        channels,
        layout,
    };
    let read = |text| FrameLine::parse(text).unwrap();
    // Lines of ffprobe 9.1.
    let surround = line(
        Some("0.027"),
        true,
        1536,
        Some(6),
        Some(Cow::Borrowed("5.1(side)")),
    );
    assert_eq!(read("0.027000,2338,fltp,1536,6,5.1(side)"), surround);
    // The empty fields that ffprobe 9.0.2 wrote for the side data of a frame of AC-3.
    assert_eq!(read("0.027000,2338,fltp,1536,6,5.1(side),"), surround);
    assert_eq!(read("0.027000,2338,fltp,1536,6,5.1(side),,"), surround);
    let stereo = Some(Cow::Borrowed("stereo"));
    assert_eq!(
        read("1.421333,N/A,fltp,1024,2,stereo"),
        line(Some("1.421333"), false, 1024, Some(2), stereo.clone())
    );
    assert_eq!(
        read("N/A,547,fltp,1024,2,stereo"),
        line(None, true, 1024, Some(2), stereo)
    );
    assert_eq!(
        read("0.000000,547,fltp,1024,4,4 channels (FL+FR+LFE+TC)"),
        line(
            Some("0"),
            true,
            1024,
            Some(4),
            Some(Cow::Borrowed("4 channels (FL+FR+LFE+TC)"))
        )
    );
    // What ffprobe does not know.
    let unknown = line(Some("0"), true, 0, None, None);
    assert_eq!(read("0.000000,78,fltp,N/A,0,unknown"), unknown);
    assert_eq!(read("0.000000,78,fltp,N/A,N/A,N/A"), unknown);
    for sample_format in ["N/A", "unknown"] {
        let text = format!("0,78,{sample_format},4096,2,stereo");
        assert_eq!(FrameLine::parse(&text).unwrap().sample_format, None);
    }
    // ffprobe writes a name with a comma or a quote between two quotes.
    for (field, name) in [
        ("\"2 channels (FL@a,b+FR)\"", "2 channels (FL@a,b+FR)"),
        ("\"a \"\"b\"\", c\"", "a \"b\", c"),
        ("\"\"\"\"", "\""),
    ] {
        for end in ["", ",", ",,"] {
            let text = format!("0,78,fltp,1024,2,{field}{end}");
            let found = FrameLine::parse(&text).unwrap().layout;
            assert_eq!(found.as_deref(), Some(name), "{text}");
        }
    }
}

#[test]
fn an_answer_of_frames_that_cannot_be_read_fails() {
    let fails = |csv: &[u8], rate| {
        matches!(
            fold_at(rate).and_then(|fold| read_frame_lines(csv, fold, |_| {})),
            Err(ProbeParseError::Invalid(
                ProbeDataError::InvalidFrames { .. }
            ))
        )
    };
    const FRAME: &str = "1.5,0,fltp,1024,2,stereo";
    assert!(!fails(FRAME.as_bytes(), 48_000));
    for csv in [
        "1.5\n",
        "1.5,1024\n",
        // ffprobe 4.4 knows no pts_time.
        "547,fltp,1024,2,stereo\n",
        "N/A,fltp,1024,2,stereo\n",
        "547,fltp,1024,2,stereo,\n",
        "1.5,0,fltp,1024,2\n",
        "1.5,0,fltp,1024,2,\n",
        "1.5,0,fltp,1024,2,,\n",
        "1.5,0,fltp,1024,2,\"\"\n",
        "1.5,0,fltp,1024,2,stereo,5\n",
        "1.5,0,fltp,1024,2,stereo,,5\n",
        "1.5,0,fltp,1024,2,\"a,b\n",
        "1.5,0,fltp,1024,2,\"a\"b\n",
        "1.5,0,fltp,1024,2,\"a\",5\n",
        "x,0,fltp,1024,2,stereo\n",
        "1.5.2,0,fltp,1024,2,stereo\n",
        ",0,fltp,1024,2,stereo\n",
        "1.5,x,fltp,1024,2,stereo\n",
        "1.5,-1,fltp,1024,2,stereo\n",
        "1.5,,fltp,1024,2,stereo\n",
        "1.5,0,fltp,-1,2,stereo\n",
        "1.5,0,fltp,1.5,2,stereo\n",
        "1.5,0,fltp,4294967296,2,stereo\n",
        "1.5,0,fltp,1024,x,stereo\n",
        "1.5,0,fltp,1024,-1,stereo\n",
    ] {
        assert!(fails(csv.as_bytes(), 48_000), "{csv:?}");
    }
    assert!(fails(FRAME.as_bytes(), 0));
    assert!(fails(&[FRAME.as_bytes(), b"\n\xff\n"].concat(), 48_000));
    // The limit counts the whole line with its line end. One byte more is no line.
    let line = |length: usize| {
        let mut line = FRAME.as_bytes().to_vec();
        line.resize(length, b',');
        line
    };
    for end in ["", "\n", "\r\n"] {
        let ended = |whole: usize| {
            let mut csv = line(whole - end.len());
            csv.extend_from_slice(end.as_bytes());
            if !end.is_empty() {
                csv.extend_from_slice(FRAME.as_bytes());
            }
            csv
        };
        assert!(!fails(&ended(FRAME_LINE_LIMIT), 48_000), "{end:?}");
        assert!(fails(&ended(FRAME_LINE_LIMIT + 1), 48_000), "{end:?}");
    }
}

#[test]
fn a_frame_counts_when_it_reaches_into_a_range() {
    let range = |start: Option<&str>, end| (start.map(seconds), seconds(end));
    let counted = CountedRanges::new(&[
        range(Some("40"), "50"),
        range(Some("20"), "25"),
        range(Some("24"), "30"),
    ])
    .unwrap();
    // The bounds of the request lie 1 microsecond outward.
    for (start, end, counts) in [
        ("0", "19.999998", false),
        ("0", "19.999999", false),
        ("0", "20", true),
        ("19.9999985", "19.9999995", true),
        ("22", "22", true),
        ("0", "100", true),
        ("30", "31", true),
        ("30.000001", "31", true),
        ("30.0000011", "31", false),
        ("31", "39.999999", false),
        ("31", "40", true),
        ("50.000001", "50.000001", true),
        ("50.000002", "60", false),
    ] {
        let reached = counted.reached_by(seconds(start), seconds(end));
        assert_eq!(reached, counts, "{start} {end}");
    }
    let from_the_start = CountedRanges::new(&[range(None, "10")]).unwrap();
    assert!(from_the_start.reached_by(seconds("-5"), seconds("-4")));
    assert!(!from_the_start.reached_by(seconds("10.1"), seconds("11")));
    let nothing = CountedRanges::new(&[]).unwrap();
    assert!(!nothing.reached_by(seconds("0"), seconds("1")));
}

#[test]
fn the_frames_outside_of_the_counted_ranges_change_only_the_formats_and_the_progress() {
    // Frames of 1 s in the counted range from 20 s to 30 s, with a gap in it.
    let inside = "19.5,1000\n20.5,1000\n25,1000\n26,1000\n";
    // Frames in front of it and behind it: another length, gaps of their own, and frames
    // without a timestamp at the start of the answer.
    let whole = format!("N/A,900\nN/A,900\n8,1000\n9,1500\n12,7000\n{inside}35,2000\n40,1000\n");
    let read = |csv: &str| {
        let counted = CountedRanges::new(&[(Some(seconds("20")), seconds("30"))]).unwrap();
        let fold = FrameFold::new(1000, seconds("0.1"), counted, formats_at(1000)).unwrap();
        let mut ends = Vec::new();
        let lines = frame_lines(csv);
        let run = read_frame_lines(lines.as_bytes(), fold, |end| ends.push(end)).unwrap();
        (answer_of(run).unwrap(), ends)
    };
    let (short, short_ends) = read(inside);
    let (long, long_ends) = read(&whole);
    assert_eq!(short.gaps, vec![gap(None, "19.5"), gap(Some("21.5"), "25")]);
    assert_eq!(short.end, Some(seconds("27")));
    assert_eq!(short.longest_frame, Some(seconds("1")));
    assert_ne!(short.formats, long.formats);
    assert_eq!(without_formats(short), without_formats(long));
    assert_eq!((short_ends.len(), long_ends.len()), (4, 9));
    // Frames without a timestamp count one by one: the first one ends in front of the range.
    let (late, _) = read("N/A,900\nN/A,900\n20.5,1000\n");
    assert_eq!(late.gaps, vec![gap(None, "19.6")]);
    let (later, _) = read("N/A,900\nN/A,900\n21,1000\n");
    assert_eq!(later.gaps, vec![gap(None, "19.2")]);
}

#[test]
fn a_frame_without_a_timestamp_starts_a_step_only_at_the_start_of_a_range() {
    // The two frames in front of the first timestamp end at it. The change at the second one
    // has its place there.
    let csv = "N/A,0,fltp,1000,2,stereo\nN/A,0,fltp,1000,1,mono\n10,0,fltp,1000,1,mono\n";
    let formats = run_of_lines(csv, 1000).unwrap().formats;
    let stereo = AudioLayout {
        name: Some("stereo".to_owned()),
        channels: Some(2),
    };
    let part = |start, end| [(seconds(start), seconds(end))];
    let formats = [formats];
    let layout_in = |start, end| source_layout(&formats, &stereo, &part(start, end));
    assert!(!layout_in("7", "8").varies);
    assert!(layout_in("8", "8.5").varies);
    assert!(!layout_in("10", "11").varies);
    assert_eq!(layout_in("10", "11").layout.channels, Some(1));
    for (start, end, holds) in [("8", "9", false), ("8.9", "9.1", true), ("9", "10", false)] {
        let part = part(start, end)[0];
        assert_eq!(holds_change(&formats, part), holds, "{start} {end}");
    }
    // Without a timestamp behind them, the frames have no place.
    let nothing = run_of_lines("N/A,0,fltp,1000,2,stereo\n", 1000).unwrap();
    assert_eq!(nothing.formats, RangeFormats::default());
}

#[test]
fn the_frames_in_front_of_the_first_timestamp_take_no_memory_each() {
    // Frames of 1 s without a timestamp, then two of 0.5 s and one of 1 s.
    let frame = |samples: u32| format!("N/A,0,fltp,{samples},2,stereo");
    let counted = CountedRanges::new(&[(Some(seconds("10998.6")), seconds("20000"))]).unwrap();
    let mut fold = FrameFold::new(1000, seconds("0.1"), counted, formats_at(1000)).unwrap();
    for _ in 0..10_000 {
        fold.add_line(frame(1000).as_bytes()).unwrap();
    }
    for samples in [500, 500, 1000] {
        fold.add_line(frame(samples).as_bytes()).unwrap();
    }
    assert_eq!(fold.unplaced, [(1000, 10_000), (500, 2), (1000, 1)]);
    // They end at 11000 s. The first one that reaches into the range starts at 10998.5 s.
    fold.add_line(b"11000,0,fltp,1000,2,stereo").unwrap();
    let answer = answer_of(fold.finish().unwrap()).unwrap();
    assert_eq!(answer.gaps, [gap(None, "10998.5")]);
    assert_eq!(answer.end, Some(seconds("11001")));
    assert_eq!(answer.longest_frame, Some(seconds("1")));
    // The list has all of them, from 998 s on.
    let stereo = AudioLayout::default();
    for (start, end, alone) in [("900", "998", None), ("900", "998.1", Some(true))] {
        let part = (seconds(start), seconds(end));
        let found = source_layout(&answer.formats, &stereo, &[part]);
        assert_eq!(found.alone, alone, "{end}");
    }

    // More than a million entries fail. A frame like the one in front of it adds none.
    let mut fold = fold_at(1000).unwrap();
    fold.unplaced = vec![(1000, 1); MOST_AUDIO_GAPS];
    fold.add_line(frame(1000).as_bytes()).unwrap();
    let error = fold.add_line(frame(500).as_bytes()).unwrap_err();
    assert!(error.to_string().contains("do not go on"), "{error}");
}

#[test]
fn a_time_without_a_byte_position_is_a_calculated_one() {
    // The change at the second frame can lie anywhere in the step from 0 s to 2 s when ffprobe
    // knows no position of its packet.
    for (position, near_the_start) in [("0", false), ("N/A", true)] {
        let csv = format!(
            "0,0,fltp,1000,2,stereo\n1,{position},fltp,1000,1,mono\n2,0,fltp,1000,1,mono\n"
        );
        let formats = [run_of_lines(&csv, 1000).unwrap().formats];
        let holds = |start, end| holds_change(&formats, (seconds(start), seconds(end)));
        assert_eq!(holds("0", "0.5"), near_the_start, "{position}");
        assert!(holds("0.9", "1.1"), "{position}");
    }
}

#[test]
fn a_read_that_finds_more_than_a_million_gaps_fails() {
    // Frames of 1 ms with a hole of 3 ms behind each.
    let mut fold = fold_at(1000).unwrap();
    let rest = "0,fltp,1,2,stereo";
    for index in 0..MOST_AUDIO_GAPS {
        let line = format!("{}.{:03},{rest}", index * 4 / 1000, index * 4 % 1000);
        fold.add_line(line.as_bytes()).unwrap();
    }
    let next = fold
        .add_line(format!("4000.000,{rest}").as_bytes())
        .unwrap_err();
    assert!(next.to_string().contains("too many gaps"), "{next}");
}

#[test]
fn the_gaps_of_all_runs_count_together_and_a_gap_that_two_of_them_read_counts_once() {
    // Runs that each found 600 000 frames of 1 ms with holes of 3 ms, from `first` on.
    let run = |first: i64| {
        let mut found = FrameStretches::new(seconds("0.1"));
        for index in first..first + 600_000 {
            let at = |ms| Rational::new(ms, 1000).unwrap();
            found.add(at(index * 4), at(index * 4 + 1)).unwrap();
        }
        Some(Ok(RangeFrames {
            found,
            formats: RangeFormats::default(),
        }))
    };
    let read = |answers| join_range_answers(answers, seconds("0.1"));
    let twice = read(vec![run(0), run(0)]).unwrap();
    assert_eq!(twice.fine_gaps.len(), 600_000);
    let error = read(vec![run(0), run(600_000)]).unwrap_err();
    assert!(error.to_string().contains("too many gaps"), "{error}");
}

#[test]
fn the_changes_of_the_format_of_all_runs_count_together() {
    // Each frame has another count of channels than the one in front of it.
    let mut fold = formats_at(1000);
    for index in 0..600_000 {
        let frame = FormatFrame {
            start: Rational::new(index, 1000).unwrap(),
            time: FrameTime::Own,
            samples: 1,
            sample_format: None,
            channels: Some(if index % 2 == 0 { 1 } else { 2 }),
            layout: None,
        };
        fold.add(&frame).unwrap();
    }
    let formats = fold.finish().unwrap();
    let run = || {
        Some(Ok(RangeFrames {
            found: FrameStretches::new(seconds("0.1")),
            formats: formats.clone(),
        }))
    };
    let read = |answers| join_range_answers(answers, seconds("0.1"));
    assert_eq!(read(vec![run()]).unwrap().formats.len(), 1);
    let error = read(vec![run(), run()]).unwrap_err();
    assert!(error.to_string().contains("changes too often"), "{error}");
}

#[test]
fn a_line_without_an_end_fails_before_it_is_in_memory() {
    /// Gives the letter `a` for good, and counts what it gave.
    struct Endless(usize);
    impl Read for Endless {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            buffer.fill(b'a');
            self.0 += buffer.len();
            Ok(buffer.len())
        }
    }
    let mut endless = Endless(0);
    assert!(read_frame_lines(&mut endless, fold_at(48_000).unwrap(), |_| {}).is_err());
    assert!(endless.0 < 100_000, "{} bytes", endless.0);
}

#[test]
fn an_answer_that_breaks_off_fails() {
    /// Gives one frame, and then the error of a pipe that broke.
    struct Broken(bool);
    impl Read for Broken {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            if std::mem::replace(&mut self.0, true) {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            let line = b"1.5,0,fltp,1024,2,stereo\n";
            buffer[..line.len()].copy_from_slice(line);
            Ok(line.len())
        }
    }
    assert!(read_frame_lines(Broken(false), fold_at(48_000).unwrap(), |_| {}).is_err());
}

#[test]
fn an_answer_reads_the_same_however_it_arrives() {
    /// Gives one byte at a time, so each line arrives in pieces.
    struct Slow<'a>(&'a [u8]);
    impl Read for Slow<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let length = buffer.len().min(1);
            self.0.read(&mut buffer[..length])
        }
    }
    // With a gap, a frame without a timestamp, Windows line ends, and no end of the last line.
    let csv = "10.000,1024\r\nN/A,1024\r\n\r\n12.5,1024,\r\n12.521,1024";
    let lines = frame_lines(csv);
    let slow = Slow(lines.as_bytes());
    let found = read_frame_lines(slow, fold_at(48_000).unwrap(), |_| {}).unwrap();
    let found = answer_of(found).unwrap();
    let whole = answer_of(run_of_lines(&lines, 48_000).unwrap()).unwrap();
    assert_eq!(found, whole);
    assert_eq!(found.gaps.len(), 2);
    assert!(found.end.is_some_and(|end| end > seconds("12.54")));
}

#[test]
fn the_answers_of_the_runs_join_in_order_and_the_first_failure_wins() {
    let join = |answers| join_range_answers(answers, seconds("0.1"));
    let ok = |csv: &str| Some(Ok(run_of_lines(&frame_lines(csv), 1000).unwrap()));
    let failed = || {
        Some(Err(ProbeError::ProcessFailed {
            code: Some(1),
            stderr: Vec::new(),
        }))
    };
    let frames = |answers| without_formats(join(answers).unwrap());
    // The runs overlap, one holds nothing, and their order does not change the answer.
    let expected = frames_of("1,1000\n1.5,1000\n5,2000\n", 1000);
    assert_eq!(
        frames(vec![ok("1,1000\n5,2000"), ok(""), ok("1.5,1000\n")]),
        expected
    );
    assert_eq!(
        frames(vec![ok("1.5,1000\n"), ok("1,1000\n5,2000"), ok("")]),
        expected
    );
    assert_eq!(expected.gaps, vec![gap(None, "1"), gap(Some("2.5"), "5")]);
    // A frame without a timestamp at the start of a slice ends where the next frame of that
    // slice starts. It does not follow the last frame of the slice in front.
    assert_eq!(
        frames(vec![ok("1,1000\n"), ok("N/A,500\n9,1000\n")]).gaps,
        vec![gap(None, "1"), gap(Some("2"), "8.5")]
    );
    // Frames with no place say nothing about the frames of another slice.
    assert_eq!(
        frames(vec![ok("N/A,5000\n"), ok("1,1000\n"), ok("N/A,5000\n")]),
        frames_of("1,1000\n", 1000)
    );
    // The list of each run stays a list of its own, in the order of the runs.
    let formats = |csv: &str| run_of_lines(&frame_lines(csv), 1000).unwrap().formats;
    assert_eq!(
        join(vec![ok("1,1000\n2,1000\n"), ok(""), ok("3,1000\n")])
            .unwrap()
            .formats,
        vec![
            formats("1,1000\n2,1000\n"),
            RangeFormats::default(),
            formats("3,1000\n"),
        ]
    );
    // A run that stopped in front of the failure does not hide it: it never started, or it
    // worked when the other one failed.
    let ended = || Some(Err(ProbeError::Canceled));
    assert!(matches!(
        join(vec![ok("1,2"), None, ended(), failed(), None]),
        Err(ProbeError::ProcessFailed { .. })
    ));
    assert!(matches!(
        join(vec![ok("1,2"), ended()]),
        Err(ProbeError::Canceled)
    ));
    assert!(matches!(
        join(vec![failed(), ok("1,2")]),
        Err(ProbeError::ProcessFailed { .. })
    ));
    // Skipped runs and no failure: only a cancel skips a run then.
    assert!(matches!(
        join(vec![ok("1,2"), None]),
        Err(ProbeError::Canceled)
    ));
    assert_eq!(frames(Vec::new()), AudioFrames::default());
}
