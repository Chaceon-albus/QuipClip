/**
 * The explicit segment edits (`editSegment`): the bounds and names that they take, the one change
 * and the one history entry of each edit, and the Undo and the Redo that only the owner of an edit
 * gets.
 */

import { describe, expect, it, vi } from "vitest";
import type { EditPoint, Pts, SequenceSegment, TickCount } from "@/types/project";
import type { SequenceSource } from "./sequence";
import { createTimelineStore } from "./store";
import type { SegmentEdit } from "./types";

const OWNER = "access-1";
const OTHER = "access-2";

/** The start of the second source: 2^53 + 1, which a JavaScript number cannot hold. */
const BIG_START = 9_007_199_254_740_993n;

const big = (offset: number): string => String(BIG_START + BigInt(offset));

function point(clipId: string, pts: string): EditPoint {
  return { clipId, pts: pts as Pts };
}

function source(id: string, start: string, end: string | null): SequenceSource {
  return {
    id,
    videoTimeBase: { n: 1, d: 1000 },
    videoStartPts: start as Pts,
    videoEndPts: end as Pts | null,
    videoDurationTicks: "10000" as TickCount,
    approximateDurationSeconds: 10,
  };
}

function segment(
  id: string,
  start: EditPoint,
  end: EditPoint,
  name?: string,
): SequenceSegment {
  return {
    id,
    inClipId: start.clipId,
    inPts: start.pts,
    outClipId: end.clipId,
    outPts: end.pts,
    ...(name === undefined ? {} : { name }),
  };
}

const S1 = segment("s1", point("c1", "1000"), point("c1", "2000"), "First");
/** A segment of a clip that is not on the sequence. */
const DORMANT = segment("dormant", point("gone", "0"), point("gone", "100"));
const S2 = segment("s2", point("c1", "3000"), point("c1", "4000"));
/** A segment that crosses the junction of the first two clips. */
const S3 = segment("s3", point("c1", "8000"), point("c2", big(500)));
/** A segment on the clip with no known end. */
const OPEN = segment("open", point("c3", "1000"), point("c3", "2000"));

/** Two clips with known ends, and a third one with no known end for `openEnd`. */
function harness(
  options: { openEnd?: boolean; selectedSegmentIds?: readonly string[] } = {},
) {
  let count = 0;
  const generateId = vi.fn(() => `new-${++count}`);
  const openEnd = options.openEnd === true;
  const store = createTimelineStore(
    { generateId },
    {
      clips: [
        { id: "c1", sourceId: "A" },
        { id: "c2", sourceId: "B" },
        ...(openEnd ? [{ id: "c3", sourceId: "C" }] : []),
      ],
      sequenceSources: {
        A: source("A", "0", "10000"),
        B: source("B", big(0), big(10000)),
        C: source("C", "0", null),
      },
      sequenceSegments: [S1, DORMANT, S2, S3, ...(openEnd ? [OPEN] : [])],
      attachedClipId: "c1",
      generation: 1,
      selectedSegmentIds: options.selectedSegmentIds ?? [],
    },
  );
  return {
    store,
    generateId,
    edit: (edit: SegmentEdit, owner = OWNER) =>
      store.getState().editSegment(owner, edit),
    ids: () => store.getState().sequenceSegments.map((each) => each.id),
    find: (id: string) =>
      store.getState().sequenceSegments.find((each) => each.id === id),
    /** Counts the changes of the state from now on. */
    changes: () => {
      const listener = vi.fn();
      store.subscribe(listener);
      return listener;
    },
  };
}

const CREATE: SegmentEdit = {
  action: "create",
  start: point("c1", "5000"),
  end: point("c1", "6000"),
};

const UNAVAILABLE = { ok: false, error: "historyUnavailable" };

