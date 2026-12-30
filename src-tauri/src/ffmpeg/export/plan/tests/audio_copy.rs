//! The plans that copy the audio, and each reason to encode it (ADR 048).

use super::*;
use crate::ffmpeg::export::copy::CopyRefusal;
use crate::ffmpeg::export::CopiedAudio;

// -- build_plan fixtures --------------------------------------------------------------

/// Plan a request that asks to copy the audio (ADR 048), after the read of the frames
/// `frames`, against valid paths.
fn plan_copy(
    streams: ExportStreams,
    segments: &[SegmentBoundary],
    probe: &MediaProbe,
    preset: &Preset,
    frames: &AudioFrames,
) -> Result<ExportPlan, ExportErrorCode> {
    plan_read(
        streams,
        segments,
        probe,
        preset,
        valid_path_facts(),
        frames,
        ExportAudioMode::Copy,
    )
}

// -- the copy of the audio (ADR 048) --------------------------------------------------

/// An MP4 source as the probe splits its format names, with 48000 Hz AAC from 0 s to 100 s.
fn copy_probe() -> MediaProbe {
    let mut probe = probe_with_audio_extent(Some("0"), Some("100"));
    probe.format_names = ["mov", "mp4", "m4a", "3gp", "3g2", "mj2"]
        .map(str::to_owned)
        .to_vec();
    probe
}

/// The one segment of the copy tests, from 10 s to 15 s.
fn copy_segment() -> SegmentBoundary {
    seconds_boundary("10", "15")
}

/// The read of the frames when the audio covers the copy segment: the first frame starts in
/// front of the In point, and the last one ends after the Out point.
fn covered() -> AudioFrames {
    read("9.99", &[], "15.01")
}

/// Plan a copy of `segments` from `probe` with `preset`, after the read `frames`.
fn copy_of(
    streams: ExportStreams,
    segments: &[SegmentBoundary],
    probe: &MediaProbe,
    preset: &Preset,
    frames: &AudioFrames,
) -> ExportPlan {
    plan_copy(streams, segments, probe, preset, frames).unwrap()
}

/// Assert that a request to copy plans exactly the encode of the same request after the same
/// read, and carries `refusal` as the reason.
fn assert_refused(
    refusal: CopyRefusal,
    streams: ExportStreams,
    segments: &[SegmentBoundary],
    probe: &MediaProbe,
    preset: &Preset,
    frames: &AudioFrames,
) {
    let mut copy = copy_of(streams, segments, probe, preset, frames);
    assert_eq!(copy.audio_copy_refusal, Some(refusal));
    assert_eq!(copy.copied_audio, None);
    copy.audio_copy_refusal = None;
    let encode = plan_read(
        streams,
        segments,
        probe,
        preset,
        valid_path_facts(),
        frames,
        ExportAudioMode::Encode,
    )
    .unwrap();
    assert_eq!(copy, encode, "{refusal:?}");
}

/// [`assert_refused`] for the copy segment of [`copy_probe`] with the sample preset, in both
/// choices of streams that write audio.
fn assert_refused_both(refusal: CopyRefusal, frames: &AudioFrames) {
    for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
        assert_refused(
            refusal,
            streams,
            &[copy_segment()],
            &copy_probe(),
            &sample_preset(),
            frames,
        );
    }
}

/// Whether the copy segment of [`copy_probe`] copies after the read `frames`, in both choices
/// of streams that write audio.
fn copies_both(frames: &AudioFrames) -> bool {
    [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly]
        .into_iter()
        .all(|streams| {
            copy_of(
                streams,
                &[copy_segment()],
                &copy_probe(),
                &sample_preset(),
                frames,
            )
            .copied_audio
            .is_some()
        })
}

