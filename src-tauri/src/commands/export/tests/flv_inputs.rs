//! The slices that an export reads from an FLV source (ADR 098): the checks of a slice, the scan
//! that finds another head for it, and the time that they can take.

use super::*;

/// The input of the slice of `source` from its keyframe at 2 s, with the head of `head_of`
/// written to the directory `name` of `directory`, which stands for the work directory, and
/// the path of that directory.
fn real_input(
    directory: &TestDirectory,
    name: &str,
    source: &Path,
    head_of: &Path,
) -> (FlvInput, PathBuf) {
    let reader = crate::flv::FlvSource::open(source, None).unwrap();
    let offset = reader.locate(2_000, None).unwrap().0.keyframe.offset;
    let head = crate::flv::FlvSource::open(head_of, None).unwrap();
    let head_offset = if head_of == source {
        offset
    } else {
        head.head().first_frame_offset
    };
    let work_directory = directory.path.join(name);
    fs::create_dir_all(&work_directory).unwrap();
    let size = fs::metadata(source).unwrap().len();
    let input = FlvInput {
        first_frame_offset: reader.head().first_frame_offset,
        ..FlvInput::with_one_head(0, size, &[offset, offset])
    };
    fs::write(
        input.slices[0].head_path(&work_directory),
        head.head_bytes_at(head_offset),
    )
    .unwrap();
    (input, work_directory)
}

/// The answer of a search for an FLV input, without its reader.
fn input_alone(
    found: Result<Option<LocatedFlvInput>, ExportCommandError>,
) -> Result<Option<FlvInput>, ExportCommandError> {
    Ok(found?.map(|located| located.input))
}

/// The checks of the slices of `source`, whose heads are in `work`. They read the audio stream
/// 1 when `reads_audio`.
fn slice_checks<'a>(
    ffprobe: &'a Path,
    work: &'a Path,
    source: &'a Path,
    probe: &'a MediaProbe,
    reads_audio: bool,
    cancel: &'a AtomicBool,
) -> SliceChecks<'a> {
    SliceChecks {
        ffprobe,
        work_directory: work,
        source,
        probe,
        audio: reads_audio.then_some(1),
        any_size_after_scan: false,
        has_other_size: false,
        crops_on_the_left: &|| false,
        cancel,
        left: ffmpeg::PROBE_TIMEOUT,
    }
}

/// The first check of each slice of `input`.
fn first_check(mut checks: SliceChecks<'_>, input: &FlvInput) -> Result<(), SliceCheck> {
    let slices = input.slices.iter().cloned().collect();
    check_slices(input, &slices, |input, slice| checks.first(input, slice))
}

/// The second check of each slice of `input`.
fn second_check(mut checks: SliceChecks<'_>, input: &FlvInput) -> Result<(), SliceCheck> {
    let slices = input.slices.iter().cloned().collect();
    check_slices(input, &slices, |input, slice| checks.second(input, slice))
}

#[test]
fn the_slice_check_refuses_a_slice_that_decodes_with_the_configuration_of_another_part() {
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let wide = directory.path.join("wide.flv");
    let small = directory.path.join("small.flv");
    write_real_flv(&ffmpeg, &wide, "320x180", 48_000);
    write_real_flv(&ffmpeg, &small, "160x90", 48_000);
    let probe = ffmpeg::probe_media(&ffprobe, &small).unwrap();
    assert!(probe.audio.is_some());
    let cancel = AtomicBool::new(false);

    let (own, own_work) = real_input(&directory, "own", &small, &small);
    let checks_in = |work| slice_checks(&ffprobe, work, &small, &probe, true, &cancel);
    assert!(first_check(checks_in(&own_work), &own).is_ok());
    assert!(second_check(checks_in(&own_work), &own).is_ok());

    // The head of another recording holds the decoder configuration of another picture
    // size, as the head of a file holds before a reconnect that no read has seen.
    let (foreign, foreign_work) = real_input(&directory, "foreign", &small, &wide);
    for refused in [
        first_check(checks_in(&foreign_work), &foreign),
        second_check(checks_in(&foreign_work), &foreign),
    ] {
        let Err(SliceCheck::Refused { offset, .. }) = refused else {
            panic!("the slice with the head of another picture was not refused");
        };
        assert_eq!(offset, foreign.slices[0].offset);
    }

    cancel.store(true, Ordering::SeqCst);
    for canceled in [
        first_check(checks_in(&own_work), &own),
        second_check(checks_in(&own_work), &own),
    ] {
        assert!(matches!(canceled, Err(SliceCheck::Canceled)));
    }
}

#[test]
fn only_a_head_from_a_scan_can_give_the_pictures_another_size() {
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    // Both sizes have the same coded pictures, and the decoder cuts off other rows.
    let directory = TestDirectory::new();
    let high = directory.path.join("high.flv");
    let low = directory.path.join("low.flv");
    write_real_flv(&ffmpeg, &high, "160x96", 48_000);
    write_real_flv(&ffmpeg, &low, "160x82", 48_000);
    let probe = ffmpeg::probe_media(&ffprobe, &high).unwrap();
    let cancel = AtomicBool::new(false);

    // The head is from an earlier change, and no read has seen the later one.
    let (old, work) = real_input(&directory, "old", &high, &low);
    let checks = || slice_checks(&ffprobe, &work, &high, &probe, false, &cancel);
    let start = checks()
        .decode(&old, &old.slices[0], None, CHECKED_VIDEO_PACKETS)
        .unwrap();
    assert!(start.clean);
    assert_eq!(start.picture, Some((160, 82)));

    let export = || SliceChecks {
        any_size_after_scan: true,
        ..checks()
    };
    for refused in [
        first_check(checks(), &old),
        first_check(export(), &old),
        // A caller that reads no sizes needs a picture of the size of the probe.
        second_check(checks(), &old),
    ] {
        assert!(matches!(refused, Err(SliceCheck::Refused { .. })));
    }
    assert!(second_check(export(), &old).is_ok());
}

