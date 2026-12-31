//! Whole jobs with the installed FFmpeg on sources whose audio changes its format, or could change
//! it (ADR 098): the export with and without video, the measurement of the loudness, and the
//! recognition of speech.
//!
//! Each source has a tone of 50 ms in each second. The time between two tones is not always the
//! same, so a part of the audio at a wrong place shows. The place of each tone comes from a decode
//! of its own part alone.

use super::*;
use crate::commands::audio_job::{prepare_audio_with, AudioPreparation};
use crate::ffmpeg::capabilities::{
    run_with_timeout_in, CommandOutcome, CommandStatus, RunPlace, StdoutCapture,
};
use std::sync::OnceLock;

pub(super) type Tools = (PathBuf, PathBuf);

/// The installed `ffmpeg` and `ffprobe`, or `None` when they are not there, and when this `ffmpeg`
/// cannot run graphs in front of its inputs. A test that needs such graphs then does nothing.
pub(super) fn tools() -> Option<&'static Tools> {
    static TOOLS: OnceLock<Option<Tools>> = OnceLock::new();
    let find = || {
        let tools = real_tools()?;
        let directory = TestDirectory::new();
        let work = WorkDirectory::create(&directory.path, EXPORT_WORK_DIRECTORY).unwrap();
        let cancel = AtomicBool::new(false);
        let option = probe_graph_file_option(&tools.0, &work, &cancel).ok()?;
        let answer = probe_front_graphs(&tools.0, option, &work, &cancel).unwrap();
        (answer == FrontGraphSupport::Supported).then_some(tools)
    };
    TOOLS.get_or_init(find).as_ref()
}

/// Whether the installed `ffmpeg` has the encoder `name`.
pub(super) fn has_encoder(tools: &Tools, name: &str) -> bool {
    let list = run(&tools.0, None, &["-hide_banner", "-encoders"]).stdout;
    let list = String::from_utf8_lossy(&list);
    let mut lines = list.lines();
    lines.any(|line| line.split_whitespace().nth(1) == Some(name))
}

/// Run `program` in `directory`. It must exit with 0 in less than one minute.
pub(super) fn run(program: &Path, directory: Option<&Path>, arguments: &[&str]) -> CommandOutcome {
    let arguments: Vec<String> = arguments.iter().map(|&text| text.to_owned()).collect();
    let place = RunPlace {
        current_directory: directory,
        stop: None,
    };
    let outcome = run_with_timeout_in(
        program,
        &arguments,
        Duration::from_secs(60),
        Duration::from_millis(5),
        StdoutCapture::Capture,
        place,
    )
    .unwrap();
    assert!(
        matches!(outcome.status, CommandStatus::Exited { success: true, .. }),
        "{arguments:?}: {}",
        String::from_utf8_lossy(&outcome.stderr)
    );
    outcome
}

pub(super) fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

// -- the sources
// ---------------------------------------------------------------------------------

/// One part of a source.
#[derive(Clone, Copy)]
struct Part {
    /// The length of the audio and of the pictures, in seconds. The pictures start with the audio.
    seconds: f64,
    pictures: u32,
    rate: u32,
    channels: u32,
    /// The options of the encoder of the audio.
    encoder: &'static [&'static str],
    /// The samples that this encoder puts in front of the audio.
    padding: u32,
    /// The time between the end of the audio in front of this part and its start, in seconds. The
    /// two overlap when it is below 0.
    gap: f64,
}

fn part(encoder: &'static [&'static str], rate: u32, channels: u32, padding: u32) -> Part {
    Part {
        seconds: 12.0,
        pictures: 12,
        rate,
        channels,
        encoder,
        padding,
        gap: 0.0,
    }
}

fn aac(rate: u32, channels: u32) -> Part {
    let encoder: &[&str] = match rate {
        8_000 => &["aac", "-b:a", "24k"],
        16_000 => &["aac", "-b:a", "48k"],
        _ if channels > 2 => &["aac", "-b:a", "256k"],
        _ => &["aac", "-b:a", "64k"],
    };
    part(encoder, rate, channels, 1_024)
}

/// SMPTE 302M with 16 bits in a sample, which FFmpeg decodes to `s16`, or with 24 bits, which it
/// decodes to `s32`.
fn s302m(bits: u32, channels: u32) -> Part {
    let encoder: &[&str] = match bits {
        16 => &["s302m", "-strict", "-2", "-sample_fmt", "s16"],
        _ => &["s302m", "-strict", "-2", "-sample_fmt", "s32"],
    };
    part(encoder, 48_000, channels, 0)
}

/// AC-3 in 5.1 with other levels for a downmix in each of two parts.
fn ac3_with_levels(second: bool) -> Part {
    let encoder: &[&str] = if second {
        &["ac3", "-center_mixlev", "0.5", "-surround_mixlev", "0.5"]
    } else {
        &[
            "ac3",
            "-center_mixlev",
            "0.707",
            "-surround_mixlev",
            "0.707",
        ]
    };
    part(encoder, 48_000, 6, 256)
}

/// How many frames each packet of the audio holds in the MPEG-TS of a source.
#[derive(Clone, Copy, PartialEq)]
enum Packets {
    /// One frame. The file is the bytes of the parts, one after the other.
    OneFrame,
    /// Many frames of AAC. ffmpeg copies the parts into another file with these options.
    Many(&'static [&'static str]),
    /// Many frames of AAC, and the file has the audio stream two times.
    ManyTwice,
}

pub(super) struct Source {
    pub(super) path: PathBuf,
    /// The facts that the import reads.
    pub(super) probe: MediaProbe,
    /// The time of the first packet of the file, in milliseconds.
    start: i64,
    /// The end of the audio of each part, in seconds from [`Self::start`] on.
    ends: Vec<f64>,
    /// The place of each tone, in seconds from [`Self::start`] on. The tones less than 0.25 s from
    /// the start of a part are not here, because the encoders can change them there.
    tones: Vec<f64>,
}

fn seconds_of(time: Option<Rational>) -> f64 {
    time.unwrap().to_f64()
}

