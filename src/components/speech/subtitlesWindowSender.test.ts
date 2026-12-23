import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CurrentCue } from "@/components/preview/subtitleTextStep";
import type {
  CurrentSubtitle,
  OpenSubtitlesWindowResult,
  SubtitleList,
  SubtitleVideo,
  UpdateSubtitlesWindowResult,
} from "@/features/speech/subtitlesWindow";
import { MILLISECONDS_TIMECODE_DISPLAY } from "@/lib/timecode";
import type { SubtitleListFacts } from "./subtitlesWindowList";
import { createSubtitlesWindowSender } from "./subtitlesWindowSender";
import { testImported, testResult } from "./speechTestSupport";

const MEDIA = testImported("/a.mp4", 10, 1);
const RESULT = testResult(MEDIA, {
  cues: [
    { startMs: 990, endMs: 2000, text: "one" },
    { startMs: 3000, endMs: 4000, text: "two" },
  ],
});

const VIDEO_A: SubtitleVideo = { sourceId: "A", name: "a.mp4", hasSubtitles: true };
const VIDEO_B: SubtitleVideo = { sourceId: "B", name: "b.mp4", hasSubtitles: false };

/** The facts of one clip that starts at `startSeconds`. */
const factsAt = (startSeconds: number): SubtitleListFacts => ({
  videos: [VIDEO_A],
  display: MILLISECONDS_TIMECODE_DISPLAY,
  clips: [
    { clipId: "a1", videoName: null, startSeconds, probe: MEDIA.probe, result: RESULT },
  ],
});

/** The calls of a command, each with the function that answers it. */
function commandOf<T>() {
  const calls: { readonly list: SubtitleList; readonly answer: (value: T) => void }[] =
    [];
  const run = (list: SubtitleList) =>
    new Promise<T>((resolve) => {
      calls.push({ list, answer: resolve });
    });
  return { calls, run };
}

/** The cue `cue` of the clip `clipId`. */
const cueOf = (cue: number, clipId = "a1", result = RESULT): CurrentCue => ({
  clipId,
  result,
  cue,
});

/** Lets each promise and each microtask that can run now run. */
async function settle(): Promise<void> {
  for (let turn = 0; turn < 10; turn += 1) {
    await Promise.resolve();
  }
}

