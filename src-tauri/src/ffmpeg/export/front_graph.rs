//! The graph in front of an audio input, and the option against calculated times (ADR 098).
//!
//! FFmpeg builds a filter graph for one format of the audio. When a frame with another sample rate,
//! layout or sample format arrives, it builds the whole graph again, and each filter starts at
//! zero. The audio behind the change then comes too late. So a small graph of its own stands in
//! front of an input whose audio can change. It converts the audio to one format. A change builds
//! only this graph again, and the main graph goes on.
//!
//! - [`super::plan::build_plan`] decides which source needs these graphs ([`FrontGraph`]), and
//!   which one needs the option ([`DROP_CALCULATED_TIMES`]).
//! - [`front_graphs`] renders the graph for each input of a command. Each one goes into a file of
//!   the work directory (ADR 055), and the command names the file with [`FRONT_GRAPH_FLAG`].
//! - [`probe_front_graphs`] asks the installed `ffmpeg` whether it can run such a command. FFmpeg
//!   can feed one graph from another since version 7.1.
//! - [`format_changes_in_inputs`] tells whether a job needs such an `ffmpeg`. Without it, the
//!   output would be wrong.

use super::arguments::flv_slice;
use super::graph::{input_layout, GraphInput};
use super::graph_file::{
    binary_key, run_probe, BinaryKey, GraphFileOption, GraphFileProbeError, PROBE_TIMEOUT,
};
use super::inputs::InputAssignment;
use super::plan::{sample_at, PlanSource};
use super::{ExportErrorCode, ExportPlan, FrontGraph, FORMAT_MARGIN_SECONDS};
use crate::app_cache::work::WorkDirectory;
use crate::ffmpeg::audio_formats::{reads_change_after_writing, InputRead, InputStart};
use crate::ffmpeg::capabilities::{stderr_tail, CommandOutcome, CommandStatus, PROBE_DETAIL_LIMIT};
use crate::time::Rational;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

/// The option that names the file of a graph in front: the short name of `-/filter_complex`.
pub const FRONT_GRAPH_FLAG: &str = "-/lavfi";

/// The packet filter that drops the times that FFmpeg calculated, as the value of
/// `-bsf:<stream index>` in front of an input.
///
/// A packet of an MPEG-TS can hold several frames, and only the first one has the timestamp of the
/// packet. FFmpeg calculates the others with the first rate of the stream, and such a packet has no
/// byte position. Without its time, the decoder counts from the samples. For each other packet, the
/// filter writes the decoding time to both timestamps, which are equal for audio.
///
/// The quotes belong to the value, because FFmpeg reads it as a filter with options.
pub const DROP_CALCULATED_TIMES: &str = "setts=ts='if(lt(POS,0),NOPTS,TS)'";

/// The file of the graph in front of the input `number` of a command, in the work directory. It is
/// also the label of the audio that the graph gives to the main graph.
#[must_use]
pub fn front_graph_name(number: usize) -> String {
    format!("n{number}")
}

/// How many samples the audio of an input is moved between its graph in front and the main graph,
/// so that no piece of the input starts in front of zero. `pieces` holds the pieces of the input.
///
/// That is the distance from the earliest In point to zero, and 0 when no piece starts in front of
/// zero. FFmpeg removes the audio in front of zero between two graphs. The audio of an MPEG-TS lies
/// there when its clock starts again near the start of the file. So the graph in front moves all
/// times up ([`front_graph`]), and the main graph moves them back down ([`super::graph`]). Both
/// take the distance from here.
pub(super) fn front_shift(plan: &ExportPlan, pieces: &[usize]) -> i64 {
    let ins = pieces.iter();
    let first = ins.filter_map(|&piece| plan.segments[piece].audio_in_tick);
    first.min().map_or(0, |first| first.min(0).saturating_neg())
}

