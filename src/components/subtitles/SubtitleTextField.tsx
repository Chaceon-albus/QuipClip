import { useEffect, useLayoutEffect, useRef, type RefObject } from "react";
import { useStore } from "zustand";
import { LINE_HEIGHT, ROW_PADDING_Y } from "./subtitleItemLayout";
import type {
  SubtitleField,
  SubtitlesWindowController,
} from "./subtitlesWindowController";

/**
 * The line of the character at `offset`, counted from 0. `text` holds the text of the field and one more
 * character, so each place of the cursor has a character after it.
 *
 * A web view can give no box for a line feed. The character before it is on the same line then, unless
 * it is a line feed too. The line then follows the line of that one.
 */
function lineOfOffset(text: HTMLElement, offset: number): number {
  const node = text.firstChild;
  if (node === null) {
    return 0;
  }
  const { top } = text.getBoundingClientRect();
  const value = node.textContent ?? "";
  const range = document.createRange();
  const boxOf = (index: number): DOMRect | undefined => {
    range.setStart(node, index);
    range.setEnd(node, index + 1);
    const boxes = Array.from(range.getClientRects());
    return boxes.find(({ height }) => height > 0);
  };
  let feeds = 0;
  for (let index = offset; index >= 0; index -= 1) {
    const box = boxOf(index);
    if (box !== undefined) {
      return Math.floor((box.top + box.height / 2 - top) / LINE_HEIGHT) + feeds;
    }
    if (index > 0 && value[index - 1] === "\n") {
      feeds += 1;
    }
  }
  return feeds;
}

/** Scrolls the list to show the line of the cursor. */
function revealCursor(
  controller: SubtitlesWindowController,
  element: HTMLTextAreaElement | null,
  copy: HTMLElement | null,
): void {
  if (element === null || copy === null) {
    return;
  }
  // The room above the text is a half of the padding, so the place is that of the line in the row.
  const start = lineOfOffset(copy, element.selectionEnd) * LINE_HEIGHT;
  controller.showInField(start, start + LINE_HEIGHT + ROW_PADDING_Y);
}

/**
 * The field with the text of a subtitle, in the place of that text (ADR 095, "The field"). The
 * controller holds the text and decides when it saves. `subtitlesWindowKeys.ts` has its keys.
 *
 * The field lies over a hidden copy of its text. The copy has the classes of the text of a row, so the
 * row has the height of the text at each time, also of a text that the user types, and the text does not
 * move when the field opens. The frame of the field is out of the copy, in the room around the text.
 *
 * The field takes the focus when it opens, and when a save failed. It does not take the focus from an
 * open menu: it waits for the close of the menu. The question of an import cannot be open with a field.
 *
 * It saves when the focus goes to another part of the window. When the window loses the focus, the web
 * view also reports a `blur`, but the field stays the active element of the document. So the field stays
 * open then.
 */
export function SubtitleTextField({
  controller,
  field,
  label,
  listRef,
  fieldRef,
}: {
  controller: SubtitlesWindowController;
  field: SubtitleField;
  /** The accessible name. */
  label: string;
  listRef: RefObject<HTMLDivElement | null>;
  fieldRef: RefObject<HTMLTextAreaElement | null>;
}) {
  const { store } = controller;
  const { draft, isSaving } = field;
  const hasMenu = useStore(
    store,
    (state) => state.menu !== null || state.barMenu !== null,
  );
  const copyRef = useRef<HTMLSpanElement>(null);

  // The cursor starts at the end. When the field goes away, the list takes the focus, unless another
  // element has it. After a click on a part of the window that takes no focus, the body has it. A field
  // that is open and does not save goes away only for the double effects of React in development.
  useLayoutEffect(() => {
    const element = fieldRef.current;
    const list = listRef.current;
    element?.setSelectionRange(element.value.length, element.value.length);
    return () => {
      const { field: now } = store.getState();
      const { activeElement, body } = document;
      const hasNoOther = activeElement === element || activeElement === body;
      if (hasNoOther && now?.isSaving !== false) {
        list?.focus({ preventScroll: true });
      }
    };
  }, [fieldRef, listRef, store]);

  // Not a layout effect: an open menu keeps the focus in it until its own effect ran.
  const takesFocus = !hasMenu && !isSaving;
  useEffect(() => {
    if (takesFocus) {
      fieldRef.current?.focus({ preventScroll: true });
    }
  }, [takesFocus, fieldRef]);

  // The line of the cursor stays in view while the text grows, and after a save that failed.
  useLayoutEffect(() => {
    revealCursor(controller, fieldRef.current, copyRef.current);
  }, [draft, isSaving, controller, fieldRef]);

  // It also stays in view when the list gets lower, because the window or a notice changed its size.
  useEffect(() => {
    const list = listRef.current;
    if (list === null) {
      return undefined;
    }
    const observer = new ResizeObserver(() => {
      controller.viewport.resized();
      revealCursor(controller, fieldRef.current, copyRef.current);
    });
    observer.observe(list);
    return () => {
      observer.disconnect();
    };
  }, [controller, fieldRef, listRef]);

  return (
    <span className="relative min-w-0 flex-1">
      <span
        ref={copyRef}
        aria-hidden="true"
        className="invisible block wrap-anywhere whitespace-pre-wrap"
      >
        {/* The last character gives an empty last line its height. It has no width. */}
        {`${draft}\u200b`}
      </span>
      <textarea
        ref={fieldRef}
        aria-label={label}
        value={draft}
        readOnly={isSaving}
        onChange={(event) => {
          controller.typeInField(event.currentTarget.value);
        }}
        onBlur={(event) => {
          if (document.activeElement !== event.currentTarget) {
            controller.saveField();
          }
        }}
        className="absolute -top-1 -left-1.5 h-[calc(100%+0.5rem)] w-[calc(100%+0.75rem)] resize-none overflow-hidden rounded-sm bg-background px-1.5 py-1 wrap-anywhere whitespace-pre-wrap text-foreground ring-1 ring-ring outline-none"
      />
    </span>
  );
}