#[test]
fn a_copy_of_one_covered_segment_plans_the_copy_and_no_encode_of_the_audio() {
    for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
        let plan = copy_of(
            streams,
            &[copy_segment()],
            &copy_probe(),
            &sample_preset(),
            &covered(),
        );
        assert_eq!(
            plan.copied_audio,
            Some(CopiedAudio {
                stream_index: 1,
                start: decimal("10"),
                end: decimal("15"),
                adts_to_asc: false,
            }),
            "{streams:?}"
        );
        assert_eq!(plan.audio_copy_refusal, None);
        assert_eq!(plan.audio, None);
        assert_eq!(plan.video.is_some(), streams.writes_video());
        // No chain reads the audio, so no segment has ticks or a cut.
        assert_eq!(plan.segments[0].audio_in_tick, None);
        assert_eq!(plan.segments[0].audio_out_tick, None);
        assert_eq!(plan.segments[0].audio_cuts, []);
        assert_eq!(plan.total_duration, decimal("5"));
    }
}

#[test]
fn a_slice_with_another_audio_configuration_refuses_a_copy_behind_the_reasons_of_the_audio() {
    use crate::ffmpeg::export::copy::{decide, CopyQuestion};
    let probe = copy_probe();
    let segments = [copy_segment()];
    let answer = |frames: &AudioFrames, other_audio_config: bool| {
        decide(&CopyQuestion {
            streams: ExportStreams::VideoAndAudio,
            container: Container::Mp4,
            segments: &segments,
            probe: &probe,
            frames,
            other_audio_config,
        })
        .map(|copied| copied.stream_index)
    };
    assert_eq!(answer(&covered(), false), Ok(1));
    assert_eq!(answer(&covered(), true), Err(CopyRefusal::OtherAudioConfig));
    // A reason that the audio itself gives comes first.
    let early = read("9.99", &[], "14");
    assert_eq!(answer(&early, true), Err(CopyRefusal::EarlyEnd));
}

