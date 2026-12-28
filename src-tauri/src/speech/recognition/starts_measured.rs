//! The rule of "The start of each piece" (ADR 085) against the audio that a real FFmpeg wrote.
//!
//! Each case of [`cases`] is an export with video and audio, or an export of audio sources
//! (ADR 109), with its pieces in the order of the export. A test piece reads the silent start of
//! its source. When the case has a marker, its last
//! piece is the marker: one second that reads the level after the silence. So the audio steps from
//! silence to the level where the marker starts, and step 4 below finds that start from the time
//! at which the audio crosses half of the level, with a correction of half a sample. The marker
//! takes the place of a piece, so its start is the start of the piece in that place.
//!
//! # How the values were measured
//!
//! [`measure_the_starts_with_a_real_ffmpeg`] measured the pinned values once, with FFmpeg 9.1 on
//! macOS (`/opt/homebrew/opt/ffmpeg-full/bin/ffmpeg` and its `ffprobe`), on 2026-12-21:
//!
//! 1. It wrote each source with FFmpeg: a MOV of 16x16 MPEG-4 video at the frame rate and the video
//!    time base of the source, and 16-bit PCM at the rate of the source that is 0 for
//!    [`SILENCE_SECONDS`] s and then [`LEVEL`] (in stereo, the two [`STEREO_LEVELS`]). A source
//!    lasts [`SOURCE_SECONDS`] s, but [`VIDEO_ONLY_LONG`] lasts 302 s. [`S48_GAP`] is a Matroska
//!    file, with a gap in its audio (ADR 096). Its case was measured on 2026-12-23. An audio source
//!    is a WAV with the same audio. The cases of the audio sources were measured on 2026-12-28.
//! 2. It probed each source with `ffprobe`, as the re-probe of an export does, and made the plan
//!    with [`build_plan`], with no output path and the gain 0 dB, as the preparation of the
//!    loudness measurement does, and with the streams [`ExportStreams::VideoAndAudio`], or
//!    [`ExportStreams::AudioOnly`] for the audio sources. It did not
//!    read the first audio packet or the gaps of the audio, as the export does before its plan:
//!    the plan had no gap to fill ([`AudioFrames::default`]), and the start of the audio came from
//!    `ffprobe`. The audio of each source starts at 0. Only the audio of [`S48_GAP`] has a gap, and
//!    its plan got that gap by hand.
//! 3. It built the graph and the command of the audio process of ADR 043 with the code of the
//!    export ([`build_audio_graph`], [`build_audio_arguments`]), as the loudness measurement does,
//!    and added the output option `-ar 16000` in front of `pipe:1`, as the job of a recognition
//!    does. An export of audio sources has one process, whose graph and command are those of the
//!    loudness measurement too ([`encoder_graph`], [`build_measurement_arguments_at`]). It ran
//!    FFmpeg in a directory that held the graph file, and read the WAV of its stdout.
//! 4. It made the mono samples with [`MonoMix`], and took as the start of the marker the time at
//!    which the samples cross half of the level, interpolated between the two samples around it,
//!    plus half a sample of the output rate of the plan: a step from one sample to the next at
//!    that rate crosses its half level half a sample before the sample of the step. When the first
//!    sample already reaches half of the level, the estimator cannot resolve the crossing, and
//!    gives 0. That does not show that no audio came before the marker: with one silent sample at
//!    48000 Hz before a marker of 0.5, FFmpeg 9.1 gave a first sample of 0.33833 at 16000 Hz.
//! 5. To measure the start of a piece `k` that is not the marker, it ran the export of the pieces
//!    before `k` and the marker. The plan of these pieces alone can cut other gaps than the plan of
//!    the whole case, and a cut can move the audio behind it by a sample. So each piece before `k`
//!    had its cuts from the plan of the whole case, and the marker had none.
//!
//! A pinned start is in samples at 16000 Hz, rounded to 0.001 sample, and a pinned length is the
//! count of the mono samples of the WAV of the whole case.
//!
//! The test [`the_rule_agrees_with_the_starts_that_ffmpeg_wrote`] runs in CI with no FFmpeg. It
//! makes the plan of each case from probes that this file writes by hand, checks the starts of
//! the rule against the pinned values within the tolerance of ADR 085 (the sum of the bounds of the
//! pieces before the piece, plus one sample at 16000 Hz), and checks condition 3 on the pinned
//! length. The ignored test checks that the plan from the real probes has the same timing as the
//! plan from the probes by hand, so the two tests read the same rule.

use super::frame_rate::stand_in_rate;
use super::mix::MonoMix;
use super::starts::{audio_length, ExportTiming, PieceStarts};
use super::SAMPLE_RATE;
use crate::commands::export::tests::{sample_preset, sample_probe};
use crate::ffmpeg::export::graph_file::{GraphFile, GraphFileOption, AUDIO_GRAPH_FILE};
use crate::ffmpeg::export::{
    assign_inputs, build_audio_arguments, build_audio_graph, build_measurement_arguments_at,
    build_plan, encoder_graph, inspect_path, ExportAudioMode, ExportPlan, ExportStreams, PathFacts,
    PathIdentity, PlanRequest, PlanSource, SegmentBoundary,
};
use crate::ffmpeg::{AudioFrames, AudioGap, AudioProbe, MediaProbe};
use crate::settings::{AudioChannels, AudioSampleRateSetting, FrameRateSetting, Preset};
use crate::time::{Pts, Rational};
use std::path::{Path, PathBuf};

/// The seconds of silence at the start of each source.
const SILENCE_SECONDS: i64 = 10;

/// The length of each source in seconds, but [`VIDEO_ONLY_LONG`].
const SOURCE_SECONDS: i64 = 12;

/// The level of the audio of a mono source after its silence. 16-bit PCM holds it exactly.
const LEVEL: f32 = 0.5;

/// The levels of the two channels of a stereo source after its silence. 16-bit PCM holds them
/// exactly, and their mean is 0.4375.
const STEREO_LEVELS: [f32; 2] = [0.625, 0.25];

/// A source of the cases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Source {
    /// The sample rate of its audio, or `None` for a source with no audio stream.
    rate: Option<u32>,
    /// The channels of its audio.
    channels: u32,
    /// The video time base is `1 / timescale`.
    timescale: i64,
    /// The frame rate of its video.
    fps: i64,
    /// Its length in seconds.
    seconds: i64,
    /// The start and the end of a gap in its audio, in seconds. A source with one is a Matroska
    /// file, because a MOV file writes PCM without a gap.
    gap: Option<(i64, i64)>,
    /// Whether it is an audio source (ADR 109): a WAV, whose time base is `1 / timescale` too.
    audio_only: bool,
}

