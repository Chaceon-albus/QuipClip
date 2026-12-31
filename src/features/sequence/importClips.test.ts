import { describe, expect, it, vi } from "vitest";
import {
  bindStreamChoiceToMedia,
  createExportStreamChoiceStore,
} from "@/features/export/streamChoice";
import { createMediaStore } from "@/features/media/store";
import type { ImportMediaResult } from "@/features/media/types";
import { createTimelineStore } from "@/features/timeline/store";
import { canUndoEdit } from "@/components/layout/actionConditions";
import { createAttachedMediaStore } from "./attachedMedia";
import type { Pts, TickCount } from "@/types/project";
import { importClips, runInImportLine, type ImportClipsReport } from "./importClips";

const pts = (value: string) => value as Pts;
const ticks = (value: string) => value as TickCount;

/** An imported file of 10 s at `path`, or one with no extent at all. */
function imported(path: string, extent = true): ImportMediaResult {
  return {
    path,
    fileName: path.slice(1),
    size: 1,
    mtime: 1,
    probe: {
      videoTimeBase: { n: 1, d: 1000 },
      videoStartPts: pts("0"),
      videoEndPts: extent ? pts("10000") : null,
      videoDurationTicks: extent ? ticks("10000") : null,
      approximateDurationSeconds: extent ? 10 : null,
    },
  } as unknown as ImportMediaResult;
}

/** The same file with only audio (ADR 109). */
function audio(path: string): ImportMediaResult {
  const video = imported(path);
  return { ...video, probe: { ...video.probe, audioOnly: true } };
}

function harness(
  files: Record<string, ImportMediaResult | Error | Promise<ImportMediaResult>>,
) {
  const imports: string[][] = [];
  const media = createMediaStore({
    importMedia: (...args) => {
      imports.push(args as string[]);
      const file = files[args[0]];
      return file instanceof Error || file === undefined
        ? Promise.reject(file ?? new Error("missing"))
        : Promise.resolve(file);
    },
  });
  const timeline = createTimelineStore();
  let next = 0;
  const generateClipId = () => `clip-${++next}`;
  return { imports, media, timeline, deps: { media, timeline, generateClipId } };
}

