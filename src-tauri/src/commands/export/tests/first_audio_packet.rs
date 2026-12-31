//! The read of the first audio packet: the audio start and the sample rate that the re-probe did
//! not find.

use super::*;

/// A read of the first audio packet that finds it at `seconds`.
fn first_packet_at(
    seconds: i64,
) -> impl FnMut(&Path, &Path, u32, &AtomicBool) -> Result<Option<FirstAudioPacket>, ProbeError> {
    move |_, _, _, _| Ok(Some(packet_at(seconds)))
}

#[test]
fn a_later_first_audio_packet_gives_the_plan_the_audio_start_the_re_probe_missed() {
    // The re-probe puts the audio at 0 s, so the plan does not see the late start and cannot
    // cut the silence in front of it. The first packet at 12 s corrects the start.
    let directory = TestDirectory::new();
    let cancel = AtomicBool::new(false);
    let read = RefCell::new(None);
    let prepared = prepare_reading_first_packet(
        &directory,
        ExportStreams::VideoAndAudio,
        sample_probe_with_a_missed_audio_start(),
        &[(0, 1)],
        &cancel,
        |ffprobe, source, stream, flag| {
            *read.borrow_mut() = Some((
                ffprobe.to_path_buf(),
                source.to_path_buf(),
                stream,
                std::ptr::eq(flag, &cancel),
            ));
            Ok(Some(packet_at(12)))
        },
    )
    .unwrap();

    // The read names the located ffprobe, the source, the absolute index of the audio
    // stream, and the cancel flag of this run.
    assert_eq!(
        read.into_inner(),
        Some((
            directory.path.join("ffprobe"),
            directory.path.join("source.mp4"),
            1,
            true
        ))
    );
    // The audio has its own process whatever its start (ADR 043). The start the packet gives
    // places the cut in front of it; see the next test.
    assert!(prepared.audio_arguments.is_some());
}

#[test]
fn the_corrected_audio_start_gives_the_segment_its_cut() {
    // A segment from 0 s to 75 s needs 70 s of silence in front of audio that starts at 70 s.
    // The audio chain streams all of it but 0.25 s on each side (ADR 096), with and without
    // video. The re-probe alone puts the audio at 0 s, and gives no cut.
    for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
        let directory = TestDirectory::new();
        let prepared = prepare_reading_first_packet(
            &directory,
            streams,
            sample_probe_with_a_missed_audio_start(),
            &[(0, 75)],
            &AtomicBool::new(false),
            first_packet_at(70),
        )
        .unwrap();
        assert_eq!(
            prepared.plan.segments[0].audio_cuts,
            [AudioCut {
                start: 12_000,
                end: 3_348_000
            }]
        );
        let graph = if streams == ExportStreams::VideoAndAudio {
            audio_graph_of(&prepared)
        } else {
            graph_of(&prepared)
        };
        assert!(
            graph.contains("[p0_0]atrim=end_sample=12000,apad=whole_len=3348000[q0_0]"),
            "{graph}"
        );

        let directory = TestDirectory::new();
        let uncorrected = prepare_reading_first_packet(
            &directory,
            streams,
            sample_probe_with_a_missed_audio_start(),
            &[(0, 75)],
            &AtomicBool::new(false),
            first_packet_unread,
        )
        .unwrap();
        assert_eq!(uncorrected.plan.segments[0].audio_cuts, []);
    }
}

