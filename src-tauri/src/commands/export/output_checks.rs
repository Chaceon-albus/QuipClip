//! The success checks of an output after `ffmpeg` exited zero, which are obligation 4 of [`super`].

use super::events::duration_microseconds;
use super::source_probes::map_reprobe_error;
use super::ExportCommandError;
use crate::ffmpeg::export::{
    verify_audio_output, verify_copied_audio_output, verify_copy_streams, AudioOutputMismatch,
    ExportErrorCode, ProgressSnapshot,
};
use crate::ffmpeg::{OutputAudioProbe, ProbeError};
use crate::time::Rational;

/// Decide whether an ffmpeg that exited zero actually wrote the video that was planned.
///
/// ADR 014 requires this comparison and ADR 016 records why it cannot be skipped: ffmpeg
/// exits **zero** when it refuses to overwrite the reserved file, having written no frames at
/// all, so the exit status alone cannot tell a finished export from an empty one.
///
/// The count of the frames that the graph gave to the encoder must be equal
/// ([`ProgressSnapshot::graph_frames`]). Fewer frames mean that the seek or the read lost pictures, or
/// that a segment did not start at its frame 0. The graph cuts each segment at its planned count
/// (ADR 100), so one graph never writes more frames, and an equal sum means that each segment has its
/// own count.
///
/// The count of the frames that ffmpeg wrote is not enough. FFmpeg 6.1 and older write a frame again
/// where the graph left a hole, so a file without the end of a segment could reach the planned count.
/// They also write one again in a right export, when the audio of a segment is longer than its video.
/// That count can therefore be higher than the plan.
///
/// A frame that ffmpeg dropped ([`ProgressSnapshot::drop_frames`]) is a planned picture that is not in
/// the file, so each one refuses the export. It is not added to the count. FFmpeg 6.1 can count one
/// frame too many there, and that hid a segment without a picture (ADR 100 measurement 8).
///
/// An absent snapshot is rejected on its own, before `expected_frames` is consulted at all.
/// `process.rs` states the rule: `last_progress` of `None` after an `Exited` "is itself a
/// finding, not an absence of information". Folding it into a count of zero and then comparing
/// would leave the gate vacuous for two plans -- an `expected_frames` of `Some(0)`, which
/// `build_plan` prevents for a mark shorter than half an output frame (ADR 100), and the `None` of
/// ADR 014's variable-frame-rate mode -- and each of those would publish an empty reservation over
/// the file the user chose.
///
/// A snapshot that exists but carries no `frame` key still counts as zero frames written, and
/// is compared: it says the child was reporting, which the absent snapshot does not.
///
/// `expected_frames` is absent in two different cases, and only the first one reaches this
/// function. A future variable-frame-rate mode cannot predict a count: there is then nothing to
/// compare a real count against, and the export proceeds. A plan without video writes no frames
/// at all, so this comparison would accept any snapshot for it and could not catch the
/// missing-`-y` failure above. [`run_export_with`] therefore never calls this function for such
/// a plan; [`verified_audio_output`] is its check.
///
/// `detail` is the process's own stderr tail, which on the missing-`-y` path holds ffmpeg's
/// refusal message and is the most useful thing a user can be shown.
///
/// [`run_export_with`]: super::run::run_export_with
pub(super) fn verified_frame_count(
    expected_frames: Option<u64>,
    last_progress: Option<&ProgressSnapshot>,
    detail: Option<String>,
) -> Result<u64, ExportCommandError> {
    fn mismatch(detail: Option<String>) -> ExportCommandError {
        ExportCommandError {
            detail,
            ..ExportCommandError::new(ExportErrorCode::FrameCountMismatch)
        }
    }

    // No progress block at all, whatever was expected. See the paragraph above.
    let Some(snapshot) = last_progress else {
        return Err(mismatch(detail));
    };
    let frames = snapshot.frame.unwrap_or(0);
    let from_graph = snapshot.graph_frames().unwrap_or(0);
    let dropped = snapshot.drop_frames.unwrap_or(0);
    if expected_frames.is_some_and(|expected| from_graph != expected || dropped > 0) {
        return Err(mismatch(detail));
    }
    Ok(frames)
}

