import { describe, expect, it, vi } from "vitest";
import { createAudioOverrideStore } from "@/features/media/audioOverrideStore";
import { createMediaStore } from "@/features/media/store";
import type { ImportMediaResult } from "@/features/media/types";
import type {
  OpenProjectOptions,
  RestoreEntry,
  RestoreProjectOptions,
} from "@/features/project/openStep";
import { flush, held, mediaAt } from "@/features/project/projectTestSupport";
import type {
  AutosaveEntrySummary,
  AutosaveMatchedEntry,
  AutosaveMatchResult,
  AutosaveMatchSource,
} from "@/features/recovery/autosaveTypes";
import { importClips, type ImportClipsReport } from "@/features/sequence/importClips";
import { createTimelineStore } from "@/features/timeline/store";
import type { Pts } from "@/types/project";
import {
  canShowMatchPrompt,
  createMatchPrompt,
  matchSourcesOf,
  type MatchContinueResult,
} from "./matchPromptController";

const pts = (value: string) => value as Pts;

/** The entry of the project of the fake autosave. */
const PROJECT_ENTRY = "00000000000000e0";

const A = "/v/a.mp4";
const B = "/v/b.mp4";

/** An entry of the answer of `match_source_autosaves`. */
function matched(
  id: string,
  overrides: Partial<AutosaveEntrySummary> = {},
  fileHolds = false,
): AutosaveMatchedEntry {
  return {
    summary: {
      id,
      writtenAtMs: 1_700_000_000_000,
      file: null,
      fileRevision: null,
      proposedPath: null,
      saved: false,
      segmentCount: 2,
      sourcePaths: [A, B],
      ...overrides,
    },
    fileHolds,
  };
}

/** The answer `done` with `entries`. */
function answer(entries: AutosaveMatchedEntry[]): AutosaveMatchResult {
  return { owner: true, status: "done", entries };
}

const NEWEST = matched("00000000000000a1");
const OLDER = matched("00000000000000a2", { writtenAtMs: 1_600_000_000_000 });

interface HarnessOptions {
  /** The answer of each `match_source_autosaves`, or a held answer. */
  readonly match?: AutosaveMatchResult | Promise<AutosaveMatchResult>;
  /** True when the prompt can show at first. */
  readonly canShow?: boolean;
}

/** A session with no clip, the match prompt over it, and fake imports and commands. */
function harness(options: HarnessOptions = {}) {
  const files: Record<string, ImportMediaResult> = { [A]: mediaAt(A), [B]: mediaAt(B) };
  const media = createMediaStore({
    importMedia: (path) => {
      const file = files[path];
      return file === undefined
        ? Promise.reject(new Error("missing"))
        : Promise.resolve(file);
    },
  });
  const timeline = createTimelineStore();
  const audioOverrides = createAudioOverrideStore();
  let next = 0;
  let listener: ((report: ImportClipsReport) => void) | null = null;
  const autosave = {
    matchSourceAutosaves: vi.fn(
      (_sources: readonly AutosaveMatchSource[]): Promise<AutosaveMatchResult> =>
        Promise.resolve(options.match ?? answer([NEWEST, OLDER])),
    ),
    projectEntry: vi.fn(() => PROJECT_ENTRY),
    isDiscarded: vi.fn((_id: string) => false),
  };
  let gate = options.canShow ?? true;
  const watchers = new Set<() => void>();
  const release = vi.fn();
  const watch = vi.fn((notify: () => void) => {
    watchers.add(notify);
    return () => {
      watchers.delete(notify);
      release();
    };
  });
  const openProject = vi.fn(
    (_path: string, _options: OpenProjectOptions): Promise<MatchContinueResult> =>
      Promise.resolve({ status: "opened" }),
  );
  const restore = vi.fn(
    (
      _entry: RestoreEntry,
      _options: RestoreProjectOptions,
    ): Promise<MatchContinueResult> => Promise.resolve({ status: "restored" }),
  );
  const prompt = createMatchPrompt({
    timeline,
    audioOverrides,
    autosave,
    imports: (next) => {
      listener = next;
      return () => {
        listener = null;
      };
    },
    canShow: () => gate,
    watch,
    openProject,
    restore,
  });
  const stop = prompt.start();

  /**
   * Imports `paths` as a request of videos. With `deliver` false, the test gives the report to the
   * prompt itself (`report`), so it can change the session first.
   */
  const importVideos = async (
    paths: readonly string[],
    deliver = true,
  ): Promise<ImportClipsReport> => {
    let got: ImportClipsReport | null = null;
    await importClips(paths, null, {
      media,
      timeline,
      generateClipId: () => `clip-${++next}`,
      onReport: (report) => {
        got = report;
        if (deliver) {
          listener?.(report);
        }
      },
    });
    await flush();
    if (got === null) {
      throw new Error("no report");
    }
    return got;
  };

  return {
    files,
    media,
    timeline,
    audioOverrides,
    autosave,
    watch,
    release,
    openProject,
    restore,
    prompt,
    stop,
    importVideos,
    /** Gives `report` to the prompt, as the quit guard does at the end of an import. */
    report: async (report: ImportClipsReport) => {
      listener?.(report);
      await flush();
    },
    /** Changes the gate, and tells each watcher. */
    setGate: async (next: boolean) => {
      gate = next;
      for (const notify of [...watchers]) {
        notify();
      }
      await flush();
    },
    entries: () => prompt.store.getState().entries,
  };
}

