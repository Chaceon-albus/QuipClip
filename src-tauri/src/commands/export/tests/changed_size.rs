//! Whole exports with the installed FFmpeg from sources whose picture size changes (ADR 101).
//!
//! Each picture of a source has three fields, whose lumas together tell its number
//! ([`luma_of_field`]). Each second of a source has a tone of 50 ms, and the time of the tone in that
//! second tells its number ([`tone_time`]). So an export shows whether each picture and each part of
//! the sound is at its place, also when two pieces changed places.

use super::changed_audio::{flac, Sound};
use super::old_ffmpeg::{libavcodec_of, run_for_a_minute};
use super::pictures::{can_keep_a_size, read_pictures, PictureReadRequest};
use super::*;
use crate::ffmpeg::export::SourceFit;
use crate::ffmpeg::pictures::{PictureFormat, PictureRun};
use crate::flv::tag::parameter_sets;

/// The pictures in one second of each source.
pub(super) const RATE: u32 = 25;

/// The sample rate of each source. Four seconds of it are a full number of AAC frames, so the
/// audio of a part ends where the next part starts.
const SAMPLE_RATE: u32 = 32_000;

/// One part of a source: its size, and its start and its end in seconds of the source. Its length
/// is a multiple of 4 s.
#[derive(Debug, Clone, Copy)]
pub(in crate::commands) struct Part {
    width: u32,
    height: u32,
    from: u32,
    to: u32,
    /// The quality of the encoder. Its number is in the picture parameter set.
    pub(in crate::commands) crf: u32,
    /// The colors that the sequence parameter set names, as options of the filter `h264_metadata`.
    pub(in crate::commands) colors: &'static str,
    pub(super) pixel_format: &'static str,
    /// More parameters of x264.
    pub(in crate::commands) x264: &'static str,
    /// A filter behind the picture.
    filter: &'static str,
}

pub(in crate::commands) const fn part(width: u32, height: u32, from: u32, to: u32) -> Part {
    Part {
        width,
        height,
        from,
        to,
        crf: 15,
        colors: "",
        pixel_format: "yuv420p",
        x264: "",
        filter: "null",
    }
}

/// Two parts at 16:9, and one at 4:3 that is long enough for a piece whose input seek lies in it.
const PARTS: [Part; 3] = [
    part(160, 90, 1, 5),
    part(320, 180, 5, 9),
    part(160, 120, 9, 21),
];

/// The luma of a field of the picture `number`. The upper half of a picture has the field 0 on the
/// left and the field 1 on the right, and the lower half has the field 2. Each field is one digit of
/// the number to the base of 15.
pub(in crate::commands) fn luma_of_field(number: u32, field: u32) -> u32 {
    40 + 10 * (number / 15_u32.pow(field) % 15)
}

/// The start of the tone of the second `second` of a source, in milliseconds of that second.
fn tone_time(second: i64) -> i64 {
    300 + 20 * second
}

/// How the parts come into one file.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::commands) enum File {
    /// The bytes of one MPEG-TS for each part.
    Ts,
    /// The tags of one FLV for each part, each with its own configurations.
    Flv,
    /// FFmpeg copies the packets of [`File::Ts`] into another container, which keeps the parameter
    /// sets in the packets.
    CopiedTo(&'static str),
    /// The concat demuxer of FFmpeg joins one FLV for each part, and it copies the packets.
    Joined,
}

/// Write `parts` to one file in `directory`.
pub(in crate::commands) fn write_source(
    ffmpeg: &Path,
    directory: &Path,
    parts: &[Part],
    file: File,
) -> PathBuf {
    let format = match file {
        File::Flv | File::Joined => "flv",
        File::Ts | File::CopiedTo(_) => "mpegts",
    };
    let owns: Vec<PathBuf> = (0..parts.len())
        .map(|index| directory.join(format!("part-{index}.{format}")))
        .collect();
    std::thread::scope(|scope| {
        for (part, own) in parts.iter().zip(&owns) {
            scope.spawn(|| write_part(ffmpeg, part, format, own));
        }
    });
    if file == File::Joined {
        return joined_by_ffmpeg(ffmpeg, directory, parts, &owns);
    }
    let owns = owns.iter().map(|own| fs::read(own).unwrap());
    let joined = match file {
        File::Flv => joined_flv(owns),
        _ => owns.flatten().collect(),
    };
    let path = directory.join(format!("source.{format}"));
    fs::write(&path, joined).unwrap();
    let File::CopiedTo(extension) = file else {
        return path;
    };
    let copy = directory.join(format!("copy.{extension}"));
    let status = crate::procutil::command_without_console(ffmpeg)
        .args(["-nostdin", "-v", "error", "-y", "-copyts", "-i"])
        .arg(&path)
        .args(["-map", "0", "-c", "copy"])
        .arg(&copy)
        .status()
        .unwrap();
    assert!(status.success());
    copy
}

fn joined_by_ffmpeg(ffmpeg: &Path, directory: &Path, parts: &[Part], owns: &[PathBuf]) -> PathBuf {
    let list = directory.join("parts.txt");
    let entries = parts.iter().zip(owns).map(|(part, own)| {
        let name = own.file_name().unwrap().to_str().unwrap();
        format!(
            "file '{name}'\ninpoint {}\nduration {}\n",
            part.from,
            part.to - part.from
        )
    });
    fs::write(&list, entries.collect::<String>()).unwrap();
    let path = directory.join("source.flv");
    let status = crate::procutil::command_without_console(ffmpeg)
        .args(["-nostdin", "-v", "error", "-y", "-f", "concat", "-i"])
        .arg(&list)
        .args([
            "-c",
            "copy",
            "-output_ts_offset",
            &parts[0].from.to_string(),
        ])
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    path
}

