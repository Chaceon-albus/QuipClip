import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createAudioOverrideStore } from "@/features/media/audioOverrideStore";
import { createMediaStore } from "@/features/media/store";
import type { ImportMediaResult } from "@/features/media/types";
import { projectContentOf } from "@/features/project/document";
import { flush, held, mediaAt, type Held } from "@/features/project/projectTestSupport";
import {
  createProjectStore,
  installProjectSequenceRule,
} from "@/features/project/store";
import { ProjectCommandError } from "@/features/project/types";
import { autosaveCountPreferenceStore } from "@/features/settings/autosaveCountPreference";
import type { SequenceSource } from "@/features/timeline/sequence";
import { createTimelineStore } from "@/features/timeline/store";
import type { Pts } from "@/types/project";
import {
  createAutosaveController,
  createAutosaveStateReader,
  generateAutosaveEntryId,
  type AutosaveClients,
  type Step8Choice,
} from "./autosaveController";
import {
  AutosaveCommandError,
  type AutosaveChangeResult,
  type AutosaveEntrySummary,
  type AutosaveFindResult,
  type AutosaveListResult,
  type AutosaveMatchResult,
  type AutosaveMatchSource,
  type AutosaveReadResult,
  type AutosaveWork,
} from "./autosaveTypes";

const pts = (value: string) => value as Pts;

const CLIP = mediaAt("/media/clip.mp4");
const FILE = { path: "/projects/cut.qcproj", name: "cut.qcproj" };
const R1 = "1".repeat(64);
const R2 = "2".repeat(64);

/** An `<id>` of 16 lowercase hexadecimal digits. */
const idOf = (n: number): string => n.toString(16).padStart(16, "0");
/** The entry of the project that the harness gives the controller at its creation. */
const FIRST = idOf(0x100);
/** Entries of other projects. */
const X = idOf(0xa1);
const Y = idOf(0xa2);
const CHOSEN = idOf(0xc0);

function sequenceSourceOf(id: string, media: ImportMediaResult): SequenceSource {
  return {
    id,
    videoTimeBase: media.probe.videoTimeBase,
    videoStartPts: media.probe.videoStartPts,
    videoEndPts: media.probe.videoEndPts,
    videoDurationTicks: media.probe.videoDurationTicks,
    approximateDurationSeconds: media.probe.approximateDurationSeconds,
  };
}

const WRITTEN: AutosaveChangeResult = {
  owner: true,
  status: "done",
  current: "written",
};
const REMOVED: AutosaveChangeResult = {
  owner: true,
  status: "done",
  current: "nothing",
};
const FAILED: AutosaveChangeResult = {
  owner: true,
  status: "failed",
  current: "notKnown",
  error: new AutosaveCommandError({ code: "writeFailed" }),
};
const REMOVE_FAILED: AutosaveChangeResult = {
  owner: true,
  status: "failed",
  current: "notKnown",
  error: new AutosaveCommandError({ code: "removeFailed" }),
};
const NOT_OWNER: AutosaveChangeResult = {
  owner: false,
  status: "notOwner",
  current: "notKnown",
};
const STALE_CHANGE: AutosaveChangeResult = {
  owner: false,
  status: "staleSession",
  current: "notKnown",
};
const REFUSED: AutosaveChangeResult = {
  owner: true,
  status: "refused",
  current: "notKnown",
  error: new AutosaveCommandError({
    code: "documentRefused",
    project: new ProjectCommandError({ code: "tooLarge" }),
  }),
};

function summary(id: string): AutosaveEntrySummary {
  return {
    id,
    writtenAtMs: 1,
    file: FILE.path,
    fileRevision: R1,
    proposedPath: null,
    saved: false,
    segmentCount: 1,
    sourcePaths: [CLIP.path],
  };
}

/** A scripted answer: a value, a held promise, or an error to reject with. */
type Scripted<T> = T | Held<T> | { readonly reject: Error };

function isHeld<T>(value: unknown): value is Held<T> {
  return typeof value === "object" && value !== null && "promise" in value;
}

function answerOf<T>(script: Scripted<T>[], fallback: T): Promise<T> {
  const next = script.shift();
  if (next === undefined) {
    return Promise.resolve(fallback);
  }
  if (isHeld<T>(next)) {
    return next.promise;
  }
  if (typeof next === "object" && next !== null && "reject" in next) {
    return Promise.reject((next as { reject: Error }).reject);
  }
  return Promise.resolve(next as T);
}

interface HarnessOptions {
  readonly start?: "fail";
  readonly keepCount?: () => number;
  /** The ids that `newEntryId` answers first, before the counter. */
  readonly ids?: string[];
}

