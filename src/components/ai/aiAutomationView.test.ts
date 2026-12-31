import { describe, expect, it } from "vitest";
import { INITIAL_AUTOMATION_VIEW, settleAutomationView } from "./aiAutomationView";

describe("the section for files and automation", () => {
  it("starts closed, and stays as the user set it", () => {
    expect(INITIAL_AUTOMATION_VIEW.isOpen).toBe(false);
    for (const isOpen of [false, true]) {
      const shown = { isOpen, blockedStarts: 1 };
      expect(settleAutomationView(shown, 1)).toBe(shown);
      // The end of the problem moves nothing below the pointer.
      expect(settleAutomationView(shown, 0)).toEqual({ isOpen, blockedStarts: 0 });
    }
  });

  it("opens at each blocked start, also after the user closed it", () => {
    const first = settleAutomationView(INITIAL_AUTOMATION_VIEW, 1);
    expect(first).toEqual({ isOpen: true, blockedStarts: 1 });
    const closed = { ...first, isOpen: false };
    expect(settleAutomationView(closed, 2)).toEqual({ isOpen: true, blockedStarts: 2 });
  });
});
