//! A new header inside a window, where the size of the pictures changes (ADR 103).
//!
//! A window is one fragmented MP4 from FFmpeg, and its header describes the pictures at the start
//! of the source. A recording can change its picture size, as after a reconnect. The new parameter
//! sets then come only in the keyframe. WebKit stops at such a keyframe, and Chromium shows its
//! pictures in the old shape. A SourceBuffer takes a second header, so [`HeaderFilter`] reads the
//! output of FFmpeg on its way to the page, and it puts a header with the new parameters in front
//! of such a keyframe.
//!
//! FFmpeg writes the header, from the parameter sets and the start of the picture, so nothing here
//! reads a size from a parameter set. The filter reads only the number of a picture parameter set.
//!
//! **Only another size or another bit depth gets a header.** WebKit stops at a header that states
//! another sample aspect ratio for pictures of the same size. In H.264 it plays on without that
//! header. In HEVC it stops in both cases.
//!
//! The filter only adds bytes. Where the output is not as expected, it sends the output as it is.

use super::boxes::{boxes, find, read_head, u16_at, u32_at, BoxPlace, HeadRead};
use crate::flv::tag::{record_units, UnitForm, UnitRole};
use std::ops::Range;

/// The largest header, and the largest `moof`, that the filter reads. Those of a window have some
/// KiB.
const MOST_BOX_BYTES: u64 = 1024 * 1024;
/// How far the filter looks into a keyframe for its parameter sets and the start of its picture.
pub(super) const MOST_LOOK_BYTES: usize = 64 * 1024;
/// The bytes of the picture that FFmpeg gets. It writes the same header for them as for the whole
/// picture (ADR 103).
const PICTURE_BYTES: usize = 4 * 1024;
/// The most headers that FFmpeg writes for one window. Most windows need none.
const MOST_QUESTIONS: usize = 32;
/// The least bytes in the body of a `tkhd`.
const TRACK_HEADER_BYTES: usize = 84;
/// The fields of a video sample entry in front of its boxes.
const VISUAL_ENTRY_FIELDS: usize = 78;
/// The sample flag of a sample that is not a keyframe.
const NON_SYNC_SAMPLE: u32 = 0x0001_0000;
/// The bytes in front of each unit of a raw stream.
const START: [u8; 4] = [0, 0, 0, 1];

/// Writes an MP4 for a keyframe of HEVC, or of H.264 when the first value is false. The keyframe
/// has start codes, and its picture can be cut. `None` when there is no answer. The writer then
/// reports the reason.
pub type WriteHeader<'a> = Box<dyn FnMut(bool, Vec<u8>) -> Option<Vec<u8>> + 'a>;

/// Reads the output of a window and adds the headers.
pub struct HeaderFilter<'a> {
    write: WriteHeader<'a>,
    /// Bytes from the start of a box on that wait for the bytes behind them.
    held: Vec<u8>,
    /// The bytes of the present box that are still to come. They go through unread.
    left: u64,
    ftyp: Vec<u8>,
    /// The `moov` that FFmpeg wrote for the window. It goes away when its size is not the one of its
    /// parameter sets ([`HeaderFilter::size_of_first`]).
    first: Option<Movie>,
    movie: Option<Movie>,
    answers: Vec<Answer>,
    /// How many headers FFmpeg had to write.
    questions: usize,
    /// True when each later byte goes through unread.
    passive: bool,
}

/// A `moov` that the page got. The last one is right for the pictures behind it.
#[derive(Clone)]
struct Movie {
    bytes: Vec<u8>,
    video: Video,
}

/// What FFmpeg wrote for the parameter sets of a keyframe.
struct Answer {
    sets: Vec<Vec<u8>>,
    moov: Vec<u8>,
    video: Video,
}

/// The parts of a picture description whose change needs a new header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Format {
    /// The width and the height.
    pub size: [u16; 2],
    /// The bits of a sample above 8, for the luma and for the chroma.
    pub depth: [u8; 2],
}

/// The video track of a `moov`.
#[derive(Clone)]
struct Video {
    track: u32,
    form: UnitForm,
    /// The place of the byte that states the length of the unit sizes.
    length_at: usize,
    format: Format,
    /// The sequence parameter sets whose pictures this header describes.
    sequence_sets: Vec<Vec<u8>>,
    /// The parameter sets in the header.
    sets: Vec<Vec<u8>>,
    /// The starts of the boxes around the `stsd`, from the outside to the inside.
    parents: [usize; 5],
    stsd: Range<usize>,
    /// The width and the height in the `tkhd`.
    shown_size: Range<usize>,
}

/// A sample entry of H.264 or HEVC.
pub(super) struct Entry {
    pub form: UnitForm,
    /// The place of the byte that states the length of the unit sizes.
    length_at: usize,
    format: Format,
    /// The parameter sets of its decoder configuration record.
    sets: Vec<Vec<u8>>,
}

impl Entry {
    /// The parameter sets as they stand in a sample, each behind its size.
    pub fn sized_sets(&self) -> Vec<u8> {
        let sets = self.sets.iter().flat_map(|set| {
            let size = (set.len() as u32).to_be_bytes();
            [&size[4 - self.form.length_size..], set].concat()
        });
        sets.collect()
    }
}

/// A keyframe with a sequence parameter set that the last header does not know.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Keyframe {
    sets: Vec<Vec<u8>>,
    pub sequence_sets: Vec<Vec<u8>>,
    /// The keyframe with start codes, up to [`PICTURE_BYTES`] of its first picture unit.
    pub stream: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Look {
    /// More bytes of the sample are necessary.
    Short,
    /// The last header is right for this sample, or the sample is not as expected.
    Nothing,
    New(Keyframe),
}

/// What to do at the start of a box.
enum Step {
    /// The next bytes go through, and they can end behind the bytes that are there.
    Pass(u64),
    /// More bytes are necessary.
    Wait,
    New(Keyframe),
    /// The output is not one that the filter knows.
    Stop,
}

impl<'a> HeaderFilter<'a> {
    pub fn new(write: WriteHeader<'a>) -> Self {
        Self {
            write,
            held: Vec::new(),
            left: 0,
            ftyp: Vec::new(),
            first: None,
            movie: None,
            answers: Vec::new(),
            questions: 0,
            passive: false,
        }
    }

    /// Take the next bytes of the output, and send the ones that need no more look. Return false when
    /// `send` returned false.
    ///
    /// A new header goes out as a piece of its own. The page changes the type of its SourceBuffer in
    /// front of that piece, and a change of the type drops an unfinished box.
    pub fn pass(&mut self, bytes: &[u8], send: &mut dyn FnMut(Vec<u8>) -> bool) -> bool {
        let mut data = std::mem::take(&mut self.held);
        data.extend_from_slice(bytes);
        let mut at = 0;
        while !self.passive && at < data.len() {
            if self.left > 0 {
                let there = data.len() - at;
                let taken = usize::try_from(self.left).map_or(there, |left| left.min(there));
                self.left -= taken as u64;
                at += taken;
                continue;
            }
            match self.step(&data[at..]) {
                Step::Pass(size) => self.left = size,
                Step::Wait => {
                    self.held = data.split_off(at);
                    break;
                }
                Step::New(keyframe) => {
                    let rest = data.split_off(at);
                    let before = std::mem::replace(&mut data, rest);
                    at = 0;
                    if !before.is_empty() && !send(before) {
                        return false;
                    }
                    match self.header_for(keyframe) {
                        Some(Some(header)) => {
                            if !send(header) {
                                return false;
                            }
                        }
                        Some(None) => {}
                        None => self.passive = true,
                    }
                }
                Step::Stop => self.passive = true,
            }
        }
        data.is_empty() || send(data)
    }

