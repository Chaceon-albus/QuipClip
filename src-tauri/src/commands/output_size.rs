//! The commands `read_output_size` and `stop_output_size` (ADR 104): the picture size of the file
//! that an export with the resolution of the source writes.
//!
//! The export dialog knows the size at the start of each file. The pictures of the marked parts can
//! have another one, and then the export writes the largest of these (ADR 101). Only the export can
//! tell: it reads the pictures, and its plan has the rule for the size. So [`read_output_size`] runs
//! the preparation of an export up to that plan ([`prepare_plan_with`]) and gives the canvas of the
//! plan. It leaves out all steps that serve the audio, and it has no output path.
//!
//! The dialog opens without this answer, and it shows no failure of the read. So a read gives way to
//! everything else:
//!
//! - One read counts at a time. The next one stops the one before ([`OutputSizeReads`]).
//! - The page stops its read when nothing needs the answer any more ([`stop_output_size`]).
//! - The start of an export stops the read and does not wait for it ([`submit_run`]), and no read
//!   starts while a run holds the export slot ([`begin_read`]).
//! - A page load and the exit stop it too. It writes only into the cache directory of the
//!   application, as a measurement of the loudness does, so the exit does not wait (ADR 017).
//! - It ends after [`READ_LIMIT`].

use super::audio_job::Places;
use super::export::{
    discover_for_export, prepare_on_helper, prepare_plan_with, validate_request_preset,
    watch_flv_read, ExportCommandError, ExportPieceWire, ExportSourceWire, PlanPreparation,
    PlanScope, PreparationLimits,
};
use crate::ffmpeg::export::{
    ExportAudioMode, ExportErrorCode, ExportRegistry, ExportStreams, Submission, WaitingRun,
};
use crate::ffmpeg::preview::PreviewWindows;
use crate::ffmpeg::{self, FfmpegPaths, LocateError};
use crate::project::Resolution;
use crate::settings::Preset;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tauri::{AppHandle, State};

/// How long a read can take, with the reads that the limit of a preparation does not count.
const READ_LIMIT: Duration = Duration::from_secs(60);

/// The request of [`read_output_size`]: the fields of an export request that decide the size.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OutputSizeRequest {
    /// See `ExportRequestWire::sources`.
    pub sources: Vec<ExportSourceWire>,
    /// See `ExportRequestWire::pieces`.
    pub pieces: Vec<ExportPieceWire>,
    /// See `ExportRequestWire::segment_count`.
    pub segment_count: u32,
    /// The selected preset, whole.
    pub preset: Preset,
    /// The number of the request: the time of the page in microseconds since the Unix epoch. Each
    /// later request of a page has a larger one.
    pub sequence: u64,
}

#[derive(Default)]
struct Inner {
    closed: bool,
    /// No read with a smaller number starts.
    floor: u64,
    /// The number and the stop flag of the last read that started. It can have ended.
    last: Option<(u64, Arc<AtomicBool>)>,
}

impl Inner {
    fn stop_last(&self) {
        if let Some((_, stop)) = &self.last {
            stop.store(true, Ordering::SeqCst);
        }
    }
}

/// The reads of the output size, managed by Tauri. Each function only sets flags, so none waits.
#[derive(Default)]
pub struct OutputSizeReads {
    inner: Mutex<Inner>,
}

impl OutputSizeReads {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Start the read `sequence` and stop the one before. The answer is the stop flag of the read, or
    /// `None` when a later request or a stop came first, and after the exit started.
    fn begin(&self, sequence: u64) -> Option<Arc<AtomicBool>> {
        let mut inner = self.lock();
        if inner.closed || sequence < inner.floor {
            return None;
        }
        inner.stop_last();
        let stop = Arc::new(AtomicBool::new(false));
        inner.floor = sequence;
        inner.last = Some((sequence, Arc::clone(&stop)));
        Some(stop)
    }

    /// Stop each read whose number is smaller than `floor`, also one whose request comes later. A page
    /// load gives the time now, because each request of the page before it has a smaller number.
    pub fn stop_below(&self, floor: u64) {
        let mut inner = self.lock();
        inner.floor = inner.floor.max(floor);
        if inner
            .last
            .as_ref()
            .is_some_and(|(number, _)| *number < floor)
        {
            inner.stop_last();
        }
    }

    /// Stop the read that runs, for the start of an export.
    fn stop(&self) {
        self.lock().stop_last();
    }

    /// The exit: stop the read and refuse each later one.
    pub fn close_for_exit(&self) {
        let mut inner = self.lock();
        inner.closed = true;
        inner.stop_last();
    }
}

/// Hand an export to the registry, and then stop the read of the output size.
///
/// This order and the one of [`begin_read`] leave no read beside a run that holds the slot: either
/// the read sees the run, or this function sees the read.
pub(super) fn submit_run(
    registry: &Arc<ExportRegistry>,
    reads: &OutputSizeReads,
    run_id: &str,
    waiting: Box<dyn WaitingRun>,
) -> Submission {
    let submission = registry.submit(run_id, waiting);
    reads.stop();
    submission
}

