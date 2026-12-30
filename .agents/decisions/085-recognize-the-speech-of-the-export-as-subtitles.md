# 085. Recognize the speech of the export as subtitles

- Status: Accepted
- Date: 2026-12-18
- Deciders: capric98
- Amends: ADR 017, ADR 018, ADR 026, ADR 038, ADR 057, ADR 061, ADR 074
- Amended by: ADR 091, ADR 092, ADR 094, ADR 095, ADR 097, ADR 109, ADR 110, ADR 112

## Context

The user asked for subtitles that QuipClip makes from the speech of a video. The user chose
these points:

- QuipClip recognizes the speech on macOS in this record. Windows comes in a later record.
- Two engines: the speech recognition of macOS, and the model Fun-ASR-Nano that the user
  downloads in Settings. QuipClip does not bundle the model.
- The feature is available when one of the two engines is available. When the user has
  downloaded the model, Fun-ASR-Nano is the default engine. The user can change the engine in
  Settings.
- The recognition runs in a child process.
- QuipClip builds the library that runs the model from its source, and links it into the
  executable.
- When the frame on the preview has a subtitle, the preview shows it.
- The user can save the subtitles of the whole export as one file.
- QuipClip has no other subtitle feature in this record.

### Measurements

A test on 2026-12-17 recognized the audio of one FLV recording of a live stream in Chinese. The
recording was 2898.5 s long. The computer was an Apple M6 with 16 GB of memory and macOS 27.3.
The test ran each engine on the whole audio at 16 kHz, mono. A transcript that a person checked
did not exist, so the test compared the engines with each other and by reading.

| Engine                                        | Time | Speed          | Peak RSS | GPU    |
| --------------------------------------------- | ---- | -------------- | -------- | ------ |
| SpeechTranscriber of macOS                    | 22 s | 133 × realtime | 199 MB   | 3.6 %  |
| Fun-ASR-Nano-2512 Q8_0, transcribe.cpp, Metal | 53 s | 55 × realtime  | 442 MB   | 89.2 % |

- The GPU column is the mean "Device Utilization %" of the GPU. With no work, it was 5 to 7 %.
- SpeechTranscriber does its work in the system process `localspeechrecognition`. That process
  used 25.6 s of CPU and 182 MB at its peak. The RSS in the table is the RSS of the test program.
- transcribe.cpp maps the model file into memory. The RSS does not show all of the pages that
  the GPU reads. The model file is 891 MB.
- The Fun-ASR-Nano run used the libraries of the release `transcribe-native-0.6.0` of
  transcribe.cpp. It cut the audio into 556 speech segments with the Silero VAD of
  sherpa-onnx, each at most 15 s long, and recognized each segment.
- In the six passages that the test read, Fun-ASR-Nano chose the correct word in more places
  than SpeechTranscriber. For example, it wrote 返工 and 肾虚 where SpeechTranscriber wrote 返攻
  and 身虚. The edit distance between the two transcripts was 10.4 % of their length, after the
  removal of punctuation.
- SpeechTranscriber gave a time range for each character of the Chinese text. It put a space in
  front of each Chinese comma. It wrote no text in the parts with no speech.
- Fun-ASR-Nano in transcribe.cpp gives no time inside a segment. In one segment it wrote
  Japanese for a Chinese "嗯嗯嗯", with the language set to Chinese. (Added on 2026-12-21.) The
  model itself can give these times. See "The times inside a segment of Fun-ASR-Nano".
- The `whisper` filter of FFmpeg 9.1 wrote text that nobody said in the first 40 s, which had
  no speech. With its VAD option it ran at 0.04 × realtime.

### Facts

- **SpeechTranscriber** is part of the Speech framework of macOS 26 and later. It has a Swift
  interface only. On the test computer it listed 45 locales, among them `zh-CN`, `en-US` and
  `ja-JP`. `zh-CN` was installed. The test program had an Info.plist with
  `NSSpeechRecognitionUsageDescription`. The authorization status was "not determined", macOS
  asked nothing, and the recognition worked.
- **transcribe.cpp** 0.6.0 (2026-12-07) is a C library on ggml, with the MIT licence. Its Rust
  crates `transcribe-cpp-sys` and `transcribe-cpp` 0.6.0 are on crates.io with the MIT
  licence. The sys crate holds the source of the library and its copy of ggml, and its build
  script compiles them with CMake 3.16 or later. Its default feature `metal` turns on the Metal
  backend. It links the library statically when the feature `shared` is off.
- The library has a Silero VAD in two forms. The form for a whole clip gives speech segments.
  The form for a stream gives the speech probability of each frame, and the caller makes the
  segments. For Fun-ASR-Nano the library lists the languages `zh`, `en` and `ja`, and it has an
  inverse text normalization.
- ggml stops the process with `abort` when an internal check fails. In the test, a Metal
  buffer that the sandbox refused stopped the test program in this way.
- **The signature.** The macOS bundle has an ad-hoc signature (ADR 034). Tauri turns on the
  hardened runtime by default, and the review of this record found the flags `adhoc,runtime`
  on a release bundle. A test on 2026-12-18 signed a small program in the same way. It could
  not load `libtranscribe.dylib` of the release: dyld refused it because the two files "have
  different Team IDs". With the entitlement `com.apple.security.cs.disable-library-validation`,
  the program loaded it. The Tauri configuration has one entitlements file for the bundle.
- **The models.** `handy-computer` publishes the files that transcribe.cpp reads:

  | File                          | Bytes       | SHA-256                                                            | Licence                  |
  | ----------------------------- | ----------- | ------------------------------------------------------------------ | ------------------------ |
  | `Fun-ASR-Nano-2512-Q8_0.gguf` | 891,271,072 | `ae53d84740fafc1ed5ab1703a3dde994926a2be3ea8bf0ec40588dfea44a245f` | FunASR Model License 1.1 |
  | `silero-vad-v6.2-F32.gguf`    | 1,241,056   | `0d871a800c420fdd5d1b17a3aea4296d1c39608f0ff4a9295eb76457eb1c88e6` | MIT                      |

  The FunASR Model Open Source License Agreement 1.1 of Alibaba Group lets a user use, copy,
  modify and share the model. A user must name the source and the authors, and keep the model
  name. The licensor can change the agreement.
- **The hosts.** Each file is at
  `https://huggingface.co/handy-computer/<repo>/resolve/main/<file>`. The user reported that
  `hf-mirror.com` is reachable from mainland China. From the test computer, the same path on
  `hf-mirror.com` redirected to `huggingface.co`, and the response gave the same size and the
  same SHA-256.
- **The audio of the export.** The loudness measurement of ADR 061 runs the audio of an export
  request with no output file. That audio has the cuts, the silence and the order of the
  export. In the audio process of an export with video (ADR 043), the chain of each piece cuts
  its audio to the ticks of the piece at the sample rate of its source, and converts it to the
  output format. The stand-in video of the piece has the frame count of the plan, which is the
  duration of the piece at the output frame rate, rounded. `concat` then adds silence when the
  video of a piece is longer than its audio (ADR 053). The start of a piece in that audio is
  therefore not the sum of the durations of the pieces before it at their source time base.
- The review of this record measured the start of the next piece with FFmpeg 9.1, an output of
  25 frames per second, audio at 48000 Hz, and a conversion to 16000 Hz after the graph:

  | Pieces before the next piece       | Start of the next piece |
  | ---------------------------------- | ----------------------- |
  | One piece of 500 ms (13 frames)    | 520 ms                  |
  | One piece of 1/30 s (one frame)    | 33.375 ms               |
  | Thirty pieces of 1/30 s (one each) | 1000 ms                 |

  In each case the length of a piece was the longer of its audio and its video, where the video
  of n frames lasted n frames when n was 2 or more, and lasted 0 for one frame. This agrees with
  `concat`, which estimates the end of a video stream from the mean duration of its frames, and
  gives a stream of one frame no duration.
