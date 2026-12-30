use super::*;
use crate::commands::audio_job::{prepare_audio_with, AudioPreparation, PreparedAudio};
use crate::commands::export::tests::audio_source::audio_probe;
use crate::commands::export::tests::{
    first_packet_unread, no_front_graphs, real_tools, revision_of, sample_preset, sample_probe,
    sample_probe_with_a_missed_audio_start, sample_probe_with_two_audio_streams,
    sample_rate_not_read, second_stream_override, slash_graph_file, write_real_flv,
    write_two_audio_streams, TestDirectory,
};
use crate::commands::export::PreparationStageCell;
use crate::ffmpeg::export::front_graph::probe_front_graphs;
use crate::ffmpeg::export::graph_file::probe_graph_file_option;
use crate::ffmpeg::preview::PreviewWindows;
use crate::ffmpeg::{AudioFrames, AudioGap, AudioGapRead, ExecutableOrigin};
use crate::settings::{AudioSampleRateSetting, Container, FrameRateSetting};
use crate::speech::recognition::job::PREPARATION_END_CODES;
use crate::speech::recognition::starts::{ExportTiming, PieceStarts};
use crate::time::Rational;
use std::fs;
use std::time::{Duration, Instant};

fn r(num: i64, den: i64) -> Rational {
    Rational::new(num, den).unwrap()
}

/// A preset at 25 frames per second and 48000 Hz, whose gain is -1.0 dB.
fn preset() -> Preset {
    let mut preset = sample_preset("active");
    preset.audio_gain_tenths_db = -10;
    preset.frame_rate = FrameRateSetting::Rate(r(25, 1));
    preset.audio_sample_rate = AudioSampleRateSetting::Fixed(48_000);
    preset
}

/// The request of the sources `sources`, each an id and a path, and the pieces `pieces`, each the
/// id of its source, its In PTS and its Out PTS, as the page sends it.
fn json_of(sources: &[(&str, &Path)], pieces: &[(&str, i64, i64)]) -> serde_json::Value {
    serde_json::json!({
        "sources": sources
            .iter()
            .map(|(id, path)| serde_json::json!({ "id": id, "path": path.to_string_lossy() }))
            .collect::<Vec<_>>(),
        "pieces": pieces
            .iter()
            .map(|(source, in_pts, out_pts)| serde_json::json!({
                "sourceId": source,
                "inPts": in_pts.to_string(),
                "outPts": out_pts.to_string(),
            }))
            .collect::<Vec<_>>(),
        "segmentCount": pieces.len(),
        "preset": serde_json::to_value(preset()).unwrap(),
    })
}

/// The file `name` in its own folder of `directory`.
fn source_in(directory: &TestDirectory, name: &str) -> PathBuf {
    let media = directory.path.join("media");
    fs::create_dir_all(&media).unwrap();
    let source = media.join(name);
    fs::write(&source, b"media").unwrap();
    source
}

fn executables_in(directory: &Path) -> FfmpegPaths {
    FfmpegPaths {
        ffmpeg: directory.join("ffmpeg"),
        ffprobe: directory.join("ffprobe"),
        origin: ExecutableOrigin::Path,
    }
}

/// Run the command on `request` against the probes that `probe` gives for each path, with no
/// ffprobe.
fn starts_with(
    directory: &TestDirectory,
    request: serde_json::Value,
    probe: impl FnMut(&Path) -> Result<MediaProbe, ProbeError> + Send + 'static,
) -> Result<ExportPieceStarts, PieceStartsError> {
    starts_reading_first_packet(directory, request, probe, first_packet_unread)
}

/// [`starts_with`], with the read of the first audio packet.
fn starts_reading_first_packet(
    directory: &TestDirectory,
    request: serde_json::Value,
    mut probe: impl FnMut(&Path) -> Result<MediaProbe, ProbeError> + Send + 'static,
    first_audio_packet: impl FnMut(&Path, &Path, u32, &AtomicBool) -> Result<Option<FirstAudioPacket>, ProbeError>
        + Send
        + 'static,
) -> Result<ExportPieceStarts, PieceStartsError> {
    let executables = executables_in(&directory.path);
    export_piece_starts_with(
        Some(request),
        Ok(directory.path.clone()),
        PreparationLimits::PRODUCTION,
        move |_| Ok(executables),
        move |_, path, _| probe(path),
        first_audio_packet,
        sample_rate_not_read,
    )
}

