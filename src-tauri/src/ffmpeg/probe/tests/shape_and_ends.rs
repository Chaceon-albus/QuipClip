//! The shape of the picture, and the reads of the import that give the exact start and end of
//! a source.

use super::*;

// -- the shape of the picture and the end of the video -------------------------------------

fn sample_aspect_ratio_of(value: Option<&str>) -> Option<Rational> {
    let mut raw = base_probe();
    if let Some(value) = value {
        raw["streams"][0]["sample_aspect_ratio"] = serde_json::json!(value);
    }
    parse_value(raw).unwrap().sample_aspect_ratio
}

#[test]
fn the_sample_aspect_ratio_is_a_positive_ratio_or_none() {
    assert_eq!(sample_aspect_ratio_of(Some("1:1")), Rational::new(1, 1));
    assert_eq!(sample_aspect_ratio_of(Some("64:45")), Rational::new(64, 45));
    assert_eq!(sample_aspect_ratio_of(Some("32:30")), Rational::new(16, 15));
    assert_eq!(sample_aspect_ratio_of(Some("0:1")), None);
    assert_eq!(sample_aspect_ratio_of(Some("1:0")), None);
    assert_eq!(sample_aspect_ratio_of(Some("-4:3")), None);
    assert_eq!(sample_aspect_ratio_of(Some("N/A")), None);
    assert_eq!(sample_aspect_ratio_of(Some("4/3")), None);
    assert_eq!(sample_aspect_ratio_of(Some("")), None);
    assert_eq!(sample_aspect_ratio_of(None), None);
    let value = serde_json::to_value(parse_value(base_probe()).unwrap()).unwrap();
    assert_eq!(value["sampleAspectRatio"], Value::Null);
}

fn rotation_of(side_data: Option<Value>, rotate_tag: Option<&str>) -> u16 {
    turned_probe(side_data, rotate_tag).rotation
}

fn turned_probe(side_data: Option<Value>, rotate_tag: Option<&str>) -> MediaProbe {
    let mut raw = base_probe();
    if let Some(side_data) = side_data {
        raw["streams"][0]["side_data_list"] = side_data;
    }
    if let Some(rotate) = rotate_tag {
        raw["streams"][0]["tags"] = serde_json::json!({ "rotate": rotate });
    }
    parse_value(raw).unwrap()
}

fn display_matrix(rotation: Value) -> Value {
    serde_json::json!([{
        "side_data_type": "Display Matrix",
        "displaymatrix": "\n00000000:            0       65536           0\n",
        "rotation": rotation
    }])
}

#[test]
fn the_rotation_is_the_clockwise_quarter_turn_of_the_display_matrix_or_the_rotate_tag() {
    // ffprobe prints the counter-clockwise angle of the matrix.
    assert_eq!(
        rotation_of(Some(display_matrix(serde_json::json!(-90))), None),
        90
    );
    assert_eq!(
        rotation_of(Some(display_matrix(serde_json::json!(90))), None),
        270
    );
    assert_eq!(
        rotation_of(Some(display_matrix(serde_json::json!(180))), None),
        180
    );
    assert_eq!(
        rotation_of(Some(display_matrix(serde_json::json!(-180))), None),
        180
    );
    assert_eq!(
        rotation_of(Some(display_matrix(serde_json::json!(0))), None),
        0
    );
    assert_eq!(
        rotation_of(Some(display_matrix(serde_json::json!(-90.0))), None),
        90
    );
    // Only an exact quarter turn counts; any other angle reads as 0, as FFmpeg transposes
    // only a quarter turn and otherwise keeps the size of the frame.
    assert_eq!(
        rotation_of(Some(display_matrix(serde_json::json!(-89.5))), None),
        0
    );
    assert_eq!(
        rotation_of(Some(display_matrix(serde_json::json!(-91))), None),
        0
    );
    assert_eq!(
        rotation_of(Some(display_matrix(serde_json::json!(179.2))), None),
        0
    );
    assert_eq!(
        rotation_of(Some(display_matrix(serde_json::json!(0.5))), None),
        0
    );
    assert_eq!(
        rotation_of(Some(display_matrix(serde_json::json!(-88.5))), None),
        0
    );
    assert_eq!(
        rotation_of(Some(display_matrix(serde_json::json!(-30))), None),
        0
    );
    assert_eq!(
        rotation_of(Some(display_matrix(serde_json::json!(-50))), None),
        0
    );
    assert_eq!(
        rotation_of(Some(display_matrix(serde_json::json!(-135.5))), None),
        0
    );
    assert_eq!(rotation_of(None, Some("45")), 0);
    assert_eq!(
        rotation_of(Some(display_matrix(serde_json::json!(-450))), None),
        90
    );
    // The legacy tag is clockwise already, and the matrix comes first.
    assert_eq!(rotation_of(None, Some("90")), 90);
    assert_eq!(rotation_of(None, Some("270")), 270);
    assert_eq!(rotation_of(None, Some("-90")), 270);
    assert_eq!(
        rotation_of(Some(display_matrix(serde_json::json!(-180))), Some("90")),
        180
    );
    // A matrix without a usable angle leaves the tag, and nothing reads as 0.
    assert_eq!(
        rotation_of(Some(display_matrix(serde_json::json!("x"))), Some("90")),
        90
    );
    assert_eq!(rotation_of(None, None), 0);
    assert_eq!(rotation_of(None, Some("N/A")), 0);
    // Other side data and a list of an unknown form never fail the probe.
    assert_eq!(
        rotation_of(
            Some(serde_json::json!([{"side_data_type": "CPB properties"}])),
            None
        ),
        0
    );
    assert_eq!(rotation_of(Some(serde_json::json!("odd")), None), 0);
    let value = serde_json::to_value(parse_value(base_probe()).unwrap()).unwrap();
    assert_eq!(value["rotation"], 0);
}