/** Makes a segment on the first clip: a change of the content of the project. */
function addSegment(h: ReturnType<typeof harness>) {
  h.timeline.getState().markIn(pts("1000"));
  h.timeline.getState().markOut(pts("2000"));
  expect(h.timeline.getState().sequenceSegments).toHaveLength(1);
}

describe("the match at an import (ADR 089)", () => {
  it("keeps the match of a request into an empty sequence, sends the facts of this import, and shows the entries", async () => {
    const h = harness();

    await h.importVideos([A, B]);

    expect(h.autosave.matchSourceAutosaves).toHaveBeenCalledTimes(1);
    expect(h.autosave.matchSourceAutosaves).toHaveBeenCalledWith([
      { path: A, size: 1000, mtime: 1_787_000_000 },
      { path: B, size: 1000, mtime: 1_787_000_000 },
    ]);
    // The newest entry is selected.
    expect(h.prompt.store.getState()).toEqual({
      entries: [NEWEST, OLDER],
      selected: NEWEST.summary.id,
    });
  });

  it("sends the facts that import_media answered at this import, not the facts that the store kept", async () => {
    const h = harness({ match: answer([]) });
    await h.importVideos([A]);
    h.timeline.getState().clearTimeline();
    // The same revision, probed again: the media store keeps the facts of the first import.
    const fingerprint = { start: "0", fnv1a64: "0123456789abcdef" };
    h.files[A] = { ...mediaAt(A), fingerprint };

    await h.importVideos([A]);

    expect(h.media.getState().media && "fingerprint" in h.media.getState().media!).toBe(
      false,
    );
    expect(h.autosave.matchSourceAutosaves).toHaveBeenLastCalledWith([
      { path: A, size: 1000, mtime: 1_787_000_000, fingerprint },
    ]);
  });

  it("leaves out the entry of the project, each discarded entry, and each entry with no segment", async () => {
    const discarded = matched("00000000000000d1");
    const empty = matched("00000000000000a3", { segmentCount: 0 });
    const h = harness({
      match: answer([matched(PROJECT_ENTRY), discarded, empty, OLDER]),
    });
    h.autosave.isDiscarded.mockImplementation((id) => id === discarded.summary.id);

    await h.importVideos([A]);

    expect(h.entries()).toEqual([OLDER]);
  });

  it("shows nothing when no entry is left, or when the command failed with no entry", async () => {
    const none = harness({
      match: answer([matched("00000000000000a3", { segmentCount: 0 })]),
    });
    await none.importVideos([A]);
    expect(none.entries()).toBeNull();

    const failed = harness();
    failed.autosave.matchSourceAutosaves.mockRejectedValue(new Error("ipc"));
    await failed.importVideos([A]);
    expect(failed.entries()).toBeNull();
  });

  it("shows the entries that a command that failed could read", async () => {
    const h = harness({ match: { owner: true, status: "failed", entries: [OLDER] } });
    await h.importVideos([A]);
    expect(h.entries()).toEqual([OLDER]);
  });

  it("does not match when the sequence had a clip at the start of the request", async () => {
    const h = harness({ match: answer([]) });
    await h.importVideos([A]);
    expect(h.autosave.matchSourceAutosaves).toHaveBeenCalledTimes(1);

    await h.importVideos([B]);

    expect(h.autosave.matchSourceAutosaves).toHaveBeenCalledTimes(1);
  });

  it("does not match a request that added no clip", async () => {
    const h = harness();
    await h.report({ startedEmpty: true, added: [] });
    expect(h.autosave.matchSourceAutosaves).not.toHaveBeenCalled();
  });

  it("does not match when the sequence has other clips, a segment, or an audio override", async () => {
    // Another clip joined after the clips of the request.
    const other = harness();
    const report = await other.importVideos([A], false);
    await other.importVideos([B], false);
    await other.report(report);

    // A segment.
    const segment = harness();
    const segmentReport = await segment.importVideos([A], false);
    addSegment(segment);
    await segment.report(segmentReport);

    // An audio override.
    const override = harness();
    const overrideReport = await override.importVideos([A], false);
    const sourceId = override.timeline.getState().clips[0]?.sourceId ?? "";
    override.audioOverrides.getState().replaceOverrides({
      [sourceId]: { index: 1, codec: "aac", sampleRate: 48000, channels: 2 },
    });
    await override.report(overrideReport);

    for (const h of [other, segment, override]) {
      expect(h.autosave.matchSourceAutosaves).not.toHaveBeenCalled();
      expect(h.entries()).toBeNull();
    }
  });

  it("does not count the audio override of a source that no clip uses", async () => {
    // Import A, choose another audio stream, Clear Timeline: the store keeps the override of A for
    // Undo. Then import B.
    const h = harness();
    await h.importVideos([A], false);
    const sourceA = h.timeline.getState().clips[0]?.sourceId ?? "";
    const stream = { index: 1, codec: "aac", sampleRate: 48000, channels: 2 };
    h.audioOverrides.getState().replaceOverrides({ [sourceA]: stream });
    h.timeline.getState().clearTimeline();

    await h.importVideos([B]);

    expect(h.autosave.matchSourceAutosaves).toHaveBeenCalledWith([
      { path: B, size: 1000, mtime: 1_787_000_000 },
    ]);
    expect(h.entries()).toEqual([NEWEST, OLDER]);
    // A change of that override is not a change of the content: the prompt stays.
    h.audioOverrides
      .getState()
      .replaceOverrides({ [sourceA]: { ...stream, index: 2 } });
    expect(h.entries()).toEqual([NEWEST, OLDER]);
    expect(Object.keys(h.audioOverrides.getState().overrides)).toEqual([sourceA]);
  });

  it("matches only the clips of the request in the order of the import", async () => {
    const h = harness();
    const report = await h.importVideos([A, B], false);
    // The order of the sequence is not the order of the import.
    const clips = h.timeline.getState().clips;
    h.timeline
      .getState()
      .loadSequence(
        [...clips].reverse(),
        Object.values(h.timeline.getState().sequenceSources),
        [],
      );

    await h.report(report);

    expect(h.autosave.matchSourceAutosaves).not.toHaveBeenCalled();
  });
});

