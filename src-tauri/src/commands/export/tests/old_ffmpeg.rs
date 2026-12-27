//! Whole exports with the installed FFmpeg that never ended with some of its versions (ADR 102).
//!
//! The installed FFmpeg is mostly a newer one, for which these exports always ended. So the tests of
//! the graph and of the command hold the text that lets the other versions end too.

use super::changed_audio::flac;
use super::changed_size::{check, part, request_for, write_source, File, Output, Part, RATE};
use super::*;
use crate::ffmpeg::export::inputs::ExportInput;
use crate::ffmpeg::export::new_graph::{PICTURES_AHEAD, PICTURES_OF_A_SHORT_INPUT, PICTURES_READ};
use std::sync::mpsc;

/// Run `prepared`, and stop it after a minute: an export that never ends must fail its test.
pub(super) fn run_for_a_minute(prepared: PreparedExport) -> Result<u64, ExportCommandError> {
    let registry = Arc::new(ExportRegistry::default());
    let slot = registry.begin("42-7").unwrap();
    std::thread::scope(|scope| {
        let (running, ended) = mpsc::channel::<()>();
        scope.spawn(move || {
            if ended.recv_timeout(Duration::from_secs(60)) == Err(mpsc::RecvTimeoutError::Timeout) {
                registry.cancel("42-7");
            }
        });
        let result = run_export_with(
            &slot,
            prepared,
            "42-7",
            |_event| {},
            |request, on_progress| run_export_process(request, on_progress),
            ffmpeg::probe_output_audio,
        );
        drop(running);
        result
    })
}

#[test]
fn an_export_ends_when_the_piece_behind_a_longer_video_has_no_frame() {
    let Some(tools) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let write = |name: &str, audio: &[&str]| {
        let source = directory.path.join(name);
        let status = crate::procutil::command_without_console(&tools.0)
            .args(["-nostdin", "-v", "error", "-y"])
            .args(["-f", "lavfi", "-i", "testsrc2=s=64x64:r=50:d=3"])
            .args(["-f", "lavfi", "-i", "sine=r=48000:d=3"])
            .args(["-c:v", "libx264", "-preset", "ultrafast"])
            .args(audio)
            .arg(&source)
            .status()
            .unwrap();
        assert!(status.success());
        source
    };
    let sound = write("sound.mp4", &["-c:a", "aac"]);
    // An audio stream without packets gives an export of silence, which has one process. Only an FFmpeg
    // with the fault gives it two. An export of sound always has two, and only such an FFmpeg changes its
    // encoder.
    let silent = ["-c:a", "pcm_s16le", "-bsf:a", "noise=dropamount=1"];
    let silent = write("silence.mkv", &silent);
    let not_asked: &FaultProbe<'_> = &|fault, _, _, _| {
        assert_eq!(fault, Fault::EndedInput);
        Ok(false)
    };
    let with_the_fault: &FaultProbe<'_> = &|fault, _, _, _| Ok(fault == Fault::KeptSilence);
    let without: &FaultProbe<'_> = &|_, _, _, _| Ok(false);
    let mut preset = flac(Some(48_000), AudioChannels::Stereo);
    preset.frame_rate = FrameRateSetting::Rate(Rational::new(24, 1).unwrap());
    // At 24 fps, 160 ms are 3.84 frames, 20 ms are 0.48, and 40 ms are 0.96. So the video of the
    // first piece is longer than its audio, and the second piece has no frame.
    let (long, none, one) = ((200, 360), (400, 420), (600, 640));
    // The sound of a long piece has the length of its 4 frames when another piece follows.
    let sample = 48;
    let waits = [
        (vec![long, none, one], 5, 8_000 + 60 * sample),
        (vec![long, none], 4, 8_000 + 20 * sample),
        (
            vec![long, long, none, none, one, none, long],
            13,
            2 * 8_000 + 260 * sample,
        ),
    ];
    let ends = [(vec![long, one, none], 5, 8_000 + 60 * sample)];
    let work = WorkDirectory::create(&directory.path, EXPORT_WORK_DIRECTORY).unwrap();
    let stop = AtomicBool::new(false);
    let waits_for_ever = has_fault(Fault::KeptSilence, &tools.0, &work, &stop).unwrap();
    // Only the release branches 5.1, 6.1 and 7.1 have the fault, and not from their first release on
    // (ADR 102). A wrong no gives an export below that never ends.
    let can_have_it = [[59, 37], [60, 31], [61, 19]].contains(&libavcodec_of(&tools.0));
    assert!(can_have_it || !waits_for_ever);
    let mut runs = Vec::new();
    for (cases, fault, changes) in [
        (&waits[..], &has_fault as &FaultProbe<'_>, waits_for_ever),
        (&waits, with_the_fault, true),
        (&waits, without, false),
        (&ends, not_asked, false),
    ] {
        for source in [&sound, &silent] {
            runs.extend(cases.iter().map(|case| (source, case, fault, changes)));
        }
    }
    for (source, (pieces, frames, samples), fault, changes) in runs {
        let output = directory.path.join(format!("{}.mkv", next_run_id()));
        let wire: Vec<_> = pieces.iter().map(|&(from, to)| (0, from, to)).collect();
        let request = real_request(
            &tools.1,
            &[source],
            &wire,
            preset.clone(),
            ExportStreams::VideoAndAudio,
            &output,
        );
        let stage = PreparationStageCell::default();
        let prepared = try_real_preparation(&tools, &directory, &request, &stage, fault).unwrap();
        let name = format!("{source:?} {pieces:?}");
        assert_eq!(prepared.plan.expected_frames(), Some(*frames), "{name}");
        assert_eq!(prepared.plan.kept_silence_waits, changes, "{name}");
        let has_two = prepared.audio_arguments.is_some();
        assert_eq!(has_two, *source == sound || changes, "{name}");
        if waits_for_ever && !changes && *pieces != ends[0].0 {
            // This export would never end.
            continue;
        }
        run_for_a_minute(prepared).unwrap();
        let sound = crate::procutil::command_without_console(&tools.0)
            .args(["-nostdin", "-v", "error", "-i"])
            .arg(&output)
            .args(["-map", "0:a", "-ac", "1", "-f", "s16le", "-"])
            .output()
            .unwrap();
        assert_eq!(sound.stdout.len() / 2, *samples, "{name}");
    }
}

