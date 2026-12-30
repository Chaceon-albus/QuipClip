//! The steps of preparation up to the plan, in their order.
//!
//! An export, a measurement of its loudness (ADR 061), a recognition of speech (ADR 085) and a read
//! of the output size (ADR 104) share [`prepare_plan_with`]. The timing of the pieces alone needs
//! only the steps of [`prepare_timing_with`] (ADR 091).

use super::audio_copies::{copy_audio_of_sources, AudioCopier, CopiedSource};
use super::flv_source::{flv_input_for, FlvPlace};
use super::gap_reads::{gap_ranges, read_audio_gaps, GapRanges, GapReadRequest};
use super::graph_support::inputs_across_colors;
use super::pictures::{read_pictures, PictureReadRequest};
use super::preparation_clock::{file_size, PreparationStage, PreparationStageCell};
use super::request::{resolve_request, PlanScope, ResolvedRequest};
use super::source_probes::probe_sources;
use super::ExportCommandError;
use crate::app_cache;
use crate::app_cache::work::{remove_stale_work_directories, WorkDirectory, EXPORT_WORK_DIRECTORY};
use crate::ffmpeg::export::flv_input::{FlvInput, LocatedFlvInput};
use crate::ffmpeg::export::front_graph::format_changes_in_inputs;
use crate::ffmpeg::export::{
    assign_inputs, build_plan, inspect_path, new_graph, ExportAudioMode, ExportErrorCode,
    ExportPlan, InputAssignment, PlanRequest, PlanSource, SegmentBoundary,
};
use crate::ffmpeg::pictures::Pictures;
use crate::ffmpeg::preview::PreviewWindows;
use crate::ffmpeg::{
    AudioCheck, AudioFrames, AudioGapRead, FfmpegPaths, FirstAudioPacket, LocateError, MediaProbe,
    ProbeError,
};
use crate::time::Rational;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// The plain data [`prepare_plan_with`] needs, grouped for the reason of [`PrepareRequest`]. The
/// fields after [`Self::destination`] mean what the fields of [`PrepareRequest`] with the same
/// names mean.
///
/// [`PrepareRequest`]: super::PrepareRequest
#[derive(Clone, Copy)]
pub(in crate::commands) struct PlanPreparation<'a> {
    /// The fields of the request that decide the plan.
    pub(in crate::commands) scope: PlanScope<'a>,
    /// The output path of an export, which the plan checks (checks 7 to 11 of [`build_plan`]).
    /// `None` for a request that writes no file, such as the measurement of ADR 061. The plan
    /// then skips those checks.
    pub(in crate::commands) destination: Option<&'a Path>,
    /// True when the plan of a request with video needs the sizes of the pictures ([`read_pictures`],
    /// ADR 101): for an export, and for the read of its output size (ADR 104). A measurement of the
    /// loudness and a recognition write no picture, so they do not wait for that read.
    pub(in crate::commands) reads_pictures: bool,
    /// Copies the audio of each source that allows it into the work directory, for a recognition of
    /// speech (ADR 112). `None` for each other job, which reads the sources themselves.
    pub(in crate::commands) copy_audio: Option<&'a AudioCopier<'a>>,
    pub(in crate::commands) app_data_directory: &'a Path,
    pub(in crate::commands) cache_directory: &'a Path,
    pub(in crate::commands) cancel: &'a AtomicBool,
    pub(in crate::commands) preview_windows: &'a PreviewWindows,
    pub(in crate::commands) stage: &'a PreparationStageCell,
}

/// What [`prepare_plan_with`] gives: the plan and what each later step of preparation reads.
#[derive(Debug)]
pub(in crate::commands) struct PreparedPlan {
    /// The plan, with the FLV input of each source attached.
    pub(in crate::commands) plan: ExportPlan,
    /// The one assignment of the inputs (obligation 3 of [`super`]), which the graphs and the
    /// commands must read.
    pub(in crate::commands) inputs: InputAssignment,
    /// Whether the audio of the command that filters it is wrong without the graphs in front of its
    /// inputs ([`format_changes_in_inputs`]). [`settle_front_graphs`] reads it.
    ///
    /// [`settle_front_graphs`]: super::graph_support::settle_front_graphs
    pub(in crate::commands) format_changes: bool,
    /// The inputs, by their number, with a piece across a change of the colors
    /// ([`inputs_across_colors`]). [`settle_changed_colors`] reads it.
    ///
    /// [`settle_changed_colors`]: super::graph_support::settle_changed_colors
    pub(super) across_colors: BTreeSet<usize>,
    /// The probe of each source. [`settle_new_graphs`] and [`settle_changed_colors`] read it.
    ///
    /// [`settle_changed_colors`]: super::graph_support::settle_changed_colors
    /// [`settle_new_graphs`]: super::graph_support::settle_new_graphs
    pub(super) probes: Vec<MediaProbe>,
    /// The located `ffmpeg` and `ffprobe`.
    pub(in crate::commands) executables: FfmpegPaths,
    /// The sources whose audio the plan reads from a copy in [`Self::work`].
    pub(in crate::commands) copies: Vec<CopiedSource>,
    /// The work directory (ADR 055). It holds the FLV heads of the plan and the copies of the audio,
    /// and it removes itself when it drops.
    pub(in crate::commands) work: WorkDirectory,
}

