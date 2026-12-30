//! The read of the gaps inside the audio stream: its ranges, its time limits, its progress, and the
//! audio graph that it gives.

use super::*;

/// [`prepare_reading_first_packet`] with the read of the gaps inside the audio stream
/// injected too.
fn prepare_reading_gaps(
    directory: &TestDirectory,
    streams: ExportStreams,
    probe: MediaProbe,
    segments: &[(i64, i64)],
    cancel: &AtomicBool,
    first_audio_packet: impl FnMut(
        &Path,
        &Path,
        u32,
        &AtomicBool,
    ) -> Result<Option<FirstAudioPacket>, ProbeError>,
    audio_gaps: impl FnMut(
        &Path,
        &Path,
        &AudioGapRead<'_>,
        &AtomicBool,
    ) -> Result<AudioFrames, ProbeError>,
) -> Result<PreparedExport, ExportCommandError> {
    prepare_reading_audio_and_gaps(
        directory,
        streams,
        probe,
        segments,
        cancel,
        first_audio_packet,
        sample_rate_not_read,
        audio_gaps,
    )
}

// -- the read of the gaps inside the audio stream ------------------------------------------

/// A read of the gaps inside the audio stream that a test expects never to run: no chain reads
/// the stream, the plan refuses the segments, or a cancel ends the run first.
fn gaps_not_read(
    _: &Path,
    _: &Path,
    _: &AudioGapRead<'_>,
    _: &AtomicBool,
) -> Result<AudioFrames, ProbeError> {
    unreachable!("the test expects no read of the gaps inside the audio stream")
}

/// The gaps that ffprobe reads in an audio stream that stops at 10 s and resumes at 100 s.
fn gap_from_10_to_100(
    _: &Path,
    _: &Path,
    _: &AudioGapRead<'_>,
    _: &AtomicBool,
) -> Result<AudioFrames, ProbeError> {
    let gaps = vec![
        ffmpeg::AudioGap {
            from: None,
            to: Rational::new(0, 1).unwrap(),
        },
        ffmpeg::AudioGap {
            from: Some(Rational::new(10, 1).unwrap()),
            to: Rational::new(100, 1).unwrap(),
        },
    ];
    Ok(AudioFrames {
        fine_gaps: gaps.clone(),
        gaps,
        end: Some(Rational::new(120, 1).unwrap()),
        longest_frame: Rational::new(1024, 48_000),
        formats: Vec::new(),
    })
}

#[test]
fn the_read_of_the_gaps_gets_the_stream_its_rate_and_the_segments_in_seconds() {
    let directory = TestDirectory::new();
    let read = RefCell::new(None);
    prepare_reading_gaps(
        &directory,
        ExportStreams::VideoAndAudio,
        sample_probe_with_a_missed_audio_start(),
        &[(60, 62), (3, 20)],
        &AtomicBool::new(false),
        first_packet_unread,
        |_, _, gap_read: &AudioGapRead<'_>, _| {
            *read.borrow_mut() = Some((
                gap_read.stream_index,
                gap_read.sample_rate,
                gap_read.ranges.to_vec(),
                gap_read.counted.to_vec(),
                gap_read.min_gap,
            ));
            Ok(AudioFrames::default())
        },
    )
    .unwrap();
    let whole = |seconds| Rational::new(seconds, 1).unwrap();
    assert_eq!(
        read.into_inner(),
        Some((
            1,
            48_000,
            // The input of each piece: from 12 s in front of its seek to 12 s behind its end.
            vec![(Some(whole(43)), whole(74)), (None, whole(32))],
            // Each piece from 5 s in front of its In point, and from the start of the file when
            // the file starts less than 5 s in front of it.
            vec![(Some(whole(55)), whole(62)), (None, whole(20))],
            Rational::new(1, 10).unwrap(),
        ))
    );
}

#[test]
fn a_long_gap_inside_the_audio_gets_a_cut_in_the_graph_of_the_audio() {
    for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
        let directory = TestDirectory::new();
        let prepared = prepare_reading_gaps(
            &directory,
            streams,
            sample_probe_with_a_missed_audio_start(),
            &[(5, 110)],
            &AtomicBool::new(false),
            first_packet_unread,
            gap_from_10_to_100,
        )
        .unwrap();
        // From 10.25 s to 99.75 s, 5.25 s behind the In point.
        assert_eq!(
            prepared.plan.segments[0].audio_cuts,
            [AudioCut {
                start: 492_000,
                end: 4_788_000
            }]
        );
        let graph = if streams == ExportStreams::VideoAndAudio {
            audio_graph_of(&prepared)
        } else {
            graph_of(&prepared)
        };
        assert!(
            graph.contains("[p0_0]atrim=end_sample=252000,apad=whole_len=4548000[q0_0]"),
            "{graph}"
        );
    }
}

