import { afterEach, describe, expect, it, vi } from "vitest";
import type { EventSubscribe, UnlistenFn } from "@/lib/ipc";
import type { ReadSubtitleListResult } from "./client";
import {
  startSubtitleJumpListener,
  startSubtitleListListener,
  startSubtitlesShortcutListener,
} from "./listeners";

// The listen of the current window. The fake records the names of the events.
const webviewWindow = vi.hoisted(() => ({
  listen: vi.fn((_event: string, _handler: unknown) => Promise.resolve(() => {})),
}));

vi.mock("@tauri-apps/api/webviewWindow", () => ({
  getCurrentWebviewWindow: () => webviewWindow,
}));

afterEach(() => {
  vi.restoreAllMocks();
  webviewWindow.listen.mockClear();
});

/** An event whose subscription the test completes, and which the test sends. */
function createEvent() {
  let resolve: (unlisten: UnlistenFn) => void = () => undefined;
  let handler: (payload: unknown) => void = () => undefined;
  const unlisten = vi.fn();
  const subscribe: EventSubscribe = (next) => {
    handler = next;
    return new Promise<UnlistenFn>((resolvePromise) => {
      resolve = resolvePromise;
    });
  };
  return {
    subscribe,
    unlisten,
    ready: () => {
      resolve(unlisten);
    },
    send: (payload: unknown = null) => {
      handler(payload);
    },
  };
}

/** A read of the list that the test answers, one call after the other. */
function createRead() {
  const answers: ((result: ReadSubtitleListResult) => void)[] = [];
  const read = vi.fn(
    () =>
      new Promise<ReadSubtitleListResult>((resolve) => {
        answers.push(resolve);
      }),
  );
  return {
    read,
    answer: async (result: ReadSubtitleListResult) => {
      answers.shift()?.(result);
      await flush();
    },
  };
}

async function flush(): Promise<void> {
  for (let turn = 0; turn < 6; turn += 1) {
    await Promise.resolve();
  }
}

function listAt(revision: number): ReadSubtitleListResult {
  return { kind: "list", list: { revision, truncated: false, groups: [] } };
}

/** A started list listener, and the revisions that it gave. */
function startList() {
  const event = createEvent();
  const source = createRead();
  const revisions: number[] = [];
  const stop = startSubtitleListListener({
    onList: (list) => revisions.push(list.revision),
    subscribe: event.subscribe,
    read: source.read,
  });
  return { event, source, revisions, stop };
}

