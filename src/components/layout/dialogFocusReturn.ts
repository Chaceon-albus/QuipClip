/**
 * The fallback targets of the focus when a dialog of the application shell closes and has no
 * Radix trigger: the dialog of a save that failed and the project dialog (ADR 072). Each dialog
 * notes them at its open (`createConfirmFocusReturn`): the element that held the focus when it
 * can take the focus, else the dialog that held it while that dialog is still open, else the File
 * menu trigger of the title bar while no other dialog of the page is open. A dialog that the menu
 * of a clip opens notes the trigger of that menu before the File menu trigger (ADR 091).
 */

import { ENCLOSING_DIALOG_SELECTOR } from "@/components/common/focusCandidate";
import { OPEN_DIALOG_SELECTOR } from "@/components/common/focusTarget";
import { TITLE_BAR_FILE_MENU_SELECTOR } from "@/lib/titleBar";

/**
 * The File menu trigger of the title bar, a stable element, while no other dialog of the page is
 * open. An action from an item of that menu opens the dialog after the item is gone, so the focus
 * goes there in place of the document body. It never goes behind a dialog that is still open.
 */
export const fileMenuTrigger = (): HTMLElement | null =>
  document.querySelector(OPEN_DIALOG_SELECTOR) === null
    ? document.querySelector<HTMLElement>(TITLE_BAR_FILE_MENU_SELECTOR)
    : null;

/**
 * The trigger of the menu that held `opener` at the open, or null. An item of a menu opens a
 * dialog, and Radix removes the item with its menu, so the focus goes to the trigger in place of
 * the item. Radix names the trigger in the `aria-labelledby` of the content of the menu. The
 * trigger does not count while another dialog of the page is open.
 */
export function menuTriggerOf(opener: Element | null): () => HTMLElement | null {
  const id = opener?.closest('[role="menu"]')?.getAttribute("aria-labelledby") ?? null;
  const trigger = id === null ? null : document.getElementById(id);
  return () => (document.querySelector(OPEN_DIALOG_SELECTOR) === null ? trigger : null);
}

/**
 * The trigger of the menu of the clip `clipId`, while no other dialog of the page is open, or
 * null. The Save Subtitles dialog that the end of a recognition opened gives the focus back to it:
 * the recognition started from that menu (ADR 091). `ClipLabels` gives each trigger the attribute.
 */
export const clipMenuTrigger = (clipId: string): HTMLElement | null =>
  document.querySelector(OPEN_DIALOG_SELECTOR) === null
    ? document.querySelector<HTMLElement>(`[data-clip-menu="${CSS.escape(clipId)}"]`)
    : null;

/**
 * The dialog that held `opener` at the open, while that dialog is still open, or null. Radix
 * keeps a closing dialog in the document during its exit animation, and that one does not count.
 */
export function openEnclosingDialog(opener: Element | null): () => HTMLElement | null {
  const enclosing = opener?.closest<HTMLElement>(ENCLOSING_DIALOG_SELECTOR) ?? null;
  return () =>
    enclosing !== null &&
    enclosing.isConnected &&
    enclosing.matches(OPEN_DIALOG_SELECTOR)
      ? enclosing
      : null;
}
