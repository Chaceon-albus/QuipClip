use super::*;
use crate::flv::growth;
use crate::flv::table::ConfigTag;
use crate::flv::test_support::{FlvBuilder, TestDirectory, MONO_44K, STEREO_48K};
use crate::mcp::decode::tests::{changed, facts, source};
use crate::mcp::decode::{decode_with, finish, Request, Source};
use serde_json::json;
use std::fs;
use std::io::Write;
use std::time::Duration;

/// The data of the configurations in front of the reconnect of [`reconnected`], and behind it.
const OLD_VIDEO: [u8; 9] = [0x17, 0, 0, 0, 0, 1, 0x64, 0, 1];
const NEW_VIDEO: [u8; 9] = [0x17, 0, 0, 0, 0, 1, 0x64, 0, 2];
const OLD_AUDIO: [u8; 4] = [0xAF, 0, STEREO_48K[0], STEREO_48K[1]];
const NEW_AUDIO: [u8; 4] = [0xAF, 0, MONO_44K[0], MONO_44K[1]];

/// A recording of 60 s with a keyframe each 2 s, and the offset of each keyframe. Its index names all
/// of them. At 10 s, a reconnect changes the configuration of the video in front of the keyframe, and
/// the one of the audio behind it.
fn reconnected() -> (Vec<u8>, Vec<u64>) {
    let mut builder = FlvBuilder::new(true, true);
    let index = builder.metadata_with_index(30);
    builder.tag(9, 0, &OLD_VIDEO);
    builder.tag(8, 0, &OLD_AUDIO);
    let mut keys = Vec::new();
    for frame in 0..600_u32 {
        let time = frame * 100;
        let key = frame % 20 == 0;
        let reconnect = time == 10_000;
        if reconnect {
            builder.tag(9, time, &NEW_VIDEO);
        }
        let offset = builder.video(time, key, 0, 300);
        if key {
            keys.push(offset);
        }
        if reconnect {
            builder.tag(8, time, &NEW_AUDIO);
        }
        builder.audio(time, 80);
    }
    let times: Vec<f64> = (0..30_u32).map(|key| f64::from(key) * 2.0).collect();
    let positions: Vec<f64> = keys.iter().map(|&key| key as f64).collect();
    builder.rewrite_index(index, &times, &positions);
    (builder.finish(), keys)
}

fn open(directory: &TestDirectory, bytes: &[u8], stop: &Stop<'_>) -> Recording {
    let path = directory.path.join("source.flv");
    fs::write(&path, bytes).unwrap();
    let recording = Recording::open(&path, bytes.len() as u64, stop).unwrap();
    recording.unwrap()
}

fn seconds(seconds: i64) -> Rational {
    Rational::new(seconds, 1).unwrap()
}

fn holds(head: &[u8], config: &[u8]) -> bool {
    head.windows(config.len()).any(|part| part == config)
}

#[test]
fn a_slice_far_behind_a_reconnect_has_the_new_configurations() {
    let (bytes, keys) = reconnected();
    let directory = TestDirectory::new();
    let cancel = AtomicBool::new(false);
    let stop = Stop::new(&cancel, Duration::from_secs(60));
    let recording = open(&directory, &bytes, &stop);

    // The index leads past the reconnect, and the reader then still knows only the old ones.
    let (located, _) = recording.source.locate(45_000, None).unwrap();
    assert_eq!(located.method, LocateMethod::Index);
    let stale = recording.source.head_bytes_at(located.keyframe.offset);
    assert!(holds(&stale, &OLD_VIDEO) && holds(&stale, &OLD_AUDIO));

    let late = recording.slice(seconds(50), &stop).unwrap();
    assert_eq!((late.offset, late.start_ms), (keys[22], Some(44_000)));
    assert!(holds(&late.head, &NEW_VIDEO) && holds(&late.head, &NEW_AUDIO));
    assert!(!holds(&late.head, &OLD_VIDEO) && !holds(&late.head, &OLD_AUDIO));

    // The next picture of the same request needs no second scan of that part.
    let same = BTreeSet::from([late.offset]);
    let again = recording.source.scan_configs(&same, &KINDS, None).unwrap();
    assert_eq!((again.bytes_read, again.unread), (0, None));

    // A slice in front of the reconnect keeps the old ones, although the reader knows the new ones.
    let early = recording.slice(seconds(12), &stop).unwrap();
    assert_eq!((early.offset, early.start_ms), (keys[3], Some(6_000)));
    assert!(holds(&early.head, &OLD_VIDEO) && holds(&early.head, &OLD_AUDIO));
}

