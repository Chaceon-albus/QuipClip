//! Exports with the audio stream that the user chose (ADR 070).

use super::*;

#[test]
fn an_export_with_an_override_reads_the_chosen_stream_at_each_step() {
    let directory = TestDirectory::new();
    let reads = AudioReads::default();
    let prepared = prepare_choosing(
        &directory,
        sample_probe_with_two_audio_streams(),
        &reads,
        false,
        |_| {},
    )
    .unwrap();
    // The first packet and the gaps read stream 2, at its own rate.
    assert_eq!(*reads.first_packets.borrow(), vec![2]);
    assert_eq!(*reads.gaps.borrow(), vec![(2, 44_100)]);
    // The plan maps stream 2 by its absolute index, and cuts it at its own rate.
    let audio = prepared.plan.sources[0].audio.as_ref().unwrap();
    assert_eq!(audio.stream_index, 2);
    assert_eq!(audio.sample_rate, 44_100);
    let graph = audio_graph_of(&prepared);
    assert!(graph.contains("[0:2]aformat=r=44100,"), "{graph}");
    assert!(!graph.contains("[0:1]"), "{graph}");

    // Without an override, every step reads the preferred stream 1, as before.
    let directory = TestDirectory::new();
    let reads = AudioReads::default();
    let prepared = prepare_choosing(
        &directory,
        sample_probe_with_two_audio_streams(),
        &reads,
        false,
        |request| request.sources[0].audio_stream = None,
    )
    .unwrap();
    assert_eq!(*reads.first_packets.borrow(), vec![1]);
    assert_eq!(*reads.gaps.borrow(), vec![(1, 48_000)]);
    assert_eq!(
        prepared.plan.sources[0]
            .audio
            .as_ref()
            .unwrap()
            .stream_index,
        1
    );
}

#[test]
fn the_copy_decision_reads_the_chosen_stream() {
    // The preferred AAC stream passes the codec check and fails later, for want of frames.
    // A chosen Opus stream fails the codec check: the decision read the chosen stream.
    let copy = |request: &mut ExportRequestWire| request.audio_mode = ExportAudioMode::Copy;
    let directory = TestDirectory::new();
    let preferred = prepare_choosing(
        &directory,
        sample_probe_with_two_audio_streams(),
        &AudioReads::default(),
        false,
        |request| {
            copy(request);
            request.sources[0].audio_stream = None;
        },
    )
    .unwrap();
    assert_eq!(
        preferred.plan.audio_copy_refusal,
        Some(crate::ffmpeg::export::copy::CopyRefusal::NoFrames)
    );

    let mut probe = sample_probe_with_two_audio_streams();
    probe.audio_stream_probes[1].codec = Some("opus".to_owned());
    let directory = TestDirectory::new();
    let chosen = prepare_choosing(
        &directory,
        probe,
        &AudioReads::default(),
        false,
        |request| {
            copy(request);
            request.sources[0].audio_stream.as_mut().unwrap().codec = Some("opus".to_owned());
        },
    )
    .unwrap();
    assert_eq!(
        chosen.plan.audio_copy_refusal,
        Some(crate::ffmpeg::export::copy::CopyRefusal::Codec)
    );
    assert_eq!(
        chosen.plan.sources[0].audio.as_ref().unwrap().stream_index,
        2
    );
}

