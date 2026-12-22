/**
 * The results of the recognitions of the session (ADR 091, "The results"): one for each key, their
 * replacement, and their removal by the open of a project file, the Continue of an autosave entry
 * and Clear Timeline, which all change `replacements` of the timeline store.
 */

import { describe, expect, it } from "vitest";
import { createTimelineStore, timelineStore } from "@/features/timeline/store";
import type { SequenceSource } from "@/features/timeline/sequence";
import type { Pts, SequenceSegment, TickCount } from "@/types/project";
import { recognizedAudioKey, resultOfSource, type RecognizedMedia } from "./result";
import {
  createRecognitionResultStore,
  installRecognitionResultRemoval,
  recognitionResultStore,
} from "./store";
import type { SpeechRecognitionResult } from "./types";

const pts = (value: string) => value as Pts;

function result(audioKey = "key-1", text = "one"): SpeechRecognitionResult {
  return {
    engine: "appleSpeech",
    language: "ja",
    audioKey,
    videoStartPts: pts("0"),
    videoTimeBase: { n: 1, d: 1000 },
    cues: [{ startMs: 100, endMs: 900, text }],
  };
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

describe("the result store", () => {
  it("starts with no result, and keeps one result for each key", () => {
    const results = createRecognitionResultStore();
    expect(results.getState()).toMatchObject({ removals: 0 });
    expect(results.getState().results.size).toBe(0);
    const first = result("key-1");
    const second = result("key-2");
    expect(results.getState().keep(first, 0)).toBe(true);
    expect(results.getState().keep(second, 0)).toBe(true);
    expect([...results.getState().results]).toEqual([
      ["key-1", first],
      ["key-2", second],
    ]);
  });

  it("replaces the result of the same key only, and gives a new map to the subscribers", () => {
    const results = createRecognitionResultStore();
    const other = result("key-2");
    results.getState().keep(result("key-1", "old"), 0);
    results.getState().keep(other, 0);
    const before = results.getState().results;
    const replacement = result("key-1", "new");
    expect(results.getState().keep(replacement, 0)).toBe(true);
    const after = results.getState().results;
    expect(after).not.toBe(before);
    expect(before.get("key-1")?.cues[0].text).toBe("old");
    expect(after.get("key-1")).toBe(replacement);
    expect(after.get("key-2")).toBe(other);
    expect(after.size).toBe(2);
  });

  it("does not store the result of a request that a removal came after", () => {
    const results = createRecognitionResultStore();
    results.getState().keep(result("key-1"), 0);
    const removalsAtRequest = results.getState().removals;
    results.getState().removeAll();
    expect(results.getState().removals).toBe(1);
    expect(results.getState().results.size).toBe(0);
    expect(results.getState().keep(result("key-2"), removalsAtRequest)).toBe(false);
    expect(results.getState().results.size).toBe(0);
    // A request after the removal stores its result.
    expect(results.getState().keep(result("key-3"), 1)).toBe(true);
    expect([...results.getState().results.keys()]).toEqual(["key-3"]);
  });

  it("counts a removal also when no result is there", () => {
    const results = createRecognitionResultStore();
    results.getState().removeAll();
    results.getState().removeAll();
    expect(results.getState().removals).toBe(2);
  });
});

describe('the removal of the results (ADR 091, "The results")', () => {
  /** Stores the results of two keys. */
  function keepTwo(results: ReturnType<typeof createRecognitionResultStore>): void {
    const { keep, removals } = results.getState();
    keep(result("key-1"), removals);
    keep(result("key-2"), removals);
    expect(results.getState().results.size).toBe(2);
  }

  it("removes all results at the load of a whole sequence: the open of a project file and the Continue of an autosave entry", () => {
    const { timeline, results } = harness();
    keepTwo(results);
    const loaded = timeline
      .getState()
      .loadSequence([{ id: "c2", sourceId: "a" }], [source("a")], []);
    expect(loaded).toEqual({ ok: true });
    expect(results.getState().results.size).toBe(0);
    expect(results.getState().removals).toBe(1);
  });

  it("keeps the results when a load is refused and changes nothing", () => {
    const { timeline, results } = harness();
    keepTwo(results);
    const before = timeline.getState().replacements;
    // A clip that names a source that the load does not give.
    const refused = timeline
      .getState()
      .loadSequence([{ id: "c2", sourceId: "missing" }], [source("a")], []);
    expect(refused.ok).toBe(false);
    expect(timeline.getState().replacements).toBe(before);
    expect(results.getState().results.size).toBe(2);
  });

  it("removes all results at Clear Timeline, also when the timeline is already empty", () => {
    const { timeline, results } = harness();
    keepTwo(results);
    timeline.getState().clearTimeline();
    expect(timeline.getState().clips).toEqual([]);
    expect(results.getState().results.size).toBe(0);
    expect(results.getState().removals).toBe(1);

    keepTwo(results);
    timeline.getState().clearTimeline();
    expect(results.getState().results.size).toBe(0);
    expect(results.getState().removals).toBe(2);
  });

  it("keeps the results through each edit, Undo and Redo, also an Undo of Clear Timeline", () => {
    const { timeline, results } = harness();
    keepTwo(results);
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
    expect(results.getState().results.size).toBe(2);

    timeline.getState().clearTimeline();
    expect(results.getState().results.size).toBe(0);
    const { replacements } = timeline.getState();
    keepTwo(results);
    timeline.getState().undo();
    expect(timeline.getState().clips).not.toEqual([]);
    expect(timeline.getState().replacements).toBe(replacements);
    expect(results.getState().results.size).toBe(2);
  });

  it("keeps the result of a removed clip, so its Undo finds it again", () => {
    const { timeline, results } = harness();
    const media: RecognizedMedia = {
      path: "/b.mp4",
      size: 1,
      mtime: 2,
      probe: {
        formatNames: ["mov"],
        audio: { index: 1, codec: "aac", sampleRate: 48000, channels: 2 },
      },
    };
    timeline.getState().insertClips(1, [{ id: "c2", sourceId: "b" }], [source("b")]);
    const kept = result(recognizedAudioKey(media, undefined));
    results.getState().keep(kept, results.getState().removals);
    timeline.getState().removeClip(1);
    expect(timeline.getState().clips.map((clip) => clip.sourceId)).toEqual(["a"]);
    timeline.getState().undo();
    expect(timeline.getState().clips.map((clip) => clip.sourceId)).toEqual(["a", "b"]);
    expect(resultOfSource(results.getState().results, media, undefined)).toBe(kept);
  });

  it("stores nothing for a recognition that ends after a removal", () => {
    for (const event of ["clear", "load"] as const) {
      const { timeline, results } = harness();
      // The page reads the count when it makes the request.
      const removalsAtRequest = results.getState().removals;
      if (event === "clear") {
        timeline.getState().clearTimeline();
      } else {
        timeline
          .getState()
          .loadSequence([{ id: "c1", sourceId: "a" }], [source("a")], []);
      }
      expect(results.getState().keep(result(), removalsAtRequest), event).toBe(false);
      expect(results.getState().results.size, event).toBe(0);
    }
  });

  it("stops at the release of the rule", () => {
    const { timeline, results, stop } = harness();
    keepTwo(results);
    stop();
    timeline.getState().clearTimeline();
    expect(results.getState().results.size).toBe(2);
  });

  it("holds for the stores of the page", () => {
    const { keep, removals } = recognitionResultStore.getState();
    keep(result(), removals);
    expect(recognitionResultStore.getState().results.size).toBe(1);
    timelineStore.getState().clearTimeline();
    expect(recognitionResultStore.getState().results.size).toBe(0);
  });
});
