//! Whole exports of several pieces and sources with the installed FFmpeg: the pictures and the
//! sound of each piece, and the one format that the sources share.

use super::*;

/// The four sources of ADR 053's test, 2 s each, in `directory`:
///
/// - `a`: 1920x1080 at 30 fps with 48 kHz stereo audio.
/// - `b`: 1280x720 at 60 fps without audio.
/// - `c`: 1080x1920, stored as 1920x1080 with a display rotation of 90 degrees.
/// - `d`: anamorphic 720x480 at a SAR of 32:27 and 30000/1001 fps, with 44.1 kHz mono audio.
fn write_mixed_sources(ffmpeg: &Path, directory: &Path) -> [PathBuf; 4] {
    let video = [
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-pix_fmt",
        "yuv420p",
    ];
    let a = directory.join("a.mp4");
    let mut arguments = vec![
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=1920x1080:rate=30",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:sample_rate=48000",
        "-t",
        "2",
        "-ac",
        "2",
        "-c:a",
        "aac",
    ];
    arguments.extend(video);
    write_fixture(ffmpeg, &a, &arguments);

    let b = directory.join("b.mp4");
    let mut arguments = vec![
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=1280x720:rate=60",
        "-t",
        "2",
    ];
    arguments.extend(video);
    write_fixture(ffmpeg, &b, &arguments);

    let upright = directory.join("c-upright.mp4");
    let mut arguments = vec![
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=1920x1080:rate=30",
        "-t",
        "2",
    ];
    arguments.extend(video);
    write_fixture(ffmpeg, &upright, &arguments);
    let c = directory.join("c.mp4");
    write_fixture(
        ffmpeg,
        &c,
        &[
            "-display_rotation",
            "90",
            "-i",
            &upright.to_string_lossy(),
            "-c",
            "copy",
        ],
    );

    let d = directory.join("d.mp4");
    let mut arguments = vec![
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=720x480:rate=30000/1001",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=330:sample_rate=44100",
        "-t",
        "2",
        "-vf",
        "setsar=32/27",
        "-ac",
        "1",
        "-c:a",
        "aac",
    ];
    arguments.extend(video);
    write_fixture(ffmpeg, &d, &arguments);
    [a, b, c, d]
}

/// Export `pieces`, each a source, an In point and an Out point in milliseconds, of the
/// sources `sources`, with real ffmpeg, to `output`, and return the prepared plan's expected
/// frames and the frames the run wrote.
fn real_export_of_pieces(
    tools: &(PathBuf, PathBuf),
    directory: &TestDirectory,
    sources: &[&Path],
    pieces: &[(usize, i64, i64)],
    preset: Preset,
    streams: ExportStreams,
    output: &Path,
) -> (Option<u64>, u64) {
    let stage = PreparationStageCell::default();
    real_export_timed(
        tools, directory, sources, pieces, preset, streams, output, &stage,
    )
}

/// [`real_export_of_pieces`] with the stage cell supplied, whose clock times the long reads.
fn real_export_timed(
    tools: &(PathBuf, PathBuf),
    directory: &TestDirectory,
    sources: &[&Path],
    pieces: &[(usize, i64, i64)],
    preset: Preset,
    streams: ExportStreams,
    output: &Path,
    stage: &PreparationStageCell,
) -> (Option<u64>, u64) {
    let request = real_request(&tools.1, sources, pieces, preset, streams, output);
    let prepared = real_preparation(tools, directory, &request, stage);
    let expected = prepared.plan.expected_frames();
    (expected, real_run(prepared).unwrap())
}

/// Run `prepared` with real ffmpeg, and return the frames it wrote. The run compares them with
/// the expected count, and fails with `frameCountMismatch` when they differ.
fn real_run(prepared: PreparedExport) -> Result<u64, ExportCommandError> {
    let registry = Arc::new(ExportRegistry::default());
    let slot = registry.begin("42-7").unwrap();
    run_export_with(
        &slot,
        prepared,
        "42-7",
        |_event| {},
        |request, on_progress| run_export_process(request, on_progress),
        ffmpeg::probe_output_audio,
    )
}

/// One part of [`write_changed_flv`].
struct FlvPart {
    /// The time of the part in the joined file, in seconds.
    from: u32,
    to: u32,
    /// The frequency of the tone. A beep comes with it at the start of each second.
    tone: u32,
    rate: u32,
    channels: u32,
    /// The options of libx264 that give the decoder configuration.
    video: &'static [&'static str],
}

/// The first part of the files of [`write_changed_flv`]: 440 Hz at 48000 Hz stereo.
const FIRST_PART: FlvPart = FlvPart {
    from: 0,
    to: 10,
    tone: 440,
    rate: 48_000,
    channels: 2,
    video: &["-preset", "ultrafast", "-profile:v", "baseline"],
};

/// The luma of the upper half of frame `frame` of a file of [`write_changed_flv`].
fn ramp_luma(frame: u32) -> u32 {
    40 + 10 * (frame % 15)
}

/// Write `parts` as one FLV, as a recorder leaves it that connects again: each part has its own
/// configurations, and its tags follow those of the part in front of it. The picture has 160x90
/// pixels at 30 fps, with a keyframe each second. Its upper half has the luma of [`ramp_luma`],
/// and its lower half is noise, so a part has some megabytes.
fn write_changed_flv(ffmpeg: &Path, path: &Path, parts: &[FlvPart]) {
    let mut owns = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        let own = path.with_extension(format!("{index}.flv"));
        let seconds = (part.to - part.from).to_string();
        let picture = format!(
            "color=gray:s=160x90:r=30,format=yuv420p,\
                 geq=lum='if(lt(Y,46),40+10*mod(N+{},15),255*random(1))':cb=128:cr=128",
            part.from * 30
        );
        let tone = format!(
            "sine=frequency={}:beep_factor=4:sample_rate={}",
            part.tone, part.rate
        );
        let status = crate::procutil::command_without_console(ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y"])
            .args(["-f", "lavfi", "-i", &picture, "-f", "lavfi", "-i", &tone])
            .args(["-t", &seconds, "-c:v", "libx264", "-g", "30", "-bf", "0"])
            .args(["-crf", "20"])
            .args(part.video)
            .args(["-c:a", "aac", "-ac", &part.channels.to_string()])
            .args(["-output_ts_offset", &part.from.to_string(), "-f", "flv"])
            .arg(&own)
            .status()
            .unwrap();
        assert!(status.success());
        owns.push(fs::read(&own).unwrap());
    }
    fs::write(path, joined_flv(owns.into_iter())).unwrap();
}

