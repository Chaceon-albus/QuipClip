//! Assemble ADR 014's `ffmpeg` command line, and refuse one that does not fit the platform's limit.
//!
//! [`build_arguments`] is pure: it reads a finished [`ExportPlan`], the name of its graph file, and
//! the reserved output path, and it returns the argument vector verbatim. It spawns nothing, opens
//! nothing, and reads no clock, so every rule ADR 014 settled about the command is testable
//! without ffmpeg installed -- which is what the pinned-vector tests do, exactly as
//! [`crate::ffmpeg::capabilities::smoke`]'s tests pin ADR 006's two smoke commands verbatim.
//!
//! Five of ADR 014's rules live here and nowhere else.
//!
//! - **`-copyts` is set once, before the first input.** Measurement 18 found the option
//!   global: one instance gives raw source PTS on every input, which is the timestamp domain
//!   the plan's `trim` boundaries live in. A second instance changes nothing except the length
//!   of the command line.
//! - **`-y` is mandatory.** [`super::output::PendingOutput`] reserves the output path by
//!   *creating* the file, so the path exists, and holds zero bytes, before ffmpeg starts.
//!   Without `-y` ffmpeg prints `File '<path>' already exists. Exiting.` -- and **exits zero**,
//!   because fftools maps `AVERROR_EXIT` to exit code 0. A caller that read only the exit
//!   status would then rename that zero-byte reservation over the user's video. `output.rs`
//!   documents the measurement; this module is the one that has to act on it.
//! - **`-f <muxer>` is mandatory.** The reserved name ends in `.tmp-<pid>-<sequence>`, not in
//!   `.mp4`, so ffmpeg has no extension to infer a muxer from. [`Container::Mkv`] selects the
//!   muxer named `matroska`, not `mkv`; the other two names match their enum variants, except
//!   that an audio-only export of a MOV preset writes an `.m4a` through the `mp4` muxer (see
//!   `muxer_of`).
//! - **An input `-ss` is omitted, never zeroed.** ADR 014's "The seek" section clamps a negative
//!   seek at zero and reports it as [`None`], and measurement 7 records that the legacy trailing
//!   `-ss 0` idiom has had no effect since ffmpeg 2.1. A literal zero would be dead weight, so
//!   an input whose [`seek_seconds`](super::PlannedSegment::seek_seconds) is `None` carries no
//!   `-ss` at all. The output `-ss` of a copy of the audio is not that seek, and it is written at
//!   zero too ([`build_copy_arguments`], ADR 048).
//! - **The graph is in a file.** Since ADR 055, the encoder and the audio process read their graphs
//!   from files in the work directory of the export, and a command carries the option and the
//!   name of the file: `-/filter_complex encoder.graph` on FFmpeg 7.0 and later, and
//!   `-filter_complex_script encoder.graph` on older builds. ADR 014 measurement 13 found no single
//!   spelling that every build reads, so the probe of [`super::graph_file`] chooses one of the two.
//!   The command line no longer grows with the chains of the graph. A graph in front of an input
//!   is in a file of its own, and the command names it for each such input (ADR 098,
//!   [`super::front_graph`]).
//!
//! Without the graph, the command holds the fixed arguments and the inputs, and the inputs decide
//! its length. The inputs come from an [`InputAssignment`] of [`super::inputs`], which the caller
//! passes to the graph builder and to this module alike: no command here is measured to choose
//! them. The tests prove that every assignment fits the Windows budget: no assignment holds
//! more than [`MAX_EXPORT_INPUTS`](super::inputs::MAX_EXPORT_INPUTS) inputs, and the widest command
//! of that many inputs fits. [`check_command_line`] still refuses a longer command before it
//! spawns, as a guard that the tests make unreachable. See [`WINDOWS_COMMAND_LINE_LIMIT`] for the
//! budget.
//!
//! No step here uses floating point. A seek reaches ffmpeg as an exact decimal expansion of the
//! plan's [`Rational`], truncated at ffmpeg's own microsecond resolution; the private
//! `render_seek` has the rounding rule and its one-sided guarantee.

use super::flv_input::{FlvInput, InputSlice};
use super::frame::{frame_graph, FrameInput, FramePlan};
use super::front_graph::{front_graph_name, DROP_CALCULATED_TIMES, FRONT_GRAPH_FLAG};
use super::graph::{build_filter_graph, build_video_graph, input_layout};
use super::graph_file::GraphFile;
use super::inputs::InputAssignment;
use super::{CopiedAudio, ExportPlan, PlannedAudio, PlannedVideo, SourceFit};
use crate::settings::{Container, OptionStream, PresetOption, Quality, QualityKind};
use crate::time::Rational;
use std::path::Path;

/// The process-level flags every export command opens with, in ADR 014's order.
///
/// `-nostdin` comes from ADR 004: a child that can read the terminal can also block on a
/// prompt nobody will answer. `-progress pipe:1 -nostats` is what makes
/// [`super::progress::ProgressReader`] work at all -- without it stdout carries nothing to
/// parse and every snapshot stays empty. `-y` is the mandatory overwrite flag this module's
/// documentation describes.
const PROCESS_FLAGS: [&str; 8] = [
    "-nostdin",
    "-hide_banner",
    "-loglevel",
    "error",
    "-progress",
    "pipe:1",
    "-nostats",
    "-y",
];

/// The number of decimal places [`render_seek`] renders a seek position with.
///
/// ffmpeg parses a duration argument into `AV_TIME_BASE` units, and `AV_TIME_BASE` is
/// 1000000, so a seventh decimal digit cannot change where the seek lands. This is a limit on
/// the *spelling*, not on the arithmetic: the value itself stays an exact [`Rational`] until
/// this last step, per ADR 002.
const SEEK_DECIMALS: u32 = 6;

/// The hard limit Windows places on one command line, in characters, from `CreateProcessW`'s
/// documented maximum for `lpCommandLine`.
///
/// This is the number ADR 014's "The graph shape" section budgets against, and the reason
/// [`super::inputs::MAX_EXPORT_INPUTS`] exists. It is *not* the 8191-character limit of
/// `cmd.exe`: the renderer spawns ffmpeg directly, with no shell in between.
pub const WINDOWS_COMMAND_LINE_LIMIT: usize = 32_767;

/// The `ARG_MAX` of macOS, in bytes, as `getconf ARG_MAX` reports it.
///
/// This limit covers the arguments *and* the environment block together, and `execve` charges
/// for both plus its own per-string overhead, so it is a ceiling rather than a spawnable size:
/// measured with a 4463-byte environment, the largest argument block that actually execs is
/// 1043694 bytes, which is below [`UNIX_COMMAND_LINE_BUDGET`]. A command sized exactly to that
/// budget would therefore fail with `E2BIG` on macOS.
///
/// Nothing reaches it. [`super::inputs::MAX_EXPORT_INPUTS`] holds the widest command the settings
/// permit below the Windows budget, more than 30 times smaller, so this constant is a real platform
/// number for the platform rather than a bound the renderer ever tests. The inputs of an export do
/// not depend on the platform: macOS and Windows open the same inputs for the same pieces.
pub const UNIX_ARGUMENT_LIMIT: usize = 1_048_576;

