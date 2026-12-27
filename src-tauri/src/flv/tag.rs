//! The byte layout of an FLV file: the file header, the tag header, and what a tag holds.
//!
//! An FLV file is a 9-byte header, a 4-byte `PreviousTagSize0` of zero, and then tags. Each tag
//! is an 11-byte header, `data_size` bytes of data, and a 4-byte `PreviousTagSize` that repeats
//! the length of the tag (11 + `data_size`). That trailing length is what lets a reader find tag
//! boundaries from an arbitrary byte offset and walk backward (see `scan`).
//!
//! The timestamp of a tag is its decode time in milliseconds. A video tag of H.264 or HEVC also
//! carries a composition time offset, so its presentation time is the timestamp plus that offset
//! (ADR 046). Its frame data is a chain of NAL units, each after its length, and its decoder
//! configuration gives the size of that length.

use std::collections::BTreeSet;

/// The signature at the start of every FLV file.
pub const SIGNATURE: &[u8; 3] = b"FLV";
/// The length of the fixed part of the file header.
pub const FILE_HEADER_LEN: usize = 9;
/// The length of a tag header.
pub const TAG_HEADER_LEN: usize = 11;
/// The length of the `PreviousTagSize` field after each tag, and of `PreviousTagSize0`.
pub const PREVIOUS_TAG_SIZE_LEN: usize = 4;
/// The bytes of tag data that [`classify`] reads. An enhanced H.264 frame needs eight: the
/// header byte, the FourCC, and the 24-bit composition time.
pub const ROLE_PREFIX_LEN: usize = 8;

const TAG_TYPE_AUDIO: u8 = 8;
const TAG_TYPE_VIDEO: u8 = 9;
const TAG_TYPE_SCRIPT: u8 = 18;

/// The fields of the file header that the reader uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileHeader {
    pub has_audio: bool,
    pub has_video: bool,
    /// The offset of the first byte after the header, where `PreviousTagSize0` starts.
    pub data_offset: u32,
}

impl FileHeader {
    /// The offset of the first tag.
    pub fn first_tag_offset(&self) -> u64 {
        u64::from(self.data_offset) + PREVIOUS_TAG_SIZE_LEN as u64
    }
}

/// Parse the file header, or return `None` when the bytes are not an FLV header.
pub fn parse_file_header(bytes: &[u8]) -> Option<FileHeader> {
    if bytes.len() < FILE_HEADER_LEN || &bytes[..3] != SIGNATURE {
        return None;
    }
    let data_offset = u32::from_be_bytes([bytes[5], bytes[6], bytes[7], bytes[8]]);
    if (data_offset as usize) < FILE_HEADER_LEN {
        return None;
    }
    Some(FileHeader {
        has_audio: bytes[4] & 0x04 != 0,
        has_video: bytes[4] & 0x01 != 0,
        data_offset,
    })
}

/// The three kinds of FLV tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TagKind {
    Audio,
    Video,
    Script,
}

/// The fields of a tag header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TagHeader {
    pub kind: TagKind,
    pub data_size: u32,
    /// The decode time in milliseconds: 24 bits and an 8-bit extension above them.
    pub timestamp: u32,
}

impl TagHeader {
    /// The length of the whole tag on disk, with its trailing `PreviousTagSize`.
    pub fn total_len(&self) -> u64 {
        TAG_HEADER_LEN as u64 + u64::from(self.data_size) + PREVIOUS_TAG_SIZE_LEN as u64
    }

    /// The value that the trailing `PreviousTagSize` of this tag must hold.
    pub fn previous_tag_size(&self) -> u32 {
        TAG_HEADER_LEN as u32 + self.data_size
    }
}

/// Parse a tag header, or return `None` when the bytes cannot be one.
///
/// The checks are strict on purpose, because a resync tries this at arbitrary offsets inside tag
/// data: the type must be audio, video or script with the reserved bits and the filter
/// (encryption) bit clear, and the stream id must be 0, as the specification requires. An
/// encrypted FLV is therefore not readable, which no recorder that QuipClip targets writes.
pub fn parse_tag_header(bytes: &[u8]) -> Option<TagHeader> {
    if bytes.len() < TAG_HEADER_LEN || bytes[8..11] != [0, 0, 0] {
        return None;
    }
    let kind = match bytes[0] {
        TAG_TYPE_AUDIO => TagKind::Audio,
        TAG_TYPE_VIDEO => TagKind::Video,
        TAG_TYPE_SCRIPT => TagKind::Script,
        _ => return None,
    };
    let data_size = u32::from_be_bytes([0, bytes[1], bytes[2], bytes[3]]);
    let timestamp = u32::from_be_bytes([bytes[7], bytes[4], bytes[5], bytes[6]]);
    Some(TagHeader {
        kind,
        data_size,
        timestamp,
    })
}

/// What a tag holds, read from the first bytes of its data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagRole {
    /// A decoder configuration: an AVC or HEVC sequence header, an AAC AudioSpecificConfig, or
    /// an enhanced sequence start. A window head carries these (ADR 046).
    Config,
    /// A video frame that starts a GOP, with its composition time offset in milliseconds.
    Keyframe { composition_ms: i32 },
    /// Any other video frame.
    VideoFrame { composition_ms: i32 },
    /// An audio frame.
    AudioFrame,
    /// A script tag, or a media tag that carries no frame: a sequence end, a command frame, or
    /// enhanced metadata and multitrack packets, which this reader does not follow.
    Other,
}

impl TagRole {
    /// True for a frame of either kind, which ends the head of a file (see `head`).
    pub fn is_frame(&self) -> bool {
        matches!(
            self,
            TagRole::Keyframe { .. } | TagRole::VideoFrame { .. } | TagRole::AudioFrame
        )
    }

    /// The composition time offset of a video frame, and 0 for everything else.
    pub fn composition_ms(&self) -> i32 {
        match self {
            TagRole::Keyframe { composition_ms } | TagRole::VideoFrame { composition_ms } => {
                *composition_ms
            }
            _ => 0,
        }
    }
}

/// Classify a tag from up to [`ROLE_PREFIX_LEN`] bytes at the start of its data.
pub fn classify(kind: TagKind, data: &[u8]) -> TagRole {
    match kind {
        TagKind::Video => classify_video(data),
        TagKind::Audio => classify_audio(data),
        TagKind::Script => TagRole::Other,
    }
}

const VIDEO_FRAME_TYPE_KEY: u8 = 1;
const VIDEO_FRAME_TYPE_COMMAND: u8 = 5;
const VIDEO_CODEC_AVC: u8 = 7;
/// The codec id that some content delivery networks use for HEVC in a legacy FLV tag.
const VIDEO_CODEC_HEVC_EXTENSION: u8 = 12;
const VIDEO_EX_HEADER: u8 = 0x80;
const VIDEO_PACKET_SEQUENCE_START: u8 = 0;
const VIDEO_PACKET_CODED_FRAMES: u8 = 1;
const VIDEO_PACKET_CODED_FRAMES_X: u8 = 3;
const VIDEO_PACKET_MPEG2TS_SEQUENCE_START: u8 = 5;