- In the same test, the last piece of 500 ms with 13 frames gave 8000 samples at 16000 Hz, so
  the audio ends at 500 ms. `concat` adds no silence after the last piece.
- A chain that changes the sample rate can lose the samples of a very short piece. The review
  measured the whole audio graph with FFmpeg 9.1: 30 short pieces of no video frame, then one
  piece of 1 s.

  | Source rate | Output rate | Each short piece    | Start of the last piece |
  | ----------- | ----------- | ------------------- | ----------------------- |
  | 8000 Hz     | 48000 Hz    | 16 samples, 2 ms    | 0 ms                    |
  | 8000 Hz     | 48000 Hz    | 21 samples, 2.6 ms  | 0 ms                    |
  | 96000 Hz    | 48000 Hz    | 40 samples, 0.4 ms  | 0 ms                    |
  | 48000 Hz    | 8000 Hz     | 120 samples, 2.5 ms | 0 ms                    |

  So each short piece lost all of its audio. A test of one chain, from 8000 Hz to 48000 Hz,
  lost all of a piece of 2 ms, 0.5 ms of a piece of 3 ms, and nothing of a piece of 4 ms to
  128 ms. No measurement found a loss in a piece longer than 3 ms. No measurement found a chain
  that gave more samples than its piece, other than one sample of rounding. When the video of a
  piece is longer than its audio, `concat` fills a loss with silence.

## Decision

(Changed on 2026-12-21.) ADR 091 changes these parts of this record:

- A recognition reads one whole video, and its item is in the menu of that video on the timeline.
  So "The audio of a recognition" and "Recognize Speech…" change where they name the segments,
  the preset or the File menu.
- The page keeps one result for each recognized audio, with times from the start of the video.
  That replaces "The result", and the rule for the piece in "The subtitle on the preview".
- "Save Subtitles…" gives a file with the times of the edited video or of the original video.
- A window lists the subtitles.

The engines, the model, the library, the workers, the processes, the cues, the commands of a
recognition and the checks of the bundle stay.

(Changed on 2026-12-22.) ADR 092 adds the feature on Windows, with `funAsrNano` only. It gives the
rules of Windows for the scope, the state of the engines, the library, the transcribe worker and
the checks of the bundle. This record names only macOS in those parts, and its rules for macOS stay.

### Scope

This record adds these parts on macOS:

1. The Speech tab of the Settings window: the state of each engine, the download and the
   removal of the Fun-ASR-Nano model, and the choice of the engine.
2. The item **Recognize Speech…** of the File menu. It recognizes the speech of the whole
   export and keeps the result for the session.
3. The subtitle on the preview.
4. The item **Save Subtitles…** of the File menu. It writes the result as one SubRip (`.srt`)
   file.

On Windows, the File menu has neither item, the Settings window has no Speech tab, and the
commands of this record give `unsupportedTarget`. (Changed on 2026-12-22.) ADR 092 adds the
feature on Windows, so this sentence is now true only for a target that is not macOS and not
Windows.

### The engines

| Id            | Engine                                   | Runs in               |
| ------------- | ---------------------------------------- | --------------------- |
| `appleSpeech` | SpeechTranscriber of macOS               | the Apple worker      |
| `funAsrNano`  | Fun-ASR-Nano-2512 Q8_0 in transcribe.cpp | the transcribe worker |

**The languages.** A recognition has one language: Chinese, English or Japanese.

| Language | `appleSpeech` locale | `funAsrNano` code |
| -------- | -------------------- | ----------------- |
| Chinese  | `zh-CN`              | `zh`              |
| English  | `en-US`              | `en`              |
| Japanese | `ja-JP`              | `ja`              |

**`appleSpeech` is available** when all of these are true:

1. The version of macOS is 26.0 or later. Rust reads it from `kern.osproductversion`.
2. The probe of the Apple worker succeeds, and `SpeechTranscriber.isAvailable` is true.
3. `SpeechTranscriber.supportedLocale(equivalentTo:)` gives a locale for at least one of the
   three locales.

The probe reports, for each of the three locales, whether it is supported and whether it is
installed. Rust runs at most one probe at a time, with a limit of 10 s. A request that comes
while a probe runs gets the result of that probe. Rust keeps the last result for the life of
the process. A request with `refresh` starts a new probe when no probe runs. The dialog of
Recognize Speech asks for a refresh each time it opens, because macOS can install a locale at
any time.

(Changed on 2026-12-20.) The implementation adds these rules to the probe service:

- The limit of 10 s counts from the moment that a request reserves the probe. A request that
  waits for a probe waits at most 3 s more than the limit, and then gets a failed probe.
- A worker that a kill did not end stays known until the system has reaped it. While it lives,
  a request that would start a probe gets a failed probe, and no second worker starts.
- The status of a failed probe gives a detail of at most 1024 bytes, which names the cause.
- The exit handler does not wait for the start of a worker. When QuipClip exits between the
  start of a worker and the moment that the service knows it, the worker outlives QuipClip. It
  ends when it writes its line to the closed pipe, or when its probe ends. A probe that hangs
  in the Speech framework can then run with no limit.

**`funAsrNano` is available** when the model directory holds the completion file of the
install, and that file names the two files and the SHA-256 of the manifest, and each of the two
files has the size of the manifest. QuipClip computes the SHA-256 only at the install, because
the model file is 891 MB.

**The engine of a recognition.** The web view storage of the application holds the choice of
the user, with one of the values `automatic`, `appleSpeech` and `funAsrNano`. The value
`automatic` is the default, and it means `funAsrNano`. QuipClip uses the chosen engine when it
is available. Otherwise it uses the other engine when that engine is available. When neither is
available, the feature is not available.

The Settings window changes the choice, and `broadcast_preference` gives the change to the main
window. The command gains a fourth key, `speechEngine`, with its three values.

(Changed on 2026-12-20.) ADR 089 added the key `autosaveCount` before this record was
implemented, so `speechEngine` is the fifth key of the command.

The Speech tab shows one radio button for each engine. While the value is `automatic`, the tab
selects the engine that QuipClip uses. A click on a radio button stores its engine. A radio
button of an engine that is not available is disabled, and the tab says why.

When an install of the model ends with success, and when a removal of the model ends, Rust sends
the event `speech:engines-changed` to each window. A window then reads `speech_engine_status`
again.

### The model download

`src-tauri/resources/speech-models.json` holds the manifest of the model, and the application
embeds it when it compiles. The manifest names one model, `fun-asr-nano-2512-q8_0`, with:

- The name that the user sees, the authors, and the licence with its URL.
- Each of the two files of the table in Facts: its name, its size, its SHA-256 and its URLs.
- The URLs of each file, in this order: `hf-mirror.com`, then `huggingface.co`.

The model directory is `<local_data>/models/fun-asr-nano-2512-q8_0/`. `<local_data>` is
`app_local_data_dir()` of Tauri, as in ADR 059.

The download uses the rules of ADR 059, with these changes:

- The files are not archives. QuipClip stores each file as it arrives, and extracts nothing.
- The work directory is `<cache>/work/speech-model-install-<pid>-<n>/`.
- QuipClip checks the size and the SHA-256 of each file while the bytes arrive, and at the end.
- Before the first move, it deletes the completion file `installed.json` of the model
  directory. Then it moves the VAD file and then the model file into the model directory with
  `fsutil::replace_file_within`. Last, it writes `installed.json`, with the id of the model and
  the name, the size and the SHA-256 of each file, through `fsutil`. A stop between these steps
  leaves no completion file, so the model is not available.
- No version check runs. The SHA-256 is the check.
- The error codes are `unsupportedTarget`, `busy`, `alreadyInstalled`, `appDataUnavailable`,
  `workDirectoryUnavailable`, `networkFailed`, `httpStatus`, `sizeMismatch`, `hashMismatch`,
  `writeFailed`, `canceled` and `commandExecutionFailed`.

The HTTP client is the client of ADR 059, with its limits, its redirects and its order of URLs.

