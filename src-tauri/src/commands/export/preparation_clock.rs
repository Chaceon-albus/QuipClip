//! The stage of preparation that runs now, and the clock of the long reads, whose time the limit of
//! preparation does not count (ADR 050, ADR 096, ADR 098, ADR 112).
//!
//! The steps of preparation write both on the helper thread, and `watchdog` reads them.

use crate::ffmpeg::audio_copy::Reached;
use crate::ffmpeg::{self, AudioCheck, AudioCheckProgress, AudioReadStep, MediaProbe};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// The size of `path` in bytes, or `None` when the file system does not give it.
pub(super) fn file_size(path: &Path) -> Option<u64> {
    std::fs::metadata(path).ok().map(|metadata| metadata.len())
}

/// The steps of [`prepare_export_with`], as the report of a timeout names them.
///
/// The list is short on purpose. It names the step that waits, not each call inside it.
///
/// [`prepare_export_with`]: super::prepare_export_with
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(in crate::commands) enum PreparationStage {
    /// The discovery of ffmpeg and ffprobe, with the read of the settings file.
    Discovery = 0,
    /// The read of the revision of the source ([`check_source_revision`]).
    ///
    /// [`check_source_revision`]: super::source_probes::check_source_revision
    RevisionCheck = 1,
    /// The re-probe of the source, with the correction of an FLV file that follows it.
    ReProbe = 2,
    /// The reads of the audio: the first packet and the sample rate before the FLV input of any
    /// source (`correct_audio_probe`), and the audio gaps after the FLV input of every source
    /// ([`read_audio_gaps`]).
    ///
    /// [`read_audio_gaps`]: super::gap_reads::read_audio_gaps
    AudioReads = 3,
    /// The FLV input: the locate of the slices, the write of the heads, the checks of the slices,
    /// and the scan between the checks ([`flv_input_for`]).
    ///
    /// [`flv_input_for`]: super::flv_source::flv_input_for
    FlvInput = 4,
    /// The plan and its preflight checks of the paths ([`build_plan`]).
    ///
    /// [`build_plan`]: crate::ffmpeg::export::build_plan
    Plan = 5,
    /// The reservation of the temporary output ([`PendingOutput::reserve`]).
    ///
    /// [`PendingOutput::reserve`]: crate::ffmpeg::export::PendingOutput::reserve
    Reservation = 6,
    /// The graphs and the argument lists.
    Arguments = 7,
    /// The sweep of the work directories that earlier exports left, and the creation of the
    /// work directory of this export (ADR 055).
    WorkDirectory = 8,
    /// The option probe of ADR 055, which finds how `ffmpeg` reads a graph file
    /// ([`probe_graph_file_option`]), the graphs in front of the audio inputs with their probe
    /// ([`settle_front_graphs`]), and the probe of ADR 102 ([`settle_kept_silence`],
    /// [`settle_new_graphs`]).
    ///
    /// [`probe_graph_file_option`]: crate::ffmpeg::export::graph_file::probe_graph_file_option
    /// [`settle_front_graphs`]: super::graph_support::settle_front_graphs
    /// [`settle_kept_silence`]: super::graph_support::settle_kept_silence
    /// [`settle_new_graphs`]: super::graph_support::settle_new_graphs
    GraphFile = 9,
    /// The read of the pictures of an export with video ([`read_pictures`], ADR 101), and the one of
    /// [`settle_new_graphs`].
    ///
    /// [`read_pictures`]: super::pictures::read_pictures
    /// [`settle_new_graphs`]: super::graph_support::settle_new_graphs
    PictureReads = 10,
    /// The copy of the audio of a source for a recognition of speech ([`copy_audio_of_sources`]).
    ///
    /// [`copy_audio_of_sources`]: super::audio_copies::copy_audio_of_sources
    AudioCopy = 11,
}

impl PreparationStage {
    /// Every stage, in the order of its number.
    pub(super) const ALL: [Self; 12] = [
        Self::Discovery,
        Self::RevisionCheck,
        Self::ReProbe,
        Self::AudioReads,
        Self::FlvInput,
        Self::Plan,
        Self::Reservation,
        Self::Arguments,
        Self::WorkDirectory,
        Self::GraphFile,
        Self::PictureReads,
        Self::AudioCopy,
    ];

