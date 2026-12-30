import { describe, expect, it, vi } from "vitest";
import type { InvokeFn } from "@/lib/ipc";
import {
  closeSubtitlesWindow,
  jumpToSubtitle,
  openSubtitlesWindow,
  readCurrentSubtitle,
  readSubtitleList,
  runSubtitlesShortcut,
  setCurrentSubtitle,
  subtitlesWindowFailureOfError,
  updateSubtitlesWindow,
} from "./client";
import { BACKEND_SUBTITLES_WINDOW_ERROR_CODES, type SubtitleList } from "./types";

const LIST: SubtitleList = {
  revision: 7,
  truncated: false,
  groups: [
    {
      clipId: "clip-1",
      subtitles: 3,
      videoName: null,
      rows: [{ startMs: 0, endMs: 900, label: "00:00:00:00", text: "a" }],
    },
  ],
  videos: [
    { sourceId: "source-1", name: "a.mp4", hasSubtitles: true, canRecognize: true },
  ],
};

const WIRE = {
  revision: 7,
  truncated: false,
  groups: [
    {
      clipId: "clip-1",
      subtitles: 3,
      videoName: null,
      rows: [[0, 900, "00:00:00:00", "a"]],
    },
  ],
  videos: [
    { sourceId: "source-1", name: "a.mp4", hasSubtitles: true, canRecognize: true },
  ],
};

/**
 * An invoke that answers `answer`, or rejects with it when `rejects` is true. Tauri rejects with
 * the plain object that the Rust command returned, not with an `Error`.
 */
function invokeWith(answer: unknown, rejects = false) {
  const invoke = vi.fn((..._args: unknown[]): Promise<unknown> =>
    Promise.resolve(answer),
  );
  if (rejects) {
    invoke.mockRejectedValue(answer);
  }
  return invoke;
}

/** `mock` as the invoke of the clients. */
function asInvoke(mock: ReturnType<typeof invokeWith>): InvokeFn {
  return mock as unknown as InvokeFn;
}

/** Each client, with arguments that Rust takes. */
const CLIENTS: readonly [string, (invoke: InvokeFn) => Promise<unknown>][] = [
  ["open_subtitles_window", (invoke) => openSubtitlesWindow(LIST, invoke)],
  ["update_subtitles_window", (invoke) => updateSubtitlesWindow(LIST, invoke)],
  [
    "set_current_subtitle",
    (invoke) =>
      setCurrentSubtitle(
        { revision: 7, row: 0, recognition: null, sequence: 1 },
        invoke,
      ),
  ],
  ["read_subtitle_list", (invoke) => readSubtitleList(invoke)],
  ["read_current_subtitle", (invoke) => readCurrentSubtitle(invoke)],
  ["jump_to_subtitle", (invoke) => jumpToSubtitle({ revision: 7, row: 0 }, invoke)],
  [
    "run_subtitles_shortcut",
    (invoke) => runSubtitlesShortcut({ action: "undo", repeat: false }, invoke),
  ],
  ["close_subtitles_window", (invoke) => closeSubtitlesWindow(invoke)],
];

describe("the clients of the subtitle window (ADR 091)", () => {
  it("answer with the code and the detail of a refusal, and never throw", async () => {
    for (const [command, call] of CLIENTS) {
      for (const code of BACKEND_SUBTITLES_WINDOW_ERROR_CODES) {
        const invoke = invokeWith({ code, detail: "a fault" }, true);
        await expect(call(asInvoke(invoke))).resolves.toEqual({
          kind: "failed",
          failure: { code, detail: "a fault" },
        });
        expect(invoke.mock.calls[0][0]).toBe(command);
      }
      const throws = (() => {
        throw new Error("no runtime");
      }) as InvokeFn;
      await expect(call(throws)).resolves.toEqual({
        kind: "failed",
        failure: { code: "unknown", detail: null },
      });
    }
  });

  it("call Rust before they return, so the calls keep their order", () => {
    for (const [, call] of CLIENTS) {
      const invoke = invokeWith(null);
      void call(asInvoke(invoke));
      expect(invoke).toHaveBeenCalledTimes(1);
    }
  });
});

describe("openSubtitlesWindow", () => {
  it("sends the list in its JSON", async () => {
    const invoke = invokeWith(null);
    await expect(openSubtitlesWindow(LIST, asInvoke(invoke))).resolves.toEqual({
      kind: "opened",
    });
    expect(invoke.mock.calls).toEqual([["open_subtitles_window", { list: WIRE }]]);
  });
});

describe("updateSubtitlesWindow", () => {
  it("sends the list, and tells whether a window is open", async () => {
    const invoke = invokeWith(true);
    await expect(updateSubtitlesWindow(LIST, asInvoke(invoke))).resolves.toEqual({
      kind: "updated",
    });
    expect(invoke.mock.calls).toEqual([["update_subtitles_window", { list: WIRE }]]);
    await expect(
      updateSubtitlesWindow(LIST, asInvoke(invokeWith(false))),
    ).resolves.toEqual({ kind: "noWindow" });
  });

  it("answers invalidResponse for an answer that is not a boolean", async () => {
    for (const answer of [null, undefined, 1, "true"]) {
      await expect(
        updateSubtitlesWindow(LIST, asInvoke(invokeWith(answer))),
      ).resolves.toEqual({
        kind: "failed",
        failure: { code: "invalidResponse", detail: null },
      });
    }
  });
});