**The model lock.** Two processes of QuipClip can run at the same time (ADR 073). The lock of the
model is therefore a lock of the system on the file
`<local_data>/models/fun-asr-nano-2512-q8_0.lock`, outside the directory that Remove Model
deletes. QuipClip takes it with no wait and never deletes the file:

- A model install and a removal take an exclusive lock from their start to their end.
- A recognition with `funAsrNano` takes a shared lock from its start to its end. It then checks
  again that the model is available.
- A lock that QuipClip cannot take gives `busy`.

(Changed on 2026-12-20.) Only a lock that another open file holds gives `busy`. Any other error of
the lock, such as an error of the file system, gives `writeFailed` for an install and
`removeFailed` for a removal. A removal has the error codes `unsupportedTarget`, `busy`,
`appDataUnavailable`, `removeFailed` and `commandExecutionFailed`.

A model install can run at the same time as an install of FFmpeg.

Only the Speech tab offers the download. It offers it when the model is not available. Before
the download, a dialog shows the model name, the authors, the licence with the URL of its text,
the download size, the two hosts and the directory. The URL is text that the user can select
and copy, because the application registers no opener (ADR 029). QuipClip downloads nothing
before the user agrees. A close or a reload of the Settings window cancels the download, as for
FFmpeg.

The tab also has **Remove Model**. A confirmation says that QuipClip deletes the model
directory, and that the user can download the model again. The tab offers Remove Model also
when the directory exists and the model is not available, so the user can delete a damaged
install.

(Changed on 2026-12-21.) The implementation adds these rules to the Speech tab:

- The Settings window also calls `speech_model_offer`. It gives the consent dialog the model
  name, the authors, the licence and its URL, the download size, the hosts and the model
  directory, as `ffmpeg_download_offer` does for ADR 059. It reads no file and takes no lock. Its
  error codes are `unsupportedTarget`, `appDataUnavailable` and `commandExecutionFailed`.
- The consent dialog also says that the install replaces the model files that are already in
  the directory.
- The event `speech:engines-changed` of another QuipClip process does not reach this process. So
  the tab reads the state of the engines, with no probe, when it becomes visible and when the
  Settings window gets the focus again.
- Rust sends `speech:engines-changed` before the end message of an install or a removal. So the
  tab reads the state again after each end. An `installed` end, an `alreadyInstalled` end and a
  successful removal confirm a model state. The tab shows the confirmed state until a read that
  the tab asked for after the end gives a state. A failed read keeps the confirmed state.
- While the tab reads the offer, it offers no removal. A removal, or a change to another tab,
  drops a read of the offer that has not ended, so its answer opens no dialog. A change to
  another tab also closes the consent dialog and the removal confirmation.
- Rust reads the cancel flag of the install for the last time before the install step. So the
  tab offers no cancel during that step.
- On a target other than macOS, the Settings window has no Speech tab. A request for the section
  `speech` changes no section. (Changed on 2026-12-22.) Windows has the tab too (ADR 092).

### The library

`src-tauri/Cargo.toml` gets the dependencies `transcribe-cpp = "=0.6.0"` and
`transcribe-cpp-sys = "=0.6.0"` for macOS only, with their default features. The second one pins
the crate that carries the C and C++ source. `Cargo.lock` holds both. The build of the sys crate
compiles transcribe.cpp and ggml with Metal, and links them statically into the QuipClip
executable. No library of transcribe.cpp is a file of the bundle, so library validation has
nothing to refuse, and the bundle needs no entitlement. A build of QuipClip for macOS needs
CMake. The build script of the sys crate takes a built library from the variable
`TRANSCRIBE_DIR` in place of the source, and no workflow of this repository sets it.

Only the transcribe worker calls the library. The main process never calls it.

(Changed on 2026-12-22.) ADR 092 gives the library on Windows: the same versions, with Vulkan, as
DLLs that only the worker loads.

### The workers

A recognition runs in a worker, a child process. A failure of ggml, of Metal or of the Speech
framework then stops the worker, and QuipClip reports the failure.

**The transcribe worker** is the QuipClip executable, started with the first argument
`--speech-worker`. `main` checks that argument before it starts Tauri, and then runs only the
worker. The worker:

1. Loads the model with the Metal backend, and the VAD with the CPU backend. The documentation
   of the VAD model says that Metal can change its probabilities.
2. Reads the audio from stdin, and gives it to the stream form of the Silero VAD.
3. Makes the speech segments from the probabilities of the frames:
   - A segment starts at the first frame with a probability of 0.5 or more.
   - It ends when the probability stays under 0.35 for 300 ms. The end is the start of that
     run of frames.
   - A segment shorter than 250 ms is dropped.
   - When a segment reaches 10 s, it ends at the frame with the lowest probability in its last
     3 s, and the next segment starts at the next frame. The VAD frame is 512 samples, 32 ms,
     so a segment is at most 10 s plus one frame before the padding of the next rule.
   - At the end of stdin, the worker calls the flush of the stream VAD, which scores the last
     partial frame, and uses that probability. An open segment then ends at the last sample.
   - Each segment gets 30 ms more at each end, but never past the middle of the gap to the next
     segment, and never past the ends of the audio.
4. Recognizes each segment with the language code, and with the inverse text normalization on.
5. Keeps in memory only the audio of the open segment and of its padding, and not the whole
   audio.

(Changed on 2026-12-22.) On Windows, the worker takes another device in step 1, and it recognizes
several segments in one call in step 4. It then keeps the audio of the segments that wait (ADR 092).

No measurement ran with these rules or with segments of at most 10 s. The implementation
compares their segments with the whole-clip form of the VAD on the audio of the test. (Changed on
2026-12-21.) The test in "The times inside a segment of Fun-ASR-Nano" ran with these rules.

With the argument `--version` after `--speech-worker`, the worker writes the version of the
library on one line and exits. It loads no model.

**The Apple worker** is a Swift program, `quipclip-speech-apple`. `build.rs` compiles it before
it calls `tauri_build::try_build`:

- The source is `src-tauri/speech-apple/`, with an Info.plist that has
  `NSSpeechRecognitionUsageDescription`.
- The compiler is `swiftc` of `xcrun`, with the target `<arch>-apple-macos26.0` of the build.
  The build first reads the version of the SDK with `xcrun --show-sdk-version`, and it fails
  with a clear message when the version is lower than 26.
- The output is `src-tauri/binaries/quipclip-speech-apple-<target triple>`, which git ignores.
  `tauri.macos.conf.json` lists `binaries/quipclip-speech-apple` in `bundle.externalBin`, so
  the bundle has the program in `Contents/MacOS/`.
- `build.rs` reruns when a file of `src-tauri/speech-apple/` changes.

The Apple worker never asks for the authorization of speech recognition.

- With `--version`, it writes its version on one line and exits.
- With `--probe`, it writes the probe result on one line and exits.
- With a locale, it recognizes the audio of stdin with `SpeechAnalyzer` and `SpeechTranscriber`,
  with the attribute option `audioTimeRange`. When the locale is supported and not installed, it
  asks `AssetInventory` to install it first. macOS then downloads the assets of the language.

QuipClip starts the Apple worker only on macOS 26.0 or later.

**The protocol of a recognition.** QuipClip writes the audio to the stdin of the worker as
32-bit float samples, little-endian, mono, at 16000 Hz, with no header. It closes stdin at the
end of the audio. The worker writes one JSON object on each line of stdout:

| `kind`     | Fields                                   | Meaning                                    |
| ---------- | ---------------------------------------- | ------------------------------------------ |
| `segment`  | `start`, `end`, `text`, optional `spans` | Recognized text, with times in seconds     |
| `progress` | `seconds`                                | The worker has finished the audio to there |
| `finished` |                                          | The last line of a recognition that worked |
| `failed`   | `code`, `detail`                         | The last line of a recognition that failed |

