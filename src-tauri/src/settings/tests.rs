use super::*;

mod document;
mod storage;

fn sample_preset(id: &str) -> Preset {
    Preset {
        id: id.to_owned(),
        name: "H.264 MP4".to_owned(),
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
        pixel_format: DEFAULT_PIXEL_FORMAT.to_owned(),
        video_options: vec![],
        audio_options: vec![],
    }
}

fn option(name: &str, value: &str) -> PresetOption {
    PresetOption {
        name: name.to_owned(),
        value: value.to_owned(),
    }
}

/// A document at revision 0, the value a first save compares against and the value
/// `defaults::seeded_settings` carries. A test that needs a saved revision reads it from
/// what `save` returned, never from a literal it built.
fn sample_settings(presets: Vec<Preset>) -> Settings {
    Settings {
        schema_version: CURRENT_SCHEMA_VERSION,
        revision: 0,
        ffmpeg_path: None,
        presets,
        active_preset_id: None,
    }
}