/// Bytes held back from the platform limit for everything this module cannot see.
///
/// The command line the operating system counts also carries the ffmpeg executable path as
/// argument zero, which [`super::process::ExportProcessRequest`] supplies and this module
/// never sees, plus whatever quoting the standard library's spawn code adds around it. 1 KiB
/// is four times the 260 characters Windows allows a non-extended path, so it covers argument
/// zero several times over.
///
/// On Windows the environment does *not* come out of this budget: `CreateProcessW` measures
/// `lpEnvironment` against its own separate 32767-character maximum, so 1 KiB against the
/// command line is the whole of what this holds back. On macOS the environment *is* charged to
/// the same `ARG_MAX`, and 1 KiB does not cover a real one; see [`UNIX_ARGUMENT_LIMIT`] for why
/// that shortfall stays theoretical.
const COMMAND_LINE_HEADROOM_BYTES: usize = 1_024;

/// The bytes one argument adds to the assembled command line beyond its own content.
///
/// One separating space, and two quotation marks for the arguments that need them -- the
/// source path and the output path can. Charging every argument for quoting
/// it may not need keeps the estimate on the safe side of the real command line, which is the
/// only side that matters for a budget.
const ARGUMENT_OVERHEAD_BYTES: usize = 3;

/// What one command line may occupy on Windows, after the headroom.
///
/// This constant exists separately from [`COMMAND_LINE_BUDGET`] so a test can assert the
/// Windows property while running on macOS. That is not a convenience: the developers and CI
/// of this project run on macOS, whose limit is 32 times larger, so a budget test written
/// against the host platform's own number would pass on every machine that ever runs it and
/// prove nothing about the platform the limit belongs to.
pub const WINDOWS_COMMAND_LINE_BUDGET: usize =
    WINDOWS_COMMAND_LINE_LIMIT - COMMAND_LINE_HEADROOM_BYTES;

/// What one command line may occupy on macOS, after the headroom.
pub const UNIX_COMMAND_LINE_BUDGET: usize = UNIX_ARGUMENT_LIMIT - COMMAND_LINE_HEADROOM_BYTES;

/// The command-line budget of the platform this build runs on.
///
/// The export runs on the machine that plans it, so the host's own limit is the right one.
#[cfg(windows)]
pub const COMMAND_LINE_BUDGET: usize = WINDOWS_COMMAND_LINE_BUDGET;

/// The command-line budget of the platform this build runs on.
///
/// The export runs on the machine that plans it, so the host's own limit is the right one.
#[cfg(not(windows))]
pub const COMMAND_LINE_BUDGET: usize = UNIX_COMMAND_LINE_BUDGET;

/// Refuse `arguments` when they are longer than [`COMMAND_LINE_BUDGET`], the budget of this
/// platform, with a detail that names both lengths.
///
/// The inputs of a command come from [`super::inputs::assign_inputs`], and the tests of this
/// module prove that the widest command of every assignment fits the Windows budget, with paths of
/// at most `MAX_PATH` characters. So this refuses a command with many inputs and longer paths. It
/// also refuses one with about [`super::inputs::MAX_EXPORT_INPUTS`] inputs, most of them of FLV
/// files above 10 TB whose picture size changes (ADR 101). It is the guard of ADR 055 for what the
/// tests cannot see. A command that does not start must fail with a cause, not with an error of the
/// operating system. `commands::export` reports the refusal as `ffmpegSpawnFailed` with this detail.
///
/// Windows counts the characters of a command line, and macOS counts its bytes ([`Unit`]).
///
/// # Errors
///
/// The detail, when the command is too long.
pub fn check_command_line(arguments: &[String]) -> Result<(), String> {
    let unit = if cfg!(windows) {
        Unit::Characters
    } else {
        Unit::Bytes
    };
    check_command_line_within(arguments, COMMAND_LINE_BUDGET, unit)
}

/// What a platform counts in a command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unit {
    /// The UTF-16 code units of Windows. A path of `MAX_PATH` characters has that many of them in
    /// each language, and up to three times as many bytes.
    Characters,
    /// The bytes of macOS.
    Bytes,
}

impl Unit {
    /// The length of `arguments` on a command line, with [`ARGUMENT_OVERHEAD_BYTES`] for each. The
    /// characters of the overhead have one byte.
    fn length(self, arguments: &[String]) -> usize {
        match self {
            Self::Characters => arguments
                .iter()
                .map(|argument| argument.encode_utf16().count() + ARGUMENT_OVERHEAD_BYTES)
                .sum(),
            Self::Bytes => command_line_length(arguments),
        }
    }
}

/// [`check_command_line`] against an explicit budget and unit, so a test can ask the question with a
/// small budget, and for the other platform.
fn check_command_line_within(
    arguments: &[String],
    budget: usize,
    unit: Unit,
) -> Result<(), String> {
    let length = unit.length(arguments);
    if length > budget {
        let unit = match unit {
            Unit::Characters => "characters",
            Unit::Bytes => "bytes",
        };
        return Err(format!(
            "the command line needs {length} {unit}, over the budget of {budget}"
        ));
    }
    Ok(())
}

/// The graph of the encoder of `plan` with the inputs of `inputs`: [`build_video_graph`] when the
/// audio has its own process of ADR 043, and the graph of one process, [`build_filter_graph`],
/// otherwise. A plan
/// that copies its audio has no [`ExportPlan::audio`], so [`build_filter_graph`] renders the graph
/// of its video alone, whether a copy process runs beside the encoder or not (ADR 048).
#[must_use]
pub fn encoder_graph(plan: &ExportPlan, inputs: &InputAssignment) -> String {
    if plan.separate_audio_process() {
        build_video_graph(plan, inputs)
    } else {
        build_filter_graph(plan, inputs)
    }
}

/// The number of bytes an assembled argument vector occupies on a command line.
///
/// For a command in ASCII, this is also the number of characters that Windows counts ([`Unit`]). For
/// another one, Windows counts fewer.
pub(crate) fn command_line_length(arguments: &[String]) -> usize {
    arguments
        .iter()
        .map(|argument| argument.len() + ARGUMENT_OVERHEAD_BYTES)
        .sum()
}

