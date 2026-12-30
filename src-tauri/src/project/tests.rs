use super::*;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static TEST_DIRECTORY_COUNTER: AtomicU64 = AtomicU64::new(0);
const EXAMPLE: &str = r#"{
  "schemaVersion": 1,
  "sources": [{
    "id":"s1","path":"/clips/a.mp4","relPath":"a.mp4","size":1234,"mtime":1700000000,
    "videoStreamIndex":0,"videoTimeBase":{"n":1,"d":90000},"videoStartPts":"-1800",
    "videoEndPts":"32368200","videoDurationTicks":"32370000","approximateDurationSeconds":359.666667,
    "avgFrameRate":{"n":30000,"d":1001},"rFrameRate":{"n":30000,"d":1001},"reportedFrameCount":null
  },{
    "id":"s2","path":"/clips/b.mkv","relPath":"b.mkv","size":99,"mtime":1700000001,
    "videoStreamIndex":0,"videoTimeBase":{"n":1,"d":1000},"videoStartPts":"0",
    "videoEndPts":"5000","videoDurationTicks":null,"approximateDurationSeconds":5.0,
    "avgFrameRate":{"n":25,"d":1},"rFrameRate":{"n":25,"d":1},"reportedFrameCount":null
  }],
  "clips":[{"id":"c1","sourceId":"s1"},{"id":"c2","sourceId":"s2"},{"id":"c3","sourceId":"s1"}],
  "segments":[
    {"id":"g1","inClipId":"c1","inPts":"9000","outClipId":"c1","outPts":"27000"},
    {"id":"g2","inClipId":"c1","inPts":"32000000","outClipId":"c3","outPts":"9000"},
    {"id":"g3","inClipId":"c2","inPts":"0","outClipId":"c2","outPts":"5000"}
  ]
}"#;

#[test]
fn loads_and_round_trips_source_pts_schema_atomically() {
    let directory = TestDirectory::new();
    let path = directory.path.join("example.qcproj");
    fs::write(&path, EXAMPLE).unwrap();
    let project = load(&path).unwrap();
    assert_eq!(project.sources[0].video_start_pts, Some(Pts::new(-1800)));
    assert_eq!(project.sources[0].video_end_pts, Some(Pts::new(32_368_200)));
    assert_eq!(project.clips[1].source_id, "s2");
    assert_eq!(project.segments[0].out_pts, Pts::new(27000));
    assert_eq!(project.segments[1].out_clip_id, "c3");
    let written = save(&path, &project).unwrap();
    assert_eq!(load(&path).unwrap(), written);
    // Only the relative paths change: the save writes them from the place of the file.
    let mut expected = project.clone();
    for (source, written) in expected.sources.iter_mut().zip(&written.sources) {
        source.rel_path.clone_from(&written.rel_path);
    }
    assert_eq!(written, expected);
    assert_eq!(fs::read(&path).unwrap().last(), Some(&b'\n'));
}

#[test]
fn a_document_with_render_settings_is_refused() {
    // ADR 072 removes `renderSettings`, and no build wrote a file with it.
    let mut value: serde_json::Value = serde_json::from_str(EXAMPLE).unwrap();
    value["renderSettings"] = serde_json::json!({
        "frameRate": {"n": 30000, "d": 1001},
        "resolution": {"w": 1920, "h": 1080}
    });
    assert_json_error(value);
    let written =
        serde_json::to_value(serde_json::from_str::<ProjectFile>(EXAMPLE).unwrap()).unwrap();
    assert!(written.get("renderSettings").is_none());
}

