//! Document types, validation, and file operations for the application settings file.
//!
//! ADR 013 defines the on-disk shape: `<app_data>/settings.json`, holding an optional ffmpeg
//! path, a list of export presets, and an optional active preset id. This build writes schema
//! version 5. It still reads version 1, the version of the first release, version 2, the
//! version of v0.1.1, version 3, the version of v0.2.0 and v0.2.1, and version 4, the version of
//! v0.2.2; see [`CURRENT_SCHEMA_VERSION`]. The top of this module holds the pure
//! parts of that decision -- the serde types and [`validate_settings`] -- with no file I/O. The
//! bottom half holds
//! loading, saving, seeding, restore, reset, the permissive ffmpeg-path accessor, and the
//! read/write lock that coordinates them.

pub mod defaults;

use crate::ffmpeg::export::ExportStreams;
use crate::project::Resolution;
use crate::time::Rational;
use serde::{de, Deserialize, Deserializer, Serialize, Serializer};
use std::collections::HashSet;
use std::error::Error;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

/// The settings schema this build writes; see ADR 013.
///
/// Version 2 adds three preset fields: [`Preset::pixel_format`], [`Preset::video_options`],
/// and [`Preset::audio_options`]. The first release, v0.1.0, fixed the preset shape at
/// version 1 (ADR 023), and its `Preset` refuses an unknown key. A document with the new keys
/// therefore needs a new version, so that v0.1.0 reports a newer file, writes nothing, and the
/// document survives a downgrade (ADR 013).
///
/// Version 3 adds [`Preset::audio_gain_tenths_db`] (ADR 054). v0.1.1 writes version 2, and its
/// `Preset` also refuses an unknown key, so the new key needs a new version for the same reason.
///
/// Version 4 adds [`Preset::adjust_audio_gain_by_default`] (ADR 080). v0.2.0 and v0.2.1 write
/// version 3, and their `Preset` also refuses an unknown key.
///
/// Version 5 adds [`Preset::default_streams`] (ADR 087). v0.2.2 writes version 4, and its
/// `Preset` also refuses an unknown key.
pub const CURRENT_SCHEMA_VERSION: u32 = 5;

/// The settings schema of the first release, which [`load`] still reads.
///
/// A version-1 preset holds none of the three version-2 keys. Each one reads as the value that
/// keeps the export of version 1: no encoder options, and the `yuv420p` that the graph wrote
/// as a constant before [`Preset::pixel_format`] existed. The command line of such a preset
/// gains `-pix_fmt yuv420p` only, which names the format the graph already ends in. [`load`]
/// then holds the document at [`CURRENT_SCHEMA_VERSION`], and the next save writes that
/// version.
pub const FIRST_RELEASE_SCHEMA_VERSION: u32 = 1;

/// The settings schema of the second release, v0.1.1, which [`load`] still reads.
///
/// A version-2 preset holds no [`Preset::audio_gain_tenths_db`] key. The key reads as 0, and a
/// gain of 0 adds no filter, so the export of such a preset does not change. [`load`] then holds
/// the document at [`CURRENT_SCHEMA_VERSION`], and the next save writes that version.
pub const SECOND_RELEASE_SCHEMA_VERSION: u32 = 2;

/// The settings schema of v0.2.0 and v0.2.1, which [`load`] still reads.
///
/// A version-3 preset holds no [`Preset::adjust_audio_gain_by_default`] key. The key reads as
/// false, so the export setup step keeps its Adjust switch off for such a preset, as those
/// releases did (ADR 061). [`load`] then holds the document at [`CURRENT_SCHEMA_VERSION`], and
/// the next save writes that version.
pub const THIRD_RELEASE_SCHEMA_VERSION: u32 = 3;

/// The settings schema of v0.2.2, which [`load`] still reads.
///
/// A version-4 preset holds no [`Preset::default_streams`] key. The key reads as
/// [`ExportStreams::VideoAndAudio`], so the export setup step starts with both of its stream
/// switches on for such a preset, as that release did (ADR 036). [`load`] then holds the document
/// at [`CURRENT_SCHEMA_VERSION`], and the next save writes that version.
pub const FOURTH_RELEASE_SCHEMA_VERSION: u32 = 4;

/// The largest number of presets [`validate_settings`] accepts.
pub const MAX_PRESETS: usize = 100;

/// The largest preset name length, counted in `chars()`, [`validate_settings`] accepts.
pub const MAX_PRESET_NAME_CHARS: usize = 120;

/// The largest resolution dimension, in pixels, [`validate_settings`] accepts on either axis
/// of a [`ResolutionSetting::Custom`] value.
pub const MAX_RESOLUTION_DIMENSION: u32 = 16_384;

/// The largest encoder name length, counted in `chars()`, [`validate_settings`] accepts.
pub const MAX_ENCODER_NAME_CHARS: usize = 64;

/// The smallest [`Preset::audio_bitrate`], in kilobits per second, [`validate_settings`]
/// accepts; see ADR 023.
pub const MIN_AUDIO_BITRATE_KBPS: u32 = 8;

/// The largest [`Preset::audio_bitrate`], in kilobits per second, [`validate_settings`]
/// accepts; see ADR 023.
pub const MAX_AUDIO_BITRATE_KBPS: u32 = 1536;

/// The smallest [`AudioSampleRateSetting::Fixed`] rate, in hertz, [`validate_settings`]
/// accepts; see ADR 023.
pub const MIN_AUDIO_SAMPLE_RATE: u32 = 8_000;

/// The largest [`AudioSampleRateSetting::Fixed`] rate, in hertz, [`validate_settings`]
/// accepts; see ADR 023.
pub const MAX_AUDIO_SAMPLE_RATE: u32 = 192_000;

/// The smallest [`Preset::audio_gain_tenths_db`], in tenths of a decibel, [`validate_settings`]
/// accepts: -20.0 dB; see ADR 054.
pub const MIN_AUDIO_GAIN_TENTHS_DB: i32 = -200;

/// The largest [`Preset::audio_gain_tenths_db`], in tenths of a decibel, [`validate_settings`]
/// accepts: +20.0 dB; see ADR 054.
pub const MAX_AUDIO_GAIN_TENTHS_DB: i32 = 200;

/// The output sample rate a preset takes when its document holds no `audioSampleRate` key.
///
/// This is the rate ADR 014 wrote into every audio chain as a constant before ADR 023 made it a
/// preset field. A document from before that change must render the same command line as it did
/// then, byte for byte, so the absent key reads as this value and not as `source`.
const LEGACY_AUDIO_SAMPLE_RATE: u32 = 48_000;

/// The smallest [`QualityKind::Cq`] value [`validate_settings`] accepts.
///
/// NVENC reads `-cq 0` as "choose automatically", not as a quality, so the range starts at 1.
pub const MIN_CONSTANT_QUALITY: u32 = 1;

/// The largest [`QualityKind::Cq`] value [`validate_settings`] accepts.
///
/// This is the top of the widest `-cq` range, the one of `av1_nvenc`. `h264_nvenc` and
/// `hevc_nvenc` stop at 51, and ffmpeg refuses a larger value for them with an error. The
/// range is not narrowed for each encoder, for the reason ADR 013 gives about the `crf` range.
pub const MAX_CONSTANT_QUALITY: u32 = 63;

/// The pixel format a preset takes when its document holds no `pixelFormat` key.
///
/// This is the format ADR 014 wrote into the graph as a constant before the preset named one.
pub const DEFAULT_PIXEL_FORMAT: &str = "yuv420p";

/// The largest [`Preset::pixel_format`] length [`validate_settings`] accepts.
pub const MAX_PIXEL_FORMAT_CHARS: usize = 32;

/// The largest number of entries [`validate_settings`] accepts in one of
/// [`Preset::video_options`] and [`Preset::audio_options`].
pub const MAX_PRESET_OPTIONS: usize = 32;

/// The largest [`PresetOption::name`] length [`validate_settings`] accepts.
pub const MAX_OPTION_NAME_CHARS: usize = 64;

/// The largest [`PresetOption::value`] length, counted in `chars()`, [`validate_settings`]
/// accepts.
pub const MAX_OPTION_VALUE_CHARS: usize = 512;

/// The most bytes the encoder options of one preset may add to the command line, for the video
/// list and the audio list together; see [`PresetOption::rendered_bytes`].
///
/// ADR 014 holds the whole command line inside the Windows limit at the segment cap, and the
/// options of a preset are written once, not once for each segment. The test
/// `the_widest_plan_the_settings_permit_still_fits_at_the_segment_cap` in
/// `ffmpeg::export::arguments` measures the widest plan with this many bytes of options.
pub const MAX_PRESET_OPTION_BYTES: usize = 1024;

