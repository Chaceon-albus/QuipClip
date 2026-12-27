//! The graph that FFmpeg builds again when the pictures of a source change (ADR 102).
//!
//! FFmpeg builds a filter graph for the pictures that it gets first. When a picture with another
//! size, pixel format, color range or color matrix arrives, it builds the whole graph again. FFmpeg
//! 7.0 to 8.0 then forgets that some inputs have ended. The new graph asks for a picture of such an
//! input, and the command waits for it for ever. An export has such inputs, because the chain of each
//! piece ends its input at the Out point.
//!
//! The option that keeps the graph ([`super::PlannedSegment::keeps_graph`]) avoids this. But for a
//! change of the color range or the color matrix, it can also change the pictures of an FFmpeg that
//! has no such fault. So for a change of the colors outside of its pieces, an export uses the option only
//! in an input at which its FFmpeg waits, and three questions decide:
//!
//! 1. [`inputs_behind_ended_inputs`] and [`pictures_in_front`]: in which inputs can a change come after
//!    another input ended? FFmpeg remembers the end of an input that ends with its file, so
//!    [`end_at_the_out`] tells which inputs do not count. This comes last, because it is only necessary for
//!    an input with a change.
//! 2. [`super::faults::has_fault`]: does the installed `ffmpeg` have the fault?
//! 3. [`new_graphs_in`]: does this `ffmpeg` build its graph again while it reads one of these inputs?
//!
//! The last question goes to `ffmpeg` itself, with the arguments that open the input in the export.
//! So its decoder starts at the same packet, and its version decides which change gives a new graph.
//! Only a decode of each picture gives the right answer for each source, and it decodes as many
//! pictures as the export. So a quick read comes first, and it ends the question for almost each
//! input.
//!
//! A source with a known change of its size needs no question, because its inputs always have the
//! option (ADR 101).
//!
//! An input with a piece across a change of the colors has another reason for the option: without it, the
//! new graph loses pictures of the piece. [`keeps_the_colors`] tells whether the installed `ffmpeg` is one
//! that shows each picture right with the option (ADR 105).

use super::arguments::{push_source, KEEP_GRAPH_FLAG};
use super::graph_file::run_probe_within;
use super::inputs::InputAssignment;
use super::ExportPlan;
use crate::app_cache::work::WorkDirectory;
use crate::ffmpeg::capabilities::{
    parse_libavcodec_version, parse_version, stderr_tail, CommandOutcome, CommandStatus,
    StdoutCapture, PROBE_DETAIL_LIMIT, STDOUT_CAPTURE_LIMIT,
};
use crate::ffmpeg::install::steps::{run_version, VersionRunner};
use crate::ffmpeg::pictures::ReadTime;
use crate::ffmpeg::probe::{run_in_order, RANGE_READ_WORKERS};
use crate::time::Rational;
use std::collections::BTreeSet;
use std::convert::Infallible;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// Whether `ffmpeg` is a version that converts each picture to the colors of the output in a graph that
/// stays, also behind a change of the pixel format, the color range or the color matrix (ADR 105).
///
/// Only version 9.1 has a measurement, and its point releases count as this version. Versions 4.4 and 6.1
/// do not convert the color range (ADR 101 measurement 6). A program that does not end with success is not
/// known, and so is an answer behind a Stop. The caller reads the flag `stop`.
#[must_use]
pub fn keeps_the_colors(ffmpeg: &Path, stop: &AtomicBool) -> bool {
    keeps_the_colors_with(&run_version, ffmpeg, stop)
}

/// [`keeps_the_colors`] with the runner of `ffmpeg -version`.
fn keeps_the_colors_with(run: &VersionRunner<'_>, ffmpeg: &Path, stop: &AtomicBool) -> bool {
    let version = version_text(run, ffmpeg, stop).and_then(|text| parse_version(&text));
    version.is_some_and(|version| is_9_1(&version.version))
}

/// Whether the filter graph of `ffmpeg` gets the width that a stream shows when its parameter set crops
/// the pictures on the left (ADR 101).
///
/// Since version 7.1, whose libavcodec is 61.19, the program itself crops each decoded picture. In an
/// earlier one, the decoder crops, and it rounds the crop down for the alignment of the rows. The graph
/// can then get some columns more than the stream shows, such as 712 for 704.
///
/// A program that does not end with success counts as an earlier one, and so does an answer behind a
/// Stop. The caller reads the flag `stop`.
#[must_use]
pub fn crops_on_the_left(ffmpeg: &Path, stop: &AtomicBool) -> bool {
    crops_on_the_left_with(&run_version, ffmpeg, stop)
}

/// [`crops_on_the_left`] with the runner of `ffmpeg -version`.
fn crops_on_the_left_with(run: &VersionRunner<'_>, ffmpeg: &Path, stop: &AtomicBool) -> bool {
    let version = version_text(run, ffmpeg, stop).and_then(|text| parse_libavcodec_version(&text));
    version.is_some_and(|version| version >= [61, 19])
}

/// What `ffmpeg -version` prints, or `None` when it does not end with success in front of a Stop.
fn version_text(run: &VersionRunner<'_>, ffmpeg: &Path, stop: &AtomicBool) -> Option<String> {
    // No process may start behind a Stop (ADR 050).
    if stop.load(Ordering::SeqCst) {
        return None;
    }
    let outcome = run(ffmpeg, Some(stop)).ok()?;
    let is_known = matches!(outcome.status, CommandStatus::Exited { success: true, .. });
    // A Stop can come while the process ends.
    (is_known && !stop.load(Ordering::SeqCst))
        .then(|| String::from_utf8_lossy(&outcome.stdout).into_owned())
}

/// Whether `version`, as `ffmpeg -version` prints it, is the release 9.1 or a point release of it, as
/// 9.1.2. A build can put a text of its own behind the number, as in `9.1-full_build-www.gyan.dev`.
fn is_9_1(version: &str) -> bool {
    let number = version
        .split_once('-')
        .map_or(version, |(number, _)| number);
    let is_point = |rest: &str| {
        let point = rest.strip_prefix('.').unwrap_or_default();
        !point.is_empty() && point.bytes().all(|byte| byte.is_ascii_digit())
    };
    let rest = number.strip_prefix("9.1");
    rest.is_some_and(|rest| rest.is_empty() || is_point(rest))
}