/** A session with the source `a`, the stores, fake clients, and a controller over them. */
function harness(options: HarnessOptions = {}) {
  let next = 0;
  const timeline = createTimelineStore({ generateId: () => `g-${++next}` });
  const media = createMediaStore(
    {},
    { sources: { a: CLIP }, media: CLIP, status: "ready" },
  );
  const audioOverrides = createAudioOverrideStore();
  const project = createProjectStore({
    sequenceHasClips: () => timeline.getState().clips.length > 0,
  });
  installProjectSequenceRule(project, timeline);

  /** Each command that a client received, in order. */
  const log: string[] = [];
  const script = {
    write: [] as Scripted<AutosaveChangeResult>[],
    remove: [] as Scripted<AutosaveChangeResult>[],
    list: [] as Scripted<AutosaveListResult>[],
    read: [] as Scripted<AutosaveReadResult>[],
    find: [] as Scripted<AutosaveFindResult>[],
    match: [] as Scripted<AutosaveMatchResult>[],
  };
  const clients = {
    startRecovery: vi.fn(() => {
      log.push("start");
      return options.start === "fail"
        ? Promise.reject(new Error("no session"))
        : Promise.resolve({ token: "7" });
    }),
    listAutosaves: vi.fn((_token: string) => {
      log.push("list");
      return answerOf<AutosaveListResult>(script.list, {
        owner: true,
        status: "done",
        complete: true,
        entries: [],
      });
    }),
    writeAutosave: vi.fn(
      (_token: string, id: string, _keep: number, _work: AutosaveWork) => {
        log.push(`write ${id}`);
        return answerOf(script.write, WRITTEN);
      },
    ),
    removeAutosave: vi.fn((_token: string, id: string) => {
      log.push(`remove ${id}`);
      return answerOf(script.remove, REMOVED);
    }),
    readAutosave: vi.fn((_token: string, id: string) => {
      log.push(`read ${id}`);
      return answerOf<AutosaveReadResult>(script.read, {
        owner: true,
        status: "failed",
        error: new AutosaveCommandError({ code: "entryNotFound" }),
      });
    }),
    matchSourceAutosaves: vi.fn(
      (_token: string, _sources: readonly AutosaveMatchSource[]) => {
        log.push("match");
        return answerOf<AutosaveMatchResult>(script.match, {
          owner: true,
          status: "done",
          entries: [],
        });
      },
    ),
    findProjectAutosave: vi.fn((_token: string, file: string) => {
      log.push(`find ${file}`);
      return answerOf<AutosaveFindResult>(script.find, {
        owner: true,
        status: "done",
        entries: [],
      });
    }),
  } satisfies AutosaveClients;

  const ids = [...(options.ids ?? [])];
  let counter = 0x100;
  const controller = createAutosaveController({
    clients,
    timeline,
    media,
    audioOverrides,
    project,
    keepCount: options.keepCount,
    newEntryId: () => ids.shift() ?? idOf(counter++),
  });

  const content = () =>
    projectContentOf(timeline.getState(), audioOverrides.getState().overrides);

  /** One clip of `a` with one segment: work to keep for a project with no file. */
  const markWork = (): void => {
    timeline
      .getState()
      .insertClips(
        timeline.getState().clips.length,
        [{ id: `c-${++next}`, sourceId: "a" }],
        [sequenceSourceOf("a", CLIP)],
      );
    timeline.getState().setAttachedClip(timeline.getState().clips[0]?.id ?? null);
    timeline.getState().markIn(pts("1000"));
    timeline.getState().markOut(pts("2000"));
  };

  /** Renames the first segment: a new content. */
  const rename = (name: string): void => {
    const segment = timeline.getState().sequenceSegments[0];
    timeline.getState().renameSegment(segment.id, name);
  };

  /**
   * Saves the session into FILE, as a save step does when its write succeeded. Null gives a
   * completion with no revision.
   */
  const save = (revision: string | null = R1): void => {
    project.getState().completeSave({
      file: FILE,
      savedContent: content(),
      identity: project.getState().identity,
      revision: revision ?? undefined,
    });
  };

  /** Loads a document with one clip and one segment from FILE, as step 8 of an open does. */
  const openFile = (revision = R1): void => {
    timeline.getState().loadSequence(
      [{ id: "o1", sourceId: "a" }],
      [sequenceSourceOf("a", CLIP)],
      [
        {
          id: "os1",
          inClipId: "o1",
          inPts: pts("1000"),
          outClipId: "o1",
          outPts: pts("2000"),
        },
      ],
    );
    project
      .getState()
      .completeOpen({ file: FILE, savedContent: content(), located: false, revision });
  };

  /** Adds a clip of `b`, a source of which the media store has no import. */
  const addUnsavableClip = (): void => {
    timeline
      .getState()
      .insertClips(
        timeline.getState().clips.length,
        [{ id: "bad", sourceId: "b" }],
        [sequenceSourceOf("b", CLIP)],
      );
  };

  /** Runs step 8: `change` inside `beginStep8`, then its `finish` with `choice`. */
  const runStep8 = (change: () => void, choice: Partial<Step8Choice> = {}): string => {
    const step = controller.beginStep8();
    change();
    return step.finish({ chosen: null, dontSave: false, dropped: null, ...choice });
  };

  /** Starts the controller, and lets its answers run. */
  const started = async (): Promise<void> => {
    await controller.start();
    await flush();
  };

  /** The commands sent, with no start. */
  const sent = () => log.filter((entry) => entry !== "start");

  return {
    timeline,
    media,
    audioOverrides,
    project,
    clients,
    script,
    log,
    controller,
    content,
    markWork,
    rename,
    save,
    openFile,
    addUnsavableClip,
    runStep8,
    started,
    sent,
  };
}

/** The work of the last write. */
function lastWork(h: ReturnType<typeof harness>): AutosaveWork | undefined {
  const calls = h.clients.writeAutosave.mock.calls;
  return calls[calls.length - 1]?.[3];
}

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
  autosaveCountPreferenceStore.getState().adoptCount("20");
});

describe("the entry of the project", () => {
  it("makes an <id> of 16 lowercase hexadecimal digits from 8 random bytes", () => {
    expect(
      generateAutosaveEntryId((bytes) => {
        expect(bytes.length).toBe(8);
        bytes.set([0, 1, 0xab, 0xff, 0x10, 0x09, 0x7f, 0x80]);
      }),
    ).toBe("0001abff10097f80");
    expect(generateAutosaveEntryId()).toMatch(/^[0-9a-f]{16}$/);
  });

  it("is a new <id> at the creation of the controller", () => {
    const h = harness();
    expect(h.controller.projectEntry()).toBe(FIRST);
    expect(h.controller.writtenState()).toEqual({ kind: "nothing" });
  });

  it("is never a value that is not an <id>", () => {
    const h = harness({ ids: ["nope", "0123456789ABCDEF", X] });
    expect(h.controller.projectEntry()).toBe(X);
  });
});

describe("the start of the autosave controller", () => {
  it("calls start_recovery one time, keeps the token, and sends no other command", async () => {
    const h = harness();
    expect(h.controller.token()).toBeNull();
    const first = h.controller.start();
    expect(h.controller.start()).toBe(first);
    await h.started();
    expect(h.clients.startRecovery).toHaveBeenCalledTimes(1);
    expect(h.controller.token()).toBe("7");
    expect(h.log).toEqual(["start"]);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(h.log).toEqual(["start"]);
  });

  it("sends no command after a start that failed", async () => {
    const h = harness({ start: "fail" });
    await expect(h.controller.start()).resolves.toBeUndefined();
    expect(h.controller.token()).toBeNull();
    h.markWork();
    await vi.advanceTimersByTimeAsync(5000);
    await expect(h.controller.readEntry(X)).resolves.toEqual({
      owner: false,
      status: "staleSession",
    });
    await expect(h.controller.listEntries()).resolves.toMatchObject({
      status: "staleSession",
      entries: [],
      answeredCount: 0,
    });
    await expect(h.controller.findProjectAutosave(FILE.path)).resolves.toMatchObject({
      status: "staleSession",
      entries: [],
    });
    await expect(h.controller.matchSourceAutosaves([])).resolves.toMatchObject({
      status: "staleSession",
    });
    h.controller.addEntriesToRemove([X]);
    expect(h.controller.entriesToRemove()).toEqual([X]);
    expect(h.log).toEqual(["start"]);
    await expect(h.controller.whenLineEmpty(100)).resolves.toBe(true);
  });

  it("follows the work that came before the answer of start_recovery", async () => {
    const h = harness();
    h.markWork();
    await h.started();
    expect(h.sent()).toEqual([]);
    await vi.advanceTimersByTimeAsync(1000);
    expect(h.sent()).toEqual([`write ${FIRST}`]);
  });

  it("removes the entries to remove that the page added before the token came", async () => {
    const h = harness();
    h.controller.addEntriesToRemove([X]);
    await h.started();
    expect(h.sent()).toEqual([`remove ${X}`]);
    expect(h.controller.entriesToRemove()).toEqual([]);
  });
});