fn write_part(ffmpeg: &Path, part: &Part, format: &str, path: &Path) {
    let picture = format!(
        "color=gray:s={}x{}:r={RATE},format=yuv420p,\
         geq=lum='40+10*mod(floor((N+{})/pow(15,if(lt(Y,H/2),gte(X,W/2),2))),15)':cb=128:cr=128,{}",
        part.width,
        part.height,
        part.from * RATE,
        part.filter
    );
    // The encoder puts one frame in front of the audio, so the sound starts one frame late.
    let delay = 1_024.0 / f64::from(SAMPLE_RATE);
    let tone = format!(
        "aevalsrc='0.5*sin(2000*PI*t)*between(mod(t+{delay},1)-0.02*floor(t+{delay}+{}),0.3,0.35)'\
         :s={SAMPLE_RATE}:d={}",
        part.from,
        f64::from(part.to - part.from) - delay
    );
    let colors = match part.colors {
        "" => "null".to_owned(),
        colors => format!("h264_metadata={colors}"),
    };
    let status = crate::procutil::command_without_console(ffmpeg)
        .args(["-nostdin", "-v", "error", "-y"])
        .args(["-f", "lavfi", "-t", &(part.to - part.from).to_string()])
        .args(["-i", &picture, "-itsoffset", &delay.to_string()])
        .args(["-f", "lavfi", "-i", &tone])
        .args(["-c:v", "libx264", "-preset", "ultrafast"])
        .args(["-pix_fmt", part.pixel_format])
        .args(["-x264-params", part.x264])
        .args(["-crf", &part.crf.to_string(), "-bsf:v", &colors])
        .args(["-g", &RATE.to_string(), "-c:a", "aac"])
        .args(["-output_ts_offset", &part.from.to_string()])
        .args(["-muxdelay", "0", "-muxpreload", "0", "-f", format])
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
}

/// What an export wrote.
pub(in crate::commands) struct Output {
    /// The canvas, and the luma of each picture.
    pub(in crate::commands) width: usize,
    pub(in crate::commands) height: usize,
    pictures: Vec<Vec<u8>>,
    tones: Vec<f64>,
}

/// Check the times in `path`, which must have `length` milliseconds: a picture in each `1 / RATE`
/// seconds, and a sound with no gap, both from 0 to the end. [`Output`] has the pictures and the samples
/// without their times, so only then the place of each one gives its time. One FLAC encoder writes the
/// sound of these exports, so each frame of the sound has the rate that the stream names.
fn check_times(ffprobe: &Path, path: &Path, length: i64) {
    // FFmpeg 4.4 has only the second name for a duration.
    let times = "best_effort_timestamp_time,duration_time,pkt_duration_time";
    let fields = format!("stream=sample_rate:frame=nb_samples,{times}");
    for (stream, rate) in [("v:0", RATE), ("a:0", SAMPLE_RATE)] {
        let rate = i64::from(rate);
        let answer = crate::procutil::command_without_console(ffprobe)
            .args(["-v", "error", "-select_streams", stream])
            .args(["-show_entries", &fields, "-of", "json"])
            .arg(path)
            .output()
            .unwrap();
        let answer: serde_json::Value = serde_json::from_slice(&answer.stdout).unwrap();
        // Only the sound has this rate, and the number of its samples gives its times.
        let found = answer["streams"][0]["sample_rate"].as_str();
        let wanted = (stream == "a:0").then(|| rate.to_string());
        assert_eq!(found, wanted.as_deref(), "{stream}: the sample rate");
        let mut in_front = 0;
        for frame in answer["frames"].as_array().unwrap() {
            let milliseconds = |field: &str| {
                let seconds: f64 = frame[field].as_str()?.parse().unwrap();
                Some((seconds * 1_000.0).round() as i64)
            };
            // Matroska rounds each time to whole milliseconds.
            let wanted = (in_front * 1_000 + rate / 2) / rate;
            let time = milliseconds("best_effort_timestamp_time");
            assert_eq!(time, Some(wanted), "{stream}: frame at {in_front}");
            // Only a frame of the sound has samples.
            if let Some(samples) = frame["nb_samples"].as_i64() {
                in_front += samples;
                continue;
            }
            let duration = milliseconds("duration_time");
            let duration = duration.or_else(|| milliseconds("pkt_duration_time"));
            assert_eq!(duration, Some(1_000 / rate), "{stream}: at {in_front}");
            in_front += 1;
        }
        assert_eq!(in_front * 1_000, length * rate, "{stream}: the length");
    }
}

impl Output {
    /// Read `path`, which must have `length` milliseconds.
    pub(super) fn of(tools: &(PathBuf, PathBuf), path: &Path, length: i64) -> Self {
        check_times(&tools.1, path, length);
        let probe = ffmpeg::probe_media(&tools.1, path).unwrap();
        let (width, height) = (probe.width as usize, probe.height as usize);
        let answer = crate::procutil::command_without_console(&tools.0)
            .args(["-nostdin", "-v", "error", "-i"])
            .arg(path)
            .args(["-map", "0:v", "-vf", "extractplanes=y"])
            .args(["-f", "rawvideo", "-"])
            .output()
            .unwrap();
        assert!(answer.status.success());
        let pictures = answer.stdout.chunks(width * height);
        Self {
            width,
            height,
            pictures: pictures.map(<[u8]>::to_vec).collect(),
            tones: Sound::of(tools, path).tones(),
        }
    }
}

/// Prepare an export of `pieces`, in milliseconds of the source, to `output`, with the resolution of
/// the source.
fn prepared(
    tools: &(PathBuf, PathBuf),
    directory: &TestDirectory,
    source: &Path,
    pieces: &[(i64, i64)],
    output: &Path,
) -> PreparedExport {
    let request = request_for(tools, source, pieces, output);
    let stage = PreparationStageCell::default();
    real_preparation(tools, directory, &request, &stage)
}

/// The request of [`prepared`].
pub(super) fn request_for(
    tools: &(PathBuf, PathBuf),
    source: &Path,
    pieces: &[(i64, i64)],
    output: &Path,
) -> ExportRequestWire {
    let pieces: Vec<_> = pieces.iter().map(|&(from, to)| (0, from, to)).collect();
    real_request(
        &tools.1,
        &[source],
        &pieces,
        flac(None, AudioChannels::Source),
        ExportStreams::VideoAndAudio,
        output,
    )
}

/// Export `pieces` ([`prepared`]). The run itself fails when the count of pictures is not the one of
/// the plan.
pub(in crate::commands) fn export(
    tools: &(PathBuf, PathBuf),
    directory: &TestDirectory,
    source: &Path,
    pieces: &[(i64, i64)],
) -> (Option<SourceFit>, Output) {
    try_export(tools, directory, source, pieces).unwrap()
}