/// The mean luma of the upper half of each frame of `output`, without the rows at its border.
fn upper_lumas(ffmpeg: &Path, output: &Path) -> Vec<u32> {
    let answer = crate::procutil::command_without_console(ffmpeg)
        .args(["-v", "error", "-i"])
        .arg(output)
        .args(["-map", "0:v", "-vf", "crop=160:32:0:0,extractplanes=y"])
        .args(["-f", "rawvideo", "-"])
        .output()
        .unwrap();
    assert!(answer.status.success());
    let (frames, _) = answer.stdout.as_chunks::<{ 160 * 32 }>();
    frames
        .iter()
        .map(|frame| {
            let sum: u32 = frame.iter().map(|luma| u32::from(*luma)).sum();
            (sum + 160 * 16) / (160 * 32)
        })
        .collect()
}

/// The samples of the first channel of `output` at 48000 Hz.
fn first_channel(ffmpeg: &Path, output: &Path) -> Vec<i16> {
    let answer = crate::procutil::command_without_console(ffmpeg)
        .args(["-v", "error", "-i"])
        .arg(output)
        .args(["-map", "0:a", "-af", "pan=mono|c0=c0", "-ar", "48000"])
        .args(["-f", "s16le", "-"])
        .output()
        .unwrap();
    assert!(answer.status.success());
    let (samples, _) = answer.stdout.as_chunks::<2>();
    samples
        .iter()
        .map(|sample| i16::from_le_bytes(*sample))
        .collect()
}

/// The frequency of the tone in `samples` at 48000 Hz, by its crossings of zero.
fn frequency(samples: &[i16]) -> f64 {
    let crossings: Vec<usize> = (1..samples.len())
        .filter(|&at| samples[at - 1] < 0 && samples[at] >= 0)
        .collect();
    let (first, last) = (crossings[0], crossings[crossings.len() - 1]);
    48_000.0 * (crossings.len() - 1) as f64 / (last - first) as f64
}

#[test]
fn a_real_export_behind_a_change_of_a_configuration_has_the_right_pictures_and_sound() {
    let Some(tools) = real_tools() else {
        return;
    };
    // The second part changes the audio to 44100 Hz mono, or the video to another profile of
    // H.264 with another entropy coding.
    for (name, second) in [
        (
            "audio",
            FlvPart {
                from: 10,
                to: 26,
                tone: 880,
                rate: 44_100,
                channels: 1,
                ..FIRST_PART
            },
        ),
        (
            "video",
            FlvPart {
                from: 10,
                to: 26,
                tone: 880,
                video: &["-preset", "veryfast", "-profile:v", "high"],
                ..FIRST_PART
            },
        ),
    ] {
        let directory = TestDirectory::new();
        let source = directory.path.join(format!("{name}.flv"));
        write_changed_flv(&tools.0, &source, &[FIRST_PART, second]);
        // The first export does not know the change, and its slice fails the first check. The
        // second export finds the change in the sidecar.
        for (known, output) in [(false, "first.mp4"), (true, "second.mp4")] {
            let output = directory.path.join(output);
            let stage = PreparationStageCell::default();
            // The slices start at 3 s and at 18 s, far from the change on its two sides.
            let (expected, frames) = real_export_timed(
                &tools,
                &directory,
                &[source.as_path()],
                &[(0, 8_000, 9_000), (0, 23_000, 25_000)],
                sample_preset("active"),
                ExportStreams::VideoAndAudio,
                &output,
                &stage,
            );
            assert_eq!((expected, frames), (Some(90), 90), "{name} {known}");
            let scanned = stage.long_reads().scans > Duration::ZERO;
            assert_eq!(scanned, !known, "{name}");
            let lumas = upper_lumas(&tools.0, &output);
            // The AAC of the first part starts in front of 0, so FFmpeg writes all of that part
            // 21 ms late. The first In point then lies between two pictures, and frame 0 is
            // the one in front of it (ADR 100).
            let wanted = (239..269).chain(690..750).map(ramp_luma);
            assert_eq!(lumas.len(), 90);
            for (index, (luma, wanted)) in lumas.into_iter().zip(wanted).enumerate() {
                assert!(
                    luma.abs_diff(wanted) <= 4,
                    "{name} {known} {index}: {luma} {wanted}"
                );
            }
            let samples = first_channel(&tools.0, &output);
            let seconds = samples.len() as f64 / 48_000.0;
            assert!((seconds - 3.0).abs() < 0.05, "{name} {known}: {seconds} s");
            for (second, wanted) in [(0, 440.0), (1, 880.0), (2, 880.0)] {
                // The tone alone, between two beeps.
                let tone = &samples[second * 48_000 + 9_600..][..28_800];
                let found = frequency(tone);
                assert!(
                    (found - wanted).abs() < 4.0,
                    "{name} {known} {second}: {found} Hz"
                );
            }
            // The beep of the second 24 comes one second behind the second In point.
            let loud = |samples: &[i16]| samples.iter().map(|one| one.unsigned_abs()).max();
            let tone = f64::from(loud(&samples[57_600..86_400]).unwrap());
            let beep = (72_000..120_000)
                .find(|&at| f64::from(samples[at].unsigned_abs()) > 1.4 * tone)
                .expect("the beep is louder than the tone");
            assert!(beep.abs_diff(96_000) < 480, "{name} {known}: {beep}");
        }
    }
}

/// Write a file of 22 s at 30 fps whose pictures stop at 8 s and go on at 10.02 s, 0.6 of a
/// picture behind a frame of the output. The picture has the luma of [`ramp_luma`], and the audio
/// has no stop: 440 Hz with a beep at each full second.
fn write_broken_pictures(ffmpeg: &Path, path: &Path) {
    write_fixture(
        ffmpeg,
        path,
        &[
            "-f",
            "lavfi",
            "-i",
            "color=gray:s=160x90:r=30:d=20,format=yuv420p,\
                 geq=lum='40+10*mod(N,15)':cb=128:cr=128,\
                 settb=1/3000,setpts='PTS+gte(N,240)*6060'",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:beep_factor=4:sample_rate=48000:d=22",
            "-enc_time_base:v",
            "1:3000",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-g",
            "30",
            "-c:a",
            "flac",
        ],
    );
}