describe("the autosave state", () => {
  it("is nothing to keep for a project with no file and no segment, and builds no content", () => {
    const contentOf = vi.fn(projectContentOf);
    const read = createAutosaveStateReader(contentOf);
    const timeline = { clips: [], sequenceSegments: [], sequenceSources: {} };
    const project = {
      file: null,
      fileRevision: null,
      savedContent: projectContentOf(timeline, {}),
      located: false,
      proposedPath: null,
    };
    expect(read(project, timeline, {})).toEqual({ kind: "nothing" });
    expect(contentOf).not.toHaveBeenCalled();
  });

  it("builds the content one time while each input is the same, and keeps a result equal by value", async () => {
    const h = harness();
    await h.started();
    h.markWork();
    const contentOf = vi.fn(projectContentOf);
    const read = createAutosaveStateReader(contentOf);
    const project = h.project.getState();
    const overrides = h.audioOverrides.getState().overrides;
    const first = read(project, h.timeline.getState(), overrides);
    expect(read(project, h.timeline.getState(), overrides)).toBe(first);
    expect(contentOf).toHaveBeenCalledTimes(1);
    // A new revision is a new state.
    const saved = read(
      { ...project, file: FILE, fileRevision: R1 },
      h.timeline.getState(),
      overrides,
    );
    expect(saved).toMatchObject({ kind: "work", fileRevision: R1 });
    expect(saved).not.toBe(first);
    expect(read(project, h.timeline.getState(), overrides)).toEqual(first);
  });

  it("has the content, the file, its revision, the proposed path and `saved`", async () => {
    const h = harness();
    await h.started();
    h.markWork();
    expect(h.controller.autosaveState()).toEqual({
      kind: "work",
      content: h.content(),
      file: null,
      fileRevision: null,
      proposedPath: null,
      saved: false,
    });
    h.save(R1);
    expect(h.controller.autosaveState()).toEqual({
      kind: "work",
      content: h.content(),
      file: FILE.path,
      fileRevision: R1,
      proposedPath: null,
      saved: true,
    });
    // A file that is modified with no segment is work to keep.
    h.timeline.getState().selectAllSegments();
    h.timeline.getState().deleteSelectedSegments();
    expect(h.controller.autosaveState()).toMatchObject({
      kind: "work",
      file: FILE.path,
      saved: false,
    });
    // A file that is not modified with no segment is nothing to keep.
    h.save(R2);
    expect(h.controller.autosaveState()).toEqual({ kind: "nothing" });
  });

  it("carries the proposed path of a restored project", async () => {
    const h = harness();
    await h.started();
    h.markWork();
    h.project.getState().completeRestore({ proposedPath: "/old/stream.qcproj" });
    expect(h.controller.autosaveState()).toMatchObject({
      kind: "work",
      file: null,
      proposedPath: "/old/stream.qcproj",
    });
  });
});

describe("the sync", () => {
  it("writes work to keep after 1 second, with the <id>, the work and the number to keep", async () => {
    const h = harness();
    await h.started();
    h.markWork();
    await vi.advanceTimersByTimeAsync(999);
    expect(h.sent()).toEqual([]);
    await vi.advanceTimersByTimeAsync(1);
    expect(h.sent()).toEqual([`write ${FIRST}`]);
    const [token, id, keep, work] = h.clients.writeAutosave.mock.calls[0];
    expect([token, id, keep]).toEqual(["7", FIRST, 20]);
    expect(work).toMatchObject({
      file: null,
      fileRevision: null,
      proposedPath: null,
      saved: false,
    });
    expect(work.project.segments).toHaveLength(1);
    expect(h.controller.writtenState()).toEqual(h.controller.autosaveState());
    expect(h.controller.holdsWork()).toBe(true);
  });

  it("removes the entry at once for nothing to keep, and sends nothing when the entry has nothing", async () => {
    const h = harness();
    await h.started();
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    h.timeline.getState().clearTimeline();
    expect(h.sent()).toEqual([`write ${FIRST}`, `remove ${FIRST}`]);
    await flush();
    expect(h.controller.writtenState()).toEqual({ kind: "nothing" });
    await vi.advanceTimersByTimeAsync(60_000);
    expect(h.sent()).toHaveLength(2);
  });

  it("writes the entry again after a save, with the file, its revision and `saved`", async () => {
    const h = harness();
    await h.started();
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    h.save(R1);
    await vi.advanceTimersByTimeAsync(1000);
    expect(lastWork(h)).toMatchObject({
      file: FILE.path,
      fileRevision: R1,
      saved: true,
    });
    // A save of the same content that gives the file a new revision is a new state.
    h.save(R2);
    await vi.advanceTimersByTimeAsync(1000);
    expect(h.sent()).toEqual([`write ${FIRST}`, `write ${FIRST}`, `write ${FIRST}`]);
    expect(lastWork(h)?.fileRevision).toBe(R2);
  });

  it("sends the number to keep of the preference, and 20 for a value out of range", async () => {
    autosaveCountPreferenceStore.getState().adoptCount("5");
    const preferred = harness();
    await preferred.started();
    preferred.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    expect(preferred.clients.writeAutosave.mock.calls[0][2]).toBe(5);

    for (const [value, sentKeep] of [
      [50, 50],
      [0, 20],
      [101, 20],
      [1.5, 20],
    ] as const) {
      const h = harness({ keepCount: () => value });
      await h.started();
      h.markWork();
      await vi.advanceTimersByTimeAsync(1000);
      expect(h.clients.writeAutosave.mock.calls[0][2]).toBe(sentKeep);
    }
  });

  it("has a written state that is not known while the command runs", async () => {
    const h = harness();
    await h.started();
    const write = held<AutosaveChangeResult>();
    h.script.write.push(write);
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    expect(h.controller.writtenState()).toEqual({ kind: "notKnown" });
    expect(h.controller.isLineEmpty()).toBe(false);
    write.resolve(WRITTEN);
    await flush();
    expect(h.controller.writtenState()).toEqual(h.controller.autosaveState());
  });
});

describe("rule 4: the series of waits", () => {
  it("waits 2, 4, 8, 16 and 30 seconds after failures, and 30 again, until a command succeeds", async () => {
    const h = harness();
    await h.started();
    h.script.write.push(
      FAILED,
      NOT_OWNER,
      { reject: new Error("ipc") },
      FAILED,
      FAILED,
      FAILED,
    );
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    expect(h.sent()).toHaveLength(1);
    for (const wait of [2000, 4000, 8000, 16000, 30000, 30000]) {
      const before = h.sent().length;
      await vi.advanceTimersByTimeAsync(wait - 1);
      expect(h.sent()).toHaveLength(before);
      await vi.advanceTimersByTimeAsync(1);
      expect(h.sent()).toHaveLength(before + 1);
    }
    // The seventh write succeeded: the series ends.
    expect(h.controller.writtenState()).toEqual(h.controller.autosaveState());
    h.script.write.push(FAILED);
    h.rename("next");
    await vi.advanceTimersByTimeAsync(1000);
    const before = h.sent().length;
    await vi.advanceTimersByTimeAsync(2000);
    expect(h.sent()).toHaveLength(before + 1);
  });

  it("keeps the count of the series through a refused document", async () => {
    const h = harness();
    await h.started();
    h.script.write.push(FAILED, REFUSED);
    h.script.remove.push(REMOVE_FAILED);
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    // The second write is refused: the removal follows at once, and it fails.
    await vi.advanceTimersByTimeAsync(2000);
    expect(h.sent()).toEqual([`write ${FIRST}`, `write ${FIRST}`, `remove ${FIRST}`]);
    // The series has two failures: the next wait is 4 seconds.
    await vi.advanceTimersByTimeAsync(3999);
    expect(h.sent()).toHaveLength(3);
    await vi.advanceTimersByTimeAsync(1);
    expect(h.sent()).toEqual([
      `write ${FIRST}`,
      `write ${FIRST}`,
      `remove ${FIRST}`,
      `remove ${FIRST}`,
    ]);
  });

  it("sends nothing for a change during a wait of the series", async () => {
    const h = harness();
    await h.started();
    h.script.write.push(FAILED);
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    h.rename("during");
    await vi.advanceTimersByTimeAsync(1500);
    expect(h.sent()).toEqual([`write ${FIRST}`]);
    await vi.advanceTimersByTimeAsync(500);
    expect(h.sent()).toEqual([`write ${FIRST}`, `write ${FIRST}`]);
    expect(lastWork(h)?.project.segments[0]?.name).toBe("during");
  });

  it("tries a failed removal of the entry of the project again", async () => {
    const h = harness();
    await h.started();
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    h.script.remove.push(REMOVE_FAILED);
    h.timeline.getState().clearTimeline();
    await flush();
    expect(h.sent()).toEqual([`write ${FIRST}`, `remove ${FIRST}`]);
    await vi.advanceTimersByTimeAsync(2000);
    expect(h.sent()).toEqual([`write ${FIRST}`, `remove ${FIRST}`, `remove ${FIRST}`]);
    expect(h.controller.writtenState()).toEqual({ kind: "nothing" });
  });
});

