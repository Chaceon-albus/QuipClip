# 016. Run one export at a time, and report it through one event

- Status: Accepted
- Date: 2026-09-06
- Deciders: capric98
- Amended by: ADR 036, ADR 041, ADR 043, ADR 048, ADR 049, ADR 050, ADR 051, ADR 055, ADR 061,
  ADR 096, ADR 098, ADR 100

## Context

ADR 004 gives the semantic steps of an export. ADR 014 selects the command shape. The Rust modules
that perform those steps are complete and tested: `plan`, `graph`, `arguments`, `output`,
`process`, `progress`, `registry` and `fsinspect`. No production code calls any of them. There is
no export command, `lib.rs` registers none, and the Export item in the File menu is disabled.

Three rules that an export must obey are in the code today, and no decision record holds them.

**The single-flight rule.** `ExportRegistry` permits one export at a time. Its module doc reasons
from ADR 006. Two exports that run at the same time compete for the same encoder hardware. ADR
006 already records that false-negative problem for the smoke tests.

**The cancellation rule.** ADR 015 states the gap directly:

> `PendingOutput::commit` requires its caller to test `ExportSlot::is_canceled` before the rename.
> No decision record holds that rule, and `ffmpeg/export/output.rs` holds it.

**The publication wait.** ADR 015 sized its retry budget at 511 milliseconds for a settings file
and a cache file. It defers the export:

> This decision does not size the wait for the export publication. [...] The decision that gives
> `PendingOutput::commit` a production caller must size that wait, and must specify the report that
> the user sees while the wait continues.

This decision adds that caller, so it closes all three gaps.

One more constraint comes from the interface. `src/features/export/types.ts` is committed. Its
tests pin 26 error codes in a fixed order, and they pin the event union. The command must produce
exactly those codes and those payloads.

(Changed on 2026-10-28.) ADR 055 adds four codes: `tooManySources`, `piecesOutOfOrder`,
`workDirectoryUnavailable` and `graphFileUnsupported`. Each one goes to the end of that order when
the unit that uses it lands. Preparation also
runs the option probe of ADR 055. It is the only `ffmpeg` process before the export that reads
no source. (Changed on 2026-12-23: ADR 098 adds the code `audioFormatChangeUnsupported`, and one
more such process. Changed on 2026-12-26: ADR 102 adds the code `pictureFormatChangeUnsupported`,
and two more such processes.)

## Decision

### One export at a time

The command claims the slot with `ExportRegistry::begin`. `None` means an export is already
running, and the command rejects with `exportAlreadyRunning`.

This is a refusal, not a replacement. ADR 006 lets a second capability probe supersede the first,
because a probe only reads. An export writes a file the user named, so a second export must not
start and quietly take the first one's place.

(Changed on 2026-10-27.) A second export is no longer refused. It waits in the queue of the
registry, and the registry starts it when the exports before it have released the slot (ADR
049). One export still runs at a time, and a second export still never replaces the first. The
code `exportAlreadyRunning` no longer exists. The command refuses a second export only after the
exit began, with `exportQueueClosed`.

The command claims the slot before it answers the interface, and then moves the slot to the worker
thread. `ExportSlot` owns an `Arc<ExportRegistry>` for that reason: Tauri lends managed state for
the length of the command, and the run outlives the command. (Changed on 2026-10-27: the command
hands the run to the registry. The registry gives the run its slot when the run starts, at once
or from the queue, and the run moves the slot to its export thread.)

### The cancel is tested twice

Once before `ffmpeg` starts, and once after the process exits and before the rename.

The second test is the one that matters. Without it, a cancel that arrives during the last seconds
of an encode still renames the output over the file the user chose. The interface then reports a
cancelled export while that file stays on disk.

A cancel that arrives after that second test still publishes. The window is small, and this
decision accepts it. A cancel cannot un-rename a file. A rename that stops half way is worse
than a publication the user did not want.

### The publication waits for 30 seconds

`EXPORT_PUBLISH_BUDGET` is 30 seconds. `fsutil::replace_file` keeps its 511-millisecond budget for
every other caller.

The reason is the cost, not the probability. The encode already cost minutes. `PendingOutput`
arms a cleanup guard that deletes the temporary file on an early return, so a rename that gives up
destroys the finished encode. Waiting seconds is better than that. A virus scanner that reads back
a file of several gigabytes holds it for seconds, which 511 milliseconds does not cover.

The waits double from one millisecond, and each single wait stops at one second.

