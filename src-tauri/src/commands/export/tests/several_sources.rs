//! The request and the preparation of an export with several sources (ADR 053), with probes that
//! each test supplies.

use super::*;

#[test]
fn the_request_orders_its_sources_by_their_first_piece() {
    let a = Path::new("/media/a.mp4");
    let b = Path::new("/media/b.mp4");
    let request = request_of(
        &[("a", a), ("b", b)],
        &[("b", 0, 90_000), ("a", 0, 90_000), ("b", 90_000, 180_000)],
    );
    let resolved = resolve_request(request.plan_scope()).unwrap();
    let ids: Vec<&str> = resolved
        .sources
        .iter()
        .map(|source| source.id.as_str())
        .collect();
    assert_eq!(ids, vec!["b", "a"]);
    let sources: Vec<usize> = resolved.pieces.iter().map(|piece| piece.source).collect();
    assert_eq!(sources, vec![0, 1, 0]);
    assert_eq!(resolved.pieces[2].in_pts, Pts::new(90_000));
}

#[test]
fn a_request_whose_sources_do_not_match_its_pieces_is_refused_with_a_code() {
    let a = Path::new("/media/a.mp4");
    let b = Path::new("/media/b.mp4");
    let refused = |request: ExportRequestWire| resolve_request(request.plan_scope()).unwrap_err();
    let invalid = |detail: &str| {
        ExportCommandError::with_detail(ExportErrorCode::InvalidSources, detail.to_owned())
    };

    assert_eq!(
        refused(request_of(&[("a", a)], &[])).code,
        ExportErrorCode::NoSegments
    );
    let many: Vec<(&str, i64, i64)> = (0..=MAX_EXPORT_PIECES).map(|_| ("a", 0, 90_000)).collect();
    assert_eq!(
        refused(request_of(&[("a", a)], &many)).code,
        ExportErrorCode::TooManySegments
    );
    // The limit of pieces does not depend on the count of sources (ADR 055). The pieces are in
    // source order, so their runs fit.
    let two: Vec<(&str, i64, i64)> = (0..MAX_EXPORT_PIECES)
        .map(|index| {
            let start = i64::try_from(index).unwrap() * 90_000;
            (["a", "b"][index % 2], start, start + 90_000)
        })
        .collect();
    assert!(resolve_request(request_of(&[("a", a), ("b", b)], &two).plan_scope()).is_ok());
    let mut two_too_many = two.clone();
    two_too_many.push(("a", 0, 90_000));
    assert_eq!(
        refused(request_of(&[("a", a), ("b", b)], &two_too_many)).code,
        ExportErrorCode::TooManySegments
    );
    assert_eq!(
        refused(request_of(&[], &[("a", 0, 1)])),
        invalid("no source")
    );
    assert_eq!(
        refused(request_of(&[("", a)], &[("", 0, 1)])),
        invalid("empty source id")
    );
    assert_eq!(
        refused(request_of(&[("a", a), ("a", b)], &[("a", 0, 1)])),
        invalid("duplicate source id: a")
    );
    assert_eq!(
        refused(request_of(&[("a", a)], &[("a", 0, 1), ("c", 0, 1)])),
        invalid("unknown source id: c")
    );
    assert_eq!(
        refused(request_of(&[("a", a), ("b", b)], &[("a", 0, 1)])),
        invalid("unused source id: b")
    );

    // The segment count lies between 1 and the number of pieces.
    let mut request = request_of(&[("a", a)], &[("a", 0, 1), ("a", 1, 2)]);
    for count in [0, 3] {
        request.segment_count = count;
        assert_eq!(
            refused(request.clone()).code,
            ExportErrorCode::InvalidSegmentCount
        );
    }
    request.segment_count = 2;
    assert!(resolve_request(request.plan_scope()).is_ok());

    assert_eq!(
        refused(request_of(&[("a", a)], &[("a", 5, 5)])).code,
        ExportErrorCode::InvalidSegment
    );

    // ADR 055: pieces that need more runs than `MAX_EXPORT_INPUTS` come last, because the
    // count of runs needs valid sources and In points before Out points. More pieces than the
    // limit of inputs, in reverse source order, need one run each.
    let reversed: Vec<(&str, i64, i64)> = (0..=MAX_EXPORT_INPUTS)
        .rev()
        .map(|index| {
            let start = i64::try_from(index).unwrap() * 90_000;
            ("a", start, start + 90_000)
        })
        .collect();
    assert_eq!(
        refused(request_of(&[("a", a)], &reversed)).code,
        ExportErrorCode::PiecesOutOfOrder
    );
    // Each earlier check wins over it.
    let mut with_invalid = reversed.clone();
    with_invalid[3] = ("a", 7, 7);
    assert_eq!(
        refused(request_of(&[("a", a)], &with_invalid)).code,
        ExportErrorCode::InvalidSegment
    );
    let mut count = request_of(&[("a", a)], &reversed);
    count.segment_count = 0;
    assert_eq!(refused(count).code, ExportErrorCode::InvalidSegmentCount);
    let mut unknown = reversed.clone();
    unknown[0] = ("c", 0, 1);
    assert_eq!(
        refused(request_of(&[("a", a)], &unknown)),
        invalid("unknown source id: c")
    );
    let too_many: Vec<(&str, i64, i64)> = (0..=MAX_EXPORT_PIECES)
        .rev()
        .map(|index| {
            let start = i64::try_from(index).unwrap() * 90_000;
            ("a", start, start + 90_000)
        })
        .collect();
    assert_eq!(
        refused(request_of(&[("a", a)], &too_many)).code,
        ExportErrorCode::TooManySegments
    );
}

