//! Silence for a window where the recording has video and no audio.
//!
//! A window holds audio and video in one SourceBuffer, and a browser plays only where both exist. So
//! the writer of a window puts silent AAC frames into a hole of the audio beside video. The frames go
//! to FFmpeg as tags of the FLV, and nothing else reads them.
//!
//! The writer knows a tag only when it comes, and the audio of a recording can lie behind its video in
//! the file. So the silence stays [`AUDIO_LAG_MS`] behind the video, until the audio comes back or the
//! window ends.

use super::scan::Tag;
use super::tag::{PREVIOUS_TAG_SIZE_LEN, TAG_HEADER_LEN};
use std::ops::RangeInclusive;

/// The shortest hole of the audio that gets silence, in milliseconds.
///
/// The largest jump between two audio frames in the recordings of ADR 079 is 61 ms, and a jump there
/// is no missing audio. The preview plays a file whose audio starts 700 ms late without silence.
pub const LEAST_HOLE_MS: i64 = 500;
/// How far the silence stays behind the video, in milliseconds. Audio that lies up to this far behind
/// its video in the file is not missing. FFmpeg holds packets back for 10 s until each stream has one,
/// so the silence comes in time. An audio frame that lies farther behind its video makes the silence
/// of its window wait as long.
pub const AUDIO_LAG_MS: i64 = 5_000;
/// The longest step between two video frames that counts as video, in milliseconds. Over a longer step
/// the recording has a hole in the video too, which can last hours, and which gets no silence. FFmpeg
/// shows a picture up to the next one over a step of up to about this length (ADR 046 measurement 29).
pub const VIDEO_STEP_LIMIT_MS: i64 = 10_000;

/// One AAC frame without sound, as the data of an FLV audio tag.
///
/// The frame is one channel element without spectral data and the end mark, in the bits of ISO/IEC
/// 14496-3. For one channel: the element `000` with the tag `0000`, a gain of 8 bits, a long window
/// with no bands (11 zeros), and no pulse, noise shaping or gain control (`000`). For two channels: the
/// element `001` with the tag `0000`, the common window `1` with its 11 zeros and no stereo mask (`00`),
/// and then the gain and `000` for each channel. The end mark is `111`, and zeros fill the last byte.
#[derive(Debug, Clone, PartialEq)]
pub struct SilentFrame {
    data: Vec<u8>,
    milliseconds: f64,
}

const SILENT_MONO: [u8; 4] = [0x00, 0x00, 0x00, 0x07];
const SILENT_STEREO: [u8; 6] = [0x21, 0x00, 0x00, 0x00, 0x00, 0x1C];

const SAMPLE_RATES: [u32; 13] = [
    96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8_000,
    7_350,
];

impl SilentFrame {
    /// The silent frame for the audio configuration tag with the data `config`. `None` for another
    /// codec than AAC-LC and HE-AAC, for an enhanced tag, and for more than two channels.
    pub fn of(config: &[u8]) -> Option<Self> {
        let (&[sound, 0], specific) = config.split_at_checked(2)? else {
            return None;
        };
        if sound >> 4 != 10 {
            return None;
        }
        let mut next = 0;
        let mut read = |count: usize| {
            let mut value = 0;
            for _ in 0..count {
                let byte = specific.get(next / 8)?;
                value = (value << 1) | u32::from(byte >> (7 - next % 8) & 1);
                next += 1;
            }
            Some(value)
        };
        let mut object = read(5)?;
        let index = read(4)? as usize;
        // The last index stands for a rate that follows.
        let rate = if index == 15 {
            read(24)?
        } else {
            *SAMPLE_RATES.get(index)?
        };
        let channels = read(4)?;
        // HE-AAC, with and without parametric stereo: the rate above is the one of its core, and the
        // object type of the core comes behind the rate of the output. A frame without the extension
        // data is a frame of the core.
        if object == 5 || object == 29 {
            if read(4)? == 15 {
                read(24)?;
            }
            object = read(5)?;
        }
        let samples = if read(1)? == 1 { 960 } else { 1024 };
        let frame: &[u8] = match (object, channels) {
            (2, 1) => &SILENT_MONO,
            (2, 2) => &SILENT_STEREO,
            _ => return None,
        };
        if rate == 0 {
            return None;
        }
        Some(Self {
            data: [&[sound, 1], frame].concat(),
            milliseconds: f64::from(samples) * 1000.0 / f64::from(rate),
        })
    }