#[test]
fn the_slice_check_refuses_audio_that_decodes_with_the_rate_of_another_part() {
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    // The same picture, so the video decodes cleanly with either head. A raw AAC frame does
    // not carry its rate, so the audio decodes with no error at the rate of the head. A file
    // that starts at 44100 Hz has that rate in the head of its start. After a change to 48000
    // Hz that no read has seen, the tags of a slice advance by 1024 samples at 48000 Hz.
    let directory = TestDirectory::new();
    let low = directory.path.join("low.flv");
    let high = directory.path.join("high.flv");
    write_real_flv(&ffmpeg, &low, "160x90", 44_100);
    write_real_flv(&ffmpeg, &high, "160x90", 48_000);
    let cancel = AtomicBool::new(false);
    // The probe reads the start of the file, so it has the rate of that start. A slice behind
    // the change passes with its own head all the same: the check takes the rate of the slice,
    // and it does not look at the count of the channels (ADR 098).
    let mut probe = ffmpeg::probe_media(&ffprobe, &low).unwrap();
    let audio = probe.audio.as_mut().unwrap();
    assert_eq!((audio.sample_rate, audio.channels), (Some(44_100), Some(1)));
    audio.channels = Some(2);
    let checks_in =
        |work, reads_audio| slice_checks(&ffprobe, work, &high, &probe, reads_audio, &cancel);
    let (own, own_work) = real_input(&directory, "own", &high, &high);
    let passed = first_check(checks_in(&own_work, true), &own);
    assert!(passed.is_ok(), "{passed:?}");
    let (foreign, foreign_work) = real_input(&directory, "foreign", &high, &low);
    let Err(SliceCheck::Refused { reason, .. }) =
        first_check(checks_in(&foreign_work, true), &foreign)
    else {
        panic!("the slice with the head of another rate was not refused");
    };
    // The picture decodes cleanly, so the timing of the audio refused the slice.
    assert!(reason.contains("picture true, audio false"), "{reason}");
    // An export without audio does not check it.
    assert!(first_check(checks_in(&foreign_work, false), &foreign).is_ok());
    // Behind a complete scan, the times of the audio do not count.
    assert!(second_check(checks_in(&foreign_work, true), &foreign).is_ok());
}

#[test]
fn a_damaged_audio_packet_does_not_refuse_the_second_check() {
    use crate::flv::tag::TagKind;
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let source = directory.path.join("damaged.flv");
    write_real_flv(&ffmpeg, &source, "160x90", 48_000);
    let probe = ffmpeg::probe_media(&ffprobe, &source).unwrap();
    // Damage the first audio frame of the slice from 2 s, and keep its tag and its two bytes in
    // front of the packet.
    let reader = crate::flv::FlvSource::open(&source, None).unwrap();
    let keyframe = reader.locate(2_000, None).unwrap().0.keyframe;
    let mut tag = reader.tag_at(keyframe.offset).unwrap().unwrap();
    while tag.header.kind != TagKind::Audio {
        tag = reader.tag_at(tag.end()).unwrap().unwrap();
    }
    let mut bytes = fs::read(&source).unwrap();
    bytes[tag.offset as usize + 13..tag.end() as usize - 4].fill(0xFF);
    fs::write(&source, bytes).unwrap();

    let (input, work) = real_input(&directory, "own", &source, &source);
    let cancel = AtomicBool::new(false);
    for reads_audio in [true, false] {
        let checks = || slice_checks(&ffprobe, &work, &source, &probe, reads_audio, &cancel);
        // ffprobe decodes the audio to find the streams, so it reports the packet in each run.
        let first = first_check(checks(), &input);
        assert!(
            matches!(first, Err(SliceCheck::Refused { .. })),
            "{first:?}"
        );
        let second = second_check(checks(), &input);
        assert!(second.is_ok(), "{second:?}");
    }
}

#[test]
fn the_second_check_refuses_a_slice_without_an_audio_stream_only_when_the_job_reads_audio() {
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let source = directory.path.join("source.flv");
    let silent = directory.path.join("silent.flv");
    write_real_flv(&ffmpeg, &source, "160x90", 48_000);
    let status = crate::procutil::command_without_console(&ffmpeg)
        .args(["-v", "error", "-i"])
        .arg(&source)
        .args(["-an", "-c", "copy"])
        .arg(&silent)
        .status()
        .unwrap();
    assert!(status.success());
    // The probe of the file found the audio stream 1, and this part of the file has no audio.
    let probe = ffmpeg::probe_media(&ffprobe, &source).unwrap();
    assert_eq!(probe.audio.as_ref().map(|audio| audio.index), Some(1));
    let cancel = AtomicBool::new(false);
    let (input, work) = real_input(&directory, "silent", &silent, &silent);
    let checks = |reads_audio| slice_checks(&ffprobe, &work, &silent, &probe, reads_audio, &cancel);
    let Err(SliceCheck::Refused { offset, reason }) = second_check(checks(true), &input) else {
        panic!("the slice without an audio stream was not refused");
    };
    assert_eq!(offset, input.slices[0].offset);
    assert!(reason.contains("has no audio stream 1"), "{reason}");
    let passed = second_check(checks(false), &input);
    assert!(passed.is_ok(), "{passed:?}");
}

