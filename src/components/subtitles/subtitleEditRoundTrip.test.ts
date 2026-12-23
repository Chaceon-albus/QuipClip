/**
 * An edit and a deletion between the two windows (ADR 095, "The order"): the controller of the subtitle
 * window, the parts of the main window over their real stores, and the clients of both, with a fake Rust
 * between them. The fake passes each value on as JSON text, as the IPC does.
 */

import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { nativeContextMenuState } from "@/components/layout/nativeContextMenuState";
import { runSubtitlesWindowShortcut } from "@/components/layout/useSubtitlesWindow";
import {
  testImported,
  testResult,
  testSource,
  TWO_CLIPS,
  TWO_SEGMENTS,
} from "@/components/speech/speechTestSupport";
import { subtitlesWindow } from "@/components/speech/subtitlesWindowPage";
import { subtitlesWindowRequests } from "@/components/speech/subtitlesWindowRequestsPage";
import { mediaStore } from "@/features/media/store";
import { sequencePlayback } from "@/features/sequence/playback";
import { recognitionResultStore } from "@/features/speech/result/store";
import {
  readSubtitleList,
  type SubtitleJump,
  type SubtitlesShortcut,
} from "@/features/speech/subtitlesWindow";
import { timelineStore } from "@/features/timeline/store";
import { createSubtitleFilesController } from "./subtitleFilesController";
import { subtitleOfRow } from "./subtitleListModel";
import { createSubtitlesWindowController } from "./subtitlesWindowController";
import type { SubtitlesKeyEvent } from "./subtitlesWindowKeys";
import { doubleClickRow } from "./subtitlesTestSupport";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const A = testImported("/a.mp4", 10, 1);
const TEXTS = ["one", "two", "three", "four"];

const copyOf = (value: unknown): unknown => JSON.parse(JSON.stringify(value));

/** The argument of a command that has one, by its name in `lib/ipc.ts`. */
interface CommandArguments {
  readonly request?: Record<string, unknown>;
  readonly answer?: { readonly number: number; readonly answer: unknown };
  readonly list?: unknown;
  readonly jump?: SubtitleJump;
  readonly shortcut?: SubtitlesShortcut;
}

/** Lets each promise and each microtask of the two pages run. */
const settle = () => new Promise((resolve) => setTimeout(resolve));

/**
 * The two windows. `listsWait` keeps the lists from the page of the subtitle window. A read of a list
 * takes `readMs`, and it gives the list that Rust had at its start.
 */
async function openWindows({ listsWait = false, readMs = 0 } = {}) {
  const files = createSubtitleFilesController();
  const controller = createSubtitlesWindowController({ platform: "macos", files });
  const waiting = new Map<
    number,
    { readonly request: unknown; readonly resolve: (answer: unknown) => void }
  >();
  let storedList: unknown = null;
  let last = 0;
  /** The page reads the stored list, as it does after the event of a new one. */
  const readList = async () => {
    const answer = await readSubtitleList();
    expect(answer.kind).toBe("list");
    if (answer.kind === "list" && answer.list !== null) {
      controller.showList(answer.list);
    }
  };
  vi.mocked(invoke).mockImplementation((name, args) => {
    const { request, answer, list, jump, shortcut } = copyOf(
      args ?? {},
    ) as CommandArguments;
    switch (name) {
      case "ask_main_window":
        return new Promise((resolve) => {
          last += 1;
          waiting.set(last, { request, resolve });
          void subtitlesWindowRequests.serve(last);
        });
      case "take_subtitles_request":
        return Promise.resolve(waiting.get(Number(request?.number))?.request ?? null);
      case "answer_subtitles_request": {
        const call = waiting.get(answer?.number ?? 0);
        waiting.delete(answer?.number ?? 0);
        call?.resolve(answer?.answer);
        return Promise.resolve(call !== undefined);
      }
      case "open_subtitles_window":
      case "update_subtitles_window":
        storedList = list;
        if (!listsWait || name === "open_subtitles_window") {
          // The page hears of a list after the main window sent it.
          setTimeout(() => void readList());
        }
        return Promise.resolve(name === "update_subtitles_window" ? true : null);
      case "read_subtitle_list": {
        const now = storedList;
        return new Promise((resolve) =>
          setTimeout(() => {
            resolve(now);
          }, readMs),
        );
      }
      case "set_current_subtitle":
        return Promise.resolve(true);
      case "jump_to_subtitle":
        if (jump !== undefined) {
          subtitlesWindow.jump(jump);
        }
        return Promise.resolve(null);
      case "run_subtitles_shortcut":
        if (shortcut !== undefined) {
          runSubtitlesWindowShortcut(shortcut);
        }
        return Promise.resolve(null);
      default:
        return Promise.reject(new Error(`no command ${name}`));
    }
  });
  await subtitlesWindow.open();
  await vi.waitFor(() => {
    expect(controller.store.getState().phase).toBe("list");
  });
  const press = (key: string, options: Partial<SubtitlesKeyEvent> = {}) =>
    controller.pressKey(
      {
        key,
        code: key.length === 1 ? `Key${key.toUpperCase()}` : key,
        ctrlKey: false,
        metaKey: false,
        altKey: false,
        shiftKey: false,
        repeat: false,
        isComposing: false,
        keyCode: 0,
        defaultPrevented: false,
        ...options,
      },
      "list",
    );
  return {
    controller,
    state: controller.store.getState,
    press,
    undo: () => press("z", { metaKey: true }),
    readList,
    /** The texts that the subtitle window shows. */
    shown: () => {
      const { model } = controller.viewport.getView();
      return Array.from(
        { length: model.rowCount },
        (_, row) => subtitleOfRow(model, row).text,
      );
    },
  };
}

