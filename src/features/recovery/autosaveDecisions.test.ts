import { describe, expect, it } from "vitest";
import {
  chooseOpenEntry,
  filterMatchEntries,
  isOnThisVersion,
  matchContinueAction,
  newestFirst,
  restoresExpectedEntry,
  type OpenEntryInput,
} from "./autosaveDecisions";
import type {
  AutosaveEntrySummary,
  AutosaveFindResult,
  AutosaveMatchedEntry,
} from "./autosaveTypes";

const FILE = "/cuts/stream.qcproj";
/** The revision that `load_project` answered. */
const NOW = "1".repeat(64);
/** The revision of another version of the file. */
const OLD = "2".repeat(64);
const PROJECT = "00000000000000aa";

/** An entry of FILE, not saved, on the version that the load read, written at `time`. */
function entry(
  id: string,
  time: number,
  overrides: Partial<AutosaveEntrySummary> = {},
): AutosaveEntrySummary {
  return {
    id: id.padStart(16, "0"),
    writtenAtMs: time,
    file: FILE,
    fileRevision: NOW,
    proposedPath: null,
    saved: false,
    segmentCount: 1,
    sourcePaths: ["/media/a.mp4"],
    ...overrides,
  };
}

function found(entries: AutosaveEntrySummary[]): AutosaveFindResult {
  return { owner: true, status: "done", entries };
}

function input(
  entries: AutosaveEntrySummary[],
  overrides: Partial<OpenEntryInput> = {},
): OpenEntryInput {
  return {
    find: found(entries),
    revision: NOW,
    projectEntry: PROJECT,
    isDiscarded: () => false,
    dontSave: false,
    declined: null,
    ...overrides,
  };
}

describe("on this version", () => {
  it("compares the revision of the entry with the revision of the load", () => {
    expect(isOnThisVersion(entry("1", 1), NOW)).toBe(true);
    expect(isOnThisVersion(entry("1", 1, { fileRevision: OLD }), NOW)).toBe(false);
    expect(
      isOnThisVersion(entry("1", 1, { file: null, fileRevision: null }), NOW),
    ).toBe(false);
  });

  it("orders the entries by time, the newest first, and keeps the order for equal times", () => {
    const a = entry("a", 5);
    const b = entry("b", 9);
    const c = entry("c", 5);
    expect(newestFirst([a, b, c]).map((e) => e.id)).toEqual([b.id, a.id, c.id]);
  });
});