/// The request of `count` sources, each with one piece, at the paths `/media/s<k>.mp4`.
fn request_of_sources(count: usize) -> ExportRequestWire {
    let ids: Vec<String> = (0..count).map(|index| format!("s{index}")).collect();
    let paths: Vec<PathBuf> = (0..count)
        .map(|index| PathBuf::from(format!("/media/s{index}.mp4")))
        .collect();
    let sources: Vec<(&str, &Path)> = ids
        .iter()
        .zip(&paths)
        .map(|(id, path)| (id.as_str(), path.as_path()))
        .collect();
    let pieces: Vec<(&str, i64, i64)> = ids.iter().map(|id| (id.as_str(), 0, 90_000)).collect();
    request_of(&sources, &pieces)
}

#[test]
fn a_request_of_more_sources_than_inputs_is_refused_in_the_order_of_adr_055() {
    let refused =
        |request: ExportRequestWire| resolve_request(request.plan_scope()).unwrap_err().code;
    // Each source needs one input, so an export uses at most `MAX_EXPORT_INPUTS` sources.
    assert!(resolve_request(request_of_sources(MAX_EXPORT_INPUTS).plan_scope()).is_ok());
    assert_eq!(
        refused(request_of_sources(MAX_EXPORT_INPUTS + 1)),
        ExportErrorCode::TooManySources
    );

    // The order: `tooManySegments` and `invalidSources` come before `tooManySources`.
    let mut many_pieces = request_of_sources(MAX_EXPORT_INPUTS + 1);
    while many_pieces.pieces.len() <= MAX_EXPORT_PIECES {
        many_pieces.pieces.push(piece("s0", 0, 90_000));
    }
    assert_eq!(refused(many_pieces), ExportErrorCode::TooManySegments);
    let mut unknown = request_of_sources(MAX_EXPORT_INPUTS + 1);
    unknown.pieces[5] = piece("c", 0, 90_000);
    assert_eq!(refused(unknown), ExportErrorCode::InvalidSources);
    let mut unused = request_of_sources(MAX_EXPORT_INPUTS + 1);
    unused.pieces.pop();
    unused.sources.push(ExportSourceWire {
        id: "unused".to_owned(),
        path: "/media/unused.mp4".to_owned(),
        expected_revision: None,
        audio_stream: None,
        audio_only: false,
    });
    assert_eq!(refused(unused), ExportErrorCode::InvalidSources);

    // `tooManySources` comes before `invalidSegmentCount`, `invalidSegment` and
    // `piecesOutOfOrder`.
    let mut count = request_of_sources(MAX_EXPORT_INPUTS + 1);
    count.segment_count = 0;
    assert_eq!(refused(count), ExportErrorCode::TooManySources);
    let mut empty = request_of_sources(MAX_EXPORT_INPUTS + 1);
    empty.pieces[3] = piece("s3", 7, 7);
    assert_eq!(refused(empty), ExportErrorCode::TooManySources);
    let mut reversed = request_of_sources(MAX_EXPORT_INPUTS + 1);
    for index in (1..=MAX_EXPORT_INPUTS as i64).rev() {
        reversed
            .pieces
            .push(piece("s0", index * 90_000, (index + 1) * 90_000));
    }
    assert_eq!(refused(reversed), ExportErrorCode::TooManySources);
}

#[test]
fn the_run_reports_the_segment_count_of_the_request_and_not_its_pieces() {
    let a = Path::new("/media/a.mp4");
    let mut request = request_of(&[("a", a)], &[("a", 0, 1), ("a", 1, 2), ("a", 2, 3)]);
    request.segment_count = 2;
    assert_eq!(run_facts(&request).segment_count, 2);
}

