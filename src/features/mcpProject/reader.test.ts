import { describe, expect, it } from "vitest";
import { getSourceRevisionKey } from "@/features/media/sourceIdentity";
import { MAX_CUE_TEXT_CHARACTERS } from "@/features/speech/subtitles/text";
import type { WaveformHandlers } from "@/features/waveform/client";
import { createWaveformController } from "@/features/waveform/controller";
import { NO_WAVEFORM_FLAGS } from "@/features/waveform/types";
import {
  at,
  createFixture,
  ENGLISH,
  JAPANESE,
  mediaFile,
  segment,
  START,
} from "./testSupport";
import { MCP_MAX_CUE_TEXT } from "./types";

/** One file on two clips. The first segment of the export crosses the junction. */
const twoClipsOfOneFile = () =>
  createFixture({
    files: { "source-a": mediaFile("Secret.mp4") },
    clips: [
      ["c1", "source-a"],
      ["c2", "source-a"],
    ],
    segments: [
      segment("late", ["c1", 810_000], ["c2", 45_000]),
      segment("early", ["c1", 90_000], ["c1", 180_000]),
    ],
  });

describe("get_project", () => {
  it("gives the segments in the export order with the clip of each end", () => {
    const project = twoClipsOfOneFile().project();

    expect(project.kind).toBe("video");
    expect(project.segments).toEqual({
      total: 2,
      items: [
        {
          id: "late",
          index: 0,
          name: null,
          start: { clipId: "c1", pts: at(810_000) },
          end: { clipId: "c2", pts: at(45_000) },
          durationMs: 1500,
          selected: false,
        },
        {
          id: "early",
          index: 1,
          name: null,
          start: { clipId: "c1", pts: at(90_000) },
          end: { clipId: "c1", pts: at(180_000) },
          durationMs: 1000,
          selected: false,
        },
      ],
    });
    expect(project.programDurationMs).toBe(2500);
    expect(project.sequenceDurationMs).toBe(20_000);
  });

  it("lists a file one time when two clips have it", () => {
    const project = twoClipsOfOneFile().project();

    expect(project.media.total).toBe(1);
    const mediaId = project.media.items[0].id;
    expect(project.clips.items).toMatchObject([
      { id: "c1", mediaId, startPts: at(0), endPts: at(900_000), sequenceStartMs: 0 },
      {
        id: "c2",
        mediaId,
        startPts: at(0),
        sequenceStartMs: 10_000,
        durationMs: 10_000,
      },
    ]);
  });

  it("gives exact times and says when the frame rate is variable", () => {
    const [media] = twoClipsOfOneFile().project().media.items;

    // The start is too large for a number, so a rounding would show here.
    expect(media.startPts).toBe(START.toString());
    expect(media.timeBase).toEqual({ n: 1, d: 90_000 });
    expect(media.video).toMatchObject({
      averageFrameRate: { n: 28_731, d: 1000 },
      realFrameRate: { n: 30, d: 1 },
      variableFrameRate: true,
    });
    expect(media.audioStreams).toEqual({ total: 2, items: [ENGLISH, JAPANESE] });
  });

  it("describes an audio file with no video fields", () => {
    const rate = { n: 100, d: 1 };
    const { project } = createFixture({
      files: {
        "source-a": mediaFile("Talk.wav", {
          audioOnly: true,
          videoCodec: "",
          width: 0,
          height: 0,
          videoTimeBase: { n: 1, d: 48_000 },
          videoEndPts: at(96_000),
          avgFrameRate: rate,
          rFrameRate: rate,
        }),
      },
      clips: [["c1", "source-a"]],
      segments: [segment("s", ["c1", 0], ["c1", 48_000])],
    });

    expect(project()).toMatchObject({
      kind: "audio",
      sequenceDurationMs: 2000,
      programDurationMs: 1000,
      media: {
        items: [
          { kind: "audio", video: null, effectiveAudio: { index: ENGLISH.index } },
        ],
      },
    });
  });

  it("gives an empty project", () => {
    expect(createFixture({ files: {}, clips: [] }).project()).toMatchObject({
      kind: null,
      nextOffset: null,
      clips: { total: 0 },
      media: { total: 0 },
      segments: { total: 0 },
      pendingIn: null,
      playback: { isPlaying: false, position: null },
    });
  });

  it("gives all segments over its pages, with the place of each one", () => {
    const { project } = createFixture({
      files: { "source-a": mediaFile("a.mp4") },
      clips: [["c1", "source-a"]],
      segments: Array.from({ length: 120 }, (_, index) =>
        segment(`s${index}`, ["c1", index * 900], ["c1", index * 900 + 900]),
      ),
    });

    const first = project({ limit: 1000 });
    expect(first.segments.items).toHaveLength(50);
    expect(first.nextOffset).toBe(50);
    const { projectId, revision } = first;
    const last = project({ projectId, revision, offset: 100 });
    expect(last.nextOffset).toBeNull();
    expect(last.segments.total).toBe(120);
    expect(last.segments.items.map(({ id, index }) => [id, index])).toEqual(
      Array.from({ length: 20 }, (_, index) => [`s${index + 100}`, index + 100]),
    );
    expect(last.clips).toEqual({ total: 1, items: [] });
    expect(last.programDurationMs).toBe(1200);
  });

  it("has no path, no file name and no source ID", () => {
    const fixture = twoClipsOfOneFile();
    fixture.keepSubtitles("source-a", ["hello"]);
    const text = JSON.stringify([fixture.project(), fixture.transcript("c1")]);

    expect(text).not.toMatch(/Users|Private|Secret|source-a/);
  });

  it("leaves out a file whose last clip left", () => {
    const { project, stores } = createFixture({
      files: { "source-a": mediaFile("a.mp4"), "source-b": mediaFile("b.mp4") },
      clips: [
        ["c1", "source-a"],
        ["c2", "source-b"],
      ],
      segments: [segment("s", ["c2", 0], ["c2", 900])],
    });
    const [, second] = project().media.items;
    stores.timeline.getState().removeClip(1);

    expect(project()).toMatchObject({ media: { total: 1 }, segments: { total: 0 } });
    expect(project().media.items[0].id).not.toBe(second.id);
    stores.timeline.getState().undo();
    expect(project().media.items[1].id).toBe(second.id);
  });

  it("gives the selection and the pending In", () => {
    const { project, stores } = twoClipsOfOneFile();
    stores.timeline.getState().selectSegment("early");
    const selected = project();
    expect(selected.selection).toEqual({ selectedCount: 1, currentSegmentId: "early" });
    expect(selected.segments.items.map((item) => item.selected)).toEqual([false, true]);

    stores.timeline.getState().finishSegment(null);
    stores.timeline.getState().markIn(at(9000));
    expect(project()).toMatchObject({
      selection: { selectedCount: 0, currentSegmentId: null },
      pendingIn: { clipId: "c1", pts: at(9000) },
    });
  });

  it("gives a position only for a confirmed frame of the attached clip", () => {
    const { project, stores } = twoClipsOfOneFile();
    const { playback, timeline } = stores;
    timeline.getState().setAttachedClip("c2");
    playback.setState({
      isAttached: true,
      isReady: true,
      isPlaying: true,
      calibrationStatus: "ready",
      attachedSourceRevisionKey: getSourceRevisionKey(mediaFile("Secret.mp4")),
      presentedFrame: { mediaTime: 1, inferredSourcePts: at(90_000) },
    });
    expect(project().playback).toEqual({
      isPlaying: true,
      position: { clipId: "c2", pts: at(90_000) },
    });

    playback.setState({ seekTargetSeconds: 3 });
    expect(project().playback.position).toBeNull();
    // The element still shows the file of the clip before.
    playback.setState({ seekTargetSeconds: null, attachedSourceRevisionKey: "other" });
    expect(project().playback.position).toBeNull();
  });

  it("gives no position for the last frame of an element that is not ready", () => {
    const { project, stores } = twoClipsOfOneFile();
    const { playback } = stores;
    playback.setState({
      isAttached: true,
      isReady: true,
      calibrationStatus: "ready",
      attachedSourceRevisionKey: getSourceRevisionKey(mediaFile("Secret.mp4")),
      presentedFrame: { mediaTime: 1, inferredSourcePts: at(90_000) },
    });
    const position = { clipId: "c1", pts: at(90_000) };
    expect(project().playback.position).toEqual(position);

    // `syncUnready` leaves the frame and the calibration in the store.
    playback.setState({ isReady: false });
    expect(project().playback.position).toBeNull();
    playback.setState({ isReady: true });
    expect(project().playback.position).toEqual(position);
    playback.setState({ isAttached: false });
    expect(project().playback.position).toBeNull();
  });

  it("gives a clip the length between its rounded ends, as its segment has", () => {
    // Two clips of 1/30 s. The ends are at 33.3 ms and 66.7 ms, so the second length is 34 ms.
    const project = createFixture({
      files: { "source-a": mediaFile("a.mp4", { videoEndPts: at(3000) }) },
      clips: [
        ["c1", "source-a"],
        ["c2", "source-a"],
      ],
      segments: [
        segment("one", ["c1", 0], ["c1", 3000]),
        segment("two", ["c2", 0], ["c2", 3000]),
      ],
    }).project();

    expect(project.clips.items).toMatchObject([
      { sequenceStartMs: 0, durationMs: 33 },
      { sequenceStartMs: 33, durationMs: 34 },
    ]);
    expect(project.segments.items).toMatchObject([
      { durationMs: 33 },
      { durationMs: 34 },
    ]);
    expect(project.sequenceDurationMs).toBe(67);
    expect(project.programDurationMs).toBe(67);
  });
});