#[test]
fn the_audio_gaps_read_through_the_slices_agree_with_the_read_by_seek() {
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let source = directory.path.join("source.flv");
    write_real_flv(&ffmpeg, &source, "160x90", 48_000);
    let (input, work_directory) = real_input(&directory, "own", &source, &source);
    let ranges = [
        (Rational::new(5, 2).unwrap(), Rational::new(3, 1).unwrap()),
        (Rational::new(2, 1).unwrap(), Rational::new(5, 2).unwrap()),
    ];
    let read = |flv: Option<(&FlvInput, &Path)>| {
        ffmpeg::probe_audio_gaps(
            &ffprobe,
            &source,
            &AudioGapRead {
                stream_index: 1,
                sample_rate: 48_000,
                ranges: &ranges.map(|(start, end)| (Some(start), end)),
                counted: &ranges.map(|(start, end)| (Some(start), end)),
                input_ends: &[],
                min_gap: Rational::new(1, 100).unwrap(),
                flv,
                timeout: ffmpeg::PROBE_TIMEOUT,
                check: &SourceCheck::alone(&ranges.map(|(start, end)| (Some(start), end))),
            },
            &AtomicBool::new(false),
        )
        .unwrap()
    };
    // The plan counts a gap whose end lies inside a segment. A continuous tone has none
    // either way. The read of a slice starts at its keyframe, before the seek of the other
    // read lands, so the first frame that each read finds can differ.
    let inside = |gaps: Vec<ffmpeg::AudioGap>| -> Vec<ffmpeg::AudioGap> {
        gaps.into_iter()
            .filter(|gap| {
                ranges
                    .iter()
                    .any(|(start, end)| gap.to > *start && gap.to < *end)
            })
            .collect()
    };
    let by_slices = read(Some((&input, &work_directory)));
    assert!(!by_slices.gaps.is_empty(), "the read found the first frame");
    // The read stops at the first packet at or after the end of the last range, 3 s.
    assert!(by_slices
        .end
        .is_some_and(|end| end >= Rational::new(3, 1).unwrap()));
    assert_eq!(inside(by_slices.gaps), vec![]);
    assert_eq!(inside(read(None).gaps), vec![]);
}