describe("rule 3: the refused state", () => {
  it("removes the entry at once after a document that the backend refuses", async () => {
    const h = harness();
    await h.started();
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    h.rename("big");
    h.script.write.push(REFUSED);
    await vi.advanceTimersByTimeAsync(1000);
    await flush();
    expect(h.sent()).toEqual([`write ${FIRST}`, `write ${FIRST}`, `remove ${FIRST}`]);
    expect(h.controller.writtenState()).toEqual({ kind: "nothing" });
    // The refused state is nothing to keep: no wait, no write.
    await vi.advanceTimersByTimeAsync(60_000);
    expect(h.sent()).toHaveLength(3);
    expect(h.controller.holdsWork()).toBe(false);
    // Another state is not the refused state.
    h.rename("small");
    await vi.advanceTimersByTimeAsync(1000);
    expect(h.sent()).toEqual([
      `write ${FIRST}`,
      `write ${FIRST}`,
      `remove ${FIRST}`,
      `write ${FIRST}`,
    ]);
  });

  it("removes the entry for a state whose document the page cannot make", async () => {
    const h = harness();
    await h.started();
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    h.addUnsavableClip();
    await vi.advanceTimersByTimeAsync(1000);
    expect(h.sent()).toEqual([`write ${FIRST}`, `remove ${FIRST}`]);
  });

  it("takes a file with no revision as a state whose document the page cannot make", async () => {
    const h = harness();
    await h.started();
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    h.save(null);
    await vi.advanceTimersByTimeAsync(1000);
    expect(h.sent()).toEqual([`write ${FIRST}`, `remove ${FIRST}`]);
  });

  describe("the exception after step 8", () => {
    /** Opens FILE, and makes CHOSEN the entry of the project, as step 8 does. */
    async function openWithChosen(h: ReturnType<typeof harness>): Promise<void> {
      await h.started();
      h.runStep8(() => h.openFile(R1), { chosen: CHOSEN });
      await flush();
    }

    it("keeps the entry that step 8 chose while its state is refused", async () => {
      const h = harness();
      h.script.write.push(REFUSED, REFUSED);
      await openWithChosen(h);
      expect(h.sent()).toEqual([`write ${CHOSEN}`]);
      expect(h.controller.writtenState()).toEqual({ kind: "notKnown" });
      await vi.advanceTimersByTimeAsync(60_000);
      expect(h.sent()).toEqual([`write ${CHOSEN}`]);
      // Another refused state while no write succeeded: the entry stays too.
      h.rename("still big");
      await vi.advanceTimersByTimeAsync(1000);
      await vi.advanceTimersByTimeAsync(60_000);
      expect(h.sent()).toEqual([`write ${CHOSEN}`, `write ${CHOSEN}`]);
      // The rest of the record uses the state itself.
      expect(h.controller.holdsWork()).toBe(false);
    });

    it("ends when a write to the entry succeeds", async () => {
      const h = harness();
      h.script.write.push(REFUSED);
      await openWithChosen(h);
      h.rename("edited");
      await vi.advanceTimersByTimeAsync(1000);
      expect(h.sent()).toEqual([`write ${CHOSEN}`, `write ${CHOSEN}`]);
      // Back to the refused state: it is now nothing to keep, so the entry goes at once.
      h.timeline.getState().undo();
      await flush();
      expect(h.sent()).toEqual([
        `write ${CHOSEN}`,
        `write ${CHOSEN}`,
        `remove ${CHOSEN}`,
      ]);
    });

    it("ends when the project closes", async () => {
      const h = harness();
      h.script.write.push(REFUSED);
      await openWithChosen(h);
      h.timeline.getState().clearTimeline();
      await flush();
      expect(h.sent()).toEqual([`write ${CHOSEN}`, `remove ${CHOSEN}`]);
      // The work comes back with no file; the backend refuses it, and the entry goes.
      h.script.write.push(REFUSED);
      h.timeline.getState().undo();
      await vi.advanceTimersByTimeAsync(1000);
      await flush();
      expect(h.sent()).toEqual([
        `write ${CHOSEN}`,
        `remove ${CHOSEN}`,
        `write ${CHOSEN}`,
        `remove ${CHOSEN}`,
      ]);
    });

    it("holds for a new <id> of step 8 too, and sends no removal for its refused state", async () => {
      const h = harness();
      h.script.write.push(REFUSED);
      await h.started();
      const id = h.runStep8(() => h.openFile(R1));
      expect(id).not.toBe(FIRST);
      await flush();
      await vi.advanceTimersByTimeAsync(60_000);
      expect(h.sent()).toEqual([`write ${id}`]);
    });

    it("ends after the first write that succeeds for a new <id>", async () => {
      const h = harness();
      await h.started();
      const id = h.runStep8(() => h.openFile(R1));
      await flush();
      h.script.write.push(REFUSED);
      h.rename("big");
      await vi.advanceTimersByTimeAsync(1000);
      await flush();
      expect(h.sent()).toEqual([`write ${id}`, `write ${id}`, `remove ${id}`]);
    });
  });
});

describe("a stale entry", () => {
  it("is never the entry of a project with no file and with segments", async () => {
    const h = harness();
    await h.started();
    const write = held<AutosaveChangeResult>();
    h.script.write.push(write);
    h.markWork();
    expect(h.controller.isProjectEntryStale()).toBe(false);
    await vi.advanceTimersByTimeAsync(1000);
    expect(h.controller.isProjectEntryStale()).toBe(false);
    write.resolve(FAILED);
    await flush();
    expect(h.controller.isProjectEntryStale()).toBe(false);
  });

  it("holds for a saved project until the entry has its state, also while the write runs", async () => {
    const h = harness();
    await h.started();
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    h.save(R1);
    expect(h.controller.isProjectEntryStale()).toBe(true);
    const write = held<AutosaveChangeResult>();
    h.script.write.push(write);
    await vi.advanceTimersByTimeAsync(1000);
    expect(h.controller.isProjectEntryStale()).toBe(true);
    write.resolve(WRITTEN);
    await flush();
    expect(h.controller.isProjectEntryStale()).toBe(false);
  });

  it("holds for nothing to keep until the removal succeeds", async () => {
    const h = harness();
    await h.started();
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    const remove = held<AutosaveChangeResult>();
    h.script.remove.push(remove);
    h.timeline.getState().clearTimeline();
    expect(h.controller.isProjectEntryStale()).toBe(true);
    remove.resolve(REMOVED);
    await flush();
    expect(h.controller.isProjectEntryStale()).toBe(false);
  });

  it("puts the entry of the project in the list of a quit when it is stale or after Don't Save", async () => {
    const h = harness();
    await h.started();
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    expect(h.controller.quitDiscardList(false)).toEqual([]);
    expect(h.controller.quitDiscardList(true)).toEqual([FIRST]);
    h.script.write.push(FAILED);
    h.save(R1);
    await vi.advanceTimersByTimeAsync(1000);
    expect(h.controller.isProjectEntryStale()).toBe(true);
    h.script.remove.push(REMOVE_FAILED);
    h.controller.addEntriesToRemove([X]);
    await flush();
    expect(h.controller.quitDiscardList(false)).toEqual([X, FIRST]);
  });
});