    /// Append the tag of this frame at the time `at` to `out`.
    fn write(&self, at: i64, out: &mut Vec<u8>) {
        let size = self.data.len() as u32;
        let [high, time @ ..] = (at as u32).to_be_bytes();
        out.reserve(TAG_HEADER_LEN + self.data.len() + PREVIOUS_TAG_SIZE_LEN);
        out.push(8);
        out.extend_from_slice(&size.to_be_bytes()[1..]);
        out.extend_from_slice(&time);
        out.extend_from_slice(&[high, 0, 0, 0]);
        out.extend_from_slice(&self.data);
        out.extend_from_slice(&(TAG_HEADER_LEN as u32 + size).to_be_bytes());
    }
}

/// The silence of one window. It follows the frames that the writer writes, and it gives the tags that
/// the writer must write in front of each of them. The times are decode times in milliseconds.
pub struct Silence<'a> {
    frame: SilentFrame,
    /// Finds the last audio frame in front of the start of the window in the file. `None` when it is
    /// not needed any more.
    in_front: Option<Box<dyn FnOnce() -> Option<i64> + 'a>>,
    /// Where the audio is missing from: the end of the last audio frame, or the first video frame when
    /// no audio came since then.
    from: f64,
    /// The start of the silence that the last frames belong to, and their count. The times come from
    /// the count, so the rounding to milliseconds does not add up.
    run: Option<(f64, u32)>,
    /// The time of the last silent frame.
    last_silent: Option<i64>,
    /// The latest decode time and the latest presentation time of the video.
    video: Option<(i64, i64)>,
    /// [`AUDIO_LAG_MS`], or more when an audio frame lay farther behind its video.
    lag: i64,
}

impl<'a> Silence<'a> {
    /// `in_front` gives the time of the last audio frame in front of the window, if the file has one
    /// near it.
    pub fn new(frame: SilentFrame, in_front: impl FnOnce() -> Option<i64> + 'a) -> Self {
        Self {
            frame,
            in_front: Some(Box::new(in_front)),
            from: 0.0,
            run: None,
            last_silent: None,
            video: None,
            lag: AUDIO_LAG_MS,
        }
    }

    /// The silence to write in front of the video frame `tag`.
    pub fn before_video(&mut self, tag: &Tag) -> Vec<u8> {
        let mut out = Vec::new();
        let (dts, pts) = (tag.dts(), tag.pts());
        match self.video {
            Some((latest, end)) if dts - latest <= VIDEO_STEP_LIMIT_MS => {
                self.video = Some((latest.max(dts), end.max(pts)));
            }
            jump => {
                if jump.is_some() {
                    // Nothing in front of the window counts behind the hole.
                    self.fill_pictures(LEAST_HOLE_MS, None, &mut out);
                    self.in_front = None;
                }
                self.run = None;
                self.from = self.from.max(dts as f64);
                self.video = Some((dts, pts));
            }
        }
        self.fill(dts - self.lag, LEAST_HOLE_MS, &mut out);
        out
    }