/// What the read finds when the audio covers the copy segment and has the formats of `parts`.
fn covered_with(parts: &[FormatPart<'_>]) -> AudioFrames {
    AudioFrames {
        formats: formats_of(parts),
        ..covered()
    }
}

#[test]
fn a_copy_needs_one_format_in_the_segment_and_that_of_the_probe() {
    use CopyRefusal::{FormatChange, OtherFormat};
    // The probe reports 48000 Hz and two channels. A frame of 109 ms is one at 44100 Hz.
    let short_samples = ("s16p", "stereo", 2);
    for (parts, refusal) in [
        (&[(0, 300, STEREO, 100)][..], None),
        // Another layout, up to the In point at 10 s and from the Out point at 15 s on, and far
        // from them.
        (
            &[
                (0, 100, SURROUND, 100),
                (100, 150, STEREO, 100),
                (150, 300, MONO, 100),
            ],
            None,
        ),
        (
            &[
                (0, 20, SURROUND, 100),
                (20, 250, STEREO, 100),
                (250, 300, MONO, 100),
            ],
            None,
        ),
        // A change inside the segment, also when only the sample format changes, and also 0.1 s
        // from its ends.
        (
            &[(0, 120, STEREO, 100), (120, 300, MONO, 100)],
            Some(FormatChange),
        ),
        (
            &[(0, 120, STEREO, 100), (120, 300, short_samples, 100)],
            Some(FormatChange),
        ),
        (
            &[(0, 101, SURROUND, 100), (101, 300, STEREO, 100)],
            Some(FormatChange),
        ),
        (
            &[(0, 149, STEREO, 100), (149, 300, SURROUND, 100)],
            Some(FormatChange),
        ),
        // The whole segment is in the second format.
        (&[(0, 300, SURROUND, 100)], Some(OtherFormat)),
        (
            &[(0, 100, STEREO, 100), (100, 300, SURROUND, 100)],
            Some(OtherFormat),
        ),
        // The copy keeps the packets, so another sample format alone refuses nothing.
        (
            &[(0, 100, STEREO, 100), (100, 300, short_samples, 100)],
            None,
        ),
        // Another rate: inside the segment, in all of it, and far from it on both sides.
        (
            &[(0, 120, STEREO, 100), (120, 300, STEREO, 109)],
            Some(FormatChange),
        ),
        (&[(0, 300, STEREO, 109)], Some(OtherFormat)),
        (
            &[(0, 50, STEREO, 100), (50, 300, STEREO, 109)],
            Some(OtherFormat),
        ),
        (&[(0, 50, STEREO, 109), (50, 300, STEREO, 100)], None),
        (&[(0, 200, STEREO, 100), (200, 300, STEREO, 109)], None),
        // The rate changes 0.3 s in front of the segment. A block that holds a part of both
        // rates reaches into the segment, so the change can lie there.
        (
            &[(0, 97, STEREO, 109), (97, 300, STEREO, 100)],
            Some(FormatChange),
        ),
    ] {
        let frames = covered_with(parts);
        match refusal {
            Some(refusal) => assert_refused_both(refusal, &frames),
            None => assert!(copies_both(&frames), "{parts:?}"),
        }
    }
}

#[test]
fn a_format_that_the_probe_does_not_know_refuses_no_copy() {
    let frames = covered_with(&[(0, 300, SURROUND, 100)]);
    let copies = |channels: Option<u32>, layout: Option<&str>| {
        let mut probe = copy_probe();
        let audio = probe.audio.as_mut().unwrap();
        audio.channels = channels;
        audio.channel_layout = layout.map(str::to_owned);
        let plan = copy_of(
            ExportStreams::VideoAndAudio,
            &[copy_segment()],
            &probe,
            &sample_preset(),
            &frames,
        );
        plan.audio_copy_refusal.is_none()
    };
    assert!(copies(None, None));
    assert!(copies(Some(6), None));
    assert!(copies(Some(6), Some("5.1(side)")));
    assert!(!copies(Some(2), None));
    assert!(!copies(Some(6), Some("5.1")));
}

#[test]
fn the_formats_give_the_last_two_reasons_against_a_copy() {
    use crate::ffmpeg::export::copy::{decide, CopyQuestion};
    let probe = copy_probe();
    let segments = [copy_segment()];
    let answer = |frames: &AudioFrames, other_audio_config: bool| {
        let answer = decide(&CopyQuestion {
            streams: ExportStreams::VideoAndAudio,
            container: Container::Mp4,
            segments: &segments,
            probe: &probe,
            frames,
            other_audio_config,
        });
        answer.map(|copied| copied.stream_index).unwrap_err()
    };
    // The part behind the change has another format than the probe too.
    let changed = covered_with(&[(0, 120, STEREO, 100), (120, 300, MONO, 100)]);
    assert_eq!(answer(&changed, true), CopyRefusal::OtherAudioConfig);
    assert_eq!(answer(&changed, false), CopyRefusal::FormatChange);
    let early = AudioFrames {
        end: Some(decimal("14")),
        ..changed
    };
    assert_eq!(answer(&early, true), CopyRefusal::EarlyEnd);
}

#[test]
fn a_request_to_encode_plans_no_copy_and_ignores_what_only_a_copy_reads() {
    let plan = |frames: &AudioFrames| {
        plan_read(
            ExportStreams::VideoAndAudio,
            &[copy_segment()],
            &copy_probe(),
            &sample_preset(),
            valid_path_facts(),
            frames,
            ExportAudioMode::Encode,
        )
        .unwrap()
    };
    let encode = plan(&covered());
    assert_eq!(encode.copied_audio, None);
    assert_eq!(encode.audio_copy_refusal, None);
    assert!(encode.audio.is_some());
    // The fine gaps and the longest frame change nothing in an encode. The end stays, because
    // it says that the read found a frame, so that the plan takes the gaps of the read
    // (`long_gaps`).
    let gaps_only = AudioFrames {
        gaps: covered().gaps,
        end: covered().end,
        ..AudioFrames::default()
    };
    assert_eq!(encode, plan(&gaps_only));
}

#[test]
fn a_copy_across_a_long_gap_is_an_encode_with_the_cut_and_the_times_of_no_gap() {
    let segments = [seconds_boundary("5", "95")];
    let with_the_gap = read("4.99", &[("10", "80")], "95.01");
    for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
        assert_refused(
            CopyRefusal::Gap,
            streams,
            &segments,
            &copy_probe(),
            &sample_preset(),
            &with_the_gap,
        );
        let plan = copy_of(
            streams,
            &segments,
            &copy_probe(),
            &sample_preset(),
            &with_the_gap,
        );
        assert_eq!(cuts(&plan), [[cut("10.25", "79.75")]]);
        let no_gap = plan_read(
            streams,
            &segments,
            &copy_probe(),
            &sample_preset(),
            valid_path_facts(),
            &read("4.99", &[], "95.01"),
            ExportAudioMode::Encode,
        )
        .unwrap();
        assert_eq!(cuts(&no_gap), [[]]);
        // Without the cut and the reason, the two plans are the same: the duration, the frames
        // and the ticks too.
        let mut uncut = plan;
        uncut.segments[0].audio_cuts.clear();
        uncut.audio_copy_refusal = None;
        assert_eq!(uncut, no_gap, "{streams:?}");
    }
}