describe("editSegment create", () => {
  it("appends a segment that ends at the end of the last clip, as one step", () => {
    const h = harness({ selectedSegmentIds: ["s2"] });
    const listener = h.changes();
    expect(
      h.edit({
        action: "create",
        start: point("c2", big(9000)),
        end: point("c2", big(10000)),
        name: "Tail",
      }),
    ).toEqual({ ok: true, changed: true, segmentId: "new-1" });

    expect(listener).toHaveBeenCalledTimes(1);
    expect(h.ids()).toEqual(["s1", "dormant", "s2", "s3", "new-1"]);
    expect(h.find("new-1")).toEqual(
      segment("new-1", point("c2", big(9000)), point("c2", big(10000)), "Tail"),
    );
    const state = h.store.getState();
    expect(state.segments.map((each) => each.id)).toContain("new-1");
    expect(state.selectedSegmentIds).toEqual(["s2"]);

    state.undo();
    expect(h.ids()).toEqual(["s1", "dormant", "s2", "s3"]);
    expect(h.store.getState().canUndo).toBe(false);
  });

  it("keeps each PTS above 2^53 exact, for a segment of one tick", () => {
    const h = harness();
    h.edit({
      action: "create",
      start: point("c2", big(2)),
      end: point("c2", big(3)),
    });
    expect(h.find("new-1")).toMatchObject({
      inPts: "9007199254740995",
      outPts: "9007199254740996",
    });
  });

  it("takes a segment across a junction", () => {
    const h = harness();
    expect(
      h.edit({
        action: "create",
        start: point("c1", "9999"),
        end: point("c2", big(1)),
      }),
    ).toMatchObject({ ok: true, changed: true });
  });

  it("never takes an identifier from the caller", () => {
    const h = harness();
    expect(h.edit({ ...CREATE, id: "mine" } as SegmentEdit)).toMatchObject({
      segmentId: "new-1",
    });
    expect(h.ids()).not.toContain("mine");
  });

  it.each<[string, EditPoint, EditPoint, string?]>([
    ["a PTS with a leading zero", point("c1", "01"), point("c1", "10")],
    ["a PTS that is no integer", point("c1", "1"), point("c1", "10.5")],
    ["an Out before the In", point("c1", "20"), point("c1", "10")],
    ["an empty range", point("c1", "10"), point("c1", "10")],
    ["an Out one tick before a large In", point("c2", big(3)), point("c2", big(2))],
    ["an In before the start of the clip", point("c1", "-1"), point("c1", "10")],
    ["an Out after the end of the clip", point("c1", "10"), point("c1", "10001")],
    ["an In at the end of a clip", point("c1", "10000"), point("c2", big(10))],
    ["an Out at the start of a clip", point("c1", "10"), point("c2", big(0))],
    ["clips in the wrong order", point("c2", big(10)), point("c1", "10")],
    ["an unknown clip", point("nope", "10"), point("nope", "20")],
    ["a clip that is not on the sequence", point("gone", "10"), point("gone", "20")],
    ["a clip with no known end", point("c3", "10"), point("c3", "20")],
    ["an Out on a clip with no known end", point("c1", "10"), point("c3", "20")],
    ["an empty name", point("c1", "10"), point("c1", "20"), ""],
    ["a name with a line break", point("c1", "10"), point("c1", "20"), "a\nb"],
  ])("refuses %s, with no change", (_case, start, end, name) => {
    const h = harness({ openEnd: true });
    h.store.getState().renameSegment("s1", "Renamed");
    h.store.getState().undo();
    const before = h.store.getState();
    expect(before.canRedo).toBe(true);

    expect(h.edit({ action: "create", start, end, name })).toEqual({
      ok: false,
      error: "invalidEdit",
    });
    // The same state object: no write, no history entry, and the step of Redo stays.
    expect(h.store.getState()).toBe(before);
    expect(h.generateId).not.toHaveBeenCalled();
    before.redo();
    expect(h.find("s1")?.name).toBe("Renamed");
  });

  it("refuses an empty owner", () => {
    const h = harness();
    expect(h.edit(CREATE, "")).toEqual({ ok: false, error: "invalidEdit" });
    expect(h.store.getState().canUndo).toBe(false);
  });
});

