//! The steps of the preparation and their order: the revision check, the re-probe, the plan and the
//! reservation, and what a cancel or a failure in each step leaves behind.

use super::*;

#[test]
fn the_source_revision_check_accepts_the_same_file_and_refuses_a_changed_one() {
    let directory = TestDirectory::new();
    let source = directory.path.join("source.mp4");
    fs::write(&source, b"media").unwrap();
    let marked = revision_of(&source);

    assert_eq!(
        check_source_revision(&request_expecting(&source, None).sources[0]),
        Ok(())
    );
    assert_eq!(
        check_source_revision(&request_expecting(&source, Some(marked)).sources[0]),
        Ok(())
    );

    // Another file of another size at the same path.
    fs::write(&source, b"replaced media").unwrap();
    let error =
        check_source_revision(&request_expecting(&source, Some(marked)).sources[0]).unwrap_err();
    assert_eq!(error.code, ExportErrorCode::SourceRevisionMismatch);
    // The detail names the source of the request (ADR 053).
    assert_eq!(error.detail.as_deref(), Some("source"));

    // The same size, written at another time.
    fs::write(&source, b"MEDIA").unwrap();
    let earlier = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000);
    fs::File::options()
        .write(true)
        .open(&source)
        .unwrap()
        .set_modified(earlier)
        .unwrap();
    let error =
        check_source_revision(&request_expecting(&source, Some(marked)).sources[0]).unwrap_err();
    assert_eq!(error.code, ExportErrorCode::SourceRevisionMismatch);
}

#[test]
fn the_source_revision_check_accepts_an_flv_that_a_recorder_only_added_to() {
    let bytes =
        crate::flv::test_support::recording(&crate::flv::test_support::RecordingOptions::default())
            .bytes;
    let directory = TestDirectory::new();
    let source = directory.path.join("live.flv");
    let cut = bytes.len() - 1000;
    fs::write(&source, &bytes[..cut]).unwrap();
    let earlier = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000);
    fs::File::options()
        .write(true)
        .open(&source)
        .unwrap()
        .set_modified(earlier)
        .unwrap();
    let marked = revision_of(&source);
    let media = crate::commands::media::validate_media(&source.to_string_lossy()).unwrap();
    growth::remember(
        &Revision {
            path: media.path_text,
            size: marked.size,
            mtime: marked.mtime,
        },
        &media.path,
    );

    // The recorder writes the rest, and the modification time moves on.
    fs::write(&source, &bytes).unwrap();
    assert_eq!(
        check_source_revision(&request_expecting(&source, Some(marked)).sources[0]),
        Ok(())
    );

    // A recorder that starts the file again changes the bytes in front of the old size.
    let mut restarted = bytes.clone();
    restarted[cut - 10] ^= 0xFF;
    fs::write(&source, &restarted).unwrap();
    let error =
        check_source_revision(&request_expecting(&source, Some(marked)).sources[0]).unwrap_err();
    assert_eq!(error.code, ExportErrorCode::SourceRevisionMismatch);
}

#[test]
fn a_source_that_cannot_be_read_is_not_a_revision_mismatch() {
    // The re-probe and the plan report a file that is gone with codes of their own.
    let directory = TestDirectory::new();
    let gone = directory.path.join("gone.mp4");
    let expected = ExpectedSourceRevisionWire {
        size: 5,
        mtime: 1_700_000_000,
    };

    assert_eq!(
        check_source_revision(&request_expecting(&gone, Some(expected)).sources[0]),
        Ok(())
    );
}

#[test]
fn preparation_with_a_matching_revision_reaches_the_re_probe() {
    let directory = TestDirectory::new();
    let source = directory.path.join("source.mp4");
    fs::write(&source, b"media").unwrap();
    let request = request_expecting(&source, Some(revision_of(&source)));
    let probed = RefCell::new(false);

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
        |_, _, _| {
            *probed.borrow_mut() = true;
            Ok(sample_probe())
        },
        first_packet_unread,
        sample_rate_not_read,
        no_audio_gaps,
    );

    assert!(*probed.borrow());
    assert!(prepared.is_ok(), "{:?}", prepared.err());
}

#[test]
fn preparation_stops_at_a_changed_source_before_the_re_probe() {
    let directory = TestDirectory::new();
    let source = directory.path.join("source.mp4");
    fs::write(&source, b"media").unwrap();
    let marked = revision_of(&source);
    fs::write(&source, b"replaced media").unwrap();
    let request = request_expecting(&source, Some(marked));
    let probed = RefCell::new(false);

    let error = prepare_export_with(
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
        |_, _, _| {
            *probed.borrow_mut() = true;
            unreachable!()
        },
        first_packet_unread,
        sample_rate_not_read,
        no_audio_gaps,
    )
    .unwrap_err();

    assert_eq!(error.code, ExportErrorCode::SourceRevisionMismatch);
    assert!(!*probed.borrow());
    // Nothing was reserved in the folder of the output.
    let leftovers = fs::read_dir(&directory.path)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
        .count();
    assert_eq!(leftovers, 0);
}