#[test]
fn an_export_with_an_adjusted_gain_applies_it_in_place_of_the_gain_of_the_preset() {
    // ADR 061: the request keeps the preset of the settings file, with its gain of -1.0 dB.
    // The plan and the graph of the audio process carry the adjusted gain instead. An
    // adjusted gain of 0 adds no chain (ADR 054).
    for (adjusted, planned, filter) in [
        (None, -10, Some("volume=-1.0dB")),
        (Some(-37), -37, Some("volume=-3.7dB")),
        (Some(15), 15, Some("volume=1.5dB")),
        (Some(0), 0, None),
    ] {
        let directory = TestDirectory::new();
        let source = directory.path.join("source.mp4");
        fs::write(&source, b"media").unwrap();
        let mut preset = sample_preset("active");
        preset.audio_gain_tenths_db = -10;
        let request = ExportRequestWire {
            sources: vec![ExportSourceWire {
                id: "source".to_owned(),
                path: source.to_string_lossy().into_owned(),
                expected_revision: None,
                audio_stream: None,
                audio_only: false,
            }],
            pieces: vec![ExportPieceWire {
                source_id: "source".to_owned(),
                in_pts: Pts::new(0),
                out_pts: Pts::new(90_000),
            }],
            segment_count: 1,
            output_path: directory
                .path
                .join("out.mp4")
                .to_string_lossy()
                .into_owned(),
            preset,
            streams: ExportStreams::VideoAndAudio,
            audio_mode: ExportAudioMode::Encode,
            new_batch: false,
            adjusted_audio_gain_tenths_db: adjusted,
            create_only: false,
        };
        let prepared = prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path,
                cache_directory: &directory.path.join("cache"),
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &PreparationStageCell::default(),
                graph_file: &slash_graph_file,
                front_graph: &no_front_graphs,
                fault: &no_fault,
            },
            |_| {
                Ok(FfmpegPaths {
                    ffmpeg: directory.path.join("ffmpeg"),
                    ffprobe: directory.path.join("ffprobe"),
                    origin: ExecutableOrigin::Path,
                })
            },
            |_, _, _| Ok(sample_probe_with_a_missed_audio_start()),
            first_packet_unread,
            sample_rate_not_read,
            no_audio_gaps,
        )
        .unwrap();
        assert_eq!(
            prepared.plan.audio.as_ref().unwrap().gain_tenths_db,
            planned,
            "{adjusted:?}"
        );
        let graph = audio_graph_of(&prepared);
        match filter {
            Some(filter) => assert!(graph.contains(filter), "{adjusted:?}: {graph}"),
            None => assert!(!graph.contains("volume="), "{graph}"),
        }
    }
}

#[test]
fn a_segment_that_ends_before_the_corrected_start_writes_its_silence_frame_by_frame() {
    // A segment from 0 s to 65 s ends before audio that starts at 70 s. It does not reach the
    // first sample, so it needs no cut: its chain writes 65 s of silence frame by frame (ADR
    // 014 measurement 23).
    let directory = TestDirectory::new();
    let prepared = prepare_reading_first_packet(
        &directory,
        ExportStreams::AudioOnly,
        sample_probe_with_a_missed_audio_start(),
        &[(0, 65)],
        &AtomicBool::new(false),
        first_packet_at(70),
    )
    .unwrap();
    assert_eq!(
        prepared.plan.audio.unwrap().expected_duration,
        Rational::new(65, 1).unwrap()
    );
    // With video the same: the audio process pads every chain the same way (ADR 043).
    let directory = TestDirectory::new();
    prepare_reading_first_packet(
        &directory,
        ExportStreams::VideoAndAudio,
        sample_probe_with_a_missed_audio_start(),
        &[(0, 65)],
        &AtomicBool::new(false),
        first_packet_at(70),
    )
    .unwrap();
}

#[test]
fn an_audio_only_export_of_a_stream_without_packets_is_refused_as_a_source_without_audio() {
    let directory = TestDirectory::new();
    let error = match prepare_reading_first_packet(
        &directory,
        ExportStreams::AudioOnly,
        sample_probe_with_an_empty_audio_track(),
        &[(0, 1)],
        &AtomicBool::new(false),
        no_first_packet,
    ) {
        Err(error) => error,
        Ok(_) => panic!("an empty stream gives no audio to export"),
    };
    assert_eq!(error.code, ExportErrorCode::SourceHasNoAudio);
    assert_eq!(leftover_reservations(&directory), 0);
}

#[test]
fn a_cancel_that_arrives_as_the_read_finds_no_packet_ends_the_run_as_canceled() {
    // Without the check after the reads, the plan would refuse this audio-only export with
    // `sourceHasNoAudio` and report that instead of the cancel.
    let directory = TestDirectory::new();
    let cancel = AtomicBool::new(false);
    let error = match prepare_reading_first_packet(
        &directory,
        ExportStreams::AudioOnly,
        sample_probe_with_an_empty_audio_track(),
        &[(0, 1)],
        &cancel,
        |_, _, _, flag| {
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(None)
        },
    ) {
        Err(error) => error,
        Ok(_) => panic!("the run was canceled"),
    };
    assert_eq!(error.code, ExportErrorCode::Canceled);
    assert_eq!(leftover_reservations(&directory), 0);
}

