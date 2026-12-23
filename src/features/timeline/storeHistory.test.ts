/**
 * The steps of the history that another part of the page owns (ADR 095): their order with the edits
 * of the timeline, what they leave alone, their removal, and the changes that join a Clear Timeline.
 */

import { describe, expect, it, vi } from "vitest";
import type { Pts, SequenceSegment, TickCount } from "@/types/project";
import type { SequenceSource } from "./sequence";
import { createTimelineStore } from "./store";
import type { OutsideStep, TimelineState } from "./types";

const pts = (value: string) => value as Pts;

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

function segment(id: string, inPts: string, outPts: string): SequenceSegment {
  return {
    id,
    inClipId: "c1",
    inPts: pts(inPts),
    outClipId: "c1",
    outPts: pts(outPts),
  };
}

/** A store with one clip and two segments, and the log of the outside changes. */
function harness() {
  let next = 0;
  const store = createTimelineStore({ generateId: () => `id-${++next}` });
  store
    .getState()
    .loadSequence(
      [{ id: "c1", sourceId: "A" }],
      [source("A")],
      [segment("s1", "1000", "2000"), segment("s2", "3000", "4000")],
    );
  const calls: string[] = [];
  const step = (name: string, tag = "tag"): OutsideStep => ({
    tag,
    undo: () => calls.push(`undo ${name}`),
    redo: () => calls.push(`redo ${name}`),
  });
  return {
    store,
    calls,
    step,
    add: (name: string, tag?: string) => {
      store.getState().addOutsideStep(step(name, tag));
    },
    rename: (name: string) => {
      store.getState().renameSegment("s1", name);
    },
    nameOf: (id: string) =>
      store.getState().sequenceSegments.find((each) => each.id === id)?.name ?? null,
    undo: () => {
      store.getState().undo();
    },
    redo: () => {
      store.getState().redo();
    },
    history: () => {
      const { canUndo, canRedo, nextUndo, nextRedo } = store.getState();
      return { canUndo, canRedo, nextUndo, nextRedo };
    },
  };
}

type Harness = ReturnType<typeof harness>;

const NO_HISTORY = { canUndo: false, canRedo: false, nextUndo: null, nextRedo: null };

/** The state without the four fields of the history. */
function timelineOf(state: TimelineState): unknown {
  return { ...state, ...NO_HISTORY };
}

describe("an outside step", () => {
  it("runs in one order with the edits of the timeline", () => {
    const h = harness();
    h.add("a");
    h.rename("one");
    h.add("b");
    expect(h.history()).toEqual({
      canUndo: true,
      canRedo: false,
      nextUndo: "outside",
      nextRedo: null,
    });
    // The owner made the change before it added the step.
    expect(h.calls).toEqual([]);

    h.undo();
    expect(h.calls).toEqual(["undo b"]);
    expect(h.nameOf("s1")).toBe("one");
    expect(h.history()).toMatchObject({ nextUndo: "timeline", nextRedo: "outside" });
    h.undo();
    expect(h.calls).toEqual(["undo b"]);
    expect(h.nameOf("s1")).toBeNull();
    expect(h.history()).toMatchObject({ nextUndo: "outside", nextRedo: "timeline" });
    h.undo();
    expect(h.calls).toEqual(["undo b", "undo a"]);
    expect(h.history()).toEqual({
      canUndo: false,
      canRedo: true,
      nextUndo: null,
      nextRedo: "outside",
    });
    h.undo();
    expect(h.calls).toHaveLength(2);

    h.redo();
    h.redo();
    expect(h.calls).toEqual(["undo b", "undo a", "redo a"]);
    expect(h.nameOf("s1")).toBe("one");
    h.redo();
    expect(h.calls).toEqual(["undo b", "undo a", "redo a", "redo b"]);
    expect(h.history()).toMatchObject({ canRedo: false, nextUndo: "outside" });
  });

  it("changes nothing of the timeline, also at its Undo and its Redo", () => {
    const h = harness();
    h.store.getState().selectSegment("s2");
    const before = timelineOf(h.store.getState());
    h.add("a");
    expect(timelineOf(h.store.getState())).toEqual(before);
    // A selection that the user makes later stays too, because the step holds none.
    h.store.getState().selectAllSegments();
    const selected = timelineOf(h.store.getState());
    h.undo();
    expect(timelineOf(h.store.getState())).toEqual(selected);
    h.redo();
    expect(timelineOf(h.store.getState())).toEqual(selected);

    h.store.getState().finishSegment(null);
    h.store.getState().markIn(pts("5000"));
    expect(h.store.getState().pendingIn).not.toBeNull();
    const pending = timelineOf(h.store.getState());
    h.undo();
    h.redo();
    expect(timelineOf(h.store.getState())).toEqual(pending);
  });

  it("removes the steps of Redo, and an edit of the timeline removes an outside step there", () => {
    const h = harness();
    h.rename("one");
    h.undo();
    h.add("a");
    expect(h.history()).toMatchObject({ canRedo: false, nextRedo: null });
    h.redo();
    expect(h.nameOf("s1")).toBeNull();

    h.undo();
    expect(h.history()).toMatchObject({ nextRedo: "outside" });
    h.rename("two");
    expect(h.history()).toMatchObject({ canRedo: false, nextRedo: null });
    h.redo();
    expect(h.calls).toEqual(["undo a"]);
  });

  it.each<readonly [string, (h: Harness) => void]>([
    ["another file", (h) => h.store.getState().showOnlySource(source("B"))],
    ["no file", (h) => h.store.getState().showOnlySource(null)],
    [
      "a load",
      (h) => {
        h.store
          .getState()
          .loadSequence([{ id: "c2", sourceId: "A" }], [source("A")], []);
      },
    ],
    ["a reset", (h) => h.store.getState().reset()],
  ])("goes with the history at %s", (_name, drop) => {
    const h = harness();
    h.add("a");
    h.add("b");
    h.undo();
    drop(h);
    expect(h.history()).toEqual(NO_HISTORY);
    h.undo();
    h.redo();
    expect(h.calls).toEqual(["undo b"]);
  });
});

