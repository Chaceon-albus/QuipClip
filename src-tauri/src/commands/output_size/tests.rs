use super::*;
use crate::commands::export::tests::changed_size::{export, part, write_source, File, Part};
use crate::commands::export::tests::{real_tools, sample_preset, TestDirectory};
use crate::ffmpeg::export::ExportSlot;
use crate::ffmpeg::ExecutableOrigin;
use crate::time::Pts;
#[cfg(unix)]
use std::time::Instant;

fn stopped(flag: &AtomicBool) -> bool {
    flag.load(Ordering::SeqCst)
}

#[test]
fn a_later_read_stops_the_one_before_and_an_earlier_one_does_not_start() {
    let reads = OutputSizeReads::default();
    let first = reads.begin(10).unwrap();
    assert!(!stopped(&first));
    let second = reads.begin(20).unwrap();
    assert!(stopped(&first));
    // The requests of a page can come in another order.
    assert!(reads.begin(15).is_none());
    assert!(!stopped(&second));
}

#[test]
fn a_stop_counts_for_each_read_with_a_smaller_number() {
    let reads = OutputSizeReads::default();
    // The stop comes in front of the request that it stops.
    reads.stop_below(11);
    assert!(reads.begin(10).is_none());
    let read = reads.begin(20).unwrap();
    reads.stop_below(12);
    assert!(!stopped(&read));
    reads.stop_below(21);
    assert!(stopped(&read));
}

#[test]
fn the_exit_stops_the_read_and_refuses_each_later_one() {
    let reads = OutputSizeReads::default();
    let read = reads.begin(10).unwrap();
    reads.close_for_exit();
    assert!(stopped(&read));
    assert!(reads.begin(20).is_none());
}

/// A run that keeps its slot in the test.
struct Run(Arc<Mutex<Vec<ExportSlot>>>);

impl WaitingRun for Run {
    fn start(self: Box<Self>, slot: ExportSlot) {
        self.0.lock().unwrap().push(slot);
    }

    fn withdraw(self: Box<Self>) {}
}

#[test]
fn no_read_runs_beside_an_export() {
    let registry = Arc::new(ExportRegistry::default());
    let reads = OutputSizeReads::default();
    let slots = Arc::new(Mutex::new(Vec::new()));
    let read = begin_read(&reads, &registry, 10).unwrap();
    let submission = submit_run(&registry, &reads, "1-1", Box::new(Run(Arc::clone(&slots))));
    assert!(matches!(submission, Submission::Started));
    assert!(stopped(&read));
    let refused = begin_read(&reads, &registry, 20).unwrap_err();
    assert_eq!(refused.code, ExportErrorCode::Canceled);
    // The slot is free again.
    slots.lock().unwrap().clear();
    assert!(begin_read(&reads, &registry, 30).is_ok());
}

/// The request for the pieces `pieces` of `source`, in ticks, with the resolution of the source.
fn request_of(source: &Path, pieces: &[(i64, i64)]) -> OutputSizeRequest {
    let pieces: Vec<_> = pieces
        .iter()
        .map(|(from, to)| {
            serde_json::json!({ "sourceId": "a", "inPts": from.to_string(), "outPts": to.to_string() })
        })
        .collect();
    let request = serde_json::json!({
        "sources": [{ "id": "a", "path": source }],
        "segmentCount": pieces.len(),
        "pieces": pieces,
        "preset": sample_preset("size"),
        "sequence": 1,
    });
    serde_json::from_value(request).unwrap()
}

fn read_with(
    directory: &TestDirectory,
    tools: FfmpegPaths,
    request: OutputSizeRequest,
    stop: &AtomicBool,
    limit: Duration,
) -> Result<Option<Resolution>, ExportCommandError> {
    let read = SizeRead {
        request,
        app_data_directory: directory.path.join("app"),
        cache_directory: directory.path.join("cache"),
        preview_windows: Arc::new(PreviewWindows::default()),
    };
    output_size(read, stop, limit, move |_: &Path| Ok(tools))
}

#[test]
fn the_request_crosses_in_camel_case_and_refuses_another_field() {
    let request = request_of(Path::new("/a.ts"), &[(90, 180)]);
    assert_eq!(request.pieces[0].in_pts, Pts::new(90));
    assert_eq!((request.segment_count, request.sequence), (1, 1));
    let other =
        serde_json::json!({ "sources": [], "pieces": [], "segmentCount": 0, "streams": "" });
    assert!(serde_json::from_value::<OutputSizeRequest>(other).is_err());
}

