use super::*;
use crate::flv::test_support::{
    avc_config_of, avc_sequence_set, avc_set, recording, sized_units, FlvBuilder, RecordingOptions,
    TestDirectory,
};
use std::cell::Cell;

fn write(dir: &TestDirectory, bytes: &[u8]) -> PathBuf {
    let path = dir.path.join("source.flv");
    std::fs::write(&path, bytes).unwrap();
    path
}

#[test]
fn locates_on_a_file_and_counts_the_bytes() {
    let recording = recording(&RecordingOptions {
        seconds: 600,
        ..RecordingOptions::default()
    });
    let dir = TestDirectory::new();
    let path = write(&dir, &recording.bytes);
    assert!(has_signature(&path).unwrap());
    let source = FlvSource::open(&path, None).unwrap();
    let (located, bytes_read) = source.locate(450_000, None).unwrap();
    let expected = recording
        .keyframes
        .iter()
        .rev()
        .find(|k| k.pts <= 450_000)
        .unwrap();
    assert_eq!(located.keyframe, *expected);
    assert!(bytes_read < recording.bytes.len() as u64 / 4);
    assert!(source.is_keyframe_at(expected.offset).unwrap());
    assert!(!source.is_keyframe_at(expected.offset + 1).unwrap());
}

#[test]
fn a_cold_locate_on_realistic_tags_stays_bounded_and_a_table_hit_reads_nothing() {
    // Tag sizes of a 1080p recording at about 14 Mbit/s: 50 KB keyframes, 20 KB frames,
    // 400-byte audio, with a GOP of 2 s.
    let recording = recording(&RecordingOptions {
        seconds: 40,
        keyframe_len: 50_000,
        frame_len: 20_000,
        audio_len: 400,
        ..RecordingOptions::default()
    });
    let dir = TestDirectory::new();
    let path = write(&dir, &recording.bytes);
    let source = FlvSource::open(&path, None).unwrap();
    let (cold, cold_bytes) = source.locate(25_000, None).unwrap();
    assert_eq!(cold.method, locate::LocateMethod::Bisection);
    assert!(
        cold_bytes < 16 * 1024 * 1024,
        "a cold locate read {cold_bytes} bytes"
    );
    let (hit, hit_bytes) = source.locate(24_500, None).unwrap();
    assert_eq!(hit.method, locate::LocateMethod::Table);
    assert_eq!(hit_bytes, 0);
}

#[test]
fn the_memory_of_a_source_counts_each_part_that_can_grow() {
    const LIMIT: usize = 100 * ENTRY_BYTES;
    let short = recording(&RecordingOptions::default());
    let dir = TestDirectory::new();
    let path = write(&dir, &short.bytes);
    let open = || FlvSource::open(&path, None).unwrap();
    assert!(open().holds_at_most(LIMIT));
    assert!(!open().holds_at_most(ENTRY_BYTES));

    // One configuration that comes again and again, and one that is large.
    let config = open().head().configs[0].clone();
    let repeated = open();
    let large = open();
    for offset in 1000..1100 {
        let config = config.clone();
        repeated.record_config(ConfigTag { offset, ..config });
    }
    assert!(!repeated.holds_at_most(LIMIT));
    large.record_config(ConfigTag {
        offset: 1000,
        bytes: vec![0; LIMIT],
        ..config
    });
    assert!(!large.holds_at_most(LIMIT));

    let keyframes: Vec<KeyframeEntry> = (0..100)
        .map(|number| KeyframeEntry {
            offset: 1000 + number,
            dts: number as i64,
            pts: number as i64,
        })
        .collect();
    let many = open();
    many.record_run(&keyframes, false);
    assert!(!many.holds_at_most(LIMIT));

    let scattered = open();
    for number in 0..100 {
        let start = 1_000_000 + 10 * number;
        scattered.record_walked(start, start + 5);
    }
    assert!(!scattered.holds_at_most(LIMIT));

    let indexed = recording(&RecordingOptions {
        seconds: 120,
        gop_frames: 30,
        index: true,
        ..RecordingOptions::default()
    });
    let path = write(&dir, &indexed.bytes);
    let indexed = FlvSource::open(&path, None).unwrap();
    assert_eq!(indexed.head().index.as_ref().map(Vec::len), Some(120));
    assert!(!indexed.holds_at_most(LIMIT));
    assert!(indexed.holds_at_most(2 * LIMIT));
}

#[test]
fn a_canceled_locate_reports_canceled() {
    let recording = recording(&RecordingOptions {
        seconds: 120,
        ..RecordingOptions::default()
    });
    let dir = TestDirectory::new();
    let path = write(&dir, &recording.bytes);
    let source = FlvSource::open(&path, None).unwrap();
    let flag = Arc::new(AtomicBool::new(true));
    assert!(matches!(
        source.locate(90_000, Some(flag)),
        Err(FlvError::Canceled)
    ));
}

#[test]
fn the_head_of_a_window_after_a_reconnect_carries_the_new_configuration() {
    let mut builder = FlvBuilder::new(false, true);
    builder.avc_config(0, 1);
    for frame in 0..300u32 {
        builder.video(frame * 33, frame % 60 == 0, 0, 800);
    }
    let reconnect = builder.avc_config(10_000, 2);
    let mut late_key = 0;
    for frame in 0..300u32 {
        let offset = builder.video(10_000 + frame * 33, frame % 60 == 0, 0, 800);
        if frame == 120 {
            late_key = offset;
        }
    }
    let dir = TestDirectory::new();
    let path = write(&dir, &builder.finish());
    let source = FlvSource::open(&path, None).unwrap();
    // Before anything has read the middle, the head carries the first configuration.
    assert_eq!(source.configs_at(late_key)[0].offset, 13);
    source.rescan_configs(late_key, None).unwrap();
    assert_eq!(source.configs_at(late_key)[0].offset, reconnect);
    assert!(source.has_config_change());
    let head = source.head_bytes_at(late_key);
    let config = &source.configs_at(late_key)[0];
    assert!(head.ends_with(&config.bytes));
}

#[test]
fn a_rescan_reads_only_what_no_walk_read() {
    let mut builder = FlvBuilder::new(false, true);
    builder.avc_config(0, 1);
    for frame in 0..300u32 {
        builder.video(frame * 33, frame % 60 == 0, 0, 800);
    }
    let reconnect = builder.avc_config(10_000, 2);
    let mut late_key = 0;
    for frame in 0..300u32 {
        let offset = builder.video(10_000 + frame * 33, frame % 60 == 0, 0, 800);
        if frame == 120 {
            late_key = offset;
        }
    }
    let dir = TestDirectory::new();
    let path = write(&dir, &builder.finish());
    let full = FlvSource::open(&path, None)
        .unwrap()
        .rescan_configs(late_key, None)
        .unwrap()
        .bytes_read;

    let source = FlvSource::open(&path, None).unwrap();
    // A window read the first part up to the reconnect, so the scan reads the rest only.
    source.record_walked(source.head().first_frame_offset, reconnect);
    let scan = source.rescan_configs(late_key, None).unwrap();
    let partial = scan.bytes_read;
    assert!(partial > 0 && partial < full, "{partial} of {full} bytes");
    // The part that the window read counts as read.
    assert_eq!(scan.unread, None);
    assert_eq!(scan.found, 1);
    assert_eq!(source.configs_at(late_key)[0].offset, reconnect);
    // The scan walked the range itself, so a second scan reads nothing.
    let nothing = ConfigScan {
        found: 0,
        bytes_read: 0,
        unread: None,
    };
    assert_eq!(source.rescan_configs(late_key, None).unwrap(), nothing);
}