fn classify_video(data: &[u8]) -> TagRole {
    let Some(&first) = data.first() else {
        return TagRole::Other;
    };
    let frame_type = (first >> 4) & 0x07;
    if frame_type == VIDEO_FRAME_TYPE_COMMAND {
        return TagRole::Other;
    }
    let frame = |composition_ms: i32| {
        if frame_type == VIDEO_FRAME_TYPE_KEY {
            TagRole::Keyframe { composition_ms }
        } else {
            TagRole::VideoFrame { composition_ms }
        }
    };

    if first & VIDEO_EX_HEADER != 0 {
        // Enhanced FLV: the low nibble is the packet type and a FourCC follows. Only `avc1` and
        // `hvc1` coded frames carry a composition time.
        let packet_type = first & 0x0F;
        let Some(four_cc) = data.get(1..5) else {
            return TagRole::Other;
        };
        return match packet_type {
            VIDEO_PACKET_SEQUENCE_START | VIDEO_PACKET_MPEG2TS_SEQUENCE_START => TagRole::Config,
            VIDEO_PACKET_CODED_FRAMES if four_cc == b"avc1" || four_cc == b"hvc1" => {
                match data.get(5..8) {
                    Some(bytes) => frame(signed_24(bytes)),
                    None => TagRole::Other,
                }
            }
            VIDEO_PACKET_CODED_FRAMES | VIDEO_PACKET_CODED_FRAMES_X => frame(0),
            _ => TagRole::Other,
        };
    }

    match first & 0x0F {
        VIDEO_CODEC_AVC | VIDEO_CODEC_HEVC_EXTENSION => match (data.get(1), data.get(2..5)) {
            (Some(0), Some(_)) => TagRole::Config,
            (Some(1), Some(bytes)) => frame(signed_24(bytes)),
            _ => TagRole::Other,
        },
        // A legacy codec such as VP6 or Sorenson H.263 has no configuration and no B-frames.
        _ => frame(0),
    }
}

/// The size in bytes of the NAL unit lengths in the frames of the video configuration tag
/// `data`, from its AVC or HEVC decoder configuration record (ISO/IEC 14496-15). `None` for
/// another codec, a record too short to hold the size, or a size of 3, which Chromium refuses.
pub fn nal_length_size(data: &[u8]) -> Option<usize> {
    let first = *data.first()?;
    let hevc = if first & VIDEO_EX_HEADER != 0 {
        if first & 0x0F != VIDEO_PACKET_SEQUENCE_START {
            return None;
        }
        match data.get(1..5)? {
            b"avc1" => false,
            b"hvc1" => true,
            _ => return None,
        }
    } else {
        // Packet type 0 is the sequence header of the legacy tag.
        if data.get(1) != Some(&0) {
            return None;
        }
        match first & 0x0F {
            VIDEO_CODEC_AVC => false,
            VIDEO_CODEC_HEVC_EXTENSION => true,
            _ => return None,
        }
    };
    // Both forms put the record after five bytes: the legacy header and the composition time, or
    // the enhanced header and the FourCC.
    let record = data.get(5..)?;
    let size_byte = *record.get(if hevc { 21 } else { 4 })?;
    match (size_byte & 0x03) + 1 {
        3 => None,
        size => Some(usize::from(size)),
    }
}

/// How the frames behind a video configuration tag of H.264 or HEVC hold their NAL units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnitForm {
    /// True for HEVC, and false for H.264.
    pub hevc: bool,
    /// The size in bytes of the NAL unit lengths in the frames.
    pub length_size: usize,
}

/// The one sequence parameter set (SPS) that a video configuration tag holds. An SPS describes the
/// pictures that use it: their size, sample aspect ratio, pixel format and colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParameterSet<'a> {
    pub form: UnitForm,
    /// The whole NAL unit.
    pub unit: &'a [u8],
}

/// The kinds of NAL unit that [`UnitForm::role_of`] tells apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum UnitRole {
    /// A video parameter set, which only HEVC has. A sequence parameter set selects it.
    VideoSet,
    /// A sequence parameter set.
    ParameterSet,
    /// A picture parameter set (PPS), through which a picture selects its sequence parameter set.
    PictureSet,
    /// A part of a coded picture.
    Picture,
    Other,
}

/// The kind and the number of a parameter set. A picture selects its sets by their numbers, and a
/// decoder replaces a set when another one with the same key comes.
pub type SetKey = (UnitRole, u32);

/// Parameter sets in the order of the stream, each with its key and as its whole NAL unit.
pub type KeyedSets = Vec<(SetKey, Vec<u8>)>;

/// True when a decoder that takes `sets` keeps nothing of the earlier sets with these keys.
///
/// A decoder ties a set to the set that it selects at the time when it comes. So each key comes once,
/// and each kind comes in front of the kind that selects it.
pub fn stand_alone(sets: &KeyedSets) -> bool {
    let keys: BTreeSet<_> = sets.iter().map(|(key, _)| key).collect();
    keys.len() == sets.len() && sets.is_sorted_by_key(|((role, _), _)| *role)
}

impl ParameterSet<'_> {
    /// True when `other` describes the same pictures.
    pub fn same_pictures(&self, other: &Self) -> bool {
        self.form.hevc == other.form.hevc && self.unit == other.unit
    }
}

impl UnitForm {
    /// The role of a NAL unit whose first byte is `first`.
    pub fn role_of(&self, first: u8) -> UnitRole {
        if self.hevc {
            match (first >> 1) & 0x3F {
                HEVC_VPS => UnitRole::VideoSet,
                HEVC_SPS => UnitRole::ParameterSet,
                HEVC_PPS => UnitRole::PictureSet,
                0..=31 => UnitRole::Picture,
                _ => UnitRole::Other,
            }
        } else {
            match first & 0x1F {
                AVC_SPS => UnitRole::ParameterSet,
                AVC_PPS => UnitRole::PictureSet,
                1..=5 => UnitRole::Picture,
                _ => UnitRole::Other,
            }
        }
    }
}

impl UnitForm {
    /// The key of the parameter set `unit`, or `None` for another unit and for a damaged one. A set of
    /// a higher layer of HEVC gives `None` too, because a decoder can pass over it.
    pub fn set_key(&self, unit: &[u8]) -> Option<SetKey> {
        let role = self.role_of(*unit.first()?);
        let mut bits = Bits::of(unit, KEY_BYTES);
        if self.hevc {
            // One bit and the type, the layer, and then its sublayer.
            bits.skip(7);
            if bits.read(6)? != 0 {
                return None;
            }
            bits.skip(3);
        }
        match (role, self.hevc) {
            // A number of four bits.
            (UnitRole::VideoSet, _) => return Some((role, bits.read(4)?)),
            // The header, the profile, the constraints and the level.
            (UnitRole::ParameterSet, false) => bits.skip(32),
            (UnitRole::PictureSet, false) => bits.skip(8),
            (UnitRole::PictureSet, true) => {}
            (UnitRole::ParameterSet, true) => {
                // The number of the video parameter set.
                bits.skip(4);
                let layers = bits.read(3)?;
                // The nesting flag, the general profile, and the general level.
                bits.skip(1 + 88 + 8);
                // Two flags for each lower layer: it has a profile, and it has a level.
                let mut of_layers = 0;
                for _ in 0..layers {
                    of_layers += 88 * bits.read(1)? as usize;
                    of_layers += 8 * bits.read(1)? as usize;
                }
                if layers > 0 {
                    bits.skip(2 * (8 - layers as usize));
                }
                bits.skip(of_layers);
            }
            (UnitRole::Picture | UnitRole::Other, _) => return None,
        }
        Some((role, bits.exponential_golomb()?))
    }
}