Doubling with no cap abandons most of a long budget. A 30-second budget would take fourteen waits
that total 16.4 seconds. It would then stop, because the fifteenth wait of 16.4 seconds does not
fit in the 13.6 seconds that are left. It would report a failure after 16.4 seconds when it was
given 30. Uncapped doubling also looks at the destination more and more slowly toward the
end. A destination that becomes free early then stays unpublished for as long as 8.2 seconds. The
cap spends the budget the caller asked for, and it keeps the rate steady. The cost is more
attempts, and an attempt is cheap next to the sleeping.

The budget is a limit and not an unbounded wait. A different application that holds the
destination open, such as a media player, can hold it for as long as the user leaves it open. Only
the user can clear that condition, so QuipClip reports it instead of waiting for it.

### The interface hears about the wait

The event union gains a `publishing` variant. The command emits it after the process exits and
before the rename.

**Nothing is processed in that phase.** The encode is complete, the frame count is verified, and
the cancel flag is tested. Only the rename remains.

The name is therefore not `postProcessing` and not `finalizing`. `-movflags +faststart` is a real
post-write pass. `arguments.rs` sets that flag for the MP4 and the MOV containers, and not for
Matroska. Where it is set, it runs earlier, inside `ffmpeg`, before the process exits. A name
shared between the two phases would tell a reader that the bytes are still changing when they are
not. `publishing` also matches the words `output.rs` and ADR 015 already use.

The interface does not show that word. It shows "Finishing…". ADR 011 puts a stable code on the
wire and the sentence in the catalogs, and this follows that split.

### The encoder test reports only a known failure

The command reports `encoderUnavailable` only when the capability cache of ADR 006 positively
records that this encoder failed its smoke test.

A cache miss does not block an export. The cache is a cache, and a user who has never run a probe
must still be able to export. `ffmpeg` reports a bad encoder at the first frame, and the command
maps that to `ffmpegProcessFailed` with the diagnostic text.

**The first implementation does not make this test.** It reads no capability cache, and
`encoderUnavailable` stays a code that no code path produces. The test needs the version string,
which needs one more `ffmpeg` process, and that is a separate unit. Until it lands, every bad
encoder arrives as `ffmpegProcessFailed` with the text from `ffmpeg`. The export is correct
without the test, and the test only moves the report earlier and names the encoder.

### One event, one name

All four progress reports, and the new fifth, cross on the event `export:progress`. The payload is
a tagged union, and every variant carries the `runId` that the command returned.

This mirrors ADR 006. One event name gives the interface one subscription, one validator and one
order of arrival.

(Changed on 2026-10-28.) Every variant also carries `seq`, the number that the export journal
gives each event in the order in which the events go out. A page that loaded again ignores each
event that the snapshot of the journal already holds (ADR 051).

### The frame count decides success, not the exit status

ADR 014 requires the comparison. This decision records why the command cannot skip it.

`PendingOutput::reserve` creates the temporary file before `ffmpeg` starts. ADR 014 therefore
requires `-y`. Without it, `ffmpeg` refuses the existing file, prints an error, and **exits with
status zero**. A command that trusted the exit status would rename an empty file over the video of
the user. The frame count is the only signal that separates the two outcomes.

(Changed on 2026-12-24.) The count of the frames that the graph gave to the encoder must be equal to the
planned count. Before, a larger count passed. Then the sound of the later segments was in front of its video,
and nothing reported it (ADR 100).

(Changed on 2026-10-02.) An export without video writes no frames. For such a plan, the check of
the output file of ADR 036 decides success: a progress block must exist, FFprobe must find one
audio stream and no video stream, and the duration must match. That check also catches the
empty file of a missing `-y`, because FFprobe cannot read an empty file. It runs before the
second cancel check and before `publishing`, so a failed check publishes nothing.

(Added on 2026-10-03.) An export with video and audio runs two processes (ADR 043). It succeeds
only when both exit successfully, and the frame count of the encoder decides success as before. A
failure of either process fails the export with `ffmpegProcessFailed`, and the other process is
killed at once.

(Added on 2026-10-23.) An export with video that copies its audio (ADR 048) passes the frame
count, and then reads its file back. The file must hold one video stream and one audio stream.
A wrong stream set fails the export with `outputStreamsMismatch`, and a probe that fails is
reported as for an export without video (ADR 036). A failed check publishes nothing.

### A cancel during preparation names the slot, not the run

`start_export` answers with the `runId` only after preparation, and preparation includes a
re-probe bounded at `PROBE_TIMEOUT`, which is 30 seconds. For that whole window the interface
held no identifier, and `cancel_export` matches on identifier equality, so the user could not
stop a run that was already holding the single export slot. The cancel flag itself was never
the problem: `prepare_export_with` has read it between its steps since it gained the parameter.
Only the ability to ask was missing.

`cancel_active_export` asks by slot. `ExportRegistry::cancel_active` sets the flag on whichever
run holds the slot and reports which one it was. The interface calls it only while it is in the
preparing phase with no identifier of its own, from the Cancel button and from a dismissal.