/// Write the part `part` to `path`, with the start of its audio at `start` seconds.
fn write_part(tools: &Tools, path: &Path, part: &Part, start: f64, format: &str) {
    let tone = format!(
        "aevalsrc='0.5*sin(2000*PI*t)*between(mod(t,1)-0.3-0.1*mod(floor(t),5),0,0.05)':s={}:d={}",
        part.rate, part.seconds
    );
    // Each channel has the tone, with a level of its own.
    let layout = match part.channels {
        1 => "mono|c0=c0",
        2 => "stereo|c0=c0|c1=0.8*c0",
        _ => "5.1|c0=c0|c1=0.8*c0|c2=0.7*c0|c3=0.6*c0|c4=0.5*c0|c5=0.4*c0",
    };
    let pictures = format!("testsrc2=s=64x64:r=25:d={}", part.pictures);
    let delay = format!("{:.6}", f64::from(part.padding) / f64::from(part.rate));
    let mut arguments = vec!["-nostdin", "-y", "-f", "lavfi", "-i", &pictures];
    arguments.extend(["-itsoffset", &delay, "-f", "lavfi", "-i", &tone]);
    let pan = format!("pan={layout}");
    arguments.extend(["-af", &pan, "-c:v", "libx264", "-preset", "ultrafast"]);
    arguments.extend(["-g", "25", "-pix_fmt", "yuv420p", "-c:a"]);
    arguments.extend(part.encoder);
    let start = format!("{start:.6}");
    arguments.extend(["-output_ts_offset", &start, "-muxdelay", "0"]);
    arguments.extend(["-muxpreload", "0", "-f", format, text(path)]);
    run(&tools.0, None, &arguments);
}

/// Write an MPEG-TS of `parts`, which follow each other in the time.
fn write_source(
    tools: &Tools,
    directory: &Path,
    name: &str,
    parts: &[Part],
    packets: Packets,
) -> Source {
    let mut joined = Vec::new();
    let (mut ends, mut tones) = (Vec::new(), Vec::new());
    for (index, part) in parts.iter().enumerate() {
        let own = directory.join(format!("{name}-{index}.ts"));
        let in_front = ends.last().copied().unwrap_or(0.0);
        let start = in_front + part.gap;
        write_part(tools, &own, part, start, "mpegts");
        let audio = ffmpeg::probe_media(&tools.1, &own).unwrap().audio.unwrap();
        let found = seconds_of(audio.start_time);
        assert!((found - start).abs() < 0.001, "{name} {index}: {found}");
        let sound = Sound::of(tools, &own);
        ends.push(found + sound.seconds());
        let own_tones = sound.tones();
        // Each second has a tone.
        assert_eq!(own_tones.len(), part.seconds as usize, "{name} {index}");
        tones.extend(own_tones.into_iter().map(|at| found + at));
        joined.extend(fs::read(&own).unwrap());
    }
    let starts: Vec<f64> = ends.iter().copied().take(parts.len() - 1).collect();
    tones.retain(|tone| starts.iter().all(|start| (tone - start).abs() > 0.25));
    let mut path = directory.join(format!("{name}.ts"));
    fs::write(&path, joined).unwrap();
    if packets != Packets::OneFrame {
        let copied = directory.join(format!("{name}-copied.ts"));
        let mut arguments = vec!["-nostdin", "-y", "-copyts", "-i", text(&path)];
        arguments.extend(match packets {
            Packets::ManyTwice => &["-map", "0:v", "-map", "0:a", "-map", "0:a"][..],
            _ => &["-map", "0"],
        });
        arguments.extend(["-c", "copy", "-muxpreload", "0"]);
        if let Packets::Many(options) = packets {
            arguments.extend(options);
        }
        arguments.extend(["-f", "mpegts", text(&copied)]);
        run(&tools.0, None, &arguments);
        path = copied;
    }
    Source {
        ends,
        tones,
        ..source_at(tools, path)
    }
}

/// The source at `path`, with nothing known about its audio.
pub(super) fn source_at(tools: &Tools, path: PathBuf) -> Source {
    let probe = ffmpeg::probe_media(&tools.1, &path).unwrap();
    // A WAV and a FLAC give no start.
    let start = probe.format_start_time.map_or(0.0, Rational::to_f64) * 1_000.0;
    Source {
        path,
        probe,
        start: start.round() as i64,
        ends: Vec::new(),
        tones: Vec::new(),
    }
}

// -- the sound of an output
// ---------------------------------------------------------------------------------

/// The audio of a file.
#[derive(PartialEq)]
pub(super) struct Sound {
    /// The bytes of the samples as 32-bit floats, with those of all channels beside each other.
    pub(super) bytes: Vec<u8>,
    pub(super) rate: u32,
    pub(super) channels: u32,
}

impl Sound {
    pub(super) fn of(tools: &Tools, path: &Path) -> Self {
        let audio = ["-v", "error", "-select_streams", "a:0", "-show_entries"];
        let audio = [
            &audio[..],
            &["stream=sample_rate,channels", "-of", "csv=p=0"],
        ]
        .concat();
        let answer = run(&tools.1, None, &[&audio[..], &[text(path)]].concat()).stdout;
        // An MPEG-TS has a second line, for its program.
        let answer = String::from_utf8(answer).unwrap();
        let mut values = answer.lines().next().unwrap().split(',');
        let mut value = || values.next().unwrap().parse().unwrap();
        let (rate, channels) = (value(), value());
        let raw = path.with_extension("f32");
        let raw_text = text(&raw);
        let arguments = ["-nostdin", "-y", "-i", text(path), "-map", "0:a:0"];
        let arguments = [&arguments[..], &["-f", "f32le", raw_text]].concat();
        run(&tools.0, None, &arguments);
        Self {
            bytes: fs::read(&raw).unwrap(),
            rate,
            channels,
        }
    }

    /// The samples of the first channel.
    pub(super) fn first_channel(&self) -> Vec<f32> {
        let (samples, _) = self.bytes.as_chunks::<4>();
        let samples = samples.iter().step_by(self.channels as usize);
        samples.map(|sample| f32::from_le_bytes(*sample)).collect()
    }

    pub(super) fn seconds(&self) -> f64 {
        self.first_channel().len() as f64 / f64::from(self.rate)
    }

    /// The start of each tone, in seconds: the first sample with 0.4 of the peak of the tone. An
    /// encoder can put noise in front of a tone.
    pub(super) fn tones(&self) -> Vec<f64> {
        self.tones_with_peaks().iter().map(|&(at, _)| at).collect()
    }

    /// [`Self::tones`], each with the peak of the tone.
    fn tones_with_peaks(&self) -> Vec<(f64, f32)> {
        let samples = self.first_channel();
        let length = self.rate as usize / 5;
        let mut found = Vec::new();
        let mut at = 0;
        while at < samples.len() {
            if samples[at].abs() < 0.01 {
                at += 1;
                continue;
            }
            let tone = &samples[at..samples.len().min(at + length)];
            let peak = tone.iter().fold(0.0_f32, |peak, one| peak.max(one.abs()));
            let start = tone.iter().position(|one| one.abs() >= 0.4 * peak).unwrap();
            if peak > 0.05 {
                found.push(((at + start) as f64 / f64::from(self.rate), peak));
            }
            at += start + length;
        }
        found
    }
}