#[test]
fn each_display_matrix_counts_also_one_without_a_quarter_turn() {
    let has = |side_data: Option<Value>, rotate_tag: Option<&str>| {
        turned_probe(side_data, rotate_tag).has_display_matrix
    };
    for rotation in [-90, 45, 0] {
        assert!(has(Some(display_matrix(rotation.into())), None));
    }
    assert!(has(None, Some("45")));
    assert!(!has(None, None));
    let other = serde_json::json!([{"side_data_type": "CPB properties"}]);
    assert!(!has(Some(other), None));
}

fn tail_probe() -> MediaProbe {
    let mut raw = base_probe();
    raw["streams"][0]["time_base"] = serde_json::json!("1/15360");
    raw["streams"][0]["start_pts"] = serde_json::json!(0);
    raw["streams"][0]["avg_frame_rate"] = serde_json::json!("30/1");
    parse_value(raw).unwrap()
}

fn tail_answer(probe: &MediaProbe, packets: Value) -> VideoTail {
    let json = serde_json::to_vec(&serde_json::json!({ "packets": packets })).unwrap();
    parse_video_tail_json(&json, probe).unwrap()
}

/// The end that `packets` give, as the answer of a read that starts at a keyframe: the first
/// packet takes the flags `K__` when it has no flags of its own.
fn tail_end(probe: &MediaProbe, mut packets: Value) -> Option<Pts> {
    if let Some(first) = packets.get_mut(0).and_then(Value::as_object_mut) {
        first
            .entry("flags")
            .or_insert_with(|| serde_json::json!("K__"));
    }
    match tail_answer(probe, packets) {
        VideoTail::Read(end) => end,
        VideoTail::WithoutKeyframe => panic!("the answer has a keyframe"),
    }
}

#[test]
fn the_end_of_the_video_is_the_largest_pts_plus_duration_of_the_presented_packets() {
    let probe = tail_probe();
    // The last packets of a 2 s H.264 file at 30 fps, in decode order: the packet with the
    // largest pts is not the last one.
    let packets = serde_json::json!([
        {"pts": 26624, "duration": 512, "flags": "K__"},
        {"pts": 28160, "duration": 512, "flags": "___"},
        {"pts": 28672, "duration": 512, "flags": "___"},
        {"pts": 30208, "duration": 512, "flags": "___"},
        {"pts": 29184, "duration": 512, "flags": "___"},
        {"pts": 29696, "duration": 512, "flags": "___"}
    ]);
    assert_eq!(tail_end(&probe, packets), Some(Pts::new(30720)));
    // A packet flagged as discarded is not presented, whatever its time.
    let packets = serde_json::json!([
        {"pts": 22016, "duration": 512, "flags": "K__"},
        {"pts": 23552, "duration": 512, "flags": "_D_"},
        {"pts": 22528, "duration": 512, "flags": "___"},
        {"pts": 23040, "duration": 512, "flags": "KD_"}
    ]);
    assert_eq!(tail_end(&probe, packets), Some(Pts::new(23040)));
    // A pts and a duration as text count.
    let packets = serde_json::json!([{"pts": "1024", "duration": "512"}]);
    assert_eq!(tail_end(&probe, packets), Some(Pts::new(1536)));
}

