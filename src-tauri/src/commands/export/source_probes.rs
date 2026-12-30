//! The first pass of preparation over the sources: the revision, the re-probe, the kind of the
//! file, the audio stream that the user chose, and the corrections of the audio probe (ADR 010, ADR
//! 014, ADR 070, ADR 109).

use super::preparation_clock::{PreparationStage, PreparationStageCell};
use super::request::{ExportSourceWire, PlanScope, ResolvedRequest};
use super::ExportCommandError;
use crate::commands::media::{map_probe_error, ImportMediaErrorCode};
use crate::ffmpeg::export::flv_input::FlvInput;
use crate::ffmpeg::export::{ExportErrorCode, PlanSource};
use crate::ffmpeg::pictures::PictureRun;
use crate::ffmpeg::{AudioFrames, AudioProbe, FirstAudioPacket, MediaProbe, ProbeError};
use crate::flv::cache::Revision;
use crate::flv::growth::{self, Verdict};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// Make the audio stream that `wire` names the stream that every later step of preparation reads
/// (ADR 070): the first packet, the gaps, the plan, the copy of the audio and its tags, and the
/// map. The caller calls this only for a request that writes audio, after its own probe of the
/// source, and also after "Export anyway" (ADR 024).
///
/// A source with no override keeps its preferred stream. A source with an override takes the
/// full probe of the stream with that absolute index, or refuses with `audioStreamChanged` when the
/// file is an FLV, which holds no override, when it has no such stream, or when its codec, its
/// sample rate or its channel count differs from the request. It never takes another stream in its place, also when the chosen stream holds no
/// packets: the plan then refuses an export with no video with `sourceHasNoAudio`, and an export
/// with video writes silence for it, as for a preferred stream (ADR 036, ADR 053).
fn take_requested_audio_stream(
    probe: &mut MediaProbe,
    wire: &ExportSourceWire,
) -> Result<(), ExportCommandError> {
    let Some(requested) = wire.audio_stream.as_ref() else {
        return Ok(());
    };
    let changed = |detail: String| {
        Err(ExportCommandError::with_detail(
            ExportErrorCode::AudioStreamChanged,
            format!("{}: {detail}", wire.id),
        ))
    };
    // An FLV has one audio stream for QuipClip, and its inputs map it as `0:a:0`, so it holds no
    // override. The page sets none for an FLV, so a request with one names a file that is now an
    // FLV, as after "Export anyway". The test is the one of `flv_input_for`.
    if probe.format_names.iter().any(|name| name == "flv") {
        return changed("the file is an FLV, which holds no audio stream override".to_owned());
    }
    let Some(found) = probe.take_audio_stream(requested.index) else {
        return changed(format!("no audio stream {}", requested.index));
    };
    if found.codec != requested.codec {
        return changed(format!(
            "audio stream {} has codec {:?}, the request names {:?}",
            requested.index, found.codec, requested.codec
        ));
    }
    if found.sample_rate != requested.sample_rate {
        return changed(format!(
            "audio stream {} has sample rate {:?}, the request names {:?}",
            requested.index, found.sample_rate, requested.sample_rate
        ));
    }
    if found.channels != requested.channels {
        return changed(format!(
            "audio stream {} has {:?} channels, the request names {:?}",
            requested.index, found.channels, requested.channels
        ));
    }
    Ok(())
}

/// What the first pass over the sources gives ([`probe_sources`]): the path and the corrected
/// probe of each source, in the order of its first piece.
pub(super) struct ProbedSources {
    pub(super) paths: Vec<PathBuf>,
    pub(super) probes: Vec<MediaProbe>,
}

impl ProbedSources {
    /// The sources of the plan, each with its audio frames of `frames`, which has one entry for
    /// each source in the same order. `flv_inputs` and `pictures` are in that order too. The first
    /// one can be empty for a caller that found no FLV input, which then copies no audio either. The
    /// second one can be empty for a caller that read no pictures.
    pub(super) fn plan_sources<'a>(
        &'a self,
        frames: &'a [AudioFrames],
        flv_inputs: &[Option<FlvInput>],
        pictures: &'a [Vec<PictureRun>],
    ) -> Vec<PlanSource<'a>> {
        self.paths
            .iter()
            .zip(&self.probes)
            .zip(frames)
            .enumerate()
            .map(|(index, ((path, probe), audio_frames))| PlanSource {
                path,
                probe,
                audio_frames,
                other_audio_config: matches!(
                    flv_inputs.get(index),
                    Some(Some(flv)) if flv.other_audio_config()
                ),
                pictures: pictures.get(index).map_or(&[], Vec::as_slice),
            })
            .collect()
    }
}