// -- the jobs
// ---------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Job {
    Export,
    WithoutVideo,
    Loudness,
    Recognition,
}

const JOBS: [Job; 4] = [
    Job::Export,
    Job::WithoutVideo,
    Job::Loudness,
    Job::Recognition,
];

/// A piece: its source, and its In and Out points in milliseconds from the start of the file on.
type Piece = (usize, i64, i64);

/// The preset of the jobs: FLAC, which keeps each sample, in Matroska.
pub(super) fn flac(rate: Option<u32>, channels: AudioChannels) -> Preset {
    use AudioSampleRateSetting::{Fixed, Source};
    let mut preset = sample_preset("active");
    preset.container = Container::Mkv;
    preset.audio_encoder = "flac".to_owned();
    preset.audio_sample_rate = rate.map_or(Source, Fixed);
    preset.audio_channels = channels;
    preset
}

fn stereo() -> Preset {
    flac(Some(48_000), AudioChannels::Stereo)
}

/// The jobs of one test, which has a directory of its own.
pub(super) struct Bench {
    pub(super) tools: &'static Tools,
    pub(super) directory: TestDirectory,
    /// The audio stream that a job reads in place of the preferred one.
    pub(super) stream: Option<u32>,
}

/// What a job wrote, and how many graphs in front its command had.
pub(super) struct Output {
    pub(super) path: PathBuf,
    pub(super) sound: Sound,
    fronts: usize,
}

impl Bench {
    pub(super) fn new(tools: &'static Tools) -> Self {
        Self {
            tools,
            directory: TestDirectory::new(),
            stream: None,
        }
    }

    fn source(&self, name: &str, parts: &[Part], packets: Packets) -> Source {
        write_source(self.tools, &self.directory.path, name, parts, packets)
    }

    /// Run `job` on `pieces` of `sources`. Without `graphs`, the job runs as with an FFmpeg that
    /// cannot run graphs in front of its inputs.
    fn run(
        &self,
        job: Job,
        sources: &[&Source],
        pieces: &[Piece],
        preset: &Preset,
        graphs: bool,
    ) -> Result<Output, ExportErrorCode> {
        // A point of a piece, in the units of the pictures.
        let at = |source: usize, ms: i64| {
            let Source { probe, start, .. } = sources[source];
            let units = Rational::new(start + ms, 1_000).unwrap();
            let units = units.div(probe.video_time_base).unwrap();
            assert_eq!(units.den(), 1);
            Pts::new(units.num())
        };
        let pieces = pieces.iter().map(|&(source, start, end)| ExportPieceWire {
            source_id: source.to_string(),
            in_pts: at(source, start),
            out_pts: at(source, end),
        });
        self.run_pieces(job, sources, pieces.collect(), preset, graphs)
    }

    /// [`Self::run`], with the pieces of the request.
    pub(super) fn run_pieces(
        &self,
        job: Job,
        sources: &[&Source],
        pieces: Vec<ExportPieceWire>,
        preset: &Preset,
        graphs: bool,
    ) -> Result<Output, ExportErrorCode> {
        let output = self.directory.path.join(format!("{}.mkv", next_run_id()));
        let source = |(index, source): (usize, &&Source)| {
            let mut streams = source.probe.audio_streams.iter();
            let chosen = streams.find(|audio| Some(audio.index) == self.stream);
            ExportSourceWire {
                id: index.to_string(),
                path: text(&source.path).to_owned(),
                expected_revision: None,
                audio_stream: chosen.map(|audio| AudioStreamWire {
                    index: audio.index,
                    codec: audio.codec.clone(),
                    sample_rate: audio.sample_rate,
                    channels: audio.channels,
                }),
                audio_only: source.probe.audio_only,
            }
        };
        let streams = match job {
            Job::Export => ExportStreams::VideoAndAudio,
            _ => ExportStreams::AudioOnly,
        };
        let request = ExportRequestWire {
            pieces,
            sources: sources.iter().enumerate().map(source).collect(),
            segment_count: 1,
            output_path: text(&output).to_owned(),
            preset: preset.clone(),
            streams,
            audio_mode: ExportAudioMode::Encode,
            new_batch: false,
            adjusted_audio_gain_tenths_db: None,
            create_only: false,
        };
        let cannot: &FrontGraphProbe<'_> = &|_, _, _, _| Ok(FrontGraphSupport::Unsupported(None));
        let front_graph = if graphs { &probe_front_graphs } else { cannot };
        let fronts = match job {
            Job::Export | Job::WithoutVideo => self.export(&request, front_graph),
            Job::Loudness => self.audio(&request, None, front_graph, &output),
            Job::Recognition => self.audio(&request, Some(16_000), front_graph, &output),
        }?;
        Ok(Output {
            sound: Sound::of(self.tools, &output),
            path: output,
            fronts,
        })
    }

    fn export(
        &self,
        request: &ExportRequestWire,
        front_graph: &FrontGraphProbe<'_>,
    ) -> Result<usize, ExportErrorCode> {
        let prepared = prepare_export_with(
            PrepareRequest {
                request,
                app_data_directory: &self.directory.path.join("app"),
                cache_directory: &self.directory.path.join("cache"),
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &PreparationStageCell::default(),
                graph_file: &probe_graph_file_option,
                front_graph,
                fault: &has_fault,
            },
            |_| Ok(real_executables(self.tools)),
            ffmpeg::probe_media_until_canceled,
            ffmpeg::probe_first_audio_packet,
            ffmpeg::probe_audio_sample_rate_at,
            ffmpeg::probe_audio_gaps,
        )
        .map_err(|error| error.code)?;
        let command = prepared.audio_arguments.as_ref();
        let fronts = count_of_fronts(command.unwrap_or(&prepared.arguments));
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("42-7").unwrap();
        run_export_with(
            &slot,
            prepared,
            "42-7",
            |_event| {},
            |request, on_progress| run_export_process(request, on_progress),
            ffmpeg::probe_output_audio,
        )
        .map_err(|error| error.code)?;
        Ok(fronts)
    }

