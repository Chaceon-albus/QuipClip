//! What the graphs of a plan need from the installed `ffmpeg`: the probes that ask it, the changes
//! of the plan that follow from the answers, and the graph files (ADR 055, ADR 098, ADR 102, ADR
//! 105).

use super::preparation_clock::{file_size, PreparationStage, PreparationStageCell};
use super::ExportCommandError;
use crate::app_cache::work::WorkDirectory;
use crate::ffmpeg::export::faults::Fault;
use crate::ffmpeg::export::front_graph::FrontGraphSupport;
use crate::ffmpeg::export::graph::waits_for_a_frame;
use crate::ffmpeg::export::graph_file::{GraphFileOption, GraphFileProbeError};
use crate::ffmpeg::export::new_graph::{
    end_at_the_out, inputs_behind_ended_inputs, new_graphs_in, pictures_in_front, NewGraph,
    NewGraphQuestion, PICTURES_AHEAD, PICTURES_OF_A_SHORT_INPUT,
};
use crate::ffmpeg::export::{
    front_graphs, ExportErrorCode, ExportPlan, InputAssignment, SegmentBoundary, SourceFit,
};
use crate::ffmpeg::pictures::{colors_change_inside, ColorRun, ReadTime};
use crate::ffmpeg::MediaProbe;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// The option probe of ADR 055 as [`prepare_export_with`] runs it: the path of `ffmpeg`, the work
/// directory, and the stop flag of preparation. Production passes
/// [`probe_graph_file_option`].
///
/// [`prepare_export_with`]: super::prepare_export_with
/// [`probe_graph_file_option`]: crate::ffmpeg::export::graph_file::probe_graph_file_option
pub(in crate::commands) type GraphFileProbe<'a> =
    dyn Fn(&Path, &WorkDirectory, &AtomicBool) -> Result<GraphFileOption, GraphFileProbeError> + 'a;

/// The probe of the graphs in front as [`settle_front_graphs`] runs it (ADR 098): the path of
/// `ffmpeg`, the option that reads a graph file, the work directory, and the stop flag of
/// preparation. Production passes [`probe_front_graphs`].
///
/// [`probe_front_graphs`]: crate::ffmpeg::export::probe_front_graphs
pub(in crate::commands) type FrontGraphProbe<'a> = dyn Fn(
        &Path,
        GraphFileOption,
        &WorkDirectory,
        &AtomicBool,
    ) -> Result<FrontGraphSupport, GraphFileProbeError>
    + 'a;

/// The probe of ADR 102 as [`settle_kept_silence`] and [`settle_new_graphs`] run it: the fault, the path of
/// `ffmpeg`, the work directory, and the stop flag of preparation. Production passes [`has_fault`].
///
/// [`has_fault`]: crate::ffmpeg::export::faults::has_fault
pub(super) type FaultProbe<'a> =
    dyn Fn(Fault, &Path, &WorkDirectory, &AtomicBool) -> Result<bool, GraphFileProbeError> + 'a;

/// The plain data [`settle_front_graphs`] needs, grouped for the reason of [`PrepareRequest`].
///
/// [`PrepareRequest`]: super::PrepareRequest
#[derive(Clone, Copy)]
pub(in crate::commands) struct FrontGraphStep<'a> {
    pub(in crate::commands) probe: &'a FrontGraphProbe<'a>,
    pub(in crate::commands) ffmpeg: &'a Path,
    /// The option that reads a graph file, from the option probe of ADR 055.
    pub(in crate::commands) option: GraphFileOption,
    pub(in crate::commands) work: &'a WorkDirectory,
    pub(in crate::commands) inputs: &'a InputAssignment,
    /// [`PreparedPlan::format_changes`].
    ///
    /// [`PreparedPlan::format_changes`]: super::plan_preparation::PreparedPlan::format_changes
    pub(in crate::commands) format_changes: bool,
    pub(in crate::commands) cancel: &'a AtomicBool,
}