/// The inputs, by their number in `inputs`, that a process still reads after another input can have
/// ended.
///
/// An input ends when all its pieces have their pictures. `split` gives each picture to all pieces of
/// an input at the same time, so the input can end some pictures in front of its last piece. No input
/// ends in front of its first piece, so a piece that comes behind the first piece of another input
/// counts.
///
/// The input of the first pieces can have a change too. FFmpeg then ends the export, with the planned
/// pictures or with fewer. Only another input with few pictures changes this ([`pictures_in_front`]).
///
/// `counts` tells for each input whether its end counts.
#[must_use]
pub fn inputs_behind_ended_inputs(inputs: &InputAssignment, counts: &[bool]) -> Vec<usize> {
    let inputs = inputs.inputs();
    let first_of_others = |number: usize| {
        let others = inputs.iter().enumerate();
        let others = others.filter(|(at, _)| *at != number && counts[*at]);
        others.filter_map(|(_, other)| other.pieces.first()).min()
    };
    let is_behind = |number: &usize| {
        let first = first_of_others(*number);
        first.is_some() && inputs[*number].pieces.last() > first
    };
    (0..inputs.len()).filter(is_behind).collect()
}

/// Whether `ffmpeg` builds its graph again while it reads an input, and what changes there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewGraph {
    /// It keeps its graph.
    No,
    /// It builds a new graph, and the size of the pictures stays: the pixel format, the color range
    /// or the color matrix changes.
    SameSize {
        /// Whether [`PICTURES_READ`] pictures of the input or more are in front of the last change.
        is_late: bool,
    },
    /// It builds a new graph for pictures of another size.
    OtherSize {
        /// As in [`Self::SameSize`].
        is_late: bool,
    },
}

/// What [`new_graphs_in`] reads.
#[derive(Debug, Clone, Copy)]
pub struct NewGraphQuestion<'a> {
    pub ffmpeg: &'a Path,
    pub plan: &'a ExportPlan,
    pub inputs: &'a InputAssignment,
    /// The video codec of the source of the inputs, with the name that FFmpeg gives it.
    pub codec: &'a str,
    /// The time base of the video stream of the source.
    pub time_base: Rational,
    /// The directory with the FLV heads of the inputs, as the current directory.
    pub work: &'a WorkDirectory,
    /// The time that all runs have together.
    pub time: ReadTime,
    /// The stop flag of preparation. A set flag ends each run, and the caller reads the flag.
    pub stop: &'a AtomicBool,
}

/// Ask `ffmpeg` in which of the inputs `numbers` it builds its graph again, and give one answer for
/// each of them. An input without an answer counts as one that keeps the graph, and the reason goes to
/// the log.
#[must_use]
pub fn new_graphs_in(question: NewGraphQuestion<'_>, numbers: &[usize]) -> Vec<NewGraph> {
    ask_each(question, numbers, NewGraph::No, ask_about)
}

/// The count of pictures of an input that FFmpeg mostly does not reach before it needs them.
///
/// FFmpeg starts the threads of all inputs, and then it stops all inputs but the one that it needs. The
/// queues of a stopped input still hold some pictures, so FFmpeg 7.1 mostly reads 12 to 19 pictures
/// (ADR 102 measurements 14 and 15).
pub const PICTURES_READ: u32 = 20;

/// An input with fewer pictures in front of its Out point can end in front of a change in another input,
/// while a third input has a piece behind it.
///
/// With codecs that compress, only inputs with 10 pictures or fewer did this. An input of raw video did it
/// also with up to 17 pictures, but seldom (ADR 102 measurement 15).
pub const PICTURES_OF_A_SHORT_INPUT: u32 = 12;

/// The pictures of an input that FFmpeg can read before it needs them, with a margin.
///
/// This is more than [`PICTURES_READ`], because a very busy computer stops the inputs later. FFmpeg 7.1
/// then read up to 62 pictures (ADR 102 measurement 14).
/// Nothing in FFmpeg sets a limit, so this value is a judgement. It is less than the 5 s in front of an
/// In point ([`super::SEEK_MARGIN_SECONDS`]) have at 24 fps. So with 24 fps or more, only a piece near
/// the start of a source or behind a gap can have so few pictures.
pub const PICTURES_AHEAD: u32 = 100;

/// Ask `ffmpeg` how many pictures each of the inputs `numbers` has in front of its last Out point. An
/// answer is 0, [`PICTURES_OF_A_SHORT_INPUT`] or [`PICTURES_AHEAD`], and the input has at least that many.
/// An input without an answer counts as one with [`PICTURES_AHEAD`]. The first picture that is not in
/// front of this Out point ends the input, as in the export. So a picture behind it does not count, also
/// when the times of the source start again there.
///
/// FFmpeg can read all pictures of such an input while it makes the first piece, so the input can end
/// in front of all other pieces. An input can also have no picture there at all: the source can start
/// behind the Out point, or the seek can end in a gap of the source.
#[must_use]
pub fn pictures_in_front(question: NewGraphQuestion<'_>, numbers: &[usize]) -> Vec<u32> {
    ask_each(question, numbers, PICTURES_AHEAD, |question, number| {
        let input = OpenedInput::of(question, number);
        let stdout = run(question, input.ahead_arguments())?;
        let lines = lines_of(&String::from_utf8_lossy(&stdout), "0").len();
        Ok([0, PICTURES_OF_A_SHORT_INPUT, PICTURES_AHEAD][lines.min(2)])
    })
}