#[test]
fn a_presented_packet_without_a_pts_makes_the_end_unknown() {
    let probe = tail_probe();
    // An MPEG-2 program stream with B-frames lists its last packets in decode order with
    // `pts` `N/A`; the largest pts of the others ends early, so there is no end.
    let packets = serde_json::json!([
        {"pts": 1024, "duration": 512, "flags": "K__"},
        {"pts": 2048, "duration": 512, "flags": "___"},
        {"pts": "N/A", "duration": 512, "flags": "___"},
        {"duration": 512, "flags": "___"}
    ]);
    assert_eq!(tail_end(&probe, packets), None);
    let packets = serde_json::json!([
        {"pts": 1024, "duration": 512, "flags": "K__"},
        {"pts": "x", "duration": 512}
    ]);
    assert_eq!(tail_end(&probe, packets), None);
    // A discarded packet without a pts is not presented, so it does not count.
    let packets = serde_json::json!([
        {"pts": 1024, "duration": 512, "flags": "K__"},
        {"pts": "N/A", "duration": 512, "flags": "_D_"}
    ]);
    assert_eq!(tail_end(&probe, packets), Some(Pts::new(1536)));
}

#[test]
fn an_answer_without_a_keyframe_is_not_a_tail() {
    let probe = tail_probe();
    // A TS asked for a start past its end lists one packet, not the one with the largest
    // pts.
    let packets = serde_json::json!([{"pts": 2_817_000, "duration": 3000, "flags": "___"}]);
    assert_eq!(tail_answer(&probe, packets), VideoTail::WithoutKeyframe);
    let packets = serde_json::json!([{"pts": 512, "duration": 512}]);
    assert_eq!(tail_answer(&probe, packets), VideoTail::WithoutKeyframe);
    assert_eq!(
        tail_answer(&probe, serde_json::json!([])),
        VideoTail::WithoutKeyframe
    );
    assert_eq!(
        parse_video_tail_json(b"{}", &probe).unwrap(),
        VideoTail::WithoutKeyframe
    );
    // A discarded keyframe still shows that the read started at a keyframe.
    let packets = serde_json::json!([
        {"pts": 0, "duration": 512, "flags": "KD_"},
        {"pts": 512, "duration": 512, "flags": "___"}
    ]);
    assert_eq!(
        tail_answer(&probe, packets),
        VideoTail::Read(Some(Pts::new(1024)))
    );
}

#[test]
fn a_packet_without_a_duration_lasts_the_nominal_interval_rounded_up() {
    let mut probe = tail_probe();
    // 30 fps in 1/15360 is 512 ticks exactly.
    let packets = serde_json::json!([
        {"pts": 1024, "duration": 512},
        {"pts": 1536}
    ]);
    assert_eq!(tail_end(&probe, packets.clone()), Some(Pts::new(2048)));
    let zero = serde_json::json!([{"pts": 1024, "duration": 512}, {"pts": 1536, "duration": 0}]);
    assert_eq!(tail_end(&probe, zero), Some(Pts::new(2048)));
    // Every packet without a duration takes the interval, not only the last one.
    let packets_in_front = serde_json::json!([
        {"pts": 0, "duration": 100},
        {"pts": 1536},
        {"pts": 1600, "duration": 100}
    ]);
    assert_eq!(
        tail_end(&probe, packets_in_front.clone()),
        Some(Pts::new(2048))
    );
    // 30000/1001 in 1/90000 is 3003 ticks; 29.97 in 1/1000 is 33.36 ticks, so 34.
    probe.video_time_base = Rational::new(1, 1000).unwrap();
    probe.avg_frame_rate = Rational::new(30000, 1001);
    assert_eq!(tail_end(&probe, packets.clone()), Some(Pts::new(1570)));
    probe.video_time_base = Rational::new(1, 90000).unwrap();
    assert_eq!(tail_end(&probe, packets.clone()), Some(Pts::new(4539)));
    // `r_frame_rate` stands in for a missing average rate.
    probe.avg_frame_rate = None;
    probe.r_frame_rate = Rational::new(25, 1);
    assert_eq!(
        tail_end(&probe, packets.clone()),
        Some(Pts::new(1536 + 3600))
    );
    // An interval below one tick is one tick.
    probe.r_frame_rate = Rational::new(1_000_000, 1);
    assert_eq!(tail_end(&probe, packets.clone()), Some(Pts::new(1537)));
    // Without a rate, any packet that needs the interval makes the end unknown, the last
    // one or one in front of it.
    probe.r_frame_rate = None;
    assert_eq!(tail_end(&probe, packets), None);
    assert_eq!(tail_end(&probe, packets_in_front), None);
    // Packets that all have a duration need no rate, and a packet in front of the one with
    // the largest pts that ends later still decides the end.
    let packets = serde_json::json!([{"pts": 0, "duration": 9000}, {"pts": 1536, "duration": 512}]);
    assert_eq!(tail_end(&probe, packets), Some(Pts::new(9000)));
}