#[test]
fn an_override_that_the_file_does_not_match_is_refused_as_audio_stream_changed() {
    let cases: [(&str, fn(&mut AudioStreamWire)); 4] = [
        ("no audio stream 5", |stream| stream.index = 5),
        ("codec", |stream| stream.codec = Some("opus".to_owned())),
        ("sample rate", |stream| stream.sample_rate = Some(48_000)),
        ("channels", |stream| stream.channels = Some(2)),
    ];
    for (fact, change) in cases {
        for export_anyway in [false, true] {
            let directory = TestDirectory::new();
            let reads = AudioReads::default();
            let error = match prepare_choosing(
                &directory,
                sample_probe_with_two_audio_streams(),
                &reads,
                false,
                |request| {
                    change(request.sources[0].audio_stream.as_mut().unwrap());
                    // "Export anyway" sends no revision (ADR 024). Otherwise the revision is
                    // the one of the file, so only the stream can fail.
                    if !export_anyway {
                        request.sources[0].expected_revision =
                            Some(revision_of(Path::new(&request.sources[0].path)));
                    }
                },
            ) {
                Err(error) => error,
                Ok(_) => panic!("{fact}: the stream does not match"),
            };
            assert_eq!(error.code, ExportErrorCode::AudioStreamChanged, "{fact}");
            let detail = error.detail.unwrap();
            assert!(detail.starts_with("source: "), "{detail}");
            assert!(detail.contains(fact), "{fact}: {detail}");
            // No read of the audio ran, and nothing was reserved.
            assert!(reads.first_packets.borrow().is_empty(), "{fact}");
            assert!(reads.gaps.borrow().is_empty(), "{fact}");
            assert_eq!(leftover_reservations(&directory), 0, "{fact}");
        }
    }
}

#[test]
fn a_request_that_writes_no_audio_does_not_check_the_override() {
    let directory = TestDirectory::new();
    let reads = AudioReads::default();
    let prepared = prepare_choosing(
        &directory,
        sample_probe_with_two_audio_streams(),
        &reads,
        false,
        |request| {
            request.streams = ExportStreams::VideoOnly;
            request.sources[0].audio_stream.as_mut().unwrap().index = 9;
        },
    )
    .unwrap();
    assert_eq!(prepared.plan.audio, None);
    assert!(reads.first_packets.borrow().is_empty());
}

#[test]
fn an_override_of_an_flv_is_refused_as_audio_stream_changed() {
    // ADR 070: an FLV has one audio stream for QuipClip, and holds no override. A file that
    // was replaced by an FLV, also after "Export anyway", is refused before any read of it.
    for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
        for export_anyway in [false, true] {
            let directory = TestDirectory::new();
            let reads = AudioReads::default();
            let error = match prepare_choosing(
                &directory,
                flv_probe_with_two_audio_streams(),
                &reads,
                false,
                |request| {
                    request.streams = streams;
                    if !export_anyway {
                        request.sources[0].expected_revision =
                            Some(revision_of(Path::new(&request.sources[0].path)));
                    }
                },
            ) {
                Err(error) => error,
                Ok(_) => panic!("{streams:?}: an FLV holds no override"),
            };
            assert_eq!(
                error.code,
                ExportErrorCode::AudioStreamChanged,
                "{streams:?}"
            );
            let detail = error.detail.unwrap();
            assert!(detail.starts_with("source: "), "{detail}");
            assert!(detail.contains("FLV"), "{detail}");
            assert!(reads.first_packets.borrow().is_empty());
            assert!(reads.gaps.borrow().is_empty());
        }
    }
}

#[test]
fn a_request_of_an_flv_that_writes_no_audio_does_not_check_the_override() {
    // The video of an FLV reads its slices from the file, which this test does not hold, so
    // the preparation fails later, but never on the audio stream.
    let directory = TestDirectory::new();
    let result = prepare_choosing(
        &directory,
        flv_probe_with_two_audio_streams(),
        &AudioReads::default(),
        false,
        |request| request.streams = ExportStreams::VideoOnly,
    );
    if let Err(error) = result {
        assert_ne!(error.code, ExportErrorCode::AudioStreamChanged, "{error:?}");
    }
}