#[test]
fn the_preparation_of_a_plan_with_no_destination_writes_nothing_beside_the_source() {
    // The measurement of the audio of an export (ADR 061) prepares a plan with no
    // destination. The folder of the source gains no file, because the only directory that
    // these steps create is the work directory in the cache. The plan is the plan that the
    // export of the same request prepares.
    let directory = TestDirectory::new();
    let media = directory.path.join("media");
    fs::create_dir_all(&media).unwrap();
    let source = media.join("source.mp4");
    fs::write(&source, b"media").unwrap();
    let cache = directory.path.join("cache");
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
        output_path: media.join("out.mp4").to_string_lossy().into_owned(),
        preset: sample_preset("active"),
        streams: ExportStreams::VideoAndAudio,
        audio_mode: ExportAudioMode::Encode,
        new_batch: false,
        adjusted_audio_gain_tenths_db: None,
        create_only: false,
    };
    let executables = FfmpegPaths {
        ffmpeg: directory.path.join("ffmpeg"),
        ffprobe: directory.path.join("ffprobe"),
        origin: ExecutableOrigin::Path,
    };

    let prepared = prepare_plan_with(
        PlanPreparation {
            scope: request.plan_scope(),
            destination: None,
            reads_pictures: false,
            copy_audio: None,
            app_data_directory: &directory.path,
            cache_directory: &cache,
            cancel: &AtomicBool::new(false),
            preview_windows: &PreviewWindows::default(),
            stage: &PreparationStageCell::default(),
        },
        |_| Ok(executables.clone()),
        |_, path, _| {
            assert_eq!(path, source);
            Ok(sample_probe())
        },
        first_packet_unread,
        sample_rate_not_read,
        no_audio_gaps,
    )
    .unwrap();

    let names: Vec<std::ffi::OsString> = fs::read_dir(&media)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, vec![std::ffi::OsString::from("source.mp4")]);
    assert!(prepared.work.path().starts_with(&cache));
    assert!(prepared.work.path().is_dir());
    assert_eq!(prepared.executables, executables);

    let exported = prepare_export_with(
        PrepareRequest {
            request: &request,
            app_data_directory: &directory.path,
            cache_directory: &cache,
            cancel: &AtomicBool::new(false),
            preview_windows: &PreviewWindows::default(),
            stage: &PreparationStageCell::default(),
            graph_file: &slash_graph_file,
            front_graph: &no_front_graphs,
            fault: &no_fault,
        },
        |_| Ok(executables.clone()),
        |_, _, _| Ok(sample_probe()),
        first_packet_unread,
        sample_rate_not_read,
        no_audio_gaps,
    )
    .unwrap();
    assert_eq!(prepared.plan, exported.plan);
}

#[test]
fn preparation_builds_the_command_against_the_reservation_and_not_the_destination() {
    let directory = TestDirectory::new();
    let source = directory.path.join("source.mp4");
    fs::write(&source, b"media").unwrap();
    let destination = directory.path.join("out.mp4");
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
        output_path: destination.to_string_lossy().into_owned(),
        preset: sample_preset("active"),
        streams: ExportStreams::VideoAndAudio,
        audio_mode: ExportAudioMode::Encode,
        new_batch: false,
        adjusted_audio_gain_tenths_db: None,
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
        |_, path, _| {
            assert_eq!(path, source);
            Ok(sample_probe())
        },
        first_packet_unread,
        sample_rate_not_read,
        no_audio_gaps,
    )
    .unwrap();

    assert_eq!(prepared.preset_id, "active");
    assert_eq!(prepared.pending.destination(), destination);
    assert_eq!(prepared.ffmpeg, directory.path.join("ffmpeg"));
    // ffmpeg writes the reservation. The destination must appear nowhere in the argument
    // list: the rename that publishes it happens after this process has exited.
    let reserved = path_to_string(prepared.pending.path());
    assert!(prepared.arguments.contains(&reserved));
    assert!(!prepared
        .arguments
        .iter()
        .any(|argument| *argument == path_to_string(&destination)));
    // ADR 014 makes both of these mandatory: without `-y` ffmpeg refuses the reserved
    // file and exits zero, and without `-f` it cannot select a muxer for a name with no
    // usable extension.
    assert!(prepared.arguments.iter().any(|argument| argument == "-y"));
    assert!(prepared.arguments.iter().any(|argument| argument == "-f"));
}

#[test]
fn a_preset_gain_reaches_the_audio_process_and_leaves_the_encoder_as_it_was() {
    // ADR 054 through the preparation. A preset of v0.1.1 has no gain key and prepares no
    // `volume` anywhere. The same preset with -1.0 dB changes only the graph of the audio
    // process (ADR 043): one `volume` behind its `concat`.
    let directory = TestDirectory::new();
    let source = directory.path.join("source.mp4");
    fs::write(&source, b"media").unwrap();
    let destination = directory.path.join("out.mp4");
    fs::write(
        directory.path.join(settings::SETTINGS_FILE_NAME),
        settings::VERSION_2_FIXTURE,
    )
    .unwrap();
    let loaded = settings::load(&directory.path)
        .unwrap()
        .settings
        .presets
        .into_iter()
        .find(|preset| preset.id == "default-h264-mp4")
        .unwrap();
    assert_eq!(loaded.audio_gain_tenths_db, 0);
    let prepare = |preset: settings::Preset| {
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
            output_path: destination.to_string_lossy().into_owned(),
            preset,
            streams: ExportStreams::VideoAndAudio,
            audio_mode: ExportAudioMode::Encode,
            new_batch: false,
            adjusted_audio_gain_tenths_db: None,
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
            |_, _, _| Ok(sample_probe_with_audio()),
            first_packet_unread,
            sample_rate_not_read,
            no_audio_gaps,
        )
        .unwrap();
        // The encoder command without the reservation, whose name counts up, and the graph of
        // the audio process.
        let mut arguments = prepared.arguments.clone();
        arguments.pop();
        (arguments, audio_graph_of(&prepared))
    };

    let (plain_encoder, plain_audio) = prepare(loaded.clone());
    assert!(!plain_encoder
        .iter()
        .any(|argument| argument.contains("volume")));
    assert!(
        plain_audio.ends_with("concat=n=1:v=1:a=1[pv][a]"),
        "{plain_audio}"
    );

    let (gained_encoder, gained_audio) = prepare(settings::Preset {
        audio_gain_tenths_db: -10,
        ..loaded
    });
    assert_eq!(gained_encoder, plain_encoder);
    assert_eq!(
        gained_audio,
        plain_audio.replace(
            "concat=n=1:v=1:a=1[pv][a]",
            "concat=n=1:v=1:a=1[pv][ac];[ac]volume=-1.0dB[a]"
        )
    );
}