#[test]
fn a_tail_without_a_presented_packet_or_with_an_end_not_after_the_start_has_no_end() {
    let mut probe = tail_probe();
    let discarded = serde_json::json!([{"pts": 512, "duration": 512, "flags": "KD_"}]);
    assert_eq!(tail_end(&probe, discarded), None);
    assert!(parse_video_tail_json(b"{", &probe).is_err());

    probe.video_start_pts = Some(Pts::new(1024));
    let packets = serde_json::json!([{"pts": 0, "duration": 512}, {"pts": 512, "duration": 512}]);
    assert_eq!(tail_end(&probe, packets), None);
    let packets = serde_json::json!([{"pts": 512, "duration": 513}]);
    assert_eq!(tail_end(&probe, packets), Some(Pts::new(1025)));
    // A sum past the range of a PTS is no end.
    let packets = serde_json::json!([{"pts": i64::MAX, "duration": 1}]);
    assert_eq!(tail_end(&probe, packets), None);
    // The end is a PTS string on the wire.
    probe.video_end_pts = Some(Pts::new(30720));
    let value = serde_json::to_value(&probe).unwrap();
    assert_eq!(value["videoEndPts"], "30720");
    probe.video_end_pts = None;
    let value = serde_json::to_value(&probe).unwrap();
    assert_eq!(value["videoEndPts"], Value::Null);
}

#[test]
fn the_tail_read_starts_ten_seconds_before_the_approximate_end_and_not_before_zero() {
    let decimal = |text: Option<&str>| text.and_then(Rational::from_decimal_str);
    let start = |format: Option<&str>, video: Option<&str>, duration: Option<f64>| {
        video_tail_start(decimal(format), decimal(video), duration)
    };
    assert_eq!(
        start(Some("1.5"), None, Some(60.9)),
        Rational::from_decimal_str("51.5")
    );
    assert_eq!(start(None, None, Some(60.9)), Rational::new(50, 1));
    // Without a container start, the exact start of the video stands in.
    assert_eq!(
        start(None, Some("1000.04"), Some(60.9)),
        Rational::from_decimal_str("1050.04")
    );
    assert_eq!(
        start(Some("1.5"), Some("1000"), Some(60.9)),
        Rational::from_decimal_str("51.5")
    );
    assert_eq!(start(Some("1.5"), None, Some(2.0)), Rational::new(0, 1));
    assert_eq!(start(Some("-5"), None, Some(12.0)), Rational::new(0, 1));
    assert_eq!(start(Some("1.5"), None, None), None);
    assert_eq!(start(Some("1.5"), None, Some(f64::NAN)), None);
    assert_eq!(start(Some("1.5"), None, Some(-1.0)), None);

    let restart = |format: Option<&str>, video: Option<&str>| {
        video_tail_restart(decimal(format), decimal(video))
    };
    assert_eq!(
        restart(Some("1001.4"), Some("1002")),
        Rational::from_decimal_str("1001.4")
    );
    assert_eq!(restart(None, Some("1002")), Rational::new(1002, 1));
    assert_eq!(restart(None, None), Rational::new(0, 1));
    assert_eq!(restart(Some("-1.4"), None), Rational::new(0, 1));

    let mut probe = tail_probe();
    probe.video_start_pts = Some(Pts::new(15360 * 3));
    assert_eq!(video_start_seconds(&probe), Rational::new(3, 1));
    probe.video_start_pts = None;
    assert_eq!(video_start_seconds(&probe), None);
}

#[test]
fn the_tail_read_names_the_length_of_its_interval() {
    // An interval with no end, `0.000000%`, reads the same packets, but a released ffprobe can
    // stop too early in it (`VIDEO_TAIL_LENGTH_SECONDS`).
    let interval = |start: &str| Rational::from_decimal_str(start).and_then(video_tail_interval);
    assert_eq!(interval("0").as_deref(), Some("0.000000%+1000000000"));
    assert_eq!(
        interval("1023.4").as_deref(),
        Some("1023.400000%+1000000000")
    );
}