/// The first pass of preparation over the sources of `resolved`, in the order of their first
/// piece: the revision check, the re-probe, the check of the kind (ADR 109), the audio stream that
/// the user chose (ADR 070), and the two reads of [`correct_audio_probe`]. [`prepare_plan_with`] and
/// [`prepare_timing_with`] share it.
///
/// [`prepare_plan_with`]: super::plan_preparation::prepare_plan_with
/// [`prepare_timing_with`]: super::plan_preparation::prepare_timing_with
pub(super) fn probe_sources<Probe, FirstPacket, RateAt>(
    scope: PlanScope<'_>,
    resolved: &ResolvedRequest<'_>,
    ffprobe: &Path,
    cancel: &AtomicBool,
    stage: &PreparationStageCell,
    mut probe: Probe,
    mut first_audio_packet: FirstPacket,
    mut audio_sample_rate_at: RateAt,
) -> Result<ProbedSources, ExportCommandError>
where
    Probe: FnMut(&Path, &Path, &AtomicBool) -> Result<MediaProbe, ProbeError>,
    FirstPacket:
        FnMut(&Path, &Path, u32, &AtomicBool) -> Result<Option<FirstAudioPacket>, ProbeError>,
    RateAt: FnMut(&Path, &Path, u64, u32, &AtomicBool) -> Result<Option<u32>, ProbeError>,
{
    let canceled = || cancel.load(std::sync::atomic::Ordering::SeqCst);
    let mut paths: Vec<PathBuf> = Vec::with_capacity(resolved.sources.len());
    let mut probes: Vec<MediaProbe> = Vec::with_capacity(resolved.sources.len());
    for (index, wire) in resolved.sources.iter().enumerate() {
        let source = PathBuf::from(&wire.path);

        // Before the re-probe, the first of the steps here that can spend tens of seconds.
        if canceled() {
            return Err(ExportCommandError::new(ExportErrorCode::Canceled));
        }
        stage.enter_for(PreparationStage::RevisionCheck, Some(index));
        // A cancel that arrives during the read of the revision wins over a mismatch.
        check_source_revision(wire).map_err(|error| {
            if canceled() {
                ExportCommandError::new(ExportErrorCode::Canceled)
            } else {
                error
            }
        })?;
        // After the read of the revision, which can block on a share. A helper that the watchdog
        // abandoned during that read must not start ffprobe when the read returns.
        if canceled() {
            return Err(ExportCommandError::new(ExportErrorCode::Canceled));
        }
        // The re-probe stops on the flag, so a cancel does not wait for `PROBE_TIMEOUT` on a
        // share that stopped answering.
        stage.enter(PreparationStage::ReProbe);
        let mut source_probe = probe(ffprobe, &source, cancel).map_err(|error| match error {
            ProbeError::Canceled => ExportCommandError::new(ExportErrorCode::Canceled),
            other => map_reprobe_error(other),
        })?;
        // ADR 109: the pieces count the ticks of the video, or of the audio of an audio source. So a
        // file of the other kind gives them another meaning, also after "Export anyway".
        if source_probe.audio_only != wire.audio_only {
            let now = if source_probe.audio_only {
                "the file has no video any more"
            } else {
                "the file has a video now"
            };
            return Err(ExportCommandError::with_detail(
                ExportErrorCode::SourceKindChanged,
                format!("{}: {now}", wire.id),
            ));
        }
        // ADR 070: the stream that the user chose replaces the preferred one before any read of
        // the audio, so each later step reads it. A request that writes no audio reads no stream,
        // so it does not check the one that it names.
        if scope.streams.writes_audio() {
            take_requested_audio_stream(&mut source_probe, wire)?;
        }
        let rate_readable = rate_readable_from_packets(&source_probe.format_names);
        if let Some(audio) = source_probe.audio.as_mut().filter(|audio| {
            scope.streams.writes_audio() && (audio.sample_rate.is_some() || rate_readable)
        }) {
            stage.enter(PreparationStage::AudioReads);
            correct_audio_probe(
                ffprobe,
                &source,
                audio,
                cancel,
                &mut first_audio_packet,
                &mut audio_sample_rate_at,
            )?;
        }
        paths.push(source);
        probes.push(source_probe);
    }
    Ok(ProbedSources { paths, probes })
}

