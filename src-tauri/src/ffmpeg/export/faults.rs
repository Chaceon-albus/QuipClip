//! The two faults of FFmpeg with which an export never ends, and the probe that finds them (ADR 102).
//!
//! A list of versions would not be enough. A build can have a version text of its own, and one of the
//! faults ended inside of a release branch. So a small command asks the installed `ffmpeg` itself.

use super::arguments::AUDIO_PIPE_CODEC;
use super::graph_file::{binary_key, run_probe_within, BinaryKey, GraphFileProbeError};
use super::ExportErrorCode;
use crate::app_cache::work::WorkDirectory;
use crate::ffmpeg::capabilities::{CommandOutcome, CommandStatus, StdoutCapture};
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

/// How long the probe of one fault can run. An `ffmpeg` without the fault ends in about 0.1 s, and one
/// with the fault never ends, so the first export that asks that one takes this time longer. The option
/// probe of ADR 055 ran the same binary just before, so its start is quick. A slow computer can still
/// pass the limit. The export then counts the fault without need.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// A fault of FFmpeg with which an export never ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// `concat` waits for a frame of a segment without one, when it still has silence to write for the
    /// segment in front ([`super::graph::waits_for_a_frame`]).
    KeptSilence,
    /// A new graph waits for an input that ended before ([`super::new_graph`]).
    EndedInput,
}

/// The inputs and the graph of the probe for [`Fault::KeptSilence`]: an export of three pieces whose
/// audio is all silence. The first piece has 4 frames for 160 ms, and the second one has none.
///
/// Its form is the one of an export, and a simpler one can end in spite of the fault. Without the `fps`
/// filters, FFmpeg 6.1 and 7.1 ended. They also ended when the first piece had 4800 samples, because its
/// last audio frame then starts in front of its last picture. 7.1 also ended without the pictures in
/// front of the second and the third piece.
const KEPT_SILENCE: (&[&str], &str) = (
    &["color=s=16x16:r=50"; 3],
    "[v0][a0][v1][a1][v2][a2]concat=n=3:v=1:a=1[vc][a];[vc]format=yuv420p[v];\
     [0:v]trim=end_pts=8,fps=24,trim=end_frame=4[v0];\
     anullsrc=r=48000,atrim=end_sample=7680[a0];\
     [1:v]trim=start_pts=10:end_pts=11,setpts=PTS-10,fps=24,trim=end_frame=0[v1];\
     anullsrc=r=48000,atrim=end_sample=960[a1];\
     [2:v]trim=start_pts=20:end_pts=22,setpts=PTS-20,fps=24,trim=end_frame=1[v2];\
     anullsrc=r=48000,atrim=end_sample=1920[a2]",
);

/// The inputs and the graph of the probe for [`Fault::EndedInput`]: an export of two pieces. The first
/// input never ends by itself, and the `trim` of the first piece ends it. Then `concat` reads the second
/// input, whose pictures change their size in front of its piece.
///
/// FFmpeg reads some pictures of the second input before the first input gives one. With a change
/// among them, it builds the new graph while no input has ended, and an `ffmpeg` with the fault ends
/// well. So the change comes behind 200 pictures, which is more than the queues of FFmpeg hold.
const ENDED_INPUT: (&[&str], &str) = (
    &[
        "color=s=16x16:r=25",
        "color=s=16x16:r=25:d=9,scale=w='if(lt(n,200),16,32)':h=16:eval=frame",
    ],
    "[0:v]trim=end_frame=1[a];\
     [1:v]scale=16:16,setsar=1,trim=start_frame=205[b];[a][b]concat[v]",
);

/// The answers of the probe, one for each fault of each binary.
type Memo = Mutex<Vec<(Fault, BinaryKey, bool)>>;

/// The answers of the probe in this process.
static PROBE_MEMO: Memo = Mutex::new(Vec::new());

/// Ask `ffmpeg` whether it has `fault`, with `work` as the current directory. `stop` is the stop flag of
/// preparation: a set flag ends the run and gives [`ExportErrorCode::Canceled`].
///
/// Only a run that does not end within [`PROBE_TIMEOUT`] is a yes. An `ffmpeg` that ends with an error does
/// not wait, but a build can lack a part of the probe. The export then stays as it is without a fault. A
/// wrong yes costs a question about the inputs, or it gives the encoder another stand-in and silence a
/// second process. A remembered answer for the same binary returns at once, and no process runs. A process
/// that does not start gives [`ExportErrorCode::FfmpegSpawnFailed`].
pub fn has_fault(
    fault: Fault,
    ffmpeg: &Path,
    work: &WorkDirectory,
    stop: &AtomicBool,
) -> Result<bool, GraphFileProbeError> {
    probe_with(
        fault,
        ffmpeg,
        work,
        stop,
        &PROBE_MEMO,
        |ffmpeg, arguments, directory, stop| {
            run_probe_within(
                (PROBE_TIMEOUT, StdoutCapture::Discard),
                ffmpeg,
                arguments,
                directory,
                stop,
            )
        },
    )
}

/// The arguments of the probe for `fault`. The encoders are the ones of the audio process of an export.
fn probe_arguments(fault: Fault) -> Vec<String> {
    let ((inputs, graph), audio) = match fault {
        Fault::KeptSilence => (KEPT_SILENCE, true),
        Fault::EndedInput => (ENDED_INPUT, false),
    };
    let mut arguments = vec!["-nostdin", "-hide_banner", "-loglevel", "error"];
    for input in inputs {
        arguments.extend(["-f", "lavfi", "-i", input]);
    }
    arguments.extend(["-filter_complex", graph, "-map", "[v]", "-c:v", "rawvideo"]);
    if audio {
        arguments.extend(["-map", "[a]", "-c:a", AUDIO_PIPE_CODEC]);
    }
    arguments.extend(["-f", "null", "-"]);
    arguments.into_iter().map(str::to_owned).collect()
}