impl Source {
    /// The name of its file.
    fn file_name(self) -> String {
        let end = match self.gap {
            Some((from, to)) => format!("-gap-{from}-{to}.mkv"),
            None if self.audio_only => ".wav".to_owned(),
            None => ".mov".to_owned(),
        };
        format!(
            "source-{}-{}-{}-{}-{}{end}",
            self.rate.unwrap_or(0),
            self.channels,
            self.timescale,
            self.fps,
            self.seconds
        )
    }

    /// The answer of the read of the gaps for this source: its gap, or no frame at all.
    fn audio_frames(self) -> AudioFrames {
        let Some((from, to)) = self.gap else {
            return AudioFrames::default();
        };
        AudioFrames {
            gaps: vec![AudioGap {
                from: Rational::new(from, 1),
                to: rate(to, 1),
            }],
            end: Rational::new(self.seconds, 1),
            ..AudioFrames::default()
        }
    }

    /// The mean of its channels after the silence.
    fn level(self) -> f32 {
        if self.channels == 2 {
            (STEREO_LEVELS[0] + STEREO_LEVELS[1]) / 2.0
        } else {
            LEVEL
        }
    }
}

const fn mono(rate: u32) -> Source {
    Source {
        rate: Some(rate),
        channels: 1,
        timescale: rate as i64,
        fps: 25,
        seconds: SOURCE_SECONDS,
        gap: None,
        audio_only: false,
    }
}

/// A mono source with no video.
const fn sound(rate: u32) -> Source {
    Source {
        fps: 0,
        audio_only: true,
        ..mono(rate)
    }
}

const S8: Source = mono(8_000);
const S44: Source = mono(44_100);
const S48: Source = mono(48_000);
const S96: Source = mono(96_000);
const S768: Source = mono(768_000);
const A8: Source = sound(8_000);
const A44: Source = sound(44_100);
const A48: Source = sound(48_000);
/// 8000 Hz with a video time base of 1/90000 at 24 frames per second.
const S8_90K: Source = Source {
    rate: Some(8_000),
    channels: 1,
    timescale: 90_000,
    fps: 24,
    seconds: SOURCE_SECONDS,
    gap: None,
    audio_only: false,
};
/// A source with no audio stream.
const VIDEO_ONLY: Source = Source {
    rate: None,
    channels: 0,
    timescale: 48_000,
    fps: 25,
    seconds: SOURCE_SECONDS,
    gap: None,
    audio_only: false,
};
/// A source with no audio stream that lasts 302 s.
const VIDEO_ONLY_LONG: Source = Source {
    rate: None,
    channels: 0,
    timescale: 48_000,
    fps: 25,
    seconds: 302,
    gap: None,
    audio_only: false,
};
/// A source with no audio stream and a video time base of 1/32000.
const VIDEO_ONLY_32K: Source = Source {
    rate: None,
    channels: 0,
    timescale: 32_000,
    fps: 25,
    seconds: SOURCE_SECONDS,
    gap: None,
    audio_only: false,
};
const S48_STEREO: Source = Source {
    rate: Some(48_000),
    channels: 2,
    timescale: 48_000,
    fps: 25,
    seconds: SOURCE_SECONDS,
    gap: None,
    audio_only: false,
};
const S44_STEREO: Source = Source {
    rate: Some(44_100),
    channels: 2,
    timescale: 44_100,
    fps: 25,
    seconds: SOURCE_SECONDS,
    gap: None,
    audio_only: false,
};

/// A source with no audio from 1 s to 9 s. Matroska counts in milliseconds.
const S48_GAP: Source = Source {
    rate: Some(48_000),
    channels: 1,
    timescale: 1_000,
    fps: 25,
    seconds: SOURCE_SECONDS,
    gap: Some((1, 9)),
    audio_only: false,
};

/// One piece of a case, in the video time base of its source.
#[derive(Debug, Clone, Copy)]
struct Piece {
    source: Source,
    in_pts: i64,
    out_pts: i64,
}

/// `length` ticks from `in_pts`.
fn piece(source: Source, in_pts: i64, length: i64) -> Piece {
    Piece {
        source,
        in_pts,
        out_pts: in_pts + length,
    }
}

/// `count` pieces of `length` ticks, from 1 s, `step` ticks apart.
fn pieces(source: Source, count: i64, length: i64, step: i64) -> Vec<Piece> {
    (0..count)
        .map(|index| piece(source, source.timescale + index * step, length))
        .collect()
}

/// The marker of `source`: the second from 10.5 s, which reads the level.
fn marker(source: Source) -> Piece {
    piece(
        source,
        source.timescale * (2 * SILENCE_SECONDS + 1) / 2,
        source.timescale,
    )
}

/// One case: its pieces, its preset, and the values that FFmpeg 9.1 gave.
struct Case {
    name: &'static str,
    /// The pieces in the order of the export. With a marker, the marker is the last.
    pieces: Vec<Piece>,
    marker: bool,
    preset: Preset,
    /// For each measured piece: its index `k` in `pieces`, 1 or more, and its start in samples at
    /// 16000 Hz.
    starts: Vec<(usize, f64)>,
    /// The mono samples of the WAV of the whole case.
    length: u64,
}

/// A preset with the frame rate `frame_rate`, the sample rate `sample_rate` (the rate of the
/// source for `None`), and the channels of the source.
fn preset(frame_rate: Rational, sample_rate: Option<u32>) -> Preset {
    let mut preset = sample_preset("starts");
    preset.frame_rate = FrameRateSetting::Rate(frame_rate);
    preset.audio_sample_rate = sample_rate.map_or(AudioSampleRateSetting::Source, |rate| {
        AudioSampleRateSetting::Fixed(rate)
    });
    preset.audio_channels = AudioChannels::Source;
    preset
}

fn rate(num: i64, den: i64) -> Rational {
    Rational::new(num, den).unwrap()
}

/// `pieces` and then the marker of `source`.
fn with_marker(mut pieces: Vec<Piece>, source: Source) -> Vec<Piece> {
    pieces.push(marker(source));
    pieces
}