describe("editSegment update", () => {
  it("moves both bounds and renames in one step, and keeps the id, the order and the selection", () => {
    const h = harness({ selectedSegmentIds: ["s1", "s2"] });
    const listener = h.changes();
    expect(
      h.edit({
        action: "update",
        segmentId: "s2",
        start: point("c2", big(100)),
        end: point("c2", big(10000)),
        name: "Moved",
      }),
    ).toEqual({ ok: true, changed: true, segmentId: "s2" });

    expect(listener).toHaveBeenCalledTimes(1);
    expect(h.store.getState().sequenceSegments).toEqual([
      S1,
      DORMANT,
      segment("s2", point("c2", big(100)), point("c2", big(10000)), "Moved"),
      S3,
    ]);
    expect(h.store.getState().selectedSegmentIds).toEqual(["s1", "s2"]);
    h.store.getState().undo();
    expect(h.store.getState().sequenceSegments).toEqual([S1, DORMANT, S2, S3]);
    expect(h.store.getState().canUndo).toBe(false);
  });

  it("keeps the name when it moves one bound, and removes the name for null", () => {
    const h = harness();
    h.edit({ action: "update", segmentId: "s1", end: point("c1", "2500") });
    expect(h.find("s1")).toEqual({ ...S1, outPts: "2500" });
    h.edit({ action: "update", segmentId: "s1", name: null });
    expect(h.find("s1")).not.toHaveProperty("name");
  });

  it.each<[string, SegmentEdit]>([
    ["no field", { action: "update", segmentId: "s1" }],
    [
      "the values that the segment has",
      {
        action: "update",
        segmentId: "s1",
        start: point("c1", "1000"),
        end: point("c1", "2000"),
        name: "First",
      },
    ],
    ["null for no name", { action: "update", segmentId: "s2", name: null }],
  ])("changes nothing for %s", (_case, edit) => {
    const h = harness();
    const before = h.store.getState();
    expect(h.edit(edit)).toMatchObject({ ok: true, changed: false });
    expect(h.store.getState()).toBe(before);
  });

  it("refuses the whole edit when one part is not valid", () => {
    const h = harness();
    const before = h.store.getState();
    for (const edit of [
      { start: point("c1", "2000") },
      { start: point("c1", "1500"), name: " edge" },
      { end: point("c2", big(0)), name: "Good" },
    ]) {
      expect(h.edit({ action: "update", segmentId: "s1", ...edit })).toEqual({
        ok: false,
        error: "invalidEdit",
      });
    }
    expect(h.store.getState()).toBe(before);
  });

  it("renames a segment on a clip with no known end, and does not move its bounds", () => {
    const h = harness({ openEnd: true });
    expect(
      h.edit({ action: "update", segmentId: "open", end: point("c3", "3000") }),
    ).toEqual({ ok: false, error: "invalidEdit" });
    expect(
      h.edit({
        action: "update",
        segmentId: "open",
        start: point("c3", "1000"),
        name: "Open",
      }),
    ).toMatchObject({ ok: true, changed: true });
    expect(h.find("open")).toEqual({ ...OPEN, name: "Open" });
  });
});

describe("editSegment delete and reorder", () => {
  it("deletes one segment and takes only that segment from the selection", () => {
    const h = harness({ selectedSegmentIds: ["s1", "s3"] });
    const listener = h.changes();
    expect(h.edit({ action: "delete", segmentId: "s1" })).toEqual({
      ok: true,
      changed: true,
      segmentId: "s1",
    });
    expect(listener).toHaveBeenCalledTimes(1);
    expect(h.store.getState().sequenceSegments).toEqual([DORMANT, S2, S3]);
    expect(h.store.getState()).toMatchObject({
      selectedSegmentIds: ["s3"],
      currentSegmentId: "s3",
    });
  });

  it("reorders the segments of the export and keeps the place of the others", () => {
    const h = harness({ selectedSegmentIds: ["s1", "s3"] });
    const listener = h.changes();
    expect(h.edit({ action: "reorder", segmentIds: ["s3", "s1", "s2"] })).toEqual({
      ok: true,
      changed: true,
    });
    expect(listener).toHaveBeenCalledTimes(1);
    expect(h.ids()).toEqual(["s3", "dormant", "s1", "s2"]);
    expect(h.store.getState().selectedSegmentIds).toEqual(["s3", "s1"]);
    expect(h.edit({ action: "undo" })).toEqual({ ok: true, changed: true });
    expect(h.ids()).toEqual(["s1", "dormant", "s2", "s3"]);
    expect(h.store.getState().selectedSegmentIds).toEqual(["s1", "s3"]);
  });

  it.each<[string, SegmentEdit, object]>([
    [
      "the order that the array has",
      { action: "reorder", segmentIds: ["s1", "s2", "s3"] },
      { ok: true, changed: false },
    ],
    [
      "an order with a segment missing",
      { action: "reorder", segmentIds: ["s2", "s1"] },
      { ok: false, error: "invalidEdit" },
    ],
    [
      "an order with a segment two times",
      { action: "reorder", segmentIds: ["s2", "s1", "s1"] },
      { ok: false, error: "invalidEdit" },
    ],
    [
      "an order with a segment that is not live",
      { action: "reorder", segmentIds: ["s2", "s1", "s3", "dormant"] },
      { ok: false, error: "segmentNotFound" },
    ],
    [
      "the update of a segment that is not live",
      { action: "update", segmentId: "dormant", name: "Name" },
      { ok: false, error: "segmentNotFound" },
    ],
    [
      "the delete of a segment that is not live",
      { action: "delete", segmentId: "dormant" },
      { ok: false, error: "segmentNotFound" },
    ],
    [
      "the delete of an unknown segment",
      { action: "delete", segmentId: "nope" },
      { ok: false, error: "segmentNotFound" },
    ],
  ])("changes nothing for %s", (_case, edit, result) => {
    const h = harness();
    const before = h.store.getState();
    expect(h.edit(edit)).toEqual(result);
    expect(h.store.getState()).toBe(before);
  });
});