    /// The silence to write in front of an audio frame at `dts`, or `None` when the writer must leave
    /// that frame out, because the times of a track rise and silence is there already.
    pub fn before_audio(&mut self, dts: i64) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        let latest = self.video.map(|(latest, _)| latest);
        // The audio of this recording lies this far behind its video, so the next silence waits as long.
        // Otherwise it would take the place of the audio. The writer ends the window in front of a frame
        // that lies more than 10 s back, so the wait has a limit.
        self.lag = self.lag.max(latest.map_or(0, |latest| latest - dts));
        if self.last_silent.is_some_and(|silent| dts <= silent) {
            return None;
        }
        match latest {
            Some(latest) if dts - latest <= VIDEO_STEP_LIMIT_MS => {
                self.fill(dts, LEAST_HOLE_MS, &mut out);
            }
            // The first frame behind a hole of both tracks, in front of its video.
            Some(_) => self.fill_pictures(LEAST_HOLE_MS, None, &mut out),
            None => {}
        }
        self.in_front = None;
        self.run = None;
        // For late audio, this can lie in front of the first video of the window.
        self.from = dts as f64 + self.frame.milliseconds;
        Some(out)
    }

    /// The silence at the end of a window that ends in front of the keyframe at `dts`. The last audio of
    /// a window can lie behind that keyframe, and it belongs to the next window. `behind` gives the time
    /// of the first audio frame behind the keyframe, if the file has one near it within these times.
    pub fn at_keyframe(
        &mut self,
        dts: i64,
        behind: impl FnOnce(RangeInclusive<i64>) -> Option<i64>,
    ) -> Vec<u8> {
        let mut out = Vec::new();
        let Some((latest, _)) = self.video else {
            return out;
        };
        let times = latest - VIDEO_STEP_LIMIT_MS..=dts + self.lag;
        if dts - latest > VIDEO_STEP_LIMIT_MS {
            // A hole of both tracks. When the next audio lies on its other side, no audio comes for the
            // last pictures of this side, and a seek shows a picture only where it has audio.
            let next = behind(times);
            let far = next.is_some_and(|next| next - latest > VIDEO_STEP_LIMIT_MS);
            self.fill_pictures(if far { 0 } else { LEAST_HOLE_MS }, next, &mut out);
        } else if self.is_hole(dts, LEAST_HOLE_MS) {
            // The next window fills no hole of less than the least length at its start, so the silence
            // goes on up to audio that comes back so soon.
            let next = behind(times).filter(|next| next - dts <= LEAST_HOLE_MS);
            self.fill(next.unwrap_or(dts), LEAST_HOLE_MS, &mut out);
        }
        out
    }

    /// The silence at the end of a window that ends in front of a configuration, up to the end of its
    /// video. Audio of this video can lie behind the configuration, and the next window can hold it.
    /// `behind` gives the first audio frame there, as for a keyframe.
    pub fn at_config(
        &mut self,
        behind: impl FnOnce(RangeInclusive<i64>) -> Option<i64>,
    ) -> Vec<u8> {
        let mut out = Vec::new();
        if let Some((latest, pts)) = self.video {
            if self.is_hole(pts, LEAST_HOLE_MS) {
                let next = behind(latest - VIDEO_STEP_LIMIT_MS..=latest + self.lag);
                self.fill_pictures(LEAST_HOLE_MS, next, &mut out);
            }
        }
        out
    }

    /// The silence at any other end of a window, up to the end of its video.
    pub fn at_end(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        self.fill_pictures(LEAST_HOLE_MS, None, &mut out);
        out
    }

    /// Fill up to the last picture, and over its start. When the audio goes on at `next` in front of
    /// that, fill up to there.
    fn fill_pictures(&mut self, least: i64, next: Option<i64>, out: &mut Vec<u8>) {
        if let Some((_, pts)) = self.video {
            let end = pts + self.frame.milliseconds.ceil() as i64;
            self.fill(next.map_or(end, |next| end.min(next)), least, out);
        }
    }

    /// True when the audio is missing for more than `least` up to `until`. Silence that started goes
    /// on over any length.
    fn is_hole(&self, until: i64, least: i64) -> bool {
        let least = if self.run.is_some() { 0 } else { least };
        self.video.is_some() && until as f64 - self.from > least as f64
    }

    /// Append the silence up to `until` to `out`, in whole frames, when it is a hole of more than
    /// `least`.
    fn fill(&mut self, until: i64, least: i64, out: &mut Vec<u8>) {
        if !self.is_hole(until, least) {
            return;
        }
        if let Some(in_front) = self.in_front.take() {
            // The window before this one holds the audio in front of the keyframe, also when it is later
            // than the keyframe. It fills no hole of less than the least length at its end.
            let end = in_front().map(|dts| dts as f64 + self.frame.milliseconds);
            self.from = end
                .filter(|end| *end >= self.from - LEAST_HOLE_MS as f64)
                .unwrap_or(self.from);
            if !self.is_hole(until, least) {
                return;
            }
        }
        let (start, mut count) = self.run.unwrap_or((self.from, 0));
        let length = self.frame.milliseconds;
        while start + (f64::from(count) + 0.5) * length < until as f64 {
            let at = (start + f64::from(count) * length).round() as i64;
            self.frame.write(at, out);
            self.last_silent = Some(at);
            count += 1;
        }
        self.from = start + f64::from(count) * length;
        self.run = Some((start, count));
    }
}