/// The cases of ADR 085: the three rows of the first table of Facts, the last piece of 500 ms, the
/// four rows of the short pieces, and the list at the end of "The start of each piece". Then the
/// cases of ADR 109.
fn cases() -> Vec<Case> {
    let fps25 = || preset(rate(25, 1), Some(48_000));
    vec![
        // Facts: one piece of 500 ms (13 frames), the next at 520 ms.
        Case {
            name: "one piece of 500 ms with 13 frames",
            pieces: with_marker(vec![piece(S48, 48_000, 24_000)], S48),
            marker: true,
            preset: fps25(),
            starts: vec![(1, 8_319.947)],
            length: 24_320,
        },
        // Facts: the last piece of 500 ms with 13 frames ends at 500 ms, 8000 samples.
        Case {
            name: "a last piece of 500 ms with 13 frames",
            pieces: vec![piece(S48, 48_000, 24_000)],
            marker: false,
            preset: fps25(),
            starts: vec![],
            length: 8_000,
        },
        // Facts: one piece of 1/30 s (one frame), the next at 33.375 ms. This measurement gave
        // 33.337 ms, which is less than one sample at 16000 Hz from it.
        Case {
            name: "one piece of 1/30 s with one frame",
            pieces: with_marker(vec![piece(S48, 48_000, 1_600)], S48),
            marker: true,
            preset: fps25(),
            starts: vec![(1, 533.387)],
            length: 16_533,
        },
        // Facts: thirty pieces of 1/30 s (one frame each), the next at 1000 ms.
        Case {
            name: "thirty pieces of 1/30 s with one frame each",
            pieces: with_marker(pieces(S48, 30, 1_600, 3_200), S48),
            marker: true,
            preset: fps25(),
            starts: vec![
                (1, 533.387),
                (2, 1_066.667),
                (3, 1_599.947),
                (15, 7_999.947),
                (29, 15_466.667),
                (30, 15_999.947),
            ],
            length: 32_000,
        },
        // Facts: 30 short pieces of no video frame, then one piece of 1 s. FFmpeg wrote no audio
        // for the short pieces, so the piece after them starts at 0.
        Case {
            name: "30 pieces of 16 samples at 8000 Hz to 48000 Hz",
            pieces: with_marker(pieces(S8, 30, 16, 32), S48),
            marker: true,
            preset: fps25(),
            starts: vec![(1, 0.0), (15, 0.0), (30, 0.0)],
            length: 16_000,
        },
        Case {
            name: "30 pieces of 21 samples at 8000 Hz to 48000 Hz",
            pieces: with_marker(pieces(S8, 30, 21, 42), S48),
            marker: true,
            preset: fps25(),
            starts: vec![(1, 0.0), (15, 0.0), (30, 0.0)],
            length: 16_000,
        },
        Case {
            name: "30 pieces of 40 samples at 96000 Hz to 48000 Hz",
            pieces: with_marker(pieces(S96, 30, 40, 80), S48),
            marker: true,
            preset: fps25(),
            starts: vec![(1, 0.0), (15, 0.0), (30, 0.0)],
            length: 16_000,
        },
        Case {
            name: "30 pieces of 120 samples at 48000 Hz to 8000 Hz",
            pieces: with_marker(pieces(S48, 30, 120, 240), S8),
            marker: true,
            preset: preset(rate(25, 1), Some(8_000)),
            starts: vec![(1, 0.0), (15, 0.0), (30, 0.0)],
            length: 16_000,
        },
        // Pieces of two sample rates: 330 ms at 44100 Hz (8 frames, 320 ms), then 310 ms at
        // 48000 Hz (8 frames).
        Case {
            name: "pieces of two sample rates",
            pieces: with_marker(
                vec![piece(S44, 44_100, 14_553), piece(S48, 48_000, 14_880)],
                S48,
            ),
            marker: true,
            preset: fps25(),
            starts: vec![(1, 5_279.947), (2, 10_399.947)],
            length: 26_400,
        },
        // A piece of 250 ms of a source with no audio stream (6 frames, 240 ms).
        Case {
            name: "a piece of a source with no audio stream",
            pieces: with_marker(vec![piece(VIDEO_ONLY, 48_000, 12_000)], S48),
            marker: true,
            preset: fps25(),
            starts: vec![(1, 3_999.947)],
            length: 20_000,
        },
        // A piece of 50 ms: one output frame.
        Case {
            name: "a piece of one output frame",
            pieces: with_marker(vec![piece(S48, 48_000, 2_400)], S48),
            marker: true,
            preset: fps25(),
            starts: vec![(1, 799.947)],
            length: 16_800,
        },
        // A piece of 15 ms: no output frame.
        Case {
            name: "a piece of no output frame",
            pieces: with_marker(vec![piece(S48, 48_000, 720)], S48),
            marker: true,
            preset: fps25(),
            starts: vec![(1, 239.947)],
            length: 16_240,
        },
        // 30 joins: 30 pieces of 70 ms at 44100 Hz (2 frames, 80 ms each), then the marker.
        Case {
            name: "30 joins",
            pieces: with_marker(pieces(S44, 30, 3_087, 4_410), S48),
            marker: true,
            preset: fps25(),
            starts: vec![
                (1, 1_279.947),
                (2, 2_559.947),
                (3, 3_839.947),
                (15, 19_199.947),
                (29, 37_119.947),
                (30, 38_399.947),
            ],
            length: 54_400,
        },
        // The review: a first piece of 100 ms at 48000 Hz and 30000/1001 frames per second.
        Case {
            name: "100 ms at 48000 Hz and 30000/1001 frames per second",
            pieces: with_marker(vec![piece(S48, 48_000, 4_800)], S48),
            marker: true,
            preset: preset(rate(30_000, 1_001), Some(48_000)),
            starts: vec![(1, 1_601.667)],
            length: 17_602,
        },
        // The review: a first piece of 2 frames at 96000 Hz and 24 frames per second.
        Case {
            name: "2 frames at 96000 Hz and 24 frames per second",
            pieces: with_marker(vec![piece(S96, 96_000, 8_000)], S96),
            marker: true,
            preset: preset(rate(24, 1), None),
            starts: vec![(1, 1_333.384)],
            length: 17_334,
        },
        // The review: one piece of 1.6 s at 1 frame per second, for condition 3.
        Case {
            name: "one piece of 1.6 s at 1 frame per second",
            pieces: vec![piece(S48, 48_000, 76_800)],
            marker: false,
            preset: preset(rate(1, 1), Some(48_000)),
            starts: vec![],
            length: 25_600,
        },
        // The review: 250 pieces of 20 samples of a source at 8000 Hz, at 960 frames per second
        // and 48000 Hz. Each piece has 2.5 ms of audio and 2 frames (2.083 ms). FFmpeg wrote each
        // piece 2.083 ms long, which the bound of each piece holds.
        Case {
            name: "250 pieces of 20 samples at 8000 Hz",
            pieces: with_marker(pieces(S8, 250, 20, 40), S48),
            marker: true,
            preset: preset(rate(960, 1), Some(48_000)),
            starts: vec![
                (1, 33.387),
                (2, 66.667),
                (3, 99.947),
                (10, 333.387),
                (50, 1_666.667),
                (125, 4_166.667),
                (249, 8_299.947),
                (250, 8_333.387),
            ],
            length: 24_333,
        },
        // The review: a piece with a video time base of 1/90000, In PTS 5 and Out PTS 9379, from
        // a source at 8000 Hz, at 24 frames per second.
        Case {
            name: "In PTS 5 and Out PTS 9379 at 1/90000",
            pieces: with_marker(
                vec![Piece {
                    source: S8_90K,
                    in_pts: 5,
                    out_pts: 9_379,
                }],
                S48,
            ),
            marker: true,
            preset: preset(rate(24, 1), Some(48_000)),
            starts: vec![(1, 1_667.947)],
            length: 17_668,
        },
        // The second review: 80 pieces of a source with no audio stream, 571/32000 s each (13704
        // ticks at 768000 Hz, and 2 frames at 112 frames per second), with the sample rate of the
        // source. Each piece came out 13716 samples long at 768000 Hz: its 13704 samples of audio
        // and 12 samples of silence, where the rule counts 10.286. That agrees with the
        // microseconds of `concat` (`starts`): a video end of 17858 µs, an audio end of 17843 µs,
        // and 15 µs of silence at 768000 Hz, which rounds to 12 samples.
        Case {
            name: "80 pieces of 571/32000 s at 768000 Hz and 112 frames per second",
            pieces: with_marker(pieces(VIDEO_ONLY_32K, 80, 571, 1_142), S768),
            marker: true,
            preset: preset(rate(112, 1), None),
            starts: vec![
                (1, 285.7),
                (2, 571.503),
                (3, 857.302),
                (40, 11_429.993),
                (79, 22_574.302),
                (80, 22_859.993),
            ],
            length: 38_860,
        },
        // The third review: a piece of 299.99 s of a source with no audio stream (14399520 ticks at
        // 48000 Hz, and 7500 frames at 2499999/100000 frames per second), then the marker. FFmpeg
        // reads the rate of each stand-in as 25/1 (`frame_rate`), so the marker starts at 300 s,
        // where the output frame rate of the plan would give 300.00012 s (sample 4800001.92).
        Case {
            name: "299.99 s at 2499999/100000 frames per second",
            pieces: with_marker(vec![piece(VIDEO_ONLY_LONG, 48_000, 14_399_520)], S48),
            marker: true,
            preset: preset(rate(2_499_999, 100_000), Some(48_000)),
            starts: vec![(1, 4_799_999.947)],
            length: 4_816_000,
        },
        // The review: the default preset with a stereo source, for the mean of the channels.
        Case {
            name: "the default preset with a stereo source",
            pieces: with_marker(vec![piece(S48_STEREO, 48_000, 15_840)], S48_STEREO),
            marker: true,
            preset: crate::settings::defaults::default_presets()
                .into_iter()
                .next()
                .unwrap(),
            starts: vec![(1, 5_279.947)],
            length: 21_280,
        },
        // ADR 096: ten pieces from 0.5 s with the gap of 8 s and 17 ms of audio behind it. They
        // need 80 s of silence, so three of them get a cut. The next piece starts inside the gap
        // and gets its own cut.
        Case {
            name: "pieces with a cut in a gap of the audio",
            pieces: {
                let mut pieces: Vec<Piece> = (0..10).map(|_| piece(S48_GAP, 500, 8_517)).collect();
                pieces.push(piece(S48_GAP, 4_000, 5_617));
                with_marker(pieces, S48)
            },
            marker: true,
            preset: preset(rate(24, 1), Some(44_100)),
            starts: vec![
                (1, 136_272.073),
                (3, 408_816.378),
                (10, 1_362_721.047),
                (11, 1_452_720.858),
            ],
            length: 1_468_721,
        },
        // ADR 109: 330 ms at 44100 Hz, one step of 10 ms at 48000 Hz and 125 ms at 8000 Hz.
        Case {
            name: "audio only: pieces of three sample rates",
            pieces: with_marker(
                vec![
                    piece(A44, 44_100, 14_553),
                    piece(A48, 48_000, 480),
                    piece(A8, 8_000, 1_000),
                ],
                A48,
            ),
            marker: true,
            preset: fps25(),
            starts: vec![(1, 5_279.947), (2, 5_439.947), (3, 7_439.947)],
            length: 23_440,
        },
        // Thirty steps of 10 ms.
        Case {
            name: "audio only: 30 pieces of 10 ms at 44100 Hz to 48000 Hz",
            pieces: with_marker(pieces(A44, 30, 441, 882), A48),
            marker: true,
            preset: fps25(),
            starts: vec![(1, 159.947), (2, 319.947), (15, 2_399.947), (30, 4_799.947)],
            length: 20_800,
        },
        // 100 samples at 44100 Hz are 108.84 samples at 48000 Hz, and FFmpeg wrote whole samples.
        Case {
            name: "audio only: 30 pieces of 100 samples at 44100 Hz to 48000 Hz",
            pieces: with_marker(pieces(A44, 30, 100, 200), A48),
            marker: true,
            preset: fps25(),
            starts: vec![(1, 36.387), (15, 544.947), (30, 1_089.947)],
            length: 17_090,
        },
        // The shortest pieces that FFmpeg converts alone: 64 samples at the lower of the two rates.
        Case {
            name: "audio only: 30 pieces of 64 samples at 8000 Hz to 48000 Hz",
            pieces: with_marker(pieces(A8, 30, 64, 128), A48),
            marker: true,
            preset: fps25(),
            starts: vec![(1, 127.947), (15, 1_919.947), (30, 3_839.947)],
            length: 19_840,
        },
        Case {
            name: "audio only: 30 pieces of 384 samples at 48000 Hz to 8000 Hz",
            pieces: with_marker(pieces(A48, 30, 384, 768), A8),
            marker: true,
            preset: preset(rate(25, 1), Some(8_000)),
            starts: vec![(1, 128.0), (15, 1_920.0), (30, 3_840.0)],
            length: 19_840,
        },
        // Shorter pieces. Without the silence behind them, FFmpeg wrote no audio for them.
        Case {
            name: "audio only: 30 pieces of 16 samples at 8000 Hz to 48000 Hz",
            pieces: with_marker(pieces(A8, 30, 16, 32), A48),
            marker: true,
            preset: fps25(),
            starts: vec![(1, 31.947), (15, 479.947), (30, 959.947)],
            length: 16_960,
        },
        // The rate of the source, and a last piece that ends inside a step of 10 ms.
        Case {
            name: "audio only: a last piece of 333 ms at the rate of the source",
            pieces: vec![piece(A44, 44_100, 22_050), piece(A44, 88_200, 14_685)],
            marker: false,
            preset: preset(rate(25, 1), None),
            starts: vec![],
            length: 13_328,
        },
    ]
}