/// [`has_fault`] with the memo and the process runner supplied, so a test needs no `ffmpeg`.
fn probe_with<Run>(
    fault: Fault,
    ffmpeg: &Path,
    work: &WorkDirectory,
    stop: &AtomicBool,
    memo: &Memo,
    run: Run,
) -> Result<bool, GraphFileProbeError>
where
    Run: FnOnce(&Path, &[String], &Path, &AtomicBool) -> io::Result<CommandOutcome>,
{
    let failed = |code, detail| GraphFileProbeError { code, detail };
    let canceled = || stop.load(Ordering::SeqCst);
    if canceled() {
        return Err(failed(ExportErrorCode::Canceled, None));
    }
    let key = binary_key(ffmpeg);
    if let Some(key) = key.as_ref() {
        let known = memo.lock().unwrap_or_else(PoisonError::into_inner);
        let mut known = known.iter();
        if let Some((_, _, answer)) = known.find(|known| known.0 == fault && known.1 == *key) {
            return Ok(*answer);
        }
    }
    // The read of the metadata can block on a share for longer than the user waits.
    if canceled() {
        return Err(failed(ExportErrorCode::Canceled, None));
    }
    let outcome = run(ffmpeg, &probe_arguments(fault), work.path(), stop);
    // A Stop wins over every other answer: the run that it ended reports a timeout, or a failure of
    // the killed process.
    if canceled() {
        return Err(failed(ExportErrorCode::Canceled, None));
    }
    let outcome = outcome
        .map_err(|error| failed(ExportErrorCode::FfmpegSpawnFailed, Some(error.to_string())))?;
    let answer = outcome.status == CommandStatus::TimedOut;
    // The key was read before the run, so a binary replaced during it keeps the answer under its
    // old identity, which no later job matches.
    if let Some(key) = key {
        let mut known = memo.lock().unwrap_or_else(PoisonError::into_inner);
        known.retain(|known| known.0 != fault || known.1 .0 != key.0);
        known.push((fault, key, answer));
    }
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::super::graph_file::tests::{exited, Fixture};
    use super::*;
    use std::cell::Cell;

    fn timed_out() -> io::Result<CommandOutcome> {
        Ok(CommandOutcome {
            status: CommandStatus::TimedOut,
            stderr: Vec::new(),
            stdout: Vec::new(),
        })
    }

    #[test]
    fn only_a_probe_that_does_not_end_is_a_yes_and_each_answer_is_kept() {
        for (answer, wanted) in [
            (exited(true, ""), false),
            (timed_out(), true),
            (exited(false, "Unknown encoder 'pcm_f32le'"), false),
        ] {
            let fixture = Fixture::new(&format!("fault-{wanted}"));
            let memo = Memo::default();
            let running = AtomicBool::new(false);
            let probe = |fault, run: &dyn Fn() -> io::Result<CommandOutcome>| {
                let (ffmpeg, work) = (&fixture.ffmpeg, &fixture.work);
                probe_with(fault, ffmpeg, work, &running, &memo, |_, _, _, _| run())
            };
            let answer = Cell::new(Some(answer));
            let (one, other) = (Fault::KeptSilence, Fault::EndedInput);
            assert_eq!(probe(one, &|| answer.take().unwrap()), Ok(wanted));
            // The other fault has an answer of its own.
            let opposite = || {
                if wanted {
                    exited(true, "")
                } else {
                    timed_out()
                }
            };
            assert_eq!(probe(other, &opposite), Ok(!wanted));
            assert_eq!(probe(one, &|| panic!("the answer is known")), Ok(wanted));
            assert_eq!(probe(other, &|| panic!("the answer is known")), Ok(!wanted));
            // Another binary at the same path has no answer yet.
            std::fs::write(&fixture.ffmpeg, b"another stand-in").unwrap();
            assert_eq!(probe(one, &opposite), Ok(!wanted));
        }
    }

    #[test]
    fn a_stop_and_a_process_that_does_not_start_give_no_answer() {
        let fixture = Fixture::new("fault-stop");
        let memo = Memo::default();
        let stop = AtomicBool::new(false);
        let probe = |run: &dyn Fn(&AtomicBool) -> io::Result<CommandOutcome>| {
            let (ffmpeg, work) = (&fixture.ffmpeg, &fixture.work);
            let run = |_: &Path, _: &[String], _: &Path, stop: &AtomicBool| run(stop);
            let answer = probe_with(Fault::EndedInput, ffmpeg, work, &stop, &memo, run);
            answer.unwrap_err().code
        };
        let code = probe(&|_| Err(io::Error::from(io::ErrorKind::NotFound)));
        assert_eq!(code, ExportErrorCode::FfmpegSpawnFailed);
        let code = probe(&|stop| {
            stop.store(true, Ordering::SeqCst);
            timed_out()
        });
        assert_eq!(code, ExportErrorCode::Canceled);
        let code = probe(&|_| panic!("a job that stopped starts no process"));
        assert_eq!(code, ExportErrorCode::Canceled);
        assert!(memo.lock().unwrap().is_empty());
        // A job that stopped does not get a remembered answer either.
        let key = binary_key(&fixture.ffmpeg).unwrap();
        memo.lock().unwrap().push((Fault::EndedInput, key, true));
        let code = probe(&|_| panic!("a job that stopped starts no process"));
        assert_eq!(code, ExportErrorCode::Canceled);
    }
}