/// The option names [`validate_settings`] refuses in [`Preset::video_options`] and
/// [`Preset::audio_options`]. The comparison is exact and case-sensitive, as ffmpeg's is.
///
/// `src/features/settings/limits.ts` holds a copy, and `limits.test.ts` reads this list to
/// compare the two.
///
/// The renderer writes each option as two arguments, `-<name>:v <value>` or
/// `-<name>:a <value>`. Two kinds of name break that shape.
///
/// **Options that take no argument.** fftools looks an option up by the part of the name in
/// front of the `:`. An option that takes no argument then leaves the value behind, and ffmpeg
/// reads the value as a second output file: `-shortest:v x` sets `-shortest` and writes a file
/// named `x`. The first four groups are every such option in the fftools tables of the FFmpeg
/// tags n7.1, n7.1.2, n8.0, n8.0.2, n8.1, n9.0, and n9.0.2 (`fftools/opt_common.h` and the
/// `options[]` table of `fftools/ffmpeg_opt.c`): each `OPT_TYPE_BOOL` option, the `no` form that fftools reads for
/// each of them, each `OPT_TYPE_FUNC` option without `OPT_FUNC_ARG`, and each `OPT_EXIT`
/// option, which ends the process. Two names of those tables are not here, `?` and `-help`,
/// because the name rule already refuses them. On FFmpeg 9.0.2, the command-line split of
/// `-<name>:v x`, for every name of those tables, made `x` an output file for exactly each
/// boolean option, each `no` form, `report`, and `vstats`. `qphist` is gone from 9.0, and an
/// `OPT_EXIT` option takes the next argument and then ends the process.
///
/// **Options that QuipClip sets, or that break the export.** The other groups take an argument.
/// Each one sets something that a preset field or the renderer owns, changes the inputs or the
/// timestamps that the cut relies on (ADR 014), changes the frames or the streams that the
/// success checks count (ADR 016, ADR 036), controls the process, or writes a file beside the
/// output. The two group separators `i` and `dec` are here too. A file of options, such as
/// `-fpre`, is refused, because this list cannot check what such a file holds.
///
/// A name outside the fftools tables reaches ffmpeg as an encoder option. With the `:v` or
/// `:a` specifier, ffmpeg looks it up among the encoder options only, and refuses an unknown
/// name with an error. A muxer option, such as `movflags`, can therefore never take effect
/// here; it is listed because QuipClip sets it.
///
/// Two risks remain, and this list does not remove them. A parameter string of an encoder can
/// still write a file, for example `x264-params` with `stats=` and `pass=1`, `x265-params` with
/// `csv=`, or `-flags:v +pass1`, which writes a log in the working directory of ffmpeg. That is
/// the trust that a user already has through the path of ffmpeg. And the list covers FFmpeg up
/// to 9.0.2: a later release can add an option with no argument, whose value then becomes an
/// output file that `-y` overwrites. The check above must run again for each new release of
/// FFmpeg that QuipClip supports.
pub const DENIED_OPTION_NAMES: &[&str] = &[
    // fftools options that print something and end the process (`OPT_EXIT`).
    "L",
    "license",
    "h",
    "help",
    "version",
    "buildconf",
    "formats",
    "muxers",
    "demuxers",
    "devices",
    "codecs",
    "decoders",
    "encoders",
    "bsfs",
    "protocols",
    "filters",
    "pix_fmts",
    "layouts",
    "sample_fmts",
    "dispositions",
    "colors",
    "sources",
    "sinks",
    "hwaccels",
    // fftools functions that take no argument.
    "report",
    "vstats",
    "qphist",
    // fftools boolean options.
    "accurate_seek",
    "an",
    "auto_conversion_filters",
    "autorotate",
    "autoscale",
    "benchmark",
    "benchmark_all",
    "bitexact",
    "copy_unknown",
    "copyinkf",
    "copyts",
    "debug_ts",
    "display_hflip",
    "display_vflip",
    "dn",
    "dump",
    "find_stream_info",
    "fix_sub_duration",
    "fix_sub_duration_heartbeat",
    "force_fps",
    "hex",
    "hide_banner",
    "ignore_unknown",
    "n",
    "print_graphs",
    "re",
    "recast_media",
    "shortest",
    "sn",
    "start_at_zero",
    "stats",
    "stdin",
    "vn",
    "xerror",
    "y",
    // The `no` form of each boolean option, which sets it to false.
    "noaccurate_seek",
    "noan",
    "noauto_conversion_filters",
    "noautorotate",
    "noautoscale",
    "nobenchmark",
    "nobenchmark_all",
    "nobitexact",
    "nocopy_unknown",
    "nocopyinkf",
    "nocopyts",
    "nodebug_ts",
    "nodisplay_hflip",
    "nodisplay_vflip",
    "nodn",
    "nodump",
    "nofind_stream_info",
    "nofix_sub_duration",
    "nofix_sub_duration_heartbeat",
    "noforce_fps",
    "nohex",
    "nohide_banner",
    "noignore_unknown",
    "non",
    "noprint_graphs",
    "nore",
    "norecast_media",
    "noshortest",
    "nosn",
    "nostart_at_zero",
    "nostats",
    "nostdin",
    "novn",
    "noxerror",
    "noy",
    // The group separators of the command line: an input file, and a loopback decoder.
    "i",
    "dec",
    // The streams, the encoders, and the muxer, which the renderer selects.
    "map",
    "map_metadata",
    "map_chapters",
    "c",
    "codec",
    "vcodec",
    "acodec",
    "scodec",
    "dcodec",
    "f",
    "target",
    "attach",
    // Filters. The renderer writes the one filter graph of the export.
    "filter",
    "filter_complex",
    "filter_complex_script",
    "filter_script",
    "filter_threads",
    "filter_complex_threads",
    "filter_hw_device",
    "filter_buffered_frames",
    "lavfi",
    "vf",
    "af",
    // The picture and the sound that preset fields set: size, rate, pixel format, sample
    // rate, channels, aspect, time base, and rotation.
    "s",
    "r",
    "fpsmax",
    "fps_mode",
    "vsync",
    "pix_fmt",
    "ar",
    "ac",
    "ch_layout",
    "channel_layout",
    "apad",
    "aspect",
    "sar",
    "enc_time_base",
    "time_base",
    "display_rotation",
    // The quality control and the bitrates, which the quality kind and the audio bitrate set.
    "b",
    "ab",
    "crf",
    "cq",
    "q",
    "qscale",
    "aq",
    "global_quality",
    // The length of the output and the number of frames, which the success checks count.
    "t",
    "to",
    "ss",
    "sseof",
    "fs",
    "frames",
    "vframes",
    "aframes",
    "dframes",
    "shortest_buf_duration",
    "frame_drop_threshold",
    // The inputs and their timestamps, which the cut relies on.
    "itsoffset",
    "itsscale",
    "stream_loop",
    "readrate",
    "readrate_initial_burst",
    "readrate_catchup",
    "seek_timestamp",
    "isync",
    "dts_delta_threshold",
    "dts_error_threshold",
    "copytb",
    "reinit_filter",
    "drop_changed",
    // The process: its log, its progress report, its time limit, and its exit status.
    "loglevel",
    "v",
    "progress",
    "stats_period",
    "timelimit",
    "max_error_rate",
    // Files beside the output, and files of options.
    "pass",
    "passlogfile",
    "vstats_file",
    "vstats_version",
    "stats_enc_pre",
    "stats_enc_post",
    "stats_mux_pre",
    "stats_enc_pre_fmt",
    "stats_enc_post_fmt",
    "stats_mux_pre_fmt",
    "print_graphs_file",
    "print_graphs_format",
    "sdp_file",
    "dump_attachment",
    "pre",
    "apre",
    "vpre",
    "spre",
    "fpre",
    // The muxer and the packets: muxer flags, metadata, and bitstream filters, which can
    // rewrite timestamps or drop packets after the encoder.
    "movflags",
    "metadata",
    "bsf",
];

// A fourth private copy of the JavaScript `Number.MAX_SAFE_INTEGER` bound. `project/mod.rs`,
// `commands/project.rs`, and `commands/media.rs` each already hold their own; ADR 009 caps a
// commit to one refactor, and hoisting this constant to a shared location is not this
// milestone's refactor.
const JAVASCRIPT_MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

/// The application settings document, `<app_data>/settings.json` at
/// [`CURRENT_SCHEMA_VERSION`].
///
/// `ffmpeg_path` and `active_preset_id` are absent from the JSON, never `null`, when they
/// hold no value; see ADR 013. A read still accepts an explicit `null` for either, because
/// `#[serde(default)]` on an `Option` field also accepts a `null` on the wire.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Settings {
    /// The schema version this document claims. Must equal [`CURRENT_SCHEMA_VERSION`] to
    /// pass [`validate_settings`]. [`load`] reads a document at
    /// [`FIRST_RELEASE_SCHEMA_VERSION`], [`SECOND_RELEASE_SCHEMA_VERSION`],
    /// [`THIRD_RELEASE_SCHEMA_VERSION`] or [`FOURTH_RELEASE_SCHEMA_VERSION`] and returns it at the
    /// current version.
    pub schema_version: u32,
    /// The compare-and-swap token [`save`] uses to refuse a save built on a document another
    /// process has already replaced; see ADR 013.
    ///
    /// This is a counter, not a format version. [`validate_settings`] accepts every value:
    /// no revision is invalid. [`SETTINGS_LOCK`] is per-process and therefore cannot order
    /// two processes' writes, so [`save`] compares the revision the caller's document carried
    /// on disk against the revision the file holds now, and writes that value plus one.
    ///
    /// `#[serde(default)]` reads a document written before this field existed as revision 0,
    /// which is also what [`defaults::seeded_settings`] carries, so the first save over such a
    /// file compares 0 against 0 and succeeds. The key is always serialized -- no
    /// `skip_serializing_if` -- so every save from the second onward compares a value that was
    /// really written.
    ///
    /// [`reset`] renames the file aside and writes fresh seeds, but it carries the revision the
    /// moved-aside document held forward, so the count continues across a reset rather than
    /// restarting at 1. It has to: a value the file can hold twice is a value a stale holder
    /// can meet again, and the comparison would accept it.
    ///
    /// One case a counter cannot close: a file deleted outside the application. The next
    /// process creates a file at revision 1, and a copy of QuipClip still holding a document
    /// from revision 1 of the deleted file would be accepted. Closing that needs a per-file
    /// instance nonce, which this field is not; see ADR 013.
    ///
    /// `u32`, not `u64`: the whole range sits inside the JavaScript safe-integer bound, so
    /// this crosses the command boundary as a plain JSON number and needs no canonical-string
    /// encoding of the kind `Pts` requires.
    #[serde(default)]
    pub revision: u32,
    /// An explicit ffmpeg location the user configured, ahead of every other entry in the
    /// ADR 005 resolution order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ffmpeg_path: Option<String>,
    /// The user's export presets, in display order.
    pub presets: Vec<Preset>,
    /// The id of the preset the interface currently has selected, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_preset_id: Option<String>,
}