#[test]
fn a_real_export_across_a_stop_gives_each_piece_its_planned_pictures() {
    // The Out point of the first piece lies between two pictures. Before ADR 100, the piece had
    // 301 pictures, so the audio of the next piece started one picture in front of its video.
    // The third piece ends inside the stop, and the last one starts there.
    let Some(tools) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let source = directory.path.join("broken.mkv");
    write_broken_pictures(&tools.0, &source);
    let output = directory.path.join("joined.mp4");
    let (expected, frames) = real_export_of_pieces(
        &tools,
        &directory,
        &[&source],
        &[
            (0, 5_000, 15_000),
            (0, 1_000, 4_000),
            (0, 7_000, 9_000),
            (0, 8_100, 11_000),
        ],
        sample_preset("active"),
        ExportStreams::VideoAndAudio,
        &output,
    );
    assert_eq!((expected, frames), (Some(537), 537));
    // Picture 240 comes at 10.02 s, which is nearest to frame 151 of the first piece and to
    // frame 58 of the last one. The picture in front of the stop stays on screen up to there.
    let held = |count: usize| std::iter::repeat_n(239, count);
    let wanted: Vec<u32> = (150..240)
        .chain(held(61))
        .chain(240..389)
        .chain(30..120)
        .chain(210..240)
        .chain(held(30))
        .chain(held(58))
        .chain(240..269)
        .map(ramp_luma)
        .collect();
    let lumas = upper_lumas(&tools.0, &output);
    assert_eq!(lumas.len(), wanted.len());
    for (index, (luma, wanted)) in lumas.into_iter().zip(wanted).enumerate() {
        assert!(luma.abs_diff(wanted) <= 4, "{index}: {luma} {wanted}");
    }
    // Each piece starts at a full second of the output, except the last one, and has a beep one
    // second behind its In point.
    let samples = first_channel(&tools.0, &output);
    let loud = |samples: &[i16]| samples.iter().map(|one| one.unsigned_abs()).max();
    let tone = f64::from(loud(&samples[14_400..38_400]).unwrap());
    for second in [1, 11, 14] {
        let around = second * 48_000 - 24_000..second * 48_000 + 24_000;
        let beep = around
            .clone()
            .find(|&at| f64::from(samples[at].unsigned_abs()) > 1.4 * tone)
            .expect("the beep is louder than the tone");
        assert!(beep.abs_diff(second * 48_000) < 480, "{second}: {beep}");
    }
}

#[test]
fn a_real_export_shorter_than_half_a_frame_has_the_picture_of_its_piece() {
    // One picture of 30 fps is a third of a frame at 10 fps. The next picture is the nearest one
    // to frame 0 too, but it is not in the piece (ADR 100).
    let Some(tools) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let source = directory.path.join("broken.mkv");
    write_broken_pictures(&tools.0, &source);
    let mut preset = sample_preset("active");
    preset.frame_rate = FrameRateSetting::Rate(Rational::new(10, 1).unwrap());
    let output = directory.path.join("one.mp4");
    let (expected, frames) = real_export_of_pieces(
        &tools,
        &directory,
        &[&source],
        &[(0, 5_000, 5_033)],
        preset,
        ExportStreams::VideoAndAudio,
        &output,
    );
    assert_eq!((expected, frames), (Some(1), 1));
    let lumas = upper_lumas(&tools.0, &output);
    assert_eq!(lumas.len(), 1);
    assert!(lumas[0].abs_diff(ramp_luma(150)) <= 4, "{lumas:?}");
}

#[test]
fn a_real_export_to_a_slower_rate_passes_where_ffmpeg_fills_the_output() {
    // The audio of each piece is 1.1 s long and its 26 frames are 1.083 s long, so one frame of
    // the output has no picture of its own. FFmpeg 6.1 and older write the frame in front of it
    // again, and count 79 frames (ADR 100 measurement 8).
    let Some(tools) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let source = directory.path.join("broken.mkv");
    write_broken_pictures(&tools.0, &source);
    let mut preset = sample_preset("active");
    preset.frame_rate = FrameRateSetting::Rate(Rational::new(24, 1).unwrap());
    let output = directory.path.join("slower.mp4");
    let (expected, frames) = real_export_of_pieces(
        &tools,
        &directory,
        &[&source],
        &[(0, 0, 1_100), (0, 1_200, 2_300), (0, 2_400, 3_500)],
        preset,
        ExportStreams::VideoAndAudio,
        &output,
    );
    assert_eq!(expected, Some(78));
    assert!((78..=79).contains(&frames), "{frames}");
}

#[test]
fn a_real_export_to_the_end_of_a_clip_in_milliseconds_has_the_planned_pictures() {
    // At 60 fps, the probe takes 17 ms for the last picture of an FLV, and ffmpeg takes 16 ms. So
    // these ends lie on two sides of a half frame at 30 fps. FFmpeg 7.1 and older do the same for
    // an MKV (ADR 100).
    let Some(tools) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    for container in ["flv", "mkv"] {
        let source = directory.path.join(format!("sixty.{container}"));
        write_fixture(
            &tools.0,
            &source,
            &[
                "-f",
                "lavfi",
                "-i",
                "color=gray:s=160x90:r=60:d=2,format=yuv420p,\
                     geq=lum='40+10*mod(N,15)':cb=128:cr=128",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-g",
                "60",
            ],
        );
        // The numbers of the pictures. Picture 117 shows at 1950 ms, and picture 118 rounds to
        // the second frame, as picture 119 does, so the second frame shows 119.
        for (start, pictures) in [
            (1_983, vec![119]),
            (1_950, vec![117, 119]),
            (1_883, vec![113, 115, 117, 119]),
        ] {
            let mut preset = sample_preset("active");
            preset.frame_rate = FrameRateSetting::Rate(Rational::new(30, 1).unwrap());
            let output = directory.path.join(format!("{container}-{start}.mp4"));
            let (expected, frames) = real_export_of_pieces(
                &tools,
                &directory,
                &[&source],
                &[(0, start, 2_000)],
                preset,
                ExportStreams::VideoOnly,
                &output,
            );
            let planned = pictures.len() as u64;
            assert_eq!(
                (expected, frames),
                (Some(planned), planned),
                "{container} {start}"
            );
            let wanted: Vec<u32> = pictures.into_iter().map(ramp_luma).collect();
            let seen = upper_lumas(&tools.0, &output);
            let near = |(seen, wanted): (&u32, &u32)| seen.abs_diff(*wanted) <= 4;
            assert!(
                seen.len() == wanted.len() && seen.iter().zip(&wanted).all(near),
                "{container} {start}: {seen:?} {wanted:?}"
            );
        }
    }
}

