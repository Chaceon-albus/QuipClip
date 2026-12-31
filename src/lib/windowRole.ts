/**
 * Which view this page renders.
 *
 * The main window, the Settings window, the subtitle window (ADR 091) and the AI window load the
 * same page from the same entry chunk (ADR 032). `main.tsx` reads the role once, before the first
 * render, and renders the view of that role.
 */

import {
  AI_WINDOW_LABEL,
  SETTINGS_WINDOW_LABEL,
  SUBTITLES_WINDOW_LABEL,
  getCurrentWindowLabel,
} from "./windowLabel";

/** The view of one window. */
export type WindowRole = "main" | "settings" | "subtitles" | "ai";

/**
 * The role of a window label. Only the label of the Settings window gives the Settings view, only
 * the label of the subtitle window gives the list of subtitles, and only the label of the AI window
 * gives the connection for AI tools. Every other label, and no label at all, gives the editor: a
 * page outside the Tauri shell, a development server in a browser, and a later window with a label
 * of its own all open the view that existed first.
 */
export function resolveWindowRole(label: string | null): WindowRole {
  switch (label) {
    case SETTINGS_WINDOW_LABEL:
      return "settings";
    case SUBTITLES_WINDOW_LABEL:
      return "subtitles";
    case AI_WINDOW_LABEL:
      return "ai";
    default:
      return "main";
  }
}

/** The role of the window that runs this page. */
export function getCurrentWindowRole(): WindowRole {
  return resolveWindowRole(getCurrentWindowLabel());
}

/**
 * The attribute on <html> that names the role of the window. A CSS rule that differs by window
 * reads it, such as the height of the title bar that the page draws (`globals.css`).
 */
export const WINDOW_ROLE_ATTRIBUTE = "data-window-role";

/** The part of the document root that the role attribute writes. */
export interface WindowRoleRoot {
  setAttribute(name: string, value: string): void;
}

/**
 * Writes the role of the window on the document root. `main.tsx` calls it before the first
 * render, so no dialog draws with the layout of another window.
 *
 * @param role The role of the window.
 * @param root The document root. Undefined uses `document.documentElement`; null does nothing.
 */
export function applyWindowRoleAttribute(
  role: WindowRole,
  root?: WindowRoleRoot | null,
): void {
  const target =
    root !== undefined
      ? root
      : typeof document !== "undefined"
        ? document.documentElement
        : null;
  target?.setAttribute(WINDOW_ROLE_ATTRIBUTE, role);
}