#[test]
fn the_end_of_an_flv_is_its_last_frame_plus_the_nominal_interval_rounded_up() {
    // 30 fps in 1/1000 is 33.33 ticks, so 34.
    let probe = flv_probe();
    assert_eq!(flv_video_end(&probe, 1_354_555), Some(Pts::new(1_354_589)));
    // A rate of 25 fps lasts 40 ticks exactly.
    let mut probe = flv_probe();
    probe.avg_frame_rate = Rational::new(25, 1);
    assert_eq!(flv_video_end(&probe, 1_354_555), Some(Pts::new(1_354_595)));
    // Another time base takes the exact time of the tag.
    let mut probe = flv_probe();
    probe.video_time_base = Rational::new(1, 90000).unwrap();
    probe.video_start_pts = Some(Pts::new(0));
    probe.avg_frame_rate = Rational::new(30, 1);
    assert_eq!(flv_video_end(&probe, 1000), Some(Pts::new(93_000)));
    // Without a rate, and with an end not after the start: no end.
    let mut probe = flv_probe();
    probe.avg_frame_rate = None;
    probe.r_frame_rate = None;
    assert_eq!(flv_video_end(&probe, 1_354_555), None);
    assert_eq!(flv_video_end(&flv_probe(), 1_234_500), None);
    // The correction of the length and the probe of the stream read no end of their own.
    let mut probe = flv_probe();
    correct_flv_probe(
        &mut probe,
        Some(crate::flv::locate::Extent {
            first_video_pts: Some(1_234_588),
            last_video_pts: Some(1_354_555),
        }),
    );
    assert_eq!(probe.video_end_pts, None);
    assert_eq!(flv_probe().video_end_pts, None);
}

#[cfg(unix)]
#[test]
fn a_failed_tail_read_leaves_the_import_probe_without_an_end() {
    let answer = serde_json::to_string(&base_probe()).unwrap();
    let (directory, program) = fake_ffprobe(&format!(
        "#!/bin/sh\nfor argument in \"$@\"; do\n  if [ \"$argument\" = -read_intervals ]; then\n    echo 'read failed' >&2\n    exit 1\n  fi\ndone\ncat <<'JSON'\n{answer}\nJSON\n"
    ));
    let media = directory.path.join("source.mp4");
    let probe = probe_media(&program, &media).unwrap();
    assert_eq!(probe.video_end_pts, None);
    assert_eq!(probe.video_codec, "h264");
    assert_eq!(probe, parse_value(base_probe()).unwrap());
}

#[cfg(unix)]
#[test]
fn an_answer_without_a_keyframe_reads_the_tail_again_from_the_start_once() {
    // The first read, from 40 s, answers one packet without a keyframe, as a TS asked for a
    // start past its end does. The read from 0 s answers the whole tail.
    let mut probe = tail_probe();
    probe.format_start_time = Rational::new(0, 1);
    probe.approximate_duration_seconds = Some(50.0);
    let script = "#!/bin/sh\nwhile [ $# -gt 0 ]; do\n  if [ \"$1\" = -read_intervals ]; then\n    shift\n    if [ \"$1\" = 0.000000%+1000000000 ]; then\n      echo '{\"packets\":[{\"pts\":0,\"duration\":512,\"flags\":\"K__\"},{\"pts\":1024,\"duration\":512,\"flags\":\"___\"},{\"pts\":512,\"duration\":512,\"flags\":\"___\"}]}'\n    else\n      echo '{\"packets\":[{\"pts\":512,\"duration\":512,\"flags\":\"___\"}]}'\n    fi\n    exit 0\n  fi\n  shift\ndone\nexit 1\n";
    let (directory, program) = fake_ffprobe(script);
    let media = directory.path.join("source.ts");
    assert_eq!(
        probe_video_end(&program, &media, &probe),
        Some(Pts::new(1536))
    );
    // A read that starts at the start already is not repeated, and gives no end.
    probe.approximate_duration_seconds = Some(5.0);
    let (directory, program) = fake_ffprobe(
        "#!/bin/sh\necho '{\"packets\":[{\"pts\":512,\"duration\":512,\"flags\":\"___\"}]}'\n",
    );
    let media = directory.path.join("source.ts");
    assert_eq!(probe_video_end(&program, &media, &probe), None);
    // A second answer without a keyframe gives no end.
    probe.approximate_duration_seconds = Some(50.0);
    assert_eq!(probe_video_end(&program, &media, &probe), None);
}