#[test]
fn too_many_long_gaps_refuse_the_export_before_the_reservation() {
    // 257 gaps of 61 s, with one second of audio in front of each.
    let too_many = |_: &Path, _: &Path, _: &AudioGapRead<'_>, _: &AtomicBool| {
        let whole = |seconds| Rational::new(seconds, 1).unwrap();
        Ok(AudioFrames {
            gaps: (0..257)
                .map(|index| ffmpeg::AudioGap {
                    from: Some(whole(62 * index + 1)),
                    to: whole(62 * index + 62),
                })
                .collect(),
            end: Some(whole(62 * 257 + 1)),
            ..AudioFrames::default()
        })
    };
    for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
        let directory = TestDirectory::new();
        let error = prepare_reading_gaps(
            &directory,
            streams,
            sample_probe_with_a_missed_audio_start(),
            &[(0, 62 * 257 + 1)],
            &AtomicBool::new(false),
            first_packet_unread,
            too_many,
        )
        .map(|_| ())
        .unwrap_err();
        assert_eq!(error.code, ExportErrorCode::AudioGapTooLong);
        assert_eq!(leftover_reservations(&directory), 0);
    }
}

#[test]
fn a_failed_read_of_the_gaps_cuts_no_gap_and_a_cancel_ends_the_run() {
    let directory = TestDirectory::new();
    let prepare = |cancel: &AtomicBool, gaps: Result<AudioFrames, ProbeError>| {
        prepare_reading_gaps(
            &directory,
            ExportStreams::VideoAndAudio,
            sample_probe_with_a_missed_audio_start(),
            &[(5, 110)],
            cancel,
            first_packet_unread,
            {
                let mut gaps = Some(gaps);
                move |_, _, _, _| gaps.take().expect("one source is read once")
            },
        )
    };
    let failed = ProbeError::ProcessFailed {
        code: Some(1),
        stderr: Vec::new(),
    };
    {
        let unread = prepare(&AtomicBool::new(false), Err(failed)).unwrap();
        assert_eq!(unread.plan.segments[0].audio_cuts, []);
    }
    let canceled = prepare(&AtomicBool::new(false), Err(ProbeError::Canceled));
    assert!(
        matches!(&canceled, Err(error) if error.code == ExportErrorCode::Canceled),
        "a cancel that stops the read ends the run"
    );
    // A cancel that arrives as the first read of the audio ends stops the run before the read
    // of the gaps starts.
    let cancel = AtomicBool::new(false);
    let error = prepare_reading_gaps(
        &directory,
        ExportStreams::VideoAndAudio,
        sample_probe_with_a_missed_audio_start(),
        &[(5, 110)],
        &cancel,
        |_, _, _, _| {
            cancel.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(Some(packet_at(0)))
        },
        gaps_not_read,
    );
    assert!(matches!(&error, Err(error) if error.code == ExportErrorCode::Canceled));
    assert_eq!(leftover_reservations(&directory), 0);
}

/// Read the gaps of one piece of `source` with `size_of` and `audio_gaps`.
fn read_gaps_of(
    source: &Path,
    flv: Option<(&FlvInput, &Path)>,
    cancel: &AtomicBool,
    stage: &PreparationStageCell,
    size_of: impl FnOnce(&Path) -> Option<u64>,
    audio_gaps: impl FnOnce(
        &Path,
        &Path,
        &AudioGapRead<'_>,
        &AtomicBool,
    ) -> Result<AudioFrames, ProbeError>,
) -> Result<AudioFrames, ExportCommandError> {
    let ranges = gap_ranges(
        &sample_probe_with_audio(),
        &[vec![SegmentBoundary {
            source: 0,
            in_pts: Pts::new(0),
            out_pts: Pts::new(90_000),
        }]],
        flv.is_some(),
        ExportStreams::VideoAndAudio,
    )
    .unwrap();
    let check = AudioCheck::new([Some(ranges.checked())]);
    stage.start_check(Arc::clone(&check));
    read_audio_gaps(
        GapReadRequest {
            ffprobe: Path::new("ffprobe"),
            source,
            ranges: &ranges,
            flv,
            cancel,
            stage,
            check: &check.source(0),
        },
        size_of,
        audio_gaps,
    )
}

