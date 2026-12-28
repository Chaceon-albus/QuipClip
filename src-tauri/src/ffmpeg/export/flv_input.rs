//! The FLV input of an export (ADR 046).
//!
//! FFmpeg cannot seek in an FLV that has no keyframe index: an input seek reads the file from its
//! start up to the seek position, which for a recording on a network share can be gigabytes. The
//! export therefore opens each input as a head and a slice of the source from a keyframe, joined
//! with the concat protocol:
//!
//! ```text
//! concat:h<k>.flv|subfile,,start,<offset>,end,<size>,,:<source>
//! ```
//!
//! The slice starts at the keyframe at or before the seek position that the input seek would use,
//! the In point less `SEEK_MARGIN_SECONDS`, which the FLV reader of the preview locates. Under
//! `-copyts` the tags keep their timestamps, so the `trim` boundaries of the plan apply unchanged.
//! A late segment of a 213 MB file read 30.9 MB this way and 212.7 MB with the input seek, and the
//! frames were identical (ADR 046).
//!
//! The head is the FLV header and the decoder configurations in force at the start of the slice, or
//! behind it in front of the first frame of their kind, from the same reader. A recorder writes a
//! new configuration after a reconnect, so two slices of one source can need two heads (ADR 098).
//! The export writes the heads into its work directory:
//!
//! - The head of the earliest slice of a source is `h<k>.flv`, where `<k>` is the index of the
//!   source in the plan (ADR 055).
//! - A slice with the same configurations as an earlier slice of its source shares the head of that
//!   slice.
//! - Each other head takes the next number behind the indices of the sources, in the order of the
//!   sources and then of the offsets of the slices. So a source without a change keeps its command.
//!
//! The reader knows only the configurations that some read passed. So `commands::export` checks the
//! slices, and when a slice fails, [`LocatedFlvInput::scan`] reads the tag headers in front of the
//! slices, and [`LocatedFlvInput::make_heads_again`] writes the heads again.
//!
//! FFmpeg runs with the work directory as its working directory, and the command names the head
//! by its file name, so a long cache path does not lengthen each input. The reads of preparation
//! with ffprobe keep their working directory and name the head by its full path.
//!
//! A source keeps the input seek when this form is not safe: the path of the source or of the work
//! directory holds the `|` that separates the parts of the concat protocol, the reader cannot read
//! the file, the timestamps of the file decrease, or the streams of a slice would take other
//! indices than the probe gave them, which the filter graph addresses. `commands::export` also
//! keeps it when a slice does not pass its check. With the input seek, FFmpeg decodes the whole
//! file with the configurations of its start, so a part behind a change of a configuration can come
//! out wrong.

use crate::app_cache::work::WorkDirectory;
use crate::ffmpeg::pictures::Pictures;
use crate::ffmpeg::preview::PreviewWindows;
use crate::ffmpeg::probe::MediaProbe;
use crate::flv::cache::{Revision, SourceCache};
use crate::flv::growth::{self, Verdict};
use crate::flv::tag::{has_config_tag, TagKind};
use crate::flv::{ConfigsBehind, FlvError, FlvSource, SliceHead, SliceHeads, VideoWalk};
use crate::time::Rational;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

/// The name of the head with the number `number` in the work directory: `h<number>.flv`. The head
/// of the earliest slice of a source has the index of the source in the plan as its number.
#[must_use]
pub fn head_name(number: usize) -> String {
    format!("h{number}.flv")
}

/// One slice of an FLV source, with its head.
///
/// The order of the slices is the order of their offsets, because the offset is the first field.
/// All slices of one source with one offset are equal.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct InputSlice {
    /// The byte offset of the tag that the slice starts at.
    pub offset: u64,
    /// The decoding time of the keyframe that the slice starts at, in milliseconds, or `None` when
    /// the slice starts at the first frame of the file. All slices with one offset have one time.
    pub start_ms: Option<i64>,
    /// The file name of the head in the work directory of the export, where FFmpeg runs. Several
    /// slices can share one head.
    pub head_name: String,
    /// True when the head holds an audio configuration with other data than the first one in the
    /// file that the reader knows. A copy of the audio declares the configuration of the head (ADR
    /// 098). False for a head without one: the reader knows none in front of its slice, as for MP3.
    pub other_audio_config: bool,
}

impl InputSlice {
    /// The full path of the head in `work_directory`, the work directory of the export.
    #[must_use]
    pub fn head_path(&self, work_directory: &Path) -> PathBuf {
        work_directory.join(&self.head_name)
    }
}

/// The FLV input of a source of an export: for each input of the source a slice with its head.
/// Several inputs can have the same slice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlvInput {
    /// Where every slice ends: the end of the last complete tag within the size of the revision.
    /// For a file whose last tag is whole, the size of the file.
    pub source_size: u64,
    /// The slice that each input of this source opens, in the order of the inputs: the one of the
    /// same position in [`FlvInputRequest::seek_positions`]. The inputs of other sources have no
    /// slice here (ADR 053).
    pub slices: Vec<InputSlice>,
    /// The offset of the first frame of the file. A slice from there is the start of the file.
    pub first_frame_offset: u64,
}

impl FlvInput {
    /// How many heads the slices have besides the head of the earliest slice.
    #[must_use]
    pub fn further_heads(&self) -> usize {
        let names: BTreeSet<&str> = self
            .slices
            .iter()
            .map(|slice| slice.head_name.as_str())
            .collect();
        names.len().saturating_sub(1)
    }

    /// True when a slice has a head with another audio configuration than the first one in the file
    /// ([`InputSlice::other_audio_config`]).
    #[must_use]
    pub fn other_audio_config(&self) -> bool {
        self.slices.iter().any(|slice| slice.other_audio_config)
    }

    /// The input of `slice` of `source` for FFmpeg, which runs in the work directory of the export
    /// and finds the head there by its file name.
    #[must_use]
    pub fn url(&self, slice: &InputSlice, source: &Path) -> String {
        self.joined(&slice.head_name, slice.offset, source)
    }

    /// The input of `slice` of `source` for a read of preparation with ffprobe, which keeps the
    /// working directory of this process and finds the head by its full path in `work_directory`.
    /// That path holds no `|`, because [`locate_flv_input`] refuses such a work directory.
    #[must_use]
    pub fn preparation_url(
        &self,
        slice: &InputSlice,
        work_directory: &Path,
        source: &Path,
    ) -> String {
        let head = slice.head_path(work_directory);
        self.joined(&head.to_string_lossy(), slice.offset, source)
    }

    fn joined(&self, head: &str, offset: u64, source: &Path) -> String {
        format!(
            "concat:{head}|subfile,,start,{offset},end,{},,:{}",
            self.source_size,
            source.to_string_lossy()
        )
    }
}

#[cfg(test)]
impl FlvInput {
    /// An input whose slices start at `offsets` and share the head `h<number>.flv`, as those of a
    /// source without a change. The first frame of its source is at byte 13.
    pub(crate) fn with_one_head(number: usize, source_size: u64, offsets: &[u64]) -> Self {
        let slices = offsets.iter().map(|&offset| InputSlice {
            offset,
            start_ms: None,
            head_name: head_name(number),
            other_audio_config: false,
        });
        Self {
            source_size,
            slices: slices.collect(),
            first_frame_offset: 13,
        }
    }

    /// The offset of each slice.
    pub(crate) fn offsets(&self) -> Vec<u64> {
        self.slices.iter().map(|slice| slice.offset).collect()
    }

    /// The name of the head of each slice.
    pub(crate) fn head_names(&self) -> Vec<&str> {
        let slices = self.slices.iter();
        slices.map(|slice| slice.head_name.as_str()).collect()
    }
}

/// Why a source keeps the input seek.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlvInputFallback {
    /// The probe does not name the FLV demuxer.
    NotFlv,
    /// The path of the source or of the work directory holds `|`, which separates the parts of the
    /// concat protocol.
    PathHasSeparator,
    /// The FLV reader could not read the file.
    Unreadable(String),
    /// The timestamps of the file decrease.
    NonMonotonic,
    /// A slice would number its streams in another order than the probe.
    StreamOrder,
    /// A head could not be written.
    HeadNotWritten(String),
    /// The scan could not read each tag in front of the slice at this offset, as behind a damaged
    /// tag. The configurations in force at the slice are then not known.
    ScanIncomplete(u64),
    /// The scan reached this limit.
    ScanTimedOut(Duration),
    /// The tags in front of the slice do not prove its head ([`LocatedFlvInput::proven_heads`]).
    HeadsNotProven,
    /// The cancel flag of the request was set.
    Canceled,
    /// The file no longer holds the revision of [`FlvInputRequest::expected`], and the request
    /// asked for that revision only ([`FlvInputRequest::strict_revision`]).
    RevisionChanged,
}

