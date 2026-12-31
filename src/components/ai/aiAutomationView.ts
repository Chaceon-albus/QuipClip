/** When the section for files and automation is open, apart from its texts. */

export interface AutomationView {
  readonly isOpen: boolean;
  /** The number of blocked starts at the last render (`AiWindowState`). */
  readonly blockedStarts: number;
}

export const INITIAL_AUTOMATION_VIEW: AutomationView = {
  isOpen: false,
  blockedStarts: 0,
};

/**
 * Opens the section at each start that a folder stopped, because the button for the folder is in it.
 * Nothing else opens or closes the section for the user.
 */
export function settleAutomationView(
  shown: AutomationView,
  blockedStarts: number,
): AutomationView {
  if (shown.blockedStarts === blockedStarts) {
    return shown;
  }
  return { isOpen: shown.isOpen || blockedStarts > shown.blockedStarts, blockedStarts };
}
