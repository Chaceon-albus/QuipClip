//! The commands that the preparation builds: the graph files that they name (ADR 055), and the copy
//! of the audio (ADR 048).

use super::*;

/// Prepare a request that asks to copy the audio of the segment from 10 s to 15 s of a
/// source with 48000 Hz AAC from 0 s to 120 s, after the read `frames`, against injected
/// discovery, settings and probe.
fn prepare_copy(
    directory: &TestDirectory,
    streams: ExportStreams,
    frames: AudioFrames,
) -> Result<PreparedExport, ExportCommandError> {
    prepare_audio_mode(directory, streams, ExportAudioMode::Copy, frames)
}

/// The value that follows `flag` in `arguments`.
fn value_of<'a>(arguments: &'a [String], flag: &str) -> &'a str {
    let index = arguments
        .iter()
        .position(|argument| argument == flag)
        .unwrap();
    &arguments[index + 1]
}

#[test]
fn the_encoder_and_the_audio_process_name_their_graph_files_in_the_work_directory() {
    // ADR 055: each command that carries a graph names its file with the option of the probe,
    // and the file in the work directory holds the exact output of the builder when
    // preparation ends. The prepared export holds the directory until its processes end.
    let directory = TestDirectory::new();
    let prepared = prepare_audio_mode(
        &directory,
        ExportStreams::VideoAndAudio,
        ExportAudioMode::Encode,
        frames_covering_10_to_15(),
    )
    .unwrap();
    let plan = &prepared.plan;
    assert!(plan.separate_audio_process());

    let encoder = &prepared.arguments;
    assert_eq!(value_of(encoder, "-/filter_complex"), "encoder.graph");
    assert!(!encoder.iter().any(|argument| argument == "-filter_complex"));
    // A plan of fewer pieces than `MAX_EXPORT_INPUTS` gives each piece its own input.
    let sources: Vec<usize> = plan.segments.iter().map(|segment| segment.source).collect();
    let inputs = InputAssignment::one_per_piece(&sources);
    assert_eq!(
        graph_file_bytes(&prepared, "encoder.graph"),
        encoder_graph(plan, &inputs).into_bytes()
    );

    let audio = prepared.audio_arguments.as_deref().unwrap();
    assert_eq!(value_of(audio, "-/filter_complex"), "audio.graph");
    assert_eq!(
        graph_file_bytes(&prepared, "audio.graph"),
        build_audio_graph(plan, &inputs).into_bytes()
    );
}

#[test]
fn the_option_of_the_probe_names_the_graph_files() {
    // A build older than 7.0 reads `-filter_complex_script`, and both commands use it.
    let directory = TestDirectory::new();
    let prepared = prepare_audio_mode_with(
        &directory,
        ExportStreams::VideoAndAudio,
        ExportAudioMode::Encode,
        frames_covering_10_to_15(),
        &PreparationStageCell::default(),
        &|_, _, _| Ok(GraphFileOption::Script),
    )
    .unwrap();
    assert_eq!(
        value_of(&prepared.arguments, "-filter_complex_script"),
        "encoder.graph"
    );
    assert_eq!(
        value_of(
            prepared.audio_arguments.as_deref().unwrap(),
            "-filter_complex_script"
        ),
        "audio.graph"
    );
    assert!(!prepared
        .arguments
        .iter()
        .any(|argument| argument == "-/filter_complex"));
}

#[test]
fn the_probe_runs_in_its_own_stage_on_the_ffmpeg_of_the_export() {
    let directory = TestDirectory::new();
    let stage = PreparationStageCell::default();
    let runs = Cell::new(0);
    prepare_audio_mode_with(
        &directory,
        ExportStreams::VideoOnly,
        ExportAudioMode::Encode,
        frames_covering_10_to_15(),
        &stage,
        &|ffmpeg, work, cancel| {
            runs.set(runs.get() + 1);
            assert_eq!(stage.current(), PreparationStage::GraphFile);
            assert_eq!(ffmpeg, directory.path.join("ffmpeg"));
            assert!(work.path().is_dir());
            assert!(!cancel.load(Ordering::SeqCst));
            Ok(GraphFileOption::Slash)
        },
    )
    .unwrap();
    assert_eq!(runs.get(), 1);
    assert_eq!(stage.current(), PreparationStage::Arguments);
}

#[test]
fn an_audio_only_copy_runs_no_probe_and_writes_no_graph_file() {
    // ADR 048: the copy of the audio alone has no graph, so it never asks `ffmpeg` how to read
    // one (ADR 055).
    let directory = TestDirectory::new();
    let prepared = prepare_audio_mode_with(
        &directory,
        ExportStreams::AudioOnly,
        ExportAudioMode::Copy,
        frames_covering_10_to_15(),
        &PreparationStageCell::default(),
        &|_, _, _| unreachable!("a copy without a graph runs no probe"),
    )
    .unwrap();
    assert!(prepared.plan.copied_audio.is_some());
    let names: Vec<String> = fs::read_dir(prepared.work.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        !names.iter().any(|name| name.ends_with(".graph")),
        "{names:?}"
    );
}