#[test]
fn a_real_export_of_a_file_that_ends_in_its_last_picture_fails() {
    // ffmpeg ends with success after such a file. The export must not show the picture in front
    // of the lost one in its place, also when the lost picture is less than one output frame.
    let Some(tools) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let source = directory.path.join("cut.mkv");
    write_fixture(
        &tools.0,
        &source,
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x90:rate=30",
            "-t",
            "2",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-g",
            "30",
        ],
    );
    let positions = crate::procutil::command_without_console(&tools.1)
        .args(["-v", "error", "-select_streams", "v:0"])
        .args(["-show_entries", "packet=pos", "-of", "csv=p=0"])
        .arg(&source)
        .output()
        .unwrap();
    let last: u64 = String::from_utf8(positions.stdout)
        .unwrap()
        .lines()
        .filter_map(|line| line.trim_end_matches(',').parse().ok())
        .max()
        .expect("the packets have positions");
    let file = fs::OpenOptions::new().write(true).open(&source).unwrap();
    file.set_len(last + 20).unwrap();
    drop(file);

    let mut preset = sample_preset("active");
    preset.frame_rate = FrameRateSetting::Rate(Rational::new(25, 1).unwrap());
    let output = directory.path.join("never.mp4");
    let request = real_request(
        &tools.1,
        &[&source],
        &[(0, 0, 2_000)],
        preset,
        ExportStreams::VideoOnly,
        &output,
    );
    let stage = PreparationStageCell::default();
    let error = real_run(real_preparation(&tools, &directory, &request, &stage)).unwrap_err();
    assert_eq!(error.code, ExportErrorCode::FrameCountMismatch, "{error:?}");
    assert!(!output.exists());
}

#[test]
fn a_real_export_across_a_change_of_the_pixel_format_does_not_pass_with_moved_pictures() {
    // ffmpeg builds the graph again at the change, in the middle of the first piece. When the
    // new graph writes the rest of that piece, the count is right and the next piece starts one
    // frame late (ADR 100 measurement 6). The export must fail instead. It keeps no graph at this
    // change, because only the first part names its color matrix (ADR 105).
    let Some(tools) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let source = directory.path.join("format.flv");
    let first = FlvPart {
        video: &[
            "-preset",
            "ultrafast",
            "-bsf:v",
            "h264_metadata=matrix_coefficients=6",
        ],
        ..FIRST_PART
    };
    let second = FlvPart {
        from: 10,
        to: 20,
        video: &[
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv422p",
            "-bsf:v",
            "h264_metadata=matrix_coefficients=2",
        ],
        ..FIRST_PART
    };
    write_changed_flv(&tools.0, &source, &[first, second]);
    let output = directory.path.join("never.mp4");
    let request = real_request(
        &tools.1,
        &[&source],
        &[(0, 6_000, 14_000), (0, 2_000, 4_000)],
        sample_preset("active"),
        ExportStreams::VideoAndAudio,
        &output,
    );
    let stage = PreparationStageCell::default();
    let prepared = real_preparation(&tools, &directory, &request, &stage);
    let kept = prepared.plan.segments.iter().any(|piece| piece.keeps_graph);
    assert!(!kept);
    let error = real_run(prepared).unwrap_err();
    assert_eq!(error.code, ExportErrorCode::FrameCountMismatch, "{error:?}");
    assert!(!output.exists());
}

/// The preset of an export that keeps the rate and the layout of its sources.
fn preset_of_the_source() -> Preset {
    let mut preset = sample_preset("active");
    preset.audio_sample_rate = AudioSampleRateSetting::Source;
    preset.audio_channels = AudioChannels::Source;
    preset
}

/// Write an MPEG-TS of 28 s whose audio changes at 14 s from 48000 Hz stereo to `second`, the
/// options of the encoder of the second part. With `many`, FFmpeg writes the packets again.
/// Each packet of the audio then holds many frames, and all times are 1.4 s later.
fn write_changed_ts(ffmpeg: &Path, path: &Path, second: &[&str], many: bool) {
    let run = |input: &[&str], output: &[&str], path: &Path| {
        let status = crate::procutil::command_without_console(ffmpeg)
            .args(["-hide_banner", "-nostdin", "-loglevel", "error", "-y"])
            .args(input)
            .args(output)
            .args(["-muxpreload", "0", "-f", "mpegts"])
            .arg(path)
            .status()
            .unwrap();
        assert!(status.success());
    };
    let inputs = [
        ["-f", "lavfi", "-i", "testsrc2=s=160x90:r=30:d=14"],
        ["-f", "lavfi", "-i", "sine=440:d=14"],
    ]
    .concat();
    let mut joined = Vec::new();
    for (offset, encoder) in [("0", &["-ac", "2", "-ar", "48000"][..]), ("14", second)] {
        let own = path.with_extension(format!("{offset}.ts"));
        let mut output = vec!["-c:v", "libx264", "-preset", "ultrafast", "-g", "30"];
        output.extend(["-pix_fmt", "yuv420p", "-c:a", "aac"]);
        output.extend(encoder);
        output.extend(["-output_ts_offset", offset, "-muxdelay", "0"]);
        run(&inputs, &output, &own);
        joined.extend(fs::read(&own).unwrap());
    }
    if many {
        let one = path.with_extension("one.ts");
        fs::write(&one, joined).unwrap();
        let input = ["-copyts", "-i", one.to_str().unwrap()];
        run(&input, &["-c", "copy"], path);
    } else {
        fs::write(path, joined).unwrap();
    }
}