#[test]
fn preparation_runs_once_for_each_source_in_the_order_of_its_first_piece() {
    let directory = TestDirectory::new();
    let first = directory.path.join("first.mp4");
    let second = directory.path.join("second.mov");
    fs::write(&first, b"first").unwrap();
    fs::write(&second, b"second media").unwrap();
    let mut request = request_of(
        &[("first", &first), ("second", &second)],
        &[
            ("second", 0, 90_000),
            ("first", 0, 90_000),
            ("second", 90_000, 180_000),
        ],
    );
    request.segment_count = 2;
    let probed: RefCell<Vec<PathBuf>> = RefCell::new(Vec::new());
    let reads: RefCell<Vec<(PathBuf, usize)>> = RefCell::new(Vec::new());
    let mut with_audio = sample_probe();
    with_audio.audio = Some(AudioProbe {
        index: 1,
        codec: Some("aac".to_owned()),
        sample_rate: Some(48_000),
        channels: Some(2),
        start_time: None,
        duration: None,
        tagged_end: None,
        channel_layout: Some("stereo".to_owned()),
        reported_packets: None,
        holds_no_packets: false,
        time_base: None,
    });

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
        |_, source, _| {
            probed.borrow_mut().push(source.to_path_buf());
            Ok(with_audio.clone())
        },
        first_packet_unread,
        sample_rate_not_read,
        |_, source, read, _| {
            reads
                .borrow_mut()
                .push((source.to_path_buf(), read.ranges.len()));
            Ok(AudioFrames::default())
        },
    )
    .unwrap();

    // Each source is probed once, and its gaps are read inside its own pieces only.
    assert_eq!(*probed.borrow(), vec![second.clone(), first.clone()]);
    assert_eq!(
        *reads.borrow(),
        vec![(second.clone(), 2), (first.clone(), 1)]
    );
    let paths: Vec<&Path> = prepared
        .plan
        .sources
        .iter()
        .map(|source| source.path.as_path())
        .collect();
    assert_eq!(paths, vec![second.as_path(), first.as_path()]);
    assert_eq!(prepared.segment_count, 2);
    assert_eq!(start_payload("1-0", &prepared).segment_count, 2);
    assert_eq!(prepared.plan.segments.len(), 3);
}

#[test]
fn preparation_reads_every_source_before_the_flv_input_and_the_gaps_of_any() {
    // ADR 055: the inputs need the time base of every source, and the FLV step of each source
    // needs the inputs. So the revision check, the re-probe and the correction of the audio run
    // for every source first. Then the FLV input runs for every source, and then the read of the
    // gaps. Each pass has the order of the first piece of each source, and the stage names the
    // source.
    let directory = TestDirectory::new();
    let first = directory.path.join("first.mp4");
    let second = directory.path.join("second.mov");
    fs::write(&first, b"first").unwrap();
    fs::write(&second, b"second media").unwrap();
    let mut request = request_of(
        &[("first", &first), ("second", &second)],
        &[
            ("second", 0, 90_000),
            ("first", 0, 90_000),
            ("second", 90_000, 180_000),
        ],
    );
    request.segment_count = 2;
    let stage = PreparationStageCell::default();
    let seen: RefCell<Vec<(&str, PreparationStage, Option<usize>)>> = RefCell::new(Vec::new());
    let note = |step: &'static str| {
        let (current, source) = stage.read();
        seen.borrow_mut().push((step, current, source));
    };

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
            Ok(FfmpegPaths {
                ffmpeg: directory.path.join("ffmpeg"),
                ffprobe: directory.path.join("ffprobe"),
                origin: ExecutableOrigin::Path,
            })
        },
        |_, _, _| {
            note("probe");
            Ok(sample_probe_with_audio())
        },
        |ffprobe, source, index, cancel| {
            note("packet");
            first_packet_unread(ffprobe, source, index, cancel)
        },
        sample_rate_not_read,
        |_, _, _, _| {
            note("gaps");
            Ok(AudioFrames::default())
        },
    )
    .unwrap();

    assert_eq!(
        seen.into_inner(),
        vec![
            ("probe", PreparationStage::ReProbe, Some(0)),
            ("packet", PreparationStage::AudioReads, Some(0)),
            ("probe", PreparationStage::ReProbe, Some(1)),
            ("packet", PreparationStage::AudioReads, Some(1)),
            ("gaps", PreparationStage::AudioReads, Some(0)),
            ("gaps", PreparationStage::AudioReads, Some(1)),
        ]
    );
    assert_eq!(stage.current(), PreparationStage::Arguments);
}

/// Write an FLV of 20 s with a keyframe each 2 s, which the reader of ADR 046 can locate and no
/// decoder reads, as `name` in `directory`.
fn write_recording(directory: &TestDirectory, name: &str) -> PathBuf {
    let path = directory.path.join(name);
    let recording = crate::flv::test_support::recording(&Default::default());
    fs::write(&path, recording.bytes).unwrap();
    path
}

