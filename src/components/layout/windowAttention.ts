/**
 * The request for the attention of the user at the end of a task that ran behind another window: an
 * export (ADR 025) or a speech recognition (ADR 110).
 *
 * `requestUserAttention(Informational)` bounces the Dock icon once on macOS. On Windows it
 * flashes the task bar button until the window gets the focus.
 *
 * The capability file grants `core:window:allow-request-user-attention`. The focus query needs
 * no permission of its own: `core:default` holds `core:window:default`, which allows
 * `is_focused`.
 */

import { getCurrentWindow, UserAttentionType } from "@tauri-apps/api/window";

export interface WindowAttentionOptions {
  /** Defaults to `() => getCurrentWindow().isFocused()`. */
  isFocused?: () => Promise<boolean>;
  /**
   * Defaults to
   * `() => getCurrentWindow().requestUserAttention(UserAttentionType.Informational)`.
   */
  requestAttention?: () => Promise<void>;
}

/** Calls `call` and turns a synchronous throw into a rejected promise. */
function attempt<T>(call: () => Promise<T>): Promise<T> {
  try {
    return call();
  } catch (error) {
    return Promise.reject(error instanceof Error ? error : new Error(String(error)));
  }
}

/**
 * Reads the focus of the window, and asks for attention when `decide` returns true for it. The focus
 * query settles later, so `decide` must also test that the result still counts.
 *
 * The request is only a hint. A rejected or thrown call is ignored, and a failed focus query
 * sends no request.
 */
export function askForAttention(
  options: WindowAttentionOptions,
  decide: (focused: boolean) => boolean,
): void {
  const isFocused = options.isFocused ?? (() => getCurrentWindow().isFocused());
  const requestAttention =
    options.requestAttention ??
    (() => getCurrentWindow().requestUserAttention(UserAttentionType.Informational));
  attempt(isFocused).then(
    (focused) => {
      if (decide(focused)) {
        attempt(requestAttention).catch(() => {});
      }
    },
    () => {},
  );
}