/// One export preset: an identity, a container, the default streams, two encoder names, four
/// audio output settings, a quality control, three video output settings, and two lists of
/// encoder options.
///
/// The three audio fields arrived with ADR 023, after documents without them already existed.
/// Each one therefore reads an absent key as the behaviour from before ADR 023 -- no `-b:a`,
/// 48000 Hz, stereo -- so an older document renders the same command line as before, byte for
/// byte, and the schema version stayed 1.
///
/// The pixel format and the two option lists arrived with schema version 2, after the first
/// release; see [`CURRENT_SCHEMA_VERSION`]. A version-1 document holds none of them, and each
/// one reads an absent key as the value that keeps the export of version 1.
///
/// The audio gain arrived with schema version 3 (ADR 054). A version-1 or version-2 document does
/// not hold it, and the absent key reads as 0, which keeps the export of those versions.
///
/// The default of the Adjust switch arrived with schema version 4 (ADR 080). An earlier document
/// does not hold it, and the absent key reads as false, which keeps the switch off as before.
///
/// The default of the stream switches arrived with schema version 5 (ADR 087). An earlier
/// document does not hold it, and the absent key reads as [`ExportStreams::VideoAndAudio`], which
/// keeps both switches on as before.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Preset {
    /// A stable identifier that [`Settings::active_preset_id`] references.
    pub id: String,
    /// The display name. Duplicates across presets are legal; the id disambiguates.
    pub name: String,
    /// The output container. The render layer of ADR 004 selects a muxer from this value.
    pub container: Container,
    /// The streams that the switches of the export setup step start with for this preset (ADR
    /// 087): the three values of the `streams` field of an export request (ADR 036). One value,
    /// not two booleans, so a preset cannot hold a default with both streams off.
    ///
    /// Rust deserializes and checks this field wherever it reads a preset: the settings file, and
    /// the requests of an export, of the test of a preset (ADR 041) and of a loudness
    /// measurement. No plan or command reads it. The export plan uses the top-level `streams` of
    /// the request, which can differ: an `audioOnly` preset with the video turned on sends
    /// `defaultStreams: "audioOnly"` and `streams: "videoAndAudio"`. The preset holds the
    /// settings of both streams whatever its default, because the step can turn on a stream
    /// that the default leaves off.
    ///
    /// A read refuses an unknown string, as for [`Self::container`]. An absent key reads as
    /// [`ExportStreams::VideoAndAudio`]. A save always writes the key.
    #[serde(default = "default_streams")]
    pub default_streams: ExportStreams,
    /// The ffmpeg video encoder name, validated to reach `-c:v` as a codec name only.
    pub video_encoder: String,
    /// The ffmpeg audio encoder name, validated to reach `-c:a` as a codec name only.
    pub audio_encoder: String,
    /// The audio bitrate, in **kilobits per second**, or `None` to leave the audio encoder at
    /// its own default. Valid range [`MIN_AUDIO_BITRATE_KBPS`]`..=`[`MAX_AUDIO_BITRATE_KBPS`].
    ///
    /// The key is absent from the JSON, never `null`, when this holds no value, as for
    /// [`Settings::ffmpeg_path`]. Rust does not know which encoders are lossless (ADR 023): the
    /// renderer writes `-b:a` whenever this holds a value, and the editor clears it for `flac`
    /// and `alac`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_bitrate: Option<u32>,
    /// The output sample rate: the source audio stream's own rate, or an explicit rate.
    ///
    /// Always serialized. An absent key reads as 48000 Hz, the rate ADR 014 fixed before this
    /// field existed; see [`AudioSampleRateSetting`]'s `Default`.
    #[serde(default)]
    pub audio_sample_rate: AudioSampleRateSetting,
    /// The output channel layout: the source audio stream's own layout, stereo, or mono.
    ///
    /// Always serialized. An absent key reads as stereo, the layout ADR 014 fixed before this
    /// field existed; see [`AudioChannels`]'s `Default`.
    #[serde(default)]
    pub audio_channels: AudioChannels,
    /// The gain the export applies to the joined audio, in **tenths of a decibel**: `-10` is
    /// -1.0 dB. Valid range [`MIN_AUDIO_GAIN_TENTHS_DB`]`..=`[`MAX_AUDIO_GAIN_TENTHS_DB`].
    ///
    /// An integer, so that the value and the filter text that the renderer makes from it are
    /// exact (ADR 002 keeps floats out of the documents). 0 adds no filter, and the command line
    /// stays the same as without this field. An export that copies the source audio (ADR 048)
    /// applies no gain, as it applies no other audio setting of the preset (ADR 023).
    ///
    /// An absent key reads as 0. A save always writes the key.
    #[serde(default)]
    pub audio_gain_tenths_db: i32,
    /// True when the export setup step turns its Adjust switch on for this preset (ADR 080). The
    /// switch measures the audio of the export and fills a gain that brings the true peak to
    /// -1 dBTP or below (ADR 061).
    ///
    /// Rust does not read this field. It changes no command of an export or of the test of a
    /// preset (ADR 041): the request of an export carries the gain that the step filled, not
    /// this field (ADR 061).
    ///
    /// An absent key reads as false. A save always writes the key.
    #[serde(default)]
    pub adjust_audio_gain_by_default: bool,
    /// The quality control and its value.
    pub quality: Quality,
    /// The output resolution: the source resolution, or an explicit width and height.
    pub resolution: ResolutionSetting,
    /// The output frame rate: the source frame rate, or an explicit rational rate.
    pub frame_rate: FrameRateSetting,
    /// The pixel format of the output video, as ffmpeg names it: 1 to
    /// [`MAX_PIXEL_FORMAT_CHARS`] characters from `[a-z0-9_]`.
    ///
    /// Each video chain of the graph converts its pictures to this format (ADR 096), and the
    /// renderer also writes `-pix_fmt <format>` after `-c:v`, so that ffmpeg warns when the
    /// encoder cannot take the format. That warning shows only in a run at warning level, such as
    /// the test of a preset; the export runs at error level. The settings module does not know
    /// which formats an encoder takes, for the reason ADR 013 gives about quality ranges.
    ///
    /// An absent key reads as [`DEFAULT_PIXEL_FORMAT`]. A save always writes the key.
    #[serde(default = "default_pixel_format")]
    pub pixel_format: String,
    /// Encoder options for the video stream, in the order the renderer writes them.
    ///
    /// The renderer writes each one as `-<name>:v <value>`, after the flags it writes for the
    /// video stream itself; see [`PresetOption`] for the rules each entry follows. An absent
    /// key reads as no options. A save always writes the key.
    #[serde(default)]
    pub video_options: Vec<PresetOption>,
    /// Encoder options for the audio stream, written as `-<name>:a <value>` after the flags
    /// the renderer writes for the audio stream. The rules of [`Self::video_options`] apply.
    #[serde(default)]
    pub audio_options: Vec<PresetOption>,
}

/// The value an absent `pixelFormat` key reads as. A function, because `#[serde(default)]`
/// needs one to build a `String`.
fn default_pixel_format() -> String {
    DEFAULT_PIXEL_FORMAT.to_owned()
}

/// The value an absent `defaultStreams` key reads as: both streams, the start of the switches
/// before ADR 087. A function, because [`ExportStreams`] has no `Default`: the `streams` field
/// of an export request must stay required.
const fn default_streams() -> ExportStreams {
    ExportStreams::VideoAndAudio
}

/// One encoder option of a preset: a name, without its leading `-`, and its value.
///
/// The renderer writes it as two arguments, the flag `-<name>:v` or `-<name>:a` and the
/// value; see [`PresetOption::flag`]. [`validate_settings`] enforces the rules that keep that
/// shape safe:
///
/// - The name holds 1 to [`MAX_OPTION_NAME_CHARS`] characters. It starts with an ASCII letter,
///   and then holds only ASCII letters, digits, `_`, `.`, and `-`. The rule refuses a `:`,
///   which would change the stream specifier, and a `/`, because FFmpeg 7.0 and later read the
///   value of `-/<name>` from a file.
/// - The name is not in [`DENIED_OPTION_NAMES`].
/// - The value holds 1 to [`MAX_OPTION_VALUE_CHARS`] characters, and no NUL, CR, LF or `"`,
///   and it does not end in `\`.
///
/// No shell is involved, so the value reaches ffmpeg as one argument whatever it holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PresetOption {
    /// The option name, without its leading `-` and without a stream specifier.
    pub name: String,
    /// The option value, verbatim.
    pub value: String,
}

impl PresetOption {
    /// The flag argument the renderer writes for this option on `stream`: `-<name>:v` or
    /// `-<name>:a`.
    ///
    /// The specifier keeps a video option off the audio encoder, and an audio option off the
    /// video encoder, because ffmpeg applies a scoped encoder option to the matching streams
    /// only.
    #[must_use]
    pub fn flag(&self, stream: OptionStream) -> String {
        format!("-{}:{}", self.name, stream.specifier())
    }

    /// The bytes this option adds to the command line on `stream`: the flag and the value,
    /// without the separators and quotes the operating system adds around each argument.
    ///
    /// [`MAX_PRESET_OPTION_BYTES`] bounds the sum of this value over both lists of a preset.
    #[must_use]
    pub fn rendered_bytes(&self, stream: OptionStream) -> usize {
        self.flag(stream).len() + self.value.len()
    }
}

/// The stream that one list of [`PresetOption`] values applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionStream {
    Video,
    Audio,
}

impl OptionStream {
    /// The stream specifier the renderer appends to each option name.
    #[must_use]
    pub const fn specifier(self) -> &'static str {
        match self {
            Self::Video => "v",
            Self::Audio => "a",
        }
    }

    /// The wire name of the preset field that holds the list for this stream.
    const fn field(self) -> &'static str {
        match self {
            Self::Video => "videoOptions",
            Self::Audio => "audioOptions",
        }
    }
}

impl fmt::Display for OptionStream {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.field())
    }
}

/// The output container. The set is closed: the render layer of ADR 004 selects a muxer
/// from this value, and an open set would let an unmuxable value reach it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Container {
    Mp4,
    Mov,
    Mkv,
}

/// A preset's quality control: a kind and the value that kind interprets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Quality {
    pub kind: QualityKind,
    /// The value `kind` interprets. Always non-negative on the wire: a negative value is a
    /// JSON type error, not a [`SettingsValidationError`], and `u32` already fits inside the
    /// JavaScript safe-integer range, so it needs no extra range check of its own.
    pub value: u32,
}

/// The strategy a preset's [`Quality`] uses to control output size or fidelity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QualityKind {
    /// Constant Rate Factor: lower is higher quality. Valid range `0..=63`.
    Crf,
    /// The constant quality of NVENC, written as `-cq <value> -b:v 0`. Valid range
    /// [`MIN_CONSTANT_QUALITY`]`..=`[`MAX_CONSTANT_QUALITY`].
    ///
    /// `-b:v 0` belongs to the kind: the NVENC encoders set a default bitrate of 2 Mbit/s, and
    /// that bitrate would cap the constant quality.
    Cq,
    /// A fixed bitrate, in **kilobits per second**. Valid range `1..=200_000`.
    Bitrate,
    /// An encoder-defined quality scale. Valid range `1..=100`.
    QualityScale,
}

/// The output resolution: the source video's own resolution, or an explicit width and
/// height.
///
/// The wire shape is the string `"source"` or an object of `w` and `h`. `Serialize` and
/// `Deserialize` are hand-written below with a `Visitor`, not `#[serde(untagged)]`: an
/// untagged enum buffers the value and, on a mismatch, reports "data did not match any
/// variant of untagged enum ...", naming neither the offending field nor the expected shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolutionSetting {
    /// Keep the source video's resolution; the string `"source"` on the wire.
    Source,
    /// Render at this explicit resolution.
    Custom(Resolution),
}