/** The texts in the store of the main window. */
const stored = () =>
  recognitionResultStore
    .getState()
    .results.get(testResult(A).audioKey)
    ?.cues.map(({ text }) => text);

beforeEach(() => {
  const loaded = timelineStore
    .getState()
    .loadSequence(TWO_CLIPS, [testSource("A"), testSource("B")], TWO_SEGMENTS);
  expect(loaded.ok).toBe(true);
  mediaStore.setState({ sources: { A, B: testImported("/b.mov", 20, 2) } });
  const { keep, removals } = recognitionResultStore.getState();
  const cues = TEXTS.map((text, index) => ({
    startMs: index * 1000,
    endMs: (index + 1) * 1000,
    text,
  }));
  expect(keep(testResult(A, { cues }), removals)).toBe(true);
});

afterEach(async () => {
  // The main window finds no window, and stops its updates.
  vi.mocked(invoke).mockResolvedValue(false);
  timelineStore.getState().clearTimeline();
  mediaStore.setState({ sources: {} });
  recognitionResultStore.getState().removeAll();
  await settle();
  vi.mocked(invoke).mockReset();
  vi.restoreAllMocks();
});

describe("an Undo that the user presses during a deletion", () => {
  it("runs after the deletion, and brings the subtitle back", async () => {
    const { controller, press, undo, shown, state } = await openWindows();
    expect(shown()).toEqual(TEXTS);
    controller.select(1);
    press("Delete");
    undo();
    // Nothing went to the main window but the deletion, which it did not take yet.
    expect(stored()).toEqual(TEXTS);
    await vi.waitFor(() => {
      expect(timelineStore.getState().canRedo).toBe(true);
    });
    expect(stored()).toEqual(TEXTS);
    await settle();
    await settle();
    expect(shown()).toEqual(TEXTS);
    expect(state().editFailure).toBeNull();
  });

  it("does not run after a deletion that failed", async () => {
    const { controller, press, undo, shown, state } = await openWindows();
    controller.select(0);
    press("Delete");
    await settle();
    await settle();
    expect(stored()).toEqual(TEXTS.slice(1));

    // A menu of the main window is open, and the user closes it before the answer comes back.
    const menu = nativeContextMenuState.open();
    press("Delete");
    undo();
    await vi.waitFor(() => {
      expect(state().editFailure).toEqual({ step: "busy" });
    });
    menu.close();
    await settle();
    // The Undo would have brought the first subtitle back.
    expect(stored()).toEqual(TEXTS.slice(1));
    expect(shown()).toEqual(TEXTS.slice(1));
  });
});

describe("several deletions and an Undo with no list between them", () => {
  it("end with the subtitles of the main window", async () => {
    const { controller, press, undo, shown, state, readList } = await openWindows({
      listsWait: true,
    });
    controller.select(1);
    press("Delete");
    press("Delete");
    press("Delete");
    undo();
    await vi.waitFor(() => {
      expect(timelineStore.getState().canRedo).toBe(true);
    });
    await settle();
    expect(stored()).toEqual(["one", "four"]);
    // The page shows its three deletions until the list comes.
    expect(shown()).toEqual(["one"]);
    expect(state()).toMatchObject({ selected: 0, editFailure: null });
    await readList();
    expect(shown()).toEqual(["one", "four"]);
  });
});

describe("a jump after two deletions, while the read of a list is slow", () => {
  it("goes to the subtitle after them", async () => {
    const seek = vi
      .spyOn(sequencePlayback, "seekToClipTime")
      .mockImplementation(() => undefined);
    const { controller, press, shown } = await openWindows({ readMs: 20 });
    controller.select(1);
    press("Delete");
    press("Delete");
    press("Enter");
    await vi.waitFor(() => {
      expect(seek).toHaveBeenCalledOnce();
    });
    // "four" starts three seconds after the first frame of its video.
    expect(seek.mock.calls[0][1].seconds).toBe(3);
    expect(shown()).toEqual(["one", "four"]);
  });
});

describe("a jump that the user makes with the click that saves the field", () => {
  it("goes to the subtitle of its row, with the list that has the edit", async () => {
    const seek = vi
      .spyOn(sequencePlayback, "seekToClipTime")
      .mockImplementation(() => undefined);
    const { controller, press, shown } = await openWindows();
    controller.select(0);
    press("F2");
    controller.typeInField("");
    doubleClickRow(controller, 2);
    expect(seek).not.toHaveBeenCalled();
    await vi.waitFor(() => {
      expect(seek).toHaveBeenCalledOnce();
    });
    expect(shown()).toEqual(["two", "three", "four"]);
    const [clipId, target] = seek.mock.calls[0];
    expect(clipId).toBe("a1");
    // "three" starts two seconds after the first frame of its video.
    expect(target.seconds).toBe(2);
    expect(controller.store.getState().selected).toBe(1);
  });
});