#[test]
fn a_failed_probe_gives_its_code_at_the_graph_file_stage_and_keeps_no_reservation() {
    for (code, detail) in [
        (
            ExportErrorCode::GraphFileUnsupported,
            Some("Unrecognized option 'filter_complex_script'."),
        ),
        (ExportErrorCode::FfmpegSpawnFailed, Some("no such file")),
        (
            ExportErrorCode::FfmpegProcessFailed,
            Some("the graph file probe timed out after 10 s"),
        ),
        (ExportErrorCode::Canceled, None),
    ] {
        let directory = TestDirectory::new();
        let stage = PreparationStageCell::default();
        let error = prepare_audio_mode_with(
            &directory,
            ExportStreams::VideoAndAudio,
            ExportAudioMode::Encode,
            frames_covering_10_to_15(),
            &stage,
            &|_, _, _| {
                Err(GraphFileProbeError {
                    code,
                    detail: detail.map(str::to_owned),
                })
            },
        )
        .unwrap_err();
        assert_eq!(error.code, code);
        assert_eq!(error.detail.as_deref(), detail);
        assert_eq!(stage.current(), PreparationStage::GraphFile);
        // The reservation and the work directory went with the failure.
        let left: Vec<String> = fs::read_dir(&directory.path)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp-"))
            .collect();
        assert!(left.is_empty(), "{left:?}");
        let work: Vec<_> = fs::read_dir(app_cache::work_directory(&directory.path.join("cache")))
            .unwrap()
            .collect();
        assert!(work.is_empty());
    }
}

#[test]
fn a_failed_write_of_a_graph_file_gives_work_directory_unavailable() {
    // A write never creates the work directory (ADR 055). The probe removes it here, so the
    // write of the graph of the encoder fails.
    let directory = TestDirectory::new();
    let error = prepare_audio_mode_with(
        &directory,
        ExportStreams::VideoOnly,
        ExportAudioMode::Encode,
        frames_covering_10_to_15(),
        &PreparationStageCell::default(),
        &|_, work, _| {
            fs::remove_dir_all(work.path()).unwrap();
            Ok(GraphFileOption::Slash)
        },
    )
    .unwrap_err();
    assert_eq!(error.code, ExportErrorCode::WorkDirectoryUnavailable);
    assert!(error.detail.is_some());
}

#[test]
fn a_copy_with_video_runs_the_copy_process_beside_the_encoder() {
    let directory = TestDirectory::new();
    let prepared = prepare_copy(
        &directory,
        ExportStreams::VideoAndAudio,
        frames_covering_10_to_15(),
    )
    .unwrap();

    assert!(prepared.plan.copied_audio.is_some());
    assert_eq!(prepared.plan.audio, None);
    // The encoder reads NUT from its stdin and copies the audio of it.
    let encoder = &prepared.arguments;
    assert!(encoder
        .windows(4)
        .any(|four| four == ["-f", "nut", "-i", "pipe:0"]));
    assert_eq!(value_of(encoder, "-c:a"), "copy");
    assert_eq!(value_of(encoder, "-/filter_complex"), ENCODER_GRAPH_FILE);
    // The copy process cuts at the In and Out points and writes NUT to its stdout.
    let copy = prepared.audio_arguments.as_deref().unwrap();
    assert_eq!(value_of(copy, "-c:a"), "copy");
    assert_eq!(value_of(copy, "-to"), "15");
    assert_eq!(copy[copy.len() - 3..], ["-f", "nut", "pipe:1"]);
    assert!(!copy
        .iter()
        .any(|argument| argument.contains("filter_complex")));
}

#[test]
fn an_audio_only_copy_runs_one_command_without_a_graph_into_the_reservation() {
    let directory = TestDirectory::new();
    let prepared = prepare_copy(
        &directory,
        ExportStreams::AudioOnly,
        frames_covering_10_to_15(),
    )
    .unwrap();

    assert!(prepared.plan.copied_audio.is_some());
    assert_eq!(prepared.audio_arguments, None);
    let command = &prepared.arguments;
    assert!(!command
        .iter()
        .any(|argument| argument.contains("filter_complex")));
    assert_eq!(value_of(command, "-c:a"), "copy");
    assert_eq!(value_of(command, "-to"), "15");
    assert_eq!(value_of(command, "-f"), "mp4");
    assert_eq!(
        command.last().map(PathBuf::from),
        Some(prepared.pending.path().to_path_buf())
    );
}

#[test]
fn a_request_to_encode_encodes_where_a_copy_would_be_possible() {
    let directory = TestDirectory::new();
    let prepared = prepare_audio_mode(
        &directory,
        ExportStreams::VideoAndAudio,
        ExportAudioMode::Encode,
        frames_covering_10_to_15(),
    )
    .unwrap();

    assert_eq!(prepared.plan.copied_audio, None);
    assert_eq!(prepared.plan.audio_copy_refusal, None);
    assert!(prepared
        .arguments
        .windows(4)
        .any(|four| four == ["-f", "wav", "-i", "pipe:0"]));
    assert_eq!(value_of(&prepared.arguments, "-c:a"), "aac");
}

#[test]
fn a_copy_that_the_plan_refuses_prepares_the_encode() {
    // The read found no frame inside the segment, so the export encodes the audio in the
    // audio process of ADR 043, as without the request.
    let directory = TestDirectory::new();
    let prepared = prepare_copy(
        &directory,
        ExportStreams::VideoAndAudio,
        AudioFrames::default(),
    )
    .unwrap();

    assert_eq!(prepared.plan.copied_audio, None);
    assert_eq!(
        prepared.plan.audio_copy_refusal,
        Some(crate::ffmpeg::export::copy::CopyRefusal::NoFrames)
    );
    assert!(prepared.plan.audio.is_some());
    assert!(prepared
        .arguments
        .windows(4)
        .any(|four| four == ["-f", "wav", "-i", "pipe:0"]));
    let audio = prepared.audio_arguments.as_deref().unwrap();
    assert_eq!(value_of(audio, "-c:a"), "pcm_f32le");
}
