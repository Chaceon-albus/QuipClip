//! The fixtures that more than one topic uses, or a test of another module. Each child module has
//! the tests of one topic, and the fixtures that only this topic needs.

use super::*;
use crate::ffmpeg::export::{
    AudioCut, OutputTiming, PlannedSegment, PlannedVideo, MAX_EXPORT_INPUTS,
};
use crate::ffmpeg::ExecutableOrigin;
#[cfg(unix)]
use crate::flv::test_support::{changed_recording, Config, Place, MONO_44K, STEREO_48K};
use crate::settings::{
    AudioChannels, AudioSampleRateSetting, Container, FrameRateSetting, Quality, QualityKind,
    ResolutionSetting,
};
use crate::time::{FrameCount, TickCount};
use std::cell::{Cell, RefCell};
use std::fs;

mod audio_gaps;
pub(in crate::commands) mod audio_source;
mod changed_audio;
mod changed_colors;
pub(in crate::commands) mod changed_size;
mod chosen_audio_stream;
mod first_audio_frame;
mod first_audio_packet;
mod flv_inputs;
mod front_graphs;
mod job;
mod old_ffmpeg;
mod preparation;
mod prepared_commands;
mod real_audio_exports;
mod real_exports;
mod runs;
mod several_sources;
mod wire;

fn sample_snapshot(frame: Option<u64>) -> ProgressSnapshot {
    ProgressSnapshot {
        frame,
        dup_frames: None,
        drop_frames: None,
        fps: Rational::new(30, 1),
        speed: Rational::new(2, 1),
        total_size: Some(4096),
        done: false,
    }
}

pub(crate) fn sample_preset(id: &str) -> Preset {
    Preset {
        id: id.to_owned(),
        name: "Test preset".to_owned(),
        container: Container::Mp4,
        default_streams: ExportStreams::VideoAndAudio,
        video_encoder: "libx264".to_owned(),
        audio_encoder: "aac".to_owned(),
        audio_bitrate: None,
        audio_sample_rate: AudioSampleRateSetting::Fixed(48_000),
        audio_channels: AudioChannels::Stereo,
        audio_gain_tenths_db: 0,
        adjust_audio_gain_by_default: false,
        quality: Quality {
            kind: QualityKind::Crf,
            value: 20,
        },
        resolution: ResolutionSetting::Source,
        frame_rate: FrameRateSetting::Source,
        pixel_format: "yuv420p".to_owned(),
        video_options: vec![],
        audio_options: vec![],
    }
}

pub(crate) fn sample_probe() -> MediaProbe {
    MediaProbe {
        format_names: vec!["mov".to_owned(), "mp4".to_owned()],
        format_long_name: Some("QuickTime / MOV".to_owned()),
        format_start_time: None,
        format_end_time: None,
        audio_only: false,
        video_codec: "h264".to_owned(),
        video_profile: Some("High".to_owned()),
        pixel_format: Some("yuv420p".to_owned()),
        bit_depth: Some(8),
        width: 1920,
        height: 1080,
        video_stream_index: 0,
        video_time_base: Rational::new(1, 90_000).unwrap(),
        video_start_pts: Some(Pts::new(0)),
        video_duration_ticks: Some(TickCount::new(900_000).unwrap()),
        approximate_duration_seconds: Some(10.0),
        avg_frame_rate: Some(Rational::new(30, 1).unwrap()),
        r_frame_rate: Some(Rational::new(30, 1).unwrap()),
        reported_frame_count: Some(FrameCount::new(300).unwrap()),
        sample_aspect_ratio: None,
        rotation: 0,
        has_display_matrix: false,
        video_end_pts: None,
        audio: None,
        audio_streams: Vec::new(),
        audio_stream_probes: Vec::new(),
    }
}

/// A read of the first audio packet that fails, so the values of the re-probe stand.
pub(crate) fn first_packet_unread(
    _: &Path,
    _: &Path,
    _: u32,
    _: &AtomicBool,
) -> Result<Option<FirstAudioPacket>, ProbeError> {
    Err(ProbeError::ProcessFailed {
        code: Some(1),
        stderr: Vec::new(),
    })
}

/// A read of the first audio packet that reaches the end of the file without a packet of
/// the stream: the stream holds no audio.
fn no_first_packet(
    _: &Path,
    _: &Path,
    _: u32,
    _: &AtomicBool,
) -> Result<Option<FirstAudioPacket>, ProbeError> {
    Ok(None)
}

/// A read of the gaps inside the audio stream that finds none.
pub(crate) fn no_audio_gaps(
    _: &Path,
    _: &Path,
    _: &AudioGapRead<'_>,
    _: &AtomicBool,
) -> Result<AudioFrames, ProbeError> {
    Ok(AudioFrames::default())
}

/// The option probe of ADR 055 on FFmpeg 7.0 and later: `-/filter_complex`.
pub(crate) fn slash_graph_file(
    _: &Path,
    _: &WorkDirectory,
    _: &AtomicBool,
) -> Result<GraphFileOption, GraphFileProbeError> {
    Ok(GraphFileOption::Slash)
}

/// A probe of the graphs in front that a test expects never to run, because no command needs
/// such a graph (ADR 098).
pub(crate) fn no_front_graphs(
    _: &Path,
    _: GraphFileOption,
    _: &WorkDirectory,
    _: &AtomicBool,
) -> Result<FrontGraphSupport, GraphFileProbeError> {
    panic!("this job must not ask for graphs in front of its inputs")
}