/// The bytes of a parameter set that [`UnitForm::set_key`] can need. The longest profile of an HEVC
/// stream ends in front of this.
const KEY_BYTES: usize = 128;

/// The color values that a sequence parameter set names ([`UnitForm::named_colors`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NamedColors {
    /// The range.
    pub range: bool,
    /// The primaries, the transfer characteristic and the matrix, which always come together.
    pub description: bool,
}

/// The H.264 profiles whose sequence parameter sets name the form of the samples.
const AVC_HIGH_PROFILES: [u32; 11] = [100, 110, 122, 244, 44, 83, 86, 118, 128, 138, 144];

impl UnitForm {
    /// The color values that the sequence parameter set `unit` names, or `None` for a damaged one.
    ///
    /// The H.264 decoder of FFmpeg keeps each value of an earlier set while a new one does not name it.
    /// The HEVC decoder sets such a value back, so for HEVC each set counts as one that names all.
    pub fn named_colors(&self, unit: &[u8]) -> Option<NamedColors> {
        if self.hevc {
            return Some(NamedColors {
                range: true,
                description: true,
            });
        }
        let mut bits = Bits::of(unit, unit.len());
        bits.skip(8);
        let profile = bits.read(8)?;
        // The constraints, the level, and the number of the set.
        bits.skip(16);
        bits.exponential_golomb()?;
        if AVC_HIGH_PROFILES.contains(&profile) {
            let separate = bits.exponential_golomb()? == 3;
            if separate {
                bits.skip(1);
            }
            // The two depths, and a flag for a coding without a loss.
            bits.exponential_golomb()?;
            bits.exponential_golomb()?;
            bits.skip(1);
            if bits.read(1)? == 1 {
                for list in 0..if separate { 12 } else { 8 } {
                    if bits.read(1)? == 1 {
                        bits.skip_scaling_list(if list < 6 { 16 } else { 64 })?;
                    }
                }
            }
        }
        // The numbers of the frames, and the order of the pictures.
        bits.exponential_golomb()?;
        match bits.exponential_golomb()? {
            0 => {
                bits.exponential_golomb()?;
            }
            1 => {
                bits.skip(1);
                bits.exponential_golomb()?;
                bits.exponential_golomb()?;
                for _ in 0..bits.exponential_golomb()? {
                    bits.exponential_golomb()?;
                }
            }
            _ => {}
        }
        // The reference frames, the width and the height.
        bits.exponential_golomb()?;
        bits.skip(1);
        bits.exponential_golomb()?;
        bits.exponential_golomb()?;
        let only_frames = bits.read(1)? == 1;
        bits.skip(if only_frames { 1 } else { 2 });
        // The rows and the columns that a decoder removes.
        if bits.read(1)? == 1 {
            for _ in 0..4 {
                bits.exponential_golomb()?;
            }
        }
        if bits.read(1)? == 0 {
            return Some(NamedColors::default());
        }
        // The shape of a pixel, and the overscan.
        if bits.read(1)? == 1 && bits.read(8)? == 255 {
            bits.skip(32);
        }
        if bits.read(1)? == 1 {
            bits.skip(1);
        }
        let range = bits.read(1)? == 1;
        if range {
            // The kind of the video, and the range.
            bits.skip(4);
        }
        Some(NamedColors {
            range,
            description: range && bits.read(1)? == 1,
        })
    }
}

/// The bits of the start of a NAL unit.
struct Bits {
    bytes: Vec<u8>,
    /// The number of the next bit.
    next: usize,
}

impl Bits {
    /// The first `limit` bytes of `unit`, without the byte 3 that an encoder puts behind two zeros.
    fn of(unit: &[u8], limit: usize) -> Self {
        let mut bytes = Vec::with_capacity(limit.min(unit.len()));
        let mut zeros = 0;
        for &byte in unit.iter().take(limit) {
            if zeros >= 2 && byte == 3 {
                zeros = 0;
                continue;
            }
            zeros = if byte == 0 { zeros + 1 } else { 0 };
            bytes.push(byte);
        }
        Self { bytes, next: 0 }
    }

    fn skip(&mut self, count: usize) {
        self.next += count;
    }

    /// The next `count` bits as a number, or `None` behind the end. `count` is at most 32.
    fn read(&mut self, count: u32) -> Option<u32> {
        let mut value = 0;
        for _ in 0..count {
            let byte = *self.bytes.get(self.next / 8)?;
            value = (value << 1) | u32::from((byte >> (7 - self.next % 8)) & 1);
            self.next += 1;
        }
        Some(value)
    }

    /// The next number in the code of both codecs: as many zeros as bits behind the first one.
    fn exponential_golomb(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.read(1)? == 0 {
            zeros += 1;
        }
        // No number that this reader needs is greater.
        if zeros > 16 {
            return None;
        }
        Some((1 << zeros) - 1 + self.read(zeros)?)
    }

    /// Pass over a scaling list of H.264 with `count` values. Each value is a difference to the last
    /// one, and a zero ends the list.
    fn skip_scaling_list(&mut self, count: usize) -> Option<()> {
        let mut last = 8;
        for _ in 0..count {
            let code = self.exponential_golomb()? as i32;
            let difference = if code % 2 == 1 {
                (code + 1) / 2
            } else {
                -code / 2
            };
            last = (last + difference).rem_euclid(256);
            if last == 0 {
                break;
            }
        }
        Some(())
    }
}

/// The type of a sequence parameter set among the NAL units of H.264, and of HEVC.
const AVC_SPS: u8 = 7;
const HEVC_SPS: u8 = 33;
/// The type of a video parameter set of HEVC.
const HEVC_VPS: u8 = 32;
/// The type of a picture parameter set in both codecs.
const AVC_PPS: u8 = 8;
const HEVC_PPS: u8 = 34;
/// The offset of the count of sequence parameter sets in an AVC decoder configuration record.
const AVC_SET_COUNT: usize = 5;
/// The offset of the count of unit arrays in an HEVC decoder configuration record.
const HEVC_ARRAY_COUNT: usize = 22;

/// The sequence parameter set of the H.264 or HEVC configuration tag `data`. `None` for another
/// codec, for a damaged record, and for a record with no set or with more than one, because each
/// picture can then select its own.
pub fn only_parameter_set(data: &[u8]) -> Option<ParameterSet<'_>> {
    let form = unit_form(data)?;
    // The record comes after five bytes in both forms of the tag.
    let unit = only_set_of(data.get(5..)?, form.hevc)?;
    Some(ParameterSet { form, unit })
}

/// The form of the frames behind the H.264 or HEVC configuration tag `data`, or `None` for another
/// codec.
fn unit_form(data: &[u8]) -> Option<UnitForm> {
    let length_size = nal_length_size(data)?;
    let first = *data.first()?;
    // `nal_length_size` accepts no other codec than these two.
    let hevc = if first & VIDEO_EX_HEADER != 0 {
        data.get(1..5)? == b"hvc1"
    } else {
        first & 0x0F == VIDEO_CODEC_HEVC_EXTENSION
    };
    Some(UnitForm { hevc, length_size })
}

