//! The step of preparation that settles the graphs in front of the audio inputs (ADR 098), with a
//! probe of `ffmpeg` that each test supplies.

use super::*;
use crate::commands::audio_job::{prepare_audio_with, AudioPreparation, PreparedAudio};
use crate::ffmpeg::export::front_graph::tests::{read_of, MONO, STEREO, SURROUND};

const BOTH: ExportStreams = ExportStreams::VideoAndAudio;
const AUDIO: ExportStreams = ExportStreams::AudioOnly;

/// The segments of each job, in seconds. Each one has its own input, and the second one starts to
/// decode at 195 s.
const PIECES: [(i64, i64); 2] = [(60, 65), (200, 205)];

/// The audio that the read finds when it changes from stereo to mono at `at` seconds.
fn changed_at(at: i64) -> AudioFrames {
    let parts = [(0, at, STEREO, 100), (at, 217, MONO, 100)];
    read_of(&parts, &[65, 205], false)
}

/// The same audio in one format, which goes on behind each segment.
fn one_format() -> AudioFrames {
    read_of(&[(0, 217, STEREO, 100)], &[65, 205], false)
}

/// The request of an export of [`PIECES`] with `streams`.
fn request_of(directory: &TestDirectory, streams: ExportStreams) -> ExportRequestWire {
    let source = directory.path.join("source.mp4");
    fs::write(&source, b"media").unwrap();
    let piece = |&(start, end): &(i64, i64)| ExportPieceWire {
        source_id: "source".to_owned(),
        in_pts: Pts::new(start * 90_000),
        out_pts: Pts::new(end * 90_000),
    };
    ExportRequestWire {
        sources: vec![ExportSourceWire {
            id: "source".to_owned(),
            path: source.to_string_lossy().into_owned(),
            expected_revision: None,
            audio_stream: None,
            audio_only: false,
        }],
        pieces: PIECES.iter().map(piece).collect(),
        segment_count: 1,
        output_path: directory
            .path
            .join("out.mp4")
            .to_string_lossy()
            .into_owned(),
        preset: sample_preset("active"),
        streams,
        audio_mode: ExportAudioMode::Encode,
        new_batch: false,
        adjusted_audio_gain_tenths_db: None,
        create_only: false,
    }
}

fn fake_executables(directory: &TestDirectory) -> FfmpegPaths {
    FfmpegPaths {
        ffmpeg: directory.path.join("ffmpeg"),
        ffprobe: directory.path.join("ffprobe"),
        origin: ExecutableOrigin::Path,
    }
}

/// Prepare an export of [`PIECES`] after the read `frames`.
fn prepare(
    directory: &TestDirectory,
    streams: ExportStreams,
    frames: AudioFrames,
    option: GraphFileOption,
    stage: &PreparationStageCell,
    front_graph: &FrontGraphProbe<'_>,
) -> Result<PreparedExport, ExportCommandError> {
    let request = request_of(directory, streams);
    prepare_request(directory, &request, frames, option, stage, front_graph)
}

/// Prepare the export `request` after the read `frames`.
fn prepare_request(
    directory: &TestDirectory,
    request: &ExportRequestWire,
    frames: AudioFrames,
    option: GraphFileOption,
    stage: &PreparationStageCell,
    front_graph: &FrontGraphProbe<'_>,
) -> Result<PreparedExport, ExportCommandError> {
    prepare_export_with(
        PrepareRequest {
            request,
            app_data_directory: &directory.path,
            cache_directory: &directory.path.join("cache"),
            cancel: &AtomicBool::new(false),
            preview_windows: &PreviewWindows::default(),
            stage,
            graph_file: &|_, _, _| Ok(option),
            front_graph,
            fault: &no_fault,
        },
        |_| Ok(fake_executables(directory)),
        |_, _, _| Ok(sample_probe_with_a_missed_audio_start()),
        first_packet_unread,
        sample_rate_not_read,
        move |_, _, _, _| Ok(frames.clone()),
    )
}

