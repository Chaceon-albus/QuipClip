import { useEffect, useRef, useState, type ReactNode } from "react";
import { AlertDialog as AlertDialogPrimitive } from "radix-ui";

import { Button } from "@/components/ui/button";
import { DialogFooter, DialogHeader } from "@/components/ui/dialog";
import { DialogActions } from "./DialogActions";
import {
  DESTRUCTIVE_CONFIRM_CLASS,
  createConfirmFocusReturn,
} from "./confirmDialogModel";
import {
  ENCLOSING_DIALOG_SELECTOR,
  toDeferredFocusCandidate,
  toFocusCandidate,
} from "./focusCandidate";

export interface ConfirmDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: ReactNode;
  /** Rendered in a `div`, so it can hold several paragraphs. */
  description: ReactNode;
  confirmLabel: ReactNode;
  cancelLabel: ReactNode;
  /** Draws the confirm button as a solid destructive button. Default false. */
  destructive?: boolean;
  /** Disables the confirm button, for example while a write that it would race is running. */
  confirmDisabled?: boolean;
  /** Runs on the confirm button, before the dialog closes. */
  onConfirm: () => void;
  /**
   * A second way forward, such as Choose File… beside Download. The button closes the dialog,
   * and the focus then returns as after a cancel. `DialogActions` places it as an alternative.
   */
  alternative?: { label: ReactNode; disabled?: boolean; onSelect: () => void };
  /**
   * A button that throws away work, such as "Don't Save" beside Save (ADR 072). The button
   * closes the dialog, as the confirm button does, and the focus then returns as after a cancel.
   * `DialogActions` places it as a discard (ADR 031). Cancel keeps the default focus.
   */
  discard?: { label: ReactNode; onSelect: () => void };
  /**
   * Names the question that the dialog asks. When the value changes while the dialog is open,
   * Cancel takes the focus again, as at the open: a new question in the same dialog, such as a
   * quit prompt that shows again with a new list, never keeps the focus on the button that
   * answered the last one. Absent means one question per open.
   */
  questionKey?: unknown;
  /**
   * Names the element that takes the focus when the dialog closes after a confirm, in place of
   * the element that opened it, such as the list row that takes the selection after a delete.
   * The dialog calls it when it closes, not when it opens. When it is absent or returns an
   * element that cannot take the focus, the rules of a cancel apply.
   */
  confirmFocus?: () => HTMLElement | null;
  /**
   * Names the element that takes the focus when the dialog closes and the element that opened
   * it cannot, or when nothing held the focus when it opened. The dialog calls it when it
   * closes. When it is absent or returns an element that cannot take the focus, the enclosing
   * dialog takes the focus.
   */
  fallbackFocus?: () => HTMLElement | null;
}

/**
 * A modal confirmation built on the Radix alert dialog, drawn like `DialogContent`.
 *
 * Radix gives the Cancel button the focus when the dialog opens, so Enter never confirms a
 * destructive action by accident. Escape closes only this dialog when it opens on top of
 * another one, because Radix dismisses only the highest layer. The footer follows the order of
 * the platform (`DialogActions`): the confirm button is rightmost on macOS, with Cancel at its
 * left, and first on Windows, with Cancel at its right. A discard button stands apart at the far
 * left on macOS, and directly after the confirm button on Windows.
 *
 * The dialog has no trigger, so it owns the focus return. See `createConfirmFocusReturn`.
 */