describe("the match holds only while the session is the one that the prompt kept (ADR 089)", () => {
  it("closes the prompt when the content changes", async () => {
    const h = harness();
    await h.importVideos([A, B]);
    expect(h.entries()).not.toBeNull();

    addSegment(h);

    expect(h.entries()).toBeNull();
    // The answer is dropped: nothing shows again later.
    await h.setGate(true);
    expect(h.entries()).toBeNull();
  });

  it("closes the prompt when the identifiers of the clips change", async () => {
    const h = harness();
    await h.importVideos([A, B]);
    const clips = h.timeline.getState().clips;

    // The same sources with other clips: the content of the clips is another, and so are the
    // identifiers.
    h.timeline.getState().loadSequence(
      clips.map((clip) => ({ ...clip, id: `${clip.id}-new` })),
      Object.values(h.timeline.getState().sequenceSources),
      [],
    );

    expect(h.entries()).toBeNull();
  });

  it("closes the prompt when an audio override changes", async () => {
    const h = harness();
    await h.importVideos([A]);
    const sourceId = h.timeline.getState().clips[0]?.sourceId ?? "";

    h.audioOverrides.getState().replaceOverrides({
      [sourceId]: { index: 1, codec: "aac", sampleRate: 48000, channels: 2 },
    });

    expect(h.entries()).toBeNull();
  });

  it("drops an answer that came after a change", async () => {
    const matching = held<AutosaveMatchResult>();
    const h = harness({ match: matching.promise });
    await h.importVideos([A]);
    addSegment(h);

    matching.resolve(answer([NEWEST]));
    await flush();

    expect(h.entries()).toBeNull();
  });

  it("keeps the prompt for a change that is not of the content, such as the attached clip", async () => {
    const h = harness();
    await h.importVideos([A, B]);
    const second = h.timeline.getState().clips[1]?.id ?? "";

    h.timeline.getState().setAttachedClip(second);

    expect(h.entries()).toEqual([NEWEST, OLDER]);
  });
});