/// Prepare the measurement of the loudness of the same export. The recognition of the speech of a
/// source prepares its audio in the same way, without video.
fn prepare_audio(
    directory: &TestDirectory,
    streams: ExportStreams,
    frames: AudioFrames,
    front_graph: &FrontGraphProbe<'_>,
) -> Result<PreparedAudio, ExportCommandError> {
    let request = request_of(directory, streams);
    prepare_audio_of(directory, &request, frames, front_graph)
}

/// Prepare the measurement of the loudness of the export `request` after the read `frames`.
fn prepare_audio_of(
    directory: &TestDirectory,
    request: &ExportRequestWire,
    frames: AudioFrames,
    front_graph: &FrontGraphProbe<'_>,
) -> Result<PreparedAudio, ExportCommandError> {
    prepare_audio_with(
        AudioPreparation {
            scope: request.plan_scope(),
            copy_audio: None,
            app_data_directory: &directory.path,
            cache_directory: &directory.path.join("cache"),
            cancel: &AtomicBool::new(false),
            preview_windows: &PreviewWindows::default(),
            stage: &PreparationStageCell::default(),
            graph_file: &slash_graph_file,
            front_graph,
        },
        None,
        |_| Ok(fake_executables(directory)),
        |_, _, _| Ok(sample_probe_with_a_missed_audio_start()),
        first_packet_unread,
        sample_rate_not_read,
        move |_, _, _, _| Ok(frames.clone()),
    )
}

/// The files that `command` reads as graphs in front.
fn fronts_in(command: &[String]) -> Vec<&str> {
    let names = command.windows(2).filter(|pair| pair[0] == "-/lavfi");
    names.map(|pair| pair[1].as_str()).collect()
}

/// The command that filters the audio of `prepared`, and the text of its graph.
fn audio_command(prepared: &PreparedExport) -> (&[String], String) {
    let (command, name) = match &prepared.audio_arguments {
        Some(command) => (command, AUDIO_GRAPH_FILE),
        None => (&prepared.arguments, ENCODER_GRAPH_FILE),
    };
    let graph = String::from_utf8(graph_file_bytes(prepared, name)).unwrap();
    (command, graph)
}

/// The names in the output directory of a job that reserves its output, and in its work directory.
fn left_over(directory: &TestDirectory) -> Vec<String> {
    let work = app_cache::work_directory(&directory.path.join("cache"));
    let names = |path: &Path| -> Vec<String> {
        let entries = fs::read_dir(path).unwrap();
        entries
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    };
    let mut left = names(&directory.path);
    left.retain(|name| name.contains(".tmp-"));
    left.append(&mut names(&work));
    left
}

#[test]
fn a_yes_writes_each_graph_in_front_and_the_command_of_the_audio_names_it() {
    for streams in [BOTH, AUDIO] {
        let directory = TestDirectory::new();
        let stage = PreparationStageCell::default();
        let runs = Cell::new(0);
        let probe: &FrontGraphProbe<'_> = &|ffmpeg, option, work, cancel| {
            runs.set(runs.get() + 1);
            assert_eq!(stage.current(), PreparationStage::GraphFile);
            assert_eq!(ffmpeg, directory.path.join("ffmpeg"));
            assert_eq!(option, GraphFileOption::Slash);
            assert!(work.path().is_dir());
            assert!(!cancel.load(Ordering::SeqCst));
            Ok(FrontGraphSupport::Supported)
        };
        let slash = GraphFileOption::Slash;
        let prepared = prepare(&directory, streams, changed_at(62), slash, &stage, probe).unwrap();
        assert_eq!(runs.get(), 1);
        let (command, graph) = audio_command(&prepared);
        assert_eq!(fronts_in(command), ["n0", "n1"]);
        for (name, link, last) in [("n0", "[0:1]", 65), ("n1", "[1:1]", 205)] {
            let front = String::from_utf8(graph_file_bytes(&prepared, name)).unwrap();
            assert!(front.starts_with(link), "{front}");
            assert!(front.contains(&format!("lt(pts,{})", last * 48_000)));
            assert!(front.ends_with(&format!("[{name}]")), "{front}");
            assert!(graph.contains(&format!("[{name}]")), "{graph}");
            assert!(!graph.contains(link), "{graph}");
        }
        assert!(!prepared.work.file_path("n2").exists());
        // The encoder of an export with video reads no audio of the source.
        if streams == BOTH {
            assert_eq!(fronts_in(&prepared.arguments), [""; 0]);
        }
        // The measurement of the loudness has the same graphs.
        let probe: &FrontGraphProbe<'_> = &|_, _, _, _| Ok(FrontGraphSupport::Supported);
        let audio = prepare_audio(&directory, streams, changed_at(62), probe).unwrap();
        assert_eq!(fronts_in(audio.arguments.as_ref().unwrap()), ["n0", "n1"]);
        for name in ["n0", "n1"] {
            let written = fs::read(audio.work.file_path(name)).unwrap();
            assert_eq!(written, graph_file_bytes(&prepared, name));
        }
    }
}

