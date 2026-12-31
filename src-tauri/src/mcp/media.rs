//! The pictures and the sound of a clip for a client.
//!
//! `project` gets the source of the clip from the main window, and `decode` makes the files. This
//! file bounds that work and puts the files into the result of a tool. The files stay in memory.
//!
//! The source has a path, which must never come to a client. Its type has no `Debug`, and no error
//! of this file carries a text of the decoder, of FFmpeg or of the system.

use super::decode::{Failure, Output, RecentRecording, Request, Source};
use super::project::ProjectError;
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use rmcp::model::CallToolResult;
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// The time for the decoder. A call also asks the main window before and after it, and the whole
/// call must stay below the time of a connection (`http::Limits`).
const TIME_LIMIT: Duration = Duration::from_secs(20);

/// The most bytes of all files of one result. The bridge has room for them in Base64
/// (`bridge::MAX_ANSWER_BYTES`).
const MAX_FILE_BYTES: usize = 4 * 1024 * 1024;

/// The type of the content block of a file, and its MIME type.
type FileKind = (&'static str, &'static str);

const JPEG: FileKind = ("image", "image/jpeg");
const WAV: FileKind = ("audio", "audio/wav");

/// The start of the `fmt ` chunk of the one WAV format that a client gets: PCM with one channel,
/// 16000 samples a second, 32000 bytes a second, 2 bytes a sample and 16 bits.
const WAV_FORMAT: [u8; 16] = [1, 0, 1, 0, 0x80, 0x3e, 0, 0, 0x00, 0x7d, 0, 0, 2, 0, 16, 0];

/// The bytes of a millisecond in [`WAV_FORMAT`].
const WAV_BYTES_PER_MS: usize = 32;

/// Why a client gets no media.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum MediaError {
    /// The user did not allow it when the service started.
    MediaDisabled,
    /// The decoder still works for another call, or for one that ended a moment ago.
    Busy,
    /// The file or FFmpeg cannot be used.
    MediaUnavailable,
    SourceChanged,
    NoVideo,
    RangeOutOfBounds,
    TooLarge,
    DecodeFailed,
    #[serde(untagged)]
    Project(ProjectError),
}

impl MediaError {
    /// The text for a client, which can show it to its model.
    pub(super) fn message(self) -> &'static str {
        match self {
            Self::MediaDisabled => {
                "The user did not allow pictures and sound. If you need them, ask the user to turn \
                 the access off and on again in the AI window of QuipClip with media allowed."
            }
            Self::Busy => {
                "QuipClip reads media for one call at a time. Try again when the other call has \
                 ended."
            }
            Self::MediaUnavailable => {
                "QuipClip cannot read the media now. The file or FFmpeg can be missing."
            }
            Self::SourceChanged => {
                "The media file is not the one that QuipClip opened. Ask the user to check it."
            }
            Self::NoVideo => "This clip has no video.",
            Self::RangeOutOfBounds => "A time is outside the media.",
            Self::TooLarge => "The media is too large. Ask for fewer pictures or a shorter range.",
            Self::DecodeFailed => "QuipClip could not decode this part of the media.",
            Self::Project(error) => error.message(),
        }
    }
}

impl From<ProjectError> for MediaError {
    fn from(error: ProjectError) -> Self {
        Self::Project(error)
    }
}

impl From<Failure> for MediaError {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::InvalidRequest => Self::Project(ProjectError::InvalidRequest),
            Failure::OutOfRange => Self::RangeOutOfBounds,
            Failure::NoVideo => Self::NoVideo,
            Failure::NoAudio => Self::Project(ProjectError::NoAudio),
            Failure::SourceChanged => Self::SourceChanged,
            // Only a call that nobody waits for is cancelled.
            Failure::Unavailable | Failure::Canceled => Self::MediaUnavailable,
            Failure::Timeout => Self::Project(ProjectError::Timeout),
            Failure::TooLarge => Self::TooLarge,
            Failure::DecodeFailed => Self::DecodeFailed,
        }
    }
}