/// The sources of `pieces` in the order of their first piece, and the boundaries of the pieces.
fn request_of(pieces: &[Piece]) -> (Vec<Source>, Vec<SegmentBoundary>) {
    let mut sources: Vec<Source> = Vec::new();
    let mut boundaries = Vec::with_capacity(pieces.len());
    for piece in pieces {
        let source = match sources.iter().position(|source| *source == piece.source) {
            Some(index) => index,
            None => {
                sources.push(piece.source);
                sources.len() - 1
            }
        };
        boundaries.push(SegmentBoundary {
            source,
            in_pts: Pts::new(piece.in_pts),
            out_pts: Pts::new(piece.out_pts),
        });
    }
    (sources, boundaries)
}

/// The plan of `pieces` with `preset`, from the path and the probe of each source: no output path,
/// the audio encoded and the gain 0 dB, as the preparation of the loudness measurement asks, and
/// the streams [`ExportStreams::VideoAndAudio`], or [`ExportStreams::AudioOnly`] for audio sources.
/// No source has a read of its first audio packet, and the gap of [`S48_GAP`] is given by hand.
fn plan_of(
    pieces: &[Piece],
    preset: &Preset,
    probe: impl Fn(Source) -> (PathBuf, MediaProbe),
    inspect: impl Fn(&Path) -> PathFacts,
) -> ExportPlan {
    let (sources, boundaries) = request_of(pieces);
    let probed: Vec<(PathBuf, MediaProbe)> = sources.iter().map(|source| probe(*source)).collect();
    let frames: Vec<AudioFrames> = sources.iter().map(|source| source.audio_frames()).collect();
    let plan_sources: Vec<PlanSource<'_>> = probed
        .iter()
        .zip(&frames)
        .map(|((path, probe), audio_frames)| PlanSource {
            path,
            probe,
            audio_frames,
            other_audio_config: false,
            pictures: &[],
        })
        .collect();
    let streams = if sources.iter().all(|source| source.audio_only) {
        ExportStreams::AudioOnly
    } else {
        ExportStreams::VideoAndAudio
    };
    build_plan(
        &PlanRequest {
            sources: &plan_sources,
            destination: None,
            segments: &boundaries,
            preset,
            streams,
            audio_mode: ExportAudioMode::Encode,
            audio_gain_tenths_db: Some(0),
        },
        inspect,
    )
    .expect("the case plans")
}

