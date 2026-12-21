//! The one slot of the recognitions of speech (ADR 085, "The commands").
//!
//! A recognition follows the measurement of loudness of ADR 061: one runs at a time in the
//! application, a request carries the time of its page, a page load of the main window sets a
//! floor and cancels the running recognition, and the exit closes the registry. The rules are
//! those of [`WaveformJobs`], so the recognition uses that registry, in an instance of its own.
//! Its slot is therefore separate from the slot of the envelope, from the slot of the
//! measurement and from the export queue: a recognition can run while they run.
//!
//! A process or a thread of a recognition that stays behind after its end, such as a worker that
//! a kill did not end, holds no slot: the next request starts a new recognition.

use crate::ffmpeg::waveform::registry::WaveformJobs;
use std::ops::Deref;

/// The registry of the recognitions, managed by Tauri apart from the other registries.
#[derive(Default)]
pub struct RecognitionJobs(WaveformJobs);

impl Deref for RecognitionJobs {
    type Target = WaveformJobs;

    fn deref(&self) -> &WaveformJobs {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffmpeg::loudness::registry::LoudnessJobs;
    use crate::ffmpeg::waveform::registry::Refusal;

    #[test]
    fn a_recognition_holds_a_slot_of_its_own() {
        let measurements = LoudnessJobs::default();
        let recognitions = RecognitionJobs::default();
        let measurement = measurements.begin(10).unwrap();
        let recognition = recognitions.begin(10).unwrap();
        assert_eq!(recognitions.begin(11).unwrap_err(), Refusal::Busy);
        recognitions.finish(recognition.id);
        assert!(recognitions.begin(12).is_ok());
        measurements.finish(measurement.id);
    }

    #[test]
    fn a_page_load_and_the_exit_refuse_the_requests_of_the_recognition() {
        let recognitions = RecognitionJobs::default();
        let running = recognitions.begin(10).unwrap();
        recognitions.cancel_all(20);
        assert!(running.is_canceled());
        recognitions.finish(running.id);
        assert_eq!(recognitions.begin(19).unwrap_err(), Refusal::Superseded);
        let next = recognitions.begin(21).unwrap();
        recognitions.close_for_exit();
        assert!(next.is_canceled());
        assert_eq!(recognitions.begin(30).unwrap_err(), Refusal::Closed);
    }
}