/// Build the complete ffmpeg argument vector for `plan`, in ADR 014's order.
///
/// `graph` names the file in the work directory that holds the string [`encoder_graph`] returned
/// for these same `inputs` (ADR 055). The command carries the option of the probe and the name of the
/// file, as two arguments, and never the graph itself. `output` is the reserved temporary path
/// [`super::output::PendingOutput::path`] returns, **not** the destination of the export, which the
/// plan does not hold: ffmpeg writes the reservation, and the rename that publishes the
/// destination happens after this process has exited.
///
/// The vector excludes the executable itself. [`super::process::ExportProcessRequest`] carries
/// the ffmpeg path separately, exactly as [`std::process::Command`] does.
///
/// # Preconditions
///
/// `plan.segments` must not be empty, and `inputs` must be the assignment that the graph in the
/// file `graph` was rendered with.
/// [`super::plan::build_plan`] rejects an empty request with
/// [`ExportErrorCode::NoSegments`](super::ExportErrorCode::NoSegments), so an empty plan cannot
/// arise from it, and a debug assertion catches a hand-built one: it would produce a command
/// with no `-i` at all. Two assignments can disagree about how many `-i` arguments the graph's
/// input labels refer to, so mismatching them produces a command ffmpeg rejects while parsing
/// the graph.
///
/// # Video
///
/// `-map "[v]"`, `-c:v`, `-pix_fmt`, and the quality flags appear exactly when
/// [`ExportPlan::video`] is [`Some`], which is exactly when [`build_filter_graph`] writes a
/// `[v]` output label. [`super::plan::build_plan`] plans video for every export that writes
/// it, so every such command carries them all, and an audio-only command carries none of them.
///
/// The order for the video stream is `-c:v <encoder> -pix_fmt <format>`, then the quality
/// flags, then each encoder option of the preset as `-<name>:v <value>`. The audio stream
/// follows the same pattern: `-c:a`, `-frame_size:a` for `flac` and `wavpack` when they read the
/// graph (ADR 099), `-b:a` when the preset holds a bitrate, then each `-<name>:a <value>`.
///
/// A plan without video also changes the muxer. An audio-only export writes an audio file, an
/// `.m4a` beside an MP4 or a MOV preset and an `.mka` beside an MKV preset. The frontend will
/// name the destination with that extension; this module never renames it. See [`muxer_of`]
/// for the choice.
///
/// # Audio
///
/// A `-map` of the audio and an audio encoder appear exactly when [`ExportPlan::audio`] is
/// [`Some`], and the copy below is the one other case that maps audio. For
/// a plan of one process, the map is `-map "[a]"`, and for every plan
/// [`super::plan::build_plan`] produces, [`build_filter_graph`] then writes an `[a]` output
/// label. (The two can only disagree for a hand-built plan that carries an audio stream but leaves
/// a segment without ticks; `build_filter_graph` documents that case, and a debug assertion there
/// is what reports it.) For a plan whose audio has its own process
/// ([`ExportPlan::separate_audio_process`]), the command opens `-f wav -i pipe:0` after the
/// inputs of the source, and the map is `-map <n>:a`, the audio of that pipe, outside the graph
/// (ADR 043). Neither the audio encoder name nor an audio bitrate reaches the command line
/// otherwise.
///
/// A plan with video that copies its audio ([`ExportPlan::separate_copy_process`]) opens
/// `-f nut -i pipe:0` in the same place, maps `-map <n>:a`, takes the tags of that stream from
/// the stream of the source (`-map_metadata:s:a:0 0:s:<index>`), and writes `-c:a copy` after the
/// video flags, with `-bsf:a aac_adtstoasc` for AAC from MPEG-TS (ADR 048). Its graph is the graph
/// of a plan without audio, and the command carries no output `-ss`, `-to`, `-t` or `-shortest`:
/// the copy process ends the stream, and the encoder reads `pipe:0` to its end. A plan without
/// video that copies its audio has no graph, and [`build_copy_arguments`] writes its command.
///
/// `-b:a <n>k` follows the encoder when the audio part also carries a
/// [`super::PlannedAudio::bitrate`] (ADR 023). [`Quality`] still describes the video stream
/// only. With no bitrate the audio encoder runs at its own default, which is what every export
/// did before ADR 023, so an older preset renders the same vector as before. This writes the
/// flag for any encoder, lossless ones included: ADR 023 leaves the knowledge of which encoders
/// take no bitrate to the editor, which clears the value for them.
///
/// # Chapters
///
/// Every command carries `-map_chapters -1` once, after the last `-map` option and before the
/// encoder arguments, so the output has no chapter (ADR 068). See [`push_no_chapters`].
#[must_use]
pub fn build_arguments(
    plan: &ExportPlan,
    inputs: &InputAssignment,
    graph: GraphFile<'_>,
    output: &Path,
) -> Vec<String> {
    debug_assert!(
        !plan.segments.is_empty(),
        "an export plan must carry at least one segment"
    );

    let mut arguments: Vec<String> = PROCESS_FLAGS
        .iter()
        .map(|flag| (*flag).to_owned())
        .collect();

    // One `-copyts`, before every input, for all of them. ADR 014 measurement 18: the option is
    // global, so a copy on each input would buy nothing but bytes -- about a kilobyte of them at
    // the most inputs a command opens.
    arguments.push("-copyts".to_owned());

    debug_assert!(
        plan.audio.is_none() || plan.copied_audio.is_none(),
        "a plan encodes its audio or copies it, never both"
    );
    debug_assert!(
        plan.video.is_some() || plan.copied_audio.is_none(),
        "the copy of an export without video has no graph; build_copy_arguments writes it"
    );

    let reads = if plan.video.is_some() {
        InputReads::Video
    } else {
        InputReads::Audio
    };
    let inputs = push_inputs(&mut arguments, plan, inputs, reads);
    // The audio of an export whose audio has its own process arrives as a WAV stream on stdin
    // (ADR 043), and copied packets arrive as a NUT stream (ADR 048). The pipe follows the inputs
    // of the source, so the graph's input numbers do not move. `-f` is necessary: a pipe has no
    // name to infer a demuxer from.
    if plan.separate_audio_process() {
        push_pair(&mut arguments, "-f", AUDIO_PIPE_FORMAT);
        push_pair(&mut arguments, "-i", "pipe:0");
    } else if plan.separate_copy_process() {
        push_pair(&mut arguments, "-f", COPY_PIPE_FORMAT);
        push_pair(&mut arguments, "-i", "pipe:0");
    }

    push_pair(&mut arguments, graph.option.flag(), graph.name);
    if plan.video.is_some() {
        push_pair(&mut arguments, "-map", "[v]");
    }
    if plan.audio.is_some() {
        // The audio of the pipe goes to the encoder without a filter. Its samples already have the
        // rate and the layout of the preset, and the graph of the encoder reads no audio input.
        let audio = if plan.separate_audio_process() {
            format!("{inputs}:a")
        } else {
            "[a]".to_owned()
        };
        push_pair(&mut arguments, "-map", &audio);
    } else if plan.separate_copy_process() {
        push_pair(&mut arguments, "-map", &format!("{inputs}:a"));
        // The tags of the copied stream come from the stream of the source, not from the pipe.
        // The NUT demuxer reads no tag value of 1024 bytes or more, and it then drops that tag and
        // each later tag of the stream (ADR 048, changed on 2026-11-23). A plan that copies has
        // one piece, so input 0 is its source, opened as the copy process opens it.
        debug_assert_eq!(inputs, 1, "a plan that copies its audio has one input");
        if let Some(copied) = plan.copied_audio.as_ref() {
            push_pair(
                &mut arguments,
                "-map_metadata:s:a:0",
                &format!("0:s:{}", copied.stream_index),
            );
        }
    }

    push_no_chapters(&mut arguments);

    // The encoder of a plan of silence keeps the options of the graph when it reads the pipe (ADR 102).
    // Its whole audio can be shorter than one block that the encoder accepts.
    let origin = if plan.separate_audio_process() && plan.reads_audio_stream() {
        AudioOrigin::Pipe
    } else {
        AudioOrigin::Graph
    };
    push_encoder_arguments(
        &mut arguments,
        plan.video.as_ref(),
        plan.audio.as_ref(),
        origin,
    );
    if let Some(copied) = plan.copied_audio.as_ref() {
        push_copy_codec(&mut arguments, copied);
    }
    push_muxer_arguments(&mut arguments, plan.container, plan.video.is_some());
    arguments.push(path_argument(output));
    arguments
}

