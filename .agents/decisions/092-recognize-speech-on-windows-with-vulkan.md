# 092. Recognize speech on Windows with Vulkan

- Status: Accepted
- Date: 2026-12-22
- Deciders: capric98
- Amends: ADR 085, ADR 091

## Context

ADR 085 recognizes speech on macOS and leaves Windows to a later record. On macOS, the transcribe
worker runs Fun-ASR-Nano in transcribe.cpp with Metal. Windows has no Metal, and it does not have
the speech recognition of macOS.

The user asked for transcribe.cpp with Vulkan on Windows. The user then accepted these
recommendations, which come from the measurements below:

- A batch of 16 segments on a GPU with 6 GB or more of free memory, and of 8 otherwise. A batch that
  has no memory is halved.
- A discrete GPU, and the CPU when there is none. QuipClip never chooses an integrated GPU.
- Batches in time order, with no sort by length.
- The backends of the library as modules that load at run time, not a static link.

The user also decided that the Speech tab gets no option for the device now.

### The measurements

The test ran on 2026-12-22 on one computer with Windows 10, an Intel Core i5-13600K and an NVIDIA
GeForce RTX 3080 Ti with 12 GB. The audio is a recording of 48 min 18 s. The rules of ADR 085 make
771 segments from it. The model is the file that ADR 085 pins.

| Device              | Backend | Segments in a batch | Time for the recording | GPU memory |
| ------------------- | ------- | ------------------- | ---------------------- | ---------- |
| GeForce RTX 3080 Ti | Vulkan  | 1                   | about 37 s             | 1.6 GB     |
| GeForce RTX 3080 Ti | Vulkan  | 4                   | 27.4 s                 | 2.4 GB     |
| GeForce RTX 3080 Ti | Vulkan  | 8                   | 24.9 s                 | 2.9 GB     |
| GeForce RTX 3080 Ti | Vulkan  | 16                  | 22.0 s                 | 3.5 GB     |
| GeForce RTX 3080 Ti | Vulkan  | 32                  | 21.1 s                 | 5.6 GB     |
| GeForce RTX 3080 Ti | CUDA    | 16                  | 17.0 s                 | 3.2 GB     |

The first row is an estimate from half of the segments. A sample of 25 segments gave these speeds,
as a multiple of the length of the recording:

| Device                                     | 1 segment | 8 segments | 16 segments |
| ------------------------------------------ | --------- | ---------- | ----------- |
| Intel UHD Graphics 770, integrated, Vulkan | 5.4       | 7.3        | 5.8         |
| Core i5-13600K, 8 threads                  | 10.5      | 12.4       | not tested  |

More results of the test:

- **The text.** The test compared batches of 16 with single segments, without punctuation and
  spaces. The text was the same for 99% of 386 segments, and 0.22% of the characters were different.
- **Too little memory.** With 1.8 GB of free GPU memory, a batch of 16 failed with an out-of-memory
  error, and a batch of 8 worked. With 1.0 GB, a batch of 4 worked. With 0.1 GB, the model loaded,
  but the library could not make a session.
- **The value of the free memory.** The library gives the free memory of a GPU. The value did not
  show the memory that another process used. When another process left only 4 GB, the value was
  still more than 11 GB, and a batch of 16 still worked at full speed. So the value separates large
  cards from small cards. It does not show the real free memory.
- **The first run.** The driver compiles the shaders of the library once. The first batch on the
  test computer took 5.4 s, and the same batch took less than 1 s later.

No AMD GPU, no Intel discrete GPU and no real card with 4 GB to 6 GB was tested.

## Decision

### Scope

On Windows, QuipClip has the feature of ADR 085 and ADR 091 with one engine, `funAsrNano`. This
covers each part:

- The Speech tab, with the download and the removal of the model.
- The item Recognize Speech… of the menu of a video, and its dialog.
- The subtitle on the preview.
- The item Save Subtitles… of the File menu in the title bar, and its dialog.
- The Subtitles button of the transport bar, and the subtitle window.

The rules of the two records apply on Windows, with the changes of this record. The commands give
`unsupportedTarget` only on a target that is not macOS and not Windows. The feature does not change
on macOS.

### The state of the engines