/// [`export`] with the failure of the run.
fn try_export(
    tools: &(PathBuf, PathBuf),
    directory: &TestDirectory,
    source: &Path,
    pieces: &[(i64, i64)],
) -> Result<(Option<SourceFit>, Output), ExportCommandError> {
    let output = directory.path.join(format!("{}.mkv", next_run_id()));
    let prepared = prepared(tools, directory, source, pieces, &output);
    let fit = prepared.plan.sources[0].fit.clone();
    let registry = Arc::new(ExportRegistry::default());
    let slot = registry.begin("42-7").unwrap();
    run_export_with(
        &slot,
        prepared,
        "42-7",
        |_event| {},
        |request, on_progress| run_export_process(request, on_progress),
        ffmpeg::probe_output_audio,
    )?;
    let length = pieces.iter().map(|(from, to)| to - from).sum();
    Ok((fit, Output::of(tools, &output, length)))
}

/// Check that `output` holds `pieces` of a source of `parts` on a canvas of `canvas`: the pictures
/// in their order, each fitted with black bars, and the tones at their places.
pub(super) fn check(
    name: &str,
    output: &Output,
    parts: &[Part],
    pieces: &[(i64, i64)],
    canvas: (u32, u32),
) {
    let (width, height) = (canvas.0 as usize, canvas.1 as usize);
    assert_eq!((output.width, output.height), (width, height), "{name}");
    let numbers: Vec<u32> = pieces
        .iter()
        .flat_map(|&(from, to)| from / 40..to / 40)
        .map(|number| u32::try_from(number).unwrap())
        .collect();
    assert_eq!(output.pictures.len(), numbers.len(), "{name}");
    for (index, (picture, number)) in output.pictures.iter().zip(numbers).enumerate() {
        let part = parts
            .iter()
            .find(|part| (part.from * RATE..part.to * RATE).contains(&number))
            .unwrap();
        // The picture fills the height or the width of the canvas.
        let (own_width, own_height) = (part.width as usize, part.height as usize);
        let fitted_width = (own_width * height / own_height).min(width);
        let fitted_height = (own_height * width / own_width).min(height);
        let (left, top) = ((width - fitted_width) / 2, (height - fitted_height) / 2);
        // The scaler can mix the columns beside an edge.
        let is_picture = |x: usize, y: usize| {
            let inside = |at: usize, start: usize, length: usize| {
                (at + 2 >= start && at < start + length + 2)
                    .then_some(at >= start + 2 && at + 2 < start + length)
            };
            match (inside(x, left, fitted_width), inside(y, top, fitted_height)) {
                (Some(true), Some(true)) => Some(true),
                (None, _) | (_, None) => Some(false),
                _ => None,
            }
        };
        let (middle_x, middle_y) = (left + fitted_width / 2, top + fitted_height / 2);
        for y in (0..height).step_by(3) {
            for x in (0..width).step_by(3) {
                let luma = i32::from(picture[y * width + x]);
                let field = if y < middle_y {
                    u32::from(x >= middle_x)
                } else {
                    2
                };
                let beside = y.abs_diff(middle_y) <= 6 || (field < 2 && x.abs_diff(middle_x) <= 6);
                let wanted = match is_picture(x, y) {
                    // The scaler also mixes the rows and the columns beside the limit of a field.
                    Some(true) if beside => continue,
                    Some(true) => i32::try_from(luma_of_field(number, field)).unwrap(),
                    Some(false) => 16,
                    None => continue,
                };
                assert!(
                    (luma - wanted).abs() <= 5,
                    "{name}: picture {index} at {x},{y}: {luma}, not {wanted}"
                );
            }
        }
    }
    let mut tones = Vec::new();
    let mut in_front = 0;
    for &(from, to) in pieces {
        for second in from.div_euclid(1_000)..=to.div_euclid(1_000) {
            let at = second * 1_000 + tone_time(second);
            if (from..to).contains(&at) {
                tones.push((in_front + at - from) as f64 / 1_000.0);
            }
        }
        in_front += to - from;
    }
    assert_eq!(
        output.tones.len(),
        tones.len(),
        "{name}: {:?}",
        output.tones
    );
    for (found, wanted) in output.tones.iter().zip(&tones) {
        assert!(
            (found - wanted).abs() < 0.01,
            "{name}: {found}, not {wanted}"
        );
    }
}

/// Export each combination of pieces on the two sides of the changes in a `file` of [`PARTS`].
fn check_each_combination(file: File) {
    let Some(tools) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let source = write_source(&tools.0, &directory.path, &PARTS, file);
    for (name, pieces, canvas) in [
        (
            "one piece across both changes",
            &[(2_000, 12_000)][..],
            (320, 180),
        ),
        (
            "a piece in each part, out of order",
            &[(17_000, 18_000), (2_000, 4_000), (6_000, 8_000)],
            (320, 180),
        ),
        (
            "a piece across each change",
            &[(3_000, 6_000), (8_000, 10_000)],
            (320, 180),
        ),
        ("the small part alone", &[(2_000, 4_000)], (160, 90)),
        (
            "the last part alone, behind both changes",
            &[(17_000, 18_000)],
            (160, 120),
        ),
        (
            "the first and the last part",
            &[(2_000, 3_000), (17_000, 18_000)],
            (160, 120),
        ),
    ] {
        let name = format!("{file:?}, {name}");
        let (fit, output) = export(&tools, &directory, &source, pieces);
        assert!(matches!(fit, Some(SourceFit::EachPicture(_))), "{name}");
        check(&name, &output, &PARTS, pieces, canvas);
    }
}

#[test]
fn an_mpegts_whose_size_changes_exports_each_combination_of_pieces() {
    check_each_combination(File::Ts);
}

#[test]
fn an_flv_whose_size_changes_exports_each_combination_of_pieces() {
    check_each_combination(File::Flv);
}

#[test]
fn a_matroska_file_with_a_size_change_in_its_packets_exports_each_combination_of_pieces() {
    check_each_combination(File::CopiedTo("mkv"));
}

#[test]
fn an_mp4_with_a_size_change_in_its_packets_exports_each_combination_of_pieces() {
    check_each_combination(File::CopiedTo("mp4"));
}

#[test]
fn an_flv_with_a_size_change_in_its_packets_exports_each_combination_of_pieces() {
    check_each_combination(File::CopiedTo("flv"));
}