#[test]
fn a_read_of_the_gaps_has_time_for_the_size_of_what_it_reads() {
    let directory = TestDirectory::new();
    let source = directory.path.join("source.flv");
    fs::write(&source, b"media").unwrap();
    let limit_of = |flv: Option<(&FlvInput, &Path)>, size_of: fn(&Path) -> Option<u64>| {
        let limit = Cell::new(Duration::ZERO);
        read_gaps_of(
            &source,
            flv,
            &AtomicBool::new(false),
            &PreparationStageCell::default(),
            size_of,
            |_, _, read, _| {
                limit.set(read.timeout);
                Ok(AudioFrames::default())
            },
        )
        .unwrap();
        limit.get().as_secs()
    };
    // The file on the disk has 5 bytes, a started second. A file without a size has none.
    assert_eq!(limit_of(None, file_size), 31);
    assert_eq!(limit_of(None, |_| None), 30);
    assert_eq!(file_size(&directory.path.join("missing")), None);
    // The slices of an FLV source stop at the size of the input, whatever the size of the file.
    let flv = FlvInput::with_one_head(0, 1_000_000_000, &[13]);
    assert_eq!(
        limit_of(Some((&flv, &directory.path)), |_| unreachable!()),
        130
    );
}

/// The ranges of the read of the gaps for one source whose container starts at
/// `container_start`, with the pieces of `inputs`. Every time is in tenths of a second.
fn ranges_in_tenths(
    container_start: Option<i64>,
    inputs: &[&[(i64, i64)]],
    has_slices: bool,
) -> GapRanges {
    let mut probe = sample_probe_with_audio();
    probe.format_start_time = container_start.map(tenths);
    gap_ranges_of(&probe, inputs, has_slices)
}

/// [`gap_ranges`] of the source `probe`, with the pieces of `inputs` in tenths of a second.
fn gap_ranges_of(probe: &MediaProbe, inputs: &[&[(i64, i64)]], has_slices: bool) -> GapRanges {
    let piece = |&(start, end): &(i64, i64)| SegmentBoundary {
        source: 0,
        in_pts: Pts::new(start * 9_000),
        out_pts: Pts::new(end * 9_000),
    };
    let inputs: Vec<Vec<SegmentBoundary>> = inputs
        .iter()
        .map(|pieces| pieces.iter().map(piece).collect())
        .collect();
    gap_ranges(probe, &inputs, has_slices, ExportStreams::VideoAndAudio).unwrap()
}

fn tenths(tenths: i64) -> Rational {
    Rational::new(tenths, 10).unwrap()
}

#[test]
fn the_read_of_the_formats_goes_12_s_beyond_each_input() {
    let some = |start, end| (Some(tenths(start)), tenths(end));
    let none = |end| (None, tenths(end));
    // The seek of an input lies 5 s in front of its first piece.
    for (container_start, inputs, by_seek, with_slices) in [
        (
            Some(0),
            &[&[(1_000, 1_100)][..]][..],
            vec![some(830, 1_220)],
            vec![some(950, 1_220)],
        ),
        // The 12 s reach the start of the container. At the limit, there is no start too.
        (
            Some(0),
            &[&[(171, 180)], &[(170, 180)], &[(60, 180)], &[(50, 180)]],
            vec![some(1, 300), none(300), none(300), none(300)],
            vec![some(121, 300), some(120, 300), some(10, 300), none(300)],
        ),
        (
            Some(100),
            &[&[(271, 300)], &[(270, 300)]],
            vec![some(101, 420), none(420)],
            vec![some(221, 420), some(220, 420)],
        ),
        // A container that starts in front of zero, and one without a start time.
        (
            Some(-10),
            &[&[(165, 170)], &[(160, 170)]],
            vec![some(-5, 290), none(290)],
            vec![some(115, 290), some(110, 290)],
        ),
        (
            None,
            &[&[(171, 180)]],
            vec![some(1, 300)],
            vec![some(121, 300)],
        ),
        // The pieces of one input are in one range, with the time between them. The earliest
        // one is not always the first one.
        (
            Some(0),
            &[
                &[(1_000, 1_100), (5_000, 5_010)],
                &[(4_000, 4_010), (2_000, 2_500)],
            ],
            vec![some(830, 5_130), some(1_830, 4_130)],
            vec![some(950, 5_130), some(1_950, 4_130)],
        ),
    ] {
        for (has_slices, expected) in [(false, by_seek), (true, with_slices)] {
            let ranges = ranges_in_tenths(container_start, inputs, has_slices);
            assert_eq!(ranges.ranges, expected, "{inputs:?} {has_slices}");
            // The last Out point of each input is 12 s in front of the end of its range.
            let ends = expected
                .iter()
                .map(|(_, end)| end.sub(tenths(120)).unwrap());
            assert_eq!(ranges.input_ends, ends.collect::<Vec<_>>());
            let pieces: usize = inputs.iter().map(|pieces| pieces.len()).sum();
            assert_eq!(ranges.counted.len(), pieces);
        }
    }
}

