//! What the import reads from an MP4 for the web view of macOS, which plays the file itself: whether the
//! pictures of an H.264 MP4 change their size or their bit depth (ADR 103), and the media time of a
//! first picture that the muted play of the preview does not show (ADR 107, ADR 108).
//!
//! The web view stops at such a change. The import looks for one, and the preview then plays the file
//! through remux windows.
//!
//! The sample tables of the file name its keyframes, so nothing here scans the file. New parameter
//! sets come in a sample entry of their own, as in a copy of an FLV, or in the keyframes, as in a copy
//! of an MPEG-TS. The check reads the first keyframe of each sample entry and the last keyframe. It
//! reads the others only when one of those has parameter sets of its own.
//!
//! FFmpeg gives the size for the parameter sets ([`write_header`]). The size that a sample entry
//! states does not count: in a copy of an FLV, each entry states the first size.

use super::boxes::{boxes, find, read_head, u32_at, u64_at, BoxPlace, HeadRead};
use super::headers::{
    format_of, read_entry, read_keyframe, Entry, Format, Keyframe, Look, MOST_LOOK_BYTES,
};
use super::registry::{Lane, WindowHandle};
use super::stream::write_header;
use crate::ffmpeg::capabilities::smoke::start_thread;
use crate::ffmpeg::{AudioProbe, MediaProbe};
use crate::time::{pts_seconds, Pts, Rational};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::Path;
use std::sync::{mpsc, Arc};
use std::time::Duration;

/// The largest integer that JavaScript holds exactly. The page refuses a larger one.
const JAVASCRIPT_MAX_SAFE_INTEGER: i64 = (1 << 53) - 1;

/// How long an import waits for the facts.
pub const CHECK_WAIT: Duration = Duration::from_secs(2);
/// The most milliseconds that the audio can start behind the video in a file for the windows. WebKit
/// starts no playback when its buffer starts more than 1 s behind the position, and the buffer has only
/// what both tracks have (ADR 103).
const MOST_AUDIO_DELAY_MS: i64 = 900;
/// The most seconds without audio beside pictures in a file for the windows, inside the audio or behind
/// it. Seeks failed with a hole of 22 s and with an end 28 s before the video, and none failed with 15 s
/// and 10 s (ADR 103).
const MOST_AUDIO_HOLE: i64 = 5;
/// The largest `moov` that the check reads. One hour of 1080p60 has about 3 MB.
const MOST_MOVIE_BYTES: u64 = 64 * 1024 * 1024;
/// The most samples of a video, as many as the sizes in the largest `moov` can name.
const MOST_SAMPLES: u32 = 16 * 1024 * 1024;
/// The first read of a keyframe. It holds the parameter sets and the start of the picture, when no
/// long message is in front of them.
const START_BYTES: usize = 8 * 1024;

/// A sample of the video.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Sample {
    /// The number of its sample entry, from 1.
    entry: u32,
    offset: u64,
    size: u32,
}

/// The facts about one file. The default is right for a file that says nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Facts {
    /// True when the web view of macOS cannot play the file over a change of its H.264 pictures, and
    /// the windows can.
    pub changes_picture: bool,
    /// The media time of the first picture, when the edit list hides pictures in front of it, or when
    /// there is no edit list and it starts behind 0 ([`first_picture`]).
    pub first_picture: Option<Rational>,
}

/// The facts about the MP4 or MOV at `path`. A file that takes longer than `wait` gives none. The log
/// gets one line when the check for a change of the pictures fails. An audio source has no pictures
/// and gives none (ADR 109).
pub fn read_facts(ffmpeg: &Path, path: &Path, probe: &MediaProbe, wait: Duration) -> Facts {
    if probe.audio_only || !probe.format_names.iter().any(|name| name == "mov") {
        return Facts::default();
    }
    let checks_change = probe.video_codec == "h264" && suits_windows(probe);
    let (ffmpeg, path) = (ffmpeg.to_path_buf(), path.to_path_buf());
    let stream = probe.video_stream_index as usize;
    let answer = within(wait, move |handle| {
        let mut ask = |keyframe| {
            let output = write_header(&ffmpeg, false, keyframe, handle, wait)?;
            format_of(&output)
        };
        let stopped = || handle.is_canceled();
        let mut file = File::open(path).ok()?;
        let moov = read_movie(&mut file, &stopped)?;
        let first_picture = first_picture(&moov, stream);
        let change = checks_change.then(|| look(file, &moov, stream, &mut ask, &stopped));
        Some((first_picture, change.flatten()))
    });
    let (first_picture, change) = answer.unwrap_or_default();
    if checks_change && change.is_none() {
        eprintln!(
            "preview: an MP4 could not be checked for a change of its pictures, so the web view plays \
             it alone"
        );
    }
    Facts {
        changes_picture: change == Some(true),
        first_picture,
    }
}

/// False for a file that the web view shows better alone, also when its pictures change. The windows do
/// not turn or mirror a picture, and they need audio beside the pictures. [`look`] finds a hole inside
/// the audio.
fn suits_windows(probe: &MediaProbe) -> bool {
    let mut audio = probe.audio_stream_probes.iter();
    !probe.has_display_matrix && audio.all(|audio| goes_with_video(audio, probe) == Some(true))
}

/// True when `audio` starts and ends with the video, or almost. `None` without one of the times.
fn goes_with_video(audio: &AudioProbe, probe: &MediaProbe) -> Option<bool> {
    let seconds = |ticks| pts_seconds(Pts::new(ticks), probe.video_time_base);
    let start = seconds(probe.video_start_pts?.value())?;
    let end = start.add(seconds(probe.video_duration_ticks?.value())?)?;
    let late = audio.start_time?.sub(start)?;
    let early = end.sub(audio.start_time?.add(audio.duration?)?)?;
    Some(
        late <= Rational::new(MOST_AUDIO_DELAY_MS, 1000)?
            && early <= Rational::new(MOST_AUDIO_HOLE, 1)?,
    )
}