#[test]
fn a_piece_beside_a_gap_with_a_change_behind_it_exports_right() {
    // The decoder reads the first picture behind the Out point, and it has another size. The piece
    // itself holds the small part alone, so the canvas has the size of that part. `fps` fills the
    // gap, and the chain cuts the piece at its count (ADR 100).
    let Some(tools) = real_tools() else {
        return;
    };
    let parts = [part(160, 90, 1, 5), part(320, 180, 29, 33)];
    for file in [File::Ts, File::Flv, File::CopiedTo("mkv")] {
        let directory = TestDirectory::new();
        let source = write_source(&tools.0, &directory.path, &parts, file);
        for (piece, changes, canvas) in [
            ((2_000, 5_000), true, (160, 90)),
            ((30_000, 31_000), true, (320, 180)),
            // Here the decoder reads another picture of the small part behind the Out point. The
            // read of an FLV goes to the first keyframe behind its margin, so it finds the change.
            ((2_000, 3_000), file == File::Flv, (160, 90)),
        ] {
            let name = format!("{file:?} {piece:?}");
            let (fit, output) = export(&tools, &directory, &source, &[piece]);
            let found = matches!(fit, Some(SourceFit::EachPicture(_)));
            assert_eq!(found, changes, "{name}: {fit:?}");
            check(&name, &output, &parts, &[piece], canvas);
        }
        let pieces = [(2_000, 5_000), (30_000, 32_000)];
        let (_, output) = export(&tools, &directory, &source, &pieces);
        let name = format!("{file:?}, a piece on each side of the gap");
        check(&name, &output, &parts, &pieces, (320, 180));
    }
}

/// Put 2 MB of script tags into the FLV `path`, in front of its first tag at `time` milliseconds or
/// later. No reader takes something from them.
fn put_script_tags_at(path: &Path, time: u32) {
    const SIZE: u32 = 50_000;
    let bytes = fs::read(path).unwrap();
    let mut at = 13;
    loop {
        let tag = &bytes[at..];
        if u32::from_be_bytes([tag[7], tag[4], tag[5], tag[6]]) >= time {
            break;
        }
        at += 15 + u32::from_be_bytes([0, tag[1], tag[2], tag[3]]) as usize;
    }
    let (size, time) = (SIZE.to_be_bytes(), time.to_be_bytes());
    let mut script = vec![18, size[1], size[2], size[3]];
    script.extend([time[1], time[2], time[3], time[0], 0, 0, 0]);
    script.resize(11 + SIZE as usize, 0);
    script.extend((SIZE + 11).to_be_bytes());
    fs::write(
        path,
        [&bytes[..at], &script.repeat(40), &bytes[at..]].concat(),
    )
    .unwrap();
}

#[test]
fn an_flv_whose_changes_the_search_for_the_slices_misses_exports_right() {
    let Some(tools) = real_tools() else {
        return;
    };
    for (parts, pieces, canvas) in [
        // The last pictures have more rows of blocks than the first ones, and they decode with no
        // error through the head of the first ones.
        (
            &[part(160, 90, 1, 9), part(160, 120, 9, 37)][..],
            [(2_000, 12_000), (29_000, 31_000)],
            (160, 120),
        ),
        // Both pieces have the first size, and the slice of the second one starts with the other one.
        (
            &[
                part(160, 90, 1, 9),
                part(160, 120, 9, 25),
                part(160, 90, 25, 37),
            ],
            [(2_000, 4_000), (25_800, 27_800)],
            (160, 90),
        ),
    ] {
        let directory = TestDirectory::new();
        let source = write_source(&tools.0, &directory.path, parts, File::Flv);
        // With these bytes, the search for the second slice does not find the changes in front of
        // them.
        put_script_tags_at(&source, 15_000);
        // The reader keeps what it found for the second export.
        for turn in ["first", "second"] {
            let name = format!("{turn} export of {parts:?}");
            let (fit, output) = export(&tools, &directory, &source, &pieces);
            assert!(matches!(fit, Some(SourceFit::EachPicture(_))), "{name}");
            check(&name, &output, parts, &pieces, canvas);
        }
    }
}

#[test]
fn an_flv_whose_decoder_can_keep_a_size_exports_as_before() {
    let Some(tools) = real_tools() else {
        return;
    };
    // The sizes are the same after a round up to 16 pixels. A decoder that starts with the lower one
    // keeps it.
    let (high, low) = ((160, 96), (160, 82));
    let there_and_back = |first: (u32, u32), other: (u32, u32)| {
        [
            part(first.0, first.1, 1, 9),
            part(other.0, other.1, 9, 25),
            part(first.0, first.1, 25, 37),
        ]
    };
    for (first, other) in [(high, low), (low, high)] {
        let directory = TestDirectory::new();
        let parts = there_and_back(first, other);
        let source = write_source(&tools.0, &directory.path, &parts, File::Flv);
        put_script_tags_at(&source, 15_000);
        // Both pieces have the first size, and the slice of the second one starts with the other one.
        let pieces = [(2_000, 4_000), (25_800, 27_800)];
        for turn in ["first", "second"] {
            let name = format!("{turn} export of {parts:?}");
            let (fit, output) = export(&tools, &directory, &source, &pieces);
            assert_eq!(fit, None, "{name}");
            check(&name, &output, &parts, &pieces, first);
        }
    }
}

#[test]
fn only_the_decoder_of_h264_can_keep_a_size() {
    let run = |(width, height): (u32, u32)| PictureRun {
        start: Pts::new(0),
        format: PictureFormat {
            width,
            height,
            sample_aspect_ratio: Rational::new(1, 1).unwrap(),
        },
    };
    for (codec, sizes, keeps) in [
        ("h264", &[(1920, 1080), (1920, 1088)][..], true),
        ("h264", &[(1920, 1080), (1280, 720)], false),
        ("h264", &[(1280, 720), (1280, 736)], false),
        ("h264", &[(1920, 1080), (1920, 1080)], false),
        // The size of the probe.
        ("h264", &[(638, 360)], true),
        ("h264", &[(640, 360)], false),
        ("hevc", &[(1920, 1080), (1920, 1088)], false),
    ] {
        let probe = MediaProbe {
            video_codec: codec.to_owned(),
            width: 640,
            height: 360,
            ..ts_probe()
        };
        let runs: Vec<_> = sizes.iter().map(|&size| run(size)).collect();
        assert_eq!(can_keep_a_size(&runs, &probe), keeps, "{codec} {sizes:?}");
    }
}

