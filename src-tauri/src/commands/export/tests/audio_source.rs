//! Exports of audio sources (ADR 109): what the preparation refuses, and whole jobs with the
//! installed FFmpeg.

use super::changed_audio::{
    flac, has_encoder, run, source_at, text, tools, Bench, Job, Sound, Source,
};
use super::*;

/// The probe of a file with only audio, whose ticks are the samples of its one stream.
pub(in crate::commands) fn audio_probe() -> MediaProbe {
    let audio = stream_probe(0, "aac", 48_000, 2);
    MediaProbe {
        audio_only: true,
        video_codec: String::new(),
        width: 0,
        height: 0,
        video_stream_index: 0,
        video_time_base: Rational::new(1, 48_000).unwrap(),
        avg_frame_rate: None,
        r_frame_rate: None,
        audio: Some(audio.clone()),
        audio_stream_probes: vec![audio],
        ..sample_probe()
    }
}

/// An ID that is in no other part of an error.
const SOURCE_ID: &str = "recorder-7";

/// Give the one source of a request the ID [`SOURCE_ID`].
fn name_source(request: &mut ExportRequestWire) {
    request.sources[0].id = SOURCE_ID.to_owned();
    for piece in &mut request.pieces {
        piece.source_id = SOURCE_ID.to_owned();
    }
}

#[test]
fn a_request_that_writes_video_from_an_audio_source_is_refused() {
    let prepare = |streams: ExportStreams| {
        let directory = TestDirectory::new();
        let reads = AudioReads::default();
        prepare_choosing(&directory, audio_probe(), &reads, false, |request| {
            name_source(request);
            request.streams = streams;
            request.sources[0].audio_only = true;
            request.sources[0].audio_stream = None;
        })
    };
    for streams in [ExportStreams::VideoAndAudio, ExportStreams::VideoOnly] {
        let error = prepare(streams).err().unwrap();
        assert_eq!(error.code, ExportErrorCode::InvalidSources, "{streams:?}");
        let detail = error.detail.unwrap();
        assert!(detail.contains(SOURCE_ID), "{detail}");
    }
    let plan = prepare(ExportStreams::AudioOnly).unwrap().plan;
    assert!(plan.video.is_none() && plan.audio.is_some());
}

#[test]
fn a_file_that_changed_to_the_other_kind_is_refused_also_after_export_anyway() {
    // ADR 109: the marks count the ticks of the stream that the import read.
    let mut details = std::collections::BTreeSet::new();
    for (audio_only, streams, probe) in [
        (false, ExportStreams::VideoAndAudio, audio_probe()),
        (false, ExportStreams::VideoOnly, audio_probe()),
        (false, ExportStreams::AudioOnly, audio_probe()),
        (
            true,
            ExportStreams::AudioOnly,
            sample_probe_with_two_audio_streams(),
        ),
    ] {
        for export_anyway in [false, true] {
            let directory = TestDirectory::new();
            let reads = AudioReads::default();
            // The audio probe does not have the stream of the override. The kind comes first.
            let result = prepare_choosing(&directory, probe.clone(), &reads, false, |request| {
                name_source(request);
                request.streams = streams;
                let source = &mut request.sources[0];
                source.audio_only = audio_only;
                if !export_anyway {
                    source.expected_revision = Some(revision_of(Path::new(&source.path)));
                }
            });
            let error = result.err().unwrap();
            assert_eq!(error.code, ExportErrorCode::SourceKindChanged);
            let detail = error.detail.unwrap();
            assert!(detail.contains(SOURCE_ID), "{streams:?} {detail}");
            details.insert((audio_only, detail));
            assert!(reads.first_packets.borrow().is_empty());
            assert_eq!(leftover_reservations(&directory), 0);
        }
    }
    // One reason for each direction of the change.
    let [(false, to_audio), (true, to_video)] = &Vec::from_iter(details)[..] else {
        panic!("each direction has one reason");
    };
    assert_ne!(to_audio, to_video);
}