A span has `start`, `end` and `text`. The Apple worker gives one span for each run of the
attributed text that has a time range. The transcribe worker gives no span. A time is the time
from the first sample of stdin. The `failed` code `modelLoadFailed` means that the transcribe
worker could not load the model or the VAD.

### The processes of a recognition

A recognition runs the audio process of FFmpeg and a worker. Rust runs these threads, so that no
pipe can block another:

- One thread reads the WAV of FFmpeg and writes the samples to the stdin of the worker.
- One thread reads the lines of the stdout of the worker. It refuses a line longer than 1 MiB
  before it keeps more of it.
- One thread for each process reads its stderr and keeps the last 64 KiB for the report of a
  failure.
- One supervisor waits for the two processes and for a cancel. It holds no lock while a thread
  reads or writes a pipe.

A recognition works only when all of these are true:

1. FFmpeg exits with 0.
2. The WAV is complete and has the format that the job asked for.
3. The audio is at most 100 ms shorter than the expected length, less the sum of the bounds of
   the pieces before the last piece. The expected length is the start of the last piece by the
   rule of "The start of each piece", plus the audio of the last piece. `concat` adds no
   silence after the last piece. The 100 ms are the tolerance of ADR 061.
4. The worker writes `finished` and exits with 0.
5. Each line of the worker is a JSON object of the table above.

When one of these is false, or when a process fails, the supervisor kills the other process. The
job then ends `failed`, and the main window keeps its last result.

A failure and a cancel follow the rules of control that ADR 061 adds on 2026-11-22, for both
processes: the job waits at most 2 s for each reader thread, a process that a kill does not end
goes to a thread that kills and reaps it later, and a thread that reads a pipe that stays open
stays behind. The job reads the cancel flag one last time before it frees the slot and the model
lock and sends its end. A process or a thread that stays behind holds neither.

(Changed on 2026-12-21.) The implementation makes these rules exact:

- The job starts the worker first, so a worker that cannot start costs no run of FFmpeg. It
  reads the cancel flag again before it starts FFmpeg.
- The supervisor does not block on a process. It reads the cancel flag and polls each process
  after each receive of at most 50 ms, and it handles at most 256 events of the threads between
  two polls.
- On a failure, the supervisor kills both processes.
- The job releases a process only when the system confirms its end: an exit status, or `ECHILD`
  on macOS. On Windows, a process whose status cannot be read stays with a thread that reaps it.
- A `finished` line counts for condition 4 only when the audio of FFmpeg ended, and the job
  wrote all of it to the worker, before the job read that line and before the worker ended. The
  check can miss a worker that ends in the short time between the last look of the job and the
  close of the stdin of the worker.
- The run has no time limit of its own. A slow worker, or a worker that hangs, runs until it ends
  or until a cancel. These waits have a bound of 2 s: a pipe that stays open after the exit of
  its process, a worker that exits before it reads all the audio, and the reads of the audio of
  FFmpeg after its exit, in total. The exit of a process after the end of its output, after
  `finished`, or after a failed write to the worker has a bound of 5 s.
- After a cancel or a failure, the job waits at most 2 s in total for the reader threads, not
  2 s for each. A wait that started before the cancel or the failure keeps its first end. After
  a cancel, the job does not wait for the error output.
- The detail of a failure gives the reason, a line break, and the end of the error output of the
  process that failed, at most 64 KiB. The job keeps at most 1024 bytes of the code and of the
  detail of a `failed` line of the worker.
- `progress` gives the last time that the worker gave, limited to the range from 0 to the
  expected length.

### The audio of a recognition

A recognition reads the audio of the whole export, as the loudness measurement does (ADR 061).
The request has the fields of a request of the loudness measurement:

- The sources with their revisions, the pieces, and the segment count, of the whole export
  (ADR 066, ADR 067). A source with an override of its audio stream carries the override, as
  the request of the measurement sends it (ADR 070). The page keeps the effective streams for
  the key of the result, and does not send them.
- The preset that the setup step of the export would use.
- The streams `videoAndAudio`, also for a source with no audio. (Changed on 2026-12-27: `audioOnly`
  for audio sources, ADR 109.)

The job runs the preparation of the measurement. It passes the preset with no change, and the
gain override 0 that the measurement passes to the plan (`adjusted_audio_gain_tenths_db`). The
sample rate and the channels of the preset therefore stay, so the audio has the timing of the
export. The job adds the output option `-ar 16000` to the audio process of ADR 043, and FFmpeg
converts the audio to 16000 Hz. The `aformat` at the end of each chain always names the output
rate, so this conversion happens after `concat`. The WAV keeps the channels of the export.

The job reads the WAV and checks its format. It makes each mono sample as the mean of the
samples of the channels at that time. It refuses a sample that is not finite with
`audioFailed`, and it limits each mono sample to the range from -1 to 1, which transcribe.cpp
requires. Then it writes the samples to the worker.

The job does not use the option `-ac 1` of FFmpeg. With the default preset, the plan often
names no channel layout, and FFmpeg can then make that mix in each chain, before `concat`. The
review of this record measured two faults of that option: with two stereo sources of 16-bit PCM, at
44100 Hz and 48000 Hz, the mix of the first piece was 3.01 dB lower than the mix of the second.
With the same speech in both channels, 93 of 160,000 samples of the mix were out of the range
from -1 to 1. The mean of the job sees the audio after `concat`, so all pieces get the same mix.

The tests of the job cover the two sources at 44100 Hz and 48000 Hz (the two pieces have the
same level), a stereo source with the same speech in both channels (no sample is out of range,
and the count of samples stays), and a sample that is not finite.

A time of the worker is therefore a time of the audio of the export. A plan in which no piece
reads an audio stream fails with `noAudio`.

(Changed on 2026-12-21.) The format check of the WAV needs 32-bit float samples, 16000 Hz, and
the channel count of the plan. With the preset `source`, the plan gives that count from the
layout of the output, or from the layout that all the sources share. When ffprobe gives no count
for that layout, the job accepts each count that the WAV reader accepts.

**The start of each piece.** The job computes the start of each piece in the audio of the export
from the plan, with the rule that the measurements of Facts agree with. The length of a piece is
the longer of these two:

- Its audio: its out tick less its in tick, divided by the sample rate of its source. For a
  source with no audio stream, it is the length of its silence, divided by the output rate.
- Its video: its frame count of the plan divided by the output frame rate, when the count is 2
  or more. It is 0 when the count is 1 or 0.

(Changed on 2026-12-27.) A plan of audio sources has no video. The length of a piece is then the
length of its audio, and its bound has a rule of its own (ADR 109).

The start of a piece is the sum of the lengths of the pieces before it. The end of a piece is
the start of the next piece. The end of the last piece is the end of the audio that the job
read. `finished` gives the starts in the order of the pieces of the request, and the length of
the audio.

The rule does not know the samples that a chain loses, so the starts are approximate. `concat`
makes a piece as long as the longer of its video and of the audio that its chain gave. A loss
therefore moves the later starts by at most the **bound** of the piece: its audio less its
video, both as the rule counts them, when that is more than 0, plus one sample of the output
rate. For a piece of fewer than 2 output frames, the bound is the length of its audio. In the
measurements of this record, only chains of 3 ms or less lost samples.

Only the preview uses the starts. The cues and the SubRip file use the times of the worker,
which are times of the audio that FFmpeg wrote. QuipClip accepts the error of the preview.

The tests of the job compare the starts with the output of FFmpeg for: pieces of two sample
rates, a piece of a source with no audio stream, a piece of one output frame, a piece of no
output frame, 30 joins, and the four cases of short pieces in Facts. A start that is later or
earlier than the output of FFmpeg by more than the sum of the bounds of the pieces before it,
plus one sample at 16000 Hz for the conversion after the graph, fails the test. The tests also
cover these cases of the review:

- A first piece of 100 ms at 48000 Hz and 30000/1001 frames per second.
- A first piece of 2 frames at 96000 Hz and 24 frames per second.
- One piece of 1.6 s at 1 frame per second, for condition 3.
- 250 pieces of 20 samples of a source at 8000 Hz, at 960 frames per second and 48000 Hz.
- A piece with a video time base of 1/90000, In PTS 5 and Out PTS 9379, from a source at
  8000 Hz, at 24 frames per second.