/// Run the command on `request`, which it must refuse before it reaches outside the process.
fn refusal_of(request: Option<serde_json::Value>) -> PieceStartsError {
    export_piece_starts_with(
        request,
        Ok(PathBuf::from("/never/read")),
        PreparationLimits::PRODUCTION,
        |_| panic!("a refused request must not look for ffmpeg"),
        |_, _, _| panic!("a refused request must not probe"),
        first_packet_unread,
        sample_rate_not_read,
    )
    .unwrap_err()
}

/// The preparation of a recognition of the same export, with the read `audio_gaps`.
fn prepare_recognition(
    directory: &TestDirectory,
    request: &PieceStartsRequest,
    mut probe: impl FnMut(&Path) -> MediaProbe,
    audio_gaps: impl FnMut(
        &Path,
        &Path,
        &AudioGapRead<'_>,
        &AtomicBool,
    ) -> Result<AudioFrames, ProbeError>,
) -> Result<PreparedAudio, ExportCommandError> {
    prepare_audio_with(
        AudioPreparation {
            scope: request.plan_scope(),
            copy_audio: None,
            app_data_directory: &directory.path,
            cache_directory: &directory.path.join("recognition-cache"),
            cancel: &AtomicBool::new(false),
            preview_windows: &PreviewWindows::default(),
            stage: &PreparationStageCell::default(),
            graph_file: &slash_graph_file,
            front_graph: &no_front_graphs,
        },
        Some(16_000),
        |_| Ok(executables_in(&directory.path)),
        move |_, path, _| Ok(probe(path)),
        first_packet_unread,
        sample_rate_not_read,
        audio_gaps,
    )
}

/// The starts that a recognition gives for its plan in its `finished` message.
fn starts_of_recognition(prepared: &PreparedAudio) -> Vec<f64> {
    let timing = ExportTiming::from_plan(&prepared.plan).unwrap();
    PieceStarts::compute(&timing)
        .unwrap()
        .starts()
        .iter()
        .map(|start| start.to_f64())
        .collect()
}

/// The sample probe with audio at 44100 Hz.
fn probe_at_44100() -> MediaProbe {
    let mut probe = sample_probe_with_a_missed_audio_start();
    probe.audio.as_mut().unwrap().sample_rate = Some(44_100);
    probe
}

/// The names of all files and directories in `directory`, with their paths from it.
fn entries_of(directory: &Path) -> Vec<PathBuf> {
    fn walk(root: &Path, directory: &Path, entries: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            entries.push(path.strip_prefix(root).unwrap().to_path_buf());
            if path.is_dir() {
                walk(root, &path, entries);
            }
        }
    }
    let mut entries = Vec::new();
    walk(directory, directory, &mut entries);
    entries.sort();
    entries
}

