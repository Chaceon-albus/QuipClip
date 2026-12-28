//! Render an [`ExportPlan`] into the `-filter_complex` graph ADR 014 specifies. The export writes
//! the graph into a file of its work directory, and the command names that file (ADR 055).
//!
//! [`build_filter_graph`] is pure: it reads a finished plan and returns one string. It runs
//! no process, touches no file, and reads no clock, so every rule ADR 014 settled about the
//! graph is testable without ffmpeg installed -- which is what the pinned-string tests below
//! do, exactly as `capabilities::smoke`'s tests pin ADR 006's two smoke commands verbatim.
//!
//! Six of ADR 014's decisions live here and nowhere else:
//!
//! - Every chain binds an **absolute** stream index, never the short specifier `[i:v]` or
//!   `[i:a]`. A short specifier selects the first stream of its type; the probe selects the
//!   stream carrying the `default` disposition. ADR 014 records a real file where those two
//!   rules disagree -- a non-default AC-3 stream at index 1 beside a default AAC stream at
//!   index 2 -- so `[0:a]` would silently export audio the preview never played, with no
//!   error anywhere. [`super::PlannedSource::video_stream_index`] and [`SourceAudio::stream_index`]
//!   carry the indices the probe chose, and this module emits them verbatim.
//! - Every boundary is `start_pts`/`end_pts` in integer ticks, never `start`/`end`. FFmpeg
//!   parses the `start` and `end` options into microseconds, and that truncation loses the
//!   precision ADR 002 protects. The video starts at the raw source PTS of the In point, correct
//!   under `-copyts` by ADR 014 measurements 1 and 3, and ends at the planned count of output
//!   frames, behind `fps` ([`video_chain`]). The audio ticks are the plan's precomputed
//!   `audio_in_tick`/`audio_out_tick`. So this module only subtracts whole ticks. It rounds one
//!   value: the count of the output samples of a piece that is too short for the converter
//!   ([`short_piece_end`]).
//! - Every audio chain **pins its input link to the source's own sample rate** with an
//!   `aformat` in front of `atrim`. This one looks redundant beside the `aformat` that ends
//!   the same chain, and it is not: see [`audio_input_pin`] for the measurement, and do not
//!   delete it. A graph in front of the input holds the rate in its place (ADR 098): see
//!   [`audio_source`].
//! - The one exception to the rules of this list and the next two is a chain of an audio stream
//!   that holds no packets. It reads no input: it generates the silence of its segment, at the
//!   length and in the output format of every other chain. See [`audio_silence_chain`].
//! - Every audio chain **starts its audio at the segment's In point**, not at its first
//!   sample: it subtracts the In tick, and an `aresample` fills a late start and a gap with
//!   silence. A source whose audio starts after the In point otherwise plays early against its
//!   video; see [`audio_chain`] for the measurement. A chain with cuts takes the middle of a long
//!   gap out of the timeline in front of the fill, and puts it back behind the fill as silence that
//!   streams; see [`cut_audio_chain`].
//! - Every audio chain that `concat` does not pad **ends at the segment's length**: the last
//!   chain of a graph with video, and every chain of a graph without video, pad their audio with
//!   silence to the planned tick length. A segment that lies wholly before the first audio sample
//!   or wholly after the last one otherwise writes no audio at all; see [`audio_end_pad`]. Every
//!   chain of the audio process of an export with video is cut to that length as well; see
//!   [`audio_exact_end`].
//! - A graph without video gives its whole output a least length, because the encoder can need
//!   another sample rate; see [`short_file_end`].
//! - The inputs come from an [`InputAssignment`] that the caller passes in (ADR 055). An input of
//!   one piece feeds the chains of that piece directly, and an input of several pieces feeds
//!   them through one `split` and one `asplit`. This module does not choose the inputs: one
//!   assignment serves the graph and the command of each process, and the graph is in a file, so
//!   its size does not reach the command line. See [`super::inputs`].
//!
//! One filter group is conditional for a reason that is not about the command line at all: the
//! fit step of ADR 053, `scale`, `setsar=1` and `pad`, is emitted only for a source whose frames
//! do not already have the size and the SAR of the output, on a canvas that the plan computed
//! for a preset size or for sources of different pictures, and for each source whose pictures
//! change their format (ADR 101). Forcing square pixels on the
//! source-resolution path would squash an anamorphic source against what the preview showed. The
//! comment beside that branch has the measurement.
//!
//! Several sources share one graph (ADR 053). Each piece reads the input of its own source, with
//! the stream indices of that source and the ticks of its audio rate, and a piece of a source
//! without an audio stream generates its silence. Every chain ends in the one frame rate, frame
//! size and audio format of the output, so `concat` has nothing to reconcile.
//!
//! Every graph that carries real video starts with the graph option `sws_flags` (see
//! [`SCALER_FLAGS`]), so the scalers that ffmpeg inserts for a change of pixel format use Lanczos
//! and not bicubic.
//!
//! Two filters stand outside every chain, and each reads an output of `concat` once. A `format` of
//! the output pixel format reads the video. Each video chain names that format too, in front of its
//! `fps`. In the text of a graph with video, the chain of this `format` comes **first** and the
//! `concat` **second**. Both rules are there so that ffmpeg converts a picture in front of `fps`;
//! see [`video_output_format`]. The `volume` of the planned gain, the gain of the preset or the
//! gain that the request adjusted (ADR 054, ADR 061), reads the audio; see [`audio_gain_chain`].
//!
//! No step here uses floating point. A frame rate renders as `num/den` (ADR 002), so an NTSC
//! rate reaches ffmpeg as the exact `30000/1001`, never a rounded decimal.

use super::front_graph::{front_graph_name, front_shift};
use super::inputs::InputAssignment;
use super::{
    AudioCut, ExportPlan, OutputTiming, PictureFit, PlannedAudio, PlannedSegment, PlannedVideo,
    SourceAudio, SourceFit, VideoFit,
};
use crate::project::Resolution;
#[cfg(doc)]
use crate::settings::AudioChannels;
use crate::time::Rational;

/// Render the first chain of a graph with video: `format`, from the joined video at `[vc]` to the
/// graph's `[v]` output label, at `pixel_format`, which is [`PlannedVideo::pixel_format`].
///
/// `settings::validate_settings` holds the name to `[a-z0-9_]`, so it cannot change the graph
/// around it.
///
/// # Where ffmpeg converts a picture
///
/// A `format` filter never converts anything: it only narrows the formats its link can carry, and
/// ffmpeg inserts a converter where two filters cannot agree. That converter must stand in front of
/// `fps`. `fps` repeats the last picture through a gap of the video and gives all repeated pictures
/// at once. In front of `fps`, one picture is converted, and each repeated picture is a reference
/// to it. Behind `fps`, each repeated picture is converted to a picture of its own, and all of them
/// wait in the graph: a 10-bit export at 1280x720 took 151 MiB with no gap and 2110 MiB with a gap
/// of 40 s (ADR 096). The graph of that measurement had neither of these two rules:
///
/// - Each video chain names the pixel format in front of its `fps` ([`video_chain`]). That `format`
///   narrows both of its links, so it pins the pixel format there, whatever the order in which
///   ffmpeg merges the links.
/// - The `concat` that writes `[vc]` is the second chain of the text, right behind this one, and the
///   chains that cut the segments behind their `fps` ([`video_cut_chains`]) come next. All of them
///   stand ahead of the splitters and of the chains whose labels they read. A chain can read a label
///   that a later chain writes. This place is for the matrix and the range, for which a video chain
///   has no such filter. ffmpeg negotiates these two for each link since version 7.0, and it merges
///   the links in the order the filters appear in the graph text. With this order, all pieces get
///   one matrix and one range in front of `fps`. With the cuts at the end of the video chains, ffmpeg
///   9.1 converted a source of another matrix behind `fps`, and a gap of 40 s took 580 MiB in place
///   of 149 MiB (ADR 100). With the `concat` at the end of the text,
///   ffmpeg 9.1 converted a source of another matrix or range behind `fps`, also when each chain
///   named the pixel format. An ffmpeg before 7.0 does not negotiate the two, so it inserts no
///   converter for them.
///
/// This chain stays the first one, where ADR 014 measurement 19 put it.
///
/// The order in which ffmpeg merges the links is not a documented contract. On ffmpeg 9.1, the
/// place of the `concat` alone also put the converter of the pixel format in front of `fps`. The
/// `format` of each chain is there so that the pixel format does not depend on that order. ADR 096
/// measurement 6 covers this text on ffmpeg 9.1: against the graph with neither rule, the pictures,
/// their times and their colour tags were the same in 221 of 221 cases.
/// `the_format_chain_the_concat_and_the_cuts_open_every_graph_with_video` pins the positions.
///
/// ffmpeg can still put one more conversion behind the graph, so behind `fps`: for an option of the
/// preset that asks for another range, such as `-color_range:v pc`, or for an encoder that refuses
/// the pixel format or the range of the joined video. libx264 refuses `p010le`, and ffv1 refuses
/// the full range.
fn video_output_format(pixel_format: &str) -> String {
    format!("[vc]format={pixel_format}[v]")
}

/// Render the `aformat` every audio chain ends in: the sample format, the plan's output rate,
/// and the plan's channel layout, from ADR 014's chain template as ADR 023 amends it.
///
/// The rate here is [`PlannedAudio::output_sample_rate`], the *output* rate `concat`
/// receives, and never [`SourceAudio::sample_rate`]: that field is the unit the plan's audio
/// ticks are measured in (the source stream's own rate, which ADR 014 measurement 4 found at
/// 44100, 48000, and 32000 Hz), not a target. The two are equal whenever the output rate
/// matches the source rate: always for a preset that asks for the source rate, which
/// [`super::plan::build_plan`] has already resolved to a number, and also for a fixed rate
/// that happens to match, such as the legacy 48000 Hz on a 48000 Hz source. The test fixtures deliberately use a 44100 Hz source with a 48000 Hz output, so the
/// two numbers can never be confused for each other.
///
/// Every chain reads the same audio stream, or generates silence in one layout
/// ([`audio_silence_chain`]), and renders this same filter, so every chain ends at one rate and
/// with one layout, and `concat` still receives inputs that agree. The filter names a channel
/// layout when the plan has one, and [`PlannedAudio::output_layout`] says when that is so. Without
/// one, each chain keeps the layout that it reads: the one of its stream, or of the graph in front.
/// ADR 023 measurement 3 found that ffmpeg then converts in front of an encoder that cannot take
/// that layout. So this filter does not read the encoder. The plan has one encoder for which it can
/// name another layout, here or in the graph in front (`plan::NARROW_ENCODER`).
///
/// The filter spells its options by their short names: `f` for `sample_fmts`, `r` for
/// `sample_rates`, and `cl` for `channel_layouts`. ffmpeg declares each short name as a second
/// entry for the same option field, so the filter is the same filter, and a 48000 Hz stereo
/// chain renders `aformat=f=fltp:r=48000:cl=stereo` for the constant ADR 014 fixed as
/// `aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo`. The reason is the
/// command-line budget: this filter is in every chain, and the short names take 34 bytes from
/// each one with a channel layout, which pays for the filter [`audio_gap_fill`] adds to each
/// chain. The short names exist from ffmpeg 4.3 on; ffmpeg 4.2 does not know them and refuses
/// the graph.
///
/// This is not the same `aformat` as [`audio_input_pin`], which carries the *source* rate and
/// stands at the head of the chain. Both are needed, for opposite reasons: this one converts
/// the cut audio to the one format `concat` joins at; that one stops ffmpeg from converting
/// the audio *before* the cut, which would read the boundary ticks in the wrong unit.
pub(crate) fn audio_output_format(audio: &PlannedAudio) -> String {
    let layout = audio
        .output_layout
        .as_deref()
        .map(|layout| format!(":cl={layout}"))
        .unwrap_or_default();
    format!("aformat=f=fltp:r={}{layout}", audio.output_sample_rate)
}

/// Render a gain in tenths of a decibel as the decibel text of `volume`: a sign for a negative
/// value, the whole decibels, a point, and the tenth. -10 is `-1.0`, 5 is `0.5`, and -200 is
/// `-20.0`.
///
/// The text comes from the integer alone, so it is exact (ADR 002) and the same on every
/// machine. The settings bound the gain to `-200..=200`, so the text is at most five bytes.
pub(crate) fn decibel_text(tenths_db: i32) -> String {
    let sign = if tenths_db < 0 { "-" } else { "" };
    let magnitude = tenths_db.unsigned_abs();
    format!("{sign}{}.{}", magnitude / 10, magnitude % 10)
}

/// Render the `volume` filter of a gain in tenths of a decibel: `volume=-1.0dB` for -10.
///
/// `volume` reads its value as an expression, and the expression parser reads the suffix `dB` as
/// a gain. On ffmpeg 9.0.2, `volume=-1.0dB` lowered a 1 kHz tone by exactly 1.000 dB in peak and
/// RMS, `-20.0dB` by 20.000 dB and `0.5dB` raised it by 0.500 dB, and a constant 0.5 became
/// 0.445625, so the minus sign does not invert the samples (ADR 054).
pub(crate) fn volume_filter(tenths_db: i32) -> String {
    format!("volume={}dB", decibel_text(tenths_db))
}

/// The audio label of `concat` when the plan has a gain chain behind it.
const JOINED_AUDIO_LABEL: &str = "[ac]";

/// The audio label that `concat` writes: [`JOINED_AUDIO_LABEL`] when `gain`, the chain of
/// [`audio_gain_chain`], reads it, and otherwise the graph's `[a]` output label.
fn concat_audio_label(gain: Option<&String>) -> &'static str {
    if gain.is_some() {
        JOINED_AUDIO_LABEL
    } else {
        "[a]"
    }
}

/// Render the chain that applies the gain of the plan to the joined audio: `[ac]volume=<g>dB[a]`,
/// or `None` when the plan has no gain to apply (ADR 054).
///
/// The gain is [`PlannedAudio::gain_tenths_db`]: the gain of the preset, or the gain that the
/// request adjusted in its place (ADR 061). There is no chain when that planned gain is 0, so the
/// graph of an export with no gain stays the same byte for byte. There is none either when no
/// piece reads an audio stream: silence has no level to change, and those plans have the longest
/// commands of the encoder (ADR 014), which this keeps as they were.
///
/// The gain is one chain behind `concat` and not a filter in each audio chain, because a filter in
/// each chain costs its bytes once for each piece. As one chain it costs at most 23 bytes:
/// `;[ac]volume=-20.0dB[a]`, and the `c` of the `[ac]` that `concat` writes. Every chain ends in
/// the one format of [`audio_output_format`], so `volume` receives one rate and one layout, and the
/// planar float format of that `aformat` keeps a gain from clipping inside the graph.
fn audio_gain_chain(plan: &ExportPlan, audio: &PlannedAudio) -> Option<String> {
    (audio.gain_tenths_db != 0 && plan.reads_audio_stream()).then(|| {
        format!(
            "{JOINED_AUDIO_LABEL}{}[a]",
            volume_filter(audio.gain_tenths_db)
        )
    })
}

/// The flags of every scaler in the graph: Lanczos, the high-quality scaler of every `ffmpeg`
/// build, which needs no optional library, with exact rounding and full chroma interpolation.
///
/// The fit step of ADR 053 names them on its own `scale`. [`scaler_flags_prefix`] gives them to the
/// scalers that `ffmpeg` inserts by itself, for a change of the pixel format such as 4:2:2 to 4:2:0
/// or 10-bit to 8-bit in front of the `format` of a video chain ([`video_chain`]). Without that
/// prefix those converters use bicubic: ffmpeg 9.0.2 logs `auto_scale_0` with `flags:0x00000004`,
/// and with it the flags of this constant. `zscale` is not an alternative: zimg refuses a source
/// without colour tags ("no path between colorspaces"), and not every build has it.
pub(crate) const SCALER_FLAGS: &str = "lanczos+accurate_rnd+full_chroma_int";

/// Render the graph option that sets [`SCALER_FLAGS`] for every scaler of the graph, the ones that
/// `ffmpeg` inserts included: `sws_flags=<flags>`, which the graph syntax accepts only in front of
/// the first chain. Every graph that carries real video starts with it; the graph of the audio
/// process scales nothing.
fn scaler_flags_prefix() -> String {
    format!("sws_flags={SCALER_FLAGS}")
}

/// Render `plan` as the one-line `-filter_complex` graph, with the inputs of `inputs`.
///
/// The result is a single line: chains separated by `;`, with no newline and no trailing
/// separator. The export writes these exact bytes into a graph file of its work directory, with
/// no byte order mark and no line end, and the command names the file (ADR 055). ADR 014
/// measurement 13 found no single spelling of the graph-file option that every build reads:
/// `-/filter_complex` exists from ffmpeg 7.0, and `-filter_complex_script` does not exist in
/// ffmpeg 9.0.1. The probe of [`super::graph_file`] chooses one of the two.
///
/// The chains appear in `plan.segments` order, which is concat order, and the `concat` filter
/// consumes them in that same order. ADR 007 makes the project's array order authoritative
/// and forbids sorting it; concat order need not match source-PTS order, and nothing here
/// sorts or deduplicates.
///
/// # Preconditions
///
/// `plan.segments` must not be empty. [`build_plan`](super::plan::build_plan) rejects an
/// empty request with [`ExportErrorCode::NoSegments`](super::ExportErrorCode::NoSegments),
/// so an empty plan cannot arise from it, and a debug assertion catches a hand-built one:
/// the graph it would otherwise render carries `concat=n=0`, which ffmpeg rejects.
///
/// `inputs` must be the assignment of the pieces of `plan` that the command of the same process
/// opens ([`super::arguments::build_arguments`]); a debug assertion checks that it covers the
/// pieces.
///
/// The plan must also carry at least one of its two parts. A plan with neither would render
/// `concat=v=0:a=0`, which ffmpeg rejects too; `build_plan` never produces one, because it
/// refuses an audio-only export of a source without audio, and a debug assertion catches a
/// hand-built plan that has neither.
///
/// # Video
///
/// A plan with no video produces no video anywhere: no `trim` chain, no `split`, no `format`,
/// `v=0` on `concat`, and `[a]` as the only output label. This is the rule for audio below,
/// applied to the other part, so each part is one decision for the whole graph.
/// [`build_plan`](super::plan::build_plan) plans no video for an audio-only export, and that is
/// the plan that reaches this branch.
///
/// # Audio
///
/// A plan with no audio produces no audio anywhere: no `atrim` chain, no `asplit`, `a=0` on
/// `concat`, and `[v]` as the only output label. That plan comes from sources without audio,
/// and from a video-only export of any source; the two render the same graph. In a plan with
/// audio, a piece of a source without an audio stream generates the silence of its length at the
/// output rate and layout, which is ADR 004's silence generation (ADR 053). A segment of a source
/// *with* audio that the stream does not reach is a different case, and its own chain writes the
/// silence: see [`audio_end_pad`]. A source whose audio stream holds no packets is read nowhere,
/// and no `asplit` divides it: each chain of its pieces generates the silence of its segment, see
/// [`audio_silence_chain`].
///
/// This function treats audio as one decision for the whole graph rather than one per
/// segment. [`build_plan`](super::plan::build_plan) is the only producer of an
/// [`ExportPlan`], and it fills every segment's audio ticks exactly when
/// [`ExportPlan::audio`] is `Some`, so a plan carrying an audio stream but a segment without
/// ticks cannot arise from it; a debug assertion catches a hand-built one. Neither branch
/// would export successfully if it ever did arise, and the fallback is not the safe one of
/// the two -- it only moves where the failure lands. Writing the audio chains anyway
/// produces a graph whose `concat=a=1` flag disagrees with its inputs, which ffmpeg rejects
/// while parsing; falling back to video only produces a graph with no `[a]` label while the
/// argument builder still emits `-map "[a]"` and `-c:a` from a `plan.audio` that is still
/// `Some`, which ffmpeg rejects when it resolves the map. The debug assertion, not the
/// fallback, is what actually reports the condition.
#[must_use]
pub fn build_filter_graph(plan: &ExportPlan, inputs: &InputAssignment) -> String {
    debug_assert!(
        !plan.segments.is_empty(),
        "an export plan must carry at least one segment"
    );
    let video = plan.video.as_ref();
    let audio = resolve_audio(plan);
    debug_assert!(
        plan.audio.is_none() || audio.is_some(),
        "a plan that declares an audio stream must carry audio ticks on every segment"
    );
    debug_assert!(
        video.is_some() || plan.audio.is_some(),
        "an export plan must carry video, audio, or both"
    );

    let count = plan.segments.len();
    let gain = audio
        .as_ref()
        .and_then(|(planned, _)| audio_gain_chain(plan, planned));
    let audio_output = audio.as_ref().map(|(planned, ticks)| {
        let label = concat_audio_label(gain.as_ref());
        // With video, each piece has the length of its video.
        if video.is_some() {
            label.to_owned()
        } else {
            short_file_end(plan, ticks, planned.output_sample_rate) + label
        }
    });
    let concat = concat_chain(count, video.is_some(), audio_output.as_deref());
    let mut chains: Vec<String> = Vec::new();

    // The scaler flags go first, as the graph syntax requires. With video, the pixel format, the
    // `concat` and the cuts of the segments come next, ahead of the chains whose labels they read.
    // ffmpeg negotiates in text order, and this order puts the converter of a picture in front of
    // `fps`; see
    // `video_output_format`. Without video there is no picture to convert, and the `concat` stands
    // behind the chains.
    let closing_concat = if let Some(video) = video {
        chains.push(scaler_flags_prefix());
        chains.push(video_output_format(&video.pixel_format));
        chains.push(concat);
        chains.extend(video_cut_chains(plan));
        None
    } else {
        Some(concat)
    };

    // Every piece has an input when the graph reads video. Without video, only a piece whose chain
    // reads an audio stream has one.
    let layout = input_layout(plan, inputs, video.is_some());
    if video.is_some() {
        chains.extend(video_splitters(plan, &layout));
    }
    if audio.is_some() {
        chains.extend(audio_splitters(plan, &layout));
    }

    for (index, segment) in plan.segments.iter().enumerate() {
        if let Some(video) = video {
            chains.push(video_chain(plan, video, &layout, index, segment));
        }
        if let Some((planned, ticks)) = &audio {
            // `concat` pads the audio of a segment to its video when another segment follows, so
            // only the chains it does not pad need their own end; see `audio_end_pad`.
            let end = if video.is_some() && index + 1 < count {
                ChainEnd::Open
            } else if video.is_some() {
                ChainEnd::Padded
            } else {
                let output_rate = planned.output_sample_rate;
                let rate = plan.audio_tick_rate(index).unwrap_or(output_rate);
                ChainEnd::without_video(ticks[index], rate, output_rate)
            };
            chains.push(piece_audio_chain(
                plan,
                planned,
                &layout,
                index,
                ticks[index],
                end,
            ));
        }
    }

    chains.extend(closing_concat);
    chains.extend(gain);
    chains.join(";")
}

/// Render the graph of the encoder of an export whose audio has its own process
/// ([`ExportPlan::separate_audio_process`]), with the inputs of `inputs`.
///
/// It is the graph of one process with each audio chain replaced by a stand-in, and without the
/// gain chain of [`audio_gain_chain`]: the silence of the planned length of the segment, which
/// reads no input (`stand_in_audio_chain`). `concat`
/// therefore places the video of each segment where it places it when it reads the real audio,
/// at the end of the longer of the two, and its audio output goes to `anullsink`. The audio that
/// the encoder writes comes from the pipe of the audio process, which the argument builder maps
/// directly, outside this graph (ADR 043).
///
/// The graph has no audio input, and that is its purpose: ffmpeg configures a filter graph only
/// when each input link has a first frame, and it keeps each decoded video frame until then
/// (ADR 014 measurement 21).
///
/// # Preconditions
///
/// The plan carries video and audio, and every segment its ticks. A debug assertion reports a
/// plan without either part.
#[must_use]
pub fn build_video_graph(plan: &ExportPlan, inputs: &InputAssignment) -> String {
    debug_assert!(
        plan.separate_audio_process(),
        "the graph of the encoder needs video and audio ticks"
    );
    let (Some(video), Some((audio, ticks))) = (plan.video.as_ref(), resolve_audio(plan)) else {
        return build_filter_graph(plan, inputs);
    };
    let count = plan.segments.len();
    let labels: String = (0..count)
        .map(|index| format!("[v{index}][pa{index}]"))
        .collect();
    // The order of these three, and of the cuts behind them, is a rule; see `video_output_format`.
    let mut chains = vec![
        scaler_flags_prefix(),
        video_output_format(&video.pixel_format),
        format!("{labels}concat=n={count}:v=1:a=1[vc][pa]"),
    ];
    chains.extend(video_cut_chains(plan));
    let layout = input_layout(plan, inputs, true);
    let OutputTiming::ConstantFrameRate(output_rate) = video.timing;
    chains.extend(video_splitters(plan, &layout));
    for (index, segment) in plan.segments.iter().enumerate() {
        chains.push(video_chain(plan, video, &layout, index, segment));
        let rate = plan
            .audio_tick_rate(index)
            .unwrap_or(audio.output_sample_rate);
        let end = video_end_to_wait_for(plan, index, output_rate);
        let end = end.filter(|_| plan.kept_silence_waits);
        chains.push(stand_in_audio_chain(audio, rate, index, ticks[index], end));
    }
    chains.push("[pa]anullsink".to_owned());
    chains.join(";")
}