#[test]
fn the_inputs_have_one_range_when_a_seek_in_the_audio_reads_the_file_from_its_start() {
    let some = |start, end| (Some(tenths(start)), tenths(end));
    let none = |end| (None, tenths(end));
    // Far from each other, and not in order of time. The second list has an input without a
    // seek.
    let far: &[&[(i64, i64)]] = &[&[(6_000, 6_100)], &[(1_000, 1_100)], &[(3_000, 3_100)]];
    let from_the_start: &[&[(i64, i64)]] = &[&[(6_000, 6_100)], &[(20, 30)]];
    let far_apart = vec![some(5_830, 6_220), some(830, 1_220), some(2_830, 3_220)];
    let with_none = vec![some(5_830, 6_220), none(150)];
    for (names, has_slices, one_range) in [
        ("matroska,webm", false, true),
        ("flv", false, true),
        ("flv", true, false),
        ("mov,mp4,m4a,3gp,3g2,mj2", false, false),
        ("mpegts", false, false),
    ] {
        let ranges = |inputs| {
            let mut probe = sample_probe_with_audio();
            probe.format_start_time = Some(tenths(0));
            probe.format_names = names.split(',').map(str::to_owned).collect();
            gap_ranges_of(&probe, inputs, has_slices)
        };
        let (far, from_the_start) = (ranges(far), ranges(from_the_start));
        if one_range {
            assert_eq!(far.ranges, [some(830, 6_220)], "{names}");
            assert_eq!(from_the_start.ranges, [none(6_220)], "{names}");
        } else if has_slices {
            let slices = [some(5_950, 6_220), some(950, 1_220), some(2_950, 3_220)];
            assert_eq!(far.ranges, slices, "{names}");
        } else {
            assert_eq!(far.ranges, far_apart, "{names}");
            assert_eq!(from_the_start.ranges, with_none, "{names}");
        }
        // The last Out points and the ranges of the gaps stay those of the pieces.
        assert_eq!(far.input_ends, [6_100, 1_100, 3_100].map(tenths), "{names}");
        assert_eq!(
            far.counted,
            [some(5_950, 6_100), some(950, 1_100), some(2_950, 3_100)],
            "{names}"
        );
        // The check of the audio counts what the read reads.
        let total = AudioCheck::new([Some(far.checked())]).progress().unwrap();
        let expected = if one_range {
            539
        } else {
            3 * if has_slices { 27 } else { 39 }
        };
        assert_eq!(total.total_us, expected * 1_000_000, "{names}");
    }
}

#[test]
fn the_read_of_the_gaps_has_no_start_where_the_export_has_no_input_seek() {
    // The ranges that count for the gaps. The slices of an FLV input change none of them.
    let ranges_of = |container_start: Option<i64>, pieces: &[(i64, i64)]| {
        let [seek, slices] = [false, true]
            .map(|has_slices| ranges_in_tenths(container_start, &[pieces], has_slices));
        assert_eq!(seek.counted, slices.counted);
        seek.counted
    };
    let ten = Some(100);
    assert_eq!(ranges_of(ten, &[(120, 200)]), [(None, tenths(200))]);
    assert_eq!(
        ranges_of(ten, &[(160, 200)]),
        [(Some(tenths(110)), tenths(200))]
    );
    // At the limit, the seek of the export is zero, and the export writes none.
    assert_eq!(ranges_of(ten, &[(150, 200)]), [(None, tenths(200))]);
    assert_eq!(
        ranges_of(ten, &[(151, 200)]),
        [(Some(tenths(101)), tenths(200))]
    );
    // A container without a start time starts at zero for the plan.
    assert_eq!(
        ranges_of(None, &[(50, 60), (51, 60)]),
        [(None, tenths(60)), (Some(tenths(1)), tenths(60))]
    );
    // Each range has its margin before the ranges join: 5 s between two pieces make the ranges
    // touch, and 5.1 s do not.
    assert_eq!(
        ranges_of(None, &[(200, 300), (350, 400), (351, 400)]),
        [
            (Some(tenths(150)), tenths(300)),
            (Some(tenths(300)), tenths(400)),
            (Some(tenths(301)), tenths(400)),
        ]
    );
}