/// The form of the frames behind the H.264 or HEVC configuration tag `data`, and the parameter sets
/// of the tag. `None` for another codec, and for a damaged tag.
pub fn keyed_sets(data: &[u8]) -> Option<(UnitForm, KeyedSets)> {
    let (form, units) = parameter_sets(data)?;
    let mut sets = KeyedSets::new();
    for unit in units {
        // An HEVC tag can hold other units too.
        if form.role_of(*unit.first()?) != UnitRole::Other {
            sets.push((form.set_key(unit)?, unit.to_vec()));
        }
    }
    Some((form, sets))
}

/// The form of the frames behind the H.264 or HEVC configuration tag `data`, and each NAL unit that
/// the tag holds. `None` for another codec, and for a damaged record.
pub fn parameter_sets(data: &[u8]) -> Option<(UnitForm, Vec<&[u8]>)> {
    let form = unit_form(data)?;
    Some((form, record_units(data.get(5..)?, form.hevc)?))
}

/// Each NAL unit that the decoder configuration record `record` of H.264 holds, or of HEVC when
/// `hevc`. `None` for a damaged record.
pub fn record_units(record: &[u8], hevc: bool) -> Option<Vec<&[u8]>> {
    let mut units = Vec::new();
    if hevc {
        let mut position = HEVC_ARRAY_COUNT + 1;
        for _ in 0..*record.get(HEVC_ARRAY_COUNT)? {
            let count = big_endian_16(record, position + 1)?;
            position += 3;
            for _ in 0..count {
                units.push(sized_unit(record, &mut position)?);
            }
        }
    } else {
        // The sequence parameter sets, and then the picture parameter sets behind a count of their
        // own.
        let mut position = AVC_SET_COUNT;
        for count_bits in [0x1F, 0xFF] {
            let count = *record.get(position)? & count_bits;
            position += 1;
            for _ in 0..count {
                units.push(sized_unit(record, &mut position)?);
            }
        }
    }
    Some(units)
}

/// True when the decoder configuration record `record` of H.264, or of HEVC when `hevc`, holds one
/// sequence parameter set. An MP4 and a Matroska file have such a record in their header.
///
/// False for a damaged record, and for parameter sets in another form, which this reader does not
/// know.
pub fn holds_one_parameter_set(record: &[u8], hevc: bool) -> bool {
    // The version of a record. The other form starts with a zero.
    record.first() == Some(&1) && only_set_of(record, hevc).is_some()
}

/// The one sequence parameter set of a decoder configuration record, or `None` when it holds none or
/// more than one.
fn only_set_of(record: &[u8], hevc: bool) -> Option<&[u8]> {
    let mut units: Vec<&[u8]> = Vec::new();
    if hevc {
        let mut position = HEVC_ARRAY_COUNT + 1;
        for _ in 0..*record.get(HEVC_ARRAY_COUNT)? {
            let kind = record.get(position)? & 0x3F;
            let count = big_endian_16(record, position + 1)?;
            position += 3;
            for _ in 0..count {
                let unit = sized_unit(record, &mut position)?;
                if kind == HEVC_SPS {
                    units.push(unit);
                }
            }
        }
    } else {
        let mut position = AVC_SET_COUNT + 1;
        for _ in 0..*record.get(AVC_SET_COUNT)? & 0x1F {
            units.push(sized_unit(record, &mut position)?);
        }
    }
    match units[..] {
        [unit] if !unit.is_empty() => Some(unit),
        _ => None,
    }
}

/// The unit at `position` of `record`, after its length of two bytes. `position` moves behind it.
fn sized_unit<'a>(record: &'a [u8], position: &mut usize) -> Option<&'a [u8]> {
    let start = *position + 2;
    let end = start + big_endian_16(record, *position)?;
    *position = end;
    record.get(start..end)
}

fn big_endian_16(bytes: &[u8], position: usize) -> Option<usize> {
    let bytes = bytes.get(position..position + 2)?;
    Some(usize::from(u16::from_be_bytes([bytes[0], bytes[1]])))
}

/// The NAL units of the H.264 or HEVC video frame tag `data`, or `None` for any other tag.
pub fn frame_nal_units(data: &[u8]) -> Option<&[u8]> {
    let first = *data.first()?;
    if (first >> 4) & 0x07 == VIDEO_FRAME_TYPE_COMMAND {
        return None;
    }
    if first & VIDEO_EX_HEADER != 0 {
        let four_cc = data.get(1..5)?;
        if four_cc != b"avc1" && four_cc != b"hvc1" {
            return None;
        }
        return match first & 0x0F {
            // The composition time comes after the FourCC.
            VIDEO_PACKET_CODED_FRAMES => data.get(8..),
            VIDEO_PACKET_CODED_FRAMES_X => data.get(5..),
            _ => None,
        };
    }
    match (first & 0x0F, data.get(1)) {
        // Packet type 1 is a frame, after the packet type and the composition time.
        (VIDEO_CODEC_AVC | VIDEO_CODEC_HEVC_EXTENSION, Some(1)) => data.get(5..),
        _ => None,
    }
}

/// True when `units` is a chain of NAL units, each after a length of `length_size` bytes, that
/// ends exactly at its end, with no unit of length 0. This is the test of Chromium's MP4 parser
/// (`AVC::ConvertFrameToAnnexB`), which fails the append of the whole segment when a sample does
/// not pass it. An empty frame passes this test. FFmpeg's FLV demuxer gives no packet for it.
pub fn nal_units_fill(units: &[u8], length_size: usize) -> bool {
    let mut position = 0usize;
    while position.saturating_add(length_size) < units.len() {
        let size = units[position..position + length_size]
            .iter()
            .fold(0usize, |size, byte| (size << 8) | usize::from(*byte));
        if size == 0 {
            return false;
        }
        position = position.saturating_add(length_size).saturating_add(size);
    }
    position == units.len()
}

const SOUND_FORMAT_AAC: u8 = 10;
const SOUND_FORMAT_EX_HEADER: u8 = 9;
const AUDIO_PACKET_SEQUENCE_START: u8 = 0;
const AUDIO_PACKET_CODED_FRAMES: u8 = 1;

fn classify_audio(data: &[u8]) -> TagRole {
    let Some(&first) = data.first() else {
        return TagRole::Other;
    };
    match first >> 4 {
        SOUND_FORMAT_AAC => match data.get(1) {
            Some(0) => TagRole::Config,
            Some(_) => TagRole::AudioFrame,
            None => TagRole::Other,
        },
        SOUND_FORMAT_EX_HEADER => match first & 0x0F {
            AUDIO_PACKET_SEQUENCE_START => TagRole::Config,
            AUDIO_PACKET_CODED_FRAMES => TagRole::AudioFrame,
            _ => TagRole::Other,
        },
        _ => TagRole::AudioFrame,
    }
}

/// The codec of an audio tag: the sound format of a legacy tag, or the FourCC of an enhanced tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioCodec {
    Legacy(u8),
    Enhanced([u8; 4]),
}