#[test]
fn a_copy_that_the_request_or_the_source_does_not_allow_is_an_encode() {
    let preset = sample_preset();
    let video_and_audio = ExportStreams::VideoAndAudio;
    // Two segments.
    assert_refused(
        CopyRefusal::NotOneSegment,
        video_and_audio,
        &[copy_segment(), seconds_boundary("20", "25")],
        &copy_probe(),
        &preset,
        &covered(),
    );
    // No audio to write.
    assert_refused(
        CopyRefusal::NoAudioWritten,
        ExportStreams::VideoOnly,
        &[copy_segment()],
        &copy_probe(),
        &preset,
        &covered(),
    );
    // A stream that holds no packets.
    let mut empty = copy_probe();
    empty.audio.as_mut().unwrap().holds_no_packets = true;
    assert_refused(
        CopyRefusal::NoAudio,
        video_and_audio,
        &[copy_segment()],
        &empty,
        &preset,
        &covered(),
    );
    // A demuxer that was not measured.
    let mut avi = copy_probe();
    avi.format_names = vec!["avi".to_owned()];
    assert_refused(
        CopyRefusal::SourceFormat,
        video_and_audio,
        &[copy_segment()],
        &avi,
        &preset,
        &covered(),
    );
    // A rate below the minimum.
    let mut low = copy_probe();
    low.audio.as_mut().unwrap().sample_rate = Some(22_050);
    assert_refused(
        CopyRefusal::SampleRate,
        video_and_audio,
        &[copy_segment()],
        &low,
        &preset,
        &covered(),
    );
    // Opus into MP4, FLAC anywhere, E-AC-3, and a codec that the probe does not name.
    for codec in [Some("opus"), Some("flac"), Some("eac3"), None] {
        let mut probe = copy_probe();
        probe.audio.as_mut().unwrap().codec = codec.map(str::to_owned);
        assert_refused(
            CopyRefusal::Codec,
            video_and_audio,
            &[copy_segment()],
            &probe,
            &preset,
            &covered(),
        );
    }
    // An In point before zero, where an output `-ss` was not measured.
    assert_refused(
        CopyRefusal::Boundary,
        video_and_audio,
        &[boundary(-90_000, 90_000)],
        &copy_probe(),
        &preset,
        &read("-1.01", &[], "1.01"),
    );
}

#[test]
fn a_read_that_found_no_frame_or_failed_is_an_encode() {
    // The probe says that the audio covers the segment, but the read found nothing there: a
    // dropout across the segment, or a read that failed. Nothing shows a packet to copy.
    assert_refused_both(CopyRefusal::NoFrames, &AudioFrames::default());
    // An FLV source, whose probe reports no length of its audio, encodes as well.
    let mut flv = copy_probe();
    flv.format_names = vec!["flv".to_owned()];
    flv.audio.as_mut().unwrap().duration = None;
    assert_refused(
        CopyRefusal::NoFrames,
        ExportStreams::VideoAndAudio,
        &[copy_segment()],
        &flv,
        &sample_preset(),
        &AudioFrames::default(),
    );
    // The read gives the frames of the FLV source, and the copy runs.
    let plan = copy_of(
        ExportStreams::AudioOnly,
        &[copy_segment()],
        &flv,
        &sample_preset(),
        &covered(),
    );
    assert!(plan.copied_audio.is_some(), "{:?}", plan.audio_copy_refusal);
}