/// The probe of `source` by hand, for the file that [`measure_the_starts_with_a_real_ffmpeg`]
/// writes. That test checks that the plan from this probe and the plan from `ffprobe` give the
/// same [`ExportTiming`].
fn probe_by_hand(source: Source) -> (PathBuf, MediaProbe) {
    let mut probe = sample_probe();
    probe.format_start_time = Some(rate(0, 1));
    probe.video_codec = "mpeg4".to_owned();
    probe.video_profile = None;
    probe.width = 16;
    probe.height = 16;
    probe.video_time_base = rate(1, source.timescale);
    probe.avg_frame_rate = Some(rate(source.fps, 1));
    probe.r_frame_rate = Some(rate(source.fps, 1));
    probe.audio = source.rate.map(|sample_rate| AudioProbe {
        index: 1,
        codec: Some("pcm_s16le".to_owned()),
        sample_rate: Some(sample_rate),
        channels: Some(source.channels),
        channel_layout: Some(
            if source.channels == 2 {
                "stereo"
            } else {
                "mono"
            }
            .to_owned(),
        ),
        reported_packets: None,
        holds_no_packets: false,
        time_base: None,
        start_time: Some(rate(0, 1)),
        duration: Some(rate(source.seconds, 1)),
        tagged_end: None,
    });
    if source.audio_only {
        probe.audio_only = true;
        probe.video_codec = String::new();
        (probe.width, probe.height) = (0, 0);
        (probe.avg_frame_rate, probe.r_frame_rate) = (None, None);
        probe.audio.as_mut().unwrap().index = 0;
    }
    (Path::new(SOURCE_DIRECTORY).join(source.file_name()), probe)
}

/// The directory of the paths of [`probe_by_hand`]. The plan accepts only an absolute path, and
/// on Windows an absolute path needs a drive or a UNC root, as the fixtures of the plan tests
/// say.
#[cfg(windows)]
const SOURCE_DIRECTORY: &str = r"C:\starts";
#[cfg(not(windows))]
const SOURCE_DIRECTORY: &str = "/starts";

/// A file for each path, as `inspect_path` reports a source that exists.
fn every_path_a_file(_: &Path) -> PathFacts {
    PathFacts::File {
        identity: PathIdentity::new(1),
        read_only: false,
    }
}

/// The plan of `case` from the probes by hand.
fn plan_by_hand(case: &Case) -> ExportPlan {
    plan_of(&case.pieces, &case.preset, probe_by_hand, every_path_a_file)
}

fn starts_of(plan: &ExportPlan) -> PieceStarts {
    let timing = ExportTiming::from_plan(plan).expect("a plan with audio");
    PieceStarts::compute(&timing).expect("the rule applies")
}

/// The tolerance of ADR 085 for the start of piece `k`: the sum of the bounds of the pieces before
/// it, plus one sample at 16000 Hz.
fn tolerance(starts: &PieceStarts, k: usize) -> f64 {
    starts.bounds()[..k]
        .iter()
        .map(|bound| bound.to_f64())
        .sum::<f64>()
        + 1.0 / f64::from(SAMPLE_RATE)
}

#[test]
fn the_rule_agrees_with_the_starts_that_ffmpeg_wrote() {
    for case in cases() {
        let starts = starts_of(&plan_by_hand(&case));
        assert_eq!(starts.starts().len(), case.pieces.len(), "{}", case.name);
        for (k, measured) in &case.starts {
            let rule = starts.starts()[*k].to_f64();
            let measured = measured / f64::from(SAMPLE_RATE);
            let tolerance = tolerance(&starts, *k);
            assert!(
                (rule - measured).abs() <= tolerance,
                "{}: piece {k} starts at {rule} s by the rule and at {measured} s in FFmpeg, \
                 more than {tolerance} s apart",
                case.name
            );
        }
        let length = audio_length(case.length, SAMPLE_RATE).unwrap();
        assert_eq!(
            starts.check_length(length),
            Ok(()),
            "{}: condition 3 refuses the audio that FFmpeg wrote",
            case.name
        );
    }
}

#[test]
fn the_measurements_agree_with_the_facts_of_adr_085() {
    let cases = cases();
    let start = |name: &str, k: usize| {
        let case = cases.iter().find(|case| case.name == name).unwrap();
        let (_, samples) = case.starts.iter().find(|(at, _)| *at == k).unwrap();
        samples / f64::from(SAMPLE_RATE)
    };
    let length = |name: &str| cases.iter().find(|case| case.name == name).unwrap().length;
    // The first table of Facts: 520 ms, 33.375 ms and 1000 ms, within one sample at 16000 Hz.
    let sample = 1.0 / f64::from(SAMPLE_RATE);
    assert!((start("one piece of 500 ms with 13 frames", 1) - 0.520).abs() <= sample);
    assert!((start("one piece of 1/30 s with one frame", 1) - 0.033_375).abs() <= sample);
    assert!((start("thirty pieces of 1/30 s with one frame each", 30) - 1.0).abs() <= sample);
    // The last piece of 500 ms gives 8000 samples.
    assert_eq!(length("a last piece of 500 ms with 13 frames"), 8_000);
    // The four rows of the short pieces: the last piece starts at 0 ms.
    for name in [
        "30 pieces of 16 samples at 8000 Hz to 48000 Hz",
        "30 pieces of 21 samples at 8000 Hz to 48000 Hz",
        "30 pieces of 40 samples at 96000 Hz to 48000 Hz",
        "30 pieces of 120 samples at 48000 Hz to 8000 Hz",
    ] {
        assert!(start(name, 30).abs() <= sample, "{name}");
    }
}