#[test]
fn an_flv_whose_decoder_can_keep_the_colors_exports_as_before() {
    let Some(tools) = real_tools() else {
        return;
    };
    // The values of a picture in BT.2020 with the PQ curve.
    const HDR: &str = "colour_primaries=9:transfer_characteristics=16:matrix_coefficients=9";
    const FULL_RANGE: &str = "video_full_range_flag=1";
    // A decoder of the whole file keeps the colors of the first part. One that starts behind it does not
    // have them, so the source gets no answer and exports as before.
    for (first, second, fits) in [
        (FULL_RANGE, "", false),
        (HDR, "", false),
        (HDR, "video_full_range_flag=0", false),
        ("", HDR, true),
    ] {
        let first = Part {
            colors: first,
            ..part(160, 90, 1, 9)
        };
        let behind = |part| Part {
            colors: second,
            ..part
        };
        let parts = [
            first,
            behind(part(160, 120, 9, 25)),
            behind(part(160, 90, 25, 37)),
        ];
        let directory = TestDirectory::new();
        let source = write_source(&tools.0, &directory.path, &parts, File::Flv);
        put_script_tags_at(&source, 15_000);
        for turn in ["first", "second"] {
            let name = format!("{turn} export of {parts:?}");
            let pieces = [(2_000, 4_000), (29_000, 31_000)];
            let (fit, mut output) = export(&tools, &directory, &source, &pieces);
            let expected = if fits { "each picture" } else { "none" };
            let found = match fit {
                Some(SourceFit::EachPicture(_)) => "each picture",
                None => "none",
                _ => "another one",
            };
            assert_eq!(found, expected, "{name}");
            // FFmpeg 4.4 and 6.1 convert the full range, and 7.1 and 9.1 keep it. The first picture
            // shows which of them this is, and it must be the same for both pieces.
            let wanted = luma_of_field(2 * RATE, 1);
            if u32::from(output.pictures[0][5 * output.width + 150]) > wanted + 3 {
                for luma in output.pictures.iter_mut().flatten() {
                    *luma = (luma.saturating_sub(16) as f32 * 255.0 / 219.0).round() as u8;
                }
            }
            check(&name, &output, &parts, &pieces, (160, 90));
        }
    }
}

#[cfg(unix)]
#[test]
fn a_failed_read_of_the_pictures_leaves_an_flv_as_before() {
    use std::os::unix::fs::PermissionsExt;

    let Some(tools) = real_tools() else {
        return;
    };
    let parts = [
        part(160, 90, 1, 9),
        part(160, 120, 9, 25),
        part(160, 90, 25, 37),
    ];
    let directory = TestDirectory::new();
    let source = write_source(&tools.0, &directory.path, &parts, File::Flv);
    put_script_tags_at(&source, 15_000);
    // Only the read of the pictures asks for the keyframes alone.
    let ffprobe = directory.path.join("ffprobe");
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in *-skip_frame*) exit 1;; esac\nexec '{}' \"$@\"\n",
        tools.1.display()
    );
    fs::write(&ffprobe, script).unwrap();
    fs::set_permissions(&ffprobe, fs::Permissions::from_mode(0o755)).unwrap();
    let tools = (tools.0, ffprobe);
    // The slice of the second piece starts with the other size, and its first head passes the check.
    let pieces = [(2_000, 4_000), (25_800, 27_800)];
    let (fit, output) = export(&tools, &directory, &source, &pieces);
    assert_eq!(fit, None);
    check("without a read", &output, &parts, &pieces, (160, 90));
}

#[test]
fn an_flv_that_ffmpeg_joined_exports_right() {
    let Some(tools) = real_tools() else {
        return;
    };
    let pieces = [(2_000, 12_000), (29_000, 31_000)];
    let low = part(160, 90, 9, 37);
    // Another size, and the same size with another picture parameter set.
    for (last, changes) in [
        (part(160, 120, 9, 37), true),
        (Part { crf: 40, ..low }, false),
    ] {
        let parts = [part(160, 90, 1, 9), last];
        let directory = TestDirectory::new();
        let source = write_source(&tools.0, &directory.path, &parts, File::Joined);
        put_script_tags_at(&source, 15_000);
        let (fit, output) = export(&tools, &directory, &source, &pieces);
        assert_eq!(fit.is_some(), changes, "{parts:?}");
        check("joined", &output, &parts, &pieces, (160, last.height));
    }
}

/// Move the parameter sets of each video configuration in the FLV `path`, without the first `kept`
/// ones, into the next keyframe. A decoder that starts behind that keyframe does not get them.
pub(in crate::commands) fn move_configurations_into_keyframes(path: &Path, mut kept: u32) {
    let bytes = fs::read(path).unwrap();
    let mut moved = bytes[..13].to_vec();
    let mut sets = Vec::new();
    let mut at = 13;
    while at < bytes.len() {
        let size = u32::from_be_bytes([0, bytes[at + 1], bytes[at + 2], bytes[at + 3]]) as usize;
        let tag = &bytes[at..at + 15 + size];
        at += tag.len();
        let (header, data) = (&tag[..11], &tag[11..11 + size]);
        let is_config = header[0] == 9 && data[..2] == [0x17, 0];
        if is_config && kept == 0 {
            let (_, units) = parameter_sets(data).unwrap();
            for unit in units {
                sets.extend((unit.len() as u32).to_be_bytes());
                sets.extend(unit);
            }
            continue;
        }
        kept -= u32::from(is_config);
        let mut data = data.to_vec();
        if header[0] == 9 && data[0] == 0x17 {
            data.splice(5..5, sets.drain(..));
        }
        let size = (data.len() as u32).to_be_bytes();
        moved.extend([header[0], size[1], size[2], size[3]]);
        moved.extend(&header[4..]);
        moved.extend(&data);
        moved.extend((data.len() as u32 + 11).to_be_bytes());
    }
    fs::write(path, moved).unwrap();
}

#[test]
fn an_flv_whose_heads_have_no_proof_exports_as_before() {
    let Some(tools) = real_tools() else {
        return;
    };
    let last = Part {
        crf: 40,
        ..part(320, 180, 21, 37)
    };
    let parts = [part(160, 90, 1, 9), part(320, 180, 9, 21), last];
    // Behind the first `kept` parts, only the first keyframe of a part has its parameter sets.
    for (kept, slices) in [(1, true), (2, false)] {
        let directory = TestDirectory::new();
        let source = write_source(&tools.0, &directory.path, &parts, File::Flv);
        move_configurations_into_keyframes(&source, kept);
        let output = directory.path.join("output.mkv");
        let plan = |pieces: &[(i64, i64)]| {
            let mut plan = prepared(&tools, &directory, &source, pieces, &output).plan;
            plan.sources.remove(0)
        };
        // The slice at the start of the file is right with its own head.
        let across = plan(&[(2_000, 12_000)]);
        assert!(
            matches!(across.fit, Some(SourceFit::EachPicture(_))),
            "{kept}"
        );
        // The last slice has no proof.
        let both = plan(&[(2_000, 12_000), (33_000, 35_000)]);
        assert_eq!(both.fit, None, "{kept}");
        // The slice of the last part has another size when a scan found its configuration.
        assert_eq!(both.flv_input.is_some(), slices, "{kept}");
    }
}