#[cfg(test)]
mod tests {
    use super::super::scan::TagStream;
    use super::super::tag::TagKind;
    use super::super::test_support::FlvBuilder;
    use super::*;

    /// The data of a configuration tag with these fields of the AudioSpecificConfig, as (value, bits).
    fn config(fields: &[(u32, usize)]) -> Vec<u8> {
        let bits: String = fields
            .iter()
            .map(|(value, count)| format!("{value:0count$b}"))
            .collect();
        let bytes = bits.as_bytes().chunks(8);
        let bytes = bytes.map(|byte| {
            let value = byte.iter().fold(0, |value, bit| value << 1 | (bit - b'0'));
            value << (8 - byte.len())
        });
        [0xAF, 0].into_iter().chain(bytes).collect()
    }

    /// AAC-LC at 48000 Hz with two channels, whose frame lasts 21.33 ms.
    fn frame() -> SilentFrame {
        SilentFrame::of(&[0xAF, 0, 0x11, 0x90]).unwrap()
    }

    #[test]
    fn a_silent_frame_has_the_channels_and_the_length_of_the_configuration() {
        let mono = [0xAF, 1, 0x00, 0x00, 0x00, 0x07];
        let stereo = [0xAF, 1, 0x21, 0x00, 0x00, 0x00, 0x00, 0x1C];
        let cases: [(&[(u32, usize)], &[u8], f64); 7] = [
            (&[(2, 5), (3, 4), (2, 4), (0, 3)], &stereo, 1024.0 / 48.0),
            (&[(2, 5), (4, 4), (1, 4), (0, 3)], &mono, 1024.0 / 44.1),
            // A frame of 960 samples.
            (&[(2, 5), (3, 4), (2, 4), (4, 3)], &stereo, 960.0 / 48.0),
            // A rate that the table does not have.
            (
                &[(2, 5), (15, 4), (40_000, 24), (2, 4), (0, 3)],
                &stereo,
                1024.0 / 40.0,
            ),
            // HE-AAC has a core at half the rate, and with parametric stereo a core of one channel.
            (
                &[(5, 5), (6, 4), (2, 4), (3, 4), (2, 5), (0, 3)],
                &stereo,
                1024.0 / 24.0,
            ),
            (
                &[(29, 5), (6, 4), (1, 4), (3, 4), (2, 5), (0, 3)],
                &mono,
                1024.0 / 24.0,
            ),
            (
                &[
                    (5, 5),
                    (6, 4),
                    (2, 4),
                    (15, 4),
                    (48_000, 24),
                    (2, 5),
                    (0, 3),
                ],
                &stereo,
                1024.0 / 24.0,
            ),
        ];
        for (fields, data, milliseconds) in cases {
            let frame = SilentFrame::of(&config(fields)).unwrap();
            assert_eq!(frame.data, data, "{fields:?}");
            assert!(
                (frame.milliseconds - milliseconds).abs() < 1e-9,
                "{fields:?}"
            );
        }
    }