/// Render the graph of the audio process of an export with video
/// ([`ExportPlan::separate_audio_process`]), with the inputs of `inputs` that its pieces read.
///
/// It is the graph of one process with each video chain replaced by a stand-in: a video of
/// [`PlannedSegment::frames`] tiny frames at the output rate, which reads no input
/// (`stand_in_video_chain`). `concat` therefore pads the audio of each segment to the length of
/// its video, as it does when it reads the real video. Its video output, `[pv]`, is left
/// unconnected: the argument builder maps it to an output of the `null` muxer.
///
/// That output is not `nullsink`, and that is a measured requirement. A sink in the graph lets
/// ffmpeg request frames of `[pv]` whatever the audio output needs. When the stand-in video of a
/// segment has ended, `concat` answers each such request with the audio of that segment, and
/// `apad` writes silence without reading any input, so one pass of the graph wrote 570 s of
/// silence into the queue of `[a]`: 344 MiB, against 28 MiB for the same graph with a `null`
/// output, whose frames ffmpeg requests in step with the audio (ADR 043).
/// Every audio chain ends at exactly the length of its segment (`audio_exact_end`), so no silence
/// that `concat` pads is longer than the rounding of the frame count, and every chain has the
/// length of the stand-in silence that the encoder places its video against. The process writes
/// `[a]` to its stdout, and the encoder reads it (ADR 043).
///
/// The graph decodes no video, so no decoded video waits in it for the first audio frame.
///
/// # Preconditions
///
/// As for [`build_video_graph`], and every segment carries its frame count.
#[must_use]
pub fn build_audio_graph(plan: &ExportPlan, inputs: &InputAssignment) -> String {
    debug_assert!(
        plan.separate_audio_process(),
        "the graph of the audio process needs video and audio ticks"
    );
    let (Some(video), Some((audio, ticks))) = (plan.video.as_ref(), resolve_audio(plan)) else {
        return build_filter_graph(plan, inputs);
    };
    let count = plan.segments.len();
    let mut chains = Vec::new();
    // Only a piece whose chain reads an audio stream has an input here. The other pieces generate
    // their silence, as a stream without packets does (ADR 053).
    let layout = input_layout(plan, inputs, false);
    chains.extend(audio_splitters(plan, &layout));
    // The video of one process has the exact rate, and a plan of silence mostly has one process.
    let exact = !plan.reads_audio_stream();
    let OutputTiming::ConstantFrameRate(rate) = video.timing;
    let rate = if exact { rate } else { rate_of_color(rate) };
    for (index, segment) in plan.segments.iter().enumerate() {
        debug_assert!(
            segment.frames.is_some(),
            "a plan with video carries the frame count of every segment"
        );
        let frames = segment.frames.unwrap_or(0);
        let frames = frames.max(u64::from(needs_a_frame(plan, index, rate)));
        chains.push(stand_in_video_chain(video, index, frames, exact));
        chains.push(piece_audio_chain(
            plan,
            audio,
            &layout,
            index,
            ticks[index],
            ChainEnd::Exact,
        ));
    }
    let inputs: String = (0..count)
        .map(|index| format!("[pv{index}][a{index}]"))
        .collect();
    let gain = audio_gain_chain(plan, audio);
    let output = concat_audio_label(gain.as_ref());
    chains.push(format!("{inputs}concat=n={count}:v=1:a=1[pv]{output}"));
    chains.extend(gain);
    chains.join(";")
}

/// Render the stand-in for the video of one segment in the graph of the audio process:
/// `frames` frames of 2x2 pixels at the output frame rate, to the `[pv<index>]` label.
///
/// The video chain of the encoder has `fps=<rate>` and a cut at the same frame count
/// ([`video_cut_chains`]), so its frames carry the timestamps `0, 1, 2, ...` in the time base
/// `1/rate`, and `color` with the same rate gives the same. Only a rate with a numerator or a
/// denominator above 1,001,000 ([`MOST_IN_COLOR_RATE`]) can differ: ffmpeg 9.1 rounds
/// `60000029/1000000` to 60 for `color` and not for `fps`, which is 8.7 ms after five hours. `concat`
/// takes the length of a segment's video from those timestamps, so the stand-in gives the audio of the
/// segment the length that the real video gives it in the encoder. For a segment of one frame, both
/// lengths are 0 (ADR 085), and its audio alone gives the start of the next segment. The frame count
/// is the plan's rounding of the segment's length, the same term [`PlannedVideo::expected_frames`]
/// sums and the frame count check compares. The frames are 2x2 because nothing reads their pixels.
///
/// With `exact`, a rate that `color` would round goes through `fps` too, so it stays.
fn stand_in_video_chain(video: &PlannedVideo, index: usize, frames: u64, exact: bool) -> String {
    let OutputTiming::ConstantFrameRate(rate) = video.timing;
    let fps = if exact && rate_of_color(rate) != rate {
        format!(",fps={}/{}", rate.num(), rate.den())
    } else {
        String::new()
    };
    format!(
        "color=s=2x2:r={}/{}{fps},trim=end_frame={frames}[pv{index}]",
        rate.num(),
        rate.den()
    )
}

/// Render the stand-in for the audio of one segment in the graph of the encoder: the silence of
/// the planned length at `rate`, the rate its ticks count in ([`ExportPlan::audio_tick_rate`]),
/// converted to the output rate, to the `[pa<index>]` label. A piece of a source without an audio
/// stream counts its ticks at the output rate, as its own silence chain does (ADR 053).
///
/// The audio chain of the audio process ends at exactly `<out tick - in tick>` samples at the
/// source rate ([`audio_exact_end`]), also when its source audio overlaps itself, and its closing
/// `aformat` resamples to the output rate. The stand-in gives `concat` the same number of samples
/// through the same conversion, so `concat` places the video of the segment where it places it
/// with the real audio. One channel is enough, because the layout does not change the number of
/// samples, and nothing reads them.
///
/// `video_end` is the answer of [`video_end_to_wait_for`]. With an end, each frame of the silence that
/// comes too early gets a later time, so the last one ends with the video. `concat` gives the segment
/// the length of the longer stream, so its length stays, and `concat` has no silence of its own to
/// write.
///
/// The conversion can leave no frame at all, and `concat` then writes silence as before. This does not
/// stop the export. FFmpeg first asks for the output with the earliest time, and here this is the audio
/// (ADR 102 measurement 17).
fn stand_in_audio_chain(
    audio: &PlannedAudio,
    rate: u32,
    index: usize,
    ticks: (i64, i64),
    video_end: Option<i128>,
) -> String {
    let (in_tick, out_tick) = ticks;
    let length = out_tick.saturating_sub(in_tick).max(0);
    let rate_out = audio.output_sample_rate;
    let end = video_end.map_or_else(String::new, |end| {
        // The end of a frame is its time and its length, each rounded to a microsecond, as `concat`
        // calculates it.
        format!(
            ",asettb=1/{CONCAT_TIME_BASE},\
             asetpts='max(PTS,{end}-round(NB_SAMPLES*{CONCAT_TIME_BASE}/{rate_out}))'"
        )
    });
    format!(
        "anullsrc=r={rate}:cl=mono,atrim=end_sample={length},aformat=f=fltp:r={rate_out}{end}[pa{index}]"
    )
}

/// The parts of a second in which `concat` counts its times.
const CONCAT_TIME_BASE: i128 = 1_000_000;

/// The largest numerator and denominator that the filter `color` keeps in a frame rate
/// ([`stand_in_video_chain`]).
const MOST_IN_COLOR_RATE: i64 = 1_001_000;

/// The rate that the filter `color` uses for `rate`: the nearest one whose numerator and denominator are
/// not above [`MOST_IN_COLOR_RATE`]. It is the calculation of `av_reduce` in FFmpeg.
fn rate_of_color(rate: Rational) -> Rational {
    let (mut num, mut den) = (i128::from(rate.num()), i128::from(rate.den()));
    let most = i128::from(MOST_IN_COLOR_RATE);
    if num.max(den) <= most {
        return rate;
    }
    // The last two fractions of the continued fraction of the rate.
    let (mut before, mut last) = ((0, 1), (1, 0));
    while den != 0 {
        let step = |times: i128| (times * last.0 + before.0, times * last.1 + before.1);
        let next = step(num / den);
        if next.0.max(next.1) > most {
            // A smaller step can still be nearer than the last fraction.
            let fits = |last: i128, before: i128| (most - before).checked_div(last);
            let times = fits(last.0, before.0).into_iter();
            let times = times.chain(fits(last.1, before.1)).min().unwrap_or(0);
            if den * (2 * times * last.1 + before.1) > num * last.1 {
                last = step(times);
            }
            break;
        }
        (before, last) = (last, next);
        (num, den) = (den, num % den);
    }
    let numbers = i64::try_from(last.0).ok().zip(i64::try_from(last.1).ok());
    let found = numbers.and_then(|(num, den)| Rational::new(num, den));
    found.unwrap_or(rate)
}

/// The samples that FFmpeg gives at the rate `to` for `samples` at the rate `from`, or some less.
///
/// The conversion loses samples at the end of a very short piece. Counted at the lower one of the two
/// rates, it can lose all of a piece with less than 24 samples, and up to 5 samples of one with less than
/// 33 (ADR 102 measurement 17).
fn converted_samples(samples: i128, from: i128, to: i128) -> i128 {
    let lower = from.min(to);
    let count = samples * lower / from;
    let lost = match count {
        _ if from == to => 0,
        0..=23 => count,
        _ => ((34 - count) / 2).max(0),
    };
    (count - lost) * to / lower
}

/// The end of the video of the piece `index` in its segment, in units of [`CONCAT_TIME_BASE`], when
/// some versions of FFmpeg would never end behind it, or `None` for almost every piece (ADR 102). `rate`
/// is the rate of this video. In the audio process, it can be the rounded one of [`rate_of_color`].
///
/// `concat` pads the audio of a segment to the length of its video. It writes this silence at the
/// next request for audio. When a request for video comes first, and the next segment has no frame,
/// `concat` writes the silence in answer to it and does not say that it has more to do. FFmpeg 5.1,
/// 6.1 and 7.1 then wait for that frame for ever. This needs all of these:
///
/// - The piece has two frames or more. For `concat`, a video of one frame has no length
///   ([`stand_in_video_chain`]).
/// - The next piece has no frame.
/// - The video is longer than the audio by half a sample of the output or more. `concat` rounds a
///   shorter silence to none.
///
/// `concat` takes the time of the last frame and adds the mean duration of the frames in front of it,
/// each rounded to its time base. This calculates the same number. The last condition is not exact,
/// because the number of samples behind a conversion of the rate is not exact ([`converted_samples`]). A
/// piece near the limit counts too. That does no harm, because no output changes with the answer. FFmpeg 4.4
/// also rounds the rate of `fps` as `color` does, so the end can be another one there. It has no such
/// fault, and the encoder of an FFmpeg without the fault does not use this end
/// ([`ExportPlan::kept_silence_waits`]).
fn video_end_to_wait_for(plan: &ExportPlan, index: usize, rate: Rational) -> Option<i128> {
    let audio = plan.audio.as_ref()?;
    let piece = plan.segments.get(index)?;
    let frames = i128::from(piece.frames?);
    if frames < 2 || plan.segments.get(index + 1)?.frames != Some(0) {
        return None;
    }
    // FFmpeg rounds to the nearest number, and none of these is negative.
    let rounded = |dividend: i128, divisor: i128| (2 * dividend + divisor) / (2 * divisor);
    let (num, den) = (i128::from(rate.num()), i128::from(rate.den()));
    let last = rounded((frames - 1) * den * CONCAT_TIME_BASE, num);
    let end = rounded(last * frames, frames - 1);

    let ticks = piece.audio_out_tick?.saturating_sub(piece.audio_in_tick?);
    let from = i128::from(plan.audio_tick_rate(index)?);
    let to = i128::from(audio.output_sample_rate);
    let samples = converted_samples(i128::from(ticks.max(0)), from, to);
    // `concat` rounds the end of the audio too.
    (2 * (end + 1) * to >= (2 * samples + 1) * CONCAT_TIME_BASE).then_some(end)
}

/// Whether some versions of FFmpeg would never end with the graph of one process of `plan`
/// ([`video_end_to_wait_for`]). There, `concat` writes the audio of the file and its video, so none of
/// its inputs can have another length. The encoder of two processes has the same video, and it also needs
/// a stand-in with another end then ([`ExportPlan::kept_silence_waits`]).
#[must_use]
pub fn waits_for_a_frame(plan: &ExportPlan) -> bool {
    let Some(video) = &plan.video else {
        return false;
    };
    let OutputTiming::ConstantFrameRate(rate) = video.timing;
    (0..plan.segments.len()).any(|index| needs_a_frame(plan, index, rate))
}

/// Whether `concat` needs a frame from the piece `index`, which has none, so that it does not wait for
/// ever ([`video_end_to_wait_for`]). For `concat`, one frame has no length, so nothing else changes. This
/// does not need the answer of [`ExportPlan::kept_silence_waits`], which an audio job does not have.
fn needs_a_frame(plan: &ExportPlan, index: usize, rate: Rational) -> bool {
    index > 0 && video_end_to_wait_for(plan, index - 1, rate).is_some()
}

/// Pair the plan's audio stream with every segment's tick boundary, or report no audio.
///
/// The `collect` into an `Option<Vec<_>>` is the whole-graph decision described on
/// [`build_filter_graph`]: one segment missing a tick means no audio anywhere, never a
/// half-written audio path.
fn resolve_audio(plan: &ExportPlan) -> Option<(&PlannedAudio, Vec<(i64, i64)>)> {
    let planned = plan.audio.as_ref()?;
    let ticks: Option<Vec<(i64, i64)>> = plan
        .segments
        .iter()
        .map(|segment| segment.audio_in_tick.zip(segment.audio_out_tick))
        .collect();
    Some((planned, ticks?))
}

/// One input of a command: the input of the assignment it opens, and the pieces whose chains read
/// it in this command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GraphInput {
    /// The number of the input in [`InputAssignment::inputs`]. Its seek and its FLV slice come
    /// from there, so every process that opens it opens it the same way.
    pub assigned: usize,
    /// The index of the source in [`ExportPlan::sources`].
    pub source: usize,
    /// The pieces that read this input in this command, in export order.
    pub pieces: Vec<usize>,
}

impl GraphInput {
    /// True when `split` and `asplit` divide this input among its pieces: it feeds more than one.
    /// An input of one piece feeds the chains of that piece directly.
    pub fn splits(&self) -> bool {
        self.pieces.len() > 1
    }
}

/// The inputs of one command, and the input that each piece reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InputLayout {
    /// The inputs, in command order: input `k` is `inputs[k]`.
    pub inputs: Vec<GraphInput>,
    /// For each piece, the number of the input it reads, or `None` for a piece whose chain reads
    /// no input in this command.
    pub piece_input: Vec<Option<usize>>,
}

impl InputLayout {
    /// The number of the input that the chains of `piece` read directly, or `None` when they read
    /// the outputs of `split` and `asplit`, or no input.
    fn direct_input(&self, piece: usize) -> Option<usize> {
        self.piece_input[piece].filter(|number| !self.inputs[*number].splits())
    }
}

/// The inputs of the command of one process of `plan`, from the assignment `inputs`, which the
/// graph and the argument builder must agree on.
///
/// With `every_piece`, each piece reads its input: the encoder and every command that reads the
/// video of each piece. Without it, only a piece whose chain reads an audio stream does
/// ([`ExportPlan::piece_reads_audio`]): the audio process of ADR 043, and the one process of an
/// export without video. A piece that generates silence needs no input (ADR 053), and an input that
/// no piece of the process reads is not opened. That choice is made for each source, so an input
/// is read whole or not at all.
///
/// The inputs keep the order of the assignment, the order of their first piece. With one input for
/// each piece, input `i` is piece `i` in the encoder, as before ADR 055.
pub(crate) fn input_layout(
    plan: &ExportPlan,
    inputs: &InputAssignment,
    every_piece: bool,
) -> InputLayout {
    debug_assert!(
        inputs.piece_count() == plan.segments.len()
            && inputs.inputs().iter().all(|input| input
                .pieces
                .iter()
                .all(|piece| plan.segments[*piece].source == input.source)),
        "the assignment covers the pieces of the plan, each from its own source"
    );
    let mut layout = InputLayout {
        inputs: Vec::new(),
        piece_input: vec![None; plan.segments.len()],
    };
    for (assigned, input) in inputs.inputs().iter().enumerate() {
        let pieces: Vec<usize> = input
            .pieces
            .iter()
            .copied()
            .filter(|piece| every_piece || plan.piece_reads_audio(*piece))
            .collect();
        if pieces.is_empty() {
            continue;
        }
        let number = layout.inputs.len();
        for piece in &pieces {
            layout.piece_input[*piece] = Some(number);
        }
        layout.inputs.push(GraphInput {
            assigned,
            source: input.source,
            pieces,
        });
    }
    layout
}

/// Render the `split` chain of each input of `layout` that feeds more than one piece, for the
/// video chains of its pieces.
fn video_splitters(plan: &ExportPlan, layout: &InputLayout) -> Vec<String> {
    layout
        .inputs
        .iter()
        .enumerate()
        .filter(|(_, input)| input.splits())
        .map(|(number, input)| {
            let stream_index = plan.sources[input.source].video_stream_index;
            splitter_chain(
                &format!("[{number}:{stream_index}]"),
                "split",
                "sv",
                &input.pieces,
            )
        })
        .collect()
}

/// Render the `asplit` chain of each input of `layout` that feeds more than one piece and whose
/// source has an audio stream that the chains read.
fn audio_splitters(plan: &ExportPlan, layout: &InputLayout) -> Vec<String> {
    layout
        .inputs
        .iter()
        .enumerate()
        .filter(|(_, input)| input.splits())
        .filter_map(|(number, input)| {
            let stream = plan.sources[input.source]
                .audio
                .as_ref()
                .filter(|stream| stream.reads_stream())?;
            // The rate pin goes in front of `asplit`, not on each branch behind it: this
            // chain's head *is* the input link, so one filter pins it directly. See
            // `audio_source`.
            Some(splitter_chain(
                &audio_source(plan, stream, number, &input.pieces),
                "asplit",
                "sa",
                &input.pieces,
            ))
        })
        .collect()
}

/// Render the `split`/`asplit` chain that feeds the chains of `pieces` from one input.
///
/// `source` is the text in front of the splitter: the input link, and for audio [`audio_source`],
/// which holds the rate too. The video link needs no such pin, because ADR 014 measurement 3 found
/// the video input link time base equal to the video stream's own with or without a seek. Each
/// output is labelled with the number of its piece.
fn splitter_chain(source: &str, filter: &str, label: &str, pieces: &[usize]) -> String {
    let outputs: String = pieces
        .iter()
        .map(|piece| format!("[{label}{piece}]"))
        .collect();
    let count = pieces.len();
    format!("{source}{filter}={count}{outputs}")
}

/// Render what stands in front of the first filter that reads the audio of the input `number`,
/// whose source has the audio `stream`. `pieces` holds the pieces of the input.
///
/// That is the input link with its rate pin ([`audio_input_pin`]). When the source has graphs in
/// front of its inputs, it is the output of the one in front of this input. That graph already
/// gives the audio at the rate of the source, with one tick for each sample (ADR 098,
/// [`super::front_graph`]). When a piece of the input starts in front of zero, that graph moves all
/// times up, and an `asetpts` here moves them back down ([`front_shift`]).
fn audio_source(
    plan: &ExportPlan,
    stream: &SourceAudio,
    number: usize,
    pieces: &[usize],
) -> String {
    if stream.front.is_none() {
        let pin = audio_input_pin(stream);
        return format!("[{number}:{}]{pin}", stream.stream_index);
    }
    let name = front_graph_name(number);
    match front_shift(plan, pieces) {
        0 => format!("[{name}]"),
        shift => format!("[{name}]asetpts=PTS-{shift},"),
    }
}

/// Render the `aformat` that holds an audio **input** link at the source's own sample rate,
/// with the trailing comma that joins it to the filter behind it.
///
/// This is the one filter in the graph that exists to defeat an ffmpeg behaviour rather than
/// to express a decision, so it reads as redundant beside [`audio_output_format`] at the end
/// of the same chain. When the preset keeps the source rate, the two filters even render the
/// same number. It is still not redundant, and it stays on every chain whatever the preset
/// asks for. **Deleting it silently desynchronizes every export that seeks and resamples.**
///
/// ADR 014 measurement 17 has the behaviour. FFmpeg negotiates one sample rate over a filter
/// link, and it configures an input's audio buffer source at whatever the link settles on.
/// With no `-ss`, that is the source stream's own rate. With `-ss` -- which ADR 014's "The
/// seek" puts on almost every export -- the negotiation instead pulls the *output* rate
/// backwards through the graph, out of the rate [`audio_output_format`] closes the chain at
/// (48000 in the measurement), and the input arrives already resampled. The `atrim` boundaries
/// do not follow: the plan computes them as
/// `round(pts * videoTimeBase * sampleRate)` in the source's rate, and `atrim` reads them in
/// whatever unit its input link happens to use. On the measured 44100 Hz source,
/// `start_pts=441000` therefore means 10 s without the seek and 9.1875 s with it -- the cut
/// starts early, and the segment loses length in proportion to its position in the source. A
/// 1.000000 s segment measured 0.918750 s.
///
/// Nothing downstream can catch that. The video frame count is untouched, so ADR 014's
/// `frameCountMismatch` guard passes, ffmpeg exits zero, and the export ships with the audio
/// seconds out of step with the picture. A source already at the output rate hides the fault
/// completely, because the two rates agree -- which is also why a preset that keeps the source
/// rate never shows it, and why that is no reason to drop the pin for such a preset.
///
/// Pinning the link to [`SourceAudio::sample_rate`] restores the boundary: the constraint
/// applies to this filter's *input* link as well as its output, so it reaches back to the
/// buffer source and the ticks are read in the unit they were computed in. The pin therefore
/// has to sit on the input link itself -- in front of `atrim`, and in front of `asplit` for an
/// input of several pieces rather than on the branches behind it, which is also one filter
/// instead of one for each segment.
///
/// `r` is the short name of `sample_rates`, for the reason [`audio_output_format`] gives.
fn audio_input_pin(stream: &SourceAudio) -> String {
    format!("aformat=r={},", stream.sample_rate)
}

/// Render the expression of `setpts` or `asetpts` that moves `tick` to timestamp 0: `PTS-<tick>`, or
/// `PTS+<magnitude>` for a negative tick, which ADR 002 permits.
fn moved_to_zero(tick: i64) -> String {
    if tick < 0 {
        format!("PTS+{}", tick.unsigned_abs())
    } else {
        format!("PTS-{tick}")
    }
}

/// The filter that starts the frames of a segment at output frame 0, or writes none of them.
///
/// It drops the frames in front of the In point, which have negative numbers. Then a frame passes
/// when it is frame 0, or when a frame passed before it. So a segment whose first picture comes too
/// late writes no frame at all, and `commands::export::verified_frame_count` reports it.
///
/// A `trim=start_pts=0` would let the later frames pass, and that is not safe. When the pictures of a
/// source change their size or their pixel format, ffmpeg builds the graph again in the middle of a
/// segment. The first graph has written the frames up to the change. The second one would write the
/// frames behind it, so the count could be right. But `concat` calculates the length of a segment
/// from its number of frames and its last time, and that is right only for a segment that starts at
/// 0. The next segment then started one frame late in two measured exports, and nothing reported it
/// (ADR 100 measurement 6). For a source in which the plan finds a change of the size or of the sample
/// aspect ratio, ffmpeg keeps the graph (ADR 101).
///
/// `prev_selected_n` is not a number until a frame passes, and `gte` then gives 0.
const FROM_FRAME_ZERO: &str = "select='eq(pts,0)+gte(prev_selected_n,0)'";

/// Render one segment's video chain, from its input link to `[f<index>]`. The chain of
/// [`video_cut_chains`] reads that label and writes the `[v<index>]` that `concat` reads:
///
/// ```text
/// [f<index>]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=<frames>[v<index>];
/// <input>trim=start_pts=<in - lead>:end_pts=<out>,setpts=PTS-<in>[,<fit>],format=<format>,
/// fps=<rate>[f<index>]
/// ```
///
/// The `format` in front of `fps` names the pixel format of the output, so ffmpeg converts a
/// picture before `fps` repeats it; see [`video_output_format`].
///
/// **The second chain cuts behind `fps`, on the numbers of the output frames.** The first `trim`
/// drops the pictures at and behind the Out point. But it gives `fps` the time of the first of them
/// as the end, and `fps` repeats the last picture up to there. An Out point between two pictures
/// could therefore give one frame too many, and an Out point 1 s inside a stop of 30 s gave 870. The
/// audio of each later segment then started in front of its video (ADR 100). [`FROM_FRAME_ZERO`] and
/// the last `trim` keep the frames from 0 up to [`PlannedSegment::frames`], so a segment never has
/// more frames than the plan. The audio process gives its stand-in the same count (ADR 043).
///
/// `fps` rounds the time of the end as the plan rounds the length. For a segment with
/// [`PlannedSegment::rounds_end_up`], that can give one frame too few, so
/// `fps=<rate>:eof_action=pass` rounds its end up. No other segment has this option, because it can
/// hide a source that ended one frame too early.
///
/// **The chain subtracts the In point, not the time of its first picture**, as the audio chain does
/// ([`audio_chain`]). An In point between two pictures otherwise moved the video of the segment, and
/// could take a frame from its end. The first `trim` keeps the pictures of
/// [`PlannedSource::video_lead_ticks`] in front of the In point. Frame 0 shows the last picture whose
/// time rounds to frame 0 or lies in front of it. So it can show the picture that is on screen at the
/// In point when no picture starts there.
///
/// The chain adds no frame. A segment whose pictures start too late or end too early for its frames
/// has fewer frames than the plan, and the frame count check finds it. The check does not find each
/// picture that a read lost: the picture in front of it then stays on screen.
fn video_chain(
    plan: &ExportPlan,
    video: &PlannedVideo,
    layout: &InputLayout,
    index: usize,
    segment: &PlannedSegment,
) -> String {
    let source = &plan.sources[segment.source];
    let input = match layout.direct_input(index) {
        Some(number) => format!("[{number}:{}]", source.video_stream_index),
        None => format!("[sv{index}]"),
    };
    // ADR 014's "Output timing": version 1 always writes constant-frame-rate output, because
    // `concat` needs one frame rate and a variable-frame-rate source has none. The decision
    // also requires a later variable-frame-rate mode to be an addition, and this `match` is
    // where it lands: that mode omits the `fps` filter instead of choosing a different rate,
    // so the choice cannot be a rate lookup on an unconditional filter. It also needs another
    // cut than `video_cut_chains`, because it has no frame count. Every chain has the one rate of
    // the plan, so `concat` always sees one rate (ADR 053).
    let timing = match video.timing {
        OutputTiming::ConstantFrameRate(rate) => format!(
            ",fps={}/{}{}",
            rate.num(),
            rate.den(),
            if segment.rounds_end_up {
                ":eof_action=pass"
            } else {
                ""
            }
        ),
    };
    // The fit step of ADR 053, for a source whose frames do not already have the size and the SAR
    // of the canvas: a plan that keeps the size of the sources emits none of it.
    //
    // `setsar=1` overwrites the sample aspect ratio; it does not preserve it. ADR 014
    // measurement 16 has the case: on a source that does not have square pixels the filter alone
    // compresses the picture horizontally. Here the `scale` in front of it has already drawn the
    // picture at its display aspect ratio on square pixels, so `setsar=1` states the truth. With no
    // fit step, a source keeps its own SAR, and the export looks like the preview.
    //
    // The step comes before `fps`, so it does not scale the frames that `fps` repeats.
    let fit = match (&source.fit, video.canvas) {
        (Some(SourceFit::Whole(fit)), Some(canvas)) => fit_step(*fit, canvas),
        (Some(SourceFit::EachPicture(fit)), Some(canvas)) => each_picture_fit_step(fit, canvas),
        // ADR 102: FFmpeg inserts a scaler only for the pixel format of the first picture. A graph
        // that stays needs one for each other format too. It keeps the size, so it changes nothing
        // in a picture that already has the format of the output. FFmpeg 9.1 also converts each picture
        // to the one range and the one matrix that the output of this filter has (ADR 105).
        _ if segment.keeps_graph => format!(",scale=flags={SCALER_FLAGS}"),
        _ => String::new(),
    };
    let in_pts = segment.in_pts.value();
    let head = format!(
        "{input}trim=start_pts={}:end_pts={},setpts={}",
        in_pts.saturating_sub(source.video_lead_ticks),
        segment.out_pts.value(),
        moved_to_zero(in_pts)
    );
    let format = &video.pixel_format;
    format!("{head}{fit},format={format}{timing}[f{index}]")
}