describe("when the match prompt shows (ADR 089)", () => {
  it("waits while it cannot show, and shows when the gate opens, with no polling", async () => {
    const h = harness({ canShow: false });
    await h.importVideos([A]);

    expect(h.entries()).toBeNull();
    expect(h.watch).toHaveBeenCalledTimes(1);

    await h.setGate(true);

    expect(h.entries()).toEqual([NEWEST, OLDER]);
    expect(h.release).toHaveBeenCalledTimes(1);
  });

  it("drops a waiting answer on a change, and stops watching", async () => {
    const h = harness({ canShow: false });
    await h.importVideos([A]);

    addSegment(h);
    expect(h.release).toHaveBeenCalledTimes(1);
    await h.setGate(true);

    expect(h.entries()).toBeNull();
  });

  it("is the gate of the recovery prompt of ADR 073", () => {
    const open = {
      guardFree: true,
      projectDialogOpen: false,
      saveErrorOpen: false,
      exportDialogOpen: false,
      autosavesDialogOpen: false,
      recognizeSpeechDialogOpen: false,
      saveSubtitlesDialogOpen: false,
      exportOpenStepWaiting: false,
      nativeMenuOpen: false,
      otherDialogOpen: false,
    };
    expect(canShowMatchPrompt(open)).toBe(true);
    for (const key of Object.keys(open) as (keyof typeof open)[]) {
      expect(canShowMatchPrompt({ ...open, [key]: !open[key] })).toBe(false);
    }
  });
});