#[test]
fn the_flv_inputs_of_all_sources_come_before_the_first_read_of_the_gaps() {
    // ADR 097: a search for the slices of an FLV source reports no progress, so it does not run
    // between two reads. Each piece starts at 0 s, so each slice is the first one of its file,
    // which the slice check does not open.
    let directory = TestDirectory::new();
    let first = write_recording(&directory, "first.flv");
    let second = write_recording(&directory, "second.flv");
    let request = request_of(
        &[("first", &first), ("second", &second)],
        &[
            ("second", 0, 2_000),
            ("first", 0, 3_000),
            ("second", 0, 4_000),
        ],
    );
    let stage = PreparationStageCell::default();
    let seen = RefCell::new(Vec::new());

    let prepared = prepare_export_with(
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
        |_, _, _| Ok(recording_probe()),
        first_packet_unread,
        sample_rate_not_read,
        |_, source, read, _| {
            let (input, work) = read.flv.expect("the source has its FLV input");
            let progress = stage.check_progress().expect("the ranges are known");
            seen.borrow_mut().push((
                source.to_path_buf(),
                input.slices[0].head_name.clone(),
                ["h0.flv", "h1.flv"].map(|head| work.join(head).is_file()),
                (progress.read_us, progress.total_us),
                stage.read(),
            ));
            Ok(AudioFrames::default())
        },
    )
    .unwrap();

    let audio_reads = PreparationStage::AudioReads;
    assert_eq!(
        seen.into_inner(),
        [
            (
                second,
                "h0.flv".to_owned(),
                [true, true],
                (0, 31_000_000),
                (audio_reads, Some(0)),
            ),
            (
                first,
                "h1.flv".to_owned(),
                [true, true],
                (16_000_000, 31_000_000),
                (audio_reads, Some(1)),
            ),
        ]
    );
    let slices = |source: usize| {
        let input = prepared.plan.sources[source].flv_input.as_ref();
        input.map(FlvInput::head_names)
    };
    assert_eq!(slices(0), Some(vec!["h0.flv"; 2]));
    assert_eq!(slices(1), Some(vec!["h1.flv"]));
}

/// Prepare `request`, whose FLV sources are recordings with [`recording_probe`], with `ffprobe`
/// for the checks of the slices and with the audio frames of `frames`.
#[cfg(unix)]
fn prepare_recordings(
    directory: &TestDirectory,
    request: &ExportRequestWire,
    ffprobe: &Path,
    probe: &MediaProbe,
    frames: &AudioFrames,
) -> PreparedExport {
    prepare_export_with(
        PrepareRequest {
            request,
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
                ffprobe: ffprobe.to_path_buf(),
                origin: ExecutableOrigin::Path,
            })
        },
        |_, source, _| {
            Ok(match source.extension().and_then(|kind| kind.to_str()) {
                Some("flv") => probe.clone(),
                _ => sample_probe_with_audio(),
            })
        },
        first_packet_unread,
        sample_rate_not_read,
        |_, _, _, _| Ok(frames.clone()),
    )
    .unwrap()
}

/// The inputs of a command that open a slice.
#[cfg(unix)]
fn slices_of(arguments: &[String]) -> Vec<&str> {
    let arguments = arguments.iter().map(String::as_str);
    arguments
        .filter(|argument| argument.starts_with("concat:"))
        .collect()
}

#[cfg(unix)]
#[test]
fn the_heads_of_all_sources_have_their_own_names_in_each_command() {
    // Two FLV sources with a known change at 10 s, and a source that is not an FLV between
    // them.
    let (bytes, keys) =
        changed_recording(100, &[(5, Place::InFrontOfKey, Config::Audio(MONO_44K))]);
    for first_refused in [false, true] {
        let directory = TestDirectory::new();
        let [a, b, c] = ["a.flv", "b.mp4", "c.flv"].map(|name| directory.path.join(name));
        fs::write(&a, &bytes).unwrap();
        fs::write(&b, b"media").unwrap();
        fs::write(&c, &bytes).unwrap();
        // The slices start at the keyframes 1 and 6. The later one comes first for `c`.
        let request = request_of(
            &[("a", &a), ("b", &b), ("c", &c)],
            &[
                ("a", 8_000, 9_000),
                ("b", 0, 90_000),
                ("c", 17_000, 18_000),
                ("a", 17_000, 18_000),
                ("c", 8_000, 9_000),
            ],
        );
        // Both checks of the first slice of `a` fail when `first_refused`.
        let refused = [(1, FakeProbe::NO_PICTURE), (2, FakeProbe::NO_PICTURE)];
        let answers = if first_refused { &refused[..] } else { &[] };
        let ffprobe = FakeProbe::new(&directory.path, answers);
        let prepared = prepare_recordings(
            &directory,
            &request,
            &ffprobe.path,
            &recording_probe(),
            &AudioFrames::default(),
        );
        let slice = |head: &str, key: usize, source: &Path| {
            format!(
                "concat:{head}|subfile,,start,{},end,{},,:{}",
                keys[key],
                bytes.len(),
                source.display()
            )
        };
        // The numbers behind the three indices go to the further heads in the order of the
        // sources. A source that keeps the input seek takes none.
        let expected = if first_refused {
            vec![slice("h3.flv", 6, &c), slice("h2.flv", 1, &c)]
        } else {
            vec![
                slice("h0.flv", 1, &a),
                slice("h4.flv", 6, &c),
                slice("h3.flv", 6, &a),
                slice("h2.flv", 1, &c),
            ]
        };
        assert_eq!(slices_of(&prepared.arguments), expected);
        let audio = prepared.audio_arguments.as_deref().unwrap();
        assert_eq!(slices_of(audio), expected);
        for (name, audio) in [("h2.flv", STEREO_48K), ("h3.flv", MONO_44K)] {
            let head = fs::read(prepared.work.file_path(name)).unwrap();
            assert_eq!(head[head.len() - 6..head.len() - 4], audio, "{name}");
        }
    }
}

