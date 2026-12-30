//! The quality, the options and the encoder names that a preset writes.

use super::*;

#[test]
fn writes_the_pixel_format_the_quality_and_the_options_of_each_stream_in_order() {
    // The order for each stream: the encoder, `-pix_fmt` for video, the managed quality or
    // bitrate flags, and then the options of the preset with the specifier of the stream.
    // `-b:v 0` belongs to the constant quality, so it follows `-cq` at once.
    assert_eq!(
        arguments(&plan_with_options(1), Inputs::PerPiece),
        vec![
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-progress",
            "pipe:1",
            "-nostats",
            "-y",
            "-copyts",
            "-ss",
            "6.6",
            "-i",
            "/media/source.mp4",
            "-f",
            "wav",
            "-i",
            "pipe:0",
            "-/filter_complex",
            "encoder.graph",
            "-map",
            "[v]",
            "-map",
            "1:a",
            "-map_chapters",
            "-1",
            "-c:v",
            "hevc_nvenc",
            "-pix_fmt",
            "p010le",
            "-cq",
            "25",
            "-b:v",
            "0",
            "-preset:v",
            "p7",
            "-rc:v",
            "vbr",
            "-tag:v",
            "hvc1",
            "-c:a",
            "aac",
            "-b:a",
            "320k",
            "-aac_coder:a",
            "twoloop",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
            "/export/.out.mp4.tmp-4242-0",
        ]
    );
}

#[test]
fn each_quality_kind_writes_its_own_flags_after_the_pixel_format() {
    for (kind, value, flags) in [
        (QualityKind::Crf, 20, vec!["-crf", "20"]),
        (QualityKind::Cq, 1, vec!["-cq", "1", "-b:v", "0"]),
        (QualityKind::Bitrate, 8_000, vec!["-b:v", "8000k"]),
        (QualityKind::QualityScale, 80, vec!["-q:v", "80"]),
    ] {
        let mut plan = fixture_plan(1);
        video_mut(&mut plan).quality = Quality { kind, value };
        let emitted = arguments(&plan, Inputs::PerPiece);
        let video = emitted
            .iter()
            .position(|argument| argument == "-c:v")
            .expect("the command names -c:v");
        assert_eq!(emitted[video + 2], "-pix_fmt", "{kind:?}");
        assert_eq!(
            emitted[video + 4..video + 4 + flags.len()],
            flags[..],
            "{kind:?}: {emitted:?}"
        );
        assert_eq!(emitted[video + 4 + flags.len()], "-c:a", "{kind:?}");
    }
}

#[test]
fn an_export_without_a_stream_writes_none_of_its_options() {
    // The options of a stream leave with the stream, as its encoder and its flags do.
    let mut audio_only = plan_with_options(2);
    audio_only.video = None;
    let emitted = arguments(&audio_only, Inputs::PerPiece);
    for flag in ["-pix_fmt", "-cq", "-preset:v", "-rc:v", "-tag:v"] {
        assert!(
            !emitted.iter().any(|argument| argument == flag),
            "{flag}: {emitted:?}"
        );
    }
    assert!(emitted.iter().any(|argument| argument == "-aac_coder:a"));

    let mut video_only = plan_with_options(2);
    video_only.audio = None;
    for segment in &mut video_only.segments {
        segment.audio_in_tick = None;
        segment.audio_out_tick = None;
    }
    let emitted = arguments(&video_only, Inputs::PerSource);
    assert!(!emitted.iter().any(|argument| argument == "-aac_coder:a"));
    assert!(emitted.iter().any(|argument| argument == "-tag:v"));
}

#[test]
fn an_option_value_reaches_ffmpeg_as_one_argument_verbatim() {
    // No shell reads the command, so quotes, spaces, colons, and a leading `-` stay inside
    // the one argument after the flag.
    let value = r#"aq-mode=3:psy-rd=0.8,0.0 "quoted" -1 $HOME"#;
    let mut plan = fixture_plan(1);
    video_mut(&mut plan).options = vec![option("x264-params", value)];
    let emitted = arguments(&plan, Inputs::PerPiece);
    let flag = emitted
        .iter()
        .position(|argument| argument == "-x264-params:v")
        .expect("the option reaches the command");
    assert_eq!(emitted[flag + 1], value);
    assert_eq!(emitted[flag + 2], "-c:a");
}