#[test]
fn an_flv_source_gets_its_slices_and_a_cancel_ends_the_run() {
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let source = directory.path.join("source.flv");
    write_real_flv(&ffmpeg, &source, "160x90", 48_000);
    let probe = ffmpeg::probe_media(&ffprobe, &source).unwrap();
    let tb = probe.video_time_base;
    // In points at 3.5 s and 1 s, in that concat order, in the time base of the probe.
    let at = |millis: i64| Pts::new(millis * tb.den() / (1_000 * tb.num()));
    let request = ExportRequestWire {
        sources: vec![ExportSourceWire {
            id: "source".to_owned(),
            path: source.to_string_lossy().into_owned(),
            expected_revision: None,
            audio_stream: None,
            audio_only: false,
        }],
        pieces: vec![
            ExportPieceWire {
                source_id: "source".to_owned(),
                in_pts: at(3_500),
                out_pts: at(3_900),
            },
            ExportPieceWire {
                source_id: "source".to_owned(),
                in_pts: at(1_000),
                out_pts: at(1_500),
            },
        ],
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
    let cache_root = directory.path.join("cache");
    let work = WorkDirectory::create(
        &app_cache::work_directory(&cache_root),
        EXPORT_WORK_DIRECTORY,
    )
    .unwrap();
    let windows = PreviewWindows::default();
    let pieces = resolve_request(request.plan_scope()).unwrap().pieces;
    let inputs: Vec<_> = pieces.into_iter().map(|piece| vec![piece]).collect();
    let run = |probe: &MediaProbe, cancel: &AtomicBool| {
        input_alone(flv_input_for(
            &ffprobe,
            &source,
            probe,
            &inputs,
            request.streams,
            FlvPlace {
                cache_directory: &cache_root,
                work_directory: &work,
                source_index: 2,
                next_head: 3,
                expected: None,
                strict_revision: false,
                scan_clock: None,
                fits_pictures: false,
                proves_heads: false,
                crops_on_the_left: &|| false,
            },
            &windows,
            cancel,
        ))
    };
    // Both seek positions lie before the first keyframe, so both slices start at the first
    // frame of the file, which needs no check.
    let input = run(&probe, &AtomicBool::new(false)).unwrap().unwrap();
    assert_eq!(input.offsets(), [input.first_frame_offset; 2]);
    assert_eq!(input.head_names(), ["h2.flv"; 2]);
    assert!(work.file_path("h2.flv").is_file());

    let mut not_flv = probe.clone();
    not_flv.format_names = vec!["mov".to_owned()];
    assert_eq!(run(&not_flv, &AtomicBool::new(false)).unwrap(), None);

    let canceled = run(&probe, &AtomicBool::new(true));
    assert!(matches!(
        canceled,
        Err(ExportCommandError {
            code: ExportErrorCode::Canceled,
            ..
        })
    ));
}

#[test]
fn the_slice_check_skips_the_slice_from_the_first_frame_of_the_file() {
    // A recording that starts in the middle of a GOP has no picture in its first frame,
    // and the head holds the configurations of the start of the file. The check runs no
    // process for that slice, so even a missing ffprobe passes.
    let directory = TestDirectory::new();
    let probe = sample_probe_with_audio();
    let ffprobe = directory.path.join("no-ffprobe");
    let source = Path::new("/media/live.flv");
    let cancel = AtomicBool::new(false);
    let checks = || slice_checks(&ffprobe, &directory.path, source, &probe, true, &cancel);
    let input = FlvInput::with_one_head(0, 1_000, &[13, 13]);
    assert!(first_check(checks(), &input).is_ok());
    assert!(second_check(checks(), &input).is_ok());
    // An ffprobe that does not start says nothing about a slice.
    let later = FlvInput::with_one_head(0, 1_000, &[13, 500]);
    for checked in [
        first_check(checks(), &later),
        second_check(checks(), &later),
    ] {
        assert!(matches!(checked, Err(SliceCheck::NoAnswer(_))));
    }
}

/// An FLV source of an export with one source.
#[cfg(unix)]
struct FlvRun {
    directory: TestDirectory,
    source: PathBuf,
    cache: PathBuf,
    work: WorkDirectory,
    windows: PreviewWindows,
    probe: MediaProbe,
    cancel: AtomicBool,
}

#[cfg(unix)]
impl FlvRun {
    fn new(bytes: &[u8]) -> Self {
        let directory = TestDirectory::new();
        let source = directory.path.join("live.flv");
        fs::write(&source, bytes).unwrap();
        let cache = directory.path.join("cache");
        let parent = app_cache::work_directory(&cache);
        Self {
            work: WorkDirectory::create(&parent, EXPORT_WORK_DIRECTORY).unwrap(),
            directory,
            source,
            cache,
            windows: PreviewWindows::default(),
            probe: recording_probe(),
            cancel: AtomicBool::new(false),
        }
    }

    fn place<'a>(&'a self, scan_clock: Option<&'a PreparationStageCell>) -> FlvPlace<'a> {
        FlvPlace {
            cache_directory: &self.cache,
            work_directory: &self.work,
            source_index: 0,
            next_head: 1,
            expected: None,
            strict_revision: false,
            scan_clock,
            fits_pictures: false,
            proves_heads: false,
            crops_on_the_left: &|| false,
        }
    }

    fn checks<'a>(&'a self, ffprobe: &'a Path, reads_audio: bool) -> SliceChecks<'a> {
        let work = self.work.path();
        slice_checks(
            ffprobe,
            work,
            &self.source,
            &self.probe,
            reads_audio,
            &self.cancel,
        )
    }

    /// The audio configuration in the head `name`, whose last tag it is.
    fn audio_of(&self, name: &str) -> [u8; 2] {
        let head = fs::read(self.work.file_path(name)).unwrap();
        let config = &head[head.len() - 6..head.len() - 4];
        [config[0], config[1]]
    }
}

/// Pieces of one FLV source, each of one second from one of `starts`, in seconds. The slice of
/// a piece starts at the keyframe in front of its start less 5 s.
#[cfg(unix)]
fn flv_pieces(starts: &[i64]) -> Vec<SegmentBoundary> {
    let piece = |start: &i64| SegmentBoundary {
        source: 0,
        in_pts: Pts::new(start * 1_000),
        out_pts: Pts::new((start + 1) * 1_000),
    };
    starts.iter().map(piece).collect()
}

/// The pieces of [`flv_pieces`], each with an input of its own.
#[cfg(unix)]
fn flv_inputs(starts: &[i64]) -> Vec<Vec<SegmentBoundary>> {
    let pieces = flv_pieces(starts).into_iter();
    pieces.map(|piece| vec![piece]).collect()
}

/// A scan that a test expects never to run.
#[cfg(unix)]
fn no_scan(
    _: &mut LocatedFlvInput,
    _: &FlvInputRequest<'_>,
) -> Result<BTreeSet<u64>, FlvInputFallback> {
    unreachable!("this export starts no scan")
}

#[cfg(unix)]
#[test]
fn behind_a_scan_only_the_slices_without_a_pass_and_with_a_new_head_are_checked_again() {
    let (bytes, keys) = changed_recording(100, &[]);
    // The slices start at the keyframes 0, 2, 4 and 6. The first one is the start of the file,
    // and the last one belongs to an input of two pieces.
    let mut inputs = flv_inputs(&[6, 9, 13, 17]);
    inputs[3].append(&mut flv_pieces(&[19]));
    for (changed, again) in [
        (vec![], vec![4, 6]),
        // The first check accepted the slice at the keyframe 2, and then its head changed.
        (vec![0, 2, 6], vec![2, 4, 6]),
    ] {
        for reads_audio in [true, false] {
            let run = FlvRun::new(&bytes);
            // The second run refuses the slice at the keyframe 4, so the first check ends
            // there.
            let ffprobe = FakeProbe::new(&run.directory.path, &[(2, FakeProbe::NO_PICTURE)]);
            let input = input_alone(flv_input_with(
                run.checks(&ffprobe.path, reads_audio),
                &inputs,
                run.place(None),
                &run.windows,
                Some(|_: &mut LocatedFlvInput, _: &FlvInputRequest<'_>| {
                    Ok(changed.iter().map(|key| keys[*key]).collect())
                }),
            ))
            .unwrap()
            .expect("the slices pass the second check");
            assert_eq!(input.offsets(), [0, 2, 4, 6].map(|key| keys[key]));
            let first = if reads_audio { "both" } else { "picture" };
            let mut expected = vec![(first, keys[2]), (first, keys[4])];
            for key in &again {
                expected.push(("picture", keys[*key]));
                if reads_audio {
                    expected.push(("streams", keys[*key]));
                }
            }
            assert_eq!(ffprobe.questions(), expected);
        }
    }
}

