//! Whole exports with the installed FFmpeg from sources whose pixel format, color range or color matrix
//! changes, while the picture size stays (ADR 105).
//!
//! Only FFmpeg 9.1 gives each picture of a piece across such a change. With another version, the tests
//! that run such a piece do nothing.

use super::changed_size::{check, part, request_for, write_source, File, Output, Part, RATE};
use super::old_ffmpeg::{kept, run_for_a_minute, turned_by};
use super::pictures::{read_pictures, PictureReadRequest};
use super::*;
use crate::ffmpeg::export::inputs::ExportInput;

/// The installed FFmpeg when it is one that keeps the graph at a change of the colors.
fn tools_that_keep_the_colors() -> Option<(PathBuf, PathBuf)> {
    let tools = real_tools()?;
    keeps_the_colors(&tools.0, &AtomicBool::new(false)).then_some(tools)
}

/// Two parts with a change at 5 s from the look `first` to the look `second`. A look is a pixel format, and
/// the colors that the sequence parameter set names.
fn two_parts(
    first: (&'static str, &'static str),
    second: (&'static str, &'static str),
) -> Vec<Part> {
    let mut parts = vec![part(160, 90, 1, 5), part(160, 90, 5, 9)];
    for (part, (pixel_format, colors)) in parts.iter_mut().zip([first, second]) {
        part.pixel_format = pixel_format;
        part.colors = colors;
    }
    parts
}

/// Pictures with 8 bits, 4:2:0, the limited range and BT.601. The parts name their colors, because FFmpeg
/// can give the pictures of a part without names those of the part beside it.
const PLAIN: (&str, &str) = ("yuv420p", "matrix_coefficients=6:video_full_range_flag=0");

/// [`PLAIN`] in the full range.
const FULL: (&str, &str) = ("yuvj420p", "matrix_coefficients=6:video_full_range_flag=1");

/// [`PLAIN`] with other chroma.
const CHROMA: (&str, &str) = ("yuv422p", PLAIN.1);

/// A new path for an output in `directory`.
fn new_output(directory: &TestDirectory) -> PathBuf {
    directory.path.join(format!("{}.mkv", next_run_id()))
}

/// Prepare an export of `pieces` from `source`, in milliseconds of the source.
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

/// Check that the command of `prepared` is the one of a source without a change: no input keeps its graph,
/// and no chain has a scaler or a fit step.
fn check_the_plain_command(prepared: &PreparedExport, name: &str) {
    assert!(!kept(prepared).contains(&true), "{name}");
    assert_eq!(prepared.plan.sources[0].fit, None, "{name}");
    let mut texts = prepared.arguments.clone();
    let files = fs::read_dir(prepared.work.path()).unwrap();
    texts.extend(files.filter_map(|file| fs::read_to_string(file.unwrap().path()).ok()));
    for text in texts {
        assert!(!text.contains("reinit_filter"), "{name}: {text}");
        assert!(!text.contains("scale="), "{name}: {text}");
    }
}

/// The graph of the encoder of `prepared`, and its command without the output. Each path in `directory` is
/// relative to it.
fn command_of(prepared: &PreparedExport, directory: &Path) -> (String, Vec<String>) {
    let graph = fs::read_to_string(prepared.work.path().join(ENCODER_GRAPH_FILE)).unwrap();
    let (_output, others) = prepared.arguments.split_last().unwrap();
    let directory = directory.to_str().unwrap();
    let others = others.iter().map(|text| text.replace(directory, ""));
    (graph, others.collect())
}