#[test]
fn a_slice_behind_a_damaged_tag_is_refused() {
    let (mut bytes, keys) = reconnected();
    // A wrong stream id makes the header of the keyframe at 8 s invalid. So the scan ends there and
    // does not find the reconnect.
    bytes[keys[4] as usize + 9] = 7;
    let directory = TestDirectory::new();
    let cancel = AtomicBool::new(false);
    let stop = Stop::new(&cancel, Duration::from_secs(60));
    let recording = open(&directory, &bytes, &stop);

    let late = recording.slice(seconds(50), &stop);
    assert_eq!(late.err(), Some(Failure::DecodeFailed));
    // No part in front of this slice is damaged.
    let early = recording.slice(seconds(12), &stop).unwrap();
    assert_eq!(early.start_ms, Some(6_000));
}

const LONG: Duration = Duration::from_secs(60);

/// The new file `name` with `bytes`, as the main window names it.
fn imported(directory: &TestDirectory, name: &str, bytes: &[u8]) -> Source {
    let path = directory.path.join(name);
    fs::write(&path, bytes).unwrap();
    let times = json!({ "startPts": "0", "endPts": "60000", "formatStartTime": null });
    source(&changed(facts(&path), &times))
}

/// How a request for the picture at `at_ms` ends. `meanwhile` runs behind the first check of the file.
/// No FFmpeg is there, so `Unavailable` says that the reader gave the slice.
fn request(
    film: &Source,
    at_ms: u64,
    recent: &RecentRecording,
    meanwhile: impl FnOnce(&AtomicBool),
) -> Failure {
    let cancel = AtomicBool::new(false);
    let picture = Request::Frames {
        times_ms: vec![at_ms],
        max_edge: 512,
    };
    let stop = Stop::new(&cancel, LONG);
    let output = decode_with(film, &picture, recent, stop, || {
        meanwhile(&cancel);
        Some(Path::new(&film.path).with_file_name("no-ffmpeg"))
    });
    output.unwrap_err()
}

/// [`request`] with no event.
fn read(film: &Source, at_ms: u64, recent: &RecentRecording) -> Failure {
    request(film, at_ms, recent, |_| {})
}

/// Write the stream id of the tag at `offset`, where only 0 is valid. The file keeps its size and time.
fn set_stream_id(film: &Source, offset: u64, id: u8) {
    let time = fs::metadata(&film.path).unwrap().modified().unwrap();
    let mut file = File::options().write(true).open(&film.path).unwrap();
    file.seek(SeekFrom::Start(offset + 9)).unwrap();
    file.write_all(&[id]).unwrap();
    file.set_modified(time).unwrap();
}

fn append(film: &Source) {
    let mut file = File::options().append(true).open(&film.path).unwrap();
    file.write_all(&[0; 100]).unwrap();
}

impl RecentRecording {
    pub(in crate::mcp) fn is_empty(&self) -> bool {
        self.lock().known.is_none()
    }

    /// Keep a small recording, as a request does.
    pub(in crate::mcp) fn fill(&self) {
        let directory = TestDirectory::new();
        let film = imported(&directory, "a.flv", &reconnected().0);
        assert_eq!(read(&film, 12_000, self), Failure::Unavailable);
        assert!(!self.is_empty());
    }

    fn revision(&self) -> Option<Revision> {
        let place = self.lock();
        place.known.as_ref().map(|(revision, _)| revision.clone())
    }
}

