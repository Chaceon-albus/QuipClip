use super::*;

mod access;
mod audio_frames;
mod audio_streams;
mod first_packet;
mod gap_reads;
mod parsing;
mod process_runs;
mod shape_and_ends;

fn flv_probe() -> MediaProbe {
    let mut value = base_probe();
    value["streams"][0]["time_base"] = serde_json::json!("1/1000");
    value["streams"][0]["start_pts"] = serde_json::json!("1234588");
    value["streams"][0]["avg_frame_rate"] = serde_json::json!("1000/33");
    value["streams"][0]["r_frame_rate"] = serde_json::json!("30/1");
    value["streams"][0]
        .as_object_mut()
        .unwrap()
        .remove("duration");
    value["streams"][0]
        .as_object_mut()
        .unwrap()
        .remove("duration_ts");
    value["format"]["format_name"] = serde_json::json!("flv");
    value["format"]["duration"] = serde_json::json!("1354.488000");
    value["format"]["start_time"] = serde_json::json!("1234.567000");
    parse_value(value).unwrap()
}

/// The answer of ffprobe for a file with a cover image and two audio tracks. The preferred one is an
/// MP3.
fn audio_source() -> Value {
    serde_json::json!({
        "streams": [
            {
                "index": 0, "codec_type": "video", "codec_name": "mjpeg", "width": 600,
                "height": 600, "time_base": "1/90000", "start_pts": 0, "avg_frame_rate": "0/0",
                "r_frame_rate": "90000/1", "disposition": {"default": 0, "attached_pic": 1}
            },
            {
                "index": 1, "codec_type": "audio", "codec_name": "aac", "sample_rate": "48000",
                "channels": 1, "time_base": "1/48000", "start_pts": 0, "duration_ts": 96000,
                "duration": "2.000000", "disposition": {"default": 0, "attached_pic": 0}
            },
            {
                "index": 2, "codec_type": "audio", "codec_name": "mp3", "sample_rate": "44100",
                "channels": 2, "time_base": "1/14112000", "start_pts": 353600,
                "start_time": "0.025057", "duration_ts": 28224000, "duration": "2.000000",
                "nb_frames": "78", "disposition": {"default": 1, "attached_pic": 0}
            }
        ],
        "format": {"format_name": "matroska,webm", "start_time": "0.000000", "duration": "2.1"}
    })
}

/// The base probe with one audio stream whose fields are `audio`, merged over an index and a
/// codec type.
fn probe_with_audio_stream(audio: Value) -> MediaProbe {
    let mut value = base_probe();
    let mut stream = serde_json::json!({ "index": 1, "codec_type": "audio" });
    for (key, field) in audio.as_object().unwrap() {
        stream[key] = field.clone();
    }
    value["streams"].as_array_mut().unwrap().push(stream);
    parse_value(value).unwrap()
}

/// The lines of ffprobe for the frames of `csv`: for each line `<pts_time>,<nb_samples>`, a
/// stereo frame in `fltp` with a byte position. The line keeps what follows these two values.
/// Each other line stays as it is.
fn frame_lines(csv: &str) -> String {
    let line = |line: &str| {
        let (time, rest) = line.split_once(',')?;
        let end = rest.find([',', '\r', '\n']).unwrap_or(rest.len());
        let (samples, rest) = rest.split_at(end);
        Some(format!("{time},0,fltp,{samples},2,stereo{rest}"))
    };
    csv.split_inclusive('\n')
        .map(|text| line(text).unwrap_or_else(|| text.to_owned()))
        .collect()
}

/// A fold at `sample_rate` that counts each frame, with the minimum gap of the export, 0.1 s.
fn fold_at(sample_rate: u32) -> Result<FrameFold, ProbeParseError> {
    let every_time = (None, Rational::new(1_000_000_000, 1).unwrap());
    let counted = CountedRanges::new(&[every_time]).unwrap();
    FrameFold::new(
        sample_rate,
        seconds("0.1"),
        counted,
        formats_at(sample_rate),
    )
}

/// The fold of the formats at `sample_rate` for a range that holds no last Out point.
fn formats_at(sample_rate: u32) -> FormatFold {
    FormatFold::new(sample_rate, seconds("1000000"), &[]).unwrap()
}

/// What one run of the read of the audio gaps makes of the lines `csv` at `sample_rate`.
fn run_of_lines(csv: &str, sample_rate: u32) -> Result<RangeFrames, ProbeParseError> {
    read_frame_lines(csv.as_bytes(), fold_at(sample_rate)?, |_| {})
}

/// The answer of a read with the one run `run`.
fn answer_of(run: RangeFrames) -> Result<AudioFrames, ProbeParseError> {
    run.found.into_frames(vec![run.formats])
}

fn without_formats(frames: AudioFrames) -> AudioFrames {
    AudioFrames {
        formats: Vec::new(),
        ..frames
    }
}

fn gap(from: Option<&str>, to: &str) -> AudioGap {
    AudioGap {
        from: from.map(seconds),
        to: seconds(to),
    }
}

fn seconds(text: &str) -> Rational {
    Rational::from_decimal_str(text).unwrap()
}

/// Write `script` as an executable fake ffprobe in a new directory, and return the directory
/// and the program.
#[cfg(unix)]
fn fake_ffprobe(script: &str) -> (crate::flv::test_support::TestDirectory, std::path::PathBuf) {
    use std::os::unix::fs::PermissionsExt;

    let directory = crate::flv::test_support::TestDirectory::new();
    let program = directory.path.join("fake-ffprobe");
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    (directory, program)
}

/// The `ffmpeg` and the `ffprobe` that this machine has, as `real_tools` in
/// `commands::export` finds them, or `None`, and the test that needs them passes without a
/// check.
fn real_tools() -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    let mut directories: Vec<std::path::PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    directories.push(std::path::PathBuf::from("/opt/homebrew/bin"));
    directories.push(std::path::PathBuf::from("/usr/local/bin"));
    let suffix = if cfg!(windows) { ".exe" } else { "" };
    directories.into_iter().find_map(|directory| {
        let ffmpeg = directory.join(format!("ffmpeg{suffix}"));
        let ffprobe = directory.join(format!("ffprobe{suffix}"));
        (ffmpeg.is_file() && ffprobe.is_file()).then_some((ffmpeg, ffprobe))
    })
}

/// Run the real `ffmpeg` with `arguments` and then the output `path`.
fn run_real_ffmpeg(ffmpeg: &Path, arguments: &[&str], path: &Path) {
    let status = crate::procutil::command_without_console(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(arguments)
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
}

fn parse_value(value: Value) -> Result<MediaProbe, ProbeParseError> {
    parse_probe_json(&serde_json::to_vec(&value).unwrap())
}

fn base_probe() -> Value {
    serde_json::json!({
        "streams": [{
            "index": 2,
            "codec_type": "video",
            "codec_name": "h264",
            "profile": "High",
            "pix_fmt": "yuv420p",
            "bits_per_raw_sample": "8",
            "width": 1920,
            "height": 1080,
            "time_base": "1/90000",
            "start_pts": "-1800",
            "duration_ts": "900000",
            "duration": "10.01",
            "avg_frame_rate": "30000/1001",
            "r_frame_rate": "30/1",
            "nb_frames": "N/A",
            "disposition": {"default": 1, "attached_pic": 0}
        }],
        "format": {
            "format_name": "mov,mp4,m4a,3gp,3g2,mj2",
            "format_long_name": "QuickTime / MOV",
            "duration": "10.02"
        }
    })
}