- The default preset with a stereo source, for the mean of the channels.

(Changed on 2026-12-21.) The implementation changes these rules of the starts:

- The video of a piece of 2 frames or more is its frame count divided by the frame rate of its
  stand-in. That rate is the output frame rate as FFmpeg reads it from the text of the graph.
  `av_parse_video_rate` first changes a ratio with a term larger than 1001000 to a near ratio
  with smaller terms: 2499999/100000 becomes 25/1. When that gives 0, as for a rate below
  1/2002000, it reduces again to terms of at most 2147483647, so 1/4194304 stays. A rate that
  FFmpeg refuses fails the request.
- The bound of a piece of 2 frames or more also holds 2.25 µs. `concat` counts time in
  microseconds and rounds the end of the audio and of the video of each piece. In the source of
  FFmpeg 9.1, that error is at most 2.25 µs. A test with a source rate of 768000 Hz needed this
  term. The bound of a piece of fewer than 2 frames stays the length of its audio.
- Condition 3 adds, for each piece before the last, its length less its bound. The value is the
  same as in "The processes of a recognition", but the audio terms cancel before the sum.
- The end of the last piece is the length of the audio that the job read. When the start of the
  last piece is later than that length, the end is that start.
- The tests pin the starts that FFmpeg 9.1 gave for each case of the list above, with a source
  rate of 768000 Hz and with a frame rate that FFmpeg changes. One ignored test measures them
  again with a real FFmpeg. The tests that run in CI need no FFmpeg.

### The cues

Rust makes the cues from the segments of the worker. The rules are the same for both engines:

1. **Text.** It removes the spaces at the two ends, makes each run of spaces one space, and
   removes each space next to a full-width punctuation mark or between two CJK characters.
2. **Sentences.** It ends a sentence after `。`, `！`, `？` and `…`, and after `.`, `!` and
   `?` when a space or the end of the text follows.
3. **Width.** A CJK character or a full-width mark has the width 2, and each other character
   the width 1. A sentence wider than 42 ends after the last `，`, `、`, `；`, `：`, `,`, `;` or
   `:` that keeps it at 42 or less. With no such mark, it ends at the last space that keeps it
   at 42 or less, and then at the width 42.
4. **Times with spans.** A cue starts at the start of its first span and ends at the end of its
   last span. A break of rule 2 or rule 3 inside a span moves to the end of that span.
5. **Times without spans.** The cues of one segment share the time of the segment, in
   proportion to their widths.
6. **Order.** A cue that ends after the start of the next cue ends at that start. A cue with no
   text, or with only punctuation, is removed. A cue ends at least 1 ms after its start.

(Changed on 2026-12-21.) The implementation makes these rules exact:

- **CJK characters** are the Han ideographs and radicals, the kana and Bopomofo of a table in
  the code, with the kana of U+1AFF0 to U+1B16F. A **full-width punctuation mark** of rule 1 is
  a full-width mark of the general category P. A full-width symbol, such as `￥`, keeps its
  spaces, and has the width 2.
- Rule 1 also removes each control character that is not white space. Each white-space
  character becomes a space.
- Rule 2: after `。`, `！`, `？` or `…`, the sentence also takes each next mark of that list,
  each next closing mark (such as `」` and `）`), and each next run of `.`, `!` and `?` that a
  space or the end of the text follows.
- Rule 3: an ASCII `,`, `;` or `:` between two ASCII digits is not a place to break, so
  `1,000` and `12:30` stay whole when the width allows it.
- Rule 4: the job finds the text of each span in the text of the segment, in order. When it
  cannot find one, the segment uses rule 5. Cues with no span share the time between the spans
  around them, in proportion to their widths. When the same text comes twice and only the
  second has a span, the time goes to the first.
- Rule 5 computes each time from the times of the worker, and rounds it once to the nearest
  millisecond.
- Rule 6: a cue with only punctuation is a cue with only characters of the general category P
  of Unicode 17.0 and white space. A cue with a symbol, such as `♪`, stays. When the minimum of
  1 ms makes a cue end after the start of the next cue, the next cue starts at that end. Cues
  with the same start keep the order of the worker.
- Each time of a cue is at most 2^53 − 1 ms, the largest safe integer of JavaScript. A
  recognition that gives a cue that ends later fails with `workerFailed`.

### The times inside a segment of Fun-ASR-Nano

(Added on 2026-12-21.) Rule 5 shares the time of a segment by width, because transcribe.cpp gives
no time inside a segment of Fun-ASR-Nano. The model itself can give these times. The user chose to
record the facts here, and to wait for transcribe.cpp.

**The upstream projects on 2026-12-21:**

- The official checkpoint of Fun-ASR-Nano-2512 has a CTC branch of 86 tensors. FunASR uses it to
  align the recognized text to the audio, and gives a time for each token in steps of 60 ms.
- ModelScope lists the upload of these tensors on 2026-01-04. The checkpoint on Hugging Face did
  not have them before revision `ed5c98c5b` of 2026-12-15. That revision corrects the upload. It is
  not a new model: the 1261 other tensors did not change.
- transcribe.cpp 0.6.0 does not read the CTC branch, and it gives no token or word times for this
  model family. A comment in its source says that the CTC branch of the checkpoint is incomplete.
  The main branch had no later commit, and a search of its issues found no request for the branch.
- The model file that the manifest pins has 1260 tensors. None of them is a CTC tensor. A new
  release of the library is therefore not sufficient. The model file must change too.

**The test.** The worker of QuipClip recognized the recording of "Measurements", with the rules of
"The workers". It gave 772 segments, not the 556 of the first test. The official checkpoint and
FunASR 1.4.29 then aligned the text of each segment to its audio, on the CPU. The speech was almost
all Chinese.

- The alignment gave times for all 772 segments. The CTC decoder and its output layer used 13 % of
  the time of the encoder. This does not include the alignment.
- For 588 pairs of neighbouring segments, the test aligned the two texts to the audio of the
  whole pair. The start of the second text was 0.04 s (median) and 0.25 s (95th percentile) from
  the start that the VAD gave.
- QuipClip made 865 cues. The first cue of a segment starts at the start of the segment, so rule 5
  computed the start of only 93 cues. For 84 of them, the test matched the first spoken character
  with a character of SpeechTranscriber. The table gives the absolute difference from the start
  time that SpeechTranscriber gave:

  | Absolute difference | Rule 5  | CTC     |
  | ------------------- | ------- | ------- |
  | Median              | 0.17 s  | 0.07 s  |
  | At most 0.2 s       | 50 cues | 68 cues |
  | More than 0.5 s     | 10 cues | 5 cues  |

- For the first cue of a segment, CTC was not better. The test matched 503 of these cues. The
  median absolute difference was 0.23 s for the start of the segment, and 0.29 s for CTC.
- The CTC time of the last spoken character of a segment ended before the VAD end, by a median of
  0.25 s. With the raw CTC times as spans, rule 4 made 203 cues shorter than 0.5 s. Rule 5 made 63.
- In 35 segments, the time of a token ended after the end of the segment.
- The test also moved each start of rule 5 to the end of the quietest part near it. It used six
  pairs of settings. Each pair made the median absolute difference larger.

**The decision.** QuipClip keeps rule 5. It does not make its own model file, and it does not
change the source of transcribe.cpp. The gain is small, and QuipClip would have to maintain both.
The work can start again when both of these conditions are true:

1. A release of transcribe.cpp gives token or word times for Fun-ASR-Nano.
2. A model file that has the CTC tensors, and that this release can read, has a public URL.

That work must then do all of this:

- Change the version of the two crates, the entry of the model in the manifest, and their tests and
  licence notices. A user who has the old model file must download the new one.