/// The answer of `work`, or `None` when it does not come within `wait`. The work has a thread of its
/// own, and at the end of `wait` its handle stops it together with its process.
fn within<T: Send + 'static>(
    wait: Duration,
    work: impl FnOnce(&Arc<WindowHandle>) -> Option<T> + Send + 'static,
) -> Option<T> {
    let handle = Arc::new(WindowHandle::new(0, Lane::Video, Arc::default()));
    let of_work = handle.clone();
    let (sender, receiver) = mpsc::channel();
    let started = start_thread("preview-mp4", move || {
        let _ = sender.send(work(&of_work));
    });
    let answer = started
        .ok()
        .and_then(|_| receiver.recv_timeout(wait).ok().flatten());
    handle.signal();
    answer
}

/// The media time in seconds of the first picture that the edit list of the stream `stream` shows, when
/// the list hides pictures in front of it. FFmpeg writes such a file for `-ss` with `-c copy`.
///
/// The web view counts its media time from the start of the list. The edit starts at the cut, and the
/// cut can lie inside of a picture. The first picture is the one that starts at the cut or behind it.
/// FFmpeg hides the other ones and gives this one the first PTS.
///
/// The list must have one edit with media, at the normal rate, with or without empty ones in front.
/// `None` for each other list, and for tables that do not fit together.
///
/// Without an edit list, the media time is the time in the tables. With B-pictures, the first picture
/// can then start behind 0, and this gives its start (ADR 108). `None` when the first picture starts at 0
/// or in front of it.
fn first_picture(moov: &[u8], stream: usize) -> Option<Rational> {
    let movie = find(moov, 0..moov.len(), &[b"moov"])?;
    let trak = tracks(moov, movie).nth(stream)?;
    let list = find(moov, trak.body(), &[b"edts", b"elst"]);
    let (empty, cut) = match list {
        Some(list) => read_edits(&moov[list.body()])?,
        None => (0, 0),
    };

    let stbl = find(moov, trak.body(), &[b"mdia", b"minf", b"stbl"])?;
    let table = |kind: &[u8; 4]| Some(&moov[find(moov, stbl.body(), &[kind])?.body()]);
    let count = u32_at(table(b"stsz")?, 8)?;
    if count > MOST_SAMPLES {
        return None;
    }
    let lengths = by_sample(table(b"stts")?, count)?;
    // Without this table, each picture shows when it is decoded.
    let mut shifts = match table(b"ctts") {
        Some(shifts) => Some(by_sample(shifts, count)?),
        None => None,
    };
    let (mut decoded_at, mut hides, mut first) = (0_i64, false, None);
    for length in lengths {
        let shift = match &mut shifts {
            // FFmpeg reads this number with a sign in both versions of the table.
            Some(shifts) => shifts.next()?.cast_signed(),
            None => 0,
        };
        let shown_at = decoded_at + i64::from(shift);
        if shown_at < cut {
            hides = true;
        } else if first.is_none_or(|first| shown_at < first) {
            first = Some(shown_at);
        }
        decoded_at += i64::from(length);
    }
    let behind_cut = first? - cut;
    let is_known = match list {
        Some(_) => hides,
        None => !hides && behind_cut > 0,
    };
    if !is_known {
        return None;
    }
    // The empty edits count in the time scale of the movie.
    let scale = time_scale(moov, movie.body(), &[b"mvhd"])?;
    let empty = Rational::new(empty.try_into().ok()?, scale.into())?;
    let scale = time_scale(moov, trak.body(), &[b"mdia", b"mdhd"])?;
    let time = empty.add(Rational::new(behind_cut, scale.into())?)?;
    (time.num().max(time.den()) <= JAVASCRIPT_MAX_SAFE_INTEGER).then_some(time)
}

/// The length of the empty edits of `list`, in the time scale of the movie, and the media time of the
/// one edit with media behind them. `None` for each other list.
fn read_edits(list: &[u8]) -> Option<(u64, i64)> {
    let wide = list.first()? == &1;
    let (mut empty, mut cut) = (0_u64, None);
    for index in 0..u32_at(list, 4)? as usize {
        let (length, media_time, rate) = if wide {
            let at = 8 + 20 * index;
            let media_time = u64_at(list, at + 8)?.cast_signed();
            (u64_at(list, at)?, media_time, u32_at(list, at + 16)?)
        } else {
            let at = 8 + 12 * index;
            let media_time = u32_at(list, at + 4)?.cast_signed();
            (
                u32_at(list, at)?.into(),
                media_time.into(),
                u32_at(list, at + 8)?,
            )
        };
        match (cut, media_time) {
            (None, -1) => empty = empty.checked_add(length)?,
            (None, 0..) if rate == 1 << 16 => cut = Some(media_time),
            _ => return None,
        }
    }
    Some((empty, cut?))
}

/// The values of a table of runs, one for each sample. Each run has the number of its samples and their
/// value. `None` for a table that does not have `count` samples.
fn by_sample(table: &[u8], count: u32) -> Option<impl Iterator<Item = u32> + '_> {
    let (runs, _) = table.get(8..)?.as_chunks::<8>();
    let run = |run: &[u8; 8]| {
        let (samples, value) = run.split_at(4);
        Some((u32_at(samples, 0)?, u32_at(value, 0)?))
    };
    let samples: u64 = runs
        .iter()
        .filter_map(run)
        .map(|(samples, _)| u64::from(samples))
        .sum();
    let values = runs.iter().filter_map(run);
    let values = values.flat_map(|(samples, value)| std::iter::repeat_n(value, samples as usize));
    (samples == u64::from(count)).then_some(values)
}

/// The tracks of `movie`. FFmpeg numbers its streams in this order.
fn tracks(moov: &[u8], movie: BoxPlace) -> impl Iterator<Item = BoxPlace> + '_ {
    boxes(moov, movie.body()).filter(|place| &place.kind == b"trak")
}