/// Build the argument vector of the audio process of `plan` (ADR 043). `graph` names the file
/// that holds the graph [`super::graph::build_audio_graph`] rendered with `inputs` (ADR 055).
///
/// The process opens the inputs of `inputs` whose pieces read an audio stream, with the seeks and
/// the FLV slices with which the encoder opens them, maps the `[a]` of its graph,
/// and writes it to its stdout as 32-bit float PCM in WAV, which the encoder reads as `pipe:0`.
/// A second output maps the stand-in video `[pv]` to the `null` muxer, which writes nothing and
/// opens no file, so the stdout carries the WAV stream alone. That output, and not a `nullsink` in
/// the graph, keeps the audio in step; see [`super::graph::build_audio_graph`].
///
/// - The flags differ from [`PROCESS_FLAGS`] on purpose. `-progress pipe:1` would write the
///   progress text into the stdout that carries the audio, and only the encoder's progress
///   counts. `-y` has no file to overwrite.
/// - `pcm_f32le` holds every sample of the `fltp` that the chains end in without a change.
/// - WAV is the one container of the three measured that keeps a channel layout through the pipe,
///   in its channel mask. NUT and Matroska reported `5.1(side)` as `unknown` on the other side,
///   and WAV gave it back, on FFmpeg 9.0.2. A stereo or mono stream arrives as 2 or 1 channels of
///   no layout, and the encoder writes them as stereo and mono again, so the output headers did
///   not change. A layout that no mask names, such as `downmix` or `22.2`, arrives without its
///   names (ADR 043). A WAV stream on a pipe has no length in its header, and the reader reads it
///   to its end: a pipe of 4.6 GB, 25 min of 7.1 at 96 kHz, arrived whole.
/// - The process writes the audio at the length of the export. The encoder therefore reads its
///   `pipe:0` to the end, which [`super::ExportProcessRequest::audio_arguments`] requires: no
///   `-shortest` and no output `-t` here or in the encoder.
#[must_use]
pub fn build_audio_arguments(
    plan: &ExportPlan,
    inputs: &InputAssignment,
    graph: GraphFile<'_>,
) -> Vec<String> {
    build_audio_arguments_at(plan, inputs, graph, None)
}

/// [`build_audio_arguments`], with the output option `-ar <sample_rate>` on the WAV output when
/// `sample_rate` is given. A recognition of speech (ADR 085) asks for 16000 Hz: FFmpeg then
/// converts the audio after the graph, so after `concat`, and the WAV keeps the channels of the
/// export. `None` gives the command of [`build_audio_arguments`].
#[must_use]
pub fn build_audio_arguments_at(
    plan: &ExportPlan,
    inputs: &InputAssignment,
    graph: GraphFile<'_>,
    sample_rate: Option<u32>,
) -> Vec<String> {
    let mut arguments = audio_pipe_arguments(plan, inputs, graph, sample_rate);
    // The stand-in video, to an output that discards it. `rawvideo` is the encoder every build
    // has, and its frames are 2x2 pixels.
    push_pair(&mut arguments, "-map", "[pv]");
    push_pair(&mut arguments, "-c:v", "rawvideo");
    push_pair(&mut arguments, "-f", "null");
    arguments.push("-".to_owned());
    arguments
}

/// The command of the measurement of an export without video (ADR 061): the inputs and the
/// graph of the one process of that export ([`encoder_graph`]), with its `[a]` written to stdout
/// as the audio process writes it. The measurement then reads the audio that this graph gives to
/// the encoder of the export.
///
/// There is one exception (ADR 098). An export to `libmp3lame` whose audio has more than two
/// channels can name `stereo` at the end of its chains or in its graphs in front, because this
/// encoder takes no more channels. The measurement runs no encoder, so its plan names no such
/// layout ([`super::plan::PlanRequest::destination`]). It then reads the audio in the layout of the
/// marked parts, in front of the downmix.
///
/// The plan must have no video. With video, the measurement runs [`build_audio_arguments`], the
/// command of the audio process itself.
#[must_use]
pub fn build_measurement_arguments(
    plan: &ExportPlan,
    inputs: &InputAssignment,
    graph: GraphFile<'_>,
) -> Vec<String> {
    build_measurement_arguments_at(plan, inputs, graph, None)
}

/// [`build_measurement_arguments`], with the output option `-ar <sample_rate>` on the WAV output
/// when `sample_rate` is given, as [`build_audio_arguments_at`] adds it.
#[must_use]
pub fn build_measurement_arguments_at(
    plan: &ExportPlan,
    inputs: &InputAssignment,
    graph: GraphFile<'_>,
    sample_rate: Option<u32>,
) -> Vec<String> {
    debug_assert!(
        plan.video.is_none(),
        "with video, the measurement runs the audio process itself"
    );
    audio_pipe_arguments(plan, inputs, graph, sample_rate)
}

/// The arguments that write the `[a]` of `graph` to stdout as 32-bit float PCM in WAV: the flags,
/// the inputs of the pieces that read an audio stream, the graph file, and the WAV output. The
/// command of the audio process adds its output of the stand-in video
/// ([`build_audio_arguments`]), and the command of the measurement of an export without video
/// adds nothing ([`build_measurement_arguments`]). `sample_rate` adds the output option `-ar`
/// after the codec, so FFmpeg converts the `[a]` of the graph to that rate.
fn audio_pipe_arguments(
    plan: &ExportPlan,
    inputs: &InputAssignment,
    graph: GraphFile<'_>,
    sample_rate: Option<u32>,
) -> Vec<String> {
    debug_assert!(
        !plan.segments.is_empty(),
        "an export plan must carry at least one segment"
    );
    let mut arguments: Vec<String> = AUDIO_PROCESS_FLAGS
        .iter()
        .map(|flag| (*flag).to_owned())
        .collect();
    arguments.push("-copyts".to_owned());
    push_inputs(&mut arguments, plan, inputs, InputReads::Audio);
    push_pair(&mut arguments, graph.option.flag(), graph.name);
    push_pair(&mut arguments, "-map", "[a]");
    // No metadata of the source in the WAV header. FFmpeg writes the metadata of the first input,
    // with its own `ISFT` tag, in a `LIST` chunk. On a pipe it writes the size of that chunk only
    // when the whole chunk fits in its output buffer. A long title then leaves the size
    // `0xFFFFFFFF`, and the WAV demuxer of the encoder refuses the stream (ADR 043, as amended by
    // ADR 061). The `ISFT` tag alone is short.
    push_pair(&mut arguments, "-map_metadata", "-1");
    push_pair(&mut arguments, "-c:a", AUDIO_PIPE_CODEC);
    if let Some(rate) = sample_rate {
        push_pair(&mut arguments, "-ar", &rate.to_string());
    }
    push_pair(&mut arguments, "-f", AUDIO_PIPE_FORMAT);
    arguments.push("pipe:1".to_owned());
    arguments
}

/// The flags the command of the audio process opens with: [`PROCESS_FLAGS`] without
/// `-progress pipe:1` and without `-y`. See [`build_audio_arguments`].
const AUDIO_PROCESS_FLAGS: [&str; 5] =
    ["-nostdin", "-hide_banner", "-loglevel", "error", "-nostats"];