    /// Send what is held, at the end of the output.
    pub fn finish(self, send: &mut dyn FnMut(Vec<u8>) -> bool) {
        if !self.held.is_empty() {
            send(self.held);
        }
    }

    /// Look at the box at the start of `bytes`.
    fn step(&mut self, bytes: &[u8]) -> Step {
        let head = match read_head(bytes) {
            HeadRead::Head(head) => head,
            HeadRead::Short => return Step::Wait,
            HeadRead::Damaged => return Step::Stop,
        };
        if !matches!(&head.kind, b"ftyp" | b"moov" | b"moof") {
            return Step::Pass(head.size);
        }
        if head.size > MOST_BOX_BYTES {
            return Step::Stop;
        }
        let Some(whole) = bytes.get(..head.size as usize) else {
            return Step::Wait;
        };
        match &head.kind {
            b"ftyp" => self.ftyp = whole.to_vec(),
            b"moov" => {
                self.movie = read_video(whole).map(|video| Movie {
                    bytes: whole.to_vec(),
                    video,
                });
                self.first = self.movie.clone();
            }
            _ => {
                if let Some(movie) = &self.movie {
                    match look_behind(bytes, whole.len(), &movie.video) {
                        Look::Short => return Step::Wait,
                        Look::Nothing => {}
                        Look::New(keyframe) => return Step::New(keyframe),
                    }
                }
            }
        }
        Step::Pass(head.size)
    }

    /// The header to send in front of `keyframe`, or `Some(None)` when the last one is right for it.
    /// `None` when there is no answer.
    fn header_for(&mut self, keyframe: Keyframe) -> Option<Option<Vec<u8>>> {
        // The size can go back to the first one, whose header needs no question.
        if let Some(first) = &self.first {
            let known = &first.video.sequence_sets;
            if keyframe.sequence_sets.iter().all(|set| known.contains(set)) {
                let movie = self.movie.as_mut()?;
                if movie.video.format == first.video.format {
                    movie.video.sequence_sets.extend(keyframe.sequence_sets);
                    return Some(None);
                }
                *movie = first.clone();
                return Some(Some([&self.ftyp[..], &movie.bytes].concat()));
            }
        }

        let known = self
            .answers
            .iter()
            .position(|answer| answer.sets == keyframe.sets);
        let index = match known {
            Some(index) => index,
            None => {
                let answer = self.ask(keyframe.sets, &keyframe.stream)?;
                self.answers.push(answer);
                self.answers.len() - 1
            }
        };
        let format = self.answers[index].video.format;
        let mut is_right = self.movie.as_ref()?.video.format == format;
        // Only the first pictures of a window can give its header their size, so one check is enough.
        let is_first_answer = known.is_none() && index == 0;
        let has_this_size = |first: &Movie| first.video.format.size == format.size;
        if is_first_answer
            && self.first.as_ref().is_some_and(has_this_size)
            && self.size_of_first().is_some_and(|size| size != format.size)
        {
            self.first = None;
            is_right = false;
        }
        let movie = self.movie.as_mut()?;
        if is_right {
            // A later keyframe with these sets needs no question.
            movie.video.sequence_sets.extend(keyframe.sequence_sets);
            return Some(None);
        }
        *movie = with_video_of(movie, &self.answers[index])?;
        movie.video.sequence_sets.extend(keyframe.sequence_sets);
        Some(Some([&self.ftyp[..], &movie.bytes].concat()))
    }

    /// The size of the parameter sets in the first header, which can state another one. `None` when
    /// there is no answer.
    ///
    /// FFmpeg takes the size from the first pictures of a window. In an FLV that starts behind a change,
    /// it states that size beside the sets of the head of the file.
    fn size_of_first(&mut self) -> Option<[u16; 2]> {
        let video = self.first.as_ref()?.video.clone();
        let picture = picture_of(&video.sets, video.form)?;
        let stream = [with_starts(&video.sets), picture].concat();
        Some(self.ask(video.sets, &stream)?.video.format.size)
    }

    /// The header that FFmpeg writes for the keyframe `stream` with `sets`. `None` when there is none.
    fn ask(&mut self, sets: Vec<Vec<u8>>, stream: &[u8]) -> Option<Answer> {
        let video = &self.movie.as_ref()?.video;
        let form = video.form;
        if self.questions == MOST_QUESTIONS {
            eprintln!(
                "preview: the parameter sets of a window changed again and again, so it gets no more \
                 headers after {MOST_QUESTIONS}"
            );
            return None;
        }
        self.questions += 1;
        let is_video_set = |set: &&Vec<u8>| form.role_of(set[0]) == UnitRole::VideoSet;
        let stream = if sets.iter().any(|set| is_video_set(&set)) {
            stream.to_vec()
        } else {
            // A keyframe of HEVC can leave out the video parameter set that the header states.
            let sets = video.sets.iter().filter(is_video_set);
            [&with_starts(sets), stream].concat()
        };
        let output = (self.write)(form.hevc, stream)?;
        let moov = find(&output, 0..output.len(), &[b"moov"]);
        let moov = moov.map(|moov| output[moov.start..moov.end].to_vec());
        let answer = moov.and_then(|mut moov| {
            let video = read_video(&moov)?;
            // The samples of the window keep the length of their unit sizes, and FFmpeg states its own
            // length here.
            let length = &mut moov[video.length_at];
            *length = (*length & !3) | (form.length_size as u8 - 1);
            (video.form.hevc == form.hevc).then_some(Answer { sets, moov, video })
        });
        if answer.is_none() {
            report_unusable();
        }
        answer
    }
}

/// `units` as a raw stream.
fn with_starts<'a>(units: impl IntoIterator<Item = &'a Vec<u8>>) -> Vec<u8> {
    let units = units.into_iter();
    units.flat_map(|unit| [&START[..], unit].concat()).collect()
}

/// The start of a keyframe picture that uses the first picture parameter set in `sets`, with a start
/// code. FFmpeg needs only this start to find the size that `sets` state, and the bits behind the
/// number of the set mean nothing. A picture of the file can use a set that is not in `sets`.
fn picture_of(sets: &[Vec<u8>], form: UnitForm) -> Option<Vec<u8>> {
    let number = sets.iter().find_map(|set| match form.set_key(set)? {
        (UnitRole::PictureSet, number) => Some(number),
        _ => None,
    })?;
    // The unit header, and then the fields in front of the number. In H.264, they are the first block 0
    // and the type of an intra slice. In HEVC, they are the flag of the first part and one flag more.
    let (header, fields, length): (&[u8], u64, u32) = if form.hevc {
        (&[19 << 1, 1], 0b10, 2)
    } else {
        (&[0x65], 0b1000_1000, 8)
    };
    // The number plus one, behind a zero for each of its bits after the first.
    let code = u64::from(number) + 1;
    let zeros = code.ilog2();
    let used = length + 2 * zeros + 1;
    let bits = ((fields << (2 * zeros + 1) | code) << (64 - used)) | (u64::MAX >> used);
    Some([&START[..], header, &bits.to_be_bytes(), &[0xFF; 32]].concat())
}