#[test]
fn a_piece_across_a_change_of_the_colors_has_all_its_pictures() {
    let Some(tools) = tools_that_keep_the_colors() else {
        return;
    };
    let ten = ("yuv420p10le", PLAIN.1);
    let bt709 = ("yuv420p", "matrix_coefficients=1:video_full_range_flag=0");
    let every = [File::Ts, File::Flv];
    let copies = [File::CopiedTo("mp4"), File::CopiedTo("mkv")];
    std::thread::scope(|scope| {
        for (first, second, files) in [
            (PLAIN, ten, &every[..]),
            (ten, PLAIN, &copies),
            (PLAIN, CHROMA, &every),
            (PLAIN, FULL, &every),
            (PLAIN, bt709, &every),
        ] {
            let tools = &tools;
            scope.spawn(move || {
                for &file in files {
                    let directory = TestDirectory::new();
                    let parts = two_parts(first, second);
                    let source = write_source(&tools.0, &directory.path, &parts, file);
                    for (pieces, wanted) in [
                        (&[(3_000, 7_000)][..], &[true][..]),
                        (&[(2_000, 3_000), (4_000, 6_000)], &[false, true]),
                        (&[(4_000, 6_000), (7_000, 8_000)], &[true, false]),
                        (
                            &[(7_000, 8_000), (4_000, 6_000), (2_000, 3_000)],
                            &[false, true, false],
                        ),
                    ] {
                        let name = format!("{first:?} {second:?} {file:?} {pieces:?}");
                        let output = new_output(&directory);
                        let prepared = prepared(tools, &directory, &source, pieces, &output);
                        assert_eq!(kept(&prepared), wanted, "{name}");
                        assert_eq!(prepared.plan.sources[0].fit, None, "{name}");
                        run_for_a_minute(prepared).unwrap();
                        let length = pieces.iter().map(|(from, to)| to - from).sum();
                        let output = Output::of(tools, &output, length);
                        check(&name, &output, &parts, pieces, (160, 90));
                    }
                }
            });
        }
    });
}

#[test]
fn only_a_piece_with_pictures_of_both_colors_changes_its_command() {
    let Some(tools) = tools_that_keep_the_colors() else {
        return;
    };
    let one = 1_000 / i64::from(RATE);
    for file in [File::Ts, File::Flv, File::CopiedTo("mp4")] {
        let directory = TestDirectory::new();
        let parts = two_parts(PLAIN, CHROMA);
        let source = write_source(&tools.0, &directory.path, &parts, file);
        let steady_directory = TestDirectory::new();
        let steady_parts = two_parts(PLAIN, PLAIN);
        let steady = write_source(&tools.0, &steady_directory.path, &steady_parts, file);
        for (pieces, wanted) in [
            (&[(3_000, 5_000 - one)][..], false),
            // The export decodes the picture at the Out point.
            (&[(3_000, 5_000)], true),
            (&[(5_000 - one, 7_000)], true),
            // The input starts in front of the change, and its piece behind it.
            (&[(5_000, 7_000)], false),
            (&[(6_000, 8_000)], false),
            (&[(2_000, 4_000), (6_000, 8_000)], false),
            (&[(6_000, 8_000), (2_000, 4_000)], false),
        ] {
            let name = format!("{file:?} {pieces:?}");
            let output = new_output(&directory);
            let prepared = prepared(&tools, &directory, &source, pieces, &output);
            assert_eq!(kept(&prepared).contains(&true), wanted, "{name}");
            if !wanted {
                check_the_plain_command(&prepared, &name);
            }
            // The two sources differ only in the colors of their second part.
            let request = request_for(&tools, &steady, pieces, &new_output(&steady_directory));
            let stage = PreparationStageCell::default();
            let steady = real_preparation(&tools, &steady_directory, &request, &stage);
            let (graph, command) = command_of(&prepared, &directory.path);
            let (steady_graph, steady_command) = command_of(&steady, &steady_directory.path);
            assert_eq!(graph == steady_graph, !wanted, "{name}");
            // The slices of an FLV have numbers of bytes, so they differ.
            if file != File::Flv {
                assert_eq!(command == steady_command, !wanted, "{name}");
            }
            run_for_a_minute(prepared).unwrap();
            let length = pieces.iter().map(|(from, to)| to - from).sum();
            let output = Output::of(&tools, &output, length);
            check(&name, &output, &parts, pieces, (160, 90));
        }
    }
}