describe("setCurrentSubtitle", () => {
  it("sends the row or no row, and tells whether a window is open", async () => {
    const invoke = invokeWith(true);
    const recognition = { name: "a.mp4", step: "recognizing", percent: 41 } as const;
    const wide = {
      revision: 7,
      row: 3,
      recognition: { ...recognition, job: 1 },
      sequence: 1,
      clipId: "clip-1",
    };
    await expect(setCurrentSubtitle(wide, asInvoke(invoke))).resolves.toEqual({
      kind: "updated",
    });
    await setCurrentSubtitle(
      { revision: 7, row: null, recognition: null, sequence: 2 },
      asInvoke(invoke),
    );
    expect(invoke.mock.calls).toEqual([
      [
        "set_current_subtitle",
        { current: { revision: 7, row: 3, recognition, sequence: 1 } },
      ],
      [
        "set_current_subtitle",
        { current: { revision: 7, row: null, recognition: null, sequence: 2 } },
      ],
    ]);
    await expect(
      setCurrentSubtitle(
        { revision: 7, row: 0, recognition: null, sequence: 3 },
        asInvoke(invokeWith(false)),
      ),
    ).resolves.toEqual({ kind: "noWindow" });
    await expect(
      setCurrentSubtitle(
        { revision: 7, row: 0, recognition: null, sequence: 3 },
        asInvoke(invokeWith(null)),
      ),
    ).resolves.toEqual({
      kind: "failed",
      failure: { code: "invalidResponse", detail: null },
    });
  });
});

describe("readCurrentSubtitle", () => {
  it("reads the stored row, or null when there is none", async () => {
    for (const current of [
      { revision: 7, row: 3, recognition: null },
      {
        revision: 7,
        row: null,
        recognition: { name: "a.mp4", step: "starting", percent: null },
      },
      null,
    ]) {
      await expect(readCurrentSubtitle(asInvoke(invokeWith(current)))).resolves.toEqual(
        { kind: "current", current },
      );
    }
  });

  it("answers invalidResponse for an answer of another shape", async () => {
    for (const answer of [undefined, 3, { revision: 7 }]) {
      await expect(readCurrentSubtitle(asInvoke(invokeWith(answer)))).resolves.toEqual({
        kind: "failed",
        failure: { code: "invalidResponse", detail: null },
      });
    }
  });
});

describe("readSubtitleList", () => {
  it("reads the stored list, or null when there is none", async () => {
    await expect(readSubtitleList(asInvoke(invokeWith(WIRE)))).resolves.toEqual({
      kind: "list",
      list: LIST,
    });
    await expect(readSubtitleList(asInvoke(invokeWith(null)))).resolves.toEqual({
      kind: "list",
      list: null,
    });
  });

  it("answers invalidResponse for an answer of another shape", async () => {
    for (const answer of [undefined, [], { ...WIRE, groups: null }]) {
      await expect(readSubtitleList(asInvoke(invokeWith(answer)))).resolves.toEqual({
        kind: "failed",
        failure: { code: "invalidResponse", detail: null },
      });
    }
  });
});

describe("the messages of the page of the subtitle window", () => {
  it("send only the fields that Rust takes", async () => {
    const invoke = invokeWith(null);
    const jump = { revision: 7, row: 3, clipId: "clip-1" };
    await expect(jumpToSubtitle(jump, asInvoke(invoke))).resolves.toEqual({
      kind: "done",
    });
    const shortcut = { action: "markIn", repeat: true, key: "i" } as const;
    await expect(runSubtitlesShortcut(shortcut, asInvoke(invoke))).resolves.toEqual({
      kind: "done",
    });
    await expect(closeSubtitlesWindow(asInvoke(invoke))).resolves.toEqual({
      kind: "done",
    });
    expect(invoke.mock.calls).toEqual([
      ["jump_to_subtitle", { jump: { revision: 7, row: 3 } }],
      ["run_subtitles_shortcut", { shortcut: { action: "markIn", repeat: true } }],
      ["close_subtitles_window", undefined],
    ]);
  });
});

describe("subtitlesWindowFailureOfError", () => {
  it("has no detail when Rust sends none", () => {
    expect(subtitlesWindowFailureOfError({ code: "superseded" })).toEqual({
      code: "superseded",
      detail: null,
    });
  });

  it("gives unknown for a rejection with no code of the commands", () => {
    // Tauri rejects a command that a window may not call with a text.
    expect(subtitlesWindowFailureOfError("read_subtitle_list not allowed")).toEqual({
      code: "unknown",
      detail: "read_subtitle_list not allowed",
    });
    for (const error of [
      { code: "invalidResponse" },
      { code: 1 },
      {},
      null,
      undefined,
      new Error("local"),
    ]) {
      expect(subtitlesWindowFailureOfError(error)).toEqual({
        code: "unknown",
        detail: null,
      });
    }
  });
});