/// Do the steps of preparation that an export and a measurement of its audio share (ADR 061), in
/// ADR 016's order:
///
/// 1. The check of the request ([`resolve_request`]), the discovery of ffmpeg, and the work
///    directory.
/// 2. A first pass over the sources, in the order of their first piece: the revision check, the
///    re-probe, and the two reads of `correct_audio_probe`.
/// 3. The assignment of the inputs ([`assign_inputs`]), which needs the time base of each source
///    from its re-probe. For a recognition of speech, the copy of the audio of each source follows
///    ([`copy_audio_of_sources`], ADR 112), and the later steps read the copy.
/// 4. A second pass over the sources: the FLV input of each source ([`flv_input_for`]).
/// 5. The ranges that the read of the audio gaps of each source reads ([`gap_ranges`]), which need
///    to know which source has an FLV input. They give `stage` the total of the check of the audio
///    (ADR 097).
/// 6. A third pass over the sources: the read of [`read_audio_gaps`], which reads an FLV source
///    through the slices of its FLV input.
/// 7. For an export that writes video and for a read of its size, a fourth pass over the sources: the
///    read of [`read_pictures`] (ADR 101, ADR 104).
/// 8. The plan, and the FLV input of each source attached to it.
///
/// [`prepare_export_with`] runs this function with the destination of its request. A request with
/// no destination ([`PlanPreparation::destination`]) gets a plan that skipped the checks of the
/// output path. These steps write nothing into the folder of the user. They write only into the
/// cache directory of the application: the work directory (ADR 055), which removes itself when
/// [`PreparedPlan::work`] drops, and, for an FLV source, the keyframe cache that the preview and
/// every export share (ADR 057).
///
/// The five injected functions reach outside the process: executable discovery, the ffprobe
/// re-probe, the two reads of `correct_audio_probe`, and the read of [`read_audio_gaps`]. The FLV
/// input and [`read_pictures`] run the executables of that discovery themselves.
///
/// ADR 014's "Other rules" requires that re-probe -- the
/// renderer reads the container start time and the selected stream indices from a fresh probe,
/// never from stale project metadata.
///
/// `cancel` is the stop flag of preparation, read between the steps. The re-probe and the reads
/// of the audio stop on the flag. Reading the flag between the steps does not shorten an
/// in-process step that has already started, such as a stat on a share that stopped answering,
/// but it stops the caller from working through every remaining step after the answer is no
/// longer wanted.
///
/// A step in the file system has no time bound here. The caller bounds it. For an export,
/// the run already holds the export slot, and [`run_export_job_with`] runs the preparation on a
/// helper thread and watches it from the export thread: a cancel of the run, or
/// [`PREPARATION_TIMEOUT`], ends the run even while a step is blocked. `stage` tells that watchdog
/// which step runs ([`PreparationStage`]). A measurement has a slot of its own (ADR 061), and its
/// caller must bound these steps in the same way.
///
/// The start of each piece needs only the plan. So [`prepare_timing_with`] gives it with three of the
/// functions that run here: [`resolve_and_discover`], [`probe_sources`] and [`plan_request`].
///
/// [`PREPARATION_TIMEOUT`]: super::PREPARATION_TIMEOUT
/// [`prepare_export_with`]: super::prepare_export_with
/// [`run_export_job_with`]: super::run_export_job_with
pub(in crate::commands) fn prepare_plan_with<Discover, Probe, FirstPacket, RateAt, Gaps>(
    preparation: PlanPreparation<'_>,
    discover: Discover,
    probe: Probe,
    first_audio_packet: FirstPacket,
    audio_sample_rate_at: RateAt,
    mut audio_gaps: Gaps,
) -> Result<PreparedPlan, ExportCommandError>
where
    Discover: FnOnce(&Path) -> Result<FfmpegPaths, LocateError>,
    Probe: FnMut(&Path, &Path, &AtomicBool) -> Result<MediaProbe, ProbeError>,
    FirstPacket:
        FnMut(&Path, &Path, u32, &AtomicBool) -> Result<Option<FirstAudioPacket>, ProbeError>,
    RateAt: FnMut(&Path, &Path, u64, u32, &AtomicBool) -> Result<Option<u32>, ProbeError>,
    Gaps: FnMut(&Path, &Path, &AudioGapRead<'_>, &AtomicBool) -> Result<AudioFrames, ProbeError>,
{
    let PlanPreparation {
        scope,
        destination,
        reads_pictures,
        copy_audio,
        app_data_directory,
        cache_directory,
        cancel,
        preview_windows,
        stage,
    } = preparation;
    // Read the same way `ExportSlot::is_canceled` reads it, so the ordering pairs with
    // `ExportRegistry::cancel`'s store.
    let canceled = || cancel.load(std::sync::atomic::Ordering::SeqCst);

    let (resolved, executables) =
        resolve_and_discover(scope, app_data_directory, cancel, stage, discover)?;

    // ADR 055: the work directory, before the first source, whose FLV heads it receives. The
    // sweep first removes what earlier exports left. The guard removes the directory when it
    // drops, so a `?` below, a panic, and an abandoned preparation all remove it.
    stage.enter(PreparationStage::WorkDirectory);
    let work_parent = app_cache::work_directory(cache_directory);
    remove_stale_work_directories(&work_parent, EXPORT_WORK_DIRECTORY);
    let work = WorkDirectory::create(&work_parent, EXPORT_WORK_DIRECTORY).map_err(|error| {
        ExportCommandError::with_detail(
            ExportErrorCode::WorkDirectoryUnavailable,
            error.to_string(),
        )
    })?;

    // The bounded steps run once for each source, in the order of its first piece (ADR 053), in
    // four passes. The first pass checks the revision, re-probes, and corrects the audio of each
    // source. The inputs of the export come next: they need the time base of each source from its
    // re-probe, and the second and the third pass need them. The second one locates the FLV input
    // of each source, with one slice for each input. The third one reads the gaps and the formats
    // of the audio of each source, near its inputs (ADR 055, ADR 098). The fourth one reads where
    // the picture format of each source changes (ADR 101). `run_export_job` multiplies
    // the time limit of preparation by the number of sources (ADR 050).
    let mut probed = probe_sources(
        scope,
        &resolved,
        &executables.ffprobe,
        cancel,
        stage,
        probe,
        first_audio_packet,
        audio_sample_rate_at,
    )?;

    // ADR 055: the inputs of every process, from the pieces and the time base of each source. The
    // request passed the count of runs (`resolve_request`), so this does not refuse it. The graphs,
    // the commands and the FLV step below all read this one assignment.
    let time_bases: Vec<Rational> = probed
        .probes
        .iter()
        .map(|probe| probe.video_time_base)
        .collect();
    let inputs = assign_inputs(&resolved.pieces, &time_bases).map_err(ExportCommandError::new)?;

    let source_inputs: Vec<Vec<Vec<SegmentBoundary>>> = (0..resolved.sources.len())
        .map(|index| pieces_of_inputs(&inputs, &resolved.pieces, index))
        .collect();

    // ADR 112: from here on, the path and the probe of a copied source are those of its copy.
    let copies = match copy_audio {
        Some(copy) => copy_audio_of_sources(
            copy,
            &executables,
            &resolved,
            &source_inputs,
            &mut probed,
            &work,
            cancel,
            stage,
        )?,
        None => Vec::new(),
    };
    let is_copied = |source: &Path| copies.iter().any(|copied| copied.copy == source);

    let writes_pictures = reads_pictures && scope.streams.writes_video();
    // The first read that needs the answer asks for it, and all later ones take it.
    let answer = std::cell::OnceCell::new();
    let crops_on_the_left =
        || *answer.get_or_init(|| new_graph::crops_on_the_left(&executables.ffmpeg, cancel));

    // The second pass.
    let mut flv_inputs: Vec<Option<LocatedFlvInput>> = Vec::with_capacity(resolved.sources.len());
    // ADR 098: the earliest slice of each source has the index of the source as the number of its
    // head. The other heads of the export take the numbers behind those.
    let mut next_head = resolved.sources.len();
    for (index, (source, source_probe)) in probed.paths.iter().zip(&probed.probes).enumerate() {
        // After the reads of the first pass or the FLV input of the source before, which can each
        // spend tens of seconds.
        if canceled() {
            return Err(ExportCommandError::new(ExportErrorCode::Canceled));
        }
        // The copy of an FLV holds no keyframe, and none of its inputs needs a seek (ADR 112).
        if is_copied(source) {
            flv_inputs.push(None);
            continue;
        }
        // ADR 046: an FLV source opens each input as a head and a slice from a keyframe, so the
        // reads of the export, the read of the audio gaps included, do not read it from its start.
        // The heads go into the work directory. The one of the earliest slice is `h<index>.flv`,
        // where `index` is the index of the source in the order of its first piece, which is its
        // index in the plan (ADR 055).
        stage.enter_for(PreparationStage::FlvInput, Some(index));
        let flv_input = flv_input_for(
            &executables.ffprobe,
            source,
            source_probe,
            &source_inputs[index],
            scope.streams,
            FlvPlace {
                cache_directory,
                work_directory: &work,
                source_index: index,
                next_head,
                expected: resolved.sources[index]
                    .expected_revision
                    .map(|revision| (revision.size, revision.mtime)),
                // A video export takes a changed file as it is now, as before (ADR 058).
                strict_revision: false,
                scan_clock: Some(stage),
                fits_pictures: writes_pictures,
                proves_heads: false,
                crops_on_the_left: &crops_on_the_left,
            },
            preview_windows,
            cancel,
        )?;
        next_head += flv_input
            .as_ref()
            .map_or(0, |flv| flv.input.further_heads());
        flv_inputs.push(flv_input);
    }

    // ADR 097: the ranges of all sources, before the first read. The total of the check of the
    // audio comes from the ranges that the reads get, and it does not change after this.
    let gap_ranges: Vec<Option<GapRanges>> = probed
        .probes
        .iter()
        .zip(&source_inputs)
        .zip(&flv_inputs)
        .map(|((probe, inputs), flv)| gap_ranges(probe, inputs, flv.is_some(), scope.streams))
        .collect();
    let check = AudioCheck::new(
        gap_ranges
            .iter()
            .map(|ranges| ranges.as_ref().map(GapRanges::checked)),
    );
    stage.start_check(Arc::clone(&check));

    // The third pass. The search for the slices of an FLV source reports no progress, so none runs
    // between two of these reads (ADR 097).
    let mut frames: Vec<AudioFrames> = Vec::with_capacity(resolved.sources.len());
    for (index, (source, ranges)) in probed.paths.iter().zip(&gap_ranges).enumerate() {
        // After the FLV input of the last source or the read of the source before.
        if canceled() {
            return Err(ExportCommandError::new(ExportErrorCode::Canceled));
        }
        stage.enter_for(PreparationStage::AudioReads, Some(index));
        frames.push(match ranges {
            Some(ranges) => read_audio_gaps(
                GapReadRequest {
                    ffprobe: &executables.ffprobe,
                    source,
                    ranges,
                    flv: flv_inputs[index]
                        .as_ref()
                        .map(|flv| (&flv.input, work.path())),
                    cancel,
                    stage,
                    check: &check.source(index),
                },
                file_size,
                &mut audio_gaps,
            )?,
            None => AudioFrames::default(),
        });
    }
    // After the reads of the audio, which can each spend tens of seconds. A cancel that arrives as
    // the last one ends must not reach the plan, which can refuse what these reads found with a
    // code of its own, such as `sourceHasNoAudio`.
    if canceled() {
        return Err(ExportCommandError::new(ExportErrorCode::Canceled));
    }

    // The fourth pass. It comes behind the reads of the audio, because those read a part of the same
    // bytes and show their progress (ADR 097). The pictures of the slices of an FLV are known since
    // the second pass, because they decide whether the source keeps its slices.
    let mut pictures: Vec<Pictures> = Vec::with_capacity(resolved.sources.len());
    if writes_pictures {
        for (index, (source, probe)) in probed.paths.iter().zip(&probed.probes).enumerate() {
            stage.enter_for(PreparationStage::PictureReads, Some(index));
            pictures.push(match &mut flv_inputs[index] {
                Some(flv) => std::mem::take(&mut flv.pictures),
                None => read_pictures(
                    PictureReadRequest {
                        executables: &executables,
                        source,
                        probe,
                        inputs: &source_inputs[index],
                        for_frame: false,
                        crops_on_the_left: &crops_on_the_left,
                        cancel,
                        stage,
                    },
                    file_size,
                )?,
            });
        }
        // A cancel that arrives as the last read ends must not reach the plan either.
        if canceled() {
            return Err(ExportCommandError::new(ExportErrorCode::Canceled));
        }
    }

    // ADR 105: the plan gets only the formats. So a change of the colors gives no canvas and no fit step.
    let lists = pictures.into_iter();
    let (pictures, colors): (Vec<_>, Vec<_>) =
        lists.map(|found| (found.formats, found.colors)).unzip();
    let across_colors = inputs_across_colors(&inputs, &resolved.pieces, &colors);

    let flv_inputs: Vec<Option<FlvInput>> = flv_inputs
        .into_iter()
        .map(|located| located.map(|located| located.input))
        .collect();
    let plan_sources = probed.plan_sources(&frames, &flv_inputs, &pictures);

    // Obligation 1: planning runs before the reservation. A destination that is a directory
    // reserves successfully and fails only at the rename, after the whole encode.
    let mut plan = plan_request(scope, destination, &resolved, &plan_sources, stage)?;
    for (index, flv_input) in flv_inputs.into_iter().enumerate() {
        plan.sources[index].flv_input = flv_input;
    }
    // Behind the FLV inputs, because the start of an input can be the one of its slice.
    let format_changes = format_changes_in_inputs(&plan, &inputs, &plan_sources);
    Ok(PreparedPlan {
        plan,
        inputs,
        format_changes,
        across_colors,
        probes: probed.probes,
        executables,
        copies,
        work,
    })
}

/// The first steps of preparation, before any step writes: the check of the request
/// ([`resolve_request`]) and the discovery of ffmpeg. [`prepare_plan_with`] and
/// [`prepare_timing_with`] share them.
fn resolve_and_discover<'a, Discover>(
    scope: PlanScope<'a>,
    app_data_directory: &Path,
    cancel: &AtomicBool,
    stage: &PreparationStageCell,
    discover: Discover,
) -> Result<(ResolvedRequest<'a>, FfmpegPaths), ExportCommandError>
where
    Discover: FnOnce(&Path) -> Result<FfmpegPaths, LocateError>,
{
    let canceled = || cancel.load(std::sync::atomic::Ordering::SeqCst);

    // Before the first step, which already reaches outside the process: `discover` walks `PATH`
    // and inspects each candidate, and an entry on a share that has stopped answering holds
    // that inspection for as long as the operating system lets it. `run_export_job_with` does
    // not start preparation for a run that was canceled already, and copies the cancel flag of
    // the run into the stop flag. This read covers a direct caller and a stop that came between
    // the spawn of the helper and its first step.
    if canceled() {
        return Err(ExportCommandError::new(ExportErrorCode::Canceled));
    }

    // The sources and the pieces, checked before any step reaches outside the process: a request
    // that does not hold together is a fault of the frontend, and no read can change that.
    let resolved = resolve_request(scope)?;

    stage.enter(PreparationStage::Discovery);
    let executables = discover(app_data_directory)
        .map_err(|_| ExportCommandError::new(ExportErrorCode::FfmpegPairMissing))?;

    // Discovery can block on a share for many seconds (ADR 050). An abandoned helper must stop at
    // its next check, so it neither sweeps nor creates a directory after a Stop.
    if canceled() {
        return Err(ExportCommandError::new(ExportErrorCode::Canceled));
    }
    Ok((resolved, executables))
}

/// The plan of the request in `scope`, from its checked pieces and its probed sources.
/// [`prepare_plan_with`] and [`prepare_timing_with`] share it. The preset is the preset of the
/// request, which the command checked. The settings file is not read here, so an edit of the preset
/// after the command accepted the request changes nothing.
fn plan_request(
    scope: PlanScope<'_>,
    destination: Option<&Path>,
    resolved: &ResolvedRequest<'_>,
    sources: &[PlanSource<'_>],
    stage: &PreparationStageCell,
) -> Result<ExportPlan, ExportCommandError> {
    stage.enter_for(PreparationStage::Plan, None);
    build_plan(
        &PlanRequest {
            sources,
            destination,
            segments: &resolved.pieces,
            preset: scope.preset,
            streams: scope.streams,
            audio_mode: scope.audio_mode,
            audio_gain_tenths_db: scope.adjusted_audio_gain_tenths_db,
        },
        inspect_path,
    )
    .map_err(ExportCommandError::new)
}

/// The plain data [`prepare_timing_with`] needs. The fields mean what the fields of
/// [`PrepareRequest`] with the same names mean.
///
/// [`PrepareRequest`]: super::PrepareRequest
#[derive(Clone, Copy)]
pub(in crate::commands) struct TimingPreparation<'a> {
    /// The fields of the request that decide the plan. The scope asks for an encode of the audio
    /// ([`ExportAudioMode::Encode`]): the decision on a copy reads the frames that this
    /// preparation does not read.
    pub(in crate::commands) scope: PlanScope<'a>,
    pub(in crate::commands) app_data_directory: &'a Path,
    pub(in crate::commands) cancel: &'a AtomicBool,
    pub(in crate::commands) stage: &'a PreparationStageCell,
}

/// Prepare the plan of a request for the timing of its pieces alone (ADR 091): their ticks, their
/// frame counts, and the output rates.
///
/// This runs three functions of [`prepare_plan_with`], with no destination:
/// [`resolve_and_discover`], [`probe_sources`] and [`plan_request`]. It leaves out the assignment of
/// the inputs (ADR 055), the FLV input of each source (ADR 046), and the ranges and the read of the
/// audio gaps ([`read_audio_gaps`]). None of them changes the timing. The inputs and the FLV inputs
/// are for the commands, and [`build_plan`] reads the gaps only for the cuts of the audio and their
/// limit (its check 15) and for the decision on a copy of the audio. Without these steps, nothing
/// needs a work directory, so this creates none, and it writes no file. The read of the gaps is also
/// the slow part of preparation: it decodes the audio of every piece.
///
/// So this gives the plan that [`prepare_plan_with`] gives for the same scope, with two
/// differences:
///
/// - No source has its FLV input, so no graph and no command may be built from this plan.
/// - The plan knows only the start of each audio stream, from the first pass. So it cuts only the
///   silence before the first sample of a stream (ADR 096), and it cannot give `audioGapTooLong`,
///   which [`prepare_plan_with`] can give for the same scope.
///
/// [`prepare_plan_with`] states the injected functions and the stop flag `cancel`. The caller
/// bounds the steps that have no time limit ([`prepare_on_helper`]).
///
/// [`prepare_on_helper`]: super::watchdog::prepare_on_helper
pub(in crate::commands) fn prepare_timing_with<Discover, Probe, FirstPacket, RateAt>(
    preparation: TimingPreparation<'_>,
    discover: Discover,
    probe: Probe,
    first_audio_packet: FirstPacket,
    audio_sample_rate_at: RateAt,
) -> Result<ExportPlan, ExportCommandError>
where
    Discover: FnOnce(&Path) -> Result<FfmpegPaths, LocateError>,
    Probe: FnMut(&Path, &Path, &AtomicBool) -> Result<MediaProbe, ProbeError>,
    FirstPacket:
        FnMut(&Path, &Path, u32, &AtomicBool) -> Result<Option<FirstAudioPacket>, ProbeError>,
    RateAt: FnMut(&Path, &Path, u64, u32, &AtomicBool) -> Result<Option<u32>, ProbeError>,
{
    let TimingPreparation {
        scope,
        app_data_directory,
        cancel,
        stage,
    } = preparation;
    debug_assert_eq!(scope.audio_mode, ExportAudioMode::Encode);
    let (resolved, executables) =
        resolve_and_discover(scope, app_data_directory, cancel, stage, discover)?;
    let probed = probe_sources(
        scope,
        &resolved,
        &executables.ffprobe,
        cancel,
        stage,
        probe,
        first_audio_packet,
        audio_sample_rate_at,
    )?;
    // After the reads of the audio, as in `prepare_plan_with`.
    if cancel.load(Ordering::SeqCst) {
        return Err(ExportCommandError::new(ExportErrorCode::Canceled));
    }
    let frames = vec![AudioFrames::default(); probed.paths.len()];
    let sources = probed.plan_sources(&frames, &[], &[]);
    plan_request(scope, None, &resolved, &sources, stage)
}

/// The pieces of each input of the source `source` in `inputs`, in the order of the inputs.
pub(super) fn pieces_of_inputs(
    inputs: &InputAssignment,
    pieces: &[SegmentBoundary],
    source: usize,
) -> Vec<Vec<SegmentBoundary>> {
    let of_source = inputs
        .inputs()
        .iter()
        .filter(|input| input.source == source);
    of_source
        .map(|input| input.pieces.iter().map(|&piece| pieces[piece]).collect())
        .collect()
}