impl Serialize for ResolutionSetting {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match self {
            Self::Source => serializer.serialize_str("source"),
            Self::Custom(resolution) => resolution.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ResolutionSetting {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct ResolutionVisitor;

        impl<'de> de::Visitor<'de> for ResolutionVisitor {
            type Value = ResolutionSetting;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("the string \"source\" or an object with `w` and `h`")
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                if value == "source" {
                    Ok(ResolutionSetting::Source)
                } else {
                    Err(de::Error::invalid_value(de::Unexpected::Str(value), &self))
                }
            }

            fn visit_map<A>(self, map: A) -> Result<Self::Value, A::Error>
            where
                A: de::MapAccess<'de>,
            {
                Resolution::deserialize(de::value::MapAccessDeserializer::new(map))
                    .map(ResolutionSetting::Custom)
            }
        }

        deserializer.deserialize_any(ResolutionVisitor)
    }
}

/// The output frame rate: the source video's own frame rate, or an explicit rational rate.
///
/// The wire shape is the string `"source"` or an object of `n` and `d`, matching
/// [`ResolutionSetting`]'s hand-written `Visitor` approach and for the same reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameRateSetting {
    /// Keep the source video's frame rate; the string `"source"` on the wire.
    Source,
    /// Render at this explicit rational rate.
    Rate(Rational),
}

impl Serialize for FrameRateSetting {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match self {
            Self::Source => serializer.serialize_str("source"),
            Self::Rate(rate) => rate.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for FrameRateSetting {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct FrameRateVisitor;

        impl<'de> de::Visitor<'de> for FrameRateVisitor {
            type Value = FrameRateSetting;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("the string \"source\" or an object with `n` and `d`")
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                if value == "source" {
                    Ok(FrameRateSetting::Source)
                } else {
                    Err(de::Error::invalid_value(de::Unexpected::Str(value), &self))
                }
            }

            fn visit_map<A>(self, map: A) -> Result<Self::Value, A::Error>
            where
                A: de::MapAccess<'de>,
            {
                Rational::deserialize(de::value::MapAccessDeserializer::new(map))
                    .map(FrameRateSetting::Rate)
            }
        }

        deserializer.deserialize_any(FrameRateVisitor)
    }
}

/// The output sample rate: the source audio stream's own rate, or an explicit rate in hertz.
///
/// The wire shape is the string `"source"` or a JSON integer, matching
/// [`ResolutionSetting`]'s hand-written `Visitor` approach and for the same reason. The range
/// of [`Self::Fixed`] is not checked here: [`validate_settings`] reports it with the preset
/// index, as it does for every other range in this module.
///
/// `Default` is `Fixed(48000)`, not `Source`. It is what an absent `audioSampleRate` key reads
/// as, and 48000 is the rate every export used before ADR 023 made it a setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioSampleRateSetting {
    /// Keep the source audio stream's sample rate; the string `"source"` on the wire.
    Source,
    /// Resample to this explicit rate, in hertz. Valid range
    /// [`MIN_AUDIO_SAMPLE_RATE`]`..=`[`MAX_AUDIO_SAMPLE_RATE`].
    Fixed(u32),
}

impl Default for AudioSampleRateSetting {
    fn default() -> Self {
        Self::Fixed(LEGACY_AUDIO_SAMPLE_RATE)
    }
}

impl Serialize for AudioSampleRateSetting {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match self {
            Self::Source => serializer.serialize_str("source"),
            Self::Fixed(rate) => serializer.serialize_u32(*rate),
        }
    }
}

impl<'de> Deserialize<'de> for AudioSampleRateSetting {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct AudioSampleRateVisitor;

        impl<'de> de::Visitor<'de> for AudioSampleRateVisitor {
            type Value = AudioSampleRateSetting;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("the string \"source\" or an integer sample rate in hertz")
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                if value == "source" {
                    Ok(AudioSampleRateSetting::Source)
                } else {
                    Err(de::Error::invalid_value(de::Unexpected::Str(value), &self))
                }
            }

            fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                u32::try_from(value)
                    .map(AudioSampleRateSetting::Fixed)
                    .map_err(|_| de::Error::invalid_value(de::Unexpected::Unsigned(value), &self))
            }

            // serde_json reports a negative integer here and a non-negative one through
            // `visit_u64`, but another deserializer may report either sign here.
            fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                u32::try_from(value)
                    .map(AudioSampleRateSetting::Fixed)
                    .map_err(|_| de::Error::invalid_value(de::Unexpected::Signed(value), &self))
            }
        }

        deserializer.deserialize_any(AudioSampleRateVisitor)
    }
}

/// The output channel layout: the source audio stream's own layout, stereo, or mono.
///
/// `Source` keeps the source layout, so a 5.1 source stays 5.1 through an encoder that accepts
/// it; ADR 023 measurement 3 found that ffmpeg itself mixes down in front of an encoder that
/// does not. `Default` is `Stereo`, not `Source`, for the reason [`AudioSampleRateSetting`]
/// gives: it is what an absent `audioChannels` key reads as.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AudioChannels {
    /// Keep the source audio stream's channel layout.
    Source,
    /// Mix to two channels.
    #[default]
    Stereo,
    /// Mix to one channel.
    Mono,
}

/// Which of a [`Preset`]'s two encoder-name fields failed validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresetField {
    VideoEncoder,
    AudioEncoder,
}

impl fmt::Display for PresetField {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::VideoEncoder => "videoEncoder",
            Self::AudioEncoder => "audioEncoder",
        };
        formatter.write_str(name)
    }
}

impl fmt::Display for QualityKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::Crf => "crf",
            Self::Cq => "cq",
            Self::Bitrate => "bitrate",
            Self::QualityScale => "qualityScale",
        };
        formatter.write_str(name)
    }
}

/// A structurally valid settings document whose values violate an ADR 013 invariant.
#[derive(Debug, Clone, PartialEq)]
pub enum SettingsValidationError {
    SchemaVersion {
        found: u32,
        expected: u32,
    },
    TooManyPresets {
        count: usize,
    },
    EmptyPresetId {
        index: usize,
    },
    DuplicatePresetId {
        index: usize,
    },
    EmptyPresetName {
        index: usize,
    },
    PresetNameTooLong {
        index: usize,
        chars: usize,
    },
    /// The render layer of ADR 004 builds `-c:v <name>` (or `-c:a <name>`) with no shell in
    /// between, so a name outside `[0-9A-Za-z_.-]`, or one that does not start with an
    /// alphanumeric character, could reach ffmpeg as an extra argument rather than as a
    /// codec name. This is why the frontend cannot be trusted with an encoder name: Rust
    /// validates it here instead.
    InvalidEncoderName {
        index: usize,
        field: PresetField,
    },
    AudioBitrateOutOfRange {
        index: usize,
        value: u32,
    },
    AudioSampleRateOutOfRange {
        index: usize,
        value: u32,
    },
    AudioGainOutOfRange {
        index: usize,
        value: i32,
    },
    QualityOutOfRange {
        index: usize,
        kind: QualityKind,
        value: u32,
    },
    InvalidResolution {
        index: usize,
    },
    InvalidFrameRate {
        index: usize,
    },
    /// [`Preset::pixel_format`] is empty, longer than [`MAX_PIXEL_FORMAT_CHARS`], or holds a
    /// character outside `[a-z0-9_]`. The graph writes the name into a filter, so a `:`, `,`,
    /// `;`, or `[` would change the graph.
    InvalidPixelFormat {
        index: usize,
    },
    /// One option list of the preset at `index` holds more than [`MAX_PRESET_OPTIONS`]
    /// entries.
    TooManyOptions {
        index: usize,
        stream: OptionStream,
        count: usize,
    },
    /// The name of option `option` breaks the character rule of [`PresetOption`].
    InvalidOptionName {
        index: usize,
        stream: OptionStream,
        option: usize,
    },
    /// The name of option `option` is in [`DENIED_OPTION_NAMES`].
    DeniedOptionName {
        index: usize,
        stream: OptionStream,
        option: usize,
    },
    /// The name of option `option` repeats the name of an earlier option of the same list.
    DuplicateOptionName {
        index: usize,
        stream: OptionStream,
        option: usize,
    },
    /// The value of option `option` is empty, longer than [`MAX_OPTION_VALUE_CHARS`], holds a
    /// NUL, a CR, an LF or a `"`, or ends in `\`.
    InvalidOptionValue {
        index: usize,
        stream: OptionStream,
        option: usize,
    },
    /// The two option lists of the preset at `index` render more than
    /// [`MAX_PRESET_OPTION_BYTES`]. `stream` names the list whose option passed the limit.
    OptionsTooLong {
        index: usize,
        stream: OptionStream,
        bytes: usize,
    },
    UnsafeInteger {
        field: String,
        value: i128,
    },
    UnknownActivePreset {
        preset_id: String,
    },
    InvalidFfmpegPath,
}

impl fmt::Display for SettingsValidationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SchemaVersion { found, expected } => write!(
                formatter,
                "schemaVersion must be {expected} when saving, but was {found}"
            ),
            Self::TooManyPresets { count } => write!(
                formatter,
                "presets holds {count} entries, more than the {MAX_PRESETS} allowed"
            ),
            Self::EmptyPresetId { index } => write!(formatter, "presets[{index}].id is empty"),
            Self::DuplicatePresetId { index } => {
                write!(formatter, "presets[{index}].id is duplicated")
            }
            Self::EmptyPresetName { index } => {
                write!(formatter, "presets[{index}].name is blank")
            }
            Self::PresetNameTooLong { index, chars } => write!(
                formatter,
                "presets[{index}].name holds {chars} characters, more than the {MAX_PRESET_NAME_CHARS} allowed"
            ),
            Self::InvalidEncoderName { index, field } => write!(
                formatter,
                "presets[{index}].{field} is not a valid encoder name"
            ),
            Self::AudioBitrateOutOfRange { index, value } => write!(
                formatter,
                "presets[{index}].audioBitrate {value} is out of range {MIN_AUDIO_BITRATE_KBPS}..={MAX_AUDIO_BITRATE_KBPS}"
            ),
            Self::AudioSampleRateOutOfRange { index, value } => write!(
                formatter,
                "presets[{index}].audioSampleRate {value} is out of range {MIN_AUDIO_SAMPLE_RATE}..={MAX_AUDIO_SAMPLE_RATE}"
            ),
            Self::AudioGainOutOfRange { index, value } => write!(
                formatter,
                "presets[{index}].audioGainTenthsDb {value} is out of range {MIN_AUDIO_GAIN_TENTHS_DB}..={MAX_AUDIO_GAIN_TENTHS_DB}"
            ),
            Self::QualityOutOfRange { index, kind, value } => write!(
                formatter,
                "presets[{index}].quality.value {value} is out of range for {kind}"
            ),
            Self::InvalidResolution { index } => {
                write!(formatter, "presets[{index}].resolution is invalid")
            }
            Self::InvalidFrameRate { index } => {
                write!(formatter, "presets[{index}].frameRate is invalid")
            }
            Self::InvalidPixelFormat { index } => {
                write!(formatter, "presets[{index}].pixelFormat is not a valid pixel format name")
            }
            Self::TooManyOptions {
                index,
                stream,
                count,
            } => write!(
                formatter,
                "presets[{index}].{stream} holds {count} entries, more than the {MAX_PRESET_OPTIONS} allowed"
            ),
            Self::InvalidOptionName {
                index,
                stream,
                option,
            } => write!(
                formatter,
                "presets[{index}].{stream}[{option}].name is not a valid option name"
            ),
            Self::DeniedOptionName {
                index,
                stream,
                option,
            } => write!(
                formatter,
                "presets[{index}].{stream}[{option}].name names an option QuipClip does not accept"
            ),
            Self::DuplicateOptionName {
                index,
                stream,
                option,
            } => write!(
                formatter,
                "presets[{index}].{stream}[{option}].name repeats an earlier option"
            ),
            Self::InvalidOptionValue {
                index,
                stream,
                option,
            } => write!(
                formatter,
                "presets[{index}].{stream}[{option}].value is empty, too long, or holds a line break or a NUL"
            ),
            Self::OptionsTooLong {
                index,
                stream,
                bytes,
            } => write!(
                formatter,
                "presets[{index}].{stream} takes the options of the preset to {bytes} bytes, more than the {MAX_PRESET_OPTION_BYTES} allowed"
            ),
            Self::UnsafeInteger { field, value } => write!(
                formatter,
                "{field} value {value} is outside the JavaScript safe integer range"
            ),
            Self::UnknownActivePreset { preset_id } => write!(
                formatter,
                "activePresetId {preset_id:?} does not name a preset"
            ),
            Self::InvalidFfmpegPath => write!(formatter, "ffmpegPath is invalid"),
        }
    }
}