#[test]
fn a_request_goes_on_where_the_last_ones_stopped() {
    let (bytes, keys) = reconnected();
    let directory = TestDirectory::new();
    let film = imported(&directory, "a.flv", &bytes);
    let recent = RecentRecording::default();

    // This scan ends at the keyframe at 34 s.
    assert_eq!(read(&film, 40_000, &recent), Failure::Unavailable);
    // The end of the time keeps that part. This time is over from the start, so the speed of the disk
    // does not matter.
    let known = recent.take(&film.revision()).unwrap();
    let cancel = AtomicBool::new(false);
    let over = Stop::new(&cancel, Duration::ZERO);
    let late = known.slice(seconds(50), &over).err();
    assert_eq!(late, Some(Failure::Timeout));
    let output = Err(Failure::Timeout);
    let late = finish(film.revision(), Some(known), &recent, &over, output);
    assert_eq!(late, Err(Failure::Timeout));
    assert_eq!(recent.revision(), Some(film.revision()));

    // Only a scan that reads that part again finds this damage.
    set_stream_id(&film, keys[4], 7);
    assert_eq!(read(&film, 50_000, &recent), Failure::Unavailable);
    let other = RecentRecording::default();
    assert_eq!(read(&film, 50_000, &other), Failure::DecodeFailed);
    assert!(other.is_empty());

    // The scan read the rest, and it knows the configurations behind the reconnect.
    let known = recent.take(&film.revision()).unwrap();
    let late = BTreeSet::from([keys[22]]);
    let again = known.source.scan_configs(&late, &KINDS, None).unwrap();
    assert_eq!((again.bytes_read, again.unread), (0, None));
    let head = known.source.head_bytes_at(keys[22]);
    assert!(holds(&head, &NEW_VIDEO) && holds(&head, &NEW_AUDIO));
}

#[test]
fn a_canceled_request_keeps_nothing() {
    let (bytes, _) = reconnected();
    let directory = TestDirectory::new();
    let film = imported(&directory, "a.flv", &bytes);
    let recent = RecentRecording::default();
    assert_eq!(read(&film, 40_000, &recent), Failure::Unavailable);
    let canceled = request(&film, 50_000, &recent, |cancel| {
        cancel.store(true, Ordering::SeqCst);
    });
    assert_eq!(canceled, Failure::Canceled);
    assert!(recent.is_empty());

    // The cancel can also come after the reads, which then ended in another way.
    assert_eq!(read(&film, 40_000, &recent), Failure::Unavailable);
    let known = recent.take(&film.revision());
    assert!(known.is_some());
    let cancel = AtomicBool::new(true);
    let stop = Stop::new(&cancel, LONG);
    let output = Err(Failure::Timeout);
    let canceled = finish(film.revision(), known, &recent, &stop, output);
    assert_eq!(canceled, Err(Failure::Canceled));
    assert!(recent.is_empty());
}

#[test]
fn a_recording_does_not_come_back_after_the_clear() {
    let (bytes, _) = reconnected();
    let directory = TestDirectory::new();
    let film = imported(&directory, "a.flv", &bytes);
    let recent = RecentRecording::default();
    assert_eq!(read(&film, 40_000, &recent), Failure::Unavailable);

    // The project changes while a request has the recording.
    let ended = request(&film, 50_000, &recent, |_| {
        assert!(recent.is_empty());
        recent.clear();
    });
    assert_eq!(ended, Failure::Unavailable);
    assert!(recent.is_empty());
    // A later request can still read, but it keeps nothing.
    assert_eq!(read(&film, 50_000, &recent), Failure::Unavailable);
    assert!(recent.is_empty());
}

