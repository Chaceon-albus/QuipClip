//! Whole exports of one source with the installed FFmpeg that test its audio: the copy, the gain,
//! FLAC, and a source with a long title.

use super::*;

/// Run a real export of the segment from 1 s to 2.5 s of `source` that asks to copy the audio,
/// with `streams`, into `output`, and return the codec of its audio and its number of audio
/// packets.
fn real_copy(
    ffmpeg: &Path,
    ffprobe: &Path,
    directory: &TestDirectory,
    source: &Path,
    streams: ExportStreams,
    output: &Path,
) -> (String, usize) {
    real_copy_in(
        ffmpeg,
        ffprobe,
        directory,
        source,
        streams,
        output,
        Container::Mp4,
    )
}

#[test]
fn a_real_copy_of_one_segment_writes_the_aac_of_the_source() {
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let flv = directory.path.join("source.flv");
    write_real_flv(&ffmpeg, &flv, "160x90", 48_000);
    let mp4 = directory.path.join("source.mp4");
    let status = crate::procutil::command_without_console(&ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(&flv)
        .args(["-c", "copy", "-f", "mp4"])
        .arg(&mp4)
        .status()
        .unwrap();
    assert!(status.success());

    // The same audio in a file with no video (ADR 109).
    let m4a = directory.path.join("source.m4a");
    let status = crate::procutil::command_without_console(&ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(&mp4)
        .args(["-vn", "-c", "copy"])
        .arg(&m4a)
        .status()
        .unwrap();
    assert!(status.success());

    for source in [&mp4, &flv, &m4a] {
        for (streams, name) in [
            (ExportStreams::VideoAndAudio, "out.mp4"),
            (ExportStreams::AudioOnly, "out.m4a"),
        ] {
            if source == &m4a && streams.writes_video() {
                continue;
            }
            let output = directory.path.join(name);
            let (codec, packets) =
                real_copy(&ffmpeg, &ffprobe, &directory, source, streams, &output);
            // 1.5 s of 1024-sample AAC at 48000 Hz is 70.3 packets; each end can add or lose
            // one.
            assert_eq!(codec, "aac", "{source:?} {streams:?} {packets}");
            assert!(
                (69..=72).contains(&packets),
                "{source:?} {streams:?}: {packets} packets"
            );
        }
    }
}

#[test]
fn a_real_copy_with_video_keeps_a_long_title_of_the_audio_stream() {
    // ADR 048, as changed on 2026-11-23. The copy process sent the tags of the source stream
    // through the NUT pipe. The NUT demuxer of the encoder reads no tag value of 1024 bytes or
    // more: it wrote "get_str failed while decoding info header", and the output lost that tag
    // and each tag after it, while the export still succeeded. The encoder now takes the tags
    // of the copied stream from the source. The title comes from a metadata file, because a
    // command line on Windows holds at most 32,767 characters.
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let metadata = directory.path.join("title.txt");
    fs::write(
        &metadata,
        format!(";FFMETADATA1\n[STREAM]\ntitle={}\n", "x".repeat(32_700)),
    )
    .unwrap();
    let source = directory.path.join("source.mkv");
    let status = crate::procutil::command_without_console(&ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
        ])
        .arg("testsrc2=size=160x90:rate=30")
        .args(["-f", "lavfi", "-i"])
        .arg("sine=frequency=440:sample_rate=48000")
        .arg("-i")
        .arg(&metadata)
        .args([
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-map_metadata:s:a:0",
            "2:s:0",
            "-metadata:s:a:0",
            "language=jpn",
            // Matroska stores this tag after the title, so the test also sees the loss of the
            // tags that follow the long one.
            "-metadata:s:a:0",
            "comment=after the title",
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
        ])
        .arg(&source)
        .status()
        .unwrap();
    assert!(status.success());

    // The title, the language and the comment of the audio stream of `path`. Matroska writes
    // the comment as `COMMENT`, so the keys compare without case.
    let tags = |path: &Path| {
        let answer = crate::procutil::command_without_console(&ffprobe)
            .args([
                "-v",
                "error",
                "-select_streams",
                "a",
                "-show_entries",
                "stream_tags=title,language,comment",
                "-of",
                "default=noprint_wrappers=1",
            ])
            .arg(path)
            .output()
            .unwrap();
        let text = String::from_utf8(answer.stdout).unwrap();
        let value = |key: &str| {
            text.lines().find_map(|line| {
                let (name, value) = line.strip_prefix("TAG:")?.split_once('=')?;
                name.eq_ignore_ascii_case(key).then(|| value.to_owned())
            })
        };
        (value("title"), value("language"), value("comment"))
    };
    // The source holds the whole title, so the test exercises the long tag.
    let expected = (
        Some("x".repeat(32_700)),
        Some("jpn".to_owned()),
        Some("after the title".to_owned()),
    );
    assert_eq!(tags(&source), expected);

    let output = directory.path.join("out.mkv");
    let (codec, packets) = real_copy_in(
        &ffmpeg,
        &ffprobe,
        &directory,
        &source,
        ExportStreams::VideoAndAudio,
        &output,
        Container::Mkv,
    );
    assert_eq!(codec, "aac");
    assert!((69..=72).contains(&packets), "{packets} packets");
    let (title, language, comment) = tags(&output);
    assert_eq!(
        title.as_ref().map(String::len),
        Some(32_700),
        "the title of the audio stream"
    );
    assert_eq!((title, language, comment), expected);
}

/// Export `source` from 1.0 s to 2.5 s to `output` with the gain `tenths_db`, encoding FLAC
/// in Matroska so that the levels compare without a lossy step, and return the RMS level and
/// the peak level in dB and the number of samples of the output, as `astats` measures them.
fn real_gained_export(
    ffmpeg: &Path,
    ffprobe: &Path,
    directory: &TestDirectory,
    source: &Path,
    streams: ExportStreams,
    output: &Path,
    tenths_db: i32,
) -> (f64, f64, u64) {
    let mut preset = sample_preset("active");
    preset.container = Container::Mkv;
    preset.audio_encoder = "flac".to_owned();
    preset.audio_bitrate = None;
    preset.audio_gain_tenths_db = tenths_db;
    preset.quality = Quality {
        kind: QualityKind::Crf,
        value: 30,
    };
    real_export_with_preset(ffmpeg, ffprobe, directory, source, streams, output, preset);

    let answer = crate::procutil::command_without_console(ffmpeg)
        .args(["-hide_banner", "-nostdin", "-i"])
        .arg(output)
        .args([
            "-map",
            "0:a",
            "-af",
            "astats=measure_perchannel=none:measure_overall=RMS_level+Peak_level+Number_of_samples",
            "-f",
            "null",
            "-",
        ])
        .output()
        .unwrap();
    assert!(answer.status.success());
    let log = String::from_utf8_lossy(&answer.stderr).into_owned();
    let value = |name: &str| -> String {
        log.lines()
            .find_map(|line| line.split_once(&format!("{name}: ")).map(|(_, v)| v.trim()))
            .unwrap_or_else(|| panic!("astats wrote no {name}: {log}"))
            .to_owned()
    };
    (
        value("RMS level dB").parse().unwrap(),
        value("Peak level dB").parse().unwrap(),
        value("Number of samples").parse().unwrap(),
    )
}

/// Export `source` from 1.0 s to 2.5 s to `output` with `preset`, through the preparation
/// and the run of a real export.
fn real_export_with_preset(
    ffmpeg: &Path,
    ffprobe: &Path,
    directory: &TestDirectory,
    source: &Path,
    streams: ExportStreams,
    output: &Path,
    preset: Preset,
) {
    let probe = ffmpeg::probe_media(ffprobe, source).unwrap();
    let tb = probe.video_time_base;
    let at = |millis: i64| Pts::new(millis * tb.den() / (1_000 * tb.num()));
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
            in_pts: at(1_000),
            out_pts: at(2_500),
        }],
        segment_count: 1,
        output_path: output.to_string_lossy().into_owned(),
        preset,
        streams,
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
    assert_eq!(
        prepared.audio_arguments.is_some(),
        streams == ExportStreams::VideoAndAudio,
        "an export with video writes its audio in a second process (ADR 043)"
    );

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
}