#[test]
fn a_rescan_records_only_what_it_read() {
    let mut builder = FlvBuilder::new(false, true);
    builder.avc_config(0, 1);
    let mut damaged_at = 0;
    for frame in 0..300u32 {
        let offset = builder.video(frame * 33, frame % 60 == 0, 0, 800);
        if frame == 100 {
            damaged_at = offset;
        }
    }
    let late_key = builder.video(10_000, true, 0, 800);
    let mut bytes = builder.finish();
    // A wrong stream id makes the tag header invalid, so the walk stops there.
    bytes[damaged_at as usize + 9] = 7;
    let dir = TestDirectory::new();
    let path = write(&dir, &bytes);

    let source = FlvSource::open(&path, None).unwrap();
    let first_tag = source.head().first_tag_offset();
    let scan = source.rescan_configs(late_key, None).unwrap();
    assert_eq!(source.knowledge().walked, vec![(first_tag, damaged_at)]);
    // The answer shows the part behind the damaged tag, and so does a second scan, which finds
    // the same tag again. In front of the damage, the scan is complete.
    assert_eq!(scan.unread, Some(late_key));
    let unread = |offset| source.rescan_configs(offset, None).unwrap().unread;
    assert_eq!(unread(late_key), Some(late_key));
    assert_eq!(unread(damaged_at), None);

    // A scan that is canceled before its first read records nothing, so the next scan reads.
    let other = FlvSource::open(&path, None).unwrap();
    let canceled = Arc::new(AtomicBool::new(true));
    assert!(matches!(
        other.rescan_configs(late_key, Some(canceled)),
        Err(FlvError::Canceled)
    ));
    assert!(other.rescan_configs(late_key, None).unwrap().bytes_read > 0);
}

/// A file whose reads fail with `error` from the offset `end` on.
struct FailsFrom {
    file: FileSource,
    end: u64,
    error: fn() -> io::Error,
}

impl ByteSource for FailsFrom {
    fn len(&self) -> u64 {
        self.file.len()
    }

    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        if offset >= self.end {
            return Err((self.error)());
        }
        self.file.read_at(offset, buf)
    }
}

#[test]
fn a_scan_that_stops_keeps_what_it_read_and_the_next_one_goes_on_from_there() {
    let mut builder = FlvBuilder::new(false, true);
    builder.avc_config(0, 1);
    let mut change = 0;
    let mut frames = Vec::new();
    for frame in 0..600u32 {
        if frame == 100 {
            change = builder.avc_config(frame * 33, 2);
        }
        frames.push(builder.video(frame * 33, frame % 60 == 0, 0, 800));
    }
    let late_key = builder.video(20_000, true, 0, 800);
    let dir = TestDirectory::new();
    let path = write(&dir, &builder.finish());
    let whole = FlvSource::open(&path, None).unwrap();
    let whole = whole.rescan_configs(late_key, None).unwrap().bytes_read;

    let canceled: fn() -> io::Error = || io::Error::other(reader::Canceled);
    let failed: fn() -> io::Error = || io::Error::other("the share is gone");
    for error in [canceled, failed] {
        let source = FlvSource::open(&path, None).unwrap();
        let mut file = FailsFrom {
            file: source.file(None).unwrap(),
            end: frames[400],
            error,
        };
        let stopped = source.walk_gaps(&source.unread_gaps(late_key, &[]), &mut file);
        assert_eq!(
            matches!(stopped, Err(FlvError::Canceled)),
            is_canceled(&error())
        );
        assert!(stopped.is_err());
        // The change in front of the stop counts, and the part behind the stop stays unread.
        assert_eq!(source.configs_at(late_key)[0].offset, change);
        assert_eq!(source.unread_gaps(late_key, &[]), [(frames[400], late_key)]);

        let next = source.rescan_configs(late_key, None).unwrap();
        assert_eq!(next.unread, None);
        assert_eq!(next.found, 0);
        let read = next.bytes_read;
        assert!(read > 0 && read < whole / 2, "{read} of {whole} bytes");
    }
}

#[test]
fn a_damaged_part_in_front_of_a_later_configuration_leaves_the_scan_complete() {
    let mut builder = FlvBuilder::new(false, true);
    builder.avc_config(0, 1);
    let mut frames = Vec::new();
    for frame in 0..300u32 {
        if frame == 200 {
            builder.avc_config(frame * 33, 2);
        }
        frames.push(builder.video(frame * 33, frame % 60 == 0, 0, 800));
    }
    let late_key = builder.video(10_000, true, 0, 800);
    let mut bytes = builder.finish();
    bytes[frames[100] as usize + 9] = 7;
    let dir = TestDirectory::new();
    let source = FlvSource::open(&write(&dir, &bytes), None).unwrap();
    // The walk from the first configuration stops at the damaged tag.
    let first = source.rescan_configs(late_key, None).unwrap();
    assert_eq!(first.unread, Some(late_key));
    // A window that started behind the damage read a part up to the second configuration. So
    // the scan starts again behind that part and finds the configuration itself. What lies in
    // front of it no longer matters at the late keyframe.
    source.record_walked(frames[150], frames[180]);
    let scan = source.rescan_configs(late_key, None).unwrap();
    assert_eq!(scan.found, 1);
    assert_eq!(scan.unread, None);
    // At a keyframe in front of that configuration, the damaged part still counts.
    let earlier = source.rescan_configs(frames[180], None).unwrap();
    assert_eq!(earlier.unread, Some(frames[180]));
}

const OTHER_AAC: [u8; 4] = [0xAF, 0, 0x12, 0x08];
const BOTH: [TagKind; 2] = [TagKind::Video, TagKind::Audio];

/// The head of the slice of an export that starts at `offset`, with video and audio.
fn slice_head(source: &FlvSource, offset: u64) -> SliceHead {
    let behind = source.configs_behind(&BTreeSet::from([offset]), &BOTH, None);
    let mut heads = source.slice_heads(&behind.unwrap());
    heads.by_offset.remove(&offset).unwrap()
}

#[test]
fn the_head_of_a_slice_gives_its_configurations_and_the_order_of_its_streams() {
    let mut builder = FlvBuilder::new(true, true);
    // The audio comes first in this file, so FFmpeg numbers it first.
    builder.aac_config(0);
    builder.avc_config(0, 1);
    for frame in 0..60u32 {
        builder.video(frame * 33, frame % 30 == 0, 0, 800);
        builder.audio(frame * 33, 80);
    }
    // A reconnect writes the configuration of the video again, and the new one of the audio
    // only behind the keyframe.
    builder.avc_config(2_000, 1);
    let late_key = builder.video(2_000, true, 0, 800);
    builder.tag(8, 2_000, &OTHER_AAC);
    builder.audio(2_000, 80);
    let dir = TestDirectory::new();
    let source = FlvSource::open(&write(&dir, &builder.finish()), None).unwrap();
    source.rescan_configs(late_key, None).unwrap();

    let start = slice_head(&source, source.head().first_frame_offset);
    let late = slice_head(&source, late_key);
    for head in [&start, &late] {
        assert_eq!(head.stream_order, [TagKind::Audio, TagKind::Video]);
    }
    assert_eq!(start.audio_config(), Some(&[0xAF, 0, 0x11, 0x90][..]));
    assert_eq!(late.audio_config(), Some(&OTHER_AAC[..]));
    assert!(!late.same_configs(&start));
    assert_eq!(late.bytes, source.window_head(late_key, None).unwrap());
}

