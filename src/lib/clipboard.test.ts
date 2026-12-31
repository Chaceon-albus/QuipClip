import { describe, expect, it, vi } from "vitest";

import {
  COPIED_FEEDBACK_MS,
  copyText,
  copyTextWhenReady,
  type ClipboardWriter,
  type CreateClipboardItem,
} from "./clipboard";

describe("copyText", () => {
  it("writes the text unchanged and answers copied", async () => {
    const writeText = vi
      .fn<ClipboardWriter["writeText"]>()
      .mockResolvedValue(undefined);
    const text = "[mp4 @ 0x1] Could not write header\n  exit status 1";

    await expect(copyText(text, { writeText })).resolves.toBe("copied");

    expect(writeText).toHaveBeenCalledTimes(1);
    expect(writeText).toHaveBeenCalledWith(text);
  });

  it("answers failed when the write rejects", async () => {
    const writeText = vi
      .fn<ClipboardWriter["writeText"]>()
      .mockRejectedValue(
        new DOMException("Document is not focused.", "NotAllowedError"),
      );

    await expect(copyText("detail", { writeText })).resolves.toBe("failed");
  });

  it("answers failed when the write throws before it returns a promise", async () => {
    const writeText = vi.fn<ClipboardWriter["writeText"]>().mockImplementation(() => {
      throw new TypeError("Illegal invocation");
    });

    await expect(copyText("detail", { writeText })).resolves.toBe("failed");
  });

  it("answers failed when no clipboard exists", async () => {
    await expect(copyText("detail", null)).resolves.toBe("failed");
  });

  it("answers failed when the clipboard has no writeText", async () => {
    const clipboard = {} as unknown as ClipboardWriter;

    await expect(copyText("detail", clipboard)).resolves.toBe("failed");
  });

  it("uses the clipboard of the web view when the caller passes none", async () => {
    const writeText = vi
      .fn<ClipboardWriter["writeText"]>()
      .mockResolvedValue(undefined);
    vi.stubGlobal("navigator", { clipboard: { writeText } });
    try {
      await expect(copyText("detail")).resolves.toBe("copied");
      expect(writeText).toHaveBeenCalledWith("detail");
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("answers failed when the web view has no clipboard and the caller passes none", async () => {
    vi.stubGlobal("navigator", {});
    try {
      await expect(copyText("detail")).resolves.toBe("failed");
    } finally {
      vi.unstubAllGlobals();
    }
  });
});

describe("copyTextWhenReady", () => {
  /** An item is its content here, so a test can read the text that the web view would write. */
  const createItem: CreateClipboardItem = (content) =>
    content as unknown as ClipboardItem;
  const textOf = async (items: ClipboardItem[]) =>
    (
      await (items as unknown as Record<string, Promise<Blob>>[])[0]["text/plain"]
    ).text();

  function createClipboard() {
    const written: string[] = [];
    const write = vi.fn(async (items: ClipboardItem[]) => {
      written.push(await textOf(items));
    });
    const writeText = vi.fn((text: string) => {
      written.push(text);
      return Promise.resolve();
    });
    return { written, write, writeText };
  }

  it("starts the write before the text is ready", async () => {
    // WebKit accepts a write only during the click.
    const clipboard = createClipboard();
    let resolve: (text: string) => void = () => {};
    const text = new Promise<string>((resolveText) => {
      resolve = resolveText;
    });
    const outcome = copyTextWhenReady(text, clipboard, createItem);
    expect(clipboard.write).toHaveBeenCalledTimes(1);
    expect(clipboard.written).toEqual([]);
    resolve("late");
    await expect(outcome).resolves.toBe("copied");
    expect(clipboard.written).toEqual(["late"]);
    expect(clipboard.writeText).not.toHaveBeenCalled();
  });

  it("writes the text itself when the web view has no items or refuses one", async () => {
    const noItems = createClipboard();
    await expect(copyTextWhenReady(Promise.resolve("a"), noItems, null)).resolves.toBe(
      "copied",
    );
    expect(noItems.write).not.toHaveBeenCalled();
    expect(noItems.written).toEqual(["a"]);

    const refused = createClipboard();
    refused.write.mockRejectedValue(new DOMException("No", "NotAllowedError"));
    await expect(
      copyTextWhenReady(Promise.resolve("b"), refused, createItem),
    ).resolves.toBe("copied");
    expect(refused.written).toEqual(["b"]);
  });

  it("checks a late second way just before its write, and not the first way", async () => {
    for (const isStillCurrent of [true, false]) {
      const clipboard = createClipboard();
      let refuse: () => void = () => {};
      clipboard.write.mockImplementationOnce(
        () =>
          new Promise<void>((_resolve, reject) => {
            refuse = () => {
              reject(new DOMException("No", "NotAllowedError"));
            };
          }),
      );
      const isCurrent = vi.fn(() => true);
      const older = copyTextWhenReady(
        Promise.resolve("old"),
        clipboard,
        createItem,
        isCurrent,
      );
      expect(clipboard.write).toHaveBeenCalledTimes(1);
      await copyTextWhenReady(Promise.resolve("new"), clipboard, createItem);
      expect(isCurrent).not.toHaveBeenCalled();

      isCurrent.mockReturnValue(isStillCurrent);
      refuse();
      await expect(older).resolves.toBe(isStillCurrent ? "copied" : "failed");
      expect(clipboard.written).toEqual(isStillCurrent ? ["new", "old"] : ["new"]);
    }
  });

  it("checks the text that waited for a web view without items", async () => {
    const clipboard = createClipboard();
    let resolve: (text: string) => void = () => {};
    const text = new Promise<string>((resolveText) => {
      resolve = resolveText;
    });
    let isCurrent = true;
    const outcome = copyTextWhenReady(text, clipboard, null, () => isCurrent);
    isCurrent = false;
    resolve("late");
    await expect(outcome).resolves.toBe("failed");
    expect(clipboard.writeText).not.toHaveBeenCalled();
  });

  it("writes nothing and answers failed when the text does not come", async () => {
    const clipboard = createClipboard();
    await expect(
      copyTextWhenReady(Promise.reject(new Error("none")), clipboard, createItem),
    ).resolves.toBe("failed");
    expect(clipboard.written).toEqual([]);
    expect(clipboard.writeText).not.toHaveBeenCalled();
  });

  it("answers failed when no clipboard exists", async () => {
    await expect(
      copyTextWhenReady(Promise.resolve("a"), null, createItem),
    ).resolves.toBe("failed");
  });
});

describe("COPIED_FEEDBACK_MS", () => {
  it("keeps the confirmation for about two seconds", () => {
    expect(COPIED_FEEDBACK_MS).toBe(2000);
  });
});