#[test]
fn the_kind_of_a_source_is_optional_in_a_request() {
    let parse = |value: serde_json::Value| serde_json::from_value::<ExportSourceWire>(value);
    let video = serde_json::json!({ "id": "a", "path": "/media/a.mp4" });
    assert!(!parse(video.clone()).unwrap().audio_only);
    let mut audio = video;
    audio["audioOnly"] = serde_json::json!(true);
    assert!(parse(audio.clone()).unwrap().audio_only);
    audio["audioOnly"] = serde_json::Value::Null;
    assert!(parse(audio).is_err());
}

#[test]
fn an_export_of_an_audio_source_has_the_samples_between_its_marks() {
    let Some(tools) = tools() else {
        return;
    };
    let bench = Bench::new(tools);
    for (name, rate, encoder) in [
        ("sound.wav", 48_000, &["pcm_s16le"][..]),
        ("sound.flac", 44_100, &["flac"]),
        // The decoder makes the noise of PNS from a state that a seek changes.
        ("sound.m4a", 44_100, &["aac", "-aac_pns", "0"]),
        ("sound.mp3", 44_100, &["libmp3lame"]),
        ("sound.opus", 48_000, &["libopus"]),
    ] {
        if !has_encoder(tools, encoder[0]) {
            continue;
        }
        let path = bench.directory.path.join(name);
        // Noise has other samples at each place.
        let noise = format!("anoisesrc=r={rate}:d=12:a=0.3:seed=5");
        let input = ["-nostdin", "-y", "-f", "lavfi", "-i", &noise, "-c:a"];
        run(
            &tools.0,
            None,
            &[&input[..], encoder, &[text(&path)]].concat(),
        );
        let source = source_at(tools, path);
        assert!(source.probe.audio_only, "{name}");

        let start = source.probe.video_start_pts.unwrap().value();
        let end = source.probe.video_end_pts.unwrap().value();
        let ticks_of_a_sample = Rational::new(1, rate).unwrap();
        let ticks_of_a_sample = ticks_of_a_sample.div(source.probe.video_time_base).unwrap();
        assert_eq!(ticks_of_a_sample.den(), 1, "{name}");
        let whole = Sound::of(tools, &source.path).first_channel();
        let length = whole.len() as i64;
        assert_eq!(end - start, length * ticks_of_a_sample.num(), "{name}");

        // Not in the order of the source, and the last piece ends with the sound.
        let pieces = [
            (9 * rate + 123, 10 * rate + 7),
            (rate + 1, 2 * rate + 77),
            (length - rate / 3, length),
        ];
        let expected: Vec<f32> = pieces
            .iter()
            .flat_map(|&(from, to)| &whole[from as usize..to as usize])
            .copied()
            .collect();
        let at = |sample: i64| Pts::new(start + sample * ticks_of_a_sample.num());
        let request = pieces.map(|(from, to)| ExportPieceWire {
            source_id: "0".to_owned(),
            in_pts: at(from),
            out_pts: at(to),
        });
        for job in [Job::WithoutVideo, Job::Loudness] {
            let preset = flac(None, AudioChannels::Source);
            let output = bench.run_pieces(job, &[&source], request.to_vec(), &preset, true);
            let found = output.unwrap_or_else(|code| panic!("{name}: {code:?}"));
            let found = found.sound.first_channel();
            assert_eq!(found.len(), expected.len(), "{name} {job:?}");
            let differs = |(one, other): (&f32, &f32)| (one - other).abs() > 0.001;
            let place = found.iter().zip(&expected).position(differs);
            assert_eq!(place, None, "{name} {job:?}");
        }
    }
}

