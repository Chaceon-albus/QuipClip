/**
 * The results of the recognitions of the session (ADR 091, "The results"): one for each key, their
 * replacement, and their removal by the open of a project file, the Continue of an autosave entry
 * and Clear Timeline, which all change `replacements` of the timeline store. Then the steps of the
 * history that the edits make, and what Undo of Clear Timeline brings back (ADR 095).
 */

import { describe, expect, it } from "vitest";
import { createTimelineStore, timelineStore } from "@/features/timeline/store";
import type { SequenceSource } from "@/features/timeline/sequence";
import type { Pts, SequenceSegment, TickCount } from "@/types/project";
import { editSubtitle } from "./edit";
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
  const results = createRecognitionResultStore(timeline);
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

    const held = [...results.getState().results];
    timeline.getState().clearTimeline();
    expect(results.getState().results.size).toBe(0);
    const { replacements } = timeline.getState();
    timeline.getState().undo();
    expect(timeline.getState().clips).not.toEqual([]);
    expect(timeline.getState().replacements).toBe(replacements);
    expect([...results.getState().results]).toEqual(held);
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

describe('the edits of the results (ADR 095, "Undo")', () => {
  /** A harness with the results of two keys, and with one line for each action. */
  function editing() {
    const h = harness();
    const { timeline, results } = h;
    const keep = (audioKey: string, text: string): SpeechRecognitionResult => {
      const kept = result(audioKey, text);
      expect(results.getState().keep(kept, results.getState().removals)).toBe(true);
      return kept;
    };
    keep("key-1", "one");
    keep("key-2", "two");
    return {
      ...h,
      keep,
      /** Gives the one cue of the result of `audioKey` the text, or deletes it. */
      edit: (audioKey: string, text: string | null): SpeechRecognitionResult => {
        const before = results.getState().results.get(audioKey);
        if (before === undefined) {
          throw new Error(`no result has the key ${audioKey}`);
        }
        const edit = editSubtitle(before, { startMs: 100, endMs: 900 }, text);
        if (edit.kind !== "edited") {
          throw new Error(`the edit gave ${edit.kind}`);
        }
        expect(results.getState().edit(before, edit.result)).toBe(true);
        return edit.result;
      },
      undo: () => {
        timeline.getState().undo();
      },
      redo: () => {
        timeline.getState().redo();
      },
      /** The text of the one cue of each result, or null for a result with no cue. */
      texts: () =>
        Object.fromEntries(
          [...results.getState().results].map(([key, { cues }]) => [
            key,
            cues.length === 0 ? null : cues[0].text,
          ]),
        ),
      steps: () => {
        const { nextUndo, nextRedo } = timeline.getState();
        return { nextUndo, nextRedo };
      },
    };
  }

  it("are steps of the timeline history, and Undo stores the same older object again", () => {
    const h = editing();
    const before = h.results.getState().results.get("key-1");
    const after = h.edit("key-1", "ONE");
    h.edit("key-2", null);
    expect(h.texts()).toEqual({ "key-1": "ONE", "key-2": null });
    expect(h.steps()).toEqual({ nextUndo: "outside", nextRedo: null });
    h.undo();
    expect(h.texts()).toEqual({ "key-1": "ONE", "key-2": "two" });
    h.undo();
    expect(h.results.getState().results.get("key-1")).toBe(before);
    expect(h.steps()).toEqual({ nextUndo: null, nextRedo: "outside" });
    h.redo();
    expect(h.results.getState().results.get("key-1")).toBe(after);
    h.redo();
    expect(h.texts()).toEqual({ "key-1": "ONE", "key-2": null });
  });

  it("go in one order with an edit of a segment, whose selection stays", () => {
    const h = editing();
    h.edit("key-1", "first");
    h.timeline.getState().renameSegment("s1", "Intro");
    h.edit("key-1", "second");
    h.timeline.getState().selectSegment("s1");
    const nameOf = () => h.timeline.getState().sequenceSegments[0].name ?? null;
    const selected = () => h.timeline.getState().selectedSegmentIds;

    h.undo();
    expect([h.texts()["key-1"], nameOf(), selected()]).toEqual([
      "first",
      "Intro",
      ["s1"],
    ]);
    h.undo();
    expect([h.texts()["key-1"], nameOf()]).toEqual(["first", null]);
    h.undo();
    expect([h.texts()["key-1"], nameOf()]).toEqual(["one", null]);
    h.redo();
    h.redo();
    expect([h.texts()["key-1"], nameOf()]).toEqual(["first", "Intro"]);
    h.redo();
    expect([h.texts()["key-1"], nameOf()]).toEqual(["second", "Intro"]);
  });

  it("change nothing when the result before the edit is not the stored one", () => {
    const h = editing();
    const old = h.results.getState().results.get("key-1");
    if (old === undefined) {
      throw new Error("the result is stored");
    }
    h.keep("key-1", "newer");
    const map = h.results.getState().results;
    expect(h.results.getState().edit(old, result("key-1", "edit"))).toBe(false);
    expect(h.results.getState().results).toBe(map);
    expect(h.steps().nextUndo).toBeNull();
  });

  it("leave the history when a recognition or an import stores another result of the key", () => {
    const h = editing();
    h.edit("key-1", "a");
    h.edit("key-2", "b");
    h.edit("key-1", "c");
    h.undo();
    h.keep("key-1", "newer");
    // Only the step of the other key is left.
    expect(h.steps()).toEqual({ nextUndo: "outside", nextRedo: null });
    h.undo();
    expect(h.texts()).toEqual({ "key-1": "newer", "key-2": "two" });
    expect(h.steps()).toEqual({ nextUndo: null, nextRedo: "outside" });
    h.redo();
    expect(h.texts()).toEqual({ "key-1": "newer", "key-2": "b" });
  });

  it("stay in the history when the store refuses a late result", () => {
    const h = editing();
    const { removals } = h.results.getState();
    h.timeline.getState().clearTimeline();
    h.undo();
    h.edit("key-1", "a");
    expect(h.results.getState().keep(result("key-1", "late"), removals)).toBe(false);
    h.undo();
    expect(h.texts()["key-1"]).toBe("one");
  });

  it("come back with Undo of Clear Timeline, and their own Undo works after it", () => {
    const h = editing();
    const edited = h.edit("key-1", "edited");
    const { removals } = h.results.getState();
    h.timeline.getState().clearTimeline();
    expect(h.texts()).toEqual({});
    h.undo();
    expect(h.timeline.getState().clips).toHaveLength(1);
    expect(h.results.getState().results.get("key-1")).toBe(edited);
    expect(h.texts()).toEqual({ "key-1": "edited", "key-2": "two" });
    h.undo();
    expect(h.texts()).toEqual({ "key-1": "one", "key-2": "two" });
    h.redo();
    h.redo();
    expect(h.texts()).toEqual({});
    expect(h.timeline.getState().clips).toHaveLength(0);
    // The clear and its Redo each stop a recognition that started before them.
    expect(h.results.getState().removals).toBe(removals + 2);
    h.undo();
    expect(h.texts()).toEqual({ "key-1": "edited", "key-2": "two" });
    expect(h.results.getState().removals).toBe(removals + 2);
  });

  it("keep a result that is newer than the clear, at its Undo and at its Redo", () => {
    const h = editing();
    h.edit("key-1", "edited");
    h.timeline.getState().clearTimeline();
    const newer = h.keep("key-1", "newer");
    h.undo();
    expect(h.results.getState().results.get("key-1")).toBe(newer);
    expect(h.texts()).toEqual({ "key-1": "newer", "key-2": "two" });
    // The step of the older result went, so Undo cannot write over the newer one.
    expect(h.steps()).toEqual({ nextUndo: null, nextRedo: "timeline" });
    h.redo();
    expect(h.timeline.getState().clips).toHaveLength(0);
    expect(h.texts()).toEqual({ "key-1": "newer" });
  });

  it("publish the clips and the results of an Undo of Clear Timeline in one step", () => {
    const h = editing();
    h.timeline.getState().clearTimeline();
    /** How many results are there at each change of the clips. */
    const seen: [number, number][] = [];
    h.timeline.subscribe((state, previous) => {
      if (state.clips !== previous.clips) {
        seen.push([state.clips.length, h.results.getState().results.size]);
      }
    });
    h.undo();
    expect(seen).toEqual([[1, 2]]);
  });

  it("come back after a Clear Timeline that found no clip", () => {
    const h = editing();
    h.edit("key-1", "edited");
    h.timeline.getState().removeClip(0);
    h.timeline.getState().clearTimeline();
    expect(h.texts()).toEqual({});
    h.undo();
    expect(h.texts()).toEqual({ "key-1": "edited", "key-2": "two" });
    h.undo();
    h.undo();
    expect(h.timeline.getState().clips).toHaveLength(1);
    expect(h.texts()["key-1"]).toBe("one");
  });

  it("go with the history at the load of another sequence, and their results do not come back", () => {
    const h = editing();
    h.edit("key-1", "edited");
    h.timeline
      .getState()
      .loadSequence([{ id: "c2", sourceId: "a" }], [source("a")], []);
    expect(h.steps()).toEqual({ nextUndo: null, nextRedo: null });
    h.undo();
    expect(h.texts()).toEqual({});
  });
});