/// Render the chains that cut the video of each segment behind its `fps`, from `[f<index>]` to
/// `[v<index>]`: [`FROM_FRAME_ZERO`], and then `trim` at [`PlannedSegment::frames`]. [`video_chain`]
/// says why the segments need them.
///
/// They are chains of their own because of their place in the text, right behind the `concat`. At the
/// end of the video chains, they let ffmpeg convert each repeated picture; see
/// [`video_output_format`].
fn video_cut_chains(plan: &ExportPlan) -> impl Iterator<Item = String> + '_ {
    plan.segments.iter().enumerate().map(|(index, segment)| {
        debug_assert!(
            segment.frames.is_some(),
            "a plan with video carries the frame count of every segment"
        );
        let frames = segment.frames.unwrap_or(0);
        format!("[f{index}]{FROM_FRAME_ZERO},trim=end_frame={frames}[v{index}]")
    })
}

/// Render the fit step of ADR 053, with its leading comma:
/// `scale=<w>:<h>:flags=<SCALER_FLAGS>,setsar=1,pad=<W>:<H>:<x>:<y>`.
///
/// The plan computed every number, so the chain does not depend on the scale options of one
/// `ffmpeg` version. The padding is black, the default colour of `pad`.
fn fit_step(fit: VideoFit, canvas: Resolution) -> String {
    let VideoFit {
        width,
        height,
        x,
        y,
    } = fit;
    let Resolution { w, h } = canvas;
    format!(",scale={width}:{height}:flags={SCALER_FLAGS},setsar=1,pad={w}:{h}:{x}:{y}")
}

/// Render the fit step of a source whose pictures change (ADR 101), with its leading comma. It is
/// the step of [`fit_step`] with expressions in the place of the numbers, and with `eval=frame`, so
/// each picture gets the numbers for its own size.
///
/// The expressions are the rule of `plan::fit_on_canvas`. For a picture of `iw`x`ih` with the sample
/// aspect ratio `n`/`d` on a canvas `W`x`H`, the picture is wider than the canvas when `iw*n*H` is
/// more than `ih*d*W`. Its width is then `W`, and its height is `ih*d*W/(iw*n)`, rounded to the
/// nearest even number. FFmpeg calculates in double precision. The products are whole numbers, and
/// the one division gives an exact answer whenever that is a whole number. So the rounding of a tie
/// is the one of the plan.
///
/// `n` and `d` are numbers of the plan. A value of `scale` for them would be wrong behind a change:
/// FFmpeg 6.1 and 7.1 keep the one of the first picture (ADR 101 measurement 7).
fn each_picture_fit_step(fit: &PictureFit, canvas: Resolution) -> String {
    let Resolution { w, h } = canvas;
    let n = number_by_size(fit, Rational::num);
    let d = number_by_size(fit, Rational::den);
    let (across, down) = (format!("iw*{n}"), format!("ih*{d}"));
    let wider = format!("gt({across}*{h},{down}*{w})");
    let width = format!("max(2,2*floor({across}*{h}/({down})/2+0.5))");
    let height = format!("max(2,2*floor({down}*{w}/({across})/2+0.5))");
    format!(
        ",scale=w='if({wider},{w},{width})':h='if({wider},{height},{h})':flags={SCALER_FLAGS}\
         :eval=frame,setsar=1\
         ,pad={w}:{h}:'2*floor(({w}-iw)/4)':'2*floor(({h}-ih)/4)':eval=frame"
    )
}

/// The numerator or the denominator (`side`) of the sample aspect ratio of a picture, as a factor of
/// an expression: a number, or a sum that depends on the size of the picture when some sizes have
/// another one.
fn number_by_size(fit: &PictureFit, side: impl Fn(Rational) -> i64) -> String {
    let usual = side(fit.sample_aspect_ratio);
    let mut sum = usual.to_string();
    for &(width, height, sar) in &fit.others {
        let more = side(sar) - usual;
        if more != 0 {
            sum.push_str(&format!("{more:+}*eq(iw,{width})*eq(ih,{height})"));
        }
    }
    if sum.contains('*') {
        format!("({sum})")
    } else {
        sum
    }
}

/// Render the `aresample` that writes silence where a segment's audio has no samples: in front
/// of its first sample, and in a gap inside the stream.
///
/// `first_pts=0` states that the output starts at timestamp 0, which is the segment's In point
/// once [`audio_timestamp_reset`] has run. With that option libswresample turns on its
/// timestamp compensation, as `async=1` would, so `async=1` adds bytes and changes nothing. The
/// defaults then decide what is compensated: a first sample more than 1 ms after timestamp 0 is
/// preceded by silence, a gap of more than 0.1 s (`min_hard_comp`) inside the segment is filled
/// with silence, and an overlap of more than 0.1 s is dropped. Nothing is stretched. A shorter
/// gap inside a segment stays unfilled: the rest of that segment plays early by up to 0.1 s, and
/// `concat` or [`audio_end_pad`] pads the end of the segment, so the next one starts in sync
/// again.
///
/// The filter's output rate is the source rate, [`SourceAudio::sample_rate`]. It therefore
/// resamples nothing. When the closing [`audio_output_format`] asks for another rate, ffmpeg
/// still inserts its own resampler in front of it, as it did before this filter existed. The
/// filter converts only the channel layout, which ffmpeg converted ahead of the cut before.
/// Without the rate, this filter also took over the resampling, and M7 found the samples of a
/// downmix with a resample (stereo or 5.1 at 44100 Hz to mono or stereo at 48000 Hz) up to
/// 9.5e-7 away from those of the earlier graph: one conversion rounds differently from two. With
/// the rate, every case M7 measured gave the same samples. The rate costs 6 or 7 bytes in each
/// chain.
fn audio_gap_fill(stream: &SourceAudio) -> String {
    format!("aresample={}:first_pts=0", stream.sample_rate)
}

/// Render the `asetpts` that moves a segment's In point to timestamp 0 ([`moved_to_zero`]). The tick
/// can be negative (see [`PlannedSegment::audio_in_tick`]).
///
/// A chain with cuts moves the audio behind each cut further; see [`cut_audio_chain`].
///
/// The tick is the plan's [`PlannedSegment::audio_in_tick`], the same number `atrim` cuts at,
/// in the unit the input link counts in, which [`audio_input_pin`] holds at the source rate.
/// ffmpeg evaluates the expression in double precision, as it evaluated `PTS-STARTPTS`, and
/// that is exact for every tick below 2^53: about 1500 years at 192000 Hz.
fn audio_timestamp_reset(in_tick: i64) -> String {
    format!("asetpts={}", moved_to_zero(in_tick))
}

/// Render the filters that pad a segment's audio with silence to its planned length:
/// `apad=whole_len=<out tick - in tick>,asetpts=N`.
///
/// `atrim` passes no sample for a segment that lies wholly before the first sample of the source
/// audio or wholly after the last one, and none for the part of a segment after the last sample.
/// [`audio_gap_fill`] fills only *in front of* a sample, so such a chain wrote nothing, or ended
/// early. `concat` pads the audio of a segment to the length of its video when another segment
/// follows it. It never pads the last segment, and it pads nothing in a graph without video. ADR
/// 014 measurement 23 (ffmpeg 9.0.2) found the results without this pad:
///
/// - With one segment wholly outside the audio, ffmpeg failed with "Could not open encoder before
///   EOF" when no input gave an audio frame. Otherwise it exited zero and wrote an MP4 without an
///   audio track, which the frame count check passes.
/// - With a last segment wholly outside the audio, the audio track ended with the segment before.
/// - An audio-only export wrote nothing for such a segment, so its later segments came earlier in
///   the file than in the export with video (ADR 036).
///
/// [`build_filter_graph`] therefore pads exactly the chains `concat` does not pad: the last chain
/// of a graph with video, and every chain of a graph without video.
///
/// `whole_len` is a minimum count of samples on the link that `apad` reads, at the source rate
/// that [`audio_gap_fill`] sets. ffmpeg inserts its own resampler behind these filters, in front
/// of the closing [`audio_output_format`]; the measurement found it there in every graph. The
/// length is the difference of the plan's ticks, the numbers `atrim` cuts at, so a chain whose
/// audio covers the segment without a gap already holds that many samples, and `apad` adds none.
/// A gap of 0.1 s or less inside the segment, which [`audio_gap_fill`] leaves unfilled, comes
/// back as silence at the end of the segment: the samples after the gap stay early, as they were,
/// and the segment still ends at its length. `apad` never removes a sample.
///
/// `asetpts=N` is necessary. `apad` stamps its silence with the timestamp after the last frame
/// it passed, and with no timestamp when it passed none. `concat` rescales that missing value as
/// a number, and the measurement found such frames at about -9.2e18 behind `concat`. ffmpeg 9.0.2
/// repaired them before the encoder, which it does not document. `N` is the count of samples in
/// front of each frame, in the time base of 1/rate that [`audio_gap_fill`] gives the link, and
/// that filter already numbers its output contiguously from 0. So `N` changes nothing in a chain
/// whose audio covers the segment, and it numbers the silence after the last frame.
///
/// The silence streams: `apad` writes a frame only when the next filter asks for one. A last
/// segment of 575 s after the end of 48000 Hz 5.1 audio peaked at 42 MiB, against 45 MiB for a
/// source whose audio covers it. The padding of `concat` is not streamed: the same segment with
/// another one behind it took 900 MiB. A pad in every chain of a graph with video removes that
/// cost too. The one command of ADR 014 had no room for it at its limit of pieces, and
/// the audio process of ADR 043 has: every chain of [`build_audio_graph`] carries it, cut to the
/// length ([`audio_exact_end`]).
///
/// On sources whose audio covers every segment, measurement 23 found the video and audio frames
/// that leave the graph identical by framemd5 with and without the pad, in 441 runs: MP4, MKV,
/// MPEG-TS and MOV, 32000 to 48000 Hz, mono, stereo and 5.1, 1, 3 and 100 segments, every graph
/// shape, at the source format, at 48000 Hz stereo and at 44100 Hz mono.
///
/// Two of these results depend on ffmpeg behaviour that ffmpeg does not document. ffmpeg merges
/// the formats of the links in the order of the filters in the graph text, and that order keeps
/// the link into `apad` at the source rate and puts the resampler behind `asetpts=N`. And
/// `asetpts=N` is an identity only because [`audio_gap_fill`] numbers its output from 0 without a
/// gap. A later ffmpeg can change either, and measurement 23 must then be repeated.
fn audio_end_pad(in_tick: i64, out_tick: i64) -> String {
    debug_assert!(
        in_tick <= out_tick,
        "a planned segment cannot end before it starts"
    );
    let length = out_tick.saturating_sub(in_tick).max(0);
    format!("apad=whole_len={length},asetpts=N")
}

/// Render the filters that give a chain of the audio process exactly the length of its segment:
/// [`audio_end_pad`] with `atrim=end_sample=<out tick - in tick>` between its two filters.
///
/// The end pad adds silence up to the length and never removes a sample. A chain whose source audio
/// overlaps itself by less than 0.1 s keeps the overlap ([`audio_gap_fill`]), and is then longer
/// than its segment. In the graph of one process, `concat` moved the video of the next segment by
/// that much. The encoder of ADR 043 places its video against a stand-in silence of exactly the
/// length (`stand_in_audio_chain`), so a longer chain would put the audio of every later segment
/// behind its video, by the sum of the overlaps. A file joined with `-c copy` overlaps by about 21
/// ms at each join. The cut drops the samples past the length, at the end of the segment, and keeps
/// each segment in step with its video.
fn audio_exact_end(in_tick: i64, out_tick: i64) -> String {
    debug_assert!(
        in_tick <= out_tick,
        "a planned segment cannot end before it starts"
    );
    let length = out_tick.saturating_sub(in_tick).max(0);
    format!("apad=whole_len={length},atrim=end_sample={length},asetpts=N")
}

/// The samples that audio needs, at the rate in front of a conversion and at the rate behind it, so
/// that the conversion keeps its length ([`short_piece_end`], [`short_file_end`]).
const CONVERTED_PIECE_SAMPLES: i64 = 64;

/// The samples of the output that are nearest to a piece of `length` samples, and one sample at least.
/// `from` is the rate of the piece, and `to` is the rate of the output.
fn output_samples(length: i128, from: u32, to: u32) -> i128 {
    let (from, to) = (i128::from(from), i128::from(to));
    ((2 * length * to + from) / (2 * from)).max(1)
}

/// The least number of samples in a file without video, at the rate `rate` of the output: 9 ms, and
/// [`CONVERTED_PIECE_SAMPLES`] at least. 9 ms are more than 64 samples at 8000 Hz, and less than one
/// step of an audio source.
///
/// The check of the finished file expects this length too ([`super::PlannedAudio::expected_duration`]).
pub(super) fn least_file_samples(rate: u32) -> i64 {
    ((9 * i64::from(rate) + 999) / 1000).max(CONVERTED_PIECE_SAMPLES)
}

/// Render the silence behind the joined audio of a graph without video, with a comma in front, when
/// the whole samples of its pieces are fewer than [`least_file_samples`]. Each other graph has no such
/// filter.
///
/// The encoder can need another rate than the output: Opus has no 44100 Hz, and AAC has no rate below
/// 7350 Hz. ffmpeg then converts the audio again, behind the graph. From a very short file, this
/// conversion gives no samples at all, and the file has no packets (ADR 109, measurement 8).
///
/// `ticks` are the audio ticks of each piece. A piece counts with the whole samples of the output that fit
/// in it, because its chain always gives these. It can have none: the two points of a short piece can
/// have the same tick. The pad adds nothing to a file that is long enough, and `asetpts=N` gives its
/// silence the timestamps, as in [`audio_end_pad`]. `concat` counts in microseconds, so `asettb` gives
/// the count of the samples its time base.
fn short_file_end(plan: &ExportPlan, ticks: &[(i64, i64)], rate: u32) -> String {
    let samples = ticks.iter().enumerate().map(|(index, &(from, to))| {
        let length = i128::from(to.saturating_sub(from).max(0));
        let piece_rate = plan.audio_tick_rate(index).unwrap_or(rate);
        length * i128::from(rate) / i128::from(piece_rate)
    });
    let least = least_file_samples(rate);
    if samples.sum::<i128>() < i128::from(least) {
        format!(",apad=whole_len={least},asettb=1/{rate},asetpts=N")
    } else {
        String::new()
    }
}

/// Render the end of a chain whose piece is too short for the conversion from its rate, `from`, to
/// the rate of the output, `to`: silence behind the piece, the conversion, and a cut at the length of
/// the piece. The silence has one second or more, so that it also has [`CONVERTED_PIECE_SAMPLES`] at
/// least at the lower one of the two rates.
///
/// The converter of ffmpeg loses samples at the end of its audio. A piece with
/// [`CONVERTED_PIECE_SAMPLES`] or more at both rates keeps its length, to less than one sample of
/// the output. A shorter one can lose a part of its samples or all of them. With video, `concat`
/// pads it to the length of its video. Without video, the piece is then not in the file, and each
/// later piece comes early (ADR 109, measurement 7). Behind the silence, the converter loses only
/// silence.
///
/// The cut is at the sample of the output that is nearest to the end of the piece, and behind one
/// sample at least. So a file of such pieces alone still has audio.
fn short_piece_end(in_tick: i64, out_tick: i64, from: u32, to: u32) -> String {
    let length = i128::from(out_tick.saturating_sub(in_tick).max(0));
    let samples = output_samples(length, from, to);
    let (second, lower) = (i128::from(from), i128::from(from.min(to)));
    let least = (i128::from(CONVERTED_PIECE_SAMPLES) * second + lower - 1) / lower;
    let padded = length + second.max(least);
    format!("apad=whole_len={padded},asetpts=N,aresample={to},atrim=end_sample={samples}")
}

/// How [`audio_chain`] ends, in front of its closing format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChainEnd {
    /// No end of its own: `concat` pads the chain to the length of its video.
    Open,
    /// The end pad, which gives the chain at least the length of its segment ([`audio_end_pad`]).
    Padded,
    /// The end pad and a cut, which give the chain exactly the length of its segment
    /// ([`audio_exact_end`]).
    Exact,
    /// The end of a piece that is too short for the conversion of its rate ([`short_piece_end`]).
    Short {
        /// The rate of the piece.
        from: u32,
        /// The rate of the output.
        to: u32,
    },
}

impl ChainEnd {
    /// The end of a chain in a graph without video, for the audio of `ticks` at the rate `from`,
    /// when the output has the rate `to`.
    fn without_video(ticks: (i64, i64), from: u32, to: u32) -> Self {
        let length = i128::from(ticks.1.saturating_sub(ticks.0).max(0));
        // The samples at the lower one of the two rates.
        let needed = i128::from(CONVERTED_PIECE_SAMPLES) * i128::from(from);
        let is_short = length * i128::from(from.min(to)) < needed;
        if from != to && is_short {
            Self::Short { from, to }
        } else {
            Self::Padded
        }
    }

    /// The filters of this end, each behind a comma, for the audio from `in_tick` to `out_tick`.
    fn filters(self, in_tick: i64, out_tick: i64) -> String {
        match self {
            Self::Open => String::new(),
            Self::Padded => format!(",{}", audio_end_pad(in_tick, out_tick)),
            Self::Exact => format!(",{}", audio_exact_end(in_tick, out_tick)),
            Self::Short { from, to } => {
                format!(",{}", short_piece_end(in_tick, out_tick, from, to))
            }
        }
    }
}

/// Render one segment's audio chain, from `source` to its `[a<index>]` output label:
/// the cut, the timestamp reset, the gap fill, the end that `end` names, and the output
/// format. With `cuts` ([`PlannedSegment::audio_cuts`]), [`cut_audio_chain`] renders it.
///
/// When its input feeds this segment alone, `source` is [`audio_source`], so this chain carries
/// the rate pin itself. When its input feeds several segments, `source` is an output of `asplit`,
/// and the splitter chain already pinned the one input link they share; repeating the pin
/// here would only add a filter for each segment.
///
/// **The audio of a segment starts at the segment's In point, not at its first sample.** The
/// chain subtracts the In tick ([`audio_timestamp_reset`]), and [`audio_gap_fill`] then writes
/// silence from the In point to the first sample. The chain used `asetpts=PTS-STARTPTS`, which
/// subtracts the timestamp of the first sample `atrim` passes. When the source audio starts
/// after the In point, as in a phone recording whose microphone opened after its camera, that
/// sample lies after the In point: the reset removed the gap, `concat` padded the missing time
/// with silence at the end of the segment, and the audio of the segment played as early as the
/// gap. A gap inside the stream did the same at the sample level: the output kept its
/// timestamps but held no samples for it, so a decoder that plays the samples one after another
/// played the rest of the segment early by the gap. The video frame count sees neither fault.
///
/// Measurement M7 (ffmpeg 9.0.2) used test sources with a tone burst on the frame of each white
/// flash, with audio that starts 0.3 s late, ends 1 s early, or has no packets for 0.5 s, in
/// MP4 and MKV, at 44100 and 48000 Hz, with 1 and 3 segments with one input for each and with one
/// input for all, and at three output
/// formats. With `PTS-STARTPTS`, a segment whose In point lay before the first audio sample
/// played 0.043 to 0.300 s early, by its own gap, and the audio after the 0.5 s gap played
/// 0.500 s early. With this chain, every burst lay within 0.8 ms of its flash.
///
/// The fill stands in each chain, between the reset and the closing `aformat`, because the two
/// other places for one filter fail:
///
/// - Behind `concat`, the late start of a segment that is not the first one reaches the filter
///   as a gap inside the stream, and a gap of up to 0.1 s stays there. M7 measured 0.043 to
///   0.067 s left.
/// - On the input link, in front of `atrim`, the filter numbers the samples again before the
///   cut, and `atrim` cuts on those numbers instead of the source timestamps. M7 found the
///   audio of a 3-segment MPEG-TS export two samples longer.
///
/// A source whose audio covers the segment does not change. Its first sample after `atrim` is
/// at the In tick, so the reset is the one `PTS-STARTPTS` made, and the fill compensates
/// nothing. M7 found the samples identical by MD5 with and without this chain on ADR 014's six
/// fixtures, with one input for each segment and with one input for all, at the source rate, at
/// 48000 Hz stereo, and at 44100 Hz mono; on
/// stereo and 5.1 sources in every layout at the source rate and at 48000 Hz; and on 100
/// segments of a 130 s source. Only the timestamps of some MPEG-TS frames changed, by one
/// sample, because the fill numbers its output without the rounding of the source timestamps.
///
/// The reset and the fill add 33 bytes to each chain with a 12-digit tick at 192000 Hz. The
/// short names of [`audio_output_format`] take 34 bytes from a chain with a channel layout and
/// 21 from one without, and 11 from each input pin. They kept the widest command inside the
/// Windows budget at the limit of pieces of ADR 014, before ADR 055 moved the graph into a file.
fn audio_chain(
    audio: &PlannedAudio,
    stream: &SourceAudio,
    source: &str,
    index: usize,
    ticks: (i64, i64),
    cuts: &[AudioCut],
    end: ChainEnd,
) -> String {
    let (in_tick, out_tick) = ticks;
    let head = format!("{source}atrim=start_pts={in_tick}:end_pts={out_tick}");
    if !cuts.is_empty() {
        return cut_audio_chain(audio, stream, &head, index, ticks, cuts, end);
    }
    format!(
        "{head},{},{}{},{}[a{index}]",
        audio_timestamp_reset(in_tick),
        audio_gap_fill(stream),
        end.filters(in_tick, out_tick),
        audio_output_format(audio)
    )
}

/// Render the audio chain of one segment with cuts, behind `head`, the input and the `atrim` of
/// [`audio_chain`] (ADR 096):
///
/// ```text
/// <head>,asetpts='PTS-<offset>',<fill>,asplit=<m + 1>[p<i>_0]...[p<i>_<m>];
/// [p<i>_<k>]atrim=start_sample=<s_k>:end_sample=<s_(k+1)>,apad=whole_len=<length>[q<i>_<k>];
/// [p<i>_<m>]atrim=start_sample=<s_m><end>[q<i>_<m>];
/// [q<i>_0]...[q<i>_<m>]concat=n=<m + 1>:v=0:a=1,asettb=1/<rate>,asetpts=N<short end>,<format>[a<i>]
/// ```
///
/// The fill ([`audio_gap_fill`]) makes all of the silence of a gap at once, and FFmpeg holds it in
/// memory: 535 MiB for a gap of 600 s in 48000 Hz stereo. So the timestamps take each cut out of
/// the timeline in front of the fill ([`audio_offset`]), and the fill makes a short silence for the
/// gap ([`AudioCut`]). Behind the fill, `asplit` and one `atrim` for each part split the audio
/// inside that silence. The `apad` of a part puts the silence of the cut behind it back. It
/// writes one frame when the next filter asks for one, so the same gap took 27 MiB, and the samples
/// were the same (ADR 096 measurements 1 and 2).
///
/// `<s_k>` is the place of cut `k` behind the fill: the audio in front of it, less the earlier
/// cuts. Part 0 starts at sample 0, so it has no `start_sample`. A part and the silence of its cut
/// run from the end of the cut in front of it to the end of its own cut, and that is `<length>`.
/// `<end>` is the end of the chain ([`ChainEnd`]), for the last part alone. A padded last part has
/// no `atrim` for its end, so audio that overlaps itself keeps its length, as in a chain without
/// cuts. The end of a short piece ([`ChainEnd::Short`]) counts the samples of the whole piece, so it is
/// `<short end>`, and the last part is padded. At a rate below 64 Hz, also a piece with a long gap is
/// short.
///
/// There is one fill, in front of the split. A fill in each part would hold one silence for each
/// part at the same time (ADR 096 measurement 10).
///
/// `concat` gives the parts timestamps in microseconds. The `concat` of the segments pads by the
/// timestamps that it gets, so `asettb` and `asetpts=N` number the samples again.
fn cut_audio_chain(
    audio: &PlannedAudio,
    stream: &SourceAudio,
    head: &str,
    index: usize,
    ticks: (i64, i64),
    cuts: &[AudioCut],
    end: ChainEnd,
) -> String {
    let (in_tick, out_tick) = ticks;
    let count = cuts.len() + 1;
    let labels = |name: &str| -> String {
        (0..count)
            .map(|part| format!("[{name}{index}_{part}]"))
            .collect()
    };
    let mut chains = vec![format!(
        "{head},asetpts='PTS-{}',{},asplit={count}{}",
        audio_offset(in_tick, cuts),
        audio_gap_fill(stream),
        labels("p")
    )];
    // The tick where the part starts, and its place behind the fill.
    let mut start = in_tick;
    let mut sample = 0;
    for (part, cut) in cuts.iter().enumerate() {
        let next = cut.start.saturating_sub(start).saturating_add(sample);
        let from = if part == 0 {
            String::new()
        } else {
            format!("start_sample={sample}:")
        };
        let length = cut.end.saturating_sub(start);
        chains.push(format!(
            "[p{index}_{part}]atrim={from}end_sample={next},apad=whole_len={length}[q{index}_{part}]"
        ));
        start = cut.end;
        sample = next;
    }
    let last = cuts.len();
    let (part_end, short_end) = match end {
        ChainEnd::Short { .. } => (ChainEnd::Padded, end.filters(in_tick, out_tick)),
        ChainEnd::Open | ChainEnd::Padded | ChainEnd::Exact => (end, String::new()),
    };
    chains.push(format!(
        "[p{index}_{last}]atrim=start_sample={sample}{}[q{index}_{last}]",
        part_end.filters(start, out_tick)
    ));
    chains.push(format!(
        "{}concat=n={count}:v=0:a=1,asettb=1/{},asetpts=N{short_end},{}[a{index}]",
        labels("q"),
        stream.sample_rate,
        audio_output_format(audio)
    ));
    chains.join(";")
}