fn report_unusable() {
    eprintln!("preview: FFmpeg wrote no usable header for a new picture size");
}

/// The H.264 or HEVC video of `moov`, a whole box. `None` for another codec, and for a form that a
/// window does not have.
fn read_video(moov: &[u8]) -> Option<Video> {
    let movie = find(moov, 0..moov.len(), &[b"moov"])?;
    let (trak, mdia) = boxes(moov, movie.body())
        .filter(|place| &place.kind == b"trak")
        .find_map(|trak| {
            let mdia = find(moov, trak.body(), &[b"mdia"])?;
            let hdlr = find(moov, mdia.body(), &[b"hdlr"])?;
            let handler = moov[hdlr.body()].get(8..12)?;
            (handler == b"vide").then_some((trak, mdia))
        })?;
    let minf = find(moov, mdia.body(), &[b"minf"])?;
    let stbl = find(moov, minf.body(), &[b"stbl"])?;
    let stsd = find(moov, stbl.body(), &[b"stsd"])?;
    let around = [movie, trak, mdia, minf, stbl];
    // A new `stsd` changes the sizes of the boxes around it, which have 32 bits here.
    if around.iter().any(|place| place.body - place.start != 8) {
        return None;
    }

    let tkhd = find(moov, trak.body(), &[b"tkhd"])?;
    if tkhd.body().len() < TRACK_HEADER_BYTES {
        return None;
    }
    let long_times = moov[tkhd.body] == 1;
    let track = u32_at(moov, tkhd.body + if long_times { 20 } else { 12 })?;

    if u32_at(moov, stsd.body + 4)? != 1 {
        return None;
    }
    let entry = read_entry(moov, boxes(moov, stsd.body + 8..stsd.end).next()?)?;
    let of_sequence = |set: &&Vec<u8>| entry.form.role_of(set[0]) == UnitRole::ParameterSet;
    Some(Video {
        track,
        form: entry.form,
        length_at: entry.length_at,
        format: entry.format,
        sequence_sets: entry.sets.iter().filter(of_sequence).cloned().collect(),
        sets: entry.sets,
        parents: around.map(|place| place.start),
        stsd: stsd.start..stsd.end,
        shown_size: tkhd.end - 8..tkhd.end,
    })
}

/// The format that the header `output` of FFmpeg states.
pub(super) fn format_of(output: &[u8]) -> Option<Format> {
    let moov = find(output, 0..output.len(), &[b"moov"])?;
    Some(read_video(&output[moov.start..moov.end])?.format)
}

/// The sample entry at `entry` of `moov`. `None` for another codec than H.264 and HEVC.
pub(super) fn read_entry(moov: &[u8], entry: BoxPlace) -> Option<Entry> {
    let (hevc, record_kind) = match &entry.kind {
        b"avc1" | b"avc3" => (false, b"avcC"),
        b"hvc1" | b"hev1" => (true, b"hvcC"),
        _ => return None,
    };
    let place = find(
        moov,
        entry.body + VISUAL_ENTRY_FIELDS..entry.end,
        &[record_kind],
    )?;
    let record = &moov[place.body()];
    let length_at = if hevc { 21 } else { 4 };
    let form = UnitForm {
        hevc,
        length_size: usize::from(record.get(length_at)? & 3) + 1,
    };
    let units = record_units(record, hevc)?;
    Some(Entry {
        form,
        length_at: place.body + length_at,
        format: Format {
            size: [
                u16_at(moov, entry.body + 24)?,
                u16_at(moov, entry.body + 26)?,
            ],
            depth: depth_of(record, hevc, &units),
        },
        sets: units
            .iter()
            .filter(|unit| !unit.is_empty())
            .map(|unit| unit.to_vec())
            .collect(),
    })
}

/// The bits above 8 of a luma and of a chroma sample, from the decoder configuration record with
/// `units`. A record of H.264 states them behind its units, and only for the profiles that can have
/// more than 8 bits.
fn depth_of(record: &[u8], hevc: bool, units: &[&[u8]]) -> [u8; 2] {
    let at = if hevc {
        17
    } else {
        // Seven bytes with the two counts, two bytes for the length of each unit, and then the chroma
        // format.
        8 + units.iter().map(|unit| 2 + unit.len()).sum::<usize>()
    };
    [at, at + 1].map(|at| record.get(at).map_or(0, |bits| bits & 7))
}

/// `movie` with the sample entry and the size of the video of `answer`.
fn with_video_of(movie: &Movie, answer: &Answer) -> Option<Movie> {
    let (old, new) = (&movie.video, &answer.video);
    let mut bytes = movie.bytes.clone();
    bytes[old.shown_size.clone()].copy_from_slice(&answer.moov[new.shown_size.clone()]);
    for start in old.parents {
        let size = u32_at(&bytes, start).unwrap_or_default() as usize;
        let size = size - old.stsd.len() + new.stsd.len();
        bytes[start..start + 4].copy_from_slice(&(size as u32).to_be_bytes());
    }
    let stsd = answer.moov[new.stsd.clone()].iter().copied();
    bytes.splice(old.stsd.clone(), stsd);
    let video = read_video(&bytes);
    if video.is_none() {
        report_unusable();
    }
    video.map(|video| Movie { bytes, video })
}

/// Look at the first sample of the video in the fragment at the start of `bytes`: a `moof` of `moof`
/// bytes, and the `mdat` behind it, which can be there in part or not at all.
fn look_behind(bytes: &[u8], moof: usize, video: &Video) -> Look {
    let Some(sample) = first_keyframe(&bytes[..moof], video.track) else {
        return Look::Nothing;
    };
    let mdat = match read_head(&bytes[moof..]) {
        HeadRead::Head(head) if &head.kind == b"mdat" => head,
        HeadRead::Short => return Look::Short,
        _ => return Look::Nothing,
    };
    let mdat_end = mdat.size.saturating_add(moof as u64);
    if sample.start < moof + mdat.length || sample.end as u64 > mdat_end {
        return Look::Nothing;
    }
    // The look ends at the limit, also when more bytes came with one read.
    let end = sample
        .end
        .min(sample.start + MOST_LOOK_BYTES)
        .min(bytes.len());
    let there = bytes.get(sample.start..end).unwrap_or_default();
    match read_keyframe(there, sample.len(), video.form, &video.sequence_sets) {
        Look::Short if there.len() == MOST_LOOK_BYTES => Look::Nothing,
        look => look,
    }
}