#[test]
fn a_source_that_goes_back_to_its_first_configuration_exports_right_with_each_state_of_the_reader()
{
    let Some(tools) = real_tools() else {
        return;
    };
    // The last part has the configuration of the first one. The part in front of it has the same size
    // and another picture parameter set.
    let parts = [
        part(160, 90, 1, 5),
        part(320, 180, 5, 9),
        Part {
            crf: 40,
            ..part(160, 90, 9, 21)
        },
        part(160, 90, 21, 37),
    ];
    let (first, last) = ((2_000, 6_000), (29_000, 31_000));
    for exports in [
        // The walk of the first slice ends in front of the last change.
        &[(&[first, last][..], (320, 180)); 2][..],
        &[(&[first][..], (320, 180)), (&[last][..], (160, 90))],
    ] {
        let directory = TestDirectory::new();
        let source = write_source(&tools.0, &directory.path, &parts, File::Flv);
        put_script_tags_at(&source, 22_000);
        for (index, (pieces, canvas)) in exports.iter().enumerate() {
            let (_, output) = export(&tools, &directory, &source, pieces);
            check(
                &format!("{index}: {pieces:?}"),
                &output,
                &parts,
                pieces,
                *canvas,
            );
        }
    }
}

#[test]
fn a_source_whose_parts_have_one_size_gets_no_fit() {
    let Some(tools) = real_tools() else {
        return;
    };
    let parts = [part(160, 90, 1, 5), part(160, 90, 5, 9)];
    let pieces = [(2_000, 4_000), (4_000, 8_000)];
    for file in [File::Ts, File::Flv, File::CopiedTo("mp4")] {
        let directory = TestDirectory::new();
        let source = write_source(&tools.0, &directory.path, &parts, file);
        let (fit, output) = export(&tools, &directory, &source, &pieces);
        assert_eq!(fit, None, "{file:?}");
        check(&format!("{file:?}"), &output, &parts, &pieces, (160, 90));
    }
}

/// The installed FFmpeg when its filter graph gets the width that a stream with a crop on the left shows.
/// That is so since version 7.1, whose libavcodec is 61.19.
fn tools_that_crop_on_the_left() -> Option<(PathBuf, PathBuf)> {
    let tools = real_tools()?;
    (libavcodec_of(&tools.0) >= [61, 19]).then_some(tools)
}

/// A parameter set can crop the pictures on the left. The export writes the columns that the stream shows,
/// and it scales nothing.
#[test]
fn a_source_with_a_crop_on_the_left_exports_the_columns_that_it_shows() {
    let Some(tools) = tools_that_crop_on_the_left() else {
        return;
    };
    let pieces = [(2_000, 3_000), (19_000, 20_000)];
    for (file, crop, x264) in [
        (File::Ts, 2, "crop-rect=2,0,2,0"),
        (File::Ts, 18, "crop-rect=18,0,18,0"),
        (File::Ts, 8, "crop-rect=8,0,8,0"),
        (File::Flv, 8, "crop-rect=8,0,8,0"),
        (File::CopiedTo("mkv"), 8, "crop-rect=8,0,8,0"),
        (File::CopiedTo("mp4"), 8, "crop-rect=8,0,8,0"),
    ] {
        let name = format!("{file:?}, {crop} columns");
        let directory = TestDirectory::new();
        let coded = Part {
            x264,
            ..part(160 + 2 * crop, 90, 1, 21)
        };
        let source = write_source(&tools.0, &directory.path, &[coded], file);
        let (fit, output) = export(&tools, &directory, &source, &pieces);
        assert_eq!(fit, None, "{name}");
        let shown = [part(160, 90, 1, 21)];
        check(&name, &output, &shown, &pieces, (160, 90));
    }
}

/// The crop is on the left alone here, so columns at a wrong place would move the stripe.
#[test]
fn a_source_with_a_crop_on_the_left_alone_keeps_each_column_at_its_place() {
    let Some(tools) = tools_that_crop_on_the_left() else {
        return;
    };
    let directory = TestDirectory::new();
    let coded = Part {
        x264: "crop-rect=8,0,0,0",
        filter: "drawbox=x=48:w=4:c=white:t=fill",
        ..part(168, 90, 1, 5)
    };
    let source = write_source(&tools.0, &directory.path, &[coded], File::Ts);
    let (_, output) = export(&tools, &directory, &source, &[(2_000, 4_000)]);
    assert_eq!((output.width, output.height), (160, 90));
    for picture in &output.pictures {
        for row in picture.chunks(output.width) {
            // The other lumas are 180 at most.
            let stripe: Vec<_> = (0..output.width).filter(|&x| row[x] > 208).collect();
            assert_eq!(stripe, [40, 41, 42, 43]);
        }
    }
}

/// FFmpeg before 7.1 gives the graph more columns than the stream shows. The export must then know them,
/// because `concat` refuses pieces of two sizes. So this test runs with each version.
#[test]
fn a_source_with_a_crop_on_the_left_joins_one_of_the_size_that_it_shows() {
    let Some(tools) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let coded = Part {
        x264: "crop-rect=8,0,8,0",
        ..part(176, 90, 1, 5)
    };
    let sources = [("cropped", coded), ("plain", part(160, 90, 1, 5))].map(|(name, part)| {
        let own = directory.path.join(name);
        fs::create_dir(&own).unwrap();
        write_source(&tools.0, &own, &[part], File::Ts)
    });
    let output = directory.path.join("output.mkv");
    let request = real_request(
        &tools.1,
        &[&sources[0], &sources[1]],
        &[(0, 2_000, 3_000), (1, 2_000, 3_000)],
        flac(None, AudioChannels::Source),
        ExportStreams::VideoAndAudio,
        &output,
    );
    let stage = PreparationStageCell::default();
    let prepared = real_preparation(&tools, &directory, &request, &stage);
    assert_eq!(run_for_a_minute(prepared).unwrap(), 50);
    let width = ffmpeg::probe_media(&tools.1, &output).unwrap().width;
    if tools_that_crop_on_the_left().is_some() {
        assert_eq!(width, 160);
    }
}