#[cfg(unix)]
#[test]
fn each_input_has_the_slice_of_its_earliest_piece() {
    // The audio changes at 10 s, so slices on the two sides of the change have two heads.
    let change = (5, Place::InFrontOfKey, Config::Audio(MONO_44K));
    let (bytes, keys) = changed_recording(100, &[change]);
    // The slices of the pieces alone would start at the keyframes 6, 2, 4 and 7. The earliest
    // piece of an input is not always its first one.
    for (inputs, gops, heads) in [
        (vec![flv_pieces(&[17, 9, 13, 19])], vec![2], vec!["h0.flv"]),
        (
            vec![flv_pieces(&[17, 19]), flv_pieces(&[13, 9])],
            vec![6, 2],
            vec!["h1.flv", "h0.flv"],
        ),
    ] {
        for reads_audio in [true, false] {
            let run = FlvRun::new(&bytes);
            let ffprobe = FakeProbe::new(&run.directory.path, &[]);
            let input = input_alone(flv_input_with(
                run.checks(&ffprobe.path, reads_audio),
                &inputs,
                run.place(None),
                &run.windows,
                Some(no_scan),
            ));
            let input = input.unwrap().expect("each slice passes the first check");
            let mut offsets: Vec<u64> = gops.iter().map(|&gop| keys[gop]).collect();
            assert_eq!(input.offsets(), offsets);
            assert_eq!(input.head_names(), heads);
            // The check looks at each slice, in the order of the offsets.
            offsets.sort_unstable();
            let kind = if reads_audio { "both" } else { "picture" };
            let checked: Vec<_> = offsets.iter().map(|&offset| (kind, offset)).collect();
            assert_eq!(ffprobe.questions(), checked);
        }
    }
}

/// The answer for the two slices of the pieces from `starts` ([`flv_pieces`]) of an export that
/// reads the audio, with the answers of [`FakeProbe`] and with `scan`.
#[cfg(unix)]
fn input_of_two_slices(
    run: &FlvRun,
    ffprobe: &FakeProbe,
    starts: [i64; 2],
    left: Duration,
    scan: impl FnOnce(
        &mut LocatedFlvInput,
        &FlvInputRequest<'_>,
    ) -> Result<BTreeSet<u64>, FlvInputFallback>,
) -> Result<Option<FlvInput>, ExportCommandError> {
    input_alone(flv_input_with(
        SliceChecks {
            left,
            ..run.checks(&ffprobe.path, true)
        },
        &flv_inputs(&starts),
        run.place(None),
        &run.windows,
        Some(scan),
    ))
}

#[cfg(unix)]
#[test]
fn a_slice_that_the_second_check_refuses_keeps_the_input_seek() {
    let (bytes, keys) = changed_recording(100, &[]);
    let limit = ffmpeg::PROBE_TIMEOUT;
    for (third, fourth, asked) in [
        (FakeProbe::NO_PICTURE, ":", 3),
        ("exit 1", ":", 3),
        // The picture is good, and the slice has no audio stream.
        ("echo video,0,2.0,1920,1080", "echo 0,video", 4),
    ] {
        let run = FlvRun::new(&bytes);
        // The first check fails on the second slice, by its times of the audio alone.
        let answers = [(2, BAD_AUDIO), (3, third), (4, fourth)];
        let ffprobe = FakeProbe::new(&run.directory.path, &answers);
        let input = input_of_two_slices(&run, &ffprobe, [9, 13], limit, |_, _| Ok(BTreeSet::new()));
        assert_eq!(input, Ok(None));
        let mut questions = vec![
            ("both", keys[2]),
            ("both", keys[4]),
            ("picture", keys[4]),
            ("streams", keys[4]),
        ];
        questions.truncate(asked);
        assert_eq!(ffprobe.questions(), questions);
    }
}

/// The answer of a slice whose audio does not fit the rate of its head.
#[cfg(unix)]
const BAD_AUDIO: &str = "echo video,0,2.0,1920,1080; \
                             echo audio,1,2.0,1024; echo audio,1,2.023,1024; \
                             echo audio,1,2.046,1024; echo audio,1,2.07,1024; \
                             echo audio,1,2.093,1024; echo audio,1,2.116,1024; \
                             echo 1,audio,48000";

#[cfg(unix)]
#[test]
fn a_scan_that_gives_no_answer_keeps_the_input_seek_and_a_stop_in_it_ends_the_run() {
    let (bytes, _) = changed_recording(100, &[]);
    for reason in [
        FlvInputFallback::ScanIncomplete(500),
        FlvInputFallback::ScanTimedOut(Duration::from_secs(31)),
        FlvInputFallback::Unreadable("the share is gone".to_owned()),
        FlvInputFallback::StreamOrder,
        FlvInputFallback::Canceled,
    ] {
        let run = FlvRun::new(&bytes);
        // A process that fails says that the slice cannot be read, so the scan follows.
        let ffprobe = FakeProbe::new(&run.directory.path, &[(1, "exit 1")]);
        let canceled = reason == FlvInputFallback::Canceled;
        let limit = ffmpeg::PROBE_TIMEOUT;
        let answer = input_of_two_slices(&run, &ffprobe, [9, 13], limit, |_, _| Err(reason));
        match answer {
            Err(error) => assert!(canceled && error.code == ExportErrorCode::Canceled),
            Ok(input) => assert!(!canceled && input.is_none()),
        }
        // No second check follows.
        assert_eq!(ffprobe.runs().len(), 1);
    }
}

#[cfg(unix)]
#[test]
fn a_first_check_without_an_answer_starts_no_scan() {
    let (bytes, _) = changed_recording(100, &[]);
    // The time of the checks is over.
    let run = FlvRun::new(&bytes);
    let ffprobe = FakeProbe::new(&run.directory.path, &[(1, "exec /bin/sleep 60")]);
    let limit = Duration::from_millis(200);
    let answer = input_of_two_slices(&run, &ffprobe, [9, 13], limit, no_scan);
    assert_eq!(answer, Ok(None));
    // ffprobe does not start.
    let run = FlvRun::new(&bytes);
    let missing = FakeProbe {
        path: run.directory.path.join("no-ffprobe"),
    };
    let answer = input_of_two_slices(&run, &missing, [9, 13], ffmpeg::PROBE_TIMEOUT, no_scan);
    assert_eq!(answer, Ok(None));
}