#[test]
fn only_an_export_without_video_mixes_for_libmp3lame() {
    // The probe reports stereo, and the audio of the segments is in 5.1. The measurement of the
    // loudness writes PCM, although its preset names the encoder.
    let parts = [(0, 206, SURROUND, 100), (206, 217, STEREO, 100)];
    let frames = read_of(&parts, &[65, 205], false);
    let yes: &FrontGraphProbe<'_> = &|_, _, _, _| Ok(FrontGraphSupport::Supported);
    let directory = TestDirectory::new();
    let mut request = request_of(&directory, AUDIO);
    request.preset.audio_encoder = "libmp3lame".to_owned();
    request.preset.audio_channels = AudioChannels::Source;
    let (stage, slash) = (PreparationStageCell::default(), GraphFileOption::Slash);
    let export = prepare_request(&directory, &request, frames.clone(), slash, &stage, yes);
    let export = export.unwrap();
    let front = String::from_utf8(graph_file_bytes(&export, "n0")).unwrap();
    assert!(front.contains(":cl=stereo,"), "{front}");
    let (_, graph) = audio_command(&export);
    assert!(graph.contains(":cl=stereo["), "{graph}");
    let audio = prepare_audio_of(&directory, &request, frames, yes).unwrap();
    let front = fs::read_to_string(audio.work.file_path("n0")).unwrap();
    assert!(front.contains(":cl=5.1(side),"), "{front}");
    let graph = fs::read_to_string(audio.work.file_path(AUDIO_GRAPH_FILE)).unwrap();
    assert!(!graph.contains("cl="), "{graph}");
}

#[test]
fn a_no_ends_a_job_whose_inputs_hold_a_change() {
    let detail = Some("Unknown bitstream filter 'setts'".to_owned());
    let no: &FrontGraphProbe<'_> = &|_, _, _, _| Ok(FrontGraphSupport::Unsupported(detail.clone()));
    // In a segment, and in the 5 s in front of the second one.
    for at in [62, 197] {
        for streams in [BOTH, AUDIO] {
            let directory = TestDirectory::new();
            let stage = PreparationStageCell::default();
            let slash = GraphFileOption::Slash;
            let export = prepare(&directory, streams, changed_at(at), slash, &stage, no);
            let audio = prepare_audio(&directory, streams, changed_at(at), no);
            for error in [export.unwrap_err(), audio.unwrap_err()] {
                assert_eq!(error.code, ExportErrorCode::AudioFormatChangeUnsupported);
                assert_eq!(error.detail, detail);
            }
            assert_eq!(stage.current(), PreparationStage::GraphFile);
            assert_eq!(left_over(&directory), [""; 0]);
        }
    }
}

