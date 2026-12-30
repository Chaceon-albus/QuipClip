use super::*;
use crate::ffmpeg::preview::arguments::{
    flv_pcm_arguments, flv_remux_arguments, seek_pcm_arguments, seek_remux_arguments, AudioMode,
    SeekContainer, PCM_SAMPLE_RATE,
};
use crate::ffmpeg::preview::registry::Lane;
use crate::flv::test_support::TestDirectory;
use std::path::PathBuf;

mod audio_tracks;
mod flv_writer;
mod processes;
mod size_headers;

/// A sink that keeps what it receives and acknowledges each piece at once.
struct Recorder {
    bytes: Mutex<Vec<u8>>,
    /// Where each piece starts in `bytes`.
    starts: Mutex<Vec<usize>>,
    end: Mutex<Option<EndMessage>>,
    handle: Mutex<Option<Arc<WindowHandle>>>,
}

impl Recorder {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            bytes: Mutex::new(Vec::new()),
            starts: Mutex::new(Vec::new()),
            end: Mutex::new(None),
            handle: Mutex::new(None),
        })
    }

    fn wait_end(&self) -> EndMessage {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(message) = self.end.lock().unwrap().clone() {
                return message;
            }
            assert!(Instant::now() < deadline, "the window did not end");
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl WindowSink for Recorder {
    fn chunk(&self, bytes: Vec<u8>) -> bool {
        let len = bytes.len() as u64;
        let mut all = self.bytes.lock().unwrap();
        self.starts.lock().unwrap().push(all.len());
        all.extend(bytes);
        if let Some(handle) = &*self.handle.lock().unwrap() {
            handle.credit.release(len);
        }
        true
    }

    fn end(&self, message: &EndMessage) {
        *self.end.lock().unwrap() = Some(message.clone());
    }
}

/// The ffmpeg of this machine, or `None`, in which case the test does nothing.
fn ffmpeg() -> Option<PathBuf> {
    let mut directories: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    directories.push(PathBuf::from("/opt/homebrew/bin"));
    directories.push(PathBuf::from("/usr/local/bin"));
    let name = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    directories
        .into_iter()
        .map(|directory| directory.join(name))
        .find(|candidate| candidate.is_file())
}

/// A 12 s FLV of 30 fps H.264 with a GOP of 2 s and AAC, made by ffmpeg.
fn sample_flv(ffmpeg: &Path, dir: &TestDirectory) -> PathBuf {
    let path = dir.path.join("sample.flv");
    let status = command_without_console(ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=30",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000",
            "-t",
            "12",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-bf",
            "2",
            "-g",
            "60",
            "-c:a",
            "aac",
            "-f",
            "flv",
        ])
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    path
}

fn slice(source: &Arc<FlvSource>, offset: u64, dts: i64, limit_ms: i64) -> FlvSlice {
    FlvSlice {
        source: source.clone(),
        head: source.head_bytes_at(offset),
        start_offset: offset,
        start_dts: dts,
        limit_ms,
        limit_bytes: 64 * 1024 * 1024,
    }
}

fn handle() -> Arc<WindowHandle> {
    Arc::new(WindowHandle::new(
        1,
        Lane::Video,
        Arc::new(AtomicBool::new(false)),
    ))
}

/// Refuse the start of the thread `name` once both pid files exist, so each process is known
/// before the error path ends it.
#[cfg(unix)]
fn refuse_after_pids(
    name: &str,
    pids: &[PathBuf],
) -> crate::ffmpeg::capabilities::smoke::refused::Refusal {
    use crate::ffmpeg::capabilities::smoke::{pid_child, refused};
    let pids = pids.to_vec();
    refused::refuse(name, move || {
        for pid in &pids {
            let _ = pid_child::await_pid(pid);
        }
    })
}

fn write_file(dir: &TestDirectory, bytes: &[u8]) -> Arc<FlvSource> {
    let path = dir.path.join("synthetic.flv");
    std::fs::write(&path, bytes).unwrap();
    Arc::new(FlvSource::open(&path, None).unwrap())
}

/// Write the window of `source` from `offset` at `dts`, up to `limit_ms`.
fn window_from(
    source: &Arc<FlvSource>,
    offset: u64,
    dts: i64,
    limit_ms: i64,
) -> (WriterOutcome, Vec<u8>) {
    let mut video = Vec::new();
    let outcome = write_slice(
        &slice(source, offset, dts, limit_ms),
        &mut video,
        None::<Vec<u8>>,
        &AtomicBool::new(false),
        &AtomicBool::new(false),
    );
    (outcome, video)
}