#[cfg(unix)]
#[test]
fn a_refusal_without_time_for_the_second_check_starts_no_scan() {
    let (bytes, _) = changed_recording(100, &[]);
    let run = FlvRun::new(&bytes);
    // The process ends at once and refuses the slice. Its child holds the pipe open until the
    // time of the checks is over, so the answer comes too late.
    let late = format!("/bin/sleep 3 & {}", FakeProbe::NO_PICTURE);
    let ffprobe = FakeProbe::new(&run.directory.path, &[(1, &*late)]);
    let limit = Duration::from_secs(2);
    let answer = input_of_two_slices(&run, &ffprobe, [9, 13], limit, no_scan);
    assert_eq!(answer, Ok(None));
    assert_eq!(ffprobe.runs().len(), 1);
}

#[cfg(unix)]
#[test]
fn a_stop_in_a_run_of_ffprobe_that_still_answers_ends_the_run() {
    let (bytes, _) = changed_recording(100, &[]);
    let run = FlvRun::new(&bytes);
    // The process ends at once and refuses the slice. Its child holds the pipe open until the
    // Stop came, and it also ends when no Stop comes.
    let child = "(/bin/sleep 0.5; : > \"$0.waits\"; round=0; \
                     until [ -e \"$0.stopped\" ] || [ $round -ge 1000 ]; \
                     do round=$((round + 1)); /bin/sleep 0.02; done) &";
    let late = format!("{child} {}", FakeProbe::NO_PICTURE);
    let ffprobe = FakeProbe::new(&run.directory.path, &[(1, &*late)]);
    let waits = ffprobe.path.with_file_name("ffprobe.waits");
    let stopped = ffprobe.path.with_file_name("ffprobe.stopped");
    let answer = std::thread::scope(|scope| {
        let cancel = &run.cancel;
        scope.spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(20);
            while !waits.exists() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
            cancel.store(true, Ordering::SeqCst);
            fs::write(stopped, "").unwrap();
        });
        input_of_two_slices(&run, &ffprobe, [9, 13], ffmpeg::PROBE_TIMEOUT, no_scan)
    });
    assert_eq!(answer.unwrap_err().code, ExportErrorCode::Canceled);
    assert_eq!(ffprobe.runs().len(), 1);
}

#[test]
fn a_stop_in_front_of_a_run_of_ffprobe_starts_none() {
    let probe = sample_probe_with_audio();
    let cancel = AtomicBool::new(true);
    let tool = Path::new("/tools/ffprobe");
    let source = Path::new("/media/live.flv");
    let mut checks = slice_checks(tool, Path::new("/work"), source, &probe, true, &cancel);
    let input = FlvInput::with_one_head(0, 1_000, &[500]);
    let answer = checks.run(&input, &input.slices[0], |_, _, _| -> Result<(), _> {
        unreachable!("no run starts after a Stop")
    });
    assert!(matches!(answer, Err(SliceCheck::Canceled)), "{answer:?}");
}

// Windows file names cannot contain '|'.
#[cfg(unix)]
#[test]
fn a_work_directory_with_the_concat_separator_keeps_the_input_seek() {
    // Both slices start at the first frame of the file, so no check opens them. The read of the
    // audio gaps opens them, and it names the head by its full path.
    let (bytes, _) = changed_recording(100, &[]);
    for (name, slices) in [("cache", true), ("a|b", false)] {
        let run = FlvRun::new(&bytes);
        let cache = run.directory.path.join(name);
        let parent = app_cache::work_directory(&cache);
        let run = FlvRun {
            work: WorkDirectory::create(&parent, EXPORT_WORK_DIRECTORY).unwrap(),
            cache,
            ..run
        };
        let missing = FakeProbe {
            path: run.directory.path.join("no-ffprobe"),
        };
        let limit = ffmpeg::PROBE_TIMEOUT;
        let input = input_of_two_slices(&run, &missing, [1, 3], limit, no_scan).unwrap();
        assert_eq!(input.is_some(), slices, "{name}");
    }
}

#[cfg(unix)]
#[test]
fn the_two_checks_share_one_limit_that_does_not_count_the_scan() {
    let (bytes, _) = changed_recording(100, &[]);
    let limit = Duration::from_secs(2);
    // The scan lasts longer than the limit of the checks.
    let run = FlvRun::new(&bytes);
    let ffprobe = FakeProbe::new(&run.directory.path, &[(1, FakeProbe::NO_PICTURE)]);
    let input = input_of_two_slices(&run, &ffprobe, [9, 13], limit, |_, _| {
        std::thread::sleep(limit + Duration::from_millis(100));
        Ok(BTreeSet::new())
    });
    assert!(input.unwrap().is_some());
    // Each of the two runs ends within the limit, and the two together do not.
    let run = FlvRun::new(&bytes);
    let slow = "/bin/sleep 1.2; echo video,0,2.0,1920,1080";
    let ffprobe = FakeProbe::new(&run.directory.path, &[(1, slow), (2, slow)]);
    let scanned = Cell::new(false);
    let input = input_of_two_slices(&run, &ffprobe, [9, 13], limit, |_, _| {
        scanned.set(true);
        Ok(BTreeSet::new())
    });
    assert_eq!(input, Ok(None));
    assert!(scanned.get());
    assert_eq!(ffprobe.runs().len(), 2);
}

/// A recording whose audio changes at 6 s. The locate of a slice at 14 s does not pass that
/// change.
#[cfg(unix)]
fn recording_with_an_unknown_change() -> (Vec<u8>, Vec<u64>) {
    changed_recording(3_000, &[(3, Place::InFrontOfKey, Config::Audio(MONO_44K))])
}