/// Ask `ffmpeg` which of the inputs `numbers` have a packet that is not in front of their last Out point.
/// The export ends such an input at its first picture there, and an `ffmpeg` with the fault forgets this
/// end. Each other input ends with its file, and FFmpeg remembers such an end (ADR 102 measurement 18). An
/// input without an answer has `None`.
#[must_use]
pub fn end_at_the_out(question: NewGraphQuestion<'_>, numbers: &[usize]) -> Vec<Option<bool>> {
    ask_each(question, numbers, None, |question, number| {
        let input = OpenedInput::of(question, number);
        let stdout = run(question, input.end_arguments())?;
        let is_there = !lines_of(&String::from_utf8_lossy(&stdout), "0").is_empty();
        Ok(Some(is_there))
    })
}

/// One answer of `ask` for each of the inputs `numbers`, or `no` when it gives none.
fn ask_each<T, Ask>(question: NewGraphQuestion<'_>, numbers: &[usize], no: T, ask: Ask) -> Vec<T>
where
    T: Copy + Send,
    Ask: Fn(NewGraphQuestion<'_>, usize) -> Result<T, String> + Sync,
{
    let ask = |&number: &usize, _: &AtomicBool| {
        let answer = ask(question, number);
        if let Err(reason) = &answer {
            if !question.stop.load(Ordering::SeqCst) {
                eprintln!("export: the pictures of the input {number} are not known: {reason}");
            }
        }
        Ok::<_, Infallible>(answer.ok())
    };
    let answers = run_in_order(numbers, RANGE_READ_WORKERS, question.stop, ask);
    let answers = answers.into_iter();
    let or_no =
        |answer: Option<Result<_, Infallible>>| answer.and_then(|Ok(one)| one).unwrap_or(no);
    answers.map(or_no).collect()
}

fn ask_about(question: NewGraphQuestion<'_>, number: usize) -> Result<NewGraph, String> {
    let input = OpenedInput::of(question, number);
    let can_change = match question.codec {
        "h264" => parameter_sets_change(question, &input),
        // In these codecs, a picture between two keyframes can have another size.
        "vp9" | "av1" => Ok(true),
        // These decoders hold a picture back, and they lose it when they start again. A decode of only the
        // keyframes then loses another picture than the export.
        "mpeg1video" | "mpeg2video" | "mpeg4" => Ok(true),
        _ => keyframes_change(question, &input),
    };
    if can_change == Ok(false) {
        return Ok(NewGraph::No);
    }
    pictures_change(question, &input, Pictures::Each)
}

/// Whether the packets of an H.264 input have more than one sequence parameter set. Without a second
/// one, no picture has another size, pixel format, color range or color matrix.
///
/// The keyframes cannot answer this for H.264. In a stream with open groups of pictures, the decoder
/// gives only some of the keyframes when it gets no other picture, and not in their order.
fn parameter_sets_change(
    question: NewGraphQuestion<'_>,
    input: &OpenedInput,
) -> Result<bool, String> {
    let mut packets = ParameterSets::default();
    for to_the_out in [true, false] {
        packets = ParameterSets::of(&run(question, input.packet_arguments(to_the_out))?);
        // Without a packet at the end of the input, FFmpeg does not write all lines in front of it.
        if packets.reach_the_out {
            break;
        }
    }
    match packets.change {
        // One packet can have two parameter sets, and each packet the same two. The container can also
        // have one more than the packets. Two pictures can then use different ones.
        Some(false) => {
            let stdout = run(question, input.set_arguments(packets.in_packets))?;
            Ok(units_in(&stdout).len() != 1)
        }
        change => change.ok_or_else(|| "the input has no parameter set".to_owned()),
    }
}

/// Whether a keyframe of the input gives a new graph, or a picture in front of the first keyframe.
///
/// FFmpeg can start to read an MPEG-TS between two keyframes. The decoder then has the parameters from
/// the start of the file until the first keyframe.
fn keyframes_change(question: NewGraphQuestion<'_>, input: &OpenedInput) -> Result<bool, String> {
    for pictures in [Pictures::ToAKeyframe, Pictures::Keyframes] {
        if pictures_change(question, input, pictures)? != NewGraph::No {
            return Ok(true);
        }
    }
    Ok(false)
}

fn pictures_change(
    question: NewGraphQuestion<'_>,
    input: &OpenedInput,
    pictures: Pictures,
) -> Result<NewGraph, String> {
    let outcome = outcome_of(question, input.picture_arguments(pictures))?;
    answer_in(&outcome.stdout, whole(&outcome))
}

fn run(question: NewGraphQuestion<'_>, arguments: Vec<String>) -> Result<Vec<u8>, String> {
    let outcome = outcome_of(question, arguments)?;
    whole(&outcome).map(|()| outcome.stdout)
}

fn outcome_of(
    question: NewGraphQuestion<'_>,
    arguments: Vec<String>,
) -> Result<CommandOutcome, String> {
    // The runner reads the flag only behind the start of a process, and no process may start behind a
    // Stop (ADR 050).
    if question.stop.load(Ordering::SeqCst) {
        return Err("the user stopped the export".to_owned());
    }
    let left = question.time.left().map_err(|error| error.to_string())?;
    run_probe_within(
        (left, StdoutCapture::Capture),
        question.ffmpeg,
        &arguments,
        question.work.path(),
        question.stop,
    )
    .map_err(|error| error.to_string())
}

/// Whether a command ended well and `outcome` has its whole output. The error is the reason why not.
fn whole(outcome: &CommandOutcome) -> Result<(), String> {
    match outcome.status {
        // The runner drops what comes behind its limit, and a change can be there.
        CommandStatus::Exited { success: true, .. }
            if outcome.stdout.len() >= STDOUT_CAPTURE_LIMIT =>
        {
            Err("the answer is too long".to_owned())
        }
        CommandStatus::Exited { success: true, .. } => Ok(()),
        CommandStatus::Exited { .. } => {
            Err(stderr_tail(&outcome.stderr, PROBE_DETAIL_LIMIT).unwrap_or_default())
        }
        CommandStatus::TimedOut => Err("the read took too long".to_owned()),
    }
}

/// The longest side of a picture that [`OpenedInput::picture_arguments`] can show. It is the one of
/// H.264.
const LARGEST_SIDE: u32 = 16_384;

/// The bitstream filter that keeps only the sequence parameter sets of H.264.
const PARAMETER_SETS: &str = "filter_units=pass_types=7";

/// The pictures that [`OpenedInput::picture_arguments`] decodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pictures {
    /// Each picture, up to the end of the input.
    Each,
    /// Each picture, up to the first keyframe behind the first picture.
    ToAKeyframe,
    /// The keyframes, up to the end of the input.
    Keyframes,
}

/// An input of the encoder, with the arguments that open it there.
struct OpenedInput {
    arguments: Vec<String>,
    /// The index of the video stream.
    stream: u32,
    /// The last Out point of the pieces of the input, where the export ends the input.
    out: i64,
    /// The time base of `out`, as FFmpeg reads it.
    time_base: String,
}

impl OpenedInput {
    fn of(question: NewGraphQuestion<'_>, number: usize) -> Self {
        let NewGraphQuestion {
            plan,
            inputs,
            time_base,
            ..
        } = question;
        let input = &inputs.inputs()[number];
        let source = &plan.sources[input.source];
        let outs = input.pieces.iter();
        let outs = outs.map(|&piece| plan.segments[piece].out_pts.value());
        let mut arguments = Vec::new();
        push_source(&mut arguments, plan, inputs, number, None);
        Self {
            arguments,
            stream: source.video_stream_index,
            out: outs.max().expect("an input has a piece"),
            time_base: format!("{}:{}", time_base.num(), time_base.den()),
        }
    }

    fn command(&self, in_front: &[&str], behind: &[&str]) -> Vec<String> {
        let words = |words: &[&str]| {
            words
                .iter()
                .map(|&word| word.to_owned())
                .collect::<Vec<_>>()
        };
        let mut command = words(&["-nostdin", "-hide_banner", "-loglevel", "error", "-copyts"]);
        command.extend(words(in_front));
        command.extend(self.arguments.iter().cloned());
        command.extend(words(behind));
        command
    }

    /// The arguments that decode `pictures`, and that write the hashes of some of them for each of
    /// three streams.
    ///
    /// `select` lets through the first picture of each graph and each picture that is not in front of
    /// the Out point. With [`Pictures::Each`], it lets through the first [`PICTURES_READ`] pictures of
    /// each graph, so [`answer_in`] can count them. `trim` lets through a number of these pictures in a
    /// graph, and it ends the input at the next one. That one is not in front of the Out point, or it
    /// comes behind the keyframe of [`Pictures::ToAKeyframe`]. When it gives a new graph, it is the first
    /// one there, so it is not lost. The three streams tell what each picture is ([`answer_in`]):
    ///
    /// - `[again]` is white for the first picture of a graph, and black for each other one.
    /// - `[width]` is one line that is black up to the width of the picture, and `[height]` is one
    ///   column that is black up to its height. Their own sizes are fixed, because FFmpeg scales the
    ///   output of a new graph to the size of the first one.
    ///
    /// Behind `setpts`, only a picture in front of the Out point has a negative time. The lines keep the
    /// time base of the source, because one tick can round to zero in another one. The times of a
    /// source can start again in the middle. So `-fps_mode` keeps each picture with its time, where
    /// FFmpeg would leave out one that comes too early. FFmpeg has this option since version 5.1, and no
    /// version before 7.0 has the fault. A limit with `-frames` would also leave out lines, because
    /// FFmpeg 7.1 then compares the times of the streams. `yuv444p` lets `crop` keep an odd size.
    ///
    /// `setparams` gives each graph the same black and the same white. The graph of the export gets the
    /// pictures in front of the seek point too. Without `-noaccurate_seek`, `n` would not count them.
    fn picture_arguments(&self, pictures: Pictures) -> Vec<String> {
        let Self { stream, out, .. } = self;
        let (first, more, count) = match pictures {
            Pictures::Each => (PICTURES_READ, "", PICTURES_READ),
            Pictures::ToAKeyframe => (1, "+key", 2),
            Pictures::Keyframes => (1, "", 2),
        };
        let graph = format!(
            "[0:{stream}]select='lt(n,{first})+gte(pts,{out}){more}',\
             trim=end_frame={count},\
             setpts='PTS-({out})',format=yuv444p,\
             setparams=range=tv:colorspace=bt470bg,drawbox=c=black:t=fill,split=3[first][row][column];\
             [first]scale=16:16,drawbox=c=white:t=fill:enable='eq(n,0)'[again];\
             [row]crop=iw:2:0:0,pad={LARGEST_SIDE}:2:0:0:white[width];\
             [column]crop=2:ih:0:0,pad=2:{LARGEST_SIDE}:0:0:white[height]"
        );
        let mut behind = vec!["-filter_complex", &graph];
        for stream in ["[again]", "[width]", "[height]"] {
            behind.extend(["-map", stream]);
        }
        behind.extend(["-c:v", "rawvideo", "-fps_mode:v", "passthrough"]);
        behind.extend(["-enc_time_base:v", &self.time_base]);
        behind.extend(["-f", "framemd5", "pipe:1"]);
        let mut in_front = vec!["-noaccurate_seek"];
        if pictures == Pictures::Keyframes {
            in_front.extend(["-skip_frame", "nokey"]);
        }
        self.command(&in_front, &behind)
    }

    /// The arguments that write one line when the input has [`PICTURES_OF_A_SHORT_INPUT`] pictures in
    /// front of the Out point, and a second one when it has [`PICTURES_AHEAD`]. Only that many of the
    /// first pictures count.
    ///
    /// The input can have a change too, and the filters of a new graph would start to count again. So
    /// this command keeps its graph with each input.
    fn ahead_arguments(&self) -> Vec<String> {
        let Self { stream, out, .. } = self;
        let [short, ahead] = [PICTURES_OF_A_SHORT_INPUT, PICTURES_AHEAD].map(|count| count - 1);
        // The times of a source can start again in the middle, so the lines get times of their own.
        let graph = format!(
            "[0:{stream}]trim=end_pts={out},trim=end_frame={PICTURES_AHEAD},\
             select='eq(n,{short})+eq(n,{ahead})',setpts=N/TB[inside]"
        );
        let mut behind = vec!["-filter_complex", &graph, "-map", "[inside]"];
        behind.extend(["-c:v", "rawvideo", "-f", "framemd5", "pipe:1"]);
        let keep = format!("{KEEP_GRAPH_FLAG}:{stream}");
        self.command(&["-noaccurate_seek", &keep, "0"], &behind)
    }

    /// The arguments that write one line when the input has a packet that is not in front of the Out
    /// point. A packet without a time counts as such a one. FFmpeg decodes nothing.
    fn end_arguments(&self) -> Vec<String> {
        let map = format!("0:{}", self.stream);
        let filter = format!("noise=drop='lt(pts,{})*not(eq(pts,nopts))'", self.out);
        let mut behind = vec!["-map", &map, "-c", "copy", "-bsf:0", &filter];
        behind.extend(["-frames:0", "1", "-f", "framemd5", "pipe:1"]);
        self.command(&[], &behind)
    }

    /// The arguments that write the hashes of the sequence parameter sets of an H.264 input
    /// ([`ParameterSets::of`]). FFmpeg decodes nothing.
    ///
    /// The first stream has the parameter sets of each packet that has some. The second stream has at
    /// most two packets: the first one of the input, and the first one that is not in front of the Out
    /// point. `dump_extra` puts the parameter set of the container in front of each of them. The decoder
    /// starts with that one.
    ///
    /// A copy starts at a keyframe, so FFmpeg writes no line for a packet in front of it. The decoder
    /// gives no picture for such a packet either.
    ///
    /// A new head in the middle of an FLV or an MP4 comes beside a packet, and `h264_mp4toannexb` puts
    /// it into the packet since FFmpeg 7.0. With FFmpeg 6.1, the answer misses such a change. That does
    /// no harm, because no version before 7.0 has the fault.
    ///
    /// With `to_the_out`, FFmpeg ends at the second packet of the second stream. Without it, FFmpeg
    /// reads the file to its end.
    fn packet_arguments(&self, to_the_out: bool) -> Vec<String> {
        let map = format!("0:{}", self.stream);
        let each = format!("h264_mp4toannexb,{PARAMETER_SETS}");
        let ends = format!(
            "noise=drop='gt(n,0)*lt(pts,{})',h264_mp4toannexb,dump_extra=freq=all,{PARAMETER_SETS}",
            self.out
        );
        let mut behind = vec!["-map", &map, "-map", &map, "-c", "copy"];
        behind.extend(["-bsf:0", &each, "-bsf:1", &ends]);
        if to_the_out {
            behind.extend(["-frames:1", "2"]);
        }
        behind.extend(["-f", "framemd5", "pipe:1"]);
        self.command(&[], &behind)
    }

    /// The arguments that write the sequence parameter sets of the container of an H.264 input, and with
    /// `in_packets`, also the ones of the first packet that has some.
    fn set_arguments(&self, in_packets: bool) -> Vec<String> {
        let map = format!("0:{}", self.stream);
        // The first filter drops each packet without a parameter set.
        let packet = in_packets.then(|| format!("{PARAMETER_SETS},"));
        let packet = packet.unwrap_or_default();
        let filters = format!("h264_mp4toannexb,{packet}dump_extra=freq=all,{PARAMETER_SETS}");
        let mut behind = vec!["-map", &map, "-c", "copy", "-bsf:0", &filters];
        behind.extend(["-frames:0", "1", "-f", "data", "pipe:1"]);
        self.command(&[], &behind)
    }
}

/// The different units in `bytes`, which have a start code in front of each unit (H.264 Annex B).
fn units_in(bytes: &[u8]) -> BTreeSet<&[u8]> {
    const START_CODE: [u8; 3] = [0, 0, 1];
    let windows = bytes.windows(START_CODE.len()).enumerate();
    let starts: Vec<_> = windows
        .filter(|(_, window)| *window == START_CODE)
        .map(|(at, _)| at)
        .collect();
    let ends = starts.iter().skip(1).copied().chain([bytes.len()]);
    let units = starts.iter().zip(ends).map(|(start, end)| {
        let unit = &bytes[start + START_CODE.len()..end];
        // A zero behind a unit belongs to the start code of the next one.
        let length = unit.iter().rposition(|&byte| byte != 0);
        &unit[..length.map_or(0, |last| last + 1)]
    });
    units.collect()
}

/// One line of the muxer `framemd5`, for a picture or for a packet.
struct Line<'a> {
    /// The decoding time and the presentation time.
    times: [&'a str; 2],
    hash: &'a str,
}

/// The lines of `stream` in `text`. A comment has another form. A packet with side data, such as one of
/// an MPEG-TS, has more fields behind these.
fn lines_of<'a>(text: &'a str, stream: &str) -> Vec<Line<'a>> {
    let lines = text.lines().filter_map(|line| {
        let fields: Vec<_> = line.split(',').map(str::trim).collect();
        let [number, dts, pts, _duration, _size, hash, ..] = fields[..] else {
            return None;
        };
        let times = [dts, pts];
        (number == stream).then_some(Line { times, hash })
    });
    lines.collect()
}

