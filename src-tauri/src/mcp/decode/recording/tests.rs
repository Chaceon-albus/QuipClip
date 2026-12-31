use super::*;
use crate::flv::test_support::{FlvBuilder, TestDirectory, MONO_44K, STEREO_48K};
use std::fs;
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
