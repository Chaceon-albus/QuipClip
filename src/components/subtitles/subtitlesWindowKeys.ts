/**
 * What a key press does in the subtitle window (ADR 091, "The keys of the main window").
 *
 * - Up, Down, Home, End and Enter with no modifier belong to the list. The key table gives four of
 *   them another action in the main window, so the list comes first.
 * - Each other key press goes to the key table (ADR 026). The page sends the actions that ADR 091
 *   names to the main window, with the repeat rule of the table.
 * - The page leaves each other key press alone. So `Cmd+O` and `Cmd+W` reach the menu of macOS, also
 *   when the table has a binding for them. Windows has no such menu, so `Ctrl+O` and `Ctrl+W`
 *   run no action of QuipClip in this window.
 *
 * While the menu of a subtitle is open, the page takes no key, and the menu gets each one. While
 * the button Show Current Subtitle has the focus, Enter and Space belong to the button.
 *
 * The module is pure.
 */

import {
  findShortcutBinding,
  type ShortcutKeyPress,
  type ShortcutPlatform,
} from "@/components/layout/shortcutBindings";
import {
  SUBTITLES_SHORTCUT_ACTIONS,
  type SubtitlesShortcut,
  type SubtitlesShortcutAction,
} from "@/features/speech/subtitlesWindow";
import type { SubtitleSelectionMove } from "./subtitleListModel";

/** The part of a key press that the rules read. `KeyboardEvent` satisfies it. */
export interface SubtitlesKeyEvent extends ShortcutKeyPress {
  readonly repeat: boolean;
  readonly isComposing: boolean;
  /** 229 marks a key that an input method took, also when `isComposing` is still false. */
  readonly keyCode: number;
  readonly defaultPrevented: boolean;
}

/** What has the focus of the keys: the list, the open menu of a subtitle, or the button. */
export type SubtitlesKeyTarget = "list" | "menu" | "button";

/** What the page does with a key press. */
export type SubtitlesKeyDecision =
  /** The page leaves the key press to the web view, the menu of macOS or what has the focus. */
  | { readonly kind: "ignore" }
  /** The page takes the key press and does nothing: a held key that acts one time. */
  | { readonly kind: "consume" }
  | { readonly kind: "move"; readonly move: SubtitleSelectionMove }
  /** Go to the selected subtitle. */
  | { readonly kind: "jump" }
  /** Send the action to the main window. */
  | { readonly kind: "send"; readonly shortcut: SubtitlesShortcut };

const IGNORE: SubtitlesKeyDecision = { kind: "ignore" };
const CONSUME: SubtitlesKeyDecision = { kind: "consume" };

const MOVES: ReadonlyMap<string, SubtitleSelectionMove> = new Map([
  ["ArrowUp", "previous"],
  ["ArrowDown", "next"],
  ["Home", "first"],
  ["End", "last"],
]);

/** The keys that scroll a web page up or down, some of them only with a modifier. */
const SCROLL_KEYS: ReadonlySet<string> = new Set([
  "PageUp",
  "PageDown",
  "ArrowUp",
  "ArrowDown",
  "Home",
  "End",
  " ",
]);

const SENT_ACTIONS: ReadonlySet<string> = new Set(SUBTITLES_SHORTCUT_ACTIONS);

function isSentAction(action: string): action is SubtitlesShortcutAction {
  return SENT_ACTIONS.has(action);
}

/** True for a key that makes the web view scroll the list when the page leaves it alone. */
export function isScrollKey(key: string): boolean {
  return SCROLL_KEYS.has(key);
}

/** Decides what the page does with a key press. */
export function decideSubtitlesKey(
  event: SubtitlesKeyEvent,
  platform: ShortcutPlatform,
  target: SubtitlesKeyTarget,
): SubtitlesKeyDecision {
  if (
    target === "menu" ||
    (target === "button" && (event.key === "Enter" || event.key === " ")) ||
    event.defaultPrevented ||
    event.isComposing ||
    event.keyCode === 229
  ) {
    return IGNORE;
  }
  if (!event.ctrlKey && !event.metaKey && !event.altKey && !event.shiftKey) {
    const move = MOVES.get(event.key);
    if (move !== undefined) {
      return { kind: "move", move };
    }
    if (event.key === "Enter") {
      return event.repeat ? CONSUME : { kind: "jump" };
    }
  }
  const binding = findShortcutBinding(event, platform);
  if (binding === null || !isSentAction(binding.action)) {
    return IGNORE;
  }
  return event.repeat && binding.repeat === "taken"
    ? CONSUME
    : { kind: "send", shortcut: { action: binding.action, repeat: event.repeat } };
}