/// Render the graph in front of the input `number`, whose audio stream has the index
/// `stream_index` and the rate `sample_rate`. `last` is the largest Out point of the pieces of the
/// input, in ticks of `sample_rate`, and `shift` is their [`front_shift`]:
///
/// ```text
/// [<n>:<index>]aformat=f=<formats>:r=<rate>:cl=<layout>,aformat=f=flt,asettb=1/<rate>,
///     apad=pad_len=2:packet_size=1,
///     asetpts='if(eq(S,1)*(isnan(PTS)+eq(PTS,PREV_INPTS+1)),<last>,PTS<+shift>)',
///     aselect='1-eq(samples_n,1)*lt(pts,<last>)'[n<n>]
/// ```
///
/// - The second `aformat` is there only with two or more formats. The first one keeps the format of
///   each frame, so a mix of the channels has the level of a chain without this graph. The second
///   one must be `flt`. With a format that is also in the first one, FFmpeg can convert to it in
///   front of the first filter, and the mix is then too loud.
/// - `aformat` keeps the time base of the container when it converts nothing, so `asettb` sets the
///   one that the main graph reads its ticks in ([`super::graph`]).
/// - The main graph never learns that this graph ended. So `apad` puts two frames of one sample
///   each behind the audio, and `asetpts` gives the second one the time `<last>`. Each `atrim` then
///   gets a frame at or behind its end, and it ends. The second frame is the one whose time is one
///   tick behind the start of the frame in front of it, or that has no time when the input has no
///   audio frame.
/// - `aselect` removes a frame of one sample in front of `<last>`. That is the first of the two
///   frames, which could make an export without video one sample too long.
/// - `<last>` is `last` plus `shift`. Without a shift, `<+shift>` is empty.
fn front_graph(
    front: &FrontGraph,
    number: usize,
    stream_index: u32,
    sample_rate: u32,
    last: i64,
    shift: i64,
) -> String {
    let formats = front.sample_formats.join("|");
    let layout = front
        .layout
        .as_deref()
        .map(|layout| format!(":cl={layout}"))
        .unwrap_or_default();
    let one_format = if front.sample_formats.len() > 1 {
        ",aformat=f=flt"
    } else {
        ""
    };
    let last = last.saturating_add(shift);
    let moved = match shift {
        0 => String::new(),
        _ => format!("+{shift}"),
    };
    let name = front_graph_name(number);
    format!(
        "[{number}:{stream_index}]aformat=f={formats}:r={sample_rate}{layout}{one_format},\
         asettb=1/{sample_rate},apad=pad_len=2:packet_size=1,\
         asetpts='if(eq(S,1)*(isnan(PTS)+eq(PTS,PREV_INPTS+1)),{last},PTS{moved})',\
         aselect='1-eq(samples_n,1)*lt(pts,{last})'[{name}]"
    )
}

/// The graphs in front of the inputs of the command that filters the audio of `plan`, each with the
/// name of its file. A plan without [`super::SourceAudio::front`] has none.
///
/// That command opens only the inputs whose pieces read an audio stream, so the numbers are those
/// of [`input_layout`] without the other pieces. The encoder of an export with video filters no
/// audio of a source, and it has no graph in front.
#[must_use]
pub fn front_graphs(plan: &ExportPlan, inputs: &InputAssignment) -> Vec<(String, String)> {
    let layout = input_layout(plan, inputs, false);
    let graph_of = |(number, input): (usize, &GraphInput)| {
        let stream = plan.sources[input.source].audio.as_ref()?;
        let front = stream.front.as_ref()?;
        let outs = input.pieces.iter();
        let last = outs.filter_map(|&piece| plan.segments[piece].audio_out_tick);
        let graph = front_graph(
            front,
            number,
            stream.stream_index,
            stream.sample_rate,
            last.max()?,
            front_shift(plan, &input.pieces),
        );
        Some((front_graph_name(number), graph))
    };
    layout
        .inputs
        .iter()
        .enumerate()
        .filter_map(graph_of)
        .collect()
}