/// Prepare the copy of the audio of the second from `start` of an FLV with the bytes `bytes`
/// and the probe `probe`, whose audio covers that second.
#[cfg(unix)]
fn prepare_copy_of_recording(
    directory: &TestDirectory,
    bytes: &[u8],
    probe: &MediaProbe,
    streams: ExportStreams,
    start: i64,
) -> PreparedExport {
    let source = directory.path.join("live.flv");
    fs::write(&source, bytes).unwrap();
    let request = ExportRequestWire {
        audio_mode: ExportAudioMode::Copy,
        streams,
        ..request_of(
            &[("live", &source)],
            &[("live", start * 1_000, (start + 1) * 1_000)],
        )
    };
    let front = vec![ffmpeg::AudioGap {
        from: None,
        to: Rational::new(start * 100 - 1, 100).unwrap(),
    }];
    let frames = AudioFrames {
        gaps: front.clone(),
        fine_gaps: front,
        end: Rational::new(start * 100 + 101, 100),
        longest_frame: Rational::new(1024, 48_000),
        formats: Vec::new(),
    };
    let ffprobe = FakeProbe::new(&directory.path, &[]);
    prepare_recordings(directory, &request, &ffprobe.path, probe, &frames)
}

#[cfg(unix)]
#[test]
fn a_copy_refuses_a_head_with_another_audio_configuration_than_the_first_one() {
    use crate::ffmpeg::export::copy::CopyRefusal::OtherAudioConfig;
    // Three parts of 48000 Hz, 44100 Hz and 48000 Hz, which change at 6 s and at 12 s. The
    // slice of a piece starts up to 7 s in front of it.
    let parts = [
        (3, Place::InFrontOfKey, Config::Audio(MONO_44K)),
        (6, Place::InFrontOfKey, Config::Audio(STEREO_48K)),
    ];
    // A change of the picture alone, and the audio configuration of the start once more.
    let picture = [
        (3, Place::InFrontOfKey, Config::Video(1)),
        (3, Place::InFrontOfKey, Config::Audio(STEREO_48K)),
    ];
    // MP3 has no configuration.
    let without_config = |bytes: Vec<u8>| {
        let mut bytes = bytes;
        // The header, the tag of the video configuration, and then the tag of the audio.
        let audio = 13 + 11 + 9 + 4;
        assert_eq!(bytes[audio..audio + 4], [8, 0, 0, 4]);
        bytes.drain(audio..audio + 11 + 4 + 4);
        bytes
    };
    let mut mp3 = recording_probe();
    mp3.audio.as_mut().unwrap().codec = Some("mp3".to_owned());
    // A server can write the first audio configuration behind the first video frame, or later.
    let late_audio = |gop: u32, change: &[(u32, Place, Config)]| {
        let first = (gop, Place::BehindKey, Config::Audio(STEREO_48K));
        without_config(changed_recording(100, &[&[first], change].concat()).0)
    };
    for (bytes, probe, start, refusal) in [
        // The piece lies in the third part, and its slice starts in the second one.
        (
            changed_recording(100, &parts).0,
            recording_probe(),
            14,
            Some(OtherAudioConfig),
        ),
        // The slice of the same part starts in the third part.
        (
            changed_recording(100, &parts).0,
            recording_probe(),
            18,
            None,
        ),
        (
            changed_recording(100, &picture).0,
            recording_probe(),
            14,
            None,
        ),
        (without_config(changed_recording(100, &[]).0), mp3, 14, None),
        // The slice lies behind that first configuration, or it is the start of the file.
        (late_audio(0, &[]), recording_probe(), 14, None),
        (late_audio(0, &[]), recording_probe(), 1, None),
        // The slice starts at 2 s, and the first configuration comes behind the keyframe at 4
        // s.
        (late_audio(2, &[]), recording_probe(), 8, None),
        // Another configuration behind the first one, at 6 s.
        (
            late_audio(0, &parts[..1]),
            recording_probe(),
            14,
            Some(OtherAudioConfig),
        ),
    ] {
        for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
            let directory = TestDirectory::new();
            let prepared = prepare_copy_of_recording(&directory, &bytes, &probe, streams, start);
            assert_eq!(
                prepared.plan.audio_copy_refusal, refusal,
                "{start} {streams:?}"
            );
            assert_eq!(prepared.plan.copied_audio.is_some(), refusal.is_none());
            // The copy opens the slice of the piece with the head of that slice.
            let input = prepared.plan.sources[0].flv_input.as_ref().unwrap();
            let url = input.url(&input.slices[0], &directory.path.join("live.flv"));
            assert!(url.starts_with("concat:h0.flv|subfile,,start,"), "{url}");
            let audio = prepared.audio_arguments.as_deref();
            assert_eq!(
                slices_of(audio.unwrap_or(&prepared.arguments)),
                [url.as_str()]
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn a_stop_in_the_flv_input_of_any_source_starts_no_read_of_the_gaps() {
    use std::os::unix::fs::PermissionsExt;

    // The pieces of the source `slow` and of each source behind it start a later slice, so the
    // slice check runs ffprobe for them. This ffprobe says that it runs, and then it does not
    // end. So the check of the source `slow` must be the first one.
    for slow in [0, 1] {
        let directory = TestDirectory::new();
        let first = write_recording(&directory, "first.flv");
        let second = write_recording(&directory, "second.flv");
        let ffprobe = directory.path.join("ffprobe");
        let runs = directory.path.join("ffprobe.runs");
        let script = "#!/bin/sh\n: > \"$0.runs\"\nexec /bin/sleep 60\n";
        fs::write(&ffprobe, script).unwrap();
        fs::set_permissions(&ffprobe, fs::Permissions::from_mode(0o755)).unwrap();
        let start = |source: usize| if source >= slow { 12_000 } else { 0 };
        let mut request = request_of(
            &[("first", &first), ("second", &second)],
            &[("first", start(0), 14_000), ("second", start(1), 14_000)],
        );
        // An export with video also runs ffprobe for the pictures of a source.
        request.streams = ExportStreams::AudioOnly;
        let stage = PreparationStageCell::default();
        let cancel = AtomicBool::new(false);
        let reads = RefCell::new(Vec::new());

        let (answer, stopped_in) = std::thread::scope(|scope| {
            let stopper = scope.spawn(|| {
                let deadline = Instant::now() + Duration::from_secs(20);
                while !runs.exists() && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(1));
                }
                let stopped_in = stage.read();
                cancel.store(true, Ordering::SeqCst);
                stopped_in
            });
            let answer = prepare_export_with(
                PrepareRequest {
                    request: &request,
                    app_data_directory: &directory.path,
                    cache_directory: &directory.path.join("cache"),
                    cancel: &cancel,
                    preview_windows: &PreviewWindows::default(),
                    stage: &stage,
                    graph_file: &slash_graph_file,
                    front_graph: &no_front_graphs,
                    fault: &no_fault,
                },
                |_| {
                    Ok(FfmpegPaths {
                        ffmpeg: directory.path.join("ffmpeg"),
                        ffprobe: ffprobe.clone(),
                        origin: ExecutableOrigin::Path,
                    })
                },
                |_, _, _| Ok(recording_probe()),
                first_packet_unread,
                sample_rate_not_read,
                |_, source, _, _| {
                    reads.borrow_mut().push(source.to_path_buf());
                    Ok(AudioFrames::default())
                },
            );
            (answer, stopper.join().unwrap())
        });

        assert_eq!(answer.unwrap_err().code, ExportErrorCode::Canceled);
        assert_eq!(stopped_in, (PreparationStage::FlvInput, Some(slow)));
        assert_eq!(reads.into_inner(), [] as [PathBuf; 0]);
        // The ranges come behind the FLV inputs, so the check has no total yet.
        assert_eq!(stage.check_progress(), None);
    }
}

#[test]
fn a_stop_ends_the_preparation_before_the_next_source_of_each_pass() {
    // The Stop comes while one step runs, and that step still gives its answer. The stage shows
    // that no later step started.
    let audio_reads = PreparationStage::AudioReads;
    for (stop_in, reads, stage_at_the_end) in [
        // The last step of the first pass, in front of the second pass.
        ("packet second", 0, (audio_reads, Some(1))),
        // Between two reads of the third pass, and behind the last one.
        ("gaps first", 1, (audio_reads, Some(0))),
        ("gaps second", 2, (audio_reads, Some(1))),
    ] {
        let directory = TestDirectory::new();
        let first = directory.path.join("first.mp4");
        let second = directory.path.join("second.mp4");
        fs::write(&first, b"first").unwrap();
        fs::write(&second, b"second").unwrap();
        let request = request_of(
            &[("first", &first), ("second", &second)],
            &[("first", 0, 90_000), ("second", 0, 90_000)],
        );
        let stage = PreparationStageCell::default();
        let cancel = AtomicBool::new(false);
        let gap_reads = Cell::new(0);
        let step = |name: &str, source: &Path| {
            let source = source.file_stem().unwrap().to_string_lossy();
            if format!("{name} {source}") == stop_in {
                cancel.store(true, Ordering::SeqCst);
            }
        };

        let error = prepare_export_with(
            PrepareRequest {
                request: &request,
                app_data_directory: &directory.path,
                cache_directory: &directory.path.join("cache"),
                cancel: &cancel,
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
            |_, _, _| Ok(sample_probe_with_audio()),
            |ffprobe, source, index, cancel| {
                step("packet", source);
                first_packet_unread(ffprobe, source, index, cancel)
            },
            sample_rate_not_read,
            |_, source, _, _| {
                gap_reads.set(gap_reads.get() + 1);
                step("gaps", source);
                Ok(AudioFrames::default())
            },
        )
        .unwrap_err();

        assert_eq!(error.code, ExportErrorCode::Canceled, "{stop_in}");
        assert_eq!(gap_reads.get(), reads, "{stop_in}");
        assert_eq!(stage.read(), stage_at_the_end, "{stop_in}");
    }
}

#[test]
fn the_sources_of_a_preparation_share_the_time_of_the_reads_of_the_gaps() {
    let directory = TestDirectory::new();
    let first = directory.path.join("first.mp4");
    let second = directory.path.join("second.mp4");
    fs::write(&first, b"first").unwrap();
    fs::write(&second, b"second").unwrap();
    let request = request_of(
        &[("first", &first), ("second", &second)],
        &[("first", 0, 90_000), ("second", 0, 90_000)],
    );
    let stage = PreparationStageCell::default();
    let limits = RefCell::new(Vec::new());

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
            Ok(FfmpegPaths {
                ffmpeg: directory.path.join("ffmpeg"),
                ffprobe: directory.path.join("ffprobe"),
                origin: ExecutableOrigin::Path,
            })
        },
        |_, _, _| Ok(sample_probe_with_audio()),
        first_packet_unread,
        sample_rate_not_read,
        |_, _, read, _| {
            limits.borrow_mut().push(read.timeout.as_secs());
            // Stands for a read of 12 hours.
            stage.long_reads().extra = LONG_READ_EXTRA_TIME;
            Ok(AudioFrames::default())
        },
    )
    .unwrap();

    assert_eq!(limits.into_inner(), vec![31, 30]);
}

