//! A reader for FLV files that finds keyframes without reading the file from its start.
//!
//! FFmpeg cannot seek in an FLV that has no keyframe index, and live recordings have none, so a
//! seek with `-ss` reads the file from its start (ADR 046 measurement 1). This module finds the
//! keyframe at or before a time with a few reads, writes the head that a remux window needs, and
//! remembers what it learned about each source. The preview window command and the export use it.
//!
//! - `tag`: the byte layout of the header and of a tag.
//! - `reader`: block reads with a cache, a byte count and a cancel flag.
//! - `scan`: tag boundaries, resync, backward walks, and a stream reader.
//! - `head`: the head of the file and of a window.
//! - `silence`: the silence of a window where the recording has video and no audio.
//! - `locate`: the keyframe at or before a time, and the extent of the file.
//! - `table`: the keyframes and configurations that walks found.
//! - `cache`: the keyframe sidecar under the application cache directory.
//! - `growth`: whether a file that a recorder still writes holds the revision of its import.

pub mod amf;
pub mod cache;
pub mod growth;
pub mod head;
pub mod locate;
pub mod reader;
pub mod scan;
pub mod silence;
pub mod table;
pub mod tag;

#[cfg(test)]
pub(crate) mod test_support;

use head::{FlvHead, HEAD_WALK_BYTES, HEAD_WALK_TAGS};
use locate::{Extent, LocateState, Located};
use reader::{is_canceled, ByteSource, FileSource};
use scan::walk_configs;
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use table::{ConfigTag, KeyframeEntry, KeyframeTable};
use tag::TagKind;

/// How far [`FlvSource::next_keyframe_from`] walks: more than one GOP of a recording at a high
/// bit rate.
pub const NEXT_KEYFRAME_REACH: u64 = 64 * 1024 * 1024;

/// The tags after its keyframe that [`FlvSource::window_head`] reads at most. A slice of an export
/// has the same limit behind the start of the file ([`FlvSource::configs_behind`]).
pub const WINDOW_HEAD_TAGS: usize = 64;

/// How long [`FlvSource::configs_behind`] reads for all slices of a source together (ADR 098).
///
/// When the audio of a file ended, or is absent for a long time, each walk reads up to its bound of
/// tags, and at a high bit rate each tag needs a block read of its own. On a slow share, the walks
/// of many slices could then use the whole limit of a preparation
/// (`commands::export::PREPARATION_TIMEOUT`), and the export would fail. This value keeps the sum
/// of the bounded steps of a preparation well below that limit.
pub const SLICE_WALKS_TIME: Duration = Duration::from_secs(10);

/// A side of a tag in the order of the file ([`FlvSource::audio_beside`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    InFront,
    Behind,
}

/// Why the reader could not do what it was asked.
#[derive(Debug)]
pub enum FlvError {
    Io(io::Error),
    /// The cancel flag of the read was set.
    Canceled,
    /// The file does not start with an FLV header.
    NotFlv,
    /// The start of the file holds no audio or video frame.
    NoMediaTags,
    /// The file holds no video keyframe at or before the target.
    NoKeyframe,
}

impl fmt::Display for FlvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FlvError::Io(error) => write!(f, "the FLV file could not be read: {error}"),
            FlvError::Canceled => f.write_str("the FLV read was canceled"),
            FlvError::NotFlv => f.write_str("the file is not an FLV file"),
            FlvError::NoMediaTags => f.write_str("the FLV file holds no audio or video frame"),
            FlvError::NoKeyframe => f.write_str("the FLV file holds no video keyframe"),
        }
    }
}

impl std::error::Error for FlvError {}

impl From<io::Error> for FlvError {
    fn from(error: io::Error) -> Self {
        if is_canceled(&error) {
            FlvError::Canceled
        } else {
            FlvError::Io(error)
        }
    }
}

/// True when the file at `path` starts with the FLV signature.
pub fn has_signature(path: &Path) -> io::Result<bool> {
    let mut bytes = [0u8; 3];
    let mut file = File::open(path)?;
    match file.read_exact(&mut bytes) {
        Ok(()) => Ok(&bytes == tag::SIGNATURE),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(error) => Err(error),
    }
}

/// What the reader learned about one source while the application runs.
struct Knowledge {
    table: KeyframeTable,
    state: LocateState,
    /// True when `state.non_monotonic` changed since the sidecar was last taken.
    state_changed: bool,
    /// The byte ranges `[start, end)` whose tags a window or a scan read one after another, with
    /// every configuration among them in the table. Sorted and disjoint. Both ends of a range lie
    /// on tag boundaries. The sidecar does not keep them.
    walked: Vec<(u64, u64)>,
}

/// Add `[start, end)` to the sorted, disjoint `ranges`, and join the ranges that overlap or touch.
fn add_range(ranges: &mut Vec<(u64, u64)>, start: u64, end: u64) {
    if start >= end {
        return;
    }
    ranges.push((start, end));
    ranges.sort_unstable();
    let mut joined: Vec<(u64, u64)> = Vec::with_capacity(ranges.len());
    for &(range_start, range_end) in ranges.iter() {
        match joined.last_mut() {
            Some(last) if range_start <= last.1 => last.1 = last.1.max(range_end),
            _ => joined.push((range_start, range_end)),
        }
    }
    *ranges = joined;
}