#[test]
fn a_head_takes_a_change_of_a_kind_that_the_file_head_does_not_hold() {
    // The file does not announce its audio, so the walk of the file head ends at the first
    // keyframe and does not see the audio.
    let mut builder = FlvBuilder::new(false, true);
    builder.avc_config(0, 1);
    builder.video(0, true, 0, 800);
    builder.aac_config(33);
    builder.audio(33, 80);
    // The audio changes behind the late keyframe.
    let late_key = builder.video(2_000, true, 0, 800);
    builder.tag(8, 2_000, &OTHER_AAC);
    builder.audio(2_000, 80);
    let dir = TestDirectory::new();
    let source = FlvSource::open(&write(&dir, &builder.finish()), None).unwrap();
    let of_file_head = &source.head().configs;
    assert!(of_file_head.iter().all(|c| c.kind == TagKind::Video));
    source.rescan_configs(late_key, None).unwrap();
    let late = slice_head(&source, late_key);
    assert_eq!(late.audio_config(), Some(&OTHER_AAC[..]));
    // The head has the audio behind the video, and so does the order of the streams.
    assert_eq!(late.stream_order, BOTH);
}

#[test]
fn a_window_waits_only_for_the_kinds_with_a_configuration_in_front_of_it() {
    // A slice of an export takes the configurations of both files. A window at the start of the
    // file stops at its first frames, as before.
    let mut mp3_first = FlvBuilder::new(true, true);
    mp3_first.tag(8, 0, &[0x2F, 1, 2, 3]);
    let video_behind = mp3_first.avc_config(0, 1);
    mp3_first.video(0, true, 0, 300);
    let mut key_first = FlvBuilder::new(true, true);
    key_first.avc_config(0, 1);
    key_first.video(0, true, 0, 300);
    let audio_behind = key_first.aac_config(0);
    key_first.audio(0, 80);
    for (builder, behind, in_front) in [(mp3_first, video_behind, 0), (key_first, audio_behind, 1)]
    {
        let dir = TestDirectory::new();
        let source = FlvSource::open(&write(&dir, &builder.finish()), None).unwrap();
        let start = source.head().first_frame_offset;
        assert!(behind > start);
        let known = source.configs_at(start);
        assert_eq!(known.len(), in_front);
        let window = source.window_head(start, None).unwrap();
        assert_eq!(window, source.head_bytes_at(start));
        let slice = slice_head(&source, start);
        assert_eq!(slice.configs.len(), in_front + 1);
        assert!(slice.configs.values().any(|c| c.offset == behind));
    }
}

#[test]
fn a_slice_behind_the_start_of_the_file_reads_64_tags_at_most() {
    // The first audio configuration is the tag with this number of the walk, whose first tag is
    // the keyframe at the start of the slice. That keyframe lies behind the part of the file
    // that the walk of the file head reads.
    for (number, found) in [(64, true), (65, false)] {
        let mut builder = FlvBuilder::new(false, true);
        builder.avc_config(0, 1);
        for frame in 0..90u32 {
            builder.video(frame * 33, frame == 0, 0, 50_000);
        }
        let late_key = builder.video(3_000, true, 0, 800);
        assert!(late_key > HEAD_WALK_BYTES);
        for frame in 2..number {
            builder.video(3_000 + frame * 33, false, 0, 800);
        }
        builder.aac_config(6_000);
        builder.audio(6_000, 80);
        let dir = TestDirectory::new();
        let source = FlvSource::open(&write(&dir, &builder.finish()), None).unwrap();
        let head = slice_head(&source, late_key);
        assert_eq!(head.audio_config().is_some(), found, "tag {number}");
    }
}

#[test]
fn a_slice_near_the_start_of_the_file_reads_4096_tags_at_most() {
    // The first audio configuration is the tag with this number of the walk, whose first tag is
    // the keyframe at the start of the slice.
    for (number, found) in [(4_096, true), (4_097, false)] {
        let mut builder = FlvBuilder::new(false, true);
        builder.avc_config(0, 1);
        for frame in 1..number {
            builder.video(frame, frame == 1, 0, 20);
        }
        assert!(builder.aac_config(number) < HEAD_WALK_BYTES);
        builder.audio(number, 80);
        let dir = TestDirectory::new();
        let source = FlvSource::open(&write(&dir, &builder.finish()), None).unwrap();
        let head = slice_head(&source, source.head().first_frame_offset);
        assert_eq!(head.audio_config().is_some(), found, "tag {number}");
    }
}

/// A file that keeps the offset and the length of each read.
struct KeepsReads {
    file: FileSource,
    reads: Vec<(u64, usize)>,
}

impl ByteSource for KeepsReads {
    fn len(&self) -> u64 {
        self.file.len()
    }

    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        self.reads.push((offset, buf.len()));
        self.file.read_at(offset, buf)
    }
}

#[test]
fn the_walks_of_many_slices_read_each_tag_once() {
    // The audio ends after half a second. So each walk goes on up to the end of the first
    // 4 MiB, or up to the damaged tag, and it passes the second video configuration.
    let mut builder = FlvBuilder::new(true, true);
    builder.avc_config(0, 1);
    builder.aac_config(0);
    let (mut keys, mut damage) = (Vec::new(), 0);
    for frame in 0..3_600u32 {
        let key = frame % 15 == 0;
        if frame == 2_000 {
            builder.avc_config(frame * 33, 2);
        }
        let offset = builder.video(frame * 33, key, 0, 1_180);
        if key {
            keys.push(offset);
        }
        if frame == 3_000 {
            damage = offset;
        }
        if frame < 15 {
            builder.audio(frame * 33, 80);
        }
    }
    let whole = builder.finish();
    let mut damaged = whole.clone();
    damaged[damage as usize..damage as usize + 11].fill(0xEE);
    for (bytes, stop) in [(whole, HEAD_WALK_BYTES - 2_000), (damaged, damage)] {
        let dir = TestDirectory::new();
        let source = FlvSource::open(&write(&dir, &bytes), None).unwrap();
        let mut file = KeepsReads {
            file: source.file(None).unwrap(),
            reads: Vec::new(),
        };
        let offsets: BTreeSet<u64> = keys[2..88].iter().copied().collect();
        let behind = source.configs_behind_in(&mut file, &offsets, &BOTH, &|| false);
        assert_eq!(behind.unwrap().len(), 86);
        let (read, size) = (file.file.bytes_read(), bytes.len() as u64);
        assert!(read <= size, "{read} bytes of a file of {size}");
        assert!(file.reads.iter().any(|(offset, _)| *offset >= stop));
        let distinct: BTreeSet<&(u64, usize)> = file.reads.iter().collect();
        assert_eq!(distinct.len(), file.reads.len());
    }
}