describe("the entries to remove", () => {
  it("tries a failed removal again with the waits of rule 4, and takes it out at its success", async () => {
    const h = harness();
    await h.started();
    h.script.remove.push(REMOVE_FAILED, { reject: new Error("ipc") }, NOT_OWNER);
    h.controller.addEntriesToRemove([X]);
    await flush();
    expect(h.sent()).toEqual([`remove ${X}`]);
    expect(h.controller.entriesToRemove()).toEqual([X]);
    await vi.advanceTimersByTimeAsync(1999);
    expect(h.sent()).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(h.sent()).toHaveLength(2);
    await vi.advanceTimersByTimeAsync(4000);
    expect(h.sent()).toHaveLength(3);
    await vi.advanceTimersByTimeAsync(8000);
    expect(h.sent()).toEqual([
      `remove ${X}`,
      `remove ${X}`,
      `remove ${X}`,
      `remove ${X}`,
    ]);
    expect(h.controller.entriesToRemove()).toEqual([]);
    expect(h.controller.isDiscarded(X)).toBe(true);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(h.sent()).toHaveLength(4);
  });

  it("keeps the wait of a failed removal at a second addition, and sends nothing after its success", async () => {
    const h = harness();
    await h.started();
    h.script.remove.push(REMOVE_FAILED);
    h.controller.addEntriesToRemove([X]);
    await flush();
    expect(h.sent()).toEqual([`remove ${X}`]);
    // During the wait of 2 seconds, a second addition sends nothing.
    h.controller.addEntriesToRemove([X]);
    await flush();
    expect(h.sent()).toEqual([`remove ${X}`]);
    await vi.advanceTimersByTimeAsync(1999);
    expect(h.sent()).toEqual([`remove ${X}`]);
    await vi.advanceTimersByTimeAsync(1);
    expect(h.sent()).toEqual([`remove ${X}`, `remove ${X}`]);
    expect(h.controller.entriesToRemove()).toEqual([]);
    // After the success, a third addition sends nothing.
    h.controller.addEntriesToRemove([X]);
    await flush();
    await vi.advanceTimersByTimeAsync(60_000);
    expect(h.sent()).toEqual([`remove ${X}`, `remove ${X}`]);
    expect(h.controller.entriesToRemove()).toEqual([]);
  });

  it("leaves out the entry of the project, a value that is not an <id>, and a second addition", async () => {
    const h = harness();
    await h.started();
    h.script.remove.push(REMOVE_FAILED);
    h.controller.addEntriesToRemove([FIRST, "../x", X, X]);
    h.controller.addEntriesToRemove([X]);
    await flush();
    expect(h.sent()).toEqual([`remove ${X}`]);
    expect(h.controller.entriesToRemove()).toEqual([X]);
    expect(h.controller.isDiscarded(FIRST)).toBe(false);
    expect([...h.controller.discardedEntries()]).toEqual([X]);
  });

  it("leaves the discarded entries out of each lookup, also after their removal succeeded", async () => {
    const h = harness();
    await h.started();
    h.controller.addEntriesToRemove([X]);
    await flush();
    expect(h.controller.entriesToRemove()).toEqual([]);
    h.script.find.push({
      owner: true,
      status: "done",
      entries: [summary(X), summary(Y)],
    });
    h.script.match.push({
      owner: true,
      status: "done",
      entries: [
        { summary: summary(X), fileHolds: true },
        { summary: summary(Y), fileHolds: false },
      ],
    });
    h.script.list.push({
      owner: true,
      status: "done",
      complete: true,
      entries: [summary(Y), summary(X)],
    });
    const found = await h.controller.findProjectAutosave(FILE.path);
    expect(found.entries.map((entry) => entry.id)).toEqual([Y]);
    const matched = await h.controller.matchSourceAutosaves([
      { path: CLIP.path, size: 1, mtime: 1 },
    ]);
    expect(matched.entries.map((entry) => entry.summary.id)).toEqual([Y]);
    const listed = await h.controller.listEntries();
    expect(listed.entries.map((entry) => entry.id)).toEqual([Y]);
    // The count of the backend keeps the discarded entry (the Autosaves dialog reads it).
    expect(listed.answeredCount).toBe(2);
  });

  it("never makes a discarded entry the entry of the project again", async () => {
    const h = harness({ ids: [FIRST, FIRST, X, Y] });
    await h.started();
    h.controller.addEntriesToRemove([X]);
    // Step 8 chooses X, which is discarded: the page takes a new <id>, not FIRST and not X.
    const id = h.runStep8(() => undefined, { chosen: X });
    expect(id).toBe(Y);
  });
});