impl Error for SettingsValidationError {}

/// Validate a settings document against every ADR 013 invariant serde's types do not already
/// enforce.
///
/// Structural correctness -- field presence, camelCase keys, the `"source"` keyword shapes,
/// and a positive rational denominator -- is already guaranteed by the time a `Settings`
/// value exists, because deserialization rejects a structurally invalid document before this
/// function ever runs. This function checks what remains: the schema version, preset id and
/// name shape, the encoder-name security rule, the audio bitrate, sample rate and gain ranges, the
/// quality and resolution ranges, the safe-integer bounds on a custom frame rate, the pixel
/// format name, the rules of each encoder option and the limits of the two option lists, and
/// the two cross-references
/// (`active_preset_id` naming a preset, and every preset id being unique).
///
/// [`Settings::revision`] is deliberately not checked. It is a compare-and-swap counter, not a
/// format version, so no value of it is invalid; [`save`] is what compares it.
pub fn validate_settings(settings: &Settings) -> Result<(), SettingsValidationError> {
    if settings.schema_version != CURRENT_SCHEMA_VERSION {
        return Err(SettingsValidationError::SchemaVersion {
            found: settings.schema_version,
            expected: CURRENT_SCHEMA_VERSION,
        });
    }
    if settings.presets.len() > MAX_PRESETS {
        return Err(SettingsValidationError::TooManyPresets {
            count: settings.presets.len(),
        });
    }

    let mut preset_ids = HashSet::new();
    for (index, preset) in settings.presets.iter().enumerate() {
        if preset.id.trim().is_empty() {
            return Err(SettingsValidationError::EmptyPresetId { index });
        }
        if !preset_ids.insert(preset.id.as_str()) {
            return Err(SettingsValidationError::DuplicatePresetId { index });
        }

        let trimmed_name = preset.name.trim();
        if trimmed_name.is_empty() {
            return Err(SettingsValidationError::EmptyPresetName { index });
        }
        let name_chars = trimmed_name.chars().count();
        if name_chars > MAX_PRESET_NAME_CHARS {
            return Err(SettingsValidationError::PresetNameTooLong {
                index,
                chars: name_chars,
            });
        }

        if !is_valid_encoder_name(&preset.video_encoder) {
            return Err(SettingsValidationError::InvalidEncoderName {
                index,
                field: PresetField::VideoEncoder,
            });
        }
        if !is_valid_encoder_name(&preset.audio_encoder) {
            return Err(SettingsValidationError::InvalidEncoderName {
                index,
                field: PresetField::AudioEncoder,
            });
        }

        // ADR 023 bounds both audio values for the reason ADR 013 gives about quality ranges:
        // the bounds stop a fault in the interface from storing a value no encoder can use.
        // They are not narrowed for each encoder, because a preset can name an encoder this
        // machine does not have.
        if let Some(bitrate) = preset.audio_bitrate {
            if !(MIN_AUDIO_BITRATE_KBPS..=MAX_AUDIO_BITRATE_KBPS).contains(&bitrate) {
                return Err(SettingsValidationError::AudioBitrateOutOfRange {
                    index,
                    value: bitrate,
                });
            }
        }
        if let AudioSampleRateSetting::Fixed(rate) = preset.audio_sample_rate {
            if !(MIN_AUDIO_SAMPLE_RATE..=MAX_AUDIO_SAMPLE_RATE).contains(&rate) {
                return Err(SettingsValidationError::AudioSampleRateOutOfRange {
                    index,
                    value: rate,
                });
            }
        }
        // The gain bounds are the range ADR 054 sets. They also keep the filter text at most 7
        // bytes (`-20.0dB`) for the command-line budget of ADR 014.
        if !(MIN_AUDIO_GAIN_TENTHS_DB..=MAX_AUDIO_GAIN_TENTHS_DB)
            .contains(&preset.audio_gain_tenths_db)
        {
            return Err(SettingsValidationError::AudioGainOutOfRange {
                index,
                value: preset.audio_gain_tenths_db,
            });
        }

        if !is_valid_quality(preset.quality) {
            return Err(SettingsValidationError::QualityOutOfRange {
                index,
                kind: preset.quality.kind,
                value: preset.quality.value,
            });
        }

        if let ResolutionSetting::Custom(resolution) = preset.resolution {
            if !(1..=MAX_RESOLUTION_DIMENSION).contains(&resolution.w)
                || !(1..=MAX_RESOLUTION_DIMENSION).contains(&resolution.h)
            {
                return Err(SettingsValidationError::InvalidResolution { index });
            }
        }

        if let FrameRateSetting::Rate(rate) = preset.frame_rate {
            validate_safe_integer(
                &format!("presets[{index}].frameRate.n"),
                i128::from(rate.num()),
            )?;
            validate_safe_integer(
                &format!("presets[{index}].frameRate.d"),
                i128::from(rate.den()),
            )?;
            if rate.num() <= 0 {
                return Err(SettingsValidationError::InvalidFrameRate { index });
            }
        }

        if !is_valid_pixel_format(&preset.pixel_format) {
            return Err(SettingsValidationError::InvalidPixelFormat { index });
        }

        validate_options(index, OptionStream::Video, &preset.video_options)?;
        validate_options(index, OptionStream::Audio, &preset.audio_options)?;
        let video_bytes = option_list_bytes(OptionStream::Video, &preset.video_options);
        let bytes = video_bytes + option_list_bytes(OptionStream::Audio, &preset.audio_options);
        if bytes > MAX_PRESET_OPTION_BYTES {
            // The renderer writes the video options first, so the audio list passes the limit
            // unless the video list already does on its own.
            let stream = if video_bytes > MAX_PRESET_OPTION_BYTES {
                OptionStream::Video
            } else {
                OptionStream::Audio
            };
            return Err(SettingsValidationError::OptionsTooLong {
                index,
                stream,
                bytes,
            });
        }
    }

    if let Some(active_preset_id) = &settings.active_preset_id {
        if !preset_ids.contains(active_preset_id.as_str()) {
            return Err(SettingsValidationError::UnknownActivePreset {
                preset_id: active_preset_id.clone(),
            });
        }
    }

    if let Some(ffmpeg_path) = &settings.ffmpeg_path {
        if ffmpeg_path.trim().is_empty() || ffmpeg_path.contains('\0') {
            return Err(SettingsValidationError::InvalidFfmpegPath);
        }
    }

    Ok(())
}

/// Validate one preset by the rules that [`validate_settings`] applies to each preset of a
/// document.
///
/// The check runs on a document that holds this preset alone, so the rules between presets
/// (unique ids, the active id) have nothing else to compare. An error names the preset at index
/// 0. The preset test of ADR 041 and the export (which carries its preset in the request, ADR
/// 049) check a preset that may not be saved, with this function.
pub fn validate_preset(preset: &Preset) -> Result<(), SettingsValidationError> {
    validate_settings(&Settings {
        schema_version: CURRENT_SCHEMA_VERSION,
        revision: 0,
        ffmpeg_path: None,
        presets: vec![preset.clone()],
        active_preset_id: None,
    })
}

