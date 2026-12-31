/**
 * Copies text to the system clipboard through the web clipboard API.
 *
 * The web view can refuse the write: the API can be absent, or the call can reject when the
 * document does not have the focus or the permission. The caller then needs a second way to
 * give the user the text, so the result is an outcome and never a thrown error.
 */

/** How long a "Copied" confirmation stays on a copy button, in milliseconds. */
export const COPIED_FEEDBACK_MS = 2000;

/** The result of `copyText`. */
export type CopyOutcome = "copied" | "failed";

/** The part of the `Clipboard` interface that `copyText` uses, so a test can pass a fake. */
export interface ClipboardWriter {
  writeText: (text: string) => Promise<void>;
}

/** The part of the `Clipboard` interface that `copyTextWhenReady` uses. */
export interface ClipboardItemWriter extends ClipboardWriter {
  write?: (items: ClipboardItem[]) => Promise<void>;
}

/** Makes a clipboard item whose content is not ready yet. */
export type CreateClipboardItem = (
  content: Record<string, Promise<Blob>>,
) => ClipboardItem;

/**
 * Returns the clipboard of the web view, or null when it has none. `navigator.clipboard` is
 * absent outside a secure context, although its type says that it is always present.
 */
function defaultClipboard(): ClipboardItemWriter | null {
  if (typeof navigator === "undefined") {
    return null;
  }
  return (navigator as { clipboard?: ClipboardItemWriter }).clipboard ?? null;
}

/** Returns the constructor of the clipboard items of the web view, or null when it has none. */
function defaultCreateItem(): CreateClipboardItem | null {
  return typeof ClipboardItem === "undefined"
    ? null
    : (content) => new ClipboardItem(content);
}

/**
 * Writes `text` to the clipboard. Answers `"copied"` when the write succeeded, and
 * `"failed"` when no clipboard exists or the write threw or rejected.
 *
 * `clipboard` defaults to the clipboard of the web view. Null means that no clipboard
 * exists.
 */
export async function copyText(
  text: string,
  clipboard: ClipboardWriter | null = defaultClipboard(),
): Promise<CopyOutcome> {
  if (clipboard === null || typeof clipboard.writeText !== "function") {
    return "failed";
  }
  try {
    await clipboard.writeText(text);
    return "copied";
  } catch {
    return "failed";
  }
}

/**
 * Copies a text that a command still reads, such as a secret that the page does not keep.
 *
 * Call it in the click handler, before any `await`. WebKit accepts a write only during the click, and
 * a wait for the text would end that time. So the write starts at once with an item that holds the
 * promise of the text. A web view without such items gets the text when it is ready (`copyText`).
 *
 * The web view can refuse the item long after the click, when the clipboard already has a newer copy or
 * the text is no longer valid. `isCurrent` runs just before the text is written that second way, and
 * false stops the write. It does not delay the first write.
 *
 * Answers `"failed"` when `text` rejects or `isCurrent` gives false, and nothing is then written.
 */
export async function copyTextWhenReady(
  text: Promise<string>,
  clipboard: ClipboardItemWriter | null = defaultClipboard(),
  createItem: CreateClipboardItem | null = defaultCreateItem(),
  isCurrent: () => boolean = () => true,
): Promise<CopyOutcome> {
  if (typeof clipboard?.write === "function" && createItem !== null) {
    const content = text.then((value) => new Blob([value], { type: "text/plain" }));
    // The web view can refuse the item before it waits for the content.
    content.catch(() => {});
    try {
      await clipboard.write([createItem({ "text/plain": content })]);
      return "copied";
    } catch {
      // The second way below still can work.
    }
  }
  try {
    const value = await text;
    // No `await` can come between the check and the write.
    return isCurrent() ? await copyText(value, clipboard) : "failed";
  } catch {
    return "failed";
  }
}