#[cfg(unix)]
#[test]
fn a_refused_slice_gets_the_head_of_a_scan_and_a_command_without_a_scan_fails_on_it() {
    let (bytes, keys) = recording_with_an_unknown_change();
    let inputs = flv_inputs(&[8, 19]);
    let input_with = |run: &FlvRun, ffprobe: &FakeProbe, clock: Option<&PreparationStageCell>| {
        input_alone(flv_input_for(
            &ffprobe.path,
            &run.source,
            &run.probe,
            &inputs,
            ExportStreams::VideoAndAudio,
            run.place(clock),
            &run.windows,
            &run.cancel,
        ))
        .unwrap()
    };
    // The third run is the second check of the slice from 14 s.
    let refused = [(2, BAD_AUDIO)];
    let run = FlvRun::new(&bytes);
    let ffprobe = FakeProbe::new(&run.directory.path, &refused);
    let stage = PreparationStageCell::default();
    let input = input_with(&run, &ffprobe, Some(&stage)).expect("the scan finds the change");
    assert_eq!(input.offsets(), [keys[1], keys[7]]);
    assert_eq!(input.head_names(), ["h0.flv", "h1.flv"]);
    assert_eq!(run.audio_of("h0.flv"), STEREO_48K);
    assert_eq!(run.audio_of("h1.flv"), MONO_44K);
    let named = |kind, key: usize, head: &str| (kind, keys[key], head.to_owned());
    assert_eq!(
        ffprobe.runs(),
        [
            named("both", 1, "h0.flv"),
            named("both", 7, "h0.flv"),
            named("picture", 7, "h1.flv"),
            named("streams", 7, "h1.flv"),
        ]
    );
    // The time of the scan is not the time of a read of the gaps.
    assert!(stage.long_reads().scans > Duration::ZERO);
    assert!(stage.long_reads().running.is_none());
    assert_eq!(stage.reported_read_time(), Duration::ZERO);
    assert_eq!(stage.long_read_time(), stage.long_reads().scans);

    // The next export knows the change from the sidecar, and each slice passes the first check.
    let ffprobe = FakeProbe::new(&run.directory.path.join("cache"), &[]);
    let stage = PreparationStageCell::default();
    let next = FlvRun {
        work: WorkDirectory::create(
            &app_cache::work_directory(&run.cache),
            EXPORT_WORK_DIRECTORY,
        )
        .unwrap(),
        windows: PreviewWindows::default(),
        ..run
    };
    assert_eq!(input_with(&next, &ffprobe, Some(&stage)), Some(input));
    assert_eq!(ffprobe.runs().len(), 2);
    assert_eq!(stage.long_read_time(), Duration::ZERO);

    // Without a clock, no scan follows, and the reader does not learn of the change.
    let run = FlvRun::new(&bytes);
    let ffprobe = FakeProbe::new(&run.directory.path, &refused);
    assert_eq!(input_with(&run, &ffprobe, None), None);
    assert_eq!(ffprobe.runs().len(), 2);
    assert_eq!(run.audio_of("h0.flv"), STEREO_48K);
    assert!(!run.work.file_path("h1.flv").exists());

    // A damaged tag that the scan meets: the configurations behind it are not known.
    let mut damaged = bytes.clone();
    let audio = keys[5] as usize + 11 + 3_000 + 4;
    assert_eq!(damaged[audio], 8);
    damaged[audio..audio + 11].fill(0xEE);
    let run = FlvRun::new(&damaged);
    let ffprobe = FakeProbe::new(&run.directory.path, &refused);
    let stage = PreparationStageCell::default();
    assert_eq!(input_with(&run, &ffprobe, Some(&stage)), None);
    assert_eq!(ffprobe.runs().len(), 2);
    assert!(stage.long_read_time() > Duration::ZERO);
}

#[cfg(unix)]
#[test]
fn a_scan_that_reaches_its_limit_differs_from_a_scan_that_a_stop_ended() {
    let (bytes, _) = recording_with_an_unknown_change();
    let cases = [
        (
            Duration::ZERO,
            false,
            Err(FlvInputFallback::ScanTimedOut(Duration::ZERO)),
        ),
        // A Stop wins over the limit.
        (Duration::ZERO, true, Err(FlvInputFallback::Canceled)),
        (
            Duration::from_secs(60),
            true,
            Err(FlvInputFallback::Canceled),
        ),
        (Duration::from_secs(60), false, Ok(1)),
    ];
    let works =
        [HeadWork::Scan, HeadWork::Proof].map(|work| cases.clone().map(|case| (work, case)));
    for (work, (limit, stopped, expected)) in works.into_iter().flatten() {
        // The frames of the recording are noise, so they prove no head.
        let expected = match work {
            HeadWork::Proof => expected.and(Err(FlvInputFallback::HeadsNotProven)),
            HeadWork::Scan => expected,
        };
        let run = FlvRun::new(&bytes);
        let ffprobe = FakeProbe::new(&run.directory.path, &[(1, FakeProbe::NO_PICTURE)]);
        let stage = PreparationStageCell::default();
        let answer = Cell::new(None);
        let input = input_of_two_slices(
            &run,
            &ffprobe,
            [8, 19],
            ffmpeg::PROBE_TIMEOUT,
            |located, request| {
                // The recording has less than 10 MB, which add one second.
                let in_an_export = ffmpeg::PROBE_TIMEOUT + Duration::from_secs(1);
                assert_eq!(flv_scan_limit(&stage, located), in_an_export);
                run.cancel.store(stopped, Ordering::SeqCst);
                let changed = scan_flv_heads(located, request, &stage, limit, work, &run.cancel);
                answer.set(Some(changed.clone().map(|changed| changed.len())));
                changed
            },
        );
        assert_eq!(answer.take(), Some(expected.clone()), "{work:?}");
        match expected {
            Ok(_) => assert!(input.unwrap().is_some()),
            Err(FlvInputFallback::Canceled) => {
                assert_eq!(input.unwrap_err().code, ExportErrorCode::Canceled)
            }
            Err(_) => assert_eq!(input, Ok(None)),
        }
        // The clock stops with the scan, and it counts no more than the limit.
        assert!(stage.long_reads().running.is_none());
        assert!(stage.long_read_time() <= limit);
    }
}