#[test]
fn a_version_1_settings_file_prepares_the_command_of_version_1_and_saving_it_keeps_the_command() {
    // A user upgrades from the first release, and the settings file is still at schema
    // version 1. Each preset reads with the defaults of the keys versions 2 and 3 added: the
    // graph is the graph of version 1, byte for byte, and the arguments add `-pix_fmt yuv420p`
    // only, which names the format the graph already ends in. After a save writes the current
    // version, the same export prepares the same command.
    let directory = TestDirectory::new();
    let source = directory.path.join("source.mp4");
    fs::write(&source, b"media").unwrap();
    let destination = directory.path.join("out.mp4");
    let settings_path = directory.path.join(settings::SETTINGS_FILE_NAME);
    fs::write(&settings_path, settings::VERSION_1_FIXTURE).unwrap();
    // The frontend sends the preset as it loaded it from this file, so each preparation
    // below takes the preset from the file as it is at that time.
    let request = || ExportRequestWire {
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
        output_path: destination.to_string_lossy().into_owned(),
        preset: settings::load(&directory.path)
            .unwrap()
            .settings
            .presets
            .into_iter()
            .find(|preset| preset.id == "default-h264-mp4")
            .unwrap(),
        streams: ExportStreams::VideoAndAudio,
        audio_mode: ExportAudioMode::Encode,
        new_batch: false,
        adjusted_audio_gain_tenths_db: None,
        create_only: false,
    };
    let prepare = || {
        let request = request();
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
            |_, _, _| Ok(sample_probe_with_audio()),
            first_packet_unread,
            sample_rate_not_read,
            no_audio_gaps,
        )
        .unwrap()
    };
    // The command without its last argument, the reservation, whose name counts up, and the
    // graph that preparation wrote into the work directory (ADR 055).
    let command = |prepared: &PreparedExport| -> (Vec<String>, String) {
        let mut arguments = prepared.arguments.clone();
        assert_eq!(
            arguments.pop().as_deref(),
            Some(path_to_string(prepared.pending.path()).as_str())
        );
        (arguments, graph_of(prepared))
    };

    let (from_version_1, graph_of_version_1) = command(&prepare());
    assert_eq!(
        graph_of_version_1,
        concat!(
            "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
            "[v0][pa0]concat=n=1:v=1:a=1[vc][pa];",
            "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=30[v0];",
            "[0:0]trim=start_pts=-22500:end_pts=90000,setpts=PTS-0,",
            "format=yuv420p,fps=30/1[f0];",
            "anullsrc=r=48000:cl=mono,atrim=end_sample=48000,aformat=f=fltp:r=48000[pa0];",
            "[pa]anullsink",
        )
    );
    let source_argument = path_to_string(&source);
    assert_eq!(
        from_version_1,
        vec![
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-progress",
            "pipe:1",
            "-nostats",
            "-y",
            "-copyts",
            "-i",
            source_argument.as_str(),
            "-f",
            "wav",
            "-i",
            "pipe:0",
            "-/filter_complex",
            "encoder.graph",
            "-map",
            "[v]",
            "-map",
            "1:a",
            "-map_chapters",
            "-1",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-crf",
            "20",
            "-c:a",
            "aac",
            "-b:a",
            "320k",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
        ]
    );
    // Loading the file to read its preset wrote nothing to it.
    assert_eq!(
        fs::read_to_string(&settings_path).unwrap(),
        settings::VERSION_1_FIXTURE
    );

    let upgraded = settings::save(
        &directory.path,
        &settings::load(&directory.path).unwrap().settings,
    )
    .unwrap();
    assert_eq!(upgraded.schema_version, 5);
    assert_eq!(command(&prepare()), (from_version_1, graph_of_version_1));
}

#[test]
fn preparation_plans_before_it_reserves_anything() {
    // This is obligation 1, and the destination below is the one that can hold it: its
    // parent directory does not exist, and the two orders answer that differently.
    // `build_plan` reports `outputDirectoryMissing`; a reservation attempted first would
    // fail in the parent it cannot create and be reported as `outputNotWritable`.
    //
    // The directory destination of the test below cannot make this distinction, which is
    // why it is not the guard here: reserving against a directory *succeeds*, creating a
    // temporary file in the parent, `build_plan` then rejects it, the `?` drops the
    // `PendingOutput`, and its guard removes the file. Swap the two steps and the code
    // still reports `outputPathInvalid` and still leaves nothing behind.
    let directory = TestDirectory::new();
    let source = directory.path.join("source.mp4");
    fs::write(&source, b"media").unwrap();
    let destination = directory.path.join("missing").join("out.mp4");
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
        output_path: destination.to_string_lossy().into_owned(),
        preset: sample_preset("active"),
        streams: ExportStreams::VideoAndAudio,
        audio_mode: ExportAudioMode::Encode,
        new_batch: false,
        adjusted_audio_gain_tenths_db: None,
        create_only: false,
    };

    let error = prepare_export_with(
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
        |_, _, _| Ok(sample_probe()),
        first_packet_unread,
        sample_rate_not_read,
        no_audio_gaps,
    )
    .unwrap_err();

    assert_eq!(error.code, ExportErrorCode::OutputDirectoryMissing);
}

/// Prepare an export of a small source to `out.mp4` in `directory` that must create its file.
/// `on_probe` runs with the destination while preparation reads the source.
fn create_only_preparation(
    directory: &TestDirectory,
    on_probe: impl Fn(&Path),
) -> Result<PreparedExport, ExportCommandError> {
    let destination = fs::canonicalize(&directory.path).unwrap().join("out.mp4");
    create_only_preparation_to(directory, &destination, on_probe)
}