/// The flags the command of the Export Frame action opens with (ADR 069): [`PROCESS_FLAGS`]
/// without `-progress pipe:1`, because no part of the command reads progress. `-y` stays: the
/// temporary file exists before FFmpeg starts, as for an export ([`super::output`]).
const FRAME_PROCESS_FLAGS: [&str; 6] = [
    "-nostdin",
    "-hide_banner",
    "-loglevel",
    "error",
    "-nostats",
    "-y",
];

/// Build the argument list of the one FFmpeg process of the Export Frame action (ADR 069), which
/// decodes the frame of `plan` and writes it to `output` as one PNG picture.
///
/// The input is the input of an export: `-copyts`, then the file with the input seek of ADR 014,
/// or with no seek when there is none ([`push_seek`]), or the FLV input of ADR 046 with no seek.
/// The graph is [`frame_graph`], and the output part is
/// `-map [v] -frames:v 1 -c:v png -f image2 -update 1 <output>`. `-f image2` is necessary: the
/// temporary name does not end in `.png`, so FFmpeg cannot infer a muxer from it, as for an
/// export. `-update 1` writes the one picture to that name, with no number in it.
///
/// The graph is short, so it stays on the command line, and the command needs no graph file.
#[must_use]
pub fn build_frame_arguments(plan: &FramePlan, output: &Path) -> Vec<String> {
    let mut arguments: Vec<String> = FRAME_PROCESS_FLAGS
        .iter()
        .map(|flag| (*flag).to_owned())
        .collect();
    arguments.push("-copyts".to_owned());
    match &plan.input {
        FrameInput::File { seek_seconds } => {
            push_seek(&mut arguments, *seek_seconds);
            push_input(&mut arguments, &plan.source);
        }
        FrameInput::Flv { url } => push_pair(&mut arguments, "-i", url),
    }
    push_pair(&mut arguments, "-filter_complex", &frame_graph(plan));
    push_pair(&mut arguments, "-map", "[v]");
    push_pair(&mut arguments, "-frames:v", "1");
    push_pair(&mut arguments, "-c:v", "png");
    push_pair(&mut arguments, "-f", "image2");
    push_pair(&mut arguments, "-update", "1");
    arguments.push(path_argument(output));
    arguments
}

/// The codec of the audio in the pipe from the audio process to the encoder.
pub(super) const AUDIO_PIPE_CODEC: &str = "pcm_f32le";

/// The container of the audio in the pipe from the audio process to the encoder.
const AUDIO_PIPE_FORMAT: &str = "wav";

/// The container of the packets in the pipe from the copy process to the encoder (ADR 048).
///
/// NUT keeps the timestamps of the packets in the time base of the stream, so the encoder writes
/// them exactly as the copy process moved them. Matroska rounds them to milliseconds. NUT gives E-AC-3 the codec
/// of AC-3 on the other side, and the `mp4` muxer then refuses it, so E-AC-3 is not copied (ADR 048
/// measurement 7).
const COPY_PIPE_FORMAT: &str = "nut";

/// The bitstream filter that converts AAC from ADTS to the configuration MP4 and Matroska store.
const ADTS_TO_ASC_FILTER: &str = "aac_adtstoasc";

/// Where the command of [`build_copy_arguments`] writes the packets that it copies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyOutput<'a> {
    /// The stdout of the copy process of an export with video, as NUT, which the encoder reads as
    /// its `pipe:0` ([`ExportPlan::separate_copy_process`]).
    Pipe,
    /// The output file of an export without video: the reserved temporary path that
    /// [`super::output::PendingOutput::path`] returns.
    File(&'a Path),
}

/// Build the argument vector of the command that copies the audio packets of `plan` (ADR 048), or
/// [`None`] when the plan copies no audio ([`ExportPlan::copied_audio`]).
///
/// The command opens the input of the one segment as the encoder does, with the same seek or the
/// same FLV slice, and maps the audio stream by its absolute index with `-c:a copy`. It has no
/// filter graph. The cut is an output `-ss` and `-to` at the absolute In and Out points:
///
/// - Under `-copyts`, an output `-ss` drops the packets whose decoding time is before it, and
///   moves the timestamps of the rest back by it. `-to` ends the output at the first packet whose
///   decoding time is at or after it. Where the source audio covers the segment, the audio of the
///   output therefore starts and ends within one packet of the In and the Out point, at the place
///   it holds in the source (ADR 048 measurements 3 and 4). The plan copies only such a segment.
/// - The output `-ss` is written at an In point of zero too, unlike the input seek of ADR 014. It
///   then drops the priming packet of AAC, whose timestamp is negative (measurement 5).
/// - ADR 046 measurement 6 found that an output `-t` under `-copyts` writes no frames. An output
///   `-ss` with `-to` reads both on the timeline of the source, so the cut works (measurement 3).
///
/// For [`CopyOutput::Pipe`], the flags are those of the audio process of ADR 043, and the command
/// writes NUT to its stdout: no `-progress pipe:1`, which would write text into that stdout, and no
/// `-y`. It copies no tags of the source (`-map_metadata -1`). The encoder ([`build_arguments`])
/// reads the stream as `pipe:0`, takes the tags of the stream from the source, and converts AAC
/// from ADTS where the plan asks, because the muxer of the output file needs the result.
///
/// For [`CopyOutput::File`], the command is the whole export of a plan without video: the flags of
/// every export command, `-map_chapters -1` after the map (ADR 068, [`push_no_chapters`]), the
/// conversion from ADTS, and the muxer of an audio-only export ([`muxer_of`]). The command of the
/// pipe has no `-map_chapters`.
///
/// # Panics
///
/// In a debug build, when the plan has more than one segment or also encodes audio, or when
/// `output` does not match the plan: [`CopyOutput::Pipe`] for a plan with video, and
/// [`CopyOutput::File`] for a plan without it.
#[must_use]
pub fn build_copy_arguments(plan: &ExportPlan, output: CopyOutput<'_>) -> Option<Vec<String>> {
    let copied = plan.copied_audio.as_ref()?;
    debug_assert!(
        plan.segments.len() == 1,
        "an export copies the audio of one segment only"
    );
    debug_assert!(
        plan.audio.is_none(),
        "a plan encodes its audio or copies it, never both"
    );
    debug_assert!(
        matches!(output, CopyOutput::Pipe) == plan.video.is_some(),
        "a copy with video writes to the pipe, and a copy without video writes the file"
    );

    let flags: &[&str] = match output {
        CopyOutput::Pipe => &AUDIO_PROCESS_FLAGS,
        CopyOutput::File(_) => &PROCESS_FLAGS,
    };
    let mut arguments: Vec<String> = flags.iter().map(|flag| (*flag).to_owned()).collect();
    arguments.push("-copyts".to_owned());
    let sources: Vec<usize> = plan.segments.iter().map(|segment| segment.source).collect();
    push_inputs(
        &mut arguments,
        plan,
        &InputAssignment::one_per_piece(&sources),
        InputReads::Copy,
    );
    push_pair(
        &mut arguments,
        "-map",
        &format!("0:{}", copied.stream_index),
    );
    match output {
        CopyOutput::Pipe => {
            // No tags of the source on the pipe. The encoder takes the tags of the stream from the
            // source ([`build_arguments`]), and a tag value of 1024 bytes or more would only make
            // the NUT demuxer of the encoder write an error (ADR 048, changed on 2026-11-23).
            push_pair(&mut arguments, "-map_metadata", "-1");
            push_pair(&mut arguments, "-c:a", COPY_CODEC);
        }
        CopyOutput::File(_) => {
            push_no_chapters(&mut arguments);
            push_copy_codec(&mut arguments, copied);
        }
    }
    push_pair(&mut arguments, "-ss", &render_time(copied.start));
    push_pair(&mut arguments, "-to", &render_time(copied.end));
    match output {
        CopyOutput::Pipe => {
            push_pair(&mut arguments, "-f", COPY_PIPE_FORMAT);
            arguments.push("pipe:1".to_owned());
        }
        CopyOutput::File(path) => {
            // The file of a copy holds the audio alone.
            push_muxer_arguments(&mut arguments, plan.container, false);
            arguments.push(path_argument(path));
        }
    }
    Some(arguments)
}