    fn audio(
        &self,
        request: &ExportRequestWire,
        sample_rate: Option<u32>,
        front_graph: &FrontGraphProbe<'_>,
        output: &Path,
    ) -> Result<usize, ExportErrorCode> {
        let prepared = prepare_audio_with(
            AudioPreparation {
                scope: request.plan_scope(),
                copy_audio: None,
                app_data_directory: &self.directory.path.join("app"),
                cache_directory: &self.directory.path.join("cache"),
                cancel: &AtomicBool::new(false),
                preview_windows: &PreviewWindows::default(),
                stage: &PreparationStageCell::default(),
                graph_file: &probe_graph_file_option,
                front_graph,
            },
            sample_rate,
            |_| Ok(real_executables(self.tools)),
            ffmpeg::probe_media_until_canceled,
            ffmpeg::probe_first_audio_packet,
            ffmpeg::probe_audio_sample_rate_at,
            ffmpeg::probe_audio_gaps,
        )
        .map_err(|error| error.code)?;
        let command = prepared.arguments.unwrap();
        // The command writes to its stdout. Here it writes a file.
        let (pipe, options) = command.split_last().unwrap();
        assert_eq!(pipe, "pipe:1");
        let mut arguments: Vec<&str> = options.iter().map(String::as_str).collect();
        arguments.extend(["-y", text(output)]);
        run(&self.tools.0, Some(prepared.work.path()), &arguments);
        Ok(count_of_fronts(&command))
    }

    /// Run `job` with graphs in front, and check the length of the output and the place of each
    /// tone. Return the count of the graphs in front.
    fn check(&self, job: Job, source: &Source, pieces: &[(i64, i64)], preset: &Preset) -> usize {
        self.check_run(job, source, pieces, preset, true)
    }

    /// [`Self::check`], where an FFmpeg that cannot run graphs in front runs the job without
    /// `graphs`.
    fn check_run(
        &self,
        job: Job,
        source: &Source,
        pieces: &[(i64, i64)],
        preset: &Preset,
        graphs: bool,
    ) -> usize {
        let of_the_source: Vec<Piece> = pieces.iter().map(|&(a, b)| (0, a, b)).collect();
        let name = format!("{job:?} {pieces:?} {:?}", preset.audio_channels);
        let output = self.run(job, &[source], &of_the_source, preset, graphs);
        let Output { sound, fronts, .. } = output.unwrap_or_else(|code| panic!("{name}: {code:?}"));
        let planned: i64 = pieces.iter().map(|(start, end)| end - start).sum();
        let planned = planned * i64::from(sound.rate) / 1_000;
        let found = sound.first_channel().len() as i64;
        assert!((found - planned).abs() <= 1, "{name}: {found} {planned}");

        let mut expected = Vec::new();
        // The parts of the output that hold the audio beside a change. Their tones do not count.
        let mut beside = Vec::new();
        let mut at = 0.0;
        for &(start, end) in pieces {
            let (start, end) = (start as f64 / 1_000.0, end as f64 / 1_000.0);
            let length = end - start;
            let inside = source
                .tones
                .iter()
                .filter(|&&tone| start <= tone && tone < end - 0.06);
            expected.extend(inside.map(|tone| at + tone - start));
            for change in &source.ends[..source.ends.len() - 1] {
                let place = change - start;
                let (from, to) = ((place - 0.25).max(0.0), (place + 0.25).min(length));
                beside.push((at + from, at + to));
            }
            at += length;
        }
        let mut tones = sound.tones();
        tones.retain(|tone| !beside.iter().any(|(start, end)| start < tone && tone < end));
        let near = |(one, other): (&f64, &f64)| (one - other).abs() < 0.003;
        assert!(
            tones.len() == expected.len() && tones.iter().zip(&expected).all(near),
            "{name}:\n{tones:.3?}\n{expected:.3?}"
        );
        fronts
    }

    /// Check that `job` gives the same audio with graphs in front, one for each piece, as without.
    fn check_same(&self, job: Job, sources: &[&Source], pieces: &[Piece], preset: &Preset) {
        let name = format!("{job:?} {pieces:?} {:?}", preset.audio_channels);
        let with = self.run(job, sources, pieces, preset, true).unwrap();
        let without = self.run(job, sources, pieces, preset, false).unwrap();
        assert!(with.fronts > 0 && without.fronts == 0, "{name}");
        assert!(!with.sound.tones().is_empty(), "{name}");
        assert_eq!(with.sound.bytes.len(), without.sound.bytes.len(), "{name}");
        assert!(with.sound == without.sound, "{name}");
    }

    /// The packets of the audio of `output`, which is MP3.
    fn packets(&self, output: &Output) -> Vec<u8> {
        let packets = output.path.with_extension("mp3");
        let arguments = ["-nostdin", "-y", "-i", text(&output.path), "-c", "copy"];
        let raw = ["-write_xing", "0", "-id3v2_version", "0", text(&packets)];
        run(&self.tools.0, None, &[&arguments[..], &raw].concat());
        fs::read(&packets).unwrap()
    }
}

fn count_of_fronts(command: &[String]) -> usize {
    command.iter().filter(|text| *text == "-/lavfi").count()
}

// -- a change inside of the marked parts, and beside them
// ---------------------------------------------------------------------------------

/// Run each job on a piece across the change of `parts`, between two pieces beside it: the first
/// one starts to decode in front of the change.
fn check_a_change(parts: [Part; 2]) {
    let Some(tools) = tools() else {
        return;
    };
    let bench = Bench::new(tools);
    let source = bench.source("changed", &parts, Packets::OneFrame);
    let mono = flac(Some(44_100), AudioChannels::Mono);
    let as_source = flac(None, AudioChannels::Source);
    let (exports, with_audio) = (&JOBS[..2], &JOBS[..3]);
    for (preset, jobs) in [
        (stereo(), &JOBS[..]),
        (mono, exports),
        (as_source, with_audio),
    ] {
        for &job in jobs {
            let pieces = [(13_000, 18_000), (7_000, 17_000), (2_000, 11_000)];
            assert_eq!(bench.check(job, &source, &pieces, &preset), 3);
        }
    }
}

#[test]
fn a_change_of_the_rate_and_the_layout_moves_no_audio() {
    check_a_change([aac(48_000, 2), aac(44_100, 1)]);
}

#[test]
fn a_change_from_stereo_to_surround_sound_moves_no_audio() {
    check_a_change([aac(48_000, 2), aac(48_000, 6)]);
}

