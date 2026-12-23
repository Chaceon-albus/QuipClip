//! The device, the size of a batch, and what follows a failure, in the transcribe worker on Windows
//! (ADR 092, "The worker").
//!
//! Nothing here calls transcribe.cpp, so the tests of both platforms run it. `vulkan` gives it the
//! devices of the library, and does what it decides.

use transcribe_cpp::DeviceType;

use super::failure::{diagnostic, Failure, RECOGNITION_FAILED};

/// The largest batch on a GPU with at least [`MEMORY_FOR_LARGE_BATCH`] of free memory.
const LARGE_BATCH: usize = 16;

/// The largest batch on each other GPU and on the CPU.
const SMALL_BATCH: usize = 8;

/// The free memory of a GPU, in bytes, from which it gets [`LARGE_BATCH`]: 6 GiB. This is the value
/// that the library gives before the worker loads the model. A card with 6 GB is always below it,
/// because a part of its memory is never free. A card with 8 GB should be above it, but no such card
/// was tested (ADR 092).
const MEMORY_FOR_LARGE_BATCH: u64 = 6 * 1024 * 1024 * 1024;

/// What the choice of a device needs to know of one.
#[derive(Debug, Clone, Copy)]
pub(super) struct DeviceFacts<'a> {
    /// The backend, such as `vulkan` or `cpu`.
    pub(super) kind: &'a str,
    pub(super) device_type: DeviceType,
    /// The free memory in bytes. The library does not see the memory that other processes use, so
    /// this value separates large cards from small ones and does not show what is really free.
    pub(super) memory_free: u64,
}

/// The device on which a recognition starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Choice {
    /// The GPU at `index` of the list, with its largest batch.
    Gpu {
        index: usize,
        largest: usize,
    },
    Cpu,
}

/// The discrete GPU of the Vulkan backend with the most free memory, or else the CPU. With equal
/// memory, the first one of the list wins. An integrated GPU is never chosen: on the test computer
/// of ADR 092 it was slower than the CPU.
pub(super) fn choose_device(devices: &[DeviceFacts<'_>]) -> Choice {
    let mut best: Option<(usize, u64)> = None;
    for (index, device) in devices.iter().enumerate() {
        let is_candidate = device.kind == "vulkan" && device.device_type == DeviceType::Gpu;
        if is_candidate && best.is_none_or(|(_, most)| device.memory_free > most) {
            best = Some((index, device.memory_free));
        }
    }
    match best {
        Some((index, memory_free)) => Choice::Gpu {
            index,
            largest: if memory_free >= MEMORY_FOR_LARGE_BATCH {
                LARGE_BATCH
            } else {
                SMALL_BATCH
            },
        },
        None => Choice::Cpu,
    }
}

/// Why a batch has no texts, or why there is no new session after it. Each has the message of the
/// library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum BatchError {
    /// The call for the batch failed, because the device has too little memory for it.
    OutOfMemory(String),
    /// Each other failure: another error of the call, an error of one segment, or a wrong number
    /// of results. Too little memory can also give the error of one segment. In a batch with more
    /// segments, the library does not say that this was the cause (ADR 092), and a batch with one
    /// segment cannot be smaller.
    Other(String),
    /// The new session after [`Self::OutOfMemory`] cannot be made.
    NoSession(String),
}

impl BatchError {
    fn message(&self) -> &str {
        match self {
            Self::OutOfMemory(message) | Self::Other(message) | Self::NoSession(message) => message,
        }
    }
}

/// What the worker does after a failure.
#[derive(Debug, PartialEq, Eq)]
enum Action {
    /// It makes a new session of the same model on the same device, and tries the same segments
    /// again in batches of at most `largest`. This size stays.
    NewSession { largest: usize },
    /// It leaves the GPU, loads the model on the CPU, and tries the same segments again there.
    Cpu,
    /// The recognition fails.
    Fail,
}