/// Whether an input of the command that filters the audio reads a change of the format after
/// FFmpeg wrote audio of the job, so that the output is wrong without the graphs in front (ADR
/// 098). `sources` holds the sources of `plan`.
///
/// FFmpeg reads an input up to its last Out point. For the input of the first piece of the job, the
/// In point of that piece counts as the start, because FFmpeg writes nothing in front of it. Each
/// other input starts at one of these places:
///
/// - [`FORMAT_MARGIN_SECONDS`] in front of the point of its input seek, because the seek can land
///   on a keyframe far in front of this point. The read of the list starts there too. The end of
///   the old audio is an estimate that can be too late, so this limit is not exact.
/// - 1 ms behind the keyframe of its FLV slice. The times of an FLV are whole milliseconds, so
///   audio that ends at the keyframe can seem to end behind it.
/// - The start of the file, when it has no seek and no slice, or when the slice starts there.
///
/// [`reads_change_after_writing`] has the rule.
#[must_use]
pub fn format_changes_in_inputs(
    plan: &ExportPlan,
    inputs: &InputAssignment,
    sources: &[PlanSource<'_>],
) -> bool {
    let changes = |input: &GraphInput| -> Option<bool> {
        let source = &sources[input.source];
        let sample_rate = plan.sources[input.source].audio.as_ref()?.sample_rate;
        let at = |time: Rational| Some(InputStart::At(Some(sample_at(time, sample_rate)?)));
        let start = if input.pieces.contains(&0) {
            InputStart::FirstPiece(plan.segments[0].audio_in_tick?)
        } else if let Some((_, slice)) = flv_slice(plan, inputs, input.assigned) {
            match slice.start_ms {
                Some(start) => at(Rational::new(start.checked_add(1)?, 1000)?)?,
                None => InputStart::At(None),
            }
        } else if let Some(seek) = plan.input_seek_seconds(&input.pieces) {
            // As the plan reads a container without a start time.
            let container_start = source.probe.format_start_time;
            let container_start = container_start.or_else(|| Rational::new(0, 1))?;
            let margin = Rational::new(FORMAT_MARGIN_SECONDS, 1)?;
            at(seek.add(container_start)?.sub(margin)?)?
        } else {
            InputStart::At(None)
        };
        let outs = input.pieces.iter();
        let last_out = outs.filter_map(|&piece| plan.segments[piece].audio_out_tick);
        // The stream that the job reads, also when the user chose another one than the preferred.
        let audio = source.probe.audio.as_ref()?;
        let read = InputRead {
            start,
            last_out: last_out.max()?,
            sample_rate,
            tolerance: frame_tolerance(audio.time_base, sample_rate)?,
        };
        let formats = &source.audio_frames.formats;
        Some(reads_change_after_writing(
            formats,
            audio.codec.as_deref(),
            read,
        ))
    };
    // The plan refused audio without a rate, and a time that a `Rational` cannot hold. So `None`
    // does not occur here.
    let layout = input_layout(plan, inputs, false);
    layout
        .inputs
        .iter()
        .any(|input| changes(input) == Some(true))
}

/// How far from the time of the container FFmpeg can place an audio frame, to each side, in
/// seconds. `time_base` is the one of the audio stream. `None` when a number overflows.
///
/// The times of an FLV or a Matroska file are whole milliseconds, which is less exact than the
/// samples. FFmpeg then moves a frame to the end of the frame in front of it (`av_rescale_delta`),
/// by at most a half of one unit. It rounds this limit to a whole sample, away from the time of
/// the frame. The rule rounds to the nearest sample ([`sample_at`]), so a half of a sample comes on
/// top here. The limit is then the one of FFmpeg, or one sample more. ffprobe rounds a time to a
/// microsecond, so for some times at 176400 Hz in an MPEG-TS, it is one sample less.
///
/// When one unit is not longer than a sample, FFmpeg moves no frame, and rounds its time as the
/// rule does. The tolerance is then zero. It is zero too without a time base, but ffprobe reports
/// one for each stream.
fn frame_tolerance(time_base: Option<Rational>, sample_rate: u32) -> Option<Rational> {
    let sample = Rational::new(1, i64::from(sample_rate))?;
    match time_base {
        Some(unit) if unit > sample => unit.add(sample)?.mul(Rational::new(1, 2)?),
        _ => Rational::new(0, 1),
    }
}

/// What [`probe_front_graphs`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrontGraphSupport {
    /// `ffmpeg` can run a command with graphs in front and with [`DROP_CALCULATED_TIMES`].
    Supported,
    /// It cannot. The stderr tail is the detail for a bug report.
    Unsupported(Option<String>),
}

/// The files of [`probe_front_graphs`] in the work directory. No file of a job has such a name.
const PROBE_FRONT_FILE: &str = "front-probe.n0";
const PROBE_MAIN_FILE: &str = "front-probe.graph";

/// The main graph of the probe, which reads the graph in front of it.
const PROBE_MAIN_GRAPH: &str = "[n0]atrim=end_pts=800[a]";

/// The binaries that can run a command with graphs in front, as this process found.
static PROBE_MEMO: Mutex<Vec<BinaryKey>> = Mutex::new(Vec::new());

/// Ask `ffmpeg` whether it can run a command with graphs in front and with the option against
/// calculated times (ADR 098), with `work` as the current directory. `option` is the option that
/// reads a graph file, as [`super::graph_file::probe_graph_file_option`] found it. `stop` is the
/// stop flag of preparation: a set flag ends the run and gives [`ExportErrorCode::Canceled`].
///
/// - A build that needs [`GraphFileOption::Script`] is older than FFmpeg 7.0. It cannot do it, and
///   no process runs.
/// - A remembered positive answer for the same binary returns at once, and no process runs.
/// - Exit 0 is a yes, and any other exit is a no. A build of any version without the packet filter
///   `setts` gives a no too. The probe keeps no such answer.
/// - A process that does not start gives [`ExportErrorCode::FfmpegSpawnFailed`]. One that does not
///   end within [`PROBE_TIMEOUT`] gives [`ExportErrorCode::FfmpegProcessFailed`].
/// - A write of a file of the probe that fails gives
///   [`ExportErrorCode::WorkDirectoryUnavailable`].
pub fn probe_front_graphs(
    ffmpeg: &Path,
    option: GraphFileOption,
    work: &WorkDirectory,
    stop: &AtomicBool,
) -> Result<FrontGraphSupport, GraphFileProbeError> {
    probe_with(ffmpeg, option, work, stop, &PROBE_MEMO, run_probe)
}