describe("editSegment undo and redo", () => {
  it("steps through the edits of the owner, one change each", () => {
    const h = harness();
    h.edit({ action: "update", segmentId: "s1", name: "One" });
    h.edit({ action: "delete", segmentId: "s2" });
    const listener = h.changes();

    expect(h.edit({ action: "undo" })).toEqual({ ok: true, changed: true });
    expect(listener).toHaveBeenCalledTimes(1);
    expect(h.ids()).toEqual(["s1", "dormant", "s2", "s3"]);
    expect(h.find("s1")?.name).toBe("One");
    expect(h.edit({ action: "undo" })).toEqual({ ok: true, changed: true });
    expect(h.find("s1")?.name).toBe("First");
    expect(h.edit({ action: "undo" })).toEqual(UNAVAILABLE);

    expect(h.edit({ action: "redo" })).toEqual({ ok: true, changed: true });
    expect(h.edit({ action: "redo" })).toEqual({ ok: true, changed: true });
    expect(h.ids()).toEqual(["s1", "dormant", "s3"]);
    expect(h.find("s1")?.name).toBe("One");
    expect(h.edit({ action: "redo" })).toEqual(UNAVAILABLE);
  });

  it("refuses the edit of another owner in both directions", () => {
    const h = harness();
    h.edit(CREATE);
    const edited = h.store.getState();
    expect(h.edit({ action: "undo" }, OTHER)).toEqual(UNAVAILABLE);
    expect(h.store.getState()).toBe(edited);

    h.edit({ action: "undo" });
    const undone = h.store.getState();
    expect(h.edit({ action: "redo" }, OTHER)).toEqual(UNAVAILABLE);
    expect(h.store.getState()).toBe(undone);
  });

  it("never passes an edit of the user", () => {
    const h = harness();
    h.edit(CREATE);
    h.store.getState().renameSegment("s1", "User");
    expect(h.edit({ action: "undo" })).toEqual(UNAVAILABLE);
    expect(h.find("s1")?.name).toBe("User");

    // The step of the user is now the next step of Redo, and the edit of the owner is on top.
    h.store.getState().undo();
    expect(h.edit({ action: "redo" })).toEqual(UNAVAILABLE);
    expect(h.edit({ action: "undo" })).toEqual({ ok: true, changed: true });
    expect(h.ids()).not.toContain("new-1");
  });

  it("refuses a null owner, which cannot step through the edits of the user", () => {
    const h = harness();
    const noOwner = null as unknown as string;
    const invalid = { ok: false, error: "invalidEdit" };
    h.store.getState().renameSegment("s1", "User");
    const edited = h.store.getState();
    expect(h.edit({ action: "undo" }, noOwner)).toEqual(invalid);
    expect(h.store.getState()).toBe(edited);

    // The step stays with the user, in both directions.
    h.store.getState().undo();
    expect(h.find("s1")?.name).toBe("First");
    const undone = h.store.getState();
    expect(h.edit({ action: "redo" }, noOwner)).toEqual(invalid);
    expect(h.store.getState()).toBe(undone);
    h.store.getState().redo();
    expect(h.find("s1")?.name).toBe("User");
  });

  it("never runs an outside step", () => {
    const h = harness();
    const step = { tag: "tag", undo: vi.fn(), redo: vi.fn() };
    h.edit(CREATE);
    h.store.getState().addOutsideStep(step);
    expect(h.edit({ action: "undo" })).toEqual(UNAVAILABLE);
    h.store.getState().undo();
    expect(h.edit({ action: "redo" })).toEqual(UNAVAILABLE);
    expect(step.undo).toHaveBeenCalledTimes(1);
    expect(step.redo).not.toHaveBeenCalled();
  });

  it("lets the user undo and redo the edit, and the owner keeps it", () => {
    const h = harness();
    h.edit(CREATE);
    h.store.getState().undo();
    expect(h.ids()).not.toContain("new-1");
    expect(h.edit({ action: "redo" })).toEqual({ ok: true, changed: true });
    expect(h.ids()).toContain("new-1");

    h.edit({ action: "undo" });
    h.store.getState().redo();
    expect(h.ids()).toContain("new-1");
    expect(h.edit({ action: "undo" })).toEqual({ ok: true, changed: true });
    expect(h.ids()).not.toContain("new-1");
  });

  it("keeps the selection that the user made after the edit", () => {
    const h = harness({ selectedSegmentIds: ["s1"] });
    h.edit(CREATE);
    h.store.getState().selectSegment("s2");
    h.edit({ action: "undo" });
    expect(h.store.getState().currentSegmentId).toBe("s2");

    h.edit({ action: "redo" });
    h.store.getState().selectSegment("new-1");
    h.edit({ action: "undo" });
    // The selected segment left the timeline with the Undo.
    expect(h.store.getState().selectedSegmentIds).toEqual([]);
  });

  it("does not show the owner in the state", () => {
    const h = harness();
    h.edit(CREATE);
    h.edit({ action: "undo" });
    const text = JSON.stringify(h.store.getState(), (_key, value: unknown) =>
      typeof value === "bigint" ? String(value) : value,
    );
    expect(text).not.toContain(OWNER);
  });
});