/// The name of the codec that copies packets.
const COPY_CODEC: &str = "copy";

/// Append `-map_chapters -1`, the output option that writes no chapter (ADR 068).
///
/// Without it, FFmpeg copies the chapters of the first input that has chapters into the output, at
/// their times in the source. The input seek does not move them, and the length of the output does
/// not cut them. An MP4 or MOV output then also has a wrong duration in its movie header. Each
/// command that writes the output file carries the option. A command that writes into a pipe does
/// not: the encoder removes a chapter that the pipe carries.
fn push_no_chapters(arguments: &mut Vec<String>) {
    push_pair(arguments, "-map_chapters", "-1");
}

/// Append the codec of the copied audio for the command that writes the output file:
/// `-c:a copy`, and the conversion from ADTS when [`CopiedAudio::adts_to_asc`] asks for it.
fn push_copy_codec(arguments: &mut Vec<String>, copied: &CopiedAudio) {
    push_pair(arguments, "-c:a", COPY_CODEC);
    if copied.adts_to_asc {
        push_pair(arguments, "-bsf:a", ADTS_TO_ASC_FILTER);
    }
}

/// What a command takes from its inputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InputReads {
    /// The decoded video of every piece.
    Video,
    /// The packets of the audio of the one piece, without a decode (ADR 048).
    Copy,
    /// The decoded audio of the pieces whose chains read an audio stream.
    Audio,
}

/// The option of an input that tells FFmpeg whether it builds the filter graph again when the
/// pictures of a stream change their format. The value `0` keeps the graph. The option needs the
/// stream in its name ([`push_inputs`]).
pub(super) const KEEP_GRAPH_FLAG: &str = "-reinit_filter";

/// Append the inputs of `inputs` that the command reads, and return how many there are.
///
/// The inputs are those of [`input_layout`], which the graph of the same command reads: with
/// [`InputReads::Audio`], only those of the pieces whose chains read an audio stream (ADR 053), and
/// otherwise every input. Each input opens its source with the seek of its earliest piece, or with the
/// FLV slice of that piece. Both come from the input of the assignment, not from the pieces the
/// command reads, so every process that opens an input opens it the same way.
///
/// The encoder and the audio process open the same kind of inputs. A process that reads the
/// audio of a source and one that reads its video each read from the keyframe in front of the
/// seek, so the same seeks serve both.
///
/// With [`InputReads::Video`], an input of a source whose pictures change has `-reinit_filter:<v> 0`
/// in front of its `-i`, for the video stream `<v>` that the graph reads. FFmpeg then keeps the
/// graph at a change, and the chain fits each picture by its own size (ADR 101). With a new graph,
/// each chain would start again, and the output would lose pictures. An input in which the colors alone
/// change has the option only when one of its pieces lies across the change (ADR 105), or with an FFmpeg
/// that otherwise never ends (ADR 102). [`PlannedSegment::keeps_graph`] says so.
///
/// With [`InputReads::Audio`], the command filters the audio of its inputs. An input then has
/// [`DROP_CALCULATED_TIMES`] in front of its `-i` when its source needs it, for the stream that the
/// graph reads. Behind all inputs, the command names the graph in front of each input whose source
/// has one (ADR 098).
fn push_inputs(
    arguments: &mut Vec<String>,
    plan: &ExportPlan,
    inputs: &InputAssignment,
    reads: InputReads,
) -> usize {
    let layout = input_layout(plan, inputs, reads != InputReads::Audio);
    let mut fronts = Vec::new();
    for (number, input) in layout.inputs.iter().enumerate() {
        let source = &plan.sources[input.source];
        let mut pieces = inputs.inputs()[input.assigned].pieces.iter();
        let keeps_graph = pieces.any(|&piece| plan.segments[piece].keeps_graph)
            || matches!(source.fit, Some(SourceFit::EachPicture(_)));
        if reads == InputReads::Video && keeps_graph {
            let flag = format!("{KEEP_GRAPH_FLAG}:{}", source.video_stream_index);
            push_pair(arguments, &flag, "0");
        }
        let stream = source.audio.as_ref().filter(|_| reads == InputReads::Audio);
        let options = stream
            .filter(|stream| stream.drops_calculated_times)
            .map(|stream| {
                let flag = format!("-bsf:{}", stream.stream_index);
                [flag, DROP_CALCULATED_TIMES.to_owned()]
            });
        let options = options.into_iter().flatten();
        if stream.is_some_and(|stream| stream.front.is_some()) {
            fronts.push(front_graph_name(number));
        }
        push_source(arguments, plan, inputs, input.assigned, options);
    }
    for name in fronts {
        push_pair(arguments, FRONT_GRAPH_FLAG, &name);
    }
    layout.inputs.len()
}

/// Append the input `assigned` of `inputs`: its seek and its source, or its FLV slice. `options` are
/// the options of the input that come directly in front of its `-i`.
pub(super) fn push_source(
    arguments: &mut Vec<String>,
    plan: &ExportPlan,
    inputs: &InputAssignment,
    assigned: usize,
    options: impl IntoIterator<Item = String>,
) {
    let input = &inputs.inputs()[assigned];
    let source = &plan.sources[input.source].path;
    match flv_slice(plan, inputs, assigned) {
        Some((flv, slice)) => {
            arguments.extend(options);
            push_flv_input(arguments, flv, slice, source);
        }
        // The seek of the earliest piece of the input, which is its first piece in an
        // assignment of `assign_inputs`. This must be `input_seek_seconds`, not the seek of the
        // first piece of the plan: concat order need not match source order, so seeking to a
        // later piece would skip material an earlier one still needs.
        None => {
            push_seek(arguments, plan.input_seek_seconds(&input.pieces));
            arguments.extend(options);
            push_input(arguments, source);
        }
    }
}

/// The FLV input of the source of the input `assigned` of `inputs`, and the slice that this input
/// opens. `None` when the source has no FLV input, or no slice for the input, which
/// `commands::export` never makes.
///
/// [`FlvInput::slices`] holds one slice for each input of its source, in the order of the inputs,
/// so the slice of an input is at the number of inputs of the same source in front of it.
/// `commands::export` checks these slices with their heads before the export (ADR 046, ADR 055).
pub(super) fn flv_slice<'a>(
    plan: &'a ExportPlan,
    inputs: &InputAssignment,
    assigned: usize,
) -> Option<(&'a FlvInput, &'a InputSlice)> {
    let (in_front, input) = inputs.inputs().split_at(assigned);
    let source = input.first()?.source;
    let flv = plan.sources[source].flv_input.as_ref()?;
    let earlier = in_front.iter().filter(|input| input.source == source);
    Some((flv, flv.slices.get(earlier.count())?))
}