describe("the choice of step 4 (ADR 089, The open of a project file)", () => {
  it("rule 1: asks about the newest entry that is not saved, on this version, and not the entry of the project", () => {
    const older = entry("1", 10);
    const newer = entry("2", 20);
    const project = entry(PROJECT, 30);
    const saved = entry("3", 40, { saved: true });
    const otherVersion = entry("4", 50, { fileRevision: OLD });
    expect(
      chooseOpenEntry(input([otherVersion, saved, project, older, newer])),
    ).toEqual({
      kind: "ask",
      entry: newer,
    });
  });

  it("rule 1 leaves out a discarded entry, even when the answer still lists it", () => {
    const discarded = entry("2", 20);
    const kept = entry("1", 10);
    expect(
      chooseOpenEntry(
        input([discarded, kept], { isDiscarded: (id) => id === discarded.id }),
      ),
    ).toEqual({ kind: "ask", entry: kept });
    expect(
      chooseOpenEntry(input([discarded], { isDiscarded: (id) => id === discarded.id })),
    ).toEqual({ kind: "new" });
  });

  it("after Open Saved File, leaves that entry out and decides with rules 2 to 4 only", () => {
    const declined = entry("2", 20);
    const another = entry("1", 10);
    const saved = entry("3", 5, { saved: true });
    expect(
      chooseOpenEntry(input([declined, another, saved], { declined: declined.id })),
    ).toEqual({ kind: "choose", id: saved.id, rule: 3 });
    expect(
      chooseOpenEntry(input([declined, another], { declined: declined.id })),
    ).toEqual({ kind: "new" });
    // The declined entry is never chosen, also when it is saved.
    const declinedSaved = entry("4", 30, { saved: true });
    expect(
      chooseOpenEntry(input([declinedSaved], { declined: declinedSaved.id })),
    ).toEqual({ kind: "new" });
  });

  it("rule 2: chooses the entry of the project when it is in the answer and on this version", () => {
    const project = entry(PROJECT, 30);
    const saved = entry("3", 40, { saved: true });
    expect(chooseOpenEntry(input([saved, project]))).toEqual({
      kind: "choose",
      id: PROJECT,
      rule: 2,
    });
    expect(chooseOpenEntry(input([entry(PROJECT, 30, { saved: true })]))).toEqual({
      kind: "choose",
      id: PROJECT,
      rule: 2,
    });
  });

  it("rule 2 does not hold for the entry of the project on another version", () => {
    const project = entry(PROJECT, 30, { fileRevision: OLD });
    const saved = entry("3", 10, { saved: true });
    expect(chooseOpenEntry(input([project, saved]))).toEqual({
      kind: "choose",
      id: saved.id,
      rule: 3,
    });
  });

  it("after Don't Save, leaves out the entry of the project", () => {
    const project = entry(PROJECT, 30, { saved: true });
    expect(chooseOpenEntry(input([project], { dontSave: true }))).toEqual({
      kind: "new",
    });
    const saved = entry("3", 10, { saved: true });
    expect(chooseOpenEntry(input([project, saved], { dontSave: true }))).toEqual({
      kind: "choose",
      id: saved.id,
      rule: 3,
    });
  });

  it("rule 3: chooses the newest saved entry on this version", () => {
    const old = entry("1", 10, { saved: true });
    const newest = entry("2", 20, { saved: true });
    const otherVersion = entry("3", 30, { saved: true, fileRevision: OLD });
    expect(chooseOpenEntry(input([old, otherVersion, newest]))).toEqual({
      kind: "choose",
      id: newest.id,
      rule: 3,
    });
  });

  it("rule 4: a new id when no entry is on this version, or with no entry", () => {
    expect(chooseOpenEntry(input([]))).toEqual({ kind: "new" });
    expect(
      chooseOpenEntry(
        input([
          entry("1", 10, { fileRevision: OLD }),
          entry("2", 20, { fileRevision: OLD, saved: true }),
        ]),
      ),
    ).toEqual({ kind: "new" });
  });

  it("rule 4: a new id when the command failed, also with the entries that it got, and for a process that is not the owner", () => {
    const unsaved = entry("1", 10);
    expect(
      chooseOpenEntry(
        input([], {
          find: { owner: true, status: "failed", entries: [unsaved] },
        }),
      ),
    ).toEqual({ kind: "new" });
    expect(
      chooseOpenEntry(
        input([], { find: { owner: false, status: "notOwner", entries: [] } }),
      ),
    ).toEqual({ kind: "new" });
    expect(
      chooseOpenEntry(
        input([], { find: { owner: false, status: "staleSession", entries: [] } }),
      ),
    ).toEqual({ kind: "new" });
  });
});

describe("the expected entry of an open that the match prompt started", () => {
  const expected = entry("5", 50, { saved: true });

  it("goes on with the file when the path and the version are those of the entry", () => {
    expect(restoresExpectedEntry(expected, { path: FILE, revision: NOW })).toBe(false);
  });

  it("restores the entry when the read failed, the path is another, or the version is another", () => {
    expect(restoresExpectedEntry(expected, null)).toBe(true);
    expect(
      restoresExpectedEntry(expected, { path: "/cuts/other.qcproj", revision: NOW }),
    ).toBe(true);
    expect(restoresExpectedEntry(expected, { path: FILE, revision: OLD })).toBe(true);
  });
});

describe("the match at an import", () => {
  function matched(
    id: string,
    overrides: Partial<AutosaveEntrySummary> = {},
    fileHolds = false,
  ): AutosaveMatchedEntry {
    return { summary: entry(id, 1, overrides), fileHolds };
  }

  it("leaves out the entry of the project, the discarded entries, and the entries with no segment", () => {
    const project = matched(PROJECT);
    const discarded = matched("1");
    const empty = matched("2", { segmentCount: 0 });
    const kept = matched("3");
    const keptToo = matched("4", { file: null, fileRevision: null });
    expect(
      filterMatchEntries([project, discarded, kept, empty, keptToo], {
        projectEntry: PROJECT,
        isDiscarded: (id) => id === discarded.summary.id,
      }),
    ).toEqual([kept, keptToo]);
  });

  it("opens the project file of a saved entry that its file holds, and restores each other entry", () => {
    const holds = matched("1", { saved: true }, true);
    expect(matchContinueAction(holds)).toEqual({
      kind: "openFile",
      file: FILE,
      expected: holds.summary,
    });
    for (const other of [
      matched("2", { saved: true }, false),
      matched("3", { saved: false }, true),
      matched("4", { file: null, fileRevision: null }),
    ]) {
      expect(matchContinueAction(other)).toEqual({
        kind: "restore",
        entry: other.summary,
      });
    }
  });
});