/// Whether the demuxer of `format_names` gives a stream an id that [`correct_audio_probe`] can read
/// a sample rate the re-probe missed by: `mpegts` and `mpeg`, the two that ADR 014 measurement 25
/// measured.
///
/// The plan refuses audio without a sample rate whatever its start. In any other container, the
/// reads of [`correct_audio_probe`] cannot give that rate, so a stream without one is not read: the
/// first read alone can spend up to [`crate::ffmpeg::probe::PROBE_TIMEOUT`] before the same
/// refusal.
pub(super) fn rate_readable_from_packets(format_names: &[String]) -> bool {
    format_names
        .iter()
        .any(|name| name == "mpegts" || name == "mpeg")
}

/// Correct what the re-probe reports about the audio stream of an export that writes audio, from
/// the first packet of the stream.
///
/// The re-probe analyzes about the first 5 s of the file. In a Matroska, MPEG-TS or MPEG-PS
/// source whose audio starts later, it reports the start of the container as the start of the
/// audio, and in MPEG-TS and MPEG-PS a sample rate of 0 (ADR 014 measurements 22, 24 and 25). The
/// plan reads the start for the cut of the silence in front of the audio, when the read of the gaps
/// failed or found no frame (ADR 096). It refuses audio without a sample rate with
/// `sourceAudioRateUnknown`.
///
/// 1. `first_audio_packet` reads the first packet of the stream. When it finds none and reports no
///    error, [`crate::ffmpeg::AudioProbe::take_no_packet`] marks the stream as one that holds no
///    audio, unless the container counts packets or records a duration for it. The plan then
///    generates silence instead of reading the stream (ADR 014 measurement 26). The other steps do
///    not run.
/// 2. Only when the re-probe reported no sample rate, and the packet has a position and the stream
///    an id, `audio_sample_rate_at` reads the rate again from the position of that packet.
/// 3. [`crate::ffmpeg::AudioProbe::take_first_packet`] corrects the start, and the length with
///    it, from the time of the packet.
///
/// These reads only add accuracy, so they never fail the export. A read that cannot start, exits
/// unsuccessfully, writes an answer that does not parse, or times out leaves the values of the
/// re-probe, as they were before these reads existed. So does a read that finds no packet but
/// reports an error, which [`crate::ffmpeg::probe_first_audio_packet`] returns as a failure. A
/// cancel that stops a read ends the run as canceled. The flag is also read before each one, so
/// a cancel that came during the re-probe starts no read, and each read can spend up to
/// [`crate::ffmpeg::probe::PROBE_TIMEOUT`]. The caller reads it once more after the last one.
fn correct_audio_probe<FirstPacket, RateAt>(
    ffprobe: &Path,
    source: &Path,
    audio: &mut AudioProbe,
    cancel: &AtomicBool,
    first_audio_packet: FirstPacket,
    audio_sample_rate_at: RateAt,
) -> Result<(), ExportCommandError>
where
    FirstPacket:
        FnOnce(&Path, &Path, u32, &AtomicBool) -> Result<Option<FirstAudioPacket>, ProbeError>,
    RateAt: FnOnce(&Path, &Path, u64, u32, &AtomicBool) -> Result<Option<u32>, ProbeError>,
{
    let canceled = || {
        cancel
            .load(std::sync::atomic::Ordering::SeqCst)
            .then(|| ExportCommandError::new(ExportErrorCode::Canceled))
    };
    if let Some(error) = canceled() {
        return Err(error);
    }
    let packet = match first_audio_packet(ffprobe, source, audio.index, cancel) {
        Ok(Some(packet)) => packet,
        Err(ProbeError::Canceled) => {
            return Err(ExportCommandError::new(ExportErrorCode::Canceled))
        }
        // The read found no packet of the stream and reported no error. The container can still
        // show that the stream holds audio, and then the values of the re-probe stand.
        Ok(None) => {
            audio.take_no_packet();
            return Ok(());
        }
        // A read that failed: the values of the re-probe stand.
        Err(_) => return Ok(()),
    };
    if audio.sample_rate.is_none() {
        if let Some((position, stream_id)) = packet.position.zip(packet.stream_id) {
            if let Some(error) = canceled() {
                return Err(error);
            }
            match audio_sample_rate_at(ffprobe, source, position, stream_id, cancel) {
                Ok(rate) => audio.sample_rate = rate,
                Err(ProbeError::Canceled) => {
                    return Err(ExportCommandError::new(ExportErrorCode::Canceled));
                }
                // The rate stays unknown, and the plan refuses the audio as before.
                Err(_) => {}
            }
        }
    }
    if let Some(time) = packet.time {
        audio.take_first_packet(time);
    }
    Ok(())
}

