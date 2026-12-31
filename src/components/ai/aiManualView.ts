/** What the section for the manual setup shows, apart from its texts. */

/** The bridge that the AI tool starts (ADR 117), or the server itself (ADR 115). */
export type ManualMethod = "stdio" | "http";

export interface ManualView {
  readonly isOpen: boolean;
  readonly method: ManualMethod;
  /** Whether direct HTTP was the only way to connect at the last render. */
  readonly isHttpPreferred: boolean;
}

export const INITIAL_MANUAL_VIEW: ManualView = {
  isOpen: false,
  method: "stdio",
  isHttpPreferred: false,
};

/**
 * Opens direct HTTP when it becomes the only way to connect. Nothing else changes the view for the
 * user: they can close the section or select the other method at once, and the section stays as it is
 * when pairing works again. Regenerate stops the pairing for a moment, and its button is in the section.
 */
export function settleManualView(
  shown: ManualView,
  isHttpPreferred: boolean,
): ManualView {
  if (shown.isHttpPreferred === isHttpPreferred) {
    return shown;
  }
  return isHttpPreferred
    ? { isOpen: true, method: "http", isHttpPreferred }
    : { ...shown, isHttpPreferred };
}