#[test]
fn each_piece_of_an_input_across_a_change_keeps_the_graph() {
    let Some(tools) = tools_that_keep_the_colors() else {
        return;
    };
    let directory = TestDirectory::new();
    let parts = two_parts(PLAIN, CHROMA);
    let source = write_source(&tools.0, &directory.path, &parts, File::Ts);
    // With more pieces than inputs, one input gives all of them, because they are in source order: 40
    // pieces of one picture in front of the piece across the change, and the others behind it.
    let one = 1_000 / i64::from(RATE);
    let singles = |from: i64, count: usize| {
        let starts = (0..).map(move |at| from + at * one).take(count);
        starts.map(|start| (start, start + one))
    };
    let mut pieces: Vec<_> = singles(2_000, 40).collect();
    pieces.push((4_000, 6_000));
    pieces.extend(singles(6_000, MAX_EXPORT_INPUTS - 40));
    let output = new_output(&directory);
    let prepared = prepared(&tools, &directory, &source, &pieces, &output);
    assert_eq!(kept(&prepared), vec![true; pieces.len()]);
    let options = prepared.arguments.iter();
    let options = options.filter(|text| text.starts_with("-reinit_filter"));
    assert_eq!(options.count(), 1);
    run_for_a_minute(prepared).unwrap();
    let length = pieces.iter().map(|(from, to)| to - from).sum();
    let output = Output::of(&tools, &output, length);
    check("many pieces", &output, &parts, &pieces, (160, 90));
}

#[test]
fn a_change_that_ffmpeg_converts_wrong_leaves_the_command_as_it_is() {
    let Some(tools) = real_tools() else {
        return;
    };
    let across = [(3_000, 7_000)];
    let directory = TestDirectory::new();
    // The H.264 decoder keeps the name of the full range behind the change.
    let parts = two_parts(FULL, PLAIN);
    let source = write_source(&tools.0, &directory.path, &parts, File::Ts);
    let prepared_one = prepared(
        &tools,
        &directory,
        &source,
        &across,
        &new_output(&directory),
    );
    check_the_plain_command(&prepared_one, "from the full range");
    // FFmpeg puts filters that turn the pictures in front of the chain. The probe reports no turn for the
    // smaller angle.
    for degrees in ["90", "10"] {
        let directory = TestDirectory::new();
        let source = write_source(
            &tools.0,
            &directory.path,
            &two_parts(PLAIN, CHROMA),
            File::Ts,
        );
        let turned = turned_by(&tools.0, &source, degrees);
        let prepared = prepared(
            &tools,
            &directory,
            &turned,
            &across,
            &new_output(&directory),
        );
        assert_eq!(kept(&prepared), [false], "{degrees}");
    }
}

/// One part names its matrix or its range, and the other one does not. FFmpeg converts nothing between
/// them, so a graph that stays would give wrong colors without an error (ADR 105 measurements 5 and 9).
#[test]
fn a_change_between_a_part_with_names_and_one_without_them_leaves_the_command_as_it_is() {
    let Some(tools) = real_tools() else {
        return;
    };
    let named = "matrix_coefficients=1:video_full_range_flag=0";
    let no_matrix = "matrix_coefficients=2:video_full_range_flag=0";
    // Without a value for the filter, the stream names nothing. So the first two pairs differ in the matrix
    // alone, and the others in the range alone. In the last pair, the H.264 decoder keeps the range of the
    // first part, so FFmpeg sees no change.
    std::thread::scope(|scope| {
        for (first, second) in [
            (no_matrix, named),
            (named, no_matrix),
            ("", no_matrix),
            (no_matrix, ""),
        ] {
            let tools = &tools;
            scope.spawn(move || {
                let directory = TestDirectory::new();
                let mut parts = [part(160, 90, 1, 9), part(160, 90, 9, 13)];
                parts[0].colors = first;
                parts[1].colors = second;
                // With the pictures that the decoder holds back, the read can find the change too early.
                for part in &mut parts {
                    part.x264 = "bframes=3:b-adapt=0";
                }
                let source = write_source(&tools.0, &directory.path, &parts, File::Ts);
                for pieces in [
                    &[(7_000, 11_000)][..],
                    // The read can find the change in the first piece, and the input of the second one
                    // passes the change in front of its In point.
                    &[(5_000, 7_800), (10_000, 12_000)],
                    &[(8_000, 10_000), (10_400, 12_000)],
                ] {
                    let output = new_output(&directory);
                    let prepared = prepared(tools, &directory, &source, pieces, &output);
                    let name = format!("{first:?} {second:?} {pieces:?}");
                    check_the_plain_command(&prepared, &name);
                }
            });
        }
    });
}