/// The parts of a source with a change at 5 s, whose second part is `second`.
fn with_second(second: impl FnOnce(&mut Part)) -> [Part; 2] {
    let mut parts = [part(160, 90, 1, 5), part(160, 90, 5, 9)];
    second(&mut parts[1]);
    parts
}

/// Let the pictures of `parts` change from the full range to the limited one. At this change, only the
/// questions of ADR 102 decide, also with an FFmpeg that keeps its graph at other ones (ADR 105).
fn from_the_full_range(parts: &mut [Part; 2]) {
    parts[0].pixel_format = "yuvj420p";
    parts[0].colors = "video_full_range_flag=1";
    parts[1].colors = "video_full_range_flag=0";
}

/// Prepare an export of `pieces` from `source` for an FFmpeg that has the fault of a new graph.
fn prepared_for_a_fault(
    tools: &(PathBuf, PathBuf),
    directory: &TestDirectory,
    source: &Path,
    pieces: &[(i64, i64)],
    output: &Path,
) -> Result<PreparedExport, ExportCommandError> {
    let request = request_for(tools, source, pieces, output);
    let stage = PreparationStageCell::default();
    try_real_preparation(tools, directory, &request, &stage, &|_, _, _, _| Ok(true))
}

/// The parameters of x264 for open groups of pictures. When the decoder gets only the keyframes of such
/// a source, it gives only some of them. The first one behind the change is then the one at 5.8 s.
const OPEN_GROUPS: &str = "bframes=3:b-pyramid=none:ref=3:open-gop=1";

/// For each piece, whether the encoder keeps its graph at a change in the input of the piece.
pub(super) fn kept(prepared: &PreparedExport) -> Vec<bool> {
    let pieces = prepared.plan.segments.iter();
    pieces.map(|piece| piece.keeps_graph).collect()
}

#[test]
fn an_export_ends_when_the_colors_change_in_front_of_a_later_piece() {
    let Some(tools) = tools_for_the_question() else {
        return;
    };
    std::thread::scope(|scope| {
        for (pixel_format, file, x264) in [
            ("yuv422p", File::Ts, ""),
            ("yuv422p", File::Flv, ""),
            ("yuv420p10le", File::CopiedTo("mp4"), ""),
            ("yuv422p", File::Ts, OPEN_GROUPS),
            ("yuv422p", File::CopiedTo("mkv"), OPEN_GROUPS),
            // The first part has the full range ([`from_the_full_range`]).
            ("yuv420p", File::Ts, ""),
        ] {
            let tools = &tools;
            scope.spawn(move || {
                check_colors(tools, pixel_format, file, x264);
            });
        }
    });
}

/// The installed FFmpeg when it can answer the question about a new graph. The arguments of the
/// question are for 7.0 and later, because no version before has the fault (ADR 102).
fn tools_for_the_question() -> Option<(PathBuf, PathBuf)> {
    let tools = real_tools()?;
    (libavcodec_of(&tools.0)[0] >= 61).then_some(tools)
}

/// The major and the minor version of the libavcodec of `ffmpeg`. A build can have a version text of its
/// own, but not another version of its libraries.
fn libavcodec_of(ffmpeg: &Path) -> [u32; 2] {
    let output = crate::procutil::command_without_console(ffmpeg)
        .arg("-version")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    let mut lines = text.lines();
    let line = lines.find_map(|line| line.strip_prefix("libavcodec"));
    let numbers = line.expect("FFmpeg names its libraries").split('.');
    let numbers: Vec<_> = numbers.map_while(|one| one.trim().parse().ok()).collect();
    numbers[..2].try_into().unwrap()
}