    #[test]
    fn another_codec_or_layout_has_no_silent_frame() {
        let stereo = config(&[(2, 5), (3, 4), (2, 4), (0, 3)]);
        assert!(SilentFrame::of(&stereo).is_some());
        // MP3, the enhanced tag, and a tag that is not a configuration.
        for (at, value) in [(0, 0x2F), (0, 0x9F), (1, 1)] {
            let mut data = stereo.clone();
            data[at] = value;
            assert_eq!(SilentFrame::of(&data), None);
        }
        for end in 0..stereo.len() {
            assert_eq!(SilentFrame::of(&stereo[..end]), None);
        }
        let others: [&[(u32, usize)]; 6] = [
            // AAC Main, 5.1 channels, channels that the stream describes, and a reserved rate.
            &[(1, 5), (3, 4), (2, 4), (0, 3)],
            &[(2, 5), (3, 4), (6, 4), (0, 3)],
            &[(2, 5), (3, 4), (0, 4), (0, 3)],
            &[(2, 5), (13, 4), (2, 4), (0, 3)],
            // A rate of zero, and HE-AAC with another core.
            &[(2, 5), (15, 4), (0, 24), (2, 4), (0, 3)],
            &[(5, 5), (6, 4), (2, 4), (3, 4), (4, 5), (0, 3)],
        ];
        for fields in others {
            assert_eq!(SilentFrame::of(&config(fields)), None, "{fields:?}");
        }
    }

    /// A frame of a recording: its track, its decode time, and its place in the order of the file.
    type Frame = (TagKind, i64, i64);

    /// Video frames 40 ms apart, with a composition time of 80 ms.
    fn video(from: i64, to: i64) -> Vec<Frame> {
        (from..to)
            .step_by(40)
            .map(|at| (TagKind::Video, at, at))
            .collect()
    }

    /// AAC frames that lie `late` ms behind the video of their time in the file.
    fn audio(from: i64, to: i64, late: i64) -> Vec<Frame> {
        let times = (0..).map(|index| from + (f64::from(index) * 1024.0 / 48.0).round() as i64);
        times
            .take_while(|at| *at < to)
            .map(|at| (TagKind::Audio, at, at + late))
            .collect()
    }

    /// Feeds `parts` to `silence` in the order of the file. Gives the audio in the order of the
    /// writer as (time, whether it is silence), and the number of the frames that it leaves out.
    fn follow(silence: &mut Silence, parts: &[Vec<Frame>]) -> (Vec<(i64, bool)>, usize) {
        let mut frames = parts.concat();
        frames.sort_by_key(|(_, _, place)| *place);
        let mut builder = FlvBuilder::new(true, true);
        for (kind, at, _) in frames {
            match kind {
                TagKind::Video => builder.video(at as u32, false, 80, 20),
                _ => builder.audio(at as u32, 20),
            };
        }
        let mut written = Vec::new();
        let mut left_out = 0;
        let bytes = builder.finish();
        let mut stream = TagStream::new(&bytes[13..], 13);
        while let Some(tag) = stream.next_tag(&mut Vec::new()).unwrap() {
            if tag.header.kind == TagKind::Video {
                written.extend(silent(&silence.before_video(&tag)));
            } else if let Some(bytes) = silence.before_audio(tag.dts()) {
                written.extend(silent(&bytes));
                written.push((tag.dts(), false));
            } else {
                left_out += 1;
            }
        }
        (written, left_out)
    }

    /// The times of the silent tags in `bytes`.
    fn silent(bytes: &[u8]) -> Vec<(i64, bool)> {
        let mut stream = TagStream::new(bytes, 0);
        let mut times = Vec::new();
        while let Some(tag) = stream.next_tag(&mut Vec::new()).unwrap() {
            assert_eq!(tag.header.kind, TagKind::Audio);
            assert!(tag.role.is_frame());
            times.push((tag.dts(), true));
        }
        times
    }

    /// The first and the last silent frame and their count.
    fn span(written: &[(i64, bool)]) -> Option<(i64, i64, usize)> {
        let times: Vec<_> = written.iter().filter(|(_, silent)| *silent).collect();
        Some((times.first()?.0, times.last()?.0, times.len()))
    }

    /// Fails when two audio frames in a row are farther apart than two frames, or not in order.
    fn assert_covered(written: &[(i64, bool)]) {
        for pair in written.windows(2) {
            let step = pair[1].0 - pair[0].0;
            assert!(
                (1..=43).contains(&step),
                "a step of {step} ms at {}",
                pair[0].0
            );
        }
    }