/// The installed tools as programs that write their arguments to the file at the second path. This `ffmpeg`
/// says that its libavcodec is `libavcodec`.
#[cfg(unix)]
pub(in crate::commands) fn logged_tools(
    tools: &(PathBuf, PathBuf),
    directory: &Path,
    libavcodec: &str,
) -> ((PathBuf, PathBuf), PathBuf) {
    use std::os::unix::fs::PermissionsExt;

    let log = directory.join("commands.log");
    fs::write(&log, "").unwrap();
    let version = format!("printf 'ffmpeg version 9.1\\nlibavcodec {libavcodec}\\n'; exit 0");
    let write = |name: &str, real: &Path, first: &str| {
        let program = directory.join(name);
        let (log, real) = (log.display(), real.display());
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"{name} $*\" >> '{log}'\n{first}\nexec '{real}' \"$@\"\n"
        );
        fs::write(&program, script).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        program
    };
    let version = format!("case \"$*\" in -version) {version};; esac");
    let ffmpeg = write("ffmpeg", &tools.0, &version);
    ((ffmpeg, write("ffprobe", &tools.1, "")), log)
}

/// With an FFmpeg before 7.1, each command stays as it was before the flag `unaligned`.
#[cfg(unix)]
#[test]
fn the_version_of_ffmpeg_decides_whether_an_export_reads_the_shown_width() {
    let Some(tools) = real_tools() else {
        return;
    };
    let cropped = |width: u32, height: u32, from: u32| Part {
        x264: "crop-rect=8,0,8,0",
        ..part(width, height, from, 21)
    };
    let parts = [part(160, 90, 1, 5), cropped(336, 180, 5)];
    for (file, parts) in [
        (File::Ts, &[cropped(176, 90, 1)][..]),
        // The check of the slices, and the read through them.
        (File::Flv, &[cropped(176, 90, 1)]),
        (File::Flv, &parts),
    ] {
        for (libavcodec, shown) in [("60. 31.102", false), ("61. 19.101", true), ("?", false)] {
            let name = format!("{file:?}, {} parts, {libavcodec}", parts.len());
            let directory = TestDirectory::new();
            let source = write_source(&tools.0, &directory.path, parts, file);
            let (tools, log) = logged_tools(&tools, &directory.path, libavcodec);
            let output = directory.path.join("output.mkv");
            let pieces = [(4_000, 6_000), (19_000, 20_000)];
            let prepared = prepared(&tools, &directory, &source, &pieces, &output);
            let log = fs::read_to_string(log).unwrap();
            let count = |text: &str| log.lines().filter(|line| line.contains(text)).count();
            assert_eq!(count("ffmpeg -version"), 1, "{name}");
            assert_eq!(count("-flags unaligned") > 0, shown, "{name}");
            let planned = &prepared.plan.sources[0];
            if parts.len() == 1 {
                assert_eq!(planned.fit.is_none(), shown || file == File::Flv, "{name}");
                let has_slices = planned.flv_input.is_some();
                assert_eq!(has_slices, shown && file == File::Flv, "{name}");
            }
        }
    }
}

/// The question costs one process, so only a read that needs the answer asks it.
#[cfg(unix)]
#[test]
fn an_export_without_a_decode_of_h264_or_hevc_does_not_ask_for_the_version() {
    let Some(tools) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let (logged, log) = logged_tools(&tools, &directory.path, "61. 19.101");
    for (name, encoder) in [("one-set.mp4", "libx264"), ("mpeg2.ts", "mpeg2video")] {
        let source = directory.path.join(name);
        let status = crate::procutil::command_without_console(&tools.0)
            .args(["-nostdin", "-v", "error", "-f", "lavfi", "-i"])
            .args(["testsrc2=s=160x90:r=25:d=6", "-c:v", encoder])
            .args(["-pix_fmt", "yuv420p"])
            .arg(&source)
            .status()
            .unwrap();
        assert!(status.success());
        let output = directory.path.join("output.mkv");
        let request = real_request(
            &tools.1,
            &[&source],
            &[(0, 2_000, 4_000)],
            flac(None, AudioChannels::Source),
            ExportStreams::VideoOnly,
            &output,
        );
        let stage = PreparationStageCell::default();
        real_preparation(&logged, &directory, &request, &stage);
        let log = fs::read_to_string(&log).unwrap();
        assert!(log.contains(name), "{name}: {log}");
        assert!(!log.contains("ffmpeg -version"), "{name}: {log}");
    }
}

#[test]
fn a_part_with_a_crop_on_the_left_gives_the_canvas_the_size_that_it_shows() {
    let Some(tools) = tools_that_crop_on_the_left() else {
        return;
    };
    let coded = Part {
        x264: "crop-rect=8,0,8,0",
        ..part(336, 180, 5, 21)
    };
    let shown = [part(160, 90, 1, 5), part(320, 180, 5, 21)];
    let pieces = [(4_000, 6_000), (19_000, 20_000)];
    for file in [
        File::Ts,
        File::Flv,
        File::CopiedTo("mkv"),
        File::CopiedTo("mp4"),
    ] {
        let directory = TestDirectory::new();
        let source = write_source(&tools.0, &directory.path, &[shown[0], coded], file);
        let (_, output) = export(&tools, &directory, &source, &pieces);
        check(&format!("{file:?}"), &output, &shown, &pieces, (320, 180));
    }
}

/// The first check of a slice compares the size of its picture with the one of the probe.
#[test]
fn an_flv_with_a_crop_on_the_left_keeps_its_slices() {
    let Some(tools) = tools_that_crop_on_the_left() else {
        return;
    };
    let directory = TestDirectory::new();
    let coded = Part {
        x264: "crop-rect=8,0,8,0",
        ..part(176, 90, 1, 21)
    };
    let source = write_source(&tools.0, &directory.path, &[coded], File::Flv);
    let output = directory.path.join("output.mkv");
    let prepared = prepared(&tools, &directory, &source, &[(19_000, 20_000)], &output);
    let slices = prepared.plan.sources[0].flv_input.as_ref();
    assert_eq!(slices.map(|flv| flv.slices.len()), Some(1));
}