#[test]
fn a_stop_that_the_failed_read_of_the_gaps_did_not_report_ends_the_run() {
    // The process fails in the poll in which the flag comes, and the runner looks at the exit
    // first.
    let cancel = AtomicBool::new(false);
    let error = read_gaps_of(
        Path::new("source.mp4"),
        None,
        &cancel,
        &PreparationStageCell::default(),
        |_| Some(1),
        |_, _, _, _| {
            cancel.store(true, Ordering::SeqCst);
            Err(ProbeError::ProcessFailed {
                code: Some(1),
                stderr: Vec::new(),
            })
        },
    )
    .unwrap_err();
    assert_eq!(error.code, ExportErrorCode::Canceled);
}

#[test]
fn a_stop_during_the_look_at_the_size_starts_no_read_of_the_gaps() {
    let cancel = AtomicBool::new(false);
    let error = read_gaps_of(
        Path::new("source.mp4"),
        None,
        &cancel,
        &PreparationStageCell::default(),
        |_| {
            cancel.store(true, Ordering::SeqCst);
            Some(1)
        },
        gaps_not_read,
    )
    .unwrap_err();
    assert_eq!(error.code, ExportErrorCode::Canceled);
}

#[test]
fn the_time_of_a_read_of_the_gaps_ends_with_the_read_also_when_it_fails() {
    let stage = PreparationStageCell::default();
    read_gaps_of(
        Path::new("source.mp4"),
        None,
        &AtomicBool::new(false),
        &stage,
        |_| Some(1),
        |_, _, _, _| {
            assert!(stage.long_reads().running.is_some());
            std::thread::sleep(Duration::from_millis(20));
            Err(ProbeError::Spawn {
                source: std::io::ErrorKind::NotFound.into(),
            })
        },
    )
    .unwrap();
    let time = stage.reported_read_time();
    assert!(time >= Duration::from_millis(20), "{time:?}");
    std::thread::sleep(Duration::from_millis(5));
    assert_eq!(stage.reported_read_time(), time);
}

#[test]
fn the_limit_of_a_read_of_the_gaps_grows_by_one_second_for_each_started_10_mb() {
    let clock = LongReadClock::default();
    let seconds = |size| clock.limit(size).as_secs();
    assert_eq!(seconds(None), 30);
    assert_eq!(seconds(Some(0)), 30);
    assert_eq!(seconds(Some(1)), 31);
    assert_eq!(seconds(Some(10_000_000)), 31);
    assert_eq!(seconds(Some(10_000_001)), 32);
    // A recording of 19 GB.
    assert_eq!(seconds(Some(19_000_000_000)), 30 + 1900);
    assert_eq!(seconds(Some(u64::MAX)), 30 + 12 * 60 * 60);
    // A decode also has the time that its pictures play (ADR 102).
    let of_a_decode = |size, played| {
        clock
            .limit_of_a_decode(size, Duration::from_secs(played))
            .as_secs()
    };
    assert_eq!(of_a_decode(Some(10_000_001), 3600), 32 + 3600);
    assert_eq!(of_a_decode(Some(1), u64::MAX), 30 + 12 * 60 * 60);
}

#[test]
fn the_reads_of_the_gaps_of_one_preparation_share_12_hours_above_their_first_30_s() {
    let hour = Duration::from_secs(3600);
    let mut now = Instant::now();
    let mut clock = LongReadClock::default();
    let mut read = |size: u64, time: Duration| {
        let limit = clock.limit(Some(size));
        clock.running = Some((LongRead::AudioGaps, now, limit));
        now += time;
        clock.end(now);
        (limit, clock.time(now))
    };
    let half = ffmpeg::PROBE_TIMEOUT / 2;
    // 1 TB and more: every read asks for more than there is. A read that ends within its first
    // 30 s takes nothing of the 12 hours, and a read takes only the time that it ran.
    assert_eq!(read(u64::MAX, half), (12 * hour + 2 * half, half));
    let (limit, time) = read(u64::MAX, 7 * hour + 2 * half);
    assert_eq!(limit, 12 * hour + 2 * half);
    assert_eq!(time, 7 * hour + 3 * half);
    // The next source has the 5 hours that are left. It runs past its limit, and counts for no
    // more than the limit.
    let (limit, time) = read(u64::MAX, 9 * hour);
    assert_eq!(limit, 5 * hour + 2 * half);
    assert_eq!(time, 12 * hour + 5 * half);
    // Nothing is left.
    assert_eq!(read(u64::MAX, half).0, ffmpeg::PROBE_TIMEOUT);
}