#[test]
fn old_frame_grid_shape_is_a_normal_json_failure() {
    let directory = TestDirectory::new();
    let path = directory.path.join("old.qcproj");
    fs::write(&path, r#"{"schemaVersion":1,"timebase":{"n":30,"d":1},"resolution":{"w":1,"h":1},"sources":[],"clips":[],"segments":[]}"#).unwrap();
    assert!(matches!(load(&path), Err(ProjectFileError::Json(_))));
}

#[test]
fn rejects_unknown_runtime_fields() {
    let mut value: serde_json::Value = serde_json::from_str(EXAMPLE).unwrap();
    value["sources"][0]["proxy"] = serde_json::json!({"path":"cache.mov"});
    assert_json_error(value);
}

/// A segment on one clip, for the tests that need one more.
fn one_clip_segment(id: &str, clip: &str, in_pts: i64, out_pts: i64) -> Segment {
    Segment {
        id: id.to_owned(),
        in_clip_id: clip.to_owned(),
        in_pts: Pts::new(in_pts),
        out_clip_id: clip.to_owned(),
        out_pts: Pts::new(out_pts),
        name: None,
    }
}

fn assert_invalid_range(project: &ProjectFile) {
    assert!(matches!(
        validate_project(project),
        Err(ProjectValidationError::InvalidSegmentRange { .. })
    ));
}

#[test]
fn source_without_start_pts_is_valid_until_referenced() {
    let mut project: ProjectFile = serde_json::from_str(EXAMPLE).unwrap();
    project.sources[0].video_start_pts = None;
    project.segments.clear();
    assert!(validate_project(&project).is_ok());
    project.segments.push(one_clip_segment("g1", "c1", 0, 1));
    assert!(matches!(
        validate_project(&project),
        Err(ProjectValidationError::MissingSegmentStartPts { .. })
    ));
}

#[test]
fn a_crossing_needs_a_start_and_an_end_on_every_clip_it_passes() {
    let project: ProjectFile = serde_json::from_str(EXAMPLE).unwrap();
    let mut changed = project.clone();
    changed.sources[1].video_start_pts = None;
    changed.segments.retain(|segment| segment.id == "g2");
    assert!(matches!(
        validate_project(&changed),
        Err(ProjectValidationError::MissingSegmentStartPts { source_id, .. }) if source_id == "s2"
    ));
    changed = project.clone();
    changed.sources[1].video_end_pts = None;
    assert!(matches!(
        validate_project(&changed),
        Err(ProjectValidationError::SegmentCrossesUnknownEnd { index: 1, clip_id }) if clip_id == "c2"
    ));
    // The Out clip itself needs no end.
    changed = project;
    changed.sources[1].video_end_pts = None;
    changed.segments.retain(|segment| segment.id == "g1");
    changed
        .segments
        .push(one_clip_segment("g4", "c2", 0, 99_999));
    assert!(validate_project(&changed).is_ok());
}

#[test]
fn segment_boundaries_keep_the_one_form_and_the_sequence_order() {
    let project: ProjectFile = serde_json::from_str(EXAMPLE).unwrap();
    // An Out at the end of a clip is valid; one tick after it is not.
    let mut changed = project.clone();
    changed.segments[2].out_pts = Pts::new(5001);
    assert_invalid_range(&changed);
    // An In at the end of a clip is the start of the next clip, so it is refused.
    changed = project.clone();
    changed.segments[1].in_pts = Pts::new(32_368_200);
    assert_invalid_range(&changed);
    // An Out at the start of a clip is the end of the clip before it, so it is refused.
    changed = project.clone();
    changed.segments[1].out_pts = Pts::new(-1800);
    assert_invalid_range(&changed);
    // An In before the start of its clip.
    changed = project.clone();
    changed.segments[0].in_pts = Pts::new(-1801);
    assert_invalid_range(&changed);
    // The In clip after the Out clip.
    changed = project.clone();
    changed.segments[1].in_clip_id = "c3".to_owned();
    changed.segments[1].out_clip_id = "c1".to_owned();
    assert_invalid_range(&changed);
    // On two clips, the raw PTS values are not compared: 32000000 > 9000 is fine.
    assert!(validate_project(&project).is_ok());
}

#[test]
fn reads_an_end_that_is_not_after_the_start_as_unknown() {
    let mut project: ProjectFile = serde_json::from_str(EXAMPLE).unwrap();
    project.sources[1].video_end_pts = Some(Pts::new(0));
    // The end bounds nothing on its own clip, as `clipRange` reads it in TypeScript.
    project.segments.retain(|segment| segment.id == "g3");
    project.segments[0].out_pts = Pts::new(99_999);
    assert!(validate_project(&project).is_ok());
    // A crossing after that clip needs a known end.
    project.segments = vec![Segment {
        id: "g9".to_owned(),
        in_clip_id: "c2".to_owned(),
        in_pts: Pts::new(10),
        out_clip_id: "c3".to_owned(),
        out_pts: Pts::new(9000),
        name: None,
    }];
    assert!(matches!(
        validate_project(&project),
        Err(ProjectValidationError::SegmentCrossesUnknownEnd { index: 0, clip_id }) if clip_id == "c2"
    ));
}

#[test]
fn validates_clip_ids_and_sources() {
    let project: ProjectFile = serde_json::from_str(EXAMPLE).unwrap();
    let mut changed = project.clone();
    changed.clips[1].id = "c1".to_owned();
    assert!(matches!(
        validate_project(&changed),
        Err(ProjectValidationError::DuplicateClipId { index: 1 })
    ));
    changed = project.clone();
    changed.clips[0].id = String::new();
    assert!(matches!(
        validate_project(&changed),
        Err(ProjectValidationError::EmptyClipId { index: 0 })
    ));
    changed = project;
    changed.clips[2].source_id = "missing".to_owned();
    assert!(matches!(
        validate_project(&changed),
        Err(ProjectValidationError::UnknownClipSource { index: 2, source_id }) if source_id == "missing"
    ));
}

#[test]
fn validates_ids_references_time_bases_and_half_open_ranges() {
    let project: ProjectFile = serde_json::from_str(EXAMPLE).unwrap();
    let mut changed = project.clone();
    changed.sources.push(changed.sources[0].clone());
    assert!(matches!(
        validate_project(&changed),
        Err(ProjectValidationError::DuplicateSourceId { .. })
    ));
    changed = project.clone();
    changed.segments[0].out_pts = changed.segments[0].in_pts;
    assert!(matches!(
        validate_project(&changed),
        Err(ProjectValidationError::InvalidSegmentRange { .. })
    ));
    changed = project;
    changed.sources[0].video_time_base = Rational::new(-1, 90000).unwrap();
    assert!(matches!(
        validate_project(&changed),
        Err(ProjectValidationError::NonPositiveTimebase { .. })
    ));
}

#[test]
fn rejects_duplicate_segment_ids_and_unknown_segment_clips() {
    let project: ProjectFile = serde_json::from_str(EXAMPLE).unwrap();

    let mut duplicate = project.clone();
    duplicate
        .segments
        .push(one_clip_segment("g1", "c1", 30_000, 40_000));
    assert!(matches!(
        validate_project(&duplicate),
        Err(ProjectValidationError::DuplicateSegmentId { index: 3 })
    ));

    let mut unknown_clip = project;
    unknown_clip.segments[0].out_clip_id = "missing".to_owned();
    assert!(matches!(
        validate_project(&unknown_clip),
        Err(ProjectValidationError::UnknownSegmentClip {
            index: 0,
            field: "outClipId",
            clip_id
        }) if clip_id == "missing"
    ));
}

#[test]
fn nullable_durations_are_not_segment_prerequisites() {
    let mut project: ProjectFile = serde_json::from_str(EXAMPLE).unwrap();
    project.sources[0].video_duration_ticks = None;
    project.sources[0].approximate_duration_seconds = None;
    assert!(validate_project(&project).is_ok());
}

#[test]
fn rejects_invalid_approximate_duration_and_unsafe_metadata() {
    let mut project: ProjectFile = serde_json::from_str(EXAMPLE).unwrap();
    project.sources[0].approximate_duration_seconds = Some(f64::INFINITY);
    assert!(matches!(
        validate_project(&project),
        Err(ProjectValidationError::InvalidApproximateDuration { .. })
    ));
    project = serde_json::from_str(EXAMPLE).unwrap();
    project.sources[0].size = JAVASCRIPT_MAX_SAFE_INTEGER as u64 + 1;
    assert!(matches!(
        validate_project(&project),
        Err(ProjectValidationError::UnsafeInteger { .. })
    ));
}

#[test]
fn future_schema_is_typed_but_lower_version_uses_validation() {
    let directory = TestDirectory::new();
    let path = directory.path.join("version.qcproj");
    fs::write(
        &path,
        EXAMPLE.replace("\"schemaVersion\": 1", "\"schemaVersion\": 2"),
    )
    .unwrap();
    assert!(matches!(
        load(&path),
        Err(ProjectFileError::FutureSchemaVersion { found: 2, .. })
    ));
    fs::write(
        &path,
        EXAMPLE.replace("\"schemaVersion\": 1", "\"schemaVersion\": 0"),
    )
    .unwrap();
    assert!(matches!(
        load(&path),
        Err(ProjectFileError::Validation(
            ProjectValidationError::SchemaVersion {
                found: 0,
                expected: 1
            }
        ))
    ));
}

/// The text of a case of `src/features/timeline/segmentNameCases.json`, or `None` when the text
/// holds a surrogate without its pair, which a Rust string cannot hold.
fn shared_name_case_text(case: &serde_json::Value) -> Option<String> {
    let base = match case.get("text") {
        Some(text) => text.as_str().expect("a case text is a string").to_owned(),
        None => {
            let units: Vec<u16> = case["utf16"]
                .as_array()
                .expect("a case without text has UTF-16 units")
                .iter()
                .map(|unit| u16::try_from(unit.as_u64().expect("a unit")).expect("a unit"))
                .collect();
            String::from_utf16(&units).ok()?
        }
    };
    let repeat = case
        .get("repeat")
        .map_or(1, |repeat| repeat.as_u64().expect("a repeat count"));
    Some(base.repeat(usize::try_from(repeat).expect("a small repeat count")))
}

/// The samples of `src/features/timeline/segmentNameCases.json`, which the vitest of
/// `isValidSegmentName` in `src/features/timeline/segmentName.test.ts` runs too, so the two
/// rules of ADR 065 cannot drift.
#[test]
fn segment_names_agree_with_the_shared_cases_of_the_frontend() {
    let table: serde_json::Value = serde_json::from_str(include_str!(
        "../../../src/features/timeline/segmentNameCases.json"
    ))
    .expect("the shared cases are JSON");
    let cases = table["cases"].as_array().expect("the cases are a list");
    assert!(cases.len() >= 30, "the shared cases were read");
    for case in cases {
        let label = case["name"].as_str().expect("each case has a name");
        let valid = case["valid"]
            .as_bool()
            .expect("each case says whether it is valid");
        let Some(text) = shared_name_case_text(case) else {
            // A lone surrogate: the JSON reader refuses the document before validation.
            assert!(!valid, "{label}: a lone surrogate is never valid");
            let surrogate = case["utf16"]
                .as_array()
                .unwrap()
                .iter()
                .map(|unit| format!("\\u{:04x}", unit.as_u64().unwrap()))
                .collect::<String>();
            let document = EXAMPLE.replace(
                r#""outPts":"27000"}"#,
                &format!(r#""outPts":"27000","name":"{surrogate}"}}"#),
            );
            assert!(
                serde_json::from_str::<ProjectFile>(&document).is_err(),
                "{label}: the reader refuses the document"
            );
            continue;
        };
        assert_eq!(is_valid_segment_name(&text), valid, "{label}");
        let mut project: ProjectFile = serde_json::from_str(EXAMPLE).unwrap();
        project.segments[0].name = Some(text.clone());
        let checked = validate_project(&project);
        if valid {
            assert!(checked.is_ok(), "{label}");
            // The written document carries the name, and the reader gives it back.
            let json = serde_json::to_string(&project).unwrap();
            let read: ProjectFile = serde_json::from_str(&json).unwrap();
            assert_eq!(
                read.segments[0].name.as_deref(),
                Some(text.as_str()),
                "{label}"
            );
        } else {
            assert!(
                matches!(
                    checked,
                    Err(ProjectValidationError::InvalidSegmentName { index: 0 })
                ),
                "{label}"
            );
        }
    }
}

#[test]
fn a_segment_with_no_name_has_no_name_field() {
    let project: ProjectFile = serde_json::from_str(EXAMPLE).unwrap();
    assert!(project
        .segments
        .iter()
        .all(|segment| segment.name.is_none()));
    let value = serde_json::to_value(&project).unwrap();
    for segment in value["segments"].as_array().unwrap() {
        assert!(segment.get("name").is_none());
    }
}

#[test]
fn refuses_null_for_a_name() {
    let mut value: serde_json::Value = serde_json::from_str(EXAMPLE).unwrap();
    value["segments"][0]["name"] = serde_json::Value::Null;
    assert_json_error(value.clone());
    value["segments"][0]["name"] = serde_json::json!(5);
    assert_json_error(value);
}

#[test]
fn loads_and_saves_a_named_segment_and_refuses_a_bad_name_both_ways() {
    let directory = TestDirectory::new();
    let path = directory.path.join("named.qcproj");
    let mut value: serde_json::Value = serde_json::from_str(EXAMPLE).unwrap();
    value["segments"][1]["name"] = serde_json::json!("Intro 😀");
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    let project = load(&path).unwrap();
    assert_eq!(project.segments[1].name.as_deref(), Some("Intro 😀"));
    assert_eq!(project.segments[0].name, None);
    let written = save(&path, &project).unwrap();
    assert_eq!(load(&path).unwrap(), written);
    assert_eq!(written.segments, project.segments);

    // The reader refuses a name that is not valid.
    value["segments"][1]["name"] = serde_json::json!(" Intro");
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    assert!(matches!(
        load(&path),
        Err(ProjectFileError::Validation(
            ProjectValidationError::InvalidSegmentName { index: 1 }
        ))
    ));
    // The writer refuses it too, and leaves the file as it was.
    let before = fs::read(&path).unwrap();
    let mut bad = project;
    bad.segments[2].name = Some(String::new());
    assert!(matches!(
        save(&path, &bad),
        Err(ProjectFileError::Validation(
            ProjectValidationError::InvalidSegmentName { index: 2 }
        ))
    ));
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn a_source_with_no_audio_override_has_no_audio_stream_index_field() {
    let project: ProjectFile = serde_json::from_str(EXAMPLE).unwrap();
    assert!(project
        .sources
        .iter()
        .all(|source| source.audio_stream_index.is_none()));
    let value = serde_json::to_value(&project).unwrap();
    for source in value["sources"].as_array().unwrap() {
        assert!(source.get("audioStreamIndex").is_none());
    }
}

#[test]
fn loads_and_saves_the_audio_stream_index_of_a_source() {
    // ADR 070: the optional field of the override of a source.
    let directory = TestDirectory::new();
    let path = directory.path.join("override.qcproj");
    let mut value: serde_json::Value = serde_json::from_str(EXAMPLE).unwrap();
    value["sources"][1]["audioStreamIndex"] = serde_json::json!(3);
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    let project = load(&path).unwrap();
    assert_eq!(project.sources[0].audio_stream_index, None);
    assert_eq!(project.sources[1].audio_stream_index, Some(3));
    let written = save(&path, &project).unwrap();
    assert_eq!(load(&path).unwrap(), written);
    let written: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(written["sources"][1]["audioStreamIndex"], 3);
    assert!(written["sources"][0].get("audioStreamIndex").is_none());
    // Index 0 is a valid absolute index, and so is the largest u32.
    value["sources"][1]["audioStreamIndex"] = serde_json::json!(0);
    let zero: ProjectFile = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(zero.sources[1].audio_stream_index, Some(0));
    value["sources"][1]["audioStreamIndex"] = serde_json::json!(u32::MAX);
    let largest: ProjectFile = serde_json::from_value(value).unwrap();
    assert_eq!(largest.sources[1].audio_stream_index, Some(u32::MAX));
}

#[test]
fn refuses_an_audio_stream_index_that_is_null_or_not_a_u32() {
    let mut value: serde_json::Value = serde_json::from_str(EXAMPLE).unwrap();
    for bad in [
        serde_json::Value::Null,
        serde_json::json!(-1),
        serde_json::json!(1.5),
        serde_json::json!("1"),
        serde_json::json!(u64::from(u32::MAX) + 1),
    ] {
        value["sources"][0]["audioStreamIndex"] = bad;
        assert_json_error(value.clone());
    }
}

/// A fingerprint of the text form, for the tests below.
fn fingerprint(start: &str, hash: &str) -> SourceFingerprint {
    SourceFingerprint {
        start: start.to_owned(),
        fnv1a64: hash.to_owned(),
    }
}

#[test]
fn a_fingerprint_keeps_each_bound_of_its_form() {
    const HASH: &str = "9f3c5a7714e0b2d1";
    let size = 1_048_576 + 65_536;
    // The last 64 KiB in front of the size, and one byte in front of it.
    assert_eq!(
        parse_fingerprint(&fingerprint("1048576", HASH), size),
        Some((1_048_576, 0x9f3c_5a77_14e0_b2d1))
    );
    assert_eq!(parse_fingerprint(&fingerprint("1048575", HASH), size), None);
    assert_eq!(
        parse_fingerprint(&fingerprint(&(size - 1).to_string(), HASH), size),
        Some((size - 1, 0x9f3c_5a77_14e0_b2d1))
    );
    // The start must be smaller than the size.
    assert_eq!(
        parse_fingerprint(&fingerprint(&size.to_string(), HASH), size),
        None
    );
    assert_eq!(
        parse_fingerprint(&fingerprint("0", HASH), 1),
        Some((0, 0x9f3c_5a77_14e0_b2d1))
    );
    assert_eq!(parse_fingerprint(&fingerprint("0", HASH), 0), None);
    assert_eq!(
        parse_fingerprint(&fingerprint("0", HASH), 65_536),
        Some((0, 0x9f3c_5a77_14e0_b2d1))
    );
    assert_eq!(parse_fingerprint(&fingerprint("0", HASH), 65_537), None);
    // The start is a canonical decimal string of a u64.
    for start in [
        "",
        "01",
        "00",
        "+1",
        "-1",
        " 1",
        "1 ",
        "1.0",
        "1e3",
        "x",
        "18446744073709551616",
    ] {
        assert_eq!(
            parse_fingerprint(&fingerprint(start, HASH), u64::MAX),
            None,
            "{start:?}"
        );
    }
    assert_eq!(
        parse_fingerprint(&fingerprint("18446744073709551614", HASH), u64::MAX),
        Some((u64::MAX - 1, 0x9f3c_5a77_14e0_b2d1))
    );
    // The hash is exactly 16 lowercase hexadecimal digits.
    for hash in [
        "",
        "9f3c5a7714e0b2d",
        "9f3c5a7714e0b2d10",
        "9F3C5A7714E0B2D1",
        "9f3c5a7714e0b2dg",
        "+f3c5a7714e0b2d1",
        " f3c5a7714e0b2d1",
    ] {
        assert_eq!(
            parse_fingerprint(&fingerprint("1", hash), 100),
            None,
            "{hash:?}"
        );
    }
    assert_eq!(
        parse_fingerprint(&fingerprint("1", "0000000000000000"), 100),
        Some((1, 0))
    );
    assert_eq!(
        parse_fingerprint(&fingerprint("1", "ffffffffffffffff"), 100),
        Some((1, u64::MAX))
    );
    // The text form of the parts is the form that the parse reads.
    let text = SourceFingerprint::from_parts(7, 0xab);
    assert_eq!(text, fingerprint("7", "00000000000000ab"));
    assert_eq!(parse_fingerprint(&text, 8), Some((7, 0xab)));
}

#[test]
fn loads_and_saves_a_fingerprint_and_refuses_a_bad_one_both_ways() {
    let directory = TestDirectory::new();
    let path = directory.path.join("fingerprint.qcproj");
    let mut value: serde_json::Value = serde_json::from_str(EXAMPLE).unwrap();
    // The size of the first source is 1234.
    value["sources"][0]["fingerprint"] =
        serde_json::json!({ "start": "13", "fnv1a64": "9f3c5a7714e0b2d1" });
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    let project = load(&path).unwrap();
    assert_eq!(
        project.sources[0].fingerprint,
        Some(fingerprint("13", "9f3c5a7714e0b2d1"))
    );
    assert_eq!(project.sources[1].fingerprint, None);
    let written = save(&path, &project).unwrap();
    assert_eq!(load(&path).unwrap(), written);
    let read: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        read["sources"][0]["fingerprint"],
        serde_json::json!({ "start": "13", "fnv1a64": "9f3c5a7714e0b2d1" })
    );
    assert!(read["sources"][1].get("fingerprint").is_none());

    // The loader refuses a start that is not smaller than the size.
    value["sources"][0]["fingerprint"]["start"] = serde_json::json!("1234");
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    assert!(matches!(
        load(&path),
        Err(ProjectFileError::Validation(
            ProjectValidationError::InvalidFingerprint { index: 0 }
        ))
    ));
    // The writer refuses a bad fingerprint too, and leaves the file as it was.
    let before = fs::read(&path).unwrap();
    let mut bad = project.clone();
    bad.sources[1].fingerprint = Some(fingerprint("0", "9F3C5A7714E0B2D1"));
    assert!(matches!(
        save(&path, &bad),
        Err(ProjectFileError::Validation(
            ProjectValidationError::InvalidFingerprint { index: 1 }
        ))
    ));
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn refuses_a_fingerprint_that_is_null_or_not_of_its_shape() {
    let mut value: serde_json::Value = serde_json::from_str(EXAMPLE).unwrap();
    for bad in [
        serde_json::Value::Null,
        serde_json::json!("13:9f3c5a7714e0b2d1"),
        serde_json::json!({ "start": 13, "fnv1a64": "9f3c5a7714e0b2d1" }),
        serde_json::json!({ "start": "13" }),
        serde_json::json!({ "start": "13", "fnv1a64": "9f3c5a7714e0b2d1", "size": 1 }),
        // The derived reader of serde takes a sequence for a struct; this one does not.
        serde_json::json!(["13", "9f3c5a7714e0b2d1"]),
    ] {
        value["sources"][0]["fingerprint"] = bad;
        assert_json_error(value.clone());
    }
    assert!(
        serde_json::from_value::<SourceFingerprint>(serde_json::json!(["13", "9f3c5a7714e0b2d1"]))
            .is_err()
    );
    assert_eq!(
        serde_json::from_value::<SourceFingerprint>(serde_json::json!({
            "start": "13",
            "fnv1a64": "9f3c5a7714e0b2d1"
        }))
        .unwrap(),
        fingerprint("13", "9f3c5a7714e0b2d1")
    );
}

#[test]
fn validates_the_form_of_a_rel_path() {
    for valid in [
        "a.mp4",
        "clips/a.mp4",
        "../a.mp4",
        "../../x/y/a.mp4",
        "a b/ç.mkv",
        "a..b",
        "...",
        ".hidden",
    ] {
        assert!(is_valid_rel_path(valid), "{valid:?}");
    }
    for invalid in [
        "",
        "/a.mp4",
        "a//b.mp4",
        "a/",
        "./a.mp4",
        "a/./b.mp4",
        ".",
        "a/.",
        "/",
        // Only leading `..` parts, and then one or more names.
        "..",
        "../..",
        "a/..",
        "a/../b.mp4",
        "link/../take.mp4",
        "../a/../b.mp4",
        // A drive form in the first part, on every host.
        "C:/clips/a.mp4",
        "c:a.mp4",
        "Z:",
        "a\0b.mp4",
    ] {
        assert!(!is_valid_rel_path(invalid), "{invalid:?}");
    }
    #[cfg(windows)]
    for invalid in ["C:a.mp4", "a\\b.mp4", "\\a.mp4", "//server/share/a.mp4"] {
        assert!(!is_valid_rel_path(invalid), "{invalid:?}");
    }
}

#[test]
fn the_loader_refuses_a_rel_path_that_is_null_or_not_relative() {
    let directory = TestDirectory::new();
    let path = directory.path.join("relative.qcproj");
    let mut value: serde_json::Value = serde_json::from_str(EXAMPLE).unwrap();
    for bad in ["/clips/a.mp4", "", "a/./b.mp4", "a//b.mp4"] {
        value["sources"][1]["relPath"] = serde_json::json!(bad);
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(
            matches!(
                load(&path),
                Err(ProjectFileError::Validation(
                    ProjectValidationError::InvalidRelPath { index: 1 }
                ))
            ),
            "{bad:?}"
        );
    }
    value["sources"][1]["relPath"] = serde_json::Value::Null;
    assert_json_error(value.clone());
    // An entry with no relative path loads.
    value["sources"][1]
        .as_object_mut()
        .unwrap()
        .remove("relPath");
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    assert_eq!(load(&path).unwrap().sources[1].rel_path, None);
}

#[cfg(unix)]
#[test]
fn makes_the_relative_path_from_the_directory_to_the_source() {
    let base = Path::new("/Users/x/projects/cut");
    for (source, expected) in [
        ("/Users/x/projects/cut/a.mp4", Some("a.mp4")),
        (
            "/Users/x/projects/cut/clips/day 1/a.mp4",
            Some("clips/day 1/a.mp4"),
        ),
        ("/Users/x/projects/a.mp4", Some("../a.mp4")),
        (
            "/Users/x/videos/live/a.flv",
            Some("../../videos/live/a.flv"),
        ),
        ("/a.mp4", Some("../../../../a.mp4")),
        // The directory itself is not a file.
        ("/Users/x/projects/cut", None),
        // A path with no name after the `..` parts, and a `..` after a name.
        ("/Users/x/projects", None),
        ("/Users/x/projects/cut/a/../b.mp4", None),
        ("clips/a.mp4", None),
    ] {
        assert_eq!(
            relative_path(base, Path::new(source)).as_deref(),
            expected,
            "{source}"
        );
    }
    assert_eq!(
        relative_path(Path::new("/"), Path::new("/a.mp4")).as_deref(),
        Some("a.mp4")
    );
    assert_eq!(relative_path(Path::new("cut"), Path::new("/a.mp4")), None);
}

#[cfg(windows)]
#[test]
fn makes_the_relative_path_on_one_drive_or_share_only() {
    let base = Path::new(r"\\?\C:\Users\x\cut");
    for (source, expected) in [
        (r"\\?\C:\Users\x\cut\a.mp4", Some("a.mp4")),
        (r"\\?\C:\Users\x\cut\clips\a.mp4", Some("clips/a.mp4")),
        (r"\\?\C:\Users\x\videos\a.mp4", Some("../videos/a.mp4")),
        // A verbatim drive and a plain drive of the same letter are one root.
        (r"c:\Users\x\a.mp4", Some("../a.mp4")),
        // Another drive and a share have another root.
        (r"\\?\D:\Users\x\cut\a.mp4", None),
        (r"\\?\UNC\server\share\a.mp4", None),
        (r"\\server\share\a.mp4", None),
    ] {
        assert_eq!(
            relative_path(base, Path::new(source)).as_deref(),
            expected,
            "{source}"
        );
    }
    let share = Path::new(r"\\?\UNC\Server\Share\cut");
    assert_eq!(
        relative_path(share, Path::new(r"\\server\share\v\a.mp4")).as_deref(),
        Some("../v/a.mp4")
    );
    assert_eq!(
        relative_path(share, Path::new(r"\\server\other\a.mp4")),
        None
    );
}

#[test]
fn roots_compare_with_ascii_case_folding_only() {
    assert!(same_root(&RootKey::Plain, &RootKey::Plain));
    assert!(same_root(&RootKey::Disk(b'c'), &RootKey::Disk(b'C')));
    assert!(!same_root(&RootKey::Disk(b'C'), &RootKey::Disk(b'D')));
    assert!(same_root(
        &RootKey::Share("Server", "Share"),
        &RootKey::Share("SERVER", "share")
    ));
    // Names that differ outside ASCII are two roots, and the entry gets no relPath.
    assert!(!same_root(
        &RootKey::Share("server", "Ärzte"),
        &RootKey::Share("server", "ärzte")
    ));
    assert!(!same_root(
        &RootKey::Share("Ünit", "share"),
        &RootKey::Share("ünit", "share")
    ));
    assert!(!same_root(&RootKey::Plain, &RootKey::Disk(b'C')));
    assert!(!same_root(
        &RootKey::Other(r"\\?\Volume{1}"),
        &RootKey::Other(r"\\?\volume{1}")
    ));
}

#[test]
fn the_revision_of_a_project_file_is_the_sha_256_digest_of_its_bytes() {
    // The digests of FIPS 180-2.
    assert_eq!(
        file_revision(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        file_revision(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_ne!(file_revision(b"abc"), file_revision(b"abd"));

    // The load and the save answer the digest of the bytes of the file.
    let directory = TestDirectory::new();
    let path = directory.path.join("revision.qcproj");
    let example: ProjectFile = serde_json::from_str(EXAMPLE).unwrap();
    let (_, saved) = save_with_revision(&path, &example).unwrap();
    let bytes = fs::read(&path).unwrap();
    assert_eq!(saved, file_revision(&bytes));
    assert!(is_file_revision(&saved));
    for wrong in [
        String::new(),
        saved[1..].to_owned(),
        format!("{saved}0"),
        saved.to_uppercase(),
        format!("{}g", &saved[1..]),
        format!(" {}", &saved[1..]),
        "1-2".to_owned(),
    ] {
        assert!(!is_file_revision(&wrong), "{wrong:?}");
    }
    let (loaded, revision) = load_with_revision(&path).unwrap();
    assert_eq!(revision, saved);
    assert_eq!(
        read_file_revision(fs::File::open(&path).unwrap()).unwrap(),
        saved
    );
    assert_eq!(load(&path).unwrap(), loaded);

    // A second save of the same document writes the same bytes: the same revision.
    assert_eq!(save_with_revision(&path, &example).unwrap().1, saved);
    // A save that fails answers no revision and leaves the file.
    let mut refused = example;
    refused.segments[0].out_pts = refused.segments[0].in_pts;
    assert!(save_with_revision(&path, &refused).is_err());
    assert_eq!(load_with_revision(&path).unwrap().1, saved);

    // The revision of a file does not need a valid document, and it has the size limit.
    fs::write(&path, b"not a project").unwrap();
    assert_eq!(
        read_file_revision(fs::File::open(&path).unwrap()).unwrap(),
        file_revision(b"not a project")
    );
    assert!(matches!(
        read_limited(&path, 12),
        Err(ProjectFileError::TooLarge { limit: 12 })
    ));
    assert!(read_limited(&path, 13).is_ok());
    assert!(matches!(
        read_limited(&directory.path.join("gone.qcproj"), 13),
        Err(ProjectFileError::Io(_))
    ));
}

#[test]
fn the_size_of_a_project_file_has_a_limit_both_ways() {
    assert_eq!(PROJECT_FILE_MAX_BYTES, 32 * 1024 * 1024);
    let directory = TestDirectory::new();
    let path = directory.path.join("limit.qcproj");
    fs::write(&path, EXAMPLE).unwrap();
    let size = EXAMPLE.len() as u64;
    assert!(load_within(&path, size).is_ok());
    assert!(matches!(
        load_within(&path, size - 1),
        Err(ProjectFileError::TooLarge { limit }) if limit == size - 1
    ));
    // A file far over the limit is refused before the JSON reader sees it.
    fs::write(&path, vec![b'x'; 10_000]).unwrap();
    assert!(matches!(
        load_within(&path, 100),
        Err(ProjectFileError::TooLarge { limit: 100 })
    ));

    // The save refuses a document over the limit before the write.
    let project: ProjectFile = serde_json::from_str(EXAMPLE).unwrap();
    let written = save_within(&path, &project, PROJECT_FILE_MAX_BYTES).unwrap();
    let length = fs::read(&path).unwrap().len() as u64;
    assert!(save_within(&path, &project, length).is_ok());
    let before = fs::read(&path).unwrap();
    assert!(matches!(
        save_within(&path, &project, length - 1),
        Err(ProjectFileError::TooLarge { .. })
    ));
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(load(&path).unwrap(), written);
}

#[test]
fn the_path_of_a_source_is_not_empty_and_has_no_nul() {
    let directory = TestDirectory::new();
    let path = directory.path.join("paths.qcproj");
    let mut value: serde_json::Value = serde_json::from_str(EXAMPLE).unwrap();
    for bad in ["", "/clips/a\0.mp4"] {
        value["sources"][1]["path"] = serde_json::json!(bad);
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(
            matches!(
                load(&path),
                Err(ProjectFileError::Validation(
                    ProjectValidationError::InvalidSourcePath { index: 1 }
                ))
            ),
            "{bad:?}"
        );
        let mut project: ProjectFile = serde_json::from_str(EXAMPLE).unwrap();
        project.sources[0].path = bad.to_owned();
        assert!(
            matches!(
                save(directory.path.join("save.qcproj"), &project),
                Err(ProjectFileError::Validation(
                    ProjectValidationError::InvalidSourcePath { index: 0 }
                ))
            ),
            "{bad:?}"
        );
    }
}

/// The cases of `src/features/project/pathTextCases.json`, which the vitest of
/// `validateProjectDocument` runs too: Rust never answers `load_project` with a path text that
/// the page refuses, and the page refuses each one that Rust refuses.
#[test]
fn path_texts_agree_with_the_shared_cases_of_the_frontend() {
    let table: serde_json::Value = serde_json::from_str(include_str!(
        "../../../src/features/project/pathTextCases.json"
    ))
    .expect("the shared cases are JSON");
    let directory = TestDirectory::new();
    let path = directory.path.join("cases.qcproj");
    let rel_cases = table["relPath"].as_array().expect("relPath cases");
    let path_cases = table["path"].as_array().expect("path cases");
    assert!(rel_cases.len() >= 20 && path_cases.len() >= 4);
    for case in rel_cases {
        let text = case["text"].as_str().unwrap();
        let valid = case["valid"].as_bool().unwrap();
        assert_eq!(is_valid_rel_path(text), valid, "relPath {text:?}");
        let mut value: serde_json::Value = serde_json::from_str(EXAMPLE).unwrap();
        value["sources"][0]["relPath"] = serde_json::json!(text);
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        let loaded = load(&path);
        if valid {
            assert!(loaded.is_ok(), "relPath {text:?}");
        } else {
            assert!(
                matches!(
                    loaded,
                    Err(ProjectFileError::Validation(
                        ProjectValidationError::InvalidRelPath { index: 0 }
                    ))
                ),
                "relPath {text:?}"
            );
        }
    }
    for case in path_cases {
        let text = case["text"].as_str().unwrap();
        let valid = case["valid"].as_bool().unwrap();
        assert_eq!(is_valid_source_path(text), valid, "path {text:?}");
        let mut value: serde_json::Value = serde_json::from_str(EXAMPLE).unwrap();
        value["sources"][0]["path"] = serde_json::json!(text);
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        assert_eq!(load(&path).is_ok(), valid, "path {text:?}");
    }
}

#[test]
fn the_save_writes_the_relative_path_of_each_source_itself() {
    let directory = TestDirectory::new();
    let root = fs::canonicalize(&directory.path).unwrap();
    let projects = root.join("projects");
    fs::create_dir(&projects).unwrap();
    let path = projects.join("cut.qcproj");
    let mut project: ProjectFile = serde_json::from_str(EXAMPLE).unwrap();
    // The source files do not have to exist.
    project.sources[0].path = projects
        .join("clips")
        .join("a.mp4")
        .to_str()
        .unwrap()
        .to_owned();
    project.sources[1].path = root
        .join("videos")
        .join("b.mkv")
        .to_str()
        .unwrap()
        .to_owned();
    project.sources[0].rel_path = Some("ignored.mp4".to_owned());
    project.sources[1].rel_path = None;
    let written = save(&path, &project).unwrap();
    assert_eq!(written.sources[0].rel_path.as_deref(), Some("clips/a.mp4"));
    assert_eq!(
        written.sources[1].rel_path.as_deref(),
        Some("../videos/b.mkv")
    );
    assert_eq!(load(&path).unwrap(), written);
    // The same file in the directory of the project.
    project.sources[0].path = projects.join("a.mp4").to_str().unwrap().to_owned();
    let written = save(&path, &project).unwrap();
    assert_eq!(written.sources[0].rel_path.as_deref(), Some("a.mp4"));
    // A path that is not absolute gets none, and the caller's value does not stay.
    project.sources[0].path = "clips/a.mp4".to_owned();
    let written = save(&path, &project).unwrap();
    assert_eq!(written.sources[0].rel_path, None);
    let read: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert!(read["sources"][0].get("relPath").is_none());
}

#[cfg(unix)]
#[test]
fn the_save_measures_from_the_canonical_directory_of_the_destination() {
    // A link to the directory: the relative path starts at the directory that it names.
    let directory = TestDirectory::new();
    let root = fs::canonicalize(&directory.path).unwrap();
    let real = root.join("real").join("deep");
    fs::create_dir_all(&real).unwrap();
    std::os::unix::fs::symlink(&real, root.join("link")).unwrap();
    let mut project: ProjectFile = serde_json::from_str(EXAMPLE).unwrap();
    project.sources[0].path = root.join("a.mp4").to_str().unwrap().to_owned();
    let written = save(root.join("link").join("cut.qcproj"), &project).unwrap();
    assert_eq!(written.sources[0].rel_path.as_deref(), Some("../../a.mp4"));
}

#[test]
fn the_candidates_are_the_relative_path_and_then_the_path_once_each() {
    let mut source = serde_json::from_str::<ProjectFile>(EXAMPLE)
        .unwrap()
        .sources[0]
        .clone();
    let directory = std::env::temp_dir().join("projects").join("cut");
    let text = |path: PathBuf| path.to_str().unwrap().to_owned();
    source.path = text(std::env::temp_dir().join("old").join("a.mp4"));

    source.rel_path = Some("clips/a.mp4".to_owned());
    assert_eq!(
        candidate_paths(&directory, &source),
        vec![
            text(directory.join("clips").join("a.mp4")),
            source.path.clone()
        ]
    );
    // `..` takes the last component off, by the text of the path.
    source.rel_path = Some("../../old/a.mp4".to_owned());
    assert_eq!(
        candidate_paths(&directory, &source),
        vec![source.path.clone()]
    );
    source.rel_path = Some("../a.mp4".to_owned());
    assert_eq!(
        candidate_paths(&directory, &source),
        vec![
            text(std::env::temp_dir().join("projects").join("a.mp4")),
            source.path.clone()
        ]
    );
    // With no relative path, the path alone.
    source.rel_path = None;
    assert_eq!(
        candidate_paths(&directory, &source),
        vec![source.path.clone()]
    );
}

#[test]
fn a_saved_project_finds_its_sources_at_the_relative_path_after_a_move() {
    let directory = TestDirectory::new();
    let root = fs::canonicalize(&directory.path).unwrap();
    let old = root.join("old");
    fs::create_dir_all(old.join("clips")).unwrap();
    let mut project: ProjectFile = serde_json::from_str(EXAMPLE).unwrap();
    project.sources[0].path = old.join("clips").join("a.mp4").to_str().unwrap().to_owned();
    project.sources[1].path = root.join("b.mkv").to_str().unwrap().to_owned();
    let written = save(old.join("cut.qcproj"), &project).unwrap();
    // The folder of the project moves with its clips.
    let new = root.join("new");
    fs::rename(&old, &new).unwrap();
    let loaded = load(new.join("cut.qcproj")).unwrap();
    assert_eq!(loaded, written);
    assert_eq!(
        candidate_paths(&new, &loaded.sources[0]),
        vec![
            new.join("clips").join("a.mp4").to_str().unwrap().to_owned(),
            loaded.sources[0].path.clone()
        ]
    );
    assert_eq!(
        candidate_paths(&new, &loaded.sources[1]),
        vec![loaded.sources[1].path.clone()]
    );
}

fn assert_json_error(value: serde_json::Value) {
    let directory = TestDirectory::new();
    let path = directory.path.join("invalid.qcproj");
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    assert!(matches!(load(&path), Err(ProjectFileError::Json(_))));
}

struct TestDirectory {
    path: PathBuf,
}
impl TestDirectory {
    fn new() -> Self {
        for _ in 0..1000 {
            let sequence = TEST_DIRECTORY_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "quipclip-project-test-{}-{sequence}",
                std::process::id()
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self { path },
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => panic!("could not create test directory: {error}"),
            }
        }
        panic!("could not create a unique test directory")
    }
}
impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}