/// Export a source whose second part has `pixel_format`, for an FFmpeg with the fault of a new graph. When
/// that is the one of the first part, the range changes instead.
fn check_colors(
    tools: &(PathBuf, PathBuf),
    pixel_format: &'static str,
    file: File,
    x264: &'static str,
) {
    let directory = TestDirectory::new();
    let mut parts = with_second(|part| part.pixel_format = pixel_format);
    parts.iter_mut().for_each(|part| part.x264 = x264);
    let is_range = parts[0].pixel_format == pixel_format;
    if is_range {
        from_the_full_range(&mut parts);
    }
    let source = write_source(&tools.0, &directory.path, &parts, file);
    // The input of the second piece starts at 1 s or earlier, so it reads the change at 5 s after
    // the first input ended.
    for (pieces, wanted) in [
        ([(2_000, 4_000), (6_000, 8_000)], [false, true]),
        // Only a graph that stays gives each picture of a piece across the change (ADR 100).
        ([(2_000, 3_000), (4_000, 6_000)], [false, true]),
        ([(2_000, 3_000), (4_000, 5_600)], [false, true]),
        // The picture that ends the piece is the first one behind the change.
        ([(2_000, 3_000), (4_000, 5_000)], [false, true]),
        // The export ends the input in front of the change, although the next keyframe is there.
        ([(2_000, 3_000), (3_000, 4_800)], [false, false]),
        // The input of the second piece has few pictures, so it can end in the first piece.
        ([(6_000, 8_000), (2_000, 4_000)], [true, false]),
    ] {
        let name = format!("{pixel_format} {file:?} {x264} {pieces:?}");
        let output = directory.path.join(format!("{}.mkv", next_run_id()));
        let prepared = prepared_for_a_fault(tools, &directory, &source, &pieces, &output);
        let prepared = prepared.unwrap();
        assert_eq!(kept(&prepared), wanted, "{name}");
        assert_eq!(prepared.plan.sources[0].fit, None, "{name}");
        // The run counts the pictures of its output.
        run_for_a_minute(prepared).unwrap();
        // The luma that `check` wants is the one of the limited range.
        if !is_range {
            let length = pieces.iter().map(|(from, to)| to - from).sum();
            let output = Output::of(tools, &output, length);
            check(&name, &output, &parts, &pieces, (160, 90));
        }
    }
    // The source starts at 1 s, so the first picture of the second input ends that input. The piece
    // has no frame.
    let output = directory.path.join(format!("{}.mkv", next_run_id()));
    let pieces = [(6_000, 8_000), (200, 210), (2_000, 4_000)];
    let prepared = prepared_for_a_fault(tools, &directory, &source, &pieces, &output);
    let prepared = prepared.unwrap();
    assert_eq!(kept(&prepared), [true, false, false]);
    run_for_a_minute(prepared).unwrap();
    // With one input, no other one can end, so no probe runs. The piece lies across the change, so only the
    // version decides (ADR 105).
    let output = directory.path.join(format!("{}.mkv", next_run_id()));
    let request = request_for(tools, &source, &[(4_000, 8_000)], &output);
    let stage = PreparationStageCell::default();
    let never: &FaultProbe<'_> = &|_, _, _, _| panic!("no input can end");
    let prepared = try_real_preparation(tools, &directory, &request, &stage, never);
    let known = !is_range && keeps_the_colors(&tools.0, &AtomicBool::new(false));
    assert_eq!(kept(&prepared.unwrap()), [known]);
    // With its own answer to the probe, the installed FFmpeg ends too. Without the fault, the new
    // graph can lose pictures.
    let output = directory.path.join(format!("{}.mkv", next_run_id()));
    let pieces = [(2_000, 4_000), (6_000, 8_000)];
    let request = request_for(tools, &source, &pieces, &output);
    let stage = PreparationStageCell::default();
    let prepared = real_preparation(tools, &directory, &request, &stage);
    let stop = AtomicBool::new(false);
    let waits = has_fault(Fault::EndedInput, &tools.0, &prepared.work, &stop).unwrap();
    assert_eq!(kept(&prepared), [false, waits]);
    // The releases 7.0, 7.1 and 8.0 have the fault, and 9.1 has not. Between them, it depends on the patch
    // release.
    let version = libavcodec_of(&tools.0);
    if version <= [62, 11] || version >= [63, 24] {
        assert_eq!(waits, version <= [62, 11], "{version:?}");
    }
    if let Err(error) = run_for_a_minute(prepared) {
        assert_eq!(error.code, ExportErrorCode::FrameCountMismatch, "{error:?}");
    }
}

#[test]
fn an_input_with_few_pictures_can_end_in_the_first_piece() {
    let Some(tools) = tools_for_the_question() else {
        return;
    };
    let directory = TestDirectory::new();
    let mut parts = [part(160, 90, 1, 7), part(160, 90, 25, 30)];
    from_the_full_range(&mut parts);
    let source = write_source(&tools.0, &directory.path, &parts, File::Ts);
    // The input of the first piece starts at 1 s, and it reads the change at 25 s. The others start at
    // 1 s too, or at 25 s when their In point is less than 5 s behind the gap or in it.
    let first = (3_000, 27_000);
    let one = 1_000 / i64::from(RATE);
    let few = i64::from(PICTURES_AHEAD) * one;
    for (second, wanted) in [
        // The input has no picture in front of its Out point.
        ((20_000, 20_010), [true, false]),
        ((25_000, 25_000 + one), [true, false]),
        ((25_000, 25_000 + few - one), [true, false]),
        ((25_000, 25_000 + few), [false, false]),
        ((2_000, 6_000), [false, false]),
        // The input starts at 6 s, so it has 25 pictures in front of the change and few - 13 behind it.
        ((11_000, 25_000 + few - 13 * one), [false, true]),
        ((11_000, 25_000 + few - 26 * one), [true, true]),
    ] {
        let pieces = [first, second, (2_000, 6_000)];
        let wanted = [wanted[0], wanted[1], false];
        let output = directory.path.join(format!("{}.mkv", next_run_id()));
        let prepared = prepared_for_a_fault(&tools, &directory, &source, &pieces, &output);
        assert_eq!(kept(&prepared.unwrap()), wanted, "{pieces:?}");
    }
}