#[test]
fn the_check_of_the_audio_counts_the_sources_that_the_preparation_reads() {
    let directory = TestDirectory::new();
    let names = ["first", "silent", "failed", "slow"];
    let paths = names.map(|name| directory.path.join(format!("{name}.mp4")));
    for path in &paths {
        fs::write(path, b"media").unwrap();
    }
    let sources: Vec<(&str, &Path)> = names
        .into_iter()
        .zip(paths.iter().map(PathBuf::as_path))
        .collect();
    // The range of each piece starts 17 s in front of it and ends 12 s behind it, and the first
    // range of each source has no start. The first two ranges of the first source join from 0 s
    // to 20 s, and the range from 43 s stays alone.
    let second = 90_000;
    let request = request_of(
        &sources,
        &[
            ("first", 0, 2 * second),
            ("silent", 0, 3 * second),
            ("first", 6 * second, 8 * second),
            ("first", 60 * second, 61 * second),
            ("failed", 0, 4 * second),
            ("slow", second, 2 * second),
        ],
    );
    let stage = PreparationStageCell::default();
    let seen = RefCell::new(Vec::new());
    let note = |step: String| {
        let progress = stage.check_progress();
        seen.borrow_mut().push((
            step,
            progress.map(|progress| (progress.read_us, progress.total_us)),
        ));
    };
    let name_of = |path: &Path| path.file_stem().unwrap().to_string_lossy().into_owned();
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
            Ok(FfmpegPaths {
                ffmpeg: directory.path.join("ffmpeg"),
                ffprobe: directory.path.join("ffprobe"),
                origin: ExecutableOrigin::Path,
            })
        },
        |_, source, _| {
            note(format!("probe {}", name_of(source)));
            Ok(MediaProbe {
                audio: (name_of(source) != "silent")
                    .then(|| sample_probe_with_a_missed_audio_start().audio)
                    .flatten(),
                ..sample_probe_with_a_missed_audio_start()
            })
        },
        first_packet_unread,
        sample_rate_not_read,
        |_, source, read, _| {
            let name = name_of(source);
            note(format!("read {name}"));
            read.check.read_to(1);
            note(format!("1 s of {name}"));
            match name.as_str() {
                "failed" => Err(ProbeError::ProcessFailed {
                    code: Some(1),
                    stderr: Vec::new(),
                }),
                "slow" => Err(ProbeError::TimedOut {
                    timeout: read.timeout,
                    stderr: Vec::new(),
                }),
                _ => Ok(AudioFrames::default()),
            }
        },
    )
    .unwrap();
    note("end".to_owned());

    // 20 s and 30 s of the first source, 16 s of the one that fails, and 14 s of the slow one.
    let total = 80_000_000;
    let step = |step: &str, read| (step.to_owned(), Some((read, total)));
    assert_eq!(
        seen.into_inner(),
        [
            ("probe first".to_owned(), None),
            ("probe silent".to_owned(), None),
            ("probe failed".to_owned(), None),
            ("probe slow".to_owned(), None),
            step("read first", 0),
            step("1 s of first", 1_000_000),
            step("read failed", 50_000_000),
            step("1 s of failed", 51_000_000),
            step("read slow", 66_000_000),
            step("1 s of slow", 67_000_000),
            step("end", total),
        ]
    );
}

