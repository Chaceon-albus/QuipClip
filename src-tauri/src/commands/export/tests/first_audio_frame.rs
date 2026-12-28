//! Exports with the installed FFmpeg to an encoder that can take the size of its blocks from the
//! first audio frame that it gets (ADR 099).

use super::changed_audio::{
    flac, has_encoder, run, source_at, text, tools, Bench, Job, Output, Sound, Source, Tools,
};
use super::*;

/// The samples in one frame of AAC.
const FRAME: i64 = 1_024;

/// The installed FFmpeg, when it has `libx264` for the pictures of [`write_noise`] and each of
/// `encoders`.
fn tools_with(encoders: &[&str]) -> Option<&'static Tools> {
    let tools = tools().filter(|tools| has_encoder(tools, "libx264"))?;
    let all = encoders.iter().all(|name| has_encoder(tools, name));
    all.then_some(tools)
}

/// Write 6 s of noise at `rate` Hz in stereo and of pictures to the file `name`, with the encoder
/// and the muxer options `audio`.
fn write_noise(bench: &Bench, name: &str, rate: u32, audio: &[&str]) -> Source {
    let path = bench.directory.path.join(name);
    let noise = format!("anoisesrc=r={rate}:a=0.3:s=7:d=6,aformat=cl=stereo");
    let pictures = "testsrc2=s=64x64:r=25:d=6";
    let inputs = ["-f", "lavfi", "-i", pictures, "-f", "lavfi", "-i", &noise];
    let video = ["-c:v", "libx264", "-preset", "ultrafast", "-g", "25"];
    let command = [&["-nostdin", "-y"], &inputs[..], &video, audio].concat();
    run(
        &bench.tools.0,
        None,
        &[&command[..], &[text(&path)]].concat(),
    );
    source_at(bench.tools, path)
}

/// A source with AAC at 48000 Hz whose pictures count their time in samples, so an In point can be
/// at each sample. Each frame of its audio starts at a multiple of [`FRAME`].
fn write_aac(bench: &Bench) -> Source {
    let audio = ["-c:a", "aac", "-video_track_timescale", "48000"];
    let source = write_noise(bench, "aac.mp4", 48_000, &audio);
    let samples = Rational::new(1, 48_000).unwrap();
    assert_eq!(source.probe.video_time_base, samples);
    source
}

/// Run `job` with `encoder` on the piece from `start` to `end` of `source`.
fn export(bench: &Bench, job: Job, encoder: &str, source: &Source, piece: (i64, i64)) -> Output {
    let mut preset = flac(None, AudioChannels::Source);
    preset.audio_encoder = encoder.to_owned();
    let wire = ExportPieceWire {
        source_id: "0".to_owned(),
        in_pts: Pts::new(piece.0),
        out_pts: Pts::new(piece.1),
    };
    bench
        .run_pieces(job, &[source], vec![wire], &preset, true)
        .unwrap_or_else(|code| panic!("{job:?} {encoder} {piece:?}: {code:?}"))
}

/// The number of the samples in each packet of the audio of `output`.
fn samples_of_packets(bench: &Bench, output: &Output) -> Vec<i64> {
    let arguments = ["-nostdin", "-v", "error", "-i", text(&output.path)];
    let hashes = ["-map", "0:a", "-f", "framehash", "-"];
    let answer = run(&bench.tools.0, None, &[&arguments[..], &hashes].concat());
    let answer = String::from_utf8(answer.stdout).unwrap();
    let lines = answer.lines().filter(|line| !line.starts_with('#'));
    lines
        .map(|line| line.split(',').nth(3).unwrap().trim().parse().unwrap())
        .collect()
}

/// Check that `output` has the samples of `whole`, the audio of the source, in the piece `piece`.
/// `flac` gets whole numbers of 24 bits here.
fn check_samples(output: &Output, whole: &Sound, piece: (i64, i64)) {
    let bytes_of = |sample: i64| usize::try_from(sample).unwrap() * 4 * whole.channels as usize;
    let expected = &whole.bytes[bytes_of(piece.0)..bytes_of(piece.1)];
    let found = &output.sound.bytes;
    assert_eq!(found.len(), expected.len(), "{piece:?}");
    let values = |bytes: &[u8]| -> Vec<f32> {
        let (samples, _) = bytes.as_chunks::<4>();
        samples.iter().map(|one| f32::from_le_bytes(*one)).collect()
    };
    let near = |(one, other): (&f32, &f32)| (one - other).abs() < 2.0_f32.powi(-22);
    assert!(
        values(found).iter().zip(&values(expected)).all(near),
        "{piece:?}"
    );
}