/// What [`locate_flv_input`] reads.
#[derive(Clone)]
pub struct FlvInputRequest<'a> {
    pub source: &'a Path,
    pub probe: &'a MediaProbe,
    /// The seek position of each input of this source, in the order of the inputs, in seconds on
    /// the timeline of the source: the In point of its earliest piece less the seek margin.
    pub seek_positions: &'a [Rational],
    /// The application cache directory, which holds the keyframe cache of the reader (ADR 057).
    pub cache_root: &'a Path,
    /// The work directory of the export, which receives the heads.
    pub work_directory: &'a WorkDirectory,
    /// The index of the source in the plan, which names the head of its earliest slice
    /// ([`head_name`]).
    pub source_index: usize,
    /// The number of the next head of the export that is not the head of the earliest slice of a
    /// source: the number of sources, and one more for each such head of a source in front of this
    /// one ([`FlvInput::further_heads`]).
    pub next_head: usize,
    /// The open FLV sources, which the export shares with the preview: each knows what the
    /// windows of the preview found, and the cache keeps the directory of an open source.
    pub windows: &'a PreviewWindows,
    pub cancel: Option<Arc<AtomicBool>>,
    /// The size and the modification time of the revision that the pieces were marked against,
    /// when the request names one. Preparation checked that the file still holds it.
    pub expected: Option<(u64, i64)>,
    /// True to refuse a file that no longer holds [`Self::expected`] with
    /// [`FlvInputFallback::RevisionChanged`], instead of taking the file as it is now. The
    /// Export Frame command asks for this (ADR 069): its image must come from the recorded
    /// revision. A video export keeps the fallback.
    pub strict_revision: bool,
}

/// The target of a locate in milliseconds: the time rounded down to the millisecond.
fn target_ms(seconds: Rational) -> Option<i64> {
    // A whole millisecond stays itself. The extra microsecond of the preview matters only for
    // a float, which a Rational is not.
    let millis = seconds.mul(Rational::new(1000, 1)?)?;
    Some(millis.num().div_euclid(millis.den()))
}

fn unreadable(error: FlvError) -> FlvInputFallback {
    match error {
        FlvError::Canceled => FlvInputFallback::Canceled,
        other => FlvInputFallback::Unreadable(other.to_string()),
    }
}

/// Find the slices of an export of an FLV source and write their heads.
///
/// Each input of the source gets the slice of its seek position, with the head of that slice.
pub fn locate_flv_input(
    request: &FlvInputRequest<'_>,
) -> Result<LocatedFlvInput, FlvInputFallback> {
    if !request.probe.format_names.iter().any(|name| name == "flv") {
        return Err(FlvInputFallback::NotFlv);
    }
    let path_text = request.source.to_string_lossy();
    let media = crate::commands::media::validate_media(&path_text)
        .map_err(|error| FlvInputFallback::Unreadable(format!("{:?}", error.code)))?;
    // The input names the path of the plan, and the reader opens the canonical path. A read of
    // preparation names a head by its full path ([`FlvInput::preparation_url`]).
    let work_path = request.work_directory.path().to_string_lossy();
    if [&*path_text, &media.path_text, &work_path]
        .iter()
        .any(|path| path.contains('|'))
    {
        return Err(FlvInputFallback::PathHasSeparator);
    }
    // The revision that the pieces were marked against, while the file still holds it. A
    // recorder that still writes the file adds bytes after its size, and the reads and the
    // slices stop at that size (ADR 058). The check here comes again because the preparation can
    // take tens of seconds after its own check: a file that changed must not record its
    // keyframes in the sidecar of the old revision. Without a revision, as after "Export anyway",
    // and after such a change, the file is taken as it is now.
    let now = Revision {
        path: media.path_text.clone(),
        size: media.size,
        mtime: media.mtime,
    };
    let revision = match request.expected {
        Some((size, mtime)) => {
            let expected = Revision {
                path: media.path_text.clone(),
                size,
                mtime,
            };
            if growth::verdict(&expected, &media.path, media.size, media.mtime) != Verdict::Changed
            {
                // The same revision, or a recording that only grew: the reads stop at the
                // recorded size (ADR 058).
                expected
            } else if request.strict_revision {
                return Err(FlvInputFallback::RevisionChanged);
            } else {
                now
            }
        }
        None => now,
    };
    let (source, cache) = request
        .windows
        .flv_source(
            request.cache_root,
            revision,
            &media.path,
            request.cancel.clone(),
        )
        .map_err(unreadable)?;

    let first_frame = source.head().first_frame_offset;
    let targets: Option<Vec<i64>> = request
        .seek_positions
        .iter()
        .map(|&position| target_ms(position))
        .collect();
    let targets = targets.ok_or(FlvInputFallback::Unreadable(
        "a seek position cannot be written in milliseconds".to_owned(),
    ))?;
    // A locate records what it reads, and the table can then answer the next one without a read. So
    // the order of the locates decides which configurations they pass. It is the order of the
    // times, and not the order of the inputs.
    let mut start_at: BTreeMap<i64, (u64, Option<i64>)> = BTreeMap::new();
    for target in targets.iter().copied().collect::<BTreeSet<i64>>() {
        let (located, _) = source
            .locate(target, request.cancel.clone())
            .map_err(unreadable)?;
        // Before the first keyframe, the slice starts at the first frame of the file, so the
        // audio in front of that keyframe stays, as the input seek keeps it.
        let offset = if located.method == crate::flv::locate::LocateMethod::Start {
            first_frame
        } else {
            located.keyframe.offset
        };
        let start_ms = (offset != first_frame).then_some(located.keyframe.dts);
        start_at.insert(target, (offset, start_ms));
    }
    let slice_starts: Vec<(u64, Option<i64>)> =
        targets.iter().map(|target| start_at[target]).collect();
    // The table learned from the locates. The preview reads it too.
    save_table(&source, &cache);
    if source.non_monotonic() {
        return Err(FlvInputFallback::NonMonotonic);
    }
    if slice_starts.is_empty() {
        return Err(FlvInputFallback::NotFlv);
    }
    // The slices end at the last complete tag, as the windows of the preview do. A recording that
    // still grows ends inside a tag at the size of its revision, and FFmpeg would decode the part
    // of that tag as a damaged frame (ADR 058).
    let end = source
        .complete_end(request.cancel.clone())
        .map_err(unreadable)?;
    // Damage near the end can stop the walk to the last tag in front of a slice start, and
    // FFmpeg cannot open a slice that starts at or after its end.
    if slice_starts.iter().any(|(offset, _)| *offset >= end) {
        return Err(FlvInputFallback::Unreadable(
            "a slice starts after the last whole tag that the reader found".to_owned(),
        ));
    }
    let mut kinds = vec![TagKind::Video];
    kinds.extend(request.probe.audio.as_ref().map(|_| TagKind::Audio));
    let starts = slice_starts.iter().map(|(offset, _)| *offset).collect();
    let behind = source
        .configs_behind(&starts, &kinds, request.cancel.clone())
        .map_err(unreadable)?;
    // The walks behind the starts can pass a configuration that the locates did not pass.
    save_table(&source, &cache);
    let heads = source.slice_heads(&behind);
    let slices = write_slice_heads(request, &heads, &slice_starts)?;
    Ok(LocatedFlvInput {
        input: FlvInput {
            source_size: end,
            slices,
            first_frame_offset: first_frame,
        },
        source,
        cache,
        behind,
        heads,
        needs_config: kinds_with_config_tag(request.probe),
        pictures: Pictures::default(),
    })
}

/// The FLV input of a source with its open reader, so [`Self::scan`] and [`Self::make_heads_again`]
/// can follow when a slice does not pass its check.
pub struct LocatedFlvInput {
    pub input: FlvInput,
    source: Arc<FlvSource>,
    cache: Arc<SourceCache>,
    /// The configurations that follow the start of each slice. The file keeps its revision, so
    /// [`Self::make_heads_again`] takes them from here, without a read.
    behind: ConfigsBehind,
    /// The heads of the slices, as the work directory holds them.
    heads: SliceHeads,
    /// The kinds that need a configuration in front of their frames ([`kinds_with_config_tag`]).
    needs_config: Vec<TagKind>,
    /// The parts of the source near its pieces when its picture format changes there (ADR 101), or when
    /// its colors change inside a piece (ADR 105). [`locate_flv_input`] leaves it empty.
    pub pictures: Pictures,
}

impl LocatedFlvInput {
    /// The size of the revision. A scan of the file reads no byte behind it.
    #[must_use]
    pub fn revision_size(&self) -> u64 {
        self.source.limit()
    }

    /// Read the tag headers in front of each slice, from the last configurations that the reader
    /// knows there, and record each configuration among them (ADR 098). When the reader knows none
    /// of a kind that needs one, the scan starts at the first frame of the file. The scan skips
    /// what an earlier read passed. Each slice starts in front of the end of the last complete tag
    /// of the revision, so the scan takes no tag behind that one. It reads whole blocks, so its
    /// last block can hold bytes behind that tag, but none behind the size of the revision (ADR
    /// 058).
    ///
    /// # Errors
    ///
    /// [`FlvInputFallback::ScanIncomplete`] with the first slice that has an unread part in front
    /// of it, and [`FlvInputFallback::Canceled`] when `cancel` stopped the scan, within one block
    /// read.
    pub fn scan(&self, cancel: &Arc<AtomicBool>) -> Result<(), FlvInputFallback> {
        let starts = self.behind.keys().copied().collect();
        let scanned = self
            .source
            .scan_configs(&starts, &self.needs_config, Some(Arc::clone(cancel)))
            .map_err(unreadable);
        // Also after a scan that stopped, because the reader keeps the configurations that it found
        // up to there.
        save_table(&self.source, &self.cache);
        match scanned?.unread {
            None => Ok(()),
            Some(offset) => Err(FlvInputFallback::ScanIncomplete(offset)),
        }
    }