    #[test]
    fn a_hole_of_the_audio_gets_silence_from_its_start_to_its_end() {
        let mut silence = Silence::new(frame(), || None);
        let parts = [
            video(0, 20_000),
            audio(0, 4_000, 0),
            audio(12_000, 20_000, 0),
        ];
        let (written, left_out) = follow(&mut silence, &parts);
        assert_eq!(left_out, 0);
        assert_covered(&written);
        // The last real frame starts at 3989 ms. 375 frames of 21.33 ms last 8 s, and the times do
        // not drift.
        assert_eq!(span(&written), Some((4_010, 11_989, 375)));
        assert!(silence.at_end().is_empty());
    }

    #[test]
    fn a_hole_of_no_more_than_the_least_length_gets_no_silence() {
        for (end, filled) in [(4_490, false), (4_560, true)] {
            let mut silence = Silence::new(frame(), || None);
            let parts = [video(0, 9_000), audio(0, 4_000, 0), audio(end, 9_000, 0)];
            let (written, _) = follow(&mut silence, &parts);
            assert_eq!(span(&written).is_some(), filled, "{end}");
        }
    }

    #[test]
    fn audio_that_lies_behind_its_video_in_the_file_is_not_missing() {
        for late in [0, 1_000, 4_900] {
            let mut silence = Silence::new(frame(), || None);
            let parts = [video(0, 30_000), audio(0, 30_000, late)];
            let (written, left_out) = follow(&mut silence, &parts);
            assert_eq!((span(&written), left_out), (None, 0), "{late}");
        }
    }

    #[test]
    fn audio_that_lies_far_behind_its_video_loses_only_its_first_part() {
        // Silence takes the place of the audio that comes later than 5 s, once.
        for (late, lost) in [(7_000, 2_000), (9_900, 4_900)] {
            let mut silence = Silence::new(frame(), || None);
            let parts = [video(0, 60_000), audio(0, 60_000, late)];
            let (written, left_out) = follow(&mut silence, &parts);
            let frames = lost * 48 / 1024;
            assert!(
                (frames - 3..=frames + 3).contains(&(left_out as i64)),
                "{late}: {left_out}"
            );
            let (first, last, count) = span(&written).unwrap();
            assert_eq!(first, 0);
            assert!(
                last <= lost && count as i64 <= frames + 3,
                "{late}: {last} {count}"
            );
            assert_covered(&written);
        }
    }

    #[test]
    fn a_window_that_starts_with_late_audio_loses_none_of_it() {
        for late in [1_000, 5_500, 7_000, 9_900] {
            let mut silence = Silence::new(frame(), || panic!("no look"));
            let parts = [
                video(20_000, 60_000),
                audio(20_000 - late, 60_000 - late, late),
            ];
            let (written, left_out) = follow(&mut silence, &parts);
            assert_eq!((span(&written), left_out), (None, 0), "{late}");
            // When it goes missing in front of the first video, the silence starts at its end.
            let mut silence = Silence::new(frame(), || panic!("no look"));
            let parts = [
                video(20_000, 60_000),
                audio(20_000 - late, 20_100 - late, late),
            ];
            let (written, left_out) = follow(&mut silence, &parts);
            assert_eq!((written[0], left_out), ((20_000 - late, false), 0));
            assert!(written[written.len() - 1].0 > 49_000);
            assert_covered(&written);
        }
    }

    #[test]
    fn a_hole_of_both_tracks_gets_no_silence() {
        for early in [0, 100] {
            let mut silence = Silence::new(frame(), || None);
            let parts = [
                video(0, 5_000),
                audio(0, 5_000, 0),
                video(60_000, 70_000),
                // The first audio behind the hole can lie in front of the video in the file.
                audio(60_000, 70_000, -early),
            ];
            let (written, left_out) = follow(&mut silence, &parts);
            assert_eq!((span(&written), left_out), (None, 0));
        }
    }