/// The rule after a batch of `count` segments failed with `error` (ADR 092, "A failure of a
/// batch").
///
/// The smaller batch gets a new session, because the old one can still hold the decoder cache of the
/// batch that failed. The library frees that cache only when the next call has run the encoder, so
/// the encoder would have less memory in the old session. When the worker leaves the GPU, it does
/// not use the old session again either, because the GPU can be lost.
fn action_after(on_gpu: bool, count: usize, error: &BatchError) -> Action {
    match error {
        BatchError::OutOfMemory(_) if count > 1 => Action::NewSession { largest: count / 2 },
        _ if on_gpu => Action::Cpu,
        _ => Action::Fail,
    }
}

/// The model on a device, with its session. `vulkan` has the one of the library.
pub(super) trait LoadedModel {
    /// Recognizes the segments of `audio` in one call of the library, and gives the text of each,
    /// or the reason why at least one has none.
    fn run_batch(&mut self, audio: &[&[f32]]) -> Result<Vec<String>, BatchError>;

    /// Frees the session, and then makes a new one of the same model on the same device. The error
    /// is the message of the library.
    fn renew_session(&mut self) -> Result<(), String>;

    /// Leaves the GPU, and loads the model on the CPU.
    fn move_to_cpu(&mut self) -> Result<(), Failure>;
}

/// The device and the size of a batch during a recognition.
#[derive(Debug)]
pub(super) struct Batches {
    on_gpu: bool,
    largest: usize,
}

impl Batches {
    pub(super) fn on_gpu(largest: usize) -> Self {
        Self {
            on_gpu: true,
            largest,
        }
    }

    pub(super) fn on_cpu() -> Self {
        Self {
            on_gpu: false,
            largest: SMALL_BATCH,
        }
    }

    /// The segments of a full batch now.
    pub(super) fn largest(&self) -> usize {
        self.largest
    }

    /// The texts of the first segments of `audio`. When a batch fails, this tries the same segments
    /// again as [`action_after`] says, so it can give fewer texts than there are segments.
    pub(super) fn transcribe(
        &mut self,
        model: &mut impl LoadedModel,
        audio: &[&[f32]],
    ) -> Result<Vec<String>, Failure> {
        loop {
            let count = audio.len().min(self.largest);
            match run_checked(model, &audio[..count]) {
                Ok(texts) => return Ok(texts),
                Err(error) => self.recover(model, count, error)?,
            }
        }
    }

    /// Does what [`action_after`] says for a batch of `count` segments that failed with `error`.
    fn recover(
        &mut self,
        model: &mut impl LoadedModel,
        count: usize,
        error: BatchError,
    ) -> Result<(), Failure> {
        // The new session can fail too, and the rule then says what follows that.
        let mut failed = Some(error);
        while let Some(error) = failed.take() {
            let message = error.message();
            match action_after(self.on_gpu, count, &error) {
                Action::NewSession { largest } => {
                    diagnostic(format_args!(
                        "a batch of {count} segments has too little memory, so the largest batch \
                         is now {largest}: {message}"
                    ));
                    self.largest = largest;
                    failed = model.renew_session().err().map(BatchError::NoSession);
                }
                Action::Cpu => {
                    diagnostic(format_args!(
                        "a batch of {count} segments failed on the GPU, so the recognition \
                         continues on the CPU in batches of at most {SMALL_BATCH}: {message}"
                    ));
                    model.move_to_cpu()?;
                    *self = Self::on_cpu();
                }
                Action::Fail => {
                    return Err(Failure::new(
                        RECOGNITION_FAILED,
                        format!("the recognition of a batch of {count} segments failed: {message}"),
                    ))
                }
            }
        }
        Ok(())
    }
}