/// Append one FLV input of ADR 046: the head of `slice` and the slice of the source, joined with
/// the concat protocol, and no seek. FFmpeg runs in the work directory of the export, which holds
/// the heads, so the command names the head by its file name (ADR 055).
fn push_flv_input(arguments: &mut Vec<String>, flv: &FlvInput, slice: &InputSlice, source: &Path) {
    arguments.push("-i".to_owned());
    arguments.push(flv.url(slice, source));
}

/// Where the audio encoder of a command reads its audio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AudioOrigin {
    /// The filter graph of the same command. Its first frame can have almost any size: an In point
    /// can cut it to one sample, and a resampler makes the frames at its start shorter.
    ///
    /// The silence of [`ExportPlan::kept_silence_waits`] counts as this one too.
    Graph,
    /// The WAV pipe of the audio process ([`ExportPlan::separate_audio_process`]). The WAV demuxer
    /// divides the audio into frames of its own size. The encoders of [`BLOCK_SIZE_ENCODERS`]
    /// accept this size. Only an export whose whole audio is shorter than one such frame can have
    /// a first frame that is too short for them (ADR 099).
    Pipe,
}

/// The audio encoders that get the size of their blocks from [`BLOCK_SAMPLES`] when they read the
/// graph (ADR 099).
///
/// From version 9.0 on, FFmpeg gives an audio encoder the size of its first frame as its frame size.
/// Most encoders replace that size with their own. These two use it for the whole stream, and they
/// refuse a size outside of their limits: 16 to 65535 samples for `flac`, and 128 to 150000 for
/// `wavpack`. An export whose first frame had such a size failed with `invalid block size`.
const BLOCK_SIZE_ENCODERS: [&str; 2] = ["flac", "wavpack"];

/// The samples in each block of [`BLOCK_SIZE_ENCODERS`], as the value of the encoder option
/// `frame_size`. FFmpeg divides the audio into frames of this size, and only the last one can be
/// shorter.
///
/// Both encoders accept it. Without the option, versions of FFmpeg before 9.0 select the same size
/// for `flac` at 44100 Hz and 48000 Hz, at the default compression level. The streamable subset of
/// FLAC permits it at each rate.
const BLOCK_SAMPLES: &str = "4608";

/// Append the encoder arguments of each part a command writes: the video ones when `video` is
/// [`Some`], then the audio ones when `audio` is [`Some`], in the order [`build_arguments`]
/// documents.
///
/// `origin` says where the encoder reads its audio. An encoder of [`BLOCK_SIZE_ENCODERS`] that reads
/// the graph also gets the size of its blocks (ADR 099).
///
/// [`build_arguments`] calls this for an export, and the test of a preset on this machine
/// (`crate::ffmpeg::capabilities::preset_test`) calls it for its short encode, so the test
/// writes exactly the encoder flags an export of the same preset writes when its audio encoder
/// reads the pipe.
pub(crate) fn push_encoder_arguments(
    arguments: &mut Vec<String>,
    video: Option<&PlannedVideo>,
    audio: Option<&PlannedAudio>,
    origin: AudioOrigin,
) {
    if let Some(video) = video {
        push_pair(arguments, "-c:v", &video.encoder);
        // The graph already ends the video in this format. With the flag, ffmpeg reports an
        // encoder that cannot take the format with a warning, where the graph alone would let it
        // convert to a format of the encoder's own with no word. The export runs at
        // `-loglevel error`, so only a run at warning level, such as the test of a preset,
        // shows that warning; the export then still writes the encoder's own format.
        push_pair(arguments, "-pix_fmt", &video.pixel_format);
        push_quality(arguments, video.quality);
        push_options(arguments, &video.options, OptionStream::Video);
    }
    if let Some(audio) = audio {
        push_pair(arguments, "-c:a", &audio.encoder);
        if origin == AudioOrigin::Graph && BLOCK_SIZE_ENCODERS.contains(&audio.encoder.as_str()) {
            push_pair(arguments, "-frame_size:a", BLOCK_SAMPLES);
        }
        // Kilobits per second on the wire, with the `k` suffix, as for `-b:v`: the bare number
        // would mean bits per second, which is a thousand times too small.
        if let Some(bitrate) = audio.bitrate {
            push_pair(arguments, "-b:a", &format!("{bitrate}k"));
        }
        push_options(arguments, &audio.options, OptionStream::Audio);
    }
}

/// Append the muxer arguments for `container`: `-movflags +faststart` where it applies, then
/// `-f <muxer>`. See [`muxer_of`] for the choice.
///
/// The test of a preset calls this too, and it writes its short encode through the same muxer
/// to a real file, because some faults, such as a codec tag the muxer refuses, show only when
/// the muxer writes the header.
pub(crate) fn push_muxer_arguments(
    arguments: &mut Vec<String>,
    container: Container,
    with_video: bool,
) {
    let (muxer, faststart) = muxer_of(container, with_video);
    if faststart {
        push_pair(arguments, "-movflags", "+faststart");
    }
    push_pair(arguments, "-f", muxer);
}

/// Append the seek of one input when there is one.
fn push_seek(arguments: &mut Vec<String>, seek: Option<Rational>) {
    // No `else` branch on purpose: a seek of zero is spelled by the absence of `-ss`, never by
    // `-ss 0`. See this module's documentation, and `render_seek` for the second way a seek
    // reaches this point as a zero.
    if let Some(rendered) = seek.and_then(render_seek) {
        push_pair(arguments, "-ss", &rendered);
    }
}

/// Append `-i <source>`.
///
/// `-copyts` is not here. It belongs to the command, not to an input: ADR 014 measurement 18
/// found the option global, so [`build_arguments`] emits it once ahead of every input.
/// What it buys is the timestamp domain the plan's `trim` boundaries are written in --
/// measurement 1 found that without it the filter graph observes shifted timestamps, and the
/// boundaries are raw source PTS values that only line up under the unshifted ones.
fn push_input(arguments: &mut Vec<String>, source: &Path) {
    push_pair(arguments, "-i", &path_argument(source));
}

/// Append a flag and its value as two separate arguments.
fn push_pair(arguments: &mut Vec<String>, flag: &str, value: &str) {
    arguments.push(flag.to_owned());
    arguments.push(value.to_owned());
}

/// Append the quality flags for one preset's [`Quality`], from ADR 013.
///
/// `Bitrate` is stored in kilobits per second, so it reaches ffmpeg with the `k` suffix; the
/// bare number would mean bits per second, which is a thousand times too small and would still
/// encode, badly, without any error.
///
/// `Cq` writes `-b:v 0` after `-cq`. The NVENC encoders set a default bitrate of 2 Mbit/s,
/// and a constant quality under that bitrate would be capped by it.
fn push_quality(arguments: &mut Vec<String>, quality: Quality) {
    let value = quality.value.to_string();
    match quality.kind {
        QualityKind::Crf => push_pair(arguments, "-crf", &value),
        QualityKind::Cq => {
            push_pair(arguments, "-cq", &value);
            push_pair(arguments, "-b:v", "0");
        }
        QualityKind::Bitrate => push_pair(arguments, "-b:v", &format!("{value}k")),
        QualityKind::QualityScale => push_pair(arguments, "-q:v", &value),
    }
}