    /// The name of the stage in the detail of `preparationTimedOut`. It is a diagnostic for a
    /// bug report (ADR 011), and the interface does not translate it.
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Discovery => "discovery",
            Self::RevisionCheck => "revisionCheck",
            Self::ReProbe => "reProbe",
            Self::AudioReads => "audioReads",
            Self::FlvInput => "flvInput",
            Self::Plan => "plan",
            Self::Reservation => "reservation",
            Self::Arguments => "arguments",
            Self::WorkDirectory => "workDirectory",
            Self::GraphFile => "graphFile",
            Self::PictureReads => "pictureReads",
            Self::AudioCopy => "audioCopy",
        }
    }
}

/// The bytes of a file for which a long read ([`LongRead`]) has one second more than
/// [`crate::ffmpeg::probe::PROBE_TIMEOUT`].
///
/// A network of 100 Mbit/s carries about 12 MB in a second, so the read has the time to carry the
/// file once (ADR 096).
const LONG_READ_BYTES_PER_SECOND: u64 = 10_000_000;

/// The most time above [`crate::ffmpeg::probe::PROBE_TIMEOUT`] that all long reads of one
/// preparation ([`LongRead`]) can take together.
///
/// With it, a preparation of the most sources ends after less than 21 hours: each source adds
/// [`PREPARATION_TIMEOUT`], and the first 30 s of its read of the audio gaps, of its scan (ADR 098),
/// of its read of the pictures (ADR 101) and of the three reads of ADR 102. A recognition of speech has
/// the copy of the audio (ADR 112) and no read of the pictures. Another QuipClip process removes a work
/// directory after 24 hours ([`remove_stale_work_directories`]).
///
/// [`PREPARATION_TIMEOUT`]: super::PREPARATION_TIMEOUT
/// [`remove_stale_work_directories`]: crate::app_cache::work::remove_stale_work_directories
pub(super) const LONG_READ_EXTRA_TIME: Duration = Duration::from_secs(12 * 60 * 60);

/// A read of preparation that can read a whole file, so its limit grows with the size of the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LongRead {
    /// A read of the audio gaps ([`read_audio_gaps`], ADR 096).
    ///
    /// [`read_audio_gaps`]: super::gap_reads::read_audio_gaps
    AudioGaps,
    /// A scan of an FLV source for its configurations ([`scan_flv_heads`], ADR 098).
    ///
    /// [`scan_flv_heads`]: super::flv_source::scan_flv_heads
    FlvScan,
    /// A read of the pictures ([`read_pictures`], ADR 101, and [`settle_new_graphs`], ADR 102).
    ///
    /// [`read_pictures`]: super::pictures::read_pictures
    /// [`settle_new_graphs`]: super::graph_support::settle_new_graphs
    Pictures,
    /// A copy of the audio ([`copy_audio_of_sources`], ADR 112).
    ///
    /// [`copy_audio_of_sources`]: super::audio_copies::copy_audio_of_sources
    AudioCopy,
}

/// The time of the long reads of one preparation ([`LongRead`]): what each read can take, and what
/// the reads took, which the limit of preparation does not count (ADR 096, ADR 098, ADR 101).
///
/// A read counts for at most its own limit. A call that blocks past that limit runs into the limit
/// of preparation, as a call of each other step does.
#[derive(Debug, Default)]
pub(super) struct LongReadClock {
    /// The time of the reads of the audio gaps that ended.
    pub(super) gap_reads: Duration,
    /// The time of the scans that ended.
    pub(super) scans: Duration,
    /// The time of the reads of the pictures that ended.
    pub(super) picture_reads: Duration,
    /// The time of the copies of the audio that ended.
    pub(super) copies: Duration,
    /// What the long reads that ended took of [`LONG_READ_EXTRA_TIME`].
    pub(super) extra: Duration,
    /// The kind, the start and the limit of the read that runs.
    pub(super) running: Option<(LongRead, Instant, Duration)>,
}

impl LongReadClock {
    /// The limit of the next long read, of a file with `size` bytes. A read of a file whose size is
    /// not known has no more than [`crate::ffmpeg::probe::PROBE_TIMEOUT`].
    pub(super) fn limit(&self, size: Option<u64>) -> Duration {
        self.limit_of_a_decode(size, Duration::ZERO)
    }