/// The number of the sample entries of the stream `stream` in the MP4 or MOV at `path`, or `None` when
/// the file does not tell it. `stopped` ends the read. An audio track has more than one when its format
/// changes, and the copy of the audio leaves such a track out (ADR 112).
pub fn sample_entries(path: &Path, stream: usize, stopped: &dyn Fn() -> bool) -> Option<u32> {
    let moov = read_movie(&mut File::open(path).ok()?, stopped)?;
    let movie = find(&moov, 0..moov.len(), &[b"moov"])?;
    let trak = tracks(&moov, movie).nth(stream)?;
    let stsd = find(&moov, trak.body(), &[b"mdia", b"minf", b"stbl", b"stsd"])?;
    u32_at(&moov, stsd.body + 4)
}

/// True when the pictures of the stream `stream` change and no audio track has a long hole beside them.
/// `None` when the file does not tell it, when `ask` has no answer, and when `stopped` ends the check.
fn look<F: Read + Seek>(
    file: F,
    moov: &[u8],
    stream: usize,
    ask: &mut dyn FnMut(Vec<u8>) -> Option<Format>,
    stopped: &dyn Fn() -> bool,
) -> Option<bool> {
    let movie = find(moov, 0..moov.len(), &[b"moov"])?;
    let trak = tracks(moov, movie).nth(stream)?;
    // A recording has a hole in both tracks after a reconnect. No picture is beside it.
    let longest_hole = longest_sample(moov, trak)?.add(Rational::new(MOST_AUDIO_HOLE, 1)?)?;
    for track in tracks(moov, movie) {
        let hdlr = find(moov, track.body(), &[b"mdia", b"hdlr"])?;
        if moov[hdlr.body()].get(8..12)? == b"soun" && longest_sample(moov, track)? > longest_hole {
            return Some(false);
        }
    }
    let stbl = find(moov, trak.body(), &[b"mdia", b"minf", b"stbl"])?;
    let stsd = find(moov, stbl.body(), &[b"stsd"])?;
    let keyframes = keyframes_of(moov, stbl)?;

    // The sample entries that keyframes use, each with its first keyframe.
    let mut used: Vec<(Sample, Entry)> = Vec::new();
    for keyframe in &keyframes {
        if used.iter().all(|(first, _)| first.entry != keyframe.entry) {
            let place = keyframe.entry.checked_sub(1)? as usize;
            let entry = boxes(moov, stsd.body + 8..stsd.end).nth(place)?;
            let entry = read_entry(moov, entry).filter(|entry| !entry.form.hevc)?;
            used.push((*keyframe, entry));
        }
    }
    let mut check = Check {
        file,
        ask,
        stopped,
        known: Vec::new(),
        first: Vec::new(),
        format: None,
        own_sets: false,
    };
    for (keyframe, entry) in &used {
        if check.differs(keyframe, entry)? {
            return Some(true);
        }
    }
    // A new size mostly stays up to the end, so the last keyframe comes next. It can have sets of its
    // own when no keyframe before it has them. A file of fragments names no keyframe here.
    for keyframe in [keyframes.last()?].into_iter().chain(&keyframes) {
        let (_, entry) = used
            .iter()
            .find(|(first, _)| first.entry == keyframe.entry)?;
        if check.differs(keyframe, entry)? {
            return Some(true);
        }
        if !check.own_sets {
            break;
        }
    }
    Some(false)
}

/// The keyframes that the check read so far, whose pictures all have one format.
struct Check<'a, F> {
    file: F,
    ask: &'a mut dyn FnMut(Vec<u8>) -> Option<Format>,
    stopped: &'a dyn Fn() -> bool,
    /// The sequence parameter sets of these keyframes. The limit of the check limits their number too,
    /// because each one behind the first takes a process.
    known: Vec<Vec<Vec<u8>>>,
    /// The raw stream of the first keyframe, until FFmpeg gave its format.
    first: Vec<u8>,
    format: Option<Format>,
    /// True when a keyframe has sequence parameter sets of its own.
    own_sets: bool,
}

impl<F: Read + Seek> Check<'_, F> {
    /// True when the picture of `keyframe` has another format than the ones before.
    fn differs(&mut self, keyframe: &Sample, entry: &Entry) -> Option<bool> {
        if (self.stopped)() {
            return None;
        }
        let (start, own_sets) = self.read(keyframe, entry)?;
        self.own_sets |= own_sets;
        if self.known.contains(&start.sequence_sets) {
            return Some(false);
        }
        if self.known.is_empty() {
            self.first = start.stream;
        } else {
            let format = match self.format {
                Some(format) => format,
                None => (self.ask)(std::mem::take(&mut self.first))?,
            };
            self.format = Some(format);
            if (self.ask)(start.stream)? != format {
                return Some(true);
            }
        }
        self.known.push(start.sequence_sets);
        Some(false)
    }

    /// The start of `keyframe`, and whether its sequence parameter sets are its own. The sets of
    /// `entry` stand in front of it when it has none.
    fn read(&mut self, keyframe: &Sample, entry: &Entry) -> Option<(Keyframe, bool)> {
        let length = keyframe.size as usize;
        for most in [START_BYTES, MOST_LOOK_BYTES] {
            let there = bytes_at(&mut self.file, keyframe.offset, length.min(most))?;
            let own = read_keyframe(&there, length, entry.form, &[]);
            let own_sets = own != Look::Nothing;
            let look = if own_sets {
                own
            } else {
                let sets = entry.sized_sets();
                let there = [&sets[..], &there].concat();
                read_keyframe(&there, sets.len() + length, entry.form, &[])
            };
            match look {
                Look::New(start) => return Some((start, own_sets)),
                Look::Nothing => return None,
                Look::Short => {}
            }
        }
        None
    }
}

/// The `moov` of `file`, a whole box.
fn read_movie(file: &mut (impl Read + Seek), stopped: &dyn Fn() -> bool) -> Option<Vec<u8>> {
    let mut at = 0;
    while !stopped() {
        let HeadRead::Head(head) = read_head(&bytes_at(file, at, 16)?) else {
            return None;
        };
        if &head.kind == b"moov" {
            return (head.size <= MOST_MOVIE_BYTES)
                .then(|| bytes_at(file, at, head.size as usize))?;
        }
        at = head.size.checked_add(at)?;
    }
    None
}