/// Check an encoder name against the ADR 013 character rule: 1 to
/// [`MAX_ENCODER_NAME_CHARS`] characters from `[0-9A-Za-z_.-]`, starting with an
/// alphanumeric character.
fn is_valid_encoder_name(name: &str) -> bool {
    let char_count = name.chars().count();
    if !(1..=MAX_ENCODER_NAME_CHARS).contains(&char_count) {
        return false;
    }
    let starts_alphanumeric = name
        .chars()
        .next()
        .is_some_and(|first| first.is_ascii_alphanumeric());
    starts_alphanumeric
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// Check a quality value against the range its kind defines.
fn is_valid_quality(quality: Quality) -> bool {
    match quality.kind {
        QualityKind::Crf => quality.value <= 63,
        QualityKind::Cq => (MIN_CONSTANT_QUALITY..=MAX_CONSTANT_QUALITY).contains(&quality.value),
        QualityKind::Bitrate => (1..=200_000).contains(&quality.value),
        QualityKind::QualityScale => (1..=100).contains(&quality.value),
    }
}

/// Check a pixel format name: 1 to [`MAX_PIXEL_FORMAT_CHARS`] characters from `[a-z0-9_]`,
/// the characters of every name `ffmpeg -pix_fmts` lists.
fn is_valid_pixel_format(name: &str) -> bool {
    (1..=MAX_PIXEL_FORMAT_CHARS).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

/// Check an option name against the character rule of [`PresetOption`]: an ASCII letter, then
/// up to [`MAX_OPTION_NAME_CHARS`]` - 1` ASCII letters, digits, `_`, `.`, or `-`.
///
/// Every character of a valid name is ASCII, so the byte length is the character count.
fn is_valid_option_name(name: &str) -> bool {
    (1..=MAX_OPTION_NAME_CHARS).contains(&name.len())
        && name
            .bytes()
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

/// Check an option value: 1 to [`MAX_OPTION_VALUE_CHARS`] characters, with no NUL, CR, LF or
/// `"`, and no `\` at its end.
///
/// A NUL cannot cross into a process argument at all. A line break is refused so that the
/// option lists, shown as text, keep each option on one line. The last two rules keep the
/// command line budget exact on Windows: there the argument quoting writes each `"` as `\"`
/// and doubles the backslashes in front of it, and it doubles the backslashes at the end of an
/// argument that it puts in quotes. Without a `"` and a final `\`, an argument costs its
/// bytes plus at most three, which is what `command_line_length` counts. No encoder setting
/// needs either character, and a parameter string takes its own separators.
fn is_valid_option_value(value: &str) -> bool {
    (1..=MAX_OPTION_VALUE_CHARS).contains(&value.chars().count())
        && !value.contains(['\0', '\r', '\n', '"'])
        && !value.ends_with('\\')
}

/// Check one option list of the preset at `index`: its length, then each entry in order.
fn validate_options(
    index: usize,
    stream: OptionStream,
    options: &[PresetOption],
) -> Result<(), SettingsValidationError> {
    if options.len() > MAX_PRESET_OPTIONS {
        return Err(SettingsValidationError::TooManyOptions {
            index,
            stream,
            count: options.len(),
        });
    }
    let mut names = HashSet::new();
    for (option_index, option) in options.iter().enumerate() {
        if !is_valid_option_name(&option.name) {
            return Err(SettingsValidationError::InvalidOptionName {
                index,
                stream,
                option: option_index,
            });
        }
        if DENIED_OPTION_NAMES.contains(&option.name.as_str()) {
            return Err(SettingsValidationError::DeniedOptionName {
                index,
                stream,
                option: option_index,
            });
        }
        if !names.insert(option.name.as_str()) {
            return Err(SettingsValidationError::DuplicateOptionName {
                index,
                stream,
                option: option_index,
            });
        }
        if !is_valid_option_value(&option.value) {
            return Err(SettingsValidationError::InvalidOptionValue {
                index,
                stream,
                option: option_index,
            });
        }
    }
    Ok(())
}

/// The bytes one option list adds to the command line on `stream`; see
/// [`PresetOption::rendered_bytes`].
fn option_list_bytes(stream: OptionStream, options: &[PresetOption]) -> usize {
    options
        .iter()
        .map(|option| option.rendered_bytes(stream))
        .sum()
}

/// Reject a value outside the JavaScript safe-integer range, mirroring `project`'s
/// `UnsafeInteger` treatment.
fn validate_safe_integer(field: &str, value: i128) -> Result<(), SettingsValidationError> {
    let bound = i128::from(JAVASCRIPT_MAX_SAFE_INTEGER);
    if !(-bound..=bound).contains(&value) {
        return Err(SettingsValidationError::UnsafeInteger {
            field: field.to_owned(),
            value,
        });
    }
    Ok(())
}

/// The settings file's name inside the application data directory; see ADR 013.
pub const SETTINGS_FILE_NAME: &str = "settings.json";

/// The fixed backup name [`reset`] moves a damaged settings file to.
///
/// ADR 013 uses one fixed name rather than a timestamped one, so a machine that gets reset
/// repeatedly does not accumulate an unbounded number of backup files in the application data
/// directory; each reset simply overwrites the previous backup.
pub const INVALID_SETTINGS_FILE_NAME: &str = "settings.invalid.json";

/// A failure to read, validate, or save the settings document.
///
/// This mirrors [`crate::project::ProjectFileError`] with one addition, [`Self::Unreadable`]:
/// ADR 013 requires [`save`] to refuse to overwrite a settings file it cannot read back, so
/// that a transient or partial read failure never masks the loss of an entire preset library.
#[derive(Debug)]
pub enum SettingsFileError {
    Io(io::Error),
    Json(serde_json::Error),
    Validation(SettingsValidationError),
    FutureSchemaVersion {
        found: u64,
        supported: u32,
    },
    /// [`save`] refused to write because the file that already exists at the destination
    /// could not be read back. The bytes on disk are left exactly as they were.
    Unreadable,
    /// [`save`] refused to write because the document the caller edited is no longer the
    /// document on disk: another window or another QuipClip process saved in between. The
    /// bytes on disk are left exactly as they were, so the other change is not lost.
    ///
    /// `expected` is the revision the caller's document carried, and `found` is the revision
    /// the file holds now. Both are a Rust-side diagnostic: the command layer drops them, the
    /// way serde's message is dropped for [`Self::Json`], because the only recovery is to
    /// reload and re-apply the edit and no number changes that.
    Conflict {
        expected: u32,
        found: u32,
    },
    /// [`reset`] failed to rename the existing settings file to [`INVALID_SETTINGS_FILE_NAME`]
    /// before writing fresh seeds, for a reason other than the file being absent.
    ///
    /// This is kept separate from [`Self::Io`] so that `commands::settings::map_reset_error`
    /// can report a rename failure as `backupFailed` while every other I/O failure `reset` can
    /// raise -- inside the `save_locked` call that follows a successful rename -- goes through
    /// the same `permissionDenied`/`readFailed`/`writeFailed` mapping every other command uses.
    Backup(io::Error),
}

impl fmt::Display for SettingsFileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "settings file I/O failed: {error}"),
            Self::Json(error) => write!(formatter, "settings JSON is invalid: {error}"),
            Self::Validation(error) => write!(formatter, "settings values are invalid: {error}"),
            Self::FutureSchemaVersion { found, supported } => write!(
                formatter,
                "settings schema version {found} is newer than supported version {supported}"
            ),
            Self::Unreadable => write!(
                formatter,
                "the existing settings file could not be read; refusing to overwrite it"
            ),
            Self::Conflict { expected, found } => write!(
                formatter,
                "the settings file moved from revision {expected} to revision {found} after this copy loaded it; refusing to overwrite it"
            ),
            Self::Backup(error) => write!(formatter, "settings backup failed: {error}"),
        }
    }
}

impl Error for SettingsFileError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Json(error) => Some(error),
            Self::Validation(error) => Some(error),
            Self::FutureSchemaVersion { .. } | Self::Unreadable | Self::Conflict { .. } => None,
            Self::Backup(error) => Some(error),
        }
    }
}

impl From<io::Error> for SettingsFileError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for SettingsFileError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

impl From<SettingsValidationError> for SettingsFileError {
    fn from(error: SettingsValidationError) -> Self {
        Self::Validation(error)
    }
}

/// A probe of just the `schemaVersion` field, read before full deserialization so a future
/// document is reported by its version rather than as an opaque JSON error. This mirrors
/// `project::SchemaEnvelope` exactly.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SchemaEnvelope {
    schema_version: u64,
}

/// A narrow, permissive probe of the settings file used by [`configured_ffmpeg_path`]: the
/// schema version and the ffmpeg path, with every other key ignored.
///
/// This deliberately does NOT derive `deny_unknown_fields`, unlike [`Settings`]. [`Settings`]
/// must stay strict, because a permissive load could silently accept a document the rest of
/// the application cannot trust. This probe exists for the opposite reason: it must survive
/// damage anywhere else in the document, so it looks at nothing but these two fields.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FfmpegPathProbe {
    schema_version: u64,
    #[serde(default)]
    ffmpeg_path: Option<String>,
}

/// A narrow, permissive probe of just the `revision` field, used by [`reset`] to carry the
/// count across the rename that moves the old document aside.
///
/// Permissive for the same reason [`FfmpegPathProbe`] is, and more urgently: the document
/// [`reset`] moves aside is usually the one the strict [`load`] refused, so a reader that
/// insisted on a whole valid [`Settings`] would find no revision to continue from in exactly
/// the case [`reset`] exists for. It ignores `schemaVersion` too: a document from a later
/// build still counts its saves with this same field, and a revision is not less true for
/// sitting beside keys this build does not know.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RevisionProbe {
    #[serde(default)]
    revision: u32,
}

/// One process-wide lock over the settings file's write path.
///
/// Process-wide is all it is. Two QuipClip processes take two separate `Mutex` values, so this
/// lock cannot order their writes at all; [`Settings::revision`] and the compare-and-swap in
/// [`save_locked`] are what stop process B's save from silently discarding process A's presets.
///
/// [`save`], [`restore_default_presets`], and [`reset`] each take this lock exactly once and
/// then do their work through a private `*_locked` helper or by calling [`load`] (which takes
/// no lock of its own). `std::sync::Mutex` is not reentrant, so a function that took this lock
/// and then called the public [`save`] would deadlock against itself; none of them do.
///
/// A poisoned lock is recovered with `PoisonError::into_inner`, the same recovery
/// `ffmpeg::capabilities::cache::CACHE_LOCK` and `ffmpeg::capabilities::smoke::SMOKE_LOCK`
/// use: a writer that panics while holding this lock must not permanently disable settings
/// persistence for the rest of the process's life.
///
/// [`load`] and [`configured_ffmpeg_path`] take no lock at all. [`save`] finishes with an
/// atomic rename (see [`crate::fsutil::write_bytes_atomically`]), so a reader always observes
/// either the whole previous file or the whole new one, never a torn write. Taking the lock
/// for a read would serialize every read behind a slow write and would add a second path to a
/// deadlock, with no correctness benefit to show for it.
static SETTINGS_LOCK: Mutex<()> = Mutex::new(());

/// The result of [`load`]: the document, and whether it came from the seed table because no
/// file existed yet.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedSettings {
    pub settings: Settings,
    pub seeded: bool,
}