    /// The limit of the next long read when it also decodes pictures that play for `played`
    /// ([`settle_new_graphs`], ADR 102).
    ///
    /// [`settle_new_graphs`]: super::graph_support::settle_new_graphs
    pub(super) fn limit_of_a_decode(&self, size: Option<u64>, played: Duration) -> Duration {
        let seconds = size.unwrap_or(0).div_ceil(LONG_READ_BYTES_PER_SECOND);
        let left = LONG_READ_EXTRA_TIME.saturating_sub(self.extra);
        ffmpeg::PROBE_TIMEOUT
            + Duration::from_secs(seconds)
                .saturating_add(played)
                .min(left)
    }

    /// The time of all long reads up to `now`.
    pub(super) fn time(&self, now: Instant) -> Duration {
        self.gap_reads + self.scans + self.picture_reads + self.copies + self.running_time(now)
    }

    /// The time of the reads that report progress up to `now`: the copies of the audio and the reads of
    /// the audio gaps.
    pub(super) fn reported_read_time(&self, now: Instant) -> Duration {
        let ended = self.copies + self.gap_reads;
        match self.running {
            Some((LongRead::AudioCopy | LongRead::AudioGaps, ..)) => ended + self.running_time(now),
            _ => ended,
        }
    }

    /// The most time of the next long read, whatever it reads.
    pub(super) fn most(&self) -> Duration {
        ffmpeg::PROBE_TIMEOUT + LONG_READ_EXTRA_TIME.saturating_sub(self.extra)
    }

    /// The copy that runs got further at `now`, so it has `idle_limit` more from here. All long reads
    /// together stay within [`LONG_READ_EXTRA_TIME`].
    pub(super) fn extend(&mut self, now: Instant, idle_limit: Duration) {
        let most = self.most();
        if let Some((_, start, limit)) = &mut self.running {
            *limit = (now.saturating_duration_since(*start) + idle_limit).min(most);
        }
    }

    fn running_time(&self, now: Instant) -> Duration {
        self.running.map_or(Duration::ZERO, |(_, start, limit)| {
            now.saturating_duration_since(start).min(limit)
        })
    }

    /// The read that runs ends at `now`.
    pub(super) fn end(&mut self, now: Instant) {
        let time = self.running_time(now);
        match self.running.take() {
            Some((LongRead::AudioGaps, ..)) => self.gap_reads += time,
            Some((LongRead::FlvScan, ..)) => self.scans += time,
            Some((LongRead::Pictures, ..)) => self.picture_reads += time,
            Some((LongRead::AudioCopy, ..)) => self.copies += time,
            None => {}
        }
        self.extra += time.saturating_sub(ffmpeg::PROBE_TIMEOUT);
    }
}

/// A long read that runs, from [`PreparationStageCell::start_gap_read`],
/// [`PreparationStageCell::start_flv_scan`], [`PreparationStageCell::start_picture_read`] or
/// [`PreparationStageCell::start_audio_copy`] to its drop.
pub(super) struct RunningLongRead<'a> {
    stage: &'a PreparationStageCell,
    pub(super) limit: Duration,
}

impl RunningLongRead<'_> {
    /// Record how far the copy of the audio came. Each call gives the copy its limit again.
    pub(super) fn reached(&self, reached: Reached) {
        self.stage.long_reads().extend(Instant::now(), self.limit);
        if let Some(copy) = self.stage.copy().as_mut() {
            copy.reach(reached);
        }
    }
}

impl Drop for RunningLongRead<'_> {
    fn drop(&mut self) {
        self.stage.long_reads().end(Instant::now());
    }
}

/// The progress of the copy of the audio of a source, in microseconds of its length (ADR 112).
#[derive(Debug, Clone, Copy)]
pub(super) struct CopyProgress {
    /// Above 0.
    pub(super) total_us: u64,
    pub(super) read_us: u64,
    /// The start of the container of the source.
    start_us: u64,
    /// The time that the times of FFmpeg count from: [`Self::start_us`] or 0.
    origin_us: Option<u64>,
}