#[test]
fn the_watcher_of_a_read_tells_its_limit_from_a_stop() {
    // Stands for a read of an FLV source, which looks at the flag before each block.
    let read = |stop: &Arc<AtomicBool>| {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !stop.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        stop.load(Ordering::SeqCst)
    };
    let go = AtomicBool::new(false);
    let short = Some(Duration::from_millis(30));
    assert_eq!(watch_flv_read(&go, short, read), (true, true));
    let long = Some(Duration::from_secs(60));
    for limit in [None, long] {
        let cancel = AtomicBool::new(false);
        let answer = watch_flv_read(&cancel, limit, |stop| {
            cancel.store(true, Ordering::SeqCst);
            read(stop)
        });
        assert_eq!(answer, (true, false));
        // A read that ends on its own sees no flag.
        let answer = watch_flv_read(&go, limit, |stop| stop.load(Ordering::SeqCst));
        assert_eq!(answer, (false, false));
    }
    // The flag is set before the first read, and a Stop wins over the limit.
    let look = |stop: &Arc<AtomicBool>| stop.load(Ordering::SeqCst);
    let zero = Some(Duration::ZERO);
    assert_eq!(watch_flv_read(&go, zero, look), (true, true));
    assert_eq!(
        watch_flv_read(&AtomicBool::new(true), zero, look),
        (true, false)
    );
}

#[test]
fn each_input_of_a_source_gets_its_pieces() {
    // Pieces of sources 0, 1, 0, 0, 1.
    let piece = |source: usize, in_pts: i64| SegmentBoundary {
        source,
        in_pts: Pts::new(in_pts),
        out_pts: Pts::new(in_pts + 1),
    };
    let pieces = [
        piece(0, 0),
        piece(1, 0),
        piece(0, 5),
        piece(0, 2),
        piece(1, 9),
    ];
    let inputs = InputAssignment::from_inputs(vec![
        crate::ffmpeg::export::inputs::ExportInput {
            source: 0,
            pieces: vec![0, 3],
        },
        crate::ffmpeg::export::inputs::ExportInput {
            source: 1,
            pieces: vec![1, 4],
        },
        crate::ffmpeg::export::inputs::ExportInput {
            source: 0,
            pieces: vec![2],
        },
    ]);
    assert_eq!(
        pieces_of_inputs(&inputs, &pieces, 0),
        vec![vec![pieces[0], pieces[3]], vec![pieces[2]]]
    );
    assert_eq!(
        pieces_of_inputs(&inputs, &pieces, 1),
        vec![vec![pieces[1], pieces[4]]]
    );
    assert_eq!(
        pieces_of_inputs(&inputs, &pieces, 2),
        Vec::<Vec<SegmentBoundary>>::new()
    );
}

#[test]
fn the_audio_of_a_slice_matches_when_its_samples_fill_its_timestamps() {
    let rate = Some(48_000);
    let frames = |times: &[&str]| -> Vec<ffmpeg::DecodedAudioFrame> {
        times
            .iter()
            .map(|time| ffmpeg::DecodedAudioFrame {
                pts: Rational::from_decimal_str(time),
                nb_samples: 1024,
            })
            .collect()
    };
    // AAC at 48000 Hz: 1024 samples, 21.333 ms, written as whole milliseconds.
    let at_48k = [
        "2.008", "2.029", "2.051", "2.072", "2.093", "2.115", "2.136", "2.157",
    ];
    assert!(audio_matches(&frames(&at_48k), rate));
    assert!(!audio_matches(&frames(&at_48k[..1]), rate));
    assert!(!audio_matches(&frames(&at_48k[..4]), rate));
    // A gap of 100 ms, which the export fills, and 2 ms of jitter still match.
    let with_gap = [
        "2.008", "2.029", "2.051", "2.072", "2.193", "2.214", "2.238", "2.257",
    ];
    assert!(audio_matches(&frames(&with_gap), rate));
    // The timestamps of 44100 Hz audio, decoded with the rate of a 48000 Hz head.
    let at_44k = [
        "2.008", "2.031", "2.054", "2.078", "2.101", "2.124", "2.147", "2.171",
    ];
    assert!(!audio_matches(&frames(&at_44k), rate));
    // The same timestamps with their own rate, and with no rate to compare them with.
    assert!(audio_matches(&frames(&at_44k), Some(44_100)));
    assert!(audio_matches(&frames(&at_44k), None));
    // Timestamps that go back, and a frame with no time.
    let back = [
        "2.008", "2.029", "2.051", "2.040", "2.093", "2.115", "2.136", "2.157",
    ];
    assert!(!audio_matches(&frames(&back), rate));
    let mut untimed = frames(&at_48k);
    untimed[3].pts = None;
    assert!(!audio_matches(&untimed, rate));
}

#[test]
fn the_watcher_of_the_locate_stops_also_when_the_locate_panics() {
    let done = AtomicBool::new(false);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _done = SetOnDrop(&done);
        panic!("the locate failed");
    }));
    assert!(result.is_err());
    assert!(done.load(Ordering::SeqCst));
}