#[test]
fn the_starts_are_the_starts_of_a_recognition_of_the_same_pieces() {
    let directory = TestDirectory::new();
    let (voice, silent) = (
        source_in(&directory, "voice.mp4"),
        source_in(&directory, "silent.mp4"),
    );
    // At 25 frames per second and 48000 Hz, from a source at 44100 Hz and a source with no audio:
    let value = json_of(
        &[("voice", &voice), ("silent", &silent)],
        &[
            // 500 ms with 13 frames, which last 520 ms.
            ("voice", 0, 45_000),
            // 1/30 s of silence with one frame, which counts nothing.
            ("silent", 0, 3_000),
            // 15 ms with no frame: 662 samples, because each end rounds to a whole sample.
            ("voice", 90_000, 91_350),
            // 1 s with 25 frames.
            ("voice", 180_000, 270_000),
            ("silent", 90_000, 180_000),
        ],
    );
    let probe_of = |path: &Path| {
        if path.ends_with("voice.mp4") {
            probe_at_44100()
        } else {
            sample_probe()
        }
    };
    let before = entries_of(&directory.path);
    let answer = starts_with(&directory, value.clone(), move |path| Ok(probe_of(path))).unwrap();
    // The command writes nothing: no work directory, no graph file, and nothing beside the sources.
    assert_eq!(entries_of(&directory.path), before);

    let mut start = r(0, 1);
    let mut expected = vec![0.0];
    for length in [r(13, 25), r(1, 30), r(662, 44_100), r(1, 1)] {
        start = start.add(length).unwrap();
        expected.push(start.to_f64());
    }
    assert_eq!(answer.starts, expected);

    // The whole preparation of a recognition gives the same plan, and its starts are the same
    // numbers.
    let request = parse_request(Some(value)).unwrap();
    let prepared = prepare_recognition(&directory, &request, probe_of, |_, _, _, _| {
        Ok(AudioFrames::default())
    })
    .unwrap();
    assert!(prepared.arguments.is_some());
    assert_eq!(answer.starts, starts_of_recognition(&prepared));
    let plan = prepare_timing_with(
        TimingPreparation {
            scope: request.plan_scope(),
            app_data_directory: &directory.path,
            cancel: &AtomicBool::new(false),
            stage: &PreparationStageCell::default(),
        },
        |_| Ok(executables_in(&directory.path)),
        |_, path, _| Ok(probe_of(path)),
        first_packet_unread,
        sample_rate_not_read,
    )
    .unwrap();
    assert_eq!(plan, prepared.plan);
}

#[test]
fn the_starts_of_audio_sources_are_the_sums_of_the_audio() {
    // ADR 109: with no video, no piece gets the silence behind its audio that whole frames need.
    let directory = TestDirectory::new();
    let (voice, music) = (
        source_in(&directory, "voice.m4a"),
        source_in(&directory, "music.wav"),
    );
    let mut value = json_of(
        &[("voice", &voice), ("music", &music)],
        &[
            // 500 ms, 10 ms and 1 s of the ticks of each source.
            ("voice", 0, 22_050),
            ("music", 480, 960),
            ("voice", 44_100, 88_200),
            ("music", 0, 48_000),
        ],
    );
    for source in value["sources"].as_array_mut().unwrap() {
        source["audioOnly"] = serde_json::json!(true);
    }
    let probe_of = |path: &Path| {
        let mut probe = audio_probe();
        if path.ends_with("voice.m4a") {
            probe.video_time_base = r(1, 44_100);
            probe.audio.as_mut().unwrap().sample_rate = Some(44_100);
        }
        probe
    };
    let answer = starts_with(&directory, value.clone(), move |path| Ok(probe_of(path))).unwrap();
    assert_eq!(answer.starts, [0.0, 0.5, 0.51, 1.51]);
    let request = parse_request(Some(value.clone())).unwrap();
    let prepared = prepare_recognition(&directory, &request, probe_of, |_, _, _, _| {
        Ok(AudioFrames::default())
    })
    .unwrap();
    assert!(prepared.arguments.is_some());
    assert_eq!(answer.starts, starts_of_recognition(&prepared));

    // A file whose audio stream holds no packets now.
    let error = starts_with(&directory, value, |_| {
        let mut probe = audio_probe();
        probe.audio.as_mut().unwrap().holds_no_packets = true;
        Ok(probe)
    })
    .unwrap_err();
    assert_eq!(error.code, PieceStartsErrorCode::NoAudio);
}

#[test]
fn a_gap_inside_the_audio_cuts_the_audio_of_a_recognition_and_does_not_change_the_starts() {
    let directory = TestDirectory::new();
    let source = source_in(&directory, "source.mp4");
    // 100 s and then 1 s of a source of 120 s.
    let value = json_of(
        &[("source", &source)],
        &[("source", 0, 9_000_000), ("source", 9_000_000, 9_090_000)],
    );
    let answer = starts_with(&directory, value.clone(), |_| {
        Ok(sample_probe_with_a_missed_audio_start())
    })
    .unwrap();
    assert_eq!(answer.starts, [0.0, 100.0]);
    // A gap of 70 s inside the first piece. Only the recognition reads it.
    let prepared = prepare_recognition(
        &directory,
        &parse_request(Some(value)).unwrap(),
        |_| sample_probe_with_a_missed_audio_start(),
        |_, _, _, _| {
            Ok(AudioFrames {
                gaps: vec![AudioGap {
                    from: Some(r(10, 1)),
                    to: r(80, 1),
                }],
                end: Some(r(120, 1)),
                ..AudioFrames::default()
            })
        },
    )
    .unwrap();
    assert_eq!(prepared.plan.segments[0].audio_cuts.len(), 1);
    assert_eq!(starts_of_recognition(&prepared), answer.starts);
}