This is safe because the registry holds one run. The interface reaches that path only while its
own start is in flight and has produced no identifier, so the run holding the slot in that
window is the one it started. A request that arrives after preparation finished changes nothing
that matters, because the worker reads the flag again before `ffmpeg` starts and again before
the rename, which is the rule above.

`cancel_active` is the one method on the registry that names a run without being given its
identifier, so it carries no protection against a stale request. The interface supplies that
protection instead, by asking only in the one phase where the answer cannot be another run.

**The release is not immediate.** The flag is tested between the steps of preparation and never
inside one, and a test cannot shorten a step that has already started. So the slot frees at the
next test, which can be as late as the end of the current step: up to `PROBE_TIMEOUT` for the
re-probe, and unbounded while executable discovery walks a `PATH` entry on a share that stopped
answering. A retry inside that window is still refused with `exportAlreadyRunning`. This
decision accepts that. Bounding discovery is separate work. (Changed on 2026-10-27: a retry
inside that window waits in the queue behind the run, ADR 049.)

(Changed on 2026-10-02.) An export that writes audio can run up to two more reads of FFprobe after
the re-probe (ADR 014 measurements 24 and 25). Each read has `PROBE_TIMEOUT` and polls the flag
while it runs, so a cancel stops it at once. Preparation can therefore last up to three times
`PROBE_TIMEOUT` when no cancel arrives.

(Changed on 2026-10-27.) The re-probe now stops on the cancel flag too. Preparation runs on a
helper thread, and the export thread ends it after 180 seconds with `preparationTimedOut`, or
about 2 seconds after a Stop, also when a call to the file system is blocked (ADR 050).
Discovery is bounded by that limit. (Changed on 2026-12-23: the 180 seconds do not count the read of
the audio gaps, which has a limit of its own, ADR 096.)

**Dismissing the dialog during preparation now cancels.** That phase stays dismissable, and the
reason has inverted. It was dismissable because a cancel was impossible and refusing the
dismissal would have given the interface a state it could enter and not leave; the cost was an
orphaned run that kept encoding, held the slot, and refused the next export. The dismissal now
asks the run to stop first, so leaving is an escape rather than the orphan.

(Changed on 2026-10-02.) The export registry also counts the exports that began, so the test of a preset (ADR 041) can tell that an export started and ended while it ran, and then does not store its result.

(Changed on 2026-10-27.) `start_export` answers with the run id at once, before the run
prepares. Preparation runs on the export thread, which then runs the export. The export queue
of ADR 049 starts a run long after its command answered, so a failure of preparation cannot
reach the interface as a rejection.

- A failure of preparation is a `failed` event on the run, as every later failure is. So is an
  export thread that the operating system refused. The command rejects only an invalid preset,
  a missing application data directory, and a request after the exit began (ADR 049).
- The interface holds the run id for the whole run, so `cancel_export` names the run during
  preparation too. `cancel_active_export` and `ExportRegistry::cancel_active` are removed. A
  Stop that comes before the answer waits for it, and then names the run.
- A dismissal hides the dialog and does not cancel (ADR 025).
- The thread reports a failure of preparation before it releases the slot. A free slot
  therefore still means that the guards of the run have finished (ADR 017).

(Changed on 2026-11-22.) ADR 061 adds one refusal of the command. A request whose adjusted gain
is outside the range of the gain of a preset, or that also asks for a copy of the audio, is
refused at once with `invalidAudioGain`. The command checks it after the preset, before it records
or submits the run.

## Consequences

- The four steps of the product work end to end: import, preview, mark and export.
- A second export is refused while one runs. The interface must show that state rather than let
  the user press the button twice. (Changed on 2026-10-27: a second export waits in a queue, ADR
  049.)
- A cancel during the last seconds of the publication still writes the file. The interface must
  not promise that a cancel always prevents an output.
- An export waits up to 30 seconds before it reports a failed publication. A user whose media
  player holds the destination open sees a failure after that wait, not at once.
- The export is the first caller of `fsutil::replace_file_within`. Every other caller keeps the
  511-millisecond budget of ADR 015, so this decision changes no existing write path.
- The command is the first user of Tauri managed state in this repository.
- A machine with no capability cache exports with no encoder test. A broken hardware encoder then
  fails at the first frame, and the report names the `ffmpeg` diagnostic instead of the encoder.
- The export worker runs on a dedicated thread. A blocking pool sized for short work is wrong for
  a process that can run for minutes.
- ADR 014 requires the interface to refuse more than 100 segments before the user marks them. This
  decision does not add that warning. `build_plan` still reports `tooManySegments`, so the failure
  is reported late, and the timeline work that reports it early is separate.