/// The answer in the output of [`OpenedInput::picture_arguments`].
///
/// The export reads the first picture that is not in front of the Out point, and no picture behind it.
/// The output has the first [`PICTURES_READ`] pictures of each graph, so the count of the lines in
/// front of a change tells whether it is late. Each picture has a line in each of the three streams, so an
/// output with another count of lines is no answer.
///
/// Each new graph behind the Out point gives more lines. So the command can go on behind this point, and
/// the answer needs only the lines up to it. `whole` ([`whole`]) counts only when the output does not
/// have these.
fn answer_in(stdout: &[u8], whole: Result<(), String>) -> Result<NewGraph, String> {
    let text = String::from_utf8_lossy(stdout);
    // The runner can cut the last line.
    let text = text.rsplit_once('\n').map_or("", |(lines, _)| lines);
    let [again, width, height] = ["0", "1", "2"].map(|stream| lines_of(text, stream));
    let in_front = |line: &Line<'_>| line.times[1].parse().is_ok_and(|at: i64| at < 0);
    let out = [&again, &width, &height].map(|lines| lines.iter().position(|line| !in_front(line)));
    if out[0].is_none() || out != [out[0]; 3] {
        whole?;
        if again.len() != width.len() || again.len() != height.len() {
            return Err("a picture has no size".to_owned());
        }
    }
    let sizes = width.iter().zip(&height).map(|(w, h)| [w.hash, h.hash]);
    let mut pictures = again.iter().zip(sizes);
    let Some((first, size)) = pictures.next() else {
        return Ok(NewGraph::No);
    };
    let (mut changes, mut other_size, mut is_late) = (false, false, false);
    let mut in_front_of_it = 0;
    let mut last = first;
    while in_front(last) {
        let Some((line, other)) = pictures.next() else {
            break;
        };
        in_front_of_it += 1;
        if line.hash == first.hash {
            changes = true;
            other_size |= other != size;
            is_late = in_front_of_it >= PICTURES_READ;
        }
        last = line;
    }
    Ok(match (changes, other_size) {
        (false, _) => NewGraph::No,
        (true, false) => NewGraph::SameSize { is_late },
        (true, true) => NewGraph::OtherSize { is_late },
    })
}