/// [`create_only_preparation`] with the destination `destination`.
fn create_only_preparation_to(
    directory: &TestDirectory,
    destination: &Path,
    on_probe: impl Fn(&Path),
) -> Result<PreparedExport, ExportCommandError> {
    let source = directory.path.join("source.mp4");
    fs::write(&source, b"media").unwrap();
    let mut request = request_of(&[("source", source.as_path())], &[("source", 0, 90_000)]);
    request.output_path = destination.to_string_lossy().into_owned();
    request.create_only = true;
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
        |_, _, _| {
            on_probe(destination);
            Ok(sample_probe())
        },
        first_packet_unread,
        sample_rate_not_read,
        no_audio_gaps,
    )
}

#[test]
fn an_export_that_must_create_its_file_refuses_an_existing_one_before_it_reads_the_source() {
    let directory = TestDirectory::new();
    let destination = directory.path.join("out.mp4");
    fs::write(&destination, b"a previous export").unwrap();

    let error = create_only_preparation(&directory, |_| {
        unreachable!("the destination is refused before the source is read")
    })
    .unwrap_err();

    assert_eq!(error.code, ExportErrorCode::OutputPathInvalid);
    assert_eq!(
        error.detail.as_deref(),
        Some("the destination already exists")
    );
    assert_eq!(fs::read(&destination).unwrap(), b"a previous export");
    assert_eq!(leftover_reservations(&directory), 0);
}

#[cfg(unix)]
#[test]
fn an_export_that_must_create_its_file_refuses_a_symbolic_link_with_no_target() {
    // The link has no file behind it, so a test that follows it reports a free name.
    let directory = TestDirectory::new();
    let destination = directory.path.join("out.mp4");
    let target = directory.path.join("elsewhere.mp4");
    std::os::unix::fs::symlink(&target, &destination).unwrap();

    let error = create_only_preparation(&directory, |_| {}).unwrap_err();

    assert_eq!(error.code, ExportErrorCode::OutputPathInvalid);
    assert!(!target.exists());
    assert_eq!(fs::read_link(&destination).unwrap(), target);
}

#[test]
fn an_export_that_must_create_its_file_refuses_one_that_appeared_during_preparation() {
    let directory = TestDirectory::new();
    let destination = directory.path.join("out.mp4");

    let error = create_only_preparation(&directory, |destination| {
        fs::write(destination, b"a file of another program").unwrap();
    })
    .unwrap_err();

    assert_eq!(error.code, ExportErrorCode::OutputPathInvalid);
    assert_eq!(
        fs::read(&destination).unwrap(),
        b"a file of another program"
    );
    assert_eq!(leftover_reservations(&directory), 0);
}

#[cfg(unix)]
#[test]
fn an_export_that_must_create_its_file_refuses_a_link_in_the_place_of_its_directory() {
    let directory = TestDirectory::new();
    let root = fs::canonicalize(&directory.path).unwrap();
    let (output, elsewhere) = (root.join("output"), root.join("elsewhere"));
    fs::create_dir(&output).unwrap();
    fs::create_dir(&elsewhere).unwrap();
    let destination = output.join("out.mp4");

    // The link appears while preparation reads the source.
    let error = create_only_preparation_to(&directory, &destination, |_| {
        if !output.is_symlink() {
            fs::rename(&output, root.join("moved")).unwrap();
            std::os::unix::fs::symlink(&elsewhere, &output).unwrap();
        }
    })
    .unwrap_err();
    assert_eq!(error.code, ExportErrorCode::OutputPathInvalid);

    // The link was there before the run started, as for a run that waited in the queue.
    let error = create_only_preparation_to(&directory, &destination, |_| {
        unreachable!("the directory is refused before the source is read")
    })
    .unwrap_err();
    assert_eq!(error.code, ExportErrorCode::OutputPathInvalid);

    for folder in [&elsewhere, &root.join("moved")] {
        assert_eq!(fs::read_dir(folder).unwrap().count(), 0, "{folder:?}");
    }
}

#[test]
fn an_export_that_must_create_its_file_reports_a_missing_directory() {
    let directory = TestDirectory::new();
    let destination = directory.path.join("missing").join("out.mp4");
    let error = create_only_preparation_to(&directory, &destination, |_| {}).unwrap_err();
    assert_eq!(error.code, ExportErrorCode::OutputDirectoryMissing);
}

#[test]
fn preparation_carries_the_rule_to_create_the_file_to_its_publication() {
    let directory = TestDirectory::new();
    let destination = directory.path.join("out.mp4");
    let prepared = create_only_preparation(&directory, |_| {}).unwrap();
    fs::write(&destination, b"a file of another program").unwrap();

    assert!(prepared.pending.commit().is_err());

    assert_eq!(
        fs::read(&destination).unwrap(),
        b"a file of another program"
    );
}

#[test]
fn preparation_rejects_a_destination_that_is_a_directory_in_preflight() {
    // A directory reserves successfully and fails only at the rename, after a whole
    // encode, so `build_plan` rejecting it before ffmpeg starts is worth a test of its
    // own. It is not the test that holds the order -- see the one above for why.
    let directory = TestDirectory::new();
    let source = directory.path.join("source.mp4");
    fs::write(&source, b"media").unwrap();
    let destination = directory.path.join("folder");
    fs::create_dir_all(&destination).unwrap();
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
        output_path: destination.to_string_lossy().into_owned(),
        preset: sample_preset("active"),
        streams: ExportStreams::VideoAndAudio,
        audio_mode: ExportAudioMode::Encode,
        new_batch: false,
        adjusted_audio_gain_tenths_db: None,
        create_only: false,
    };

    let error = prepare_export_with(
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
        |_, _, _| Ok(sample_probe()),
        first_packet_unread,
        sample_rate_not_read,
        no_audio_gaps,
    )
    .unwrap_err();

    assert_eq!(error.code, ExportErrorCode::OutputPathInvalid);
    // Nothing was reserved beside the folder, so no temporary file was left behind.
    let leftovers = fs::read_dir(&directory.path)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
        .count();
    assert_eq!(leftovers, 0);
}