/// The graph in front of the probe. It has each filter of [`front_graph`], also the second
/// `aformat`.
fn probe_front_graph() -> String {
    let front = FrontGraph {
        sample_formats: vec!["s16p".to_owned(), "fltp".to_owned()],
        layout: Some("stereo".to_owned()),
        count_known_without: true,
    };
    front_graph(&front, 0, 0, 8000, 800, 0)
}

/// The arguments of the probe: 0.1 s of silence, through the option, the graph in front and the
/// main graph, to the `null` muxer.
fn probe_arguments() -> Vec<String> {
    [
        "-nostdin",
        "-hide_banner",
        "-loglevel",
        "error",
        "-bsf:0",
        DROP_CALCULATED_TIMES,
        "-f",
        "lavfi",
        "-i",
        "anullsrc=r=8000:cl=mono:d=0.1",
        FRONT_GRAPH_FLAG,
        PROBE_FRONT_FILE,
        GraphFileOption::Slash.flag(),
        PROBE_MAIN_FILE,
        "-map",
        "[a]",
        "-f",
        "null",
        "-",
    ]
    .iter()
    .map(|argument| (*argument).to_owned())
    .collect()
}

/// [`probe_front_graphs`] with the memo and the process runner supplied, so a test needs no
/// `ffmpeg`.
fn probe_with<Run>(
    ffmpeg: &Path,
    option: GraphFileOption,
    work: &WorkDirectory,
    stop: &AtomicBool,
    memo: &Mutex<Vec<BinaryKey>>,
    run: Run,
) -> Result<FrontGraphSupport, GraphFileProbeError>
where
    Run: FnOnce(&Path, &[String], &Path, &AtomicBool) -> io::Result<CommandOutcome>,
{
    if option == GraphFileOption::Script {
        return Ok(FrontGraphSupport::Unsupported(None));
    }
    let key = binary_key(ffmpeg);
    if let Some(key) = key.as_ref() {
        let known = memo.lock().unwrap_or_else(PoisonError::into_inner);
        if known.contains(key) {
            return Ok(FrontGraphSupport::Supported);
        }
    }
    let failed = |code, detail| GraphFileProbeError { code, detail };
    let canceled = || stop.load(Ordering::SeqCst);
    if canceled() {
        return Err(failed(ExportErrorCode::Canceled, None));
    }
    let files = [
        (PROBE_FRONT_FILE, probe_front_graph()),
        (PROBE_MAIN_FILE, PROBE_MAIN_GRAPH.to_owned()),
    ];
    for (name, graph) in files {
        work.write(name, graph.as_bytes()).map_err(|error| {
            failed(
                ExportErrorCode::WorkDirectoryUnavailable,
                Some(error.to_string()),
            )
        })?;
    }
    let outcome = run(ffmpeg, &probe_arguments(), work.path(), stop);
    // A Stop wins over every other answer: the run that it ended reports a timeout, or a failure of
    // the killed process.
    if canceled() {
        return Err(failed(ExportErrorCode::Canceled, None));
    }
    let outcome = outcome
        .map_err(|error| failed(ExportErrorCode::FfmpegSpawnFailed, Some(error.to_string())))?;
    match outcome.status {
        CommandStatus::Exited { success: true, .. } => {}
        CommandStatus::Exited { .. } => {
            let detail = stderr_tail(&outcome.stderr, PROBE_DETAIL_LIMIT);
            return Ok(FrontGraphSupport::Unsupported(detail));
        }
        CommandStatus::TimedOut => {
            return Err(failed(
                ExportErrorCode::FfmpegProcessFailed,
                Some(format!(
                    "the probe of the graph in front timed out after {} s",
                    PROBE_TIMEOUT.as_secs()
                )),
            ));
        }
    }
    // The key was read before the run, so a binary replaced during it keeps the answer under its
    // old identity, which no later job matches.
    if let Some(key) = key {
        let mut known = memo.lock().unwrap_or_else(PoisonError::into_inner);
        known.retain(|known| known.0 != key.0);
        known.push(key);
    }
    Ok(FrontGraphSupport::Supported)
}

#[cfg(test)]
pub(crate) mod tests;