describe("removeOutsideSteps", () => {
  it("removes the steps of one tag from Undo and from Redo, and keeps the order of the rest", () => {
    const h = harness();
    h.add("a1", "a");
    h.rename("one");
    h.add("b1", "b");
    h.add("a2", "a");
    h.add("b2", "b");
    h.add("a3", "a");
    h.undo();
    h.undo();
    expect(h.calls).toEqual(["undo a3", "undo b2"]);
    h.calls.length = 0;

    h.store.getState().removeOutsideSteps("a");
    expect(h.history()).toEqual({
      canUndo: true,
      canRedo: true,
      nextUndo: "outside",
      nextRedo: "outside",
    });
    h.undo();
    h.undo();
    expect(h.calls).toEqual(["undo b1"]);
    expect(h.nameOf("s1")).toBeNull();
    expect(h.history()).toMatchObject({ canUndo: false, nextUndo: null });
    h.redo();
    h.redo();
    h.redo();
    expect(h.calls).toEqual(["undo b1", "redo b1", "redo b2"]);
    expect(h.nameOf("s1")).toBe("one");
    expect(h.history()).toMatchObject({ canRedo: false, nextRedo: null });
  });

  it("says that nothing is left after the last step went", () => {
    const h = harness();
    h.add("a1", "a");
    h.add("a2", "a");
    h.undo();
    h.store.getState().removeOutsideSteps("a");
    expect(h.history()).toEqual(NO_HISTORY);
  });

  it("publishes nothing for a tag with no step", () => {
    const h = harness();
    h.add("a1", "a");
    const listener = vi.fn();
    h.store.subscribe(listener);
    h.store.getState().removeOutsideSteps("b");
    expect(listener).not.toHaveBeenCalled();
  });
});

describe("a change that joins a Clear Timeline", () => {
  /** Joins a change to each clear and each load, as the results of the recognitions do. */
  function joining() {
    const h = harness();
    /** The number of the clips at each call of the change. */
    const clipsAtCall: number[] = [];
    h.store.subscribe((state, previous) => {
      if (state.replacements !== previous.replacements) {
        const { undo, redo } = h.step("join");
        const note = () => clipsAtCall.push(h.store.getState().clips.length);
        h.store.getState().joinClear({
          undo: () => {
            note();
            undo();
          },
          redo: () => {
            note();
            redo();
          },
        });
      }
    });
    return { ...h, clipsAtCall };
  }

  it("is taken back before the clips return, and made again after they went", () => {
    const h = joining();
    h.store.getState().clearTimeline();
    expect(h.calls).toEqual([]);
    const { replacements } = h.store.getState();
    // One step holds the clear and the change that joined it.
    h.undo();
    expect(h.calls).toEqual(["undo join"]);
    expect(h.store.getState().clips).toHaveLength(1);
    expect(h.history()).toMatchObject({ canUndo: false, nextRedo: "timeline" });
    h.redo();
    expect(h.calls).toEqual(["undo join", "redo join"]);
    expect(h.store.getState().clips).toHaveLength(0);
    expect(h.store.getState().replacements).toBe(replacements);
    h.undo();
    expect(h.calls).toEqual(["undo join", "redo join", "undo join"]);
    expect(h.clipsAtCall).toEqual([0, 0, 0]);
  });

  it("gets a step also when the clear finds no clip and no segment", () => {
    const h = joining();
    h.store.getState().removeClip(0);
    h.store.getState().clearTimeline();
    expect(h.store.getState().clips).toHaveLength(0);
    h.undo();
    expect(h.calls).toEqual(["undo join"]);
    expect(h.store.getState().clips).toHaveLength(0);
    h.undo();
    expect(h.store.getState().clips).toHaveLength(1);
    expect(h.history()).toMatchObject({ canUndo: false });
    h.redo();
    h.redo();
    expect(h.calls).toEqual(["undo join", "redo join"]);
  });

  it("is the only reason for a step of a clear that finds nothing", () => {
    const h = harness();
    h.store.getState().removeClip(0);
    h.store.getState().clearTimeline();
    // The Undo is that of the removal of the clip.
    h.undo();
    expect(h.store.getState().clips).toHaveLength(1);
    expect(h.history()).toMatchObject({ canUndo: false });
  });

  it("does nothing at a load, at another edit, and while no clear runs", () => {
    const h = joining();
    h.store.getState().loadSequence([{ id: "c2", sourceId: "A" }], [source("A")], []);
    h.store.getState().joinClear(h.step("late"));
    expect(h.history()).toEqual(NO_HISTORY);
    h.store.getState().removeClip(0);
    h.undo();
    h.redo();
    expect(h.calls).toEqual([]);
  });

  it("stays when the steps of a tag go", () => {
    const h = joining();
    h.add("a");
    h.store.getState().clearTimeline();
    h.store.getState().removeOutsideSteps("tag");
    h.undo();
    expect(h.calls).toEqual(["undo join"]);
    expect(h.history()).toMatchObject({ canUndo: false });
  });
});