#[test]
fn a_first_audio_packet_at_or_before_the_reported_start_leaves_the_command_as_it_was() {
    // A source that the re-probe reads correctly: its first packet lies at the reported start,
    // or before it by the priming of the encoder. The plan and the commands do not change, byte
    // for byte.
    //
    // The plan, the encoder's command without the reservation, and the audio process's
    // command (ADR 043).
    type PlanAndCommands = (ExportPlan, Vec<String>, Option<Vec<String>>);
    let plan_and_commands = |prepared: PreparedExport| -> PlanAndCommands {
        let mut arguments = prepared.arguments.clone();
        arguments.pop();
        (
            prepared.plan.clone(),
            arguments,
            prepared.audio_arguments.clone(),
        )
    };
    let directory = TestDirectory::new();
    let mut probe = sample_probe_with_a_missed_audio_start();
    probe.audio.as_mut().unwrap().start_time = Rational::new(3, 5);
    for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
        let expected = plan_and_commands(
            prepare_reading_first_packet(
                &directory,
                streams,
                probe.clone(),
                &[(0, 1), (30, 40)],
                &AtomicBool::new(false),
                first_packet_unread,
            )
            .unwrap(),
        );
        assert_eq!(
            expected.0.separate_audio_process(),
            streams == ExportStreams::VideoAndAudio
        );
        for time in [Rational::new(3, 5), Rational::new(2, 5)] {
            let first_packet = FirstAudioPacket {
                time,
                ..packet_at(0)
            };
            let prepared = prepare_reading_first_packet(
                &directory,
                streams,
                probe.clone(),
                &[(0, 1), (30, 40)],
                &AtomicBool::new(false),
                move |_, _, _, _| Ok(Some(first_packet)),
            )
            .unwrap();
            assert_eq!(plan_and_commands(prepared), expected, "{first_packet:?}");
        }
    }
}

#[test]
fn the_first_audio_packet_is_read_only_for_an_export_that_writes_the_audio_of_a_source() {
    let directory = TestDirectory::new();
    let never = |_: &Path,
                 _: &Path,
                 _: u32,
                 _: &AtomicBool|
     -> Result<Option<FirstAudioPacket>, ProbeError> {
        unreachable!("nothing reads the audio")
    };
    prepare_reading_first_packet(
        &directory,
        ExportStreams::VideoOnly,
        sample_probe_with_a_missed_audio_start(),
        &[(0, 1)],
        &AtomicBool::new(false),
        never,
    )
    .unwrap();
    prepare_reading_first_packet(
        &directory,
        ExportStreams::VideoAndAudio,
        sample_probe(),
        &[(0, 1)],
        &AtomicBool::new(false),
        never,
    )
    .unwrap();
}

/// The sample probe as the re-probe reads an MPEG-TS source of 120 s whose audio starts after
/// its first 5 s: the start and the length of the container, and no sample rate (ADR 014
/// measurement 25).
fn sample_probe_with_a_missed_audio_rate() -> MediaProbe {
    let mut probe = MediaProbe {
        format_names: vec!["mpegts".to_owned()],
        format_long_name: Some("MPEG-TS (MPEG-2 Transport Stream)".to_owned()),
        ..sample_probe_with_a_missed_audio_start()
    };
    let audio = probe.audio.as_mut().unwrap();
    audio.sample_rate = None;
    audio.tagged_end = None;
    probe
}

#[test]
fn a_sample_rate_the_re_probe_missed_is_read_from_the_position_of_the_first_audio_packet() {
    let directory = TestDirectory::new();
    let cancel = AtomicBool::new(false);
    let read = RefCell::new(None);
    let prepared = prepare_reading_audio(
        &directory,
        ExportStreams::VideoAndAudio,
        sample_probe_with_a_missed_audio_rate(),
        &[(0, 1)],
        &cancel,
        first_packet_at(12),
        |ffprobe, source, position, stream_id, flag| {
            *read.borrow_mut() = Some((
                ffprobe.to_path_buf(),
                source.to_path_buf(),
                position,
                stream_id,
                std::ptr::eq(flag, &cancel),
            ));
            Ok(Some(44_100))
        },
    )
    .unwrap();

    // The read names the located ffprobe, the source, the position of the first packet, the id
    // of its stream, and the cancel flag of this run.
    assert_eq!(
        read.into_inner(),
        Some((
            directory.path.join("ffprobe"),
            directory.path.join("source.mp4"),
            141_608_932,
            0x101,
            true
        ))
    );
    let audio = prepared.plan.sources[0].audio.as_ref().unwrap();
    assert_eq!(audio.sample_rate, 44_100);
    // The ticks of the cut count that rate: one second is 44100 of them.
    assert_eq!(prepared.plan.segments[0].audio_out_tick, Some(44_100));
    // The audio process converts from that rate.
    let graph = audio_graph_of(&prepared);
    assert!(graph.contains("aformat=r=44100,atrim="), "{graph}");
}

