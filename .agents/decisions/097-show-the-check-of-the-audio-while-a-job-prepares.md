# 097. Show the check of the audio while a job prepares

- Status: Accepted
- Date: 2026-12-23
- Deciders: capric98
- Amends: ADR 025, ADR 036, ADR 050, ADR 051, ADR 061, ADR 085, ADR 096
- Amended by: ADR 112

## Context

Before the plan, QuipClip reads the audio of the pieces of a job to find its gaps (ADR 014 measurement 28).
An export, a measurement of the loudness and a recognition do this. ADR 096 gave the read time for the whole
file. For a recording of 3 hours with 8.4 GB, the read took 20 s to 231 s (ADR 096 measurement 8). A slow
network needs more: the limit of the read is about 14 minutes for that file.

The interface shows nothing of this. The export window and the status bar show "Preparing export…" with an
indeterminate bar. The Gain row shows "Measuring the audio…" with no percent, and the recognition dialog shows
"Starting the recognition…". The user cannot tell a slow read from a job that hangs.

## Measurements

FFmpeg 9.1 on macOS (Apple M6), with the recording of 3 hours of ADR 096 on an external disk. The file was in
FLV and in MP4, and ffprobe read the audio of the whole file.

1. **The time of the last frame moves evenly.** ffprobe writes a line for each frame while it reads. The read
   of the FLV took 19.3 s. The last line was at 25 %, 50 % and 75 % of the audio after 5.1 s, 10.1 s and 15.4
   s. The read of the MP4 took 16.0 s, with 4.1 s, 8.1 s and 11.8 s. No two lines were more than 0.11 s apart.
2. **A gap of the audio.** ffprobe writes nothing while it reads through a gap of the audio (ADR 096
   measurement 8). It read these files at about 430 MB/s and 525 MB/s. At 6 Mbit/s, a gap of 600 s has 450 MB.

## Decision

This record calls the read of the audio gaps the **check of the audio**, because the interface does.

### What the progress counts

- The unit is the time of the audio. Each source has the ranges of its read (ADR 096, ADR 098). The ranges of
  one source that overlap or touch join and count once. A range with no start counts from the start of the
  container. The length of each joined range, and its done part, count in whole microseconds, rounded down.
- The **total** is the sum of these ranges over all sources whose audio the job reads. QuipClip calculates it
  before the first read, because the preparation probes all sources first. It does not change after that.
- The **done part** of a read is the part of its ranges in front of the end of the last frame that it read.
  One source can need several runs of ffprobe, as for the slices of an FLV source (ADR 046). Each run then
  counts for its own ranges, and the parts add up.
- When a run of ffprobe ends, all of its ranges are done. That is also so when the run failed or took too long,
  and when the audio ends before the ranges end. When the read of a source ends, all ranges of the source are
  done, also those of a run that did not start.
- While a read runs, the done part stays below the total, also when the last frame that it read ends behind
  the last range. ffprobe can then still read the file up to the next packet of the audio. So the done part is
  equal to the total only when the last read ended.
- The done part never gets smaller, also when the timestamps go back.

### How the value gets to the page

- The thread that reads the lines of ffprobe only stores the done part. The thread that watches the
  preparation (ADR 050) looks at it every 50 ms, and sends it. So a slow page never holds the read, and the
  read needs no clock.
- The first message goes out at the first look after the reads of the audio gaps took 1 second together. So a
  short preparation shows what it shows today.
- After that, a message goes out only when the value changed, and at least 250 ms after the message before it.
- When the preparation succeeds after a first message, the last message has the done part equal to the total.
  When no message had this value yet, one goes out at once. It does not wait for the 250 ms.
- When the read of one source fails or takes too long, the preparation goes on without its gaps (ADR 096), and
  so do the messages. After a Stop, and after a failure or a timeout that ends the preparation, no more
  messages go out. The end of the job is the next message. The thread looks for a Stop in front of each
  message. So a message that is on its way when the Stop comes can still arrive.
- When the total is zero, no message goes out.
- Export Frame (ADR 069) and `export_piece_starts` (ADR 091) do not read the gaps. They send nothing.

The messages are:

| Job                          | Message                                                             |
| ---------------------------- | ------------------------------------------------------------------- |
| Export                       | `preparationProgress` with `runId`, `readUs` and `totalUs`          |
| Measurement of the loudness  | `{ type: "preparing", readUs, totalUs }`                            |
| Recognition of speech        | `{ type: "preparing", doneSeconds, totalSeconds }`                  |

- The message of the export is an event of `export:progress`. It comes between `preparing` and `started`. The
  journal gives it a number, as it does for each event (ADR 051). The snapshot of the journal does not hold
  the value. A page that loaded again shows the preparation without a percent until the next event, as it
  shows a run without the speed.
- The other two messages come before the first `progress` message of the job. Their parsers accept exactly this
  shape. The parser of the export checks only the fields that it reads, as for its other events. In each
  message, the total is more than 0, and the done part is not more than the total.

### What the interface shows

The interface shows the check while the done part is less than the total. The percent is a whole number,
rounded down. The bar shows the same number.

| Place                        | Text                                                                | Bar         |
| ---------------------------- | ------------------------------------------------------------------- | ----------- |
| Export window                | "Checking the audio…", and the percent at its usual place           | Determinate |
| Status bar                   | "Checking the audio {{percent}}"                                    | Determinate |
| Gain row of the export setup | "Checking the audio ({{percent}}). You can export when the measurement ends." | None |
| Recognition dialog           | "Checking the audio ({{percent}})…"                                 | Determinate |

- Before the first message, and when the done part is equal to the total, each place shows what it shows
  today. So the recognition dialog shows "Starting the recognition…" while the engine starts.
- The bar of the export thus fills once for the check, and once more for an encode that has a frame count. The
  text tells the two apart. The dialog shows the reported values. The smoothing of ADR 025 stays with the
  encode.
- The Dock and the task bar stay indeterminate while an export prepares (ADR 025). They have no text, so a bar
  that fills twice would look like an export that starts again.
- After a Stop, the export window shows "Stopping…" in place of the text, and the percent and the bar stay, as
  in the encode. The status bar, the Gain row and the recognition dialog do not change what they show after a
  Stop or a Cancel.
- After a Stop request that failed, the status bar keeps the line "Stop failed · export continues" (ADR 025). A
  message of the check changes only the value. It does not clear that failure.

## Rejected alternatives

- **One percent for the complete preparation.** The time of the other steps is not known before they end. Most
  of them are short.
- **One bar for the check and the encode.** The ratio of their times depends on the disk, the codec and the
  preset. The bar would jump or slow down where the encode starts.
- **The bytes that ffprobe read.** ffprobe does not report them, and the position of its file is not visible to
  QuipClip on each system.
- **An estimate of the time that is left.** Two sources of one export can be on different disks. The percent is
  enough to show that the read moves.
- **The value in the snapshot of the journal.** A page that loaded again would show the percent at once, and not
  at the next change of the value. That costs two more fields in each run, for a rare case.

## Consequences

- A long check shows that it moves, in each of the three jobs, and a Stop works as before.
- The value stands still while ffprobe reads through a long gap of the audio (measurement 2). It also stands
  still at the start of a range that ffprobe can only reach by a read of the file from its start. That is an FLV
  source that keeps the input seek (ADR 046).
- The percent counts the time of the audio, not the bytes. When the sources have different bitrates or are on
  different disks, the value moves faster in one source than in another.
- The other steps of the preparation show no progress. Two of them can also take long on a slow share. One is
  the search for the slices of an FLV source (ADR 046). The other one is the scan of its configurations (ADR
  098). Both run before the first read.