export function ConfirmDialog({
  open,
  onOpenChange,
  title,
  description,
  confirmLabel,
  cancelLabel,
  destructive = false,
  confirmDisabled = false,
  onConfirm,
  alternative,
  discard,
  questionKey,
  confirmFocus,
  fallbackFocus,
}: ConfirmDialogProps) {
  const [focusReturn] = useState(createConfirmFocusReturn);
  const cancelRef = useRef<HTMLButtonElement>(null);
  const lastQuestionRef = useRef(questionKey);

  useEffect(() => {
    if (lastQuestionRef.current === questionKey) {
      return;
    }
    lastQuestionRef.current = questionKey;
    // At an open, Radix has moved the focus to Cancel already, and this call keeps it there.
    if (open) {
      cancelRef.current?.focus();
    }
  }, [open, questionKey]);

  return (
    <AlertDialogPrimitive.Root open={open} onOpenChange={onOpenChange}>
      <AlertDialogPrimitive.Portal>
        {/* The overlay and content classes repeat `DialogOverlay` and `DialogContent` in
            `components/ui/dialog.tsx`, so the two kinds of dialog look the same. The overlay
            starts below the title bar that the page draws, and the dialog centres in the area
            under it (`--title-bar-height`), so the user can still move the main window. A
            press in the title bar does not close this dialog: the Radix alert dialog ignores
            every press outside it. */}
        <AlertDialogPrimitive.Overlay className="fixed inset-x-0 top-(--title-bar-height) bottom-0 isolate z-50 bg-black/10 duration-100 data-open:animate-in data-open:fade-in-0 data-closed:animate-out data-closed:fade-out-0" />
        <AlertDialogPrimitive.Content
          className="fixed top-[calc(50%+var(--title-bar-height)/2)] left-1/2 z-50 grid w-full max-w-[calc(100%-2rem)] -translate-x-1/2 -translate-y-1/2 gap-4 rounded-xl bg-popover p-4 text-sm text-popover-foreground ring-1 ring-foreground/10 duration-100 outline-none sm:max-w-sm data-open:animate-in data-open:fade-in-0 data-open:zoom-in-95 data-closed:animate-out data-closed:fade-out-0 data-closed:zoom-out-95"
          onOpenAutoFocus={() => {
            // Radix dispatches this before it moves the focus to Cancel, so the active
            // element is still the element that opened the dialog.
            const opener = document.activeElement;
            focusReturn.noteOpened(
              toFocusCandidate(opener),
              fallbackFocus === undefined
                ? null
                : toDeferredFocusCandidate(fallbackFocus),
              toFocusCandidate(opener?.closest(ENCLOSING_DIALOG_SELECTOR) ?? null),
            );
          }}
          onCloseAutoFocus={(event) => {
            // Radix would focus its trigger, and this dialog has none.
            event.preventDefault();
            focusReturn.takeCloseTarget()?.focus();
          }}
        >
          <DialogHeader>
            <AlertDialogPrimitive.Title className="font-heading text-base leading-none font-medium">
              {title}
            </AlertDialogPrimitive.Title>
            <AlertDialogPrimitive.Description asChild>
              <div className="text-sm text-muted-foreground">{description}</div>
            </AlertDialogPrimitive.Description>
          </DialogHeader>
          <DialogFooter>
            <DialogActions
              cancel={
                <AlertDialogPrimitive.Cancel asChild>
                  <Button ref={cancelRef} variant="outline">
                    {cancelLabel}
                  </Button>
                </AlertDialogPrimitive.Cancel>
              }
              primary={
                <AlertDialogPrimitive.Action asChild>
                  <Button
                    className={destructive ? DESTRUCTIVE_CONFIRM_CLASS : undefined}
                    disabled={confirmDisabled}
                    onClick={() => {
                      focusReturn.noteConfirmed(
                        confirmFocus === undefined
                          ? null
                          : toDeferredFocusCandidate(confirmFocus),
                      );
                      onConfirm();
                    }}
                  >
                    {confirmLabel}
                  </Button>
                </AlertDialogPrimitive.Action>
              }
              extras={[
                ...(discard === undefined
                  ? []
                  : [
                      {
                        key: "discard",
                        role: "discard" as const,
                        node: (
                          // An action of Radix, so the dialog closes after the click. The
                          // focus then returns as after a cancel. The red tint of the
                          // destructive variant warns that the button throws work away, and
                          // it stays weaker than the solid primary button (ADR 031).
                          <AlertDialogPrimitive.Action asChild>
                            <Button variant="destructive" onClick={discard.onSelect}>
                              {discard.label}
                            </Button>
                          </AlertDialogPrimitive.Action>
                        ),
                      },
                    ]),
                ...(alternative === undefined
                  ? []
                  : [
                      {
                        key: "alternative",
                        role: "alternative" as const,
                        node: (
                          <AlertDialogPrimitive.Action asChild>
                            <Button
                              variant="outline"
                              disabled={alternative.disabled}
                              onClick={alternative.onSelect}
                            >
                              {alternative.label}
                            </Button>
                          </AlertDialogPrimitive.Action>
                        ),
                      },
                    ]),
              ]}
            />
          </DialogFooter>
        </AlertDialogPrimitive.Content>
      </AlertDialogPrimitive.Portal>
    </AlertDialogPrimitive.Root>
  );
}