#[test]
fn a_change_of_the_levels_for_a_downmix_moves_no_audio() {
    // FFmpeg 8 and later build the main graph again at such a change. The list does not show it, so
    // each source in AC-3 has graphs in front.
    let parts = [ac3_with_levels(false), ac3_with_levels(true)];
    check_a_change(parts);
    // Each side has the level of an export of a file with this side alone. A mix with the levels of
    // the other side is about 15 % louder or quieter in the first channel.
    let Some(tools) = tools() else {
        return;
    };
    let bench = Bench::new(tools);
    let source = bench.source("both", &parts, Packets::OneFrame);
    let alone = [("first", 0), ("second", 1)]
        .map(|(name, side)| bench.source(name, &parts[side..=side], Packets::OneFrame));
    let change = source.ends[0];
    for job in &JOBS[..3] {
        let run = |source: &Source, piece: Piece| {
            let output = bench.run(*job, &[source], &[piece], &stereo(), true);
            output.unwrap().sound.tones_with_peaks()
        };
        let across = run(&source, (0, 7_000, 17_000));
        // A tone that is not next to the change, by its time from the change on.
        let peak_at = |at: f64| {
            let mut tones = across.iter();
            let tone = tones.find(|(tone, _)| (7.0 + tone - change - at).abs() < 0.003);
            tone.unwrap_or_else(|| panic!("{job:?} {at}: {across:?}")).1
        };
        for (alone, (start, end), own_start) in [
            (&alone[0], (7_000, 11_000), -change),
            (&alone[1], (1_000, 4_000), 0.0),
        ] {
            let tones = run(alone, (0, start, end));
            assert_eq!(tones.len() as i64, (end - start) / 1_000, "{job:?}");
            for (at, peak) in tones {
                let found = peak_at(own_start + start as f64 / 1_000.0 + at);
                assert!(
                    (found - peak).abs() < 0.005 * peak,
                    "{job:?} {start} {at}: {found} {peak}"
                );
            }
        }
    }
}

#[test]
fn a_piece_behind_a_long_gap_has_a_graph_in_front_also_when_the_read_starts_in_the_gap() {
    let Some(tools) = tools() else {
        return;
    };
    let bench = Bench::new(tools);
    let second = Part {
        gap: 60.0,
        ..aac(44_100, 2)
    };
    let parts = [aac(48_000, 2), second];
    let source = bench.source("restart", &parts, Packets::OneFrame);
    // The second piece starts about 1 s behind the end of the gap. The read of its input gives one
    // frame in front of the gap, so the list has one rate and no change.
    let behind = ((source.ends[0] + 61.0) * 1_000.0).ceil() as i64;
    let pieces = [(3_000, 9_000), (behind, behind + 6_000)];
    for job in JOBS {
        assert_eq!(bench.check(job, &source, &pieces, &stereo()), 2);
        let pieces = pieces.map(|(start, end)| (0, start, end));
        let without = bench.run(job, &[&source], &pieces, &stereo(), false);
        let code = without.err();
        assert_eq!(code, Some(ExportErrorCode::AudioFormatChangeUnsupported));
    }
}

// -- packets with many frames
// ---------------------------------------------------------------------------------

/// Run each job on a source whose rate changes and whose packets hold many frames each. FFmpeg
/// calculates the times of all these frames but the first one, with the rate of the probe.
fn check_many_frames(rates: [u32; 2], options: &'static [&'static str]) {
    let Some(tools) = tools() else {
        return;
    };
    let bench = Bench::new(tools);
    let second = Part {
        seconds: 22.0,
        pictures: 22,
        ..aac(rates[1], 2)
    };
    let source = bench.source("many", &[aac(rates[0], 2), second], Packets::Many(options));
    let change = (source.ends[0] * 1_000.0).round() as i64;
    // A piece holds whole pictures of 40 ms.
    let behind = |ms: i64| (change + ms + 39) / 40 * 40;
    for job in JOBS {
        let pieces = [(7_000, behind(50)), (8_000, behind(1_000))];
        assert_eq!(bench.check(job, &source, &pieces, &stereo()), 2);
        // The read of this piece starts behind the change, so it finds one rate. No graph in front
        // is necessary, but the option against calculated times is.
        assert_eq!(bench.check(job, &source, &[(30_000, 33_000)], &stereo()), 0);
    }
}

#[test]
fn a_change_to_one_and_a_half_times_the_rate_moves_no_frame_of_a_packet() {
    check_many_frames([32_000, 48_000], &[]);
}

#[test]
fn a_change_to_three_times_the_rate_moves_no_frame_of_a_packet() {
    check_many_frames([16_000, 48_000], &[]);
}

#[test]
fn a_change_to_a_sixth_of_the_rate_moves_no_frame_of_a_packet() {
    // Each packet of the second part holds up to 0.64 s of audio.
    check_many_frames([48_000, 8_000], &["-max_delay", "1250000"]);
}

#[test]
fn a_cut_behind_a_change_of_the_rate_leaves_out_no_audio() {
    let Some(tools) = tools() else {
        return;
    };
    let bench = Bench::new(tools);
    let second = Part {
        seconds: 6.0,
        pictures: 6,
        ..aac(8_000, 2)
    };
    let third = Part {
        gap: 70.0,
        ..second
    };
    let parts = [aac(48_000, 2), second, third];
    let packets = Packets::Many(&["-max_delay", "1250000"]);
    let source = bench.source("gap", &parts, packets);
    // Up to 3 s behind the gap. The pictures of such an export take too long.
    let end = (source.ends[1] + 73.0) as i64 * 1_000;
    for job in &JOBS[1..] {
        assert_eq!(bench.check(*job, &source, &[(9_000, end)], &stereo()), 1);
    }
}

#[test]
fn the_option_against_calculated_times_reaches_the_audio_stream_that_the_job_reads() {
    let Some(tools) = tools() else {
        return;
    };
    let mut bench = Bench::new(tools);
    bench.stream = Some(2);
    let source = bench.source("two", &[aac(32_000, 2), aac(48_000, 2)], Packets::ManyTwice);
    for job in JOBS {
        assert_eq!(bench.check(job, &source, &[(7_000, 17_000)], &stereo()), 1);
    }
}

// -- the end of the audio
// ---------------------------------------------------------------------------------