#[test]
fn a_walk_without_time_leaves_the_head_of_its_slice_to_the_table() {
    // The audio changes behind the keyframe of each of the two slices.
    let changes = [[0xAF, 0, 0x12, 0x08], [0xAF, 0, 0x13, 0x90]];
    let mut builder = FlvBuilder::new(true, true);
    builder.avc_config(0, 1);
    builder.aac_config(0);
    let mut keys = Vec::new();
    for frame in 0..600u32 {
        let time = frame * 33;
        let offset = builder.video(time, frame % 60 == 0, 0, 800);
        if frame % 60 == 0 {
            keys.push(offset);
        }
        match frame {
            120 => _ = builder.tag(8, time, &changes[0]),
            480 => _ = builder.tag(8, time, &changes[1]),
            _ => {}
        }
        builder.audio(time, 80);
    }
    let dir = TestDirectory::new();
    let path = write(&dir, &builder.finish());
    let (first, second) = (keys[2], keys[8]);
    let start = [0xAF, 0, 0x11, 0x90];
    // The clock of the test lets the walks read this number of tags. A walk ends behind three:
    // the keyframe, the configuration and the audio.
    for (tags, audio) in [
        (0, [start, start]),
        (1, [start, start]),
        // The first walk recorded its change, which is in force at the second slice.
        (2, [changes[0], changes[0]]),
        (3, [changes[0], changes[0]]),
        (6, changes),
    ] {
        let source = FlvSource::open(&path, None).unwrap();
        let mut file = KeepsReads {
            file: source.file(None).unwrap(),
            reads: Vec::new(),
        };
        let looks = Cell::new(0);
        let over = || looks.replace(looks.get() + 1) >= tags;
        let offsets = BTreeSet::from([first, second]);
        let behind = source.configs_behind_in(&mut file, &offsets, &BOTH, &over);
        let behind = behind.unwrap();
        assert!(behind.keys().eq(&offsets));
        assert_eq!(file.reads.is_empty(), tags == 0);
        let reached = file.reads.iter().any(|(offset, _)| *offset >= second);
        assert_eq!(reached, tags > 3);
        let heads = source.slice_heads(&behind).by_offset;
        let found = [first, second].map(|offset| heads[&offset].audio_config().unwrap());
        assert_eq!(found, audio.each_ref().map(|data| &data[..]), "{tags} tags");
        if tags == 0 {
            for (offset, head) in &heads {
                assert_eq!(head.bytes, source.head_bytes_at(*offset));
            }
        }
    }
}

#[test]
fn a_scan_in_front_of_several_offsets_reads_each_block_once() {
    let recording = recording(&RecordingOptions::default());
    let dir = TestDirectory::new();
    let path = write(&dir, &recording.bytes);
    let block = reader::BLOCK_LEN as u64;
    let keys: Vec<u64> = recording.keyframes.iter().map(|k| k.offset).collect();
    let offsets = BTreeSet::from([keys[2], keys[4], keys[7]]);
    assert!(offsets.iter().all(|offset| offset % block != 0));
    let source = FlvSource::open(&path, None).unwrap();
    let scan = source.scan_configs(&offsets, &BOTH, None).unwrap();
    assert_eq!(scan.unread, None);
    // From the first block of the file up to the one that holds the last tag in front of the
    // last offset.
    assert_eq!(scan.bytes_read, keys[7].div_ceil(block) * block);
}

#[test]
fn a_slice_gets_the_same_configurations_beside_other_slices_as_alone() {
    // A new video configuration comes in the gap of the audio, which ends with a new audio
    // configuration. The damaged tag lies between the two, and between two slices.
    for (damaged, gops) in [(false, 1..=6), (true, 6..=6)] {
        let mut builder = FlvBuilder::new(true, true);
        builder.avc_config(0, 1);
        builder.aac_config(0);
        let (mut keys, mut damage) = (Vec::new(), 0);
        for frame in 0..600u32 {
            let (time, key) = (frame * 33, frame % 60 == 0);
            if frame == 240 {
                builder.avc_config(time, 2);
            }
            if frame == 400 {
                builder.tag(8, time, &OTHER_AAC);
            }
            let offset = builder.video(time, key, 0, 800);
            if key {
                keys.push(offset);
            }
            if frame == 330 {
                damage = offset as usize;
            }
            if !(30..400).contains(&frame) {
                builder.audio(time, 80);
            }
        }
        let mut bytes = builder.finish();
        if damaged {
            bytes[damage..damage + 11].fill(0xEE);
        }
        let dir = TestDirectory::new();
        let path = write(&dir, &bytes);
        let behind = |offsets: &[u64]| {
            let source = FlvSource::open(&path, None).unwrap();
            let offsets = offsets.iter().copied().collect();
            source.configs_behind(&offsets, &BOTH, None).unwrap()
        };
        let together = behind(&keys[1..8]);
        let mut alone = ConfigsBehind::new();
        for key in &keys[1..8] {
            alone.extend(behind(&[*key]));
        }
        assert_eq!(together, alone);
        let found = together.iter().filter(|(_, configs)| !configs.is_empty());
        let found: Vec<u64> = found.map(|(offset, _)| *offset).collect();
        assert_eq!(found, keys[gops]);
        assert_eq!(together[&keys[6]][&TagKind::Audio].data(), OTHER_AAC);
    }
}

#[test]
fn all_heads_of_a_source_come_from_one_state_of_the_table() {
    // The change of the audio is also the first audio configuration in the second file.
    for first in [Some(vec![0xAF, 0, 0x11, 0x90]), None] {
        check_heads_with_a_change_behind_the_walks(first);
    }
}

fn check_heads_with_a_change_behind_the_walks(first: Option<Vec<u8>>) {
    let mut builder = FlvBuilder::new(true, true);
    builder.avc_config(0, 1);
    if let Some(first) = &first {
        builder.tag(8, 0, first);
    }
    let mut keys = Vec::new();
    let mut change = 0;
    for frame in 0..300u32 {
        if frame == 100 {
            change = builder.tag(8, frame * 33, &OTHER_AAC);
        }
        let offset = builder.video(frame * 33, frame % 60 == 0, 0, 800);
        if frame % 60 == 0 {
            keys.push(offset);
        }
        builder.audio(frame * 33, 80);
    }
    let dir = TestDirectory::new();
    let source = FlvSource::open(&write(&dir, &builder.finish()), None).unwrap();
    // A window of the preview, or a scan, records the change in front of both slices when their
    // walks have ended. No walk passes it.
    let offsets = BTreeSet::from([keys[2], keys[4]]);
    let behind = source.configs_behind(&offsets, &BOTH, None).unwrap();
    assert!(!source.has_config_change());
    let mut file = source.file(None).unwrap();
    let tag = scan::read_tag(&mut file, change).unwrap().unwrap();
    source.record_config(scan::read_config(&mut file, &tag).unwrap());
    let heads = source.slice_heads(&behind);
    assert_eq!(heads.by_offset.len(), 2);
    for head in heads.by_offset.values() {
        assert_eq!(head.audio_config(), Some(&OTHER_AAC[..]));
    }
    assert_eq!(heads.first_audio, first.or(Some(OTHER_AAC.to_vec())));
}

