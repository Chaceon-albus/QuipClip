/**
 * The result of a recognition (ADR 085, "The result"): its build from a `finished` end, its
 * replacement, and its removal by the open of a project file, the restore of an autosave entry
 * and Clear Timeline, which all change `replacements` of the timeline store.
 */

import { describe, expect, it } from "vitest";
import { createTimelineStore, timelineStore } from "@/features/timeline/store";
import type { SequenceSource } from "@/features/timeline/sequence";
import type { Pts, SequenceSegment, TickCount } from "@/types/project";
import { buildRecognitionResult } from "./result";
import {
  createRecognitionResultStore,
  installRecognitionResultRemoval,
  recognitionResultStore,
  resultNumberOf,
} from "./store";
import type { RecognitionRequestRecord, SpeechRecognitionResult } from "./types";

const pts = (value: string) => value as Pts;

const RECORD: RecognitionRequestRecord = {
  engine: "appleSpeech",
  language: "ja",
  audioKey: "key-1",
  pieces: [
    {
      segmentId: "x",
      clipId: "a1",
      sourceId: "A",
      inPts: pts("1000"),
      outPts: pts("2000"),
      videoTimeBase: { n: 1, d: 1000 },
    },
    {
      segmentId: "y",
      clipId: "a1",
      sourceId: "A",
      inPts: pts("8000"),
      outPts: pts("10000"),
      videoTimeBase: { n: 1, d: 1000 },
    },
    {
      segmentId: "y",
      clipId: "b1",
      sourceId: "B",
      inPts: pts("0"),
      outPts: pts("3000"),
      videoTimeBase: { n: 1, d: 90000 },
    },
  ],
};

const CUES = [
  { startMs: 100, endMs: 900, text: "one" },
  { startMs: 1500, endMs: 3000, text: "two" },
];

function result(audioKey = "key-1"): SpeechRecognitionResult {
  const built = buildRecognitionResult(
    { ...RECORD, audioKey },
    { cues: CUES, starts: [0, 1, 3], lengthSeconds: 3.04 },
  );
  if (built === null) {
    throw new Error("the test result did not build");
  }
  return built;
}

function source(id: string): SequenceSource {
  return {
    id,
    videoTimeBase: { n: 1, d: 1000 },
    videoStartPts: pts("0"),
    videoEndPts: pts("10000"),
    videoDurationTicks: "10000" as TickCount,
    approximateDurationSeconds: 10,
  };
}

const SEGMENT: SequenceSegment = {
  id: "s1",
  inClipId: "c1",
  inPts: pts("1000"),
  outClipId: "c1",
  outPts: pts("2000"),
};

/** A timeline store with one clip and one segment, and a result store that follows it. */
function harness() {
  let next = 0;
  const timeline = createTimelineStore({ generateId: () => `id-${++next}` });
  timeline
    .getState()
    .loadSequence([{ id: "c1", sourceId: "a" }], [source("a")], [SEGMENT]);
  const results = createRecognitionResultStore();
  const stop = installRecognitionResultRemoval(results, timeline);
  return { timeline, results, stop };
}

describe("buildRecognitionResult", () => {
  it("keeps the engine, the language, the key, the pieces in order and the cues", () => {
    const built = result();
    expect(built).toEqual({
      engine: "appleSpeech",
      language: "ja",
      audioKey: "key-1",
      pieces: [
        { ...RECORD.pieces[0], startSeconds: 0, endSeconds: 1 },
        { ...RECORD.pieces[1], startSeconds: 1, endSeconds: 3 },
        { ...RECORD.pieces[2], startSeconds: 3, endSeconds: 3.04 },
      ],
      cues: CUES,
    });
    // The cues are copies.
    expect(built.cues[0]).not.toBe(CUES[0]);
  });

  it("never ends a piece before its start", () => {
    const built = buildRecognitionResult(RECORD, {
      cues: [],
      starts: [0, 2, 2.5],
      lengthSeconds: 2,
    });
    expect(
      built?.pieces.map((piece) => [piece.startSeconds, piece.endSeconds]),
    ).toEqual([
      [0, 2],
      [2, 2.5],
      [2.5, 2.5],
    ]);
  });

  it("is null when the end has not one start for each piece", () => {
    expect(
      buildRecognitionResult(RECORD, { cues: [], starts: [0, 1], lengthSeconds: 3 }),
    ).toBeNull();
    expect(
      buildRecognitionResult(RECORD, {
        cues: [],
        starts: [0, 1, 2, 3],
        lengthSeconds: 4,
      }),
    ).toBeNull();
  });
});