#[test]
fn an_export_without_a_piece_across_a_change_does_not_ask_for_the_version() {
    let Some(tools) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let parts = two_parts(PLAIN, CHROMA);
    let source = write_source(&tools.0, &directory.path, &parts, File::Ts);
    let turned = turned_by(&tools.0, &source, "90");
    let probes = [&source, &turned].map(|path| ffmpeg::probe_media(&tools.1, path).unwrap());
    // The first input reads `source`, and the second one `turned`.
    let input = |number| ExportInput {
        source: number,
        pieces: vec![number],
    };
    let inputs = InputAssignment::from_inputs(vec![input(0), input(1)]);
    let pieces = [(2_000, 3_000), (3_000, 4_000)];
    let output = new_output(&directory);
    let prepared = prepared(&tools, &directory, &source, &pieces, &output);
    let mut plan = prepared.plan.clone();
    let mut settled = |across: &[usize], is_known: &dyn Fn() -> bool| {
        let across = across.iter().copied().collect();
        settle_changed_colors(&across, &inputs, &probes, is_known, &mut plan);
        [0, 1].map(|piece: usize| plan.segments[piece].keeps_graph)
    };
    let never = || panic!("a process starts");
    assert_eq!(settled(&[], &never), [false, false]);
    // The source of this input has a display matrix.
    assert_eq!(settled(&[1], &never), [false, false]);
    assert_eq!(settled(&[0, 1], &|| false), [false, false]);
    assert_eq!(settled(&[0, 1], &|| true), [true, false]);
}

#[test]
fn the_read_gives_no_parts_when_the_colors_change_outside_of_the_pieces() {
    let Some(tools) = real_tools() else {
        return;
    };
    let directory = TestDirectory::new();
    let source = write_source(
        &tools.0,
        &directory.path,
        &two_parts(PLAIN, CHROMA),
        File::Ts,
    );
    let probe = ffmpeg::probe_media(&tools.1, &source).unwrap();
    let found_for = |pieces: &[(i64, i64)], for_frame: bool| {
        let piece = |&(from, to): &(i64, i64)| SegmentBoundary {
            source: 0,
            in_pts: Pts::new(from),
            out_pts: Pts::new(to),
        };
        let request = PictureReadRequest {
            executables: &real_executables(&tools),
            source: &source,
            probe: &probe,
            inputs: &[pieces.iter().map(piece).collect()],
            for_frame,
            crops_on_the_left: &|| false,
            cancel: &AtomicBool::new(false),
            stage: &PreparationStageCell::default(),
        };
        read_pictures(request, |_| Some(1_000)).unwrap()
    };
    let count_for = |pieces: [(i64, i64); 2]| {
        let pieces = pieces.map(|(from, to)| (from * 90, to * 90));
        let found = found_for(&pieces, false);
        (found.formats.len(), found.colors.len())
    };
    assert_eq!(count_for([(2_000, 4_000), (6_000, 8_000)]), (0, 0));
    assert_eq!(count_for([(2_000, 3_000), (4_000, 6_000)]), (0, 2));
    // The piece of an image ends one tick behind its time, so the change can be at that Out point (ADR 104).
    let change = 5_000 * 90;
    for at in [change - 3_600, change - 1, change] {
        assert!(found_for(&[(at, at + 1)], true).formats.is_empty(), "{at}");
    }
}

#[cfg(unix)]
#[test]
fn an_ffmpeg_that_is_not_known_leaves_the_command_as_it_is() {
    use std::os::unix::fs::PermissionsExt;
    let Some(tools) = tools_that_keep_the_colors() else {
        return;
    };
    let directory = TestDirectory::new();
    let parts = two_parts(PLAIN, CHROMA);
    let source = write_source(&tools.0, &directory.path, &parts, File::Ts);
    let program = directory.path.join("ffmpeg");
    let real = tools.0.display();
    for (version, wanted) in [("9.1", true), ("9.0", false), ("9.2", false)] {
        let answer = format!("echo 'ffmpeg version {version} Copyright'; exit 0");
        let script = format!("case \"$*\" in *-version*) {answer};; esac\nexec '{real}' \"$@\"");
        fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        let other = (program.clone(), tools.1.clone());
        let output = new_output(&directory);
        let prepared = prepared(&other, &directory, &source, &[(3_000, 7_000)], &output);
        assert_eq!(kept(&prepared), [wanted], "{version}");
        if !wanted {
            check_the_plain_command(&prepared, version);
        }
    }
}