#[test]
fn the_import_probe_reads_the_exact_end_of_a_real_constant_rate_mp4() {
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    let dir = crate::flv::test_support::TestDirectory::new();
    let path = dir.path.join("cfr.mp4");
    run_real_ffmpeg(
        &ffmpeg,
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=320x240:r=30:d=2",
            "-c:v",
            "libx264",
            "-g",
            "30",
            "-video_track_timescale",
            "15360",
        ],
        &path,
    );
    let probe = probe_media(&ffprobe, &path).unwrap();
    assert_eq!(probe.video_time_base, Rational::new(1, 15360).unwrap());
    assert_eq!(probe.rotation, 0);
    assert_eq!(probe.sample_aspect_ratio, Rational::new(1, 1));
    let start = probe.video_start_pts.unwrap().value();
    let end = probe.video_end_pts.unwrap().value();
    assert_eq!(end - start, 2 * 15360);
    // The re-probe of an export reads no end.
    let cancel = AtomicBool::new(false);
    let reprobe = probe_media_until_canceled(&ffprobe, &path, &cancel).unwrap();
    assert_eq!(reprobe.video_end_pts, None);
}

/// What a fake ffprobe answers for the audio source of [`audio_source`].
#[cfg(unix)]
struct AudioAnswers {
    /// The start PTS that the first run gives.
    start: Option<i64>,
    /// The first packet, as JSON.
    first: &'static str,
    /// The packets from the place that the estimate of the length gives.
    near: &'static str,
    /// The packets from the start of the file.
    all: &'static str,
    /// The decoded frames.
    frames: &'static str,
    /// The length that ffprobe estimates, in seconds.
    length: Option<&'static str>,
}

#[cfg(unix)]
impl Default for AudioAnswers {
    fn default() -> Self {
        Self {
            start: None,
            first: r#"{"packets":[{"pts":1105}],"streams":[{"time_base":"1/14112000"}]}"#,
            near: "pts=282240000|duration=368640",
            all: "pts=1105|duration=368640\npts=282240000|duration=368640",
            frames: "pts=282240000|best_effort_timestamp=282240000|nb_samples=441",
            length: Some("40.0"),
        }
    }
}

#[cfg(unix)]
impl AudioAnswers {
    /// The answer of the import probe, and the value of `-read_intervals` of each read after the
    /// first run.
    fn probe(&self) -> (Result<MediaProbe, ProbeError>, Vec<String>) {
        let mut answer = audio_source();
        let stream = answer["streams"][2].as_object_mut().unwrap();
        stream.insert("start_pts".into(), serde_json::json!(self.start));
        stream.remove("duration_ts");
        stream.remove("duration");
        let format = answer["format"].as_object_mut().unwrap();
        format.insert("duration".into(), serde_json::json!(self.length));
        let Self {
            first,
            near,
            all,
            frames,
            ..
        } = self;
        let (directory, program) = fake_ffprobe(&format!(
            "#!/bin/sh\n\
             while [ \"$#\" -gt 0 ]; do\n\
             [ \"$1\" = -read_intervals ] && interval=$2\n\
             [ \"$1\" = -show_entries ] && entries=$2\n\
             shift\n\
             done\n\
             [ -n \"$interval\" ] && echo \"$interval\" >> \"$0.log\"\n\
             case \"$interval $entries\" in\n\
             '%+#1 '*) answer='{first}' ;;\n\
             '0.000000%+'*' packet='*) answer='{all}' ;;\n\
             *' packet='*) answer='{near}' ;;\n\
             *' frame='*) answer='{frames}' ;;\n\
             *) answer='{answer}' ;;\n\
             esac\n\
             [ \"$answer\" = fail ] && exit 1\n\
             printf '%s\\n' \"$answer\"\n"
        ));
        let probe = probe_media(&program, &directory.path.join("source.mka"));
        let log = std::fs::read_to_string(directory.path.join("fake-ffprobe.log")).unwrap();
        (probe, log.lines().map(str::to_owned).collect())
    }
}