impl AudioCodec {
    /// True when the frames of this codec need a configuration tag before them: legacy AAC, and
    /// every enhanced codec but MP3.
    pub fn needs_config(self) -> bool {
        match self {
            AudioCodec::Legacy(format) => format == SOUND_FORMAT_AAC,
            AudioCodec::Enhanced(fourcc) => &fourcc != b".mp3",
        }
    }
}

/// True when the configuration of the codec that ffprobe calls `name` is a tag of its own in an
/// FLV, which FFmpeg and [`classify`] know. The other codecs, as MP3 and VP6, have none.
pub fn has_config_tag(name: &str) -> bool {
    matches!(
        name,
        "h264" | "hevc" | "vvc" | "av1" | "vp9" | "aac" | "ac3" | "eac3" | "opus" | "flac"
    )
}

/// The codec of the data of an audio tag and the length of its codec header, or `None` when the
/// data is too short to name a codec.
pub fn audio_codec(data: &[u8]) -> Option<(AudioCodec, usize)> {
    let first = *data.first()?;
    match first >> 4 {
        SOUND_FORMAT_EX_HEADER => {
            let fourcc: [u8; 4] = data.get(1..5)?.try_into().ok()?;
            Some((AudioCodec::Enhanced(fourcc), 5))
        }
        SOUND_FORMAT_AAC => Some((AudioCodec::Legacy(SOUND_FORMAT_AAC), 2)),
        format => Some((AudioCodec::Legacy(format), 1)),
    }
}