/// Load and validate the settings document from `app_data_directory`.
///
/// Three outcomes, per ADR 013:
/// - the file is absent (`io::ErrorKind::NotFound`): this returns
///   [`defaults::seeded_settings`] with `seeded: true`, and creates neither the file nor
///   `app_data_directory` itself. A read with a write side effect would make tests
///   order-dependent, and it would turn a first-run permission problem into a confusing
///   startup error that has nothing to do with settings.
/// - the file exists and validates: this returns it with `seeded: false`.
/// - the file is corrupt, fails validation, or is otherwise unreadable: this returns `Err`.
///
/// A `schemaVersion` above [`CURRENT_SCHEMA_VERSION`] is caught by a [`SchemaEnvelope`] probe
/// read before the full document deserializes, exactly as `project::load` does, so a document
/// from a later build is reported by its version rather than as an opaque JSON error.
///
/// A document at [`FIRST_RELEASE_SCHEMA_VERSION`], [`SECOND_RELEASE_SCHEMA_VERSION`],
/// [`THIRD_RELEASE_SCHEMA_VERSION`] or [`FOURTH_RELEASE_SCHEMA_VERSION`] is returned at
/// [`CURRENT_SCHEMA_VERSION`], with the defaults of the keys the later versions added. The file
/// stays as it is until a save.
///
/// This takes no lock; see [`SETTINGS_LOCK`] for why.
pub fn load(app_data_directory: &Path) -> Result<LoadedSettings, SettingsFileError> {
    let path = app_data_directory.join(SETTINGS_FILE_NAME);
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(LoadedSettings {
                settings: defaults::seeded_settings(),
                seeded: true,
            });
        }
        Err(error) => return Err(SettingsFileError::Io(error)),
    };

    let envelope: SchemaEnvelope = serde_json::from_slice(&bytes)?;
    if envelope.schema_version > u64::from(CURRENT_SCHEMA_VERSION) {
        return Err(SettingsFileError::FutureSchemaVersion {
            found: envelope.schema_version,
            supported: CURRENT_SCHEMA_VERSION,
        });
    }

    let mut settings: Settings = serde_json::from_slice(&bytes)?;
    // A document of an earlier release reads as the current version. Its presets have none of
    // the keys that the later versions added, and the defaults of those keys keep the export of
    // its own version (see `FIRST_RELEASE_SCHEMA_VERSION`, `SECOND_RELEASE_SCHEMA_VERSION`,
    // `THIRD_RELEASE_SCHEMA_VERSION` and `FOURTH_RELEASE_SCHEMA_VERSION`). Nothing is written
    // here: the next save writes the current version.
    if matches!(
        settings.schema_version,
        FIRST_RELEASE_SCHEMA_VERSION
            | SECOND_RELEASE_SCHEMA_VERSION
            | THIRD_RELEASE_SCHEMA_VERSION
            | FOURTH_RELEASE_SCHEMA_VERSION
    ) {
        settings.schema_version = CURRENT_SCHEMA_VERSION;
    }
    validate_settings(&settings)?;
    Ok(LoadedSettings {
        settings,
        seeded: false,
    })
}

/// Validate and save `settings` to `app_data_directory`, refusing to overwrite a file this
/// build cannot read back, or one another process has replaced since the caller loaded it, and
/// return the document that reached disk.
///
/// This is the data-loss guard and the single most important behaviour in this module. A
/// capability cache miss (see `ffmpeg::capabilities::cache`) costs one extra probe on the
/// next launch; a lost preset library costs the user work that nothing can rebuild. So, after
/// validating the new document, this re-reads whatever currently exists at the destination
/// through the strict [`load`] -- the same reader a later launch would use -- before writing
/// anything:
/// - nothing exists yet ([`load`]'s "no file" outcome): proceed.
/// - [`load`] succeeds: proceed when the revision it read equals the revision `settings`
///   carries, and return [`SettingsFileError::Conflict`] otherwise.
/// - [`load`] fails for any reason -- corrupt JSON, a failed [`validate_settings`], or a
///   schema version above [`CURRENT_SCHEMA_VERSION`] -- return [`SettingsFileError::Unreadable`]
///   and leave the bytes on disk exactly as they were. ADR 013 requires this: a document a
///   later build wrote, or one with a damaged preset a hand edit could still recover, must
///   survive an older build's save instead of being silently overwritten with seeds. Checking
///   only "is this JSON" would miss both cases, so the guard reuses the strict reader rather
///   than re-implementing a weaker check of its own.
///
/// **`settings.revision` is the basis of the caller's edit, not the value that gets written.**
/// A caller hands this the document it loaded and edited, carrying the revision that document
/// had on disk. This writes that revision plus one, and the return value is the only place the
/// new revision appears: a caller that needs it must read it from there, never from the value
/// it sent.
///
/// `app_data_directory` is created first when it does not exist yet.
pub fn save(app_data_directory: &Path, settings: &Settings) -> Result<Settings, SettingsFileError> {
    let _guard = SETTINGS_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    save_locked(app_data_directory, settings, None)
}

/// The body of [`save`], factored out so [`restore_default_presets`] and [`reset`] can reuse
/// it while already holding [`SETTINGS_LOCK`], without calling the public [`save`] and
/// deadlocking on the non-reentrant `Mutex`.
///
/// This calls [`load`] directly rather than the public [`save`] to run its overwrite guard:
/// [`load`] takes no lock of its own (see [`SETTINGS_LOCK`]), so calling it here is safe even
/// though [`save_locked`] already holds the lock.
///
/// That one read answers both questions this function has to ask: whether the existing file is
/// readable at all, and whether it is still the document the caller based its edit on. The
/// compare-and-swap therefore costs no extra syscall. It also uses no filesystem fact:
/// HFS+ records mtime at one-second granularity and SMB/FAT at two, so two saves inside one
/// tick would be indistinguishable -- which is exactly the race being defended against -- an
/// NTP step moves mtime backwards, and the file size is blind to a rename of equal length.
///
/// `previous_life_revision` is for [`reset`] alone, which removes the file and then writes into
/// the missing path: it names the revision the removed document held, so the count continues
/// instead of restarting at a value the file has held before. Every other caller passes `None`,
/// which means "a first save here starts the count at 1".
fn save_locked(
    app_data_directory: &Path,
    settings: &Settings,
    previous_life_revision: Option<u32>,
) -> Result<Settings, SettingsFileError> {
    validate_settings(settings)?;

    let found_revision = match load(app_data_directory) {
        // No file exists yet, so there is nothing a comparison could protect. A first save
        // ignores the caller's revision entirely.
        Ok(loaded) if loaded.seeded => None,
        Ok(loaded) => Some(loaded.settings.revision),
        Err(SettingsFileError::Io(error)) if error.kind() == io::ErrorKind::NotFound => None,
        Err(_) => return Err(SettingsFileError::Unreadable),
    };

    let next_revision = match found_revision {
        // A genuine first save starts at 1. When the caller names the revision this file's
        // previous life ended at, the count continues from there instead, so no revision is
        // reused across the rename that ended that life.
        None => previous_life_revision.map_or(1, |previous| previous.wrapping_add(1)),
        // `wrapping_add`, not `saturating_add`. Neither is reachable at 4.29 billion saves,
        // but a saturated counter would stop changing at the top, and a revision that never
        // changes silently disables this comparison for the rest of the file's life. Wrapping
        // keeps every save a change.
        Some(found) if found == settings.revision => found.wrapping_add(1),
        Some(found) => {
            return Err(SettingsFileError::Conflict {
                expected: settings.revision,
                found,
            });
        }
    };

    // The written document differs from the validated one only in `revision`, and
    // `validate_settings` accepts every revision, so validating the input above covers this.
    let written = Settings {
        revision: next_revision,
        ..settings.clone()
    };

    let path = app_data_directory.join(SETTINGS_FILE_NAME);
    fs::create_dir_all(app_data_directory)?;
    let json = crate::fsutil::to_pretty_json_line(&written)?;
    crate::fsutil::write_bytes_atomically(&path, &json)?;
    Ok(written)
}

/// Restore every seeded default preset, keeping every other preset, `ffmpegPath`, and
/// `activePresetId` intact, then save.
///
/// For each seed in [`defaults::default_presets`], this replaces the preset with that id in
/// place when one exists, or appends the seed when it is absent. It never rebuilds the
/// document from the seed table: doing so would silently discard every user-added preset and
/// would clear the `ffmpegPath` the user just configured, which is exactly the mistake ADR
/// 013 calls out by name. When `activePresetId` is absent afterwards and the preset list is
/// non-empty, this sets it to the first seed so restoring presets from an empty library still
/// leaves one selected.
///
/// This needs no compare-and-swap handling of its own. It carries the whole document it loaded
/// forward into [`save_locked`], so [`Settings::revision`] rides along inside that document and
/// the comparison compares the value this function really read -- which is precisely why the
/// token lives in the document rather than beside it as a second argument. The return value is
/// [`save_locked`]'s, so it carries the bumped revision rather than the one that was read.
pub fn restore_default_presets(app_data_directory: &Path) -> Result<Settings, SettingsFileError> {
    let _guard = SETTINGS_LOCK.lock().unwrap_or_else(PoisonError::into_inner);

    let mut settings = load(app_data_directory)?.settings;
    for seed in defaults::default_presets() {
        match settings
            .presets
            .iter_mut()
            .find(|preset| preset.id == seed.id)
        {
            Some(existing) => *existing = seed,
            None => settings.presets.push(seed),
        }
    }
    if settings.active_preset_id.is_none() {
        if let Some(first) = settings.presets.first() {
            settings.active_preset_id = Some(first.id.clone());
        }
    }

    save_locked(app_data_directory, &settings, None)
}

/// Move a damaged settings file aside and write fresh seeds.
///
/// This renames the existing file to [`INVALID_SETTINGS_FILE_NAME`] in the same directory --
/// one fixed backup name, so app data does not grow without bound across repeated resets --
/// then writes [`defaults::seeded_settings`]. When the rename itself fails for a reason other
/// than the source file being absent, this returns that error and writes nothing, leaving the
/// original file in place. A missing settings file is not an error: it is treated the same as
/// [`load`]'s "no file yet" outcome, and this simply writes the seeds.
///
/// The revision the moved-aside document held is read BEFORE the rename and carried into the
/// save, so the count continues across the reset. Restarting at 1 would make 1 a value the
/// file holds twice, and a copy of QuipClip still holding a document from before the reset
/// would then pass the comparison and undo it; see [`Settings::revision`]. The read is
/// permissive ([`RevisionProbe`]), because the document being reset is usually one the strict
/// [`load`] refused.
pub fn reset(app_data_directory: &Path) -> Result<Settings, SettingsFileError> {
    let _guard = SETTINGS_LOCK.lock().unwrap_or_else(PoisonError::into_inner);

    let path = app_data_directory.join(SETTINGS_FILE_NAME);
    let previous_life_revision = fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<RevisionProbe>(&bytes).ok())
        .map(|probe| probe.revision);

    let backup_path = app_data_directory.join(INVALID_SETTINGS_FILE_NAME);
    // A plain `fs::rename`, and therefore exempt from the read-only refusal ADR 015 puts in
    // `fsutil::replace_file_within`: a rename needs permission on the directory, not on the file,
    // so a settings file the user protected is still moved aside here. ADR 013's "A reset is
    // exempt from the read-only refusal" records that this is deliberate. `reset` is the only
    // escape from a settings file this build cannot read, and it is reachable only after a load
    // has already failed, so a refusal here would leave the user with no route back except
    // deleting the file from a terminal -- the dead end this recovery action exists to prevent.
    // Do not route this through the guarded helper. The `save_locked` below, which writes the
    // fresh document, does go through it.
    match fs::rename(&path, &backup_path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(SettingsFileError::Backup(error)),
    }

    // The `save_locked` below reaches its "no file" arm on purpose: the rename above has just
    // moved the old document aside, so nothing is left for a compare-and-swap to protect, and
    // `previous_life_revision` rather than the file is what continues the count.
    //
    // One race remains. If another process creates a file between the rename and that read,
    // the seeds carry revision 0 while a first save writes 1, so `save_locked` almost always
    // reports a `Conflict` -- which is honest, and a second reset succeeds. "Almost": a save
    // that wraps at `u32::MAX` writes 0, and against that one file this reset would compare
    // 0 against 0 and write the seeds instead of refusing. That costs the other process's
    // write, not the user's library, and it needs 4.29 billion saves to reach.
    let settings = defaults::seeded_settings();
    save_locked(app_data_directory, &settings, previous_life_revision)
}

