# 077. Write a trace of the frame step cue to a file

- Status: Accepted
- Date: 2026-11-28
- Deciders: capric98
- Amends: ADR 064

## Context

A frame step plays a short burst of the source audio (ADR 019). For a source that plays through
a `MediaSource`, and for a native source on macOS, the PCM cue plays it (ADR 046, ADR 062). That
cue can turn itself off after a failure (ADR 064), and it can miss the PCM of a target.

A user reported a silent cue on an FLV twice, on 2026-11-24 and on 2026-11-28. In both cases
the cause of the silence was not found:

- The backend puts the end of the stderr of FFmpeg in the end message of a PCM process. The page
  reads only the status of that message.
- A release build has no console for the page.
- macOS quarantines the unified log of the application when the volume of its log is too high.
  WebKit writes several lines for each request of the preview, so the quarantine came after
  about 30 minutes of work in both sessions. The silence came after the quarantine.

## Decision

The backend writes a trace of the cue to a file.

### The file

- The file is `cue-trace.jsonl` in the log directory of the application, which Tauri gives as
  `app_log_dir`. On macOS that is `~/Library/Logs/io.github.capric98.quipclip/`. On Windows it is
  the folder `logs` in the folder of the application in the local application data.
- Each line is one JSON object: `t`, the UTC time with milliseconds at which the backend wrote
  the line, `src`, `page` or `backend`, `event`, the name of the event, and the fields of the
  event.
- A page event also holds `seq`, a number that the page raises with each event. The backend
  writes each event when it arrives, and two events that the page sends together can arrive in
  either order. `seq` gives the order in which the page sent them.
- When a line would make the file larger than 256 KiB, the file becomes `cue-trace.1.jsonl`, and
  a new file starts. An older `cue-trace.1.jsonl` goes. So the trace holds at most about 512 KiB.
- The backend writes one line at a time. A write that fails writes nothing and reports nothing.
  The trace never stops its caller and never changes the preview.
- With no log directory, the trace writes nothing.

### The page side

The command `record_cue_trace` takes one event of the page. Only the main window can call it.
The backend writes nothing for an event that is not a JSON object with a string `event`, or
that is larger than 2048 bytes. The page sends each event and does not wait for the reply.

The page reports these events:

- `cueStart` and `cueStop`: an owner installs or removes a PCM cue. `cueStart` names the kind of
  the source (`flv`, `mpegTs`, `matroska` or `native`), the file name of the source with no
  directory, and the index of the audio stream.
- `off`: the cue turns itself off. The fields give the reason (`laneFailed`, `laneRefused`,
  `laneNoStart`, `outputFailed` or `sourceChanged`), whether the turn-off is for good, and the
  detail when there is one.
- `on`: the cue is on again after `FAILURE_OFF_SECONDS`. The field gives the number of PCM
  segments that the cue holds.
- `laneOpen` and `laneEnd`: a PCM window of the audio lane opens or ends. `laneOpen` gives the
  window and the source time that the cue asked for. `laneEnd` gives the window, the status, the
  detail, and the seconds of PCM that the cue holds for that window. The page gets no end of a
  window that the cue closed, so only the `pcmEnd` of the backend records that end.
- `flvPcmEnd`: the PCM of an FLV video window ends. The fields give the window, the status, the
  detail, and the range of the PCM that the cue holds for that window.
- `miss`: a request of a burst found no PCM until its wait ended, or arrived while the cue was
  off. The fields give the source time of the target, whether the cue was off, the number of
  segments that the cue holds, and the start and the end of the segment nearest to the target.
  The cue writes at most one such event in 2 seconds. The next event gives the number of misses
  that the cue did not write.
- `context`: the state of the `AudioContext` of the cue, when the cue creates it and at each
  change.
- `visibility`: the page becomes hidden or visible.

### The backend side

The backend writes `pcmEnd` when a PCM process of the preview ends: the PCM process of an FLV
video window, a PCM process of an FLV window that did not start, and a PCM window of the audio
lane. The fields give the lane, the id of the window, the status, and the last 300 characters of
the detail. The backend writes it also for a window whose session the page closed.

## Consequences

- After a silent cue, the trace shows whether the cue turned off and why, which PCM it held, and
  whether a request found no PCM. The user can send the file.
- The trace stays on the computer. It holds the file name of a source, times in the source, and
  the end of the stderr of FFmpeg. That stderr can name the path of the file.
- The trace writes a few lines for each window and for each failure. A normal session writes
  far less than 256 KiB.
- The application shows no part of the trace. The user finds the file in the log directory.
- The `window` of a page event is the number of the window in the page. The `window` of a backend
  event is the id of the window in the backend. The two numbers differ, so a reader matches a
  page line and a backend line by their times.
- On Windows, a program that holds `cue-trace.jsonl` open can stop the rotation. The trace then
  writes nothing more, and the size of the file stays within the limit.
- This record changes no rule of the cue. ADR 064 gets one more consequence: each turn-off now
  leaves a line in the trace.
