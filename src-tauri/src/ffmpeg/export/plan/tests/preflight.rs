//! The checks of the pieces, the sources and the destination before the plan.

use super::*;
use crate::ffmpeg::export::MAX_EXPORT_INPUTS;

// -- build_plan fixtures --------------------------------------------------------------

fn present_other() -> PathFacts {
    PathFacts::Other
}

// -- preflight: segment count and ordering --------------------------------------------

#[test]
fn an_empty_segment_list_is_rejected_with_no_segments() {
    let error = plan_with(&[], &sample_probe(), &sample_preset(), valid_path_facts()).unwrap_err();
    assert_eq!(error, ExportErrorCode::NoSegments);
}

#[test]
fn more_than_the_maximum_segment_count_is_rejected_with_too_many_segments() {
    let segments: Vec<SegmentBoundary> = (0..=MAX_EXPORT_PIECES as i64)
        .map(|index| boundary(index * 10, index * 10 + 5))
        .collect();
    let error = plan_with(
        &segments,
        &sample_probe(),
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap_err();
    assert_eq!(error, ExportErrorCode::TooManySegments);
}

#[test]
fn exactly_the_maximum_segment_count_is_accepted() {
    let segments: Vec<SegmentBoundary> = (0..MAX_EXPORT_PIECES as i64)
        .map(|index| boundary(index * 10, index * 10 + 5))
        .collect();
    let plan = plan_with(
        &segments,
        &sample_probe(),
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap();
    assert_eq!(plan.segments.len(), MAX_EXPORT_PIECES);
}

#[test]
fn a_segment_whose_in_pts_is_not_before_its_out_pts_is_rejected_with_invalid_segment() {
    for segment in [boundary(5, 5), boundary(5, 4)] {
        let error = plan_with(
            &[segment],
            &sample_probe(),
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap_err();
        assert_eq!(error, ExportErrorCode::InvalidSegment);
    }
}

// -- preflight: source path --------------------------------------------------------

#[test]
fn a_malformed_source_path_is_rejected_with_source_path_invalid() {
    for source in ["", "relative/source.mp4", "/media/bad\0source.mp4"] {
        let request = PlanRequest {
            sources: &[PlanSource {
                path: Path::new(source),
                probe: &sample_probe(),
                audio_frames: &AudioFrames::default(),
                other_audio_config: false,
                pictures: &[],
            }],
            destination: Some(Path::new(DESTINATION)),
            segments: &[boundary(0, 1)],
            preset: &sample_preset(),
            streams: ExportStreams::VideoAndAudio,
            audio_mode: ExportAudioMode::Encode,
            audio_gain_tenths_db: None,
        };
        let error = build_plan(&request, inspect_from(valid_path_facts())).unwrap_err();
        assert_eq!(
            error,
            ExportErrorCode::SourcePathInvalid,
            "source: {source:?}"
        );
    }
}

#[test]
fn a_source_that_does_not_exist_is_rejected_with_source_not_found() {
    let mut facts = valid_path_facts();
    facts.insert(PathBuf::from(SOURCE), absent());
    let error = plan_with(&[boundary(0, 1)], &sample_probe(), &sample_preset(), facts).unwrap_err();
    assert_eq!(error, ExportErrorCode::SourceNotFound);
}

#[test]
fn a_source_that_is_a_directory_is_rejected_with_source_not_file() {
    let mut facts = valid_path_facts();
    facts.insert(PathBuf::from(SOURCE), present_directory());
    let error = plan_with(&[boundary(0, 1)], &sample_probe(), &sample_preset(), facts).unwrap_err();
    assert_eq!(error, ExportErrorCode::SourceNotFile);
}

#[test]
fn a_source_that_is_neither_a_file_nor_a_directory_is_rejected_with_source_not_file() {
    let mut facts = valid_path_facts();
    facts.insert(PathBuf::from(SOURCE), present_other());
    let error = plan_with(&[boundary(0, 1)], &sample_probe(), &sample_preset(), facts).unwrap_err();
    assert_eq!(error, ExportErrorCode::SourceNotFile);
}

// -- preflight: destination path ----------------------------------------------------

#[test]
fn a_malformed_destination_path_is_rejected_with_output_path_invalid() {
    for destination in [
        "",
        "relative/out.mp4",
        "/export/bad\0out.mp4",
        "/",
        "/export/..",
    ] {
        let request = PlanRequest {
            sources: &[PlanSource {
                path: Path::new(SOURCE),
                probe: &sample_probe(),
                audio_frames: &AudioFrames::default(),
                other_audio_config: false,
                pictures: &[],
            }],
            destination: Some(Path::new(destination)),
            segments: &[boundary(0, 1)],
            preset: &sample_preset(),
            streams: ExportStreams::VideoAndAudio,
            audio_mode: ExportAudioMode::Encode,
            audio_gain_tenths_db: None,
        };
        let error = build_plan(&request, inspect_from(valid_path_facts())).unwrap_err();
        assert_eq!(
            error,
            ExportErrorCode::OutputPathInvalid,
            "destination: {destination:?}"
        );
    }
}

#[test]
fn a_missing_destination_directory_is_rejected_with_output_directory_missing() {
    let mut facts = valid_path_facts();
    facts.insert(PathBuf::from(DESTINATION_PARENT), absent());
    let error = plan_with(&[boundary(0, 1)], &sample_probe(), &sample_preset(), facts).unwrap_err();
    assert_eq!(error, ExportErrorCode::OutputDirectoryMissing);
}

#[test]
fn a_destination_parent_that_is_a_file_is_rejected_with_output_directory_missing() {
    let mut facts = valid_path_facts();
    facts.insert(PathBuf::from(DESTINATION_PARENT), present_file(9));
    let error = plan_with(&[boundary(0, 1)], &sample_probe(), &sample_preset(), facts).unwrap_err();
    assert_eq!(error, ExportErrorCode::OutputDirectoryMissing);
}

#[test]
fn a_destination_that_is_an_existing_directory_is_rejected_with_output_path_invalid() {
    // The parent exists and is a directory, so step 8 passes; without step 9 this plan
    // would be returned as valid, ffmpeg would encode the whole export, and only the
    // final rename in `commit` would fail.
    let mut facts = valid_path_facts();
    facts.insert(PathBuf::from(DESTINATION), present_directory());
    let error = plan_with(&[boundary(0, 1)], &sample_probe(), &sample_preset(), facts).unwrap_err();
    assert_eq!(error, ExportErrorCode::OutputPathInvalid);
}

#[test]
fn a_destination_that_is_neither_a_file_nor_a_directory_is_rejected_with_output_path_invalid() {
    // A device node, a socket, or a named pipe is not something the renderer can rename
    // a finished temporary file over either.
    let mut facts = valid_path_facts();
    facts.insert(PathBuf::from(DESTINATION), present_other());
    let error = plan_with(&[boundary(0, 1)], &sample_probe(), &sample_preset(), facts).unwrap_err();
    assert_eq!(error, ExportErrorCode::OutputPathInvalid);
}

#[test]
fn an_absent_destination_and_an_unrelated_existing_file_both_still_pass_the_output_path_check() {
    // The guard against step 9 over-rejecting: the two destination shapes an ordinary
    // export actually produces -- a first export, where nothing is there yet, and a
    // re-export over a previous output whose identity differs from the source -- must
    // both still plan.
    for destination_facts in [absent(), present_file(7)] {
        let mut facts = valid_path_facts();
        facts.insert(PathBuf::from(DESTINATION), destination_facts);
        plan_with(&[boundary(0, 1)], &sample_probe(), &sample_preset(), facts)
            .unwrap_or_else(|error| panic!("destination: {destination_facts:?}, {error:?}"));
    }
}

#[test]
fn a_destination_identical_to_the_source_path_is_rejected_with_output_equals_source() {
    let request = PlanRequest {
        sources: &[PlanSource {
            path: Path::new(SOURCE),
            probe: &sample_probe(),
            audio_frames: &AudioFrames::default(),
            other_audio_config: false,
            pictures: &[],
        }],
        destination: Some(Path::new(SOURCE)),
        segments: &[boundary(0, 1)],
        preset: &sample_preset(),
        streams: ExportStreams::VideoAndAudio,
        audio_mode: ExportAudioMode::Encode,
        audio_gain_tenths_db: None,
    };
    let mut facts = valid_path_facts();
    facts.insert(PathBuf::from(SOURCE), present_file(1));
    // The destination is the source path itself here, so its parent is `SOURCE_PARENT`,
    // not `DESTINATION_PARENT`: the fixture must report that directory as present too,
    // or the parent check (step 8) would fail the plan with `OutputDirectoryMissing`
    // before this check (step 10) ever runs.
    facts.insert(PathBuf::from(SOURCE_PARENT), present_directory());
    let error = build_plan(&request, inspect_from(facts)).unwrap_err();
    assert_eq!(error, ExportErrorCode::OutputEqualsSource);
}

#[test]
fn a_destination_sharing_the_sources_file_identity_is_rejected_with_output_equals_source() {
    // Different path text, e.g. a symlink or a hard link, but the same underlying file:
    // the plain string comparison above must not be the only guard.
    let mut facts = valid_path_facts();
    facts.insert(PathBuf::from(SOURCE), present_file(42));
    facts.insert(PathBuf::from(DESTINATION), present_file(42));
    let error = plan_with(&[boundary(0, 1)], &sample_probe(), &sample_preset(), facts).unwrap_err();
    assert_eq!(error, ExportErrorCode::OutputEqualsSource);
}

#[test]
fn a_destination_with_no_identity_conflict_is_accepted() {
    plan_with(
        &[boundary(0, 1)],
        &sample_probe(),
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap();
}

#[test]
fn an_ordinary_overwrite_of_a_pre_existing_different_file_is_accepted() {
    // Every other fixture makes the destination absent (a first export). This is the
    // common re-export case: the destination already exists, as a previous export's
    // output, but it is not the source.
    let mut facts = valid_path_facts();
    facts.insert(PathBuf::from(DESTINATION), present_file(7));
    plan_with(&[boundary(0, 1)], &sample_probe(), &sample_preset(), facts).unwrap();
}

// -- preflight: a protected destination ------------------------------------------------

#[test]
fn a_read_only_destination_is_rejected_with_output_read_only() {
    // The refusal this check exists for. `fsutil::replace_file_within` refuses this file at
    // the rename (ADR 015), so without the check the user sits through the whole encode and
    // then reads `outputRenameFailed` while the cleanup guard deletes the render.
    let mut facts = valid_path_facts();
    facts.insert(PathBuf::from(DESTINATION), present_read_only_file(7));
    let error = plan_with(&[boundary(0, 1)], &sample_probe(), &sample_preset(), facts).unwrap_err();
    assert_eq!(error, ExportErrorCode::OutputReadOnly);
}

#[test]
fn a_destination_that_does_not_exist_yet_is_never_refused_as_read_only() {
    // The ordinary case: a first export has nothing at the destination at all, and there is
    // no attribute to refuse it on. `valid_path_facts` already reports `DESTINATION` as
    // absent, so this states the requirement rather than discovering it.
    plan_with(
        &[boundary(0, 1)],
        &sample_probe(),
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap();
}

#[test]
fn a_read_only_source_does_not_refuse_the_export() {
    // The attribute is read in the destination position only. The renderer only reads the
    // source, so a user whose source is protected -- a file on a read-only volume, or one
    // they deliberately locked -- must still be able to export from it.
    let mut facts = valid_path_facts();
    facts.insert(PathBuf::from(SOURCE), present_read_only_file(1));
    let plan = plan_with(&[boundary(0, 1)], &sample_probe(), &sample_preset(), facts).unwrap();
    assert_eq!(plan.sources[0].path, PathBuf::from(SOURCE));
}

#[test]
fn a_read_only_destination_that_is_the_source_reports_output_equals_source() {
    // Check order, stated as a test: the same-file refusal is the more dangerous condition
    // and the more specific report, so it must win over the read-only refusal rather than
    // depend on which check a later edit happens to put first.
    let mut facts = valid_path_facts();
    facts.insert(PathBuf::from(SOURCE), present_read_only_file(42));
    facts.insert(PathBuf::from(DESTINATION), present_read_only_file(42));
    let error = plan_with(&[boundary(0, 1)], &sample_probe(), &sample_preset(), facts).unwrap_err();
    assert_eq!(error, ExportErrorCode::OutputEqualsSource);
}

// -- preflight: no destination (ADR 061) ------------------------------------------------

/// Plan a request with no destination, such as the measurement of the audio of an export
/// (ADR 061), with the `inspect` closure `inspect`.
fn plan_without_destination(
    streams: ExportStreams,
    probe: &MediaProbe,
    inspect: impl Fn(&Path) -> PathFacts,
) -> Result<ExportPlan, ExportErrorCode> {
    let request = PlanRequest {
        sources: &[PlanSource {
            path: Path::new(SOURCE),
            probe,
            audio_frames: &AudioFrames::default(),
            other_audio_config: false,
            pictures: &[],
        }],
        destination: None,
        segments: &[boundary(0, 90_000)],
        preset: &sample_preset(),
        streams,
        audio_mode: ExportAudioMode::Encode,
        audio_gain_tenths_db: None,
    };
    build_plan(&request, inspect)
}

#[test]
fn a_request_with_no_destination_inspects_only_its_sources_and_plans_as_an_export() {
    // Checks 7 to 11 inspect the destination and its parent. With no destination, the plan
    // inspects no path but the source, so no fact of an output path can refuse it. Every
    // other part of the plan is the plan of an export of the same pieces.
    for (streams, probe) in [
        (ExportStreams::VideoAndAudio, probe_with_audio()),
        (ExportStreams::AudioOnly, probe_with_audio()),
        (ExportStreams::VideoAndAudio, probe_with_empty_audio()),
        (ExportStreams::VideoAndAudio, sample_probe()),
    ] {
        let plan = plan_without_destination(streams, &probe, |path: &Path| {
            assert_eq!(path, Path::new(SOURCE), "the plan inspected {path:?}");
            present_file(1)
        })
        .unwrap_or_else(|error| panic!("{streams:?}: {error:?}"));
        let export = plan_streams(
            streams,
            &[boundary(0, 90_000)],
            &probe,
            &sample_preset(),
            valid_path_facts(),
        )
        .unwrap();
        assert_eq!(plan, export, "{streams:?}");
    }
}

#[test]
fn a_request_with_no_destination_still_runs_the_checks_of_its_sources_and_its_streams() {
    // A source that is not there: check 5.
    let error = plan_without_destination(ExportStreams::VideoAndAudio, &probe_with_audio(), |_| {
        absent()
    })
    .unwrap_err();
    assert_eq!(error, ExportErrorCode::SourceNotFound);
    // Only the audio of a source with no audio stream: check 13, which ADR 061 keeps for a
    // measurement without video.
    let error = plan_without_destination(ExportStreams::AudioOnly, &sample_probe(), |_| {
        present_file(1)
    })
    .unwrap_err();
    assert_eq!(error, ExportErrorCode::SourceHasNoAudio);
}

// -- preflight: frame rate ------------------------------------------------------------

#[test]
fn a_source_frame_rate_preset_with_no_reported_rate_is_rejected() {
    let mut probe = sample_probe();
    probe.avg_frame_rate = None;
    probe.r_frame_rate = None;
    let error = plan_with(
        &[boundary(0, 1)],
        &probe,
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap_err();
    assert_eq!(error, ExportErrorCode::SourceFrameRateUnknown);
}

#[test]
fn an_explicit_preset_frame_rate_needs_no_reported_rate_at_all() {
    let mut probe = sample_probe();
    probe.avg_frame_rate = None;
    probe.r_frame_rate = None;
    let mut preset = sample_preset();
    preset.frame_rate = FrameRateSetting::Rate(Rational::new(24, 1).unwrap());
    let plan = plan_with(&[boundary(0, 1)], &probe, &preset, valid_path_facts()).unwrap();
    assert_eq!(
        video(&plan).timing,
        OutputTiming::ConstantFrameRate(Rational::new(24, 1).unwrap())
    );
}

#[test]
fn a_source_frame_rate_preset_falls_back_from_avg_to_r_frame_rate() {
    let mut probe = sample_probe();
    probe.avg_frame_rate = None;
    probe.r_frame_rate = Some(Rational::new(25, 1).unwrap());
    let plan = plan_with(
        &[boundary(0, 1)],
        &probe,
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap();
    assert_eq!(
        video(&plan).timing,
        OutputTiming::ConstantFrameRate(Rational::new(25, 1).unwrap())
    );
}

#[test]
fn a_non_positive_explicit_frame_rate_is_rejected_with_source_frame_rate_unknown() {
    // `PlanRequest` accepts any `&Preset`, so a caller that skipped
    // `settings::validate_settings` (or a future one that never runs it) must not be
    // able to plan a `0/1` rate through to `expected_frames: Some(0)` and an `fps=0`
    // filter.
    let mut preset = sample_preset();
    preset.frame_rate = FrameRateSetting::Rate(Rational::new(0, 1).unwrap());
    let error = plan_with(
        &[boundary(0, 1)],
        &sample_probe(),
        &preset,
        valid_path_facts(),
    )
    .unwrap_err();
    assert_eq!(error, ExportErrorCode::SourceFrameRateUnknown);
}

// -- several sources (ADR 053) ----------------------------------------------------------

#[test]
fn the_sources_must_match_the_pieces_and_the_destination_must_be_none_of_them() {
    let probes = [sample_probe(), sample_probe()];
    let plan = |pieces: &[SegmentBoundary]| {
        plan_sources(ExportStreams::VideoOnly, &probes, pieces, &sample_preset())
    };
    // A piece names a source that is not there, or a source has no piece.
    assert_eq!(
        plan(&[piece(0, 0, 1), piece(2, 0, 1)]).unwrap_err(),
        ExportErrorCode::InvalidSources
    );
    assert_eq!(
        plan(&[piece(0, 0, 1), piece(0, 1, 2)]).unwrap_err(),
        ExportErrorCode::InvalidSources
    );
    assert!(plan(&[piece(1, 0, 1), piece(0, 0, 1)]).is_ok());
    // Every source is checked in turn.
    let frames = AudioFrames::default();
    let sources: Vec<PlanSource<'_>> = probes
        .iter()
        .zip(SOURCES)
        .map(|(probe, path)| PlanSource {
            path: Path::new(path),
            probe,
            audio_frames: &frames,
            other_audio_config: false,
            pictures: &[],
        })
        .collect();
    let preset = sample_preset();
    let pieces = [piece(0, 0, 1), piece(1, 0, 1)];
    let request = |destination: &'static str| PlanRequest {
        sources: &sources,
        destination: Some(Path::new(destination)),
        segments: &pieces,
        preset: &preset,
        streams: ExportStreams::VideoOnly,
        audio_mode: ExportAudioMode::Encode,
        audio_gain_tenths_db: None,
    };
    let mut facts = several_path_facts();
    facts.insert(PathBuf::from(SOURCES[1]), absent());
    assert_eq!(
        build_plan(&request(DESTINATION), inspect_from(facts)).unwrap_err(),
        ExportErrorCode::SourceNotFound
    );
    // A destination that is the second source is refused, by its identity and by its path.
    let mut facts = several_path_facts();
    facts.insert(PathBuf::from(DESTINATION), present_file(2));
    assert_eq!(
        build_plan(&request(DESTINATION), inspect_from(facts)).unwrap_err(),
        ExportErrorCode::OutputEqualsSource
    );
    let mut facts = several_path_facts();
    facts.insert(PathBuf::from(SOURCE_PARENT), present_directory());
    assert_eq!(
        build_plan(&request(SOURCES[1]), inspect_from(facts)).unwrap_err(),
        ExportErrorCode::OutputEqualsSource
    );
}

#[test]
fn pieces_too_far_out_of_order_are_refused_after_the_checks_of_the_sources() {
    // ADR 055: more pieces than `MAX_EXPORT_INPUTS` in reverse source order need one run each.
    let probes = [sample_probe()];
    let reversed: Vec<SegmentBoundary> = (0..=MAX_EXPORT_INPUTS)
        .rev()
        .map(|index| {
            let start = i64::try_from(index).unwrap() * 90_000;
            piece(0, start, start + 90_000)
        })
        .collect();
    let refusal = |pieces: &[SegmentBoundary]| {
        plan_sources(ExportStreams::VideoOnly, &probes, pieces, &sample_preset()).unwrap_err()
    };
    assert_eq!(refusal(&reversed), ExportErrorCode::PiecesOutOfOrder);
    let mut unknown = reversed.clone();
    unknown[0].source = 1;
    assert_eq!(refusal(&unknown), ExportErrorCode::InvalidSources);
    let mut empty = reversed.clone();
    empty[1].out_pts = empty[1].in_pts;
    assert_eq!(refusal(&empty), ExportErrorCode::InvalidSegment);
    let mut ordered = reversed;
    ordered.reverse();
    assert!(plan_sources(
        ExportStreams::VideoOnly,
        &probes,
        &ordered,
        &sample_preset()
    )
    .is_ok());
}

#[test]
fn the_limit_counts_pieces_whatever_the_count_of_sources() {
    // ADR 055: the limit of pieces no longer lowers with each source.
    let probes = [sample_probe(), sample_probe()];
    // The pieces are in source order, so their runs fit (ADR 055).
    let pieces: Vec<SegmentBoundary> = (0..=MAX_EXPORT_PIECES)
        .map(|index| {
            let start = i64::try_from(index).unwrap() * 90_000;
            piece(index % 2, start, start + 90_000)
        })
        .collect();
    assert_eq!(
        plan_sources(ExportStreams::VideoOnly, &probes, &pieces, &sample_preset()).unwrap_err(),
        ExportErrorCode::TooManySegments
    );
    assert!(plan_sources(
        ExportStreams::VideoOnly,
        &probes,
        &pieces[..MAX_EXPORT_PIECES],
        &sample_preset()
    )
    .is_ok());
}

/// The plan of `pieces` over `count` sources, all at the path of the first of [`SOURCES`],
/// with the probe of [`sample_probe`].
fn plan_of_many_sources(
    count: usize,
    pieces: &[SegmentBoundary],
) -> Result<ExportPlan, ExportErrorCode> {
    let frames = AudioFrames::default();
    let probe = sample_probe();
    let sources: Vec<PlanSource<'_>> = (0..count)
        .map(|_| PlanSource {
            path: Path::new(SOURCES[0]),
            probe: &probe,
            audio_frames: &frames,
            other_audio_config: false,
            pictures: &[],
        })
        .collect();
    build_plan(
        &PlanRequest {
            sources: &sources,
            destination: Some(Path::new(DESTINATION)),
            segments: pieces,
            preset: &sample_preset(),
            streams: ExportStreams::VideoOnly,
            audio_mode: ExportAudioMode::Encode,
            audio_gain_tenths_db: None,
        },
        inspect_from(several_path_facts()),
    )
}

#[test]
fn more_sources_than_inputs_are_refused_in_the_order_of_adr_055() {
    // Each source needs one input, so an export uses at most `MAX_EXPORT_INPUTS` sources.
    let one_each = |count: usize| -> Vec<SegmentBoundary> {
        (0..count).map(|source| piece(source, 0, 90_000)).collect()
    };
    assert!(plan_of_many_sources(MAX_EXPORT_INPUTS, &one_each(MAX_EXPORT_INPUTS)).is_ok());
    let over = MAX_EXPORT_INPUTS + 1;
    assert_eq!(
        plan_of_many_sources(over, &one_each(over)).unwrap_err(),
        ExportErrorCode::TooManySources
    );

    // `noSegments`, `tooManySegments` and `invalidSources` come first.
    assert_eq!(
        plan_of_many_sources(over, &[]).unwrap_err(),
        ExportErrorCode::NoSegments
    );
    let mut many = one_each(over);
    many.resize(MAX_EXPORT_PIECES + 1, piece(0, 0, 90_000));
    assert_eq!(
        plan_of_many_sources(over, &many).unwrap_err(),
        ExportErrorCode::TooManySegments
    );
    let mut unknown = one_each(over);
    unknown[4].source = over;
    assert_eq!(
        plan_of_many_sources(over, &unknown).unwrap_err(),
        ExportErrorCode::InvalidSources
    );
    // `invalidSources` also comes before `invalidSegment`.
    let mut both = one_each(over);
    both[4].source = over;
    both[2].out_pts = both[2].in_pts;
    assert_eq!(
        plan_of_many_sources(over, &both).unwrap_err(),
        ExportErrorCode::InvalidSources
    );

    // `invalidSegment` and `piecesOutOfOrder` come after.
    let mut empty = one_each(over);
    empty[2].out_pts = empty[2].in_pts;
    assert_eq!(
        plan_of_many_sources(over, &empty).unwrap_err(),
        ExportErrorCode::TooManySources
    );
    let mut reversed = one_each(over);
    for index in (1..=MAX_EXPORT_INPUTS as i64).rev() {
        reversed.push(piece(0, index * 90_000, (index + 1) * 90_000));
    }
    assert_eq!(
        plan_of_many_sources(over, &reversed).unwrap_err(),
        ExportErrorCode::TooManySources
    );
}