describe("importClips", () => {
  it("adds one clip for each file, in order, and attaches the first clip", async () => {
    const h = harness({ "/a": imported("/a"), "/b": imported("/b") });
    const added = await importClips(["/a", "/b"], null, h.deps);
    expect(added.map((clip) => clip.id)).toEqual(["clip-1", "clip-2"]);
    expect(h.timeline.getState().clips.map((clip) => clip.id)).toEqual([
      "clip-1",
      "clip-2",
    ]);
    expect(h.timeline.getState().attachedClipId).toBe("clip-1");
  });

  it("inserts at a junction and keeps the attached clip", async () => {
    const h = harness({
      "/a": imported("/a"),
      "/b": imported("/b"),
      "/c": imported("/c"),
    });
    await importClips(["/a", "/b"], null, h.deps);
    await importClips(["/c"], 1, h.deps);
    expect(h.timeline.getState().clips.map((clip) => clip.id)).toEqual([
      "clip-1",
      "clip-3",
      "clip-2",
    ]);
    expect(h.timeline.getState().attachedClipId).toBe("clip-1");
  });

  it("tells the timeline the kind of an audio source (ADR 109)", async () => {
    const kindOf = async (file: ImportMediaResult) => {
      const h = harness({ "/a": file });
      const [clip] = await importClips(["/a"], null, h.deps);
      return h.timeline.getState().sequenceSources[clip.sourceId];
    };
    expect(await kindOf(audio("/a"))).toMatchObject({ audioOnly: true });
    expect(await kindOf(imported("/a"))).not.toHaveProperty("audioOnly");
  });

  it("puts audio files and videos into one project in neither order (ADR 109)", async () => {
    const files = {
      "/v1": imported("/v1"),
      "/v2": imported("/v2"),
      "/a1": audio("/a1"),
      "/a2": audio("/a2"),
    };
    const importInto = async (paths: string[]) => {
      const h = harness(files);
      await importClips(paths, null, h.deps);
      const { clips } = h.timeline.getState();
      const { sources, error } = h.media.getState();
      return { paths: clips.map((clip) => sources[clip.sourceId]?.path), error };
    };
    // The file of the other kind stays out with an error of its own, and the next files still import.
    expect(await importInto(["/v1", "/a1", "/v2"])).toMatchObject({
      paths: ["/v1", "/v2"],
      error: { code: "audioNextToVideo" },
    });
    expect(await importInto(["/a1", "/v1", "/a2"])).toMatchObject({
      paths: ["/a1", "/a2"],
      error: { code: "videoNextToAudio" },
    });
    expect(await importInto(["/a1", "/a2"])).toEqual({
      paths: ["/a1", "/a2"],
      error: null,
    });
  });

  it("tests the kind with the clips of the moment when the answer comes (ADR 109)", async () => {
    /** Imports a video, and then an audio file whose answer waits until `edit` changed the timeline. */
    const importDuring = async (
      before: (h: ReturnType<typeof harness>) => void,
      edit: (h: ReturnType<typeof harness>) => void,
    ) => {
      let answer!: (file: ImportMediaResult) => void;
      const file = new Promise<ImportMediaResult>((resolve) => {
        answer = resolve;
      });
      const h = harness({ "/v": imported("/v"), "/a": file });
      await importClips(["/v"], null, h.deps);
      before(h);
      const running = importClips(["/a"], null, h.deps);
      await vi.waitFor(() => {
        expect(h.media.getState().status).toBe("loading");
      });
      edit(h);
      answer(audio("/a"));
      return { added: await running, code: h.media.getState().error?.code };
    };
    const clear = (h: ReturnType<typeof harness>) => {
      h.timeline.getState().clearTimeline();
    };
    const undo = (h: ReturnType<typeof harness>) => {
      h.timeline.getState().undo();
    };
    // The timeline becomes empty, so either kind can go in.
    expect(await importDuring(() => undefined, clear)).toEqual({
      added: [{ id: "clip-2", sourceId: expect.any(String) as string }],
      code: undefined,
    });
    // The video comes back.
    expect(await importDuring(clear, undo)).toEqual({
      added: [],
      code: "audioNextToVideo",
    });
  });

  it("changes nothing else with a file of the other kind (ADR 109)", async () => {
    const h = harness({ "/v": imported("/v"), "/a": audio("/a") });
    const choice = createExportStreamChoiceStore();
    bindStreamChoiceToMedia(h.media, choice);
    await importClips(["/v"], null, h.deps);
    choice.getState().setStream("audio", false);
    const before = h.media.getState();

    await importClips(["/a"], null, h.deps);
    const after = h.media.getState();
    expect(after.error?.code).toBe("audioNextToVideo");
    expect([after.media, after.sources]).toEqual([before.media, before.sources]);
    // The next export still has no sound.
    expect(choice.getState().choice).toEqual({ video: true, audio: false });
  });

  it("goes on after a file that fails, and reports the error", async () => {
    const h = harness({ "/a": imported("/a"), "/c": imported("/c") });
    const added = await importClips(["/a", "/broken", "/c"], null, h.deps);
    expect(added).toHaveLength(2);
    expect(h.timeline.getState().clips).toHaveLength(2);
  });

  it("limits only the import for a client to its input folder (ADR 121)", async () => {
    const h = harness({ "/in/a": imported("/in/a"), "/b": imported("/b") });
    await importClips(["/in/a"], null, {
      ...h.deps,
      client: { inputRoot: "/in", admits: () => true, onFailure: vi.fn() },
    });
    await importClips(["/b"], null, h.deps);
    expect(h.imports).toEqual([["/in/a", "/in"], ["/b"]]);
  });

  it("gives a client its failure, and shows no error to the user (ADR 121)", async () => {
    const h = harness({
      "/v": imported("/v"),
      "/a": audio("/a"),
      "/x": imported("/x", false),
    });
    const choice = createExportStreamChoiceStore();
    bindStreamChoiceToMedia(h.media, choice);
    await importClips(["/v"], null, h.deps);
    choice.getState().setStream("audio", false);
    const { media, sources } = h.media.getState();
    for (const [path, code] of [
      ["/a", "audioNextToVideo"],
      ["/x", "sourceExtentUnknown"],
      ["/broken", "unknown"],
    ] as const) {
      const onFailure = vi.fn();
      const added = await importClips([path], null, {
        ...h.deps,
        client: { inputRoot: "/", admits: () => true, onFailure },
      });
      expect(added).toEqual([]);
      expect(onFailure.mock.calls).toMatchObject([[{ code }]]);
      expect(h.media.getState()).toMatchObject({ status: "ready", error: null });
      expect(h.media.getState().media).toBe(media);
      expect(h.media.getState().sources).toBe(sources);
      expect(choice.getState().choice).toEqual({ video: true, audio: false });
    }
  });

  it("accepts a first clip of unknown length and uses its browser duration for an append", async () => {
    const h = harness({ "/x": imported("/x", false), "/v": imported("/v") });
    const client = { inputRoot: "/", admits: () => true, onFailure: vi.fn() };
    const [first] = await importClips(["/x"], null, { ...h.deps, client });
    h.timeline.getState().setBrowserDuration(first.sourceId, 10);
    const added = await importClips(["/v"], null, { ...h.deps, client });
    expect(added).toHaveLength(1);
    expect(h.timeline.getState().clips).toHaveLength(2);
    expect(client.onFailure).not.toHaveBeenCalled();
  });

  it("keeps the media and export choice when a client append would overflow the timeline", async () => {
    // The three hours together exceed the PTS range at their common time base (ADR 109).
    const hour = (path: string, rate: number): ImportMediaResult => {
      const file = audio(path);
      const end = String(3600 * rate);
      return {
        ...file,
        probe: {
          ...file.probe,
          videoTimeBase: { n: 1, d: rate },
          videoEndPts: pts(end),
          videoDurationTicks: ticks(end),
          approximateDurationSeconds: 3600,
        },
      };
    };
    const h = harness({
      "/a": hour("/a", 96_001),
      "/b": hour("/b", 95_999),
      "/c": hour("/c", 96_000),
    });
    const choice = createExportStreamChoiceStore();
    bindStreamChoiceToMedia(h.media, choice);
    await importClips(["/a", "/b"], null, h.deps);
    choice.getState().setStream("video", false);
    const { media, sources } = h.media.getState();
    const client = { inputRoot: "/", admits: () => true, onFailure: vi.fn() };
    expect(await importClips(["/c"], null, { ...h.deps, client })).toEqual([]);
    expect(client.onFailure.mock.calls).toMatchObject([
      [{ code: "sourceExtentUnknown" }],
    ]);
    expect(h.timeline.getState().clips).toHaveLength(2);
    expect(h.media.getState().media).toBe(media);
    expect(h.media.getState().sources).toBe(sources);
    expect(choice.getState().choice).toEqual({ video: false, audio: true });
  });

  it("adds nothing for a client whose request ended during the import (ADR 121)", async () => {
    let answer!: (file: ImportMediaResult) => void;
    const file = new Promise<ImportMediaResult>((resolve) => {
      answer = resolve;
    });
    const h = harness({ "/v": imported("/v"), "/b": file });
    await importClips(["/v"], null, h.deps);
    const { clips } = h.timeline.getState();
    const { sources } = h.media.getState();
    let isAdmitted = true;
    const running = importClips(["/b", "/v"], null, {
      ...h.deps,
      client: { inputRoot: "/", admits: () => isAdmitted, onFailure: vi.fn() },
    });
    await vi.waitFor(() => {
      expect(h.media.getState().status).toBe("loading");
    });
    isAdmitted = false;
    answer(imported("/b"));
    expect(await running).toEqual([]);
    expect(h.timeline.getState().clips).toBe(clips);
    expect(h.media.getState()).toMatchObject({ status: "ready", error: null });
    expect(h.media.getState().sources).toBe(sources);
  });

  it("refuses a file with no extent next to another clip", async () => {
    const h = harness({ "/a": imported("/a"), "/x": imported("/x", false) });
    await importClips(["/a", "/x"], null, h.deps);
    expect(h.timeline.getState().clips).toHaveLength(1);
    expect(h.media.getState().error?.code).toBe("sourceExtentUnknown");
  });

  it("brings back the clips, the segments and the attached clip with Undo after Clear Timeline (ADR 072)", async () => {
    const h = harness({ "/a": imported("/a"), "/b": imported("/b") });
    const attached = createAttachedMediaStore(h.media, h.timeline);
    await importClips(["/a", "/b"], null, h.deps);
    // The first clip is attached, and its virtual PTS values are its source PTS values.
    h.timeline.getState().markIn(pts("1000"));
    h.timeline.getState().markOut(pts("2000"));
    const clips = h.timeline.getState().clips;
    const segments = h.timeline.getState().sequenceSegments;
    expect(segments).toHaveLength(1);

    h.timeline.getState().clearTimeline();
    expect(h.timeline.getState().clips).toEqual([]);
    expect(attached.getState().media).toBeNull();
    // No video is in the preview, and Undo is available.
    expect(
      canUndoEdit(
        false,
        h.timeline.getState().clips.length === 0,
        h.timeline.getState().nextUndo,
      ),
    ).toBe(true);

    h.timeline.getState().undo();
    const state = h.timeline.getState();
    expect(state.clips).toEqual(clips);
    expect(state.sequenceSegments).toEqual(segments);
    expect(state.segments.map((segment) => segment.id)).toEqual([segments[0]?.id]);
    // The preview has a clip to show again: the first clip, with its file.
    expect(state.attachedClipId).toBe("clip-1");
    expect(attached.getState().media?.path).toBe("/a");

    // Redo empties the sequence again, and Undo of that comes back once more.
    h.timeline.getState().redo();
    expect(h.timeline.getState().clips).toEqual([]);
    expect(h.timeline.getState().attachedClipId).toBeNull();
    expect(attached.getState().media).toBeNull();
    h.timeline.getState().undo();
    expect(h.timeline.getState().attachedClipId).toBe("clip-1");
    expect(attached.getState().media?.path).toBe("/a");
  });

  it("goes back to an empty sequence with Undo of the first import, and Redo brings the clip back", async () => {
    const h = harness({ "/a": imported("/a") });
    const attached = createAttachedMediaStore(h.media, h.timeline);
    await importClips(["/a"], null, h.deps);
    h.timeline.getState().undo();
    expect(h.timeline.getState().clips).toEqual([]);
    expect(attached.getState().media).toBeNull();
    expect(h.timeline.getState().canRedo).toBe(true);
    h.timeline.getState().redo();
    expect(h.timeline.getState().clips.map((clip) => clip.id)).toEqual(["clip-1"]);
    expect(h.timeline.getState().attachedClipId).toBe("clip-1");
    expect(attached.getState().media?.path).toBe("/a");
  });

  it("keeps the facts of a source that the session has when the same revision imports again (ADR 072)", async () => {
    let probe = 0;
    const media = createMediaStore({
      importMedia: (path) => {
        probe += 1;
        // The second probe of the same revision reads another end.
        const result = imported(path);
        return Promise.resolve(
          probe === 1
            ? result
            : {
                ...result,
                probe: { ...result.probe, videoEndPts: pts("9000") },
              },
        );
      },
    });
    const timeline = createTimelineStore();
    let next = 0;
    const deps = { media, timeline, generateClipId: () => `clip-${++next}` };
    await importClips(["/known"], null, deps);
    const sourceId = timeline.getState().clips[0]?.sourceId ?? "";
    const known = timeline.getState().sequenceSources[sourceId];

    await importClips(["/known"], null, deps);

    expect(timeline.getState().clips.map((clip) => clip.sourceId)).toEqual([
      sourceId,
      sourceId,
    ]);
    expect(timeline.getState().sequenceSources[sourceId]).toBe(known);
    expect(known?.videoEndPts).toBe("10000");
    expect(media.getState().sources[sourceId]?.probe.videoEndPts).toBe("10000");
  });

  it("runs a task as one turn in the line, so a later import waits for its end (ADR 072)", async () => {
    const h = harness({ "/a": imported("/a") });
    let release: () => void = () => undefined;
    const turn = runInImportLine(
      () =>
        new Promise<string>((resolve) => {
          release = () => resolve("done");
        }),
    );
    const later = importClips(["/a"], null, h.deps);
    for (let index = 0; index < 10; index += 1) {
      await Promise.resolve();
    }
    expect(h.timeline.getState().clips).toHaveLength(0);
    release();
    await expect(turn).resolves.toBe("done");
    await expect(later).resolves.toHaveLength(1);
    // A task that fails ends its turn too.
    await expect(runInImportLine(() => Promise.reject(new Error("x")))).rejects.toThrow(
      "x",
    );
    await expect(importClips(["/a"], null, h.deps)).resolves.toHaveLength(1);
  });

  it("adds at the end when the sequence got a new generation while the request waited", async () => {
    const h = harness({
      "/a": imported("/a"),
      "/b": imported("/b"),
      "/c": imported("/c"),
    });
    await importClips(["/a", "/b"], null, h.deps);
    let release: () => void = () => undefined;
    const turn = runInImportLine(
      () =>
        new Promise<void>((resolve) => {
          release = resolve;
        }),
    );
    // A drop at the first junction, and then a new sequence in the turn in front of it.
    const dropped = importClips(["/c"], 0, h.deps);
    const sources = Object.values(h.timeline.getState().sequenceSources);
    h.timeline.getState().loadSequence(
      [
        { id: "n1", sourceId: sources[0].id },
        { id: "n2", sourceId: sources[1].id },
      ],
      sources,
      [],
    );
    for (let index = 0; index < 10; index += 1) {
      await Promise.resolve();
    }
    release();
    await turn;
    await dropped;
    expect(h.timeline.getState().clips.map((clip) => clip.id)).toEqual([
      "n1",
      "n2",
      "clip-3",
    ]);

    // With no new generation, the junction stays.
    await importClips(["/c"], 0, h.deps);
    expect(h.timeline.getState().clips[0]?.id).toBe("clip-4");
  });
});