/// The answer of the probe of ADR 102 for an `ffmpeg` without a fault.
fn no_fault(
    _: Fault,
    _: &Path,
    _: &WorkDirectory,
    _: &AtomicBool,
) -> Result<bool, GraphFileProbeError> {
    Ok(false)
}

/// A read of the sample rate that a test expects never to run.
pub(crate) fn sample_rate_not_read(
    _: &Path,
    _: &Path,
    _: u64,
    _: u32,
    _: &AtomicBool,
) -> Result<Option<u32>, ProbeError> {
    unreachable!("the re-probe reported a sample rate, or no packet gave a position")
}

fn sample_plan() -> ExportPlan {
    ExportPlan {
        sources: vec![crate::ffmpeg::export::PlannedSource {
            path: PathBuf::from("/media/source.mp4"),
            video_stream_index: 0,
            video_lead_ticks: 22_500,
            fit: None,
            audio: None,
            flv_input: None,
        }],
        video: Some(PlannedVideo {
            timing: OutputTiming::ConstantFrameRate(Rational::new(30, 1).unwrap()),
            canvas: None,
            encoder: "libx264".to_owned(),
            quality: Quality {
                kind: QualityKind::Crf,
                value: 20,
            },
            pixel_format: "yuv420p".to_owned(),
            options: vec![],
            expected_frames: Some(30),
        }),
        audio: None,
        segments: vec![PlannedSegment {
            source: 0,
            in_pts: Pts::new(0),
            out_pts: Pts::new(90_000),
            seek_seconds: None,
            audio_in_tick: None,
            audio_out_tick: None,
            frames: Some(30),
            rounds_end_up: false,
            keeps_graph: false,
            audio_cuts: vec![],
        }],
        container: Container::Mp4,
        total_duration: Rational::new(1, 1).unwrap(),
        copied_audio: None,
        audio_copy_refusal: None,
        kept_silence_waits: false,
    }
}

pub(crate) struct TestDirectory {
    pub(crate) path: PathBuf,
}

impl TestDirectory {
    pub(crate) fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "quipclip-export-command-{}-{}",
            std::process::id(),
            next_run_id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// The ffmpeg and the ffprobe of this machine, or `None`, in which case the test does
/// nothing.
pub(crate) fn real_tools() -> Option<(PathBuf, PathBuf)> {
    let mut directories: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    directories.push(PathBuf::from("/opt/homebrew/bin"));
    directories.push(PathBuf::from("/usr/local/bin"));
    let suffix = if cfg!(windows) { ".exe" } else { "" };
    directories.into_iter().find_map(|directory| {
        let ffmpeg = directory.join(format!("ffmpeg{suffix}"));
        let ffprobe = directory.join(format!("ffprobe{suffix}"));
        (ffmpeg.is_file() && ffprobe.is_file()).then_some((ffmpeg, ffprobe))
    })
}

/// Write an FLV of 4 s of H.264 at `size`, with a keyframe each second, and AAC at `rate`,
/// made by ffmpeg.
pub(crate) fn write_real_flv(ffmpeg: &Path, path: &Path, size: &str, rate: u32) {
    write_real_flv_of(ffmpeg, path, size, rate, 4);
}

/// [`write_real_flv`] of `seconds` seconds.
fn write_real_flv_of(ffmpeg: &Path, path: &Path, size: &str, rate: u32, seconds: u32) {
    let status = crate::procutil::command_without_console(ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
        ])
        .arg(format!("testsrc2=size={size}:rate=30"))
        .args(["-f", "lavfi", "-i"])
        .arg(format!("sine=frequency=440:sample_rate={rate}"))
        .args(["-t", &seconds.to_string()])
        .args([
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-g",
            "30",
            "-c:a",
            "aac",
            "-f",
            "flv",
        ])
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
}

/// An ffprobe for the checks of the slices of a recording with [`recording_probe`]. It records
/// the arguments of each run. Each slice passes both checks, but a run whose number `answers`
/// names executes its shell commands instead.
#[cfg(unix)]
struct FakeProbe {
    path: PathBuf,
}

#[cfg(unix)]
impl FakeProbe {
    /// The answer of a slice that does not decode.
    const NO_PICTURE: &'static str = "echo 0,video; echo 1,audio,48000";

    fn new(directory: &Path, answers: &[(usize, &str)]) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let path = directory.join("ffprobe");
        let own: String = answers
            .iter()
            .map(|(run, commands)| format!("{run}) {commands}; exit;;\n"))
            .collect();
        let audio: String = [
            "2.008", "2.029", "2.051", "2.072", "2.093", "2.115", "2.136", "2.157",
        ]
        .iter()
        .map(|time| format!("echo audio,1,{time},1024; "))
        .collect();
        let script = format!(
            "#!/bin/sh\n\
                 echo \"$*\" >> \"$0.runs\"\n\
                 case $(($(wc -l < \"$0.runs\"))) in\n{own}esac\n\
                 case \"$*\" in\n\
                 *nb_samples*) echo video,0,2.000,1920,1080; {audio}echo 0,video; echo 1,audio,48000;;\n\
                 *) echo 0,video; echo 1,audio;;\n\
                 esac\n"
        );
        fs::write(&path, script).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        Self { path }
    }

    /// What each run asked: `both` streams of the first check, the `picture` alone, or the
    /// `streams`, with the start of the slice and the name of its head.
    fn runs(&self) -> Vec<(&'static str, u64, String)> {
        let runs = fs::read_to_string(self.path.with_file_name("ffprobe.runs"));
        let of_line = |line: &str| {
            let kind = if line.contains("-select_streams") {
                "picture"
            } else if line.contains("nb_samples") {
                "both"
            } else {
                "streams"
            };
            let (head, slice) = line.split_once("|subfile,,start,").unwrap();
            let head = head.rsplit('/').next().unwrap().to_owned();
            (
                kind,
                slice.split(',').next().unwrap().parse().unwrap(),
                head,
            )
        };
        runs.unwrap_or_default().lines().map(of_line).collect()
    }

    /// The question and the start of each run.
    fn questions(&self) -> Vec<(&'static str, u64)> {
        let runs = self.runs().into_iter();
        runs.map(|(kind, start, _)| (kind, start)).collect()
    }
}