impl CopyProgress {
    /// The start of a copy of the audio of `probe`, or `None` when the length of the video is not known.
    pub(super) fn new(probe: &MediaProbe) -> Option<Self> {
        let microseconds = |seconds: f64| (seconds * 1_000_000.0) as u64;
        let total_us = microseconds(probe.approximate_duration_seconds?);
        (total_us > 0).then(|| Self {
            total_us,
            read_us: 0,
            start_us: probe
                .format_start_time
                .map_or(0, |start| microseconds(start.to_f64())),
            origin_us: None,
        })
    }

    /// The value never gets smaller, and it stays below the total up to the end of the copy.
    pub(super) fn reach(&mut self, reached: Reached) {
        let read_us = match reached {
            Reached::Bytes(part) => (self.total_us as f64 * part) as u64,
            // FFmpeg reports 0 before the first packet.
            Reached::Time(0) => 0,
            // Some versions of FFmpeg count from the start of the audio, and the others from 0. A first time
            // in front of the start is one that counts from it. A wrong guess is off by the start at most.
            Reached::Time(time) => {
                let start = if time < self.start_us {
                    0
                } else {
                    self.start_us
                };
                time.saturating_sub(*self.origin_us.get_or_insert(start))
            }
        };
        self.read_us = self.read_us.max(read_us.min(self.total_us - 1));
    }
}

/// The stage of preparation that runs now, the source it runs for, and the clock of the long reads
/// ([`LongRead`]), shared by the helper thread that sets them and the export thread that reads
/// them.
///
/// The stage and the source live in one atomic word, so a read never pairs the stage of one source
/// with the number of another: the low 8 bits hold the stage, and the bits above them one more than
/// the index of the source whose steps run, in the order of the first piece of each source, or 0
/// outside the steps of a source.
///
/// The clock lives behind a lock, so the export thread sees the start of a read together with its
/// limit, and it counts a read that ends in that moment once.
///
/// The check of the audio is there from the moment in which the ranges of all sources are known. The
/// reads store how far they came in it, and the export thread sends that (ADR 097).
#[derive(Debug, Default)]
pub(in crate::commands) struct PreparationStageCell {
    stage: AtomicUsize,
    long_reads: Mutex<LongReadClock>,
    check: OnceLock<Arc<AudioCheck>>,
    /// The copy of the audio that runs or that ran last.
    copy: Mutex<Option<CopyProgress>>,
    /// See [`Self::has_unknown_pictures`].
    unknown_pictures: AtomicBool,
    /// How many calls of [`Self::check_progress`] read their value. A test waits for the next ones.
    #[cfg(test)]
    pub(super) looks: AtomicUsize,
}

/// The bits of [`PreparationStageCell`] that hold the stage.
const STAGE_BITS: u32 = 8;

impl PreparationStageCell {
    /// Record that `stage` starts now, for the source whose steps run already, if any.
    pub(in crate::commands) fn enter(&self, stage: PreparationStage) {
        let stage = stage as usize;
        // Keep the source bits, and replace the stage bits, in one exchange.
        let mut word = self.stage.load(Ordering::SeqCst);
        loop {
            let next = (word >> STAGE_BITS << STAGE_BITS) | stage;
            match self
                .stage
                .compare_exchange(word, next, Ordering::SeqCst, Ordering::SeqCst)
            {
                Ok(_) => return,
                Err(current) => word = current,
            }
        }
    }

    /// Record, in one store, that `stage` starts now for the source `index`, or, with `None`,
    /// outside the steps of a source.
    pub(super) fn enter_for(&self, stage: PreparationStage, index: Option<usize>) {
        let source = index.map_or(0, |index| index.saturating_add(1));
        self.stage
            .store((source << STAGE_BITS) | stage as usize, Ordering::SeqCst);
    }

    /// The stage that runs now, and the source it runs for, read together.
    pub(super) fn read(&self) -> (PreparationStage, Option<usize>) {
        let word = self.stage.load(Ordering::SeqCst);
        let stage = PreparationStage::ALL
            .get(word & ((1 << STAGE_BITS) - 1))
            .copied()
            .unwrap_or(PreparationStage::Discovery);
        (stage, (word >> STAGE_BITS).checked_sub(1))
    }

    /// The detail of `preparationTimedOut`: the stage, and the source when a step of a source runs,
    /// counted from 1 in the order of the first piece of each source (ADR 053). It is a diagnostic
    /// for a bug report (ADR 011).
    pub(super) fn detail(&self) -> String {
        let (stage, source) = self.read();
        let stage = stage.name();
        match source {
            Some(index) => format!("preparation stage: {stage}, source {}", index + 1),
            None => format!("preparation stage: {stage}"),
        }
    }