describe("step 8: the change of the entry of the project", () => {
  it("chooses an entry that exists: not known, and a sync with no wait", async () => {
    const h = harness();
    await h.started();
    expect(
      h.runStep8(() => h.openFile(R1), { chosen: CHOSEN, dontSave: true, dropped: X }),
    ).toBe(CHOSEN);
    expect(h.controller.projectEntry()).toBe(CHOSEN);
    expect(h.controller.writtenState()).toEqual({ kind: "notKnown" });
    expect(h.controller.isDiscarded(FIRST)).toBe(true);
    expect(h.controller.isDiscarded(X)).toBe(true);
    await flush();
    // The removals went in the line first; the sync follows them with no wait of rule 2.
    expect(h.sent()).toEqual([`remove ${FIRST}`, `remove ${X}`, `write ${CHOSEN}`]);
    expect(h.controller.writtenState()).toEqual(h.controller.autosaveState());
  });

  it("takes a new <id> with the written state nothing", async () => {
    const h = harness();
    await h.started();
    // A removal of another entry keeps the line busy, so the sync of step 8 waits.
    const remove = held<AutosaveChangeResult>();
    h.script.remove.push(remove);
    h.controller.addEntriesToRemove([X]);
    const id = h.runStep8(() => h.openFile(R1));
    expect(id).not.toBe(FIRST);
    expect(h.controller.writtenState()).toEqual({ kind: "nothing" });
    // The entry before had nothing and no command ran for it: it was not stale.
    expect(h.controller.isDiscarded(FIRST)).toBe(false);
    remove.resolve(REMOVED);
    await flush();
    expect(h.sent()).toEqual([`remove ${X}`, `write ${id}`]);
  });

  it("removes the entry that step 8 replaces when a removal of it still ran before the first change", async () => {
    const h = harness();
    await h.started();
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    h.timeline.getState().clearTimeline();
    // The removal of the entry runs: the entry is stale.
    const step = h.controller.beginStep8();
    expect(step.staleAtStart).toBe(true);
    h.openFile(R1);
    step.finish({ chosen: null, dontSave: false, dropped: null });
    expect(h.controller.isDiscarded(FIRST)).toBe(true);
  });

  it("does not remove a stale entry that rule 2 of step 4 chose again", async () => {
    const h = harness();
    await h.started();
    // The entry holds the saved project at R1.
    h.markWork();
    h.save(R1);
    await vi.advanceTimersByTimeAsync(1000);
    expect(lastWork(h)).toMatchObject({
      file: FILE.path,
      fileRevision: R1,
      saved: true,
    });
    // An edit whose write fails, and an Undo back to the saved state during the wait of rule 4:
    // the written state is not known, and the project is saved, so the entry is stale.
    h.script.write.push(FAILED);
    h.rename("edit");
    await vi.advanceTimersByTimeAsync(1000);
    h.timeline.getState().undo();
    // Step 4 finds the entry of the project on this version, and chooses it again (rule 2).
    const step = h.controller.beginStep8();
    expect(step.staleAtStart).toBe(true);
    h.openFile(R1);
    expect(step.finish({ chosen: FIRST, dontSave: false, dropped: null })).toBe(FIRST);
    expect(h.controller.entriesToRemove()).toEqual([]);
    expect(h.controller.isDiscarded(FIRST)).toBe(false);
    expect(h.controller.writtenState()).toEqual({ kind: "notKnown" });
    await flush();
    expect(h.sent()).toEqual([`write ${FIRST}`, `write ${FIRST}`, `write ${FIRST}`]);
  });

  it("counts the late answer of a command for the same entry in the series: a success ends it", async () => {
    const h = harness();
    await h.started();
    h.script.write.push(FAILED);
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    // The retry of rule 4 starts before step 8, and its answer comes after it.
    const retry = held<AutosaveChangeResult>();
    h.script.write.push(retry, FAILED);
    await vi.advanceTimersByTimeAsync(2000);
    h.runStep8(() => h.openFile(R1), { chosen: FIRST });
    retry.resolve(WRITTEN);
    await flush();
    // The sync of step 8 failed after a success: the series starts again with 2 seconds.
    expect(h.sent()).toEqual([`write ${FIRST}`, `write ${FIRST}`, `write ${FIRST}`]);
    await vi.advanceTimersByTimeAsync(1999);
    expect(h.sent()).toHaveLength(3);
    await vi.advanceTimersByTimeAsync(1);
    expect(h.sent()).toHaveLength(4);
  });

  it("counts the late answer of a command for the same entry in the series: a failure counts", async () => {
    const h = harness();
    await h.started();
    h.script.write.push(FAILED);
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    const retry = held<AutosaveChangeResult>();
    h.script.write.push(retry, FAILED);
    await vi.advanceTimersByTimeAsync(2000);
    h.runStep8(() => h.openFile(R1), { chosen: FIRST });
    retry.resolve(FAILED);
    await flush();
    // Three failures in a row: the next wait is 8 seconds.
    expect(h.sent()).toEqual([`write ${FIRST}`, `write ${FIRST}`, `write ${FIRST}`]);
    await vi.advanceTimersByTimeAsync(7999);
    expect(h.sent()).toHaveLength(3);
    await vi.advanceTimersByTimeAsync(1);
    expect(h.sent()).toHaveLength(4);
  });

  it("keeps the written state of the new entry at a late answer for the same <id>", async () => {
    const h = harness();
    await h.started();
    const write = held<AutosaveChangeResult>();
    h.script.write.push(write);
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    const sync = held<AutosaveChangeResult>();
    h.script.write.push(sync);
    h.runStep8(() => h.openFile(R1), { chosen: FIRST });
    // The answer for the state before step 8 is not about the entry of the project now.
    write.resolve(WRITTEN);
    await flush();
    expect(h.controller.writtenState()).toEqual({ kind: "notKnown" });
    sync.resolve(WRITTEN);
    await flush();
    expect(h.controller.writtenState()).toEqual(h.controller.autosaveState());
  });

  it("writes again after step 8 reopens, under the same <id>, the state of a late write", async () => {
    const h = harness();
    await h.started();
    // The open of FILE at R1 with a new entry: its sync writes the saved state, late.
    const write = held<AutosaveChangeResult>();
    h.script.write.push(write);
    const id = h.runStep8(() => h.openFile(R1));
    expect(h.sent()).toEqual([`write ${id}`]);
    const opened = h.controller.autosaveState();
    // A second open of the same file at the same revision: step 4 chooses the entry (rule 2),
    // and the session has the same content, file, revision and `saved` again.
    h.runStep8(() => h.openFile(R1), { chosen: id });
    expect(h.controller.autosaveState()).toEqual(opened);
    // The late `written` is about the entry before step 8, so it does not make the written state
    // equal to the state: the sync of step 8 still writes.
    write.resolve(WRITTEN);
    await flush();
    expect(h.sent()).toEqual([`write ${id}`, `write ${id}`]);
    expect(h.controller.writtenState()).toEqual(h.controller.autosaveState());
  });

  it("takes a new <id> in place of the dropped entry", async () => {
    const h = harness();
    await h.started();
    const id = h.runStep8(() => h.openFile(R1), { chosen: X, dropped: X });
    expect(id).not.toBe(X);
    expect(h.controller.isDiscarded(X)).toBe(true);
  });

  it("keeps the entry of a project with no file that step 8 replaces, with no comparison inside step 8", async () => {
    // Project A has no file and a segment, and its entry holds it.
    const h = harness();
    await h.started();
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    expect(h.controller.holdsWork()).toBe(true);
    // Project B has a clip and no segment. The load of its sequence alone, before its file, is
    // nothing to keep: a comparison there would remove the entry of A.
    const step = h.controller.beginStep8();
    expect(step.staleAtStart).toBe(false);
    h.timeline
      .getState()
      .loadSequence([{ id: "b1", sourceId: "a" }], [sequenceSourceOf("a", CLIP)], []);
    expect(h.sent()).toEqual([`write ${FIRST}`]);
    h.project.getState().completeOpen({
      file: FILE,
      savedContent: h.content(),
      located: false,
      revision: R1,
    });
    const id = step.finish({ chosen: null, dontSave: false, dropped: null });
    await flush();
    await vi.advanceTimersByTimeAsync(60_000);
    // The entry of A stays; the new entry has nothing, and B has nothing to keep.
    expect(h.sent()).toEqual([`write ${FIRST}`]);
    expect(id).not.toBe(FIRST);
    expect(h.controller.isDiscarded(FIRST)).toBe(false);
  });

  it("removes the entry that step 8 replaces when it was stale before the first change", async () => {
    const h = harness();
    await h.started();
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    // A save whose write of the entry failed: the entry holds work that the file has now.
    h.script.write.push(FAILED);
    h.save(R1);
    await vi.advanceTimersByTimeAsync(1000);
    const step = h.controller.beginStep8();
    expect(step.staleAtStart).toBe(true);
    h.openFile(R2);
    const id = step.finish({ chosen: null, dontSave: false, dropped: null });
    await flush();
    expect(h.sent()).toEqual([
      `write ${FIRST}`,
      `write ${FIRST}`,
      `remove ${FIRST}`,
      `write ${id}`,
    ]);
  });

  it("removes the entry that step 8 replaces before the sync that waited in the line", async () => {
    const h = harness();
    await h.started();
    // A write of A that is answered late.
    const write = held<AutosaveChangeResult>();
    h.script.write.push(write);
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    // The autosave test of step 2 puts a sync in the line, and ends after 2 seconds.
    h.rename("more");
    const test = h.controller.runAutosaveTest((holds) => holds);
    await vi.advanceTimersByTimeAsync(2000);
    await expect(test).resolves.toBe(false);
    // Don't Save, and the open of B with a new entry.
    const id = h.runStep8(() => h.openFile(R1), { dontSave: true });
    write.resolve(WRITTEN);
    await flush();
    // A goes before the first write of B, so that write cannot prune another entry before it.
    expect(h.sent()).toEqual([`write ${FIRST}`, `remove ${FIRST}`, `write ${id}`]);
  });

  it("stops the wait of rule 4 of the entry before, and keeps the count of the series", async () => {
    const h = harness();
    await h.started();
    h.script.write.push(FAILED);
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    // The failure of A started the wait of 2 seconds.
    await vi.advanceTimersByTimeAsync(1800);
    h.script.write.push(FAILED);
    const id = h.runStep8(() => h.openFile(R1));
    await flush();
    expect(h.sent()).toEqual([`write ${FIRST}`, `write ${id}`]);
    // The failure of B waits 4 seconds: the second wait of the series, not the rest of the first.
    await vi.advanceTimersByTimeAsync(3999);
    expect(h.sent()).toHaveLength(2);
    await vi.advanceTimersByTimeAsync(1);
    expect(h.sent()).toEqual([`write ${FIRST}`, `write ${id}`, `write ${id}`]);
  });

  it("compares again after an abort, and a finish after the abort changes nothing", async () => {
    const h = harness();
    await h.started();
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    const step = h.controller.beginStep8();
    h.timeline.getState().clearTimeline();
    expect(h.sent()).toEqual([`write ${FIRST}`]);
    step.abort();
    expect(h.sent()).toEqual([`write ${FIRST}`, `remove ${FIRST}`]);
    expect(step.finish({ chosen: CHOSEN, dontSave: true, dropped: null })).toBe(FIRST);
    expect(h.controller.projectEntry()).toBe(FIRST);
    expect(h.controller.entriesToRemove()).toEqual([]);
  });

  it("ends an open step 8 with no change at a second begin", async () => {
    const h = harness();
    await h.started();
    const first = h.controller.beginStep8();
    const second = h.controller.beginStep8();
    expect(first.finish({ chosen: CHOSEN, dontSave: false, dropped: null })).toBe(
      FIRST,
    );
    expect(h.controller.projectEntry()).toBe(FIRST);
    expect(second.finish({ chosen: CHOSEN, dontSave: false, dropped: null })).toBe(
      CHOSEN,
    );
  });

  it("ignores the late answer of a command for the entry before", async () => {
    const h = harness();
    await h.started();
    const write = held<AutosaveChangeResult>();
    h.script.write.push(write);
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    h.runStep8(() => h.openFile(R1), { chosen: CHOSEN });
    expect(h.controller.writtenState()).toEqual({ kind: "notKnown" });
    // The failure is of FIRST: it starts no series, so the sync of CHOSEN runs at once.
    write.resolve(FAILED);
    await flush();
    expect(h.sent()).toEqual([`write ${FIRST}`, `write ${CHOSEN}`]);
    expect(h.controller.writtenState()).toEqual(h.controller.autosaveState());
  });
});