#[test]
fn a_real_change_of_the_audio_decides_the_copy_and_the_layout() {
    use crate::ffmpeg::export::copy::CopyRefusal::{FormatChange, OtherFormat};
    let Some(tools) = real_tools() else {
        return;
    };
    // With an FFmpeg without graphs in front of its inputs, a job across the change fails. So
    // does one whose second input seeks to a point less than 12 s behind the change.
    let graphs = changed_audio::tools().is_some();
    // The second part, the name at the end of each chain of an export of both parts, and the
    // layout of an export of the second part alone.
    for (second, both, behind) in [
        (["-ac", "2", "-ar", "44100"], None, "stereo"),
        (["-ac", "1", "-ar", "48000"], Some("stereo"), "mono"),
        (["-ac", "6", "-ar", "48000"], Some("5.1"), "5.1"),
    ] {
        for many in [false, true] {
            let directory = TestDirectory::new();
            let source = directory.path.join("changed.ts");
            write_changed_ts(&tools.0, &source, &second, many);
            let prepare = |pieces: &[(usize, i64, i64)], audio_mode| {
                let mut request = real_request(
                    &tools.1,
                    &[&source],
                    pieces,
                    preset_of_the_source(),
                    ExportStreams::VideoAndAudio,
                    &directory.path.join("output.mp4"),
                );
                request.audio_mode = audio_mode;
                let stage = PreparationStageCell::default();
                real_preparation(&tools, &directory, &request, &stage).plan
            };
            // A segment in each part, and one across the change.
            let (first_part, second_part) = ((0, 3_000, 7_000), (0, 20_000, 24_000));
            for (piece, refusal) in [
                (first_part, None),
                ((0, 12_000, 18_000), Some(FormatChange)),
                (second_part, Some(OtherFormat)),
            ] {
                if refusal == Some(FormatChange) && !graphs {
                    continue;
                }
                let plan = prepare(&[piece], ExportAudioMode::Copy);
                let name = format!("{second:?} {many} {piece:?}");
                assert_eq!(plan.audio_copy_refusal, refusal, "{name}");
                assert_eq!(plan.copied_audio.is_some(), refusal.is_none(), "{name}");
            }
            for (pieces, output_layout, absent_layout) in [
                (&[first_part][..], None, "stereo"),
                (&[second_part], None, behind),
                (&[first_part, second_part], both, both.unwrap_or("stereo")),
                (&[second_part, first_part], both, both.unwrap_or("stereo")),
            ] {
                if pieces[1..].contains(&second_part) && !graphs {
                    continue;
                }
                let plan = prepare(pieces, ExportAudioMode::Encode);
                let audio = plan.audio.unwrap();
                let name = format!("{second:?} {many} {pieces:?}");
                assert_eq!(audio.output_layout.as_deref(), output_layout, "{name}");
                assert_eq!(audio.absent_layout, absent_layout, "{name}");
            }
        }
    }
}

#[test]
fn a_real_export_of_both_sides_of_a_change_of_the_layout_has_the_wider_layout() {
    let Some(tools) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let source = directory.path.join("changed.ts");
    write_changed_ts(&tools.0, &source, &["-ac", "1", "-ar", "48000"], false);
    for (pieces, channels) in [
        (&[(0, 20_000, 22_000), (0, 5_000, 7_000)][..], 2),
        (&[(0, 20_000, 24_000)], 1),
    ] {
        let output = directory.path.join(format!("{channels}.mp4"));
        let frames = real_export_of_pieces(
            &tools,
            &directory,
            &[&source],
            pieces,
            preset_of_the_source(),
            ExportStreams::VideoAndAudio,
            &output,
        );
        assert_eq!(frames, (Some(120), 120), "{channels}");
        let streams = read_output_streams(&tools.1, &output);
        assert_eq!(streams.channels, Some(channels));
        let seconds = streams.audio_seconds.unwrap();
        assert!((seconds - 4.0).abs() < 0.05, "{channels}: {seconds} s");
    }
}

#[test]
fn a_real_flv_slice_behind_a_change_decides_the_copy_and_the_count_of_channels() {
    use crate::commands::audio_job::{prepare_audio_with, AudioPreparation};
    use crate::ffmpeg::export::copy::CopyRefusal::{OtherAudioConfig, OtherFormat};
    let Some(tools) = real_tools() else {
        return;
    };
    // The audio changes to 44100 Hz mono at 10 s.
    let directory = TestDirectory::new();
    let source = directory.path.join("changed.flv");
    let second = FlvPart {
        from: 10,
        to: 26,
        tone: 880,
        rate: 44_100,
        channels: 1,
        ..FIRST_PART
    };
    write_changed_flv(&tools.0, &source, &[FIRST_PART, second]);
    // Each slice starts about 5 s in front of its segment. The first and the second one start
    // in the first part, and the third one starts in the second part. The second one gets a
    // graph in front, which gives its WAV the layout of the segment, and not the one of the
    // first frame of the slice. An older FFmpeg cannot run that graph.
    let graphs = changed_audio::tools().is_some();
    for (piece, refusal, known, channels) in [
        ((0, 1_000, 3_000), None, Some(2), 2),
        ((0, 12_000, 14_000), Some(OtherFormat), Some(1), 1),
        ((0, 22_000, 24_000), Some(OtherAudioConfig), Some(1), 1),
    ] {
        let mut request = real_request(
            &tools.1,
            &[&source],
            &[piece],
            preset_of_the_source(),
            ExportStreams::VideoAndAudio,
            &directory.path.join("output.mp4"),
        );
        let audio = prepare_audio_with(
            AudioPreparation {
                scope: request.plan_scope(),
                copy_audio: None,
                app_data_directory: &directory.path.join("app"),
                cache_directory: &directory.path.join("cache"),
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &PreparationStageCell::default(),
                graph_file: &probe_graph_file_option,
                front_graph: &probe_front_graphs,
            },
            Some(16_000),
            |_| Ok(real_executables(&tools)),
            ffmpeg::probe_media_until_canceled,
            ffmpeg::probe_first_audio_packet,
            ffmpeg::probe_audio_sample_rate_at,
            ffmpeg::probe_audio_gaps,
        )
        .unwrap();
        assert!(audio.plan.sources[0].flv_input.is_some(), "{piece:?}");

        request.audio_mode = ExportAudioMode::Copy;
        let stage = PreparationStageCell::default();
        let plan = real_preparation(&tools, &directory, &request, &stage).plan;
        assert_eq!(plan.audio_copy_refusal, refusal, "{piece:?}");

        if refusal == Some(OtherFormat) && !graphs {
            continue;
        }
        let count = audio.plan.audio.unwrap().channel_count;
        assert_eq!(count, known, "{piece:?}");
        let wav = crate::procutil::command_without_console(&tools.0)
            .args(audio.arguments.unwrap())
            .current_dir(audio.work.path())
            .output()
            .unwrap();
        assert!(wav.status.success(), "{piece:?}");
        let format = wav
            .stdout
            .windows(4)
            .position(|name| name == b"fmt ")
            .unwrap();
        let found = u16::from_le_bytes([wav.stdout[format + 10], wav.stdout[format + 11]]);
        assert_eq!(u32::from(found), channels, "{piece:?}");
    }
}