/// A request for `source` that expects `expected` as the revision of the source.
fn request_expecting(
    source: &Path,
    expected: Option<ExpectedSourceRevisionWire>,
) -> ExportRequestWire {
    ExportRequestWire {
        sources: vec![ExportSourceWire {
            id: "source".to_owned(),
            path: source.to_string_lossy().into_owned(),
            expected_revision: expected,
            audio_stream: None,
            audio_only: false,
        }],
        pieces: vec![piece("source", 0, 90_000)],
        segment_count: 1,
        output_path: source
            .with_file_name("out.mp4")
            .to_string_lossy()
            .into_owned(),
        preset: sample_preset("active"),
        streams: ExportStreams::VideoAndAudio,
        audio_mode: ExportAudioMode::Encode,
        new_batch: false,
        adjusted_audio_gain_tenths_db: None,
        create_only: false,
    }
}

/// A piece of the source `source_id` from `in_pts` to `out_pts`.
fn piece(source_id: &str, in_pts: i64, out_pts: i64) -> ExportPieceWire {
    ExportPieceWire {
        source_id: source_id.to_owned(),
        in_pts: Pts::new(in_pts),
        out_pts: Pts::new(out_pts),
    }
}

/// The revision of `path` as the import reports it.
pub(crate) fn revision_of(path: &Path) -> ExpectedSourceRevisionWire {
    let media = crate::commands::media::validate_media(&path.to_string_lossy()).unwrap();
    ExpectedSourceRevisionWire {
        size: media.size,
        mtime: media.mtime,
    }
}

// -- the stream choice: preparation ---------------------------------------------------

/// The sample probe with a 48000 Hz stereo audio stream at index 1.
fn sample_probe_with_audio() -> MediaProbe {
    MediaProbe {
        audio: Some(crate::ffmpeg::AudioProbe {
            index: 1,
            codec: Some("aac".to_owned()),
            sample_rate: Some(48_000),
            channels: Some(2),
            start_time: None,
            duration: None,
            tagged_end: None,
            channel_layout: None,
            reported_packets: None,
            holds_no_packets: false,
            time_base: None,
        }),
        ..sample_probe()
    }
}

/// Prepare an export of a real source file with the given stream choice and probe, against
/// injected discovery and settings.
fn prepare_streams(
    directory: &TestDirectory,
    streams: ExportStreams,
    probe: MediaProbe,
) -> Result<PreparedExport, ExportCommandError> {
    prepare_reading_first_packet(
        directory,
        streams,
        probe,
        &[(0, 1)],
        &AtomicBool::new(false),
        first_packet_unread,
    )
}

/// [`prepare_streams`] over `segments`, in whole seconds of the sample probe's video, under
/// `cancel`, with the read of the first audio packet injected and no read of the sample rate.
fn prepare_reading_first_packet(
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
) -> Result<PreparedExport, ExportCommandError> {
    prepare_reading_audio(
        directory,
        streams,
        probe,
        segments,
        cancel,
        first_audio_packet,
        sample_rate_not_read,
    )
}

/// [`prepare_reading_first_packet`] with the read of the sample rate injected too.
fn prepare_reading_audio(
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
    audio_sample_rate_at: impl FnMut(
        &Path,
        &Path,
        u64,
        u32,
        &AtomicBool,
    ) -> Result<Option<u32>, ProbeError>,
) -> Result<PreparedExport, ExportCommandError> {
    prepare_reading_audio_and_gaps(
        directory,
        streams,
        probe,
        segments,
        cancel,
        first_audio_packet,
        audio_sample_rate_at,
        no_audio_gaps,
    )
}