On Windows, `speech_engine_status` gives `appleSpeech` as not available with the new reason
`unsupportedTarget` and with no locale. It starts no probe. The start of a recognition refuses
`appleSpeech` with `engineUnavailable`.

The Speech tab shows no radio button on Windows, because there is one engine. The text at that place
says that QuipClip uses Fun-ASR-Nano, and that it uses a discrete graphics card or else the
processor. The tab still says when it cannot read the state of the engine. The part of the model is
the same as on macOS. When the model is not available, the Recognize Speech dialog says that
Fun-ASR-Nano needs its model, and names the Speech tab.

The choice of the engine stays `automatic` on Windows. The rule of ADR 085 for a chosen engine that
is not available covers each other stored value.

### The library

**The dependency.** `src-tauri/Cargo.toml` gets `transcribe-cpp = "=0.6.0"` and
`transcribe-cpp-sys = "=0.6.0"` for Windows too, without their default features, and with the
features `vulkan` and `dynamic-backends`. The build compiles these DLLs, about 60 MB in all:

- `transcribe.dll`, `ggml.dll` and `ggml-base.dll`.
- `ggml-vulkan.dll`, the Vulkan backend.
- One `ggml-cpu-*.dll` for each of nine groups of processors.

When the worker starts the library, ggml loads the Vulkan module and the CPU module that fits the
processor. On a computer with no Vulkan driver, the load of the Vulkan module fails, and ggml
continues with the CPU. A test with a module that could not find the Vulkan loader confirmed this.

**The tools.** A build of QuipClip for Windows needs CMake 3.19 or later, and the Vulkan SDK. The SDK
has the headers, the import library and the shader compiler. The build finds the SDK through the
variable `VULKAN_SDK`.

**The compiler options.** `.cargo/config.toml` in the root of the repository gives CMake the
toolchain file `src-tauri/cmake/windows-msvc.cmake`, for the target `x86_64-pc-windows-msvc` only.
The file sets two things:

- The compiler reads the source as UTF-8. Without this, it uses the code page of the system. With
  the code page of Simplified Chinese, 936, the source of transcribe.cpp did not compile.
- The DLLs get a static copy of the C++ runtime and use the C runtime of Windows, the UCRT. So they
  do not need the Visual C++ Redistributable, which a new Windows does not have. The executable of a
  QuipClip release has the same form. So the executable and the DLLs share one C runtime, with one
  table of file descriptors. A test confirmed that one DLL can catch an exception of another DLL in
  this form. transcribe.cpp needs that to report a Vulkan error.

**The place of the DLLs.** The folder `speech` beside the executable holds the DLLs. `build.rs`
copies them from the build of the sys crate to `src-tauri/binaries/speech/`, which git ignores, and
removes each other file there. `tauri.windows.conf.json` puts them into the bundle.

**The load.** The executable imports `transcribe.dll` with a delayed load. So QuipClip starts
without the DLL, and only the worker loads it. Before the first call of the library, the worker does
these steps:

1. It removes the debug variables of the library, as on macOS. It also removes `GGML_BACKEND_PATH`,
   with which ggml loads a module from another folder. It uses the C runtime for this, because the
   DLLs read the copy of the variables that the C runtime has.
2. It removes the current folder from the default search for a DLL. So a file in the folder of a
   video cannot take the place of the Vulkan loader.
3. It loads `speech\transcribe.dll` with its full path. Windows looks for the DLLs that this file
   imports only in the same folder and in the system folder.
4. It loads the modules of the backends from the folder `speech`.

The worker writes `failed` with the code `libraryLoadFailed` when a load fails, or when the library
then finds no CPU. The recognition ends with `workerFailed`.

### The worker

The worker follows ADR 085, with these changes on Windows.

**The device.** The worker takes the discrete GPU of the Vulkan backend with the most free memory.
When there is none, it takes the CPU. The VAD stays on the CPU. When the worker cannot load the
model on the GPU, or cannot make its session there, it loads the model on the CPU. So
`modelLoadFailed` means that the load on the CPU failed.

**The batches.** The worker recognizes several segments in one call of the library:

- The largest batch has 16 segments on a GPU with 6 GiB or more of free memory before the load of
  the model. It has 8 segments on each other GPU and on the CPU. So a card with 6 GB gets 8, because
  the library never gives its full memory as free. A card with 8 GB should get 16, but the test had
  no such card.