describe("the buttons of the match prompt (ADR 089)", () => {
  it("Continue for a saved entry that its file holds opens that file with the entry as its expected entry", async () => {
    const saved = matched(
      "00000000000000a4",
      { file: "/p/cut.qcproj", fileRevision: "r1", saved: true },
      true,
    );
    const h = harness({ match: answer([saved, OLDER]) });
    await h.importVideos([A, B]);
    // The entries of the prompt when the open starts. `continueSelected` catches an error of the
    // open, so the mock records the value, and the test asserts it after the call.
    let entriesAtOpen: ReturnType<typeof h.entries> | undefined;
    const open = held<MatchContinueResult>();
    h.openProject.mockImplementation(() => {
      entriesAtOpen = h.entries();
      return open.promise;
    });

    const continuing = h.prompt.continueSelected();
    await flush();

    // The prompt is closed when the open starts.
    expect(entriesAtOpen).toBeNull();
    expect(h.openProject).toHaveBeenCalledTimes(1);
    const [path, options] = h.openProject.mock.calls[0] ?? [];
    expect(path).toBe("/p/cut.qcproj");
    expect(options?.expected).toBe(saved.summary);
    expect(h.restore).not.toHaveBeenCalled();
    // The test of the match goes with the open, and the open still waits.
    expect(options?.holds?.()).toBe(true);
    addSegment(h);
    expect(options?.holds?.()).toBe(false);

    open.resolve({ status: "opened" });
    await continuing;
  });

  it("does not hold again after an Undo gives back the session of a dropped match", async () => {
    // The order of the review: Continue while a save still writes, then an edit and its Undo
    // before the write ends. The edit dropped the match, so step 8 must not see it hold.
    for (const action of ["openFile", "restore"] as const) {
      const saved = matched(
        "00000000000000a4",
        { file: "/p/cut.qcproj", fileRevision: "r1", saved: true },
        true,
      );
      const h = harness({ match: answer([action === "openFile" ? saved : OLDER]) });
      await h.importVideos([A, B]);
      const wait = held<MatchContinueResult>();
      h.openProject.mockReturnValue(wait.promise);
      h.restore.mockReturnValue(wait.promise);

      const clips = h.timeline.getState().clips;

      const continuing = h.prompt.continueSelected();
      await flush();
      const options =
        action === "openFile"
          ? h.openProject.mock.calls[0]?.[1]
          : h.restore.mock.calls[0]?.[1];
      expect(options?.holds?.()).toBe(true);

      addSegment(h);
      expect(options?.holds?.()).toBe(false);
      // Undo removes the segment. The pending In point is not in the content, so the clips and
      // the content are the ones that the match kept.
      h.timeline.getState().undo();
      expect(h.timeline.getState().sequenceSegments).toHaveLength(0);
      expect(h.timeline.getState().clips).toEqual(clips);
      expect(options?.holds?.()).toBe(false);

      wait.resolve({ status: "canceled" });
      await continuing;
      expect(options?.holds?.()).toBe(false);
    }
  });

  it("Continue restores each other entry", async () => {
    const savedNotHeld = matched(
      "00000000000000a5",
      { file: "/p/cut.qcproj", fileRevision: "r1", saved: true },
      false,
    );
    const unsaved = matched("00000000000000a6", {
      file: "/p/cut.qcproj",
      fileRevision: "r1",
    });
    for (const entry of [savedNotHeld, unsaved, OLDER]) {
      const h = harness({ match: answer([NEWEST, entry]) });
      await h.importVideos([A]);
      h.prompt.select(entry.summary.id);
      const restore = held<MatchContinueResult>();
      h.restore.mockReturnValue(restore.promise);

      const continuing = h.prompt.continueSelected();
      await flush();

      expect(h.openProject).not.toHaveBeenCalled();
      expect(h.restore).toHaveBeenCalledTimes(1);
      const [restored, options] = h.restore.mock.calls[0] ?? [];
      expect(restored).toBe(entry.summary);
      // The test of the match goes with the restore, while the restore waits.
      expect(options?.holds?.()).toBe(true);

      restore.resolve({ status: "restored" });
      await continuing;
      // The restore used up the match.
      expect(options?.holds?.()).toBe(false);
    }
  });

  it("does not show again for the match of an open or a restore that started", async () => {
    // A restore that ended, and a restore that started and then stopped.
    for (const status of ["restored", "canceled", "stopped", "failed"]) {
      const h = harness();
      h.restore.mockResolvedValue({ status });
      await h.importVideos([A]);
      await h.prompt.continueSelected();

      await h.setGate(true);

      expect(h.entries()).toBeNull();
      expect(h.restore).toHaveBeenCalledTimes(1);
    }
  });

  it("keeps the match when the guard refused Continue, and shows it again when it can", async () => {
    // The order of the review: the match comes while a Save As writes, a quit waits for the
    // write, and Continue comes then. The guard answers `blocked`.
    const h = harness();
    await h.importVideos([A]);
    h.prompt.select(OLDER.summary.id);
    await h.setGate(false);
    h.restore.mockResolvedValueOnce({ status: "blocked" });

    await h.prompt.continueSelected();

    expect(h.restore).toHaveBeenCalledTimes(1);
    expect(h.entries()).toBeNull();
    // The save failed, and the quit ended: the prompt shows again, with the same selection.
    await h.setGate(true);
    expect(h.prompt.store.getState()).toEqual({
      entries: [NEWEST, OLDER],
      selected: OLDER.summary.id,
    });

    // A second Continue starts the restore, and the match ends.
    await h.prompt.continueSelected();
    expect(h.restore).toHaveBeenCalledTimes(2);
    expect(h.restore.mock.calls[1]?.[0]).toBe(OLDER.summary);
    await h.setGate(true);
    expect(h.entries()).toBeNull();
  });

  it("keeps the match of an open of a file that the guard refused", async () => {
    const saved = matched(
      "00000000000000a4",
      { file: "/p/cut.qcproj", fileRevision: "r1", saved: true },
      true,
    );
    const h = harness({ match: answer([saved]) });
    await h.importVideos([A]);
    h.openProject.mockResolvedValueOnce({ status: "blocked" });

    await h.prompt.continueSelected();
    await flush();

    expect(h.openProject).toHaveBeenCalledTimes(1);
    expect(h.entries()).toEqual([saved]);
  });

  it("drops a refused match when the session changed meanwhile", async () => {
    const h = harness();
    await h.importVideos([A]);
    const answering = held<MatchContinueResult>();
    h.restore.mockReturnValueOnce(answering.promise);

    const continuing = h.prompt.continueSelected();
    addSegment(h);
    answering.resolve({ status: "blocked" });
    await continuing;
    await h.setGate(true);

    expect(h.entries()).toBeNull();
  });

  it("does not show while the guard has not answered Continue", async () => {
    const h = harness();
    await h.importVideos([A]);
    const answering = held<MatchContinueResult>();
    h.restore.mockReturnValueOnce(answering.promise);

    const continuing = h.prompt.continueSelected();
    await h.setGate(true);
    expect(h.entries()).toBeNull();

    answering.resolve({ status: "restored" });
    await continuing;
    await h.setGate(true);
    expect(h.entries()).toBeNull();
  });

  it("Not Now closes the prompt, starts nothing, and a later request can show it again", async () => {
    const h = harness();
    await h.importVideos([A]);

    h.prompt.notNow();

    expect(h.entries()).toBeNull();
    expect(h.openProject).not.toHaveBeenCalled();
    expect(h.restore).not.toHaveBeenCalled();
    await h.setGate(true);
    expect(h.entries()).toBeNull();

    h.timeline.getState().clearTimeline();
    await h.importVideos([A]);
    expect(h.entries()).toEqual([NEWEST, OLDER]);
  });

  it("ignores the dismissal that Radix sends after a button", async () => {
    const h = harness();
    await h.importVideos([A]);
    const shown = h.entries();

    h.prompt.cancel([NEWEST]);
    expect(h.entries()).toBe(shown);

    h.prompt.cancel(shown ?? undefined);
    expect(h.entries()).toBeNull();
  });

  it("selects only an entry that it shows", async () => {
    const h = harness();
    await h.importVideos([A]);

    h.prompt.select(OLDER.summary.id);
    expect(h.prompt.store.getState().selected).toBe(OLDER.summary.id);
    h.prompt.select("00000000000000ff");
    expect(h.prompt.store.getState().selected).toBe(OLDER.summary.id);
  });

  it("does nothing on Continue while it does not show", async () => {
    const h = harness();
    await h.prompt.continueSelected();
    expect(h.openProject).not.toHaveBeenCalled();
    expect(h.restore).not.toHaveBeenCalled();
  });
});