#[test]
fn a_no_without_a_change_in_the_inputs_gives_the_commands_of_a_plan_without_the_graphs() {
    let script = GraphFileOption::Script;
    let stage = PreparationStageCell::default;
    let no: &FrontGraphProbe<'_> = &|_, option, _, _| {
        // An FFmpeg without `-/filter_complex` has no `-/lavfi`.
        assert_eq!(option, script);
        Ok(FrontGraphSupport::Unsupported(None))
    };
    // The change lies behind both segments, or between them. Or the audio of the list ends at the
    // last Out point.
    let ended = read_of(&[(0, 205, STEREO, 100)], &[65, 205], false);
    for frames in [changed_at(206), changed_at(100), ended] {
        for streams in [BOTH, AUDIO] {
            let directory = TestDirectory::new();
            let prepared =
                prepare(&directory, streams, frames.clone(), script, &stage(), no).unwrap();
            let plain = one_format();
            let expected = prepare(
                &directory,
                streams,
                plain,
                script,
                &stage(),
                &no_front_graphs,
            )
            .unwrap();
            let (command, graph) = audio_command(&prepared);
            let (expected_command, expected_graph) = audio_command(&expected);
            assert_eq!(graph, expected_graph);
            // The one process of an export without video names its own output file at the end.
            let count = command.len() - usize::from(streams == AUDIO);
            assert_eq!(command[..count], expected_command[..count]);
            assert_eq!(command.len(), expected_command.len());
            assert_eq!(fronts_in(command), [""; 0]);
            assert!(!prepared.work.file_path("n0").exists());
        }
    }
}

#[test]
fn a_probe_of_the_graphs_in_front_without_an_answer_ends_the_preparation_with_its_code() {
    for (code, detail) in [
        (ExportErrorCode::FfmpegSpawnFailed, Some("no such file")),
        (ExportErrorCode::FfmpegProcessFailed, Some("timed out")),
        (ExportErrorCode::Canceled, None),
    ] {
        let failed: &FrontGraphProbe<'_> = &|_, _, _, _| {
            Err(GraphFileProbeError {
                code,
                detail: detail.map(str::to_owned),
            })
        };
        let directory = TestDirectory::new();
        let stage = PreparationStageCell::default();
        let slash = GraphFileOption::Slash;
        let export = prepare(&directory, BOTH, changed_at(206), slash, &stage, failed);
        let audio = prepare_audio(&directory, AUDIO, changed_at(206), failed);
        for error in [export.unwrap_err(), audio.unwrap_err()] {
            assert_eq!(error.code, code);
            assert_eq!(error.detail.as_deref(), detail);
        }
        assert_eq!(left_over(&directory), [""; 0]);
    }
}

#[test]
fn a_graph_in_front_that_cannot_be_written_gives_work_directory_unavailable() {
    // The probe removes the work directory, and a write never creates it.
    let removes: &FrontGraphProbe<'_> = &|_, _, work, _| {
        fs::remove_dir_all(work.path()).unwrap();
        Ok(FrontGraphSupport::Supported)
    };
    let directory = TestDirectory::new();
    let error = prepare_audio(&directory, AUDIO, changed_at(62), removes).unwrap_err();
    assert_eq!(error.code, ExportErrorCode::WorkDirectoryUnavailable);
    assert!(error.detail.is_some());
}

#[test]
fn a_job_that_copies_or_leaves_out_the_audio_asks_for_no_graph_in_front() {
    // The read finds no audio behind the Out point at 15 s, and the stream has a length of 120 s.
    let ended = read_of(&[(0, 15, STEREO, 100)], &[15], false);
    let frames = AudioFrames {
        formats: ended.formats,
        ..frames_covering_10_to_15()
    };
    let prepare = |streams, mode| {
        let directory = TestDirectory::new();
        prepare_audio_mode(&directory, streams, mode, frames.clone()).unwrap()
    };
    for streams in [BOTH, AUDIO] {
        let prepared = prepare(streams, ExportAudioMode::Copy);
        assert!(prepared.plan.copied_audio.is_some());
        assert!(!prepared.plan.needs_front_graphs());
    }
    let prepared = prepare(ExportStreams::VideoOnly, ExportAudioMode::Encode);
    assert!(!prepared.plan.needs_front_graphs());
}