- Write `spans` in the `segment` lines of the transcribe worker. Their times are in seconds from the
  first sample of stdin, and must stay inside the segment. A test of the worker requires that there
  are no spans now.
- Use the CTC times only between the cues of one segment. The first cue keeps the start of the
  segment, and the last cue keeps its end. Each other cue starts at the CTC start of its first
  spoken character, and the cue before it ends there. The rules for the Apple worker stay, and
  rule 5 stays for a segment with no usable CTC time.
- Test English and Japanese. The test above did not.
- Decide if a cue that a segment cuts loses the text outside the segment (ADR 091). The result must
  then keep the token or word times. Now it keeps only the time and the text of each cue.

### The result

The main window keeps the result of the last recognition for the session:

- The engine and the language.
- The key of the audio of the request, as the loudness cache of ADR 061 computes it
  (`src/features/loudness/cache.ts`). The key holds the sources with their paths, revisions and
  effective audio streams, the pieces, the sample rate, the channels, the streams and the frame
  rate.
- The pieces, in the order of the export. For each piece: the segment id, the clip id, the
  source id, the In PTS and the Out PTS, as `resolveExportScope` gives them when the page makes
  the request. The video time base of the source, from the sequence source of that source id
  at the same time. The start and the end of the piece in the audio of the export, from
  `finished`. The source id of a request can be an id that the page makes for the request, so
  the result does not keep it.
- The cues, with their times in the audio of the export.

A new recognition that works replaces the result. A recognition that fails or that the user
cancels keeps the result. The open of a project and Clear Timeline remove the result. The
project file and the recovery file do not hold it.

(Changed on 2026-12-21.) ADR 089 replaced the recovery file with autosave entries. An autosave
entry does not hold the result. The Continue of an autosave entry removes the result, as the
open of a project does. The implementation finds the three events with one counter of the
timeline: each load of a sequence and each Clear Timeline adds 1. An Undo of Clear Timeline
gives back the clips and not the result. A recognition that ends `finished` after one of the
three events keeps no result, and the dialog says so.

An edit of the segments does not remove the result. The result is **current** when the key of
the audio of a request that the main window would make now is the key of the result. A change
of a segment, of a source, of the audio stream of a source, or of the preset can therefore make
the result not current.

### The subtitle on the preview

The preview shows a subtitle when the result exists and the preview knows the source PTS of the
frame that it shows, while it plays and while it is paused:

1. Find the piece of the frame:
   - While Play Program or Play Joins plays (ADR 074), the playback state gives the piece of the
     export from which the part that plays comes, with its position in the order of the export.
     A head or a tail of Play Joins is a part of its piece. When the result is current, the
     piece of the result is the piece at the same position. When the result is not current, it
     is the piece of the result with the same segment id, clip id, source, In PTS and Out PTS.
     The piece must hold the frame.
   - Otherwise, it is the first piece of the result, in the order of the export, with the source
     of the frame, an In PTS at or before the PTS of the frame, and an Out PTS after it.
2. Compute the time `t` of the frame in the audio of the export: the start of the piece, plus
   the PTS of the frame less the In PTS of the piece, at the video time base.
3. Show the text of the cue that starts at or before `t` and ends after `t`.

With no such piece or cue, the preview shows no subtitle. A cue that crosses a join shows on
both sides of the join, as it does in the SubRip file. The subtitle is white text with a dark
outline, centred near the bottom of the picture. Its size follows the height of the picture. It
takes no pointer events, and assistive technology does not read it.

The preview shows the subtitle also when the result is not current, because step 1 uses the
source time.

(Changed on 2026-12-21.) The implementation adds these rules to the subtitle:

- The frame of step 1 must be a frame of the source of the piece. While Play Program changes to a
  clip of another source, the old picture shows no subtitle.
- The PTS values are compared and subtracted as whole numbers. The time `t` is a floating-point
  number, and a start such as 1.001 s has no exact value in it. So a time `t` that differs from a
  whole millisecond by at most `t` divided by 2^50 counts as that millisecond. This is a little
  more than the largest error of the arithmetic.
- A seek leaves the preview with no known frame until the new frame shows, and the old picture
  stays on screen. The subtitle of the old picture then stays too, so a frame step inside a cue
  does not make it flash. It stays only while the seek is pending, and only with the same element,
  the same source and the same result.
- The preview shows no subtitle when the calibration is not ready, while the decoder stalls,
  during a recalibration, and after a decode failure.
- The size of the text is 5% of the height of the picture, and at most 8% of its width, so that a
  cue fits on a narrow picture. The text ends 5% of the height above the bottom. It is at most 90%
  of the width of the picture, and a longer text wraps. The subtitle is under the In and Out
  badges, the notices and the spinner.

(Changed on 2026-12-21.) The user found this subtitle ugly. On a tall picture, 8% of the width
gave large letters and lines of 11 characters. The size is now 4.8% of the height, at most 5.4%
of the width, and at least 10 pixels. So a line of a tall picture has room for 16 full-width
characters, except on a very small picture. The text ends 6% of the height above the bottom. The
outline is thinner and lets a little of the picture through, and a soft shadow is behind it. A web
view from Safari 17.5 gives the lines of a text about the same length.

(Changed on 2026-12-29.) The user still found the subtitle ugly, and chose the look of the captions
of macOS. The default style of macOS is white text of the weight 500 on a black plate of 50%, with
round corners. It has no outline. The subtitle had the weight 600, and its outline made the small
spaces inside a Han character smaller. These rules replace the outline, the shadow and the distance
of 6%:

- The subtitle is white text of the weight 500 on a black plate of 60%, with round corners. It has
  no outline and no shadow. On a white picture, 60% gives the text a contrast of 5.7:1, and 50%
  gives 4.0:1.
- On macOS, the font smoothing of the web view makes the strokes of white text thicker. The subtitle
  turns it off.
- On macOS, the font is the font of the system. On Windows, the subtitle requests Segoe UI first and
  Microsoft YaHei UI next. YaHei has only Light, Regular and Bold. By the rules of CSS, the weight
  600 is Bold there, and the weight 500 is Regular.
- The Latin font comes first. A CJK font can give the apostrophe of an English text the width of a
  Han character.
- The plate ends 4% of the height above the bottom of the picture. The size of the text stays.
- One plate covers all lines. It extends 0.45em past each end of the longest line. CSS has no width
  for that line, so the page measures the lines. The record rejects one plate for each line, because
  the picture shows between the plates.

On 2026-12-29, the tests of this look ran only on macOS, and not on Windows.

### Recognize Speech…

The File menu of the title bar enables the item when media is open, as it enables Export. The
item of the native menu stays enabled, and the page ignores it when no media is open, as
ADR 026 does for the other native items. The item opens the Recognize Speech dialog:

- When the export has no segment, when the settings give no preset that the setup step can use,
  or when no engine is available, the dialog says why and offers no Recognize. With no engine,
  it has a button that opens the Speech tab of Settings.
- Otherwise the dialog shows the engine, the duration of the audio, and a language list. The
  list holds the languages of the engine. For `appleSpeech`, it holds the supported locales,
  and it says when macOS will download the assets of a locale.
- The web view storage keeps the last language. The first default is Chinese when the interface
  language is Chinese, and English otherwise. A language that the engine does not support
  becomes the first language of the list.
- The dialog updates the engine and the list when `speech:engines-changed` or a change of
  `speechEngine` arrives while no recognition runs.
- **Recognize** sends the engine and the language. Rust checks again that the engine is
  available, and the recognition keeps both until it ends. When the engine stops working during
  the recognition, the recognition fails. It does not change to the other engine.
- While the job runs, the dialog shows the progress and has **Cancel**. A close of the dialog
  also cancels the job. (Changed on 2026-12-29: a close hides the dialog, and the job continues
  behind the editor, ADR 110.)
- The dialog is a modal dialog of the main window, so it joins the list of
  `src/components/layout/titleBarModal.ts`: while it is open, the title bar still moves the
  window, and the controls of the application on the bar take no pointer.