/// The parts of `[from, until)` that no range of the sorted, disjoint `ranges` covers.
fn uncovered(ranges: &[(u64, u64)], from: u64, until: u64) -> Vec<(u64, u64)> {
    let mut gaps = Vec::new();
    let mut position = from;
    for &(start, end) in ranges {
        if position >= until || start >= until {
            break;
        }
        if end <= position {
            continue;
        }
        if start > position {
            gaps.push((position, start));
        }
        position = end;
    }
    if position < until {
        gaps.push((position, until));
    }
    gaps
}

/// The offset at which a scan for the configurations in force at `offset` starts: the oldest of
/// the latest configurations of each kind that has one in `table`, or `first_frame` when none is
/// known, or when one of the kinds `needed` has none.
///
/// To start at the newest one of any kind could miss a configuration of another kind just before
/// it. A kind that has no configuration in `table` and that `needed` does not name, as MP3 audio,
/// takes no part, or the scan would start at the first frame of every such file.
fn scan_start(table: &KeyframeTable, offset: u64, first_frame: u64, needed: &[TagKind]) -> u64 {
    let known = table.configs_at(offset);
    if needed.iter().any(|kind| !known.contains_key(kind)) {
        return first_frame;
    }
    known
        .values()
        .map(|config| config.offset)
        .min()
        .unwrap_or(first_frame)
}

/// What [`FlvSource::scan_configs`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConfigScan {
    /// The number of configurations that this scan read.
    pub found: usize,
    pub bytes_read: u64,
    /// The first offset of the scan with an unread part in front of it, where the scan ended, or
    /// `None` when no such part is left. The part counts from the start of a scan with the
    /// configurations known then ([`FlvSource::scan_configs`]). A damaged tag stops the walk of a
    /// part, and the rest of that part is then left. It does not count when the scan found a later
    /// configuration of each known kind behind that part.
    pub unread: Option<u64>,
}

/// For each slice of an export, by its offset, the configurations that follow its start in front of
/// the first frame of their kind ([`FlvSource::configs_behind`]).
pub type ConfigsBehind = BTreeMap<u64, BTreeMap<TagKind, ConfigTag>>;

/// A tag that a walk behind the start of a slice read ([`FlvSource::configs_behind`],
/// [`FlvSource::video_walk`]).
struct WalkedTag {
    tag: scan::Tag,
    /// The whole tag, when it is a configuration.
    config: Option<ConfigTag>,
}

/// What a walk of the video tags of an export found ([`FlvSource::video_walk`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoWalk {
    /// True when the tags prove that all pictures have the format of the first one of the file.
    /// False does not say that a format changes.
    pub steady: bool,
    /// For each range, the presentation time in milliseconds of the keyframe that ended its walk, or
    /// `None` when a damaged tag or the end of the file came first.
    pub ends: Vec<Option<i64>>,
}

/// What the walks of one [`FlvSource::video_walk`] know together.
struct WalkState {
    /// The offset of the next tag.
    position: u64,
    /// [`VideoWalk::steady`] for the tags up to there.
    steady: bool,
    /// The video configuration in force there.
    in_force: Option<ConfigTag>,
}

/// What a walk knows about the parameter sets that a decoder of a file has at a place in it
/// ([`FlvSource::proven_heads`]).
#[derive(Default)]
struct DecoderSets {
    /// The keys of all sets up to there. A decoder keeps the sets of an earlier configuration.
    keys: BTreeSet<tag::SetKey>,
    /// The form of the frames behind the last configuration.
    form: Option<tag::UnitForm>,
    /// The sets of the last configuration, while the decoder has these sets and no other ones.
    config: Option<tag::KeyedSets>,
    /// The colors that one of all sets up to there names. An H.264 decoder keeps them.
    named: tag::NamedColors,
}

impl DecoderSets {
    /// Take the configuration `data`, or give `None` for one that this reader does not know.
    fn pass_config(&mut self, data: &[u8]) -> Option<()> {
        let (form, sets) = tag::keyed_sets(data)?;
        if self.form.is_some_and(|last| last.hevc != form.hevc) {
            return None;
        }
        self.form = Some(form);
        self.pass_sets(form, &sets)?;
        self.config = self.are_all(&sets).then_some(sets);
        Some(())
    }

    /// Take the sets `own` of a frame, or give `None` when this reader does not know one of them.
    fn pass_frame(&mut self, form: tag::UnitForm, own: &tag::KeyedSets) -> Option<()> {
        self.pass_sets(form, own)?;
        let config = self.config.take();
        self.config = config.filter(|config| own.iter().all(|set| config.contains(set)));
        Some(())
    }

    /// True when a decoder that starts at the last frame, with the last configuration, gets the same
    /// sets and the same colors. `own` holds the sets of that frame.
    fn can_start(&self, form: tag::UnitForm, own: &tag::KeyedSets) -> bool {
        let in_force = match &self.config {
            Some(config) => config,
            None if self.are_all(own) => own,
            None => return false,
        };
        // Such a decoder does not have the colors that only an earlier set names.
        sequence_sets(in_force).all(|set| {
            form.named_colors(set).is_some_and(|names| {
                (names.range || !self.named.range) && (names.description || !self.named.description)
            })
        })
    }

    fn pass_sets(&mut self, form: tag::UnitForm, sets: &tag::KeyedSets) -> Option<()> {
        self.keys.extend(sets.iter().map(|(key, _)| *key));
        for set in sequence_sets(sets) {
            let names = form.named_colors(set)?;
            self.named.range |= names.range;
            self.named.description |= names.description;
        }
        Some(())
    }