#[test]
fn the_plan_gives_the_timing_of_each_piece() {
    let cases = cases();
    let case = |name: &str| cases.iter().find(|case| case.name == name).unwrap();
    // A source with no audio stream counts the ticks of its silence at the output rate.
    let timing = ExportTiming::from_plan(&plan_by_hand(case(
        "a piece of a source with no audio stream",
    )))
    .unwrap();
    assert_eq!(timing.pieces[0].audio_ticks, 12_000);
    assert_eq!(timing.pieces[0].tick_rate, 48_000);
    assert_eq!(timing.pieces[0].frames, 6);
    assert_eq!(timing.frame_rate, Some(rate(25, 1)));
    assert_eq!(timing.output_sample_rate, 48_000);
    // The audio of In PTS 5 and Out PTS 9379 at 1/90000 is 834 ticks at 8000 Hz.
    let timing =
        ExportTiming::from_plan(&plan_by_hand(case("In PTS 5 and Out PTS 9379 at 1/90000")))
            .unwrap();
    assert_eq!(timing.pieces[0].audio_ticks, 834);
    assert_eq!(timing.pieces[0].tick_rate, 8_000);
    assert_eq!(timing.pieces[0].frames, 2);
    // The pieces with no audio stream at the rate of the source of the marker: 571/32000 s is
    // 13704 ticks at 768000 Hz.
    let timing = ExportTiming::from_plan(&plan_by_hand(case(
        "80 pieces of 571/32000 s at 768000 Hz and 112 frames per second",
    )))
    .unwrap();
    assert_eq!(timing.output_sample_rate, 768_000);
    assert_eq!(timing.frame_rate, Some(rate(112, 1)));
    assert_eq!(timing.pieces[0].audio_ticks, 13_704);
    assert_eq!(timing.pieces[0].tick_rate, 768_000);
    assert_eq!(timing.pieces[0].frames, 2);
    // Three of the ten pieces with the gap get a cut, and so does the piece that starts inside it.
    let cuts: Vec<usize> = plan_by_hand(case("pieces with a cut in a gap of the audio"))
        .segments
        .iter()
        .map(|segment| segment.audio_cuts.len())
        .collect();
    assert_eq!(cuts, [1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0]);
    // The piece of 299.99 s: the plan keeps its output frame rate, and the rule reads the rate of
    // the stand-in.
    let timing = ExportTiming::from_plan(&plan_by_hand(case(
        "299.99 s at 2499999/100000 frames per second",
    )))
    .unwrap();
    assert_eq!(timing.frame_rate, Some(rate(2_499_999, 100_000)));
    assert_eq!(timing.pieces[0].audio_ticks, 14_399_520);
    assert_eq!(timing.pieces[0].tick_rate, 48_000);
    assert_eq!(timing.pieces[0].frames, 7_500);
    // The frames of the first piece that the comments of the cases state.
    for (name, frames) in [
        ("one piece of 500 ms with 13 frames", 13),
        ("one piece of 1/30 s with one frame", 1),
        ("30 pieces of 16 samples at 8000 Hz to 48000 Hz", 0),
        ("30 pieces of 21 samples at 8000 Hz to 48000 Hz", 0),
        ("30 pieces of 40 samples at 96000 Hz to 48000 Hz", 0),
        ("30 pieces of 120 samples at 48000 Hz to 8000 Hz", 0),
        ("pieces of two sample rates", 8),
        ("a piece of one output frame", 1),
        ("a piece of no output frame", 0),
        ("30 joins", 2),
        ("100 ms at 48000 Hz and 30000/1001 frames per second", 3),
        ("2 frames at 96000 Hz and 24 frames per second", 2),
        ("250 pieces of 20 samples at 8000 Hz", 2),
    ] {
        let timing = ExportTiming::from_plan(&plan_by_hand(case(name))).unwrap();
        assert_eq!(timing.pieces[0].frames, frames, "{name}");
    }
    // Each piece counts its ticks at the rate of its own source.
    let timing =
        ExportTiming::from_plan(&plan_by_hand(case("pieces of two sample rates"))).unwrap();
    assert_eq!(timing.pieces[1].frames, 8);
    let rates: Vec<u32> = timing.pieces.iter().map(|piece| piece.tick_rate).collect();
    assert_eq!(rates, [44_100, 48_000, 48_000]);
    let ticks: Vec<i64> = timing
        .pieces
        .iter()
        .map(|piece| piece.audio_ticks)
        .collect();
    assert_eq!(ticks, [14_553, 14_880, 48_000]);
    // An out tick before the in tick gives no audio, as the audio chain of the plan counts it.
    let mut plan = plan_by_hand(case("pieces of two sample rates"));
    plan.segments[0].audio_out_tick = plan.segments[0].audio_in_tick.map(|tick| tick - 5);
    let timing = ExportTiming::from_plan(&plan).unwrap();
    assert_eq!(timing.pieces[0].audio_ticks, 0);
    // A length past the range of `i64` stays at its largest value, as the chain counts it too.
    plan.segments[0].audio_in_tick = Some(-1);
    plan.segments[0].audio_out_tick = Some(i64::MAX);
    let timing = ExportTiming::from_plan(&plan).unwrap();
    assert_eq!(timing.pieces[0].audio_ticks, i64::MAX);
    // An export of audio sources has no frame rate and no frames (ADR 109).
    let timing = ExportTiming::from_plan(&plan_by_hand(case(
        "audio only: pieces of three sample rates",
    )))
    .unwrap();
    assert_eq!(timing.frame_rate, None);
    assert_eq!(timing.output_sample_rate, 48_000);
    let read: Vec<(i64, u32, u64)> = timing
        .pieces
        .iter()
        .map(|piece| (piece.audio_ticks, piece.tick_rate, piece.frames))
        .collect();
    assert_eq!(
        read,
        [
            (14_553, 44_100, 0),
            (480, 48_000, 0),
            (1_000, 8_000, 0),
            (48_000, 48_000, 0)
        ]
    );
    // A plan with video whose piece has no frame count gives no timing.
    let mut plan = plan_by_hand(case("pieces of two sample rates"));
    plan.segments[1].frames = None;
    assert_eq!(
        ExportTiming::from_plan(&plan),
        Err(super::starts::TimingError::NoVideo)
    );
    // A plan without audio gives no timing.
    let case = case("one piece of 500 ms with 13 frames");
    let (sources, boundaries) = request_of(&case.pieces);
    let probed: Vec<(PathBuf, MediaProbe)> = sources
        .iter()
        .map(|source| probe_by_hand(*source))
        .collect();
    let frames = AudioFrames::default();
    let plan_sources: Vec<PlanSource<'_>> = probed
        .iter()
        .map(|(path, probe)| PlanSource {
            path,
            probe,
            audio_frames: &frames,
            other_audio_config: false,
            pictures: &[],
        })
        .collect();
    let plan = build_plan(
        &PlanRequest {
            sources: &plan_sources,
            destination: None,
            segments: &boundaries,
            preset: &case.preset,
            streams: ExportStreams::VideoOnly,
            audio_mode: ExportAudioMode::Encode,
            audio_gain_tenths_db: Some(0),
        },
        every_path_a_file,
    )
    .unwrap();
    assert_eq!(
        ExportTiming::from_plan(&plan),
        Err(super::starts::TimingError::NoAudio)
    );
}