describe("the result store", () => {
  it("starts with no result, and a finished recognition replaces the result", () => {
    const results = createRecognitionResultStore();
    expect(results.getState()).toMatchObject({ result: null, removals: 0 });
    const first = result("key-1");
    expect(results.getState().replace(first, 0)).toBe(true);
    expect(results.getState().result).toBe(first);
    const second = result("key-2");
    expect(results.getState().replace(second, 0)).toBe(true);
    expect(results.getState().result).toBe(second);
  });

  it("does not store the result of a request that a removal came after", () => {
    const results = createRecognitionResultStore();
    const kept = result("key-1");
    results.getState().replace(kept, 0);
    const removalsAtRequest = results.getState().removals;
    results.getState().remove();
    expect(results.getState()).toMatchObject({ result: null, removals: 1 });
    expect(results.getState().replace(result("key-2"), removalsAtRequest)).toBe(false);
    expect(results.getState().result).toBeNull();
    // A request after the removal stores its result.
    expect(results.getState().replace(result("key-3"), 1)).toBe(true);
    expect(results.getState().result?.audioKey).toBe("key-3");
  });

  it("counts a removal also when no result is there", () => {
    const results = createRecognitionResultStore();
    results.getState().remove();
    results.getState().remove();
    expect(results.getState()).toMatchObject({ result: null, removals: 2 });
  });

  it("counts each stored result, and only a stored result", () => {
    const results = createRecognitionResultStore();
    expect(results.getState().storedResults).toBe(0);
    results.getState().replace(result("key-1"), 0);
    expect(results.getState().storedResults).toBe(1);
    results.getState().replace(result("key-2"), 0);
    expect(results.getState().storedResults).toBe(2);
    // A removal and a refused replace do not change the count.
    results.getState().remove();
    expect(results.getState().replace(result("key-3"), 0)).toBe(false);
    expect(results.getState()).toMatchObject({
      result: null,
      removals: 1,
      storedResults: 2,
    });
    results.getState().replace(result("key-4"), 1);
    expect(results.getState()).toMatchObject({ removals: 1, storedResults: 3 });
  });

  it("names the result by its number, and gives no number with no result", () => {
    const results = createRecognitionResultStore();
    expect(resultNumberOf(results.getState())).toBeNull();
    results.getState().replace(result("key-1"), 0);
    expect(resultNumberOf(results.getState())).toBe(1);
    results.getState().replace(result("key-2"), 0);
    expect(resultNumberOf(results.getState())).toBe(2);
    results.getState().remove();
    expect(resultNumberOf(results.getState())).toBeNull();
  });
});

describe('the removal of the result (ADR 085, "The result")', () => {
  it("removes the result at the load of a whole sequence: the open of a project file and the restore of an autosave", () => {
    const { timeline, results } = harness();
    results.getState().replace(result(), 0);
    const loaded = timeline
      .getState()
      .loadSequence([{ id: "c2", sourceId: "a" }], [source("a")], []);
    expect(loaded).toEqual({ ok: true });
    expect(results.getState()).toMatchObject({ result: null, removals: 1 });
  });

  it("keeps the result when a load is refused and changes nothing", () => {
    const { timeline, results } = harness();
    results.getState().replace(result(), 0);
    const before = timeline.getState().replacements;
    // A clip that names a source that the load does not give.
    const refused = timeline
      .getState()
      .loadSequence([{ id: "c2", sourceId: "missing" }], [source("a")], []);
    expect(refused.ok).toBe(false);
    expect(timeline.getState().replacements).toBe(before);
    expect(results.getState().result).not.toBeNull();
  });

  it("removes the result at Clear Timeline, also when the timeline is already empty", () => {
    const { timeline, results } = harness();
    results.getState().replace(result(), 0);
    timeline.getState().clearTimeline();
    expect(timeline.getState().clips).toEqual([]);
    expect(results.getState()).toMatchObject({ result: null, removals: 1 });

    results.getState().replace(result(), 1);
    timeline.getState().clearTimeline();
    expect(results.getState()).toMatchObject({ result: null, removals: 2 });
  });

  it("keeps the result through each edit, Undo and Redo, also an Undo of Clear Timeline", () => {
    const { timeline, results } = harness();
    results.getState().replace(result(), 0);
    const state = timeline.getState();
    const replacementsBefore = state.replacements;
    expect(state.insertClips(1, [{ id: "c2", sourceId: "b" }], [source("b")])).toBe(
      true,
    );
    timeline.getState().setAttachedClip("c1");
    timeline.getState().markIn(pts("3000"));
    timeline.getState().markOut(pts("4000"));
    expect(timeline.getState().sequenceSegments).toHaveLength(2);
    timeline.getState().selectAllSegments();
    timeline.getState().deleteSelectedSegments();
    expect(timeline.getState().sequenceSegments).toHaveLength(0);
    timeline.getState().undo();
    timeline.getState().redo();
    timeline.getState().removeClip(1);
    expect(timeline.getState().clips).toHaveLength(1);
    expect(timeline.getState().replacements).toBe(replacementsBefore);
    expect(results.getState().result).not.toBeNull();

    timeline.getState().clearTimeline();
    expect(results.getState().result).toBeNull();
    const replacements = timeline.getState().replacements;
    results.getState().replace(result(), results.getState().removals);
    timeline.getState().undo();
    expect(timeline.getState().clips).not.toEqual([]);
    expect(timeline.getState().replacements).toBe(replacements);
    expect(results.getState().result).not.toBeNull();
  });

  it("stores nothing for a recognition that ends after a removal", () => {
    const { timeline, results } = harness();
    // The page reads the count when it makes the request.
    const removalsAtRequest = results.getState().removals;
    timeline.getState().clearTimeline();
    expect(results.getState().replace(result(), removalsAtRequest)).toBe(false);
    expect(results.getState().result).toBeNull();
  });

  it("stops at the release of the rule", () => {
    const { timeline, results, stop } = harness();
    results.getState().replace(result(), 0);
    stop();
    timeline.getState().clearTimeline();
    expect(results.getState().result).not.toBeNull();
  });

  it("holds for the stores of the page", () => {
    recognitionResultStore
      .getState()
      .replace(result(), recognitionResultStore.getState().removals);
    expect(recognitionResultStore.getState().result).not.toBeNull();
    timelineStore.getState().clearTimeline();
    expect(recognitionResultStore.getState().result).toBeNull();
  });
});