/// [`prepare_reading_audio`] with the read of the gaps injected too.
fn prepare_reading_audio_and_gaps(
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
    audio_sample_rate_at: impl FnMut(
        &Path,
        &Path,
        u64,
        u32,
        &AtomicBool,
    ) -> Result<Option<u32>, ProbeError>,
    audio_gaps: impl FnMut(
        &Path,
        &Path,
        &AudioGapRead<'_>,
        &AtomicBool,
    ) -> Result<AudioFrames, ProbeError>,
) -> Result<PreparedExport, ExportCommandError> {
    let source = directory.path.join("source.mp4");
    fs::write(&source, b"media").unwrap();
    let request = ExportRequestWire {
        sources: vec![ExportSourceWire {
            id: "source".to_owned(),
            path: source.to_string_lossy().into_owned(),
            expected_revision: None,
            audio_stream: None,
            audio_only: false,
        }],
        pieces: segments
            .iter()
            .map(|(in_seconds, out_seconds)| ExportPieceWire {
                source_id: "source".to_owned(),
                in_pts: Pts::new(in_seconds * 90_000),
                out_pts: Pts::new(out_seconds * 90_000),
            })
            .collect(),
        segment_count: 1,
        output_path: directory
            .path
            .join("out.m4a")
            .to_string_lossy()
            .into_owned(),
        preset: sample_preset("active"),
        streams,
        audio_mode: ExportAudioMode::Encode,
        new_batch: false,
        adjusted_audio_gain_tenths_db: None,
        create_only: false,
    };
    prepare_export_with(
        PrepareRequest {
            request: &request,
            app_data_directory: &directory.path,
            cache_directory: &directory.path.join("cache"),
            cancel,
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
        {
            let mut probe = Some(probe);
            move |_, _, _| Ok(probe.take().expect("one source is probed once"))
        },
        first_audio_packet,
        audio_sample_rate_at,
        audio_gaps,
    )
}

/// The temporary files left in `directory`.
fn leftover_reservations(directory: &TestDirectory) -> usize {
    fs::read_dir(&directory.path)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
        .count()
}

// -- the first audio packet --------------------------------------------------------------

/// The sample probe as the re-probe reads a Matroska source of 120 s whose audio starts
/// after its first 5 s: the start and the length of the container, and the tag of the track
/// (ADR 014 measurement 24).
pub(crate) fn sample_probe_with_a_missed_audio_start() -> MediaProbe {
    let mut probe = MediaProbe {
        video_duration_ticks: Some(TickCount::new(120 * 90_000).unwrap()),
        approximate_duration_seconds: Some(120.0),
        ..sample_probe_with_audio()
    };
    let audio = probe.audio.as_mut().unwrap();
    audio.start_time = Some(Rational::new(0, 1).unwrap());
    audio.duration = Some(Rational::new(120, 1).unwrap());
    audio.tagged_end = Some(Rational::new(120, 1).unwrap());
    probe
}

/// The first packet of an MPEG-TS audio stream with the PID 0x101, at `seconds`.
fn packet_at(seconds: i64) -> FirstAudioPacket {
    FirstAudioPacket {
        time: Rational::new(seconds, 1),
        position: Some(141_608_932),
        stream_id: Some(0x101),
    }
}

/// The graph of the audio process of a prepared export, as preparation wrote it into the work
/// directory (ADR 055). The command names the file.
fn audio_graph_of(prepared: &PreparedExport) -> String {
    let audio = prepared
        .audio_arguments
        .as_ref()
        .expect("the export has an audio process");
    assert!(audio
        .windows(2)
        .any(|pair| pair == ["-/filter_complex", AUDIO_GRAPH_FILE]));
    fs::read_to_string(prepared.work.file_path(AUDIO_GRAPH_FILE)).unwrap()
}

/// The graph of the encoder of a prepared export, as preparation wrote it into the work
/// directory (ADR 055). The command names the file.
fn graph_of(prepared: &PreparedExport) -> String {
    assert!(prepared
        .arguments
        .windows(2)
        .any(|pair| pair == ["-/filter_complex", ENCODER_GRAPH_FILE]));
    fs::read_to_string(prepared.work.file_path(ENCODER_GRAPH_FILE)).unwrap()
}

/// The re-probe of a Matroska source of 120 s whose audio track holds no packets, as FFmpeg
/// 9.0.2 wrote it: the start and the length of the container, and a `DURATION` tag of
/// `00:00:00.000000000` (ADR 014 measurement 26).
fn sample_probe_with_an_empty_audio_track() -> MediaProbe {
    let mut probe = sample_probe_with_a_missed_audio_start();
    probe.audio.as_mut().unwrap().tagged_end = Some(Rational::new(0, 1).unwrap());
    probe
}

// -- the stream choice: the success check of an export without video -------------------

/// A one-second plan that writes 48000 Hz audio and no video.
fn sample_audio_plan() -> ExportPlan {
    let mut plan = sample_plan();
    plan.video = None;
    plan.audio = Some(crate::ffmpeg::export::PlannedAudio {
        output_sample_rate: 48_000,
        output_channels: AudioChannels::Stereo,
        output_layout: Some("stereo".to_owned()),
        channel_count: Some(2),
        absent_layout: "stereo".to_owned(),
        encoder: "aac".to_owned(),
        bitrate: None,
        options: vec![],
        gain_tenths_db: 0,
        // The source audio covers the whole segment.
        expected_duration: Rational::new(1, 1).unwrap(),
    });
    plan.sources[0].audio = Some(crate::ffmpeg::export::SourceAudio {
        stream_index: 1,
        sample_rate: 48_000,
        silence_layout: None,
        front: None,
        drops_calculated_times: false,
    });
    plan.segments[0].audio_in_tick = Some(0);
    plan.segments[0].audio_out_tick = Some(48_000);
    plan
}

// -- the progress of the check of the audio (ADR 097) ----------------------------------------

/// Limits that send each new value of the check of the audio at the next poll.
pub(in crate::commands) fn each_report() -> PreparationLimits {
    PreparationLimits {
        timeout: Duration::from_secs(60),
        grace: Duration::from_secs(30),
        poll: Duration::from_millis(1),
        report_delay: Duration::ZERO,
        report_interval: Duration::ZERO,
    }
}

/// Start the check of one source with one range of 10 s.
fn check_of_ten_seconds(stage: &PreparationStageCell) -> SourceCheck {
    let check = AudioCheck::new([Some(CheckedRanges {
        ranges: &[(None, Rational::new(10, 1).unwrap())],
        container_start: Rational::new(0, 1).unwrap(),
    })]);
    stage.start_check(Arc::clone(&check));
    check.source(0)
}

/// Wait until the watching thread read the value that the check in `stage` has at this call. A
/// value that the check gets later does not change the report of that look.
///
/// This waits for two looks, because the first one can have read its value before this call.
fn wait_for_a_look(stage: &PreparationStageCell) {
    let second = stage.looks.load(Ordering::SeqCst) + 2;
    let deadline = Instant::now() + Duration::from_secs(10);
    while stage.looks.load(Ordering::SeqCst) < second {
        assert!(
            Instant::now() < deadline,
            "the watching thread did not look at the check of the audio for 10 s"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// A preparation whose check reads 4 s of 10 s, and then ends. With [`each_report`], its reports
/// are 0 s, 4 s and 10 s.
pub(in crate::commands) fn check_in_two_steps(
    _: &AtomicBool,
    stage: &PreparationStageCell,
) -> Result<(), ExportCommandError> {
    let check = check_of_ten_seconds(stage);
    wait_for_a_look(stage);
    check.read_to(4);
    wait_for_a_look(stage);
    check.end();
    Ok(())
}

/// A preparation whose check starts and goes on when the stop flag comes.
pub(in crate::commands) fn check_until_stopped(
    stop: &AtomicBool,
    stage: &PreparationStageCell,
) -> Result<(), ExportCommandError> {
    let check = check_of_ten_seconds(stage);
    let stopped = hang(stop);
    check.read_to(4);
    std::thread::sleep(Duration::from_millis(20));
    check.end();
    stopped
}

/// Wait for the stop flag, as a step that hangs until the watchdog ends it.
fn hang(stop: &AtomicBool) -> Result<(), ExportCommandError> {
    while !stop.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(1));
    }
    Err(ExportCommandError::new(ExportErrorCode::Canceled))
}

/// An audio-only run, ready for [`run_export_with`], and the reserved path it writes.
fn prepared_audio_run(destination: &Path) -> (PreparedExport, PathBuf) {
    let pending = PendingOutput::reserve(destination).unwrap();
    let reserved = pending.path().to_path_buf();
    let prepared = PreparedExport {
        preset_id: "active".to_owned(),
        streams: ExportStreams::AudioOnly,
        segment_count: 1,
        plan: sample_audio_plan(),
        ffmpeg: PathBuf::from("/usr/bin/ffmpeg"),
        ffprobe: PathBuf::from("/usr/bin/ffprobe"),
        arguments: vec![],
        audio_arguments: None,
        pending,
        work: WorkDirectory::create(
            &destination.parent().unwrap().join("cache"),
            EXPORT_WORK_DIRECTORY,
        )
        .unwrap(),
    };
    (prepared, reserved)
}

// -- the copy of the audio: the commands of a request that asks for it (ADR 048) -------

/// What the read of the frames finds when the audio covers the segment from 10 s to 15 s.
fn frames_covering_10_to_15() -> AudioFrames {
    let front = vec![ffmpeg::AudioGap {
        from: None,
        to: Rational::from_decimal_str("9.99").unwrap(),
    }];
    AudioFrames {
        gaps: front.clone(),
        fine_gaps: front,
        end: Rational::from_decimal_str("15.01"),
        longest_frame: Rational::new(1024, 48_000),
        formats: Vec::new(),
    }
}

/// `prepare_copy` with the audio mode `audio_mode`.
fn prepare_audio_mode(
    directory: &TestDirectory,
    streams: ExportStreams,
    audio_mode: ExportAudioMode,
    frames: AudioFrames,
) -> Result<PreparedExport, ExportCommandError> {
    prepare_audio_mode_with(
        directory,
        streams,
        audio_mode,
        frames,
        &PreparationStageCell::default(),
        &slash_graph_file,
    )
}

/// [`prepare_audio_mode`] with the stage cell and the option probe of ADR 055 supplied.
fn prepare_audio_mode_with(
    directory: &TestDirectory,
    streams: ExportStreams,
    audio_mode: ExportAudioMode,
    frames: AudioFrames,
    stage: &PreparationStageCell,
    graph_file: &GraphFileProbe<'_>,
) -> Result<PreparedExport, ExportCommandError> {
    let source = directory.path.join("source.mp4");
    fs::write(&source, b"media").unwrap();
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
            in_pts: Pts::new(10 * 90_000),
            out_pts: Pts::new(15 * 90_000),
        }],
        segment_count: 1,
        output_path: directory
            .path
            .join("out.mp4")
            .to_string_lossy()
            .into_owned(),
        preset: sample_preset("active"),
        streams,
        audio_mode,
        new_batch: false,
        adjusted_audio_gain_tenths_db: None,
        create_only: false,
    };
    prepare_export_with(
        PrepareRequest {
            request: &request,
            app_data_directory: &directory.path,
            cache_directory: &directory.path.join("cache"),
            cancel: &AtomicBool::new(false),
            preview_windows: &PreviewWindows::default(),
            stage,
            graph_file,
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
        move |_, _, _, _| Ok(frames.clone()),
    )
}