/// The answer in the output of [`OpenedInput::packet_arguments`].
#[derive(Debug, Default, PartialEq, Eq)]
struct ParameterSets {
    /// Whether the input has a packet that is not in front of the Out point.
    reach_the_out: bool,
    /// Whether two of the packets have other parameter sets, or `None` for an input without one.
    change: Option<bool>,
    /// Whether a packet has a parameter set. The others have the one of the container.
    in_packets: bool,
}

impl ParameterSets {
    fn of(stdout: &[u8]) -> Self {
        let text = String::from_utf8_lossy(stdout);
        let (sets, ends) = (lines_of(&text, "0"), lines_of(&text, "1"));
        let Some(start) = ends.first() else {
            return Self::default();
        };
        let mut hashes: Vec<_> = sets.iter().map(|set| set.hash).collect();
        // A first packet with parameter sets of its own replaces the one of the container.
        if sets.first().is_none_or(|first| first.times != start.times) {
            hashes.push(start.hash);
        }
        Self {
            reach_the_out: ends.len() > 1,
            change: Some(hashes.iter().any(|hash| *hash != hashes[0])),
            in_packets: !sets.is_empty(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::arguments::tests::fixture_plan;
    use super::super::graph_file::tests::{exited, Fixture};
    use super::super::inputs::ExportInput;
    use super::*;
    use std::time::Duration;

    #[test]
    fn only_an_input_behind_the_first_piece_of_another_one_can_meet_an_ended_input() {
        let found_with = |inputs: &[&[usize]], counts: &[bool]| {
            let inputs = inputs.iter().map(|pieces| ExportInput {
                source: 0,
                pieces: pieces.to_vec(),
            });
            let inputs = InputAssignment::from_inputs(inputs.collect());
            inputs_behind_ended_inputs(&inputs, counts)
        };
        let found = |inputs: &[&[usize]]| found_with(inputs, &vec![true; inputs.len()]);
        assert!(found(&[&[0]]).is_empty());
        assert!(found(&[&[0, 1, 2]]).is_empty());
        assert_eq!(found(&[&[0], &[1], &[2]]), [1, 2]);
        // The first input goes on behind the second one, or it does not.
        assert_eq!(found(&[&[0, 2], &[1]]), [0, 1]);
        assert_eq!(found(&[&[0, 1], &[2]]), [1]);
        // The first input can end in front of piece 2, although its last piece is behind it.
        assert_eq!(found(&[&[0, 1, 3], &[2]]), [0, 1]);
        // The first input ends with its file, so only the end of the second one counts.
        assert_eq!(found_with(&[&[0], &[1], &[2]], &[false, true, true]), [2]);
        assert!(found_with(&[&[0], &[1]], &[false, true]).is_empty());
    }

    #[test]
    fn only_the_releases_9_1_keep_the_colors() {
        for version in [
            "9.1",
            "9.1-full_build-www.gyan.dev",
            "9.1-https://www.martin-riedl.de",
            "9.1.1",
            "9.1.12",
            "9.1.1-full_build-www.gyan.dev",
        ] {
            assert!(is_9_1(version), "{version}");
        }
        for version in [
            "9.10", "9.2", "9.0.2", "9", "19.1", "n9.1", "9.1x", "9.1.", "9.1.x", "9.1.1x",
            "N-1-g9.1", "",
        ] {
            assert!(!is_9_1(version), "{version}");
        }
        let nothing = Path::new("/no/such/ffmpeg");
        assert!(!keeps_the_colors(nothing, &AtomicBool::new(false)));
    }

    #[test]
    fn a_version_from_a_program_without_success_is_not_known() {
        let failed = CommandStatus::Exited {
            success: false,
            code: Some(1),
        };
        let ended = CommandStatus::Exited {
            success: true,
            code: Some(0),
        };
        for (status, wanted) in [
            (ended, true),
            (failed, false),
            (CommandStatus::TimedOut, false),
        ] {
            let run: &VersionRunner<'_> = &|_, _| {
                Ok(CommandOutcome {
                    status,
                    stderr: Vec::new(),
                    stdout: b"ffmpeg version 9.1 Copyright\nlibavcodec 63. 24.100".to_vec(),
                })
            };
            let stop = AtomicBool::new(false);
            let found = keeps_the_colors_with(run, Path::new("ffmpeg"), &stop);
            assert_eq!(found, wanted, "{status:?}");
            let found = crops_on_the_left_with(run, Path::new("ffmpeg"), &stop);
            assert_eq!(found, wanted, "{status:?}");
        }
    }

    #[test]
    fn the_libavcodec_tells_whether_the_graph_gets_the_width_that_a_stream_shows() {
        for (libavcodec, wanted) in [
            ("libavcodec     60. 31.102 / 60. 31.102", false),
            ("libavcodec     61.  3.100 / 61.  3.100", false),
            ("libavcodec     61. 19.101 / 61. 19.101", true),
            ("libavcodec     63. 24.100 / 63. 24.100", true),
            ("", false),
        ] {
            let run: &VersionRunner<'_> = &|_, _| {
                Ok(CommandOutcome {
                    status: CommandStatus::Exited {
                        success: true,
                        code: Some(0),
                    },
                    stderr: Vec::new(),
                    stdout: format!("ffmpeg version of-my-own\n{libavcodec}\n").into_bytes(),
                })
            };
            let stop = AtomicBool::new(false);
            let found = crops_on_the_left_with(run, Path::new("ffmpeg"), &stop);
            assert_eq!(found, wanted, "{libavcodec}");
        }
    }

    #[test]
    fn a_stop_starts_no_process_for_the_version() {
        let never: &VersionRunner<'_> = &|_, _| panic!("a process starts");
        let stop = AtomicBool::new(true);
        assert!(!keeps_the_colors_with(never, Path::new("ffmpeg"), &stop));
        assert!(!crops_on_the_left_with(never, Path::new("ffmpeg"), &stop));
    }

    #[test]
    fn a_version_behind_a_stop_does_not_count() {
        let stop = AtomicBool::new(false);
        let run: &VersionRunner<'_> = &|_, _| {
            stop.store(true, Ordering::SeqCst);
            Ok(CommandOutcome {
                status: CommandStatus::Exited {
                    success: true,
                    code: Some(0),
                },
                stderr: Vec::new(),
                stdout: b"ffmpeg version 9.1 Copyright\nlibavcodec 63. 24.100".to_vec(),
            })
        };
        assert!(!keeps_the_colors_with(run, Path::new("ffmpeg"), &stop));
        stop.store(false, Ordering::SeqCst);
        assert!(!crops_on_the_left_with(run, Path::new("ffmpeg"), &stop));
    }