- The worker keeps each final segment and its audio in a queue, in time order. It recognizes a batch
  when the queue has the segments of a full batch. It recognizes the rest at the end of the audio.
- The lines of the protocol keep their form and their order. While a segment waits, `progress` stops
  at the start of the first segment that waits.
- A segment whose decode stopped early keeps its text, as in ADR 085.

**A failure of a batch.** The library reports a failure as the error of the call or as the result of
one segment. With one segment in the call, an out-of-memory error is the result of the segment. With
several, a result does not say why the encoder failed. So the worker reads both. A batch fails when
the call has an error, or when a result has an error other than an early stop. The worker writes no
line of a batch that failed.

- After an out-of-memory error with two or more segments, the worker frees the session and makes a
  new one. It halves the batch and tries the same segments again. The smaller size stays while the
  worker uses the same device. The old session can still hold the decoder cache of the failed batch.
  The library frees that cache only after the encoder ran again, so a new session leaves more memory
  for the encoder.
- After each other failure on the GPU, the worker continues on the CPU with the same segments. These
  are examples: one segment alone has no memory, the new session cannot be made, or the GPU is lost.
  The library also reports a part of the out-of-memory errors of the driver as another failure.
- When the worker leaves the GPU, it does not free the model and the session there. The end of a
  session on a lost GPU can stop the process.
- On the CPU, the batch starts with 8 segments again. Each failure other than an out-of-memory error
  with two or more segments ends the recognition with `recognitionFailed`.

On macOS, the worker recognizes one segment at a time on Metal, as before.

**Stdout.** As on macOS, only the lines of the protocol go to stdout. On Windows, the worker first
duplicates the standard handle for the protocol. Then it points descriptor 1 of the C runtime and
the standard handle at stderr. When a step fails, the worker writes `failed` with
`stdoutSetupFailed`.

**The version.** On Windows, `--speech-worker --version` also does the steps of the load before it
writes its line. A failure is the same as in a recognition. So the command finds a bundle with no
library or with no module for the processor. It does not find a missing Vulkan module, because the
library continues without it.

### The subtitle window

On Windows, the main window owns the subtitle window. Windows then keeps the subtitle window above
the main window, and the windows of other applications can cover both. An owned window moves freely.
It has no button in the taskbar, and it hides while the main window is minimized. The user cannot
minimize it alone, because no button could bring it back.

So Rust sets no level from the focus on Windows. The change from a high level to a normal one would
put the window above the windows of other applications. The rule of ADR 091 stays on macOS, where a
child window moves with its parent.

The page of the subtitle window shows it after the first render. When the user minimizes the main
window before that, the subtitle window appears alone. It follows the main window again after the
next restore.

ADR 091 leaves `Cmd+W` to the macOS menu. Windows has no such menu, so no key of QuipClip closes the
window. The close button of its title bar and `Alt+F4` close it.

### Checks and notices

**The workflows.** `ci.yml` and `release.yml` install the Vulkan SDK 1.4.370.0 on their Windows
runner. The script `scripts/install-vulkan-sdk.ps1` downloads the installer from LunarG and compares
its SHA-256 with the pinned value before it starts the installer. The script accepts the licence of
the SDK. It also stops the installer from reading more components from the network. The key of the
Rust cache in `ci.yml` has the hash of the script and of the two files of "The compiler options". So
a change of the SDK or of an option gives a new build of the library.

**The bundle.** The Windows job of `release.yml` unpacks the installer that it built, before the
upload. It checks these things in the unpacked files:

1. `quipclip.exe --speech-worker --version` exits with 0 and writes exactly the line
   `transcribe.cpp 0.6.0`.
2. The folder `speech` has the DLLs that "The dependency" lists.
3. No DLL there names a DLL of the Visual C++ Redistributable: `MSVCP140`, `VCRUNTIME140`,
   `VCOMP140` or `CONCRT140`.
4. The bundle has the notices file.

The runner has no GPU, so the check covers the load of the library and of a CPU module. It does not
cover Vulkan.

**The notices.** The file `src-tauri/resources/licenses/transcribe-cpp.txt` covers the build of both
platforms. It gets the licences of Vulkan-Headers with Vulkan-Hpp and of SPIRV-Headers, because
`ggml-vulkan.dll` holds code of these headers. `tauri.windows.conf.json` adds the file to the
bundle.