/// Runs one batch, and checks that each segment has a result.
fn run_checked(model: &mut impl LoadedModel, audio: &[&[f32]]) -> Result<Vec<String>, BatchError> {
    let texts = model.run_batch(audio)?;
    if texts.len() == audio.len() {
        Ok(texts)
    } else {
        Err(BatchError::Other(format!(
            "the library gave {} results for {} segments",
            texts.len(),
            audio.len()
        )))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::super::failure::MODEL_LOAD_FAILED;
    use super::*;

    const GIB: u64 = 1 << 30;

    fn device(kind: &str, device_type: DeviceType, memory_free: u64) -> DeviceFacts<'_> {
        DeviceFacts {
            kind,
            device_type,
            memory_free,
        }
    }

    #[test]
    fn the_discrete_gpu_with_the_most_free_memory_is_chosen() {
        let cpu = device("cpu", DeviceType::Cpu, 64 * GIB);
        let integrated = device("vulkan", DeviceType::Igpu, 32 * GIB);
        let small = device("vulkan", DeviceType::Gpu, 4 * GIB);
        let large = device("vulkan", DeviceType::Gpu, 11 * GIB);
        for (devices, index) in [
            (vec![integrated, small, large, cpu], 2),
            (vec![cpu, large, small], 1),
            (vec![large, large, cpu], 0),
        ] {
            assert_eq!(choose_device(&devices), Choice::Gpu { index, largest: 16 });
        }
    }

    #[test]
    fn the_cpu_is_chosen_when_there_is_no_discrete_gpu_of_vulkan() {
        let cpu = device("cpu", DeviceType::Cpu, 64 * GIB);
        for other in [
            device("vulkan", DeviceType::Igpu, 32 * GIB),
            device("vulkan", DeviceType::Unknown, 32 * GIB),
            device("cuda", DeviceType::Gpu, 32 * GIB),
            device("accel", DeviceType::Accel, 32 * GIB),
        ] {
            assert_eq!(choose_device(&[other, cpu]), Choice::Cpu, "{other:?}");
        }
        assert_eq!(choose_device(&[cpu]), Choice::Cpu);
    }

    #[test]
    fn a_gpu_gets_the_large_batch_from_6_gib_of_free_memory() {
        for (memory_free, largest) in [(0, 8), (6 * GIB - 1, 8), (6 * GIB, 16), (6 * GIB + 1, 16)] {
            assert_eq!(
                choose_device(&[device("vulkan", DeviceType::Gpu, memory_free)]),
                Choice::Gpu { index: 0, largest },
                "{memory_free} bytes"
            );
        }
    }

    fn no_memory() -> BatchError {
        BatchError::OutOfMemory("no memory".to_owned())
    }

    fn other() -> BatchError {
        BatchError::Other("a lost device".to_owned())
    }

    fn no_session() -> BatchError {
        BatchError::NoSession("no session".to_owned())
    }

    #[test]
    fn the_rule_after_each_failure() {
        let half = |largest| Action::NewSession { largest };
        for (on_gpu, count, error, action) in [
            // Too little memory for two or more segments: half the size of this batch.
            (true, 16, no_memory(), half(8)),
            (true, 5, no_memory(), half(2)),
            (true, 3, no_memory(), half(1)),
            (true, 2, no_memory(), half(1)),
            (false, 8, no_memory(), half(4)),
            (false, 2, no_memory(), half(1)),
            // Too little memory for one segment.
            (true, 1, no_memory(), Action::Cpu),
            (false, 1, no_memory(), Action::Fail),
            // Each other failure, for any number of segments.
            (true, 16, other(), Action::Cpu),
            (true, 1, other(), Action::Cpu),
            (false, 8, other(), Action::Fail),
            (false, 1, other(), Action::Fail),
            // No new session after a batch that had too little memory.
            (true, 16, no_session(), Action::Cpu),
            (false, 8, no_session(), Action::Fail),
        ] {
            assert_eq!(
                action_after(on_gpu, count, &error),
                action,
                "on_gpu {on_gpu}, {count} segments, {error:?}"
            );
        }
    }

    /// A model whose batches fail as `errors` says, one item for each batch, and work after the
    /// last item. It records what the worker does with it.
    #[derive(Default)]
    struct Model {
        errors: VecDeque<BatchError>,
        no_new_session: bool,
        no_cpu: bool,
        /// The results that are missing in each batch on the GPU.
        missing: usize,
        on_cpu: bool,
        /// Whether the session had a failure. No batch may run in it then.
        broken: bool,
        log: Vec<String>,
    }

    impl Model {
        fn failing<const N: usize>(errors: [BatchError; N]) -> Self {
            Self {
                errors: errors.into(),
                ..Self::default()
            }
        }

        /// The same model, on the CPU from the start.
        fn on_cpu(self) -> Self {
            Self {
                on_cpu: true,
                ..self
            }
        }

        fn place(&self) -> &'static str {
            if self.on_cpu {
                "cpu"
            } else {
                "gpu"
            }
        }
    }

    impl LoadedModel for Model {
        fn run_batch(&mut self, audio: &[&[f32]]) -> Result<Vec<String>, BatchError> {
            assert!(!self.broken, "a session that failed is used again");
            self.log.push(format!("{} {}", self.place(), audio.len()));
            if let Some(error) = self.errors.pop_front() {
                self.broken = true;
                return Err(error);
            }
            let missing = if self.on_cpu { 0 } else { self.missing };
            self.broken = missing > 0;
            Ok(audio
                .iter()
                .skip(missing)
                .map(|audio| audio[0].to_string())
                .collect())
        }

        fn renew_session(&mut self) -> Result<(), String> {
            self.log.push(format!("{} session", self.place()));
            if self.no_new_session {
                return Err("no session".to_owned());
            }
            self.broken = false;
            Ok(())
        }

        fn move_to_cpu(&mut self) -> Result<(), Failure> {
            assert!(!self.on_cpu, "the model is already on the CPU");
            self.log.push("cpu load".to_owned());
            if self.no_cpu {
                return Err(Failure::new(MODEL_LOAD_FAILED, "a test"));
            }
            self.on_cpu = true;
            self.broken = false;
            Ok(())
        }
    }

    /// Gives `count` segments, numbered from 0, to `batches` until each has a text, and checks the
    /// texts.
    fn transcribe_all(batches: &mut Batches, model: &mut Model, count: u8) -> Result<(), Failure> {
        let audio: Vec<Vec<f32>> = (0..count).map(|number| vec![f32::from(number)]).collect();
        let audio: Vec<&[f32]> = audio.iter().map(Vec::as_slice).collect();
        let mut texts = Vec::new();
        while texts.len() < audio.len() {
            let some = batches.transcribe(model, &audio[texts.len()..])?;
            assert!(!some.is_empty());
            texts.extend(some);
        }
        let expected: Vec<String> = (0..count).map(|number| number.to_string()).collect();
        assert_eq!(texts, expected);
        Ok(())
    }

    #[test]
    fn a_batch_with_too_little_memory_is_halved_and_the_smaller_size_stays() {
        let mut batches = Batches::on_gpu(16);
        let mut model = Model::failing([no_memory(), no_memory()]);
        transcribe_all(&mut batches, &mut model, 16).expect("the batches work");
        assert_eq!(
            model.log,
            [
                "gpu 16",
                "gpu session",
                "gpu 8",
                "gpu session",
                "gpu 4",
                "gpu 4",
                "gpu 4",
                "gpu 4"
            ]
        );
        assert_eq!(batches.largest(), 4);
    }

    #[test]
    fn the_last_short_batch_halves_its_own_size() {
        let mut batches = Batches::on_gpu(16);
        let mut model = Model::failing([no_memory()]);
        transcribe_all(&mut batches, &mut model, 5).expect("the batches work");
        assert_eq!(
            model.log,
            ["gpu 5", "gpu session", "gpu 2", "gpu 2", "gpu 1"]
        );
        assert_eq!(batches.largest(), 2);
    }

    #[test]
    fn one_segment_with_too_little_memory_continues_on_the_cpu_in_batches_of_8() {
        let mut batches = Batches::on_gpu(8);
        let mut model = Model::failing([no_memory(), no_memory(), no_memory(), no_memory()]);
        transcribe_all(&mut batches, &mut model, 8).expect("the CPU works");
        assert_eq!(
            model.log,
            [
                "gpu 8",
                "gpu session",
                "gpu 4",
                "gpu session",
                "gpu 2",
                "gpu session",
                "gpu 1",
                "cpu load",
                "cpu 8"
            ]
        );
        assert_eq!(batches.largest(), 8);
    }

    #[test]
    fn a_gpu_that_gives_no_new_session_is_left() {
        let mut batches = Batches::on_gpu(16);
        let mut model = Model::failing([no_memory()]);
        model.no_new_session = true;
        transcribe_all(&mut batches, &mut model, 16).expect("the CPU works");
        assert_eq!(
            model.log,
            ["gpu 16", "gpu session", "cpu load", "cpu 8", "cpu 8"]
        );
        assert_eq!(batches.largest(), 8);
    }

    #[test]
    fn each_other_failure_of_the_gpu_continues_on_the_cpu_at_once() {
        let mut model = Model::failing([other()]);
        transcribe_all(&mut Batches::on_gpu(16), &mut model, 16).expect("the CPU works");
        assert_eq!(model.log, ["gpu 16", "cpu load", "cpu 8", "cpu 8"]);

        // A result is missing.
        let mut model = Model {
            missing: 1,
            ..Model::default()
        };
        transcribe_all(&mut Batches::on_gpu(16), &mut model, 3).expect("the CPU works");
        assert_eq!(model.log, ["gpu 3", "cpu load", "cpu 3"]);
    }

    #[test]
    fn the_cpu_halves_a_batch_that_has_too_little_memory() {
        let mut batches = Batches::on_cpu();
        let mut model = Model::failing([no_memory()]).on_cpu();
        transcribe_all(&mut batches, &mut model, 8).expect("the batches work");
        assert_eq!(model.log, ["cpu 8", "cpu session", "cpu 4", "cpu 4"]);
        assert_eq!(batches.largest(), 4);
    }

    #[test]
    fn each_other_failure_on_the_cpu_ends_the_recognition() {
        let mut model = Model::failing([other()]).on_cpu();
        let failure = transcribe_all(&mut Batches::on_cpu(), &mut model, 8)
            .expect_err("another failure of the batch");
        assert_eq!(failure.code, RECOGNITION_FAILED);
        assert_eq!(
            failure.detail,
            "the recognition of a batch of 8 segments failed: a lost device"
        );

        let mut model = Model::failing([no_memory()]).on_cpu();
        model.no_new_session = true;
        let failure = transcribe_all(&mut Batches::on_cpu(), &mut model, 8)
            .expect_err("no new session on the CPU");
        assert_eq!(failure.code, RECOGNITION_FAILED);
        assert_eq!(model.log, ["cpu 8", "cpu session"]);

        let mut model = Model::failing([no_memory()]).on_cpu();
        let failure = transcribe_all(&mut Batches::on_cpu(), &mut model, 1)
            .expect_err("one segment alone has too little memory");
        assert_eq!(failure.code, RECOGNITION_FAILED);
    }

    #[test]
    fn a_failure_after_the_change_to_the_cpu_ends_the_recognition() {
        let mut model = Model::failing([other(), other()]);
        let failure = transcribe_all(&mut Batches::on_gpu(16), &mut model, 16)
            .expect_err("the CPU fails too");
        assert_eq!(failure.code, RECOGNITION_FAILED);
        assert_eq!(model.log, ["gpu 16", "cpu load", "cpu 8"]);

        let mut model = Model::failing([other()]);
        model.no_cpu = true;
        let failure = transcribe_all(&mut Batches::on_gpu(16), &mut model, 16)
            .expect_err("the model does not load on the CPU");
        assert_eq!(failure.code, MODEL_LOAD_FAILED);
    }
}