/// The bytes of the graph file `name` of a prepared export, after a check that a graph file
/// holds ASCII with no byte order mark and no line end (ADR 055).
fn graph_file_bytes(prepared: &PreparedExport, name: &str) -> Vec<u8> {
    let bytes = fs::read(prepared.work.file_path(name)).unwrap();
    assert!(bytes.is_ascii(), "{name}");
    assert!(!bytes.starts_with(b"\xEF\xBB\xBF"), "{name}");
    assert!(!bytes.ends_with(b"\n") && !bytes.ends_with(b"\r"), "{name}");
    bytes
}

/// `real_copy` with a preset of `container`.
fn real_copy_in(
    ffmpeg: &Path,
    ffprobe: &Path,
    directory: &TestDirectory,
    source: &Path,
    streams: ExportStreams,
    output: &Path,
    container: Container,
) -> (String, usize) {
    real_copy_choosing(
        ffmpeg, ffprobe, directory, source, streams, output, container, None,
    )
}

/// [`real_copy_in`] with the audio stream `audio_stream` that the user chose (ADR 070).
fn real_copy_choosing(
    ffmpeg: &Path,
    ffprobe: &Path,
    directory: &TestDirectory,
    source: &Path,
    streams: ExportStreams,
    output: &Path,
    container: Container,
    audio_stream: Option<AudioStreamWire>,
) -> (String, usize) {
    let probe = ffmpeg::probe_media(ffprobe, source).unwrap();
    let tb = probe.video_time_base;
    let at = |millis: i64| Pts::new(millis * tb.den() / (1_000 * tb.num()));
    // An encode would write AC-3, so AAC in the output can only be the copy.
    let mut preset = sample_preset("active");
    preset.container = container;
    preset.audio_encoder = "ac3".to_owned();
    preset.quality = Quality {
        kind: QualityKind::Crf,
        value: 30,
    };
    let request = ExportRequestWire {
        sources: vec![ExportSourceWire {
            id: "source".to_owned(),
            path: source.to_string_lossy().into_owned(),
            expected_revision: None,
            audio_stream,
            audio_only: probe.audio_only,
        }],
        pieces: vec![ExportPieceWire {
            source_id: "source".to_owned(),
            in_pts: at(1_000),
            out_pts: at(2_500),
        }],
        segment_count: 1,
        output_path: output.to_string_lossy().into_owned(),
        preset,
        streams,
        audio_mode: ExportAudioMode::Copy,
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
            graph_file: &slash_graph_file,
            front_graph: &no_front_graphs,
            fault: &no_fault,
        },
        |_| {
            Ok(FfmpegPaths {
                ffmpeg: ffmpeg.to_path_buf(),
                ffprobe: ffprobe.to_path_buf(),
                origin: ExecutableOrigin::Path,
            })
        },
        ffmpeg::probe_media_until_canceled,
        ffmpeg::probe_first_audio_packet,
        ffmpeg::probe_audio_sample_rate_at,
        ffmpeg::probe_audio_gaps,
    )
    .unwrap();
    assert_eq!(prepared.plan.audio_copy_refusal, None, "{streams:?}");
    assert!(prepared.plan.copied_audio.is_some());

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

    let answer = crate::procutil::command_without_console(ffprobe)
        .args([
            "-v",
            "error",
            "-select_streams",
            "a",
            "-show_entries",
            "stream=codec_name:packet=size",
            "-of",
            "csv=p=0",
        ])
        .arg(output)
        .output()
        .unwrap();
    // One line for the stream, its codec, and one line for each packet, its size. A packet
    // with side data ends its line with an empty field.
    let text = String::from_utf8(answer.stdout).unwrap();
    let fields: Vec<&str> = text
        .lines()
        .map(|line| line.trim().trim_end_matches(','))
        .filter(|line| !line.is_empty())
        .collect();
    let packets = fields
        .iter()
        .filter(|field| field.parse::<u64>().is_ok())
        .count();
    let codec = fields
        .iter()
        .find(|field| field.parse::<u64>().is_err())
        .copied()
        .unwrap_or_default()
        .to_owned();
    (codec, packets)
}