describe("the revision", () => {
  it("goes up with an edit, its Undo and its Redo, with no read between them", () => {
    const { reader, stores } = twoClipsOfOneFile();
    const before = reader.current();
    const { renameSegment, undo, redo } = stores.timeline.getState();

    renameSegment("early", "Intro");
    undo();
    // The Undo gave the first objects back. Only the subscription knows of the two changes.
    expect(reader.current()).toEqual({ ...before, revision: before.revision + 2 });
    redo();
    expect(reader.current().revision).toBe(before.revision + 3);
    expect(reader.isCurrent(before)).toBe(false);
  });

  it("goes up with an edit of a subtitle and its Undo", () => {
    const { reader, stores, keepSubtitles } = twoClipsOfOneFile();
    const result = keepSubtitles("source-a", ["one"]);
    const { revision } = reader.current();
    stores.results.getState().edit(result, { ...result, cues: [] });
    expect(reader.current().revision).toBe(revision + 1);
    stores.timeline.getState().undo();
    expect(reader.current().revision).toBe(revision + 2);
  });

  it("stays for the playback, the selection and a length that changes nothing", () => {
    const { reader, stores } = twoClipsOfOneFile();
    const before = reader.current();
    stores.playback.setState({ isPlaying: true, approximateBrowserTimeSeconds: 4 });
    stores.timeline.getState().setAttachedClip("c2");
    stores.timeline.getState().setBrowserDuration("source-a", 10.02);
    stores.timeline.getState().selectSegment("early");
    stores.waveforms.getState().begin("source-a");
    expect(reader.isCurrent(before)).toBe(true);
  });

  it("belongs to a new project after a clear and after an open", () => {
    const { reader, stores, project } = twoClipsOfOneFile();
    const first = reader.current();
    stores.timeline.getState().clearTimeline();
    const cleared = reader.current();
    expect(cleared.projectId).not.toBe(first.projectId);
    expect(cleared.revision).toBeGreaterThan(first.revision);

    stores.timeline.getState().undo();
    stores.project
      .getState()
      .completeRestore({ proposedPath: "/Users/someone/a.qcproj" });
    expect(reader.current().projectId).not.toBe(cleared.projectId);
    expect(JSON.stringify(project())).not.toContain("qcproj");
  });

  it("keeps its project only through the commit of an open by a client", () => {
    const { reader, stores } = twoClipsOfOneFile();
    const first = reader.current();
    const seen: string[] = [];
    const open = () => {
      stores.timeline.getState().clearTimeline();
      // A read between two changes of the commit.
      seen.push(reader.current().projectId);
      stores.project.getState().completeRestore({ proposedPath: null });
    };
    expect(reader.keepProject({ ...first, revision: 9 }, open)).toBe(false);
    expect(reader.current()).toEqual(first);

    expect(reader.keepProject(first, open)).toBe(true);
    const opened = reader.current();
    expect(seen).toEqual([first.projectId]);
    expect(opened.projectId).toBe(first.projectId);
    expect(opened.revision).toBeGreaterThan(first.revision);

    stores.project.getState().completeRestore({ proposedPath: null });
    expect(reader.current().projectId).not.toBe(first.projectId);
  });

  it("does not keep a project after a commit that fails", () => {
    const { reader, stores } = twoClipsOfOneFile();
    const first = reader.current();
    expect(() =>
      reader.keepProject(first, () => {
        throw new Error("failed");
      }),
    ).toThrow("failed");
    expect(reader.current()).toEqual(first);
    stores.timeline.getState().clearTimeline();
    expect(reader.current().projectId).not.toBe(first.projectId);
  });

  it("refuses each tool with another project or an old revision", () => {
    const { reader, stores } = twoClipsOfOneFile();
    const old = reader.current();
    stores.timeline.getState().renameSegment("early", "Intro");
    const now = reader.current();
    const stale = { ok: false, error: "staleProject" };
    for (const version of [old, { ...now, projectId: "another" }]) {
      const clip = { ...version, clipId: "c1" };
      expect(reader.read({ tool: "get_project", ...version })).toEqual(stale);
      expect(reader.read({ tool: "read_transcript", ...clip })).toEqual(stale);
      expect(
        reader.read({ tool: "get_waveform", ...clip, startMs: 0, durationMs: 10 }),
      ).toEqual(stale);
    }
  });

  it("ends with the reader", () => {
    const { reader } = twoClipsOfOneFile();
    const version = reader.current();
    reader.dispose();
    expect(reader.read({ tool: "get_project" })).toEqual({
      ok: false,
      error: "readerDisposed",
    });
    expect(reader.isCurrent(version)).toBe(false);
  });
});