#[test]
fn the_settings_measure_of_the_options_is_the_bytes_of_their_arguments() {
    // `settings::validate_settings` bounds the options by `PresetOption::rendered_bytes`.
    // The bound means something only when it counts the arguments this module writes.
    let plan = plan_with_options(1);
    let emitted = arguments(&plan, Inputs::PerPiece);
    let video_options = &plan.video.as_ref().expect("the plan has video").options;
    let audio_options = &plan.audio.as_ref().expect("the plan has audio").options;
    let mut measured = 0;
    for (stream, options) in [
        (OptionStream::Video, video_options),
        (OptionStream::Audio, audio_options),
    ] {
        for option in options {
            let flag = option.flag(stream);
            let position = emitted
                .iter()
                .position(|argument| *argument == flag)
                .expect("each option reaches the command");
            assert_eq!(emitted[position + 1], option.value);
            measured += emitted[position].len() + emitted[position + 1].len();
            assert_eq!(
                option.rendered_bytes(stream),
                emitted[position].len() + emitted[position + 1].len()
            );
        }
    }
    assert_eq!(
        measured,
        "-preset:vp7-rc:vvbr-tag:vhvc1-aac_coder:atwoloop".len()
    );
}

/// ADR 013's encoder-name rule, as `settings::validate_settings` enforces it: 1 to
/// [`MAX_ENCODER_NAME_CHARS`] characters from `[0-9A-Za-z_.-]`, starting with an
/// alphanumeric one.
///
/// This is a local copy because `settings::is_valid_encoder_name` is private, and the
/// assertions below pin it against known-good and known-bad names so it cannot rot into a
/// check that accepts everything.
fn is_encoder_name(value: &str) -> bool {
    let length = value.chars().count();
    (1..=MAX_ENCODER_NAME_CHARS).contains(&length)
        && value
            .chars()
            .next()
            .is_some_and(|first| first.is_ascii_alphanumeric())
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// The fixture command with the two encoder names substituted, and nothing else touched.
fn arguments_with_encoders(video: &str, audio: &str) -> (Vec<String>, Vec<String>) {
    let mut plan = fixture_plan(1);
    video_mut(&mut plan).encoder = video.to_owned();
    audio_mut(&mut plan).encoder = audio.to_owned();
    let emitted = arguments(&plan, Inputs::PerPiece);

    let mut expected = arguments(&fixture_plan(1), Inputs::PerPiece);
    for (flag, name) in [("-c:v", video), ("-c:a", audio)] {
        let position = expected
            .iter()
            .position(|argument| argument == flag)
            .unwrap_or_else(|| panic!("the fixture command names {flag}"));
        expected[position + 1] = name.to_owned();
    }
    (emitted, expected)
}

#[test]
fn an_encoder_name_reaches_ffmpeg_verbatim_and_moves_nothing_else() {
    // Each name occupies its own argument, immediately after its own flag, byte for byte as
    // the plan carries it. Nothing is quoted, escaped, joined to the flag, or reordered, so
    // whatever ffmpeg makes of a name is decided by the name alone.
    for (video, audio) in [
        ("libx264", "aac"),
        ("libx265", "libopus"),
        ("h264_nvenc", "libvorbis"),
        ("hevc_videotoolbox", "ac3"),
        ("libsvtav1", "libmp3lame"),
        (&"a".repeat(MAX_ENCODER_NAME_CHARS), "a"),
    ] {
        let (emitted, expected) = arguments_with_encoders(video, audio);
        assert_eq!(emitted, expected, "{video} and {audio}");
    }
}

#[test]
fn a_flag_shaped_encoder_name_is_stopped_by_settings_validation_and_not_by_this_module() {
    // Where the guarantee actually lives. This module quotes nothing and checks nothing: a
    // name that could be read as an option is refused before it can be stored, by ADR 013's
    // character rule in `settings::validate_settings` -- 1 to MAX_ENCODER_NAME_CHARS
    // characters from `[0-9A-Za-z_.-]`, the first of them alphanumeric, which no option can
    // satisfy because every option starts with `-`.
    for hostile in [
        "-i",
        "-c:v libx264",
        "",
        &"a".repeat(MAX_ENCODER_NAME_CHARS + 1),
    ] {
        assert!(!is_encoder_name(hostile), "{hostile}");
    }
    for accepted in ["libx264", "aac", "h264_nvenc", "libsvtav1", "hevc.qsv"] {
        assert!(is_encoder_name(accepted), "{accepted}");
    }

    // And what the vector does if one ever got through anyway: the name stays in its value
    // position and displaces nothing, so the command reads
    // `-c:v -i -pix_fmt yuv420p -crf 20 -c:a ...`.
    // ffmpeg fails loudly on it -- measured as `Unknown encoder '-i'`, exit 8, no output
    // written -- rather than consuming it as an input option, which is the outcome that
    // makes a missing escape here recoverable instead of silent.
    let (emitted, expected) = arguments_with_encoders("-i", "-f");
    assert_eq!(emitted, expected);
    let video = emitted
        .iter()
        .position(|argument| argument == "-c:v")
        .expect("the command names -c:v");
    assert_eq!(emitted[video + 1], "-i");
    assert_eq!(emitted[video + 2], "-pix_fmt");
    assert_eq!(emitted[video + 4], "-crf");
    assert_eq!(emitted[video + 5], "20");
}