/// Write an MP4 of `parts` whose header has the parameter sets of all parts. Its packets have none, or
/// with `repeats`, each keyframe of the first part has the ones of this part. Each picture names its set
/// by a number.
fn with_all_sets_in_the_header(
    ffmpeg: &Path,
    directory: &Path,
    parts: &[Part],
    repeats: bool,
) -> PathBuf {
    write_source(ffmpeg, directory, parts, File::Ts);
    let run = |input: &Path, arguments: &[&str], output: &Path| {
        let status = crate::procutil::command_without_console(ffmpeg)
            .args(["-nostdin", "-v", "error", "-y", "-i"])
            .arg(input)
            .args(["-map", "0:v", "-c", "copy"])
            .args(arguments)
            .arg(output)
            .status()
            .unwrap();
        assert!(status.success());
    };
    let units = |index: usize, name: &str, arguments: &[&str]| {
        let output = directory.join(format!("{name}-{index}.h264"));
        let part = directory.join(format!("part-{index}.mpegts"));
        run(&part, arguments, &output);
        std::fs::read(output).unwrap()
    };
    let sets = ["-bsf:v", "filter_units=pass_types=7-8", "-frames:v", "1"];
    let pictures = |index: usize| {
        let types = if repeats && index == 0 { "1-8" } else { "1-5" };
        let filter = format!("filter_units=pass_types={types}");
        units(index, "pictures", &["-bsf:v", &filter])
    };
    let all = 0..parts.len();
    let mut joined = Vec::new();
    joined.extend(all.clone().flat_map(|index| units(index, "sets", &sets)));
    joined.extend(all.flat_map(pictures));
    let elementary = directory.join("joined.h264");
    std::fs::write(&elementary, joined).unwrap();
    let copy = directory.join("sets.mp4");
    run(&elementary, &[], &copy);
    copy
}

#[test]
fn an_export_ends_when_the_header_has_the_parameter_sets_of_both_parts() {
    let Some(tools) = tools_for_the_question() else {
        return;
    };
    let directory = TestDirectory::new();
    for (pixel_format, repeats, changes) in [
        ("yuv422p", false, true),
        ("yuv420p", false, false),
        ("yuv422p", true, true),
        ("yuv420p", true, false),
    ] {
        // The change is at 4 s or at 8 s, because this file starts at 0 s. The input of the second piece
        // starts 5 s in front of it. So at 4 s, only the packets of the first set are in front of the
        // change, and the first packet of the file, which has both sets, is not in the input.
        let change = if repeats { 8 } else { 4 };
        let mut parts = [
            part(160, 90, 1, 1 + change),
            part(160, 90, 1 + change, 5 + change),
        ];
        parts[1].pixel_format = pixel_format;
        parts[1].x264 = "sps-id=1";
        let source = with_all_sets_in_the_header(&tools.0, &directory.path, &parts, repeats);
        let output = directory.path.join(format!("{}.mkv", next_run_id()));
        let second = i64::from(1 + change) * 1_000;
        let pieces = [(1_000, 3_000), (second, second + 2_000)];
        let prepared = prepared_for_a_fault(&tools, &directory, &source, &pieces, &output);
        let prepared = prepared.unwrap();
        let name = format!("{pixel_format} {repeats}");
        assert_eq!(kept(&prepared), [false, changes], "{name}");
        assert_eq!(prepared.plan.expected_frames(), Some(100));
        run_for_a_minute(prepared).unwrap();
    }
}