/// Start the read `sequence`, unless a run holds the export slot. The answer is its stop flag.
fn begin_read(
    reads: &OutputSizeReads,
    registry: &ExportRegistry,
    sequence: u64,
) -> Result<Arc<AtomicBool>, ExportCommandError> {
    reads
        .begin(sequence)
        .filter(|_| registry.active_run_id().is_none())
        .ok_or_else(|| ExportCommandError::new(ExportErrorCode::Canceled))
}

/// The size of the canvas of the export of `request`, or `null` when its plan has no canvas. The
/// pictures of the output then keep the size that the import read from the source.
///
/// # Errors
///
/// The codes of the preparation of an export. `canceled` also stands for a read that did not start or
/// that something stopped, `preparationTimedOut` for one that reached [`READ_LIMIT`], and
/// `ffprobeProcessFailed` for pictures that are not known. The dialog shows none of them.
#[tauri::command]
pub async fn read_output_size(
    app: AppHandle,
    reads: State<'_, Arc<OutputSizeReads>>,
    registry: State<'_, Arc<ExportRegistry>>,
    preview_windows: State<'_, Arc<PreviewWindows>>,
    request: OutputSizeRequest,
) -> Result<Option<Resolution>, ExportCommandError> {
    let stop = begin_read(&reads, &registry, request.sequence)?;
    validate_request_preset(&request.preset)?;
    let places = Places::of(&app);
    let read = SizeRead {
        request,
        app_data_directory: places.app_data.map_err(ExportCommandError::new)?,
        cache_directory: places.cache.map_err(ExportCommandError::new)?,
        preview_windows: preview_windows.inner().clone(),
    };
    tauri::async_runtime::spawn_blocking(move || {
        output_size(read, &stop, READ_LIMIT, discover_for_export)
    })
    .await
    .unwrap_or_else(|error| {
        Err(ExportCommandError::with_detail(
            ExportErrorCode::CommandExecutionFailed,
            error.to_string(),
        ))
    })
}

/// Stop each read whose number is smaller than `sequence`.
#[tauri::command]
pub async fn stop_output_size(
    reads: State<'_, Arc<OutputSizeReads>>,
    sequence: u64,
) -> Result<(), ExportCommandError> {
    reads.stop_below(sequence);
    Ok(())
}

/// What [`output_size`] reads.
struct SizeRead {
    request: OutputSizeRequest,
    app_data_directory: PathBuf,
    cache_directory: PathBuf,
    preview_windows: Arc<PreviewWindows>,
}

/// The work of [`read_output_size`], which ends soon after `stop` and after `limit`.
fn output_size(
    read: SizeRead,
    stop: &AtomicBool,
    limit: Duration,
    discover: impl FnOnce(&Path) -> Result<FfmpegPaths, LocateError> + Send + 'static,
) -> Result<Option<Resolution>, ExportCommandError> {
    let limits = PreparationLimits::PRODUCTION.for_sources(read.request.sources.len());
    let (canvas, late) = watch_flv_read(stop, Some(limit), |stop| {
        prepare_on_helper(
            "output-size",
            stop,
            limits,
            |_| {},
            move |stop, stage| {
                let request = &read.request;
                let prepared = prepare_plan_with(
                    PlanPreparation {
                        scope: PlanScope {
                            sources: &request.sources,
                            pieces: &request.pieces,
                            segment_count: request.segment_count,
                            preset: &request.preset,
                            // The size does not depend on the audio, and a read of it takes long.
                            streams: ExportStreams::VideoOnly,
                            audio_mode: ExportAudioMode::Encode,
                            adjusted_audio_gain_tenths_db: None,
                        },
                        destination: None,
                        reads_pictures: true,
                        copy_audio: None,
                        app_data_directory: &read.app_data_directory,
                        cache_directory: &read.cache_directory,
                        cancel: stop,
                        preview_windows: &read.preview_windows,
                        stage,
                    },
                    discover,
                    ffmpeg::probe_media_until_canceled,
                    ffmpeg::probe_first_audio_packet,
                    ffmpeg::probe_audio_sample_rate_at,
                    ffmpeg::probe_audio_gaps,
                )?;
                // The export goes on after a read that failed, but the next one can end well.
                if stage.has_unknown_pictures() {
                    return Err(ExportCommandError::new(
                        ExportErrorCode::FfprobeProcessFailed,
                    ));
                }
                Ok(prepared.plan.video.and_then(|video| video.canvas))
            },
        )
    });
    if late {
        return Err(ExportCommandError::new(
            ExportErrorCode::PreparationTimedOut,
        ));
    }
    canvas
}

#[cfg(test)]
mod tests;