/// Append the encoder options of one stream, in their order, each as its flag and its value.
///
/// The flag carries the stream specifier (see [`crate::settings::PresetOption::flag`]), so a
/// video option never reaches the audio encoder. Each option comes after the flags this module
/// writes for its stream, so an option that `settings::validate_settings` let through cannot
/// take the place of one of them. A `frame_size` of the preset is the one exception: it comes behind
/// the one of [`BLOCK_SAMPLES`], and FFmpeg uses the last value of an option. The value is one
/// argument, verbatim: no shell reads it.
fn push_options(arguments: &mut Vec<String>, options: &[PresetOption], stream: OptionStream) {
    for option in options {
        push_pair(arguments, &option.flag(stream), &option.value);
    }
}

/// The muxer name for one container, and whether `-movflags +faststart` applies to it, for a
/// command that writes video (`with_video`) or one that writes audio only.
///
/// The two answers come from one `match` because they are one decision. `+faststart` is an
/// option of the mov/mp4 muxer family and nothing else; pairing it with the muxer name here
/// means a container added later cannot pick up a muxer without also stating whether the flag
/// belongs on it. `Mkv` maps to `matroska`, which is the muxer's real name -- `ffmpeg -f mkv`
/// is not a muxer at all.
///
/// An audio-only export writes an audio file. Beside an MP4 or a MOV preset that file is an
/// `.m4a`, written by the `mp4` muxer, with `+faststart` for the same reason as an MP4 video.
/// `mov` is not used for it: the `mov` muxer refuses `flac` and `opus` (ADR 023 measurement 2),
/// and the `mp4` muxer accepts both, so a MOV preset whose audio encoder only the `mp4` muxer
/// takes still exports its audio. Nor is `ipod`, the muxer ffmpeg itself infers from an `.m4a`
/// name: on ffmpeg 9.0.2 it refuses `flac` as well ("codec not currently supported in
/// container"). A custom PCM encoder from a MOV preset may need a newer ffmpeg in the `mp4` muxer.
/// Beside an MKV preset the file is an `.mka`, which the `matroska` muxer writes as it writes an
/// `.mkv`.
///
/// The plan reads the muxer too, to decide whether the output can hold copied audio
/// (`super::copy::decide`, ADR 048).
pub(crate) const fn muxer_of(container: Container, with_video: bool) -> (&'static str, bool) {
    match (container, with_video) {
        (Container::Mp4, _) | (Container::Mov, false) => ("mp4", true),
        (Container::Mov, true) => ("mov", true),
        (Container::Mkv, _) => ("matroska", false),
    }
}

/// Render a path as one command-line argument.
///
/// A path that is not valid Unicode reaches ffmpeg through `to_string_lossy`, which is the
/// same down-conversion [`crate::ffmpeg::locate`] and [`crate::ffmpeg::capabilities::cache`]
/// already apply, and it is forced by the interface: an argument vector of [`String`] cannot
/// carry an unpaired surrogate or a non-UTF-8 byte. Such a path is not reachable through the
/// application -- the frontend supplies both paths as JSON strings -- so the loss is confined
/// to a caller that builds an [`ExportPlan`] from raw bytes.
fn path_argument(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Render an exact rational number of seconds as the decimal `-ss` expects, or [`None`] for a
/// value ffmpeg would read as no seek at all.
///
/// The expansion is exact for every value whose denominator divides a power of ten, which is
/// the common case; the rest are **truncated toward zero** at [`SEEK_DECIMALS`], never rounded
/// to nearest.
///
/// # The guarantee is one-sided
///
/// Truncation moves a **positive** value marginally *earlier*, which is the same direction ADR
/// 014's `SEEK_MARGIN_SECONDS` already moves it: a seek that lands early costs a few decoded
/// frames, and a seek that lands late can cost real ones (measurement 9). It moves a
/// **negative** value later -- `-2/3` renders as `-0.666666`, which is nearer to zero than the
/// value asked for -- so "never later" holds for the positive half of the domain only.
///
/// That is the whole domain a plan can produce. [`super::plan::build_plan`] clamps at zero and
/// keeps the value only when `raw_seek.num() > 0`, so a negative seek reaches here from a
/// hand-built plan and from nothing else, and ffmpeg has no use for one either. Rendering it
/// with a leading `-` rather than refusing it keeps this function total; it is not a claim that
/// the result is correct to seek with. At ffmpeg's own microsecond resolution the error is
/// under a microsecond in either direction, against a margin of five seconds.
///
/// This does not call [`crate::time::format_seconds`]. That function rounds to nearest, which
/// is the wrong direction here, and it returns an [`Option`] whose `None` this call site could
/// only answer with a panic or an invented seek. The arithmetic below is total: an `i64`
/// numerator scaled by a million stays far inside `i128`.
///
/// Trailing zeros are trimmed, so an integral seek renders as `5` and not `5.000000`. ffmpeg
/// parses both identically; the short form is what a user reads in a log.
///
/// # The `None` case
///
/// A seek whose whole magnitude is under one microsecond truncates to zero, and this returns
/// [`None`] for it rather than the string `0`. That keeps ADR 014's "never emit `-ss 0`" rule a
/// property of this module rather than a property of the values that happen to reach it: a
/// plan's seek is clamped at zero and reported as [`None`] when it clamps, but a *positive*
/// seek finer than ffmpeg's own resolution is still reachable from a source with a very fine
/// time base, and it is exactly the input that would otherwise spell the forbidden flag. The
/// substitution is also the safe one: dropping the flag seeks to the container start instead of
/// a point under a microsecond later, which costs a few decoded frames and no accuracy.
pub(crate) fn render_seek(seek: Rational) -> Option<String> {
    let scale = 10_u128.pow(SEEK_DECIMALS);
    let numerator = i128::from(seek.num()).unsigned_abs();
    // `Rational` reduces with a positive denominator, so the sign lives entirely in the
    // numerator and the magnitude arithmetic below never has to consider it.
    let denominator = i128::from(seek.den()).unsigned_abs();
    let scaled = numerator * scale / denominator;
    if scaled == 0 {
        return None;
    }
    let sign = if seek.num() < 0 { "-" } else { "" };
    let whole = scaled / scale;
    let fraction = scaled % scale;
    if fraction == 0 {
        return Some(format!("{sign}{whole}"));
    }
    let digits = format!("{fraction:0>width$}", width = SEEK_DECIMALS as usize);
    let digits = digits.trim_end_matches('0');
    Some(format!("{sign}{whole}.{digits}"))
}

/// Render an exact rational number of seconds as the output `-ss` or `-to` of a copy (ADR 048):
/// [`render_seek`]'s spelling, except that a zero renders as `0`.
///
/// The output `-ss` of a copy is not the input seek that ADR 014 never writes as zero. At an In
/// point of zero it drops the packets before the In point, the priming packet of AAC among them,
/// so it must be written. The truncation toward zero moves a bound by less than a microsecond,
/// and the cut keeps whole packets.
fn render_time(seconds: Rational) -> String {
    render_seek(seconds).unwrap_or_else(|| "0".to_owned())
}

#[cfg(test)]
pub(super) mod tests;