    /// The output of `framemd5` with these times and hashes for each stream.
    fn framemd5(streams: &[&[(i32, &str)]]) -> Vec<u8> {
        let mut text =
            "#format: frame checksums\n#stream#, dts, pts, duration, size, hash\n".to_owned();
        for (stream, lines) in streams.iter().enumerate() {
            for (at, hash) in *lines {
                text.push_str(&format!(
                    "{stream}, {at:10}, {at:10},        1,      384, {hash}\r\n"
                ));
            }
        }
        text.into_bytes()
    }

    #[test]
    fn the_answer_comes_from_the_hashes_of_each_picture_up_to_the_out() {
        // One letter for each picture: `w` is white, and `b` is black. The pictures come one second
        // apart, and `in_front` of them are in front of the Out point.
        let answer = |in_front: i64, again: &str, width: &str, height: &str| {
            let mut text = String::new();
            for (stream, hashes) in [again, width, height].iter().enumerate() {
                for (at, hash) in (0..).zip(hashes.chars()) {
                    let time = (at - in_front) * 1_000_000;
                    text.push_str(&format!("{stream}, {time}, {time}, 0, 384, {hash}\n"));
                }
            }
            answer_in(text.as_bytes(), Ok(())).unwrap()
        };
        let same = |is_late| NewGraph::SameSize { is_late };
        let other = |is_late| NewGraph::OtherSize { is_late };
        assert_eq!(answer(2, "wwb", "111", "111"), same(false));
        assert_eq!(answer(2, "wwb", "122", "111"), other(false));
        assert_eq!(answer(2, "wwb", "111", "122"), other(false));
        // The colors change first, and the size changes behind them.
        assert_eq!(answer(3, "wwwb", "1122", "1111"), other(false));
        // The count of the pictures in front of each change of the colors.
        let many = |counts: &[usize]| {
            let graphs = counts
                .iter()
                .map(|count| format!("w{}", "b".repeat(count - 1)));
            let again = graphs.collect::<String>() + "wb";
            let one_size = "1".repeat(again.len());
            answer(again.len() as i64 - 1, &again, &one_size, &one_size)
        };
        let read = PICTURES_READ as usize;
        assert_eq!(many(&[read - 1]), same(false));
        assert_eq!(many(&[read]), same(true));
        assert_eq!(many(&[read - 1, 1]), same(true));
        assert_eq!(many(&[7, read - 8]), same(false));
        assert_eq!(many(&[7, read - 7]), same(true));
        assert_eq!(many(&[2, 3, read - 5]), same(true));
        assert_eq!(answer(3, "wbwb", "1122", "1111"), other(false));
        // The picture that ends the input gives the new graph, or the one behind it does.
        assert_eq!(answer(1, "ww", "11", "11"), same(false));
        assert_eq!(answer(2, "wbw", "111", "111"), same(false));
        assert_eq!(answer(1, "wbw", "112", "111"), NewGraph::No);
        assert_eq!(answer(1, "www", "112", "111"), same(false));
        // The end of the input in the first graph, a quick read that ends at a keyframe, no second
        // picture, only pictures behind the input, and no picture at all.
        assert_eq!(answer(1, "wb", "11", "11"), NewGraph::No);
        assert_eq!(answer(2, "wb", "11", "11"), NewGraph::No);
        assert_eq!(answer(2, "wbb", "111", "111"), NewGraph::No);
        assert_eq!(answer(1, "w", "1", "1"), NewGraph::No);
        assert_eq!(answer(0, "ww", "11", "11"), NewGraph::No);
        assert_eq!(answer(0, "", "", ""), NewGraph::No);
        // A picture without a size could hide a change of it.
        let two = &[(-2, "w"), (-1, "w")][..];
        for lines in [[two, &two[..1], two], [two, two, &two[..1]]] {
            assert!(answer_in(&framemd5(&lines), Ok(())).is_err());
        }
        assert!(answer_in(&framemd5(&[two, two, two]), Ok(())).is_ok());
    }