/// Render the number that the `asetpts` of a chain with `cuts` subtracts from a timestamp: the In
/// tick plus the length of each cut that ends at or before the timestamp.
///
/// The text is a tree of `if(gte(PTS,<end of a cut>),<later>,<earlier>)`, and each side is again
/// such a tree with half of the cuts that remain. The commas would end the filter, so the caller
/// puts the expression in single quotes.
///
/// The tree is balanced because FFmpeg refuses an expression with 100 levels or more. FFmpeg 9.1
/// refused a sum with one term for each cut from 100 cuts on (ADR 096).
fn audio_offset(in_tick: i64, cuts: &[AudioCut]) -> String {
    /// `offsets` holds each offset with the first timestamp that it is for.
    fn tree(offsets: &[(i64, i64)]) -> String {
        if let [(_, offset)] = offsets {
            return offset.to_string();
        }
        let (earlier, later) = offsets.split_at(offsets.len() / 2);
        let first = later[0].0;
        format!("if(gte(PTS,{first}),{},{})", tree(later), tree(earlier))
    }
    let mut offset = in_tick;
    let mut offsets = vec![(in_tick, in_tick)];
    for cut in cuts {
        offset = offset.saturating_add(cut.end.saturating_sub(cut.start));
        offsets.push((cut.end, offset));
    }
    tree(&offsets)
}

/// Render the audio chain of one segment that reads no stream: the silence of the segment,
/// generated from no input at `rate` in `layout`, to its `[a<index>]` output label.
///
/// A segment of a stream that holds no packets generates it at [`SourceAudio::sample_rate`] in
/// [`SourceAudio::silence_layout`]. A piece of a source without an audio stream generates it at
/// [`PlannedAudio::output_sample_rate`] in [`PlannedAudio::absent_layout`], and its ticks count
/// at that rate (ADR 053). `atrim=end_sample=<out tick - in tick>` ends it at the number of
/// samples that [`audio_end_pad`] gives a chain that reads the stream, and the closing
/// [`audio_output_format`] is the one of every other chain. So the silence has the length, the
/// rate and the layout that the audio of the segment would have. A piece that is too short for the
/// conversion of its rate has the end of [`short_piece_end`] here too.
///
/// The chain reads no input, and that is its purpose. An input of a stream that holds no packets
/// gives no audio frame before the end of the file, and ffmpeg configures the graph only when each
/// input link has a first frame. Until then it keeps each decoded video frame of that input in
/// memory: the whole rest of the file. `anullsrc` writes one frame when the filter behind it asks
/// for one, so the chain keeps none of its silence in memory either. ADR 014 measurement 26 has
/// the figures.
fn audio_silence_chain(
    audio: &PlannedAudio,
    rate: u32,
    layout: &str,
    index: usize,
    ticks: (i64, i64),
    end: ChainEnd,
) -> String {
    let (in_tick, out_tick) = ticks;
    let length = out_tick.saturating_sub(in_tick).max(0);
    let end = match end {
        ChainEnd::Short { .. } => end.filters(in_tick, out_tick),
        // The cut already gives the silence its length.
        ChainEnd::Open | ChainEnd::Padded | ChainEnd::Exact => String::new(),
    };
    format!(
        "anullsrc=r={rate}:cl={layout},atrim=end_sample={length}{end},{}[a{index}]",
        audio_output_format(audio)
    )
}

/// Render the audio chain of the piece `index`: [`audio_chain`] when it reads the audio stream of
/// its source, from the input `layout` gives it or from `asplit`, and [`audio_silence_chain`]
/// otherwise.
fn piece_audio_chain(
    plan: &ExportPlan,
    audio: &PlannedAudio,
    layout: &InputLayout,
    index: usize,
    ticks: (i64, i64),
    end: ChainEnd,
) -> String {
    let segment = &plan.segments[index];
    match plan.sources[segment.source].audio.as_ref() {
        Some(stream) => match &stream.silence_layout {
            Some(silence) => {
                audio_silence_chain(audio, stream.sample_rate, silence, index, ticks, end)
            }
            None => {
                let source = match layout.direct_input(index) {
                    Some(input) => audio_source(plan, stream, input, &layout.inputs[input].pieces),
                    None => format!("[sa{index}]"),
                };
                let cuts = &segment.audio_cuts;
                audio_chain(audio, stream, &source, index, ticks, cuts, end)
            }
        },
        None => audio_silence_chain(
            audio,
            audio.output_sample_rate,
            &audio.absent_layout,
            index,
            ticks,
            end,
        ),
    }
}