#[test]
fn a_piece_behind_the_end_of_the_audio_has_its_length() {
    let Some(tools) = tools() else {
        return;
    };
    let bench = Bench::new(tools);
    // The audio stops 4 s in front of the pictures.
    let stops = |part: Part| Part {
        seconds: 8.0,
        pictures: 12,
        ..part
    };
    let later = |part: Part| Part { gap: 60.0, ..part };
    let mono = aac(44_100, 1);
    for (name, parts, pieces, fronts) in [
        (
            "alone",
            &[stops(aac(48_000, 2))][..],
            [(2_000, 11_000), (3_000, 5_000)],
            0,
        ),
        // The next audio comes 60 s later. The list does not reach it.
        (
            "later",
            &[stops(aac(48_000, 2)), later(mono)],
            [(2_000, 11_000), (3_000, 5_000)],
            2,
        ),
        (
            "changed",
            &[aac(48_000, 2), stops(mono)],
            [(9_000, 23_000), (3_000, 5_000)],
            2,
        ),
    ] {
        let source = bench.source(name, parts, Packets::OneFrame);
        for job in JOBS {
            let found = bench.check(job, &source, &pieces, &stereo());
            assert_eq!(found, fronts, "{name} {job:?}");
        }
    }
}

#[test]
fn an_export_without_video_has_no_other_sample_where_its_audio_ends() {
    let Some(tools) = tools() else {
        return;
    };
    let bench = Bench::new(tools);
    let ac3 = part(&["ac3", "-b:a", "192k"], 44_100, 2, 256);
    let as_source = flac(None, AudioChannels::Source);
    for (part, format, name) in [
        (aac(48_000, 2), "flv", "ends.flv"),
        (ac3, "matroska", "ends.mkv"),
    ] {
        let path = bench.directory.path.join(name);
        let rate = i64::from(part.rate);
        let part = Part {
            seconds: 4.0,
            pictures: 5,
            // The audio starts 40.6 ms behind the pictures.
            padding: part.padding + part.rate * 406 / 10_000,
            ..part
        };
        write_part(tools, &path, &part, 0.0, format);
        let list = ["-v", "error", "-select_streams", "a:0", "-show_entries"];
        let list = [&list[..], &["frame=pts_time,nb_samples", "-of", "csv=p=0"]].concat();
        let list = run(&tools.1, None, &[&list[..], &[text(&path)]].concat()).stdout;
        let list = String::from_utf8(list).unwrap();
        // The start of each frame in milliseconds, and its count of samples.
        let frame = |line: &str| {
            let (start, samples) = line.split_once(',').unwrap();
            let start = start.parse::<f64>().unwrap() * 1_000.0;
            (start.round() as i64, samples.parse::<i64>().unwrap())
        };
        let frames: Vec<(i64, i64)> = list.lines().map(frame).collect();
        let held: i64 = frames.iter().map(|(_, samples)| samples).sum();
        // The file has times in whole milliseconds, and the first one is 0.4 ms too late. FFmpeg
        // moves the times of the next frames nearer to their places. So this piece has all of its
        // samples, but the last frame ends in front of the Out point.
        let start = frames[0].0;
        let end = start + held * 1_000 / rate;
        let source = source_at(tools, path);
        for end in [end, end + 1] {
            let pieces = [(0, start, end)];
            bench.check_same(Job::WithoutVideo, &[&source], &pieces, &as_source);
        }
    }
}

// -- the samples of a job without graphs in front
// ---------------------------------------------------------------------------------

#[test]
fn a_graph_in_front_changes_no_sample_of_a_source_of_one_format() {
    let Some(tools) = tools() else {
        return;
    };
    let bench = Bench::new(tools);
    let as_source = flac(None, AudioChannels::Source);
    let mono = |rate| flac(Some(rate), AudioChannels::Mono);
    if has_encoder(tools, "s302m") {
        // The audio stops at 8 s and goes on much later, so the source has graphs in front.
        let first = Part {
            seconds: 8.0,
            pictures: 8,
            ..s302m(16, 2)
        };
        let source = bench.source(
            "s16",
            &[first, Part { gap: 60.0, ..first }],
            Packets::OneFrame,
        );
        let pieces = [(0, 1_000, 8_000), (0, 2_000, 5_000)];
        for (preset, job) in [
            (mono(48_000), Job::WithoutVideo),
            (mono(44_100), Job::WithoutVideo),
            (mono(44_100), Job::Loudness),
        ] {
            bench.check_same(job, &[&source], &pieces, &preset);
        }
    }
    let source = bench.source("ac3", &[ac3_with_levels(false)], Packets::OneFrame);
    let pieces = [(0, 1_000, 6_000), (0, 7_000, 9_000)];
    for (preset, job) in [
        (stereo(), Job::Export),
        (mono(44_100), Job::WithoutVideo),
        (as_source.clone(), Job::WithoutVideo),
        (as_source, Job::Loudness),
    ] {
        bench.check_same(job, &[&source], &pieces, &preset);
    }
}

#[test]
fn a_graph_in_front_keeps_the_audio_in_front_of_zero() {
    let Some(tools) = tools() else {
        return;
    };
    let bench = Bench::new(tools);
    // The clock of an MPEG-TS starts again after 2^33 / 90000 s, and FFmpeg gives the audio in
    // front of that a time below zero. These two files start 10 s in front of it.
    let start = 95_433.717_689;
    let encoder = &["ac3", "-b:a", "192k", "-mpegts_copyts", "1"];
    let across = Part {
        seconds: 20.0,
        pictures: 20,
        ..part(encoder, 48_000, 2, 256)
    };
    // The audio ends 2 s in front of zero, and the pictures go on.
    let in_front = Part {
        seconds: 8.0,
        ..across
    };
    let jobs_of: [(&str, Part, &[&[Piece]]); 2] = [
        (
            "across",
            across,
            &[
                &[(0, 1_000, 6_000)],
                &[(0, 6_000, 15_000)],
                &[(0, 13_000, 16_000), (0, 2_000, 5_000)],
            ],
        ),
        ("in-front", in_front, &[&[(0, 5_000, 14_000)]]),
    ];
    for (name, part, jobs) in jobs_of {
        let path = bench.directory.path.join(format!("{name}.ts"));
        write_part(tools, &path, &part, start, "mpegts");
        let source = source_at(tools, path);
        assert_eq!(source.start, -10_000, "{name}");
        for pieces in jobs {
            for job in &JOBS[..2] {
                bench.check_same(*job, &[&source], pieces, &stereo());
            }
        }
    }
}