/// Prepare the graphs in front of the audio inputs of a job (ADR 098), before its commands are
/// built.
///
/// A plan that needs no such graph and no option against calculated times stays as it is, and no
/// process runs. For each other plan, the probe asks `ffmpeg` whether it can run them:
///
/// - It can: this writes each graph into its file in the work directory.
/// - It cannot, and FFmpeg would read a change of the format after it wrote audio: the job fails
///   with `audioFormatChangeUnsupported`, because its audio would be wrong.
/// - It cannot, and there is no such change: the plan loses the graphs and the option
///   ([`ExportPlan::leave_out_front_graphs`]), and the job runs without them. The cuts of the plan
///   stay, because their places change no sample.
pub(in crate::commands) fn settle_front_graphs(
    step: FrontGraphStep<'_>,
    plan: &mut ExportPlan,
) -> Result<(), ExportCommandError> {
    if !plan.needs_front_graphs() {
        return Ok(());
    }
    let answer = (step.probe)(step.ffmpeg, step.option, step.work, step.cancel);
    let detail = match answer.map_err(probe_failure)? {
        FrontGraphSupport::Supported => {
            for (name, graph) in front_graphs(plan, step.inputs) {
                write_graph(step.work, &name, &graph)?;
            }
            return Ok(());
        }
        FrontGraphSupport::Unsupported(detail) => detail,
    };
    if step.format_changes {
        return Err(probe_failure(GraphFileProbeError {
            code: ExportErrorCode::AudioFormatChangeUnsupported,
            detail,
        }));
    }
    plan.leave_out_front_graphs();
    Ok(())
}

/// Ask `ffmpeg` whether it would wait for ever at silence that `concat` keeps, when the plan has a piece
/// with such silence ([`ExportPlan::kept_silence_waits`], ADR 102). The encoder of an `ffmpeg` without the
/// fault keeps its command and its graph.
pub(super) fn settle_kept_silence(
    fault: &FaultProbe<'_>,
    ffmpeg: &Path,
    work: &WorkDirectory,
    cancel: &AtomicBool,
    plan: &mut ExportPlan,
) -> Result<(), ExportCommandError> {
    if waits_for_a_frame(plan) {
        let found = fault(Fault::KeptSilence, ffmpeg, work, cancel);
        plan.kept_silence_waits = found.map_err(probe_failure)?;
    }
    Ok(())
}

/// The plain data [`settle_new_graphs`] needs, grouped for the reason of [`PrepareRequest`].
///
/// [`PrepareRequest`]: super::PrepareRequest
#[derive(Clone, Copy)]
pub(super) struct NewGraphStep<'a> {
    pub(super) fault: &'a FaultProbe<'a>,
    pub(super) ffmpeg: &'a Path,
    pub(super) work: &'a WorkDirectory,
    pub(super) inputs: &'a InputAssignment,
    pub(super) probes: &'a [MediaProbe],
    pub(super) cancel: &'a AtomicBool,
    /// The cell whose clock times the read.
    pub(super) stage: &'a PreparationStageCell,
}