- At the end, the dialog shows the count of cues and offers **Save Subtitles…**, with the rule
  of the menu item: the button is enabled while the result is current, the dialog checks that
  again at the click, and it updates the button when the settings or the timeline change.
  After a failure it shows the error and offers Recognize again. After `modelLoadFailed`, it
  also says that the user can remove the model in Settings and download it again. (Changed on
  2026-12-29: after a recognition that finished, the dialog offers no Recognize, ADR 110.)

(Changed on 2026-12-21.) The implementation adds these rules to the dialog:

- The preset is the active preset of the settings, else the first preset. The check of the setup
  step for a container and an encoder that do not go together does not apply, because a
  recognition writes no file. When the main window has not read the settings, the open of the
  dialog reads them. The open of the dialog and the open of Export share a read that runs. The
  dialog says when the read runs and when it failed, apart from "no preset". It also says when
  the page cannot build the request, when the first read of the state of the engines runs, and
  when that read failed.
- The duration is the total of the marked segments, as the Export button shows it. The audio of
  the recognition can be a little longer, because a piece is as long as the longer of its video
  and its audio ("The audio of a recognition"). A recognition keeps the duration of its start.
- The web view storage keeps the language of the last recognition or the last choice in the
  list.
- While a job runs, the close button of the dialog and Escape close the dialog and cancel the
  job. A click outside the dialog does nothing. (Changed on 2026-12-29: they hide the dialog, and
  the job continues, ADR 110.)
- After Cancel, the dialog waits for the end of the canceled job before it offers Recognize
  again, because Rust frees the slot of the recognition before it sends that end. (Changed on
  2026-12-29: the page stops waiting after 10 seconds, ADR 110.)
- A job of `appleSpeech` can install the assets of a locale, and so can another QuipClip process
  or macOS itself. So each end of such a job asks for a read of the state of the engines with
  refresh, and the note about the assets is conditional: if the assets of the language are still
  missing, macOS downloads them first.
- The message of `workerFailed` names the engine of the job, and the message of
  `engineUnavailable` names the engine and the language of the job, also when the choice of the
  engine changed while the job ran.
- The dialog also offers to open the Speech tab when the read of the state of the engines
  failed, and after `modelLoadFailed`.

### Save Subtitles…

The item is enabled when the result is current. The page sends the cues and a suggested file
name: the name of the project or of the first source, with `.srt`. Rust opens the save dialog of
the system with the filter SubRip (`*.srt`), so the page never gives a path.

The menu item and the button of the dialog both run the call of `save_subtitles` through
`trackSystemFileDialog` (`src/lib/systemFileDialog.ts`), as each other save dialog of the main
window does. The items of the native menu that go to the main page then do nothing while the
call runs.

The command `save_subtitles` refuses more than 100,000 cues, a time that is not finite or is
negative, a cue that does not end after its start, a cue that starts before the end of the cue
before it, and a text of more than 1,000 characters or with a control character other than a
line feed. It adds `.srt` to a chosen name that does not end with `.srt`, in any letter case.
It writes the SubRip file:

- UTF-8, with no byte order mark, with CRLF at the end of each line.
- For each cue: its number from 1, the line `HH:MM:SS,mmm --> HH:MM:SS,mmm` with the times
  rounded to the nearest millisecond, the text, and an empty line.

It writes the file with `fsutil` (ADR 015), so a failure leaves the file that was there before.
A cancel of the dialog gives `canceled`. A destination that `fsutil` refuses as read-only gives
`permissionDenied`, as in the other commands that write a file. Another failure gives
`writeFailed`, with the detail of the failure (ADR 011).

(Changed on 2026-12-21.) The implementation sets these rules:

- The times of the request are whole milliseconds, as the cues of the result hold them. So the
  command rounds no time, and no time can be not finite. It refuses a time after 2^53 - 1 ms, the
  largest safe integer of JavaScript.
- A request that breaks a rule gives `invalidRequest`, with the rule as its detail. The command
  checks the request before it opens the save dialog.
- The suggested name comes from the name of the project file, or else from the name that Save
  Project would offer, or else from the source of the first clip. The page removes each control
  character and each `/` from it. The command refuses a suggested name that is empty, that has
  more than 1,000 characters, that holds a control character or a `/`, or that is `.` or `..`.
  The page can send no name.
- When the command adds `.srt` to the chosen name, the result can be the name of a file that
  exists. The command then replaces that file, and the save dialog did not ask about it.
- The dialog plugin gives the same answer for a cancel and for a save dialog that the system could
  not show. So `canceled` stands for both, and the page shows nothing for both.
- `permissionDenied` has a detail only when the system gave the error, as in the other commands
  that write a file. `writeFailed` always has its detail.
- One save runs at a time. A second click or menu action does nothing while a save runs. (Changed on
  2026-12-23.) By ADR 094, the subtitle window can also save, and as JSON too. Rust then refuses a
  second save with `busy`.
- After a save, the dialog Recognize Speech names the file while it shows the outcome of the
  recognition whose result was saved. A save from a menu shows no message, as Save As does. A
  cancel shows nothing. A failure opens a dialog with the message and the detail, also when the
  result changed during the save.
- The page keeps the number of the result that it saved, and not the result.
- A reload of the page while the save dialog shows, and an exit during the write, act as they do
  for the other files that the main window saves. An exit during the write can leave the
  temporary file of `fsutil`.

### The commands

| Command                       | Window   | Use                                                    |
| ----------------------------- | -------- | ------------------------------------------------------ |
| `speech_engine_status`        | both     | The state of each engine. `refresh` asks for a probe.  |
| `start_speech_model_install`  | Settings | Starts the model install, with a channel               |
| `cancel_speech_model_install` | Settings | Cancels it                                             |
| `remove_speech_model`         | Settings | Deletes the model directory                            |
| `start_speech_recognition`    | main     | Starts a recognition, with a channel                   |
| `cancel_speech_recognition`   | main     | Cancels it                                             |
| `save_subtitles`              | main     | Opens the save dialog and writes the SubRip file       |

`start_speech_recognition` takes the `sequence` of the page, as the start command of the
loudness measurement does, and returns the job id at once. The channel gives `progress` (the
seconds done and the seconds of the audio), and then one end: `finished` with the cues, the
starts of the pieces and the length of the audio, `failed` with a code, or `canceled`. One
recognition runs at a time in the application. A second one gets `busy`. (Added on 2026-12-23: the
channel can give `preparing` before the first `progress`, ADR 097.)

The start refuses a request with `invalidRequest`, `superseded` or `closed`, with the rules of
the start of the loudness measurement (ADR 061). Its other error codes are the codes of the
preparation of the loudness measurement, and `busy`, `engineUnavailable`, `noAudio`,
`workerStartFailed`, `workerFailed`, `modelLoadFailed`, `audioFailed` and `canceled`.

The jobs follow the rules of the loudness measurement for a page that loads again and for a
window that closes: a close or a reload of the main window cancels the recognition, and a close
or a reload of the Settings window cancels the model install.

(Changed on 2026-12-21.) The implementation makes the codes exact:

- The start refuses a request with `unsupportedTarget` on a target other than macOS (since
  2026-12-22, on a target that is not macOS and not Windows, by ADR 092),
  `invalidRequest`, `busy`, `superseded`, `closed` or `engineUnavailable`. These refusals are
  not ends of a job. The start takes the slot first and then checks the engine. A refusal of the
  engine frees the slot and then the model lock.
- The check of the engine: for `appleSpeech`, the version of macOS and the last result of the
  probe service, with no new probe. For `funAsrNano`, the shared lock of the model, and then the
  check that the model is available. When another task holds the exclusive lock of the model,
  the start gives `busy`. The start never uses the other engine.
- A job that started ends `finished`, `canceled`, or `failed`. The codes of `failed` are
  `noAudio`, `engineUnavailable`, `workerStartFailed`, `workerFailed`, `modelLoadFailed`,
  `audioFailed`, and the codes of the preparation of the loudness measurement that a
  recognition can give. The code holds that list, and the page accepts only its codes. Rust
  sends each other code of the preparation as `commandExecutionFailed`, with the code in the
  detail.