describe("resolve_media", () => {
  type Fixture = ReturnType<typeof createFixture>;
  const resolve = ({ reader }: Fixture, clipId: string) =>
    reader.resolveMedia({ tool: "resolve_media", ...reader.current(), clipId });

  it("gives Rust the file with its exact times, and changes nothing", () => {
    const fixture = createFixture({
      files: {
        "source-a": mediaFile("a.mp4"),
        "source-b": mediaFile("Secret.mp4", {
          videoStreamIndex: 3,
          formatStartTime: { n: -23, d: 1000 },
        }),
      },
      clips: [
        ["c1", "source-a"],
        ["c2", "source-b"],
      ],
    });
    const before = fixture.reader.current();
    const timeline = fixture.stores.timeline.getState();
    expect(resolve(fixture, "c2")).toStrictEqual({
      ok: true,
      value: {
        ...before,
        source: {
          path: "/Users/someone/Private/Secret.mp4",
          size: 1024,
          mtime: 1_724_976_000,
          timeBase: { n: 1, d: 90_000 },
          // A number cannot hold this start.
          startPts: START.toString(),
          endPts: at(900_000),
          formatStartTime: { n: -23, d: 1000 },
          videoStreamIndex: 3,
          audioStreamIndex: ENGLISH.index,
          mpegTs: false,
        },
      },
    });
    expect(fixture.reader.current()).toBe(before);
    expect(fixture.stores.timeline.getState()).toBe(timeline);
  });

  it("tells Rust that a file is an MPEG-TS", () => {
    const fixture = createFixture({
      files: { "source-a": mediaFile("a.ts", { formatNames: ["mpegts"] }) },
      clips: [["c1", "source-a"]],
    });
    expect(resolve(fixture, "c1")).toMatchObject({
      ok: true,
      value: { source: { mpegTs: true } },
    });
  });

  it("names the audio stream that the user chose", () => {
    const fixture = twoClipsOfOneFile();
    const { probe } = mediaFile("Secret.mp4");
    fixture.stores.audioOverrides.getState().choose("source-a", probe, JAPANESE);
    expect(resolve(fixture, "c1")).toMatchObject({
      ok: true,
      value: { source: { videoStreamIndex: 0, audioStreamIndex: JAPANESE.index } },
    });
  });

  it("has no pictures for an audio file, and null for each fact that the file does not state", () => {
    const fixture = createFixture({
      files: {
        "source-a": mediaFile("Talk.wav", {
          audioOnly: true,
          videoStreamIndex: ENGLISH.index,
        }),
        "source-b": mediaFile("b.mp4", {
          videoStartPts: null,
          videoEndPts: null,
          audio: null,
          audioStreams: [],
        }),
      },
      clips: [
        ["c1", "source-a"],
        ["c2", "source-b"],
      ],
    });
    expect(resolve(fixture, "c1")).toMatchObject({
      value: { source: { videoStreamIndex: null, audioStreamIndex: ENGLISH.index } },
    });
    expect(resolve(fixture, "c2")).toMatchObject({
      value: {
        source: {
          startPts: null,
          endPts: null,
          formatStartTime: null,
          videoStreamIndex: 0,
          audioStreamIndex: null,
        },
      },
    });
  });

  it("refuses a clip that is gone and a file that the page does not hold", () => {
    const fixture = twoClipsOfOneFile();
    const notFound = { ok: false, error: "clipNotFound" };
    expect(resolve(fixture, "gone")).toEqual(notFound);
    fixture.stores.timeline.getState().removeClip(1);
    expect(resolve(fixture, "c2")).toEqual(notFound);
    expect(resolve(fixture, "c1")).toMatchObject({ ok: true });
    fixture.stores.media.getState().replaceSources({}, null);
    expect(resolve(fixture, "c1")).toEqual(notFound);
  });

  it("refuses an old revision, another project, another shape and an ended reader", () => {
    const { reader, stores } = twoClipsOfOneFile();
    const request = { tool: "resolve_media", ...reader.current(), clipId: "c1" };
    expect(reader.resolveMedia({ ...request, path: "/a" })).toEqual({
      ok: false,
      error: "invalidRequest",
    });
    expect(reader.resolveMedia({ ...request, projectId: "another" })).toEqual({
      ok: false,
      error: "staleProject",
    });
    stores.timeline.getState().renameSegment("early", "Intro");
    expect(reader.resolveMedia(request)).toEqual({ ok: false, error: "staleProject" });
    const now = { ...request, ...reader.current() };
    reader.dispose();
    expect(reader.resolveMedia(now)).toEqual({ ok: false, error: "readerDisposed" });
  });

  it("is no read of a client", () => {
    const { readClip } = twoClipsOfOneFile();
    expect(readClip("resolve_media", "c1")).toEqual({
      ok: false,
      error: "invalidRequest",
    });
  });
});