/// Render the `concat` filter, with the joined video at `[vc]` and the joined audio at
/// `audio_output`, for whichever of the two parts the plan carries. `audio_output` is `None` for a
/// plan without audio. Without video, it can have the filter of [`short_file_end`] in front of its
/// label.
///
/// The video does not leave the graph here. [`video_output_format`], the first chain of the
/// graph, reads `[vc]` and writes `[v]`, so the label the argument builder maps is the same in
/// every graph. The audio leaves at the graph's `[a]` output label, or at `[ac]` when the gain
/// chain of [`audio_gain_chain`] reads it and writes `[a]`.
fn concat_chain(count: usize, has_video: bool, audio_output: Option<&str>) -> String {
    let has_audio = audio_output.is_some();
    let inputs: String = (0..count)
        .map(|index| {
            let video = if has_video {
                format!("[v{index}]")
            } else {
                String::new()
            };
            let audio = if has_audio {
                format!("[a{index}]")
            } else {
                String::new()
            };
            format!("{video}{audio}")
        })
        .collect();
    let video_streams = u8::from(has_video);
    let audio_streams = u8::from(has_audio);
    let video_output = if has_video { "[vc]" } else { "" };
    let audio_output = audio_output.unwrap_or_default();
    format!(
        "{inputs}concat=n={count}:v={video_streams}:a={audio_streams}{video_output}{audio_output}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffmpeg::export::ExportStreams;
    use crate::ffmpeg::export::{PlannedSource, MAX_AUDIO_CUTS};
    use crate::settings::{AudioChannels, Container, Quality, QualityKind};
    use crate::time::{Pts, Rational};
    use std::path::PathBuf;

    /// The inputs that a pinned graph renders: one input for each piece, or one input for each
    /// source that `split` and `asplit` divide among its pieces, the single-input shape of ADR 014.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Inputs {
        PerPiece,
        PerSource,
    }

    impl Inputs {
        /// The assignment of these inputs for the pieces of `plan`.
        fn of(self, plan: &ExportPlan) -> InputAssignment {
            let sources: Vec<usize> = plan.segments.iter().map(|segment| segment.source).collect();
            match self {
                Self::PerPiece => InputAssignment::one_per_piece(&sources),
                Self::PerSource => InputAssignment::one_per_source(&sources),
            }
        }
    }

    // The builders with the inputs of `Inputs`, so each pinned graph names its layout.

    fn build_filter_graph(plan: &ExportPlan, inputs: Inputs) -> String {
        super::build_filter_graph(plan, &inputs.of(plan))
    }

    fn build_video_graph(plan: &ExportPlan, inputs: Inputs) -> String {
        super::build_video_graph(plan, &inputs.of(plan))
    }

    fn build_audio_graph(plan: &ExportPlan, inputs: Inputs) -> String {
        super::build_audio_graph(plan, &inputs.of(plan))
    }

    fn input_layout(plan: &ExportPlan, inputs: Inputs, every_piece: bool) -> InputLayout {
        super::input_layout(plan, &inputs.of(plan), every_piece)
    }

    /// The three fixture segments, in concat order.
    ///
    /// The numbers describe one real source: ADR 014 measurement 6's constant-frame-rate
    /// MP4, whose video time base is 1/12800, cut against a **44100 Hz** audio stream. One
    /// audio tick is therefore `pts * 441 / 128`, and 148480 is the exact PTS (11.6 s) that
    /// measurement's accurate seek returned. Every boundary is a whole 25 fps frame, 512
    /// ticks apart, so a fixture number can never accidentally be a rounded one.
    ///
    /// Two properties of this fixture are load-bearing, not decoration:
    ///
    /// - The source rate is 44100, while the plan's output rate is 48000 -- the value a preset
    ///   from before ADR 023 plans. Rendering [`SourceAudio::sample_rate`] where
    ///   [`PlannedAudio::output_sample_rate`] belongs therefore changes every pinned string
    ///   below, instead of passing unnoticed as it would if the fixture also ran at 48000. The
    ///   same gap is what makes [`audio_input_pin`] visible at all: its `44100` and the chain's
    ///   closing `48000` are two different rates in one chain, and a 48000 Hz fixture would
    ///   render them identically -- which is exactly why the fault ADR 014 measurement 17
    ///   records reached a shipped graph unseen.
    /// - The output is 48000 Hz stereo, the pre-ADR 023 default, so every pinned string below is
    ///   byte-identical to the graph ADR 014 shipped before the output format became a preset
    ///   setting. That is ADR 023's compatibility promise, stated as a fixture.
    /// - Element 1 starts *earlier* in the source than element 0. ADR 007 makes array order
    ///   authoritative and forbids sorting; a builder that sorted by `in_pts` would reorder
    ///   this fixture and change every pinned string of two or more segments.
    fn fixture_segments(count: usize) -> Vec<PlannedSegment> {
        [
            segment(148_480, 151_552, 511_560, 522_144),
            segment(128_000, 134_144, 441_000, 462_168),
            segment(256_000, 262_144, 882_000, 903_168),
        ][..count]
            .to_vec()
    }

    /// One planned segment. `seek_seconds` is filled with a plausible value the graph must
    /// ignore: the seek belongs on the command line, never inside a filter chain.
    fn segment(
        in_pts: i64,
        out_pts: i64,
        audio_in_tick: i64,
        audio_out_tick: i64,
    ) -> PlannedSegment {
        PlannedSegment {
            source: 0,
            in_pts: Pts::new(in_pts),
            out_pts: Pts::new(out_pts),
            seek_seconds: Rational::new(33, 5),
            audio_in_tick: Some(audio_in_tick),
            audio_out_tick: Some(audio_out_tick),
            // 25 frames per second at the time base of 1/12800: one frame is 512 ticks.
            frames: Some(u64::try_from((out_pts - in_pts) / 512).unwrap()),
            rounds_end_up: false,
            keeps_graph: false,
            audio_cuts: vec![],
        }
    }

    /// A plan over the first `count` fixture segments: video stream 1, audio stream 2 at
    /// 44100 Hz written out as 48000 Hz stereo, 25 fps, and the source's own resolution.
    ///
    /// Neither stream index is the one a short specifier would bind. `[0:v]` and `[0:a]`
    /// would both resolve to stream 0 on a file laid out this way, so a chain that used a
    /// short specifier, or hardcoded index 1 for audio, fails every pinned string below.
    fn fixture_plan(count: usize) -> ExportPlan {
        let frames = 6 + 12 * (count - 1);
        ExportPlan {
            sources: vec![PlannedSource {
                path: PathBuf::from("/media/source.mp4"),
                video_stream_index: 1,
                // 0.25 s at the time base of 1/12800.
                video_lead_ticks: 3_200,
                fit: None,
                audio: Some(fixture_stream(2, 44_100)),
                flv_input: None,
            }],
            video: Some(PlannedVideo {
                timing: OutputTiming::ConstantFrameRate(Rational::new(25, 1).unwrap()),
                canvas: None,
                encoder: "libx264".to_owned(),
                quality: Quality {
                    kind: QualityKind::Crf,
                    value: 20,
                },
                pixel_format: "yuv420p".to_owned(),
                options: vec![],
                expected_frames: Some(u64::try_from(frames).unwrap()),
            }),
            audio: Some(fixture_audio()),
            segments: fixture_segments(count),
            container: Container::Mp4,
            total_duration: Rational::new(i64::try_from(frames).unwrap(), 25).unwrap(),
            copied_audio: None,
            audio_copy_refusal: None,
            kept_silence_waits: false,
        }
    }

    /// An audio stream at `stream_index`, with ticks at `sample_rate`, that the chains read.
    fn fixture_stream(stream_index: u32, sample_rate: u32) -> SourceAudio {
        SourceAudio {
            stream_index,
            sample_rate,
            silence_layout: None,
            front: None,
            drops_calculated_times: false,
        }
    }

    /// The audio part of a fixture plan: the pre-ADR 023 format of 48000 Hz stereo.
    fn fixture_audio() -> PlannedAudio {
        PlannedAudio {
            output_sample_rate: 48_000,
            output_channels: AudioChannels::Stereo,
            output_layout: Some("stereo".to_owned()),
            channel_count: Some(2),
            absent_layout: "stereo".to_owned(),
            encoder: "aac".to_owned(),
            bitrate: None,
            options: vec![],
            gain_tenths_db: 0,
            // The graph does not read it; any value renders the same graph.
            expected_duration: Rational::new(1, 1).unwrap(),
        }
    }

    /// The audio stream of the one source of a fixture plan.
    fn stream_mut(plan: &mut ExportPlan) -> &mut SourceAudio {
        plan.sources[0]
            .audio
            .as_mut()
            .expect("every fixture source has an audio stream")
    }

    /// Give the fixture plan the canvas `w`x`h`, as an explicit preset size gives it, with a fit
    /// step that fills the whole canvas.
    fn fit_to(plan: &mut ExportPlan, w: u32, h: u32) {
        video_mut(plan).canvas = Some(Resolution { w, h });
        for source in &mut plan.sources {
            source.fit = Some(SourceFit::Whole(VideoFit {
                width: w,
                height: h,
                x: 0,
                y: 0,
            }));
        }
    }

    /// The video part of a fixture plan, which every fixture carries.
    fn video_mut(plan: &mut ExportPlan) -> &mut PlannedVideo {
        plan.video
            .as_mut()
            .expect("every fixture plan carries video")
    }

    #[test]
    fn one_input_per_segment_renders_one_segment_as_a_single_chain_pair() {
        let graph = build_filter_graph(&fixture_plan(1), Inputs::PerPiece);
        assert_eq!(
            graph,
            concat!(
                "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
                "[v0][a0]concat=n=1:v=1:a=1[vc][a];",
                "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
                "[0:1]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
                "format=yuv420p,fps=25/1[f0];",
                "[0:2]aformat=r=44100,atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
                "aresample=44100:first_pts=0,apad=whole_len=10584,asetpts=N,",
                "aformat=f=fltp:r=48000:cl=stereo[a0]",
            )
        );
    }

    #[test]
    fn one_input_per_segment_gives_the_second_segment_its_own_input_index() {
        let graph = build_filter_graph(&fixture_plan(2), Inputs::PerPiece);
        assert_eq!(
            graph,
            concat!(
                "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
                "[v0][a0][v1][a1]concat=n=2:v=1:a=1[vc][a];",
                "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
                "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v1];",
                "[0:1]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
                "format=yuv420p,fps=25/1[f0];",
                "[0:2]aformat=r=44100,atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
                "aresample=44100:first_pts=0,aformat=f=fltp:r=48000:cl=stereo[a0];",
                "[1:1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
                "format=yuv420p,fps=25/1[f1];",
                "[1:2]aformat=r=44100,atrim=start_pts=441000:end_pts=462168,asetpts=PTS-441000,",
                "aresample=44100:first_pts=0,apad=whole_len=21168,asetpts=N,",
                "aformat=f=fltp:r=48000:cl=stereo[a1]",
            )
        );
    }

    #[test]
    fn one_input_per_segment_keeps_input_and_label_numbering_aligned_across_three_segments() {
        let graph = build_filter_graph(&fixture_plan(3), Inputs::PerPiece);
        assert_eq!(
            graph,
            concat!(
                "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
                "[v0][a0][v1][a1][v2][a2]concat=n=3:v=1:a=1[vc][a];",
                "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
                "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v1];",
                "[f2]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v2];",
                "[0:1]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
                "format=yuv420p,fps=25/1[f0];",
                "[0:2]aformat=r=44100,atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
                "aresample=44100:first_pts=0,aformat=f=fltp:r=48000:cl=stereo[a0];",
                "[1:1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
                "format=yuv420p,fps=25/1[f1];",
                "[1:2]aformat=r=44100,atrim=start_pts=441000:end_pts=462168,asetpts=PTS-441000,",
                "aresample=44100:first_pts=0,aformat=f=fltp:r=48000:cl=stereo[a1];",
                "[2:1]trim=start_pts=252800:end_pts=262144,setpts=PTS-256000,",
                "format=yuv420p,fps=25/1[f2];",
                "[2:2]aformat=r=44100,atrim=start_pts=882000:end_pts=903168,asetpts=PTS-882000,",
                "aresample=44100:first_pts=0,apad=whole_len=21168,asetpts=N,",
                "aformat=f=fltp:r=48000:cl=stereo[a2]",
            )
        );
    }

    #[test]
    fn the_encoder_of_a_separate_audio_process_places_its_video_against_stand_in_silence() {
        // The graph of one process, with each audio chain replaced by the silence of its planned
        // length, from no input. No chain reads stream 2.
        let plan = fixture_plan(2);
        assert!(plan.separate_audio_process());
        assert_eq!(
            build_video_graph(&plan, Inputs::PerPiece),
            concat!(
                "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
                "[v0][pa0][v1][pa1]concat=n=2:v=1:a=1[vc][pa];",
                "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
                "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v1];",
                "[0:1]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
                "format=yuv420p,fps=25/1[f0];",
                "anullsrc=r=44100:cl=mono,atrim=end_sample=10584,aformat=f=fltp:r=48000[pa0];",
                "[1:1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
                "format=yuv420p,fps=25/1[f1];",
                "anullsrc=r=44100:cl=mono,atrim=end_sample=21168,aformat=f=fltp:r=48000[pa1];",
                "[pa]anullsink",
            )
        );
        assert_eq!(
            build_video_graph(&plan, Inputs::PerSource),
            concat!(
                "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
                "[v0][pa0][v1][pa1]concat=n=2:v=1:a=1[vc][pa];",
                "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
                "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v1];",
                "[0:1]split=2[sv0][sv1];",
                "[sv0]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
                "format=yuv420p,fps=25/1[f0];",
                "anullsrc=r=44100:cl=mono,atrim=end_sample=10584,aformat=f=fltp:r=48000[pa0];",
                "[sv1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
                "format=yuv420p,fps=25/1[f1];",
                "anullsrc=r=44100:cl=mono,atrim=end_sample=21168,aformat=f=fltp:r=48000[pa1];",
                "[pa]anullsink",
            )
        );
    }

    #[test]
    fn the_audio_process_pads_every_chain_against_a_stand_in_video_of_the_planned_frames() {
        // The graph of one process, with each video chain replaced by the planned number of
        // frames at the output rate, from no input, and every audio chain cut to its length.
        let plan = fixture_plan(2);
        assert_eq!(
            build_audio_graph(&plan, Inputs::PerPiece),
            concat!(
                "color=s=2x2:r=25/1,trim=end_frame=6[pv0];",
                "[0:2]aformat=r=44100,atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
                "aresample=44100:first_pts=0,apad=whole_len=10584,atrim=end_sample=10584,",
                "asetpts=N,aformat=f=fltp:r=48000:cl=stereo[a0];",
                "color=s=2x2:r=25/1,trim=end_frame=12[pv1];",
                "[1:2]aformat=r=44100,atrim=start_pts=441000:end_pts=462168,asetpts=PTS-441000,",
                "aresample=44100:first_pts=0,apad=whole_len=21168,atrim=end_sample=21168,",
                "asetpts=N,aformat=f=fltp:r=48000:cl=stereo[a1];",
                "[pv0][a0][pv1][a1]concat=n=2:v=1:a=1[pv][a]",
            )
        );
        assert_eq!(
            build_audio_graph(&plan, Inputs::PerSource),
            concat!(
                "[0:2]aformat=r=44100,asplit=2[sa0][sa1];",
                "color=s=2x2:r=25/1,trim=end_frame=6[pv0];",
                "[sa0]atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
                "aresample=44100:first_pts=0,apad=whole_len=10584,atrim=end_sample=10584,",
                "asetpts=N,aformat=f=fltp:r=48000:cl=stereo[a0];",
                "color=s=2x2:r=25/1,trim=end_frame=12[pv1];",
                "[sa1]atrim=start_pts=441000:end_pts=462168,asetpts=PTS-441000,",
                "aresample=44100:first_pts=0,apad=whole_len=21168,atrim=end_sample=21168,",
                "asetpts=N,aformat=f=fltp:r=48000:cl=stereo[a1];",
                "[pv0][a0][pv1][a1]concat=n=2:v=1:a=1[pv][a]",
            )
        );
    }

    /// Give the segment `index` of `plan` the ticks `ticks` and a cut for each pair of `cuts`.
    fn cut_segment(plan: &mut ExportPlan, index: usize, ticks: (i64, i64), cuts: &[(i64, i64)]) {
        let segment = &mut plan.segments[index];
        segment.audio_in_tick = Some(ticks.0);
        segment.audio_out_tick = Some(ticks.1);
        segment.audio_cuts = cuts
            .iter()
            .map(|(start, end)| AudioCut {
                start: *start,
                end: *end,
            })
            .collect();
    }

    /// A plan of `count` fixture segments whose first segment runs from tick 1000 to tick 101000
    /// and has a cut of 20000 ticks and one of 40000 ticks.
    fn plan_with_two_cuts(count: usize) -> ExportPlan {
        let mut plan = fixture_plan(count);
        let cuts = [(11_000, 31_000), (51_000, 91_000)];
        cut_segment(&mut plan, 0, (1_000, 101_000), &cuts);
        plan
    }

    #[test]
    fn two_cuts_split_the_filled_audio_into_three_parts() {
        // The cuts leave 40000 samples behind the fill: 10000, 20000 and 10000. Each `apad` adds
        // the 20000 or the 40000 samples of the cut behind its part.
        let plan = plan_with_two_cuts(1);
        assert_eq!(
            build_audio_graph(&plan, Inputs::PerPiece),
            concat!(
                "color=s=2x2:r=25/1,trim=end_frame=6[pv0];",
                "[0:2]aformat=r=44100,atrim=start_pts=1000:end_pts=101000,",
                "asetpts='PTS-if(gte(PTS,31000),if(gte(PTS,91000),61000,21000),1000)',",
                "aresample=44100:first_pts=0,asplit=3[p0_0][p0_1][p0_2];",
                "[p0_0]atrim=end_sample=10000,apad=whole_len=30000[q0_0];",
                "[p0_1]atrim=start_sample=10000:end_sample=30000,apad=whole_len=60000[q0_1];",
                "[p0_2]atrim=start_sample=30000,",
                "apad=whole_len=10000,atrim=end_sample=10000,asetpts=N[q0_2];",
                "[q0_0][q0_1][q0_2]concat=n=3:v=0:a=1,asettb=1/44100,asetpts=N,",
                "aformat=f=fltp:r=48000:cl=stereo[a0];",
                "[pv0][a0]concat=n=1:v=1:a=1[pv][a]",
            )
        );
        // A plan that keeps the layout of the source names no layout behind the cuts either.
        let mut source_layout = plan;
        source_layout.audio.as_mut().unwrap().output_layout = None;
        let graph = build_audio_graph(&source_layout, Inputs::PerPiece);
        assert!(
            graph.contains("asettb=1/44100,asetpts=N,aformat=f=fltp:r=48000[a0];"),
            "{graph}"
        );
    }

    #[test]
    fn the_cuts_of_one_segment_leave_the_other_chains_as_they_were() {
        // With one input for both segments, the chain with cuts starts behind `asplit`, and the
        // splitter pins the rate. The next segment has no cut.
        let graph = build_audio_graph(&plan_with_two_cuts(2), Inputs::PerSource);
        assert!(
            graph.starts_with("[0:2]aformat=r=44100,asplit=2[sa0][sa1];"),
            "{graph}"
        );
        assert!(
            graph.contains(concat!(
                "[sa0]atrim=start_pts=1000:end_pts=101000,",
                "asetpts='PTS-if(gte(PTS,31000),if(gte(PTS,91000),61000,21000),1000)',",
                "aresample=44100:first_pts=0,asplit=3[p0_0][p0_1][p0_2];",
            )),
            "{graph}"
        );
        let uncut = build_audio_graph(&fixture_plan(2), Inputs::PerSource);
        let behind = |graph: &str| graph[graph.find("[pv1];").unwrap()..].to_owned();
        assert_eq!(behind(&graph), behind(&uncut));
        assert!(!behind(&graph).contains("[p1_0]"));
    }

    #[test]
    fn two_cut_segments_of_one_input_keep_the_gain_and_the_layout_of_an_export_without_video() {
        let mut plan = plan_with_two_cuts(2);
        cut_segment(&mut plan, 1, (200_000, 260_000), &[(212_000, 242_000)]);
        plan.video = None;
        let audio = plan.audio.as_mut().unwrap();
        audio.output_channels = AudioChannels::Source;
        audio.output_layout = Some("5.1".to_owned());
        audio.gain_tenths_db = -10;
        assert_eq!(
            build_filter_graph(&plan, Inputs::PerSource),
            concat!(
                "[0:2]aformat=r=44100,asplit=2[sa0][sa1];",
                "[sa0]atrim=start_pts=1000:end_pts=101000,",
                "asetpts='PTS-if(gte(PTS,31000),if(gte(PTS,91000),61000,21000),1000)',",
                "aresample=44100:first_pts=0,asplit=3[p0_0][p0_1][p0_2];",
                "[p0_0]atrim=end_sample=10000,apad=whole_len=30000[q0_0];",
                "[p0_1]atrim=start_sample=10000:end_sample=30000,apad=whole_len=60000[q0_1];",
                "[p0_2]atrim=start_sample=30000,apad=whole_len=10000,asetpts=N[q0_2];",
                "[q0_0][q0_1][q0_2]concat=n=3:v=0:a=1,asettb=1/44100,asetpts=N,",
                "aformat=f=fltp:r=48000:cl=5.1[a0];",
                "[sa1]atrim=start_pts=200000:end_pts=260000,",
                "asetpts='PTS-if(gte(PTS,242000),230000,200000)',",
                "aresample=44100:first_pts=0,asplit=2[p1_0][p1_1];",
                "[p1_0]atrim=end_sample=12000,apad=whole_len=42000[q1_0];",
                "[p1_1]atrim=start_sample=12000,apad=whole_len=18000,asetpts=N[q1_1];",
                "[q1_0][q1_1]concat=n=2:v=0:a=1,asettb=1/44100,asetpts=N,",
                "aformat=f=fltp:r=48000:cl=5.1[a1];",
                "[a0][a1]concat=n=2:v=0:a=1[ac];[ac]volume=-1.0dB[a]",
            )
        );
    }

    #[test]
    fn the_last_part_ends_as_a_chain_without_cuts_ends() {
        // An export without video pads the audio and does not cut it, so audio that overlaps itself
        // keeps its length.
        let mut plan = plan_with_two_cuts(1);
        plan.video = None;
        let graph = build_filter_graph(&plan, Inputs::PerPiece);
        assert!(
            graph.contains(concat!(
                "[p0_1]atrim=start_sample=10000:end_sample=30000,apad=whole_len=60000[q0_1];",
                "[p0_2]atrim=start_sample=30000,apad=whole_len=10000,asetpts=N[q0_2];",
            )),
            "{graph}"
        );
        // In the graph of one process with video, `concat` pads each segment but the last.
        let graph = build_filter_graph(&plan_with_two_cuts(2), Inputs::PerPiece);
        assert!(
            graph.contains("[p0_2]atrim=start_sample=30000[q0_2];"),
            "{graph}"
        );
    }

    #[test]
    fn a_cut_below_zero_keeps_its_sign_inside_the_offset() {
        let mut plan = fixture_plan(1);
        cut_segment(&mut plan, 0, (-20_000, 50_000), &[(-9_000, -4_000)]);
        let graph = build_audio_graph(&plan, Inputs::PerPiece);
        assert!(
            graph.contains(concat!(
                "atrim=start_pts=-20000:end_pts=50000,",
                "asetpts='PTS-if(gte(PTS,-4000),-15000,-20000)',",
            )),
            "{graph}"
        );
        assert!(
            graph.contains("[p0_0]atrim=end_sample=11000,apad=whole_len=16000[q0_0];"),
            "{graph}"
        );
    }

    #[test]
    fn the_labels_of_a_cut_segment_take_its_number_and_not_the_number_of_its_input() {
        // The first piece has no audio stream, so the audio process opens no input for it. The
        // second piece reads input 0.
        let mut plan = two_source_plan();
        plan.segments.remove(0);
        let (start, end) = (
            plan.segments[1].audio_in_tick.unwrap(),
            plan.segments[1].audio_out_tick.unwrap(),
        );
        let cut = (start + 12_000, start + 30_000);
        cut_segment(&mut plan, 1, (start, end), &[cut]);
        let graph = build_audio_graph(&plan, Inputs::PerPiece);
        assert!(
            graph.contains(&format!(
                "[0:1]aformat=r=48000,atrim=start_pts={start}:end_pts={end},"
            )),
            "{graph}"
        );
        assert!(
            graph.contains("[p1_0]atrim=end_sample=12000,apad=whole_len=30000[q1_0];"),
            "{graph}"
        );
        assert!(graph.contains("[q1_0][q1_1]concat=n=2:v=0:a=1,"), "{graph}");
    }

    /// `count` cuts inside a segment that starts at `in_tick`, with lengths and distances that
    /// differ, and the Out tick behind them.
    fn varied_cuts(in_tick: i64, count: i64) -> (Vec<(i64, i64)>, i64) {
        let mut tick = in_tick;
        let cuts = (0..count)
            .map(|index| {
                let start = tick + 1 + index * 7_919 % 1_009;
                let end = start + 1 + index * 104_729 % 2_003;
                tick = end;
                (start, end)
            })
            .collect();
        (cuts, tick + 17)
    }

    #[test]
    fn the_parts_of_a_cut_segment_add_up_to_its_length() {
        /// The number behind each `name` of `text`, in the order of the text.
        fn numbers(text: &str, name: &str) -> Vec<i64> {
            text.split(name)
                .skip(1)
                .map(|rest| {
                    let digits = rest.find(|c: char| !c.is_ascii_digit());
                    rest[..digits.unwrap_or(rest.len())].parse().unwrap()
                })
                .collect()
        }
        for count in 1..=40 {
            for in_tick in [-50_000, 0, 441_000] {
                let (cuts, out_tick) = varied_cuts(in_tick, count);
                let mut plan = fixture_plan(1);
                cut_segment(&mut plan, 0, (in_tick, out_tick), &cuts);
                plan.video = None;
                // At one rate, no piece is too short for a conversion.
                plan.audio.as_mut().unwrap().output_sample_rate = 44_100;
                let graph = build_filter_graph(&plan, Inputs::PerPiece);
                // The end of a very short file has a length too.
                let (graph, _) = graph.rsplit_once(";[a0]concat=").unwrap();
                let lengths = numbers(graph, "whole_len=");
                assert_eq!(lengths.len(), cuts.len() + 1);
                assert_eq!(lengths.iter().sum::<i64>(), out_tick - in_tick, "{graph}");
                // Each part starts where the part in front of it ends, and its pad adds its cut.
                let ends = numbers(graph, "end_sample=");
                assert_eq!(numbers(graph, "start_sample="), ends, "{graph}");
                let mut start = 0;
                for ((cut, end), length) in cuts.iter().zip(ends).zip(lengths) {
                    assert_eq!(length, end - start + cut.1 - cut.0, "{graph}");
                    start = end;
                }
            }
        }
    }

    #[test]
    fn the_offset_of_the_most_cuts_of_one_segment_stays_far_from_the_depth_that_ffmpeg_refuses() {
        /// The value of the expression at the start of `text` for the timestamp `pts`, and the text
        /// behind the expression.
        fn value(text: &str, pts: i64) -> (i64, &str) {
            let Some(rest) = text.strip_prefix("if(gte(PTS,") else {
                let end = text.find([',', ')']).unwrap_or(text.len());
                return (text[..end].parse().unwrap(), &text[end..]);
            };
            let (first, rest) = rest.split_once("),").unwrap();
            let (later, rest) = value(rest, pts);
            let (earlier, rest) = value(rest.strip_prefix(',').unwrap(), pts);
            let chosen = if pts >= first.parse().unwrap() {
                later
            } else {
                earlier
            };
            (chosen, rest.strip_prefix(')').unwrap())
        }
        // 256 cuts of rule 3, and one at the In point.
        let most = i64::try_from(MAX_AUDIO_CUTS).unwrap() + 1;
        for count in [1, 2, 3, 100, most] {
            let (pairs, _) = varied_cuts(-1_000, count);
            let mut plan = fixture_plan(1);
            cut_segment(&mut plan, 0, (-1_000, 0), &pairs);
            let text = audio_offset(-1_000, &plan.segments[0].audio_cuts);
            let (mut depth, mut deepest) = (0, 0);
            for character in text.chars() {
                match character {
                    '(' => depth += 1,
                    ')' => depth -= 1,
                    _ => {}
                }
                deepest = deepest.max(depth);
            }
            // FFmpeg refuses 100 levels.
            assert!(deepest <= 10, "{count} cuts: {deepest} levels");
            // Each cut that ends at or before a timestamp moves it.
            let offset = |pts: i64| -> i64 {
                let taken = pairs.iter().filter(|(_, end)| *end <= pts);
                -1_000 + taken.map(|(start, end)| end - start).sum::<i64>()
            };
            assert_eq!(value(&text, -1_000), (-1_000, ""));
            for (start, end) in &pairs {
                for pts in [*start, end - 1, *end] {
                    assert_eq!(
                        value(&text, pts),
                        (offset(pts), ""),
                        "{count} cuts at {pts}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_stand_ins_take_the_exact_rates_and_lengths_of_the_plan() {
        // An NTSC rate renders as its exact fraction in the stand-in video, as in `fps`, and the
        // stand-in silence converts from the source rate to the output rate of the plan.
        let mut plan = fixture_plan(1);
        video_mut(&mut plan).timing =
            OutputTiming::ConstantFrameRate(Rational::new(30_000, 1_001).unwrap());
        plan.segments[0].frames = Some(7);
        plan.audio.as_mut().unwrap().output_sample_rate = 32_000;
        let audio = build_audio_graph(&plan, Inputs::PerPiece);
        assert!(
            audio.starts_with("color=s=2x2:r=30000/1001,trim=end_frame=7[pv0];"),
            "{audio}"
        );
        let video = build_video_graph(&plan, Inputs::PerPiece);
        assert!(
            video.contains(
                "anullsrc=r=44100:cl=mono,atrim=end_sample=10584,aformat=f=fltp:r=32000[pa0]"
            ),
            "{video}"
        );
    }

    /// The three pieces of the fixture with these lengths in samples and counts of frames, from a
    /// source of 48000 Hz to an output at `rate`.
    fn plan_of_lengths(pieces: [(i64, u64); 3], rate: (i64, i64)) -> ExportPlan {
        let mut plan = fixture_plan(3);
        stream_mut(&mut plan).sample_rate = 48_000;
        for (segment, (samples, frames)) in plan.segments.iter_mut().zip(pieces) {
            segment.audio_out_tick = segment.audio_in_tick.map(|tick| tick + samples);
            segment.frames = Some(frames);
        }
        let rate = Rational::new(rate.0, rate.1).unwrap();
        video_mut(&mut plan).timing = OutputTiming::ConstantFrameRate(rate);
        plan
    }

    #[test]
    fn only_a_longer_video_in_front_of_a_piece_without_frames_counts() {
        // ADR 102. `None` is a piece that changes nothing in the graphs.
        let film = (24, 1);
        let exact = |rate: (i64, i64)| Rational::new(rate.0, rate.1).unwrap();
        for (pieces, rate, wanted) in [
            // 4 frames are 8000 samples.
            ([(7_680, 4), (960, 0), (1_920, 1)], film, Some(166_667)),
            ([(7_680, 4), (960, 0), (960, 0)], film, Some(166_667)),
            ([(7_680, 4), (960, 1), (960, 0)], film, None),
            // A video that is not longer: 2 frames are 4000 samples.
            ([(4_800, 2), (960, 0), (1_920, 1)], film, None),
            ([(8_000, 4), (960, 0), (1_920, 1)], film, None),
            // `concat` rounds less than half a sample to none: 4 frames are 6406.4 samples.
            (
                [(6_405, 4), (960, 0), (1_920, 1)],
                (30_000, 1_001),
                Some(133_467),
            ),
            ([(6_406, 4), (960, 0), (1_920, 1)], (30_000, 1_001), None),
            // For `concat`, one frame has no length.
            ([(960, 1), (960, 0), (1_920, 1)], film, None),
        ] {
            let plan = plan_of_lengths(pieces, rate);
            let rate = exact(rate);
            assert_eq!(video_end_to_wait_for(&plan, 0, rate), wanted, "{pieces:?}");
            assert_eq!(
                needs_a_frame(&plan, 1, rate),
                wanted.is_some(),
                "{pieces:?}"
            );
            assert!(!needs_a_frame(&plan, 0, rate) && !needs_a_frame(&plan, 2, rate));
            assert_eq!(waits_for_a_frame(&plan), wanted.is_some(), "{pieces:?}");
        }
        // `color` gives 24 fps for this rate, and only that video is longer than the audio.
        let near = (2_400_001, 100_000);
        let mut plan = plan_of_lengths([(2_879_999, 1_440), (800, 0), (48_000, 24)], near);
        assert!(!waits_for_a_frame(&plan));
        let audio = build_audio_graph(&plan, Inputs::PerPiece);
        assert!(audio.contains("trim=end_frame=1[pv1]"), "{audio}");
        plan.kept_silence_waits = true;
        assert!(!build_video_graph(&plan, Inputs::PerPiece).contains("asettb"));
        // It gives 60 fps for this one. After three hours, both videos are still shorter.
        let pieces = [(518_400_400, 648_000), (400, 0), (48_000, 60)];
        let plan = plan_of_lengths(pieces, (59_999_999, 1_000_000));
        assert!(!waits_for_a_frame(&plan));
        let audio = build_audio_graph(&plan, Inputs::PerPiece);
        assert!(audio.contains("trim=end_frame=0[pv1]"), "{audio}");
        // 2 frames are 160 samples of 48 kHz, or 26.7 of 8 kHz. For 27 samples, FFmpeg gives only 24.
        // At 480 fps, they are 200 samples of 48 kHz, and a conversion of 228 samples loses none.
        for (pieces, rate, output_rate, wanted) in [
            ([(162, 2), (48, 0), (960, 6)], (600, 1), 48_000, None),
            ([(162, 2), (48, 0), (960, 6)], (600, 1), 8_000, Some(3_334)),
            ([(228, 2), (44, 0), (4_800, 48)], (480, 1), 44_100, None),
        ] {
            let mut plan = plan_of_lengths(pieces, rate);
            plan.audio.as_mut().unwrap().output_sample_rate = output_rate;
            let end = video_end_to_wait_for(&plan, 0, exact(rate));
            assert_eq!(end, wanted, "{pieces:?} {output_rate}");
        }
        // The last piece has none behind it, and a graph without video has no such frame.
        let mut plan = plan_of_lengths([(960, 0), (960, 0), (7_680, 4)], film);
        assert!(!waits_for_a_frame(&plan));
        plan = plan_of_lengths([(7_680, 4), (960, 0), (960, 0)], film);
        assert!(waits_for_a_frame(&plan));
        plan.video = None;
        assert!(!waits_for_a_frame(&plan));
    }

    #[test]
    fn a_conversion_never_gives_less_than_the_calculated_samples() {
        // The last number is the count of FFmpeg.
        for (samples, from, to, calculated, real) in [
            (24, 48_000, 44_100, 0, 0),
            (25, 48_000, 44_100, 0, 19),
            (132, 48_000, 8_000, 0, 0),
            (24, 48_000, 46_080, 0, 0),
            (28, 48_000, 39_450, 0, 0),
            (26, 192_000, 182_353, 19, 20),
            (28, 32_000, 29_097, 21, 21),
            (156, 48_000, 8_000, 22, 23),
            (36, 32_000, 24_980, 25, 25),
            (192, 48_000, 8_000, 31, 32),
            (31, 8_000, 48_000, 180, 186),
            (228, 48_000, 44_100, 209, 210),
            (24, 48_000, 48_000, 24, 24),
        ] {
            let found = converted_samples(samples, from, to);
            assert_eq!(found, calculated, "{samples} {from} {to}");
            assert!(found <= real, "{samples} {from} {to}");
        }
    }

    #[test]
    fn a_large_fraction_gets_the_rate_that_ffmpeg_gives_to_color() {
        // The answers of FFmpeg 4.4, 6.1, 7.1 and 9.1, which agree.
        for (rate, wanted) in [
            ((30_000, 1_001), (30_000, 1_001)),
            ((2_399_999, 100_000), (24, 1)),
            ((60_000_029, 1_000_000), (60, 1)),
            ((1_234_567_890, 20_576_131), (60, 1)),
            ((1_001_001, 40_040), (1_000_976, 40_039)),
            ((17_990_000, 600_601), (981_331, 32_762)),
        ] {
            let [rate, wanted] = [rate, wanted].map(|(num, den)| Rational::new(num, den).unwrap());
            assert_eq!(rate_of_color(rate), wanted, "{rate:?}");
        }
    }

    #[test]
    fn concat_has_no_silence_to_write_in_front_of_a_piece_without_frames() {
        // ADR 102. Only the two stand-ins change. The chains that make the output stay.
        let mut waits = plan_of_lengths([(7_680, 4), (960, 0), (1_920, 1)], (24, 1));
        let chain = |graph: &str, label: &str| -> String {
            let mut chains = graph.split(';').filter(|chain| chain.ends_with(label));
            chains.next().unwrap().to_owned()
        };
        // With an FFmpeg that has no such fault, the encoder keeps its graph.
        let encoder = build_video_graph(&waits, Inputs::PerPiece);
        assert_eq!(
            chain(&encoder, "[pa0]"),
            "anullsrc=r=48000:cl=mono,atrim=end_sample=7680,aformat=f=fltp:r=48000[pa0]"
        );
        waits.kept_silence_waits = true;
        let encoder = build_video_graph(&waits, Inputs::PerPiece);
        assert_eq!(
            chain(&encoder, "[pa0]"),
            "anullsrc=r=48000:cl=mono,atrim=end_sample=7680,aformat=f=fltp:r=48000,\
             asettb=1/1000000,asetpts='max(PTS,166667-round(NB_SAMPLES*1000000/48000))'[pa0]"
        );
        assert_eq!(
            chain(&encoder, "[pa1]"),
            "anullsrc=r=48000:cl=mono,atrim=end_sample=960,aformat=f=fltp:r=48000[pa1]"
        );
        assert!(chain(&encoder, "[v1]").ends_with("trim=end_frame=0[v1]"));
        let audio = build_audio_graph(&waits, Inputs::PerPiece);
        for (label, frames) in [("[pv0]", 4), ("[pv1]", 1), ("[pv2]", 1)] {
            let wanted = format!("color=s=2x2:r=24/1,trim=end_frame={frames}{label}");
            assert_eq!(chain(&audio, label), wanted);
        }
        // The same pieces in another order have the graphs of before.
        let mut ends = plan_of_lengths([(960, 0), (7_680, 4), (1_920, 1)], (24, 1));
        ends.kept_silence_waits = true;
        assert!(!build_video_graph(&ends, Inputs::PerPiece).contains("asettb"));
        let audio = build_audio_graph(&ends, Inputs::PerPiece);
        assert!(audio.contains("trim=end_frame=0[pv0]"), "{audio}");
    }

    #[test]
    fn a_plan_of_silence_can_have_the_two_graphs_with_the_stand_ins() {
        // ADR 102. The graph of one process has no stand-ins, so it stays as it is.
        let silent = |pieces, rate| {
            let mut plan = plan_of_lengths(pieces, rate);
            stream_mut(&mut plan).silence_layout = Some("stereo".to_owned());
            assert!(!plan.reads_audio_stream() && !plan.separate_audio_process());
            plan
        };
        let waits = [(7_680, 4), (960, 0), (1_920, 1)];
        assert!(!waits_for_a_frame(&silent(
            [(7_680, 4), (1_920, 1), (960, 0)],
            (24, 1)
        )));
        let mut plan = silent(waits, (24, 1));
        assert!(waits_for_a_frame(&plan));
        let graph = build_filter_graph(&plan, Inputs::PerPiece);
        assert!(graph.contains("trim=end_frame=0[v1]") && !graph.contains("asettb"));
        plan.kept_silence_waits = true;
        assert!(plan.separate_audio_process());
        assert!(build_video_graph(&plan, Inputs::PerPiece).contains("asettb"));
        // `color` gives 24 fps for this rate. The video of one process has the exact rate, so the
        // stand-in for it has the exact rate too.
        let rate = (2_400_001, 100_000);
        plan = silent(waits, rate);
        plan.kept_silence_waits = true;
        let audio = build_audio_graph(&plan, Inputs::PerPiece);
        let exact = "color=s=2x2:r=2400001/100000,fps=2400001/100000,trim=end_frame=4[pv0];";
        assert!(audio.starts_with(exact), "{audio}");
        let audio = build_audio_graph(&plan_of_lengths(waits, rate), Inputs::PerPiece);
        assert!(audio.starts_with("color=s=2x2:r=2400001/100000,trim=end_frame=4[pv0];"));
    }

    #[test]
    fn a_chain_whose_input_keeps_the_graph_has_one_scaler() {
        // ADR 102. The scaler of the fit step converts each picture already.
        let mut plan = fixture_plan(2);
        let before = build_video_graph(&plan, Inputs::PerPiece);
        plan.segments[1].keeps_graph = true;
        let scaler = ",scale=flags=lanczos+accurate_rnd+full_chroma_int,format=yuv420p,";
        let (first, second) = before.split_at(before.rfind(",format=yuv420p,").unwrap());
        assert!(first.contains(",format=yuv420p,") && second.contains("[f1]"));
        assert_eq!(
            build_video_graph(&plan, Inputs::PerPiece),
            format!("{first}{}", second.replace(",format=yuv420p,", scaler))
        );
        fit_to(&mut plan, 1280, 720);
        let kept = build_video_graph(&plan, Inputs::PerPiece);
        plan.segments[1].keeps_graph = false;
        assert_eq!(kept, build_video_graph(&plan, Inputs::PerPiece));
    }

    #[test]
    fn a_plan_without_video_or_with_silence_has_no_separate_audio_process() {
        let mut audio_only = fixture_plan(1);
        audio_only.video = None;
        let mut video_only = fixture_plan(1);
        video_only.audio = None;
        for plan in [audio_only, video_only, plan_with_silence(1, "stereo")] {
            assert!(!plan.separate_audio_process());
        }
    }

    /// `fixture_plan(count)` with an audio stream that holds no packets, silenced in `layout`.
    fn plan_with_silence(count: usize, layout: &str) -> ExportPlan {
        let mut plan = fixture_plan(count);
        stream_mut(&mut plan).silence_layout = Some(layout.to_owned());
        plan
    }

    #[test]
    fn a_stream_without_packets_generates_the_silence_of_each_segment_from_no_input() {
        // Each chain generates its length at the source rate and ends in the format of every
        // other chain. No chain reads stream 2, and the last chain needs no pad of its own.
        let graph = build_filter_graph(&plan_with_silence(2, "stereo"), Inputs::PerPiece);
        assert_eq!(
            graph,
            concat!(
                "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
                "[v0][a0][v1][a1]concat=n=2:v=1:a=1[vc][a];",
                "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
                "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v1];",
                "[0:1]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
                "format=yuv420p,fps=25/1[f0];",
                "anullsrc=r=44100:cl=stereo,atrim=end_sample=10584,",
                "aformat=f=fltp:r=48000:cl=stereo[a0];",
                "[1:1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
                "format=yuv420p,fps=25/1[f1];",
                "anullsrc=r=44100:cl=stereo,atrim=end_sample=21168,",
                "aformat=f=fltp:r=48000:cl=stereo[a1]",
            )
        );
    }

    #[test]
    fn a_single_input_of_a_stream_without_packets_splits_only_the_video() {
        let graph = build_filter_graph(&plan_with_silence(2, "5.1(side)"), Inputs::PerSource);
        assert_eq!(
            graph,
            concat!(
                "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
                "[v0][a0][v1][a1]concat=n=2:v=1:a=1[vc][a];",
                "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
                "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v1];",
                "[0:1]split=2[sv0][sv1];",
                "[sv0]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
                "format=yuv420p,fps=25/1[f0];",
                "anullsrc=r=44100:cl=5.1(side),atrim=end_sample=10584,",
                "aformat=f=fltp:r=48000:cl=stereo[a0];",
                "[sv1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
                "format=yuv420p,fps=25/1[f1];",
                "anullsrc=r=44100:cl=5.1(side),atrim=end_sample=21168,",
                "aformat=f=fltp:r=48000:cl=stereo[a1]",
            )
        );
    }

    #[test]
    fn the_silence_of_an_audio_only_plan_ends_each_chain_at_its_length() {
        // `build_plan` refuses an audio-only export of a stream without packets. The graph still
        // renders a hand-built one with one chain for each segment and nothing else.
        let mut plan = plan_with_silence(2, "mono");
        plan.video = None;
        let graph = build_filter_graph(&plan, Inputs::PerPiece);
        assert_eq!(
            graph,
            concat!(
                "anullsrc=r=44100:cl=mono,atrim=end_sample=10584,",
                "aformat=f=fltp:r=48000:cl=stereo[a0];",
                "anullsrc=r=44100:cl=mono,atrim=end_sample=21168,",
                "aformat=f=fltp:r=48000:cl=stereo[a1];",
                "[a0][a1]concat=n=2:v=0:a=1[a]",
            )
        );
    }

    #[test]
    fn a_short_piece_without_video_gets_silence_behind_it_before_its_rate_changes() {
        // ADR 109: 63 samples at 44100 Hz are 68.57 at 48000 Hz.
        let mut plan = fixture_plan(2);
        plan.video = None;
        plan.segments[0].audio_out_tick = Some(511_560 + 63);
        assert_eq!(
            build_filter_graph(&plan, Inputs::PerPiece),
            concat!(
                "[0:2]aformat=r=44100,atrim=start_pts=511560:end_pts=511623,asetpts=PTS-511560,",
                "aresample=44100:first_pts=0,",
                "apad=whole_len=44163,asetpts=N,aresample=48000,atrim=end_sample=69,",
                "aformat=f=fltp:r=48000:cl=stereo[a0];",
                "[1:2]aformat=r=44100,atrim=start_pts=441000:end_pts=462168,asetpts=PTS-441000,",
                "aresample=44100:first_pts=0,apad=whole_len=21168,asetpts=N,",
                "aformat=f=fltp:r=48000:cl=stereo[a1];",
                "[a0][a1]concat=n=2:v=0:a=1[a]",
            )
        );
        // The silence of a stream without packets.
        stream_mut(&mut plan).silence_layout = Some("mono".to_owned());
        let graph = build_filter_graph(&plan, Inputs::PerPiece);
        let silence =
            "anullsrc=r=44100:cl=mono,atrim=end_sample=63,apad=whole_len=44163,asetpts=N,\
                       aresample=48000,atrim=end_sample=69,aformat=f=fltp:r=48000:cl=stereo[a0];";
        assert!(graph.starts_with(silence), "{graph}");
        // A graph with video has no such end, also for its last piece.
        let mut plan = fixture_plan(1);
        plan.segments[0].audio_out_tick = Some(511_560 + 63);
        let graph = build_filter_graph(&plan, Inputs::PerPiece);
        assert!(
            graph.contains("apad=whole_len=63,asetpts=N,aformat="),
            "{graph}"
        );
    }

    #[test]
    fn a_piece_without_video_is_short_below_64_samples_at_one_of_its_rates() {
        let end = |length: i64, from: u32, to: u32| {
            ChainEnd::without_video((1_000, 1_000 + length), from, to)
                .filters(1_000, 1_000 + length)
        };
        let padded = |length: i64| format!(",apad=whole_len={length},asetpts=N");
        // 64 samples at 8000 Hz are 384 at 48000 Hz.
        assert_eq!(end(64, 8_000, 48_000), padded(64));
        assert_eq!(end(384, 48_000, 8_000), padded(384));
        for (length, from, to, whole, samples) in [
            (63, 8_000, 48_000, 8_063, 378),
            (383, 48_000, 8_000, 48_383, 64),
            // A half sample goes up, and less than a half still gives one sample.
            (3, 16_000, 8_000, 16_003, 2),
            (1, 192_000, 8_000, 192_001, 1),
            // One second has fewer than 64 samples at one of the rates.
            (1, 20, 48_000, 65, 2_400),
            (1, 48_000, 50, 61_441, 1),
        ] {
            let short = format!(
                ",apad=whole_len={whole},asetpts=N,aresample={to},atrim=end_sample={samples}"
            );
            assert_eq!(end(length, from, to), short);
        }
        // One rate needs no conversion.
        assert_eq!(end(1, 48_000, 48_000), padded(1));
    }

    #[test]
    fn a_short_piece_with_a_cut_ends_behind_the_join_of_its_parts() {
        // 60 samples at 44100 Hz are 65 at 48000 Hz. The cut has 30 of them.
        let mut plan = fixture_plan(1);
        plan.video = None;
        cut_segment(&mut plan, 0, (1_000, 1_060), &[(1_010, 1_040)]);
        let graph = build_filter_graph(&plan, Inputs::PerPiece);
        let parts = concat!(
            "[p0_0]atrim=end_sample=10,apad=whole_len=40[q0_0];",
            "[p0_1]atrim=start_sample=10,apad=whole_len=20,asetpts=N[q0_1];",
            "[q0_0][q0_1]concat=n=2:v=0:a=1,asettb=1/44100,asetpts=N,",
            "apad=whole_len=44160,asetpts=N,aresample=48000,atrim=end_sample=65,",
            "aformat=f=fltp:r=48000:cl=stereo[a0];",
        );
        assert!(graph.contains(parts), "{graph}");
        // At one rate, the piece needs no such end.
        plan.audio.as_mut().unwrap().output_sample_rate = 44_100;
        let graph = build_filter_graph(&plan, Inputs::PerPiece);
        assert!(!graph.contains("aresample=48000"), "{graph}");
        assert!(
            graph.contains(",asetpts=N,aformat=f=fltp:r=44100"),
            "{graph}"
        );
    }

    #[test]
    fn a_very_short_file_without_video_gets_silence_behind_it() {
        // ADR 109: 9 ms at 48000 Hz are 432 samples. The pieces have 44100 Hz.
        let end_at = |rate: u32, lengths: &[i64], has_video: bool, gain: i32| {
            let mut plan = fixture_plan(lengths.len());
            plan.audio.as_mut().unwrap().output_sample_rate = rate;
            if !has_video {
                plan.video = None;
            }
            for (segment, length) in plan.segments.iter_mut().zip(lengths) {
                segment.audio_out_tick = segment.audio_in_tick.map(|tick| tick + length);
            }
            plan.audio.as_mut().unwrap().gain_tenths_db = gain;
            let graph = build_filter_graph(&plan, Inputs::PerPiece);
            graph.rsplit_once(":a=1").unwrap().1.to_owned()
        };
        let end = |lengths: &[i64], has_video, gain| end_at(48_000, lengths, has_video, gain);
        for (lengths, is_short) in [
            // 431.02 and 432.11 samples.
            (&[396][..], true),
            (&[397], false),
            // Each piece counts with its whole samples: 215.51 are 215, and 216.59 are 216.
            (&[198, 198], true),
            (&[199, 199], false),
            // A piece without a whole sample of the output counts as nothing.
            (&[1], true),
            (&[0, 397], false),
        ] {
            let pad = if is_short {
                ",apad=whole_len=432,asettb=1/48000,asetpts=N"
            } else {
                ""
            };
            assert_eq!(end(lengths, false, 0), format!("{pad}[a]"), "{lengths:?}");
            let louder = format!("{pad}[ac];[ac]volume=1.5dB[a]");
            assert_eq!(end(lengths, false, 15), louder, "{lengths:?}");
            assert!(!end(lengths, true, 0).contains("whole_len=432"));
        }
        // At one rate, a piece whose two points have the same sample has no audio.
        assert_eq!(
            end_at(44_100, &[0, 396], false, 0),
            ",apad=whole_len=397,asettb=1/44100,asetpts=N[a]"
        );
        assert_eq!(end_at(44_100, &[0, 397], false, 0), "[a]");
    }

    #[test]
    fn the_least_length_of_a_file_is_less_than_one_step_at_each_usual_rate() {
        for (rate, least) in [
            (2_000, 64),
            (7_111, 64),
            (8_000, 72),
            (44_100, 397),
            (48_000, 432),
            (384_000, 3_456),
        ] {
            assert_eq!(least_file_samples(rate), least, "{rate}");
            // A step of an audio source has 10 ms.
            assert_eq!(rate >= 6_400, 100 * least <= i64::from(rate), "{rate}");
        }
    }

    #[test]
    fn an_input_of_one_piece_feeds_its_chains_without_a_split() {
        // ADR 055: an input of one piece feeds its chains directly, so its text is the text of one
        // input for each piece, whatever the other inputs feed. Before ADR 055 the single-input
        // shape wrote `split=1` and `asplit=1` here. Only an input of several pieces splits.
        let plan = fixture_plan(1);
        let graph = build_filter_graph(&plan, Inputs::PerSource);
        assert_eq!(graph, build_filter_graph(&plan, Inputs::PerPiece));
        assert!(!graph.contains("split"), "{graph}");
        assert_eq!(
            build_audio_graph(&plan, Inputs::PerSource),
            build_audio_graph(&plan, Inputs::PerPiece)
        );
        // Two sources, one of them with one piece: only the other one splits.
        let plan = two_source_plan();
        let graph = build_filter_graph(&plan, Inputs::PerSource);
        assert!(graph.contains("[0:0]split=2[sv0][sv2]"), "{graph}");
        assert!(graph.contains("[1:1]trim="), "{graph}");
        assert_eq!(graph.matches("split=").count(), 2, "{graph}");
    }

    #[test]
    fn a_single_input_feeds_two_segments_through_one_split_and_one_asplit() {
        let graph = build_filter_graph(&fixture_plan(2), Inputs::PerSource);
        assert_eq!(
            graph,
            concat!(
                "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
                "[v0][a0][v1][a1]concat=n=2:v=1:a=1[vc][a];",
                "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
                "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v1];",
                "[0:1]split=2[sv0][sv1];",
                "[0:2]aformat=r=44100,asplit=2[sa0][sa1];",
                "[sv0]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
                "format=yuv420p,fps=25/1[f0];",
                "[sa0]atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
                "aresample=44100:first_pts=0,aformat=f=fltp:r=48000:cl=stereo[a0];",
                "[sv1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
                "format=yuv420p,fps=25/1[f1];",
                "[sa1]atrim=start_pts=441000:end_pts=462168,asetpts=PTS-441000,",
                "aresample=44100:first_pts=0,apad=whole_len=21168,asetpts=N,",
                "aformat=f=fltp:r=48000:cl=stereo[a1]",
            )
        );
    }

    #[test]
    fn a_single_input_keeps_split_and_chain_labels_aligned_across_three_segments() {
        let graph = build_filter_graph(&fixture_plan(3), Inputs::PerSource);
        assert_eq!(
            graph,
            concat!(
                "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
                "[v0][a0][v1][a1][v2][a2]concat=n=3:v=1:a=1[vc][a];",
                "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
                "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v1];",
                "[f2]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v2];",
                "[0:1]split=3[sv0][sv1][sv2];",
                "[0:2]aformat=r=44100,asplit=3[sa0][sa1][sa2];",
                "[sv0]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
                "format=yuv420p,fps=25/1[f0];",
                "[sa0]atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
                "aresample=44100:first_pts=0,aformat=f=fltp:r=48000:cl=stereo[a0];",
                "[sv1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
                "format=yuv420p,fps=25/1[f1];",
                "[sa1]atrim=start_pts=441000:end_pts=462168,asetpts=PTS-441000,",
                "aresample=44100:first_pts=0,aformat=f=fltp:r=48000:cl=stereo[a1];",
                "[sv2]trim=start_pts=252800:end_pts=262144,setpts=PTS-256000,",
                "format=yuv420p,fps=25/1[f2];",
                "[sa2]atrim=start_pts=882000:end_pts=903168,asetpts=PTS-882000,",
                "aresample=44100:first_pts=0,apad=whole_len=21168,asetpts=N,",
                "aformat=f=fltp:r=48000:cl=stereo[a2]",
            )
        );
    }

    #[test]
    fn the_chains_follow_array_order_not_source_pts_order() {
        // ADR 007 makes the project's array order authoritative and forbids sorting it. The
        // fixture's second element starts earlier in the source than its first, so a builder
        // that sorted by `in_pts` would emit these three boundaries in a different order --
        // and would silently reorder the user's export.
        let graph = build_filter_graph(&fixture_plan(3), Inputs::PerPiece);
        let first = graph.find("setpts=PTS-148480,").expect("segment 0");
        let second = graph.find("setpts=PTS-128000,").expect("segment 1");
        let third = graph.find("setpts=PTS-256000,").expect("segment 2");
        assert!(first < second, "array order must survive: {graph}");
        assert!(second < third, "array order must survive: {graph}");
    }

    #[test]
    fn the_audio_output_rate_is_the_plans_output_rate_not_the_sources_tick_rate() {
        // The fixture's audio stream runs at 44100 Hz, so its ticks are in 1/44100 units,
        // while its plan resamples every chain to 48000 Hz for `concat`. Rendering
        // `SourceAudio::sample_rate` in the closing `aformat` instead of `output_sample_rate`
        // would keep the ticks correct and still produce the wrong output rate. The chain
        // carries the source rate too, in `audio_input_pin` at its head, so this asserts the
        // two rates by position rather than by presence: 44100 in front of the cut, 48000
        // behind it.
        let graph = build_filter_graph(&fixture_plan(1), Inputs::PerPiece);
        assert!(
            graph.contains("aformat=r=44100,atrim=start_pts=511560:end_pts=522144"),
            "{graph}"
        );
        assert!(
            graph.contains("aformat=f=fltp:r=48000:cl=stereo"),
            "{graph}"
        );
        assert!(!graph.contains("r=44100:cl"), "{graph}");
    }

    #[test]
    fn the_audio_input_link_is_pinned_to_the_source_rate_in_both_shapes() {
        // The test class ADR 014's consequences ask for: a fixture that is not 48000 Hz.
        //
        // Measurement 17. An input seek makes ffmpeg configure that input's audio at the rate
        // the graph negotiates for its *output*, pulled backwards out of the closing `aformat`.
        // `atrim` then reads the plan's source-rate ticks as 48000ths: on this 44100 Hz
        // fixture `start_pts=441000` means 9.1875 s instead of 10 s, and a 1.000000 s segment
        // exports 0.918750 s of audio, starting in the wrong place, with the error growing
        // with the segment's position in the source. The video frame count is untouched, so
        // ADR 014's `frameCountMismatch` guard cannot see it and the export exits zero.
        //
        // Only a source whose rate differs from 48000 can show the fault, which is why this
        // asserts the fixture's rate first: at 48000 the two rates agree and every assertion
        // below would still pass with the pin deleted.
        let plan = fixture_plan(2);
        assert_eq!(plan.sources[0].audio.as_ref().unwrap().sample_rate, 44_100);

        // One input for each segment: every chain begins at an input link of its own, so
        // every chain carries the pin.
        let graph = build_filter_graph(&plan, Inputs::PerPiece);
        assert!(graph.contains("[0:2]aformat=r=44100,atrim="), "{graph}");
        assert!(graph.contains("[1:2]aformat=r=44100,atrim="), "{graph}");

        // One input: the chains begin behind `asplit`, so the pin belongs on the single input
        // link in front of it. That is the link ffmpeg configures the buffer source from, and
        // one filter covers every branch instead of one for each segment.
        let graph = build_filter_graph(&plan, Inputs::PerSource);
        assert!(
            graph.contains("[0:2]aformat=r=44100,asplit=2[sa0][sa1];"),
            "{graph}"
        );
        assert_eq!(graph.matches("aformat=r=44100").count(), 1, "{graph}");
        assert!(graph.contains("[sa0]atrim=start_pts=511560"), "{graph}");
        assert!(graph.contains("[sa1]atrim=start_pts=441000"), "{graph}");
    }

    #[test]
    fn the_input_pin_renders_the_plans_own_rate_not_the_fixtures() {
        // ADR 014 measurement 4 met source rates of 44100, 48000, and 32000 Hz. A pin that
        // spelled a literal 44100 would satisfy every other test in this module and would
        // still misread a 32000 Hz source's boundaries, by the mechanism the pin exists to
        // stop. The ticks here are that source's own: 148480 and 151552 at time base 1/12800
        // are 11.6 s and 11.84 s, which are 371200 and 378880 ticks at 32000 Hz.
        let mut plan = fixture_plan(1);
        plan.sources[0].audio = Some(fixture_stream(2, 32_000));
        plan.segments[0].audio_in_tick = Some(371_200);
        plan.segments[0].audio_out_tick = Some(378_880);
        assert_eq!(
            build_filter_graph(&plan, Inputs::PerPiece),
            concat!(
                "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
                "[v0][a0]concat=n=1:v=1:a=1[vc][a];",
                "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
                "[0:1]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
                "format=yuv420p,fps=25/1[f0];",
                "[0:2]aformat=r=32000,atrim=start_pts=371200:end_pts=378880,asetpts=PTS-371200,",
                "aresample=32000:first_pts=0,apad=whole_len=7680,asetpts=N,",
                "aformat=f=fltp:r=48000:cl=stereo[a0]",
            )
        );
        // An input of one piece feeds its chains directly, so one input for the source renders
        // the same graph (ADR 055). Before ADR 055 it wrote `split=1` and `asplit=1`.
        assert_eq!(
            build_filter_graph(&plan, Inputs::PerSource),
            build_filter_graph(&plan, Inputs::PerPiece)
        );
    }

    // -- The ADR 023 output format --------------------------------------------------------

    /// The fixture plan with its output format replaced, and nothing else touched.
    fn plan_with_output(count: usize, rate: u32, channels: AudioChannels) -> ExportPlan {
        let mut plan = fixture_plan(count);
        let output_layout = match channels {
            AudioChannels::Source => None,
            AudioChannels::Stereo => Some("stereo".to_owned()),
            AudioChannels::Mono => Some("mono".to_owned()),
        };
        plan.audio = Some(PlannedAudio {
            output_sample_rate: rate,
            output_channels: channels,
            absent_layout: output_layout.clone().unwrap_or_else(|| "stereo".to_owned()),
            output_layout,
            ..fixture_audio()
        });
        plan
    }

    #[test]
    fn a_source_rate_ends_every_chain_at_44100_and_keeps_the_input_pin_in_both_shapes() {
        // `build_plan` resolves the preset's `source` rate to the stream's own 44100, so the
        // closing `aformat` now renders the same number as the pin at the head of the chain.
        // The pin must stay anyway: see `audio_input_pin`.
        let plan = plan_with_output(2, 44_100, AudioChannels::Stereo);
        assert_eq!(
            build_filter_graph(&plan, Inputs::PerPiece),
            concat!(
                "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
                "[v0][a0][v1][a1]concat=n=2:v=1:a=1[vc][a];",
                "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
                "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v1];",
                "[0:1]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
                "format=yuv420p,fps=25/1[f0];",
                "[0:2]aformat=r=44100,atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
                "aresample=44100:first_pts=0,aformat=f=fltp:r=44100:cl=stereo[a0];",
                "[1:1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
                "format=yuv420p,fps=25/1[f1];",
                "[1:2]aformat=r=44100,atrim=start_pts=441000:end_pts=462168,asetpts=PTS-441000,",
                "aresample=44100:first_pts=0,apad=whole_len=21168,asetpts=N,",
                "aformat=f=fltp:r=44100:cl=stereo[a1]",
            )
        );
        assert_eq!(
            build_filter_graph(&plan, Inputs::PerSource),
            concat!(
                "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
                "[v0][a0][v1][a1]concat=n=2:v=1:a=1[vc][a];",
                "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
                "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v1];",
                "[0:1]split=2[sv0][sv1];",
                "[0:2]aformat=r=44100,asplit=2[sa0][sa1];",
                "[sv0]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
                "format=yuv420p,fps=25/1[f0];",
                "[sa0]atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
                "aresample=44100:first_pts=0,aformat=f=fltp:r=44100:cl=stereo[a0];",
                "[sv1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
                "format=yuv420p,fps=25/1[f1];",
                "[sa1]atrim=start_pts=441000:end_pts=462168,asetpts=PTS-441000,",
                "aresample=44100:first_pts=0,apad=whole_len=21168,asetpts=N,",
                "aformat=f=fltp:r=44100:cl=stereo[a1]",
            )
        );
        assert!(!build_filter_graph(&plan, Inputs::PerPiece).contains("48000"));
    }

    #[test]
    fn source_channels_name_no_channel_layout_in_both_shapes() {
        // The seeds' own format: the source rate and the source layout. With no `cl` option
        // (`channel_layouts`) each chain keeps the stream's layout, so a 5.1 source stays 5.1
        // through an encoder that takes it (ADR 023 measurement 3).
        let plan = plan_with_output(2, 44_100, AudioChannels::Source);
        assert_eq!(
            build_filter_graph(&plan, Inputs::PerPiece),
            concat!(
                "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
                "[v0][a0][v1][a1]concat=n=2:v=1:a=1[vc][a];",
                "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
                "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v1];",
                "[0:1]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
                "format=yuv420p,fps=25/1[f0];",
                "[0:2]aformat=r=44100,atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
                "aresample=44100:first_pts=0,aformat=f=fltp:r=44100[a0];",
                "[1:1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
                "format=yuv420p,fps=25/1[f1];",
                "[1:2]aformat=r=44100,atrim=start_pts=441000:end_pts=462168,asetpts=PTS-441000,",
                "aresample=44100:first_pts=0,apad=whole_len=21168,asetpts=N,",
                "aformat=f=fltp:r=44100[a1]",
            )
        );
        assert_eq!(
            build_filter_graph(&plan, Inputs::PerSource),
            concat!(
                "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
                "[v0][a0][v1][a1]concat=n=2:v=1:a=1[vc][a];",
                "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
                "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v1];",
                "[0:1]split=2[sv0][sv1];",
                "[0:2]aformat=r=44100,asplit=2[sa0][sa1];",
                "[sv0]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
                "format=yuv420p,fps=25/1[f0];",
                "[sa0]atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
                "aresample=44100:first_pts=0,aformat=f=fltp:r=44100[a0];",
                "[sv1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
                "format=yuv420p,fps=25/1[f1];",
                "[sa1]atrim=start_pts=441000:end_pts=462168,asetpts=PTS-441000,",
                "aresample=44100:first_pts=0,apad=whole_len=21168,asetpts=N,",
                "aformat=f=fltp:r=44100[a1]",
            )
        );

        // Source channels with a fixed rate: the option is still absent, and the rate is the
        // plan's own.
        let fixed_rate = plan_with_output(1, 96_000, AudioChannels::Source);
        for shape in [Inputs::PerPiece, Inputs::PerSource] {
            let graph = build_filter_graph(&fixed_rate, shape);
            assert!(!graph.contains("cl="), "{graph}");
            assert!(graph.ends_with(",aformat=f=fltp:r=96000[a0]"), "{graph}");
        }
    }

    #[test]
    fn mono_channels_render_the_mono_layout_in_both_shapes() {
        let plan = plan_with_output(1, 48_000, AudioChannels::Mono);
        assert_eq!(
            build_filter_graph(&plan, Inputs::PerPiece),
            concat!(
                "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
                "[v0][a0]concat=n=1:v=1:a=1[vc][a];",
                "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
                "[0:1]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
                "format=yuv420p,fps=25/1[f0];",
                "[0:2]aformat=r=44100,atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
                "aresample=44100:first_pts=0,apad=whole_len=10584,asetpts=N,",
                "aformat=f=fltp:r=48000:cl=mono[a0]",
            )
        );
        // An input of one piece feeds its chains directly, so one input for the source renders
        // the same graph (ADR 055). Before ADR 055 it wrote `split=1` and `asplit=1`.
        assert_eq!(
            build_filter_graph(&plan, Inputs::PerSource),
            build_filter_graph(&plan, Inputs::PerPiece)
        );
    }

    #[test]
    fn every_chain_of_one_graph_ends_in_the_same_audio_format() {
        // `concat` needs inputs that agree. Every chain reads the same stream, or generates
        // silence, and renders the same closing filter, so one graph must hold exactly one
        // spelling of it, once for each segment, whatever the format.
        for channels in [
            AudioChannels::Source,
            AudioChannels::Stereo,
            AudioChannels::Mono,
        ] {
            for rate in [8_000, 44_100, 192_000] {
                let plan = plan_with_output(3, rate, channels);
                let expected = audio_output_format(plan.audio.as_ref().expect("fixture audio"));
                for shape in [Inputs::PerPiece, Inputs::PerSource] {
                    let graph = build_filter_graph(&plan, shape);
                    assert_eq!(graph.matches("aformat=f=").count(), 3, "{graph}");
                    assert_eq!(
                        graph.matches(&format!("{expected}[a")).count(),
                        3,
                        "{graph}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_plan_without_audio_renders_no_audio_chain_and_one_output_label() {
        let mut plan = fixture_plan(2);
        plan.audio = None;
        for segment in &mut plan.segments {
            segment.audio_in_tick = None;
            segment.audio_out_tick = None;
        }
        let graph = build_filter_graph(&plan, Inputs::PerPiece);
        assert_eq!(
            graph,
            concat!(
                "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
                "[v0][v1]concat=n=2:v=1:a=0[vc];",
                "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
                "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v1];",
                "[0:1]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
                "format=yuv420p,fps=25/1[f0];",
                "[1:1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
                "format=yuv420p,fps=25/1[f1]",
            )
        );
    }

    #[test]
    fn a_single_input_without_audio_emits_no_asplit() {
        let mut plan = fixture_plan(2);
        plan.audio = None;
        for segment in &mut plan.segments {
            segment.audio_in_tick = None;
            segment.audio_out_tick = None;
        }
        let graph = build_filter_graph(&plan, Inputs::PerSource);
        assert_eq!(
            graph,
            concat!(
                "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
                "[v0][v1]concat=n=2:v=1:a=0[vc];",
                "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
                "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v1];",
                "[0:1]split=2[sv0][sv1];",
                "[sv0]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
                "format=yuv420p,fps=25/1[f0];",
                "[sv1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
                "format=yuv420p,fps=25/1[f1]",
            )
        );
        assert!(!graph.contains("asplit"));
    }

    #[test]
    fn a_plan_without_video_renders_no_video_chain_and_one_output_label_in_both_shapes() {
        // An audio-only export plans no video. The rule for a plan without it is the rule
        // for a plan without audio, applied to the other part: nothing of the part anywhere,
        // `v=0` on `concat`, no `format`, and `[a]` as the only output label.
        let mut plan = fixture_plan(2);
        plan.video = None;
        assert_eq!(
            build_filter_graph(&plan, Inputs::PerPiece),
            concat!(
                "[0:2]aformat=r=44100,atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
                "aresample=44100:first_pts=0,apad=whole_len=10584,asetpts=N,",
                "aformat=f=fltp:r=48000:cl=stereo[a0];",
                "[1:2]aformat=r=44100,atrim=start_pts=441000:end_pts=462168,asetpts=PTS-441000,",
                "aresample=44100:first_pts=0,apad=whole_len=21168,asetpts=N,",
                "aformat=f=fltp:r=48000:cl=stereo[a1];",
                "[a0][a1]concat=n=2:v=0:a=1[a]",
            )
        );
        assert_eq!(
            build_filter_graph(&plan, Inputs::PerSource),
            concat!(
                "[0:2]aformat=r=44100,asplit=2[sa0][sa1];",
                "[sa0]atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
                "aresample=44100:first_pts=0,apad=whole_len=10584,asetpts=N,",
                "aformat=f=fltp:r=48000:cl=stereo[a0];",
                "[sa1]atrim=start_pts=441000:end_pts=462168,asetpts=PTS-441000,",
                "aresample=44100:first_pts=0,apad=whole_len=21168,asetpts=N,",
                "aformat=f=fltp:r=48000:cl=stereo[a1];",
                "[a0][a1]concat=n=2:v=0:a=1[a]",
            )
        );
    }

    // -- The stream choice, through the planner -------------------------------------------

    // Absolute on the platform the tests run on, as `build_plan` requires. The graph never
    // shows a path, so only the planner reads these.
    #[cfg(windows)]
    const PLANNED_SOURCE: &str = r"C:\media\source.mp4";
    #[cfg(windows)]
    const PLANNED_DESTINATION: &str = r"C:\export\out.mp4";
    #[cfg(not(windows))]
    const PLANNED_SOURCE: &str = "/media/source.mp4";
    #[cfg(not(windows))]
    const PLANNED_DESTINATION: &str = "/export/out.mp4";

    /// [`build_plan`] over the first two fixture segments, for a source laid out as the fixture
    /// plan describes it: video stream 1 at time base 1/12800 and 25 fps, and, when `with_audio`
    /// holds, audio stream 2 at 44100 Hz. The preset writes 25 fps H.264 and 48000 Hz stereo AAC.
    ///
    /// [`build_plan`]: crate::ffmpeg::export::plan::build_plan
    fn planned(
        streams: ExportStreams,
        with_audio: bool,
    ) -> Result<ExportPlan, crate::ffmpeg::export::ExportErrorCode> {
        use crate::ffmpeg::export::plan::{
            build_plan, PathFacts, PathIdentity, PlanRequest, PlanSource, SegmentBoundary,
        };
        use crate::ffmpeg::probe::{AudioProbe, MediaProbe};
        use crate::settings::{
            AudioSampleRateSetting, FrameRateSetting, Preset, ResolutionSetting,
        };
        use std::path::Path;

        let probe = MediaProbe {
            format_names: vec!["mov,mp4,m4a,3gp,3g2,mj2".to_owned()],
            format_long_name: None,
            format_start_time: None,
            format_end_time: None,
            audio_only: false,
            video_codec: "h264".to_owned(),
            video_profile: None,
            pixel_format: None,
            bit_depth: None,
            width: 1920,
            height: 1080,
            video_stream_index: 1,
            video_time_base: Rational::new(1, 12_800).unwrap(),
            video_start_pts: None,
            video_duration_ticks: None,
            approximate_duration_seconds: None,
            avg_frame_rate: Some(Rational::new(25, 1).unwrap()),
            r_frame_rate: Some(Rational::new(25, 1).unwrap()),
            reported_frame_count: None,
            sample_aspect_ratio: None,
            rotation: 0,
            has_display_matrix: false,
            video_end_pts: None,
            audio: with_audio.then(|| AudioProbe {
                index: 2,
                codec: Some("aac".to_owned()),
                sample_rate: Some(44_100),
                channels: Some(2),
                start_time: None,
                duration: None,
                tagged_end: None,
                channel_layout: None,
                reported_packets: None,
                holds_no_packets: false,
                time_base: None,
            }),
            audio_streams: Vec::new(),
            audio_stream_probes: Vec::new(),
        };
        let preset = Preset {
            id: "preset-1".to_owned(),
            name: "Test preset".to_owned(),
            container: Container::Mp4,
            default_streams: ExportStreams::VideoAndAudio,
            video_encoder: "libx264".to_owned(),
            audio_encoder: "aac".to_owned(),
            audio_bitrate: None,
            audio_sample_rate: AudioSampleRateSetting::Fixed(48_000),
            audio_channels: AudioChannels::Stereo,
            audio_gain_tenths_db: 0,
            adjust_audio_gain_by_default: false,
            quality: Quality {
                kind: QualityKind::Crf,
                value: 20,
            },
            resolution: ResolutionSetting::Source,
            frame_rate: FrameRateSetting::Source,
            pixel_format: "yuv420p".to_owned(),
            video_options: vec![],
            audio_options: vec![],
        };
        let segments: Vec<SegmentBoundary> = fixture_segments(2)
            .iter()
            .map(|segment| SegmentBoundary {
                source: 0,
                in_pts: segment.in_pts,
                out_pts: segment.out_pts,
            })
            .collect();
        let source = Path::new(PLANNED_SOURCE);
        let destination = Path::new(PLANNED_DESTINATION);
        let parent = destination.parent().unwrap().to_path_buf();
        build_plan(
            &PlanRequest {
                sources: &[PlanSource {
                    path: source,
                    probe: &probe,
                    audio_frames: &crate::ffmpeg::AudioFrames::default(),
                    other_audio_config: false,
                    pictures: &[],
                }],
                destination: Some(destination),
                segments: &segments,
                preset: &preset,
                streams,
                audio_mode: crate::ffmpeg::ExportAudioMode::Encode,
                audio_gain_tenths_db: None,
            },
            move |path: &Path| {
                if path == Path::new(PLANNED_SOURCE) {
                    PathFacts::File {
                        identity: PathIdentity::new(1),
                        read_only: false,
                    }
                } else if path == parent {
                    PathFacts::Directory
                } else {
                    PathFacts::Absent
                }
            },
        )
    }

    #[test]
    fn video_and_audio_from_the_planner_renders_the_graph_of_every_earlier_export() {
        // The default choice changes nothing: the planned plan renders exactly the fixture plan's
        // graph, which the pinned strings above hold, in both shapes.
        let plan = planned(ExportStreams::VideoAndAudio, true).unwrap();
        for shape in [Inputs::PerPiece, Inputs::PerSource] {
            assert_eq!(
                build_filter_graph(&plan, shape),
                build_filter_graph(&fixture_plan(2), shape)
            );
        }
    }

    #[test]
    fn video_only_from_the_planner_renders_no_audio_in_both_shapes_with_and_without_source_audio() {
        let input_per_segment = concat!(
            "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
            "[v0][v1]concat=n=2:v=1:a=0[vc];",
            "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
            "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v1];",
            "[0:1]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
            "format=yuv420p,fps=25/1[f0];",
            "[1:1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
            "format=yuv420p,fps=25/1[f1]",
        );
        let single_input = concat!(
            "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
            "[v0][v1]concat=n=2:v=1:a=0[vc];",
            "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
            "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=12[v1];",
            "[0:1]split=2[sv0][sv1];",
            "[sv0]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
            "format=yuv420p,fps=25/1[f0];",
            "[sv1]trim=start_pts=124800:end_pts=134144,setpts=PTS-128000,",
            "format=yuv420p,fps=25/1[f1]",
        );
        // A video-only export of a source with audio, of a source without it, and an export of
        // both parts from a source without audio all render the one silent graph.
        for (streams, with_audio) in [
            (ExportStreams::VideoOnly, true),
            (ExportStreams::VideoOnly, false),
            (ExportStreams::VideoAndAudio, false),
        ] {
            let plan = planned(streams, with_audio).unwrap();
            assert_eq!(
                build_filter_graph(&plan, Inputs::PerPiece),
                input_per_segment,
                "{streams:?}, source audio {with_audio}"
            );
            assert_eq!(
                build_filter_graph(&plan, Inputs::PerSource),
                single_input,
                "{streams:?}, source audio {with_audio}"
            );
        }
    }

    #[test]
    fn audio_only_from_the_planner_renders_no_video_in_both_shapes() {
        let plan = planned(ExportStreams::AudioOnly, true).unwrap();
        assert_eq!(
            build_filter_graph(&plan, Inputs::PerPiece),
            concat!(
                "[0:2]aformat=r=44100,atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
                "aresample=44100:first_pts=0,apad=whole_len=10584,asetpts=N,",
                "aformat=f=fltp:r=48000:cl=stereo[a0];",
                "[1:2]aformat=r=44100,atrim=start_pts=441000:end_pts=462168,asetpts=PTS-441000,",
                "aresample=44100:first_pts=0,apad=whole_len=21168,asetpts=N,",
                "aformat=f=fltp:r=48000:cl=stereo[a1];",
                "[a0][a1]concat=n=2:v=0:a=1[a]",
            )
        );
        assert_eq!(
            build_filter_graph(&plan, Inputs::PerSource),
            concat!(
                "[0:2]aformat=r=44100,asplit=2[sa0][sa1];",
                "[sa0]atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
                "aresample=44100:first_pts=0,apad=whole_len=10584,asetpts=N,",
                "aformat=f=fltp:r=48000:cl=stereo[a0];",
                "[sa1]atrim=start_pts=441000:end_pts=462168,asetpts=PTS-441000,",
                "aresample=44100:first_pts=0,apad=whole_len=21168,asetpts=N,",
                "aformat=f=fltp:r=48000:cl=stereo[a1];",
                "[a0][a1]concat=n=2:v=0:a=1[a]",
            )
        );

        // Without audio in the source there is no graph to render: the planner refuses.
        assert_eq!(
            planned(ExportStreams::AudioOnly, false),
            Err(crate::ffmpeg::export::ExportErrorCode::SourceHasNoAudio)
        );
    }

    #[test]
    fn every_audio_chain_from_the_planner_resets_at_the_planned_in_tick() {
        // The reset subtracts the plan's own In tick, the number `atrim` cuts at, and not a
        // number of its own: a second computation of the tick could round the other way, and
        // the audio of the segment would then start one sample off its In point. Both choices
        // that write audio render the same audio chains, in both shapes.
        for streams in [ExportStreams::VideoAndAudio, ExportStreams::AudioOnly] {
            let plan = planned(streams, true).unwrap();
            for shape in [Inputs::PerPiece, Inputs::PerSource] {
                let graph = build_filter_graph(&plan, shape);
                for segment in &plan.segments {
                    let (in_tick, out_tick) = (
                        segment.audio_in_tick.expect("a planned tick"),
                        segment.audio_out_tick.expect("a planned tick"),
                    );
                    let chain = format!(
                        "atrim=start_pts={in_tick}:end_pts={out_tick},asetpts=PTS-{in_tick},\
                         aresample=44100:first_pts=0,"
                    );
                    assert_eq!(graph.matches(&chain).count(), 1, "{streams:?} {graph}");
                }
            }
        }
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "video, audio, or both")]
    fn a_plan_with_neither_part_trips_the_debug_assertion() {
        // `build_plan` refuses the one request that could produce this plan, an audio-only
        // export of a source without audio, so this is unreachable through the pipeline.
        // Rendered anyway it would produce `concat=n=1:v=0:a=0`, which ffmpeg rejects.
        let mut plan = fixture_plan(1);
        plan.video = None;
        plan.audio = None;
        plan.segments[0].audio_in_tick = None;
        plan.segments[0].audio_out_tick = None;
        let _ = build_filter_graph(&plan, Inputs::PerPiece);
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "audio ticks on every segment")]
    fn a_plan_that_declares_audio_but_lost_a_segments_ticks_trips_the_debug_assertion() {
        // `build_plan` cannot produce this state; it fills every segment's ticks exactly
        // when the plan carries audio. Neither rendering choice would export successfully if
        // it ever did arise -- see `build_filter_graph`'s doc -- so the assertion is the
        // report, and the video-only fallback a release build takes is only the quieter of
        // two failures. This test is compiled out of a release build, where that fallback is
        // what happens instead.
        let mut plan = fixture_plan(2);
        plan.segments[1].audio_out_tick = None;
        let _ = build_filter_graph(&plan, Inputs::PerPiece);
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "at least one segment")]
    fn an_empty_plan_trips_the_debug_assertion() {
        // `build_plan` returns `NoSegments` for an empty request, so this is unreachable
        // through the pipeline. Rendered anyway it would produce `concat=n=0`, which ffmpeg
        // rejects.
        let mut plan = fixture_plan(1);
        plan.segments.clear();
        let _ = build_filter_graph(&plan, Inputs::PerPiece);
    }

    #[test]
    fn a_source_resolution_plan_carries_neither_scale_nor_setsar() {
        // `setsar=1` overwrites the sample aspect ratio rather than preserving it, so on a
        // source without square pixels it yields a squashed picture the preview never showed
        // and no error would report -- ADR 014 measurement 16. Both shipped presets keep the
        // source resolution, so this is the default path, not an edge case.
        let graph = build_filter_graph(&fixture_plan(1), Inputs::PerPiece);
        assert_eq!(
            graph,
            concat!(
                "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
                "[v0][a0]concat=n=1:v=1:a=1[vc][a];",
                "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
                "[0:1]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
                "format=yuv420p,fps=25/1[f0];",
                "[0:2]aformat=r=44100,atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
                "aresample=44100:first_pts=0,apad=whole_len=10584,asetpts=N,",
                "aformat=f=fltp:r=48000:cl=stereo[a0]",
            )
        );
        assert!(!graph.contains("scale="), "{graph}");
        assert!(!graph.contains("setsar"), "{graph}");
    }

    #[test]
    fn an_explicit_resolution_emits_the_fit_step_before_fps() {
        // ADR 053: the fit step replaces the stretch `scale=<w>:<h>,setsar=1`, and it comes
        // before `fps`, so it does not scale the frames that `fps` repeats.
        let mut plan = fixture_plan(1);
        fit_to(&mut plan, 1920, 1080);
        let graph = build_filter_graph(&plan, Inputs::PerPiece);
        assert_eq!(
            graph,
            concat!(
                "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
                "[v0][a0]concat=n=1:v=1:a=1[vc][a];",
                "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
                "[0:1]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
                "scale=1920:1080:flags=lanczos+accurate_rnd+full_chroma_int,setsar=1,",
                "pad=1920:1080:0:0,format=yuv420p,fps=25/1[f0];",
                "[0:2]aformat=r=44100,atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
                "aresample=44100:first_pts=0,apad=whole_len=10584,asetpts=N,",
                "aformat=f=fltp:r=48000:cl=stereo[a0]",
            )
        );
        assert!(
            graph.contains("scale=1920:1080:flags=lanczos+accurate_rnd+full_chroma_int,setsar=1,"),
            "{graph}"
        );
    }

    #[test]
    fn a_source_whose_pictures_change_gets_expressions_for_each_picture() {
        // ADR 101. The aspect ratio is a number when all sizes have the same one.
        let mut plan = fixture_plan(1);
        fit_to(&mut plan, 1920, 1080);
        let one = Rational::new(1, 1).unwrap();
        plan.sources[0].fit = Some(SourceFit::EachPicture(PictureFit {
            sample_aspect_ratio: one,
            others: Vec::new(),
        }));
        let graph = build_filter_graph(&plan, Inputs::PerPiece);
        assert_eq!(
            graph,
            concat!(
                "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
                "[v0][a0]concat=n=1:v=1:a=1[vc][a];",
                "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
                "[0:1]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
                "scale=w='if(gt(iw*1*1080,ih*1*1920),1920,",
                "max(2,2*floor(iw*1*1080/(ih*1)/2+0.5)))'",
                ":h='if(gt(iw*1*1080,ih*1*1920),",
                "max(2,2*floor(ih*1*1920/(iw*1)/2+0.5)),1080)'",
                ":flags=lanczos+accurate_rnd+full_chroma_int:eval=frame,setsar=1,",
                "pad=1920:1080:'2*floor((1920-iw)/4)':'2*floor((1080-ih)/4)':eval=frame,",
                "format=yuv420p,fps=25/1[f0];",
                "[0:2]aformat=r=44100,atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
                "aresample=44100:first_pts=0,apad=whole_len=10584,asetpts=N,",
                "aformat=f=fltp:r=48000:cl=stereo[a0]",
            )
        );
        // Another aspect ratio of some sizes makes each side a sum that depends on the size. A term
        // that adds nothing is not there.
        plan.sources[0].fit = Some(SourceFit::EachPicture(PictureFit {
            sample_aspect_ratio: Rational::new(4, 3).unwrap(),
            others: vec![(1920, 1080, one), (720, 576, Rational::new(16, 3).unwrap())],
        }));
        let graph = build_filter_graph(&plan, Inputs::PerPiece);
        let across = "iw*(4-3*eq(iw,1920)*eq(ih,1080)+12*eq(iw,720)*eq(ih,576))";
        let down = "ih*(3-2*eq(iw,1920)*eq(ih,1080))";
        let wanted = format!("scale=w='if(gt({across}*1080,{down}*1920),1920,");
        assert!(graph.contains(&wanted), "{graph}");
    }

    #[test]
    fn an_ntsc_frame_rate_renders_as_an_exact_fraction_not_a_decimal() {
        let mut plan = fixture_plan(1);
        video_mut(&mut plan).timing =
            OutputTiming::ConstantFrameRate(Rational::new(30_000, 1001).unwrap());
        let graph = build_filter_graph(&plan, Inputs::PerPiece);
        assert_eq!(
            graph,
            concat!(
                "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
                "[v0][a0]concat=n=1:v=1:a=1[vc][a];",
                "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
                "[0:1]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
                "format=yuv420p,fps=30000/1001[f0];",
                "[0:2]aformat=r=44100,atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
                "aresample=44100:first_pts=0,apad=whole_len=10584,asetpts=N,",
                "aformat=f=fltp:r=48000:cl=stereo[a0]",
            )
        );
        // 30000/1001 has no terminating decimal expansion, so any rounded spelling of it
        // reaches ffmpeg as a different frame rate than the plan resolved.
        assert!(!graph.contains("29.97"), "{graph}");
    }

    #[test]
    fn every_chain_names_the_stream_index_the_probe_chose_in_both_shapes() {
        // ADR 014's real disagreement case: the default audio stream is not the first audio
        // stream. A hardcoded 1, or the short specifier `[0:a]`, would bind the wrong stream
        // and export audio the preview never played, with no error reported anywhere.
        let mut plan = fixture_plan(1);
        plan.sources[0].video_stream_index = 2;
        plan.sources[0].audio = Some(fixture_stream(5, 44_100));
        assert_eq!(
            build_filter_graph(&plan, Inputs::PerPiece),
            concat!(
                "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
                "[v0][a0]concat=n=1:v=1:a=1[vc][a];",
                "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=6[v0];",
                "[0:2]trim=start_pts=145280:end_pts=151552,setpts=PTS-148480,",
                "format=yuv420p,fps=25/1[f0];",
                "[0:5]aformat=r=44100,atrim=start_pts=511560:end_pts=522144,asetpts=PTS-511560,",
                "aresample=44100:first_pts=0,apad=whole_len=10584,asetpts=N,",
                "aformat=f=fltp:r=48000:cl=stereo[a0]",
            )
        );
        // An input of one piece feeds its chains directly, so one input for the source renders
        // the same graph (ADR 055). Before ADR 055 it wrote `split=1` and `asplit=1`.
        assert_eq!(
            build_filter_graph(&plan, Inputs::PerSource),
            build_filter_graph(&plan, Inputs::PerPiece)
        );
    }

    #[test]
    fn no_graph_uses_a_short_specifier_or_a_microsecond_trim_boundary() {
        // The mistakes ADR 014 forbids by name. A short specifier binds the first stream of
        // its type instead of the one the probe selected. `start=` and `end=` -- as opposed
        // to `start_pts=` and `end_pts=` -- parse into microseconds, which truncates away the
        // precision ADR 002 protects, and either end of the boundary can be mistyped
        // independently. This test is deliberately separate from the pinned strings above:
        // it still fails if someone updates every expected string to match a regression.
        let mut scaled = fixture_plan(3);
        fit_to(&mut scaled, 1280, 720);
        let mut silent = fixture_plan(3);
        silent.audio = None;

        for plan in [fixture_plan(3), scaled, silent] {
            for shape in [Inputs::PerPiece, Inputs::PerSource] {
                let graph = build_filter_graph(&plan, shape);
                assert!(!graph.contains("[0:v]"), "short video specifier in {graph}");
                assert!(!graph.contains("[0:a]"), "short audio specifier in {graph}");
                assert!(
                    !graph.contains("trim=start="),
                    "truncating start in {graph}"
                );
                assert!(
                    !graph.contains("atrim=start="),
                    "truncating astart in {graph}"
                );
                assert!(!graph.contains(":end="), "truncating end in {graph}");
                // The same guard for the rate pin. A chain that cuts audio without it reads
                // its boundary ticks in the output's rate after a seek (measurement 17), and
                // no later stage of the export reports that.
                assert!(
                    plan.audio.is_none() || graph.contains("aformat=r=44100,"),
                    "unpinned audio input link in {graph}"
                );
            }
        }
    }

    /// Each graph with real video of the fixture plans, with its plan: the graph of one process and
    /// the graph of the encoder of ADR 043, for one to three pieces, with a fit step, without
    /// audio, and with generated silence, in both shapes.
    fn every_graph_with_video() -> Vec<(ExportPlan, String)> {
        let mut scaled = fixture_plan(3);
        fit_to(&mut scaled, 1280, 720);
        let mut mute = fixture_plan(3);
        mute.audio = None;
        for segment in &mut mute.segments {
            segment.audio_in_tick = None;
            segment.audio_out_tick = None;
        }
        let mut silent = fixture_plan(2);
        silent.sources[0]
            .audio
            .as_mut()
            .expect("fixture stream")
            .silence_layout = Some("stereo".to_owned());

        let mut graphs = Vec::new();
        for plan in [
            fixture_plan(1),
            fixture_plan(2),
            fixture_plan(3),
            scaled,
            mute,
            silent,
        ] {
            for shape in [Inputs::PerPiece, Inputs::PerSource] {
                graphs.push((plan.clone(), build_filter_graph(&plan, shape)));
                if plan.separate_audio_process() {
                    graphs.push((plan.clone(), build_video_graph(&plan, shape)));
                }
            }
        }
        graphs
    }

    #[test]
    fn the_format_chain_the_concat_and_the_cuts_open_every_graph_with_video() {
        // The order that `video_output_format` explains, swept rather than pinned. With the
        // `concat` at the end of the text, or with each cut at the end of the chain of its segment,
        // ffmpeg 9.1 converted a source of another matrix or range behind `fps`, where each repeated
        // picture becomes a picture of its own (ADR 096, ADR 100). ffmpeg negotiates these two since
        // version 7.0. Like the guard above, this still fails if every pinned string is updated to
        // match a regression.
        for (plan, graph) in every_graph_with_video() {
            let chains: Vec<&str> = graph.split(';').collect();
            // The graph option of the scaler flags stands in front, as the graph syntax requires;
            // it is no chain.
            assert_eq!(
                chains[0], "sws_flags=lanczos+accurate_rnd+full_chroma_int",
                "{graph}"
            );
            assert_eq!(chains[1], "[vc]format=yuv420p[v]", "{graph}");
            let count = plan.segments.len();
            assert!(chains[2].starts_with("[v0]"), "{graph}");
            assert!(
                chains[2].contains(&format!("concat=n={count}:v=1:")),
                "{graph}"
            );
            for (index, segment) in plan.segments.iter().enumerate() {
                let frames = segment.frames.unwrap();
                assert_eq!(
                    chains[3 + index],
                    format!(
                        "[f{index}]select='eq(pts,0)+gte(prev_selected_n,0)',\
                         trim=end_frame={frames}[v{index}]"
                    ),
                    "{graph}"
                );
                // No other filter reads or writes the link behind `fps`.
                assert_eq!(graph.matches(&format!("[f{index}]")).count(), 2, "{graph}");
            }
            // `[vc]` joins exactly two filters: `concat` writes it, the format reads it.
            assert!(chains[2].contains("[vc]"), "{graph}");
            assert_eq!(graph.matches("[vc]").count(), 2, "{graph}");
            assert_eq!(graph.matches("[v]").count(), 1, "{graph}");
            assert_eq!(graph.matches("concat=").count(), 1, "{graph}");
        }
    }

    #[test]
    fn every_video_chain_names_the_pixel_format_right_in_front_of_fps() {
        // The filter pins the pixel format in front of `fps`. A converter behind `fps` converts
        // each picture that `fps` repeats through a gap of the video, and all of them wait in the
        // graph (ADR 096). The filter follows the fit step, so the `scale` of that step converts to
        // the format itself, and `setpts` in a chain with no fit step.
        for (plan, graph) in every_graph_with_video() {
            let fitted = plan.sources[0].fit.is_some();
            let chains: Vec<&str> = graph
                .split(';')
                .filter(|chain| chain.contains("]trim=start_pts="))
                .collect();
            assert_eq!(chains.len(), plan.segments.len(), "{graph}");
            for (index, (chain, segment)) in chains.iter().zip(&plan.segments).enumerate() {
                let in_front = if fitted {
                    "pad=1280:720:0:0".to_owned()
                } else {
                    format!("setpts=PTS-{}", segment.in_pts.value())
                };
                let tail = format!(",{in_front},format=yuv420p,fps=25/1[f{index}]");
                assert!(chain.ends_with(&tail), "{chain}");
                assert_eq!(chain.matches("format=").count(), 1, "{chain}");
            }
        }
    }

    #[test]
    fn a_video_chain_moves_a_negative_in_point_to_zero() {
        // ADR 002 permits a negative timestamp, and `setpts=PTS--1280` is not the text of a move.
        let mut plan = fixture_plan(1);
        plan.segments[0].in_pts = Pts::new(-1_280);
        plan.segments[0].out_pts = Pts::new(1_792);
        let graph = build_video_graph(&plan, Inputs::PerPiece);
        assert!(
            graph.contains("[0:1]trim=start_pts=-4480:end_pts=1792,setpts=PTS+1280,format="),
            "{graph}"
        );
    }

    #[test]
    fn only_a_segment_that_needs_it_rounds_the_end_of_its_video_up() {
        // The option hides a read that lost the last picture of a longer segment (ADR 100).
        let mut plan = fixture_plan(2);
        assert!(!build_video_graph(&plan, Inputs::PerPiece).contains("eof_action"));
        plan.segments[0].frames = Some(1);
        plan.segments[0].rounds_end_up = true;
        plan.segments[1].frames = Some(0);
        let graph = build_video_graph(&plan, Inputs::PerPiece);
        assert_eq!(graph.matches("eof_action").count(), 1, "{graph}");
        assert!(graph.contains(",fps=25/1:eof_action=pass[f0]"), "{graph}");
    }

    #[test]
    fn a_segment_has_one_frame_count_in_the_encoder_and_in_the_audio_process() {
        // The audio process pads the audio of a segment to a stand-in video, and the encoder cuts
        // the real video. Another count there moves the audio of every later segment (ADR 100).
        let mut plan = fixture_plan(3);
        for (segment, frames) in plan.segments.iter_mut().zip([7, 1, 250]) {
            segment.frames = Some(frames);
        }
        for shape in [Inputs::PerPiece, Inputs::PerSource] {
            let video = build_video_graph(&plan, shape);
            let audio = build_audio_graph(&plan, shape);
            for (index, frames) in [7, 1, 250].into_iter().enumerate() {
                let cut = format!(",trim=end_frame={frames}[");
                assert!(video.contains(&format!("{cut}v{index}]")), "{video}");
                assert!(audio.contains(&format!("{cut}pv{index}]")), "{audio}");
            }
        }
    }

    #[test]
    fn the_format_behind_concat_renders_the_pixel_format_it_is_given() {
        assert_eq!(video_output_format("yuv420p"), "[vc]format=yuv420p[v]");
        assert_eq!(video_output_format("p010le"), "[vc]format=p010le[v]");
        assert_eq!(
            video_output_format("yuv420p10le"),
            "[vc]format=yuv420p10le[v]"
        );
    }

    #[test]
    fn the_planned_pixel_format_reaches_the_first_chain_and_each_video_chain() {
        // The preset value replaces the constant of ADR 014's template, in both shapes and with or
        // without `scale`.
        for format in ["p010le", "yuv420p10le", "nv12"] {
            let mut scaled = fixture_plan(3);
            fit_to(&mut scaled, 1280, 720);
            for mut plan in [fixture_plan(1), fixture_plan(3), scaled] {
                video_mut(&mut plan).pixel_format = format.to_owned();
                for shape in [Inputs::PerPiece, Inputs::PerSource] {
                    let graph = build_filter_graph(&plan, shape);
                    let first = format!("[vc]format={format}[v]");
                    assert_eq!(graph.split(';').nth(1), Some(first.as_str()), "{graph}");
                    assert_eq!(
                        graph.matches(&format!(",format={format},fps=")).count(),
                        plan.segments.len(),
                        "{graph}"
                    );

                    // Nothing else in the graph moves: the graph of the default format, with
                    // the name replaced, is the same string.
                    let mut default = plan.clone();
                    video_mut(&mut default).pixel_format = "yuv420p".to_owned();
                    let default = build_filter_graph(&default, shape);
                    assert_eq!(
                        default.replace("format=yuv420p", &format!("format={format}")),
                        graph
                    );
                }
            }
        }
    }

    #[test]
    fn every_audio_chain_starts_at_its_in_point_and_fills_the_gap_in_both_shapes() {
        // The rule `audio_chain` holds, swept rather than pinned, so this still fails if every
        // pinned string is updated to match a regression. `asetpts=PTS-STARTPTS` subtracts the
        // first sample that `atrim` passes, and that sample lies after the In point when the
        // source audio starts late or has a gap there (measurement M7). The reset must name the
        // In tick, and the fill must follow it, in front of the closing `aformat`. The video
        // chains name the In point too: their `trim` also passes pictures in front of it, and no
        // picture has to start there (ADR 100).
        for count in 1..=3 {
            for plan in [
                fixture_plan(count),
                plan_with_output(count, 44_100, AudioChannels::Source),
            ] {
                let audio = plan.audio.as_ref().expect("fixture audio");
                let fill = audio_gap_fill(plan.sources[0].audio.as_ref().expect("fixture stream"));
                let closing = audio_output_format(audio);
                for shape in [Inputs::PerPiece, Inputs::PerSource] {
                    let graph = build_filter_graph(&plan, shape);
                    let audio_chains: Vec<&str> = graph
                        .split(';')
                        .filter(|chain| chain.contains("atrim="))
                        .collect();
                    assert_eq!(audio_chains.len(), count, "{graph}");
                    for (index, (chain, segment)) in
                        audio_chains.iter().zip(&plan.segments).enumerate()
                    {
                        let in_tick = segment.audio_in_tick.expect("fixture ticks");
                        let out_tick = segment.audio_out_tick.expect("fixture ticks");
                        // The last chain also ends at the segment's length; see
                        // `the_chains_that_concat_does_not_pad_end_at_the_planned_length`.
                        let pad = if index + 1 == count {
                            format!(",{}", audio_end_pad(in_tick, out_tick))
                        } else {
                            String::new()
                        };
                        let tail =
                            format!(",asetpts=PTS-{in_tick},{fill}{pad},{closing}[a{index}]");
                        assert!(chain.ends_with(&tail), "{chain}");
                        assert!(!chain.contains("STARTPTS"), "{chain}");
                    }
                    assert_eq!(graph.matches(&fill).count(), count, "{graph}");
                    assert_eq!(graph.matches("aresample=").count(), count, "{graph}");
                    let video_chains: Vec<&str> = graph
                        .split(';')
                        .filter(|chain| chain.contains("]trim="))
                        .collect();
                    assert_eq!(video_chains.len(), count, "{graph}");
                    for (chain, segment) in video_chains.iter().zip(&plan.segments) {
                        let reset = format!(",setpts=PTS-{},format=", segment.in_pts.value());
                        assert!(chain.contains(&reset), "{chain}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_gap_fill_writes_the_source_rate_and_leaves_the_resampling_to_ffmpeg() {
        // The fixture resamples 44100 Hz to 48000 Hz. A fill at the output rate, or at no rate,
        // would take the resampling over from the converter ffmpeg inserts in front of the
        // closing `aformat`, and M7 found a downmix with a resample in one conversion a few
        // float steps away from the samples of the earlier graph. See `audio_gap_fill`.
        for shape in [Inputs::PerPiece, Inputs::PerSource] {
            let graph = build_filter_graph(&fixture_plan(3), shape);
            assert_eq!(
                graph.matches("aresample=44100:first_pts=0,").count(),
                3,
                "{graph}"
            );
            assert!(!graph.contains("aresample=48000"), "{graph}");
            assert!(!graph.contains("aresample=first_pts"), "{graph}");
        }
    }

    #[test]
    fn a_negative_in_tick_resets_by_adding_its_magnitude() {
        // ADR 002 permits a source to start at a negative PTS, so an In tick can be negative;
        // `plan.rs` pins the sign of the tick itself. The reset then adds the magnitude.
        assert_eq!(audio_timestamp_reset(0), "asetpts=PTS-0");
        assert_eq!(audio_timestamp_reset(511_560), "asetpts=PTS-511560");
        assert_eq!(audio_timestamp_reset(-6), "asetpts=PTS+6");
        assert_eq!(
            audio_timestamp_reset(i64::MIN),
            "asetpts=PTS+9223372036854775808"
        );

        let mut plan = fixture_plan(1);
        plan.segments[0].audio_in_tick = Some(-6);
        plan.segments[0].audio_out_tick = Some(4);
        for shape in [Inputs::PerPiece, Inputs::PerSource] {
            let graph = build_filter_graph(&plan, shape);
            assert!(
                graph.contains("atrim=start_pts=-6:end_pts=4,asetpts=PTS+6,aresample=44100:"),
                "{graph}"
            );
        }
    }

    #[test]
    fn no_graph_spells_an_aformat_option_by_its_long_name() {
        // The short names pay for the gap fill in every chain; `audio_output_format` has the
        // arithmetic, and `arguments.rs` measures the budget at the segment cap. A long name back
        // in a chain costs its bytes once for each segment.
        for channels in [
            AudioChannels::Source,
            AudioChannels::Stereo,
            AudioChannels::Mono,
        ] {
            for count in 1..=3 {
                let plan = plan_with_output(count, 48_000, channels);
                for shape in [Inputs::PerPiece, Inputs::PerSource] {
                    let graph = build_filter_graph(&plan, shape);
                    for long in ["sample_fmts=", "sample_rates=", "channel_layouts="] {
                        assert!(!graph.contains(long), "{long} in {graph}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_graph_is_one_line_with_no_trailing_separator() {
        for count in 1..=3 {
            for shape in [Inputs::PerPiece, Inputs::PerSource] {
                let graph = build_filter_graph(&fixture_plan(count), shape);
                assert!(!graph.contains('\n'), "newline in {graph}");
                assert!(!graph.ends_with(';'), "trailing separator in {graph}");
                assert!(!graph.contains(";;"), "empty chain in {graph}");
            }
        }
    }

    // -- The end pad ------------------------------------------------------------------------

    #[test]
    fn the_chains_that_concat_does_not_pad_end_at_the_planned_length() {
        // `concat` pads the audio of a segment to its video only when another segment follows,
        // so a graph with video pads its last chain, and a graph without video pads every chain
        // (measurement 23). A chain that pads nothing else stays as it was, byte for byte, which
        // is what keeps a source whose audio covers the segments unchanged.
        for count in 1..=3 {
            for with_video in [true, false] {
                let mut plan = fixture_plan(count);
                if !with_video {
                    plan.video = None;
                }
                let audio = plan.audio.clone().expect("fixture audio");
                for shape in [Inputs::PerPiece, Inputs::PerSource] {
                    let graph = build_filter_graph(&plan, shape);
                    let audio_chains: Vec<&str> = graph
                        .split(';')
                        .filter(|chain| chain.contains("atrim="))
                        .collect();
                    assert_eq!(audio_chains.len(), count, "{graph}");
                    for (index, (chain, segment)) in
                        audio_chains.iter().zip(&plan.segments).enumerate()
                    {
                        let in_tick = segment.audio_in_tick.expect("fixture ticks");
                        let out_tick = segment.audio_out_tick.expect("fixture ticks");
                        let fill =
                            audio_gap_fill(plan.sources[0].audio.as_ref().expect("fixture stream"));
                        let closing = audio_output_format(&audio);
                        let padded = !with_video || index + 1 == count;
                        let tail = if padded {
                            format!(
                                ",{fill},apad=whole_len={},asetpts=N,{closing}[a{index}]",
                                out_tick - in_tick
                            )
                        } else {
                            format!(",{fill},{closing}[a{index}]")
                        };
                        assert!(chain.ends_with(&tail), "{shape:?} {chain}");
                    }
                    let pads = if with_video { 1 } else { count };
                    assert_eq!(graph.matches("apad=").count(), pads, "{graph}");
                    assert_eq!(graph.matches(",asetpts=N,").count(), pads, "{graph}");
                }
            }
        }
    }

    #[test]
    fn the_pad_length_is_the_planned_tick_length_of_the_segment() {
        // The length is the difference of the two ticks `atrim` cuts at, in samples of the
        // source rate, so it never adds a sample to a chain whose audio covers the segment. A
        // negative In tick, which ADR 002 permits, still gives the length and not a position.
        assert_eq!(
            audio_end_pad(511_560, 522_144),
            "apad=whole_len=10584,asetpts=N"
        );
        assert_eq!(audio_end_pad(-6, 4), "apad=whole_len=10,asetpts=N");
        assert_eq!(audio_end_pad(0, 0), "apad=whole_len=0,asetpts=N");

        let mut plan = fixture_plan(1);
        plan.segments[0].audio_in_tick = Some(-6);
        plan.segments[0].audio_out_tick = Some(4);
        for shape in [Inputs::PerPiece, Inputs::PerSource] {
            let graph = build_filter_graph(&plan, shape);
            assert!(
                graph.contains(
                    "asetpts=PTS+6,aresample=44100:first_pts=0,apad=whole_len=10,asetpts=N,aformat="
                ),
                "{graph}"
            );
        }
    }

    #[test]
    fn the_pad_follows_the_gap_fill_at_the_source_rate_and_never_the_closing_format() {
        // `whole_len` counts samples of the link `apad` reads. Behind the gap fill that link runs
        // at the source rate, the unit of the ticks; behind the closing `aformat` it would run at
        // the output rate, 48000 Hz on this 44100 Hz fixture, and the length would be wrong by
        // the ratio of the two rates.
        let plan = fixture_plan(2);
        for shape in [Inputs::PerPiece, Inputs::PerSource] {
            let graph = build_filter_graph(&plan, shape);
            assert!(
                graph.contains("aresample=44100:first_pts=0,apad=whole_len=21168,asetpts=N,"),
                "{graph}"
            );
            assert!(!graph.contains("cl=stereo,apad"), "{graph}");
        }
    }

    // -- several sources (ADR 053) ----------------------------------------------------------

    /// A plan of three pieces of two sources, at 60 fps on a canvas of 1920x1080:
    ///
    /// - Source 0 is landscape 1920x1080 with an audio stream at index 1 of 48000 Hz, and
    ///   needs no fit. Pieces 0 and 2 cut 1 s of it each.
    /// - Source 1 is a portrait video with no audio stream, pillarboxed to 608x1080 at x = 656.
    ///   Piece 1 cuts 1 s of it, and its silence counts at the output rate of 44100 Hz.
    fn two_source_plan() -> ExportPlan {
        let piece = |source: usize, in_pts: i64, ticks: (i64, i64), seek: Option<Rational>| {
            PlannedSegment {
                source,
                in_pts: Pts::new(in_pts),
                out_pts: Pts::new(in_pts + 90_000),
                seek_seconds: seek,
                audio_in_tick: Some(ticks.0),
                audio_out_tick: Some(ticks.1),
                frames: Some(60),
                rounds_end_up: false,
                keeps_graph: false,
                audio_cuts: vec![],
            }
        };
        ExportPlan {
            sources: vec![
                PlannedSource {
                    path: PathBuf::from("/media/landscape.mp4"),
                    video_stream_index: 0,
                    video_lead_ticks: 22_500,
                    fit: None,
                    audio: Some(fixture_stream(1, 48_000)),
                    flv_input: None,
                },
                PlannedSource {
                    path: PathBuf::from("/media/portrait.mov"),
                    video_stream_index: 1,
                    video_lead_ticks: 22_500,
                    fit: Some(SourceFit::Whole(VideoFit {
                        width: 608,
                        height: 1080,
                        x: 656,
                        y: 0,
                    })),
                    audio: None,
                    flv_input: None,
                },
            ],
            video: Some(PlannedVideo {
                timing: OutputTiming::ConstantFrameRate(Rational::new(60, 1).unwrap()),
                canvas: Some(Resolution { w: 1920, h: 1080 }),
                encoder: "libx264".to_owned(),
                quality: Quality {
                    kind: QualityKind::Crf,
                    value: 20,
                },
                pixel_format: "yuv420p".to_owned(),
                options: vec![],
                expected_frames: Some(180),
            }),
            audio: Some(PlannedAudio {
                output_sample_rate: 44_100,
                ..fixture_audio()
            }),
            segments: vec![
                piece(0, 900_000, (480_000, 528_000), Rational::new(5, 1)),
                piece(1, 0, (0, 44_100), None),
                piece(0, 0, (0, 48_000), None),
            ],
            container: Container::Mp4,
            total_duration: Rational::new(3, 1).unwrap(),
            copied_audio: None,
            audio_copy_refusal: None,
            kept_silence_waits: false,
        }
    }

    #[test]
    fn the_encoder_of_two_sources_fits_each_piece_before_fps_and_stands_in_for_its_audio() {
        let plan = two_source_plan();
        assert!(plan.separate_audio_process());
        assert_eq!(
            build_video_graph(&plan, Inputs::PerPiece),
            concat!(
                "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
                "[v0][pa0][v1][pa1][v2][pa2]concat=n=3:v=1:a=1[vc][pa];",
                "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=60[v0];",
                "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=60[v1];",
                "[f2]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=60[v2];",
                "[0:0]trim=start_pts=877500:end_pts=990000,setpts=PTS-900000,",
                "format=yuv420p,fps=60/1[f0];",
                "anullsrc=r=48000:cl=mono,atrim=end_sample=48000,aformat=f=fltp:r=44100[pa0];",
                "[1:1]trim=start_pts=-22500:end_pts=90000,setpts=PTS-0,",
                "scale=608:1080:flags=lanczos+accurate_rnd+full_chroma_int,setsar=1,",
                "pad=1920:1080:656:0,format=yuv420p,fps=60/1[f1];",
                "anullsrc=r=44100:cl=mono,atrim=end_sample=44100,aformat=f=fltp:r=44100[pa1];",
                "[2:0]trim=start_pts=-22500:end_pts=90000,setpts=PTS-0,",
                "format=yuv420p,fps=60/1[f2];",
                "anullsrc=r=48000:cl=mono,atrim=end_sample=48000,aformat=f=fltp:r=44100[pa2];",
                "[pa]anullsink",
            )
        );
        // One input for each source, in the order of its first piece. The input of two pieces is
        // split into them; the input of one piece feeds it directly (ADR 055).
        assert_eq!(
            build_video_graph(&plan, Inputs::PerSource),
            concat!(
                "sws_flags=lanczos+accurate_rnd+full_chroma_int;[vc]format=yuv420p[v];",
                "[v0][pa0][v1][pa1][v2][pa2]concat=n=3:v=1:a=1[vc][pa];",
                "[f0]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=60[v0];",
                "[f1]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=60[v1];",
                "[f2]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=60[v2];",
                "[0:0]split=2[sv0][sv2];",
                "[sv0]trim=start_pts=877500:end_pts=990000,setpts=PTS-900000,",
                "format=yuv420p,fps=60/1[f0];",
                "anullsrc=r=48000:cl=mono,atrim=end_sample=48000,aformat=f=fltp:r=44100[pa0];",
                "[1:1]trim=start_pts=-22500:end_pts=90000,setpts=PTS-0,",
                "scale=608:1080:flags=lanczos+accurate_rnd+full_chroma_int,setsar=1,",
                "pad=1920:1080:656:0,format=yuv420p,fps=60/1[f1];",
                "anullsrc=r=44100:cl=mono,atrim=end_sample=44100,aformat=f=fltp:r=44100[pa1];",
                "[sv2]trim=start_pts=-22500:end_pts=90000,setpts=PTS-0,",
                "format=yuv420p,fps=60/1[f2];",
                "anullsrc=r=48000:cl=mono,atrim=end_sample=48000,aformat=f=fltp:r=44100[pa2];",
                "[pa]anullsink",
            )
        );
    }

    #[test]
    fn the_audio_process_of_two_sources_reads_only_the_pieces_with_a_stream() {
        // The piece of the source without audio gets the silence of its length at the output
        // rate and layout, and opens no input, so the second input of the command is the input of
        // piece 2 (ADR 053).
        let plan = two_source_plan();
        let read = |index: usize, input: &str, ticks: (i64, i64)| {
            let (in_tick, out_tick) = ticks;
            let length = out_tick - in_tick;
            format!(
                "{input}atrim=start_pts={in_tick}:end_pts={out_tick},asetpts=PTS-{in_tick},\
                 aresample=48000:first_pts=0,apad=whole_len={length},atrim=end_sample={length},\
                 asetpts=N,aformat=f=fltp:r=44100:cl=stereo[a{index}]"
            )
        };
        let stand_in = |index: usize| format!("color=s=2x2:r=60/1,trim=end_frame=60[pv{index}]");
        let silence = concat!(
            "anullsrc=r=44100:cl=stereo,atrim=end_sample=44100,",
            "aformat=f=fltp:r=44100:cl=stereo[a1]"
        );
        let tail = "[pv0][a0][pv1][a1][pv2][a2]concat=n=3:v=1:a=1[pv][a]";
        assert_eq!(
            build_audio_graph(&plan, Inputs::PerPiece),
            [
                stand_in(0),
                read(0, "[0:1]aformat=r=48000,", (480_000, 528_000)),
                stand_in(1),
                silence.to_owned(),
                stand_in(2),
                read(2, "[1:1]aformat=r=48000,", (0, 48_000)),
                tail.to_owned(),
            ]
            .join(";")
        );
        assert_eq!(
            build_audio_graph(&plan, Inputs::PerSource),
            [
                "[0:1]aformat=r=48000,asplit=2[sa0][sa2]".to_owned(),
                stand_in(0),
                read(0, "[sa0]", (480_000, 528_000)),
                stand_in(1),
                silence.to_owned(),
                stand_in(2),
                read(2, "[sa2]", (0, 48_000)),
                tail.to_owned(),
            ]
            .join(";")
        );
        // The graph of the audio process scales nothing, so it carries no scaler flags.
        assert!(!build_audio_graph(&plan, Inputs::PerPiece).contains("sws_flags"));
    }

    #[test]
    fn an_export_without_video_of_two_sources_opens_only_the_inputs_it_reads() {
        let mut plan = two_source_plan();
        plan.video = None;
        let layout = input_layout(&plan, Inputs::PerPiece, false);
        assert_eq!(layout.piece_input, vec![Some(0), None, Some(1)]);
        let graph = build_filter_graph(&plan, Inputs::PerPiece);
        assert!(
            graph.contains("[0:1]aformat=r=48000,atrim=start_pts=480000"),
            "{graph}"
        );
        assert!(
            graph.contains("[1:1]aformat=r=48000,atrim=start_pts=0"),
            "{graph}"
        );
        assert!(
            graph.contains(
                "anullsrc=r=44100:cl=stereo,atrim=end_sample=44100,aformat=f=fltp:r=44100:\
                 cl=stereo[a1]"
            ),
            "{graph}"
        );
        assert!(!graph.contains("sws_flags"), "{graph}");
        assert!(
            graph.ends_with("[a0][a1][a2]concat=n=3:v=0:a=1[a]"),
            "{graph}"
        );
        let graph = build_filter_graph(&plan, Inputs::PerSource);
        assert!(
            graph.starts_with("[0:1]aformat=r=48000,asplit=2[sa0][sa2];"),
            "{graph}"
        );
    }

    #[test]
    fn the_input_layout_gives_each_source_one_input_in_the_order_of_its_first_piece() {
        let mut plan = two_source_plan();
        plan.segments.swap(0, 1);
        let layout = input_layout(&plan, Inputs::PerSource, true);
        assert_eq!(
            layout.inputs,
            vec![
                GraphInput {
                    assigned: 0,
                    source: 1,
                    pieces: vec![0],
                },
                GraphInput {
                    assigned: 1,
                    source: 0,
                    pieces: vec![1, 2],
                },
            ]
        );
        assert_eq!(layout.piece_input, vec![Some(0), Some(1), Some(1)]);
        let layout = input_layout(&plan, Inputs::PerPiece, true);
        assert_eq!(layout.piece_input, vec![Some(0), Some(1), Some(2)]);
        assert_eq!(layout.inputs[2].source, 0);
    }

    #[test]
    fn a_layout_that_the_sources_do_not_share_is_named_in_every_closing_format() {
        // With the preset value `source` and different layouts, the plan names the widest one,
        // and every chain, the silence included, ends in it, so `concat` does not choose one.
        let mut plan = two_source_plan();
        plan.video = None;
        plan.audio = Some(PlannedAudio {
            output_channels: AudioChannels::Source,
            output_layout: Some("5.1(side)".to_owned()),
            absent_layout: "5.1(side)".to_owned(),
            ..fixture_audio()
        });
        let graph = build_filter_graph(&plan, Inputs::PerPiece);
        assert_eq!(graph.matches(":cl=5.1(side)[a").count(), 3, "{graph}");
        assert!(graph.contains("anullsrc=r=48000:cl=5.1(side),"), "{graph}");
        // One shared layout names none, as for one source.
        plan.audio = Some(PlannedAudio {
            output_channels: AudioChannels::Source,
            output_layout: None,
            absent_layout: "stereo".to_owned(),
            ..fixture_audio()
        });
        let graph = build_filter_graph(&plan, Inputs::PerPiece);
        assert!(!graph.contains(",aformat=f=fltp:r=48000:cl="), "{graph}");
        assert!(graph.contains("anullsrc=r=48000:cl=stereo,"), "{graph}");
    }

    // -- The gain of ADR 054: one `volume` behind `concat`. --

    /// `plan` with the gain `tenths_db` on its audio part.
    fn with_gain(mut plan: ExportPlan, tenths_db: i32) -> ExportPlan {
        plan.audio
            .as_mut()
            .expect("the plan has audio")
            .gain_tenths_db = tenths_db;
        plan
    }

    #[test]
    fn the_decibel_text_of_a_gain_is_exact_with_one_decimal_place() {
        for (tenths_db, text) in [
            (-200, "-20.0"),
            (-15, "-1.5"),
            (-10, "-1.0"),
            (-1, "-0.1"),
            (0, "0.0"),
            (5, "0.5"),
            (200, "20.0"),
        ] {
            assert_eq!(decibel_text(tenths_db), text, "{tenths_db}");
        }
        assert_eq!(volume_filter(-10), "volume=-1.0dB");
        assert_eq!(volume_filter(5), "volume=0.5dB");
    }

    #[test]
    fn the_audio_process_applies_the_gain_once_behind_concat_in_both_shapes() {
        for shape in [Inputs::PerPiece, Inputs::PerSource] {
            let plain = build_audio_graph(&fixture_plan(2), shape);
            let gained = build_audio_graph(&with_gain(fixture_plan(2), -10), shape);
            let tail = "concat=n=2:v=1:a=1[pv][a]";
            assert!(plain.ends_with(tail), "{plain}");
            assert_eq!(
                gained,
                format!(
                    "{}concat=n=2:v=1:a=1[pv][ac];[ac]volume=-1.0dB[a]",
                    plain.strip_suffix(tail).unwrap()
                ),
                "{shape:?}"
            );
            assert_eq!(gained.matches("volume=").count(), 1);
        }
    }

    #[test]
    fn an_export_without_video_applies_the_gain_once_behind_concat_in_both_shapes() {
        let plan = planned(ExportStreams::AudioOnly, true).unwrap();
        for shape in [Inputs::PerPiece, Inputs::PerSource] {
            let plain = build_filter_graph(&plan, shape);
            let gained = build_filter_graph(&with_gain(plan.clone(), 5), shape);
            let tail = "concat=n=2:v=0:a=1[a]";
            assert!(plain.ends_with(tail), "{plain}");
            assert_eq!(
                gained,
                format!(
                    "{}concat=n=2:v=0:a=1[ac];[ac]volume=0.5dB[a]",
                    plain.strip_suffix(tail).unwrap()
                ),
                "{shape:?}"
            );
        }
    }

    #[test]
    fn a_plan_whose_other_pieces_generate_silence_applies_the_gain_once() {
        // A piece of the source without audio generates its silence, and the other pieces read
        // the stream of the first source. The plan reads a stream, so it gets one gain, behind the
        // `concat` that joins the silence and the stream.
        let plan = with_gain(two_source_plan(), -10);
        assert!(plan.reads_audio_stream());
        assert!(!plan.piece_reads_audio(1));
        let mut without_video = plan.clone();
        without_video.video = None;
        for shape in [Inputs::PerPiece, Inputs::PerSource] {
            for graph in [
                build_audio_graph(&plan, shape),
                build_filter_graph(&without_video, shape),
            ] {
                assert_eq!(graph.matches("volume=").count(), 1, "{graph}");
                assert!(graph.ends_with("[ac];[ac]volume=-1.0dB[a]"), "{graph}");
                assert!(graph.contains("anullsrc="), "{graph}");
            }
        }
    }

    #[test]
    fn a_gain_of_zero_leaves_every_graph_as_it_was() {
        // The fixtures carry no gain, so every pinned graph above is also the graph of a gain of
        // 0. This states the rule for each builder.
        let plan = fixture_plan(2);
        assert_eq!(plan.audio.as_ref().unwrap().gain_tenths_db, 0);
        for shape in [Inputs::PerPiece, Inputs::PerSource] {
            for graph in [
                build_audio_graph(&plan, shape),
                build_video_graph(&plan, shape),
                build_filter_graph(&plan_with_silence(2, "stereo"), shape),
            ] {
                assert!(!graph.contains("volume"), "{graph}");
                assert!(!graph.contains("[ac]"), "{graph}");
            }
        }
    }

    #[test]
    fn the_encoder_of_a_separate_audio_process_and_a_silent_plan_apply_no_gain() {
        // The encoder discards the audio of its graph and maps the pipe of the audio process, so
        // its graph does not change. Silence has no level to change, and a plan of silence only
        // keeps the longest command of the encoder as it was (ADR 014).
        for shape in [Inputs::PerPiece, Inputs::PerSource] {
            assert_eq!(
                build_video_graph(&with_gain(fixture_plan(2), -200), shape),
                build_video_graph(&fixture_plan(2), shape)
            );
            let silent = plan_with_silence(2, "stereo");
            assert!(!silent.reads_audio_stream());
            assert_eq!(
                build_filter_graph(&with_gain(silent.clone(), -200), shape),
                build_filter_graph(&silent, shape)
            );
        }
    }
}