/// The bytes at `offset`, `length` of them or fewer at the end of the file.
fn bytes_at(file: &mut (impl Read + Seek), offset: u64, length: usize) -> Option<Vec<u8>> {
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut bytes = Vec::new();
    file.take(length as u64).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// The seconds of the longest sample of the track `trak`. A sample lasts up to the next one, so the
/// sample in front of a hole has the hole in its length.
fn longest_sample(moov: &[u8], trak: BoxPlace) -> Option<Rational> {
    let scale = time_scale(moov, trak.body(), &[b"mdia", b"mdhd"])?;
    let stts = find(moov, trak.body(), &[b"mdia", b"minf", b"stbl", b"stts"])?;
    let (runs, _) = moov[stts.body()].get(8..)?.as_chunks::<8>();
    let longest = runs.iter().filter_map(|run| u32_at(run, 4)).max()?;
    Rational::new(longest.into(), scale.into())
}

/// The time scale in the header on the way `path` from `range` down, a `mvhd` or a `mdhd`.
fn time_scale(moov: &[u8], range: Range<usize>, path: &[&[u8; 4]]) -> Option<u32> {
    let header = &moov[find(moov, range, path)?.body()];
    // Version 1 has two times of 64 bits in front of the time scale.
    u32_at(header, if header.first()? == &1 { 20 } else { 12 })
}

/// The keyframes that the sample tables in `stbl` name, in the order of the file. `None` for tables
/// that do not fit together.
fn keyframes_of(moov: &[u8], stbl: BoxPlace) -> Option<Vec<Sample>> {
    let table = |kind: &[u8; 4]| Some(&moov[find(moov, stbl.body(), &[kind])?.body()]);
    let runs = table(b"stsc")?;
    let run_field = |run: u32, field: usize| u32_at(runs, 8 + 12 * run as usize + 4 * field);
    let run_count = u32_at(runs, 4)?;
    let (chunks, wide) = match table(b"stco") {
        Some(chunks) => (chunks, false),
        None => (table(b"co64")?, true),
    };
    let sizes = table(b"stsz")?;
    let one_size = u32_at(sizes, 4)?;
    let count = u32_at(sizes, 8)?;
    if count > MOST_SAMPLES {
        return None;
    }
    let sync = table(b"stss");

    let mut found = Vec::new();
    let (mut sample, mut run) = (0, 0);
    for chunk in 0..u32_at(chunks, 4)? {
        // A run holds from its first chunk, counted from 1, up to the next run.
        if run + 1 < run_count && run_field(run + 1, 0)? <= chunk + 1 {
            run += 1;
        }
        let entry = run_field(run, 2)?;
        let mut offset = if wide {
            u64_at(chunks, 8 + 8 * chunk as usize)?
        } else {
            u32_at(chunks, 8 + 4 * chunk as usize)?.into()
        };
        for _ in 0..run_field(run, 1)? {
            if sample == count {
                return Some(found);
            }
            let size = match one_size {
                0 => u32_at(sizes, 12 + 4 * sample as usize)?,
                size => size,
            };
            sample += 1;
            // Each sample is a keyframe when there is no table of them.
            if sync.is_none_or(|sync| u32_at(sync, 8 + 4 * found.len()) == Some(sample)) {
                found.push(Sample {
                    entry,
                    offset,
                    size,
                });
            }
            offset = offset.checked_add(size.into())?;
        }
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::super::headers::tests::{
        be, boxed, ftyp, picture_unit, Shape, DEEPER, FIRST, TALLER,
    };
    use super::*;
    use crate::flv::test_support::TestDirectory;
    use std::fs;
    use std::io::{self, Cursor};
    use std::thread;
    use std::time::Instant;

    /// The parts of a test file. Each sample entry states the size of the first one.
    #[derive(Clone)]
    struct Movie {
        entries: Vec<Vec<u8>>,
        /// Each sample with the number of its sample entry, and whether it is a keyframe.
        samples: Vec<(u32, Vec<u8>, bool)>,
        /// Offsets of 64 bits.
        wide: bool,
        /// True for a file with a table of its keyframes.
        sync_table: bool,
        /// The longest sample of the audio and of the video, in tenths of a second.
        longest: [u32; 2],
    }

    fn sample(units: &[Vec<u8>]) -> Vec<u8> {
        let units = units
            .iter()
            .flat_map(|unit| [&be(unit.len() as u32)[..], unit].concat());
        units.collect()
    }

    /// A group of pictures: a keyframe with these sets, or with none, and two more samples.
    fn group(entry: u32, sets: Option<Shape>) -> Vec<(u32, Vec<u8>, bool)> {
        let units = match sets {
            Some(shape) => shape.keyframe(false, 20_000),
            None => vec![vec![6, 1, 2], picture_unit(false, 20_000)],
        };
        let other = sample(&[vec![0x41; 300]]);
        vec![
            (entry, sample(&units), true),
            (entry, other.clone(), false),
            (entry, other, false),
        ]
    }

    impl Movie {
        fn new(entries: &[Shape], groups: &[(u32, Option<Shape>)]) -> Self {
            Self {
                entries: entries
                    .iter()
                    .map(|shape| shape.entry(entries[0], false))
                    .collect(),
                samples: groups
                    .iter()
                    .flat_map(|(entry, sets)| group(*entry, *sets))
                    .collect(),
                wide: false,
                sync_table: true,
                longest: [1, 1],
            }
        }

        /// The file: the samples in chunks of two, and the tables behind them, with an audio track in
        /// front of the video.
        fn file(&self) -> Vec<u8> {
            let mut data = ftyp();
            let media = data.len();
            data.extend([0; 8]);
            let mut chunks: Vec<(u32, u32, u64)> = Vec::new();
            for (index, (entry, bytes, _)) in self.samples.iter().enumerate() {
                match chunks.last_mut() {
                    Some((last, count, _)) if last == entry && *count == 1 => *count = 2,
                    _ => {
                        // Bytes of the audio between two chunks.
                        data.extend(vec![index as u8; 5]);
                        chunks.push((*entry, 1, data.len() as u64));
                    }
                }
                data.extend(bytes);
            }
            let length = be((data.len() - media) as u32);
            data[media..media + 8].copy_from_slice(&[length, *b"mdat"].concat());

            let table = |items: Vec<Vec<u8>>| {
                [&be(0)[..], &be(items.len() as u32), &items.concat()].concat()
            };
            let mut runs: Vec<Vec<u8>> = Vec::new();
            let mut last = (0, 0);
            for (index, (entry, count, _)) in chunks.iter().enumerate() {
                if last != (*entry, *count) {
                    runs.push([be(index as u32 + 1), be(*count), be(*entry)].concat());
                    last = (*entry, *count);
                }
            }
            let offsets = chunks.iter().map(|(_, _, offset)| {
                if self.wide {
                    offset.to_be_bytes().to_vec()
                } else {
                    be(*offset as u32).to_vec()
                }
            });
            let sizes = self
                .samples
                .iter()
                .map(|(_, bytes, _)| be(bytes.len() as u32));
            let count = be(self.samples.len() as u32);
            let sizes: Vec<_> = [be(0), be(0), count].into_iter().chain(sizes).collect();
            let sync = self.samples.iter().enumerate();
            let sync = sync.filter(|(_, (_, _, sync))| *sync);
            let mut stbl = vec![
                boxed(b"stsd", &[&table(self.entries.clone())]),
                boxed(b"stsc", &[&table(runs)]),
                boxed(b"stsz", &[&sizes.concat()]),
                boxed(
                    if self.wide { b"co64" } else { b"stco" },
                    &[&table(offsets.collect())],
                ),
            ];
            if self.sync_table {
                let numbers = sync.map(|(index, _)| be(index as u32 + 1).to_vec());
                stbl.push(boxed(b"stss", &[&table(numbers.collect())]));
            }
            // Each track has its own time scale.
            let trak = |handler: &[u8; 4], scale: u32, longest: u32, stbl: &[u8]| {
                let mdhd = if self.wide {
                    boxed(b"mdhd", &[&be(1 << 24), &[7; 16], &be(scale), &[0; 12]])
                } else {
                    boxed(b"mdhd", &[&be(0), &[7; 8], &be(scale), &[0; 8]])
                };
                let hdlr = boxed(b"hdlr", &[&be(0), &be(0), handler, &[0; 13]]);
                let lengths = [
                    (9, scale / 100),
                    (1, scale / 10 * longest),
                    (9, scale / 100),
                ];
                let lengths = lengths.map(|(count, length)| [be(count), be(length)].concat());
                let stts = boxed(b"stts", &[&table(lengths.to_vec())]);
                let minf = boxed(b"minf", &[&boxed(b"stbl", &[&stts, stbl])]);
                boxed(b"trak", &[&boxed(b"mdia", &[&mdhd, &hdlr, &minf])])
            };
            let moov = [
                boxed(b"mvhd", &[&[0; 100]]),
                trak(b"soun", 48_000, self.longest[0], &[]),
                trak(b"vide", 16_000, self.longest[1], &stbl.concat()),
            ];
            data.extend(boxed(b"moov", &[&moov.concat()]));
            data
        }
    }

    #[test]
    fn the_sample_entries_of_a_stream_are_counted_and_an_unknown_count_is_none() {
        let directory = TestDirectory::new();
        let path = directory.path.join("source.mp4");
        let movie = Movie::new(&[FIRST, TALLER], &[(1, None), (2, None)]);
        fs::write(&path, movie.file()).unwrap();
        // The track of the audio has no `stsd` here.
        assert_eq!(sample_entries(&path, 0, &|| false), None);
        assert_eq!(sample_entries(&path, 1, &|| false), Some(2));
        assert_eq!(sample_entries(&path, 2, &|| false), None);
        assert_eq!(sample_entries(&path, 1, &|| true), None);
        assert_eq!(
            sample_entries(&directory.path.join("none"), 1, &|| false),
            None
        );
        fs::write(&path, b"no MP4").unwrap();
        assert_eq!(sample_entries(&path, 1, &|| false), None);
    }

    /// A file that counts the bytes that were read.
    struct Counted<'a> {
        file: Cursor<Vec<u8>>,
        read: &'a mut usize,
    }

    impl Read for Counted<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let count = self.file.read(buffer)?;
            *self.read += count;
            Ok(count)
        }
    }

    impl Seek for Counted<'_> {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            self.file.seek(to)
        }
    }

    /// The check of `file`, as [`read_facts`] runs it.
    fn look_at(
        mut file: impl Read + Seek,
        stream: usize,
        ask: &mut dyn FnMut(Vec<u8>) -> Option<Format>,
        stopped: &dyn Fn() -> bool,
    ) -> Option<bool> {
        let moov = read_movie(&mut file, stopped)?;
        look(file, &moov, stream, ask, stopped)
    }

    /// The answer of the check, the shapes that it asked for, and the bytes that it read.
    fn checked(file: Vec<u8>, stream: usize) -> (Option<bool>, Vec<Shape>, usize) {
        let mut questions = Vec::new();
        let mut read = 0;
        let mut ask = |keyframe: Vec<u8>| {
            let shape = Shape::of_stream(&keyframe, false);
            questions.push(shape);
            Some(Format {
                size: [shape.width.into(), shape.height.into()],
                depth: [shape.depth; 2],
            })
        };
        let file = Counted {
            file: Cursor::new(file),
            read: &mut read,
        };
        let answer = look_at(file, stream, &mut ask, &|| false);
        (answer, questions, read)
    }

    /// The check of `movie` in each form of its tables. The answer and the questions are the same.
    fn check(movie: &Movie) -> (Option<bool>, Vec<Shape>) {
        let (answer, questions, _) = checked(movie.file(), 1);
        let wide = Movie {
            wide: true,
            ..movie.clone()
        };
        let (of_wide, wide_questions, _) = checked(wide.file(), 1);
        assert_eq!((of_wide, wide_questions), (answer, questions.clone()));
        (answer, questions)
    }

    const OTHER: Shape = Shape { mark: 4, ..FIRST };

    #[test]
    fn an_mp4_with_one_entry_and_no_sets_in_its_keyframes_reads_only_two_of_them() {
        let movie = Movie::new(&[FIRST], &[(1, None); 40]);
        let file = movie.file();
        let tables = file.len() - file.windows(4).position(|kind| kind == b"moov").unwrap();
        let (answer, questions, read) = checked(file, 1);
        assert_eq!((answer, questions), (Some(false), vec![]));
        assert!(read < tables + 2 * START_BYTES + 100, "{read} bytes");
    }

    #[test]
    fn sample_entries_change_the_picture_when_their_sets_give_another_format() {
        // Each entry states the first size, as in a copy of an FLV.
        for (second, changes) in [(TALLER, true), (DEEPER, true), (OTHER, false)] {
            let movie = Movie::new(&[FIRST, second], &[(1, None), (1, None), (2, None)]);
            let expected = (Some(changes), vec![FIRST, second]);
            assert_eq!(check(&movie), expected, "{second:?}");
        }
        // The same sets need no question.
        let movie = Movie::new(&[FIRST, FIRST], &[(1, None), (2, None)]);
        assert_eq!(check(&movie), (Some(false), vec![]));
    }

    /// A hole that is in both tracks has no picture beside it.
    #[test]
    fn a_long_hole_only_in_the_audio_keeps_the_native_element() {
        for (longest, answer) in [
            ([51, 1], true),
            ([52, 1], false),
            ([250, 250], true),
            ([300, 250], true),
            ([301, 250], false),
            ([1, 250], true),
        ] {
            let movie = Movie {
                longest,
                ..Movie::new(&[FIRST, TALLER], &[(1, None), (2, None)])
            };
            let questions = if answer { vec![FIRST, TALLER] } else { vec![] };
            assert_eq!(check(&movie), (Some(answer), questions), "{longest:?}");
        }
    }

    #[test]
    fn a_sample_entry_that_no_keyframe_uses_does_not_count() {
        let movie = Movie::new(&[TALLER, FIRST], &[(2, None), (2, None)]);
        assert_eq!(check(&movie), (Some(false), vec![]));
    }

    #[test]
    fn sets_in_the_keyframes_change_the_picture_wherever_they_come() {
        let groups = |shapes: &[Shape]| {
            let groups = shapes.iter().map(|shape| (1, Some(*shape)));
            Movie::new(&[FIRST], &groups.collect::<Vec<_>>())
        };
        for (shapes, answer) in [
            (&[FIRST, FIRST, FIRST, TALLER][..], true),
            (&[FIRST, TALLER, FIRST, FIRST], true),
            (&[FIRST, FIRST, DEEPER, FIRST], true),
            (&[FIRST, OTHER, FIRST, OTHER], false),
        ] {
            let expected = (
                Some(answer),
                vec![
                    FIRST,
                    shapes[1..]
                        .iter()
                        .copied()
                        .find(|shape| *shape != FIRST)
                        .unwrap(),
                ],
            );
            assert_eq!(check(&groups(shapes)), expected, "{shapes:?}");
        }
        // The same sets in each keyframe need no question.
        assert_eq!(check(&groups(&[FIRST; 6])), (Some(false), vec![]));
        // Sets of a keyframe count in place of the sets of its sample entry.
        let movie = Movie::new(&[TALLER], &[(1, Some(FIRST)), (1, Some(FIRST))]);
        assert_eq!(check(&movie), (Some(false), vec![]));
        // The second sample entry has them, and the first one does not.
        let movie = Movie::new(
            &[FIRST, FIRST],
            &[(1, None), (2, Some(FIRST)), (2, Some(TALLER)), (1, None)],
        );
        assert_eq!(check(&movie), (Some(true), vec![FIRST, TALLER]));
    }

    /// The first part uses the sets of the sample entry, and the keyframes of the last part have theirs.
    #[test]
    fn sets_that_come_only_in_the_last_part_change_the_picture() {
        for (last, answer) in [(TALLER, true), (OTHER, false)] {
            let movie = Movie::new(&[FIRST], &[(1, None), (1, None), (1, Some(last))]);
            assert_eq!(check(&movie), (Some(answer), vec![FIRST, last]), "{last:?}");
        }
    }

    /// A change that stays is in the last keyframe too.
    #[test]
    fn the_last_keyframe_comes_before_the_others() {
        let mut groups = [(1, Some(FIRST)); 60];
        groups[30..].fill((1, Some(TALLER)));
        let file = Movie::new(&[FIRST], &groups).file();
        let tables = file.len() - file.windows(4).position(|kind| kind == b"moov").unwrap();
        let (answer, _, read) = checked(file, 1);
        assert_eq!(answer, Some(true));
        assert!(read < tables + 2 * START_BYTES + 100, "{read} bytes");
    }

    #[test]
    fn each_sample_is_a_keyframe_in_a_file_without_a_table_of_them() {
        let keyframe = |shape: Shape| (1, sample(&shape.keyframe(false, 900)), true);
        let movie = Movie {
            samples: [FIRST, FIRST, TALLER, FIRST].map(keyframe).to_vec(),
            sync_table: false,
            ..Movie::new(&[FIRST], &[])
        };
        assert_eq!(check(&movie), (Some(true), vec![FIRST, TALLER]));
    }

    #[test]
    fn a_long_message_in_front_of_the_sets_is_read_up_to_the_limit() {
        let with_message = |shape: Shape, length: usize| {
            let mut units = shape.keyframe(false, 900);
            units[0] = vec![6; length];
            (1, sample(&units), true)
        };
        for (length, answer) in [(20_000, Some(true)), (70_000, None)] {
            let movie = Movie {
                samples: vec![with_message(FIRST, 10), with_message(TALLER, length)],
                ..Movie::new(&[FIRST], &[])
            };
            assert_eq!(check(&movie).0, answer, "{length}");
        }
    }

    #[test]
    fn a_file_that_does_not_tell_it_gives_no_answer() {
        let movie = Movie::new(&[FIRST, TALLER], &[(1, None), (2, None)]);
        let file = movie.file();
        let at = file.windows(4).position(|kind| kind == b"moov").unwrap() - 4;
        let with = |kind: &[u8; 4], skip: usize, value: u32| {
            let mut file = file.clone();
            let at = file.windows(4).rposition(|part| part == kind).unwrap() + 4 + skip;
            file[at..at + 4].copy_from_slice(&be(value));
            file
        };
        let hevc = Movie {
            entries: vec![FIRST.entry(FIRST, false), TALLER.entry(TALLER, true)],
            ..movie.clone()
        };
        let no_samples = Movie::new(&[FIRST], &[]);
        let no_sets = Movie {
            samples: vec![(1, sample(&[vec![6, 1, 2]]), true)],
            ..Movie::new(&[FIRST], &[])
        };
        for (name, file, stream) in [
            ("an audio track", file.clone(), 0),
            ("no such track", file.clone(), 2),
            ("no moov", file[..at].to_vec(), 1),
            ("a cut moov", file[..file.len() - 9].to_vec(), 1),
            ("an empty file", Vec::new(), 1),
            ("an entry of another codec", hevc.file(), 1),
            ("an entry that is not there", with(b"stsc", 16, 7), 1),
            ("an entry without a number", with(b"stsc", 16, 0), 1),
            (
                "more samples than the limit",
                with(b"stsz", 8, MOST_SAMPLES + 1),
                1,
            ),
            ("a place behind the file", with(b"stco", 8, 1 << 30), 1),
            (
                "no samples, as in a file of fragments",
                no_samples.file(),
                1,
            ),
            ("a keyframe without a picture", no_sets.file(), 1),
        ] {
            assert_eq!(checked(file, stream).0, None, "{name}");
        }
    }

    #[test]
    fn a_moov_that_is_too_large_is_not_read() {
        let mut file = Movie::new(&[FIRST], &[(1, None)]).file();
        let at = file.windows(4).position(|kind| kind == b"moov").unwrap() - 4;
        file[at..at + 4].copy_from_slice(&be(MOST_MOVIE_BYTES as u32 + 1));
        // The heads of the three boxes.
        assert_eq!(checked(file, 1), (None, vec![], 3 * 16));
    }

    #[test]
    fn the_limit_ends_the_wait_and_the_work() {
        let (report, ended) = mpsc::channel();
        let answer = within(Duration::from_millis(100), move |handle| {
            let began = Instant::now();
            while !handle.is_canceled() && began.elapsed() < Duration::from_secs(5) {
                thread::sleep(Duration::from_millis(5));
            }
            report.send(handle.is_canceled()).unwrap();
            Some(true)
        });
        assert_eq!(answer, None);
        assert!(ended.recv().unwrap());
        assert_eq!(within(CHECK_WAIT * 10, |_| Some(true)), Some(true));
    }

    #[test]
    fn a_check_without_an_answer_of_ffmpeg_and_a_stopped_check_give_no_answer() {
        let movie = Movie::new(&[FIRST, TALLER], &[(1, None), (2, None)]);
        let file = || Cursor::new(movie.file());
        assert_eq!(look_at(file(), 1, &mut |_| None, &|| false), None);
        assert_eq!(
            look_at(file(), 1, &mut |_| panic!("stopped"), &|| true),
            None
        );
        // The end of the time comes between two keyframes.
        let left = std::cell::Cell::new(4);
        let stopped = || {
            left.set(left.get() - 1);
            left.get() == 0
        };
        assert_eq!(
            look_at(file(), 1, &mut |_| panic!("stopped"), &stopped),
            None
        );
    }

    /// A video track with an edit list, behind an audio track.
    #[derive(Clone)]
    struct Cut {
        /// False for a video track with no edit list.
        listed: bool,
        /// The length, the media time and the rate of each edit.
        edits: Vec<(u32, i32, u32)>,
        /// The runs of the lengths of the samples, and of the shifts of their times.
        lengths: Vec<(u32, u32)>,
        shifts: Vec<(u32, i32)>,
        count: u32,
        /// The time scales of the movie and of the video.
        scales: (u32, u32),
    }

    const NORMAL: u32 = 1 << 16;

    impl Cut {
        /// Four pictures of 500 ticks in the order I, P, B, B. They show at 500, 2000, 1000 and 1500.
        fn at(media_time: i32) -> Self {
            Self {
                listed: true,
                edits: vec![(1000, media_time, NORMAL)],
                lengths: vec![(4, 500)],
                shifts: vec![(1, 500), (1, 1500), (2, 0)],
                count: 4,
                scales: (1000, 16_000),
            }
        }

        fn moov(&self, wide: bool) -> Vec<u8> {
            let table = |head: u32, items: Vec<Vec<u8>>| {
                [&be(head)[..], &be(items.len() as u32), &items.concat()].concat()
            };
            let version = u32::from(wide) << 24;
            let header = |kind: &[u8; 4], scale: u32| {
                boxed(
                    kind,
                    &[
                        &be(version),
                        &vec![7; if wide { 16 } else { 8 }],
                        &be(scale),
                    ],
                )
            };
            let edits = self.edits.iter().map(|(length, media_time, rate)| {
                if wide {
                    let length = u64::from(*length).to_be_bytes();
                    let media_time = i64::from(*media_time).to_be_bytes();
                    [&length[..], &media_time, &be(*rate)].concat()
                } else {
                    [be(*length), media_time.to_be_bytes(), be(*rate)].concat()
                }
            });
            let elst = boxed(b"elst", &[&table(version, edits.collect())]);
            let lengths = self
                .lengths
                .iter()
                .map(|(count, length)| [be(*count), be(*length)].concat());
            let shifts = self.shifts.iter();
            let shifts = shifts.map(|(count, shift)| [be(*count), shift.to_be_bytes()].concat());
            let mut stbl = vec![
                boxed(b"stts", &[&table(0, lengths.collect())]),
                boxed(b"stsz", &[&be(0), &be(900), &be(self.count)]),
            ];
            if !self.shifts.is_empty() {
                stbl.push(boxed(b"ctts", &[&table(1 << 24, shifts.collect())]));
            }
            let minf = boxed(b"minf", &[&boxed(b"stbl", &[&stbl.concat()])]);
            let mdia = boxed(b"mdia", &[&header(b"mdhd", self.scales.1), &minf]);
            let edts = if self.listed {
                boxed(b"edts", &[&elst])
            } else {
                vec![]
            };
            let video = boxed(b"trak", &[&edts, &mdia]);
            let audio = boxed(b"trak", &[&boxed(b"mdia", &[&header(b"mdhd", 48_000)])]);
            boxed(b"moov", &[&header(b"mvhd", self.scales.0), &audio, &video])
        }

        /// The answer, which is the same in each form of the times.
        fn first(&self) -> Option<Rational> {
            let answer = first_picture(&self.moov(false), 1);
            assert_eq!(first_picture(&self.moov(true), 1), answer);
            answer
        }
    }

    #[test]
    fn the_first_picture_is_the_one_that_starts_at_the_cut_or_behind_it() {
        // The media time of the cut, and the ticks from it to the first picture.
        for (cut, ticks) in [(501, 499), (700, 300), (1000, 0), (1001, 499), (2000, 0)] {
            assert_eq!(Cut::at(cut).first(), Rational::new(ticks, 16_000), "{cut}");
        }
        // Without shifts, the pictures show at 0, 500, 1000 and 1500.
        let plain = Cut {
            shifts: vec![],
            ..Cut::at(499)
        };
        assert_eq!(plain.first(), Rational::new(1, 16_000));
        // Negative shifts: 0, 1500, 500 and 1000. The last two samples have other lengths.
        let signed = Cut {
            shifts: vec![(1, 0), (1, 1000), (2, -500)],
            lengths: vec![(3, 500), (1, 40)],
            ..Cut::at(200)
        };
        assert_eq!(signed.first(), Rational::new(300, 16_000));
    }

    #[test]
    fn empty_edits_in_front_of_the_cut_move_the_first_picture() {
        let mut cut = Cut::at(700);
        cut.edits.insert(0, (1500, -1, NORMAL));
        let time = |milliseconds| Rational::new(milliseconds, 1000).unwrap();
        let behind_cut = Rational::new(300, 16_000).unwrap();
        assert_eq!(cut.first(), time(1500).add(behind_cut));
        cut.edits.insert(0, (20, -1, NORMAL));
        assert_eq!(cut.first(), time(1520).add(behind_cut));
        // The page cannot hold the sum of two times with such scales.
        cut.scales = (999_999_937, 999_999_929);
        assert_eq!(cut.first(), None);
    }

    #[test]
    fn a_file_that_hides_no_picture_in_front_gives_no_first_picture() {
        // The first picture shows at 500, as in each MP4 with such pictures from FFmpeg.
        assert_eq!(Cut::at(500).first(), None);
        assert_eq!(Cut::at(0).first(), None);
        // The audio track has no edit list, and there is no third track.
        for stream in [0, 2] {
            assert_eq!(first_picture(&Cut::at(700).moov(false), stream), None);
        }
    }

    #[test]
    fn without_an_edit_list_a_first_picture_behind_0_gives_its_start() {
        let without_list = |shifts: Vec<(u32, i32)>| Cut {
            listed: false,
            shifts,
            ..Cut::at(0)
        };
        for (shifts, start) in [
            // The pictures show at 500, 2000, 1000 and 1500. An edit list from 0 gives no time here.
            (Cut::at(0).shifts, Some(500)),
            // The second picture in the file shows first, at 400: 1000, 400, 1500 and 2000.
            (vec![(1, 1000), (1, -100), (2, 500)], Some(400)),
            // The first picture shows at 0, with and without shifts.
            (vec![(1, 0), (1, 1000), (2, -500)], None),
            (vec![], None),
            // The first picture shows at -100, and the next one at 500.
            (vec![(1, -100), (1, 1500), (1, -500), (1, 0)], None),
        ] {
            let start = start.and_then(|ticks| Rational::new(ticks, 16_000));
            assert_eq!(without_list(shifts.clone()).first(), start, "{shifts:?}");
        }
        // The `moov` of a file of fragments has no samples.
        let fragments = Cut {
            lengths: vec![],
            count: 0,
            ..without_list(vec![])
        };
        assert_eq!(fragments.first(), None);
    }

    #[test]
    fn another_edit_list_gives_no_first_picture() {
        let edit = (1000, 700, NORMAL);
        for edits in [
            vec![],
            vec![(1000, -1, NORMAL)],
            vec![edit, edit],
            vec![edit, (1000, -1, NORMAL)],
            vec![(1000, 700, 2 * NORMAL)],
            vec![(1000, 700, 0)],
            vec![(1000, -2, NORMAL)],
        ] {
            let cut = Cut {
                edits: edits.clone(),
                ..Cut::at(700)
            };
            assert_eq!(cut.first(), None, "{edits:?}");
        }
    }

    #[test]
    fn tables_that_do_not_fit_together_give_no_first_picture() {
        let good = Cut::at(700);
        for (name, cut) in [
            ("no picture behind the cut", Cut::at(2001)),
            (
                "too few lengths",
                Cut {
                    lengths: vec![(3, 500)],
                    ..good.clone()
                },
            ),
            (
                "too many lengths",
                Cut {
                    lengths: vec![(5, 500)],
                    ..good.clone()
                },
            ),
            (
                "too few shifts",
                Cut {
                    shifts: vec![(3, 500)],
                    ..good.clone()
                },
            ),
            (
                "more samples than the limit",
                Cut {
                    lengths: vec![(MOST_SAMPLES + 1, 500)],
                    shifts: vec![],
                    count: MOST_SAMPLES + 1,
                    ..good.clone()
                },
            ),
        ] {
            assert_eq!(cut.first(), None, "{name}");
        }
        // A list that names more edits than it has.
        let mut moov = good.moov(false);
        let at = moov.windows(4).position(|kind| kind == b"elst").unwrap() + 8;
        moov[at..at + 4].copy_from_slice(&be(2));
        assert_eq!(first_picture(&moov, 1), None);
    }
}