describe("read_transcript", () => {
  it("gives the subtitles of the effective audio stream only", () => {
    const { project, readClip, transcript, stores, keepSubtitles } =
      twoClipsOfOneFile();
    keepSubtitles("source-a", ["hello"]);
    const { probe } = mediaFile("Secret.mp4");
    expect(transcript("c2")).toMatchObject({ audioStreamIndex: 1, cueCount: 1 });

    const before = project();
    stores.audioOverrides.getState().choose("source-a", probe, JAPANESE);
    expect(project().revision).toBeGreaterThan(before.revision);
    expect(project().media.items[0]).toMatchObject({
      effectiveAudio: { index: 2 },
      subtitles: { available: false, cueCount: null },
    });
    expect(readClip("read_transcript", "c2")).toEqual({
      ok: false,
      error: "transcriptUnavailable",
    });

    keepSubtitles("source-a", ["konnichiwa", "sayonara"], JAPANESE);
    expect(transcript("c2")).toMatchObject({ audioStreamIndex: 2, cueCount: 2 });
  });

  it("finds a text with no regard to case, and pages what it found", () => {
    const { transcript, keepSubtitles } = twoClipsOfOneFile();
    keepSubtitles("source-a", ["Alpha", "beta", "ALPHA two", "ａｌｐｈａ three"]);

    const first = transcript("c1", { query: "alpha", limit: 2 });
    expect(first).toMatchObject({ cueCount: 4, nextOffset: 2, cues: { total: 3 } });
    expect(first.cues.items).toEqual([
      { index: 0, startMs: 0, endMs: 900, text: "Alpha", truncated: false },
      { index: 2, startMs: 2000, endMs: 2900, text: "ALPHA two", truncated: false },
    ]);
    const second = transcript("c1", { query: "alpha", limit: 2, offset: 2 });
    expect(second.cues.items.map(({ index }) => index)).toEqual([3]);
    expect(second.nextOffset).toBeNull();
  });

  it("keeps the places in a long list, and counts the matches outside the page", () => {
    const { transcript, keepSubtitles } = twoClipsOfOneFile();
    const texts = Array.from({ length: 200 }, (_, index) =>
      index % 2 === 0 ? `even ${index}` : `odd ${index}`,
    );
    keepSubtitles("source-a", texts);

    const all = transcript("c1", { offset: 197 });
    expect(all).toMatchObject({ nextOffset: null, cues: { total: 200 } });
    expect(all.cues.items.map(({ index, text }) => [index, text])).toEqual([
      [197, "odd 197"],
      [198, "even 198"],
      [199, "odd 199"],
    ]);

    const odd = transcript("c1", { query: "ODD", offset: 40, limit: 3 });
    expect(odd).toMatchObject({ cueCount: 200, nextOffset: 43, cues: { total: 100 } });
    expect(odd.cues.items.map(({ index }) => index)).toEqual([81, 83, 85]);
    const after = transcript("c1", { query: "odd", offset: 100 });
    expect(after.cues).toEqual({ total: 100, items: [] });
    expect(after.nextOffset).toBeNull();
  });

  it("cuts a long text, and not inside a character", () => {
    const { transcript, keepSubtitles } = twoClipsOfOneFile();
    const kept = "a".repeat(MCP_MAX_CUE_TEXT - 1);
    keepSubtitles("source-a", [`${kept}😀tail`]);
    expect(transcript("c1").cues.items[0]).toMatchObject({
      text: kept,
      truncated: true,
    });
  });

  it("gives the longest valid subtitle whole, with a match near its end", () => {
    const { transcript, keepSubtitles } = twoClipsOfOneFile();
    const match = "Needle";
    const text = `${"😀".repeat(MAX_CUE_TEXT_CHARACTERS - match.length - 1)}${match}😀`;
    expect([...text]).toHaveLength(MAX_CUE_TEXT_CHARACTERS);
    keepSubtitles("source-a", ["other", text]);

    const { cues } = transcript("c1", { query: match });
    expect(cues.total).toBe(1);
    expect(cues.items[0]).toMatchObject({ index: 1, text, truncated: false });
    expect(cues.items[0].text).toContain(match);
  });

  it("refuses a clip that is not on the sequence", () => {
    const { readClip } = twoClipsOfOneFile();
    expect(readClip("read_transcript", "gone")).toEqual({
      ok: false,
      error: "clipNotFound",
    });
  });
});

