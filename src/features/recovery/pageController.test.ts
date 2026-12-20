import { describe, expect, it, vi } from "vitest";
import { flush } from "@/features/project/projectTestSupport";
import { createAutosaveController } from "./autosaveController";
import { startPageAutosave } from "./pageController";

describe("startPageAutosave", () => {
  it("starts one session when the shell starts two times, as in StrictMode, and sends nothing else", async () => {
    const startRecovery = vi.fn(() => Promise.resolve({ token: "3" }));
    const listAutosaves = vi.fn();
    const matchSourceAutosaves = vi.fn();
    const controller = createAutosaveController({
      clients: { startRecovery, listAutosaves, matchSourceAutosaves },
    });

    startPageAutosave(controller);
    startPageAutosave(controller);
    await flush();

    expect(startRecovery).toHaveBeenCalledTimes(1);
    // No prompt at the start (ADR 089): the start lists nothing and matches nothing.
    expect(listAutosaves).not.toHaveBeenCalled();
    expect(matchSourceAutosaves).not.toHaveBeenCalled();
    expect(controller.token()).toBe("3");
    controller.close();
  });
});