    #[test]
    fn an_output_that_reaches_the_out_is_an_answer_also_when_its_end_is_missing() {
        // The colors change at the second picture, and again behind the Out point. The time of the Out
        // point is 0.
        let output = |counts: [usize; 3]| {
            let lines = [(-2, "w"), (-1, "w"), (0, "b"), (1, "w"), (2, "w")];
            let mut text = String::new();
            for (stream, count) in counts.into_iter().enumerate() {
                for (at, again) in &lines[..count] {
                    let hash = if stream == 0 { again } else { "1" };
                    text.push_str(&format!("{stream}, {at}, {at}, 1, 384, {hash}\n"));
                }
            }
            text
        };
        let answer = |text: &str, whole| answer_in(text.as_bytes(), whole);
        let reason = "the answer is too long".to_owned();
        let cut = || Err(reason.clone());
        let changes = Ok(NewGraph::SameSize { is_late: false });
        for counts in [[5, 5, 5], [5, 4, 3], [3, 3, 3]] {
            assert_eq!(answer(&output(counts), cut()), changes, "{counts:?}");
        }
        // Without the picture at the Out point in each stream, a change can be missing.
        for counts in [[5, 5, 2], [2, 5, 5], [2, 2, 2], [0, 0, 0]] {
            assert_eq!(
                answer(&output(counts), cut()).unwrap_err(),
                reason,
                "{counts:?}"
            );
        }
        assert_eq!(answer(&output([2, 2, 2]), Ok(())), changes);
        // The last line has no end, so its hash can be a part of the real one.
        let text = output([3, 3, 3]);
        assert_eq!(answer(text.trim_end(), cut()).unwrap_err(), reason);
    }