/// The place of the first sample of `track` in the fragment of `moof`, a whole box, when that sample
/// is a keyframe. FFmpeg starts a fragment at each keyframe (`frag_keyframe`).
fn first_keyframe(moof: &[u8], track: u32) -> Option<Range<usize>> {
    let fragment = find(moof, 0..moof.len(), &[b"moof"])?;
    let (traf, tfhd) = boxes(moof, fragment.body())
        .filter(|place| &place.kind == b"traf")
        .find_map(|traf| {
            let tfhd = find(moof, traf.body(), &[b"tfhd"])?;
            (u32_at(moof, tfhd.body + 4)? == track).then_some((traf, tfhd))
        })?;
    // Each flag stands for a field that is there, and the fields have the order of the flags.
    let mut fields = Fields::of(moof, tfhd, 8)?;
    // The places in the `trun` count from the start of the `moof`, and not from a place in the file.
    if !fields.has(0x02_0000) || fields.has(0x1) {
        return None;
    }
    fields.take(0x2);
    fields.take(0x8);
    let default_size = fields.take(0x10);
    let default_flags = fields.take(0x20);

    let trun = find(moof, traf.body(), &[b"trun"])?;
    let mut fields = Fields::of(moof, trun, 8)?;
    if u32_at(moof, trun.body + 4)? == 0 {
        return None;
    }
    let start = fields.take(0x1)?;
    let first_flags = fields.take(0x4);
    fields.take(0x100);
    let size = fields.take(0x200).or(default_size)?;
    let own_flags = fields.take(0x400);
    let flags = first_flags.or(own_flags).or(default_flags)?;
    let start = usize::try_from(start).ok()?;
    (flags & NON_SYNC_SAMPLE == 0).then_some(start..start.checked_add(size as usize)?)
}

/// The fields of 32 bits in a full box, each of which a flag of the box announces.
struct Fields<'a> {
    bytes: &'a [u8],
    flags: u32,
    at: usize,
}

impl<'a> Fields<'a> {
    /// The fields of `place` that start `skip` bytes behind the start of its body.
    fn of(bytes: &'a [u8], place: BoxPlace, skip: usize) -> Option<Self> {
        Some(Self {
            bytes: &bytes[..place.end],
            flags: u32_at(bytes, place.body)?,
            at: place.body + skip,
        })
    }

    fn has(&self, flag: u32) -> bool {
        self.flags & flag != 0
    }

    /// The field of `flag`, or `None` when the box does not have it.
    fn take(&mut self, flag: u32) -> Option<u32> {
        if !self.has(flag) {
            return None;
        }
        self.at += 4;
        u32_at(self.bytes, self.at - 4)
    }
}