    /// True when a decoder that takes `sets` has these sets and no other ones.
    fn are_all(&self, sets: &tag::KeyedSets) -> bool {
        tag::stand_alone(sets) && sets.len() == self.keys.len()
    }
}

/// The sequence parameter sets among `sets`.
fn sequence_sets(sets: &tag::KeyedSets) -> impl Iterator<Item = &[u8]> {
    let sequence = |key: &tag::SetKey| key.0 == tag::UnitRole::ParameterSet;
    let found = sets.iter().filter(move |(key, _)| sequence(key));
    found.map(|(_, unit)| unit.as_slice())
}

/// The heads of the slices of one source ([`FlvSource::slice_heads`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SliceHeads {
    /// Each head by the offset of its slice.
    pub by_offset: BTreeMap<u64, SliceHead>,
    /// The data of the first audio configuration in the file that the reader knows, or `None` when
    /// it knows none, as for MP3.
    pub first_audio: Option<Vec<u8>>,
}

impl SliceHeads {
    /// The heads of the slices of `behind` in a file with the head `file`, all from `table`. This
    /// function gets the table and not the source, so it cannot look at the shared table a second
    /// time, when another read can have changed it.
    fn from_table(file: &FlvHead, table: &KeyframeTable, behind: &ConfigsBehind) -> Self {
        let head_of = |(&offset, behind): (&u64, &BTreeMap<TagKind, ConfigTag>)| {
            let mut configs = table.configs_at(offset);
            configs.extend(behind.iter().map(|(kind, config)| (*kind, config)));
            let head = SliceHead {
                bytes: file.bytes_with(&configs),
                stream_order: file.window_stream_order(&configs),
                configs: configs.into_iter().map(|(k, c)| (k, c.clone())).collect(),
            };
            (offset, head)
        };
        let first_audio = table.configs().find(|c| c.kind == TagKind::Audio);
        Self {
            by_offset: behind.iter().map(head_of).collect(),
            first_audio: first_audio.map(|config| config.data().to_vec()),
        }
    }
}

/// The head of a slice of an export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SliceHead {
    /// The bytes of the head.
    pub bytes: Vec<u8>,
    /// The order in which FFmpeg numbers the streams behind this head.
    pub stream_order: Vec<TagKind>,
    /// The configurations that [`Self::bytes`] holds, by their kind.
    configs: BTreeMap<TagKind, ConfigTag>,
}

impl SliceHead {
    /// The data of the audio configuration of the head, or `None` when it holds none, as for MP3.
    pub fn audio_config(&self) -> Option<&[u8]> {
        self.configs.get(&TagKind::Audio).map(ConfigTag::data)
    }

    /// True when the two heads, both of one file, hold the same configurations: the same kinds with
    /// the same data. Their order is then the same too, because it follows from the kinds and the
    /// file. A recorder can write a configuration again after a reconnect, with the same data and
    /// another timestamp. That timestamp does not configure a decoder, so such heads are the same.
    pub fn same_configs(&self, other: &Self) -> bool {
        self.config_data().eq(other.config_data())
    }

    fn config_data(&self) -> impl Iterator<Item = (TagKind, &[u8])> {
        let configs = self.configs.iter();
        configs.map(|(kind, config)| (*kind, config.data()))
    }
}

/// An FLV source: its head, and the keyframes and configurations found so far.
///
/// The preview and the export share one value per source revision. Each read opens its own
/// [`FileSource`], so the two lanes of a preview can read at the same time; the table is shared
/// under a lock.
pub struct FlvSource {
    path: PathBuf,
    /// The most bytes of the file that a read sees: the size of the revision (ADR 058).
    limit: u64,
    head: FlvHead,
    knowledge: Mutex<Knowledge>,
}

impl FlvSource {
    /// Read the head of the file at `path`.
    pub fn open(path: &Path, cancel: Option<Arc<AtomicBool>>) -> Result<Self, FlvError> {
        Self::open_within(path, u64::MAX, cancel)
    }