#[test]
fn a_recording_that_needs_too_much_memory_is_not_kept() {
    let (bytes, _) = reconnected();
    let directory = TestDirectory::new();
    let recent = RecentRecording::default();
    let small = imported(&directory, "a.flv", &bytes);
    assert_eq!(read(&small, 12_000, &recent), Failure::Unavailable);

    let large = imported(&directory, "b.flv", &bytes);
    let other = RecentRecording::default();
    assert_eq!(read(&large, 12_000, &other), Failure::Unavailable);
    let known = other.take(&large.revision()).unwrap();
    known.source.record_config(ConfigTag {
        offset: bytes.len() as u64,
        kind: TagKind::Audio,
        bytes: vec![0; MAX_HELD_BYTES],
    });
    recent.keep(large.revision(), known);
    // The last one that fits stays.
    assert_eq!(recent.revision(), Some(small.revision()));
}

#[test]
fn a_recording_that_grows_keeps_its_progress() {
    let (bytes, keys) = reconnected();
    let directory = TestDirectory::new();
    let film = imported(&directory, "a.flv", &bytes);
    growth::remember(&film.revision(), Path::new(&film.path));
    let recent = RecentRecording::default();
    assert_eq!(read(&film, 40_000, &recent), Failure::Unavailable);

    set_stream_id(&film, keys[4], 7);
    append(&film);
    assert_eq!(read(&film, 50_000, &recent), Failure::Unavailable);
    let known = recent.take(&film.revision()).unwrap();
    assert_eq!(known.source.limit(), bytes.len() as u64);
}

#[test]
fn a_read_that_failed_starts_the_next_scan_again() {
    let (bytes, keys) = reconnected();
    let directory = TestDirectory::new();
    let film = imported(&directory, "a.flv", &bytes);
    let recent = RecentRecording::default();
    assert_eq!(read(&film, 40_000, &recent), Failure::Unavailable);

    // The damage lies behind the part that is read already.
    set_stream_id(&film, keys[20], 7);
    assert_eq!(read(&film, 50_000, &recent), Failure::DecodeFailed);
    assert!(recent.is_empty());
    set_stream_id(&film, keys[20], 0);
    assert_eq!(read(&film, 50_000, &recent), Failure::Unavailable);
    assert!(!recent.is_empty());
}

#[test]
fn a_file_that_changed_is_forgotten() {
    let (bytes, _) = reconnected();
    let directory = TestDirectory::new();
    let recent = RecentRecording::default();
    let known = || {
        let film = imported(&directory, "a.flv", &bytes);
        assert_eq!(read(&film, 40_000, &recent), Failure::Unavailable);
        assert!(!recent.is_empty());
        film
    };

    let film = known();
    append(&film);
    assert_eq!(read(&film, 50_000, &recent), Failure::SourceChanged);
    assert!(recent.is_empty());

    // The file changes during the request, which can also be canceled.
    for (cancels, failure) in [(false, Failure::SourceChanged), (true, Failure::Canceled)] {
        let film = known();
        let ended = request(&film, 50_000, &recent, |cancel| {
            append(&film);
            cancel.store(cancels, Ordering::SeqCst);
        });
        assert_eq!(ended, failure);
        assert!(recent.is_empty());
    }
}

#[test]
fn only_the_last_recording_is_kept_and_only_for_its_revision() {
    let (bytes, _) = reconnected();
    let directory = TestDirectory::new();
    let recent = RecentRecording::default();
    let first = imported(&directory, "a.flv", &bytes);
    assert_eq!(read(&first, 12_000, &recent), Failure::Unavailable);

    // A file of another kind does not take the place.
    let other = imported(&directory, "b.mkv", b"not a video");
    assert_eq!(read(&other, 12_000, &recent), Failure::Unavailable);
    assert_eq!(recent.revision(), Some(first.revision()));

    let second = imported(&directory, "c.flv", &bytes);
    assert_eq!(read(&second, 12_000, &recent), Failure::Unavailable);
    let revision = second.revision();
    let (mut larger, mut newer) = (revision.clone(), revision.clone());
    larger.size += 1;
    newer.mtime += 1;
    for wrong in [first.revision(), larger, newer] {
        assert!(recent.take(&wrong).is_none());
    }
    assert!(recent.take(&revision).is_some());
    assert!(recent.is_empty());
}