    pub(super) fn long_reads(&self) -> MutexGuard<'_, LongReadClock> {
        self.long_reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The limit of the next long read, of a file with `size` bytes.
    pub(super) fn long_read_limit(&self, size: Option<u64>) -> Duration {
        self.long_reads().limit(size)
    }

    /// Record that a read of the audio gaps with `limit` starts now. It ends when the answer drops.
    pub(super) fn start_gap_read(&self, limit: Duration) -> RunningLongRead<'_> {
        self.start_long_read(LongRead::AudioGaps, limit)
    }

    /// Record that a scan of an FLV source with `limit` starts now. It ends when the answer drops.
    pub(super) fn start_flv_scan(&self, limit: Duration) -> RunningLongRead<'_> {
        self.start_long_read(LongRead::FlvScan, limit)
    }

    /// Record that a read of the pictures with `limit` starts now. It ends when the answer drops.
    pub(super) fn start_picture_read(&self, limit: Duration) -> RunningLongRead<'_> {
        self.start_long_read(LongRead::Pictures, limit)
    }

    /// Record that a copy of the audio of the source with `probe` and `size` bytes starts now. It ends
    /// when the answer drops.
    pub(super) fn start_audio_copy(
        &self,
        size: Option<u64>,
        probe: &MediaProbe,
    ) -> RunningLongRead<'_> {
        *self.copy() = CopyProgress::new(probe);
        self.start_long_read(LongRead::AudioCopy, self.long_read_limit(size))
    }

    fn copy(&self) -> MutexGuard<'_, Option<CopyProgress>> {
        self.copy.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn start_long_read(&self, read: LongRead, limit: Duration) -> RunningLongRead<'_> {
        self.long_reads().running = Some((read, Instant::now(), limit));
        RunningLongRead { stage: self, limit }
    }

    /// The time that the copies of the audio and the reads of the audio gaps took up to now, without the
    /// other long reads. The first report waits for it (ADR 097).
    pub(super) fn reported_read_time(&self) -> Duration {
        self.long_reads().reported_read_time(Instant::now())
    }

    /// The time that all long reads took up to now, which the limit of preparation does not count.
    pub(in crate::commands) fn long_read_time(&self) -> Duration {
        self.long_reads().time(Instant::now())
    }

    /// Record that the picture sizes of a source are not known.
    pub(super) fn record_unknown_pictures(&self) {
        self.unknown_pictures.store(true, Ordering::SeqCst);
    }

    /// True when a read of the pictures failed, or when an FLV had no slices to read. The export then
    /// runs as for a source without a change, but its plan is no proof of that (ADR 104).
    pub(in crate::commands) fn has_unknown_pictures(&self) -> bool {
        self.unknown_pictures.load(Ordering::SeqCst)
    }

    /// Record the check of the audio of this preparation, before the first read of the audio gaps.
    /// A preparation has one check, so a second call changes nothing.
    pub(super) fn start_check(&self, check: Arc<AudioCheck>) {
        let set = self.check.set(check);
        debug_assert!(set.is_ok(), "a preparation has one check of the audio");
    }

    /// How much of the audio the reads of the audio gaps read. Before the ranges are known, this is how
    /// far the copy of the audio came (ADR 112), or `None` without a copy. It is also `None` for a
    /// preparation that reads no audio for its gaps.
    pub(super) fn check_progress(&self) -> Option<AudioCheckProgress> {
        let progress = match self.check.get() {
            Some(check) => check.progress(),
            None => self.copy().map(|copy| AudioCheckProgress {
                step: AudioReadStep::Copy,
                read_us: copy.read_us,
                total_us: copy.total_us,
            }),
        };
        // Behind the read of the value, so a look that counts has its value.
        #[cfg(test)]
        self.looks.fetch_add(1, Ordering::SeqCst);
        progress
    }

    /// The stage that runs now. A cell that no step set yet reads as [`PreparationStage::Discovery`].
    #[cfg(test)]
    pub(super) fn current(&self) -> PreparationStage {
        self.read().0
    }
}