#[test]
fn preparation_rejects_a_read_only_destination_in_preflight() {
    // The whole path this check exists for, through the real `inspect_path` rather than a
    // fixed table: a destination the user protected must be refused before anything is
    // reserved and before ffmpeg is spawned. Without it, `fsutil::replace_file_within`
    // refuses the same file at the rename, and the user pays for the whole encode first --
    // see `a_rename_failure_with_no_operating_system_code_carries_no_detail`, which drives
    // that late refusal with this same destination.
    //
    // `set_readonly(true)` is what makes this run on both platforms: it clears every write bit
    // on Unix and sets the read-only attribute on Windows, and `Permissions::readonly` is what
    // both arms of `replace_file_within` read. Protecting the file takes one call on both
    // platforms; releasing it again does not, so the restore below is split by platform.
    let directory = TestDirectory::new();
    let source = directory.path.join("source.mp4");
    fs::write(&source, b"media").unwrap();
    let destination = directory.path.join("out.mp4");
    fs::write(&destination, b"a previous export the user protected").unwrap();
    let mut permissions = fs::metadata(&destination).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&destination, permissions).unwrap();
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
        output_path: destination.to_string_lossy().into_owned(),
        preset: sample_preset("active"),
        streams: ExportStreams::VideoAndAudio,
        audio_mode: ExportAudioMode::Encode,
        new_batch: false,
        adjusted_audio_gain_tenths_db: None,
        create_only: false,
    };

    let result = prepare_export_with(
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
        |_, _, _| Ok(sample_probe()),
        first_packet_unread,
        sample_rate_not_read,
        no_audio_gaps,
    );

    // Release the file before the assertions, so a failing assertion cannot leave a file that
    // defeats `TestDirectory`'s own cleanup on Windows, where `remove_dir_all` refuses a
    // read-only file. `set_readonly(false)` is the right call for that on Windows, where the
    // attribute is the whole of it, but not on Unix, where it would set every write bit and
    // leave the file world-writable; an explicit 0o644 restores an ordinary mode instead and
    // is all `remove_dir_all` needs. `fsutil::replace_file_within` splits its own permission
    // work the same way, and for the same reason.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        fs::set_permissions(&destination, fs::Permissions::from_mode(0o644)).unwrap();
    }
    #[cfg(windows)]
    {
        let mut permissions = fs::metadata(&destination).unwrap().permissions();
        // The lint warns that this makes a file world writable on Unix. This arm is
        // Windows-only, where clearing the attribute is the whole of it.
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        fs::set_permissions(&destination, permissions).unwrap();
    }

    let error = match result {
        Err(error) => error,
        Ok(_) => panic!("a protected destination must be refused before the encode"),
    };
    assert_eq!(error.code, ExportErrorCode::OutputReadOnly);
    // The refusal happens before the reservation, so nothing was created beside the
    // destination and there is no temporary file for a guard to clean up.
    let leftovers = fs::read_dir(&directory.path)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
        .count();
    assert_eq!(leftovers, 0);
    assert_eq!(
        fs::read(&destination).unwrap(),
        b"a previous export the user protected",
        "the protected destination must keep its contents"
    );
}