#[test]
fn a_real_export_of_four_sources_fits_one_canvas_one_rate_and_one_audio_format() {
    let Some(tools) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let sources = write_mixed_sources(&tools.0, &directory.path);
    let sources: Vec<&Path> = sources.iter().map(PathBuf::as_path).collect();
    let output = directory.path.join("mixed.mp4");
    let mut preset = sample_preset("active");
    preset.audio_sample_rate = AudioSampleRateSetting::Source;
    preset.audio_channels = AudioChannels::Source;
    // `a` and `c` have the same display area, and `a` comes first: a landscape canvas of
    // 1920x1080. The highest rate is the 60 fps of `b`. The audio takes the 48 kHz of `a` and
    // its two channels, the most of the sources; `b` and `c` write silence.
    let (expected, frames) = real_export_of_pieces(
        &tools,
        &directory,
        &sources,
        &[
            (0, 0, 1_000),
            (2, 500, 1_500),
            (3, 0, 1_001),
            (1, 250, 1_250),
        ],
        preset,
        ExportStreams::VideoAndAudio,
        &output,
    );
    // 60 frames for each piece of 1 s, and 1001 ms of `d` at 60 fps is 60.06, which rounds to 60.
    assert_eq!(expected, Some(240));
    assert_eq!(frames, 240);
    let streams = read_output_streams(&tools.1, &output);
    assert_eq!((streams.width, streams.height), (1920, 1080), "{streams:?}");
    assert_eq!(streams.frame_rate, "60/1", "{streams:?}");
    assert_eq!(streams.frames, 240, "{streams:?}");
    assert_eq!(streams.sample_rate, Some(48_000), "{streams:?}");
    assert_eq!(streams.channels, Some(2), "{streams:?}");
    let audio = streams.audio_seconds.expect("the export writes audio");
    assert!(
        (audio - streams.video_seconds).abs() <= 1.0 / 60.0,
        "{streams:?}"
    );
    // The rotated piece, from 1 s to 2 s of the output, is fitted, not stretched: 608 pixels
    // wide at x = 656, with black bars beside it. The column at x = 100 lies in the bar, so
    // its luma is black on every row; a stretched picture would put the test pattern there.
    let column = crate::procutil::command_without_console(&tools.0)
        .args(["-v", "error", "-ss", "1.5", "-i"])
        .arg(&output)
        .args([
            "-frames:v",
            "1",
            "-vf",
            "crop=1:1080:100:0,format=gray",
            "-f",
            "rawvideo",
            "-",
        ])
        .output()
        .unwrap();
    assert!(column.status.success());
    assert_eq!(column.stdout.len(), 1080);
    assert!(
        column.stdout.iter().all(|luma| *luma <= 32),
        "the pillarbox is not black: {:?}",
        column.stdout.iter().max()
    );
}

#[test]
fn each_real_flv_source_of_an_export_reads_its_slices_through_its_own_head() {
    // ADR 055: each FLV source has its own head in the work directory, so a second FLV source
    // no longer falls back to the input seek. Both are 10 s long with a keyframe each second.
    // Each piece starts more than `SEEK_MARGIN_SECONDS` in, so its seek lands on a keyframe
    // after the first frame, and each input opens a later slice that the check decodes.
    let Some(tools) = real_tools() else {
        return;
    };
    let (ffmpeg, ffprobe) = &tools;
    let directory = TestDirectory::new();
    let first = directory.path.join("first.flv");
    let second = directory.path.join("second.flv");
    write_real_flv_of(ffmpeg, &first, "160x90", 48_000, 10);
    write_real_flv_of(ffmpeg, &second, "160x90", 44_100, 10);
    let at = |source: &Path, millis: i64| {
        let tb = ffmpeg::probe_media(ffprobe, source)
            .unwrap()
            .video_time_base;
        let ticks = Rational::new(millis, 1000)
            .and_then(|seconds| seconds.div(tb))
            .unwrap();
        assert_eq!(ticks.den(), 1, "{millis} ms is a whole number of ticks");
        Pts::new(ticks.num())
    };
    let piece = |id: &str, source: &Path, from: i64, to: i64| ExportPieceWire {
        source_id: id.to_owned(),
        in_pts: at(source, from),
        out_pts: at(source, to),
    };
    let request = ExportRequestWire {
        sources: vec![
            ExportSourceWire {
                id: "first".to_owned(),
                path: first.to_string_lossy().into_owned(),
                expected_revision: None,
                audio_stream: None,
                audio_only: false,
            },
            ExportSourceWire {
                id: "second".to_owned(),
                path: second.to_string_lossy().into_owned(),
                expected_revision: None,
                audio_stream: None,
                audio_only: false,
            },
        ],
        pieces: vec![
            piece("first", &first, 7_500, 8_000),
            piece("second", &second, 6_500, 7_000),
            piece("first", &first, 8_200, 8_600),
        ],
        segment_count: 1,
        output_path: directory
            .path
            .join("two.mp4")
            .to_string_lossy()
            .into_owned(),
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
            app_data_directory: &directory.path.join("app"),
            cache_directory: &directory.path.join("cache"),
            cancel: &AtomicBool::new(false),
            preview_windows: &PreviewWindows::default(),
            stage: &PreparationStageCell::default(),
            graph_file: &probe_graph_file_option,
            front_graph: &probe_front_graphs,
            fault: &has_fault,
        },
        |_| {
            Ok(FfmpegPaths {
                ffmpeg: ffmpeg.clone(),
                ffprobe: ffprobe.clone(),
                origin: ExecutableOrigin::Path,
            })
        },
        ffmpeg::probe_media_until_canceled,
        ffmpeg::probe_first_audio_packet,
        ffmpeg::probe_audio_sample_rate_at,
        ffmpeg::probe_audio_gaps,
    )
    .unwrap();
    // Under the rule of ADR 053, the second source would have used this seek with `-ss`.
    assert!(prepared.plan.segments[1].seek_seconds.is_some());
    for (index, name, path) in [(0, "h0.flv", &first), (1, "h1.flv", &second)] {
        let input = prepared.plan.sources[index]
            .flv_input
            .as_ref()
            .unwrap_or_else(|| panic!("source {index} keeps its FLV input"));
        assert!(input.head_names().iter().all(|head| *head == name));
        assert!(prepared.work.file_path(name).is_file(), "{name}");
        for command in [Some(&prepared.arguments), prepared.audio_arguments.as_ref()] {
            let command = command.expect("an export with video and audio has two processes");
            let slices: Vec<&String> = command
                .iter()
                .filter(|argument| argument.starts_with(&format!("concat:{name}|subfile,")))
                .collect();
            assert!(!slices.is_empty(), "{name} in {command:?}");
            for slice in slices {
                // A later slice of this very source, not the start of the file.
                assert!(
                    slice.ends_with(&format!(":{}", path.to_string_lossy())),
                    "{slice}"
                );
                let start = slice
                    .split(",start,")
                    .nth(1)
                    .and_then(|rest| rest.split(',').next())
                    .and_then(|start| start.parse::<u64>().ok())
                    .expect("the slice names its start");
                assert_ne!(start, input.first_frame_offset, "{slice}");
            }
        }
    }
    assert!(!prepared.arguments.iter().any(|argument| argument == "-ss"));
    drop(prepared);

    // The same request exports, and the frame count of the run matches the plan.
    let output = directory.path.join("two-run.mp4");
    let (expected, frames) = real_export_of_pieces(
        &tools,
        &directory,
        &[first.as_path(), second.as_path()],
        &[(0, 7_500, 8_000), (1, 6_500, 7_000), (0, 8_200, 8_600)],
        sample_preset("active"),
        ExportStreams::VideoAndAudio,
        &output,
    );
    assert_eq!(expected, Some(frames));
    assert_eq!(frames, 42);
}