describe("the report of a request (ADR 089, The match at an import)", () => {
  it("reports the clips that joined, in order, with the answers of this import, at the end of the turn", async () => {
    const a = imported("/a");
    const c = imported("/c");
    const h = harness({ "/a": a, "/broken": new Error("probe"), "/c": c });
    const reports: ImportClipsReport[] = [];
    // The clips at the moment of the report: the end of the turn, after the last change.
    let atReport: string[] = [];

    const added = await importClips(["/a", "/broken", "/c"], null, {
      ...h.deps,
      onReport: (report) => {
        reports.push(report);
        atReport = h.timeline.getState().clips.map((clip) => clip.id);
      },
    });

    expect(reports).toEqual([
      {
        startedEmpty: true,
        added: [
          { clip: added[0], answer: a },
          { clip: added[1], answer: c },
        ],
      },
    ]);
    expect(atReport).toEqual(["clip-1", "clip-2"]);
  });

  it("says that the sequence had a clip at the start of the turn", async () => {
    const h = harness({ "/a": imported("/a"), "/b": imported("/b") });
    await importClips(["/a"], null, h.deps);
    const onReport = vi.fn();

    await importClips(["/b"], null, { ...h.deps, onReport });

    expect(onReport).toHaveBeenCalledWith(
      expect.objectContaining({ startedEmpty: false }),
    );
  });

  it("reports the answer of import_media, not the facts that the media store kept", async () => {
    const first = imported("/a");
    // The same revision, probed again: the store keeps the facts of the first import.
    const second: ImportMediaResult = {
      ...first,
      fingerprint: { start: "0", fnv1a64: "0123456789abcdef" },
    };
    const files: Record<string, ImportMediaResult> = { "/a": first };
    const h = harness(files);
    await importClips(["/a"], null, h.deps);
    h.timeline.getState().clearTimeline();
    files["/a"] = second;
    const onReport = vi.fn();

    await importClips(["/a"], null, { ...h.deps, onReport });

    expect(h.media.getState().media).toEqual(first);
    expect(onReport).toHaveBeenCalledWith({
      startedEmpty: true,
      added: [
        { clip: expect.objectContaining({ id: "clip-2" }) as unknown, answer: second },
      ],
    });
  });
});