#[test]
fn a_late_start_of_the_audio_does_not_change_the_starts() {
    let directory = TestDirectory::new();
    let source = source_in(&directory, "source.mp4");
    // Audio that starts at 70 s, inside the first piece.
    let answer = starts_reading_first_packet(
        &directory,
        json_of(
            &[("source", &source)],
            &[
                ("source", 0, 75 * 90_000),
                ("source", 75 * 90_000, 76 * 90_000),
            ],
        ),
        |_| Ok(sample_probe_with_a_missed_audio_start()),
        |_, _, _, _| {
            Ok(Some(FirstAudioPacket {
                time: Some(r(70, 1)),
                position: None,
                stream_id: None,
            }))
        },
    )
    .unwrap();
    assert_eq!(answer.starts, [0.0, 75.0]);
}

#[test]
fn the_request_takes_the_revision_and_the_audio_stream_of_a_source() {
    let directory = TestDirectory::new();
    let source = source_in(&directory, "source.mp4");
    let mut value = json_of(
        &[("source", &source)],
        &[("source", 0, 1), ("source", 1, 90_000)],
    );
    let revision = revision_of(&source);
    value["sources"][0]["expectedRevision"] =
        serde_json::json!({ "size": revision.size, "mtime": revision.mtime });
    value["sources"][0]["audioStream"] =
        serde_json::json!({ "index": 2, "codec": "aac", "sampleRate": 44_100, "channels": 1 });
    let parsed = parse_request(Some(value.clone())).unwrap();
    assert_eq!(parsed.sources[0].expected_revision, Some(revision));
    assert_eq!(
        parsed.sources[0].audio_stream,
        Some(second_stream_override())
    );
    let two_streams = |_: &Path| Ok(sample_probe_with_two_audio_streams());
    // The first piece ends at 1/90000 s: half a sample at 48000 Hz rounds up to one sample, and
    // the same time at 44100 Hz rounds down to none. So the start shows the stream that was read.
    let start =
        |value: serde_json::Value| starts_with(&directory, value, two_streams).unwrap().starts[1];
    assert_eq!(start(value.clone()), 0.0);
    let mut preferred = value.clone();
    preferred["sources"][0]
        .as_object_mut()
        .unwrap()
        .remove("audioStream");
    assert_eq!(start(preferred), r(1, 48_000).to_f64());

    // The file has no such stream any more.
    let error = starts_with(&directory, value.clone(), |_| {
        Ok(sample_probe_with_a_missed_audio_start())
    })
    .unwrap_err();
    assert_eq!(error.code, PieceStartsErrorCode::AudioStreamChanged);
    assert_eq!(error.detail.as_deref(), Some("source: no audio stream 2"));
    // The file has only audio now (ADR 109).
    let error = starts_with(&directory, value.clone(), |_| {
        Ok(MediaProbe {
            audio_only: true,
            ..sample_probe_with_two_audio_streams()
        })
    })
    .unwrap_err();
    assert_eq!(error.code, PieceStartsErrorCode::SourceKindChanged);
    // The file is not the revision of the segments.
    value["sources"][0]["expectedRevision"]["size"] = serde_json::json!(4);
    let error = starts_with(&directory, value, two_streams).unwrap_err();
    assert_eq!(error.code, PieceStartsErrorCode::SourceRevisionMismatch);
    assert_eq!(error.detail.as_deref(), Some("source"));
}