#[test]
fn a_scan_starts_at_the_first_frame_when_a_kind_that_needs_a_configuration_has_none() {
    let mut builder = FlvBuilder::new(true, true);
    builder.avc_config(0, 1);
    let (mut early, mut audio, mut video, mut late_key) = (0, 0, 0, 0);
    for frame in 0..600u32 {
        if frame == 30 {
            audio = builder.aac_config(frame * 33);
        }
        if frame == 300 {
            video = builder.avc_config(frame * 33, 1);
        }
        let offset = builder.video(frame * 33, frame % 60 == 0, 0, 800);
        match frame {
            10 => early = offset as usize,
            540 => late_key = offset,
            _ => {}
        }
        builder.audio(frame * 33, 80);
    }
    let mut bytes = builder.finish();
    let dir = TestDirectory::new();
    let path = write(&dir, &bytes);
    let open_file = |path: &Path| {
        let source = FlvSource::open(path, None).unwrap();
        // A locate passed the second video configuration, and nothing else.
        let mut file = source.file(None).unwrap();
        let tag = scan::read_tag(&mut file, video).unwrap().unwrap();
        source.record_config(scan::read_config(&mut file, &tag).unwrap());
        source
    };
    let open = || open_file(&path);
    // The preview, and an export of MP3 or without audio, scan from that configuration on.
    let late = BTreeSet::from([late_key]);
    for needed in [&[][..], &[TagKind::Video]] {
        let source = open();
        let scan = source.scan_configs(&late, needed, None).unwrap();
        assert_eq!(scan.unread, None);
        assert_eq!(scan.found, 1);
        assert!(source.knowledge().walked.contains(&(video, late_key)));
    }
    let rescan = open().rescan_configs(late_key, None).unwrap();
    assert_eq!(rescan.unread, None);

    let source = open();
    let start = source.head().first_frame_offset;
    assert_eq!(source.unread_gaps(late_key, &BOTH), [(start, late_key)]);
    // A part that a window read counts as read, and a second scan has nothing left.
    source.record_walked(video, late_key);
    assert_eq!(source.unread_gaps(late_key, &BOTH), [(start, video)]);
    let scan = source.scan_configs(&late, &BOTH, None).unwrap();
    assert_eq!(scan.unread, None);
    let offsets: Vec<u64> = source
        .configs_at(late_key)
        .iter()
        .map(|c| c.offset)
        .collect();
    assert_eq!(offsets, [audio, video]);
    let again = source.scan_configs(&late, &BOTH, None).unwrap();
    assert_eq!((again.found, again.bytes_read), (0, 0));
    // A damaged tag in front of the first audio configuration hides it, also when the part from
    // the second video configuration on was read.
    bytes[early..early + 11].fill(0xEE);
    let other = TestDirectory::new();
    let source = open_file(&write(&other, &bytes));
    source.record_walked(video, late_key);
    let scan = |needed| source.scan_configs(&late, needed, None).unwrap();
    assert_eq!(scan(&BOTH).unread, Some(late_key));
    assert_eq!(scan(&[TagKind::Video]).unread, None);
    // In front of the first audio configuration, a scan from the first frame is complete too.
    let audio = BTreeSet::from([audio]);
    let early = open().scan_configs(&audio, &BOTH, None).unwrap();
    assert_eq!(early.unread, None);
    assert_eq!(early.found, 0);
}

#[test]
fn a_configuration_that_comes_again_does_not_change_the_head() {
    let mut builder = FlvBuilder::new(false, true);
    builder.avc_config(0, 1);
    builder.video(0, true, 0, 800);
    builder.avc_config(5_000, 1);
    let late_key = builder.video(5_000, true, 0, 800);
    let dir = TestDirectory::new();
    let source = FlvSource::open(&write(&dir, &builder.finish()), None).unwrap();
    source.rescan_configs(late_key, None).unwrap();
    let start = slice_head(&source, source.head().first_frame_offset);
    let late = slice_head(&source, late_key);
    // The two tags differ in their timestamps only.
    assert_ne!(start.bytes, late.bytes);
    assert!(start.same_configs(&late));
    assert_eq!(start.audio_config(), None);
}

#[test]
fn the_walked_ranges_join_and_leave_gaps() {
    let mut ranges = Vec::new();
    add_range(&mut ranges, 100, 200);
    add_range(&mut ranges, 300, 400);
    add_range(&mut ranges, 50, 60);
    add_range(&mut ranges, 70, 70);
    assert_eq!(ranges, vec![(50, 60), (100, 200), (300, 400)]);
    add_range(&mut ranges, 200, 300);
    add_range(&mut ranges, 55, 120);
    assert_eq!(ranges, vec![(50, 400)]);

    let ranges = vec![(100, 200), (300, 400)];
    assert_eq!(
        uncovered(&ranges, 0, 500),
        vec![(0, 100), (200, 300), (400, 500)]
    );
    assert_eq!(uncovered(&ranges, 150, 350), vec![(200, 300)]);
    assert_eq!(uncovered(&ranges, 100, 200), Vec::<(u64, u64)>::new());
    assert_eq!(uncovered(&ranges, 210, 290), vec![(210, 290)]);
    assert_eq!(uncovered(&[], 10, 20), vec![(10, 20)]);
    assert_eq!(uncovered(&ranges, 20, 20), Vec::<(u64, u64)>::new());
}

#[test]
fn a_restored_table_answers_without_reads() {
    let recording = recording(&RecordingOptions {
        seconds: 60,
        ..RecordingOptions::default()
    });
    let dir = TestDirectory::new();
    let path = write(&dir, &recording.bytes);
    let first = FlvSource::open(&path, None).unwrap();
    first.locate(31_000, None).unwrap();
    let (saved, non_monotonic) = first.take_changed().unwrap();
    assert!(!non_monotonic);

    let second = FlvSource::open(&path, None).unwrap();
    second.restore(&saved, non_monotonic);
    let (located, bytes_read) = second.locate(30_200, None).unwrap();
    assert_eq!(located.method, locate::LocateMethod::Table);
    assert_eq!(bytes_read, 0);
}

#[test]
fn a_canceled_first_locate_leaves_the_samples_for_the_next_one() {
    let (bytes, keys) = crate::flv::test_support::restart_recording();
    let dir = TestDirectory::new();
    let path = write(&dir, &bytes);
    let source = FlvSource::open(&path, None).unwrap();
    let flag = Arc::new(AtomicBool::new(true));
    assert!(matches!(
        source.locate(40_000, Some(flag)),
        Err(FlvError::Canceled)
    ));
    let (located, _) = source.locate(40_000, None).unwrap();
    assert!(located.non_monotonic);
    let expected = keys
        .iter()
        .rev()
        .find(|(part, _, pts)| *part == 0 && *pts <= 40_000)
        .unwrap();
    assert_eq!(located.keyframe.offset, expected.1);
    let (_, non_monotonic) = source.take_changed().unwrap();
    assert!(non_monotonic);
}

#[test]
fn a_keyframe_before_a_truncated_last_tag_is_a_resume_point() {
    let recording = recording(&RecordingOptions::default());
    let mut bytes = recording.bytes.clone();
    bytes.truncate(bytes.len() - 50);
    let dir = TestDirectory::new();
    let path = write(&dir, &bytes);
    let source = FlvSource::open(&path, None).unwrap();
    let last = recording.keyframes.last().unwrap();
    assert!(source.is_keyframe_at(last.offset).unwrap());
}