/// With a real ffmpeg: the parts have the sizes 160x90, 320x180 and 160x120. A source with the first
/// part alone has no change, so its export needs no canvas. An export of the same pieces, with its
/// audio, writes a file of the size in the answer.
#[test]
fn the_answer_is_the_size_of_the_file_that_the_export_writes() {
    let Some(tools) = real_tools() else {
        return;
    };
    let (ffmpeg, ffprobe) = &tools;
    let parts = [
        part(160, 90, 1, 5),
        part(320, 180, 5, 9),
        part(160, 120, 9, 21),
    ];
    let size = |w: u32, h: u32| Some(Resolution { w, h });
    let changed = [
        // The parts behind the piece are in the read, but not in the export.
        (&[(2, 4)][..], size(160, 90)),
        (&[(2, 7)], size(320, 180)),
        (&[(2, 4), (18, 20)], size(160, 120)),
        (&[(18, 20)], size(160, 120)),
    ];
    let same = [(&[(2, 4)][..], None)];
    let check = |file: File, parts: &[Part], cases: &[(&[(i64, i64)], Option<Resolution>)]| {
        let directory = TestDirectory::new();
        let source = write_source(ffmpeg, &directory.path, parts, file);
        let base = ffmpeg::probe_media(ffprobe, &source).unwrap();
        let ticks = base.video_time_base.den() / base.video_time_base.num();
        for (pieces, expected) in cases {
            let times = |unit: i64| -> Vec<_> {
                let times = pieces.iter().map(|(from, to)| (from * unit, to * unit));
                times.collect()
            };
            let paths = FfmpegPaths {
                ffmpeg: ffmpeg.clone(),
                ffprobe: ffprobe.clone(),
                origin: ExecutableOrigin::Path,
            };
            let answer = read_with(
                &directory,
                paths,
                request_of(&source, &times(ticks)),
                &AtomicBool::new(false),
                READ_LIMIT,
            );
            let answer = answer.unwrap();
            assert_eq!(answer, *expected, "{file:?}: {pieces:?}");
            let (_, output) = export(&tools, &directory, &source, &times(1_000));
            // Without an answer, the size at the start of the file stays.
            let shown = answer.map_or((base.width, base.height), |size| (size.w, size.h));
            let written = (output.width as u32, output.height as u32);
            assert_eq!(written, shown, "{file:?}: {pieces:?}");
        }
    };
    std::thread::scope(|scope| {
        for file in [File::Ts, File::Flv] {
            scope.spawn(move || check(file, &parts, &changed));
            scope.spawn(move || check(file, &parts[..1], &same));
        }
    });
}

/// The export goes on when it does not know the pictures of a source. The dialog must then read again.
#[cfg(unix)]
#[test]
fn a_read_without_the_pictures_of_a_source_fails() {
    use std::os::unix::fs::PermissionsExt;
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    let parts = [part(160, 90, 1, 5), part(320, 180, 5, 21)];
    for (file, refused) in [
        // The decode of the keyframes of a file and of a slice, and each read of a slice.
        (File::Ts, "*skip_frame*"),
        (File::Flv, "*skip_frame*"),
        (File::Flv, "*concat:*"),
        (File::Flv, "nothing"),
    ] {
        let directory = TestDirectory::new();
        let source = write_source(&ffmpeg, &directory.path, &parts, file);
        let base = ffmpeg::probe_media(&ffprobe, &source).unwrap();
        let ticks = base.video_time_base.den() / base.video_time_base.num();
        let program = directory.path.join("ffprobe");
        let real = ffprobe.display();
        let script =
            format!("#!/bin/sh\ncase \"$*\" in {refused}) exit 1;; esac\nexec '{real}' \"$@\"\n");
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let tools = FfmpegPaths {
            ffmpeg: ffmpeg.clone(),
            ffprobe: program,
            origin: ExecutableOrigin::Path,
        };
        let request = request_of(&source, &[(16 * ticks, 18 * ticks)]);
        let answer = read_with(
            &directory,
            tools,
            request,
            &AtomicBool::new(false),
            READ_LIMIT,
        );
        let answer = answer.map_err(|error| error.code);
        let wanted = if refused == "nothing" {
            Ok(Some(Resolution { w: 320, h: 180 }))
        } else {
            Err(ExportErrorCode::FfprobeProcessFailed)
        };
        assert_eq!(answer, wanted, "{file:?} {refused}");
    }
}

/// An ffprobe that never answers.
#[cfg(unix)]
#[test]
fn a_read_ends_at_its_limit_and_on_a_stop() {
    use std::os::unix::fs::PermissionsExt;
    let directory = TestDirectory::new();
    let source = directory.path.join("source.mp4");
    std::fs::write(&source, b"no video").unwrap();
    let ffprobe = directory.path.join("ffprobe");
    std::fs::write(&ffprobe, "#!/bin/sh\nexec sleep 600\n").unwrap();
    std::fs::set_permissions(&ffprobe, std::fs::Permissions::from_mode(0o755)).unwrap();
    let tools = FfmpegPaths {
        ffmpeg: directory.path.join("ffmpeg"),
        ffprobe,
        origin: ExecutableOrigin::Path,
    };
    let started = Instant::now();
    let read = |stop: &AtomicBool, limit: Duration| {
        let request = request_of(&source, &[(0, 90_000)]);
        read_with(&directory, tools.clone(), request, stop, limit)
            .unwrap_err()
            .code
    };
    let late = read(&AtomicBool::new(false), Duration::from_millis(200));
    assert_eq!(late, ExportErrorCode::PreparationTimedOut);
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(200));
            stop.store(true, Ordering::SeqCst);
        });
        assert_eq!(read(&stop, READ_LIMIT), ExportErrorCode::Canceled);
    });
    assert!(started.elapsed() < Duration::from_secs(9));
}