#[test]
fn the_first_frame_may_lie_up_to_one_packet_and_a_rounding_after_the_in_point() {
    // Audio that starts one packet late is one packet of error. Matroska and FLV time the
    // frames in whole milliseconds.
    let latest = Rational::new(10, 1)
        .unwrap()
        .add(aac_frame())
        .unwrap()
        .add(decimal("0.002"))
        .unwrap();
    let at = |first: Rational| AudioFrames {
        fine_gaps: vec![AudioGap {
            from: None,
            to: first,
        }],
        ..covered()
    };
    assert!(copies_both(&at(latest)));
    let later = latest.add(Rational::new(1, 48_000).unwrap()).unwrap();
    assert_refused_both(CopyRefusal::LateStart, &at(later));
}

#[test]
fn a_gap_that_holds_the_in_point_is_a_late_first_frame() {
    assert_refused_both(
        CopyRefusal::LateStart,
        &read("9", &[("9.95", "10.05")], "15.01"),
    );
    assert_refused_both(
        CopyRefusal::LateStart,
        &read("5", &[("9", "10.5")], "15.01"),
    );
    // The recording stopped at 600 s and came back at 720 s. The In point is the first picture
    // behind the break, and the first audio frame lies a little later. The bound is one packet
    // and a rounding, 23.33 ms.
    let mut probe = copy_probe();
    probe.audio.as_mut().unwrap().duration = Some(decimal("800"));
    let back_at = |to: &str| {
        copy_of(
            ExportStreams::VideoAndAudio,
            &[seconds_boundary("720", "725")],
            &probe,
            &sample_preset(),
            &read("599", &[("600", to)], "725.01"),
        )
        .audio_copy_refusal
    };
    assert_eq!(back_at("720.013"), None);
    assert_eq!(back_at("720.0233"), None);
    assert_eq!(back_at("720.0234"), Some(CopyRefusal::LateStart));
}

#[test]
fn a_gap_less_than_one_longest_frame_behind_the_in_point_is_a_late_first_packet() {
    // AAC at 32000 Hz: a frame from -16 ms to 16 ms, and the next one at 48 ms. The gap is one
    // packet long, but the copy leaves out the first packet, so it starts 48 ms late.
    let first_lost = AudioFrames {
        longest_frame: Some(decimal("0.032")),
        ..read("-0.016", &[("0.016", "0.048")], "5.01")
    };
    for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
        assert_refused(
            CopyRefusal::LateStart,
            streams,
            &[seconds_boundary("0", "5")],
            &copy_probe(),
            &sample_preset(),
            &first_lost,
        );
    }
    let frames_of = |longest: &str, gap: (&str, &str)| AudioFrames {
        longest_frame: Some(decimal(longest)),
        ..read("9", &[gap], "15.01")
    };
    // Frames of 20 ms. The frame behind a gap that starts less than one frame behind the In point
    // can start one packet and 2 ms behind that point. So a gap of one packet can start up to 2 ms
    // behind it.
    assert!(copies_both(&frames_of("0.02", ("10", "10.02"))));
    assert!(copies_both(&frames_of("0.02", ("10.002", "10.022"))));
    for gap in [("10.0021", "10.0221"), ("10.0199", "10.0399")] {
        assert_refused_both(CopyRefusal::LateStart, &frames_of("0.02", gap));
    }
    // From one frame on, a packet starts in front of the gap, and only the length of the gap
    // counts.
    assert!(copies_both(&frames_of("0.02", ("10.02", "10.04"))));
    assert_refused_both(CopyRefusal::Gap, &frames_of("0.02", ("10.02", "10.0401")));
    // Frames of 120 ms: the longest frame is not capped here, and the bound of the start is.
    assert_refused_both(
        CopyRefusal::LateStart,
        &frames_of("0.12", ("10.11", "10.115")),
    );
    assert!(copies_both(&frames_of("0.12", ("10.05", "10.062"))));
    assert!(copies_both(&frames_of("0.12", ("10.12", "10.18"))));
    assert_refused_both(CopyRefusal::Gap, &frames_of("0.12", ("10.12", "10.1801")));
}