    #[test]
    fn the_units_of_a_packet_count_once_for_each_content() {
        let count = |bytes: &[u8]| units_in(bytes).len();
        assert_eq!(count(&[]), 0);
        assert_eq!(count(&[0, 0, 0, 1, 0x67, 1, 2]), 1);
        assert_eq!(count(&[0, 0, 0, 1, 0x67, 1, 0, 0, 0, 1, 0x67, 1]), 1);
        assert_eq!(count(&[0, 0, 1, 0x67, 1, 0, 0, 1, 0x67, 2]), 2);
    }

    #[test]
    fn the_first_packet_gives_the_parameter_set_of_the_container_only_without_its_own() {
        let answer = |sets: &[(i32, &str)], ends: &[(i32, &str)]| {
            let found = ParameterSets::of(&framemd5(&[sets, ends]));
            assert_eq!(found.in_packets, !sets.is_empty());
            (found.reach_the_out, found.change)
        };
        let ends = &[(1, "a"), (9, "a")][..];
        assert_eq!(answer(&[(1, "a"), (5, "a")], ends), (true, Some(false)));
        assert_eq!(answer(&[(1, "a"), (5, "b")], ends), (true, Some(true)));
        // The first packet has a set, so the line of the container has two of them.
        let both = &[(1, "a and b"), (9, "a and b")][..];
        assert_eq!(answer(&[(1, "b"), (5, "b")], both), (true, Some(false)));
        // The input starts between two keyframes.
        assert_eq!(answer(&[(3, "a"), (5, "a")], ends), (true, Some(false)));
        assert_eq!(answer(&[(3, "b"), (5, "b")], ends), (true, Some(true)));
        assert_eq!(answer(&[], ends), (true, Some(false)));
        // The file ends in front of the Out point, or it has no packet behind the seek point.
        assert_eq!(answer(&[(1, "a")], &ends[..1]), (false, Some(false)));
        assert_eq!(answer(&[], &[]), (false, None));
        // A packet of an MPEG-TS can have side data, and the next one can have none.
        let text = "0, 1, 1, 1, 28, a, S=1, 1, f\n1, 1, 1, 1, 56, a, S=1, 1, f\n\
                    0, 5, 5, 1, 28, b, S=1, 1, f\n1, 9, 9, 1, 56, a\n";
        let wanted = ParameterSets {
            reach_the_out: true,
            change: Some(true),
            in_packets: true,
        };
        assert_eq!(ParameterSets::of(text.as_bytes()), wanted);
    }

    #[test]
    fn a_question_starts_no_process_behind_a_stop() {
        let fixture = Fixture::new("new-graph-question");
        let plan = fixture_plan(1);
        let inputs = InputAssignment::one_per_piece(&[0]);
        let answer = |stopped: bool, seconds: u64| {
            let question = NewGraphQuestion {
                ffmpeg: &fixture.work.path().join("no-such-ffmpeg"),
                plan: &plan,
                inputs: &inputs,
                codec: "h264",
                time_base: Rational::new(1, 1_000).unwrap(),
                work: &fixture.work,
                time: ReadTime::starting(Duration::from_secs(seconds)),
                stop: &AtomicBool::new(stopped),
            };
            run(question, Vec::new()).unwrap_err()
        };
        assert_eq!(answer(true, 60), "the user stopped the export");
        // The other answers come from the start of the process, and from the time.
        assert_ne!(answer(false, 60), answer(false, 0));
        assert_ne!(answer(false, 60), answer(true, 60));
    }

    #[test]
    fn an_output_that_the_runner_cut_is_no_answer() {
        let answer = |success, bytes| {
            let mut outcome = exited(success, "the reason").unwrap();
            outcome.stdout = vec![b'0'; bytes];
            whole(&outcome).map(|()| outcome.stdout.len())
        };
        let whole = STDOUT_CAPTURE_LIMIT - 1;
        assert_eq!(answer(true, whole), Ok(whole));
        assert_eq!(
            answer(true, whole + 1).unwrap_err(),
            "the answer is too long"
        );
        assert_eq!(answer(false, 10).unwrap_err(), "the reason");
    }
}