#[test]
fn a_scan_shares_the_12_hours_with_the_reads_of_the_gaps_and_has_a_time_of_its_own() {
    let start = Instant::now();
    let at = |seconds| start + Duration::from_secs(seconds);
    let seconds = Duration::from_secs;
    let mut clock = LongReadClock {
        running: Some((LongRead::FlvScan, at(0), seconds(200))),
        ..LongReadClock::default()
    };
    assert_eq!(clock.time(at(50)), seconds(50));
    assert_eq!(clock.reported_read_time(at(50)), Duration::ZERO);
    // A blocked call of the scan counts up to the limit.
    assert_eq!(clock.time(at(900)), seconds(200));
    clock.end(at(130));
    assert_eq!(clock.time(at(900)), seconds(130));
    assert_eq!(clock.reported_read_time(at(900)), Duration::ZERO);
    // The scan took 100 s above its first 30 s.
    let twelve_hours = 12 * 60 * 60;
    assert_eq!(
        clock.limit(Some(u64::MAX)),
        seconds(30 + twelve_hours - 100)
    );
    clock.running = Some((LongRead::AudioGaps, at(1_000), seconds(200)));
    assert_eq!(clock.time(at(1_010)), seconds(140));
    assert_eq!(clock.reported_read_time(at(1_010)), seconds(10));
    clock.end(at(1_040));
    assert_eq!(clock.time(at(1_040)), seconds(170));
    assert_eq!(clock.reported_read_time(at(1_040)), seconds(40));
    assert_eq!(
        clock.limit(Some(u64::MAX)),
        seconds(30 + twelve_hours - 110)
    );
}

#[test]
fn a_copy_of_the_audio_gets_its_limit_again_with_each_progress_within_the_12_hours() {
    let start = Instant::now();
    let at = |seconds| start + Duration::from_secs(seconds);
    let seconds = Duration::from_secs;
    let mut clock = LongReadClock {
        running: Some((LongRead::AudioCopy, at(0), seconds(40))),
        ..LongReadClock::default()
    };
    // It counts for the report, as a read of the gaps does.
    assert_eq!(clock.reported_read_time(at(5)), seconds(5));
    assert_eq!(clock.time(at(100)), seconds(40));
    clock.extend(at(35), seconds(40));
    assert_eq!(clock.time(at(100)), seconds(75));
    clock.extend(at(70), seconds(40));
    clock.end(at(90));
    assert_eq!(clock.time(at(500)), seconds(90));
    assert_eq!(clock.reported_read_time(at(500)), seconds(90));
    // The copy took 60 s of the 12 hours, and the check gets what is left.
    let twelve_hours = 12 * 60 * 60;
    assert_eq!(clock.limit(Some(u64::MAX)), seconds(30 + twelve_hours - 60));
    clock.running = Some((LongRead::AudioGaps, at(600), seconds(40)));
    assert_eq!(clock.reported_read_time(at(610)), seconds(100));
    clock.end(at(610));
    // A copy that always gets further ends with the 12 hours.
    clock.running = Some((LongRead::AudioCopy, at(1_000), seconds(40)));
    clock.extend(at(1_000 + 2 * twelve_hours), seconds(40));
    assert_eq!(clock.running.unwrap().2, seconds(30 + twelve_hours - 60));
    // Without a read, nothing gets a limit.
    clock.end(at(1_010));
    clock.extend(at(1_020), seconds(40));
    assert!(clock.running.is_none());
}

#[test]
fn the_progress_of_a_copy_only_grows_and_stays_below_its_total() {
    let mut probe = sample_probe();
    probe.approximate_duration_seconds = Some(100.0);
    probe.format_start_time = Rational::new(50, 1);
    let of = |reached: &[Reached]| {
        let mut progress = CopyProgress::new(&probe).unwrap();
        for &reached in reached {
            progress.reach(reached);
        }
        assert_eq!(progress.total_us, 100_000_000);
        progress.read_us
    };
    assert_eq!(of(&[]), 0);
    assert_eq!(of(&[Reached::Bytes(0.25)]), 25_000_000);
    assert_eq!(of(&[Reached::Bytes(1.0)]), 99_999_999);
    // The first time above 0 tells what the times count from.
    assert_eq!(of(&[Reached::Time(20_000_000)]), 20_000_000);
    assert_eq!(of(&[Reached::Time(70_000_000)]), 20_000_000);
    let elapsed = [0, 49_000_000, 50_000_000, 90_000_000].map(Reached::Time);
    assert_eq!(of(&elapsed), 90_000_000);
    let absolute = [0, 51_000_000, 90_000_000].map(Reached::Time);
    assert_eq!(of(&absolute), 40_000_000);
    assert_eq!(of(&[Reached::Time(400_000_000)]), 99_999_999);
    let back = [Reached::Time(30_000_000), Reached::Time(10_000_000)];
    assert_eq!(of(&back), 30_000_000);
    for unknown in [None, Some(0.0)] {
        probe.approximate_duration_seconds = unknown;
        assert!(CopyProgress::new(&probe).is_none());
    }
}