#[test]
fn a_segment_shorter_than_three_frames_is_an_encode() {
    // One frame of video at 60 fps holds no AAC packet start when the In point falls just after
    // one, and the copy would write a stream without packets. The bound is three of the longest
    // frames, not capped.
    let three = Rational::new(3, 1).unwrap().mul(aac_frame()).unwrap();
    let ticks = three.mul(Rational::new(90_000, 1).unwrap()).unwrap();
    assert_eq!(
        ticks.den(),
        1,
        "three AAC frames are whole ticks of 1/90000"
    );
    let from = 900_000;
    let read_around = || read("9.99", &[], "10.1");
    for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
        assert_refused(
            CopyRefusal::ShortSegment,
            streams,
            &[boundary(from, from + ticks.num() - 1)],
            &copy_probe(),
            &sample_preset(),
            &read_around(),
        );
        let plan = copy_of(
            streams,
            &[boundary(from, from + ticks.num())],
            &copy_probe(),
            &sample_preset(),
            &read_around(),
        );
        assert!(plan.copied_audio.is_some(), "{:?}", plan.audio_copy_refusal);
    }
    // Long frames make a longer shortest segment: 120 ms Opus frames ask for 0.36 s.
    let long = AudioFrames {
        longest_frame: Some(decimal("0.12")),
        ..read("9.99", &[], "10.5")
    };
    assert_refused(
        CopyRefusal::ShortSegment,
        ExportStreams::VideoAndAudio,
        &[seconds_boundary("10", "10.35")],
        &copy_probe(),
        &sample_preset(),
        &long,
    );
}

#[test]
fn a_gap_longer_than_one_packet_inside_the_segment_is_an_encode() {
    // 85 ms inside the segment: the gaps of the bound join it, and the fine gaps show it.
    let joined = read("9.99", &[("12", "12.085")], "15.01");
    assert!(joined.gaps.iter().all(|gap| gap.from.is_none()));
    assert_refused_both(CopyRefusal::Gap, &joined);
    // A gap that starts inside the segment and ends after it.
    assert_refused_both(CopyRefusal::Gap, &read("9.99", &[("14.9", "15.5")], "16"));
    // A gap of one packet or less is one packet of error, as at the ends.
    assert!(copies_both(&read("9.99", &[("12", "12.02")], "15.01")));
    // A gap that ends in front of the In point leaves the segment covered.
    assert!(copies_both(&read("0", &[("1", "9.99")], "15.01")));
}

#[test]
fn the_last_frame_may_end_up_to_one_packet_before_the_out_point() {
    let one = Rational::new(15, 1).unwrap().sub(aac_frame()).unwrap();
    let ending = |end: Rational| AudioFrames {
        end: Some(end),
        ..covered()
    };
    assert!(copies_both(&ending(one)));
    let earlier = one.sub(Rational::new(1, 48_000).unwrap()).unwrap();
    assert_refused_both(CopyRefusal::EarlyEnd, &ending(earlier));
    // Audio that ends in front of the In point: the read found frames, and none in the segment.
    assert_refused_both(CopyRefusal::EarlyEnd, &read("5", &[], "9.9"));
}

#[test]
fn one_packet_is_never_more_than_the_cap() {
    // Frames of 120 ms, as Opus can write them: each end may still lie only 60 ms off.
    let long = |end: &str| AudioFrames {
        longest_frame: Some(decimal("0.12")),
        ..read("9.99", &[], end)
    };
    assert!(copies_both(&long("14.94")));
    assert_refused_both(CopyRefusal::EarlyEnd, &long("14.939"));
}