/// The paths of FFmpeg and ffprobe, and the directory of the files, from the environment.
struct Tools {
    ffmpeg: PathBuf,
    ffprobe: PathBuf,
    directory: PathBuf,
}

impl Tools {
    fn from_environment() -> Self {
        let ffmpeg = PathBuf::from(
            std::env::var_os("QUIPCLIP_FFMPEG")
                .expect("QUIPCLIP_FFMPEG names the ffmpeg to measure with"),
        );
        let ffprobe = std::env::var_os("QUIPCLIP_FFPROBE").map_or_else(
            || {
                ffmpeg.with_file_name(if cfg!(windows) {
                    "ffprobe.exe"
                } else {
                    "ffprobe"
                })
            },
            PathBuf::from,
        );
        let directory = std::env::var_os("QUIPCLIP_STARTS_DIRECTORY").map_or_else(
            || std::env::temp_dir().join("quipclip-starts"),
            PathBuf::from,
        );
        std::fs::create_dir_all(&directory).expect("the directory of the files");
        Self {
            ffmpeg,
            ffprobe,
            directory,
        }
    }

    /// Write the file of `source` once, and give its path.
    fn source_file(&self, source: Source) -> PathBuf {
        let path = self.directory.join(source.file_name());
        if path.is_file() {
            return path;
        }
        let mut command = crate::procutil::command_without_console(&self.ffmpeg);
        command.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y"]);
        if !source.audio_only {
            command.args(["-f", "lavfi", "-i"]).arg(format!(
                "color=c=black:s=16x16:r={}:d={}",
                source.fps, source.seconds
            ));
        }
        if let Some(sample_rate) = source.rate {
            let step = |level: f32| format!("if(lt(t\\,{SILENCE_SECONDS})\\,0\\,{level})");
            let (expressions, layout) = if source.channels == 2 {
                (
                    format!("{}|{}", step(STEREO_LEVELS[0]), step(STEREO_LEVELS[1])),
                    "stereo",
                )
            } else {
                (step(LEVEL), "mono")
            };
            // A frame of a tenth of a second starts at each whole second, so the gap is exact.
            let gap = source.gap.map_or_else(String::new, |(from, to)| {
                format!(
                    ",asetnsamples=n={}:p=0,aselect=1-gte(t\\,{from})*lt(t\\,{to})",
                    sample_rate / 10
                )
            });
            command.args(["-f", "lavfi", "-i"]).arg(format!(
                "aevalsrc=exprs={expressions}:s={sample_rate}:c={layout}:d={}{gap}",
                source.seconds
            ));
            if !source.audio_only {
                command.args(["-map", "0:v", "-map", "1:a"]);
            }
            command.args(["-c:a", "pcm_s16le"]);
        }
        if !source.audio_only {
            command.args(["-c:v", "mpeg4", "-q:v", "31"]);
            if source.gap.is_none() {
                command
                    .arg("-video_track_timescale")
                    .arg(source.timescale.to_string());
            }
        }
        command.arg(&path);
        let output = command.output().expect("ffmpeg starts");
        assert!(
            output.status.success(),
            "ffmpeg wrote no source: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        path
    }

    fn probe(&self, source: Source) -> (PathBuf, MediaProbe) {
        let path = self.source_file(source);
        let probe = crate::ffmpeg::probe_media_until_canceled(
            &self.ffprobe,
            &path,
            &std::sync::atomic::AtomicBool::new(false),
        )
        .expect("ffprobe reads the source");
        (path, probe)
    }

    /// The plan of `pieces` with `preset`, from the real probes of their sources.
    fn plan(&self, pieces: &[Piece], preset: &Preset) -> ExportPlan {
        plan_of(pieces, preset, |source| self.probe(source), inspect_path)
    }

    /// Run the process that writes the audio of `plan`, the plan of `pieces`, with `-ar 16000`, and
    /// give the channels of its WAV, the mono samples, and the output rate of the plan.
    fn run(&self, pieces: &[Piece], plan: &ExportPlan) -> (u16, Vec<f32>, u32) {
        let with_video = plan.video.is_some();
        assert_eq!(plan.separate_audio_process(), with_video);
        let (_, boundaries) = request_of(pieces);
        let time_bases: Vec<Rational> = request_of(pieces)
            .0
            .iter()
            .map(|source| rate(1, source.timescale))
            .collect();
        let inputs = assign_inputs(&boundaries, &time_bases).expect("the inputs");
        let file = GraphFile {
            option: GraphFileOption::Slash,
            name: AUDIO_GRAPH_FILE,
        };
        let (graph, arguments) = if with_video {
            let mut arguments = build_audio_arguments(plan, &inputs, file);
            let output = arguments
                .iter()
                .position(|argument| argument == "pipe:1")
                .expect("the WAV goes to stdout");
            arguments.splice(output..output, ["-ar".to_owned(), SAMPLE_RATE.to_string()]);
            (build_audio_graph(plan, &inputs), arguments)
        } else {
            (
                encoder_graph(plan, &inputs),
                build_measurement_arguments_at(plan, &inputs, file, Some(SAMPLE_RATE)),
            )
        };
        std::fs::write(self.directory.join(AUDIO_GRAPH_FILE), graph).expect("the graph file");
        let run = crate::procutil::command_without_console(&self.ffmpeg)
            .args(&arguments)
            .current_dir(&self.directory)
            .output()
            .expect("ffmpeg starts");
        assert!(
            run.status.success(),
            "the audio process failed: {}",
            String::from_utf8_lossy(&run.stderr)
        );
        let mut wav = std::io::Cursor::new(run.stdout);
        let format = crate::ffmpeg::loudness::wav::read_header(&mut wav).expect("a WAV");
        assert_eq!(format.sample_rate, SAMPLE_RATE);
        let data = &wav.get_ref()[usize::try_from(wav.position()).unwrap()..];
        let mut mix = MonoMix::new(format.channels).unwrap();
        let mut bytes = Vec::new();
        mix.push(data, &mut bytes).expect("finite samples");
        mix.finish().expect("whole frames");
        let samples = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|sample| f32::from_le_bytes(*sample))
            .collect();
        let output_rate = plan.audio.as_ref().unwrap().output_sample_rate;
        (format.channels, samples, output_rate)
    }
}