/// Prepare the encoder for an `ffmpeg` that would never end when it builds its graph again behind the
/// end of an input (ADR 102). An export with one input, or with an `ffmpeg` that has no such fault,
/// stays as it is.
///
/// An input can meet the fault when another input can end in front of its change
/// ([`inputs_behind_ended_inputs`], [`pictures_in_front`]). For each of these, this asks
/// `ffmpeg` whether it builds a new graph there:
///
/// - It builds none: the input stays as it is.
/// - The other inputs that can end in front of the change end with their files ([`end_at_the_out`]): the
///   input stays as it is too, because FFmpeg remembers these ends.
/// - The size of the pictures stays: the encoder keeps its graph at a change in this input.
/// - The size changes, or FFmpeg turns the pictures of the source: the encoder cannot keep its graph. A
///   kept graph would stretch pictures of another size, and it would turn a picture in another pixel
///   format as one in the first format. The job fails with `pictureFormatChangeUnsupported` when the
///   export can wait for ever ([`must_not_start`]). If not, the input stays as it is. ADR 101 mostly
///   knows a change of the size, and the source then keeps the graph already.
///
/// Each read has a time limit of its own ([`ask_about_inputs`]).
pub(super) fn settle_new_graphs(
    step: NewGraphStep<'_>,
    plan: &mut ExportPlan,
) -> Result<(), ExportCommandError> {
    let inputs = step.inputs;
    let each_fits =
        |source: usize| matches!(plan.sources[source].fit, Some(SourceFit::EachPicture(_)));
    let mut asked: Vec<_> = (0..inputs.inputs().len()).collect();
    asked.retain(|&number| !each_fits(inputs.inputs()[number].source));
    if plan.video.is_none() || inputs.inputs().len() < 2 || asked.is_empty() {
        return Ok(());
    }
    let found = (step.fault)(Fault::EndedInput, step.ffmpeg, step.work, step.cancel);
    if !found.map_err(probe_failure)? {
        return Ok(());
    }
    let mut numbers = inputs_behind_ended_inputs(inputs, &vec![true; inputs.inputs().len()]);
    numbers.retain(|number| asked.contains(number));
    let (mut ends, mut pictures) = (None, None);
    // The other inputs come behind the first piece, and one with few pictures can still end in front of a
    // change in the input of that piece.
    if asked.contains(&0) && !numbers.contains(&0) {
        let found = asked_once(&mut pictures, step, plan, pictures_in_front)?;
        if found[1..].iter().any(|&count| count < PICTURES_AHEAD) {
            numbers.push(0);
        }
    }
    for source in 0..plan.sources.len() {
        let mut numbers = numbers.clone();
        numbers.retain(|&number| inputs.inputs()[number].source == source);
        if numbers.is_empty() {
            continue;
        }
        let ask = |question: NewGraphQuestion<'_>| new_graphs_in(question, &numbers);
        let answers = ask_about_inputs(step, plan, source, ask)?;
        for (&number, answer) in numbers.iter().zip(answers) {
            let is_late = match answer {
                NewGraph::No => continue,
                NewGraph::SameSize { is_late } | NewGraph::OtherSize { is_late } => is_late,
            };
            let can_keep = matches!(answer, NewGraph::SameSize { .. })
                && !step.probes[source].has_display_matrix;
            // An end without an answer can get the option, because the export ends well with it. But it
            // gives no error, because the export can also end well without the option.
            let ends = asked_once(&mut ends, step, plan, end_at_the_out)?;
            let ends: Vec<_> = ends.iter().map(|end| end.unwrap_or(can_keep)).collect();
            if !inputs_behind_ended_inputs(inputs, &ends).contains(&number) {
                let pictures = asked_once(&mut pictures, step, plan, pictures_in_front)?;
                let can_end = |at: usize| ends[at] && pictures[at] < PICTURES_AHEAD;
                if !(0..ends.len()).any(|at| at != number && can_end(at)) {
                    continue;
                }
            }
            if can_keep {
                for &piece in &inputs.inputs()[number].pieces {
                    plan.segments[piece].keeps_graph = true;
                }
                continue;
            }
            let pictures = asked_once(&mut pictures, step, plan, pictures_in_front)?;
            if must_not_start(is_late, number, &ends, pictures, inputs, plan) {
                eprintln!(
                    "export: the input {number} changes, and this ffmpeg can wait for ever at that"
                );
                let code = ExportErrorCode::PictureFormatChangeUnsupported;
                return Err(ExportCommandError::new(code));
            }
            eprintln!("export: the input {number} changes, and this ffmpeg can lose its pictures");
        }
    }
    step.stage.enter_for(PreparationStage::GraphFile, None);
    Ok(())
}

/// The inputs of `inputs`, by their number, with a piece of `pieces` across a change of the colors
/// ([`colors_change_inside`], ADR 105). `colors` has the parts of each source.
pub(super) fn inputs_across_colors(
    inputs: &InputAssignment,
    pieces: &[SegmentBoundary],
    colors: &[Vec<ColorRun>],
) -> BTreeSet<usize> {
    let is_across = |piece: usize| {
        let SegmentBoundary {
            source,
            in_pts,
            out_pts,
        } = pieces[piece];
        let runs = colors.get(source);
        runs.is_some_and(|runs| colors_change_inside(runs, in_pts, out_pts))
    };
    let across = (0..pieces.len()).filter(|&piece| is_across(piece));
    across.map(|piece| inputs.input_of(piece)).collect()
}