#[test]
fn a_chosen_stream_with_no_packets_is_silence_with_video_and_refused_without() {
    // The chosen stream holds no packets, and the preferred one does. The backend never takes
    // the preferred stream in its place (ADR 070).
    let mut probe = sample_probe_with_two_audio_streams();
    probe.audio_stream_probes[1].tagged_end = Some(Rational::new(0, 1).unwrap());

    let directory = TestDirectory::new();
    let reads = AudioReads::default();
    let error = match prepare_choosing(&directory, probe.clone(), &reads, true, |request| {
        request.streams = ExportStreams::AudioOnly;
    }) {
        Err(error) => error,
        Ok(_) => panic!("the chosen stream holds no audio"),
    };
    assert_eq!(error.code, ExportErrorCode::SourceHasNoAudio);
    assert_eq!(*reads.first_packets.borrow(), vec![2]);

    let directory = TestDirectory::new();
    let reads = AudioReads::default();
    let prepared = prepare_choosing(&directory, probe, &reads, true, |_| {}).unwrap();
    assert_eq!(*reads.first_packets.borrow(), vec![2]);
    let audio = prepared.plan.sources[0].audio.as_ref().unwrap();
    assert_eq!(audio.stream_index, 2);
    assert_eq!(audio.silence_layout.as_deref(), Some("stereo"));
    // No process reads an audio stream of the source: the encoder writes the silence.
    assert!(prepared.audio_arguments.is_none());
    let graph = graph_of(&prepared);
    assert!(
        !graph.contains("[0:1]") && !graph.contains("[0:2]"),
        "{graph}"
    );
}

#[test]
fn a_real_export_with_an_override_writes_the_chosen_stream() {
    let Some((ffmpeg_path, ffprobe)) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let source = directory.path.join("two.mkv");
    write_two_audio_streams(&ffmpeg_path, &source);
    let probe = ffmpeg::probe_media(&ffprobe, &source).unwrap();
    assert_eq!(probe.audio.as_ref().unwrap().index, 1);
    let second = probe.audio_streams[1].clone();
    assert_eq!(
        (second.index, second.sample_rate, second.channels),
        (2, Some(22_050), Some(1))
    );
    let tb = probe.video_time_base;
    let at = |millis: i64| Pts::new(millis * tb.den() / (1_000 * tb.num()));
    // The preset keeps the rate and the channels of the source, so the output shows which
    // stream the export read.
    let mut preset = sample_preset("active");
    preset.audio_sample_rate = AudioSampleRateSetting::Source;
    preset.audio_channels = AudioChannels::Source;
    for (stream, expected) in [
        (
            Some(AudioStreamWire {
                index: second.index,
                codec: second.codec.clone(),
                sample_rate: second.sample_rate,
                channels: second.channels,
            }),
            (Some(22_050), Some(1)),
        ),
        (None, (Some(48_000), Some(2))),
    ] {
        let output = directory.path.join(format!("out-{}.mp4", stream.is_some()));
        let request = ExportRequestWire {
            sources: vec![ExportSourceWire {
                id: "source".to_owned(),
                path: source.to_string_lossy().into_owned(),
                expected_revision: Some(revision_of(&source)),
                audio_stream: stream,
                audio_only: false,
            }],
            pieces: vec![ExportPieceWire {
                source_id: "source".to_owned(),
                in_pts: at(500),
                out_pts: at(2_500),
            }],
            segment_count: 1,
            output_path: output.to_string_lossy().into_owned(),
            preset: preset.clone(),
            streams: ExportStreams::VideoAndAudio,
            audio_mode: ExportAudioMode::Encode,
            new_batch: false,
            adjusted_audio_gain_tenths_db: None,
            create_only: false,
        };
        let prepared = prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path.join("app"),
                cache_directory: &directory.path.join("cache"),
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &PreparationStageCell::default(),
                graph_file: &probe_graph_file_option,
                front_graph: &probe_front_graphs,
                fault: &has_fault,
            },
            |_| {
                Ok(FfmpegPaths {
                    ffmpeg: ffmpeg_path.clone(),
                    ffprobe: ffprobe.clone(),
                    origin: ExecutableOrigin::Path,
                })
            },
            ffmpeg::probe_media_until_canceled,
            ffmpeg::probe_first_audio_packet,
            ffmpeg::probe_audio_sample_rate_at,
            ffmpeg::probe_audio_gaps,
        )
        .unwrap();
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("42-7").unwrap();
        run_export_with(
            &slot,
            prepared,
            "42-7",
            |_event| {},
            |request, on_progress| run_export_process(request, on_progress),
            ffmpeg::probe_output_audio,
        )
        .unwrap();
        let streams = read_output_streams(&ffprobe, &output);
        assert_eq!((streams.sample_rate, streams.channels), expected);
    }
}