describe("removeEntry, for a Delete of the Autosaves dialog (ADR 089)", () => {
  it("takes the entry out, and selects the newest entry left when it took the selected one", async () => {
    const h = harness();
    await h.importVideos([A]);

    h.prompt.removeEntry(NEWEST.summary.id);

    expect(h.prompt.store.getState()).toEqual({
      entries: [OLDER],
      selected: OLDER.summary.id,
    });
  });

  it("keeps the selection when it took another entry, and closes when none is left", async () => {
    const h = harness();
    await h.importVideos([A]);

    h.prompt.removeEntry(OLDER.summary.id);
    expect(h.prompt.store.getState()).toEqual({
      entries: [NEWEST],
      selected: NEWEST.summary.id,
    });

    h.prompt.removeEntry(NEWEST.summary.id);
    expect(h.entries()).toBeNull();
  });

  it("takes the entry out of an answer that waits to show", async () => {
    const h = harness({ canShow: false });
    await h.importVideos([A]);

    h.prompt.removeEntry(NEWEST.summary.id);
    await h.setGate(true);

    expect(h.entries()).toEqual([OLDER]);
  });
});

describe("start", () => {
  it("subscribes once, and its stop drops the match and closes the prompt", async () => {
    const h = harness();
    expect(h.prompt.start()).toBeTypeOf("function");
    await h.importVideos([A]);
    expect(h.autosave.matchSourceAutosaves).toHaveBeenCalledTimes(1);
    expect(h.entries()).not.toBeNull();

    h.stop();

    expect(h.entries()).toBeNull();
    h.timeline.getState().clearTimeline();
    await h.importVideos([A]);
    expect(h.autosave.matchSourceAutosaves).toHaveBeenCalledTimes(1);
  });
});

describe("matchSourcesOf", () => {
  it("gives one source for each path, in order, with the fingerprint only when the answer has one", () => {
    const fingerprint = { start: "0", fnv1a64: "0123456789abcdef" };
    expect(
      matchSourcesOf([
        mediaAt(A),
        mediaAt(B, { fingerprint }),
        mediaAt(A, { size: 5 }),
      ]),
    ).toEqual([
      { path: A, size: 1000, mtime: 1_787_000_000 },
      { path: B, size: 1000, mtime: 1_787_000_000, fingerprint },
    ]);
  });
});