describe("startSubtitleListListener", () => {
  it("reads the list only when it listens, and again after each event", async () => {
    const { event, source, revisions } = startList();
    await flush();
    // A read before the listener could miss a list that Rust stores between the two.
    expect(source.read).not.toHaveBeenCalled();
    event.ready();
    await flush();
    expect(source.read).toHaveBeenCalledTimes(1);
    await source.answer(listAt(1));
    event.send();
    await source.answer(listAt(2));
    expect(revisions).toEqual([1, 2]);
  });

  it("gives no list that is not newer than the last one", async () => {
    const { event, source, revisions } = startList();
    event.ready();
    await flush();
    await source.answer(listAt(5));
    // An open that brings the window forward sends the event also for a list that it did not store.
    event.send();
    await source.answer(listAt(5));
    event.send();
    await source.answer(listAt(4));
    // Rust has no list, because the main page loads again.
    event.send();
    await source.answer({ kind: "list", list: null });
    expect(revisions).toEqual([5]);
  });

  it("gives a list again when the page could not show it", async () => {
    const error = vi.spyOn(console, "error").mockImplementation(() => undefined);
    const event = createEvent();
    const source = createRead();
    const onList = vi.fn().mockImplementationOnce(() => {
      throw new Error("no page");
    });
    startSubtitleListListener({
      onList,
      subscribe: event.subscribe,
      read: source.read,
    });
    event.ready();
    await flush();
    await source.answer(listAt(1));
    expect(error).toHaveBeenCalledTimes(1);
    event.send();
    await source.answer(listAt(1));
    event.send();
    await source.answer(listAt(1));
    expect(onList).toHaveBeenCalledTimes(2);
  });

  it("reads once more for all the events of one read", async () => {
    const { event, source, revisions } = startList();
    event.ready();
    await flush();
    event.send();
    event.send();
    event.send();
    expect(source.read).toHaveBeenCalledTimes(1);
    await source.answer(listAt(1));
    expect(source.read).toHaveBeenCalledTimes(2);
    await source.answer(listAt(4));
    expect(source.read).toHaveBeenCalledTimes(2);
    expect(revisions).toEqual([1, 4]);
  });

  it("reads again after a read that failed", async () => {
    const error = vi.spyOn(console, "error").mockImplementation(() => undefined);
    const { event, source, revisions } = startList();
    event.ready();
    await flush();
    await source.answer({
      kind: "failed",
      failure: { code: "invalidResponse", detail: null },
    });
    expect(error).toHaveBeenCalledTimes(1);
    event.send();
    await source.answer(listAt(2));
    expect(revisions).toEqual([2]);
  });

  it("keeps reading when a receiver throws", async () => {
    const error = vi.spyOn(console, "error").mockImplementation(() => undefined);
    const event = createEvent();
    const source = createRead();
    const onList = vi.fn().mockImplementationOnce(() => {
      throw new Error("a fault of the view");
    });
    startSubtitleListListener({
      onList,
      subscribe: event.subscribe,
      read: source.read,
    });
    event.ready();
    await flush();
    event.send();
    await source.answer(listAt(1));
    await source.answer(listAt(2));
    expect(error).toHaveBeenCalledTimes(1);
    expect(onList).toHaveBeenCalledTimes(2);
  });

  it("gives nothing after the stop, and releases the event", async () => {
    const { event, source, revisions, stop } = startList();
    event.ready();
    await flush();
    event.send();
    stop();
    expect(event.unlisten).toHaveBeenCalledTimes(1);
    await source.answer(listAt(1));
    event.send();
    await flush();
    expect(revisions).toEqual([]);
    expect(source.read).toHaveBeenCalledTimes(1);
  });
});

describe("startSubtitleJumpListener", () => {
  it("gives each jump, and ignores a payload of another shape", () => {
    const event = createEvent();
    const onJump = vi.fn();
    const stop = startSubtitleJumpListener({ onJump, subscribe: event.subscribe });
    event.send({ revision: 7, row: 3 });
    event.send({ revision: 7 });
    event.send(null);
    event.send({ revision: 7, row: 4 });
    expect(onJump.mock.calls).toEqual([
      [{ revision: 7, row: 3 }],
      [{ revision: 7, row: 4 }],
    ]);
    stop();
    event.send({ revision: 7, row: 5 });
    expect(onJump).toHaveBeenCalledTimes(2);
  });
});

describe("startSubtitlesShortcutListener", () => {
  it("gives each action, and ignores an action that the window does not send", () => {
    const event = createEvent();
    const onShortcut = vi.fn();
    const stop = startSubtitlesShortcutListener({
      onShortcut,
      subscribe: event.subscribe,
    });
    event.send({ action: "undo", repeat: false });
    event.send({ action: "exportVideo", repeat: false });
    event.send({ action: "undo", repeat: true });
    expect(onShortcut.mock.calls).toEqual([
      [{ action: "undo", repeat: false }],
      [{ action: "undo", repeat: true }],
    ]);
    stop();
    event.send({ action: "undo", repeat: false });
    expect(onShortcut).toHaveBeenCalledTimes(2);
  });
});

describe("the events of the listeners", () => {
  it("are heard in the current window by their names", () => {
    const stops = [
      startSubtitleListListener({
        onList: () => undefined,
        read: () => Promise.resolve(listAt(1)),
      }),
      startSubtitleJumpListener({ onJump: () => undefined }),
      startSubtitlesShortcutListener({ onShortcut: () => undefined }),
    ];
    expect(webviewWindow.listen.mock.calls.map(([name]) => name)).toEqual([
      "subtitles-window:list-changed",
      "subtitles-window:jump",
      "subtitles-window:shortcut",
    ]);
    for (const stop of stops) {
      stop();
    }
  });
});