#[test]
fn a_real_copy_with_an_override_writes_the_packets_and_the_tags_of_the_chosen_stream() {
    // ADR 070 and ADR 048: two AAC streams that the copy can take, which differ in their
    // content, their format and their title. The preferred stream 1 is silence in stereo at
    // 48 kHz with the title "First". Stream 2 is a sine in mono at 44.1 kHz with the title
    // "Second".
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let source = directory.path.join("two.mkv");
    write_fixture(
        &ffmpeg,
        &source,
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x90:rate=30",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=48000:cl=stereo",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=44100",
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-map",
            "2:a",
            "-t",
            "4",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-g",
            "30",
            "-c:a",
            "aac",
            "-metadata:s:a:0",
            "title=First",
            "-metadata:s:a:1",
            "title=Second",
            "-disposition:a:0",
            "default",
            "-disposition:a:1",
            "0",
        ],
    );
    let probe = ffmpeg::probe_media(&ffprobe, &source).unwrap();
    assert_eq!(probe.audio.as_ref().unwrap().index, 1);
    let second = probe.audio_streams[1].clone();
    assert_eq!(
        (second.index, second.sample_rate, second.channels),
        (2, Some(44_100), Some(1))
    );

    // The packet sizes of the audio stream `selector` of `path`, and its rate, its channels
    // and its title.
    let packets = |path: &Path, selector: &str| -> Vec<u64> {
        let answer = crate::procutil::command_without_console(&ffprobe)
            .args(["-v", "error", "-select_streams", selector])
            .args(["-show_entries", "packet=size", "-of", "csv=p=0"])
            .arg(path)
            .output()
            .unwrap();
        String::from_utf8(answer.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| line.trim().trim_end_matches(',').parse().ok())
            .collect()
    };
    let format = |path: &Path| -> String {
        let answer = crate::procutil::command_without_console(&ffprobe)
            .args(["-v", "error", "-select_streams", "a"])
            .args([
                "-show_entries",
                "stream=sample_rate,channels:stream_tags=title",
                "-of",
                "default=noprint_wrappers=1",
            ])
            .arg(path)
            .output()
            .unwrap();
        String::from_utf8(answer.stdout).unwrap()
    };
    let contains_run = |whole: &[u64], part: &[u64]| {
        !part.is_empty() && whole.windows(part.len()).any(|window| window == part)
    };
    let first_packets = packets(&source, "a:0");
    let second_packets = packets(&source, "a:1");

    let output = directory.path.join("chosen.mkv");
    let (codec, count) = real_copy_choosing(
        &ffmpeg,
        &ffprobe,
        &directory,
        &source,
        ExportStreams::VideoAndAudio,
        &output,
        Container::Mkv,
        Some(AudioStreamWire {
            index: second.index,
            codec: second.codec.clone(),
            sample_rate: second.sample_rate,
            channels: second.channels,
        }),
    );
    // AAC, where an encode would write AC-3: the export copied the packets.
    assert_eq!(codec, "aac");
    let copied = packets(&output, "a");
    assert_eq!(copied.len(), count);
    // The packets are a run of the packets of stream 2, and not of stream 1.
    assert!(contains_run(&second_packets, &copied), "{copied:?}");
    assert!(!contains_run(&first_packets, &copied), "{copied:?}");
    let written = format(&output);
    assert!(written.contains("sample_rate=44100"), "{written}");
    assert!(written.contains("channels=1"), "{written}");
    assert!(written.contains("TAG:title=Second"), "{written}");

    // Without the override, the copy takes the preferred stream 1, as before.
    let output = directory.path.join("preferred.mkv");
    let (codec, _) = real_copy_in(
        &ffmpeg,
        &ffprobe,
        &directory,
        &source,
        ExportStreams::VideoAndAudio,
        &output,
        Container::Mkv,
    );
    assert_eq!(codec, "aac");
    assert!(contains_run(&first_packets, &packets(&output, "a")));
    let written = format(&output);
    assert!(written.contains("channels=2"), "{written}");
    assert!(written.contains("TAG:title=First"), "{written}");
}