    /// Read the head of the file at `path`, as a file of at most `limit` bytes. Every later read
    /// of this source has the same limit, so a recording that still grows reads as the file of
    /// the revision that `limit` is the size of: as a recording cut at that size (ADR 058).
    pub fn open_within(
        path: &Path,
        limit: u64,
        cancel: Option<Arc<AtomicBool>>,
    ) -> Result<Self, FlvError> {
        let mut source = FileSource::open_within(path, limit, cancel)?;
        let head = FlvHead::read(&mut source)?;
        let mut table = KeyframeTable::new();
        for config in &head.configs {
            table.record_config(config.clone());
        }
        table.take_changed();
        // The walk of the head read every tag in front of the first frame.
        let mut walked = Vec::new();
        add_range(
            &mut walked,
            head.first_tag_offset(),
            head.first_frame_offset,
        );
        Ok(Self {
            path: path.to_path_buf(),
            limit,
            head,
            knowledge: Mutex::new(Knowledge {
                table,
                state: LocateState::default(),
                state_changed: false,
                walked,
            }),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The most bytes of the file that a read of this source sees. A reader that opens the file
    /// itself, as the writer of a window does, must stop here too.
    pub fn limit(&self) -> u64 {
        self.limit
    }

    /// The file, read in blocks, up to [`Self::limit`].
    fn file(&self, cancel: Option<Arc<AtomicBool>>) -> io::Result<FileSource> {
        FileSource::open_within(&self.path, self.limit, cancel)
    }

    pub fn head(&self) -> &FlvHead {
        &self.head
    }

    fn knowledge(&self) -> MutexGuard<'_, Knowledge> {
        self.knowledge
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    /// Add what a saved sidecar holds: its table, and whether an earlier session found
    /// timestamps that decrease.
    pub fn restore(&self, saved: &KeyframeTable, non_monotonic: bool) {
        let mut knowledge = self.knowledge();
        knowledge.table.merge(saved);
        knowledge.table.take_changed();
        if non_monotonic {
            knowledge.state.non_monotonic = true;
            knowledge.state.sampled = true;
        }
    }

    /// Find the keyframe whose presentation time is the latest at or before `target_pts`
    /// (milliseconds). The reads stop at the next block when `cancel` is set.
    pub fn locate(
        &self,
        target_pts: i64,
        cancel: Option<Arc<AtomicBool>>,
    ) -> Result<(Located, u64), FlvError> {
        // The table answers under the lock. Every read runs without it, against a scratch table
        // that is merged afterward, so a window that records what it streams never waits for a
        // slow locate, and two locates do not wait for each other.
        let mut state = {
            let knowledge = self.knowledge();
            if !knowledge.state.non_monotonic {
                if let Some(keyframe) = knowledge.table.lookup(target_pts) {
                    let located = Located {
                        keyframe,
                        method: locate::LocateMethod::Table,
                        non_monotonic: false,
                    };
                    return Ok((located, 0));
                }
            }
            knowledge.state
        };
        let mut source = self.file(cancel)?;
        let mut scratch = KeyframeTable::new();
        let result = locate::locate_keyframe(
            &mut source,
            &self.head,
            &mut scratch,
            target_pts,
            &mut state,
        );
        // What a canceled or failed locate learned still holds: its runs come only from complete
        // walks, and its state from complete steps.
        let mut knowledge = self.knowledge();
        knowledge.table.merge(&scratch);
        let shared = &mut knowledge.state;
        shared.index_valid &= state.index_valid;
        shared.sampled |= state.sampled;
        shared.no_keyframe |= state.no_keyframe;
        shared.first_keyframe = shared.first_keyframe.or(state.first_keyframe);
        if state.non_monotonic && !shared.non_monotonic {
            shared.non_monotonic = true;
            knowledge.state_changed = true;
        }
        let non_monotonic = knowledge.state.non_monotonic;
        let mut located = result?;
        located.non_monotonic = non_monotonic;
        Ok((located, source.bytes_read()))
    }

    /// True when a keyframe video tag starts at `offset`. A resume offset from the frontend
    /// passes this test before a window starts there.
    pub fn is_keyframe_at(&self, offset: u64) -> Result<bool, FlvError> {
        if offset < self.head.first_tag_offset() {
            return Ok(false);
        }
        let mut source = self.file(None)?;
        let Some(tag) = scan::read_tag(&mut source, offset)? else {
            return Ok(false);
        };
        Ok(tag.header.kind == TagKind::Video
            && tag.is_keyframe()
            && scan::chain_holds(&mut source, offset, scan::RESYNC_CHAIN)?)
    }

    /// The tag at `offset`, when a valid tag starts there.
    pub fn tag_at(&self, offset: u64) -> Result<Option<scan::Tag>, FlvError> {
        let mut source = self.file(None)?;
        Ok(scan::read_tag(&mut source, offset)?)
    }

    /// The first video keyframe at or after `offset`, which need not be a tag boundary: a
    /// resync finds the next boundary first. The walk stops after [`NEXT_KEYFRAME_REACH`] bytes.
    /// A window that stopped at a restart of the timestamps or at a damaged tag resumes there.
    pub fn next_keyframe_from(
        &self,
        offset: u64,
        cancel: Option<Arc<AtomicBool>>,
    ) -> Result<Option<KeyframeEntry>, FlvError> {
        let mut source = self.file(cancel)?;
        let len = source.len();
        let start = match scan::read_tag(&mut source, offset)? {
            Some(tag) => Some(tag),
            None => scan::resync(
                &mut source,
                offset,
                offset.saturating_add(scan::RESYNC_REACH),
            )?,
        };
        let Some(mut tag) = start else {
            return Ok(None);
        };
        let limit = tag.offset.saturating_add(NEXT_KEYFRAME_REACH).min(len);
        loop {
            if tag.header.kind == TagKind::Video && tag.is_keyframe() {
                return Ok(Some(KeyframeEntry {
                    offset: tag.offset,
                    dts: tag.dts(),
                    pts: tag.pts(),
                }));
            }
            if tag.end() >= limit {
                return Ok(None);
            }
            match scan::read_tag(&mut source, tag.end())? {
                Some(next) => tag = next,
                None => return Ok(None),
            }
        }
    }

    /// The decode time of the audio frame that is next to the tag at `offset` in the file, on the side
    /// that `side` names, and the bytes that the walk to it read. The walk stops at the first frame
    /// whose time is not in `times`, and at a tag that it cannot read. `None` stands for no audio up to
    /// there.
    pub fn audio_beside(
        &self,
        offset: u64,
        times: RangeInclusive<i64>,
        side: Side,
        cancel: &AtomicBool,
    ) -> Result<(Option<i64>, u64), FlvError> {
        if cancel.load(Ordering::SeqCst) {
            return Err(FlvError::Canceled);
        }
        let mut source = self.file(None)?;
        let first = self.head.first_tag_offset();
        let mut at = scan::read_tag(&mut source, offset)?;
        while let Some(tag) = at.filter(|_| !cancel.load(Ordering::SeqCst)) {
            if tag.role.is_frame() {
                if !times.contains(&tag.dts()) {
                    break;
                }
                if tag.header.kind == TagKind::Audio {
                    return Ok((Some(tag.dts()), source.bytes_read()));
                }
            }
            at = match side {
                Side::InFront => scan::previous_tag(&mut source, tag.offset, first)?,
                Side::Behind => scan::read_tag(&mut source, tag.end())?,
            };
        }
        Ok((None, source.bytes_read()))
    }

    /// The end of the last complete tag within the limit ([`locate::complete_end`]).
    pub fn complete_end(&self, cancel: Option<Arc<AtomicBool>>) -> Result<u64, FlvError> {
        let mut source = self.file(cancel)?;
        locate::complete_end(&mut source, &self.head)
    }

    /// The first and last video presentation times.
    pub fn extent(&self) -> Result<Extent, FlvError> {
        let mut source = self.file(None)?;
        locate::extent(&mut source, &self.head)
    }

    /// The configurations in force at `offset`: the latest known configuration of each kind.
    pub fn configs_at(&self, offset: u64) -> Vec<ConfigTag> {
        let knowledge = self.knowledge();
        knowledge
            .table
            .configs_at(offset)
            .into_values()
            .cloned()
            .collect()
    }

    /// The head of a window that starts at the keyframe at `offset`: the configurations in force
    /// there, and each configuration that follows the keyframe before the first frame of its
    /// kind. A reconnect can write the new configuration of the audio after the keyframe of the
    /// video, and the mp4 muxer takes the configuration of each stream from the head. The walk
    /// records what it finds, and it stops when a frame of each kind of the head came, or after
    /// [`WINDOW_HEAD_TAGS`] tags.
    pub fn window_head(
        &self,
        offset: u64,
        cancel: Option<Arc<AtomicBool>>,
    ) -> Result<Vec<u8>, FlvError> {
        let mut configs: std::collections::BTreeMap<TagKind, ConfigTag> = self
            .configs_at(offset)
            .into_iter()
            .map(|config| (config.kind, config))
            .collect();
        let mut source = self.file(cancel)?;
        let mut framed: Vec<TagKind> = Vec::new();
        let mut position = offset;
        for _ in 0..WINDOW_HEAD_TAGS {
            if configs.keys().all(|kind| framed.contains(kind)) {
                break;
            }
            let Some(tag) = scan::read_tag(&mut source, position)? else {
                break;
            };
            let kind = tag.header.kind;
            if tag.role == tag::TagRole::Config && !framed.contains(&kind) {
                let config = scan::read_config(&mut source, &tag)?;
                self.record_config(config.clone());
                configs.insert(kind, config);
            } else if tag.role.is_frame() && !framed.contains(&kind) {
                framed.push(kind);
            }
            position = tag.end();
        }
        let map = configs
            .iter()
            .map(|(kind, config)| (*kind, config))
            .collect();
        Ok(self.head.bytes_with(&map))
    }

    /// For each slice of an export that starts at one of `offsets`, the configurations that follow
    /// this start in front of the first frame of their kind (ADR 098). Each offset is a keyframe or
    /// the first frame of the file. `kinds` are the kinds of the streams that the probe found.
    ///
    /// The walk of a slice stops when a frame of each of `kinds` came, or after
    /// [`WINDOW_HEAD_TAGS`] tags. In the first [`HEAD_WALK_BYTES`] of the file, it goes on up to
    /// [`HEAD_WALK_TAGS`] tags, so it passes each configuration that the walk of the file head
    /// found behind the start. The table gets every configuration that a walk passes, because one
    /// behind the first frame of its kind can be in force at the start of a later slice.
    ///
    /// All walks together read for [`SLICE_WALKS_TIME`]. After that time, no walk reads a further
    /// tag, but it still takes the tags that an earlier walk read. The entry of a slice then holds
    /// what its walk found up to there, which can be nothing.
    pub fn configs_behind(
        &self,
        offsets: &BTreeSet<u64>,
        kinds: &[TagKind],
        cancel: Option<Arc<AtomicBool>>,
    ) -> Result<ConfigsBehind, FlvError> {
        let started = Instant::now();
        let over = || started.elapsed() >= SLICE_WALKS_TIME;
        self.configs_behind_in(&mut self.file(cancel)?, offsets, kinds, &over)
    }

    /// [`Self::configs_behind`] with the file supplied, and with `over`, which tells whether the
    /// time of the walks is over. So a test can count the reads and needs no wait.
    fn configs_behind_in(
        &self,
        source: &mut dyn ByteSource,
        offsets: &BTreeSet<u64>,
        kinds: &[TagKind],
        over: &dyn Fn() -> bool,
    ) -> Result<ConfigsBehind, FlvError> {
        // The walks of slices near each other pass the same tags, and each tag is read once.
        let mut tags = BTreeMap::new();
        let mut behind = BTreeMap::new();
        for &offset in offsets {
            let found = self.walk_behind(source, &mut tags, offset, kinds, over)?;
            behind.insert(offset, found);
        }
        Ok(behind)
    }

    /// The walk of the slice that starts at `offset` ([`Self::configs_behind`]). It takes each tag
    /// from `tags`, or reads it and adds it there. `None` stands for a damaged tag and for the end
    /// of the file, where a walk stops. It also stops in front of a tag that it must read when the
    /// time is `over`.
    fn walk_behind(
        &self,
        source: &mut dyn ByteSource,
        tags: &mut BTreeMap<u64, Option<WalkedTag>>,
        offset: u64,
        kinds: &[TagKind],
        over: &dyn Fn() -> bool,
    ) -> Result<BTreeMap<TagKind, ConfigTag>, FlvError> {
        let file_start_end = self.head.first_tag_offset() + HEAD_WALK_BYTES;
        let mut found = BTreeMap::new();
        let mut framed: Vec<TagKind> = Vec::new();
        let mut position = offset;
        for count in 0..HEAD_WALK_TAGS {
            let bounded = count >= WINDOW_HEAD_TAGS && position >= file_start_end;
            if bounded || kinds.iter().all(|kind| framed.contains(kind)) {
                break;
            }
            let walked = match tags.entry(position) {
                Entry::Occupied(known) => known.into_mut(),
                Entry::Vacant(_) if over() => break,
                Entry::Vacant(unread) => unread.insert(self.read_walked(source, position)?),
            };
            let Some(WalkedTag { tag, config }) = walked else {
                break;
            };
            let kind = tag.header.kind;
            if !framed.contains(&kind) {
                if let Some(config) = config {
                    found.insert(kind, config.clone());
                } else if tag.role.is_frame() {
                    framed.push(kind);
                }
            }
            position = tag.end();
        }
        Ok(found)
    }

    /// Read the tag at `offset`, and record it in the table when it is a configuration.
    fn read_walked(
        &self,
        source: &mut dyn ByteSource,
        offset: u64,
    ) -> Result<Option<WalkedTag>, FlvError> {
        let Some(tag) = scan::read_tag(source, offset)? else {
            return Ok(None);
        };
        let mut config = None;
        if tag.role == tag::TagRole::Config {
            let read = scan::read_config(source, &tag)?;
            self.record_config(read.clone());
            config = Some(read);
        }
        Ok(Some(WalkedTag { tag, config }))
    }

    /// The heads of the slices of an export, from what [`Self::configs_behind`] found (ADR 098). A
    /// head holds the configurations in force at the start of its slice, and each configuration
    /// that follows this start in front of the first frame of its kind.
    ///
    /// One look at the table gives all heads and the first audio configuration, and it reads no
    /// byte of the file. So a configuration that the reader knows counts for each slice behind it,
    /// no matter which read found it. After a scan, the same `behind` gives the new heads.
    pub fn slice_heads(&self, behind: &ConfigsBehind) -> SliceHeads {
        SliceHeads::from_table(&self.head, &self.knowledge().table, behind)
    }

    /// The heads of the slices of `behind` ([`Self::slice_heads`]) from a walk of all tags in front of
    /// them, or `None` when the walk does not prove that they are right (ADR 101).
    ///
    /// The table can know one change and not the next one, and then its last configuration is a wrong
    /// one. A decoder can use a wrong head with no error, and then it damages the pictures. This walk
    /// starts at the start of the file and passes each configuration.
    ///
    /// A stream can also change its parameter sets in a frame, with no configuration tag. A decoder of
    /// the whole file takes all sets up to a slice. A decoder that starts there takes only the last
    /// configuration and the sets in the first frame. So one of these two must hold a set for each
    /// number in the file up to there, and it must stand alone ([`tag::stand_alone`]):
    ///
    /// - The last configuration. Then each set in a frame behind it is also one of its sets.
    /// - The first frame of the slice.
    ///
    /// Both decoders then have the same sets. An H.264 decoder also keeps the colors of an earlier set
    /// ([`tag::UnitForm::named_colors`]). So each sequence set in this group must name the colors that
    /// an earlier set names.
    ///
    /// A tag that this reader does not know can hold any set, so it ends the walk without a proof.
    ///
    /// A slice from the first frame of the file needs no proof. The walk writes nothing to the table,
    /// so the next export finds its heads by the same rules as before.
    ///
    /// # Errors
    ///
    /// [`FlvError::Canceled`] and [`FlvError::Io`].
    pub fn proven_heads(
        &self,
        behind: &ConfigsBehind,
        cancel: Option<Arc<AtomicBool>>,
    ) -> Result<Option<SliceHeads>, FlvError> {
        let mut source = self.file(cancel)?;
        let mut table = KeyframeTable::new();
        for config in &self.head.configs {
            table.record_config(config.clone());
        }
        let mut last: BTreeMap<TagKind, ConfigTag> = BTreeMap::new();
        let mut decoder = DecoderSets::default();
        let mut position = self.head.first_tag_offset();
        let first_frame = self.head.first_frame_offset;
        for &start in behind.keys().filter(|&&start| start != first_frame) {
            let mut proven = false;
            while position <= start {
                let Some(tag) = scan::read_tag(&mut source, position)? else {
                    return Ok(None);
                };
                let kind = tag.header.kind;
                if tag.role == tag::TagRole::Config {
                    let config = scan::read_config(&mut source, &tag)?;
                    if kind == TagKind::Video && decoder.pass_config(config.data()).is_none() {
                        return Ok(None);
                    }
                    // Some recorders repeat a configuration often.
                    if last.get(&kind).map(ConfigTag::data) != Some(config.data()) {
                        table.record_config(config.clone());
                        last.insert(kind, config);
                    }
                } else if kind == TagKind::Video && tag.role.is_frame() {
                    let Some(form) = decoder.form else {
                        return Ok(None);
                    };
                    let Some(own) = scan::sets_of_frame(&mut source, &tag, form)? else {
                        return Ok(None);
                    };
                    if decoder.pass_frame(form, &own).is_none() {
                        return Ok(None);
                    }
                    proven = position == start && decoder.can_start(form, &own);
                }
                position = tag.end();
            }
            if !proven {
                return Ok(None);
            }
        }
        Ok(Some(SliceHeads::from_table(&self.head, &table, behind)))
    }

    /// The head bytes of a window that starts at `offset`.
    pub fn head_bytes_at(&self, offset: u64) -> Vec<u8> {
        let configs = self.configs_at(offset);
        let map = configs.iter().map(|c| (c.kind, c)).collect();
        self.head.bytes_with(&map)
    }

    /// Record keyframes that a window stream saw one after another.
    pub fn record_run(&self, keyframes: &[KeyframeEntry], reaches_end: bool) {
        self.knowledge().table.record_run(keyframes, reaches_end);
    }

    /// Record a configuration tag that a window stream saw.
    pub fn record_config(&self, config: ConfigTag) {
        self.knowledge().table.record_config(config);
    }

    /// Record that a window stream read the tags of `[start, end)` one after another and recorded
    /// every configuration among them. Both offsets must lie on tag boundaries.
    pub fn record_walked(&self, start: u64, end: u64) {
        add_range(&mut self.knowledge().walked, start, end);
    }

    /// Record that a window stream found timestamps that decrease.
    pub fn record_non_monotonic(&self) {
        let mut knowledge = self.knowledge();
        if !knowledge.state.non_monotonic {
            knowledge.state.non_monotonic = true;
            knowledge.state_changed = true;
        }
    }

    pub fn non_monotonic(&self) -> bool {
        self.knowledge().state.non_monotonic
    }

    #[cfg(test)]
    pub fn has_config_change(&self) -> bool {
        self.knowledge().table.has_config_change()
    }

    /// A copy of the table and of the decrease flag for the sidecar, when either changed since
    /// the last copy.
    pub fn take_changed(&self) -> Option<(KeyframeTable, bool)> {
        let mut knowledge = self.knowledge();
        let table_changed = knowledge.table.take_changed();
        let state_changed = std::mem::take(&mut knowledge.state_changed);
        (table_changed || state_changed)
            .then(|| (knowledge.table.clone(), knowledge.state.non_monotonic))
    }

    /// [`Self::scan_configs`] for a window whose decode failed, which runs this once before its
    /// retry (ADR 046). It does not know which kinds need a configuration.
    pub fn rescan_configs(
        &self,
        offset: u64,
        cancel: Option<Arc<AtomicBool>>,
    ) -> Result<ConfigScan, FlvError> {
        self.scan_configs(&BTreeSet::from([offset]), &[], cancel)
    }

    /// Scan the tag headers in front of each of `offsets`, from the last known configuration at or
    /// before the offset, and record the configurations found. An export whose slice failed its
    /// check runs this (ADR 098). It names the kinds that need a configuration in `needed`. When
    /// the reader knows none of such a kind in front of an offset, the scan starts at the first
    /// frame of the file. The scan skips the ranges that a window or an earlier scan walked,
    /// because those walks recorded every configuration in them. A scan that fails or that `cancel`
    /// stops keeps what it read up to there, and the next scan goes on from there.
    ///
    /// The scan takes the offsets in increasing order, and it ends at the first one with a part in
    /// front of it that it cannot read. It opens the file once, so the last blocks that it read
    /// stay in memory from one offset to the next. It opens no file when no part is unread.
    pub fn scan_configs(
        &self,
        offsets: &BTreeSet<u64>,
        needed: &[TagKind],
        cancel: Option<Arc<AtomicBool>>,
    ) -> Result<ConfigScan, FlvError> {
        let mut file: Option<FileSource> = None;
        let mut found = 0;
        let mut unread = None;
        for &offset in offsets {
            let gaps = self.unread_gaps(offset, needed);
            if gaps.is_empty() {
                continue;
            }
            // Neither an open nor a read of a block in memory looks at the flag.
            if cancel.as_ref().is_some_and(|c| c.load(Ordering::SeqCst)) {
                return Err(FlvError::Canceled);
            }
            let source = match &mut file {
                Some(open) => open,
                None => file.insert(self.file(cancel.clone())?),
            };
            found += self.walk_gaps(&gaps, source)?;
            // From the configurations known now, which can lie behind a damaged part.
            if !self.unread_gaps(offset, needed).is_empty() {
                unread = Some(offset);
                break;
            }
        }
        Ok(ConfigScan {
            found,
            bytes_read: file.map_or(0, |file| file.bytes_read()),
            unread,
        })
    }

    /// Walk the video tags that an export passes, and tell whether they prove that its pictures have
    /// one format (ADR 101). `ranges` holds the offset at which each slice starts, and the
    /// presentation time in milliseconds at which the walk of the slice can end.
    ///
    /// The walk of a slice reads the tag headers from its start on, up to the first keyframe at or
    /// behind that time. So it also passes a gap that a reconnect left there. The end of the file ends
    /// the walk too. A damaged tag ends it with no proof, because FFmpeg finds the tags behind the
    /// damage and reads on. Slices that overlap share one walk, and the walk of a later one then
    /// starts where the earlier one ended.
    ///
    /// The proof ([`VideoWalk::steady`]) needs both of these:
    ///
    /// - Each configuration holds one sequence parameter set, and it is the one that the
    ///   configuration at the first keyframe of the file holds. The probe reports the pictures of
    ///   that set.
    /// - Each sequence parameter set in front of a picture is the same one too. The walk looks at
    ///   each frame, because a set can come some frames before the keyframe that selects it.
    ///
    /// The configuration at the start of a slice is the one that the table knows there. The head of
    /// the slice holds the same one, so the decoder of the export starts with it too.
    ///
    /// The walk writes nothing to the table. It reads only the parts of the file near the pieces, so
    /// it can find a change and not the next one. The head of a later slice takes the last
    /// configuration that the table knows, and that would then be a wrong one.
    ///
    /// # Errors
    ///
    /// [`FlvError::Canceled`] and [`FlvError::Io`].
    pub fn video_walk(
        &self,
        ranges: &[(u64, i64)],
        cancel: Option<Arc<AtomicBool>>,
    ) -> Result<VideoWalk, FlvError> {
        let mut source = self.file(cancel)?;
        let start = self.head.first_keyframe.map_or(0, |tag| tag.offset);
        let first = self.video_config_at(start);
        let set = first
            .as_ref()
            .and_then(|config| tag::only_parameter_set(config.data()));
        let mut ends = vec![None; ranges.len()];
        let mut order: Vec<usize> = (0..ranges.len()).collect();
        order.sort_by_key(|&index| ranges[index]);
        let mut state = WalkState {
            position: 0,
            steady: set.is_some(),
            in_force: None,
        };
        for index in order {
            let (offset, goal) = ranges[index];
            // The walk of an earlier slice can have passed the start of this one.
            if offset >= state.position {
                state.position = offset;
                state.in_force = self.video_config_at(offset);
            }
            ends[index] = walk_video(&mut source, &mut state, goal, set)?;
        }
        Ok(VideoWalk {
            steady: state.steady,
            ends,
        })
    }

    /// The video configuration in force at `offset`.
    fn video_config_at(&self, offset: u64) -> Option<ConfigTag> {
        self.configs_at(offset)
            .into_iter()
            .find(|config| config.kind == TagKind::Video)
    }

    /// The parts that no walk read between the start of a scan ([`scan_start`]) and `offset`. Each
    /// starts and ends at a tag boundary: at the start of the scan, at `offset`, or at an end of a
    /// walked range.
    fn unread_gaps(&self, offset: u64, needed: &[TagKind]) -> Vec<(u64, u64)> {
        let knowledge = self.knowledge();
        let first_frame = self.head.first_frame_offset;
        let from = scan_start(&knowledge.table, offset, first_frame, needed);
        uncovered(&knowledge.walked, from, offset)
    }

    /// Walk the tags of `gaps` in `source`, record the configurations among them, and give their
    /// number. A damaged tag stops the walk of its gap, and the rest of that gap stays for a later
    /// scan. A read that fails stops the walk of all gaps. What the walk read in front of either is
    /// recorded.
    fn walk_gaps(
        &self,
        gaps: &[(u64, u64)],
        source: &mut dyn ByteSource,
    ) -> Result<usize, FlvError> {
        let mut found = 0;
        for &(start, end) in gaps {
            let mut configs = Vec::new();
            let mut stopped = start;
            let walked = walk_configs(source, &mut stopped, end, &mut configs);
            found += configs.len();
            let mut knowledge = self.knowledge();
            for config in configs {
                knowledge.table.record_config(config);
            }
            add_range(&mut knowledge.walked, start, stopped);
            walked?;
        }
        Ok(found)
    }
}

/// The one sequence parameter set of `config` when it describes the same pictures as `set`.
fn same_set<'a>(
    config: &'a Option<ConfigTag>,
    set: Option<tag::ParameterSet<'_>>,
) -> Option<tag::ParameterSet<'a>> {
    let of_config = tag::only_parameter_set(config.as_ref()?.data())?;
    of_config.same_pictures(&set?).then_some(of_config)
}

/// The walk of one slice of [`FlvSource::video_walk`] from the tag at the position of `state`, which
/// it leaves at the end of the last tag that it read. It clears [`WalkState::steady`] when a frame
/// has another parameter set than `set`, or one that this reader cannot compare. The answer is the
/// time of the keyframe that ended the walk.
fn walk_video(
    source: &mut dyn ByteSource,
    state: &mut WalkState,
    goal: i64,
    set: Option<tag::ParameterSet<'_>>,
) -> Result<Option<i64>, FlvError> {
    while let Some(tag) = scan::read_tag(source, state.position)? {
        state.position = tag.end();
        if tag.header.kind != TagKind::Video {
            continue;
        }
        if tag.role == tag::TagRole::Config {
            state.in_force = Some(scan::read_config(source, &tag)?);
        } else if tag.role.is_frame() {
            if state.steady {
                state.steady = match same_set(&state.in_force, set) {
                    // The configuration in force gives the size of the lengths in the frame.
                    Some(now) => scan::repeats_set(source, &tag, &now)?,
                    None => false,
                };
            }
            if tag.is_keyframe() && tag.pts() >= goal {
                return Ok(Some(tag.pts()));
            }
        }
    }
    state.steady = state.steady && scan::reaches_end(source, state.position)?;
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flv::test_support::{
        avc_config_of, avc_sequence_set, avc_set, recording, sized_units, FlvBuilder,
        RecordingOptions, TestDirectory,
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
        for (builder, behind, in_front) in
            [(mp3_first, video_behind, 0), (key_first, audio_behind, 1)]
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
        let two =
            |second: u32| (second == 0).then(|| avc_config_of(4, &[&avc_set(1), &avc_set(1)]));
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
}