### Out of scope

- An option for the device or for the size of a batch.
- An integrated GPU, and Windows on ARM.
- Batches on macOS. No test ran there.
- A second try after a worker that stopped without a last line.

## Rejected alternatives

- **CUDA.** With batches of 16, the recording took 23% less time than with Vulkan. But CUDA runs
  only on an NVIDIA GPU. The CUDA module of the transcribe.cpp release has 261 MB, and it needs 772
  MB of DLLs from NVIDIA. The Vulkan module has 46 MB.
- **The package of the transcribe.cpp release.** Each of its DLLs needs the Visual C++
  Redistributable. A build from the source also keeps the rule of ADR 085: `Cargo.lock` pins the
  code.
- **A static link, as on macOS.** The executable would then import the Vulkan loader, so QuipClip
  would not start on a computer with no Vulkan driver. It would also hold the code for one group of
  processors only.
- **The DLLs beside the executable, with a normal import.** QuipClip would not start when one of
  them is missing or damaged. The folder of the application would also have 13 more files at its top
  level.
- **An integrated GPU when there is no discrete GPU.** On the test computer it was slower than the
  CPU, and it uses the same memory as the system.
- **A batch of 32.** It took 4% less time than a batch of 16 and used 2.1 GB more GPU memory.
- **Segments sorted by length.** With CUDA and batches of 16, a sort of all segments saved 12% of
  the time. But the worker must know all segments before it can sort them. It would give no text
  before the end of the VAD, and it would keep the audio of all segments.
- **More threads on the CPU.** The library uses 8 threads at most by default. On the test computer,
  14 threads gave 39% more speed. But the user can edit and play the video during a recognition, and
  both need the processor. A test on one computer does not give a good number for other processors.

## Consequences

- A user on Windows can make subtitles after the download of the model. The recognition runs on the
  CPU when the computer has no discrete GPU. On the test computer, the CPU needs about ten times as
  long as the GPU.
- The installer grows by about 17 MB, and the installation by about 60 MB.
- The installer writes its files over an older version of QuipClip, and it deletes no other file of
  that version. ggml examines each CPU module in the folder `speech`. So when a later version of the
  library has other DLLs, the installer must first remove the old ones.
- A build for Windows needs CMake and the Vulkan SDK. A clean build compiles transcribe.cpp, ggml
  and the shaders, which takes some minutes.
- CMake reads the toolchain file only when it configures a new build folder, and cargo does not see
  a change of the SDK. After such a change, the developer must remove the build of the sys crate
  with `cargo clean -p transcribe-cpp-sys`, and again with `--release` for a release build.
- The first recognition after an installation or after a change of the driver is some seconds
  slower, because the driver compiles the shaders.
- A Vulkan driver that stops the worker makes the recognition fail, and QuipClip has no option that
  avoids the GPU. ggml reads the variable `GGML_VK_VISIBLE_DEVICES`, and the worker does not remove
  it. With the value `none`, the library finds no GPU, and the worker uses the CPU.
- The free memory at the start does not show the memory that other processes use. A batch can then
  be slower than expected, because Windows moves memory out of the GPU. The rules for a failure
  cover a batch that fails.
- One case with too little memory stops the worker. In a batch, the library uses the session again
  after the encoder found no memory for one segment, and this can end the process. The recognition
  then ends with `workerFailed`. The encoder needs less than 7 MB for the longest segment, which has
  10 s. So the case needs a GPU with less than 7 MB left when a batch starts.
- While a recognition runs on the GPU, the preview and an export can get slower, as ADR 085 says for
  macOS.
- The progress moves in steps of one batch. In a video with little speech, it can stop until the
  queue has a full batch.
- The text of a segment can depend on the other segments of its batch. The test found other words in
  1% of the segments.
- The tests of this record ran on one computer with an NVIDIA GPU. AMD GPUs, Intel discrete GPUs and
  small cards need a test.
- The release does not check Vulkan, because the runner has no GPU. The built application must
  confirm: a recognition on the GPU, a recognition on the CPU, the place of the subtitle window
  above the main window and behind other applications, and the model in a folder with a name that is
  not ASCII.