#[test]
fn a_real_export_rounds_a_half_frame_of_a_slower_source_as_the_plan_counts_it() {
    // Three frames of 24 fps last 1/8 s, which is 7.5 frames at 60 fps. The plan rounds each
    // piece on its own, half away from zero, to 8, and the end of `fps` must agree, or the
    // run fails with `frameCountMismatch`. Two such pieces expect 16, and a single source of
    // 24 fps in a preset of 60 fps does the same.
    let Some(tools) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let film = directory.path.join("film.mp4");
    write_fixture(
        &tools.0,
        &film,
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=640x360:rate=24",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000",
            "-t",
            "2",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
        ],
    );
    let fast = directory.path.join("fast.mp4");
    write_fixture(
        &tools.0,
        &fast,
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=640x360:rate=60",
            "-t",
            "2",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
        ],
    );
    let output = directory.path.join("rounded.mp4");
    let (expected, frames) = real_export_of_pieces(
        &tools,
        &directory,
        &[&film, &fast],
        &[(0, 125, 250), (1, 0, 500), (0, 1_000, 1_125)],
        sample_preset("active"),
        ExportStreams::VideoAndAudio,
        &output,
    );
    assert_eq!(expected, Some(46));
    assert_eq!(frames, 46);
    let streams = read_output_streams(&tools.1, &output);
    assert_eq!(streams.frame_rate, "60/1", "{streams:?}");
    assert_eq!(streams.frames, 46, "{streams:?}");
    let audio = streams.audio_seconds.expect("the export writes audio");
    assert!(
        (audio - streams.video_seconds).abs() <= 1.0 / 60.0,
        "{streams:?}"
    );

    let mut preset = sample_preset("active");
    preset.frame_rate = FrameRateSetting::Rate(Rational::new(60, 1).unwrap());
    let single = directory.path.join("single.mp4");
    let (expected, frames) = real_export_of_pieces(
        &tools,
        &directory,
        &[&film],
        &[(0, 125, 250), (0, 1_000, 1_125)],
        preset,
        ExportStreams::VideoOnly,
        &single,
    );
    assert_eq!((expected, frames), (Some(16), 16));
}

/// The number of chapters that ffprobe reads in `path`. ffprobe writes `"chapters": []` for a
/// file without a chapter, so an answer without that array fails the test.
fn chapter_count(ffprobe: &Path, path: &Path) -> usize {
    let answer = crate::procutil::command_without_console(ffprobe)
        .args(["-v", "error", "-show_chapters", "-of", "json"])
        .arg(path)
        .output()
        .unwrap();
    assert!(answer.status.success(), "{path:?}");
    let value: serde_json::Value = serde_json::from_slice(&answer.stdout).unwrap();
    value["chapters"]
        .as_array()
        .unwrap_or_else(|| panic!("ffprobe gives no chapter array for {path:?}: {value}"))
        .len()
}