#[test]
fn a_cancel_before_preparation_starts_ends_it_without_discovering_ffmpeg() {
    // The twin of the pre-re-probe test below, at the other end. `start_export` claims the
    // slot before it hands preparation to the export thread, so a cancel can already be set
    // when the first step runs. That step is `discover`, which walks `PATH` and inspects
    // each candidate; an entry on a share that stopped answering holds it. Reading the flag
    // only later would spend that time for an answer nobody wants.
    let directory = TestDirectory::new();
    let discovered = RefCell::new(false);
    let request = ExportRequestWire {
        sources: vec![ExportSourceWire {
            id: "source".to_owned(),
            path: "/media/source.mp4".to_owned(),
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
        preset: sample_preset("active"),
        streams: ExportStreams::VideoAndAudio,
        audio_mode: ExportAudioMode::Encode,
        new_batch: false,
        adjusted_audio_gain_tenths_db: None,
        create_only: false,
    };

    let error = prepare_export_with(
        PrepareRequest {
            request: &request,
            app_data_directory: &directory.path,
            cache_directory: &directory.path.join("cache"),
            cancel: &AtomicBool::new(true),
            preview_windows: &PreviewWindows::default(),
            stage: &PreparationStageCell::default(),
            graph_file: &slash_graph_file,
            front_graph: &no_front_graphs,
            fault: &no_fault,
        },
        |_| {
            *discovered.borrow_mut() = true;
            unreachable!()
        },
        |_, _, _| unreachable!(),
        first_packet_unread,
        sample_rate_not_read,
        no_audio_gaps,
    )
    .unwrap_err();

    assert_eq!(error.code, ExportErrorCode::Canceled);
    assert!(!*discovered.borrow());
}

#[test]
fn a_cancel_before_the_re_probe_ends_preparation_without_spawning_ffprobe() {
    // The run holds the export slot for the whole of preparation, and the re-probe alone
    // can spend `PROBE_TIMEOUT`. A cancel read only after preparation returned would spend
    // that time for an answer nobody wants, which is what holds an application quit past
    // its budget.
    //
    // The flag is set from inside `discover`, after the check at the top of preparation has
    // passed, so this test reaches the pre-re-probe check rather than that first one. A flag
    // that started out set would stop the run at that first check and leave this one
    // untested.
    let directory = TestDirectory::new();
    let source = directory.path.join("source.mp4");
    fs::write(&source, b"media").unwrap();
    let cancel = AtomicBool::new(false);
    let probed = RefCell::new(false);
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
        preset: sample_preset("active"),
        streams: ExportStreams::VideoAndAudio,
        audio_mode: ExportAudioMode::Encode,
        new_batch: false,
        adjusted_audio_gain_tenths_db: None,
        create_only: false,
    };

    let error = prepare_export_with(
        PrepareRequest {
            request: &request,
            app_data_directory: &directory.path,
            cache_directory: &directory.path.join("cache"),
            cancel: &cancel,
            preview_windows: &PreviewWindows::default(),
            stage: &PreparationStageCell::default(),
            graph_file: &slash_graph_file,
            front_graph: &no_front_graphs,
            fault: &no_fault,
        },
        |_| {
            cancel.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(FfmpegPaths {
                ffmpeg: directory.path.join("ffmpeg"),
                ffprobe: directory.path.join("ffprobe"),
                origin: ExecutableOrigin::Path,
            })
        },
        |_, _, _| {
            *probed.borrow_mut() = true;
            unreachable!()
        },
        first_packet_unread,
        sample_rate_not_read,
        no_audio_gaps,
    )
    .unwrap_err();

    assert_eq!(error.code, ExportErrorCode::Canceled);
    assert!(!*probed.borrow());
}

#[test]
fn a_cancel_during_the_re_probe_ends_preparation_with_nothing_reserved() {
    // The realistic timing: the flag is set while the re-probe runs, which is the step a
    // cancel is most likely to land in. Preparation must then stop before the reservation
    // rather than leave a temporary file on the user's disk for a run that never starts.
    let directory = TestDirectory::new();
    let source = directory.path.join("source.mp4");
    fs::write(&source, b"media").unwrap();
    let cancel = AtomicBool::new(false);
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
        preset: sample_preset("active"),
        streams: ExportStreams::VideoAndAudio,
        audio_mode: ExportAudioMode::Encode,
        new_batch: false,
        adjusted_audio_gain_tenths_db: None,
        create_only: false,
    };

    let error = prepare_export_with(
        PrepareRequest {
            request: &request,
            app_data_directory: &directory.path,
            cache_directory: &directory.path.join("cache"),
            cancel: &cancel,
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
        |_, _, _| {
            cancel.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(sample_probe())
        },
        first_packet_unread,
        sample_rate_not_read,
        no_audio_gaps,
    )
    .unwrap_err();

    assert_eq!(error.code, ExportErrorCode::Canceled);
    let leftovers = fs::read_dir(&directory.path)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
        .count();
    assert_eq!(leftovers, 0);
}

#[test]
fn a_re_probe_that_a_cancel_stopped_ends_preparation_as_canceled() {
    // The re-probe runs under the flag of the run, and stops when the flag is set. Its
    // `Canceled` is the cancel of the user, not a failure of ffprobe.
    let directory = TestDirectory::new();
    let source = directory.path.join("source.mp4");
    fs::write(&source, b"media").unwrap();
    let cancel = AtomicBool::new(false);
    let request = request_expecting(&source, None);

    let error = prepare_export_with(
        PrepareRequest {
            request: &request,
            app_data_directory: &directory.path,
            cache_directory: &directory.path.join("cache"),
            cancel: &cancel,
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
        |_, _, flag| {
            // The probe gets the flag of the run itself.
            assert!(std::ptr::eq(flag, &cancel));
            cancel.store(true, std::sync::atomic::Ordering::SeqCst);
            Err(ProbeError::Canceled)
        },
        first_packet_unread,
        sample_rate_not_read,
        no_audio_gaps,
    )
    .unwrap_err();

    assert_eq!(error.code, ExportErrorCode::Canceled);
    assert_eq!(error.detail, None);
}

#[test]
fn a_missing_ffmpeg_pair_is_reported_before_the_source_is_probed() {
    let directory = TestDirectory::new();
    let request = ExportRequestWire {
        sources: vec![ExportSourceWire {
            id: "source".to_owned(),
            path: "/media/source.mp4".to_owned(),
            expected_revision: None,
            audio_stream: None,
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

    let error = prepare_export_with(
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
        |_| Err(LocateError::NotFound { inspected: vec![] }),
        |_, _, _| unreachable!(),
        first_packet_unread,
        sample_rate_not_read,
        no_audio_gaps,
    )
    .unwrap_err();

    assert_eq!(error.code, ExportErrorCode::FfmpegPairMissing);
    assert_eq!(error.detail, None);
}

#[test]
fn a_re_probe_failure_keeps_the_stable_code_and_the_raw_diagnostic() {
    let error = map_reprobe_error(ProbeError::ProcessFailed {
        code: Some(7),
        stderr: b"decoder rejected input".to_vec(),
    });
    let spawn = map_reprobe_error(ProbeError::Spawn {
        source: std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied"),
    });

    assert_eq!(error.code, ExportErrorCode::FfprobeProcessFailed);
    assert_eq!(error.exit_code, Some(7));
    assert_eq!(error.detail.as_deref(), Some("decoder rejected input"));
    assert_eq!(spawn.code, ExportErrorCode::FfprobeSpawnFailed);
    assert_eq!(spawn.detail.as_deref(), Some("denied"));
}

#[test]
fn a_re_probe_that_times_out_reports_its_own_code_and_not_a_spawn_failure() {
    // The re-probe runs with the export slot already claimed, so a stall that was
    // reported as any other code -- or not reported at all -- would leave the slot held
    // for the life of the process and refuse every later export.
    let error = map_reprobe_error(ProbeError::TimedOut {
        timeout: Duration::from_secs(30),
        stderr: b"could not read the source".to_vec(),
    });

    assert_eq!(error.code, ExportErrorCode::FfprobeTimedOut);
    assert_eq!(error.detail.as_deref(), Some("could not read the source"));
    assert_eq!(error.exit_code, None);
}

#[test]
fn the_start_payload_reports_the_reserved_destination_and_the_timing_of_the_plan() {
    let directory = TestDirectory::new();
    let destination = directory.path.join("out.mp4");
    let plan = sample_plan();
    let pending = PendingOutput::reserve(&destination).unwrap();
    let prepared = PreparedExport {
        preset_id: "active".to_owned(),
        streams: ExportStreams::VideoAndAudio,
        segment_count: 1,
        plan,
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

    let start = start_payload("42-7", &prepared);

    assert_eq!(start.run_id, "42-7");
    assert_eq!(start.preset_id, "active");
    assert_eq!(start.output_path, path_to_string(&destination));
    assert_eq!(start.segment_count, 1);
    assert_eq!(start.total_duration_us, 1_000_000);
    assert_eq!(start.expected_frames, Some(30));
}

#[test]
fn preparation_refuses_an_audio_only_export_of_a_source_without_audio() {
    let directory = TestDirectory::new();
    let error = match prepare_streams(&directory, ExportStreams::AudioOnly, sample_probe()) {
        Err(error) => error,
        Ok(_) => panic!("a source without audio has no audio to export"),
    };
    assert_eq!(error.code, ExportErrorCode::SourceHasNoAudio);
    // The planner refuses before the reservation, so nothing was written.
    assert_eq!(leftover_reservations(&directory), 0);
}

#[test]
fn preparation_builds_an_audio_only_command_and_a_start_payload_without_a_frame_goal() {
    let directory = TestDirectory::new();
    let prepared = prepare_streams(
        &directory,
        ExportStreams::AudioOnly,
        sample_probe_with_audio(),
    )
    .unwrap();

    assert_eq!(prepared.streams, ExportStreams::AudioOnly);
    assert_eq!(prepared.plan.video, None);
    assert_eq!(prepared.ffprobe, directory.path.join("ffprobe"));
    for flag in ["-c:v", "[v]", "-crf"] {
        assert!(
            !prepared.arguments.iter().any(|argument| argument == flag),
            "{flag}: {:?}",
            prepared.arguments
        );
    }
    let muxer = prepared
        .arguments
        .iter()
        .position(|argument| argument == "-f")
        .unwrap();
    assert_eq!(prepared.arguments[muxer + 1], "mp4");

    // The facts of the run keep the choice and carry no frame goal, so the `started` event
    // has none either and the interface shows the progress as indeterminate (ADR 025).
    let start = start_payload("42-7", &prepared);
    assert_eq!(start.streams, ExportStreams::AudioOnly);
    assert_eq!(start.expected_frames, None);
    assert_eq!(start.total_duration_us, 1_000_000);
}

#[test]
fn preparation_builds_a_video_only_command_with_no_audio_flag() {
    let directory = TestDirectory::new();
    let prepared = prepare_streams(
        &directory,
        ExportStreams::VideoOnly,
        sample_probe_with_audio(),
    )
    .unwrap();

    assert_eq!(prepared.plan.audio, None);
    for flag in ["-c:a", "[a]"] {
        assert!(
            !prepared.arguments.iter().any(|argument| argument == flag),
            "{flag}: {:?}",
            prepared.arguments
        );
    }
    let start = start_payload("42-7", &prepared);
    assert_eq!(start.streams, ExportStreams::VideoOnly);
    assert_eq!(start.expected_frames, Some(30));
}

#[test]
fn a_cancel_during_the_re_probe_ends_preparation_before_the_first_audio_packet_is_read() {
    // The re-probe takes no cancel flag, so a cancel that lands while it runs is read only
    // after it. The read of the first packet is the next step that can spend tens of seconds.
    let directory = TestDirectory::new();
    let cancel = AtomicBool::new(false);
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
            in_pts: Pts::new(0),
            out_pts: Pts::new(90_000),
        }],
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
    let error = prepare_export_with(
        PrepareRequest {
            request: &request,
            app_data_directory: &directory.path,
            cache_directory: &directory.path.join("cache"),
            cancel: &cancel,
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
        |_, _, _| {
            cancel.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(sample_probe_with_a_missed_audio_start())
        },
        |_, _, _, _| unreachable!("the run was canceled before the read"),
        sample_rate_not_read,
        no_audio_gaps,
    )
    .unwrap_err();

    assert_eq!(error.code, ExportErrorCode::Canceled);
    assert_eq!(leftover_reservations(&directory), 0);
}

#[test]
fn preparation_records_the_stage_of_each_step_it_runs() {
    let directory = TestDirectory::new();
    let source = directory.path.join("source.mp4");
    fs::write(&source, b"media").unwrap();
    let mut request = request_expecting(&source, None);
    request.pieces = vec![piece("source", 10 * 90_000, 20 * 90_000)];
    let stage = PreparationStageCell::default();
    let seen = RefCell::new(Vec::new());

    prepare_export_with(
        PrepareRequest {
            request: &request,
            app_data_directory: &directory.path,
            cache_directory: &directory.path.join("cache"),
            cancel: &AtomicBool::new(false),
            preview_windows: &PreviewWindows::default(),
            stage: &stage,
            graph_file: &slash_graph_file,
            front_graph: &no_front_graphs,
            fault: &no_fault,
        },
        |_| {
            seen.borrow_mut().push(stage.current());
            Ok(FfmpegPaths {
                ffmpeg: directory.path.join("ffmpeg"),
                ffprobe: directory.path.join("ffprobe"),
                origin: ExecutableOrigin::Path,
            })
        },
        |_, _, _| {
            seen.borrow_mut().push(stage.current());
            Ok(sample_probe_with_a_missed_audio_start())
        },
        |ffprobe, source, index, cancel| {
            seen.borrow_mut().push(stage.current());
            first_packet_unread(ffprobe, source, index, cancel)
        },
        sample_rate_not_read,
        |_, _, _, _| {
            seen.borrow_mut().push(stage.current());
            Ok(AudioFrames::default())
        },
    )
    .unwrap();

    assert_eq!(
        seen.into_inner(),
        vec![
            PreparationStage::Discovery,
            PreparationStage::ReProbe,
            PreparationStage::AudioReads,
            PreparationStage::AudioReads,
        ]
    );
    // The last step of a preparation that passed the plan and the reservation.
    assert_eq!(stage.current(), PreparationStage::Arguments);
}

#[test]
fn a_plan_that_refuses_the_request_leaves_the_stage_at_the_plan() {
    let directory = TestDirectory::new();
    let source = directory.path.join("source.mp4");
    fs::write(&source, b"media").unwrap();
    let mut request = request_expecting(&source, None);
    // A destination whose directory is missing: a refusal that only the plan makes.
    request.output_path = directory
        .path
        .join("missing")
        .join("out.mp4")
        .to_string_lossy()
        .into_owned();
    let stage = PreparationStageCell::default();

    let error = prepare_export_with(
        PrepareRequest {
            request: &request,
            app_data_directory: &directory.path,
            cache_directory: &directory.path.join("cache"),
            cancel: &AtomicBool::new(false),
            preview_windows: &PreviewWindows::default(),
            stage: &stage,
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
        |_, _, _| Ok(sample_probe()),
        first_packet_unread,
        sample_rate_not_read,
        no_audio_gaps,
    )
    .unwrap_err();

    assert_eq!(error.code, ExportErrorCode::OutputDirectoryMissing);
    assert_eq!(stage.current(), PreparationStage::Plan);
}

#[test]
fn the_stage_cell_reads_back_every_stage_and_names_each_one_differently() {
    let cell = PreparationStageCell::default();
    assert_eq!(cell.current(), PreparationStage::Discovery);
    let mut names = Vec::new();
    for stage in PreparationStage::ALL {
        cell.enter(stage);
        assert_eq!(cell.current(), stage);
        names.push(stage.name());
    }
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), PreparationStage::ALL.len());
}

#[test]
fn the_preparation_timeout_is_six_times_the_probe_timeout() {
    assert_eq!(PREPARATION_TIMEOUT, crate::ffmpeg::probe::PROBE_TIMEOUT * 6);
}

#[test]
fn the_bounded_steps_of_a_source_leave_time_in_the_limit_of_the_preparation() {
    // The re-probe, the two reads of the audio, and the checks of the slices.
    let probes = crate::ffmpeg::probe::PROBE_TIMEOUT * 4;
    // The two runs of the option probe, and the one of the probe of the graphs in front.
    let runs_of_ffmpeg = crate::ffmpeg::export::graph_file::PROBE_TIMEOUT * 3;
    let steps = probes
        + runs_of_ffmpeg
        + crate::ffmpeg::export::faults::PROBE_TIMEOUT * 2
        + crate::flv::SLICE_WALKS_TIME;
    assert_eq!(steps, Duration::from_secs(164));
    assert_eq!(PREPARATION_TIMEOUT - steps, Duration::from_secs(16));
}

#[test]
fn a_preparation_that_fails_removes_its_work_directory() {
    // The work directory exists before the first source, and the revision check of the
    // source refuses it after that. The guard drops with the error.
    let directory = TestDirectory::new();
    let source = directory.path.join("source.mp4");
    fs::write(&source, b"media").unwrap();
    let marked = revision_of(&source);
    fs::write(&source, b"replaced media").unwrap();
    let request = request_expecting(&source, Some(marked));
    let cache = directory.path.join("cache");
    let stage = PreparationStageCell::default();

    let error = prepare_export_with(
        PrepareRequest {
            request: &request,
            app_data_directory: &directory.path,
            cache_directory: &cache,
            cancel: &AtomicBool::new(false),
            preview_windows: &PreviewWindows::default(),
            stage: &stage,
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
        |_, _, _| unreachable!(),
        first_packet_unread,
        sample_rate_not_read,
        no_audio_gaps,
    )
    .unwrap_err();

    assert_eq!(error.code, ExportErrorCode::SourceRevisionMismatch);
    let work = app_cache::work_directory(&cache);
    assert!(
        work.is_dir(),
        "preparation created the directory of the work directories"
    );
    assert_eq!(fs::read_dir(&work).unwrap().count(), 0);
}

#[test]
fn a_cache_directory_that_cannot_hold_a_work_directory_fails_the_preparation() {
    let directory = TestDirectory::new();
    let source = directory.path.join("source.mp4");
    fs::write(&source, b"media").unwrap();
    let request = request_expecting(&source, None);
    // A file where the cache directory should be.
    let cache = directory.path.join("cache");
    fs::write(&cache, b"not a directory").unwrap();
    let stage = PreparationStageCell::default();

    let error = prepare_export_with(
        PrepareRequest {
            request: &request,
            app_data_directory: &directory.path,
            cache_directory: &cache,
            cancel: &AtomicBool::new(false),
            preview_windows: &PreviewWindows::default(),
            stage: &stage,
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
        |_, _, _| unreachable!("no source is read without a work directory"),
        first_packet_unread,
        sample_rate_not_read,
        no_audio_gaps,
    )
    .unwrap_err();

    assert_eq!(error.code, ExportErrorCode::WorkDirectoryUnavailable);
    assert!(error.detail.is_some());
    assert_eq!(stage.read(), (PreparationStage::WorkDirectory, None));
}