/// Rates for the `color` source of the ignored test: rates that FFmpeg changes, rates that it
/// keeps (1/4194304 by the second reduce), and a rate that it refuses.
const PROBED_RATES: [(i64, i64); 11] = [
    (2_499_999, 100_000),
    (1_079_400, 36_011),
    (2_000_000, 1),
    (1, 2_000_000),
    (1, 4_194_304),
    (9_007_199_254_740_991, 360_287_970_189_639),
    (2_997_003, 100_000),
    (23_976_023, 1_000_000),
    (30_000, 1_001),
    (24_000, 1_001),
    (3_000_000_000, 1),
];

/// The start of the marker in `samples`, in samples at 16000 Hz: see step 4 of the module
/// documentation.
fn marker_start(samples: &[f32], level: f32, output_rate: u32) -> f64 {
    let half = level / 2.0;
    let index = samples
        .iter()
        .position(|sample| *sample >= half)
        .expect("the audio reaches the marker");
    if index == 0 {
        // The estimator cannot resolve a crossing before the first sample, and gives 0.
        return 0.0;
    }
    let (before, at) = (samples[index - 1], samples[index]);
    let crossing = (index - 1) as f64 + f64::from(half - before) / f64::from(at - before);
    crossing + 0.5 * f64::from(SAMPLE_RATE) / f64::from(output_rate)
}

/// Measure each case again with the FFmpeg that `QUIPCLIP_FFMPEG` names, and compare the result
/// with the pinned values and with the rule. It also checks the mean of the channels of a stereo
/// source, and of two stereo sources at 44100 Hz and 48000 Hz with the default preset, which must
/// give their two pieces the same level, and it compares [`stand_in_rate`] with the rate that
/// ffprobe reports for a `color` source of each rate of [`PROBED_RATES`]. `QUIPCLIP_FFPROBE` names ffprobe, and is the
/// `ffprobe` next to ffmpeg when it is not set. `QUIPCLIP_STARTS_DIRECTORY` names the directory
/// of the sources and of the graph file, and is `quipclip-starts` in the temporary directory when
/// it is not set. Run it from `src-tauri/` with `--ignored --nocapture` to see the values.
#[test]
#[ignore = "needs FFmpeg and ffprobe; QUIPCLIP_FFMPEG names ffmpeg, see the comment"]
fn measure_the_starts_with_a_real_ffmpeg() {
    let tools = Tools::from_environment();
    for (num, den) in PROBED_RATES {
        let output = crate::procutil::command_without_console(&tools.ffprobe)
            .args(["-hide_banner", "-v", "error", "-f", "lavfi", "-i"])
            .arg(format!("color=s=2x2:r={num}/{den},trim=end_frame=1"))
            .args(["-show_entries", "stream=r_frame_rate", "-of", "csv=p=0"])
            .output()
            .expect("ffprobe starts");
        let read = output
            .status
            .success()
            .then(|| {
                let text = String::from_utf8_lossy(&output.stdout);
                let (read_num, read_den) = text.trim().split_once('/')?;
                Rational::new(read_num.parse().ok()?, read_den.parse().ok()?)
            })
            .flatten();
        assert_eq!(stand_in_rate(rate(num, den)), read, "{num}/{den}");
        println!("the rate {num}/{den}: ffprobe reads {read:?}");
    }
    let mut drift = Vec::new();
    for case in cases() {
        // The plan from the real probes has the timing of the plan from the probes by hand.
        let real = tools.plan(&case.pieces, &case.preset);
        assert_eq!(
            ExportTiming::from_plan(&real),
            ExportTiming::from_plan(&plan_by_hand(&case)),
            "{}",
            case.name
        );
        let starts = starts_of(&real);
        let marker = case.pieces[case.pieces.len() - 1];
        let level = marker.source.level();
        let mut measured_starts = Vec::new();
        for (k, pinned) in &case.starts {
            let mut run: Vec<Piece> = case.pieces[..*k].to_vec();
            run.push(marker);
            // The pieces before `k` have the cuts of the whole case, and the marker has none.
            let mut plan = tools.plan(&run, &case.preset);
            for (index, segment) in plan.segments.iter_mut().enumerate() {
                segment.audio_cuts = if index < *k {
                    real.segments[index].audio_cuts.clone()
                } else {
                    vec![]
                };
            }
            let (_, samples, output_rate) = tools.run(&run, &plan);
            let measured = (marker_start(&samples, level, output_rate) * 1000.0).round() / 1000.0;
            let rule = starts.starts()[*k].to_f64();
            let tolerance = tolerance(&starts, *k);
            assert!(
                (rule - measured / f64::from(SAMPLE_RATE)).abs() <= tolerance,
                "{}: piece {k} starts at {rule} s by the rule and at sample {measured} in FFmpeg",
                case.name
            );
            if (measured - pinned).abs() > 0.001 {
                drift.push(format!(
                    "{}: piece {k} at {measured}, pinned {pinned}",
                    case.name
                ));
            }
            measured_starts.push((*k, measured));
        }
        let (channels, samples, _) = tools.run(&case.pieces, &real);
        let length = samples.len() as u64;
        assert_eq!(
            starts.check_length(audio_length(length, SAMPLE_RATE).unwrap()),
            Ok(()),
            "{}",
            case.name
        );
        if length != case.length {
            drift.push(format!(
                "{}: length {length}, pinned {}",
                case.name, case.length
            ));
        }
        if case.marker && marker.source.channels == 2 {
            // The WAV keeps the two channels, and the mono sample is their mean.
            assert_eq!(channels, 2, "{}", case.name);
            let middle = samples[samples.len() - 8_000];
            assert!((middle - level).abs() < 1e-6, "{}: {middle}", case.name);
        }
        println!(
            "{}: starts {measured_starts:?}, length {length}, expected {} s",
            case.name,
            starts.expected_length().to_f64()
        );
    }
    // Two stereo sources at 44100 Hz and 48000 Hz with the default preset, one second of the
    // level of each: the mean gives the two pieces the same level (ADR 085, "The audio of a
    // recognition").
    let default_preset = crate::settings::defaults::default_presets()
        .into_iter()
        .next()
        .unwrap();
    let pieces = [marker(S44_STEREO), marker(S48_STEREO)];
    let (channels, samples, _) = tools.run(&pieces, &tools.plan(&pieces, &default_preset));
    assert_eq!(channels, 2);
    let level = S48_STEREO.level();
    // The middle of each piece, in samples at 16000 Hz. The conversion from 44100 Hz changed the
    // level by about 1e-6 in the measurement. The fault of `-ac 1` that ADR 085 measured was a
    // difference of 3.01 dB between the two pieces.
    for at in [8_000, 24_000] {
        println!("two stereo sources: sample {at} is {}", samples[at]);
        assert!(
            (samples[at] - level).abs() < 1e-4,
            "sample {at}: {}",
            samples[at]
        );
    }
    assert!(
        drift.is_empty(),
        "the measurement changed:\n{}",
        drift.join("\n")
    );
}