// -- several sources with real ffmpeg (ADR 053) ------------------------------------------

/// Write the media file `path` with ffmpeg from `arguments`, which name the inputs, the
/// encoders and the muxer.
fn write_fixture(ffmpeg: &Path, path: &Path, arguments: &[&str]) {
    let status = crate::procutil::command_without_console(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(arguments)
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success(), "{path:?}");
}

/// The request of `real_export_of_pieces`.
fn real_request(
    ffprobe: &Path,
    sources: &[&Path],
    pieces: &[(usize, i64, i64)],
    preset: Preset,
    streams: ExportStreams,
    output: &Path,
) -> ExportRequestWire {
    let at = |source: usize, millis: i64| {
        let probe = ffmpeg::probe_media(ffprobe, sources[source]).unwrap();
        let tb = probe.video_time_base;
        let ticks = Rational::new(millis, 1000)
            .and_then(|seconds| seconds.div(tb))
            .unwrap();
        assert_eq!(ticks.den(), 1, "{millis} ms is a whole number of ticks");
        Pts::new(ticks.num())
    };
    ExportRequestWire {
        sources: sources
            .iter()
            .enumerate()
            .map(|(index, path)| ExportSourceWire {
                id: format!("source-{index}"),
                path: path.to_string_lossy().into_owned(),
                expected_revision: None,
                audio_stream: None,
                audio_only: false,
            })
            .collect(),
        pieces: pieces
            .iter()
            .map(|(source, from, to)| ExportPieceWire {
                source_id: format!("source-{source}"),
                in_pts: at(*source, *from),
                out_pts: at(*source, *to),
            })
            .collect(),
        segment_count: 1,
        output_path: output.to_string_lossy().into_owned(),
        preset,
        streams,
        audio_mode: ExportAudioMode::Encode,
        new_batch: false,
        adjusted_audio_gain_tenths_db: None,
        create_only: false,
    }
}