#[test]
fn a_read_of_the_sample_rate_that_fails_leaves_the_audio_refused_as_before() {
    let failures = [
        Ok(None),
        Err(ProbeError::Spawn {
            source: std::io::Error::new(std::io::ErrorKind::NotFound, "gone"),
        }),
        Err(ProbeError::ProcessFailed {
            code: Some(1),
            stderr: Vec::new(),
        }),
        Err(ProbeError::Parse {
            source: crate::ffmpeg::ProbeParseError::Json(
                serde_json::from_slice::<serde_json::Value>(b"{").unwrap_err(),
            ),
            stderr: Vec::new(),
        }),
        Err(ProbeError::TimedOut {
            timeout: Duration::from_secs(30),
            stderr: Vec::new(),
        }),
    ];
    for failure in failures {
        let directory = TestDirectory::new();
        let shown = format!("{failure:?}");
        let error = match prepare_reading_audio(
            &directory,
            ExportStreams::AudioOnly,
            sample_probe_with_a_missed_audio_rate(),
            &[(20, 30)],
            &AtomicBool::new(false),
            first_packet_at(12),
            {
                let mut failure = Some(failure);
                move |_, _, _, _, _| failure.take().expect("one source is read once")
            },
        ) {
            Err(error) => error,
            Ok(_) => panic!("{shown}: the rate stays unknown"),
        };
        assert_eq!(
            error.code,
            ExportErrorCode::SourceAudioRateUnknown,
            "{shown}"
        );
        assert_eq!(leftover_reservations(&directory), 0);
    }
}

#[test]
fn the_sample_rate_is_read_only_from_a_packet_with_a_position_and_a_stream_id() {
    for packet in [
        None,
        Some(FirstAudioPacket {
            position: None,
            ..packet_at(12)
        }),
        Some(FirstAudioPacket {
            stream_id: None,
            ..packet_at(12)
        }),
    ] {
        let directory = TestDirectory::new();
        let error = match prepare_reading_audio(
            &directory,
            ExportStreams::VideoAndAudio,
            sample_probe_with_a_missed_audio_rate(),
            &[(0, 1)],
            &AtomicBool::new(false),
            move |_, _, _, _| Ok(packet),
            sample_rate_not_read,
        ) {
            Err(error) => error,
            Ok(_) => panic!("{packet:?}: the rate stays unknown"),
        };
        assert_eq!(error.code, ExportErrorCode::SourceAudioRateUnknown);
    }
}

#[test]
fn a_sample_rate_is_not_read_in_a_container_whose_streams_have_no_id_to_read_it_by() {
    // The plan refuses the audio whatever its start, so neither read runs: the first could
    // spend the whole deadline before the same refusal.
    let never_first = |_: &Path,
                       _: &Path,
                       _: u32,
                       _: &AtomicBool|
     -> Result<Option<FirstAudioPacket>, ProbeError> {
        unreachable!("the rate cannot be read in this container")
    };
    for format_names in [vec!["mov", "mp4"], vec!["matroska", "webm"]] {
        let directory = TestDirectory::new();
        let probe = MediaProbe {
            format_names: format_names.iter().map(|name| (*name).to_owned()).collect(),
            ..sample_probe_with_a_missed_audio_rate()
        };
        let error = match prepare_reading_audio(
            &directory,
            ExportStreams::VideoAndAudio,
            probe,
            &[(0, 1)],
            &AtomicBool::new(false),
            never_first,
            sample_rate_not_read,
        ) {
            Err(error) => error,
            Ok(_) => panic!("{format_names:?}: the rate stays unknown"),
        };
        assert_eq!(error.code, ExportErrorCode::SourceAudioRateUnknown);
    }
    // MPEG-PS is the other container whose rate the reads find.
    assert!(rate_readable_from_packets(&["mpeg".to_owned()]));
    assert!(rate_readable_from_packets(&["mpegts".to_owned()]));
    assert!(!rate_readable_from_packets(&["mpegtsraw".to_owned()]));
}