/// Let the encoder keep its graph in each of the inputs `across`, which have a piece across a change of
/// the colors (ADR 105). Without that, FFmpeg builds a new graph at the change, and the piece loses its
/// pictures. The size of the pictures stays there, or the source keeps its graph already (ADR 101).
///
/// The plan stays as it is with an `ffmpeg` that is not known to convert each picture right
/// ([`keeps_the_colors`]). It also stays for a source with a display matrix: FFmpeg puts a filter that turns
/// the pictures in front of the chain, and this one takes the pixel format of the first picture alone.
///
/// `is_known` asks the `ffmpeg` for its version. An export without such an input does not call it, so no
/// process starts for it.
///
/// [`keeps_the_colors`]: crate::ffmpeg::export::new_graph::keeps_the_colors
pub(super) fn settle_changed_colors(
    across: &BTreeSet<usize>,
    inputs: &InputAssignment,
    probes: &[MediaProbe],
    is_known: impl FnOnce() -> bool,
    plan: &mut ExportPlan,
) {
    let across = across.iter().map(|&number| &inputs.inputs()[number]);
    let across: Vec<_> = across
        .filter(|input| !probes[input.source].has_display_matrix)
        .collect();
    if across.is_empty() || !is_known() {
        return;
    }
    for &piece in across.iter().flat_map(|input| &input.pieces) {
        plan.segments[piece].keeps_graph = true;
    }
}

/// Whether an `ffmpeg` with the fault can wait for ever when it builds a new graph in the input `number`
/// (ADR 102 measurements 15, 16 and 18). `ends` tells which inputs end at their Out point, and `pictures`
/// is the answer of [`pictures_in_front`] for each input.
///
/// An input that ended in front of the change gives nothing to the new graph, and FFmpeg waits for its
/// end as long as another input has a piece behind it. That one can also have few pictures, because
/// FFmpeg can still need them. These inputs can end in front of the change:
///
/// - With `is_late`, FFmpeg reads the change when it makes the output. So each input that ends at its Out
///   point ended before, when all its pieces are in front of the input with the change.
/// - FFmpeg reads the start of each input before it makes the output. So an input that ends at its Out
///   point and has less than [`PICTURES_OF_A_SHORT_INPUT`] pictures can end before each change.
///
/// Without a piece behind the ended input, FFmpeg ends by itself. The planned pictures of that input can
/// be lost, and the check of the finished file counts them.
pub(super) fn must_not_start(
    is_late: bool,
    number: usize,
    ends: &[bool],
    pictures: &[u32],
    inputs: &InputAssignment,
    plan: &ExportPlan,
) -> bool {
    let first = inputs.inputs()[number].pieces.first();
    let mut others = inputs.inputs().iter().zip(ends);
    if is_late && others.any(|(input, &ends)| ends && input.pieces.last() < first) {
        return true;
    }
    let mut ended = None;
    for piece in 0..plan.segments.len() {
        let input = inputs.input_of(piece);
        if ended.is_some_and(|one| one != input) {
            return true;
        }
        if input != number && ends[input] && pictures[input] < PICTURES_OF_A_SHORT_INPUT {
            ended = Some(input);
        }
    }
    false
}

/// The answer of `ask` for each input ([`of_each_input`]), which only the first call asks for.
fn asked_once<'a, T: Copy + Default>(
    known: &'a mut Option<Vec<T>>,
    step: NewGraphStep<'_>,
    plan: &ExportPlan,
    ask: fn(NewGraphQuestion<'_>, &[usize]) -> Vec<T>,
) -> Result<&'a [T], ExportCommandError> {
    if known.is_none() {
        *known = Some(of_each_input(step, plan, ask)?);
    }
    Ok(known.as_deref().unwrap_or_default())
}