#[test]
fn a_piece_on_each_side_of_a_change_keeps_its_samples() {
    let Some(tools) = tools() else {
        return;
    };
    let bench = Bench::new(tools);
    let mp2 = |channels| part(&["mp2", "-b:a", "128k"], 48_000, channels, 481);
    let mono = flac(Some(44_100), AudioChannels::Mono);
    let mut sources = vec![("mp2", [mp2(2), mp2(1)])];
    if has_encoder(tools, "s302m") {
        // Only the sample format changes.
        sources.push(("s302m", [s302m(16, 2), s302m(24, 2)]));
    }
    for (name, parts) in sources {
        let source = bench.source(name, &parts, Packets::OneFrame);
        for job in &JOBS[..2] {
            for piece in [(0, 3_000, 9_000), (0, 13_000, 18_000)] {
                bench.check_same(*job, &[&source], &[piece], &mono);
            }
            assert_eq!(bench.check(*job, &source, &[(7_000, 17_000)], &mono), 1);
        }
    }
}

#[test]
fn an_export_to_mp3_without_video_keeps_its_packets() {
    let Some(tools) = tools().filter(|tools| has_encoder(tools, "libmp3lame")) else {
        return;
    };
    let bench = Bench::new(tools);
    let mp3 = |rate| Preset {
        audio_encoder: "libmp3lame".to_owned(),
        ..flac(rate, AudioChannels::Source)
    };
    let check = |sources: &[&Source], pieces: &[Piece], preset: &Preset| {
        let job = Job::WithoutVideo;
        let [with, without] = [true, false].map(|graphs| {
            let output = bench.run(job, sources, pieces, preset, graphs).unwrap();
            assert_eq!(output.sound.channels, 2);
            assert_eq!(output.fronts > 0, graphs);
            bench.packets(&output)
        });
        assert!(!with.is_empty());
        assert!(with == without, "{pieces:?}");
    };
    let sides = [(0, 3_000, 9_000), (0, 13_000, 18_000)];
    let parts = [ac3_with_levels(false), ac3_with_levels(true)];
    let ac3 = bench.source("ac3", &parts, Packets::OneFrame);
    for rate in [None, Some(44_100)] {
        for piece in sides {
            check(&[&ac3], &[piece], &mp3(rate));
        }
    }
    if has_encoder(tools, "s302m") {
        let parts = [s302m(16, 6), s302m(24, 6)];
        let source = bench.source("s302m", &parts, Packets::OneFrame);
        for piece in sides {
            check(&[&source], &[piece], &mp3(Some(44_100)));
        }
    }
    // Two sources of one format each. Only the one in AC-3 has a graph in front.
    let surround = bench.source("surround", &[ac3_with_levels(false)], Packets::OneFrame);
    let stereo = bench.source("stereo", &[aac(48_000, 2)], Packets::OneFrame);
    for sources in [[&surround, &stereo], [&stereo, &surround]] {
        check(
            &sources,
            &[(0, 2_000, 5_000), (1, 3_000, 6_000)],
            &mp3(None),
        );
    }
}

// -- an FFmpeg that cannot run the graphs
// ---------------------------------------------------------------------------------

#[test]
fn a_job_that_needs_the_graphs_in_front_fails_without_them() {
    let Some(tools) = tools() else {
        return;
    };
    let bench = Bench::new(tools);
    let source = bench.source(
        "changed",
        &[aac(48_000, 2), aac(44_100, 1)],
        Packets::OneFrame,
    );
    let run = |job, pieces: &[Piece]| bench.run(job, &[&source], pieces, &stereo(), false);
    for job in JOBS {
        // Across the change, and a second input that starts in front of it.
        let behind = [(0, 2_000, 4_000), (0, 14_000, 16_000)];
        for pieces in [&[(0, 7_000, 17_000)][..], &behind] {
            let code = run(job, pieces).err();
            assert_eq!(code, Some(ExportErrorCode::AudioFormatChangeUnsupported));
        }
        // The input of the first piece reads the change in front of its In point.
        assert_eq!(run(job, &behind[1..]).unwrap().fronts, 0);
    }
    // The rate changes from 44100 Hz to 48000 Hz behind a gap. Between the two lie 0.17 s of audio
    // with a gap on each side, which is too short for its rate to show in the times.
    let behind_a_gap = |gap, seconds, pictures, rate| Part {
        seconds,
        pictures,
        gap,
        ..aac(rate, 2)
    };
    let parts = [
        behind_a_gap(0.0, 4.0, 4, 48_000),
        behind_a_gap(1.5, 5.0, 6, 44_100),
        behind_a_gap(1.5, 0.17, 1, 48_000),
        behind_a_gap(1.8, 8.0, 8, 48_000),
    ];
    let source = bench.source("short", &parts, Packets::OneFrame);
    // The first picture of the second part. Its audio ends about 5.04 s behind that.
    let picture = ((source.ends[0] + 1.5) * 1_000.0).ceil() as i64;
    for job in JOBS {
        let run = |length| {
            let pieces = [(0, picture + 1_000, picture + length)];
            bench.run(job, &[&source], &pieces, &stereo(), false)
        };
        let code = run(5_400).err();
        assert_eq!(code, Some(ExportErrorCode::AudioFormatChangeUnsupported));
        // The last frame in front of the gap ends the read.
        assert_eq!(run(5_000).unwrap().fronts, 0);
    }
}

#[test]
fn a_job_without_the_graphs_fails_when_a_seek_lands_in_front_of_a_change() {
    let Some(tools) = tools() else {
        return;
    };
    let bench = Bench::new(tools);
    let ac3 = |seconds: u32, channels| Part {
        seconds: f64::from(seconds),
        pictures: seconds,
        ..part(&["ac3", "-b:a", "192k"], 48_000, channels, 256)
    };
    // The audio is in 5.1 from 11 s to 14 s.
    let parts = [ac3(11, 2), ac3(3, 6), ac3(12, 2)];
    for name in ["keyframes.mkv", "keyframes.mp4"] {
        let audio = bench.source("audio", &parts, Packets::OneFrame);
        // The pictures have a keyframe each 10 s.
        let path = bench.directory.path.join(name);
        let mut arguments = vec!["-nostdin", "-y", "-f", "lavfi", "-i"];
        arguments.extend(["testsrc2=s=64x64:r=25:d=26", "-i", text(&audio.path)]);
        arguments.extend(["-map", "0:v", "-map", "1:a", "-c:v", "libx264"]);
        arguments.extend(["-preset", "ultrafast", "-g", "250", "-pix_fmt", "yuv420p"]);
        arguments.extend(["-c:a", "copy", text(&path)]);
        run(&tools.0, None, &arguments);
        let source = Source {
            ends: audio.ends,
            tones: audio.tones,
            ..source_at(tools, path)
        };
        // The seek to 19 s lands at 10 s.
        let pieces = [(2_000, 3_000), (24_000, 25_000)];
        for job in JOBS {
            assert_eq!(bench.check(job, &source, &pieces, &stereo()), 2, "{name}");
            let both = pieces.map(|(start, end)| (0, start, end));
            let code = bench.run(job, &[&source], &both, &stereo(), false).err();
            assert_eq!(code, Some(ExportErrorCode::AudioFormatChangeUnsupported));
            // FFmpeg writes nothing in front of the first piece of a job.
            let alone = &pieces[1..];
            let fronts = bench.check_run(job, &source, alone, &stereo(), false);
            assert_eq!(fronts, 0, "{name}");
        }
    }
}