type Decode = dyn Fn(&Source, Request, &RecentRecording, &AtomicBool) -> Result<Output, Failure>
    + Send
    + Sync;

/// The decoder of this process. The clones share its one place.
#[derive(Clone)]
pub(super) struct Decoder {
    decode: Arc<Decode>,
    place: Arc<Semaphore>,
    time_limit: Duration,
}

/// Cancels the decoder when its call ends in any way.
struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

impl Decoder {
    /// `decode` can block. It must return soon after its flag is set.
    pub(super) fn new(
        decode: impl Fn(&Source, Request, &AtomicBool) -> Result<Output, Failure>
            + Send
            + Sync
            + 'static,
    ) -> Self {
        Self::with_recent(move |source, request, _, cancel| decode(source, request, cancel))
    }

    /// [`Self::new`] for a decoder that also gets the place for the last recording of the grant.
    pub(super) fn with_recent(
        decode: impl Fn(&Source, Request, &RecentRecording, &AtomicBool) -> Result<Output, Failure>
            + Send
            + Sync
            + 'static,
    ) -> Self {
        Self {
            decode: Arc::new(decode),
            place: Arc::new(Semaphore::new(1)),
            time_limit: TIME_LIMIT,
        }
    }

    /// Takes the one place. It does not wait, because the calls that wait would keep their
    /// connections from the other tools.
    pub(super) fn reserve(&self) -> Result<OwnedSemaphorePermit, MediaError> {
        Arc::clone(&self.place)
            .try_acquire_owned()
            .map_err(|_| MediaError::Busy)
    }