/// The answer of `ask` for each input ([`pictures_in_front`], [`end_at_the_out`]).
fn of_each_input<T: Copy + Default>(
    step: NewGraphStep<'_>,
    plan: &ExportPlan,
    ask: fn(NewGraphQuestion<'_>, &[usize]) -> Vec<T>,
) -> Result<Vec<T>, ExportCommandError> {
    let inputs = step.inputs.inputs();
    let mut all = vec![T::default(); inputs.len()];
    for source in 0..plan.sources.len() {
        let mut numbers: Vec<_> = (0..inputs.len()).collect();
        numbers.retain(|&number| inputs[number].source == source);
        let ask = |question: NewGraphQuestion<'_>| ask(question, &numbers);
        let answers = ask_about_inputs(step, plan, source, ask)?;
        for (&number, answer) in numbers.iter().zip(answers) {
            all[number] = answer;
        }
    }
    Ok(all)
}

/// The answer of `ask` about inputs of `source`, in the stage of a read of pictures. A Stop gives
/// [`ExportErrorCode::Canceled`] in its place.
///
/// The time limit is the one of that read, and also the time that all inputs of the source play, each one
/// from its first In point to its last Out point. The answer can need a decode of each picture there, also
/// between two pieces, and a long source can have few bytes.
fn ask_about_inputs<T>(
    step: NewGraphStep<'_>,
    plan: &ExportPlan,
    source: usize,
    ask: impl FnOnce(NewGraphQuestion<'_>) -> T,
) -> Result<T, ExportCommandError> {
    let stage = step.stage;
    stage.enter_for(PreparationStage::PictureReads, Some(source));
    let size = file_size(&plan.sources[source].path);
    let time_base = step.probes[source].video_time_base;
    let inputs = step.inputs.inputs().iter();
    let ticks = inputs.filter(|input| input.source == source).map(|input| {
        let pieces = input.pieces.iter().map(|&piece| &plan.segments[piece]);
        let start = pieces.clone().map(|piece| piece.in_pts.value()).min();
        let end = pieces.map(|piece| piece.out_pts.value()).max();
        i128::from(end.unwrap_or(0)) - i128::from(start.unwrap_or(0))
    });
    let played = ticks.sum::<i128>() * i128::from(time_base.num()) / i128::from(time_base.den());
    let played = Duration::from_secs(u64::try_from(played).unwrap_or(0));
    let limit = stage.long_reads().limit_of_a_decode(size, played);
    let running = stage.start_picture_read(limit);
    let answer = ask(NewGraphQuestion {
        ffmpeg: step.ffmpeg,
        plan,
        inputs: step.inputs,
        codec: &step.probes[source].video_codec,
        time_base,
        work: step.work,
        time: ReadTime::starting(running.limit),
        stop: step.cancel,
    });
    drop(running);
    if step.cancel.load(std::sync::atomic::Ordering::SeqCst) {
        return Err(ExportCommandError::new(ExportErrorCode::Canceled));
    }
    Ok(answer)
}

/// The error of a preparation that ends with the answer of a probe of `ffmpeg`.
pub(in crate::commands) fn probe_failure(error: GraphFileProbeError) -> ExportCommandError {
    match error.detail {
        Some(detail) => ExportCommandError::with_detail(error.code, detail),
        None => ExportCommandError::new(error.code),
    }
}

/// Write `graph` as the file `name` of the work directory: the exact bytes of the builder, ASCII,
/// with no byte order mark and no line end (ADR 055). A failed write gives
/// `workDirectoryUnavailable`, with the error as its detail.
pub(in crate::commands) fn write_graph(
    work: &WorkDirectory,
    name: &str,
    graph: &str,
) -> Result<(), ExportCommandError> {
    work.write(name, graph.as_bytes()).map_err(|error| {
        ExportCommandError::with_detail(
            ExportErrorCode::WorkDirectoryUnavailable,
            error.to_string(),
        )
    })
}