    /// Walk the video tags that the inputs of the source pass (ADR 101, [`FlvSource::video_walk`]).
    /// `goals` holds, for each input in the order of the inputs, the presentation time in
    /// milliseconds at which its walk can end.
    ///
    /// # Errors
    ///
    /// [`FlvInputFallback::Unreadable`], and [`FlvInputFallback::Canceled`] when `cancel` stopped
    /// the read, within one block read.
    pub fn video_walk(
        &self,
        goals: &[i64],
        cancel: &Arc<AtomicBool>,
    ) -> Result<VideoWalk, FlvInputFallback> {
        let slices = self.input.slices.iter();
        let ranges: Vec<(u64, i64)> = slices
            .zip(goals)
            .map(|(slice, &goal)| (slice.offset, goal))
            .collect();
        let walk = self.source.video_walk(&ranges, Some(Arc::clone(cancel)));
        walk.map_err(unreadable)
    }

    /// Write the heads again from the configurations that the reader knows now, with names by the
    /// same rule from the same first number. This reads no byte of the source. The answer holds the
    /// offset of each slice whose head changed. `request` must be the request of
    /// [`locate_flv_input`]; only its cancel flag can be another one.
    ///
    /// # Errors
    ///
    /// [`FlvInputFallback::StreamOrder`], [`FlvInputFallback::HeadNotWritten`], and
    /// [`FlvInputFallback::Canceled`] when the cancel flag was set in front of a write. The input
    /// then keeps its old slices, whose files can have other bytes now, so the caller must not use
    /// it.
    pub fn make_heads_again(
        &mut self,
        request: &FlvInputRequest<'_>,
    ) -> Result<BTreeSet<u64>, FlvInputFallback> {
        self.write_heads(request, self.source.slice_heads(&self.behind))
    }