#[test]
fn a_job_without_the_graphs_fails_when_the_old_audio_can_end_in_the_first_piece() {
    let Some(tools) = tools() else {
        return;
    };
    let bench = Bench::new(tools);
    let ac3 = |channels, gap| Part {
        seconds: 4.0,
        pictures: 4,
        gap,
        ..part(&["ac3", "-b:a", "192k"], 44_100, channels, 256)
    };
    let audio = bench.source("audio", &[ac3(2, 0.0), ac3(6, 1.0)], Packets::OneFrame);
    // The times of an MKV are whole milliseconds, and its audio starts at zero.
    let path = bench.directory.path.join("rounded.mkv");
    let arguments = ["-nostdin", "-y", "-i", text(&audio.path), "-c", "copy"];
    run(&tools.0, None, &[&arguments[..], &[text(&path)]].concat());
    let source = Source {
        ends: audio.ends,
        tones: audio.tones,
        ..source_at(tools, path)
    };
    assert_eq!(source.start, 0);
    let list = ["-v", "error", "-select_streams", "a:0", "-show_entries"];
    let entries = ["frame=pts_time,channels", "-of", "csv=p=0"];
    let list = [&list[..], &entries, &[text(&source.path)]].concat();
    let list = String::from_utf8(run(&tools.1, None, &list).stdout).unwrap();
    let mut old = list.lines().filter_map(|line| line.strip_suffix(",2"));
    let last_start: f64 = old.next_back().unwrap().parse().unwrap();
    // The end of the last old frame, in milliseconds. FFmpeg can end it 0.5 ms later.
    let old_end = (last_start + 1_536.0 / 44_100.0) * 1_000.0;
    let behind = old_end.ceil() as i64;
    assert!(behind as f64 - old_end < 0.4, "{old_end}");
    for job in &JOBS[1..] {
        let piece = [(behind, behind + 4_000)];
        assert_eq!(bench.check(*job, &source, &piece, &stereo()), 1);
        let piece = piece.map(|(start, end)| (0, start, end));
        let code = bench.run(*job, &[&source], &piece, &stereo(), false).err();
        assert_eq!(code, Some(ExportErrorCode::AudioFormatChangeUnsupported));
        // One millisecond later, FFmpeg reads the change before it writes.
        let later = [(0, behind + 1, behind + 4_001)];
        bench.check_same(*job, &[&source], &later, &stereo());
    }
}

#[test]
fn a_job_without_the_graphs_runs_when_ffmpeg_reads_no_change_behind_audio_that_it_wrote() {
    let Some(tools) = tools() else {
        return;
    };
    let bench = Bench::new(tools);
    // The audio stops at 12 s, and the pictures go on up to 20 s. Then it has another rate.
    let first = Part {
        pictures: 20,
        ..aac(48_000, 2)
    };
    let second = Part {
        gap: 8.0,
        ..aac(44_100, 2)
    };
    let source = bench.source("gap", &[first, second], Packets::OneFrame);
    // The last picture in front of the last frame of the first part, which has 1024 samples.
    let last_frame = source.ends[0] - 1_024.0 / 48_000.0;
    let last_picture = (last_frame * 25.0).floor() as i64 * 40;
    assert!(last_picture > 11_900, "{last_picture}");
    for job in JOBS {
        for piece in [(7_000, last_picture), (15_000, 24_000)] {
            let fronts = bench.check_run(job, &source, &[piece], &stereo(), false);
            assert_eq!(fronts, 0, "{job:?} {piece:?}");
        }
        // Up to a point in the gap, FFmpeg reads on until it finds the second part.
        let across = [(0, 7_000, 15_000)];
        let code = bench.run(job, &[&source], &across, &stereo(), false).err();
        assert_eq!(code, Some(ExportErrorCode::AudioFormatChangeUnsupported));
    }
    // The decoder of MP2 gives the first frame of the second part the rate of the first part. So
    // FFmpeg writes this frame before it reads the change, also when the piece starts in the gap.
    let mp2 = |rate, padding| part(&["mp2", "-b:a", "192k"], rate, 2, padding);
    let parts = [
        Part {
            pictures: 20,
            ..mp2(48_000, 481)
        },
        Part {
            gap: 8.0,
            ..mp2(44_100, 481)
        },
    ];
    let source = bench.source("mp2", &parts, Packets::OneFrame);
    for job in JOBS {
        let in_the_gap = [(0, 15_000, 24_000)];
        let code = bench.run(job, &[&source], &in_the_gap, &stereo(), false);
        let code = code.err();
        assert_eq!(code, Some(ExportErrorCode::AudioFormatChangeUnsupported));
    }
}

#[test]
fn a_job_without_the_graphs_fails_when_the_old_audio_reaches_into_the_first_piece() {
    let Some(tools) = tools() else {
        return;
    };
    let bench = Bench::new(tools);
    // The second recording starts 50 ms in front of the end of the audio of the first one.
    let second = Part {
        gap: -0.05,
        ..aac(44_100, 1)
    };
    let source = bench.source("overlap", &[aac(48_000, 2), second], Packets::OneFrame);
    // The first picture of the second recording has the time of its first audio. So the change is
    // not behind the In point, but some of the old audio is.
    let picture = ((source.ends[0] - 0.05) * 1_000.0).ceil() as i64;
    for job in JOBS {
        let run = |start| {
            let pieces = [(0, start, start + 5_000)];
            bench.run(job, &[&source], &pieces, &stereo(), false)
        };
        let code = run(picture).err();
        assert_eq!(code, Some(ExportErrorCode::AudioFormatChangeUnsupported));
        // Behind the end of the old audio, FFmpeg reads the change before it writes.
        assert_eq!(run(picture + 80).unwrap().fronts, 0);
    }
}