#[test]
fn a_piece_of_two_milliseconds_stays_in_the_file_when_its_rate_changes() {
    // ADR 109: FFmpeg gives no audio for such a piece when it converts nothing else.
    let Some(tools) = tools() else {
        return;
    };
    let bench = Bench::new(tools);
    let source = |name: &str, signal: &str| {
        let path = bench.directory.path.join(name);
        let input = ["-nostdin", "-y", "-f", "lavfi", "-i", signal];
        run(&tools.0, None, &[&input[..], &[text(&path)]].concat());
        source_at(tools, path)
    };
    // 1.002 s of a constant level at 8000 Hz, and one second of silence at 48000 Hz.
    let level = source("level.wav", "aevalsrc=exprs=0.5:s=8000:d=1.002");
    let silence = source("silence.wav", "aevalsrc=exprs=0:s=48000:d=1");
    let piece = |source: usize, from: i64, to: i64| ExportPieceWire {
        source_id: source.to_string(),
        in_pts: Pts::new(from),
        out_pts: Pts::new(to),
    };
    let pieces = [
        piece(0, 8_000, 8_016),
        piece(1, 0, 24_000),
        piece(0, 0, 16),
        piece(1, 24_000, 48_000),
    ];
    for job in [Job::WithoutVideo, Job::Loudness] {
        let preset = flac(Some(48_000), AudioChannels::Source);
        let output = bench.run_pieces(job, &[&level, &silence], pieces.to_vec(), &preset, true);
        let found = output.unwrap_or_else(|code| panic!("{job:?}: {code:?}"));
        let found = found.sound.first_channel();
        // 2 ms are 96 samples. The converter lowers the level near the end of the piece.
        assert_eq!(found.len(), 48_192, "{job:?}");
        for start in [0, 24_096] {
            let (sound, rest) = found[start..start + 24_096].split_at(96);
            assert!(sound[..48].iter().all(|level| *level > 0.4), "{job:?}");
            assert!(rest.iter().all(|level| level.abs() < 0.001), "{job:?}");
        }
    }
}

#[test]
fn a_piece_of_one_sample_keeps_its_length_at_a_very_low_rate() {
    // ADR 109: at 20 Hz, one second of silence is too short for the converter.
    let Some(tools) = tools() else {
        return;
    };
    let bench = Bench::new(tools);
    let source = |rate: u32, seconds: u32| {
        let path = bench.directory.path.join(format!("{rate}.wav"));
        let signal = format!("aevalsrc=exprs=0.5:s={rate}:d={seconds}");
        let input = ["-nostdin", "-y", "-f", "lavfi", "-i", &signal];
        run(&tools.0, None, &[&input[..], &[text(&path)]].concat());
        source_at(tools, path)
    };
    let (slow, usual) = (source(20, 10), source(48_000, 1));
    let piece = |source: usize, from: i64, to: i64| ExportPieceWire {
        source_id: source.to_string(),
        in_pts: Pts::new(from),
        out_pts: Pts::new(to),
    };
    for job in [Job::WithoutVideo, Job::Loudness] {
        // One sample of 50 ms in front of 0.5 s, and an output with such a rate.
        for (rate, pieces, length) in [
            (48_000, [piece(0, 100, 101), piece(1, 0, 24_000)], 26_400),
            (50, [piece(1, 0, 1), piece(0, 0, 200)], 501),
        ] {
            let preset = flac(Some(rate), AudioChannels::Source);
            let output = bench.run_pieces(job, &[&slow, &usual], pieces.to_vec(), &preset, true);
            let found = output.unwrap_or_else(|code| panic!("{job:?} {rate}: {code:?}"));
            assert_eq!(found.sound.first_channel().len(), length, "{job:?} {rate}");
        }
    }
}

#[test]
fn a_very_short_export_has_the_least_length_of_a_file() {
    // ADR 109: 9 ms and 64 samples at least.
    let Some(tools) = tools() else {
        return;
    };
    let mut bench = Bench::new(tools);
    let run_ffmpeg = |arguments: &[&str]| {
        run(
            &tools.0,
            None,
            &[&["-nostdin", "-y"][..], arguments].concat(),
        );
    };
    let directory = &bench.directory.path;
    let slow = directory.join("100.wav");
    let signal = "aevalsrc=exprs=0.5:s=100:d=2";
    run_ffmpeg(&["-f", "lavfi", "-i", signal, text(&slow)]);
    // The first stream gives the times, and the jobs read the second one.
    let two = directory.join("two.mov");
    let signals = [
        "aevalsrc=exprs=0.5:s=48000:d=2",
        "aevalsrc=exprs=0.5:s=8000:d=2",
    ];
    let inputs = [
        "-f", "lavfi", "-i", signals[0], "-f", "lavfi", "-i", signals[1],
    ];
    let maps = ["-map", "0:a", "-map", "1:a", "-c:a", "pcm_s16le"];
    run_ffmpeg(&[&inputs[..], &maps, &[text(&two)]].concat());
    let (slow, two) = (source_at(tools, slow), source_at(tools, two));
    let piece = |from: i64, to: i64| ExportPieceWire {
        source_id: "0".to_owned(),
        in_pts: Pts::new(from),
        out_pts: Pts::new(to),
    };
    let samples = |bench: &Bench, source: &Source, pieces: Vec<ExportPieceWire>| {
        let preset = flac(None, AudioChannels::Source);
        let output = bench.run_pieces(Job::WithoutVideo, &[source], pieces, &preset, true);
        let found = output.unwrap_or_else(|code| panic!("{code:?}"));
        found.sound.first_channel().len()
    };
    // One step of 10 ms gets 630 ms of silence, and the check of the file expects them.
    assert_eq!(samples(&bench, &slow, vec![piece(0, 1)]), 64);
    // The two points of the first piece have the same sample at 8000 Hz. The second one has 71 samples.
    bench.stream = Some(1);
    let pieces = vec![piece(48_000, 48_001), piece(48_000, 48_426)];
    assert_eq!(samples(&bench, &two, pieces), 72);
    // Alone, that first piece gives silence.
    let pieces = vec![piece(48_000, 48_001)];
    assert_eq!(samples(&bench, &two, pieces), 72);
}