#[test]
fn a_request_of_the_wrong_shape_or_with_an_invalid_preset_is_an_invalid_request() {
    let value = json_of(&[("a", Path::new("/media/a.mp4"))], &[("a", 0, 90_000)]);
    assert!(parse_request(Some(value.clone())).is_ok());
    let refused = |value: Option<serde_json::Value>| {
        let error = refusal_of(value);
        assert_eq!(error.code, PieceStartsErrorCode::InvalidRequest);
        assert!(error.detail.is_some());
    };
    refused(None);
    refused(Some(serde_json::json!("a request")));
    refused(Some(serde_json::json!([])));
    // The keys of a recognition that this command does not take, and a key of an export.
    for (key, extra) in [
        ("streams", serde_json::json!("videoAndAudio")),
        ("engine", serde_json::json!("appleSpeech")),
        ("language", serde_json::json!("ja")),
        ("sequence", serde_json::json!(7)),
        ("outputPath", serde_json::json!("/out.mp4")),
    ] {
        let mut changed = value.clone();
        changed[key] = extra;
        refused(Some(changed));
    }
    for key in ["sources", "pieces", "segmentCount", "preset"] {
        let mut without = value.clone();
        without.as_object_mut().unwrap().remove(key);
        refused(Some(without));
    }
    // A PTS crosses as a decimal string (ADR 002).
    let mut number = value.clone();
    number["pieces"][0]["inPts"] = serde_json::json!(0);
    refused(Some(number));
    let mut preset = value;
    preset["preset"]["audioGainTenthsDb"] = serde_json::json!(1_000);
    refused(Some(preset));
}

#[test]
fn a_recognition_and_this_command_read_the_same_scope() {
    let mut value = json_of(&[("a", Path::new("/media/a.mp4"))], &[("a", 0, 90_000)]);
    let request = parse_request(Some(value.clone())).unwrap();
    // An audio source (ADR 109).
    value["sources"][0]["audioOnly"] = serde_json::json!(true);
    let audio = parse_request(Some(value)).unwrap();
    assert_eq!(audio.plan_scope().streams, ffmpeg::ExportStreams::AudioOnly);
    let scope = request.plan_scope();
    assert_eq!(scope.streams, ffmpeg::ExportStreams::VideoAndAudio);
    assert_eq!(scope.audio_mode, ffmpeg::ExportAudioMode::Encode);
    assert_eq!(scope.adjusted_audio_gain_tenths_db, Some(0));
    assert_eq!(scope.sources, request.sources);
    assert_eq!(scope.pieces, request.pieces);
    assert_eq!(scope.segment_count, 1);
    assert_eq!(scope.preset, &request.preset);
}

#[test]
fn each_request_on_another_target_is_unsupported() {
    let error = check_target(false).unwrap_err();
    assert_eq!(error.code, PieceStartsErrorCode::UnsupportedTarget);
    assert_eq!(check_target(true), Ok(()));
    assert_eq!(
        serde_json::to_value(error).unwrap(),
        serde_json::json!({ "code": "unsupportedTarget" })
    );
}

#[test]
fn the_answer_and_an_error_have_their_wire_shapes() {
    assert_eq!(
        serde_json::to_value(ExportPieceStarts {
            starts: vec![0.0, 1.5],
        })
        .unwrap(),
        serde_json::json!({ "starts": [0.0, 1.5] })
    );
    assert_eq!(
        serde_json::to_value(preparation_error(
            ExportErrorCode::SourceNotFound,
            Some("x".to_owned())
        ))
        .unwrap(),
        serde_json::json!({ "code": "sourceNotFound", "detail": "x" })
    );
}