#[test]
fn a_real_export_lowers_the_audio_by_the_gain_of_the_preset() {
    // ADR 054: one `volume` behind `concat`, in the audio process of an export with video and
    // in the one process of an export without video. FLAC keeps the samples, so the levels
    // fall by the gain within rounding, and the length does not change.
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let source = directory.path.join("source.flv");
    write_real_flv(&ffmpeg, &source, "160x90", 48_000);

    for (streams, name) in [
        (ExportStreams::VideoAndAudio, "mkv"),
        (ExportStreams::AudioOnly, "mka"),
    ] {
        let measure = |tenths_db: i32| {
            let output = directory.path.join(format!("out{tenths_db}.{name}"));
            real_gained_export(
                &ffmpeg, &ffprobe, &directory, &source, streams, &output, tenths_db,
            )
        };
        let (rms, peak, samples) = measure(0);
        let (gained_rms, gained_peak, gained_samples) = measure(-10);
        assert_eq!(gained_samples, samples, "{streams:?}");
        assert!(
            (rms - gained_rms - 1.0).abs() < 0.05,
            "{streams:?}: RMS {rms} dB, then {gained_rms} dB"
        );
        assert!(
            (peak - gained_peak - 1.0).abs() < 0.05,
            "{streams:?}: peak {peak} dB, then {gained_peak} dB"
        );
    }
}