#[test]
fn a_preparation_that_reads_no_audio_has_no_check() {
    let no_audio = |streams, probe: MediaProbe, pieces: &[(i64, i64)]| {
        let inputs: Vec<Vec<SegmentBoundary>> = pieces
            .iter()
            .map(|&(start, end)| {
                vec![SegmentBoundary {
                    source: 0,
                    in_pts: Pts::new(start),
                    out_pts: Pts::new(end),
                }]
            })
            .collect();
        gap_ranges(&probe, &inputs, false, streams).is_none()
    };
    let both = ExportStreams::VideoAndAudio;
    let piece = [(0, 90_000)];
    assert!(!no_audio(both, sample_probe_with_audio(), &piece));
    assert!(no_audio(
        ExportStreams::VideoOnly,
        sample_probe_with_audio(),
        &piece
    ));
    assert!(no_audio(both, sample_probe(), &piece));
    assert!(no_audio(
        both,
        sample_probe_with_an_empty_audio_track_marked(),
        &piece
    ));
    let mut probe = sample_probe_with_audio();
    probe.audio.as_mut().unwrap().sample_rate = None;
    assert!(no_audio(both, probe, &piece));
    assert!(no_audio(both, sample_probe_with_audio(), &[]));
    assert!(no_audio(
        both,
        sample_probe_with_audio(),
        &[(0, 90_000), (5, 5)]
    ));
    assert!(no_audio(
        both,
        sample_probe_with_audio(),
        &vec![(0, 90_000); MAX_EXPORT_PIECES + 1]
    ));
}