/** With `holdsCurrent`, the test answers each message of the current row. */
function harness({ holdsCurrent = false } = {}) {
  let facts = factsAt(0);
  let revision = 0;
  let takesJumps = true;
  let currentCue: CurrentCue | null = null;
  const listeners = new Set<() => void>();
  const notify = () => {
    for (const listener of [...listeners]) {
      listener();
    }
  };
  const readFacts = vi.fn(() => facts);
  const currents: CurrentSubtitle[] = [];
  /** The revisions of the updates and of the current rows that went, in the order of the calls. */
  const sent: string[] = [];
  const answers: ((value: UpdateSubtitlesWindowResult) => void)[] = [];
  const seek = vi.fn();
  const open = commandOf<OpenSubtitlesWindowResult>();
  const update = commandOf<UpdateSubtitlesWindowResult>();
  const sender = createSubtitlesWindowSender({
    readFacts,
    readCurrentCue: () => currentCue,
    subscribe: (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    open: open.run,
    update: (list) => {
      sent.push(`list ${String(list.revision)}`);
      return update.run(list);
    },
    sendCurrent: (current) => {
      sent.push(`row ${String(current.revision)}`);
      currents.push(current);
      return holdsCurrent
        ? new Promise((resolve) => answers.push(resolve))
        : Promise.resolve({ kind: "updated" });
    },
    nextRevision: () => (revision += 1),
    canJump: () => takesJumps,
    seek,
  });
  return {
    sender,
    readFacts,
    seek,
    opens: open.calls,
    updates: update.calls,
    listeners,
    sent,
    /** Each current row that went, as its revision and its row. */
    currents: () => currents.map(({ revision: list, row }) => [list, row]),
    /** Answers the first message of the current row that has no answer. */
    answerCurrent: async (
      value: UpdateSubtitlesWindowResult = { kind: "updated" },
    ): Promise<void> => {
      answers.shift()?.(value);
      await settle();
    },
    /** Changes the current cue, and tells the sender, as the store of the preview does. */
    setCue: (cue: CurrentCue | null) => {
      currentCue = cue;
      notify();
    },
    setTakesJumps: (value: boolean) => {
      takesJumps = value;
    },
    /** Moves the clip, and tells the sender, as a change of a store does. */
    moveTo: (startSeconds: number) => {
      facts = factsAt(startSeconds);
      notify();
    },
    /** Changes the videos of the timeline only, and tells the sender. */
    setVideos: (videos: readonly SubtitleVideo[]) => {
      facts = { ...facts, videos };
      notify();
    },
    /** Opens the window, and lets the command answer. */
    openWindow: async () => {
      void sender.open();
      open.calls[open.calls.length - 1]?.answer({ kind: "opened" });
      await settle();
    },
  };
}

const firstLabel = (list: SubtitleList | undefined) => list?.groups[0]?.rows[0]?.label;
const FAILED = {
  kind: "failed",
  failure: { code: "windowUnavailable", detail: null },
} as const;

const consoleError = vi.fn();
beforeEach(() => {
  consoleError.mockReset();
  vi.spyOn(console, "error").mockImplementation(consoleError);
});
afterEach(() => {
  vi.restoreAllMocks();
});

describe("the lists of the subtitle window", () => {
  it("makes no list and reads nothing before the first open", async () => {
    const h = harness();
    h.moveTo(5);
    await settle();
    expect(h.listeners.size).toBe(0);
    expect(h.readFacts).not.toHaveBeenCalled();
    expect(h.updates).toHaveLength(0);
  });

  it("opens the window with the list, and sends no update with no change", async () => {
    const h = harness();
    await h.openWindow();
    expect(h.opens.map(({ list }) => list)).toMatchObject([
      { revision: 1, truncated: false, groups: [{ clipId: "a1" }] },
    ]);
    expect(firstLabel(h.opens[0]?.list)).toBe("00:00:01.000");
    expect(h.updates).toHaveLength(0);
  });

  it("sends one update for the changes of one task", async () => {
    const h = harness();
    await h.openWindow();
    h.moveTo(5);
    h.moveTo(6);
    h.moveTo(7);
    expect(h.updates).toHaveLength(0);
    await settle();
    expect(h.updates).toHaveLength(1);
    expect(h.updates[0]?.list.revision).toBe(2);
    expect(firstLabel(h.updates[0]?.list)).toBe("00:00:08.000");
  });

  it("sends nothing for a change that gives the same list", async () => {
    const h = harness();
    await h.openWindow();
    h.moveTo(0);
    await settle();
    h.moveTo(5);
    h.moveTo(0);
    await settle();
    expect(h.updates).toHaveLength(0);
  });

  it("sends the videos, and a new list when a video with no subtitle comes or goes (ADR 094)", async () => {
    const h = harness();
    await h.openWindow();
    expect(h.opens[0]?.list.videos).toEqual([VIDEO_A]);
    h.setVideos([VIDEO_A, VIDEO_B]);
    await settle();
    h.setVideos([VIDEO_A]);
    await settle();
    expect(h.updates.map(({ list }) => [list.revision, list.videos])).toEqual([
      [2, [VIDEO_A, VIDEO_B]],
      [3, [VIDEO_A]],
    ]);
    // The rows are the same in each list.
    expect(h.updates[0]?.list.groups).toEqual(h.opens[0]?.list.groups);
    h.setVideos([{ ...VIDEO_A }]);
    await settle();
    expect(h.updates).toHaveLength(2);
  });

  it("does not wait for the answer of an update before the next one", async () => {
    const h = harness();
    await h.openWindow();
    h.moveTo(5);
    await settle();
    h.moveTo(6);
    await settle();
    expect(h.updates.map(({ list }) => list.revision)).toEqual([2, 3]);
  });

  it("sends the changes of a running open in one update after it", async () => {
    const h = harness();
    void h.sender.open();
    h.moveTo(5);
    await settle();
    h.moveTo(6);
    await settle();
    expect(h.updates).toHaveLength(0);
    h.opens[0]?.answer({ kind: "opened" });
    await settle();
    expect(h.updates).toHaveLength(1);
    expect(firstLabel(h.updates[0]?.list)).toBe("00:00:07.000");
  });

  it("sends no update after an open when a change went back during it", async () => {
    const h = harness();
    void h.sender.open();
    h.moveTo(5);
    await settle();
    h.moveTo(0);
    h.opens[0]?.answer({ kind: "opened" });
    await settle();
    expect(h.updates).toHaveLength(0);
  });

  it("sends one update for a change just before the answer of the open", async () => {
    const h = harness();
    void h.sender.open();
    h.moveTo(5);
    h.opens[0]?.answer({ kind: "opened" });
    await settle();
    expect(h.updates).toHaveLength(1);
  });

  it("does not open again while an open runs, and brings the open window forward later", async () => {
    const h = harness();
    void h.sender.open();
    void h.sender.open();
    expect(h.opens).toHaveLength(1);
    h.opens[0]?.answer({ kind: "opened" });
    await settle();
    void h.sender.open();
    expect(h.opens).toHaveLength(2);
    expect(h.opens[1]?.list.revision).toBe(2);
    // One subscription serves the window, however often the user clicks.
    expect(h.listeners.size).toBe(1);
  });

  it("sends no more lists after an update that finds no window, until the next open", async () => {
    const h = harness();
    await h.openWindow();
    h.moveTo(5);
    await settle();
    h.updates[0]?.answer({ kind: "noWindow" });
    await settle();
    expect(h.listeners.size).toBe(0);
    h.readFacts.mockClear();
    h.moveTo(6);
    await settle();
    expect(h.updates).toHaveLength(1);
    expect(h.readFacts).not.toHaveBeenCalled();

    await h.openWindow();
    expect(firstLabel(h.opens[1]?.list)).toBe("00:00:07.000");
    h.moveTo(7);
    await settle();
    expect(h.updates).toHaveLength(2);
  });

  it("ignores the answer of an update from before a newer open", async () => {
    const h = harness();
    await h.openWindow();
    h.moveTo(5);
    await settle();
    void h.sender.open();
    // The answer comes while the newer open runs, and it is about the closed window.
    h.updates[0]?.answer({ kind: "noWindow" });
    await settle();
    h.opens[1]?.answer({ kind: "opened" });
    await settle();
    h.moveTo(6);
    await settle();
    expect(h.updates).toHaveLength(2);
  });

  it("ignores that answer after the newer open too", async () => {
    const h = harness();
    await h.openWindow();
    h.moveTo(5);
    await settle();
    await h.openWindow();
    h.updates[0]?.answer({ kind: "noWindow" });
    await settle();
    h.moveTo(6);
    await settle();
    expect(h.updates).toHaveLength(2);
  });

  it("sends one update at most for a change that waits when the user opens again", async () => {
    const h = harness();
    await h.openWindow();
    h.moveTo(5);
    // The open takes the new list before the update of the change goes.
    await h.openWindow();
    expect(firstLabel(h.opens[1]?.list)).toBe("00:00:06.000");
    expect(h.updates).toHaveLength(0);
  });

  it("follows nothing after an open that fails, and opens again", async () => {
    const h = harness();
    void h.sender.open();
    h.moveTo(5);
    h.opens[0]?.answer(FAILED);
    await settle();
    expect(h.updates).toHaveLength(0);
    expect(h.listeners.size).toBe(0);
    expect(consoleError).toHaveBeenCalledOnce();
    await h.openWindow();
    h.moveTo(6);
    await settle();
    expect(h.updates).toHaveLength(1);
  });

  it("sends a list that failed again after the next change, and its current row after it", async () => {
    const h = harness();
    h.setCue(cueOf(0));
    await h.openWindow();
    h.moveTo(5);
    await settle();
    h.updates[0]?.answer(FAILED);
    await settle();
    expect(consoleError).toHaveBeenCalledOnce();
    // Nothing goes before a change.
    expect(h.updates).toHaveLength(1);
    // The change gives the same list.
    h.setCue(cueOf(1));
    await settle();
    expect(h.updates.map(({ list }) => list.revision)).toEqual([2, 3]);
    expect(h.updates[1]?.list.groups).toEqual(h.updates[0]?.list.groups);
    expect(h.currents()).toEqual([
      [1, 0],
      [2, 0],
      [3, 1],
    ]);
    expect(h.sent).toEqual(["row 1", "list 2", "row 2", "list 3", "row 3"]);

    // The list fails again, and the change gives the same row too.
    h.updates[1]?.answer(FAILED);
    await settle();
    h.setCue(cueOf(1));
    await settle();
    expect(h.updates).toHaveLength(3);
    expect(h.currents()[3]).toEqual([4, 1]);

    h.updates[2]?.answer({ kind: "updated" });
    await settle();
    h.setCue(cueOf(1));
    await settle();
    expect(h.updates).toHaveLength(3);
    expect(h.currents()).toHaveLength(4);
  });

  it("sends a list that failed again after a change that comes right after the failure", async () => {
    const h = harness();
    await h.openWindow();
    h.moveTo(5);
    await settle();
    h.updates[0]?.answer(FAILED);
    h.setCue(cueOf(1));
    await settle();
    expect(h.updates).toHaveLength(2);
    expect(h.sent.slice(-2)).toEqual(["list 3", "row 3"]);
  });

  it("does not send a list again after the failure of a list before it", async () => {
    const h = harness();
    await h.openWindow();
    h.moveTo(5);
    await settle();
    h.moveTo(6);
    await settle();
    h.updates[0]?.answer(FAILED);
    h.updates[1]?.answer({ kind: "updated" });
    await settle();
    expect(consoleError).toHaveBeenCalledOnce();
    h.moveTo(6);
    await settle();
    expect(h.updates).toHaveLength(2);
  });

  it("sends the last list again when a list before it fails too, and later", async () => {
    const h = harness();
    await h.openWindow();
    h.moveTo(5);
    await settle();
    h.moveTo(6);
    await settle();
    h.updates[1]?.answer(FAILED);
    await settle();
    h.updates[0]?.answer(FAILED);
    await settle();
    h.moveTo(6);
    await settle();
    expect(h.updates).toHaveLength(3);
    expect(firstLabel(h.updates[2]?.list)).toBe("00:00:07.000");
  });

  it("does not send a list again after a failure from before a newer open", async () => {
    // The answer comes after the newer open, or while it runs.
    for (const isOpen of [true, false]) {
      const h = harness();
      await h.openWindow();
      h.moveTo(5);
      await settle();
      void h.sender.open();
      if (isOpen) {
        h.opens[1]?.answer({ kind: "opened" });
        await settle();
      }
      h.updates[0]?.answer(FAILED);
      await settle();
      h.opens[1]?.answer({ kind: "opened" });
      await settle();
      h.moveTo(5);
      await settle();
      expect(h.updates, String(isOpen)).toHaveLength(1);
    }
    expect(consoleError).not.toHaveBeenCalled();
  });

  it("does not send a list again when an open took its place", async () => {
    const h = harness();
    await h.openWindow();
    h.moveTo(5);
    await settle();
    h.updates[0]?.answer(FAILED);
    await settle();
    await h.openWindow();
    h.moveTo(5);
    await settle();
    expect(h.updates).toHaveLength(1);
  });
});

describe("the current row of the subtitle window", () => {
  it("goes after the open, after a new list and after a change of the row", async () => {
    const h = harness();
    h.setCue(cueOf(0));
    await settle();
    expect(h.currents()).toEqual([]);
    await h.openWindow();
    expect(h.currents()).toEqual([[1, 0]]);
    h.setCue(cueOf(1));
    await settle();
    h.moveTo(5);
    await settle();
    h.setCue(null);
    await settle();
    expect(h.currents()).toEqual([
      [1, 0],
      [1, 1],
      [2, 1],
      [2, null],
    ]);
    expect(h.updates).toHaveLength(1);
  });

  it("goes with no row after an open with no current subtitle", async () => {
    const h = harness();
    await h.openWindow();
    // The open window is brought forward, and it can have the mark of the list before.
    await h.openWindow();
    expect(h.currents()).toEqual([
      [1, null],
      [2, null],
    ]);
  });

  it("is null for a cue that the last list does not have", async () => {
    const h = harness();
    await h.openWindow();
    for (const cue of [cueOf(0, "b1"), cueOf(0, "a1", { ...RESULT }), cueOf(2)]) {
      h.setCue(cueOf(1));
      await settle();
      h.setCue(cue);
      await settle();
    }
    expect(h.currents().map(([, row]) => row)).toEqual([
      null,
      1,
      null,
      1,
      null,
      1,
      null,
    ]);
  });

  it("does not go for a change that gives the same row", async () => {
    const h = harness();
    h.setCue(cueOf(0));
    await h.openWindow();
    h.setCue(cueOf(0));
    await settle();
    h.setCue(cueOf(1));
    h.setCue(cueOf(0));
    await settle();
    expect(h.currents()).toEqual([[1, 0]]);
  });

  it("goes one at a time, and only the newest state goes after the answer", async () => {
    const h = harness({ holdsCurrent: true });
    h.setCue(cueOf(0));
    await h.openWindow();
    h.setCue(cueOf(1));
    await settle();
    h.moveTo(5);
    await settle();
    h.setCue(null);
    await settle();
    expect(h.currents()).toEqual([[1, 0]]);
    // The list does not wait for the row.
    expect(h.updates).toHaveLength(1);
    await h.answerCurrent();
    expect(h.currents()).toEqual([
      [1, 0],
      [2, null],
    ]);
    await h.answerCurrent();
    expect(h.currents()).toHaveLength(2);
  });

  it("goes with no answer of the update of its list", async () => {
    const h = harness();
    h.setCue(cueOf(0));
    await h.openWindow();
    h.moveTo(5);
    await settle();
    expect(h.updates).toHaveLength(1);
    expect(h.currents()).toEqual([
      [1, 0],
      [2, 0],
    ]);
  });

  it("does not go while an open runs, and goes after it", async () => {
    const h = harness();
    void h.sender.open();
    h.setCue(cueOf(0));
    await settle();
    expect(h.currents()).toEqual([]);
    h.opens[0]?.answer({ kind: "opened" });
    await settle();
    expect(h.currents()).toEqual([[1, 0]]);
  });

  it("ends the updates when it finds no window", async () => {
    const h = harness({ holdsCurrent: true });
    h.setCue(cueOf(0));
    await h.openWindow();
    h.setCue(cueOf(1));
    await settle();
    await h.answerCurrent({ kind: "noWindow" });
    expect(h.listeners.size).toBe(0);
    h.setCue(cueOf(0));
    h.moveTo(5);
    await settle();
    expect(h.currents()).toEqual([[1, 0]]);
    expect(h.updates).toHaveLength(0);
    await h.openWindow();
    expect(h.currents()).toEqual([
      [1, 0],
      [2, 0],
    ]);
  });

  it("ignores the answer of a message from before a newer open, and then sends the new state", async () => {
    const h = harness({ holdsCurrent: true });
    h.setCue(cueOf(0));
    await h.openWindow();
    await h.openWindow();
    // The first message has no answer yet.
    expect(h.currents()).toEqual([[1, 0]]);
    await h.answerCurrent({ kind: "noWindow" });
    expect(h.listeners.size).toBe(1);
    expect(h.currents()).toEqual([
      [1, 0],
      [2, 0],
    ]);
  });

  it("goes again after the next change when it failed, also with the same row", async () => {
    const h = harness({ holdsCurrent: true });
    h.setCue(cueOf(0));
    await h.openWindow();
    for (const times of [1, 2]) {
      await h.answerCurrent(FAILED);
      expect(consoleError).toHaveBeenCalledTimes(times);
      // Nothing goes before a change.
      expect(h.currents()).toHaveLength(times);
      h.setCue(cueOf(0));
      await settle();
      expect(h.currents()).toHaveLength(times + 1);
    }
    await h.answerCurrent();
    h.setCue(cueOf(0));
    await settle();
    expect(h.currents()).toEqual([
      [1, 0],
      [1, 0],
      [1, 0],
    ]);
    expect(h.updates).toHaveLength(0);
  });

  it("goes with the newest row of the same list after the failure of a row before it", async () => {
    const h = harness({ holdsCurrent: true });
    h.setCue(cueOf(0));
    await h.openWindow();
    await h.answerCurrent();
    h.setCue(cueOf(1));
    await settle();
    // This change comes while the row 1 has no answer, and no other change comes after it.
    h.setCue(null);
    await settle();
    await h.answerCurrent(FAILED);
    expect(h.currents()).toEqual([
      [1, 0],
      [1, 1],
      [1, null],
    ]);
    // The same row does not go again before a change.
    await h.answerCurrent(FAILED);
    expect(h.currents()).toHaveLength(3);
  });

  it("goes with the newest list after the failure of a message for an older list", async () => {
    const h = harness({ holdsCurrent: true });
    h.setCue(cueOf(0));
    await h.openWindow();
    h.moveTo(5);
    await settle();
    await h.answerCurrent(FAILED);
    expect(h.currents()).toEqual([
      [1, 0],
      [2, 0],
    ]);
    await h.answerCurrent();
    h.setCue(cueOf(0));
    await settle();
    expect(h.currents()).toHaveLength(2);
  });

  it("goes with the list of a newer open after a failure from before it", async () => {
    const h = harness({ holdsCurrent: true });
    h.setCue(cueOf(0));
    await h.openWindow();
    await h.openWindow();
    await h.answerCurrent(FAILED);
    expect(consoleError).not.toHaveBeenCalled();
    expect(h.currents()).toEqual([
      [1, 0],
      [2, 0],
    ]);
  });
});

describe("the list that goes at once", () => {
  it("has each change until now, and its revision comes back", async () => {
    const h = harness();
    await h.openWindow();
    h.moveTo(4);
    h.moveTo(5);
    expect(h.sender.sendNow()).toBe(2);
    expect(h.updates.map(({ list }) => list.revision)).toEqual([2]);
    expect(firstLabel(h.updates[0]?.list)).toBe("00:00:06.000");
    // The update of the task has nothing more to send.
    await settle();
    expect(h.updates).toHaveLength(1);
    // The current row goes with it, as with each other list.
    expect(h.currents()).toEqual([
      [1, null],
      [2, null],
    ]);
  });

  it("does not go when the last list has each change", async () => {
    const h = harness();
    await h.openWindow();
    expect(h.sender.sendNow()).toBe(1);
    h.moveTo(5);
    await settle();
    expect(h.sender.sendNow()).toBe(2);
    expect(h.updates).toHaveLength(1);
  });

  it("goes again after it failed", async () => {
    const h = harness();
    await h.openWindow();
    h.moveTo(5);
    await settle();
    h.updates[0]?.answer(FAILED);
    await settle();
    expect(h.sender.sendNow()).toBe(3);
    expect(h.updates.map(({ list }) => list.revision)).toEqual([2, 3]);
  });

  it("goes at the end of an open that runs, and its revision comes back before that", async () => {
    const h = harness();
    await h.openWindow();
    void h.sender.open();
    expect(h.sender.sendNow()).toBe(2);
    h.moveTo(5);
    expect(h.sender.sendNow()).toBe(3);
    h.moveTo(6);
    expect(h.sender.sendNow()).toBe(3);
    expect(h.updates).toHaveLength(0);
    h.opens[1]?.answer({ kind: "opened" });
    await settle();
    expect(h.updates.map(({ list }) => list.revision)).toEqual([3]);
    expect(firstLabel(h.updates[0]?.list)).toBe("00:00:07.000");
    expect(h.sender.sendNow()).toBe(3);
    expect(h.updates).toHaveLength(1);
  });

  it("goes at that time also when the subtitles changed back", async () => {
    const h = harness();
    await h.openWindow();
    void h.sender.open();
    h.moveTo(5);
    expect(h.sender.sendNow()).toBe(3);
    h.moveTo(0);
    expect(h.sender.sendNow()).toBe(3);
    h.opens[1]?.answer({ kind: "opened" });
    await settle();
    expect(h.updates.map(({ list }) => list.revision)).toEqual([3]);
    expect(firstLabel(h.updates[0]?.list)).toBe("00:00:01.000");
    // One time only.
    h.moveTo(0);
    await settle();
    expect(h.updates).toHaveLength(1);
  });

  it("keeps its promise when that open fails: the next list has a higher revision", async () => {
    const h = harness();
    await h.openWindow();
    void h.sender.open();
    h.moveTo(5);
    expect(h.sender.sendNow()).toBe(3);
    h.opens[1]?.answer(FAILED);
    await settle();
    await h.openWindow();
    expect(h.opens[2]?.list.revision).toBe(3);
    expect(firstLabel(h.opens[2]?.list)).toBe("00:00:06.000");
    expect(h.updates).toHaveLength(0);
  });

  it("is not there with no window", async () => {
    const h = harness();
    expect(h.sender.sendNow()).toBe(0);
    await h.openWindow();
    h.moveTo(5);
    await settle();
    h.updates[0]?.answer({ kind: "noWindow" });
    await settle();
    h.moveTo(6);
    expect(h.sender.sendNow()).toBe(0);
    expect(h.updates).toHaveLength(1);
  });
});

describe("a jump of the subtitle window", () => {
  it("goes to the start of the cue of the row", async () => {
    const h = harness();
    await h.openWindow();
    h.sender.jump({ revision: 1, row: 1 });
    expect(h.seek).toHaveBeenCalledExactlyOnceWith("a1", {
      seconds: 3,
      frameIndex: 76,
    });
  });

  it("takes a jump that comes before the answer of the open", () => {
    const h = harness();
    void h.sender.open();
    h.sender.jump({ revision: 1, row: 0 });
    expect(h.seek).toHaveBeenCalledOnce();
  });

  it("does nothing for the revision of an older or an unknown list", async () => {
    const h = harness();
    h.sender.jump({ revision: 0, row: 0 });
    await h.openWindow();
    h.moveTo(5);
    await settle();
    h.sender.jump({ revision: 1, row: 0 });
    h.sender.jump({ revision: 3, row: 0 });
    expect(h.seek).not.toHaveBeenCalled();
    h.sender.jump({ revision: 2, row: 0 });
    expect(h.seek).toHaveBeenCalledOnce();
  });

  it("does nothing for the list before the last one, also when the last one failed", async () => {
    const h = harness();
    await h.openWindow();
    h.moveTo(5);
    await settle();
    h.updates[0]?.answer(FAILED);
    await settle();
    h.sender.jump({ revision: 1, row: 0 });
    expect(h.seek).not.toHaveBeenCalled();
    // The window can have the last list, because the answer can fail after Rust stored it.
    h.sender.jump({ revision: 2, row: 0 });
    expect(h.seek).toHaveBeenCalledOnce();
  });

  it("does nothing for a row that the list does not have", async () => {
    const h = harness();
    await h.openWindow();
    h.sender.jump({ revision: 1, row: 2 });
    expect(h.seek).not.toHaveBeenCalled();
  });

  it("does nothing while a dialog, a menu or a file dialog is open", async () => {
    const h = harness();
    await h.openWindow();
    h.setTakesJumps(false);
    h.sender.jump({ revision: 1, row: 0 });
    expect(h.seek).not.toHaveBeenCalled();
  });

  it("does nothing after an update that finds no window", async () => {
    const h = harness();
    await h.openWindow();
    h.moveTo(5);
    await settle();
    h.updates[0]?.answer({ kind: "noWindow" });
    await settle();
    h.sender.jump({ revision: 2, row: 0 });
    expect(h.seek).not.toHaveBeenCalled();
  });
});