#[cfg(unix)]
#[test]
fn an_audio_source_takes_its_start_and_its_exact_end_from_reads_of_its_own() {
    let end = 282_240_000 + 441 * 320;
    let has_the_times = |probe: &MediaProbe| {
        assert_eq!(probe.video_start_pts, Some(Pts::new(1105)));
        assert_eq!(probe.video_end_pts, Some(Pts::new(end)));
        // The length is the one up to the exact end, and not the one that ffprobe reported.
        assert_eq!(probe.video_duration_ticks, TickCount::new(end - 1105));
        let seconds = probe.approximate_duration_seconds.unwrap();
        assert!((seconds - (end - 1105) as f64 / 14_112_000.0).abs() < 1e-12);
    };
    // The estimate of the end is 40 s, and the length from the start less than that. The end of the
    // last packet is 20.026122 s. The decode starts 10 s in front of it.
    let (probe, reads) = AudioAnswers::default().probe();
    has_the_times(&probe.unwrap());
    let to_the_end = "%+1000000000";
    assert_eq!(
        reads,
        [
            "%+#1".to_owned(),
            format!("29.000000{to_the_end}"),
            format!("10.026122{to_the_end}"),
        ]
    );

    // The estimate lies behind the end of the file, and ffprobe lists no packet there.
    let (probe, reads) = AudioAnswers {
        near: "",
        ..AudioAnswers::default()
    }
    .probe();
    has_the_times(&probe.unwrap());
    assert_eq!(reads[2], format!("0.000000{to_the_end}"));

    // ffprobe gives no length.
    let (probe, reads) = AudioAnswers {
        length: None,
        ..AudioAnswers::default()
    }
    .probe();
    has_the_times(&probe.unwrap());
    assert_eq!(reads[1], format!("0.000000{to_the_end}"));

    // The first run gives the start of the container for a stream that starts later.
    let (probe, _) = AudioAnswers {
        start: Some(0),
        ..AudioAnswers::default()
    }
    .probe();
    has_the_times(&probe.unwrap());
    // It leaves out the samples that the encoder added in front of the sound, and the first packet has
    // them.
    let (probe, _) = AudioAnswers {
        start: Some(353_600),
        ..AudioAnswers::default()
    }
    .probe();
    assert_eq!(probe.unwrap().video_start_pts, Some(Pts::new(353_600)));

    // A file that is shorter than 10 s decodes from its start.
    let (probe, reads) = AudioAnswers {
        all: "pts=14112000|duration=368640",
        frames: "pts=14112000|nb_samples=1152",
        length: Some("1.02"),
        ..AudioAnswers::default()
    }
    .probe();
    assert_eq!(probe.unwrap().video_end_pts, Some(Pts::new(14_480_640)));
    assert_eq!(reads.last().unwrap(), &format!("0.000000{to_the_end}"));
}

#[cfg(unix)]
#[test]
fn an_audio_source_without_a_start_or_an_exact_end_is_refused() {
    let missing = |answers: AudioAnswers| match answers.probe().0 {
        Err(ProbeError::Parse {
            source: ProbeParseError::Invalid(ProbeDataError::MissingField { field }),
            ..
        }) => field,
        other => panic!("{other:?}"),
    };
    for first in [
        r#"{"packets":[{"pts":"N/A"}],"streams":[{"time_base":"1/14112000"}]}"#,
        r#"{"packets":[],"streams":[{"time_base":"1/14112000"}]}"#,
    ] {
        let answers = AudioAnswers {
            first,
            ..AudioAnswers::default()
        };
        assert_eq!(missing(answers), "streams.audio.start_pts");
    }
    for answers in [
        AudioAnswers {
            near: "",
            all: "",
            ..AudioAnswers::default()
        },
        // The decoder gives no frame, or the last one lies in front of the start.
        AudioAnswers {
            frames: "",
            ..AudioAnswers::default()
        },
        AudioAnswers {
            frames: "pts=0|nb_samples=1",
            ..AudioAnswers::default()
        },
    ] {
        assert_eq!(missing(answers), "streams.audio.end_pts");
    }
    // A read that fails is not an unknown end, as it is for a video.
    for answers in [
        AudioAnswers {
            near: "fail",
            ..AudioAnswers::default()
        },
        AudioAnswers {
            frames: "fail",
            ..AudioAnswers::default()
        },
    ] {
        assert!(matches!(
            answers.probe().0,
            Err(ProbeError::ProcessFailed { code: Some(1), .. })
        ));
    }
}

