//! The command lines of the decoder.
//!
//! Each one keeps the timestamps of the source with `-copyts`, as an export does (ADR 014), so the cut
//! of a filter is a PTS of the source.

use super::recording::Slice;
use super::{Span, SAMPLE_RATE};
use crate::ffmpeg::export::front_graph::DROP_CALCULATED_TIMES;
use crate::time::{format_seconds, Pts, Rational};

/// The formats that an input can have. All of them hold their media in the one file. A playlist, a list
/// of files or a numbered picture would let FFmpeg open a file that the user did not import.
const FORMATS: &str =
    "mov,matroska,webm,avi,mpegts,mpeg,asf,flv,mp3,wav,w64,flac,aac,ogg,aiff,ac3,\
                       eac3,caf,nut,mxf";

/// The difference between timestamps and samples at which FFmpeg fills silence or cuts, in seconds. The
/// preview has the same value (ADR 079).
const HARD_COMPENSATION_SECONDS: &str = "0.005";

/// The time of the first sample of a sound between its two graphs, in samples: 10 s. FFmpeg removes the
/// audio in front of the time 0 there, and a source can start in front of it.
const PLACE: i64 = 10 * SAMPLE_RATE as i64;

/// How far behind the end of a sound its first graph goes on, in samples: 0.1 s. A timestamp can lie a
/// little in front of its samples, and a cut at the end itself would then remove some.
const SLACK: i64 = SAMPLE_RATE as i64 / 10;

/// What a run reads.
pub(super) enum Input<'a> {
    /// The file, from `seek` seconds behind its start on.
    File {
        path: &'a str,
        seek: Option<Rational>,
    },
    /// A part of an FLV, on stdin.
    Slice(&'a Slice),
}

impl Input<'_> {
    /// The map of the stream `index`. A part of an FLV has one stream of each `kind`, and their order can
    /// differ from the one in the file.
    fn map(&self, kind: char, index: u32) -> String {
        match self {
            Self::File { .. } => format!("0:{index}"),
            Self::Slice(_) => format!("0:{kind}:0"),
        }
    }
}

fn push(arguments: &mut Vec<String>, items: &[&str]) {
    arguments.extend(items.iter().map(|item| (*item).to_owned()));
}

/// The arguments up to the input, which ends after `length` seconds. `-t` must stay an input option: as
/// an output option, FFmpeg compares it with the timestamps of the source (ADR 046).
fn opening(input: &Input<'_>, length: Option<Rational>) -> Vec<String> {
    let mut arguments = Vec::new();
    push(
        &mut arguments,
        &["-nostdin", "-hide_banner", "-loglevel", "quiet", "-nostats"],
    );
    push(&mut arguments, &["-copyts"]);
    // FFmpeg reads whole microseconds, and a seek of 0 is no seek (ADR 014).
    let mut seconds = |name: &str, value: Option<Rational>| {
        let seen =
            value.filter(|value| i128::from(value.num()) * 1_000_000 >= i128::from(value.den()));
        if let Some(text) = seen.and_then(|value| format_seconds(value, 6)) {
            push(&mut arguments, &[name, &text]);
        }
    };
    if let Input::File { seek, .. } = input {
        seconds("-ss", *seek);
    }
    seconds("-t", length);
    match input {
        Input::File { path, .. } => push(
            &mut arguments,
            &[
                "-protocol_whitelist",
                "file",
                "-format_whitelist",
                FORMATS,
                "-i",
                path,
            ],
        ),
        Input::Slice(_) => push(
            &mut arguments,
            &["-protocol_whitelist", "pipe", "-f", "flv", "-i", "pipe:0"],
        ),
    }
    arguments
}

/// The first frame in `[target, end)` as one JPEG on stdout.
///
/// The picture has the display size: FFmpeg applies the rotation before the graph, and the graph the
/// sample aspect ratio. A picture with a longer edge than `max_edge` is made smaller, and none is made
/// larger. A JPEG has the colors of BT.601 in the full range, so the last scale names them.
pub(super) fn picture(
    input: &Input<'_>,
    stream: u32,
    target: Pts,
    end: Option<Pts>,
    max_edge: u32,
) -> Vec<String> {
    let map = input.map('v', stream);
    let start = target.value();
    let end = end.map_or_else(String::new, |end| format!(":end_pts={}", end.value()));
    let factor = format!("min(1,{max_edge}/max(iw*sar,ih))");
    let graph = format!(
        "[{map}]trim=start_pts={start}{end},setpts=PTS-STARTPTS,\
         scale=w='max(1,round(iw*sar*{factor}))':h='max(1,round(ih*{factor}))',setsar=1,\
         format=rgb24,scale=out_color_matrix=bt601:out_range=pc,format=yuvj420p[v]"
    );
    let mut arguments = opening(input, None);
    push(
        &mut arguments,
        &["-filter_complex", &graph, "-map", "[v]", "-frames:v", "1"],
    );
    push(
        &mut arguments,
        &["-c:v", "mjpeg", "-q:v", "3", "-f", "mjpeg", "pipe:1"],
    );
    arguments
}

/// The samples of `span` on stdout, as mono with 16 bits and no header. The input ends after
/// `input_length` seconds. `None` when a time is too large.
///
/// These are the two graphs of a window of the player (ADR 109). FFmpeg builds a graph again when the
/// format of the audio changes, and a filter that places the samples would then start again. So the first
/// graph only converts the format, and the second one places the samples of `span` with silence or a cut.
/// An FFmpeg before version 7.1 cannot feed one graph from another, and the run fails.
///
/// - The input can still give the first frame behind its end, which can lie hours later. The first graph
///   removes it, because the second one would put it into `span` or fill the time up to it.
/// - The second graph fails when it gets no frame. So the first one adds one sample of silence at its end.
/// - The first graph gives 16 bits. With a floating-point format, FFmpeg makes the mono of a stereo sound
///   3 dB louder, and a loud one is clipped.
pub(super) fn sound(
    input: &Input<'_>,
    stream: u32,
    span: &Span,
    input_length: Rational,
    mpeg_ts: bool,
) -> Option<Vec<String>> {
    let shift = PLACE.checked_sub(span.first)?;
    let end = PLACE + i64::from(span.count);
    let convert = format!(
        "[{}]aresample={SAMPLE_RATE},aformat=sample_fmts=s16:channel_layouts=mono,\
         asetpts=PTS{shift:+},atrim=end_pts={},apad=pad_len=1[converted]",
        input.map('a', stream),
        end + SLACK
    );
    let place = format!(
        "[converted]aresample=async=1:min_hard_comp={HARD_COMPENSATION_SECONDS}:first_pts={PLACE},\
         atrim=end_pts={end}[sound]"
    );
    let mut arguments = Vec::new();
    // It is an option of the input, so it stands in front of `-i`. A part of an FLV is no MPEG-TS.
    if mpeg_ts && matches!(input, Input::File { .. }) {
        let option = format!("-bsf:{stream}");
        push(&mut arguments, &[option.as_str(), DROP_CALCULATED_TIMES]);
    }
    arguments.extend(opening(input, Some(input_length)));
    push(
        &mut arguments,
        &["-filter_complex", &convert, "-filter_complex", &place],
    );
    push(
        &mut arguments,
        &["-map", "[sound]", "-f", "s16le", "pipe:1"],
    );
    Some(arguments)
}