#[test]
fn an_input_that_ends_with_its_file_does_not_stop_an_export() {
    let Some(tools) = tools_for_the_question() else {
        return;
    };
    let directory = TestDirectory::new();
    let write = |name: &str, parts: &[Part]| {
        let own = directory.path.join(name);
        std::fs::create_dir(&own).unwrap();
        write_source(&tools.0, &own, parts, File::Ts)
    };
    let whole = write("whole", &[part(160, 90, 1, 4)]);
    let changed = with_second(|part| part.pixel_format = "yuv422p");
    let changed = write("changed", &changed);
    let work = WorkDirectory::create(&directory.path, EXPORT_WORK_DIRECTORY).unwrap();
    let stop = AtomicBool::new(false);
    let waits_for_ever = has_fault(Fault::EndedInput, &tools.0, &work, &stop).unwrap();
    // The last picture of the first file starts at 3.96 s. With an Out point at 4 s, the input ends with
    // the file, and FFmpeg remembers it. The file has less than 100 pictures, so it can also end in front
    // of a change in the input of the first piece.
    for (out, is_first, keeps) in [
        (4_000, true, false),
        (3_960, true, true),
        (4_000, false, false),
        (3_960, false, true),
    ] {
        let output = directory.path.join(format!("{}.mkv", next_run_id()));
        let mut pieces = [(0, 2_000, out), (1, 6_000, 8_000)];
        if !is_first {
            pieces.reverse();
        }
        let request = real_request(
            &tools.1,
            &[&whole, &changed],
            &pieces,
            flac(None, AudioChannels::Source),
            ExportStreams::VideoAndAudio,
            &output,
        );
        let stage = PreparationStageCell::default();
        let with_the_fault: &FaultProbe<'_> = &|_, _, _, _| Ok(true);
        let prepared = try_real_preparation(&tools, &directory, &request, &stage, with_the_fault);
        let prepared = prepared.unwrap();
        let wanted = pieces.map(|(source, ..)| source == 1 && keeps);
        assert_eq!(kept(&prepared), wanted, "{pieces:?}");
        let result = run_for_a_minute(prepared);
        if keeps || waits_for_ever {
            result.unwrap();
        } else if let Err(error) = result {
            // An FFmpeg without the fault can lose pictures at a new graph (ADR 101).
            assert_eq!(error.code, ExportErrorCode::FrameCountMismatch, "{error:?}");
        }
    }
}

#[test]
fn ffmpeg_tells_where_it_builds_a_new_graph() {
    let Some(tools) = tools_for_the_question() else {
        return;
    };
    let mut three = with_second(|_| ());
    from_the_full_range(&mut three);
    let mut three = three.to_vec();
    three.push(part(160, 120, 9, 13));
    // The coded pictures have 96 rows, and the decoder removes 5 or 6 of them. The larger part comes
    // first, because the H.264 decoder gives a slightly larger one the size of the first part.
    let mut one_row_less = [part(160, 90, 1, 5), part(160, 90, 5, 9)];
    one_row_less[0].colors = "crop_bottom=5";
    for part in &mut one_row_less {
        part.pixel_format = "yuv444p";
    }
    let mut changed_from_the_start = part(160, 90, 1, 9);
    changed_from_the_start.pixel_format = "yuv422p";
    let (behind, across, to_the_end) = ((6_000, 8_000), (8_000, 12_000), (4_000, 9_000));
    for (parts, file, piece, wanted) in [
        (
            with_second(|part| part.pixel_format = "yuv422p").to_vec(),
            File::Ts,
            behind,
            NewGraph::SameSize { is_late: true },
        ),
        (
            with_second(|part| *part = self::part(160, 120, 5, 9)).to_vec(),
            File::Ts,
            behind,
            NewGraph::OtherSize { is_late: true },
        ),
        // Other parameter sets alone, also with a head of their own in front of an FLV slice.
        (
            with_second(|part| part.crf = 30).to_vec(),
            File::Ts,
            behind,
            NewGraph::No,
        ),
        (
            with_second(|part| part.crf = 30).to_vec(),
            File::Flv,
            behind,
            NewGraph::No,
        ),
        // Other sequence parameter sets, but the same size and the same colors.
        (
            with_second(|part| part.x264 = "ref=4").to_vec(),
            File::Ts,
            behind,
            NewGraph::No,
        ),
        // The colors change first, and the size changes behind them.
        (
            three,
            File::Ts,
            across,
            NewGraph::OtherSize { is_late: true },
        ),
        // One row less, from an odd number of rows.
        (
            one_row_less.to_vec(),
            File::Ts,
            behind,
            NewGraph::OtherSize { is_late: true },
        ),
        // The times start again at the change.
        (
            [part(160, 90, 1, 9), changed_from_the_start].to_vec(),
            File::Ts,
            to_the_end,
            NewGraph::SameSize { is_late: true },
        ),
    ] {
        let name = format!("{:?} {file:?} {piece:?}", parts[1]);
        let pieces = [(2_000, 3_000), piece];
        let directory = TestDirectory::new();
        let source = write_source(&tools.0, &directory.path, &parts, file);
        let output = directory.path.join("output.mkv");
        let prepared = prepared_for_a_fault(&tools, &directory, &source, &pieces, &output).unwrap();
        assert_eq!(
            kept(&prepared),
            [false, matches!(wanted, NewGraph::SameSize { .. })],
            "{name}"
        );
        let own = InputAssignment::one_per_piece(&[0, 0]);
        let shared = InputAssignment::one_per_source(&[0, 0]);
        let probe = ffmpeg::probe_media(&tools.1, &source).unwrap();
        let answers = |inputs: &InputAssignment, numbers: &[usize], canceled: bool| {
            let question = NewGraphQuestion {
                ffmpeg: &tools.0,
                plan: &prepared.plan,
                inputs,
                codec: &probe.video_codec,
                time_base: probe.video_time_base,
                work: &prepared.work,
                time: ReadTime::starting(Duration::from_secs(60)),
                stop: &AtomicBool::new(canceled),
            };
            new_graphs_in(question, numbers)
        };
        // The first piece ends in front of the change.
        assert_eq!(
            answers(&own, &[0, 1], false),
            [NewGraph::No, wanted],
            "{name}"
        );
        assert_eq!(answers(&own, &[1], true), [NewGraph::No], "{name}");
        if file == File::Ts {
            assert_eq!(answers(&shared, &[0], false), [wanted], "{name}");
        }
    }
}