#[test]
fn the_import_probe_reads_the_start_and_the_end_of_real_audio_files() {
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    let dir = crate::flv::test_support::TestDirectory::new();
    let sound = |name: &str, seconds: u32, arguments: &[&str]| {
        let source = format!("anoisesrc=r=48000:d={seconds}:a=0.5:seed=1");
        let path = dir.path.join(name);
        let input = ["-f", "lavfi", "-i", &source];
        run_real_ffmpeg(&ffmpeg, &[&input[..], arguments].concat(), &path);
        path
    };
    // ffprobe estimates the length of a raw AAC file from the bitrate of its first packets.
    let mut raw = std::fs::read(sound("low.aac", 5, &["-b:a", "32k"])).unwrap();
    raw.extend(std::fs::read(sound("high.aac", 20, &["-b:a", "128k"])).unwrap());
    let joined = dir.path.join("sound.aac");
    std::fs::write(&joined, raw).unwrap();
    let estimate = probe_media_within(&ffprobe, &joined, PROBE_TIMEOUT).unwrap();
    assert!(estimate.approximate_duration_seconds.unwrap() > 50.0);

    let aac = ["-c:a", "aac"];
    let shifted = [&aac[..], &["-output_ts_offset", "1000"]].concat();
    // The file has no length, like one that a web page recorded.
    let live = [&aac[..], &["-live", "1"]].concat();
    // The second track is the preferred one, and it starts 12 s behind the first one. ffprobe gives
    // the start of the file for it.
    let late = ["-itsoffset", "12", "-f", "lavfi", "-i"];
    let tracks = ["-map", "0:a", "-map", "1:a", "-c:a", "flac"];
    let preferred = ["-disposition:a:0", "0", "-disposition:a:1", "default"];
    let late = [&late[..], &["anoisesrc=r=48000:d=5"], &tracks, &preferred].concat();
    // Each other file has 25 s of sound. The encoder of AAC adds 1024 samples in front of it, and it
    // fills the last packet. An MP4 and a Matroska file tell the decoder to remove both parts, but a
    // raw file and an MPEG-TS do not. The muxer of the MPEG-TS sets the start of the sound to 1.4 s.
    let ts = 90_000 * 10_014 / 10 - 1920;
    for (path, rate, start, end) in [
        (joined, 28_224_000, 0, (236 + 939) * 1024 * 588),
        (sound("sound.wav", 25, &[]), 48_000, 0, 1_200_000),
        (sound("sound.m4a", 25, &aac), 48_000, 0, 1_200_000),
        (sound("sound.mka", 25, &live), 1000, 0, 25_000),
        (
            sound("sound.ts", 25, &shifted),
            90_000,
            ts,
            ts + 1173 * 1920,
        ),
        (sound("late.mka", 17, &late), 1000, 12_000, 17_000),
    ] {
        let probe = probe_media(&ffprobe, &path).unwrap();
        assert!(probe.audio_only, "{path:?}");
        assert_eq!(probe.video_time_base, Rational::new(1, rate).unwrap());
        assert_eq!(probe.video_start_pts, Some(Pts::new(start)), "{path:?}");
        assert_eq!(probe.video_end_pts, Some(Pts::new(end)), "{path:?}");
        assert_eq!(probe.video_duration_ticks, TickCount::new(end - start));
        let seconds = probe.approximate_duration_seconds.unwrap();
        assert!((seconds - (end - start) as f64 / rate as f64).abs() < 1e-9);
        // The probe of an export reads the time stream too, but not its exact end.
        let cancel = AtomicBool::new(false);
        let reprobe = probe_media_until_canceled(&ffprobe, &path, &cancel).unwrap();
        assert!(reprobe.audio_only, "{path:?}");
        assert_eq!(reprobe.video_time_base, probe.video_time_base);
        assert_eq!(reprobe.video_end_pts, None);
    }
}

#[test]
fn the_import_probe_seeks_to_the_tail_of_a_real_transport_stream_with_an_offset() {
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    // 32 s at 25 fps with B-frames, from 1000 s: 800 frames of 3600 ticks of 1/90000. The
    // read starts at about 1023 s, so it runs the seek, the container start and the margin.
    let dir = crate::flv::test_support::TestDirectory::new();
    let path = dir.path.join("offset.ts");
    run_real_ffmpeg(
        &ffmpeg,
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=160x120:r=25:d=32",
            "-c:v",
            "libx264",
            "-bf",
            "3",
            "-g",
            "50",
            "-output_ts_offset",
            "1000",
            "-f",
            "mpegts",
        ],
        &path,
    );
    let probe = probe_media(&ffprobe, &path).unwrap();
    assert_eq!(probe.video_time_base, Rational::new(1, 90000).unwrap());
    let start = probe.video_start_pts.unwrap().value();
    assert!(start > 1000 * 90000, "{start}");
    let end = probe.video_end_pts.unwrap().value();
    assert_eq!(end - start, 800 * 3600);

    // An approximate duration 40 s too long starts the read past the end, where the TS
    // answers a part of the tail without a keyframe. The read from the start gives the
    // same end.
    let mut long = probe.clone();
    long.approximate_duration_seconds = probe.approximate_duration_seconds.map(|d| d + 40.0);
    assert_eq!(probe_video_end(&ffprobe, &path, &long), Some(Pts::new(end)));
    // Without a container start, the exact start of the video places the read.
    let mut without_start = probe.clone();
    without_start.format_start_time = None;
    assert_eq!(
        probe_video_end(&ffprobe, &path, &without_start),
        Some(Pts::new(end))
    );
}