- A `failed` line of the worker gives `modelLoadFailed` for `modelLoadFailed`, and
  `engineUnavailable` for `speechUnavailable` and `unsupportedLocale`. Each other code gives
  `workerFailed`, with the code and the detail of the worker in the detail of the end.
- A plan that the starts of the pieces cannot represent fails with `invalidSegment`, the code of
  the preparation for such a plan.
- A cancel after the last read of the cancel flag cannot change the end. The page ignores the
  end of a recognition that it canceled.
- The main window closes only at the exit of the application. Its close therefore closes the
  slot of the recognitions, as the exit does.

### Cancel and exit

A cancel of a recognition kills the FFmpeg process and the worker, with the rules of control of
"The processes of a recognition". The exit
handler of ADR 017 signals the cancel of a recognition and of a model install, and kills a
running probe of the Apple worker. It does not wait for them.

### Changes to other records

- ADR 017: the exit handler signals the cancel of a recognition and of a model install, and
  kills a probe. It gives them no part of its budget.
- ADR 018: `build.rs` holds a third `allow` of `Command::new`, for `xcrun` at compile time on
  macOS. It runs inside cargo, never in the application.
- ADR 026: the native File menu gains Recognize Speech and Save Subtitles. Both stay enabled,
  and the page decides what a click does.
- ADR 038: `broadcast_preference` takes a fourth key, `speechEngine` (the fifth key: see the
  note of 2026-12-20 in "The engines"). The Settings window may call `speech_engine_status` and
  the three commands of the model, and it has a section `speech`. The main window may call
  `speech_engine_status`, the two commands of a recognition, and `save_subtitles`.
- ADR 074: the playback state of Play Program and Play Joins gives, for the part that plays,
  the piece of the export from which it comes, and the position of that piece.
- ADR 057: the cache gains `<cache>/work/speech-model-install-<pid>-<n>/`. The cleanup at start
  removes each such directory of at least 24 hours that this process does not use. In the model
  directory, it removes each temporary file of `fsutil` of at least 24 hours, as ADR 059 does in
  `<local_data>/bin`. It does both only while it holds the exclusive lock of the model, which it
  takes with no wait. When another process holds the lock, the cleanup skips both, because a
  slow download of the other process can be older than 24 hours.
- (Added on 2026-12-21.) ADR 061: the job of the measurement also reads the cancel flag one
  last time when the system refuses its thread. The job of a recognition shares that code.

### Checks of the bundle

The macOS job of `release.yml` runs two commands in `Contents/MacOS/` of the bundle that it
built, before the upload: the executable that `CFBundleExecutable` names (`quipclip`) with
`--speech-worker --version`, and `quipclip-speech-apple --version`. Each must exit with
0 and write one line, and the line of the first must name the library version 0.6.0. The check
covers the start of both workers from the signed bundle. It does not cover Metal or the Speech
framework, because a runner can lack them.

**The notices.** The executable holds transcribe.cpp and the code that it vendors, such as ggml.
`src-tauri/resources/licenses/transcribe-cpp.txt` holds the licence of transcribe.cpp 0.6.0 and
each licence that its `THIRD-PARTY-LICENSES.md` names for code of the build.
`tauri.macos.conf.json` adds the file to `bundle.resources`. The same job checks that the bundle
holds the file before the upload.

(Changed on 2026-12-20.) transcribe.cpp has no build option for each model architecture, so the
executable holds the code of each architecture of the library. Some of that code is a port or a
copy of code of other projects that `THIRD-PARTY-LICENSES.md` does not name, such as the FP16
routines, the forced alignment of torchaudio, and parts of NeMo and of Transformers. The file
therefore also holds the licence of each such project when the licence is known. The source of
the parakeet architecture says that one part is a port of kestrel 0.9.1. That project publishes
no licence, so the file has no part for it.

(Changed on 2026-12-20.) The check of the bundle compares each line exactly. The first line must
be `transcribe.cpp 0.6.0`. The second line must be `quipclip-speech-apple` and the version of
the bundle, so a worker of another version fails the check.

### Out of scope

- Windows. (Changed on 2026-12-22.) ADR 092 adds it.
- An edit of the cues, and a burn of the subtitles into the video. (Changed on 2026-12-23.) By
  ADR 095, the user can edit the text of a cue and delete a cue.
- A subtitle stream in the output of an export.
- One file for each segment, and a recognition of a list of segments.
- A recognition of a part of a source outside the segments of the export.
- The result in the project file or in the recovery file.
- A setting that hides the subtitle on the preview.
- Other models, such as Qwen3-ASR, and other languages.

## Rejected alternatives

- **The `whisper` filter of FFmpeg.** It wrote text that nobody said, its VAD option was very
  slow, and the FFmpeg that QuipClip downloads on macOS does not have it.
- **sherpa-onnx.** In the test it ran on the CPU on macOS. Fun-ASR-Nano used 3.1 GB and
  needed 114 s for the recording, against 0.44 GB and 53 s with transcribe.cpp on Metal.
- **The libraries of the transcribe.cpp release in `Contents/Frameworks/`.** dyld refuses them
  under the hardened runtime with an ad-hoc signature. The entitlement that allows them would
  turn off library validation for the whole application, because the bundle has one
  entitlements file. The user chose the build from source.
- **transcribe.cpp in the main process.** A failure of ggml would stop QuipClip.
- **The Speech framework in the main executable.** The executable must start on versions of
  macOS before 26.
- **A recognition of each source from its start to its end.** It recognizes much audio that no
  segment uses, and it does not give the times of the export.
- **The audio of the export at 16000 Hz in the graph.** A graph at another sample rate pads and
  cuts the pieces at other sample boundaries, so the times differ from the times of the export.

## Consequences

- A user on macOS 26 or later can make subtitles with no download of QuipClip when the locale
  is installed. When it is supported and not installed, macOS downloads its assets first. A
  user on an earlier version must download the model, about 892 MB.
- A build for macOS needs CMake and a Swift compiler with the SDK of macOS 26. A clean build
  compiles transcribe.cpp and ggml, which takes some minutes. The executable grows by the
  library.
- The library in the bundle is a build of the source of 0.6.0, not the libraries that the test
  measured.
- While Fun-ASR-Nano runs, it uses most of the GPU. The preview and an export that run at the
  same time can get slower.
- The cues of Fun-ASR-Nano have times that this record computes from the widths of the text,
  not from the audio. A cue can start or end a little before or after its words. (Added on
  2026-12-21.) "The times inside a segment of Fun-ASR-Nano" gives the conditions for a change.
- Fun-ASR-Nano can write text in another language than the language of the request.
- A pause of Play Program ends the program run (ADR 074), so the paused frame uses the first
  piece of the result with its source and time. When two pieces of the result read the same
  source time, the subtitle can change or go at the pause.
- After pieces of a few milliseconds from a source at another sample rate, the subtitle on the
  preview can come early, by up to the bound of each such piece. The SubRip file does not have
  this error.
- The length check of a recognition uses its own expected length, less the bounds of the
  pieces. Its limit can be higher or lower than the limit of ADR 061 for the same plan. The
  checks find a process that fails, a WAV of another format or with a partial sample, and audio
  that is shorter than condition 3 allows. A WAV that ends early, on a whole sample, inside that
  margin passes.
- The SubRip file has the times of an export with the preset that the setup step would use. An
  export with another frame rate or sample rate can have other lengths at the joins.
- The result is lost when QuipClip quits. The user recognizes the speech again.
- QuipClip does not know if a later version of macOS asks for the authorization of speech
  recognition. No test of this record covers a bundle that the user starts from the Finder.
- The licensor of Fun-ASR-Nano can change its agreement. The dialog gives the URL of the text,
  and QuipClip does not show a copy.