/// Decide whether an ffmpeg that exited zero actually wrote the audio that was planned, for an
/// export without video.
///
/// This is [`verified_frame_count`] for a plan that has no frames to count, and it answers the
/// same question for the same reason: the exit status alone cannot tell a finished export from
/// the empty reservation that the missing-`-y` path leaves behind.
///
/// 1. No progress block at all is a failure on its own, as it is for the frame count, and the
///    probe does not run: the child never reported, so there is nothing written to read back.
///    It reports `outputStreamsMismatch`, because the file holds none of the planned streams.
/// 2. `probe` runs ffprobe on the finished temporary file, within
///    [`crate::ffmpeg::probe::PROBE_TIMEOUT`] and under the run's cancel flag. How a probe that
///    fails is reported depends on where the fault is:
///    - ffprobe exited unsuccessfully, or wrote an answer that does not parse: the fault is in
///      the file ffmpeg wrote, such as an `.m4a` with no index or an empty reservation. This
///      reports `outputStreamsMismatch`, with ffmpeg's stderr tail as the detail, because that
///      tail says why the file is wrong and ffprobe's says only that it is.
///    - ffprobe could not start, or did not answer in time: the fault is in ffprobe or in the
///      disk, not in the file. These keep `ffprobeSpawnFailed` and `ffprobeTimedOut`, with
///      ffprobe's own diagnostic ([`map_reprobe_error`]).
///    - The run was canceled while ffprobe ran: `canceled`.
/// 3. [`verify_audio_output`] compares the answer with the plan: one audio stream, no video
///    stream, and `expected` within its tolerance. `expected` is
///    [`crate::ffmpeg::export::PlannedAudio::expected_duration`], the planned duration of the
///    segments. A wrong stream set reports `outputStreamsMismatch`. A duration outside the
///    tolerance, or none, reports `audioDurationMismatch`, with the measured and the expected
///    duration as named values. When `copied` is true, the plan copied the audio, and
///    [`verify_copied_audio_output`] compares instead: it adds the start of the audio stream to
///    the duration, because a copy keeps the place of its first packet (ADR 048).
///
/// `detail` is the process's own stderr tail, as for the frame count.
pub(super) fn verified_audio_output(
    expected: Rational,
    copied: bool,
    last_progress: Option<&ProgressSnapshot>,
    detail: Option<String>,
    probe: impl FnOnce() -> Result<OutputAudioProbe, ProbeError>,
) -> Result<(), ExportCommandError> {
    if last_progress.is_none() {
        return Err(streams_mismatch(detail));
    }
    let answer = read_finished_output(probe, &detail)?;
    let verify = if copied {
        verify_copied_audio_output
    } else {
        verify_audio_output
    };
    verify(&answer, expected).map_err(|mismatch| match mismatch {
        AudioOutputMismatch::Streams { .. } => streams_mismatch(detail),
        AudioOutputMismatch::Duration { measured, expected } => ExportCommandError {
            detail,
            measured_duration_us: measured.map(duration_microseconds),
            expected_duration_us: Some(duration_microseconds(expected)),
            ..ExportCommandError::new(ExportErrorCode::AudioDurationMismatch)
        },
    })
}

/// Decide whether the finished file of an export with video that copies its audio holds the copied
/// audio, after [`verified_frame_count`] passed (ADR 048).
///
/// `probe` reads the file as it does for [`verified_audio_output`], and a probe that fails is
/// reported as there. [`verify_copy_streams`] then requires one video stream and one audio stream,
/// and any other set reports `outputStreamsMismatch`. Unlike the conditions that make the plan
/// encode the audio instead of copying it, this check fails the export: the file is wrong, and
/// publishing it would replace the file of the user with a video that lost its sound.
///
/// `detail` is the process's own stderr tail, as for the frame count.
pub(super) fn verified_copy_streams(
    detail: Option<String>,
    probe: impl FnOnce() -> Result<OutputAudioProbe, ProbeError>,
) -> Result<(), ExportCommandError> {
    let answer = read_finished_output(probe, &detail)?;
    verify_copy_streams(&answer).map_err(|mismatch| match mismatch {
        AudioOutputMismatch::Streams { .. } => streams_mismatch(detail),
        // `verify_copy_streams` reads no duration today. A check that does would report it as
        // the check of an export without video does.
        AudioOutputMismatch::Duration { measured, expected } => ExportCommandError {
            detail,
            measured_duration_us: measured.map(duration_microseconds),
            expected_duration_us: Some(duration_microseconds(expected)),
            ..ExportCommandError::new(ExportErrorCode::AudioDurationMismatch)
        },
    })
}

/// Read the finished file of an export back through `probe`, and report a probe that fails as
/// [`verified_audio_output`] documents: a fault in the file is `outputStreamsMismatch` with
/// `detail`, a cancel is `canceled`, and a fault of ffprobe keeps its own code.
fn read_finished_output(
    probe: impl FnOnce() -> Result<OutputAudioProbe, ProbeError>,
    detail: &Option<String>,
) -> Result<OutputAudioProbe, ExportCommandError> {
    probe().map_err(|error| match error {
        ProbeError::ProcessFailed { .. } | ProbeError::Parse { .. } => {
            streams_mismatch(detail.clone())
        }
        ProbeError::Canceled => ExportCommandError::new(ExportErrorCode::Canceled),
        ProbeError::Spawn { .. } | ProbeError::TimedOut { .. } => map_reprobe_error(error),
    })
}

/// `outputStreamsMismatch` with `detail`: the finished file does not hold the planned streams.
fn streams_mismatch(detail: Option<String>) -> ExportCommandError {
    ExportCommandError {
        detail,
        ..ExportCommandError::new(ExportErrorCode::OutputStreamsMismatch)
    }
}