#[test]
fn a_cancel_before_or_during_the_read_of_the_sample_rate_ends_the_run_with_nothing_reserved() {
    // Before: the first read finished in the same poll as the cancel, so the second must not
    // start. During: the second read reports the cancel. The flag stays unset there, so only
    // the mapping of that report can end the run as canceled.
    let directory = TestDirectory::new();
    let error = match prepare_reading_audio(
        &directory,
        ExportStreams::VideoAndAudio,
        sample_probe_with_a_missed_audio_rate(),
        &[(0, 1)],
        &AtomicBool::new(false),
        |_, _, _, cancel| {
            cancel.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(Some(packet_at(12)))
        },
        sample_rate_not_read,
    ) {
        Err(error) => error,
        Ok(_) => panic!("the run was canceled"),
    };
    assert_eq!(error.code, ExportErrorCode::Canceled);
    assert_eq!(leftover_reservations(&directory), 0);

    let directory = TestDirectory::new();
    let error = match prepare_reading_audio(
        &directory,
        ExportStreams::VideoAndAudio,
        sample_probe_with_a_missed_audio_rate(),
        &[(0, 1)],
        &AtomicBool::new(false),
        first_packet_at(12),
        |_, _, _, _, _| Err(ProbeError::Canceled),
    ) {
        Err(error) => error,
        Ok(_) => panic!("the run was canceled"),
    };
    assert_eq!(error.code, ExportErrorCode::Canceled);
    assert_eq!(leftover_reservations(&directory), 0);
}

#[test]
fn a_failed_read_of_the_first_audio_packet_keeps_the_re_probe_and_the_export() {
    // The read only adds accuracy. A failure leaves the plan the re-probe gives, and the
    // command is the command of an export without the read. Every run uses one directory, so
    // the commands name one source; the last argument, the reservation, is left out.
    let command = |prepared: PreparedExport| -> Vec<String> {
        let mut arguments = prepared.arguments.clone();
        arguments.pop();
        arguments
    };
    let directory = TestDirectory::new();
    let expected = command(
        prepare_streams(
            &directory,
            ExportStreams::VideoAndAudio,
            sample_probe_with_a_missed_audio_start(),
        )
        .unwrap(),
    );
    let failures = [
        ProbeError::Spawn {
            source: std::io::Error::new(std::io::ErrorKind::NotFound, "gone"),
        },
        ProbeError::ProcessFailed {
            code: Some(1),
            stderr: b"Invalid data found when processing input".to_vec(),
        },
        ProbeError::Parse {
            source: crate::ffmpeg::ProbeParseError::Json(
                serde_json::from_slice::<serde_json::Value>(b"{").unwrap_err(),
            ),
            stderr: Vec::new(),
        },
        ProbeError::TimedOut {
            timeout: Duration::from_secs(30),
            stderr: Vec::new(),
        },
    ];
    for failure in failures {
        let shown = failure.to_string();
        let prepared = prepare_reading_first_packet(
            &directory,
            ExportStreams::VideoAndAudio,
            sample_probe_with_a_missed_audio_start(),
            &[(0, 1)],
            &AtomicBool::new(false),
            {
                let mut failure = Some(failure);
                move |_, _, _, _| Err(failure.take().expect("one source is read once"))
            },
        )
        .unwrap_or_else(|error| panic!("{shown}: {:?}", error.code));
        assert_eq!(command(prepared), expected, "{shown}");
    }
}

#[test]
fn a_cancel_during_the_read_of_the_first_audio_packet_ends_the_run_with_nothing_reserved() {
    // The read stops on the flag of the run and reports the cancel. A read that finished in the
    // same poll as the cancel still ends the run before the reservation.
    for answer in [Err(ProbeError::Canceled), Ok(Some(packet_at(12)))] {
        let directory = TestDirectory::new();
        let error = match prepare_reading_first_packet(
            &directory,
            ExportStreams::VideoAndAudio,
            sample_probe_with_a_missed_audio_start(),
            &[(0, 1)],
            &AtomicBool::new(false),
            {
                let mut answer = Some(answer);
                move |_, _, _, cancel| {
                    cancel.store(true, std::sync::atomic::Ordering::SeqCst);
                    answer.take().expect("one source is read once")
                }
            },
        ) {
            Err(error) => error,
            Ok(_) => panic!("the run was canceled"),
        };
        assert_eq!(error.code, ExportErrorCode::Canceled);
        assert_eq!(leftover_reservations(&directory), 0);
    }
}