#[test]
fn a_preparation_reports_its_copy_and_then_its_check() {
    let mut reports = Vec::new();
    let prepared = prepare_on_helper(
        "copy-test",
        &AtomicBool::new(false),
        each_report(),
        |progress| reports.push((progress.step, progress.read_us, progress.total_us)),
        |_, stage| {
            let mut probe = sample_probe();
            probe.approximate_duration_seconds = Some(20.0);
            let copy = stage.start_audio_copy(Some(1), &probe);
            assert_eq!(copy.limit, Duration::from_secs(31));
            wait_for_a_look(stage);
            copy.reached(Reached::Bytes(0.5));
            wait_for_a_look(stage);
            drop(copy);
            let check = check_of_ten_seconds(stage);
            check.read_to(4);
            wait_for_a_look(stage);
            check.end();
            Ok(())
        },
    );
    prepared.unwrap();
    let (copy, check) = (AudioReadStep::Copy, AudioReadStep::Check);
    // A look between the start of the check and its first value can give one more report.
    reports.retain(|report| *report != (check, 0, 10_000_000));
    assert_eq!(
        reports,
        [
            (copy, 0, 20_000_000),
            (copy, 10_000_000, 20_000_000),
            (check, 4_000_000, 10_000_000),
            (check, 10_000_000, 10_000_000),
        ]
    );
}

#[test]
fn a_large_source_that_reads_fast_leaves_the_12_hours_to_the_next_one() {
    // 432 GB ask for all of the 12 hours.
    let size = Some(432_000_000_000);
    let now = Instant::now();
    let mut clock = LongReadClock::default();
    let limit = clock.limit(size);
    assert_eq!(limit.as_secs(), 43_200 + 30);
    clock.running = Some((LongRead::AudioGaps, now, limit));
    clock.end(now + Duration::from_secs(60));
    assert_eq!(clock.limit(size).as_secs(), 43_170 + 30);
}

#[test]
fn the_clock_of_the_reads_counts_a_running_read_up_to_its_limit_and_an_ended_one_once() {
    let start = Instant::now();
    let at = |milliseconds| start + Duration::from_millis(milliseconds);
    let ms = Duration::from_millis;
    let mut clock = LongReadClock::default();
    assert_eq!(clock.time(at(5)), Duration::ZERO);
    clock.running = Some((LongRead::AudioGaps, at(100), ms(50)));
    // A look from in front of the start counts nothing.
    assert_eq!(clock.time(at(90)), Duration::ZERO);
    assert_eq!(clock.time(at(130)), ms(30));
    assert_eq!(clock.time(at(900)), ms(50));
    clock.end(at(140));
    assert_eq!(clock.time(at(140)), ms(40));
    assert_eq!(clock.time(at(900)), ms(40));
    clock.running = Some((LongRead::AudioGaps, at(1000), ms(50)));
    assert_eq!(clock.time(at(1010)), ms(50));
}

#[test]
fn the_gaps_are_not_read_when_no_chain_reads_the_audio_stream() {
    let directory = TestDirectory::new();
    // A video-only export reads no audio.
    prepare_reading_gaps(
        &directory,
        ExportStreams::VideoOnly,
        sample_probe_with_a_missed_audio_start(),
        &[(5, 110)],
        &AtomicBool::new(false),
        first_packet_unread,
        gaps_not_read,
    )
    .unwrap();
    // A stream without packets is read by no chain: its chains generate their silence.
    prepare_reading_gaps(
        &directory,
        ExportStreams::VideoAndAudio,
        sample_probe_with_an_empty_audio_track(),
        &[(5, 110)],
        &AtomicBool::new(false),
        no_first_packet,
        gaps_not_read,
    )
    .unwrap();
    // The plan refuses no segments, more segments than it takes, an In point that is not before
    // its Out point, and a stream without a sample rate.
    for (segments, code) in [
        (Vec::new(), ExportErrorCode::NoSegments),
        (
            vec![(0, 1); MAX_EXPORT_PIECES + 1],
            ExportErrorCode::TooManySegments,
        ),
    ] {
        let refused = prepare_reading_gaps(
            &directory,
            ExportStreams::VideoAndAudio,
            sample_probe_with_a_missed_audio_start(),
            &segments,
            &AtomicBool::new(false),
            first_packet_unread,
            gaps_not_read,
        );
        assert!(
            matches!(&refused, Err(error) if error.code == code),
            "{code:?}"
        );
    }
    let refused = prepare_reading_gaps(
        &directory,
        ExportStreams::VideoAndAudio,
        sample_probe_with_a_missed_audio_start(),
        &[(5, 5)],
        &AtomicBool::new(false),
        first_packet_unread,
        gaps_not_read,
    );
    assert!(matches!(&refused, Err(error) if error.code == ExportErrorCode::InvalidSegment));
    let mut probe = sample_probe_with_a_missed_audio_start();
    probe.audio.as_mut().unwrap().sample_rate = None;
    let refused = prepare_reading_gaps(
        &directory,
        ExportStreams::VideoAndAudio,
        probe,
        &[(5, 110)],
        &AtomicBool::new(false),
        first_packet_unread,
        gaps_not_read,
    );
    assert!(
        matches!(&refused, Err(error) if error.code == ExportErrorCode::SourceAudioRateUnknown)
    );
}