/// Prepare `request` with the installed ffprobe.
fn real_preparation(
    tools: &(PathBuf, PathBuf),
    directory: &TestDirectory,
    request: &ExportRequestWire,
    stage: &PreparationStageCell,
) -> PreparedExport {
    try_real_preparation(tools, directory, request, stage, &has_fault).unwrap()
}

/// [`real_preparation`] with the failure of the preparation, and with the probe of ADR 102.
fn try_real_preparation(
    tools: &(PathBuf, PathBuf),
    directory: &TestDirectory,
    request: &ExportRequestWire,
    stage: &PreparationStageCell,
    fault: &FaultProbe<'_>,
) -> Result<PreparedExport, ExportCommandError> {
    prepare_export_with(
        PrepareRequest {
            request,
            app_data_directory: &directory.path.join("app"),
            cache_directory: &directory.path.join("cache"),
            cancel: &AtomicBool::new(false),
            preview_windows: &PreviewWindows::default(),
            stage,
            graph_file: &probe_graph_file_option,
            front_graph: &probe_front_graphs,
            fault,
        },
        |_| Ok(real_executables(tools)),
        ffmpeg::probe_media_until_canceled,
        ffmpeg::probe_first_audio_packet,
        ffmpeg::probe_audio_sample_rate_at,
        ffmpeg::probe_audio_gaps,
    )
}

fn real_executables(tools: &(PathBuf, PathBuf)) -> FfmpegPaths {
    FfmpegPaths {
        ffmpeg: tools.0.clone(),
        ffprobe: tools.1.clone(),
        origin: ExecutableOrigin::Path,
    }
}