#[test]
fn the_packets_of_a_very_short_export_follow_each_other() {
    // ADR 109: the silence behind the pieces, and each piece, have the time of their samples.
    let Some(tools) = tools() else {
        return;
    };
    let bench = Bench::new(tools);
    let source = |samples: i64| {
        let path = bench.directory.path.join(format!("{samples}.wav"));
        let signal = format!("aevalsrc=exprs=0.5:s=48000,atrim=end_sample={samples}");
        let input = ["-nostdin", "-y", "-f", "lavfi", "-i", &signal];
        run(&tools.0, None, &[&input[..], &[text(&path)]].concat());
        source_at(tools, path)
    };
    // The last steps of two files of 1.004 s and 1.003 s.
    let sources = [source(48_192), source(48_144)];
    let piece = |source: usize, to: i64| ExportPieceWire {
        source_id: source.to_string(),
        in_pts: Pts::new(48_000),
        out_pts: Pts::new(to),
    };
    let pieces = vec![piece(0, 48_192), piece(1, 48_144)];
    let mut preset = flac(None, AudioChannels::Source);
    // FLAC and AAC give all of these samples in one packet.
    preset.audio_encoder = "pcm_s16le".to_owned();
    let sources = [&sources[0], &sources[1]];
    let output = bench.run_pieces(Job::WithoutVideo, &sources, pieces, &preset, true);
    let output = output.unwrap_or_else(|code| panic!("{code:?}"));
    let show = ["-v", "error", "-show_entries", "packet=pts,size"];
    let show = [&show[..], &["-of", "csv=p=0", text(&output.path)]].concat();
    let packets = run(&tools.1, None, &show).stdout;
    let packets = String::from_utf8(packets).unwrap();
    // 4 ms, 3 ms, and 2 ms of silence. A time has whole milliseconds, and a sample has 2 bytes.
    let mut samples = 0;
    for packet in packets.lines() {
        let (time, bytes) = packet.split_once(',').unwrap();
        let time: f64 = time.parse().unwrap();
        let expected = f64::from(samples) / 48.0;
        assert!((time - expected).abs() <= 1.0, "{packets}");
        samples += bytes.parse::<i32>().unwrap() / 2;
    }
    assert_eq!(samples, 432, "{packets}");
    // The first two pieces are in front of the silence.
    assert!(packets.lines().count() > 1, "{packets}");
}