describe("editSegment and work in progress", () => {
  it.each<SegmentEdit>([
    CREATE,
    { action: "update", segmentId: "s1", name: "Name" },
    { action: "delete", segmentId: "s1" },
    { action: "reorder", segmentIds: ["s2", "s1", "s3"] },
    { action: "undo" },
    { action: "redo" },
  ])("refuses $action while an In is pending", (edit) => {
    const h = harness();
    h.edit(CREATE);
    h.edit({ action: "update", segmentId: "s2", name: "Two" });
    h.edit({ action: "undo" });
    h.store.getState().markIn("7000" as Pts);
    const before = h.store.getState();
    expect(before.pendingIn).toEqual(point("c1", "7000"));

    expect(h.edit(edit)).toEqual({ ok: false, error: "busy" });
    expect(h.store.getState()).toBe(before);
  });

  it("leaves a step that holds a pending In to the user", () => {
    const h = harness();
    h.edit(CREATE);
    h.store.getState().markIn("7000" as Pts);
    h.store.getState().undo();
    expect(h.store.getState().pendingIn).toBeNull();

    expect(h.edit({ action: "redo" })).toEqual(UNAVAILABLE);
    h.store.getState().redo();
    expect(h.store.getState().pendingIn).toEqual(point("c1", "7000"));
  });

  it("refuses an edit from a listener of a clear", () => {
    const h = harness();
    const results: unknown[] = [];
    const stop = h.store.subscribe((state, previous) => {
      if (state.replacements !== previous.replacements) {
        results.push(h.edit(CREATE));
      }
    });
    h.store.getState().clearTimeline();
    stop();
    expect(results).toEqual([{ ok: false, error: "busy" }]);
    h.store.getState().undo();
    expect(h.ids()).toEqual(["s1", "dormant", "s2", "s3"]);
  });
});