#[test]
fn the_muxer_of_the_output_decides_which_codecs_copy() {
    let mut mkv = sample_preset();
    mkv.container = Container::Mkv;
    let mut mov = sample_preset();
    mov.container = Container::Mov;
    let copies = |codec: &str, preset: &Preset, streams: ExportStreams| {
        let mut probe = copy_probe();
        probe.audio.as_mut().unwrap().codec = Some(codec.to_owned());
        copy_of(streams, &[copy_segment()], &probe, preset, &covered())
            .copied_audio
            .is_some()
    };
    let video_and_audio = ExportStreams::VideoAndAudio;
    assert!(copies("opus", &mkv, video_and_audio));
    assert!(copies("opus", &mkv, ExportStreams::AudioOnly));
    assert!(!copies("opus", &mov, video_and_audio));
    // An audio-only export of a MOV preset writes through the `mp4` muxer.
    assert!(!copies("opus", &mov, ExportStreams::AudioOnly));
    for codec in ["aac", "mp3", "ac3"] {
        for preset in [&sample_preset(), &mkv, &mov] {
            for streams in [video_and_audio, ExportStreams::AudioOnly] {
                assert!(copies(codec, preset, streams), "{codec} {streams:?}");
            }
        }
    }
}

#[test]
fn the_aac_of_an_mpeg_ts_source_converts_from_adts() {
    let mut probe = copy_probe();
    probe.format_names = vec!["mpegts".to_owned()];
    let plan = copy_of(
        ExportStreams::VideoAndAudio,
        &[copy_segment()],
        &probe,
        &sample_preset(),
        &covered(),
    );
    assert!(plan.copied_audio.unwrap().adts_to_asc);
    probe.audio.as_mut().unwrap().codec = Some("mp3".to_owned());
    let plan = copy_of(
        ExportStreams::VideoAndAudio,
        &[copy_segment()],
        &probe,
        &sample_preset(),
        &covered(),
    );
    assert!(!plan.copied_audio.unwrap().adts_to_asc);
}

#[test]
fn a_copy_never_hides_a_refusal_of_the_plan() {
    // A source whose audio has no rate is refused as for an encode, and an audio-only export
    // of a source without audio too.
    let mut unknown = copy_probe();
    unknown.audio.as_mut().unwrap().sample_rate = None;
    assert_eq!(
        plan_copy(
            ExportStreams::VideoAndAudio,
            &[copy_segment()],
            &unknown,
            &sample_preset(),
            &covered(),
        ),
        Err(ExportErrorCode::SourceAudioRateUnknown)
    );
    assert_eq!(
        plan_copy(
            ExportStreams::AudioOnly,
            &[copy_segment()],
            &sample_probe(),
            &sample_preset(),
            &covered(),
        ),
        Err(ExportErrorCode::SourceHasNoAudio)
    );
}

// -- several sources (ADR 053) ----------------------------------------------------------

#[test]
fn a_copy_of_the_audio_needs_one_piece() {
    // A segment across a junction has two pieces, so its audio is encoded (ADR 048, ADR 053).
    let probe = probe_with_audio();
    let frames = AudioFrames::default();
    let sources = [
        PlanSource {
            path: Path::new(SOURCES[0]),
            probe: &probe,
            audio_frames: &frames,
            other_audio_config: false,
            pictures: &[],
        },
        PlanSource {
            path: Path::new(SOURCES[1]),
            probe: &probe,
            audio_frames: &frames,
            other_audio_config: false,
            pictures: &[],
        },
    ];
    let plan = build_plan(
        &PlanRequest {
            sources: &sources,
            destination: Some(Path::new(DESTINATION)),
            segments: &[piece(0, 0, 450_000), piece(1, 0, 450_000)],
            preset: &sample_preset(),
            streams: ExportStreams::VideoAndAudio,
            audio_mode: ExportAudioMode::Copy,
            audio_gain_tenths_db: None,
        },
        inspect_from(several_path_facts()),
    )
    .unwrap();
    assert_eq!(plan.copied_audio, None);
    assert_eq!(
        plan.audio_copy_refusal,
        Some(copy::CopyRefusal::NotOneSegment)
    );
    assert!(plan.audio.is_some());
}