#[test]
fn each_code_of_the_preparation_keeps_its_name_or_goes_into_the_detail() {
    // The codes that need a step that this command leaves out.
    let left_out = [
        ExportErrorCode::AudioGapTooLong,
        ExportErrorCode::WorkDirectoryUnavailable,
        ExportErrorCode::GraphFileUnsupported,
        ExportErrorCode::AudioFormatChangeUnsupported,
        ExportErrorCode::FfmpegSpawnFailed,
        ExportErrorCode::FfmpegProcessFailed,
    ];
    for code in PREPARATION_END_CODES {
        let name = serde_json::to_value(code).unwrap();
        let mapped = PieceStartsErrorCode::of_preparation(code);
        if left_out.contains(&code) {
            assert_eq!(mapped, None, "{name}");
        } else {
            assert_eq!(serde_json::to_value(mapped).unwrap(), name);
        }
    }
    let other = preparation_error(ExportErrorCode::OutputReadOnly, Some("x".to_owned()));
    assert_eq!(other.code, PieceStartsErrorCode::CommandExecutionFailed);
    assert_eq!(
        other.detail.as_deref(),
        Some("the preparation failed with the code OutputReadOnly: x")
    );
    // The plan of this command cannot give this code. A fault that gives it still names it.
    let gap = preparation_error(ExportErrorCode::AudioGapTooLong, None);
    assert_eq!(gap.code, PieceStartsErrorCode::CommandExecutionFailed);
    assert_eq!(
        gap.detail.as_deref(),
        Some("the preparation failed with the code AudioGapTooLong")
    );
}

#[test]
fn a_failure_of_the_preparation_has_its_code() {
    let directory = TestDirectory::new();
    let source = source_in(&directory, "source.mp4");
    let probe = |_: &Path| Ok(sample_probe_with_a_missed_audio_start());
    let code_of =
        |value: serde_json::Value| starts_with(&directory, value, probe).unwrap_err().code;
    assert_eq!(
        code_of(json_of(&[("source", &source)], &[])),
        PieceStartsErrorCode::NoSegments
    );
    assert_eq!(
        code_of(json_of(&[("source", &source)], &[("other", 0, 90_000)])),
        PieceStartsErrorCode::InvalidSources
    );
    assert_eq!(
        code_of(json_of(
            &[("source", &source)],
            &[("source", 90_000, 90_000)]
        )),
        PieceStartsErrorCode::InvalidSegment
    );
    let missing = directory.path.join("missing.mp4");
    assert_eq!(
        code_of(json_of(&[("source", &missing)], &[("source", 0, 90_000)])),
        PieceStartsErrorCode::SourceNotFound
    );
    let valid = json_of(&[("source", &source)], &[("source", 0, 90_000)]);
    let error = starts_with(&directory, valid.clone(), |_| {
        Err(ProbeError::ProcessFailed {
            code: Some(1),
            stderr: b"broken".to_vec(),
        })
    })
    .unwrap_err();
    assert_eq!(error.code, PieceStartsErrorCode::FfprobeProcessFailed);
    assert_eq!(error.detail.as_deref(), Some("broken"));
    // No folder of the application data, and no FFmpeg.
    let without = |app_data: Result<PathBuf, ExportErrorCode>| {
        export_piece_starts_with(
            Some(valid.clone()),
            app_data,
            PreparationLimits::PRODUCTION,
            |_| Err(LocateError::NotFound { inspected: vec![] }),
            |_, _, _| panic!("no ffprobe was found"),
            first_packet_unread,
            sample_rate_not_read,
        )
        .unwrap_err()
        .code
    };
    assert_eq!(
        without(Err(ExportErrorCode::AppDataUnavailable)),
        PieceStartsErrorCode::AppDataUnavailable
    );
    assert_eq!(
        without(Ok(directory.path.clone())),
        PieceStartsErrorCode::FfmpegPairMissing
    );
}

#[test]
fn an_export_in_which_no_piece_reads_audio_has_no_starts() {
    let directory = TestDirectory::new();
    let source = source_in(&directory, "source.mp4");
    let value = json_of(&[("source", &source)], &[("source", 0, 90_000)]);
    // No audio stream, and an audio stream that holds no packets.
    let absent = starts_with(&directory, value.clone(), |_| Ok(sample_probe())).unwrap_err();
    let empty = starts_with(&directory, value, |_| {
        let mut probe = sample_probe_with_a_missed_audio_start();
        probe.audio.as_mut().unwrap().holds_no_packets = true;
        Ok(probe)
    })
    .unwrap_err();
    for error in [absent, empty] {
        assert_eq!(error.code, PieceStartsErrorCode::NoAudio);
        assert_eq!(
            error.detail.as_deref(),
            Some("no piece reads an audio stream")
        );
    }
}