/// The mean of the red, the green and the blue of each picture of `path` from `from` to `to` seconds of its
/// own time, as FFmpeg converts them by the colors that the pictures name.
fn means(ffmpeg: &Path, path: &Path, from: f64, to: f64) -> Vec<[f64; 3]> {
    let filter =
        format!("trim={from}:{to},scale=flags=accurate_rnd+full_chroma_int,format=gbrp16le");
    let answer = crate::procutil::command_without_console(ffmpeg)
        .args(["-nostdin", "-v", "error", "-copyts", "-i"])
        .arg(path)
        .args(["-map", "0:v", "-vf", &filter, "-fps_mode", "passthrough"])
        .args(["-f", "rawvideo", "-"])
        .output()
        .unwrap();
    assert!(answer.status.success());
    let plane = 64 * 64 * 2;
    let mean = |plane: &[u8]| {
        let samples = plane
            .chunks(2)
            .map(|two| u16::from_le_bytes([two[0], two[1]]));
        samples.map(f64::from).sum::<f64>() / 4_096.0 / 257.0
    };
    // The planes have the order green, blue, red.
    let picture = |bytes: &[u8]| [2, 0, 1].map(|index| mean(&bytes[index * plane..][..plane]));
    answer.stdout.chunks(3 * plane).map(picture).collect()
}

#[test]
fn a_saturated_color_is_right_on_both_sides_of_a_change() {
    let Some(tools) = tools_that_keep_the_colors() else {
        return;
    };
    let limited = "out_range=tv:out_color_matrix=smpte170m,format=yuv420p";
    // Each part converts the same red to its own colors, and its stream names them. The colors of the
    // second part would be 9 levels or more away from this red without the conversion.
    for second in [
        "out_range=tv:out_color_matrix=bt709,format=yuv420p",
        "out_range=pc:out_color_matrix=smpte170m,format=yuv420p",
        "out_range=pc:out_color_matrix=bt709,format=yuv422p10le",
    ] {
        let directory = TestDirectory::new();
        let mut joined = Vec::new();
        for (index, look) in [limited, second].iter().enumerate() {
            let own = directory.path.join(format!("{index}.ts"));
            let status = crate::procutil::command_without_console(&tools.0)
                .args(["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i"])
                .arg(format!(
                    "color=0xC83C28:s=64x64:r={RATE}:d=4,format=gbrp,scale={look}"
                ))
                .args([
                    "-c:v",
                    "libx264",
                    "-preset",
                    "ultrafast",
                    "-crf",
                    "5",
                    "-g",
                    "25",
                ])
                .args(["-output_ts_offset", &(1 + 4 * index).to_string()])
                .args(["-muxdelay", "0", "-muxpreload", "0"])
                .arg(&own)
                .status()
                .unwrap();
            assert!(status.success());
            joined.extend(fs::read(own).unwrap());
        }
        let source = directory.path.join("source.ts");
        fs::write(&source, joined).unwrap();
        for pixel_format in ["yuv420p", "yuv420p10le"] {
            let name = format!("{second} to {pixel_format}");
            let output = new_output(&directory);
            let mut preset = sample_preset("active");
            preset.container = Container::Mkv;
            preset.pixel_format = pixel_format.to_owned();
            let request = real_request(
                &tools.1,
                &[&source],
                &[(0, 3_000, 7_000)],
                preset,
                ExportStreams::VideoOnly,
                &output,
            );
            let stage = PreparationStageCell::default();
            let prepared = real_preparation(&tools, &directory, &request, &stage);
            assert_eq!(kept(&prepared), [true], "{name}");
            run_for_a_minute(prepared).unwrap();
            let found = means(&tools.0, &output, 0.0, 4.0);
            assert_eq!(found.len(), 100, "{name}");
            for (index, picture) in found.iter().enumerate() {
                for (found, wanted) in picture.iter().zip([200.0, 60.0, 40.0]) {
                    let distance = (found - wanted).abs();
                    assert!(distance < 3.0, "{name}: picture {index} has {picture:?}");
                }
            }
        }
    }
}