    #[test]
    fn the_audio_that_ends_before_a_hole_of_both_tracks_gets_silence_up_to_the_pictures() {
        // The audio behind the hole starts later than its video, or it lies in front of its video in
        // the file.
        for behind in [audio(62_000, 70_000, 0), audio(60_000, 70_000, -100)] {
            let mut silence = Silence::new(frame(), || None);
            let first_behind = behind[0].1;
            let parts = [
                video(0, 5_000),
                audio(0, 3_000, 0),
                video(60_000, 70_000),
                behind,
            ];
            let (written, _) = follow(&mut silence, &parts);
            let silence_in = |from, to| {
                let inside = |(at, silent): &&(i64, bool)| *silent && (from..to).contains(at);
                let times = written.iter().filter(inside).map(|(at, _)| *at);
                times.collect::<Vec<_>>()
            };
            // The last picture starts at 4960 ms and shows 80 ms later.
            let front = silence_in(0, 60_000);
            let (first, last) = (front[0], front[front.len() - 1]);
            assert!((3_000..=3_022).contains(&first), "{first}");
            assert!((5_030..=5_062).contains(&last), "{last}");
            // Behind the hole, the silence starts with the video.
            let behind = silence_in(60_000, 70_000);
            let start = (first_behind > 60_000).then_some(60_000);
            assert_eq!(behind.first().copied(), start);
        }
    }

    #[test]
    fn audio_that_lies_in_front_of_its_video_in_the_file_is_not_missing() {
        let mut silence = Silence::new(frame(), || None);
        let parts = [video(3_000, 9_000), audio(3_000, 9_000, -900)];
        assert_eq!(span(&follow(&mut silence, &parts).0), None);
    }

    #[test]
    fn the_silence_starts_with_the_video_when_the_audio_starts_later() {
        let mut silence = Silence::new(frame(), || None);
        let (written, _) = follow(&mut silence, &[video(1_000, 9_000), audio(3_000, 9_000, 0)]);
        assert_eq!(written[0], (1_000, true));
        assert_covered(&written);
        // Audio in front of the first video needs no silence behind it.
        let mut silence = Silence::new(frame(), || None);
        let parts = [
            audio(0, 500, 0),
            video(3_000, 9_000),
            audio(3_000, 9_000, 0),
        ];
        assert_eq!(span(&follow(&mut silence, &parts).0), None);
    }

    #[test]
    fn the_end_of_a_window_gets_silence_up_to_its_last_picture() {
        let mut silence = Silence::new(frame(), || None);
        let (mut written, _) = follow(&mut silence, &[video(0, 9_000), audio(0, 7_000, 0)]);
        assert_eq!(span(&written), None);
        written.extend(silent(&silence.at_end()));
        assert_covered(&written);
        let end = written.last().unwrap().0 + 21;
        assert!((9_040..=9_080).contains(&end), "{end}");
    }

    #[test]
    fn the_silence_in_front_of_a_keyframe_goes_up_to_the_audio_behind_it() {
        // (the first audio behind the keyframe at 9000 ms, the end of the silence)
        let cases = [
            (None, 9_000),
            (Some(9_010), 9_010),
            (Some(9_450), 9_450),
            // The next window fills this hole itself.
            (Some(9_700), 9_000),
            // The audio lies behind the keyframe in the file only.
            (Some(8_200), 8_200),
            (Some(7_010), 0),
        ];
        for (behind, end) in cases {
            let mut silence = Silence::new(frame(), || None);
            follow(&mut silence, &[video(0, 9_000), audio(0, 7_000, 0)]);
            let written = silent(&silence.at_keyframe(9_000, |_| behind));
            let last = written.last().map_or(0, |(at, _)| at + 21);
            assert!((last - end).abs() <= 11, "{behind:?}: {last}");
        }
        // Nothing reads the file when no audio is missing.
        let mut silence = Silence::new(frame(), || None);
        follow(&mut silence, &[video(0, 9_000), audio(0, 8_600, 0)]);
        assert!(silence.at_keyframe(9_000, |_| panic!("no look")).is_empty());
    }

    #[test]
    fn a_look_behind_goes_as_far_as_the_audio_lies_behind_its_video() {
        let mut silence = Silence::new(frame(), || None);
        let parts = [video(20_000, 40_000), audio(13_000, 25_000, 7_000)];
        follow(&mut silence, &parts);
        silence.at_config(|times| {
            assert_eq!(times, 29_960..=46_960);
            Some(25_000)
        });
        silence.at_keyframe(40_000, |times| {
            assert_eq!(times, 29_960..=47_000);
            None
        });
    }