#[test]
fn a_step_that_does_not_answer_ends_the_call_at_the_time_limit() {
    let directory = TestDirectory::new();
    let source = source_in(&directory, "source.mp4");
    let executables = executables_in(&directory.path);
    let (release, blocked) = std::sync::mpsc::channel::<()>();
    let started = Instant::now();
    let error = export_piece_starts_with(
        Some(json_of(&[("source", &source)], &[("source", 0, 90_000)])),
        Ok(directory.path.clone()),
        PreparationLimits::for_test(
            Duration::from_millis(100),
            Duration::from_millis(20),
            Duration::from_millis(5),
        ),
        move |_| Ok(executables),
        move |_, _, _| {
            // A call of the file system that does not see the stop flag.
            let _ = blocked.recv_timeout(Duration::from_secs(30));
            Ok(sample_probe())
        },
        first_packet_unread,
        sample_rate_not_read,
    )
    .unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(10));
    drop(release);
    assert_eq!(error.code, PieceStartsErrorCode::PreparationTimedOut);
    assert_eq!(
        error.detail.as_deref(),
        Some("preparation stage: reProbe, source 1")
    );
}

/// The starts of real files through the functions that the application uses, against the starts of
/// the whole preparation of a recognition: a Matroska file with an override of its audio stream,
/// and an FLV file, for which the recognition reads slices (ADR 046).
#[test]
fn the_starts_of_real_files_are_the_starts_of_a_recognition() {
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let two_streams = directory.path.join("two.mkv");
    let recording = directory.path.join("recording.flv");
    write_two_audio_streams(&ffmpeg, &two_streams);
    write_real_flv(&ffmpeg, &recording, "160x90", 44_100);
    let tools = FfmpegPaths {
        ffmpeg,
        ffprobe,
        origin: ExecutableOrigin::Path,
    };
    // Both files count their PTS in milliseconds.
    let mut value = json_of(
        &[("two", &two_streams), ("recording", &recording)],
        &[
            ("two", 200, 730),
            ("recording", 1_000, 1_333),
            ("two", 1_000, 1_020),
            ("recording", 2_000, 3_001),
            ("two", 2_000, 2_500),
        ],
    );
    value["sources"][0]["audioStream"] =
        serde_json::json!({ "index": 2, "codec": "flac", "sampleRate": 22_050, "channels": 1 });
    value["preset"]["container"] = serde_json::to_value(Container::Mkv).unwrap();
    let request = parse_request(Some(value.clone())).unwrap();
    let found = tools.clone();
    let answer = export_piece_starts_with(
        Some(value),
        Ok(directory.path.clone()),
        PreparationLimits::PRODUCTION,
        move |_| Ok(found),
        ffmpeg::probe_media_until_canceled,
        ffmpeg::probe_first_audio_packet,
        ffmpeg::probe_audio_sample_rate_at,
    )
    .unwrap();
    let prepared = prepare_audio_with(
        AudioPreparation {
            scope: request.plan_scope(),
            copy_audio: None,
            app_data_directory: &directory.path,
            cache_directory: &directory.path.join("cache"),
            cancel: &AtomicBool::new(false),
            preview_windows: &PreviewWindows::default(),
            stage: &PreparationStageCell::default(),
            graph_file: &probe_graph_file_option,
            front_graph: &probe_front_graphs,
        },
        Some(16_000),
        |_| Ok(tools),
        ffmpeg::probe_media_until_canceled,
        ffmpeg::probe_first_audio_packet,
        ffmpeg::probe_audio_sample_rate_at,
        ffmpeg::probe_audio_gaps,
    )
    .unwrap();
    // The recognition reads the slices of the FLV file. The command reads the file itself.
    assert!(prepared.plan.sources[1].flv_input.is_some());
    assert_eq!(answer.starts, starts_of_recognition(&prepared));
    assert_eq!(answer.starts.len(), 5);
    assert!(answer.starts.windows(2).all(|pair| pair[0] < pair[1]));
}