/// Write MPEG-2 in one MPEG-TS. Each part has the count of its pictures, its matrix, the largest distance
/// of its keyframes, and whether it is interlaced. The first part starts at 1 s.
fn write_mpeg_2(ffmpeg: &Path, directory: &Path, parts: &[(u32, &str, &str, bool)]) -> PathBuf {
    let mut from = RATE;
    let mut source = Vec::new();
    for &(count, matrix, group, is_interlaced) in parts {
        let part = directory.join("part.ts");
        let start = (f64::from(from) / f64::from(RATE)).to_string();
        let flags = if is_interlaced {
            "+ildct+ilme"
        } else {
            "+bitexact"
        };
        let status = crate::procutil::command_without_console(ffmpeg)
            .args(["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg(format!("testsrc2=s=160x80:r={RATE}"))
            .args(["-frames:v", &count.to_string(), "-output_ts_offset", &start])
            .args([
                "-muxdelay",
                "0",
                "-pix_fmt",
                "yuv420p",
                "-c:v",
                "mpeg2video",
            ])
            .args(["-g", group, "-flags", flags])
            .args(["-colorspace", matrix, "-color_primaries", matrix])
            .args(["-color_trc", matrix, "-f", "mpegts"])
            .arg(&part)
            .status()
            .unwrap();
        assert!(status.success());
        source.extend(std::fs::read(part).unwrap());
        from += count;
    }
    let path = directory.join("source.ts");
    std::fs::write(&path, source).unwrap();
    path
}

/// The decoder starts again at an interlaced part, and it loses the picture that it holds back.
#[test]
fn the_question_decodes_each_picture_of_mpeg_2() {
    let Some(tools) = tools_for_the_question() else {
        return;
    };
    for (parts, end) in [
        // With only the keyframes, the decoder loses the one keyframe of the second part.
        (
            &[
                (4 * RATE, "smpte170m", "10", false),
                (2 * RATE, "bt709", "600", false),
                (2 * RATE, "bt709", "600", true),
                (2 * RATE, "smpte170m", "600", false),
            ][..],
            6_400,
        ),
        // The decoder of the export loses the picture at the Out point. The next one is the first one of the
        // second part. With only the keyframes and the flag `low_delay`, the decoder does not lose it.
        (
            &[
                (4 * RATE + 1, "smpte170m", "10", false),
                (2 * RATE, "bt709", "10", true),
            ][..],
            5_000,
        ),
    ] {
        let directory = TestDirectory::new();
        let source = write_mpeg_2(&tools.0, &directory.path, parts);
        let output = directory.path.join("output.mkv");
        let pieces = [(1_000, 2_000), (2_400, end)];
        let prepared = prepared_for_a_fault(&tools, &directory, &source, &pieces, &output).unwrap();
        assert_eq!(kept(&prepared), [false, true], "{parts:?}");
    }
}

#[test]
fn the_count_of_pictures_ends_where_the_export_ends_the_input() {
    let Some(tools) = tools_for_the_question() else {
        return;
    };
    let directory = TestDirectory::new();
    // The times start again after 50 pictures.
    let parts = [part(160, 90, 1, 3), part(160, 90, 1, 3)];
    let source = write_source(&tools.0, &directory.path, &parts, File::Ts);
    let probe = ffmpeg::probe_media(&tools.1, &source).unwrap();
    for (count, wanted) in [
        (PICTURES_OF_A_SHORT_INPUT / 2, 0),
        (PICTURES_OF_A_SHORT_INPUT - 1, 0),
        (PICTURES_OF_A_SHORT_INPUT, PICTURES_OF_A_SHORT_INPUT),
    ] {
        let end = 1_000 + i64::from(count) * 1_000 / i64::from(RATE);
        let output = directory.path.join(format!("{}.mkv", next_run_id()));
        let pieces = [(1_000, 2_000), (1_000, end)];
        let prepared = prepared_for_a_fault(&tools, &directory, &source, &pieces, &output).unwrap();
        let question = NewGraphQuestion {
            ffmpeg: &tools.0,
            plan: &prepared.plan,
            inputs: &InputAssignment::one_per_piece(&[0, 0]),
            codec: &probe.video_codec,
            time_base: probe.video_time_base,
            work: &prepared.work,
            time: ReadTime::starting(Duration::from_secs(60)),
            stop: &AtomicBool::new(false),
        };
        assert_eq!(pictures_in_front(question, &[1]), [wanted], "{count}");
    }
}

#[test]
fn the_question_sees_a_picture_one_tick_in_front_of_the_out_point() {
    let Some(tools) = tools_for_the_question() else {
        return;
    };
    let directory = TestDirectory::new();
    let mut parts = with_second(|part| part.pixel_format = "yuv422p");
    parts.iter_mut().for_each(|part| part.x264 = "keyint=1");
    let source = write_source(&tools.0, &directory.path, &parts, File::Ts);
    // One tick is less than a microsecond, and only 10 pictures of the first part are left. FFmpeg counts
    // `-ss` from the start of the source, which is at 1 s.
    let fine = directory.path.join("fine.mp4");
    let status = crate::procutil::command_without_console(&tools.0)
        .args(["-nostdin", "-v", "error", "-y", "-ss", "3.6", "-i"])
        .arg(&source)
        .args(["-c", "copy", "-video_track_timescale", "10000000"])
        .arg(&fine)
        .status()
        .unwrap();
    assert!(status.success());
    let output = directory.path.join("output.mkv");
    let pieces = [(1_000, 2_000), (100, 300)];
    let mut prepared = prepared_for_a_fault(&tools, &directory, &fine, &pieces, &output).unwrap();
    let probe = ffmpeg::probe_media(&tools.1, &fine).unwrap();
    assert_eq!(probe.video_time_base, Rational::new(1, 10_000_000).unwrap());
    // The last picture in front of the change, which is at 0.4 s. The export ends the input at the first
    // picture that is not in front of the Out point.
    let last = (400 - 1_000 / i64::from(RATE)) * 10_000;
    for (out, wanted) in [
        (last, NewGraph::No),
        (last + 1, NewGraph::SameSize { is_late: false }),
    ] {
        prepared.plan.segments[1].out_pts = Pts::new(out);
        let question = NewGraphQuestion {
            ffmpeg: &tools.0,
            plan: &prepared.plan,
            inputs: &InputAssignment::one_per_piece(&[0, 0]),
            codec: &probe.video_codec,
            time_base: probe.video_time_base,
            work: &prepared.work,
            time: ReadTime::starting(Duration::from_secs(60)),
            stop: &AtomicBool::new(false),
        };
        assert_eq!(new_graphs_in(question, &[1]), [wanted], "{out}");
    }
}

/// Copy `source` to an MP4 with a display matrix of `degrees`.
pub(super) fn turned_by(ffmpeg: &Path, source: &Path, degrees: &str) -> PathBuf {
    let turned = source.with_file_name(format!("turned-{degrees}.mp4"));
    let status = crate::procutil::command_without_console(ffmpeg)
        .args(["-nostdin", "-v", "error", "-y"])
        .args(["-display_rotation", degrees, "-copyts", "-i"])
        .arg(source)
        .args(["-c", "copy"])
        .arg(&turned)
        .status()
        .unwrap();
    assert!(status.success());
    turned
}

/// Only the quick reads need the bitstream filter `noise`, so a build can lack it.
#[cfg(unix)]
#[test]
fn an_end_without_an_answer_gives_the_option_and_no_error() {
    use std::os::unix::fs::PermissionsExt;
    let Some(tools) = tools_for_the_question() else {
        return;
    };
    let directory = TestDirectory::new();
    let parts = with_second(|part| part.pixel_format = "yuv422p");
    let source = write_source(&tools.0, &directory.path, &parts, File::Ts);
    let turned = turned_by(&tools.0, &source, "90");
    let program = directory.path.join("ffmpeg");
    let real = tools.0.display();
    let script = format!("case \"$*\" in *noise=*) exit 1;; esac\nexec '{real}' \"$@\"\n");
    std::fs::write(&program, format!("#!/bin/sh\n{script}")).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let lacking = (program, tools.1.clone());
    let output = directory.path.join("output.mkv");
    let pieces = [(1_000, 2_000), (6_000, 8_000)];
    let kept_with = |tools: &(PathBuf, PathBuf), source: &Path| {
        let prepared = prepared_for_a_fault(tools, &directory, source, &pieces, &output);
        prepared.map(|prepared| kept(&prepared))
    };
    assert_eq!(kept_with(&lacking, &source).unwrap(), [false, true]);
    assert_eq!(kept_with(&lacking, &turned).unwrap(), [false, false]);
    let code = kept_with(&tools, &turned).unwrap_err().code;
    assert_eq!(code, ExportErrorCode::PictureFormatChangeUnsupported);
}

#[test]
fn a_change_in_a_turned_source_fails_when_the_export_can_wait() {
    let Some(tools) = tools_for_the_question() else {
        return;
    };
    let directory = TestDirectory::new();
    // Each picture is a keyframe, so an input starts 5 s in front of its In point.
    let mut parts = [part(160, 90, 1, 10), part(160, 90, 10, 20)];
    parts[1].pixel_format = "yuv422p";
    parts.iter_mut().for_each(|part| part.x264 = "keyint=1");
    let source = write_source(&tools.0, &directory.path, &parts, File::Ts);
    let turned = turned_by(&tools.0, &source, "90");
    let output = directory.path.join("output.mkv");
    let one = 1_000 / i64::from(RATE);
    let (read, short) = (
        i64::from(PICTURES_READ),
        i64::from(PICTURES_OF_A_SHORT_INPUT),
    );
    // The input of such a piece has this many pictures in front of the change.
    let behind = |count: i64| (15_000 - count * one, 17_000);
    let early = (2_000, 3_000);
    // The input has this many pictures.
    let few = |count: i64| (1_000 + (count - 2) * one, 1_000 + count * one);
    let to_the_end = (18_000, 20_000);
    // The same, but the piece is too short for a picture.
    let empty = |count: i64| (990 + count * one, 1_000 + count * one);
    for (pieces, fails) in [
        (vec![early, behind(read)], true),
        (vec![early, behind(read - 1)], false),
        (vec![early, (9_000, 11_000)], true),
        (vec![early, (3_000, 4_000)], false),
        (vec![(2_990, 3_000), behind(100)], true),
        // The input of the first piece has the change.
        (vec![behind(100), early], false),
        (vec![behind(100), few(short)], false),
        // A short input is the last one or not, and it has a planned picture or not.
        (vec![behind(100), few(short - 1)], false),
        (vec![behind(100), few(short - 1), early], true),
        (vec![behind(100), few(short), early], false),
        (vec![behind(read - 1), few(short - 1)], false),
        (vec![behind(100), empty(5)], false),
        (vec![behind(100), empty(5), empty(9)], true),
        (vec![behind(100), empty(1), empty(short - 1)], true),
        (vec![behind(100), early, empty(5)], false),
        (vec![behind(100), empty(5), early], true),
        (vec![behind(100), empty(5), few(9)], true),
        (vec![behind(100), empty(short), early], false),
        // An early change, and an input behind the short one.
        (vec![behind(5), few(5), early], true),
        (vec![behind(5), few(5), few(9)], true),
        (vec![behind(5), early, few(5)], false),
        (vec![early, few(5), behind(5)], true),
        (vec![early, few(short), behind(5)], false),
        (vec![early, behind(5), few(5)], false),
        (vec![few(5), behind(5)], true),
        // The first input ends with its file, or one picture in front of that.
        (vec![to_the_end, behind(100)], false),
        (vec![(18_000, 20_000 - one), behind(100)], true),
        (vec![to_the_end, early, behind(100)], true),
        // Behind such an end, the next input is like the one of the first piece.
        (vec![to_the_end, behind(100), early], false),
        (vec![to_the_end, behind(100), few(short)], false),
        (vec![to_the_end, behind(100), few(short - 1)], false),
        (vec![to_the_end, behind(100), few(short - 1), early], true),
        (vec![to_the_end, behind(100), empty(5)], false),
        (vec![to_the_end, behind(100), empty(5), early], true),
        (vec![to_the_end, behind(5), few(5), early], true),
        (vec![to_the_end, behind(5), few(5)], false),
        (vec![to_the_end, behind(100), to_the_end], false),
    ] {
        let prepared = prepared_for_a_fault(&tools, &directory, &turned, &pieces, &output);
        if fails {
            let error = prepared.unwrap_err();
            assert_eq!(
                error.code,
                ExportErrorCode::PictureFormatChangeUnsupported,
                "{pieces:?}"
            );
        } else {
            let kept = kept(&prepared.unwrap());
            assert!(!kept.contains(&true), "{pieces:?}");
        }
    }
    // FFmpeg turns the pictures by each other angle too, and this filter takes no other pixel format.
    let slanted = turned_by(&tools.0, &source, "45");
    let slanted =
        |pieces: &[(i64, i64)]| prepared_for_a_fault(&tools, &directory, &slanted, pieces, &output);
    let found = kept(&slanted(&[behind(100), few(50)]).unwrap());
    assert_eq!(found, [false, false]);
    let code = slanted(&[early, behind(read)]).unwrap_err().code;
    assert_eq!(code, ExportErrorCode::PictureFormatChangeUnsupported);
    // The input with the change has few pictures itself, and it did not end in front of the change.
    let pieces = [early, (3_000, 4_000)];
    let prepared = prepared_for_a_fault(&tools, &directory, &turned, &pieces, &output).unwrap();
    let inputs = InputAssignment::one_per_piece(&[0, 0]);
    // The last row has an input that ends with its file. FFmpeg remembers this end.
    for (is_late, number, ends, fails) in [
        (false, 0, [true, true], false),
        (false, 1, [true, true], true),
        (true, 1, [true, true], true),
        (true, 1, [false, true], false),
    ] {
        let pictures = [0, PICTURES_AHEAD];
        let found = must_not_start(is_late, number, &ends, &pictures, &inputs, &prepared.plan);
        assert_eq!(found, fails, "{is_late} {number} {ends:?}");
    }
    // In an export of many pieces, an input in front of the change can have a piece behind it too. This
    // input did not end before the change.
    let pieces = [early, (3_000, 4_000), early];
    let prepared = prepared_for_a_fault(&tools, &directory, &turned, &pieces, &output).unwrap();
    let shared = [vec![0, 2], vec![1]];
    let own = [vec![0], vec![1], vec![2]];
    for (inputs, fails) in [(shared.to_vec(), false), (own.to_vec(), true)] {
        let (ends, pictures) = (vec![true; inputs.len()], vec![PICTURES_AHEAD; inputs.len()]);
        let inputs = inputs
            .into_iter()
            .map(|pieces| ExportInput { source: 0, pieces });
        let inputs = InputAssignment::from_inputs(inputs.collect());
        let found = must_not_start(true, 1, &ends, &pictures, &inputs, &prepared.plan);
        assert_eq!(found, fails, "{inputs:?}");
    }
}