/// Read a big-endian signed 24-bit integer.
fn signed_24(bytes: &[u8]) -> i32 {
    let value = (i32::from(bytes[0]) << 16) | (i32::from(bytes[1]) << 8) | i32::from(bytes[2]);
    (value << 8) >> 8
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flv::test_support::{avc_config_of, avc_sequence_set, avc_set};

    #[test]
    fn parses_the_file_header_and_refuses_other_bytes() {
        let header = [b'F', b'L', b'V', 1, 0x05, 0, 0, 0, 9];
        assert_eq!(
            parse_file_header(&header),
            Some(FileHeader {
                has_audio: true,
                has_video: true,
                data_offset: 9
            })
        );
        assert_eq!(parse_file_header(&header).unwrap().first_tag_offset(), 13);
        assert_eq!(parse_file_header(b"FLX\x01\x05\0\0\0\x09"), None);
        assert_eq!(parse_file_header(b"FLV\x01\x05\0\0\0\x08"), None);
        assert_eq!(parse_file_header(b"FLV"), None);
    }

    #[test]
    fn reads_the_timestamp_extension_as_the_high_byte() {
        let bytes = [9, 0, 0, 10, 0x12, 0x34, 0x56, 0x78, 0, 0, 0];
        let header = parse_tag_header(&bytes).unwrap();
        assert_eq!(header.kind, TagKind::Video);
        assert_eq!(header.data_size, 10);
        assert_eq!(header.timestamp, 0x7812_3456);
        assert_eq!(header.total_len(), 25);
        assert_eq!(header.previous_tag_size(), 21);
    }

    #[test]
    fn refuses_a_tag_header_with_a_stream_id_a_filter_bit_or_an_unknown_type() {
        assert!(parse_tag_header(&[9, 0, 0, 1, 0, 0, 0, 0, 0, 0, 1]).is_none());
        assert!(parse_tag_header(&[9 | 0x20, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]).is_none());
        assert!(parse_tag_header(&[7, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]).is_none());
        assert!(parse_tag_header(&[18, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]).is_some());
        assert!(parse_tag_header(&[8, 0, 0, 1, 0, 0, 0, 0, 0, 0]).is_none());
    }

    #[test]
    fn names_the_codecs_with_a_configuration_tag() {
        for name in [
            "h264", "hevc", "vvc", "av1", "vp9", "aac", "ac3", "eac3", "opus", "flac",
        ] {
            assert!(has_config_tag(name), "{name}");
        }
        for name in ["mp3", "vp6f", "flv1", "pcm_s16le", "speex", ""] {
            assert!(!has_config_tag(name), "{name}");
        }
    }

    #[test]
    fn classifies_legacy_avc_tags() {
        assert_eq!(
            classify(TagKind::Video, &[0x17, 0, 0, 0, 0]),
            TagRole::Config
        );
        assert_eq!(
            classify(TagKind::Video, &[0x17, 1, 0, 0, 67]),
            TagRole::Keyframe { composition_ms: 67 }
        );
        assert_eq!(
            classify(TagKind::Video, &[0x27, 1, 0xFF, 0xFF, 0xDF]),
            TagRole::VideoFrame {
                composition_ms: -33
            }
        );
        assert_eq!(
            classify(TagKind::Video, &[0x17, 2, 0, 0, 0]),
            TagRole::Other
        );
        assert_eq!(classify(TagKind::Video, &[0x17, 1]), TagRole::Other);
        assert_eq!(classify(TagKind::Video, &[0x57, 0]), TagRole::Other);
    }

    #[test]
    fn classifies_the_hevc_extension_and_legacy_codecs() {
        assert_eq!(
            classify(TagKind::Video, &[0x1C, 1, 0, 0, 33]),
            TagRole::Keyframe { composition_ms: 33 }
        );
        assert_eq!(
            classify(TagKind::Video, &[0x14]),
            TagRole::Keyframe { composition_ms: 0 }
        );
        assert_eq!(
            classify(TagKind::Video, &[0x24]),
            TagRole::VideoFrame { composition_ms: 0 }
        );
        assert_eq!(classify(TagKind::Video, &[]), TagRole::Other);
    }

    #[test]
    fn classifies_enhanced_video_tags() {
        // Key frame, sequence start, hvc1.
        assert_eq!(
            classify(TagKind::Video, &[0x90, b'h', b'v', b'c', b'1']),
            TagRole::Config
        );
        // Key frame, coded frames with a composition time.
        assert_eq!(
            classify(TagKind::Video, &[0x91, b'h', b'v', b'c', b'1', 0, 0, 40]),
            TagRole::Keyframe { composition_ms: 40 }
        );
        // Inter frame, coded frames X: no composition time.
        assert_eq!(
            classify(TagKind::Video, &[0xA3, b'h', b'v', b'c', b'1']),
            TagRole::VideoFrame { composition_ms: 0 }
        );
        // AV1 coded frames carry no composition time.
        assert_eq!(
            classify(TagKind::Video, &[0x91, b'a', b'v', b'0', b'1']),
            TagRole::Keyframe { composition_ms: 0 }
        );
        // Sequence end and multitrack packets carry no frame for this reader.
        assert_eq!(
            classify(TagKind::Video, &[0x92, b'h', b'v', b'c', b'1']),
            TagRole::Other
        );
        assert_eq!(
            classify(TagKind::Video, &[0x96, b'h', b'v', b'c', b'1']),
            TagRole::Other
        );
        assert_eq!(classify(TagKind::Video, &[0x91, b'h']), TagRole::Other);
    }

    #[test]
    fn a_chain_of_nal_units_must_end_exactly_at_the_end_of_the_frame() {
        assert!(nal_units_fill(&[], 4));
        assert!(nal_units_fill(&[0, 0, 0, 2, 0x65, 0x88], 4));
        assert!(nal_units_fill(
            &[0, 0, 0, 1, 0x09, 0, 0, 0, 2, 0x65, 0x88],
            4
        ));
        assert!(nal_units_fill(&[2, 0x65, 0x88, 1, 0x41], 1));
        assert!(nal_units_fill(&[0, 2, 0x65, 0x88], 2));
        // The last frame of a recording that was cut: a length of 202 with no unit after it.
        assert!(!nal_units_fill(&[0, 0, 0, 0xCA], 4));
        assert!(!nal_units_fill(&[0, 0, 0, 0, 0, 0, 0, 1, 0x41], 4));
        for trailing in 1..=3 {
            let mut units = vec![0, 0, 0, 1, 0x41];
            units.extend(std::iter::repeat_n(0, trailing));
            assert!(!nal_units_fill(&units, 4), "{trailing} trailing bytes");
        }
        assert!(!nal_units_fill(&[0, 0, 0, 9, 0x65, 0x88], 4));
        assert!(!nal_units_fill(&[0xFF, 0xFF, 0xFF, 0xFF, 0x65], 4));
    }

    #[test]
    fn reads_the_nal_length_size_of_an_avc_or_hevc_configuration() {
        let avc = |size_byte: u8| vec![0x17, 0, 0, 0, 0, 1, 0x64, 0, 0x28, size_byte, 0xE1];
        assert_eq!(nal_length_size(&avc(0xFF)), Some(4));
        assert_eq!(nal_length_size(&avc(0xFD)), Some(2));
        assert_eq!(nal_length_size(&avc(0xFC)), Some(1));
        assert_eq!(nal_length_size(&avc(0xFE)), None);
        // A record too short to hold the size, as the configuration of the test recordings.
        assert_eq!(nal_length_size(&[0x17, 0, 0, 0, 0, 1, 0x64, 0, 1]), None);
        // A frame is no configuration.
        assert_eq!(
            nal_length_size(&[0x17, 1, 0, 0, 0, 1, 0x64, 0, 0x28, 0xFF]),
            None
        );

        let mut hevc = vec![0x1C, 0, 0, 0, 0];
        hevc.extend(std::iter::repeat_n(0, 21));
        hevc.push(0xF3);
        assert_eq!(nal_length_size(&hevc), Some(4));
        assert_eq!(nal_length_size(&hevc[..hevc.len() - 1]), None);

        let mut enhanced = vec![0x90, b'h', b'v', b'c', b'1'];
        enhanced.extend(std::iter::repeat_n(0, 21));
        enhanced.push(0xF1);
        assert_eq!(nal_length_size(&enhanced), Some(2));
        let enhanced_avc = [0x90, b'a', b'v', b'c', b'1', 1, 0x64, 0, 0x28, 0xFF];
        assert_eq!(nal_length_size(&enhanced_avc), Some(4));
        assert_eq!(
            nal_length_size(&[0x90, b'a', b'v', b'0', b'1', 0x81, 0, 0, 0, 0]),
            None
        );
        assert_eq!(nal_length_size(&[0x12, 0, 0, 0, 0, 1, 0, 0, 0, 0xFF]), None);
        assert_eq!(nal_length_size(&[]), None);
    }

    #[test]
    fn finds_the_nal_units_of_each_form_of_video_frame() {
        let units: &[u8] = &[0, 0, 0, 1, 0x41];
        let legacy = [&[0x27, 1, 0, 0, 33][..], units].concat();
        assert_eq!(frame_nal_units(&legacy), Some(units));
        let hevc = [&[0x1C, 1, 0, 0, 0][..], units].concat();
        assert_eq!(frame_nal_units(&hevc), Some(units));
        let coded = [&[0x91, b'h', b'v', b'c', b'1', 0, 0, 40][..], units].concat();
        assert_eq!(frame_nal_units(&coded), Some(units));
        let coded_x = [&[0xA3, b'a', b'v', b'c', b'1'][..], units].concat();
        assert_eq!(frame_nal_units(&coded_x), Some(units));
        // A configuration, a sequence end, a legacy codec, AV1 and a command frame hold none.
        assert_eq!(frame_nal_units(&[0x17, 0, 0, 0, 0, 1, 0x64]), None);
        assert_eq!(frame_nal_units(&[0x17, 2, 0, 0, 0]), None);
        assert_eq!(frame_nal_units(&[0x24, 1, 2, 3]), None);
        assert_eq!(frame_nal_units(&[0x91, b'a', b'v', b'0', b'1', 1, 2]), None);
        assert_eq!(frame_nal_units(&[0x57, 1, 0, 0, 0]), None);
        assert_eq!(frame_nal_units(&[]), None);
    }

    #[test]
    fn names_the_codec_of_audio_data() {
        assert_eq!(
            audio_codec(&[0xAF, 1, 9]),
            Some((AudioCodec::Legacy(10), 2))
        );
        assert_eq!(audio_codec(&[0x2F, 0xFF]), Some((AudioCodec::Legacy(2), 1)));
        assert_eq!(
            audio_codec(&[0x91, b'O', b'p', b'u', b's', 7]),
            Some((AudioCodec::Enhanced(*b"Opus"), 5))
        );
        assert_eq!(audio_codec(&[0x91, b'O', b'p']), None);
        assert_eq!(audio_codec(&[]), None);
        assert!(AudioCodec::Legacy(10).needs_config());
        assert!(!AudioCodec::Legacy(2).needs_config());
        assert!(AudioCodec::Enhanced(*b"mp4a").needs_config());
        assert!(!AudioCodec::Enhanced(*b".mp3").needs_config());
    }

    #[test]
    fn classifies_audio_tags() {
        assert_eq!(classify(TagKind::Audio, &[0xAF, 0]), TagRole::Config);
        assert_eq!(classify(TagKind::Audio, &[0xAF, 1]), TagRole::AudioFrame);
        assert_eq!(classify(TagKind::Audio, &[0x2F]), TagRole::AudioFrame);
        assert_eq!(classify(TagKind::Audio, &[0x90, b'O']), TagRole::Config);
        assert_eq!(classify(TagKind::Audio, &[0x91, b'O']), TagRole::AudioFrame);
        assert_eq!(classify(TagKind::Audio, &[0x94, b'O']), TagRole::Other);
        assert_eq!(classify(TagKind::Audio, &[0xAF]), TagRole::Other);
        assert_eq!(classify(TagKind::Script, &[2, 0, 10]), TagRole::Other);
    }

    /// The data of an HEVC configuration with the arrays `arrays`, each the type of its units and
    /// the units.
    fn hevc_config(prefix: &[u8], arrays: &[(u8, &[&[u8]])]) -> Vec<u8> {
        let mut data = prefix.to_vec();
        let mut record = [0u8; 23];
        record[0] = 1;
        record[21] = 0xFF;
        record[22] = arrays.len() as u8;
        data.extend_from_slice(&record);
        for (kind, units) in arrays {
            data.push(0x80 | kind);
            data.extend_from_slice(&(units.len() as u16).to_be_bytes());
            for unit in *units {
                data.extend_from_slice(&(unit.len() as u16).to_be_bytes());
                data.extend_from_slice(unit);
            }
        }
        data
    }

    #[test]
    fn a_configuration_with_one_parameter_set_gives_it() {
        let (first, second) = (avc_set(1), avc_set(2));
        for length_size in [1, 2, 4] {
            let data = avc_config_of(length_size, &[&first]);
            let set = only_parameter_set(&data).unwrap();
            assert_eq!(set.unit, first);
            assert_eq!(set.form.length_size, usize::from(length_size));
        }
        // Each picture can select its own set of two.
        assert_eq!(
            only_parameter_set(&avc_config_of(4, &[&first, &second])),
            None
        );
        assert_eq!(only_parameter_set(&avc_config_of(4, &[])), None);
        assert_eq!(only_parameter_set(&avc_config_of(4, &[&[]])), None);

        let (vps, sps, pps) = ([0x40, 1, 9], [0x42, 1, 7, 7], [0x44, 1]);
        let arrays: [(u8, &[&[u8]]); 3] = [(32, &[&vps]), (33, &[&sps]), (34, &[&pps, &pps])];
        for prefix in [&[0x1C, 0, 0, 0, 0][..], &[0x90, b'h', b'v', b'c', b'1']] {
            let data = hevc_config(prefix, &arrays);
            assert_eq!(only_parameter_set(&data).unwrap().unit, sps);
            let data = hevc_config(prefix, &[(33, &[&sps, &sps])]);
            assert_eq!(only_parameter_set(&data), None);
            let data = hevc_config(prefix, &[(33, &[&sps]), (33, &[&sps])]);
            assert_eq!(only_parameter_set(&data), None);
            assert_eq!(only_parameter_set(&hevc_config(prefix, &[])), None);
        }
    }

    #[test]
    fn a_record_of_a_file_header_tells_whether_it_holds_one_parameter_set() {
        let (first, second) = (avc_set(1), avc_set(2));
        let sps = [0x42, 1, 7, 7];
        let hevc = |arrays: &[(u8, &[&[u8]])]| {
            let mut record = hevc_config(&[0x1C, 0, 0, 0, 0], arrays)[5..].to_vec();
            record[0] = 1;
            record
        };
        let avc = |sets: &[&[u8]]| avc_config_of(4, sets)[5..].to_vec();
        for (record, is_hevc, one) in [
            (avc(&[&first]), false, true),
            (avc(&[&first, &second]), false, false),
            (avc(&[]), false, false),
            (hevc(&[(33, &[&sps])]), true, true),
            (hevc(&[(33, &[&sps, &sps])]), true, false),
            // The sets with start codes, as a transport stream has them.
            ([&[0, 0, 0, 1][..], &first].concat(), false, false),
            (Vec::new(), false, false),
        ] {
            assert_eq!(holds_one_parameter_set(&record, is_hevc), one, "{record:?}");
        }
    }

    #[test]
    fn a_cut_configuration_and_one_of_another_codec_give_no_parameter_set() {
        let sps = [0x42, 1, 7, 7];
        let hevc = hevc_config(&[0x1C, 0, 0, 0, 0], &[(33, &[&sps])]);
        for (data, end_of_set) in [
            (avc_config_of(4, &[&avc_set(1)]), 5 + 8 + 6),
            (hevc, 38 - 3),
        ] {
            assert!(only_parameter_set(&data).is_some());
            for length in 0..end_of_set {
                assert_eq!(only_parameter_set(&data[..length]), None, "{length}");
            }
        }
        for data in [
            &[0x90, b'a', b'v', b'0', b'1', 0x81, 0, 0, 0][..],
            &[0x14, 0, 0, 0],
            &[],
        ] {
            assert_eq!(only_parameter_set(data), None);
        }
    }

    #[test]
    fn a_configuration_gives_each_of_its_parameter_sets() {
        let (set, other) = (avc_set(1), avc_set(2));
        let sets = |config: &[u8]| {
            let (_, units) = parameter_sets(config)?;
            Some(units.into_iter().map(<[u8]>::to_vec).collect::<Vec<_>>())
        };
        let picture_set = vec![0x68, 0xEE];
        let avc = avc_config_of(4, &[&set, &other]);
        let wanted = vec![set.clone(), other.clone(), picture_set];
        assert_eq!(sets(&avc), Some(wanted));
        assert_eq!(sets(&avc[..avc.len() - 1]), None);

        let picture_set = [34 << 1, 1, 7];
        let arrays: [(u8, &[&[u8]]); 2] = [(33, &[&set, &other]), (34, &[&picture_set])];
        let hevc = hevc_config(&[0x1C, 0, 0, 0, 0], &arrays);
        let wanted = vec![set, other, picture_set.to_vec()];
        assert_eq!(sets(&hevc), Some(wanted));
        // Another codec.
        assert_eq!(sets(&[0x12, 0, 0, 0, 0, 1]), None);
    }

    #[test]
    fn a_parameter_set_has_the_number_that_a_picture_selects() {
        let avc = UnitForm {
            hevc: false,
            length_size: 4,
        };
        let hevc = UnitForm { hevc: true, ..avc };
        let (sequence, picture) = (UnitRole::ParameterSet, UnitRole::PictureSet);
        // The profile and the level of an HEVC stream, with the byte that an encoder puts behind two
        // zeros. This is what x265 writes.
        let profile = [1, 0x60, 0, 0, 3, 0, 0x90, 0, 0, 3, 0, 0, 3, 0, 0x3C];
        let hevc_set = |layers: u8, behind: &[u8]| {
            [&[0x42, 1, (layers << 1) | 1], &profile[..], behind].concat()
        };
        for (form, unit, key) in [
            (avc, vec![0x67, 0x64, 0, 0x1F, 0xAC], Some((sequence, 0))),
            (avc, vec![0x27, 0x42, 0xC0, 0x1F, 0x40], Some((sequence, 1))),
            // 00000100001 is 32, over the limit of two bytes.
            (
                avc,
                vec![0x67, 0x64, 0, 0x1F, 0x04, 0x20],
                Some((sequence, 32)),
            ),
            (avc, vec![0x68, 0xEE], Some((picture, 0))),
            (avc, vec![0x68, 0x60], Some((picture, 2))),
            (avc, vec![0x67, 0x64, 0, 0x1F], None),
            (avc, vec![0x68, 0, 0], None),
            (avc, vec![0x65, 0xEE], None),
            (avc, vec![], None),
            (hevc, vec![34 << 1, 1, 0xC1], Some((picture, 0))),
            (hevc, vec![34 << 1, 1, 0x41], Some((picture, 1))),
            (hevc, vec![32 << 1, 1, 0x2C], Some((UnitRole::VideoSet, 2))),
            (hevc, vec![39 << 1, 1, 0xC1], None),
            // Sets of the layers 1 and 32.
            (hevc, vec![34 << 1, 9, 0xC1], None),
            (hevc, vec![(34 << 1) | 1, 1, 0xC1], None),
            (hevc, hevc_set(0, &[0xA0]), Some((sequence, 0))),
            (hevc, hevc_set(0, &[0x60]), Some((sequence, 2))),
            // One lower layer that has a level of one byte and no profile.
            (
                hevc,
                hevc_set(1, &[0x40, 0, 0x5D, 0x60]),
                Some((sequence, 2)),
            ),
            // One lower layer that has a profile of 11 bytes and no level.
            (
                hevc,
                hevc_set(1, &[&[0x80, 0][..], &[7; 11], &[0x60]].concat()),
                Some((sequence, 2)),
            ),
        ] {
            assert_eq!(form.set_key(&unit), key, "{unit:x?}");
        }
    }

    /// Sequence parameter sets of H.264, and whether each names its range and the description of its
    /// colors. The filter `trace_headers` of FFmpeg gives the same answers.
    const SEQUENCE_SETS: [(&str, &str, (bool, bool)); 11] = [
        (
            "plain",
            "6742c00bda0a37e4c044000003000400000300c83c50aa80",
            (false, false),
        ),
        (
            "full range",
            "6742c00bda0a37e4c05b20000003002000000641e28554",
            (true, false),
        ),
        (
            "BT.2020",
            "676e000ba6cb4146fc980b50910094000003000400000300c83c50aa80",
            (true, true),
        ),
        (
            "4:4:4 with the full range",
            "67f4000b9196828df9f016c80000030008000003019078a155",
            (true, false),
        ),
        (
            "4:4:4",
            "67f4000b9196828df9f011000003000100000300320f142aa0",
            (false, false),
        ),
        (
            "High with the full range",
            "6764000bacd9428df93016c80000030008000003019078a14cb0",
            (true, false),
        ),
        (
            "interlaced with the full range",
            "674d4015f414db016c8000000300800000190f8a1550",
            (true, false),
        ),
        (
            "a shape of 77:76 with the full range",
            "6742c00bda0a37e4ffc01340133d9000000300100000030320f142aa",
            (true, false),
        ),
        (
            "scaling lists and BT.2020",
            "6764001f4b6469a69a69a69a11880cc26a469a69a69a69c8d34d34d34d34d34d34d34d34d34d34d3\
             4d34d34d34d34d391a69a69a69a69a69a69a69a69a69a69a69a69a69a69a69a6552998a12828df92\
             6a12201204",
            (true, true),
        ),
        (
            "scaling lists in 4:4:4 with the full range",
            "67f4001f446c8d34d34d34d3423101984d48d34d34d34d391a69a69a69a69a69a69a69a69a69a69a\
             69a69a69a69a69a7234d34d34d34d34d34d34d34d34d34d34d34d34d34d34d34e469a69a69a69a69\
             a69a69a69a69a69a69a69a69a69a69a69c8d34d34d34d34d34d34d34d34d34d34d34d34d34d34d34\
             d391a69a69a69a69a69a69a69a69a69a69a69a69a69a69a69a7234d34d34d34d34d34d34d34d34d3\
             4d34d34d34d34d34d34cb2a0a37e49a010",
            (true, false),
        ),
        (
            "scaling lists, and nothing behind the size",
            "6764001f4b6469a69a69a69a11880cc26a469a69a69a69c8d34d34d34d34d34d34d34d34d34d34d3\
             4d34d34d34d34d391a69a69a69a69a69a69a69a69a69a69a69a69a69a69a69a6552998a12828df91",
            (false, false),
        ),
    ];

    #[test]
    fn a_sequence_set_of_h264_tells_which_colors_it_names() {
        let form = |hevc| UnitForm {
            hevc,
            length_size: 4,
        };
        let names = |range, description| Some(NamedColors { range, description });
        // The first sets come from x264, and h264_metadata of FFmpeg put the colors into some of them.
        for (name, unit, wanted) in SEQUENCE_SETS {
            let unit = unit.as_bytes().chunks(2).map(|digits| {
                u8::from_str_radix(std::str::from_utf8(digits).unwrap(), 16).unwrap()
            });
            let unit: Vec<u8> = unit.collect();
            let wanted = names(wanted.0, wanted.1);
            assert_eq!(form(false).named_colors(&unit), wanted, "{name}");
            assert_eq!(form(true).named_colors(&unit), names(true, true));
            // A set that ends in front of its colors.
            assert_eq!(form(false).named_colors(&unit[..6]), None, "{name}");
        }
        for (range, description) in [(false, false), (true, false), (true, true)] {
            let unit = avc_sequence_set(1, 7, NamedColors { range, description });
            assert_eq!(form(false).named_colors(&unit), names(range, description));
            assert_eq!(
                form(false).set_key(&unit),
                Some((UnitRole::ParameterSet, 1))
            );
        }
    }

    #[test]
    fn sets_stand_alone_when_each_comes_once_and_in_front_of_those_that_select_it() {
        use UnitRole::{ParameterSet as Sequence, PictureSet as Picture, VideoSet as Video};
        for (keys, alone) in [
            (&[][..], true),
            (&[(Sequence, 0), (Picture, 0)], true),
            (
                &[(Video, 0), (Sequence, 1), (Sequence, 0), (Picture, 1)],
                true,
            ),
            (&[(Picture, 0), (Sequence, 0)], false),
            (&[(Sequence, 0), (Video, 0), (Picture, 0)], false),
            (&[(Sequence, 0), (Sequence, 0), (Picture, 0)], false),
            (
                &[(Sequence, 0), (Picture, 0), (Sequence, 1), (Picture, 1)],
                false,
            ),
        ] {
            let sets = keys.iter().map(|&key| (key, vec![1])).collect();
            assert_eq!(stand_alone(&sets), alone, "{keys:?}");
        }
    }

    #[test]
    fn a_parameter_set_tells_the_role_of_a_unit() {
        let avc = avc_config_of(4, &[&avc_set(1)]);
        let avc = only_parameter_set(&avc).unwrap();
        let hevc = hevc_config(&[0x1C, 0, 0, 0, 0], &[(33, &[&avc_set(1)])]);
        let hevc = only_parameter_set(&hevc).unwrap();
        for (set, first, role) in [
            (avc, 0x67, UnitRole::ParameterSet),
            (avc, 0x27, UnitRole::ParameterSet),
            (avc, 0x65, UnitRole::Picture),
            (avc, 0x41, UnitRole::Picture),
            (avc, 0x68, UnitRole::PictureSet),
            (avc, 0x06, UnitRole::Other),
            (avc, 0x09, UnitRole::Other),
            (hevc, 33 << 1, UnitRole::ParameterSet),
            (hevc, 19 << 1, UnitRole::Picture),
            (hevc, 0, UnitRole::Picture),
            (hevc, 34 << 1, UnitRole::PictureSet),
            (hevc, 32 << 1, UnitRole::VideoSet),
            (hevc, 39 << 1, UnitRole::Other),
        ] {
            assert_eq!(set.form.role_of(first), role, "{first:#x}");
        }
        // The same bytes describe other pictures in another codec.
        assert_eq!(avc.unit, hevc.unit);
        assert!(!avc.same_pictures(&hevc));
        let short = avc_config_of(2, &[&avc_set(1)]);
        assert!(avc.same_pictures(&only_parameter_set(&short).unwrap()));
        let other = avc_config_of(4, &[&avc_set(2)]);
        assert!(!avc.same_pictures(&only_parameter_set(&other).unwrap()));
    }
}