    /// Runs the decoder on a thread that can block. The end of this future cancels it. `place` stays
    /// taken until the decoder has returned, also when nobody waits for it any more. `recent` is the
    /// one of the grant, and this keeps it only for the same time.
    pub(super) async fn decode(
        &self,
        place: OwnedSemaphorePermit,
        source: Source,
        request: Request,
        recent: Arc<RecentRecording>,
    ) -> Result<Output, MediaError> {
        let frames = match &request {
            Request::Frames { times_ms, .. } => Some(times_ms.len()),
            Request::Audio { .. } => None,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let _guard = CancelOnDrop(Arc::clone(&cancel));
        let decode = Arc::clone(&self.decode);
        let work = tokio::task::spawn_blocking(move || {
            let _place = place;
            decode(&source, request, &recent, &cancel)
        });
        let output = tokio::time::timeout(self.time_limit, work)
            .await
            .map_err(|_| ProjectError::Timeout)?
            // The decoder panicked.
            .map_err(|_| MediaError::DecodeFailed)??;
        // Each picture belongs to the time in the same place.
        let is_complete = match &output {
            Output::Frames(files) => frames == Some(files.len()),
            Output::Audio(_) => frames.is_none(),
        };
        is_complete
            .then_some(output)
            .ok_or(MediaError::DecodeFailed)
    }
}

/// The result of a tool with the files of `output`. `facts` is an object that tells what the client
/// asked for. It comes as structured content and as a text, and each file comes once, as a content
/// block after the text.
pub(super) fn result_of(mut facts: Value, output: Output) -> Result<CallToolResult, MediaError> {
    let (kind, files) = match output {
        Output::Frames(files) => (JPEG, files),
        Output::Audio(file) => {
            let duration = wav_duration_ms(&file).ok_or(MediaError::DecodeFailed)?;
            facts["actualDurationMs"] = duration;
            (WAV, vec![file])
        }
    };
    if files.iter().map(Vec::len).sum::<usize>() > MAX_FILE_BYTES {
        return Err(MediaError::TooLarge);
    }
    facts["mimeType"] = json!(kind.1);
    let mut result = CallToolResult::structured(facts);
    for file in files {
        add_file(&mut result, kind, STANDARD.encode(file)).ok_or(MediaError::DecodeFailed)?;
    }
    Ok(result)
}

/// Adds a file to `result`. `data` is its Base64 text.
fn add_file(
    result: &mut CallToolResult,
    (block_type, mime_type): FileKind,
    data: String,
) -> Option<()> {
    let block = json!({ "type": block_type, "data": data, "mimeType": mime_type });
    result.content.push(serde_json::from_value(block).ok()?);
    Some(())
}

/// Adds `block` of an answer of the service to `result`, for the bridge. A text is not added,
/// because it has the JSON of the structured content, which `result` has already. It gives none for
/// a block that the service never sends.
pub(super) fn copy_block(result: &mut CallToolResult, mut block: Value) -> Option<()> {
    if block["type"] == "text" {
        return Some(());
    }
    let kind = [JPEG, WAV].into_iter().find(|(block_type, mime_type)| {
        block["type"] == *block_type && block["mimeType"] == *mime_type
    })?;
    match block.get_mut("data").map(Value::take) {
        Some(Value::String(data)) => add_file(result, kind, data),
        _ => None,
    }
}

/// The length of the sound in a WAV file, or none when the file has another format than
/// [`WAV_FORMAT`]. It is an integer for whole milliseconds. Otherwise it has a fraction, which is
/// exact, because a sample is 1/16 ms.
fn wav_duration_ms(file: &[u8]) -> Option<Value> {
    let mut chunks = file
        .strip_prefix(b"RIFF")?
        .get(4..)?
        .strip_prefix(b"WAVE")?;
    let mut has_format = false;
    loop {
        let (id, rest) = chunks.split_at_checked(4)?;
        let (length, rest) = rest.split_first_chunk::<4>()?;
        let length = usize::try_from(u32::from_le_bytes(*length)).ok()?;
        if id == b"data" {
            // FFmpeg does not know this length when it writes to a pipe, and then gives the largest
            // one.
            let length = length.min(rest.len());
            // Half a sample is no sound.
            let length = length - length % 2;
            return has_format.then(|| match length % WAV_BYTES_PER_MS {
                0 => json!(length / WAV_BYTES_PER_MS),
                _ => json!(length as f64 / WAV_BYTES_PER_MS as f64),
            });
        }
        if id == b"fmt " {
            has_format = rest.starts_with(&WAV_FORMAT);
        }
        // A chunk with an odd length has one more byte behind it.
        chunks = rest.get(length.checked_add(length % 2)?..)?;
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::mcp::tests::TEST_LIMIT;
    use std::time::Instant;
    use tauri::async_runtime::block_on;
    use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};
    use tokio::time::timeout;

    /// A source with `path`, as the main window names it.
    pub(in crate::mcp) fn source(path: &str) -> Value {
        json!({
            "path": path,
            "size": 1000,
            "mtime": 1,
            "timeBase": { "n": 1, "d": 1000 },
            "startPts": "0",
            "endPts": "60000",
            "formatStartTime": null,
            "videoStreamIndex": 0,
            "audioStreamIndex": 1,
        })
    }

    /// A WAV file with `ms` milliseconds of silence. Its data starts at byte 44.
    pub(in crate::mcp) fn wav(ms: usize) -> Vec<u8> {
        let length = ms * WAV_BYTES_PER_MS;
        let mut file = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0".to_vec();
        file.extend(WAV_FORMAT);
        file.extend(b"data");
        file.extend(u32::try_from(length).expect("a short file").to_le_bytes());
        file.resize(file.len() + length, 0);
        file
    }

    /// The length of the media of [`sample_decoder`] behind the start of each range.
    pub(in crate::mcp) const SAMPLE_MS: usize = 250;

    /// A decoder that needs no file. A picture has three bytes: its time, its longest side divided
    /// by 256, and zero.
    pub(in crate::mcp) fn sample_decoder() -> Decoder {
        Decoder::new(|_, request, _| {
            Ok(match request {
                Request::Frames { times_ms, max_edge } => {
                    let edge = (max_edge / 256).to_le_bytes()[0];
                    let files = times_ms
                        .iter()
                        .map(|time| vec![time.to_le_bytes()[0], edge, 0]);
                    Output::Frames(files.collect())
                }
                Request::Audio { duration_ms, .. } => {
                    let asked = usize::try_from(duration_ms).expect("a short range");
                    Output::Audio(wav(asked.min(SAMPLE_MS)))
                }
            })
        })
    }

    /// A decoder that works until it is cancelled. It tells the test when it has `started` and when
    /// it is `cancelled`.
    pub(in crate::mcp) fn endless_decoder() -> (Decoder, UnboundedReceiver<&'static str>) {
        let (sender, events) = unbounded_channel();
        let decoder = Decoder::new(move |_, _, cancel| {
            let _ = sender.send("started");
            let is_cancelled = wait_for(cancel);
            let _ = sender.send(if is_cancelled {
                "cancelled"
            } else {
                "forgotten"
            });
            Err(Failure::Canceled)
        });
        (decoder, events)
    }

    pub(in crate::mcp) async fn next_event(
        events: &mut UnboundedReceiver<&'static str>,
    ) -> &'static str {
        let event = timeout(TEST_LIMIT, events.recv()).await;
        event.expect("it comes in time").expect("a decoder")
    }