/// [`sample_probe_with_audio`] with a stream that the preparation found to hold no packets.
fn sample_probe_with_an_empty_audio_track_marked() -> MediaProbe {
    let mut probe = sample_probe_with_audio();
    probe.audio.as_mut().unwrap().holds_no_packets = true;
    probe
}

#[test]
fn pieces_out_of_order_are_refused_before_ffmpeg_is_discovered() {
    // More pieces than `MAX_EXPORT_INPUTS`, in reverse source order: one run for each piece.
    let directory = TestDirectory::new();
    let source = directory.path.join("source.mp4");
    fs::write(&source, b"media").unwrap();
    let mut request = request_expecting(&source, None);
    request.pieces = (0..=MAX_EXPORT_INPUTS)
        .rev()
        .map(|index| {
            let start = i64::try_from(index).unwrap() * 90_000;
            piece("source", start, start + 90_000)
        })
        .collect();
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
        |_| -> Result<FfmpegPaths, LocateError> { panic!("a refused request discovers no ffmpeg") },
        |_, _, _| -> Result<MediaProbe, ProbeError> { panic!("a refused request probes nothing") },
        first_packet_unread,
        sample_rate_not_read,
        no_audio_gaps,
    )
    .unwrap_err();
    assert_eq!(error.code, ExportErrorCode::PiecesOutOfOrder);
    assert_eq!(error.detail, None);
    // The same pieces in source order read one input.
    request.pieces.reverse();
    assert!(resolve_request(request.plan_scope()).is_ok());
}

#[test]
fn a_revision_mismatch_of_a_later_source_names_that_source() {
    let directory = TestDirectory::new();
    let first = directory.path.join("first.mp4");
    let second = directory.path.join("second.mov");
    fs::write(&first, b"first").unwrap();
    fs::write(&second, b"second media").unwrap();
    let mut request = request_of(
        &[("first", &first), ("second", &second)],
        &[("first", 0, 90_000), ("second", 0, 90_000)],
    );
    request.sources[0].expected_revision = Some(revision_of(&first));
    request.sources[1].expected_revision = Some(ExpectedSourceRevisionWire {
        size: 1,
        mtime: 1_700_000_000,
    });
    let probed = Cell::new(0);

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
            probed.set(probed.get() + 1);
            Ok(sample_probe())
        },
        first_packet_unread,
        sample_rate_not_read,
        no_audio_gaps,
    )
    .unwrap_err();

    assert_eq!(error.code, ExportErrorCode::SourceRevisionMismatch);
    assert_eq!(error.detail.as_deref(), Some("second"));
    // The first source passed its check and was probed; the second was not.
    assert_eq!(probed.get(), 1);
}

#[test]
fn the_time_limit_of_preparation_grows_with_the_number_of_sources() {
    let limits = |sources: usize| PreparationLimits::PRODUCTION.for_sources(sources).timeout;
    assert_eq!(limits(1), PREPARATION_TIMEOUT);
    assert_eq!(limits(0), PREPARATION_TIMEOUT);
    assert_eq!(limits(3), PREPARATION_TIMEOUT * 3);
    assert_eq!(PREPARATION_TIMEOUT, Duration::from_secs(180));
    let limits = PreparationLimits::PRODUCTION.for_sources(4);
    assert_eq!(limits.grace, PREPARATION_CANCEL_GRACE);
    assert_eq!(limits.poll, PREPARATION_POLL);
}