/// A graph that stays at a change can convert the pictures behind it through the pixel format or the
/// color range of the first picture.
#[test]
fn a_source_whose_colors_or_bit_depth_alone_change_gets_no_fit() {
    let Some(tools) = real_tools() else {
        return;
    };
    let colored = Part {
        colors: "video_full_range_flag=1:colour_primaries=1:transfer_characteristics=1:\
                 matrix_coefficients=1",
        ..part(160, 90, 5, 9)
    };
    let ten_bits = Part {
        pixel_format: "yuv420p10le",
        ..part(160, 90, 5, 9)
    };
    for second in [colored, ten_bits] {
        for file in [File::Ts, File::Flv, File::CopiedTo("mp4")] {
            let directory = TestDirectory::new();
            let parts = [part(160, 90, 1, 5), second];
            let source = write_source(&tools.0, &directory.path, &parts, file);
            // One piece behind the change, and one across it.
            for piece in [(6_000, 8_000), (4_000, 8_000)] {
                let output = directory.path.join("output.mkv");
                let prepared = prepared(&tools, &directory, &source, &[piece], &output);
                let fit = &prepared.plan.sources[0].fit;
                assert_eq!(*fit, None, "{second:?} {file:?} {piece:?}");
            }
        }
    }
}

// -- the read alone
// ---------------------------------------------------------------------------------

/// The answer of [`read_pictures`] for one piece of the first second of an MPEG-TS with the H.264
/// pictures of `probe`. Both programs are `program`.
fn answer_of(
    probe: &MediaProbe,
    program: &Path,
    cancel: &AtomicBool,
) -> Result<usize, ExportErrorCode> {
    let executables = FfmpegPaths {
        ffmpeg: program.to_owned(),
        ffprobe: program.to_owned(),
        origin: ExecutableOrigin::Path,
    };
    let piece = SegmentBoundary {
        source: 0,
        in_pts: Pts::new(0),
        out_pts: Pts::new(90_000),
    };
    let request = PictureReadRequest {
        executables: &executables,
        source: Path::new("/media/source.ts"),
        probe,
        inputs: &[vec![piece]],
        for_frame: false,
        crops_on_the_left: &|| false,
        cancel,
        stage: &PreparationStageCell::default(),
    };
    let runs = read_pictures(request, |_| Some(1_000));
    runs.map(|runs| runs.formats.len())
        .map_err(|error| error.code)
}

fn ts_probe() -> MediaProbe {
    MediaProbe {
        format_names: vec!["mpegts".to_owned()],
        ..crate::ffmpeg::export::plan::tests::sample_probe()
    }
}

#[test]
fn a_read_that_fails_leaves_the_source_as_it_is_and_a_cancel_ends_the_preparation() {
    let absent = Path::new("/no/such/program");
    let running = AtomicBool::new(false);
    assert_eq!(answer_of(&ts_probe(), absent, &running), Ok(0));
    let canceled = AtomicBool::new(true);
    let answer = answer_of(&ts_probe(), absent, &canceled);
    assert_eq!(answer, Err(ExportErrorCode::Canceled));
}

/// A program that answers with a keyframe of each of `count` sizes.
#[cfg(unix)]
fn program_of_sizes(directory: &TestDirectory, count: usize) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;

    let lines: String = (0..count)
        .map(|at| {
            let side = 2 * (at + 1);
            format!("best_effort_timestamp={at}|width={side}|height={side}\n")
        })
        .collect();
    let path = directory.path.join(format!("sizes-{count}"));
    fs::write(&path, format!("#!/bin/sh\ncat <<'END'\n{lines}END\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[cfg(unix)]
#[test]
fn a_source_with_too_many_sizes_and_a_rotated_one_stay_as_they_are() {
    let directory = TestDirectory::new();
    let running = AtomicBool::new(false);
    let answer = |probe: &MediaProbe, count: usize| {
        let program = program_of_sizes(&directory, count);
        answer_of(probe, &program, &running).unwrap()
    };
    assert_eq!(answer(&ts_probe(), 2), 2);
    assert_eq!(answer(&ts_probe(), 64), 64);
    assert_eq!(answer(&ts_probe(), 65), 0);
    let rotated = MediaProbe {
        rotation: 90,
        ..ts_probe()
    };
    assert_eq!(answer(&rotated, 2), 0);
    // An FLV without slices keeps the input seek.
    let flv = MediaProbe {
        format_names: vec!["flv".to_owned()],
        ..ts_probe()
    };
    assert_eq!(answer(&flv, 2), 0);
}

/// Prepare a job on `request` that has no destination, as a measurement of the loudness and a
/// recognition do, and give the time that it read the pictures.
fn picture_reads_without_a_destination(
    tools: &(PathBuf, PathBuf),
    directory: &TestDirectory,
    request: &ExportRequestWire,
) -> Duration {
    let stage = PreparationStageCell::default();
    prepare_plan_with(
        PlanPreparation {
            scope: request.plan_scope(),
            destination: None,
            reads_pictures: false,
            copy_audio: None,
            app_data_directory: &directory.path.join("app"),
            cache_directory: &directory.path.join("cache"),
            cancel: &AtomicBool::new(false),
            preview_windows: &PreviewWindows::default(),
            stage: &stage,
        },
        |_| Ok(real_executables(tools)),
        ffmpeg::probe_media_until_canceled,
        ffmpeg::probe_first_audio_packet,
        ffmpeg::probe_audio_sample_rate_at,
        ffmpeg::probe_audio_gaps,
    )
    .unwrap();
    let time = stage.long_reads().picture_reads;
    time
}

#[test]
fn only_an_export_with_video_reads_the_pictures() {
    let Some(tools) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let source = write_source(&tools.0, &directory.path, &PARTS[..2], File::Ts);
    for (streams, reads) in [
        (ExportStreams::VideoAndAudio, true),
        (ExportStreams::VideoOnly, true),
        (ExportStreams::AudioOnly, false),
    ] {
        let preset = flac(None, AudioChannels::Source);
        let output = directory.path.join("output.mkv");
        let pieces = [(0, 2_000, 8_000)];
        let request = real_request(&tools.1, &[&source], &pieces, preset, streams, &output);
        let stage = PreparationStageCell::default();
        let plan = real_preparation(&tools, &directory, &request, &stage).plan;
        assert_eq!(plan.sources[0].fit.is_some(), reads, "{streams:?}");
        let time = stage.long_reads().picture_reads;
        assert_eq!(time > Duration::ZERO, reads, "{streams:?}");
        let time = picture_reads_without_a_destination(&tools, &directory, &request);
        assert_eq!(time, Duration::ZERO, "{streams:?}");
    }
}