/// Check exports of 48000 samples without video whose first audio frame has each of the sizes
/// `first`.
fn check_first_frames(encoder: &str, first: &[i64]) {
    let Some(tools) = tools_with(&["aac", encoder]) else {
        return;
    };
    let bench = Bench::new(tools);
    let source = write_aac(&bench);
    let whole = Sound::of(tools, &source.path);
    for size in first {
        let start = 100 * FRAME - size;
        let piece = (start, start + 48_000);
        let output = export(&bench, Job::WithoutVideo, encoder, &source, piece);
        check_samples(&output, &whole, piece);
        // The first frame does not decide the size of the packets.
        let packets = samples_of_packets(&bench, &output);
        let (last, others) = packets.split_last().unwrap();
        assert!(others.iter().all(|samples| *samples == 4_608), "{size}");
        assert_eq!((others.len(), *last), (10, 1_920), "{size}");
    }
}

#[test]
fn flac_without_video_takes_a_first_frame_of_a_few_samples() {
    check_first_frames("flac", &[1, 8, 15, 16, FRAME]);
}

#[test]
fn wavpack_without_video_takes_a_first_frame_of_a_few_samples() {
    check_first_frames("wavpack", &[1, 127, 128]);
}

#[test]
fn an_export_without_video_can_have_a_few_samples_in_all() {
    let Some(tools) = tools_with(&["aac", "flac"]) else {
        return;
    };
    let bench = Bench::new(tools);
    let source = write_aac(&bench);
    let whole = Sound::of(tools, &source.path);
    let piece = (100 * FRAME - 8, 100 * FRAME);
    let mut output = export(&bench, Job::WithoutVideo, "flac", &source, piece);
    // Silence behind the 8 samples gives the file 9 ms (ADR 109).
    let silence = output.sound.bytes.split_off(8 * 4 * 2);
    assert_eq!(silence, vec![0; (432 - 8) * 4 * 2]);
    check_samples(&output, &whole, piece);
}

#[test]
fn flac_without_video_takes_a_first_frame_above_its_largest_block() {
    let Some(tools) = tools_with(&["tta", "flac"]) else {
        return;
    };
    let bench = Bench::new(tools);
    // A frame of TTA lasts 256/245 s: 100310 samples at 96000 Hz. A block of `flac` has at most
    // 65535. The pictures of the file count their time in milliseconds.
    let source = write_noise(&bench, "tta.mkv", 96_000, &["-c:a", "tta"]);
    let whole = Sound::of(tools, &source.path);
    let output = export(&bench, Job::WithoutVideo, "flac", &source, (0, 2_000));
    check_samples(&output, &whole, (0, 2 * 96_000));
}

#[test]
fn an_export_with_video_takes_an_in_point_near_the_end_of_an_audio_frame() {
    let Some(tools) = tools_with(&["aac"]) else {
        return;
    };
    let bench = Bench::new(tools);
    let source = write_aac(&bench);
    let whole = Sound::of(tools, &source.path);
    let piece = (100 * FRAME - 1, 100 * FRAME - 1 + 48_000);
    // The encoder of these jobs reads the pipe of the audio process.
    for encoder in ["flac", "wavpack"] {
        if has_encoder(tools, encoder) {
            let output = export(&bench, Job::Export, encoder, &source, piece);
            check_samples(&output, &whole, piece);
        }
    }
}

#[test]
fn an_export_with_video_takes_silence_from_a_resampler() {
    let Some(tools) = tools_with(&["wavpack"]) else {
        return;
    };
    let bench = Bench::new(tools);
    // The audio stream has no packets, so the encoder reads the silence of the graph. The first
    // frame behind the resampler from 96000 Hz to 8000 Hz has less than 128 samples.
    let audio = ["-c:a", "pcm_s16le", "-bsf:a", "noise=drop=1"];
    let source = write_noise(&bench, "empty.mkv", 96_000, &audio);
    let mut preset = flac(Some(8_000), AudioChannels::Source);
    preset.audio_encoder = "wavpack".to_owned();
    let wire = ExportPieceWire {
        source_id: "0".to_owned(),
        in_pts: Pts::new(0),
        out_pts: Pts::new(1_000),
    };
    let output = bench
        .run_pieces(Job::Export, &[&source], vec![wire], &preset, true)
        .unwrap();
    assert_eq!(output.sound.bytes, vec![0; 8_000 * 4 * 2]);
}