#[test]
fn a_file_without_the_signature_is_not_flv() {
    let dir = TestDirectory::new();
    let path = write(&dir, b"\x00\x00\x00\x18ftypisom");
    assert!(!has_signature(&path).unwrap());
    assert!(matches!(
        FlvSource::open(&path, None),
        Err(FlvError::NotFlv)
    ));
    let short = write(&dir, b"FL");
    assert!(!has_signature(&short).unwrap());
}

/// A recording of 20 s with a keyframe each second, and the offset of each keyframe. `config`
/// gives the data of the configuration in front of the keyframe with that number, and `sets` the
/// parameter sets in it.
fn recording_of_sets(
    config: impl Fn(u32) -> Option<Vec<u8>>,
    sets: impl Fn(u32) -> Vec<Vec<u8>>,
) -> (Vec<u8>, Vec<u64>) {
    recording_with_units(config, sets, |_| Vec::new())
}

/// [`recording_of_sets`], where `early` gives the units in front of the last picture of each
/// second, which is no keyframe.
fn recording_with_units(
    config: impl Fn(u32) -> Option<Vec<u8>>,
    sets: impl Fn(u32) -> Vec<Vec<u8>>,
    early: impl Fn(u32) -> Vec<Vec<u8>>,
) -> (Vec<u8>, Vec<u64>) {
    let mut builder = FlvBuilder::new(true, true);
    let mut keys = Vec::new();
    for second in 0..20 {
        if let Some(data) = config(second) {
            builder.tag(9, second * 1000, &data);
        }
        let sets = sets(second);
        let mut units: Vec<&[u8]> = sets.iter().map(Vec::as_slice).collect();
        units.push(&[0x65, 1, 2, 3, 4, 5]);
        let units = sized_units(4, &units);
        keys.push(builder.video_units(second * 1000, true, 0, &units));
        builder.audio(second * 1000, 80);
        for frame in 1..4 {
            let early = if frame == 3 {
                early(second)
            } else {
                Vec::new()
            };
            let mut units: Vec<&[u8]> = early.iter().map(Vec::as_slice).collect();
            units.push(&[0x41, 7, 7]);
            let units = sized_units(4, &units);
            builder.video_units(second * 1000 + frame * 250, false, 0, &units);
        }
    }
    (builder.finish(), keys)
}

/// The walk of `ranges`, each the number of a keyframe and a time in seconds. The table knows the
/// configurations in front of each range, as behind the check of its slice.
fn walk_of(bytes: &[u8], keys: &[u64], ranges: &[(usize, i64)]) -> VideoWalk {
    let dir = TestDirectory::new();
    let source = FlvSource::open(&write(&dir, bytes), None).unwrap();
    let ranges: Vec<(u64, i64)> = ranges
        .iter()
        .map(|&(key, goal)| (keys[key], goal * 1000))
        .collect();
    for (offset, _) in &ranges {
        source.rescan_configs(*offset, None).unwrap();
    }
    source.video_walk(&ranges, None).unwrap()
}

#[test]
fn a_walk_that_a_damaged_tag_ends_proves_nothing() {
    let one = avc_config_of(4, &[&avc_set(1)]);
    let first = |second: u32| (second == 0).then(|| one.clone());
    let (whole, keys) = recording_of_sets(first, |_| Vec::new());
    let walk = |bytes: &[u8], goal: i64| {
        let dir = TestDirectory::new();
        let source = FlvSource::open(&write(&dir, bytes), None).unwrap();
        let walk = source.video_walk(&[(keys[0], goal * 1000)], None).unwrap();
        (walk.steady, walk.ends[0])
    };
    assert_eq!(walk(&whole, 5), (true, Some(5_000)));
    assert_eq!(walk(&whole, 30), (true, None));
    // The recorder stopped inside the last tag.
    assert_eq!(walk(&whole[..whole.len() - 7], 30), (true, None));
    // No tag has the type 0.
    let mut damaged = whole.clone();
    damaged[usize::try_from(keys[10]).unwrap()] = 0;
    assert_eq!(walk(&damaged, 5), (true, Some(5_000)));
    assert_eq!(walk(&damaged, 15), (false, None));
}

#[test]
fn a_walk_tells_the_reader_nothing() {
    // Each second has a configuration of its own.
    let (bytes, keys) = recording_of_sets(
        |second| Some(avc_config_of(4, &[&sequence_set(0, second + 1)])),
        |_| Vec::new(),
    );
    let dir = TestDirectory::new();
    let source = FlvSource::open(&write(&dir, &bytes), None).unwrap();
    source.take_changed();
    let before = source.configs_at(u64::MAX);
    let walk = source.video_walk(&[(keys[0], 15_000)], None).unwrap();
    assert!(!walk.steady);
    let slices = ConfigsBehind::from([(keys[14], BTreeMap::new())]);
    assert!(source.proven_heads(&slices, None).unwrap().is_some());
    assert_eq!(source.configs_at(u64::MAX), before);
    assert!(source.take_changed().is_none());
    // A later scan skips no part that only these walks read.
    let scan = source.scan_configs(&BTreeSet::from([keys[14]]), &[TagKind::Video], None);
    assert_eq!(scan.unwrap().found, 14);
}

/// The data of the video configuration in the proven head of a slice from each keyframe of
/// `starts`, or `None` without a proof.
fn proven_configs(bytes: &[u8], starts: &[u64]) -> Option<Vec<Vec<u8>>> {
    let dir = TestDirectory::new();
    let source = FlvSource::open(&write(&dir, bytes), None).unwrap();
    let behind = starts.iter().map(|&start| (start, BTreeMap::new()));
    let heads = source.proven_heads(&behind.collect(), None).unwrap()?;
    let config = |start: &u64| {
        let head = &heads.by_offset[start];
        head.configs[&TagKind::Video].data().to_vec()
    };
    Some(starts.iter().map(config).collect())
}

#[test]
fn a_proven_head_has_the_configuration_in_front_of_its_slice() {
    let configs: Vec<Vec<u8>> = [1, 2]
        .map(|columns| avc_config_of(4, &[&sequence_set(0, columns)]))
        .into();
    let (first, second) = (&configs[0], &configs[1]);
    // A change, and a change back. The reader knows none of them.
    let changes = |at: u32| match at {
        0 | 10 => Some(first.clone()),
        4 => Some(second.clone()),
        _ => None,
    };
    // Each keyframe repeats the sets of its configuration.
    let repeated = |at: u32| {
        let set = sequence_set(0, if (4..10).contains(&at) { 2 } else { 1 });
        vec![set, vec![0x68, 0xEE]]
    };
    for (bytes, keys) in [
        recording_of_sets(changes, |_| Vec::new()),
        recording_of_sets(changes, repeated),
    ] {
        let found = proven_configs(&bytes, &[keys[0], keys[3], keys[4], keys[6], keys[12]]);
        let wanted = [first, first, second, second, first].map(Vec::clone);
        assert_eq!(found, Some(wanted.to_vec()));
        // No tag starts there.
        assert_eq!(proven_configs(&bytes, &[keys[6] + 1]), None);
        // A damaged tag hides what comes behind it.
        let mut damaged = bytes.clone();
        damaged[keys[5] as usize - 1] ^= 0xFF;
        assert_eq!(proven_configs(&damaged, &[keys[6]]), None);
        assert!(proven_configs(&damaged, &[keys[3]]).is_some());
    }
}