/// Read the units of a sample of `length` bytes up to its first picture unit. `there` is the part of
/// the sample that came, and `known` are the sequence parameter sets that are not new.
pub(super) fn read_keyframe(
    there: &[u8],
    length: usize,
    form: UnitForm,
    known: &[Vec<u8>],
) -> Look {
    let mut found = Keyframe {
        sets: Vec::new(),
        sequence_sets: Vec::new(),
        stream: Vec::new(),
    };
    let mut at = 0;
    while at + form.length_size < length {
        let start = at + form.length_size;
        let Some(size) = there.get(at..start) else {
            return Look::Short;
        };
        let size = size
            .iter()
            .fold(0usize, |size, byte| (size << 8) | usize::from(*byte));
        if size == 0 || size > length - start {
            return Look::Nothing;
        }
        let Some(&first) = there.get(start) else {
            return Look::Short;
        };
        let role = form.role_of(first);
        let picture = role == UnitRole::Picture;
        if picture && found.sequence_sets.iter().all(|set| known.contains(set)) {
            return Look::Nothing;
        }
        let taken = if picture {
            size.min(PICTURE_BYTES)
        } else {
            size
        };
        let Some(unit) = there.get(start..start + taken) else {
            return Look::Short;
        };
        found.stream.extend_from_slice(&START);
        found.stream.extend_from_slice(unit);
        match role {
            UnitRole::Picture => return Look::New(found),
            UnitRole::ParameterSet => found.sequence_sets.push(unit.to_vec()),
            _ => {}
        }
        if matches!(
            role,
            UnitRole::VideoSet | UnitRole::ParameterSet | UnitRole::PictureSet
        ) {
            found.sets.push(unit.to_vec());
        }
        at = start + size;
    }
    Look::Nothing
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    pub fn boxed(kind: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
        let body = parts.concat();
        [&(body.len() as u32 + 8).to_be_bytes()[..], kind, &body].concat()
    }

    pub fn be(value: u32) -> [u8; 4] {
        value.to_be_bytes()
    }

    /// A picture description. `mark` stands for anything else that a parameter set states, such as
    /// the sample aspect ratio.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Shape {
        pub width: u8,
        pub height: u8,
        pub depth: u8,
        pub mark: u8,
    }

    pub const FIRST: Shape = Shape {
        width: 32,
        height: 18,
        depth: 0,
        mark: 0,
    };
    pub const TALLER: Shape = Shape {
        height: 24,
        ..FIRST
    };

    pub const DEEPER: Shape = Shape { depth: 2, ..FIRST };

    impl Shape {
        /// The sequence parameter set, whose first byte gives its kind.
        fn sequence_set(self, hevc: bool) -> Vec<u8> {
            let kind = if hevc { 33 << 1 } else { 0x67 };
            vec![kind, 1, self.width, self.height, self.depth, self.mark]
        }

        /// The picture parameter set with the number 0, whose code is one bit.
        fn picture_set(self, hevc: bool) -> Vec<u8> {
            let header: &[u8] = if hevc { &[34 << 1, 1] } else { &[0x68] };
            [header, &[0x80 | self.mark]].concat()
        }

        /// The video parameter set of HEVC. [`Shape::keyframe`] leaves it out.
        fn video_set(self) -> Vec<u8> {
            vec![32 << 1, 1, self.height]
        }

        pub fn of_stream(stream: &[u8], hevc: bool) -> Self {
            let start = [0, 0, 0, 1, if hevc { 33 << 1 } else { 0x67 }];
            let at = stream.windows(5).position(|bytes| bytes == start).unwrap() + 4;
            Self {
                width: stream[at + 2],
                height: stream[at + 3],
                depth: stream[at + 4],
                mark: stream[at + 5],
            }
        }

        fn record(self, hevc: bool) -> Vec<u8> {
            let (sequence, picture) = (self.sequence_set(hevc), self.picture_set(hevc));
            let sized = |unit: &[u8]| [&(unit.len() as u16).to_be_bytes()[..], unit].concat();
            if hevc {
                let mut record = vec![1; 23];
                record[17] = 0xF8 | self.depth;
                record[18] = 0xF8 | self.depth;
                record[21] = 3;
                record[22] = 3;
                for (kind, unit) in [(32, &self.video_set()), (33, &sequence), (34, &picture)] {
                    record.extend([kind, 0, 1]);
                    record.extend(sized(unit));
                }
                record
            } else {
                let mut record = vec![1, 100, 0, 30, 0xFF, 0xE1];
                record.extend(sized(&sequence));
                record.push(1);
                record.extend(sized(&picture));
                record.extend([0xFD, 0xF8 | self.depth, 0xF8 | self.depth, 0]);
                record
            }
        }

        /// The sample entry, with the size of `stated`.
        pub fn entry(self, stated: Shape, hevc: bool) -> Vec<u8> {
            boxed(
                if hevc { b"hev1" } else { b"avc1" },
                &[
                    &[0; 24],
                    &[0, stated.width, 0, stated.height],
                    &[0; 50],
                    &boxed(if hevc { b"hvcC" } else { b"avcC" }, &[&self.record(hevc)]),
                    &boxed(b"pasp", &[&be(self.mark.into()), &be(1)]),
                ],
            )
        }

        /// A `moov` with an audio track of the id 1 and this video as the track `track`.
        fn moov(self, track: u32, hevc: bool) -> Vec<u8> {
            self.moov_stating(self, track, hevc)
        }

        /// The same `moov` with the size of `stated`.
        fn moov_stating(self, stated: Shape, track: u32, hevc: bool) -> Vec<u8> {
            let size = [0, stated.width, 0, stated.height];
            let entry = self.entry(stated, hevc);
            let trak = |id: u32, handler: &[u8; 4], size: &[u8], entry: &[u8]| {
                let stsd = boxed(b"stsd", &[&be(0), &be(1), entry]);
                let stbl = boxed(b"stbl", &[&stsd, &boxed(b"stts", &[&be(0), &be(0)])]);
                let minf = boxed(b"minf", &[&stbl]);
                let hdlr = boxed(b"hdlr", &[&be(0), &be(0), handler, &[0; 13]]);
                let mdia = boxed(b"mdia", &[&hdlr, &minf]);
                let tkhd = boxed(b"tkhd", &[&be(3), &[0; 8], &be(id), &[0; 60], size]);
                boxed(b"trak", &[&tkhd, &mdia])
            };
            let shown = [size[0], size[1], 0, 0, size[2], size[3], 0, 0];
            boxed(
                b"moov",
                &[
                    &boxed(b"mvhd", &[&[0; 100]]),
                    &trak(1, b"soun", &[0; 8], &boxed(b"mp4a", &[&[7; 30]])),
                    &trak(track, b"vide", &shown, &entry),
                    &boxed(b"mvex", &[&[9; 40]]),
                ],
            )
        }

        fn header(self, hevc: bool) -> Vec<u8> {
            [ftyp(), self.moov(2, hevc)].concat()
        }

        /// The units of a keyframe with this shape and a picture of `picture` bytes.
        pub fn keyframe(self, hevc: bool, picture: usize) -> Vec<Vec<u8>> {
            vec![
                vec![if hevc { 39 << 1 } else { 6 }, 1, 2],
                self.sequence_set(hevc),
                self.picture_set(hevc),
                picture_unit(hevc, picture),
            ]
        }
    }

    pub fn ftyp() -> Vec<u8> {
        boxed(b"ftyp", &[b"isom", &be(512), b"isomiso6"])
    }

    pub fn picture_unit(hevc: bool, length: usize) -> Vec<u8> {
        let mut unit = vec![0xAB; length];
        unit[0] = if hevc { 19 << 1 } else { 0x65 };
        unit
    }

    fn fragment(units: &[Vec<u8>], sync: bool) -> Vec<u8> {
        let sample = units
            .iter()
            .flat_map(|unit| [&be(unit.len() as u32)[..], unit].concat());
        fragment_of(&sample.collect::<Vec<u8>>(), sync)
    }

    fn audio_fragment() -> Vec<u8> {
        let traf = [
            boxed(b"tfhd", &[&be(0x02_0000), &be(1)]),
            boxed(b"trun", &[&be(0x201), &be(1), &be(68), &be(3)]),
        ];
        let moof = boxed(b"moof", &[&boxed(b"traf", &[&traf.concat()])]);
        [moof, boxed(b"mdat", &[&[1; 3]])].concat()
    }

    /// A fragment with an audio track and the video track 2, which has the sample `sample` and one
    /// more behind it.
    fn fragment_of(sample: &[u8], sync: bool) -> Vec<u8> {
        let build = |offset: u32| {
            let flags = if sync { 0x0200_0000 } else { 0x0101_0000 };
            let audio = boxed(
                b"traf",
                &[
                    &boxed(b"tfhd", &[&be(0x02_0000), &be(1)]),
                    &boxed(b"trun", &[&be(0x201), &be(1), &be(offset), &be(3)]),
                ],
            );
            // As FFmpeg writes it: the flags of the other samples in the `tfhd`.
            let tfhd = [be(0x02_0038), be(2), be(512), be(0), be(0x0101_0000)];
            let trun = [
                be(0xA05),
                be(2),
                be(offset),
                be(flags),
                be(sample.len() as u32),
                be(0),
                be(5),
                be(0),
            ];
            let video = boxed(
                b"traf",
                &[
                    &boxed(b"tfhd", &[&tfhd.concat()]),
                    &boxed(b"trun", &[&trun.concat()]),
                ],
            );
            boxed(
                b"moof",
                &[&boxed(b"mfhd", &[&be(0), &be(1)]), &audio, &video],
            )
        };
        let moof = build(build(0).len() as u32 + 8);
        [moof, boxed(b"mdat", &[sample, &[1; 5], &[2; 3]])].concat()
    }

    fn keyframe_fragment(shape: Shape, hevc: bool) -> Vec<u8> {
        fragment(&shape.keyframe(hevc, 6000), true)
    }

    /// A fragment that starts in the middle of a group of pictures.
    fn other_fragment(hevc: bool) -> Vec<u8> {
        let mut unit = picture_unit(hevc, 900);
        unit[0] = if hevc { 1 << 1 } else { 0x41 };
        fragment(&[unit], false)
    }

    type Questions = Rc<RefCell<Vec<Shape>>>;

    /// A writer that answers as FFmpeg does, with a track of its own number, and keeps the shapes
    /// that it was asked for.
    fn answering() -> (WriteHeader<'static>, Questions) {
        let questions = Questions::default();
        let asked = questions.clone();
        let write: WriteHeader<'static> = Box::new(move |hevc, stream| {
            let shape = Shape::of_stream(&stream, hevc);
            asked.borrow_mut().push(shape);
            Some([ftyp(), shape.moov(1, hevc), boxed(b"mdat", &[&[0; 9]])].concat())
        });
        (write, questions)
    }

    fn refusing() -> WriteHeader<'static> {
        Box::new(|_, _| panic!("no header is necessary"))
    }

    /// What the page gets when `output` comes in pieces of `piece` bytes.
    fn filtered(write: WriteHeader<'static>, output: &[u8], piece: usize) -> Vec<Vec<u8>> {
        let mut filter = HeaderFilter::new(write);
        let mut sent = Vec::new();
        let mut send = |bytes: Vec<u8>| {
            assert!(!bytes.is_empty(), "an empty piece");
            sent.push(bytes);
            true
        };
        for bytes in output.chunks(piece) {
            assert!(filter.pass(bytes, &mut send));
        }
        filter.finish(&mut send);
        sent
    }

    /// Pieces as large as the whole output, as small as one byte, and between them.
    const PIECES: [usize; 5] = [1 << 20, 4096, 700, 9, 1];

    #[test]
    fn a_window_whose_size_stays_goes_through_as_it_came() {
        for hevc in [false, true] {
            let output = [
                FIRST.header(hevc),
                keyframe_fragment(FIRST, hevc),
                other_fragment(hevc),
                keyframe_fragment(FIRST, hevc),
            ]
            .concat();
            for piece in PIECES {
                let sent = filtered(refusing(), &output, piece);
                assert_eq!(sent.concat(), output, "pieces of {piece}");
            }
            // Pieces that hold no part of a keyframe start are not divided.
            let sent = filtered(refusing(), &output, output.len());
            assert_eq!(sent.len(), 1);
        }
    }

    #[test]
    fn a_keyframe_of_another_size_gets_a_header_in_front_of_its_fragment() {
        for hevc in [false, true] {
            let front = [
                FIRST.header(hevc),
                keyframe_fragment(FIRST, hevc),
                other_fragment(hevc),
            ]
            .concat();
            let behind = [
                keyframe_fragment(TALLER, hevc),
                other_fragment(hevc),
                keyframe_fragment(TALLER, hevc),
            ]
            .concat();
            for piece in PIECES {
                let (write, questions) = answering();
                let sent = filtered(write, &[&front[..], &behind].concat(), piece);
                // The new header has the tracks of the old one, and it is a piece of its own.
                let header = TALLER.header(hevc);
                let at = sent.iter().position(|bytes| *bytes == header).unwrap();
                assert_eq!(sent[..at].concat(), front, "pieces of {piece}");
                assert_eq!(sent[at + 1..].concat(), behind, "pieces of {piece}");
                assert_eq!(*questions.borrow(), [TALLER]);
            }
        }
    }

    /// The last fragment of a window can hold one picture, and FFmpeg then states its size only in the
    /// `tfhd`.
    #[test]
    fn a_fragment_of_one_keyframe_gets_a_header() {
        let units = TALLER.keyframe(false, 6000);
        let sample = units
            .iter()
            .flat_map(|unit| [&be(unit.len() as u32)[..], unit].concat());
        let sample = sample.collect::<Vec<u8>>();
        let build = |offset: u32| {
            let size = be(sample.len() as u32);
            let tfhd = [be(0x02_0038), be(2), be(512), size, be(0x0200_0000)];
            let trun = [be(0x805), be(1), be(offset), be(0x0200_0000), be(0)];
            let traf = [
                boxed(b"tfhd", &[&tfhd.concat()]),
                boxed(b"trun", &[&trun.concat()]),
            ];
            boxed(b"moof", &[&boxed(b"traf", &[&traf.concat()])])
        };
        let moof = build(build(0).len() as u32 + 8);
        let fragment = [moof, boxed(b"mdat", &[&sample])].concat();
        let output = [FIRST.header(false), fragment.clone()].concat();
        let sent = filtered(answering().0, &output, 1 << 20);
        assert_eq!(sent, [FIRST.header(false), TALLER.header(false), fragment]);
    }

    #[test]
    fn a_window_that_starts_behind_the_change_gets_both_headers() {
        let (write, _) = answering();
        let fragment = keyframe_fragment(TALLER, false);
        let sent = filtered(
            write,
            &[FIRST.header(false), fragment.clone()].concat(),
            1 << 20,
        );
        assert_eq!(sent, [FIRST.header(false), TALLER.header(false), fragment]);
    }

    /// A Matroska file can have unit sizes of two bytes, and a window keeps them.
    #[test]
    fn a_new_header_states_the_length_of_the_unit_sizes_of_the_window() {
        let short = |shape: Shape| {
            let mut header = shape.header(false);
            let at = header.windows(4).position(|kind| kind == b"avcC").unwrap();
            assert_eq!(header[at + 8], 0xFF);
            header[at + 8] = 0xFD;
            header
        };
        let units = TALLER.keyframe(false, 6000);
        let sample = units
            .iter()
            .flat_map(|unit| [&(unit.len() as u16).to_be_bytes()[..], unit].concat());
        let fragment = fragment_of(&sample.collect::<Vec<u8>>(), true);
        let output = [short(FIRST), fragment.clone()].concat();
        let sent = filtered(answering().0, &output, 1 << 20);
        assert_eq!(sent, [short(FIRST), short(TALLER), fragment]);
    }

    #[test]
    fn a_keyframe_of_another_depth_gets_a_header() {
        for hevc in [false, true] {
            let shapes = [DEEPER, FIRST, DEEPER];
            let fragments = shapes.map(|shape| keyframe_fragment(shape, hevc));
            let output = [&FIRST.header(hevc)[..], &fragments.concat()].concat();
            let (write, questions) = answering();
            let sent = filtered(write, &output, 1 << 20);
            let mut expected = vec![FIRST.header(hevc)];
            for (shape, fragment) in shapes.iter().zip(fragments) {
                expected.extend([shape.header(hevc), fragment]);
            }
            assert_eq!(sent, expected, "hevc {hevc}");
            // The size is the same, so the first header has its question, but only one time.
            assert_eq!(*questions.borrow(), [DEEPER, FIRST]);
        }
    }

    /// FFmpeg takes the size from the first pictures of a window, and an FLV gives it the parameter sets
    /// of the head of the file.
    #[test]
    fn a_first_header_with_the_size_of_other_sets_does_not_count() {
        // The new pictures can also have another depth.
        for (hevc, new) in [
            (false, TALLER),
            (true, TALLER),
            (false, Shape { depth: 2, ..TALLER }),
        ] {
            let first = [ftyp(), FIRST.moov_stating(TALLER, 2, hevc)].concat();
            let fragments = [new, new, FIRST, new].map(|shape| keyframe_fragment(shape, hevc));
            let output = [&first[..], &fragments.concat()].concat();
            let expected = [
                first,
                new.header(hevc),
                fragments[..2].concat(),
                FIRST.header(hevc),
                fragments[2].clone(),
                new.header(hevc),
                fragments[3].clone(),
            ];
            for piece in PIECES {
                let (write, questions) = answering();
                let sent = filtered(write, &output, piece);
                assert!(sent.concat() == expected.concat(), "pieces of {piece}");
                // The second question is the one for the size of the first header.
                assert_eq!(*questions.borrow(), [new, FIRST, FIRST]);
            }
        }
    }

    #[test]
    fn the_question_for_the_first_header_has_its_sets_and_a_picture_that_uses_them() {
        let output = [
            ftyp(),
            FIRST.moov_stating(TALLER, 2, true),
            keyframe_fragment(TALLER, true),
        ];
        let streams = Rc::new(RefCell::new(Vec::new()));
        let kept = streams.clone();
        let write: WriteHeader<'static> = Box::new(move |_, stream| {
            kept.borrow_mut().push(stream);
            (kept.borrow().len() == 1).then(|| TALLER.header(true))
        });
        let sent = filtered(write, &output.concat(), 1 << 20);
        let sets = [
            FIRST.video_set(),
            FIRST.sequence_set(true),
            FIRST.picture_set(true),
        ];
        let form = UnitForm {
            hevc: true,
            length_size: 4,
        };
        let question = [with_starts(&sets), picture_of(&sets, form).unwrap()].concat();
        assert_eq!(streams.borrow()[1..], [question]);
        // Without an answer to it, the output goes on as it came. A change of only the sample aspect
        // ratio must get no header.
        assert_eq!(sent.concat(), output.concat());
    }

    #[test]
    fn a_picture_of_our_own_names_the_picture_set() {
        let sets = |numbers: &[u8], hevc: bool| {
            let units = numbers.iter().map(|&code| {
                let header: &[u8] = if hevc { &[34 << 1, 1] } else { &[0x68] };
                [header, &[code]].concat()
            });
            let sequence = FIRST.sequence_set(hevc);
            [sequence].into_iter().chain(units).collect::<Vec<_>>()
        };
        for (hevc, codes, start) in [
            // The numbers 0, 1 and 6 have the codes 1, 010 and 00111.
            (false, &[0b1000_0000][..], &[0x65, 0b1000_1000, 0xFF][..]),
            (false, &[0b0101_1111], &[0x65, 0b1000_1000, 0b0101_1111]),
            (false, &[0b0011_1111], &[0x65, 0b1000_1000, 0b0011_1111]),
            (true, &[0b1000_0000], &[0x26, 1, 0b1011_1111]),
            (true, &[0b0101_1111], &[0x26, 1, 0b1001_0111]),
            // The first set counts.
            (true, &[0b0011_1111, 0b1000_0000], &[0x26, 1, 0b1000_1111]),
        ] {
            let form = UnitForm {
                hevc,
                length_size: 4,
            };
            let picture = picture_of(&sets(codes, hevc), form).unwrap();
            let start = [&START[..], start, &[0xFF; 32]].concat();
            assert_eq!(picture[..start.len()], start, "{codes:?} {hevc}");
            assert_eq!(picture_of(&sets(&[], hevc), form), None);
        }
    }

    /// WebKit stops at a header that changes only the sample aspect ratio.
    #[test]
    fn another_set_for_the_same_size_gets_no_header_and_no_question_later() {
        let other = Shape { mark: 4, ..FIRST };
        let output = [
            FIRST.header(false),
            keyframe_fragment(FIRST, false),
            keyframe_fragment(other, false),
            keyframe_fragment(FIRST, false),
            keyframe_fragment(other, false),
        ]
        .concat();
        let (write, questions) = answering();
        assert_eq!(filtered(write, &output, 700).concat(), output);
        // The second question is the one for the size of the first header.
        assert_eq!(*questions.borrow(), [other, FIRST]);
    }

    #[test]
    fn a_size_that_comes_again_gets_its_header_again_without_a_question() {
        let fragments = [TALLER, FIRST, TALLER, FIRST].map(|shape| keyframe_fragment(shape, false));
        let output = [&FIRST.header(false)[..], &fragments.concat()].concat();
        let (write, questions) = answering();
        let sent = filtered(write, &output, 1 << 20);
        let expected = [
            FIRST.header(false),
            TALLER.header(false),
            fragments[0].clone(),
            FIRST.header(false),
            fragments[1].clone(),
            TALLER.header(false),
            fragments[2].clone(),
            FIRST.header(false),
            fragments[3].clone(),
        ];
        assert_eq!(sent, expected);
        assert_eq!(*questions.borrow(), [TALLER]);
    }

    /// The first header is there already, so a question that fails does not matter.
    #[test]
    fn the_first_size_gets_its_header_again_also_when_no_more_answers_come() {
        let lower = Shape { height: 9, ..FIRST };
        let fragments = [TALLER, FIRST, lower, FIRST].map(|shape| keyframe_fragment(shape, false));
        let mut answers = 1;
        let write: WriteHeader<'static> = Box::new(move |_, _| {
            answers -= 1;
            (answers == 0).then(|| TALLER.header(false))
        });
        let output = [&FIRST.header(false)[..], &fragments.concat()].concat();
        let sent = filtered(write, &output, 1 << 20);
        let expected = [
            FIRST.header(false),
            TALLER.header(false),
            fragments[0].clone(),
            FIRST.header(false),
            fragments[1..].concat(),
        ];
        assert!(sent.concat() == expected.concat());
    }

    /// WebKit stops at a header that changes only the sample aspect ratio.
    #[test]
    fn the_first_size_gets_no_header_when_the_last_one_has_the_same_size() {
        let other = Shape { mark: 4, ..FIRST };
        let fragments = [TALLER, other, FIRST].map(|shape| keyframe_fragment(shape, false));
        let output = [&FIRST.header(false)[..], &fragments.concat()].concat();
        let (write, questions) = answering();
        let sent = filtered(write, &output, 1 << 20);
        let expected = [
            FIRST.header(false),
            TALLER.header(false),
            fragments[0].clone(),
            other.header(false),
            fragments[1..].concat(),
        ];
        assert!(sent.concat() == expected.concat());
        // The first header had its question, or needed none, when another header followed it.
        assert_eq!(*questions.borrow(), [TALLER, other]);
    }

    /// The container can state more than the parameter sets, such as a sample aspect ratio.
    #[test]
    fn a_first_header_with_the_size_of_its_sets_comes_again_as_it_was() {
        let other = Shape { mark: 4, ..FIRST };
        let mut first = FIRST.header(false);
        let ratio = first.windows(4).position(|kind| kind == b"pasp").unwrap() + 4;
        first[ratio + 3] = 7;
        let fragments = [other, TALLER, FIRST].map(|shape| keyframe_fragment(shape, false));
        let output = [&first[..], &fragments.concat()].concat();
        let sent = filtered(answering().0, &output, 1 << 20);
        let expected = [
            first.clone(),
            fragments[0].clone(),
            TALLER.header(false),
            fragments[1].clone(),
            first,
            fragments[2].clone(),
        ];
        assert!(sent.concat() == expected.concat());
    }

    #[test]
    fn a_window_whose_sets_change_again_and_again_stops_the_questions() {
        // The question for the first header counts too, and only the same size needs it.
        for (shape, headers) in [(TALLER, 1), (FIRST, 0)] {
            let shape_of = |mark: usize| Shape {
                mark: mark as u8 + 1,
                ..shape
            };
            let output = (0..MOST_QUESTIONS + 5).fold(FIRST.header(false), |output, mark| {
                [output, keyframe_fragment(shape_of(mark), false)].concat()
            });
            let (write, questions) = answering();
            let sent = filtered(write, &output, 4096).concat();
            assert_eq!(questions.borrow().len(), MOST_QUESTIONS);
            assert_eq!(
                sent.len(),
                output.len() + headers * shape.header(false).len()
            );
            let last = keyframe_fragment(shape_of(MOST_QUESTIONS + 4), false);
            assert!(sent.ends_with(&last));
        }
    }

    #[test]
    fn a_window_without_an_answer_goes_on_as_it_came() {
        let output = [
            FIRST.header(false),
            keyframe_fragment(FIRST, false),
            keyframe_fragment(TALLER, false),
            keyframe_fragment(TALLER, false),
        ]
        .concat();
        let answers: [(&str, Option<Vec<u8>>); 5] = [
            ("no answer", None),
            ("no output", Some(Vec::new())),
            ("no moov", Some(ftyp())),
            ("a cut moov", Some(TALLER.moov(1, false)[..300].to_vec())),
            ("another codec", Some(TALLER.moov(1, true))),
        ];
        for (name, answer) in answers {
            for piece in PIECES {
                let count = Rc::new(RefCell::new(0));
                let asked = count.clone();
                let answer = answer.clone();
                let write: WriteHeader<'static> = Box::new(move |_, _| {
                    *asked.borrow_mut() += 1;
                    answer.clone()
                });
                let sent = filtered(write, &output, piece);
                assert_eq!(sent.concat(), output, "{name}, pieces of {piece}");
                assert_eq!(*count.borrow(), 1, "{name}");
            }
        }
    }

    #[test]
    fn output_that_is_not_as_expected_goes_through_as_it_came() {
        let header = FIRST.header(false);
        let changed = keyframe_fragment(TALLER, false);
        let with = |from: &[u8], to: &[u8]| {
            assert_eq!(from.len(), to.len());
            let mut bytes = changed.clone();
            let at = bytes
                .windows(from.len())
                .position(|part| part == from)
                .unwrap();
            bytes[at..at + to.len()].copy_from_slice(to);
            bytes
        };
        let run = [be(0xA05), be(2)].concat();
        let no_offset = [be(0xA04), be(2)].concat();
        let first_unit = [&be(3)[..], &[6, 1, 2]].concat();
        let moof = u32_at(&changed, 0).unwrap() as usize;
        let whole = find(&changed, 0..moof, &[b"moof"]).unwrap();
        let traf = boxes(&changed, whole.body()).last().unwrap();
        // The place of the first sample in the `moof`, its flags, and its size.
        let run_at = find(&changed, traf.body(), &[b"trun"]).unwrap().body + 8;
        let track_at = find(&changed, traf.body(), &[b"tfhd"]).unwrap().body;
        let with_number = |at: usize, value: u32| {
            let mut bytes = changed.clone();
            bytes[at..at + 4].copy_from_slice(&be(value));
            bytes
        };
        let picture = TALLER.keyframe(false, 6000).pop().unwrap();
        let picture_size = be(picture.len() as u32);
        let mut other_codec = header.clone();
        let at = other_codec
            .windows(4)
            .position(|kind| kind == b"avc1")
            .unwrap();
        other_codec[at..at + 4].copy_from_slice(b"vp09");
        let cases: Vec<(&str, Vec<u8>)> = vec![
            (
                "a fragment that starts with no keyframe",
                [
                    header.clone(),
                    fragment(&TALLER.keyframe(false, 6000), false),
                ]
                .concat(),
            ),
            ("no header", changed.clone()),
            (
                "a fragment without a video",
                [header.clone(), audio_fragment()].concat(),
            ),
            ("another codec", [other_codec, changed.clone()].concat()),
            (
                "a box that is not an mdat behind the moof",
                [header.clone(), with(b"mdat", b"free")].concat(),
            ),
            (
                "places that do not count from the moof",
                [header.clone(), with_number(track_at, 0)].concat(),
            ),
            (
                "a run without a place",
                [header.clone(), with(&run, &no_offset)].concat(),
            ),
            (
                "a sample behind the mdat",
                [header.clone(), with_number(run_at, 1 << 20)].concat(),
            ),
            (
                "a sample longer than the mdat",
                [
                    header.clone(),
                    with_number(run_at + 8, 7000),
                    header.clone(),
                ]
                .concat(),
            ),
            (
                "a unit without a size",
                [header.clone(), with(&first_unit, &[0; 7])].concat(),
            ),
            (
                "a picture longer than its sample",
                [
                    header.clone(),
                    with(
                        &[&picture_size[..], &picture[..8]].concat(),
                        &[&be(9000)[..], &picture[..8]].concat(),
                    ),
                ]
                .concat(),
            ),
            (
                "a box without a size",
                [
                    header.clone(),
                    be(0).to_vec(),
                    b"mdat".to_vec(),
                    changed.clone(),
                ]
                .concat(),
            ),
            (
                "a sample without a picture",
                [
                    header.clone(),
                    fragment(&[TALLER.sequence_set(false)], true),
                ]
                .concat(),
            ),
        ];
        for (name, output) in cases {
            for piece in PIECES {
                let sent = filtered(refusing(), &output, piece);
                assert_eq!(sent.concat(), output, "{name}, pieces of {piece}");
            }
        }
    }

    #[test]
    fn an_output_that_ends_early_goes_out_to_its_last_byte() {
        let output = [FIRST.header(false), keyframe_fragment(TALLER, false)].concat();
        let picture = output.len() - 6000;
        for end in [3, 20, 300, FIRST.header(false).len() + 50, picture] {
            for piece in PIECES {
                let sent = filtered(refusing(), &output[..end], piece);
                assert_eq!(sent.concat(), output[..end], "cut at {end}");
            }
        }
    }

    #[test]
    fn the_filter_holds_only_the_start_of_a_keyframe() {
        let send_all = &mut |_: Vec<u8>| true;
        // The sets are known, so the picture goes through as it comes.
        let mut filter = HeaderFilter::new(refusing());
        let large = fragment(&FIRST.keyframe(false, 3 << 20), true);
        filter.pass(&FIRST.header(false), send_all);
        filter.pass(&large[..1000], send_all);
        assert!(filter.held.is_empty());

        // Other units in front of the picture do not hold the window back for long.
        let mut filter = HeaderFilter::new(refusing());
        let mut units = TALLER.keyframe(false, 100);
        units.insert(2, vec![6; 3 << 20]);
        let long = fragment(&units, true);
        filter.pass(&FIRST.header(false), send_all);
        for piece in long.chunks(1000) {
            filter.pass(piece, send_all);
            assert!(filter.held.len() < MOST_LOOK_BYTES + 3000);
        }
        assert!(filter.held.is_empty());
    }

    /// The size of the reads does not matter for the limit.
    #[test]
    fn sets_behind_the_limit_of_the_look_get_no_question() {
        let mut units = TALLER.keyframe(false, 6000);
        units.insert(1, vec![6; 68_000]);
        let output = [FIRST.header(false), fragment(&units, true)].concat();
        for piece in PIECES {
            let sent = filtered(refusing(), &output, piece);
            assert_eq!(sent.concat(), output, "pieces of {piece}");
        }
    }

    #[test]
    fn the_writer_gets_the_keyframe_with_start_codes_and_a_cut_picture() {
        let own_video_set = [TALLER.video_set(), vec![1]].concat();
        for (hevc, inside, in_front) in [
            (false, None, None),
            // The video parameter set comes from the header when the keyframe has none.
            (true, None, Some(FIRST.video_set())),
            (true, Some(own_video_set), None),
        ] {
            let streams = Rc::new(RefCell::new(Vec::new()));
            let kept = streams.clone();
            let write: WriteHeader<'static> = Box::new(move |_, stream| {
                kept.borrow_mut().push(stream);
                None
            });
            let units = |picture| {
                [
                    inside.clone().into_iter().collect(),
                    TALLER.keyframe(hevc, picture),
                ]
                .concat()
            };
            let output = [FIRST.header(hevc), fragment(&units(6000), true)].concat();
            filtered(write, &output, 700);
            let units = [in_front.into_iter().collect(), units(PICTURE_BYTES)].concat();
            assert_eq!(*streams.borrow(), [with_starts(&units)]);
        }
    }

    #[test]
    fn a_keyframe_without_a_video_set_gets_the_one_of_the_last_header() {
        let lower = Shape { height: 9, ..FIRST };
        let output = [
            FIRST.header(true),
            keyframe_fragment(TALLER, true),
            keyframe_fragment(lower, true),
        ]
        .concat();
        let streams = Rc::new(RefCell::new(Vec::new()));
        let kept = streams.clone();
        let write: WriteHeader<'static> = Box::new(move |hevc, stream| {
            let shape = Shape::of_stream(&stream, hevc);
            kept.borrow_mut().push(stream);
            Some(shape.header(hevc))
        });
        filtered(write, &output, 1 << 20);
        for (stream, header) in streams.borrow().iter().zip([FIRST, TALLER]) {
            assert!(stream.starts_with(&with_starts(&[header.video_set()])));
        }
        assert_eq!(streams.borrow().len(), 2);
    }

    #[test]
    fn nothing_goes_out_after_the_page_refused_a_piece() {
        for refused_at in 1..=3 {
            let (write, _) = answering();
            let mut filter = HeaderFilter::new(write);
            let output = [
                FIRST.header(false),
                keyframe_fragment(FIRST, false),
                keyframe_fragment(TALLER, false),
            ]
            .concat();
            let mut count = 0;
            let mut send = |_: Vec<u8>| {
                count += 1;
                count < refused_at
            };
            assert!(!filter.pass(&output, &mut send));
            assert_eq!(count, refused_at);
        }
    }
}