    /// Blocks the thread until `flag` is set. It gives false when that takes too long.
    fn wait_for(flag: &AtomicBool) -> bool {
        let started = Instant::now();
        while !flag.load(Ordering::SeqCst) {
            if started.elapsed() > TEST_LIMIT / 2 {
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        true
    }

    fn a_source() -> Source {
        serde_json::from_value(source("/private/film.mp4")).expect("a source")
    }

    fn a_frame() -> Request {
        Request::Frames {
            times_ms: vec![5],
            max_edge: 1024,
        }
    }

    #[test]
    fn the_place_of_a_call_that_ended_is_free_only_after_the_decoder_returned() {
        block_on(async {
            let (sender, mut events) = unbounded_channel();
            let may_return = Arc::new(AtomicBool::new(false));
            let release = Arc::clone(&may_return);
            let decoder = Decoder::new(move |_, _, cancel| {
                let _ = sender.send("started");
                if wait_for(cancel) {
                    let _ = sender.send("cancelled");
                }
                wait_for(&release);
                Err(Failure::Canceled)
            });

            let place = decoder.reserve().expect("the place is free");
            tokio::select! {
                _ = decoder.decode(place, a_source(), a_frame(), Arc::default()) => {
                    panic!("it still works")
                }
                event = next_event(&mut events) => assert_eq!(event, "started"),
            }
            assert_eq!(next_event(&mut events).await, "cancelled");
            assert_eq!(decoder.clone().reserve().err(), Some(MediaError::Busy));

            may_return.store(true, Ordering::SeqCst);
            let is_free = async {
                while decoder.reserve().is_err() {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            };
            timeout(TEST_LIMIT, is_free).await.expect("it comes free");
        });
    }

    #[test]
    fn a_decoder_that_takes_too_long_is_cancelled() {
        block_on(async {
            let (mut decoder, mut events) = endless_decoder();
            decoder.time_limit = Duration::from_millis(20);
            let place = decoder.reserve().expect("the place is free");
            let answer = decoder.decode(place, a_source(), a_frame(), Arc::default());
            assert_eq!(answer.await.err(), Some(ProjectError::Timeout.into()));
            assert_eq!(next_event(&mut events).await, "started");
            assert_eq!(next_event(&mut events).await, "cancelled");
        });
    }

    #[test]
    fn a_failure_or_another_output_than_the_request_gives_no_file() {
        block_on(async {
            let cases: [(Decoder, MediaError); 4] = [
                (
                    Decoder::new(|_, _, _| Err(Failure::NoVideo)),
                    MediaError::NoVideo,
                ),
                (
                    Decoder::new(|_, _, _| Err(Failure::SourceChanged)),
                    MediaError::SourceChanged,
                ),
                (
                    Decoder::new(|_, _, _| Ok(Output::Frames(Vec::new()))),
                    MediaError::DecodeFailed,
                ),
                (
                    Decoder::new(|_, _, _| Ok(Output::Audio(wav(1)))),
                    MediaError::DecodeFailed,
                ),
            ];
            for (decoder, error) in cases {
                let place = decoder.reserve().expect("the place is free");
                let answer = decoder.decode(place, a_source(), a_frame(), Arc::default());
                assert_eq!(answer.await.err(), Some(error));
            }
        });
    }

    #[test]
    fn each_error_has_one_flat_code() {
        for (error, code) in [
            (MediaError::MediaDisabled, "mediaDisabled"),
            (MediaError::Busy, "busy"),
            (ProjectError::StaleProject.into(), "staleProject"),
            (Failure::OutOfRange.into(), "rangeOutOfBounds"),
            (Failure::NoAudio.into(), "noAudio"),
        ] {
            assert_eq!(json!(error), json!(code));
        }
    }

    #[test]
    fn each_file_is_one_block_after_the_text_and_not_in_the_facts() {
        let output = Output::Frames(vec![vec![5, 4, 0], vec![3, 2, 0]]);
        let result = result_of(json!({ "timesMs": [5, 3] }), output).expect("a result");
        let result = serde_json::to_value(result).expect("a result serializes");
        let facts = json!({ "timesMs": [5, 3], "mimeType": "image/jpeg" });
        assert_eq!(result["structuredContent"], facts);
        let blocks = result["content"].as_array().expect("the blocks");
        assert_eq!(blocks.len(), 3);
        let text = blocks[0]["text"].as_str().expect("a text");
        assert_eq!(serde_json::from_str::<Value>(text).ok(), Some(facts));
        for (block, data) in blocks[1..].iter().zip(["BQQA", "AwIA"]) {
            let expected = json!({ "type": "image", "data": data, "mimeType": "image/jpeg" });
            assert_eq!(*block, expected);
        }

        let large = vec![vec![0; MAX_FILE_BYTES / 2 + 1]; 2];
        let refused = result_of(json!({}), Output::Frames(large));
        assert_eq!(refused.err(), Some(MediaError::TooLarge));
    }

    #[test]
    fn the_length_of_the_sound_comes_from_the_file() {
        let file = wav(20);
        assert_eq!(wav_duration_ms(&file), Some(json!(20)));

        // What FFmpeg writes to a pipe: tags in front of the data, and no real length.
        let mut piped = file.clone();
        piped[40..44].fill(0xff);
        drop(piped.splice(36..36, *b"LIST\x03\0\0\0abc\0"));
        assert_eq!(wav_duration_ms(&piped), Some(json!(20)));

        let mut stereo = file.clone();
        stereo[22] = 2;
        for wrong in [&stereo[..], &file[..40], b"RIFF", b""] {
            assert_eq!(wav_duration_ms(wrong), None);
        }
        let refused = result_of(json!({}), Output::Audio(stereo));
        assert_eq!(refused.err(), Some(MediaError::DecodeFailed));

        let result = result_of(json!({ "durationMs": 500 }), Output::Audio(file.clone()));
        let result = serde_json::to_value(result.expect("a result")).expect("it serializes");
        assert_eq!(
            result["structuredContent"],
            json!({ "durationMs": 500, "actualDurationMs": 20, "mimeType": "audio/wav" })
        );
        assert_eq!(
            result["content"][1],
            json!({ "type": "audio", "data": STANDARD.encode(file), "mimeType": "audio/wav" })
        );
    }

    #[test]
    fn a_part_of_a_millisecond_is_a_fraction_and_a_whole_one_is_an_integer() {
        let cases = [
            (2, json!(0.0625)),
            (16, json!(0.5)),
            // The last byte is half a sample.
            (17, json!(0.5)),
            // An integer is not equal to a float here.
            (32, json!(1)),
            (656, json!(20.5)),
        ];
        for (bytes, expected) in cases {
            let mut file = wav(21);
            file.truncate(44 + bytes);
            let length = u32::try_from(bytes).expect("a short file");
            file[40..44].copy_from_slice(&length.to_le_bytes());

            let result = result_of(json!({}), Output::Audio(file)).expect("a result");
            let result = serde_json::to_value(result).expect("it serializes");
            let found = &result["structuredContent"]["actualDurationMs"];
            assert_eq!(*found, expected, "{bytes} bytes");
        }
    }
}