#[test]
fn a_stream_without_packets_generates_silence_and_opens_no_input_for_the_audio() {
    // Read as audio, the track gives no frame before the end of the file, and FFmpeg keeps the
    // decoded video until then. The read of the first packet finds none and reports no error.
    let directory = TestDirectory::new();
    let prepared = prepare_reading_first_packet(
        &directory,
        ExportStreams::VideoAndAudio,
        sample_probe_with_an_empty_audio_track(),
        &[(0, 1), (30, 32)],
        &AtomicBool::new(false),
        no_first_packet,
    )
    .unwrap();
    let audio = prepared.plan.audio.as_ref().unwrap();
    assert_eq!(
        prepared.plan.sources[0]
            .audio
            .as_ref()
            .unwrap()
            .silence_layout
            .as_deref(),
        Some("stereo")
    );
    assert_eq!(audio.expected_duration, Rational::new(3, 1).unwrap());
    // One process: no chain reads the stream, so nothing waits for it.
    assert!(prepared.audio_arguments.is_none());
    // One input for each segment, and none for the audio; no chain reads stream 1.
    let inputs = prepared
        .arguments
        .iter()
        .filter(|argument| *argument == "-i")
        .count();
    assert_eq!(inputs, 2);
    let graph = graph_of(&prepared);
    assert!(!graph.contains(":1]"), "{graph}");
    assert!(
        graph.contains(
            "anullsrc=r=48000:cl=stereo,atrim=end_sample=96000,\
                 aformat=f=fltp:r=48000:cl=stereo[a1]"
        ),
        "{graph}"
    );

    // A read that fails says nothing about the stream, so the chains read it, as before.
    let directory = TestDirectory::new();
    let prepared = prepare_reading_first_packet(
        &directory,
        ExportStreams::VideoAndAudio,
        sample_probe_with_an_empty_audio_track(),
        &[(0, 1), (30, 32)],
        &AtomicBool::new(false),
        first_packet_unread,
    )
    .unwrap();
    assert_eq!(
        prepared.plan.sources[0]
            .audio
            .as_ref()
            .unwrap()
            .silence_layout,
        None
    );
    assert!(audio_graph_of(&prepared).contains("[0:1]aformat=r=48000,atrim="));
}

#[test]
fn a_container_that_records_audio_overrules_a_read_that_found_no_packet() {
    // A read error that no demuxer reports ends the read as the end of the file does. A
    // positive `DURATION` tag, or a count of packets in the index of an MP4 file, shows that
    // the track holds audio, so the chains read it.
    let mut counted = sample_probe_with_an_empty_audio_track();
    counted.audio.as_mut().unwrap().reported_packets = Some(5626);
    for probe in [sample_probe_with_a_missed_audio_start(), counted] {
        let directory = TestDirectory::new();
        let prepared = prepare_reading_first_packet(
            &directory,
            ExportStreams::VideoAndAudio,
            probe,
            &[(0, 1)],
            &AtomicBool::new(false),
            no_first_packet,
        )
        .unwrap();
        assert_eq!(
            prepared.plan.sources[0]
                .audio
                .as_ref()
                .unwrap()
                .silence_layout,
            None
        );
        assert!(audio_graph_of(&prepared).contains("[0:1]aformat=r=48000,atrim="));
    }
    // A count of zero contradicts nothing.
    let mut empty = sample_probe_with_an_empty_audio_track();
    empty.audio.as_mut().unwrap().reported_packets = Some(0);
    let directory = TestDirectory::new();
    let prepared = prepare_reading_first_packet(
        &directory,
        ExportStreams::VideoAndAudio,
        empty,
        &[(0, 1)],
        &AtomicBool::new(false),
        no_first_packet,
    )
    .unwrap();
    assert!(prepared.plan.sources[0]
        .audio
        .as_ref()
        .unwrap()
        .silence_layout
        .is_some());
}