    /// The heads of the slices from a walk of all tags in front of them (ADR 101,
    /// [`FlvSource::proven_heads`]), or `None` when the walk does not prove them. This writes nothing.
    /// A source whose video has no configuration tag needs no walk.
    ///
    /// # Errors
    ///
    /// [`FlvInputFallback::Unreadable`], and [`FlvInputFallback::Canceled`] when `cancel` stopped
    /// the read, within one block read.
    pub fn proven_heads(
        &self,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Option<SliceHeads>, FlvInputFallback> {
        if !self.needs_config.contains(&TagKind::Video) {
            return Ok(Some(self.source.slice_heads(&self.behind)));
        }
        let heads = self
            .source
            .proven_heads(&self.behind, Some(Arc::clone(cancel)));
        heads.map_err(unreadable)
    }

    /// The heads of the slices as the work directory holds them. [`Self::write_heads`] can write them
    /// again later.
    #[must_use]
    pub fn heads(&self) -> &SliceHeads {
        &self.heads
    }

    /// Write `heads`, which has a head for each slice, as [`Self::make_heads_again`] does and with its
    /// errors.
    pub fn write_heads(
        &mut self,
        request: &FlvInputRequest<'_>,
        heads: SliceHeads,
    ) -> Result<BTreeSet<u64>, FlvInputFallback> {
        let slices = self.input.slices.iter();
        let starts: Vec<(u64, Option<i64>)> =
            slices.map(|slice| (slice.offset, slice.start_ms)).collect();
        let slices = write_slice_heads(request, &heads, &starts)?;
        let changed = heads
            .by_offset
            .iter()
            .filter(|(offset, head)| {
                let before = self.heads.by_offset.get(offset);
                before.is_none_or(|before| !before.same_configs(head))
            })
            .map(|(offset, _)| *offset)
            .collect();
        self.input.slices = slices;
        self.heads = heads;
        Ok(changed)
    }
}

/// Write the sidecar of the table of `source`, when the table changed. The export does not need it,
/// so a failure goes to the log.
fn save_table(source: &FlvSource, cache: &SourceCache) {
    if let Err(error) = cache.save_changed(source) {
        eprintln!("export: the keyframe sidecar was not saved: {error}");
    }
}

/// Write `heads`, which holds the head of each offset in `starts`. `starts` holds the
/// [`InputSlice::offset`] and the [`InputSlice::start_ms`] of the slice of each input of the
/// source, in the order of the inputs. The answer is the slice of each input (ADR 098).
fn write_slice_heads(
    request: &FlvInputRequest<'_>,
    heads: &SliceHeads,
    starts: &[(u64, Option<i64>)],
) -> Result<Vec<InputSlice>, FlvInputFallback> {
    let SliceHeads {
        by_offset: heads,
        first_audio,
    } = heads;
    if !heads
        .values()
        .all(|head| stream_order_matches(&head.stream_order, request.probe))
    {
        return Err(FlvInputFallback::StreamOrder);
    }

    let start_ms: BTreeMap<u64, Option<i64>> = starts.iter().copied().collect();
    // The map gives the slices in the order of their offsets.
    let mut files: Vec<(String, &SliceHead)> = Vec::new();
    let mut slice_at: BTreeMap<u64, InputSlice> = BTreeMap::new();
    for (&offset, head) in heads {
        let shared = files.iter().find(|(_, file)| file.same_configs(head));
        let head_name = match shared {
            Some((name, _)) => name.clone(),
            None => {
                let name = head_name(match files.len() {
                    0 => request.source_index,
                    count => request.next_head + count - 1,
                });
                files.push((name.clone(), head));
                name
            }
        };
        let slice = InputSlice {
            offset,
            start_ms: start_ms[&offset],
            head_name,
            other_audio_config: head
                .audio_config()
                .is_some_and(|config| first_audio.as_deref() != Some(config)),
        };
        slice_at.insert(offset, slice);
    }

    for (name, head) in files {
        // The last read of the flag before a write. An export whose preparation was abandoned while
        // a read of the source was blocked (`commands::export::run_export_job_with`) sets the flag,
        // and must not write a head late, when nothing will use it. A write after the removal of
        // the work directory fails, because a write never creates it (ADR 055).
        if request
            .cancel
            .as_ref()
            .is_some_and(|cancel| cancel.load(std::sync::atomic::Ordering::SeqCst))
        {
            return Err(FlvInputFallback::Canceled);
        }
        request
            .work_directory
            .write(&name, &head.bytes)
            .map_err(|error| FlvInputFallback::HeadNotWritten(error.to_string()))?;
    }
    let slices = starts.iter().map(|(offset, _)| slice_at[offset].clone());
    Ok(slices.collect())
}

/// The kinds whose stream in `probe` has a codec with a configuration tag ([`has_config_tag`]).
fn kinds_with_config_tag(probe: &MediaProbe) -> Vec<TagKind> {
    let audio = probe.audio.as_ref().and_then(|a| a.codec.as_deref());
    [
        (TagKind::Video, Some(probe.video_codec.as_str())),
        (TagKind::Audio, audio),
    ]
    .into_iter()
    .filter(|(_, codec)| codec.is_some_and(has_config_tag))
    .map(|(kind, _)| kind)
    .collect()
}

/// True when a slice numbers its streams as the probe did: the video at the probe's index of
/// the video, and the audio, when the probe found one, at its index.
fn stream_order_matches(order: &[TagKind], probe: &MediaProbe) -> bool {
    let index_of = |kind: TagKind| {
        order
            .iter()
            .position(|item| *item == kind)
            .and_then(|position| u32::try_from(position).ok())
    };
    if index_of(TagKind::Video) != Some(probe.video_stream_index) {
        return false;
    }
    match &probe.audio {
        Some(audio) => index_of(TagKind::Audio) == Some(audio.index),
        None => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_cache::work::EXPORT_WORK_DIRECTORY;
    use crate::ffmpeg::probe::AudioProbe;
    use crate::flv::table::KeyframeEntry;
    use crate::flv::test_support::Place::{BehindKey, InFrontOfKey};
    use crate::flv::test_support::{
        changed_recording, recording, restart_recording, Config, FlvBuilder, Place,
        RecordingOptions, TestDirectory, MONO_44K, STEREO_48K,
    };
    use std::fs;
    use std::path::MAIN_SEPARATOR;

    fn seconds(millis: i64) -> Rational {
        Rational::new(millis, 1000).unwrap()
    }

    fn flv_probe(audio: Option<u32>) -> MediaProbe {
        MediaProbe {
            format_names: vec!["flv".to_owned()],
            format_long_name: None,
            format_start_time: None,
            format_end_time: None,
            audio_only: false,
            video_codec: "h264".to_owned(),
            video_profile: None,
            pixel_format: None,
            bit_depth: None,
            width: 1280,
            height: 720,
            video_stream_index: 0,
            video_time_base: Rational::new(1, 1000).unwrap(),
            video_start_pts: None,
            video_duration_ticks: None,
            approximate_duration_seconds: None,
            avg_frame_rate: None,
            r_frame_rate: None,
            reported_frame_count: None,
            sample_aspect_ratio: None,
            rotation: 0,
            has_display_matrix: false,
            video_end_pts: None,
            audio: audio.map(|index| AudioProbe {
                index,
                codec: Some("aac".to_owned()),
                sample_rate: Some(48_000),
                channels: Some(2),
                channel_layout: None,
                reported_packets: None,
                holds_no_packets: false,
                time_base: None,
                start_time: None,
                duration: None,
                tagged_end: None,
            }),
            audio_streams: Vec::new(),
            audio_stream_probes: Vec::new(),
        }
    }

    /// Writes `bytes` as `name` in a new directory, which also holds the application cache.
    fn write_source(name: &str, bytes: &[u8]) -> (TestDirectory, PathBuf) {
        let directory = TestDirectory::new();
        let path = directory.path.join(name);
        fs::write(&path, bytes).unwrap();
        (directory, path)
    }

    fn locate(
        path: &Path,
        cache_root: &Path,
        probe: &MediaProbe,
        positions: &[Rational],
    ) -> Result<FlvInput, FlvInputFallback> {
        let work = WorkDirectory::create(
            &crate::app_cache::work_directory(cache_root),
            EXPORT_WORK_DIRECTORY,
        )
        .unwrap();
        locate_in(path, cache_root, &work, 0, probe, positions)
    }

    fn locate_in(
        path: &Path,
        cache_root: &Path,
        work_directory: &WorkDirectory,
        source_index: usize,
        probe: &MediaProbe,
        positions: &[Rational],
    ) -> Result<FlvInput, FlvInputFallback> {
        locate_flv_input(&FlvInputRequest {
            source: path,
            probe,
            seek_positions: positions,
            cache_root,
            work_directory,
            source_index,
            next_head: source_index + 1,
            windows: &PreviewWindows::default(),
            cancel: None,
            expected: None,
            strict_revision: false,
        })
        .map(|located| located.input)
    }

    #[test]
    fn each_slice_starts_at_the_keyframe_at_or_before_its_seek_position() {
        let recording = recording(&RecordingOptions::default());
        let (directory, path) = write_source("live.flv", &recording.bytes);
        let cache_root = directory.path.join("cache");
        let work = WorkDirectory::create(
            &crate::app_cache::work_directory(&cache_root),
            EXPORT_WORK_DIRECTORY,
        )
        .unwrap();
        let probe = flv_probe(Some(1));
        let input = locate_in(
            &path,
            &cache_root,
            &work,
            3,
            &probe,
            &[seconds(10_200), seconds(3_500), seconds(2_067)],
        )
        .unwrap();
        let key = |pts: i64| {
            let mut keyframes = recording.keyframes.iter();
            keyframes.find(|keyframe| keyframe.pts == pts).unwrap()
        };
        let keys = [key(10_067), key(2_067), key(2_067)];
        assert_eq!(input.offsets(), keys.map(|key| key.offset));
        // The audio of a slice starts at the decoding time of its keyframe (ADR 098).
        let starts: Vec<Option<i64>> = input.slices.iter().map(|slice| slice.start_ms).collect();
        assert_eq!(starts, keys.map(|key| Some(key.dts)));
        assert_ne!(keys[0].dts, keys[0].pts);
        assert_eq!(input.source_size, recording.bytes.len() as u64);
        assert_eq!(input.head_names(), ["h3.flv"; 3]);
        assert_eq!(
            input.slices[0].head_path(work.path()),
            work.file_path("h3.flv")
        );
        let head = fs::read(work.file_path("h3.flv")).unwrap();
        assert_eq!(&head[..3], b"FLV");
        // The cache of the reader keeps the keyframe table only (ADR 055).
        let cached: Vec<PathBuf> = fs::read_dir(cache_root.join(crate::flv::cache::CACHE_DIR_NAME))
            .unwrap()
            .flatten()
            .flat_map(|entry| fs::read_dir(entry.path()).unwrap().flatten())
            .map(|entry| entry.path())
            .collect();
        assert!(
            cached
                .iter()
                .all(|path| path.extension() != Some("flv".as_ref())),
            "{cached:?}"
        );
    }

    /// The FLV input of `path` for one piece at 2.067 s, for pieces marked against the revision
    /// `expected`.
    fn locate_expecting(path: &Path, cache_root: &Path, expected: Option<(u64, i64)>) -> FlvInput {
        locate_expecting_with(path, cache_root, expected, false).unwrap()
    }

    /// [`locate_expecting`], with the strict mode of the Export Frame command when `strict`.
    fn locate_expecting_with(
        path: &Path,
        cache_root: &Path,
        expected: Option<(u64, i64)>,
        strict: bool,
    ) -> Result<FlvInput, FlvInputFallback> {
        let work = WorkDirectory::create(
            &crate::app_cache::work_directory(cache_root),
            EXPORT_WORK_DIRECTORY,
        )
        .unwrap();
        locate_flv_input(&FlvInputRequest {
            source: path,
            probe: &flv_probe(Some(1)),
            seek_positions: &[seconds(2_067)],
            cache_root,
            work_directory: &work,
            source_index: 0,
            next_head: 1,
            windows: &PreviewWindows::default(),
            cancel: None,
            expected,
            strict_revision: strict,
        })
        .map(|located| located.input)
    }

    /// True when the keyframe cache holds a directory for `revision`.
    fn cached(cache_root: &Path, revision: &Revision) -> bool {
        cache_root
            .join(crate::flv::cache::CACHE_DIR_NAME)
            .join(revision.key())
            .is_dir()
    }

    #[test]
    fn the_slices_of_a_grown_file_end_at_the_last_whole_tag_of_its_revision() {
        let recording = recording(&RecordingOptions::default());
        // The pieces were marked against the file at about half its size, inside a tag.
        let size = recording.bytes.len() / 2;
        let (directory, path) = write_source("live.flv", &recording.bytes[..size]);
        let media = crate::commands::media::validate_media(&path.to_string_lossy()).unwrap();
        let revision = Revision {
            path: media.path_text.clone(),
            size: size as u64,
            mtime: media.mtime,
        };
        growth::remember(&revision, &media.path);
        // The recorder writes the rest.
        fs::write(&path, &recording.bytes).unwrap();
        let cache_root = directory.path.join("cache");

        let input = locate_expecting(&path, &cache_root, Some((size as u64, media.mtime)));

        // The slices end at the end of the last whole tag in front of the size.
        let end = input.source_size;
        assert!(end <= size as u64);
        let whole = crate::flv::FlvSource::open(&path, None).unwrap();
        let previous = u32::from_be_bytes(
            recording.bytes[end as usize - 4..end as usize]
                .try_into()
                .unwrap(),
        );
        let last = whole
            .tag_at(end - 4 - u64::from(previous))
            .unwrap()
            .unwrap();
        assert_eq!(last.end(), end);
        assert!(whole.tag_at(end).unwrap().unwrap().end() > size as u64);
        assert!(input
            .url(&input.slices[0], &path)
            .contains(&format!(",end,{end},")));
        // The keyframe table goes to the directory of that revision.
        assert!(cached(&cache_root, &revision));
    }

    #[test]
    fn a_file_that_changed_after_the_check_takes_its_own_revision() {
        let recording = recording(&RecordingOptions::default());
        let size = recording.bytes.len() / 2;
        let (directory, path) = write_source("live.flv", &recording.bytes[..size]);
        let media = crate::commands::media::validate_media(&path.to_string_lossy()).unwrap();
        let revision = Revision {
            path: media.path_text.clone(),
            size: size as u64,
            mtime: media.mtime,
        };
        growth::remember(&revision, &media.path);
        // The recorder starts the file again: other bytes in front of the old size.
        let mut restarted = recording.bytes.clone();
        restarted[size - 10] ^= 0xFF;
        fs::write(&path, &restarted).unwrap();
        let cache_root = directory.path.join("cache");

        let input = locate_expecting(&path, &cache_root, Some((size as u64, media.mtime)));

        assert_eq!(input.source_size, restarted.len() as u64);
        assert!(!cached(&cache_root, &revision));
    }

    #[test]
    fn a_strict_locate_refuses_a_file_that_changed_after_the_check() {
        // The Export Frame command (ADR 069): the file is replaced between the revision check
        // and the locate, and the image must not come from the replacement.
        let recording = recording(&RecordingOptions::default());
        let size = recording.bytes.len() / 2;
        let (directory, path) = write_source("live.flv", &recording.bytes[..size]);
        let media = crate::commands::media::validate_media(&path.to_string_lossy()).unwrap();
        let revision = Revision {
            path: media.path_text.clone(),
            size: size as u64,
            mtime: media.mtime,
        };
        growth::remember(&revision, &media.path);
        let mut restarted = recording.bytes.clone();
        restarted[size - 10] ^= 0xFF;
        fs::write(&path, &restarted).unwrap();
        let cache_root = directory.path.join("cache");

        let result =
            locate_expecting_with(&path, &cache_root, Some((size as u64, media.mtime)), true);

        assert_eq!(result, Err(FlvInputFallback::RevisionChanged));
        assert!(!cached(&cache_root, &revision));
    }

    #[test]
    fn a_strict_locate_keeps_the_recorded_size_of_a_recording_that_only_grew() {
        let recording = recording(&RecordingOptions::default());
        let size = recording.bytes.len() / 2;
        let (directory, path) = write_source("live.flv", &recording.bytes[..size]);
        let media = crate::commands::media::validate_media(&path.to_string_lossy()).unwrap();
        let revision = Revision {
            path: media.path_text.clone(),
            size: size as u64,
            mtime: media.mtime,
        };
        growth::remember(&revision, &media.path);
        fs::write(&path, &recording.bytes).unwrap();
        let cache_root = directory.path.join("cache");

        let input =
            locate_expecting_with(&path, &cache_root, Some((size as u64, media.mtime)), true)
                .unwrap();

        assert!(input.source_size <= size as u64);
        assert!(cached(&cache_root, &revision));
    }

    #[test]
    fn a_head_that_cannot_be_written_keeps_the_input_seek() {
        let recording = recording(&RecordingOptions::default());
        let (directory, path) = write_source("live.flv", &recording.bytes);
        let cache_root = directory.path.join("cache");
        let work = WorkDirectory::create(
            &crate::app_cache::work_directory(&cache_root),
            EXPORT_WORK_DIRECTORY,
        )
        .unwrap();
        // Stands for a work directory that is gone, as after an abandoned preparation.
        fs::remove_dir_all(work.path()).unwrap();
        let result = locate_in(
            &path,
            &cache_root,
            &work,
            0,
            &flv_probe(Some(1)),
            &[seconds(3_500)],
        );
        assert!(
            matches!(result, Err(FlvInputFallback::HeadNotWritten(_))),
            "{result:?}"
        );
        assert!(!work.path().exists(), "a write never creates the directory");
    }

    #[test]
    fn a_seek_position_before_the_first_keyframe_starts_at_the_first_frame() {
        let recording = recording(&RecordingOptions {
            leading_frames: 10,
            ..RecordingOptions::default()
        });
        let (directory, path) = write_source("cut.flv", &recording.bytes);
        let input = locate(
            &path,
            &directory.path.join("app"),
            &flv_probe(Some(1)),
            &[seconds(-5_000)],
        )
        .unwrap();
        assert_eq!(input.offsets(), [recording.first_frame_offset]);
        assert_eq!(input.first_frame_offset, recording.first_frame_offset);
        // The audio of this slice starts with the file, and not at the keyframe.
        assert_eq!(input.slices[0].start_ms, None);
    }

    #[test]
    fn the_input_joins_the_head_and_a_slice_with_the_concat_protocol() {
        let input = FlvInput::with_one_head(0, 212_906_689, &[159_993_740, 7]);
        let [late, early] = &input.slices[..] else {
            panic!("the input has two slices");
        };
        let source = Path::new("/media/live 1.flv");
        assert_eq!(
            input.url(late, source),
            "concat:h0.flv|subfile,,start,159993740,end,212906689,,:/media/live 1.flv"
        );
        for windows in [
            r"C:\Recordings\live.flv",
            r"\\nas\share\live.flv",
            r"\\?\C:\Recordings\live.flv",
        ] {
            assert_eq!(
                input.url(early, Path::new(windows)),
                format!("concat:h0.flv|subfile,,start,7,end,212906689,,:{windows}")
            );
        }
        let work = Path::new("/cache/export-1-0");
        assert_eq!(late.head_path(work), Path::new("/cache/export-1-0/h0.flv"));
        assert_eq!(head_name(12), "h12.flv");
        // A read of preparation names the head by its full path. The separator in front of the name
        // is the one of the system, so it is `\` on Windows.
        for work in ["/cache/export-1-0", r"C:\Cache\export-1-0"] {
            assert_eq!(
                input.preparation_url(late, Path::new(work), source),
                format!(
                    "concat:{work}{MAIN_SEPARATOR}h0.flv|subfile,,start,159993740,end,212906689,,:\
                     /media/live 1.flv"
                )
            );
        }
    }

    #[test]
    fn a_source_that_is_not_an_flv_keeps_the_input_seek() {
        let recording = recording(&RecordingOptions::default());
        let (directory, path) = write_source("live.flv", &recording.bytes);
        let mut probe = flv_probe(Some(1));
        probe.format_names = vec!["mov,mp4,m4a,3gp,3g2,mj2".to_owned()];
        assert_eq!(
            locate(&path, &directory.path, &probe, &[seconds(1_000)]),
            Err(FlvInputFallback::NotFlv)
        );
    }

    // Windows file names cannot contain '|'.
    #[cfg(unix)]
    #[test]
    fn a_path_with_the_concat_separator_keeps_the_input_seek() {
        let recording = recording(&RecordingOptions::default());
        let (directory, path) = write_source("a|b.flv", &recording.bytes);
        assert_eq!(
            locate(
                &path,
                &directory.path,
                &flv_probe(Some(1)),
                &[seconds(1_000)]
            ),
            Err(FlvInputFallback::PathHasSeparator)
        );
    }

    #[test]
    fn timestamps_that_decrease_keep_the_input_seek() {
        let (bytes, _) = restart_recording();
        let (directory, path) = write_source("restart.flv", &bytes);
        assert_eq!(
            locate(&path, &directory.path, &flv_probe(None), &[seconds(30_000)]),
            Err(FlvInputFallback::NonMonotonic)
        );
    }

    #[test]
    fn streams_in_another_order_than_the_probe_keep_the_input_seek() {
        let recording = recording(&RecordingOptions::default());
        let (directory, path) = write_source("live.flv", &recording.bytes);
        let mut probe = flv_probe(Some(0));
        probe.video_stream_index = 1;
        assert_eq!(
            locate(&path, &directory.path, &probe, &[seconds(1_000)]),
            Err(FlvInputFallback::StreamOrder)
        );
    }

    /// The parts of a request that stay the same while the reader is open.
    struct Export {
        directory: TestDirectory,
        path: PathBuf,
        work: WorkDirectory,
        windows: PreviewWindows,
        probe: MediaProbe,
    }

    impl Export {
        fn of(bytes: &[u8]) -> Self {
            let (directory, path) = write_source("live.flv", bytes);
            let work = WorkDirectory::create(
                &crate::app_cache::work_directory(&directory.path),
                EXPORT_WORK_DIRECTORY,
            )
            .unwrap();
            Self {
                directory,
                path,
                work,
                windows: PreviewWindows::default(),
                probe: flv_probe(Some(1)),
            }
        }

        /// The request of the only source of an export.
        fn request<'a>(&'a self, positions: &'a [Rational]) -> FlvInputRequest<'a> {
            FlvInputRequest {
                source: &self.path,
                probe: &self.probe,
                seek_positions: positions,
                cache_root: &self.directory.path,
                work_directory: &self.work,
                source_index: 0,
                next_head: 1,
                windows: &self.windows,
                cancel: None,
                expected: None,
                strict_revision: false,
            }
        }

        fn head(&self, name: &str) -> Vec<u8> {
            fs::read(self.work.file_path(name)).unwrap()
        }

        /// The names of the heads in the work directory.
        fn heads(&self) -> Vec<String> {
            let files = fs::read_dir(self.work.path()).unwrap().flatten();
            let mut names: Vec<String> = files
                .map(|file| file.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }

        /// The reader that [`Self::windows`] holds open for the export.
        fn reader(&self) -> Arc<FlvSource> {
            reader_of(&self.windows, &self.directory.path, &self.path)
        }
    }

    /// The reader of `path` that `windows` share, with the sidecar in `cache_root`.
    fn reader_of(windows: &PreviewWindows, cache_root: &Path, path: &Path) -> Arc<FlvSource> {
        let media = crate::commands::media::validate_media(&path.to_string_lossy()).unwrap();
        let revision = Revision {
            path: media.path_text.clone(),
            size: media.size,
            mtime: media.mtime,
        };
        let opened = windows.flv_source(cache_root, revision, &media.path, None);
        opened.unwrap().0
    }

    /// The type and the data of each tag of a head, behind the header of the file.
    fn tags_of(head: &[u8]) -> Vec<(u8, Vec<u8>)> {
        let mut tags = Vec::new();
        let mut rest = &head[13..];
        while !rest.is_empty() {
            let size = u32::from_be_bytes([0, rest[1], rest[2], rest[3]]) as usize;
            tags.push((rest[0], rest[11..11 + size].to_vec()));
            rest = &rest[11 + size + 4..];
        }
        tags
    }

    /// The tags of a head with the video configuration `marker` and the audio configuration
    /// `audio`.
    fn configs(marker: u8, audio: [u8; 2]) -> Vec<(u8, Vec<u8>)> {
        vec![
            (9, vec![0x17, 0, 0, 0, 0, 1, 0x64, 0, marker]),
            (8, vec![0xAF, 0, audio[0], audio[1]]),
        ]
    }

    /// For each slice, whether its head has another audio configuration than the first one.
    fn other_audio(input: &FlvInput) -> Vec<bool> {
        let slices = input.slices.iter();
        slices.map(|slice| slice.other_audio_config).collect()
    }

    #[test]
    fn inputs_on_two_sides_of_a_known_change_have_two_heads() {
        // The recorder writes the new configuration in front of the keyframe at 10 s or behind it.
        for place in [InFrontOfKey, BehindKey] {
            let (bytes, keys) = changed_recording(100, &[(5, place, Config::Audio(MONO_44K))]);
            let export = Export::of(&bytes);
            // The earliest slice is the one of the second input, and it has the number of the
            // source.
            let positions = [seconds(14_000), seconds(2_000), seconds(10_000)];
            let input = locate_flv_input(&export.request(&positions)).unwrap().input;
            assert_eq!(input.offsets(), [keys[7], keys[1], keys[5]]);
            assert_eq!(input.head_names(), ["h1.flv", "h0.flv", "h1.flv"]);
            assert_eq!(input.further_heads(), 1);
            assert_eq!(export.heads(), ["h0.flv", "h1.flv"]);
            assert_eq!(tags_of(&export.head("h0.flv")), configs(0, STEREO_48K));
            assert_eq!(tags_of(&export.head("h1.flv")), configs(0, MONO_44K));
            assert_eq!(other_audio(&input), [true, false, true]);
            assert!(input.other_audio_config());
            // Each input opens its slice with the head of that slice.
            let size = bytes.len();
            for (slice, (head, offset)) in input.slices.iter().zip([
                ("h1.flv", keys[7]),
                ("h0.flv", keys[1]),
                ("h1.flv", keys[5]),
            ]) {
                assert_eq!(
                    input.url(slice, Path::new("/media/live.flv")),
                    format!("concat:{head}|subfile,,start,{offset},end,{size},,:/media/live.flv")
                );
            }
        }
    }

    #[test]
    fn a_repeated_configuration_leaves_one_head_and_the_command_of_a_source_without_a_change() {
        // After a reconnect, a recorder writes both configurations again, with the same data and
        // the time of the reconnect. The head of a slice takes them when they follow its keyframe.
        let again = [
            (5, BehindKey, Config::Video(0)),
            (5, BehindKey, Config::Audio(STEREO_48K)),
        ];
        let (bytes, keys) = changed_recording(100, &again);
        let export = Export::of(&bytes);
        let positions = [seconds(10_000), seconds(2_000), seconds(16_000)];
        let input = locate_flv_input(&export.request(&positions)).unwrap().input;
        assert_eq!(input.offsets(), [keys[5], keys[1], keys[8]]);

        // The file is the head of the earliest slice. The bytes of the other heads differ from it.
        let written = export.head("h0.flv");
        let reader = export.reader();
        assert_eq!(written, reader.window_head(keys[1], None).unwrap());
        for later in [keys[5], keys[8]] {
            let bytes = reader.window_head(later, None).unwrap();
            assert_ne!(bytes, written);
            assert_eq!(tags_of(&bytes), tags_of(&written));
        }

        assert_eq!(export.heads(), ["h0.flv"]);
        assert_eq!(input.further_heads(), 0);
        assert_eq!(other_audio(&input), [false; 3]);
        let size = bytes.len();
        for (slice, offset) in input.slices.iter().zip(input.offsets()) {
            assert_eq!(
                input.url(slice, Path::new("/media/live.flv")),
                format!("concat:h0.flv|subfile,,start,{offset},end,{size},,:/media/live.flv")
            );
        }
    }

    #[test]
    fn the_further_heads_of_a_source_take_the_free_numbers_in_the_order_of_its_slices() {
        // The video changes too, and then both kinds go back to the configurations of the start.
        let changes = [
            (3, InFrontOfKey, Config::Audio(MONO_44K)),
            (5, InFrontOfKey, Config::Video(1)),
            (7, InFrontOfKey, Config::Audio(STEREO_48K)),
            (7, InFrontOfKey, Config::Video(0)),
        ];
        let (bytes, _) = changed_recording(100, &changes);
        let export = Export::of(&bytes);
        let positions = [16_000, 12_000, 8_000, 2_000].map(seconds);
        let request = FlvInputRequest {
            source_index: 2,
            next_head: 5,
            ..export.request(&positions)
        };
        let input = locate_flv_input(&request).unwrap().input;
        assert_eq!(input.head_names(), ["h2.flv", "h6.flv", "h5.flv", "h2.flv"]);
        assert_eq!(input.further_heads(), 2);
        assert_eq!(tags_of(&export.head("h2.flv")), configs(0, STEREO_48K));
        assert_eq!(tags_of(&export.head("h5.flv")), configs(0, MONO_44K));
        assert_eq!(tags_of(&export.head("h6.flv")), configs(1, MONO_44K));
        // The last part has the audio of the start again.
        assert_eq!(other_audio(&input), [false, true, true, false]);
    }

    /// A recording that starts with a raw audio frame in front of the video configuration, and
    /// whose only audio configuration comes in front of the keyframe at 10 s or behind it.
    fn late_audio_recording(place: Place) -> (Vec<u8>, Vec<u64>) {
        let mut builder = FlvBuilder::new(true, true);
        builder.audio(0, 80);
        builder.avc_config(0, 0);
        let mut keys = Vec::new();
        for frame in 0..600u32 {
            let time = frame * 1000 / 30;
            let key = frame % 60 == 0;
            if frame == 300 && place == InFrontOfKey {
                builder.aac_config(time);
            }
            let offset = builder.video(time, key, 0, 100);
            if key {
                keys.push(offset);
            }
            if frame == 300 && place == BehindKey {
                builder.aac_config(time);
            }
            builder.audio(time, 80);
        }
        (builder.finish(), keys)
    }

    #[test]
    fn the_configurations_of_each_head_give_the_order_of_its_streams() {
        // FFmpeg numbers the streams of a slice by the tags of its head first. The probe found the
        // audio first, as the file has it. A head with both configurations has that order. A head
        // with the video alone makes the video the first stream.
        let locate = |place: Place, positions: &[i64]| {
            let (bytes, keys) = late_audio_recording(place);
            let mut export = Export::of(&bytes);
            export.probe = flv_probe(Some(0));
            export.probe.video_stream_index = 1;
            let positions: Vec<Rational> = positions.iter().copied().map(seconds).collect();
            let input = locate_flv_input(&export.request(&positions)).map(|located| located.input);
            (input, export, keys)
        };
        // The walk from the keyframe at 10 s goes on to the first audio frame, though the reader
        // knows no audio configuration in front of that keyframe.
        for (place, position, gop) in [
            (InFrontOfKey, 10_000, 5),
            (BehindKey, 10_000, 5),
            (BehindKey, 12_000, 6),
        ] {
            let (input, export, keys) = locate(place, &[position]);
            let input = input.unwrap();
            assert_eq!(input.offsets(), [keys[gop]]);
            let tags = tags_of(&export.head("h0.flv"));
            assert_eq!(tags.iter().map(|tag| tag.0).collect::<Vec<_>>(), [8, 9]);
            // It is the first audio configuration in the file, though the file starts without one.
            assert_eq!(other_audio(&input), [false]);
        }
        // One slice in front of the audio configuration refuses the source, beside any other slice.
        for positions in [&[2_000][..], &[10_000, 2_000]] {
            let (input, ..) = locate(InFrontOfKey, positions);
            assert_eq!(input, Err(FlvInputFallback::StreamOrder));
        }
    }

    #[test]
    fn a_source_without_an_audio_configuration_has_no_other_one_in_any_slice() {
        // MP3 needs no configuration.
        let mut builder = FlvBuilder::new(true, true);
        builder.avc_config(0, 0);
        for frame in 0..600u32 {
            let time = frame * 1000 / 30;
            if frame == 300 {
                builder.avc_config(time, 1);
            }
            builder.video(time, frame % 60 == 0, 0, 100);
            builder.tag(8, time, &[0x2F, 0xFF, 0xFB, 0x90, 0x64]);
        }
        let export = Export::of(&builder.finish());
        let positions = [seconds(2_000), seconds(10_000)];
        let input = locate_flv_input(&export.request(&positions)).unwrap().input;
        assert_eq!(input.head_names(), ["h0.flv", "h1.flv"]);
        assert_eq!(other_audio(&input), [false; 2]);
        assert!(!input.other_audio_config());
    }

    #[test]
    fn a_configuration_behind_the_first_keyframe_is_in_the_head_of_the_first_slice() {
        // The file starts with the video configuration and a keyframe, and the audio follows.
        let mut builder = FlvBuilder::new(true, true);
        builder.avc_config(0, 0);
        for frame in 0..600u32 {
            let time = frame * 1000 / 30;
            builder.video(time, frame % 60 == 0, 0, 100);
            if frame == 0 {
                builder.aac_config(time);
            }
            builder.audio(time, 80);
        }
        let export = Export::of(&builder.finish());
        let positions = [seconds(10_000), seconds(0)];
        let input = locate_flv_input(&export.request(&positions)).unwrap().input;
        assert_eq!(input.slices[1].offset, input.first_frame_offset);
        assert!(input.slices[0].offset > input.first_frame_offset);
        // Nothing changes in the file, so its slices share one head.
        assert_eq!(input.head_names(), ["h0.flv"; 2]);
        assert_eq!(tags_of(&export.head("h0.flv")), configs(0, STEREO_48K));
    }

    #[test]
    fn a_late_first_audio_configuration_is_in_each_head_near_the_start_of_the_file() {
        // The audio starts behind 72 video tags, which are more than a head reads elsewhere. In the
        // second file, a slice also starts at the first keyframe, behind 6 other frames.
        for (leading, positions) in [(0, [10_000, 0, 0]), (6, [10_000, 300, 0])] {
            let mut builder = FlvBuilder::new(true, true);
            builder.avc_config(0, 0);
            for frame in 0..600u32 {
                let time = frame * 1000 / 30;
                let key = frame >= leading && (frame - leading) % 60 == 0;
                builder.video(time, key, 0, 100);
                if frame == 71 {
                    builder.aac_config(time);
                }
                if frame >= 71 {
                    builder.audio(time, 80);
                }
            }
            let export = Export::of(&builder.finish());
            let positions = positions.map(seconds);
            let input = locate_flv_input(&export.request(&positions)).unwrap().input;
            assert_eq!(input.slices[2].offset, input.first_frame_offset);
            assert_eq!(
                input.slices[1].offset == input.first_frame_offset,
                leading == 0
            );
            // Nothing changes in the file, so its slices share one head.
            assert_eq!(input.head_names(), ["h0.flv"; 3]);
            assert_eq!(tags_of(&export.head("h0.flv")), configs(0, STEREO_48K));
        }
    }

    #[test]
    fn audio_that_the_file_does_not_announce_takes_the_place_behind_the_video() {
        let mut builder = FlvBuilder::new(false, true);
        builder.avc_config(0, 0);
        for frame in 0..600u32 {
            let time = frame * 1000 / 30;
            builder.video(time, frame % 60 == 0, 0, 100);
            if frame == 0 {
                builder.aac_config(time);
            }
            builder.audio(time, 80);
        }
        let export = Export::of(&builder.finish());
        // The probe has the video at 0 and the audio at 1.
        let positions = [seconds(0), seconds(10_000)];
        let input = locate_flv_input(&export.request(&positions)).unwrap().input;
        assert_eq!(input.head_names(), ["h0.flv"; 2]);
        assert_eq!(tags_of(&export.head("h0.flv")), configs(0, STEREO_48K));
    }

    /// The keyframe with the number `number` of a [`changed_recording`] with the keyframes `keys`.
    fn keyframe(keys: &[u64], number: usize) -> KeyframeEntry {
        KeyframeEntry {
            offset: keys[number],
            dts: number as i64 * 2_000,
            pts: number as i64 * 2_000,
        }
    }

    #[test]
    fn the_order_of_the_pieces_does_not_change_the_heads() {
        // The audio changes behind the keyframe at 6 s. The table answers both locates without a
        // read, so only the head at 6 s finds the change. It is in force at 8 s too.
        let (bytes, keys) = changed_recording(3_000, &[(3, BehindKey, Config::Audio(MONO_44K))]);
        for (positions, gops) in [([9_000, 6_000], [4, 3]), ([6_000, 9_000], [3, 4])] {
            let export = Export::of(&bytes);
            let reader = export.reader();
            reader.record_run(&[3, 4, 5].map(|number| keyframe(&keys, number)), false);
            assert!(!reader.has_config_change());
            let positions = positions.map(seconds);
            let input = locate_flv_input(&export.request(&positions)).unwrap().input;
            assert_eq!(input.offsets(), gops.map(|gop: usize| keys[gop]));
            assert_eq!(input.head_names(), ["h0.flv"; 2]);
            assert_eq!(tags_of(&export.head("h0.flv")), configs(0, MONO_44K));
            assert_eq!(other_audio(&input), [true; 2]);
        }
    }

    #[test]
    fn the_order_of_the_pieces_does_not_change_what_the_locates_read() {
        // Both slices start at the keyframe at 8 s. A locate of 8.1 s in an empty table passes the
        // change at 6 s. A locate of 9.3 s does not, and the table then answers the one of 8.1 s.
        let (bytes, keys) = changed_recording(3_000, &[(3, InFrontOfKey, Config::Audio(MONO_44K))]);
        let alone = Export::of(&bytes);
        locate_flv_input(&alone.request(&[seconds(9_300)])).unwrap();
        assert_eq!(tags_of(&alone.head("h0.flv")), configs(0, STEREO_48K));
        for positions in [[9_300, 8_100], [8_100, 9_300]] {
            let export = Export::of(&bytes);
            let positions = positions.map(seconds);
            let input = locate_flv_input(&export.request(&positions)).unwrap().input;
            assert_eq!(input.offsets(), [keys[4]; 2]);
            assert_eq!(tags_of(&export.head("h0.flv")), configs(0, MONO_44K));
        }
    }

    #[test]
    fn a_change_that_the_preview_found_counts_for_the_heads() {
        let (bytes, keys) = changed_recording(3_000, &[(3, InFrontOfKey, Config::Video(1))]);
        let export = Export::of(&bytes);
        // A window of the preview read the change and saved no sidecar yet. The export shares the
        // source, so it knows of the change, though its own locate reads no block with it.
        let reader = export.reader();
        reader.locate(6_000, None).unwrap();
        assert!(reader.has_config_change());
        let positions = [seconds(2_000), seconds(16_000)];
        let input = locate_flv_input(&export.request(&positions)).unwrap().input;
        assert_eq!(input.offsets(), [keys[1], keys[8]]);
        assert_eq!(input.head_names(), ["h0.flv", "h1.flv"]);
        assert_eq!(tags_of(&export.head("h1.flv")), configs(1, STEREO_48K));
    }

    #[test]
    fn a_configuration_that_only_a_head_passed_is_in_the_sidecar() {
        let (bytes, keys) = changed_recording(3_000, &[(8, BehindKey, Config::Audio(MONO_44K))]);
        let export = Export::of(&bytes);
        // The table knows the keyframes on both sides of the target, so the locate reads no tag.
        let around = [8, 9].map(|number| keyframe(&keys, number));
        export.reader().record_run(&around, false);
        locate_flv_input(&export.request(&[seconds(17_000)])).unwrap();
        assert_eq!(tags_of(&export.head("h0.flv")), configs(0, MONO_44K));
        let reader = reader_of(
            &PreviewWindows::default(),
            &export.directory.path,
            &export.path,
        );
        assert!(reader.has_config_change());
    }

    #[test]
    fn a_scan_finds_the_change_that_no_read_passed_and_the_heads_are_written_again() {
        let (bytes, keys) = changed_recording(3_000, &[(3, InFrontOfKey, Config::Audio(MONO_44K))]);
        let stop = Arc::new(AtomicBool::new(false));
        for (positions, names, changed) in [
            // The slices lie on two sides of the change.
            ([16_000, 2_000], ["h1.flv", "h0.flv"], vec![keys[8]]),
            // Both slices lie behind it, so the head of the earliest one changes.
            (
                [16_000, 12_000],
                ["h0.flv", "h0.flv"],
                vec![keys[6], keys[8]],
            ),
        ] {
            let export = Export::of(&bytes);
            let positions = positions.map(seconds);
            let request = export.request(&positions);
            let mut located = locate_flv_input(&request).unwrap();
            let before = located.input.clone();
            assert_eq!(before.head_names(), ["h0.flv"; 2]);
            assert!(!before.other_audio_config());
            assert_eq!(located.revision_size(), bytes.len() as u64);

            located.scan(&stop).unwrap();
            let answer = located.make_heads_again(&request).unwrap();

            assert_eq!(answer.into_iter().collect::<Vec<_>>(), changed);
            assert_eq!(located.input.offsets(), before.offsets());
            assert_eq!(located.input.source_size, before.source_size);
            assert_eq!(located.input.head_names(), names);
            for slice in &located.input.slices {
                let behind = slice.offset > keys[3];
                let audio = if behind { MONO_44K } else { STEREO_48K };
                assert_eq!(tags_of(&export.head(&slice.head_name)), configs(0, audio));
                assert_eq!(slice.other_audio_config, behind);
            }
            // The sidecar has the change, so the next export of the file knows it without a scan.
            let reader = reader_of(
                &PreviewWindows::default(),
                &export.directory.path,
                &export.path,
            );
            assert!(reader.has_config_change());
        }
    }

    #[test]
    fn a_walk_records_a_change_that_a_later_slice_needs() {
        // The audio stops from 9 s to 15 s, and the video changes at 12 s. The walk of the slice at
        // 10 s goes on to the audio behind the gap, so it passes the change.
        let mut builder = FlvBuilder::new(true, true);
        builder.avc_config(0, 0);
        builder.aac_config(0);
        let mut keys = Vec::new();
        for frame in 0..600u32 {
            let (time, key) = (frame * 1000 / 30, frame % 60 == 0);
            if frame == 360 {
                builder.avc_config(time, 1);
            }
            let offset = builder.video(time, key, 0, 100);
            if key {
                keys.push(offset);
            }
            if !(270..450).contains(&frame) {
                builder.audio(time, 80);
            }
        }
        let bytes = builder.finish();
        // Alone, the slice at 16 s gets the old configuration, because no locate reads the change:
        // the table knows the keyframes around each target.
        for (positions, gops, markers) in [
            (&[17_000][..], &[8][..], &[0][..]),
            (&[17_000, 11_000], &[8, 5], &[1, 0]),
        ] {
            let export = Export::of(&bytes);
            let known = [5, 6, 7, 8, 9].map(|number| keyframe(&keys, number));
            export.reader().record_run(&known, false);
            let positions: Vec<Rational> = positions.iter().copied().map(seconds).collect();
            let input = locate_flv_input(&export.request(&positions)).unwrap().input;
            for ((slice, gop), marker) in input.slices.iter().zip(gops).zip(markers) {
                assert_eq!(slice.offset, keys[*gop]);
                let head = tags_of(&export.head(&slice.head_name));
                assert_eq!(head, configs(*marker, STEREO_48K));
            }
        }
    }

    #[test]
    fn the_heads_are_written_again_without_a_read_of_the_source() {
        // No read in front of the scan passes the change of the video at 6 s. The audio changes
        // behind the keyframe at 16 s, where the walk of the slice finds it.
        let changes = [
            (3, InFrontOfKey, Config::Video(1)),
            (8, BehindKey, Config::Audio(MONO_44K)),
        ];
        let (bytes, keys) = changed_recording(3_000, &changes);
        let export = Export::of(&bytes);
        let positions = [seconds(16_000), seconds(2_000)];
        let request = export.request(&positions);
        let mut located = locate_flv_input(&request).unwrap();
        assert_eq!(located.input.head_names(), ["h1.flv", "h0.flv"]);
        assert_eq!(tags_of(&export.head("h1.flv")), configs(0, MONO_44K));
        let go = Arc::new(AtomicBool::new(false));
        located.scan(&go).unwrap();
        // A read would fail now.
        fs::remove_file(&export.path).unwrap();
        let changed = located.make_heads_again(&request);
        assert_eq!(changed, Ok(BTreeSet::from([keys[8]])));
        assert_eq!(tags_of(&export.head("h1.flv")), configs(1, MONO_44K));
        assert_eq!(tags_of(&export.head("h0.flv")), configs(0, STEREO_48K));
    }

    #[test]
    fn a_scan_finds_the_first_configuration_of_a_kind_that_needs_one() {
        // The first audio configuration comes at 1 s, behind other audio frames. The locate of a
        // slice behind 5 s finds only the video configuration that comes again there.
        let mut builder = FlvBuilder::new(true, true);
        builder.avc_config(0, 0);
        for frame in 0..600u32 {
            let time = frame * 1000 / 30;
            if frame == 30 {
                builder.tag(8, time, &[0xAF, 0, MONO_44K[0], MONO_44K[1]]);
            }
            if frame == 240 {
                builder.avc_config(time, 0);
            }
            builder.video(time, frame % 60 == 0, 0, 3_000);
            builder.audio(time, 80);
        }
        let export = Export::of(&builder.finish());
        let positions = [seconds(9_000)];
        let request = export.request(&positions);
        let mut located = locate_flv_input(&request).unwrap();
        let video = configs(0, MONO_44K)[..1].to_vec();
        assert_eq!(tags_of(&export.head("h0.flv")), video);
        let start = located.input.slices[0].offset;
        // The video configuration in front of the slice is not the one of the start of the file.
        let known = export.reader().configs_at(start);
        assert_eq!(known.len(), 1);
        assert!(known[0].offset > export.reader().head().first_frame_offset);

        let go = Arc::new(AtomicBool::new(false));
        located.scan(&go).unwrap();
        let changed = located.make_heads_again(&request);
        assert_eq!(changed, Ok(BTreeSet::from([start])));
        assert_eq!(tags_of(&export.head("h0.flv")), configs(0, MONO_44K));
    }

    #[test]
    fn a_kind_needs_a_configuration_when_its_codec_has_a_tag_for_it() {
        let video = vec![TagKind::Video];
        let both = vec![TagKind::Video, TagKind::Audio];
        for (picture, sound, kinds) in [
            ("h264", Some("aac"), both.clone()),
            ("av1", Some("opus"), both),
            ("hevc", Some("mp3"), video.clone()),
            ("h264", None, video),
            ("vp6f", Some("aac"), vec![TagKind::Audio]),
            ("flv1", Some("mp3"), vec![]),
        ] {
            let mut probe = flv_probe(Some(1));
            probe.video_codec = picture.to_owned();
            probe.audio.as_mut().unwrap().codec = sound.map(str::to_owned);
            assert_eq!(kinds_with_config_tag(&probe), kinds, "{picture} {sound:?}");
        }
        assert_eq!(kinds_with_config_tag(&flv_probe(None)), [TagKind::Video]);
    }

    #[test]
    fn a_scan_that_finds_a_repeated_configuration_changes_no_head() {
        // The first tag of the slice is the keyframe, and the repeated configuration comes behind
        // it or far in front of it.
        for gop in [3, 8] {
            let again = [(gop, BehindKey, Config::Audio(STEREO_48K))];
            let (bytes, _) = changed_recording(3_000, &again);
            let export = Export::of(&bytes);
            let positions = [seconds(16_000), seconds(2_000)];
            let request = export.request(&positions);
            let mut located = locate_flv_input(&request).unwrap();
            let before = located.input.clone();
            located.scan(&Arc::new(AtomicBool::new(false))).unwrap();
            assert_eq!(located.make_heads_again(&request), Ok(BTreeSet::new()));
            assert_eq!(located.input, before);
        }
    }

    #[test]
    fn a_scan_that_stops_or_passes_a_damaged_part_says_so() {
        let (mut bytes, keys) =
            changed_recording(3_000, &[(3, InFrontOfKey, Config::Audio(MONO_44K))]);
        // The header of the second tag behind the keyframe at 10 s, which no locate reads.
        let audio = keys[5] as usize + 11 + 3_000 + 4;
        assert_eq!(bytes[audio], 8);
        bytes[audio..audio + 11].fill(0xEE);
        let export = Export::of(&bytes);
        let positions = [seconds(16_000), seconds(2_000)];
        let request = export.request(&positions);
        let located = locate_flv_input(&request).unwrap();
        let stopped = located.scan(&Arc::new(AtomicBool::new(true)));
        assert_eq!(stopped, Err(FlvInputFallback::Canceled));
        let go = Arc::new(AtomicBool::new(false));
        assert_eq!(
            located.scan(&go),
            Err(FlvInputFallback::ScanIncomplete(keys[8]))
        );
        let unread = |starts: &[usize]| {
            let starts = starts.iter().map(|&key| keys[key]).collect();
            let kinds = &located.needs_config;
            let scanned = located.source.scan_configs(&starts, kinds, None);
            scanned.unwrap().unread
        };
        // Nothing is damaged in front of the first slice.
        assert_eq!(unread(&[1]), None);
        // The answer names the first start behind the damage.
        assert_eq!(unread(&[1, 7, 8, 9]), Some(keys[7]));
        // The scan recorded the change in front of the damage, and the sidecar has it.
        let reader = reader_of(
            &PreviewWindows::default(),
            &export.directory.path,
            &export.path,
        );
        assert!(reader.has_config_change());
    }

    #[test]
    fn a_scan_opens_no_file_after_a_stop_or_without_an_unread_part() {
        let (bytes, _) = changed_recording(3_000, &[(3, InFrontOfKey, Config::Video(1))]);
        let export = Export::of(&bytes);
        let positions = [seconds(16_000), seconds(2_000)];
        let located = locate_flv_input(&export.request(&positions)).unwrap();
        let scan = |stopped| located.scan(&Arc::new(AtomicBool::new(stopped)));
        // A window of the preview read the change and saved no sidecar yet.
        export.reader().locate(6_000, None).unwrap();
        // An open would fail now.
        let away = export.path.with_extension("away");
        fs::rename(&export.path, &away).unwrap();
        assert_eq!(scan(true), Err(FlvInputFallback::Canceled));
        fs::rename(&away, &export.path).unwrap();
        // The scan that stopped wrote the sidecar.
        let other = PreviewWindows::default();
        let reader = reader_of(&other, &export.directory.path, &export.path);
        assert!(reader.has_config_change());
        fs::rename(&export.path, &away).unwrap();
        assert!(matches!(scan(false), Err(FlvInputFallback::Unreadable(_))));
        fs::rename(&away, &export.path).unwrap();
        assert_eq!(scan(false), Ok(()));
        fs::remove_file(&export.path).unwrap();
        assert_eq!(scan(false), Ok(()));
    }

    #[test]
    fn a_canceled_request_writes_no_heads_again() {
        let (bytes, _) = changed_recording(100, &[]);
        let export = Export::of(&bytes);
        let positions = [seconds(2_000)];
        let request = export.request(&positions);
        let mut located = locate_flv_input(&request).unwrap();
        fs::remove_file(export.work.file_path("h0.flv")).unwrap();
        let canceled = FlvInputRequest {
            cancel: Some(Arc::new(AtomicBool::new(true))),
            ..request
        };
        let result = located.make_heads_again(&canceled);
        assert_eq!(result, Err(FlvInputFallback::Canceled));
        assert_eq!(export.heads(), [] as [String; 0]);
    }

    #[test]
    fn a_head_holds_no_configuration_behind_the_size_of_the_revision() {
        // The pieces were marked against a file that ended behind the keyframe at 10 s. Then the
        // recorder wrote a new configuration, which the head of a complete file would take.
        let (bytes, keys) = changed_recording(100, &[(5, BehindKey, Config::Audio(MONO_44K))]);
        let size = keys[5] as usize + 11 + 100 + 4;
        let export = Export::of(&bytes[..size]);
        let media = crate::commands::media::validate_media(&export.path.to_string_lossy()).unwrap();
        let revision = Revision {
            path: media.path_text.clone(),
            size: media.size,
            mtime: media.mtime,
        };
        growth::remember(&revision, &media.path);
        fs::write(&export.path, &bytes).unwrap();
        let positions = [seconds(2_000), seconds(10_000)];
        let request = FlvInputRequest {
            expected: Some((media.size, media.mtime)),
            ..export.request(&positions)
        };
        let mut located = locate_flv_input(&request).unwrap();
        assert_eq!(located.revision_size(), size as u64);
        assert_eq!(located.input.offsets(), [keys[1], keys[5]]);
        located.scan(&Arc::new(AtomicBool::new(false))).unwrap();
        assert_eq!(located.make_heads_again(&request), Ok(BTreeSet::new()));
        assert_eq!(located.input.head_names(), ["h0.flv"; 2]);
        // The file as it is now has another configuration at that slice.
        let now = FlvInputRequest {
            expected: None,
            ..request
        };
        let input = locate_flv_input(&now).unwrap().input;
        assert_eq!(input.head_names(), ["h0.flv", "h1.flv"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_whose_name_holds_the_concat_separator_keeps_the_input_seek() {
        // The input names the path of the plan, not the canonical path that the reader opens.
        let recording = recording(&RecordingOptions::default());
        let (directory, path) = write_source("live.flv", &recording.bytes);
        let link = directory.path.join("a|b.flv");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert_eq!(
            locate(
                &link,
                &directory.path,
                &flv_probe(Some(1)),
                &[seconds(1_000)]
            ),
            Err(FlvInputFallback::PathHasSeparator)
        );
    }

    #[test]
    fn the_target_of_a_locate_is_the_millisecond_at_or_before_the_position() {
        assert_eq!(target_ms(seconds(3_500)), Some(3_500));
        assert_eq!(
            target_ms(Rational::new(10_001, 3_000).unwrap()),
            Some(3_333)
        );
        assert_eq!(target_ms(Rational::new(-1, 2_000).unwrap()), Some(-1));
    }
}