describe("the autosave test", () => {
  it("holds with an empty line and a written state equal to the state", async () => {
    const h = harness();
    await h.started();
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    const read = vi.fn((_holds: boolean) => "read");
    const result = h.controller.runAutosaveTest(read);
    // The test puts a sync in the line at once, so the line is empty only after its answer.
    expect(read).not.toHaveBeenCalled();
    await expect(result).resolves.toBe("read");
    expect(read).toHaveBeenCalledWith(true);
    // The sync found the entry with the state: it sent nothing.
    expect(h.sent()).toEqual([`write ${FIRST}`]);
  });

  it("stops the wait of rule 2 and syncs at once", async () => {
    const h = harness();
    await h.started();
    h.markWork();
    const result = h.controller.runAutosaveTest((value) => value);
    expect(h.sent()).toEqual([`write ${FIRST}`]);
    await expect(result).resolves.toBe(true);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(h.sent()).toEqual([`write ${FIRST}`]);
  });

  it("stops the wait of rule 4 and syncs at once", async () => {
    const h = harness();
    await h.started();
    h.script.write.push(FAILED);
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    const result = h.controller.runAutosaveTest((value) => value);
    expect(h.sent()).toEqual([`write ${FIRST}`, `write ${FIRST}`]);
    await expect(result).resolves.toBe(true);
  });

  it("fails for the refused state", async () => {
    const h = harness();
    await h.started();
    h.script.write.push(REFUSED);
    h.markWork();
    const result = h.controller.runAutosaveTest((value) => value);
    await expect(result).resolves.toBe(false);
    expect(h.sent()).toEqual([`write ${FIRST}`, `remove ${FIRST}`]);
  });

  it("fails when the written state is not the state", async () => {
    for (const answer of [FAILED, NOT_OWNER]) {
      const h = harness();
      await h.started();
      h.script.write.push(answer);
      h.markWork();
      await expect(h.controller.runAutosaveTest((value) => value)).resolves.toBe(false);
    }
    // A change while the write runs: the entry has the state before.
    const h = harness();
    await h.started();
    const write = held<AutosaveChangeResult>();
    h.script.write.push(write);
    h.markWork();
    const result = h.controller.runAutosaveTest((value) => value);
    h.rename("later");
    write.resolve(WRITTEN);
    await expect(result).resolves.toBe(false);
  });

  it("keeps its sync in the line when the command before it fails", async () => {
    const h = harness();
    await h.started();
    const write = held<AutosaveChangeResult>();
    h.script.write.push(write);
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    h.rename("latest");
    const result = h.controller.runAutosaveTest((holds) => holds);
    write.resolve(FAILED);
    // The sync of the test writes the latest work, with no wait of rule 4.
    await expect(result).resolves.toBe(true);
    expect(h.sent()).toEqual([`write ${FIRST}`, `write ${FIRST}`]);
    expect(lastWork(h)?.project.segments[0]?.name).toBe("latest");
  });

  it("counts the failure before its sync in the series", async () => {
    const h = harness();
    await h.started();
    const write = held<AutosaveChangeResult>();
    h.script.write.push(write, FAILED);
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    h.rename("latest");
    const result = h.controller.runAutosaveTest((holds) => holds);
    write.resolve(FAILED);
    await expect(result).resolves.toBe(false);
    // Two failures: the next wait is 4 seconds.
    await vi.advanceTimersByTimeAsync(3999);
    expect(h.sent()).toHaveLength(2);
    await vi.advanceTimersByTimeAsync(1);
    expect(h.sent()).toHaveLength(3);
  });

  it("fails when a command still runs after 2 seconds, and reads one time", async () => {
    const h = harness();
    await h.started();
    const write = held<AutosaveChangeResult>();
    h.script.write.push(write);
    h.markWork();
    const read = vi.fn((value: boolean) => value);
    const result = h.controller.runAutosaveTest(read);
    await vi.advanceTimersByTimeAsync(1999);
    expect(read).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    expect(read).toHaveBeenCalledWith(false);
    await expect(result).resolves.toBe(false);
    write.resolve(WRITTEN);
    await flush();
    expect(read).toHaveBeenCalledTimes(1);
  });

  it("reads in the step that empties the line", async () => {
    const h = harness();
    await h.started();
    const write = held<AutosaveChangeResult>();
    h.script.write.push(write);
    h.markWork();
    const seen: unknown[] = [];
    const result = h.controller.runAutosaveTest((value) => {
      seen.push(value, h.controller.isLineEmpty(), h.controller.writtenState().kind);
      return value;
    });
    expect(seen).toEqual([]);
    write.resolve(WRITTEN);
    await expect(result).resolves.toBe(true);
    expect(seen).toEqual([true, true, "work"]);
  });

  it("fails for nothing to keep, and with no token", async () => {
    const h = harness();
    await h.started();
    await expect(h.controller.runAutosaveTest((value) => value)).resolves.toBe(false);
    const none = harness({ start: "fail" });
    await none.controller.start();
    none.markWork();
    let holds: boolean | null = null;
    void none.controller.runAutosaveTest((value) => (holds = value));
    expect(holds).toBe(false);
  });

  it("rejects when the read throws", async () => {
    const h = harness();
    await h.started();
    await expect(
      h.controller.runAutosaveTest(() => {
        throw new Error("read");
      }),
    ).rejects.toThrow("read");
  });
});