/// Refuse a source file whose revision differs from the one the request expects.
///
/// The segments name frames of the revision that the user marked them against. An export that
/// waited in the queue can find another file at the path, and its cut would then name other
/// frames. The file is read the way `import_media` read it, so the two revisions compare as
/// equals when the file did not change. Preparation checks each source of the pieces, and the
/// detail of a mismatch is the id of the source (ADR 053).
///
/// The comparison has the limits of the revision of ADR 010. It does not see a replacement of
/// the same size inside the same second of modification time, a copy that keeps the
/// modification time, or a change after this one read. The read has no time bound of its own,
/// as the read of discovery has none. The watchdog of [`run_export_job_with`] bounds both.
///
/// A read that fails is not a mismatch. The re-probe and [`build_plan`] report a file that is
/// gone, or that is no longer a regular file, with codes of their own. The frontend check of
/// ADR 024 follows the same rule.
///
/// An FLV that a recorder still writes holds its revision in its first `size` bytes, as its
/// fingerprint shows, and the FLV input of the source stops at that size (ADR 058).
///
/// [`build_plan`]: crate::ffmpeg::export::build_plan
/// [`run_export_job_with`]: super::run_export_job_with
pub(in crate::commands) fn check_source_revision(
    source: &ExportSourceWire,
) -> Result<(), ExportCommandError> {
    let Some(expected) = source.expected_revision else {
        return Ok(());
    };
    let Ok(actual) = crate::commands::media::validate_media(&source.path) else {
        return Ok(());
    };
    let revision = Revision {
        path: actual.path_text.clone(),
        size: expected.size,
        mtime: expected.mtime,
    };
    match growth::verdict(&revision, &actual.path, actual.size, actual.mtime) {
        Verdict::Same | Verdict::Grown => Ok(()),
        Verdict::Changed => Err(ExportCommandError::with_detail(
            ExportErrorCode::SourceRevisionMismatch,
            source.id.clone(),
        )),
    }
}

/// Translate the shared ffprobe mapping of `commands::media` into the export vocabulary.
///
/// The re-probe runs the same ffprobe the import ran, so it fails in the same four ways.
/// Reusing `map_probe_error` keeps one mapping from a `ProbeError` to a code, a diagnostic,
/// and an exit code, rather than letting a second copy drift away from it. The probe of a
/// finished file (`read_finished_output`, for [`verified_audio_output`] and
/// [`verified_copy_streams`]) runs the same ffprobe through the same runner. It uses this mapping
/// only for a probe that cannot start or that
/// times out: an exit failure or a parse failure there is a wrong output, not a fault of the
/// source, and a cancel ends the run as canceled.
///
/// The timeout matters more here than it does on the import path. The run holds the single
/// export slot while the re-probe runs, so an unbounded probe would hold it for the rest of the
/// process's life, and every later export would wait behind it in the queue.
///
/// [`verified_audio_output`]: super::output_checks::verified_audio_output
/// [`verified_copy_streams`]: super::output_checks::verified_copy_streams
pub(super) fn map_reprobe_error(error: ProbeError) -> ExportCommandError {
    let mapped = map_probe_error(error);
    let code = match mapped.code {
        ImportMediaErrorCode::FfprobeSpawnFailed => ExportErrorCode::FfprobeSpawnFailed,
        ImportMediaErrorCode::FfprobeProcessFailed => ExportErrorCode::FfprobeProcessFailed,
        ImportMediaErrorCode::FfprobeParseFailed => ExportErrorCode::FfprobeParseFailed,
        ImportMediaErrorCode::FfprobeTimedOut => ExportErrorCode::FfprobeTimedOut,
        // `map_probe_error` produces exactly the four codes above for the four ways a probe
        // fails. Its fifth variant, `Canceled`, comes only from a probe that holds a cancel
        // flag, and the re-probe and the output probe handle it before this mapping. This arm
        // is therefore unreachable. It reports rather than panics: a new probe failure mode
        // must not take an export worker down with it.
        _ => {
            debug_assert!(false, "map_probe_error produced an unexpected code");
            ExportErrorCode::FfprobeProcessFailed
        }
    };
    ExportCommandError {
        detail: mapped.detail,
        exit_code: mapped.exit_code,
        ..ExportCommandError::new(code)
    }
}