#[test]
fn a_head_has_no_proof_behind_a_parameter_set_that_the_slice_does_not_get() {
    // A sequence set and a picture set with the number 0 or 1, and with other data for each
    // `marker`.
    let set = |number: u32, marker: u32| sequence_set(number, marker);
    let picture_set = |number: u8, marker: u8| {
        let number = [0x80, 0x40][usize::from(number)];
        vec![0x68, number | marker]
    };
    // The configuration holds the picture set `[0x68, 0xEE]`, with the number 0.
    let config = avc_config_of(4, &[&set(0, 1)]);
    let start = |at: u32| (at == 0).then(|| config.clone());
    // The sets in the keyframe at 8 s, those in the one at 12 s, and whether slices from 8 s, 9 s
    // and 12 s have a proof.
    for (at_8, at_12, proven) in [
        (vec![set(0, 1)], vec![], [true; 3]),
        // Both kinds must come, because a picture set belongs to one sequence set.
        (vec![set(0, 2)], vec![], [false; 3]),
        (vec![picture_set(0, 2)], vec![], [false; 3]),
        (
            vec![set(0, 2), picture_set(0, 2)],
            vec![set(0, 3), picture_set(0, 3)],
            [true, false, true],
        ),
        (
            vec![set(0, 2), picture_set(0, 2)],
            vec![set(0, 2)],
            [true, false, false],
        ),
        // The keyframe at 12 s has both kinds, with another number.
        (
            vec![picture_set(0, 2)],
            vec![set(1, 2), picture_set(1, 2)],
            [false; 3],
        ),
        (
            vec![set(1, 2), picture_set(1, 2)],
            vec![set(0, 2), set(1, 2), picture_set(0, 2), picture_set(1, 2)],
            [false, false, true],
        ),
        // The picture set belongs to the sequence set in front of it.
        (
            vec![picture_set(0, 2), set(0, 2)],
            vec![set(0, 2), picture_set(0, 2)],
            [false, false, true],
        ),
        // The last set is that of the configuration, but the picture set belongs to another one.
        (
            vec![set(0, 2), vec![0x68, 0xEE], set(0, 1)],
            vec![set(0, 1)],
            [false; 3],
        ),
        // The change goes back.
        (vec![set(0, 2)], vec![set(0, 1)], [false; 3]),
    ] {
        let sets = |at: u32| match at {
            8 => at_8.clone(),
            12 => at_12.clone(),
            _ => Vec::new(),
        };
        let (bytes, keys) = recording_of_sets(start, sets);
        let name = format!("{at_8:?} {at_12:?}");
        assert!(proven_configs(&bytes, &[keys[7]]).is_some());
        for (second, proven) in [8, 9, 12].into_iter().zip(proven) {
            let found = proven_configs(&bytes, &[keys[second]]).is_some();
            assert_eq!(found, proven, "{name} {second}");
        }
        let both = proven_configs(&bytes, &[keys[7], keys[9]]);
        assert_eq!(both.is_some(), proven[1], "{name}");
        // A later configuration is in force again, when it has each number.
        let twice = |at: u32| at.is_multiple_of(10).then(|| config.clone());
        let (bytes, keys) = recording_of_sets(twice, sets);
        let same_numbers = !at_8.contains(&set(1, 2)) && !at_8.contains(&picture_set(1, 2));
        let found = proven_configs(&bytes, &[keys[11]]).is_some();
        assert_eq!(found, same_numbers, "{name}");
    }
    // A set in a frame that is no keyframe.
    let early = |at: u32| if at == 8 { vec![set(0, 2)] } else { Vec::new() };
    let (bytes, keys) = recording_with_units(start, |_| Vec::new(), early);
    assert!(proven_configs(&bytes, &[keys[8]]).is_some());
    assert_eq!(proven_configs(&bytes, &[keys[9]]), None);
    // The sets of a later configuration have another number, and a decoder keeps the first ones.
    let other = avc_config_of(4, &[&set(1, 1)]);
    let both = avc_config_of(4, &[&set(0, 1), &set(1, 1)]);
    for (second, proven) in [(&other, false), (&both, true)] {
        let configs = |at: u32| match at {
            0 => Some(config.clone()),
            4 => Some(second.clone()),
            _ => None,
        };
        let (bytes, keys) = recording_of_sets(configs, |_| Vec::new());
        assert!(proven_configs(&bytes, &[keys[3]]).is_some());
        assert_eq!(proven_configs(&bytes, &[keys[6]]).is_some(), proven);
    }
    // A configuration with two sets of one number.
    let double = avc_config_of(4, &[&set(0, 1), &set(0, 2)]);
    let configs = |at: u32| (at == 0).then(|| double.clone());
    let (bytes, keys) = recording_of_sets(configs, |_| Vec::new());
    assert_eq!(proven_configs(&bytes, &[keys[3]]), None);
    // A picture set without its number, in front of another configuration.
    let damaged = |at: u32| {
        if at == 4 {
            vec![vec![0x68]]
        } else {
            Vec::new()
        }
    };
    let twice = |at: u32| at.is_multiple_of(10).then(|| config.clone());
    let (bytes, keys) = recording_of_sets(twice, damaged);
    assert!(proven_configs(&bytes, &[keys[3]]).is_some());
    assert_eq!(proven_configs(&bytes, &[keys[12]]), None);
    // Without a configuration that this reader knows, no set can be compared.
    let (bytes, keys) = recording_of_sets(
        |at| (at == 0).then(|| vec![0x17, 0, 0, 0, 0, 9]),
        |_| Vec::new(),
    );
    assert_eq!(proven_configs(&bytes, &[keys[9]]), None);
    assert!(proven_configs(&bytes, &[keys[0]]).is_some());
}

#[test]
fn a_walk_for_the_heads_ends_at_a_configuration_of_another_codec() {
    let avc = avc_config_of(4, &[&sequence_set(0, 1)]);
    // An HEVC record without a unit.
    let mut hevc = vec![0x1C, 0, 0, 0, 0, 1];
    hevc.extend([0; 20]);
    hevc.extend([0xFF, 0]);
    for (first, second) in [(&avc, &hevc), (&hevc, &avc)] {
        let mut decoder = DecoderSets::default();
        assert!(decoder.pass_config(first).is_some());
        assert!(decoder.pass_config(first).is_some());
        assert!(decoder.pass_config(second).is_none());
    }
}