describe("the commands of the line and the lookups", () => {
  it("sends find_project_autosave and match_source_autosaves outside the line", async () => {
    const h = harness();
    await h.started();
    const write = held<AutosaveChangeResult>();
    h.script.write.push(write);
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    await h.controller.findProjectAutosave(FILE.path);
    await h.controller.matchSourceAutosaves([{ path: CLIP.path, size: 1, mtime: 1 }]);
    expect(h.sent()).toEqual([`write ${FIRST}`, `find ${FILE.path}`, "match"]);
    write.resolve(WRITTEN);
    await flush();
  });

  it("puts read_autosave and list_autosaves in the line after the command that runs", async () => {
    const h = harness();
    await h.started();
    const write = held<AutosaveChangeResult>();
    h.script.write.push(write);
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    const read = h.controller.readEntry(X);
    const list = h.controller.listEntries();
    expect(h.sent()).toEqual([`write ${FIRST}`]);
    write.resolve(WRITTEN);
    await expect(read).resolves.toMatchObject({ status: "failed" });
    await expect(list).resolves.toMatchObject({ status: "done" });
    expect(h.sent()).toEqual([`write ${FIRST}`, `read ${X}`, "list"]);
  });

  it("answers a lookup that rejects as a failure with no entry", async () => {
    const h = harness();
    await h.started();
    h.script.find.push({ reject: new Error("ipc") });
    await expect(h.controller.findProjectAutosave(FILE.path)).resolves.toMatchObject({
      owner: false,
      status: "failed",
      entries: [],
    });
  });
});

describe("a stale token", () => {
  it("stops the controller after a stale answer of the sync", async () => {
    const h = harness();
    await h.started();
    h.script.write.push(STALE_CHANGE);
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    h.rename("after");
    h.controller.addEntriesToRemove([X]);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(h.sent()).toEqual([`write ${FIRST}`]);
    await expect(h.controller.findProjectAutosave(FILE.path)).resolves.toMatchObject({
      status: "staleSession",
    });
    await expect(h.controller.runAutosaveTest((value) => value)).resolves.toBe(false);
    expect(h.sent()).toEqual([`write ${FIRST}`]);
  });

  it("stops the controller after a stale answer of a lookup", async () => {
    const h = harness();
    await h.started();
    h.script.match.push({ owner: true, status: "staleSession", entries: [] });
    await h.controller.matchSourceAutosaves([]);
    h.markWork();
    await vi.advanceTimersByTimeAsync(5000);
    expect(h.sent()).toEqual(["match"]);
  });
});

describe("suspend and close", () => {
  it("holds each command and timer, and sends them at the end of the hold", async () => {
    const h = harness();
    await h.started();
    h.markWork();
    const end = h.controller.suspend();
    await vi.advanceTimersByTimeAsync(5000);
    h.controller.addEntriesToRemove([X]);
    // A read, a list or a lookup during a hold sends nothing.
    await expect(h.controller.readEntry(Y)).resolves.toMatchObject({
      status: "staleSession",
    });
    await expect(h.controller.findProjectAutosave(FILE.path)).resolves.toMatchObject({
      status: "staleSession",
    });
    await flush();
    expect(h.sent()).toEqual([]);
    end();
    await flush();
    expect(h.sent()).toEqual([`remove ${X}`]);
    await vi.advanceTimersByTimeAsync(1000);
    expect(h.sent()).toEqual([`remove ${X}`, `write ${FIRST}`]);
  });

  it("sends the entries that waited in the line at the end of the hold, in their order", async () => {
    const h = harness();
    await h.started();
    const write = held<AutosaveChangeResult>();
    h.script.write.push(write);
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    const read = h.controller.readEntry(Y);
    const end = h.controller.suspend();
    write.resolve(WRITTEN);
    await flush();
    expect(h.sent()).toEqual([`write ${FIRST}`]);
    end();
    await expect(read).resolves.toMatchObject({ status: "failed" });
    expect(h.sent()).toEqual([`write ${FIRST}`, `read ${Y}`]);
  });

  it("drops the line at close, and sends nothing more", async () => {
    const h = harness();
    await h.started();
    const write = held<AutosaveChangeResult>();
    h.script.write.push(write);
    h.markWork();
    await vi.advanceTimersByTimeAsync(1000);
    const read = h.controller.readEntry(X);
    h.controller.close();
    await expect(read).resolves.toEqual({ owner: false, status: "staleSession" });
    write.resolve(WRITTEN);
    await flush();
    h.rename("after close");
    await vi.advanceTimersByTimeAsync(60_000);
    expect(h.sent()).toEqual([`write ${FIRST}`]);
  });
});

describe("a step of the history that holds no content of the project (ADR 095)", () => {
  it("starts no autosave, and neither do its Undo, its Redo and its removal", async () => {
    const h = harness();
    await h.started();
    h.markWork();
    await vi.advanceTimersByTimeAsync(5000);
    const before = h.sent();
    expect(before).toHaveLength(1);
    const change = { undo: vi.fn(), redo: vi.fn() };
    const { addOutsideStep, undo, redo, removeOutsideSteps } = h.timeline.getState();
    for (const run of [
      () => {
        addOutsideStep({ tag: "subtitles", ...change });
      },
      undo,
      redo,
      () => {
        removeOutsideSteps("subtitles");
      },
    ]) {
      run();
      await vi.advanceTimersByTimeAsync(60_000);
      expect(h.sent()).toEqual(before);
    }
    expect(change.undo).toHaveBeenCalledOnce();
    expect(change.redo).toHaveBeenCalledOnce();
    h.rename("Intro");
    await vi.advanceTimersByTimeAsync(5000);
    expect(h.sent()).toHaveLength(2);
  });
});