/// The start time in seconds of the one audio stream of `path`, as ffprobe reads it.
fn audio_start_seconds(ffprobe: &Path, path: &Path) -> f64 {
    let answer = crate::procutil::command_without_console(ffprobe)
        .args([
            "-v",
            "error",
            "-select_streams",
            "a",
            "-show_entries",
            "stream=start_time",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output()
        .unwrap();
    assert!(answer.status.success(), "{path:?}");
    let text = String::from_utf8(answer.stdout).unwrap();
    text.trim()
        .parse()
        .unwrap_or_else(|_| panic!("no audio start time in {path:?}: {text:?}"))
}

#[test]
fn a_real_export_of_a_source_with_chapters_writes_no_chapter() {
    // ADR 068. Without `-map_chapters -1`, ffmpeg copied the chapters of the source into the
    // output at their times in the source, and the movie header of an MP4 then had a wrong
    // duration. The source has two chapters, from 0 to 4 s and from 4 to 10 s. The encoder
    // exports two pieces of it into MP4 and into Matroska, and the copy of the audio writes
    // one piece through the pipe and into a file with no video.
    //
    // Without the chapter track, ffprobe reads a different `format.duration` of an `.m4a`. The
    // check of an export without video that copies its audio reads that duration and adds the
    // start of the audio stream (ADR 048). So the audio of the source starts after zero, and
    // the copy into the `.m4a` runs that check, through `real_copy_in`, with a positive start.
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let chapters = directory.path.join("chapters.txt");
    fs::write(
        &chapters,
        ";FFMETADATA1\n\
             [CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=4000\ntitle=One\n\
             [CHAPTER]\nTIMEBASE=1/1000\nSTART=4000\nEND=10000\ntitle=Two\n",
    )
    .unwrap();
    let source = directory.path.join("chapters.mp4");
    write_fixture(
        &ffmpeg,
        &source,
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=30",
            "-itsoffset",
            "0.1",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000",
            "-f",
            "ffmetadata",
            "-i",
            chapters.to_str().unwrap(),
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-map_chapters",
            "2",
            "-t",
            "10",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
        ],
    );
    assert_eq!(chapter_count(&ffprobe, &source), 2);
    // 0.1 s less the priming of AAC, 1024 samples.
    assert!(audio_start_seconds(&ffprobe, &source) > 0.0);

    let tools = (ffmpeg.clone(), ffprobe.clone());
    for (container, name) in [(Container::Mp4, "out.mp4"), (Container::Mkv, "out.mkv")] {
        let output = directory.path.join(name);
        let mut preset = sample_preset("active");
        preset.container = container;
        let (expected, frames) = real_export_of_pieces(
            &tools,
            &directory,
            &[&source],
            &[(0, 1_000, 2_000), (0, 5_000, 6_500)],
            preset,
            ExportStreams::VideoAndAudio,
            &output,
        );
        assert_eq!((expected, frames), (Some(75), 75), "{name}");
        assert_eq!(chapter_count(&ffprobe, &output), 0, "{name}");
    }

    for (streams, name) in [
        (ExportStreams::VideoAndAudio, "copy.mp4"),
        (ExportStreams::AudioOnly, "copy.m4a"),
    ] {
        let output = directory.path.join(name);
        let (codec, _) = real_copy_in(
            &ffmpeg,
            &ffprobe,
            &directory,
            &source,
            streams,
            &output,
            Container::Mp4,
        );
        // `real_copy_in` runs the export with its check of the output, and a refused check
        // fails it.
        assert_eq!(codec, "aac", "{name}");
        assert_eq!(chapter_count(&ffprobe, &output), 0, "{name}");
    }
    // The check of the `.m4a` added a positive start of its audio.
    let m4a = directory.path.join("copy.m4a");
    assert!(audio_start_seconds(&ffprobe, &m4a) > 0.0);
}

/// Prepare the export of `request` and run its command at the debug log level. Return the log.
fn debug_log_of_export(
    ffmpeg_path: &Path,
    ffprobe: &Path,
    directory: &TestDirectory,
    request: &ExportRequestWire,
) -> String {
    let prepared = prepare_export_with(
        PrepareRequest {
            request,
            app_data_directory: &directory.path.join("app"),
            cache_directory: &directory.path.join("cache"),
            cancel: &AtomicBool::new(false),
            preview_windows: &PreviewWindows::default(),
            stage: &PreparationStageCell::default(),
            // The real option probe of ADR 055, on the real `ffmpeg`.
            graph_file: &probe_graph_file_option,
            front_graph: &probe_front_graphs,
            fault: &has_fault,
        },
        |_| {
            Ok(FfmpegPaths {
                ffmpeg: ffmpeg_path.to_path_buf(),
                ffprobe: ffprobe.to_path_buf(),
                origin: ExecutableOrigin::Path,
            })
        },
        ffmpeg::probe_media_until_canceled,
        ffmpeg::probe_first_audio_packet,
        ffmpeg::probe_audio_sample_rate_at,
        ffmpeg::probe_audio_gaps,
    )
    .unwrap();
    let mut arguments = prepared.arguments.clone();
    let level = arguments.iter().position(|a| a == "-loglevel").unwrap() + 1;
    arguments[level] = "debug".to_owned();
    // The command names its graph file by its name alone, so it runs in the work directory.
    let answer = crate::procutil::command_without_console(ffmpeg_path)
        .args(&arguments)
        .current_dir(prepared.work.path())
        .output()
        .unwrap();
    assert!(answer.status.success());
    String::from_utf8_lossy(&answer.stderr).into_owned()
}

#[test]
fn a_real_export_converts_a_4_2_2_source_with_the_lanczos_scaler() {
    // The `format` of the graph converts 4:2:2 to 4:2:0 with a scaler that ffmpeg inserts by
    // itself. Without the scaler flags of the graph, that scaler is bicubic: ffmpeg 9.0.2 logs
    // `auto_scale_0` with `flags:0x00000004`. The command of the export runs here at the debug
    // log level, and every scaler that ffmpeg inserts must use the flags of the graph.
    let Some((ffmpeg_path, ffprobe)) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let source = directory.path.join("422.mp4");
    write_fixture(
        &ffmpeg_path,
        &source,
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x240:rate=25",
            "-t",
            "1",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv422p",
        ],
    );
    let probe = ffmpeg::probe_media(&ffprobe, &source).unwrap();
    let end = Rational::new(1, 2)
        .and_then(|seconds| seconds.div(probe.video_time_base))
        .unwrap();
    let request = ExportRequestWire {
        sources: vec![ExportSourceWire {
            id: "source".to_owned(),
            path: source.to_string_lossy().into_owned(),
            expected_revision: None,
            audio_stream: None,
            audio_only: false,
        }],
        pieces: vec![piece("source", 0, end.num())],
        segment_count: 1,
        output_path: directory
            .path
            .join("420.mp4")
            .to_string_lossy()
            .into_owned(),
        preset: sample_preset("active"),
        streams: ExportStreams::VideoOnly,
        audio_mode: ExportAudioMode::Encode,
        new_batch: false,
        adjusted_audio_gain_tenths_db: None,
        create_only: false,
    };
    let log = debug_log_of_export(&ffmpeg_path, &ffprobe, &directory, &request);
    let scalers: Vec<&str> = log
        .lines()
        .filter(|line| line.contains("auto_scale") && line.contains("flags:"))
        .collect();
    assert!(!scalers.is_empty(), "the conversion inserts a scaler");
    // ffmpeg 9.0.2 writes the flags as a number here: 0x00042200 is `lanczos` (0x200),
    // `full_chroma_int` (0x2000) and `accurate_rnd` (0x40000). Another build can write their
    // names.
    for line in scalers {
        assert!(!line.contains("flags:0x00000004"), "{line}");
        assert!(
            line.contains("flags:0x00042200") || line.contains("lanczos"),
            "{line}"
        );
    }
}

#[test]
fn a_real_export_converts_the_matrix_of_a_source_in_front_of_fps() {
    // The two sources have one pixel format and two matrices, so ffmpeg 7.0 and later convert the
    // pictures of one of them. A converter behind `fps` converts each repeated picture, and all of
    // them wait in the graph: 580 MiB in place of 149 MiB for a gap of 40 s (ADR 100).
    let Some((ffmpeg_path, ffprobe)) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let paths = ["bt709", "smpte170m"].map(|matrix| {
        let path = directory.path.join(format!("{matrix}.mp4"));
        write_fixture(
            &ffmpeg_path,
            &path,
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x240:rate=25:duration=1,format=yuv420p",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-colorspace",
                matrix,
                "-color_range",
                "tv",
                "-video_track_timescale",
                "90000",
            ],
        );
        path
    });
    let mut request = request_of(
        &[("first", &paths[0]), ("second", &paths[1])],
        &[("first", 0, 45_000), ("second", 0, 45_000)],
    );
    request.streams = ExportStreams::VideoOnly;
    let log = debug_log_of_export(&ffmpeg_path, &ffprobe, &directory, &request);
    let inserted: Vec<&str> = log
        .lines()
        .filter(|line| line.contains("auto-inserting filter 'auto_scale"))
        .collect();
    for line in &inserted {
        // `format` and `fps` follow `setpts` in the chain of a segment.
        assert!(
            line.contains("between the filter 'Parsed_setpts_")
                || line.contains("and the filter 'Parsed_fps_"),
            "{line}"
        );
    }
    // An older ffmpeg inserts no converter here. A newer one must not log it in other words.
    assert!(!inserted.is_empty() || !log.contains("auto_scale"));
}