#[test]
fn a_real_export_with_the_flac_seed_writes_24_bit_flac_at_the_source_rate() {
    // ADR 080. Every audio chain ends in planar float, so FFmpeg gives `flac` its `s32`
    // format, and `bits_per_raw_sample 24` writes it as 24 bits. The sample rate setting
    // Source keeps the 48000 Hz of the source.
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let source = directory.path.join("source.flv");
    write_real_flv(&ffmpeg, &source, "160x90", 48_000);
    let seed = settings::defaults::default_presets()
        .into_iter()
        .find(|preset| preset.id == settings::defaults::DEFAULT_H264_FLAC_MKV_ID)
        .expect("every platform seeds the FLAC preset");

    for (streams, name) in [
        (ExportStreams::VideoAndAudio, "mkv"),
        (ExportStreams::AudioOnly, "mka"),
    ] {
        let output = directory.path.join(format!("flac.{name}"));
        real_export_with_preset(
            &ffmpeg,
            &ffprobe,
            &directory,
            &source,
            streams,
            &output,
            seed.clone(),
        );
        let answer = crate::procutil::command_without_console(&ffprobe)
            .args([
                "-v",
                "error",
                "-select_streams",
                "a",
                "-show_entries",
                "stream=codec_name,sample_fmt,sample_rate,bits_per_raw_sample",
                "-of",
                "default=noprint_wrappers=1",
            ])
            .arg(&output)
            .output()
            .unwrap();
        assert!(answer.status.success(), "{streams:?}");
        let text = String::from_utf8_lossy(&answer.stdout).into_owned();
        for line in [
            "codec_name=flac",
            "sample_fmt=s32",
            "sample_rate=48000",
            "bits_per_raw_sample=24",
        ] {
            assert!(
                text.lines().any(|found| found == line),
                "{streams:?}: no {line} in {text}"
            );
        }
    }
}

#[test]
fn a_real_export_with_video_of_a_source_with_a_long_title_reads_its_audio_pipe() {
    // ADR 043, as amended by ADR 061. FFmpeg writes the metadata of the source in the `LIST`
    // chunk of the WAV header of the audio process. On a pipe, a title of 32,700 bytes left
    // the size of that chunk at 0xFFFFFFFF, and the WAV demuxer of the encoder refused the
    // stream. The audio process now writes no metadata. The title comes from a metadata file,
    // because a command line on Windows holds at most 32,767 characters.
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let metadata = directory.path.join("title.txt");
    fs::write(
        &metadata,
        format!(";FFMETADATA1\ntitle={}\n", "x".repeat(32_700)),
    )
    .unwrap();
    let source = directory.path.join("source.mkv");
    let status = crate::procutil::command_without_console(&ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
        ])
        .arg("testsrc2=size=160x90:rate=30")
        .args(["-f", "lavfi", "-i"])
        .arg("sine=frequency=440:sample_rate=48000")
        .arg("-i")
        .arg(&metadata)
        .args([
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-map_metadata",
            "2",
            "-t",
            "4",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-g",
            "30",
            "-c:a",
            "flac",
        ])
        .arg(&source)
        .status()
        .unwrap();
    assert!(status.success());

    let title = |path: &Path| {
        let answer = crate::procutil::command_without_console(&ffprobe)
            .args([
                "-v",
                "error",
                "-show_entries",
                "format_tags=title",
                "-of",
                "default=noprint_wrappers=1:nokey=1",
            ])
            .arg(path)
            .output()
            .unwrap();
        String::from_utf8(answer.stdout).unwrap().trim().to_owned()
    };
    // The source holds the whole title, so the test exercises the long `LIST` chunk.
    assert_eq!(title(&source), "x".repeat(32_700));

    let output = directory.path.join("out.mkv");
    let (_, _, samples) = real_gained_export(
        &ffmpeg,
        &ffprobe,
        &directory,
        &source,
        ExportStreams::VideoAndAudio,
        &output,
        0,
    );
    // The segment runs from 1.0 s to 2.5 s.
    assert_eq!(samples, 72_000);
    // The output keeps the title: the encoder takes the metadata from the source, not from
    // the pipe of the audio process.
    assert_eq!(title(&output), "x".repeat(32_700));
}