describe("get_waveform", () => {
  const RANGE = { startMs: 0, durationMs: 40 };

  /** The envelope of `source-a`: four buckets of 10 ms, the second and the fourth silent. */
  const withEnvelope = () => {
    const fixture = twoClipsOfOneFile();
    const { waveformData, waveforms } = fixture.stores;
    const flags = { ...NO_WAVEFORM_FLAGS, damaged: true };
    waveformData.reset("source-a");
    waveforms.getState().begin("source-a");
    waveformData.write("source-a", 0, Uint8Array.from([255, 215, 0, 0, 135, 95, 0, 0]));
    return {
      ...fixture,
      flags,
      finish: () =>
        waveforms
          .getState()
          .finish("source-a", { phase: "ready", cached: false, flags }),
    };
  };

  it("gives the highest levels of each range, with the flags", () => {
    const { finish, flags, project, waveform } = withEnvelope();
    finish();

    expect(waveform("c2", { ...RANGE, buckets: 2 })).toMatchObject({
      audioStreamIndex: 1,
      startMs: 0,
      endMs: 40,
      lengthMs: 40,
      flags,
      buckets: [
        { startMs: 0, endMs: 20, peakDbfs: 0, rmsDbfs: -10 },
        { startMs: 20, endMs: 40, peakDbfs: -30, rmsDbfs: -40 },
      ],
    });
    expect(project().media.items[0].waveform).toEqual({
      status: "ready",
      lengthMs: 40,
      flags,
    });
  });

  it("gives no more buckets than the envelope has, and stops at its end", () => {
    const { finish, waveform } = withEnvelope();
    finish();
    const value = waveform("c1", { startMs: 15, durationMs: 60_000, buckets: 200 });
    expect(value).toMatchObject({ startMs: 10, endMs: 40 });
    expect(value.buckets.map(({ peakDbfs }) => peakDbfs)).toEqual([null, -30, null]);
  });

  it("refuses a range after the end", () => {
    const { finish, readClip } = withEnvelope();
    finish();
    expect(readClip("get_waveform", "c1", { startMs: 40, durationMs: 10 })).toEqual({
      ok: false,
      error: "rangeOutOfBounds",
    });
  });

  it("says why there is no envelope, and starts none", () => {
    const { readClip, stores } = withEnvelope();
    const errorNow = () => {
      const result = readClip("get_waveform", "c1", RANGE);
      return result.ok ? null : result.error;
    };
    expect(errorNow()).toBe("waveformNotReady");
    // The page drops the envelope of a job that fails.
    stores.waveformData.drop("source-a");
    stores.waveforms.getState().finish("source-a", {
      phase: "failed",
      errorCode: "decodeFailed",
      errorDetail: "/Users/someone",
    });
    expect(errorNow()).toBe("waveformFailed");
    stores.waveforms.getState().reset("source-a");
    expect(errorNow()).toBe("waveformUnavailable");
    expect(stores.waveforms.getState().runningSourceId).toBeNull();
  });

  it("does not count the job of the audio stream before as one of the new stream", () => {
    const { project, readClip, stores } = twoClipsOfOneFile();
    const ends: WaveformHandlers["onEnd"][] = [];
    const controller = createWaveformController({
      start: (_request, { onEnd }) => {
        ends.push(onEnd);
        return {
          started: new Promise(() => undefined),
          cancel: () => undefined,
          close: () => undefined,
          isClosed: () => false,
        };
      },
      mediaStore: stores.media,
      data: stores.waveformData,
      store: stores.waveforms,
      audioOverrides: () => stores.audioOverrides.getState().overrides,
    });
    const notReady = { ok: false, error: "waveformNotReady" };
    const running = { status: "running", lengthMs: null, flags: null };

    controller.show("source-a");
    expect(project().media.items[0].waveform).toEqual(running);
    expect(readClip("get_waveform", "c1", RANGE)).toEqual(notReady);

    const { probe } = mediaFile("Secret.mp4");
    stores.audioOverrides.getState().choose("source-a", probe, JAPANESE);
    controller.discard("source-a");
    // The old job holds the slot until its end.
    expect(stores.waveforms.getState().runningSourceId).toBe("source-a");
    expect(project().media.items[0]).toMatchObject({
      effectiveAudio: { index: JAPANESE.index },
      waveform: { status: "idle", lengthMs: null, flags: null },
    });
    expect(readClip("get_waveform", "c1", RANGE)).toEqual({
      ok: false,
      error: "waveformUnavailable",
    });

    ends[0]({
      status: "canceled",
      code: null,
      detail: null,
      bucketCount: 0,
      cached: false,
      flags: NO_WAVEFORM_FLAGS,
    });
    controller.show("source-a");
    expect(project().media.items[0].waveform).toEqual(running);
    expect(readClip("get_waveform", "c1", RANGE)).toEqual(notReady);
  });

  it("refuses a file with no audio", () => {
    const { readClip } = createFixture({
      files: { "source-a": mediaFile("a.mp4", { audio: null, audioStreams: [] }) },
      clips: [["c1", "source-a"]],
    });
    expect(readClip("get_waveform", "c1", RANGE)).toEqual({
      ok: false,
      error: "noAudio",
    });
  });
});