/// The configured ffmpeg path, or `None` for any problem reading it.
///
/// This is the permissive counterpart to the strict [`load`]/[`save`] surface described in
/// [`FfmpegPathProbe`]. It reads the same settings file, but through that narrow probe, which
/// ignores every key except `schemaVersion` and `ffmpegPath`. A missing file, an unreadable
/// file, corrupt JSON, an absent `ffmpegPath` key, a blank or NUL-bearing path, or a
/// `schemaVersion` above [`CURRENT_SCHEMA_VERSION`] are all `None`, never an error. The NUL
/// check mirrors [`validate_settings`]'s own [`SettingsValidationError::InvalidFfmpegPath`]
/// rule, so this permissive probe never reports a path the strict [`load`] would reject.
///
/// Every version up to the current one is read, so a version-1, version-2, version-3 or version-4
/// file that no save has upgraded yet still gives its path. The key has the same meaning in every
/// version.
///
/// This exists so that ffmpeg discovery survives a damaged preset. Without it, one malformed
/// preset entry anywhere in `presets` would fail strict deserialization of the whole
/// [`Settings`] document, costing the user their configured ffmpeg path along with it, and the
/// application would report "ffmpeg missing" for a reason that has nothing to do with ffmpeg.
/// The strict surface ([`load`], [`save`]) stays exactly as strict as it is for everything
/// that writes the file; when this probe falls back to `None`, discovery simply degrades to
/// `PATH` and the application data directory, which is exactly the behaviour from before
/// settings existed at all.
///
/// This takes no lock, for the same reason [`load`] does not: [`save`] replaces the file with
/// an atomic rename, so a reader here always observes a whole file, never a torn one.
pub fn configured_ffmpeg_path(app_data_directory: &Path) -> Option<PathBuf> {
    let path = app_data_directory.join(SETTINGS_FILE_NAME);
    let bytes = fs::read(path).ok()?;
    let probe: FfmpegPathProbe = serde_json::from_slice(&bytes).ok()?;
    if probe.schema_version > u64::from(CURRENT_SCHEMA_VERSION) {
        return None;
    }
    let ffmpeg_path = probe.ffmpeg_path?;
    if ffmpeg_path.trim().is_empty() || ffmpeg_path.contains('\0') {
        return None;
    }
    Some(PathBuf::from(ffmpeg_path))
}

/// A settings file in the shape v0.2.2 writes: schema version 4, a configured ffmpeg path, the
/// H.264 seed, and the FLAC seed with the Adjust switch on by default. Each preset holds the
/// default of the Adjust switch and no default of the stream switches.
#[cfg(test)]
pub(crate) const VERSION_4_FIXTURE: &str = r#"{
  "schemaVersion": 4,
  "revision": 30,
  "ffmpegPath": "/opt/homebrew/bin/ffmpeg",
  "presets": [
    {
      "id": "default-h264-mp4",
      "name": "H.264 MP4",
      "container": "mp4",
      "videoEncoder": "libx264",
      "audioEncoder": "aac",
      "audioBitrate": 320,
      "audioSampleRate": "source",
      "audioChannels": "source",
      "audioGainTenthsDb": 0,
      "adjustAudioGainByDefault": false,
      "quality": { "kind": "crf", "value": 20 },
      "resolution": "source",
      "frameRate": "source",
      "pixelFormat": "yuv420p",
      "videoOptions": [{ "name": "preset", "value": "slow" }],
      "audioOptions": []
    },
    {
      "id": "default-h264-flac-mkv",
      "name": "H.264 FLAC MKV",
      "container": "mkv",
      "videoEncoder": "libx264",
      "audioEncoder": "flac",
      "audioSampleRate": "source",
      "audioChannels": "source",
      "audioGainTenthsDb": 0,
      "adjustAudioGainByDefault": true,
      "quality": { "kind": "crf", "value": 20 },
      "resolution": "source",
      "frameRate": "source",
      "pixelFormat": "yuv420p",
      "videoOptions": [{ "name": "preset", "value": "slow" }],
      "audioOptions": [{ "name": "bits_per_raw_sample", "value": "24" }]
    }
  ],
  "activePresetId": "default-h264-flac-mkv"
}
"#;

/// A settings file in the shape v0.2.0 and v0.2.1 write: schema version 3, a configured ffmpeg
/// path, a preset with the id of a seed, and one FLAC preset of the user's own with a gain. Each
/// preset holds the gain key and no default of the Adjust switch.
#[cfg(test)]
pub(crate) const VERSION_3_FIXTURE: &str = r#"{
  "schemaVersion": 3,
  "revision": 21,
  "ffmpegPath": "/opt/homebrew/bin",
  "presets": [
    {
      "id": "default-h264-mp4",
      "name": "H.264 MP4",
      "container": "mp4",
      "videoEncoder": "libx264",
      "audioEncoder": "aac",
      "audioBitrate": 320,
      "audioSampleRate": "source",
      "audioChannels": "source",
      "audioGainTenthsDb": 0,
      "quality": { "kind": "crf", "value": 20 },
      "resolution": "source",
      "frameRate": "source",
      "pixelFormat": "yuv420p",
      "videoOptions": [],
      "audioOptions": []
    },
    {
      "id": "user-flac",
      "name": "H.264 FLAC",
      "container": "mkv",
      "videoEncoder": "libx264",
      "audioEncoder": "flac",
      "audioSampleRate": "source",
      "audioChannels": "source",
      "audioGainTenthsDb": -15,
      "quality": { "kind": "crf", "value": 20 },
      "resolution": "source",
      "frameRate": "source",
      "pixelFormat": "yuv420p",
      "videoOptions": [],
      "audioOptions": [{ "name": "compression_level", "value": "8" }]
    }
  ],
  "activePresetId": "user-flac"
}
"#;

/// A settings file in the shape v0.1.1 writes: schema version 2, a configured ffmpeg path, a
/// preset with the id of a seed, and one preset of the user's own with encoder options. Each
/// preset holds the three version-2 keys and no gain.
#[cfg(test)]
pub(crate) const VERSION_2_FIXTURE: &str = r#"{
  "schemaVersion": 2,
  "revision": 12,
  "ffmpegPath": "/usr/local/bin/ffmpeg",
  "presets": [
    {
      "id": "default-h264-mp4",
      "name": "H.264 MP4",
      "container": "mp4",
      "videoEncoder": "libx264",
      "audioEncoder": "aac",
      "audioBitrate": 320,
      "audioSampleRate": "source",
      "audioChannels": "source",
      "quality": { "kind": "crf", "value": 20 },
      "resolution": "source",
      "frameRate": "source",
      "pixelFormat": "yuv420p",
      "videoOptions": [],
      "audioOptions": []
    },
    {
      "id": "user-hevc-10bit",
      "name": "HEVC 10-bit",
      "container": "mkv",
      "videoEncoder": "libx265",
      "audioEncoder": "libopus",
      "audioBitrate": 160,
      "audioSampleRate": 48000,
      "audioChannels": "stereo",
      "quality": { "kind": "crf", "value": 22 },
      "resolution": "source",
      "frameRate": "source",
      "pixelFormat": "yuv420p10le",
      "videoOptions": [{ "name": "preset", "value": "slow" }],
      "audioOptions": [{ "name": "application", "value": "audio" }]
    }
  ],
  "activePresetId": "user-hevc-10bit"
}
"#;

/// A settings file as the first release, v0.1.0, writes it on macOS: schema version 1, its
/// three seeds, one preset of the user's own, and a configured ffmpeg path. Tests here and in
/// `commands::export` read it as the file a user upgrades from.
#[cfg(test)]
pub(crate) const VERSION_1_FIXTURE: &str = r#"{
  "schemaVersion": 1,
  "revision": 7,
  "ffmpegPath": "/opt/homebrew/bin",
  "presets": [
    {
      "id": "default-h264-mp4",
      "name": "H.264 MP4",
      "container": "mp4",
      "videoEncoder": "libx264",
      "audioEncoder": "aac",
      "audioBitrate": 320,
      "audioSampleRate": "source",
      "audioChannels": "source",
      "quality": { "kind": "crf", "value": 20 },
      "resolution": "source",
      "frameRate": "source"
    },
    {
      "id": "default-hevc-mp4",
      "name": "HEVC MP4",
      "container": "mp4",
      "videoEncoder": "libx265",
      "audioEncoder": "aac",
      "audioBitrate": 320,
      "audioSampleRate": "source",
      "audioChannels": "source",
      "quality": { "kind": "crf", "value": 24 },
      "resolution": "source",
      "frameRate": "source"
    },
    {
      "id": "default-videotoolbox-mp4",
      "name": "H.264 MP4 (hardware)",
      "container": "mp4",
      "videoEncoder": "h264_videotoolbox",
      "audioEncoder": "aac",
      "audioBitrate": 320,
      "audioSampleRate": "source",
      "audioChannels": "source",
      "quality": { "kind": "bitrate", "value": 12000 },
      "resolution": "source",
      "frameRate": "source"
    },
    {
      "id": "user-prores",
      "name": "ProRes for the editor",
      "container": "mov",
      "videoEncoder": "prores_ks",
      "audioEncoder": "alac",
      "audioSampleRate": 48000,
      "audioChannels": "stereo",
      "quality": { "kind": "qualityScale", "value": 9 },
      "resolution": { "w": 1920, "h": 1080 },
      "frameRate": { "n": 30000, "d": 1001 }
    }
  ],
  "activePresetId": "user-prores"
}
"#;

#[cfg(test)]
mod tests;
