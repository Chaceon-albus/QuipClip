//! The copies of the audio that a recognition of speech reads in place of its sources (ADR 112).

use super::preparation_clock::{file_size, PreparationStage, PreparationStageCell};
use super::request::{ExpectedSourceRevisionWire, ResolvedRequest};
use super::source_probes::ProbedSources;
use super::ExportCommandError;
use crate::app_cache::work::WorkDirectory;
use crate::ffmpeg::audio_copy::{self, AudioCopy, CopyFailure, CopyRequest};
use crate::ffmpeg::export::plan::source_path_is_valid;
use crate::ffmpeg::export::{input_seek_seconds, ExportErrorCode, SegmentBoundary};
use crate::ffmpeg::{FfmpegPaths, MediaProbe};
use crate::time::{pts_seconds, Rational};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// Makes the copy of the audio of one source: [`audio_copy::copy_audio`], or a function of a test.
pub(in crate::commands) type AudioCopier<'a> =
    dyn Fn(&CopyRequest<'_>) -> Result<AudioCopy, CopyFailure> + Sync + 'a;

/// A source whose audio the job reads from a copy in its work directory (ADR 112).
#[derive(Debug)]
pub(in crate::commands) struct CopiedSource {
    /// The path in the request.
    pub(in crate::commands) path: String,
    /// See [`ExportSourceWire::expected_revision`].
    ///
    /// [`ExportSourceWire::expected_revision`]: super::request::ExportSourceWire::expected_revision
    pub(in crate::commands) expected_revision: Option<ExpectedSourceRevisionWire>,
    /// The probe of the source itself.
    pub(in crate::commands) probe: MediaProbe,
    /// The copy of its audio.
    pub(in crate::commands) copy: PathBuf,
    /// The absolute index of the audio stream in the copy.
    pub(in crate::commands) copy_stream: u32,
}

/// Copy the audio of each source that allows it into `work` (ADR 112), and put the path and the probe of
/// the copy in the place of those of the source in `probed`. The answer names the copied sources.
///
/// A source without a copy keeps its place in `probed`, and the job reads it as each other job does. So a
/// copy that fails never fails the job, and the reason goes to the log. A cancel ends the job as canceled.
///
/// The clock of `stage` runs during a copy, so the limit of preparation does not count it. The copy has the
/// time of a read of the audio gaps ([`LongReadClock::limit`]), and that time starts again each time the
/// copy gets further.
///
/// The later steps write their files into `work` too. A file of [`WORK_RESERVE_BYTES`] keeps their space while
/// the copies run, so copies that fill the disk do not fail these steps.
///
/// [`LongReadClock::limit`]: super::preparation_clock::LongReadClock::limit
#[allow(clippy::too_many_arguments)]
pub(super) fn copy_audio_of_sources(
    copy: &AudioCopier<'_>,
    executables: &FfmpegPaths,
    resolved: &ResolvedRequest<'_>,
    source_inputs: &[Vec<Vec<SegmentBoundary>>],
    probed: &mut ProbedSources,
    work: &WorkDirectory,
    cancel: &AtomicBool,
    stage: &PreparationStageCell,
) -> Result<Vec<CopiedSource>, ExportCommandError> {
    let canceled = || cancel.load(Ordering::SeqCst);
    let mut copies = Vec::new();
    let mut has_reserve = false;
    for (index, wire) in resolved.sources.iter().enumerate() {
        let (source, probe) = (&probed.paths[index], &probed.probes[index]);
        if !audio_copy::can_copy(probe) || copy_needs_a_seek(probe, &source_inputs[index]) {
            continue;
        }
        // The plan refuses such a path, and it does not see the path of a copied source.
        if !source_path_is_valid(source) {
            continue;
        }
        if canceled() {
            return Err(ExportCommandError::new(ExportErrorCode::Canceled));
        }
        stage.enter_for(PreparationStage::AudioCopy, Some(index));
        if !has_reserve {
            if let Err(error) = work.write(WORK_RESERVE_FILE, &vec![1; WORK_RESERVE_BYTES]) {
                eprintln!(
                    "speech: the work directory has no space for a copy of the audio: {error}"
                );
                break;
            }
            has_reserve = true;
        }
        let size_now = file_size(source);
        let time_limit = stage.long_reads().most();
        let started = Instant::now();
        let running = stage.start_audio_copy(size_now, probe);
        let answer = copy(&CopyRequest {
            ffmpeg: &executables.ffmpeg,
            ffprobe: &executables.ffprobe,
            source,
            probe,
            size: wire.expected_revision.map(|revision| revision.size),
            target: &work.file_path(&format!("audio-{index}")),
            idle_limit: running.limit,
            time_limit,
            started,
            cancel,
            reached: &|reached| running.reached(reached),
        });
        drop(running);
        match answer {
            _ if canceled() => return Err(ExportCommandError::new(ExportErrorCode::Canceled)),
            Err(CopyFailure::Canceled) => {
                return Err(ExportCommandError::new(ExportErrorCode::Canceled))
            }
            Err(CopyFailure::Refused(reason)) => eprintln!(
                "speech: the audio of a source has no copy, so the source is read again: {reason}"
            ),
            Ok(copied) => {
                // The probe of a copy always has the audio that `copy_audio` checked.
                let Some(copy_stream) = copied.probe.audio.as_ref().map(|audio| audio.index) else {
                    continue;
                };
                probed.paths[index].clone_from(&copied.path);
                copies.push(CopiedSource {
                    path: wire.path.clone(),
                    expected_revision: wire.expected_revision,
                    probe: std::mem::replace(&mut probed.probes[index], copied.probe),
                    copy: copied.path,
                    copy_stream,
                });
            }
        }
    }
    // Also after a write that failed, because it can leave a part of the file.
    let _ = std::fs::remove_file(work.file_path(WORK_RESERVE_FILE));
    Ok(copies)
}

/// The file in the work directory that keeps space for the later steps ([`copy_audio_of_sources`]).
const WORK_RESERVE_FILE: &str = "reserve";
/// The size of [`WORK_RESERVE_FILE`]. The filter graphs are much smaller.
const WORK_RESERVE_BYTES: usize = 1024 * 1024;

/// True when the copy of the audio of an FLV would open an input with a seek (ADR 112). FFmpeg reads such a
/// copy up to the seek point and loses each configuration in front of it. The slice of the source itself has
/// a head with the right configuration (ADR 098). `inputs` holds the pieces of each input of the source.
///
/// The copy never starts before its source, so an input that needs no seek in the source needs none there.
fn copy_needs_a_seek(probe: &MediaProbe, inputs: &[Vec<SegmentBoundary>]) -> bool {
    if !probe.format_names.iter().any(|name| name == "flv") {
        return false;
    }
    let container_start = probe.format_start_time.or(Rational::new(0, 1));
    !inputs.iter().flatten().all(|piece| {
        pts_seconds(piece.in_pts, probe.video_time_base)
            .zip(container_start)
            .and_then(|(start, container_start)| input_seek_seconds(start, container_start))
            == Some(None)
    })
}