#[test]
fn a_piece_with_a_long_gap_keeps_its_length_at_a_very_low_rate() {
    // ADR 109: 1.75 s have 14 samples at 8 Hz, also when the first 1.5 s are a gap.
    let Some(tools) = tools() else {
        return;
    };
    let mut bench = Bench::new(tools);
    let path = bench.directory.path.join("late.mkv");
    let usual = "aevalsrc=exprs=0.5:s=48000:d=12";
    // The two streams have different levels.
    let slow = "aevalsrc=exprs=0.2:s=8:d=10:n=2";
    let inputs = ["-nostdin", "-y", "-f", "lavfi", "-i", usual];
    let late = ["-itsoffset", "1.5", "-f", "lavfi", "-i", slow];
    let output = ["-map", "0:a", "-map", "1:a", "-c:a", "pcm_s16le"];
    run(
        &tools.0,
        None,
        &[&inputs[..], &late, &output, &[text(&path)]].concat(),
    );
    let source = source_at(tools, path);
    bench.stream = Some(1);
    let piece = |from: i64, to: i64| ExportPieceWire {
        source_id: "0".to_owned(),
        in_pts: Pts::new(from),
        out_pts: Pts::new(to),
    };
    for job in [Job::WithoutVideo, Job::Loudness] {
        let preset = flac(Some(48_000), AudioChannels::Source);
        let pieces = vec![piece(0, 1_750), piece(2_000, 11_000)];
        let output = bench.run_pieces(job, &[&source], pieces, &preset, true);
        let found = output.unwrap_or_else(|code| panic!("{job:?}: {code:?}"));
        let samples = found.sound.first_channel();
        assert_eq!(samples.len(), 516_000, "{job:?}");
        // The gap, the two samples behind it, and the second piece. The converter has a long filter at
        // 8 Hz, so the gap is not digital silence.
        let level = |from: usize, to: usize| {
            let part = &samples[from * 48..to * 48];
            part.iter().map(|sample| sample.abs()).sum::<f32>() / part.len() as f32
        };
        assert!(level(0, 1_250) < 0.02, "{job:?}: {}", level(0, 1_250));
        for (from, to) in [(1_600, 1_650), (2_500, 10_000)] {
            let found = level(from, to);
            assert!((found - 0.2).abs() < 0.05, "{job:?} {from}: {found}");
        }
    }
}

#[test]
fn a_very_short_export_has_sound_also_when_its_encoder_needs_another_rate() {
    // ADR 109: FFmpeg converts the joined audio again for an encoder that does not have its rate.
    let Some(tools) = tools() else {
        return;
    };
    let bench = Bench::new(tools);
    for (encoder, source_rate, output_rate, samples, least) in [
        // Opus has 48000 Hz, and the lowest rate of AAC is 7350 Hz.
        ("libopus", 48_000, Some(44_100), 16, 397),
        ("aac", 2_000, None, 20, 64),
        // These have each rate. FLAC refuses a file of fewer than 16 samples in some versions.
        ("flac", 48_000, None, 1, 432),
        ("flac", 48_000, Some(8_000), 1, 72),
    ] {
        if !has_encoder(tools, encoder) {
            continue;
        }
        // One second and the samples of the piece.
        let end = source_rate + samples;
        let path = bench.directory.path.join(format!("{source_rate}.wav"));
        let signal = format!("aevalsrc=exprs=0.5:s={source_rate},atrim=end_sample={end}");
        let input = ["-nostdin", "-y", "-f", "lavfi", "-i", &signal];
        run(&tools.0, None, &[&input[..], &[text(&path)]].concat());
        let source = source_at(tools, path);
        let piece = ExportPieceWire {
            source_id: "0".to_owned(),
            in_pts: Pts::new(source_rate),
            out_pts: Pts::new(end),
        };
        let mut preset = flac(output_rate, AudioChannels::Source);
        preset.audio_encoder = encoder.to_owned();
        preset.audio_bitrate = Some(64);
        let output = bench.run_pieces(Job::WithoutVideo, &[&source], vec![piece], &preset, true);
        let found = output.unwrap_or_else(|code| panic!("{encoder}: {code:?}"));
        // The decoded sound can have another rate than the graph, and that conversion can round down.
        let graph_rate = output_rate.unwrap_or(source_rate as u32);
        let expected = least as f64 * f64::from(found.sound.rate) / f64::from(graph_rate);
        let found = found.sound.first_channel();
        assert!(found.len() as f64 > expected - 1.0, "{encoder}");
        assert!(
            found.iter().any(|level| level.abs() > 0.05),
            "{encoder} {output_rate:?}"
        );
        if encoder == "flac" {
            assert_eq!(found.len(), least);
            assert!(found[1..].iter().all(|level| level.abs() < 0.001));
        }
    }
}