/// One FLV with the tags of `parts`, each of which is the bytes of an FLV.
fn joined_flv(parts: impl Iterator<Item = Vec<u8>>) -> Vec<u8> {
    let mut joined = b"FLV\x01\x05\0\0\0\x09\0\0\0\0".to_vec();
    for (index, bytes) in parts.enumerate() {
        let mut at = 13;
        while at + 11 <= bytes.len() {
            let size = u32::from_be_bytes([0, bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
            let end = at + 11 + size as usize + 4;
            // The script tag describes one part, so only the first one stays.
            if bytes[at] != 18 || index == 0 {
                joined.extend_from_slice(&bytes[at..end]);
            }
            at = end;
        }
    }
    joined
}

/// What ffprobe reads of the streams of a finished export.
#[derive(Debug, Default)]
struct OutputStreams {
    width: u32,
    height: u32,
    frame_rate: String,
    frames: u64,
    video_seconds: f64,
    audio_seconds: Option<f64>,
    sample_rate: Option<u32>,
    channels: Option<u32>,
}

/// Read the streams of `output` with ffprobe, counting the decoded video frames.
fn read_output_streams(ffprobe: &Path, output: &Path) -> OutputStreams {
    let answer = crate::procutil::command_without_console(ffprobe)
        .args([
            "-v",
            "error",
            "-count_frames",
            "-show_entries",
            "stream=codec_type,width,height,r_frame_rate,nb_read_frames,duration,\
                 sample_rate,channels",
            "-of",
            "json",
        ])
        .arg(output)
        .output()
        .unwrap();
    assert!(answer.status.success());
    let value: serde_json::Value = serde_json::from_slice(&answer.stdout).unwrap();
    let text = |stream: &serde_json::Value, key: &str| {
        stream[key].as_str().map(str::to_owned).unwrap_or_default()
    };
    let mut streams = OutputStreams::default();
    for stream in value["streams"].as_array().unwrap() {
        match stream["codec_type"].as_str() {
            Some("video") => {
                streams.width = u32::try_from(stream["width"].as_u64().unwrap()).unwrap();
                streams.height = u32::try_from(stream["height"].as_u64().unwrap()).unwrap();
                streams.frame_rate = text(stream, "r_frame_rate");
                streams.frames = text(stream, "nb_read_frames").parse().unwrap();
                streams.video_seconds = text(stream, "duration").parse().unwrap();
            }
            Some("audio") => {
                streams.audio_seconds = text(stream, "duration").parse().ok();
                streams.sample_rate = text(stream, "sample_rate").parse().ok();
                streams.channels = stream["channels"]
                    .as_u64()
                    .and_then(|count| u32::try_from(count).ok());
            }
            _ => {}
        }
    }
    streams
}

// -- several sources: the request and the preparation (ADR 053) --------------------------

/// A request of the sources `sources`, each an id and a path, and the pieces `pieces`, each
/// a source id and an interval in ticks of 1/90000.
fn request_of(sources: &[(&str, &Path)], pieces: &[(&str, i64, i64)]) -> ExportRequestWire {
    let output = sources
        .first()
        .map(|(_, path)| path.with_file_name("out.mp4"))
        .unwrap_or_else(|| PathBuf::from("/movies/out.mp4"));
    ExportRequestWire {
        sources: sources
            .iter()
            .map(|(id, path)| ExportSourceWire {
                id: (*id).to_owned(),
                path: path.to_string_lossy().into_owned(),
                expected_revision: None,
                audio_stream: None,
                audio_only: false,
            })
            .collect(),
        pieces: pieces
            .iter()
            .map(|(id, from, to)| piece(id, *from, *to))
            .collect(),
        segment_count: 1,
        output_path: output.to_string_lossy().into_owned(),
        preset: sample_preset("active"),
        streams: ExportStreams::VideoAndAudio,
        audio_mode: ExportAudioMode::Encode,
        new_batch: false,
        adjusted_audio_gain_tenths_db: None,
        create_only: false,
    }
}

/// The probe of `write_recording`.
fn recording_probe() -> MediaProbe {
    MediaProbe {
        format_names: vec!["flv".to_owned()],
        video_time_base: Rational::new(1, 1000).unwrap(),
        ..sample_probe_with_audio()
    }
}

// -- the audio stream that the user chose (ADR 070) ------------------------------------------

/// The full probe of an audio stream that starts at 0 and covers the 10 s of the sample probe.
fn stream_probe(
    index: u32,
    codec: &str,
    sample_rate: u32,
    channels: u32,
) -> crate::ffmpeg::AudioProbe {
    crate::ffmpeg::AudioProbe {
        index,
        codec: Some(codec.to_owned()),
        sample_rate: Some(sample_rate),
        channels: Some(channels),
        channel_layout: None,
        reported_packets: None,
        holds_no_packets: false,
        time_base: None,
        start_time: Some(Rational::new(0, 1).unwrap()),
        duration: Some(Rational::new(10, 1).unwrap()),
        tagged_end: None,
    }
}

/// The sample probe with two audio streams: the preferred stream 1, AAC at 48000 Hz in
/// stereo, and stream 2, AAC at 44100 Hz in mono.
pub(crate) fn sample_probe_with_two_audio_streams() -> MediaProbe {
    let preferred = stream_probe(1, "aac", 48_000, 2);
    let second = stream_probe(2, "aac", 44_100, 1);
    MediaProbe {
        audio: Some(preferred.clone()),
        audio_stream_probes: vec![preferred, second],
        ..sample_probe()
    }
}

/// The override of stream 2 of [`sample_probe_with_two_audio_streams`], with the facts that the
/// import recorded.
pub(crate) fn second_stream_override() -> AudioStreamWire {
    AudioStreamWire {
        index: 2,
        codec: Some("aac".to_owned()),
        sample_rate: Some(44_100),
        channels: Some(1),
    }
}

/// What the reads of preparation saw: the stream of each read of the first packet, and the
/// stream and the rate of each read of the gaps.
#[derive(Default)]
struct AudioReads {
    first_packets: RefCell<Vec<u32>>,
    gaps: RefCell<Vec<(u32, u32)>>,
}

/// One source with an export of 0 s to 1 s, which `adjust` can change, prepared against
/// `probe` with the reads of the audio recorded in `reads`. The read of the first packet
/// fails, so the values of the probe stand, unless `no_packet` says that it found none.
fn prepare_choosing(
    directory: &TestDirectory,
    probe: MediaProbe,
    reads: &AudioReads,
    no_packet: bool,
    adjust: impl FnOnce(&mut ExportRequestWire),
) -> Result<PreparedExport, ExportCommandError> {
    let source = directory.path.join("source.mp4");
    fs::write(&source, b"media").unwrap();
    let mut request = ExportRequestWire {
        sources: vec![ExportSourceWire {
            id: "source".to_owned(),
            path: source.to_string_lossy().into_owned(),
            expected_revision: None,
            audio_stream: Some(second_stream_override()),
            audio_only: false,
        }],
        pieces: vec![piece("source", 0, 90_000)],
        segment_count: 1,
        output_path: directory
            .path
            .join("out.mp4")
            .to_string_lossy()
            .into_owned(),
        preset: sample_preset("active"),
        streams: ExportStreams::VideoAndAudio,
        audio_mode: ExportAudioMode::Encode,
        new_batch: false,
        adjusted_audio_gain_tenths_db: None,
        create_only: false,
    };
    adjust(&mut request);
    prepare_export_with(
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
        move |_, _, _| Ok(probe.clone()),
        |_: &Path, _: &Path, index: u32, _: &AtomicBool| {
            reads.first_packets.borrow_mut().push(index);
            if no_packet {
                Ok(None)
            } else {
                Err(ProbeError::ProcessFailed {
                    code: Some(1),
                    stderr: Vec::new(),
                })
            }
        },
        sample_rate_not_read,
        |_: &Path, _: &Path, read: &AudioGapRead<'_>, _: &AtomicBool| {
            reads
                .gaps
                .borrow_mut()
                .push((read.stream_index, read.sample_rate));
            Ok(AudioFrames::default())
        },
    )
}

/// [`sample_probe_with_two_audio_streams`] of a file that ffprobe names FLV.
pub(crate) fn flv_probe_with_two_audio_streams() -> MediaProbe {
    MediaProbe {
        format_names: vec!["flv".to_owned()],
        format_long_name: Some("FLV (Flash Video)".to_owned()),
        ..sample_probe_with_two_audio_streams()
    }
}

/// Write a file of 3 s of 160x90 video with two audio streams: stream 1, the preferred one,
/// is silence at 48000 Hz in stereo, and stream 2 is a sine of 1 kHz with its peak at
/// -20 dBFS, at 22050 Hz in mono (ADR 070).
pub(crate) fn write_two_audio_streams(ffmpeg: &Path, path: &Path) {
    write_fixture(
        ffmpeg,
        path,
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x90:rate=25",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=48000:cl=stereo",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=1000:sample_rate=22050,volume=0.1",
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-map",
            "2:a",
            "-t",
            "3",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "flac",
            "-disposition:a:0",
            "default",
            "-disposition:a:1",
            "0",
        ],
    );
}