    #[test]
    fn the_last_picture_in_front_of_a_hole_of_both_tracks_gets_audio() {
        let at_the_hole = |audio_end, behind| {
            let mut silence = Silence::new(frame(), || None);
            follow(&mut silence, &[video(0, 9_000), audio(0, audio_end, 0)]);
            let written = silent(&silence.at_keyframe(60_000, |times| {
                // Audio of both sides of the hole counts.
                assert_eq!(times, -1_040..=65_000);
                behind
            }));
            written.last().map(|(at, _)| at + 21)
        };
        // The next audio lies behind the hole, so nothing else covers the last pictures.
        let end = at_the_hole(8_980, Some(60_010)).unwrap();
        assert!((9_040..=9_080).contains(&end), "{end}");
        // The audio near the keyframe is unknown, so the audio of these pictures can still come.
        assert_eq!(at_the_hole(8_980, None), None);
        // It comes, late in the file.
        assert_eq!(at_the_hole(8_000, Some(8_010)), None);
        assert!(at_the_hole(8_000, None).is_some());
    }

    #[test]
    fn the_silence_in_front_of_a_configuration_goes_up_to_the_audio_behind_it() {
        // (the first audio behind the configuration, the end of the silence)
        let cases = [
            (None, 9_062),
            (Some(9_100), 9_062),
            (Some(8_500), 8_500),
            (Some(7_010), 0),
        ];
        for (behind, end) in cases {
            let mut silence = Silence::new(frame(), || None);
            follow(&mut silence, &[video(0, 9_000), audio(0, 7_000, 0)]);
            let written = silent(&silence.at_config(|times| {
                assert_eq!(times, -1_040..=13_960);
                behind
            }));
            let last = written.last().map_or(0, |(at, _)| at + 21);
            assert!((last - end).abs() <= 11, "{behind:?}: {last}");
        }
        // Nothing reads the file when no audio is missing.
        let mut silence = Silence::new(frame(), || None);
        follow(&mut silence, &[video(0, 9_000), audio(0, 8_900, 0)]);
        assert!(silence.at_config(|_| panic!("no look")).is_empty());
    }

    #[test]
    fn a_window_that_starts_in_a_hole_goes_on_where_the_window_in_front_of_it_ended() {
        // (the last audio in front of the keyframe at 9000 ms, the first silent frame)
        let cases = [
            (None, 9_000),
            (Some(8_700), 8_721),
            (Some(9_100), 9_121),
            // The window in front of it filled this hole up to the keyframe.
            (Some(8_300), 9_000),
        ];
        for (in_front, first) in cases {
            let mut silence = Silence::new(frame(), move || in_front);
            let parts = [video(9_000, 20_000), audio(12_000, 20_000, 0)];
            let (written, _) = follow(&mut silence, &parts);
            assert_eq!(written[0], (first, true), "{in_front:?}");
            assert_covered(&written);
        }
        // The window in front of it holds audio up to 9121 ms, so less than 0.5 s are missing.
        let mut silence = Silence::new(frame(), || Some(9_100));
        let parts = [video(9_000, 20_000), audio(9_600, 20_000, 0)];
        assert_eq!(span(&follow(&mut silence, &parts).0), None);
    }

    #[test]
    fn a_window_looks_in_front_of_its_start_only_when_its_first_audio_is_missing() {
        let look = || -> Option<i64> { panic!("no look") };
        let cases = [
            // The first audio is there, and the hole comes later.
            [
                video(9_000, 30_000),
                audio(9_000, 10_000, 0),
                audio(20_000, 30_000, 0),
            ],
            // Only video, up to a hole of both tracks.
            [
                video(9_000, 9_400),
                video(30_000, 39_000),
                audio(33_000, 39_000, 0),
            ],
        ];
        for parts in cases {
            let mut silence = Silence::new(frame(), look);
            let (written, _) = follow(&mut silence, &parts);
            assert!(span(&written).is_some());
        }
    }
}