#[test]
fn a_head_has_no_proof_when_only_an_earlier_set_names_the_colors() {
    let names = |range, description| tag::NamedColors { range, description };
    let (none, range, all) = (names(false, false), names(true, false), names(true, true));
    let config = |names| avc_config_of(4, &[&avc_sequence_set(0, 1, names)]);
    for (first, second, proven) in [
        (none, none, true),
        (range, none, false),
        (all, none, false),
        (all, range, false),
        (all, all, true),
        // A later set can name more.
        (none, all, true),
        (range, all, true),
    ] {
        let configs = |at: u32| match at {
            0 => Some(config(first)),
            4 => Some(config(second)),
            _ => None,
        };
        let (bytes, keys) = recording_of_sets(configs, |_| Vec::new());
        let found = proven_configs(&bytes, &[keys[6]]).is_some();
        assert_eq!(found, proven, "{first:?} {second:?}");
        // The change is in a keyframe.
        let start = |at: u32| (at == 0).then(|| config(first));
        let sets = |at: u32| match at {
            4.. => vec![avc_sequence_set(0, 1, second), vec![0x68, 0xEE]],
            _ => Vec::new(),
        };
        let (bytes, keys) = recording_of_sets(start, sets);
        let found = proven_configs(&bytes, &[keys[6]]).is_some();
        assert_eq!(found, proven, "{first:?} {second:?}");
    }
    // One of two sets in force names nothing.
    let both = avc_config_of(
        4,
        &[&avc_sequence_set(0, 1, all), &avc_sequence_set(1, 1, none)],
    );
    let (bytes, keys) = recording_of_sets(|at| (at == 0).then(|| both.clone()), |_| Vec::new());
    assert_eq!(proven_configs(&bytes, &[keys[3]]), None);
    // This reader cannot read the first set, which can name colors.
    let damaged = avc_config_of(4, &[&avc_set(0x81)]);
    let configs = |at: u32| match at {
        0 => Some(damaged.clone()),
        4 => Some(config(none)),
        _ => None,
    };
    let (bytes, keys) = recording_of_sets(configs, |_| Vec::new());
    assert_eq!(proven_configs(&bytes, &[keys[3]]), None);
    assert_eq!(proven_configs(&bytes, &[keys[6]]), None);
}

/// A sequence set that names no colors.
fn sequence_set(number: u32, columns: u32) -> Vec<u8> {
    avc_sequence_set(number, columns, tag::NamedColors::default())
}

#[test]
fn a_walk_proves_one_picture_format_only_for_one_and_the_same_parameter_set() {
    let one = |marker: u8| avc_config_of(4, &[&avc_set(marker)]);
    let first = |second: u32| (second == 0).then(|| one(1));
    let none = |_| Vec::new();
    let steady = |(bytes, keys): (Vec<u8>, Vec<u64>), ranges: &[(usize, i64)]| {
        walk_of(&bytes, &keys, ranges).steady
    };
    let all = &[(0, 19)][..];
    assert!(steady(recording_of_sets(first, none), all));
    // An encoder can repeat the set in each keyframe, and a recorder the configuration.
    assert!(steady(recording_of_sets(first, |_| vec![avc_set(1)]), all));
    assert!(steady(recording_of_sets(|_| Some(one(1)), none), all));

    // Another configuration at 10 s, and one that holds the same set beside another one.
    for later in [one(2), avc_config_of(4, &[&avc_set(1), &avc_set(2)])] {
        let changed = |second| match second {
            0 => Some(one(1)),
            10 => Some(later.clone()),
            _ => None,
        };
        let recording = || recording_of_sets(changed, none);
        assert!(!steady(recording(), all));
        // The walk ends at the first keyframe at or behind its goal.
        assert!(steady(recording(), &[(0, 9)]));
        assert!(!steady(recording(), &[(0, 10)]));
        // A slice behind the change differs from the start of the file.
        assert!(!steady(recording(), &[(12, 15)]));
        assert!(!steady(recording(), &[(0, 5), (12, 15)]));
        assert!(steady(recording(), &[(0, 5), (2, 7)]));
    }
    // Another set inside a keyframe alone.
    let sets = |second| vec![avc_set(if second < 10 { 1 } else { 2 })];
    assert!(!steady(recording_of_sets(first, sets), all));
    assert!(steady(recording_of_sets(first, sets), &[(0, 9)]));
    // Another set in front of a picture that is no keyframe. A later keyframe can select it.
    let early = |second| match second {
        9 => vec![avc_set(2)],
        _ => vec![avc_set(1)],
    };
    assert!(!steady(recording_with_units(first, none, early), all));
    assert!(steady(recording_with_units(first, none, early), &[(0, 9)]));
    // A first configuration with two sets proves nothing, and neither does one of a codec that
    // this reader does not know.
    let two = |second: u32| (second == 0).then(|| avc_config_of(4, &[&avc_set(1), &avc_set(1)]));
    assert!(!steady(recording_of_sets(two, none), all));
    let unknown = |second: u32| (second == 0).then(|| vec![0x90, b'a', b'v', b'0', b'1', 0x81]);
    assert!(!steady(recording_of_sets(unknown, none), all));
}

#[test]
fn a_walk_gives_the_keyframe_that_ended_it_for_each_range_in_the_order_of_the_ranges() {
    let first = |second: u32| (second == 0).then(|| avc_config_of(4, &[&avc_set(1)]));
    let (bytes, keys) = recording_of_sets(first, |_| Vec::new());
    let walk = walk_of(
        &bytes,
        &keys,
        &[(12, 15), (0, 3), (1, 5), (17, 30), (13, 14)],
    );
    // The last range starts inside the first one, so its walk starts where that one ended.
    let ends = [Some(15_000), Some(3_000), Some(5_000), None, Some(16_000)];
    assert_eq!(walk.ends, ends);
    assert!(walk.steady);

    // A cancel ends the walk.
    let dir = TestDirectory::new();
    let source = FlvSource::open(&write(&dir, &bytes), None).unwrap();
    let flag = Arc::new(AtomicBool::new(true));
    let walk = source.video_walk(&[(keys[0], 19_000)], Some(flag));
    assert!(matches!(walk, Err(FlvError::Canceled)));
}

#[test]
fn the_audio_beside_a_keyframe_is_found_on_each_side_within_the_reach() {
    let mut builder = FlvBuilder::new(true, true);
    builder.avc_config(0, 0);
    builder.aac_config(0);
    let mut offsets = Vec::new();
    for second in 0..20 {
        offsets.push(builder.video(second * 1000, true, 0, 5_000));
        // A configuration is no frame, and it ends no walk.
        builder.aac_config(0);
        if second == 4 || second == 13 {
            builder.audio(second * 1000 + 20, 60);
        }
    }
    let dir = TestDirectory::new();
    let path = write(&dir, &builder.finish());
    let source = FlvSource::open(&path, None).unwrap();
    let cancel = AtomicBool::new(false);
    let beside =
        |second: usize, side, times| source.audio_beside(offsets[second], times, side, &cancel);
    let audio = |second, side, times| beside(second, side, times).unwrap().0;
    assert_eq!(audio(8, Side::InFront, 3_000..=13_000), Some(4_020));
    assert_eq!(audio(10, Side::Behind, 0..=15_000), Some(13_020));
    // A frame out of the times ends the walk.
    assert_eq!(audio(10, Side::InFront, 5_000..=15_000), None);
    assert_eq!(audio(7, Side::Behind, 0..=12_000), None);
    assert_eq!(audio(13, Side::Behind, 13_000..=13_010), None);
    // The start and the end of the file.
    assert_eq!(audio(2, Side::InFront, 0..=7_000), None);
    assert_eq!(audio(18, Side::Behind, 0..=99_000), None);
    // A walk stops at the audio that it looks for.
    let all = std::fs::metadata(&path).unwrap().len();
    assert!((1..all).contains(&beside(4, Side::Behind, 0..=9_000).unwrap().1));
    // A canceled window reads nothing.
    std::fs::remove_file(&path).unwrap();
    assert!(matches!(
        beside(8, Side::InFront, 0..=13_000),
        Err(FlvError::Io(_))
    ));
    cancel.store(true, Ordering::SeqCst);
    assert!(matches!(
        beside(8, Side::InFront, 0..=13_000),
        Err(FlvError::Canceled)
    ));
}
