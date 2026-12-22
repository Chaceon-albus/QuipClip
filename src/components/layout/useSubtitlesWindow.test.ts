import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { testSource } from "@/components/speech/speechTestSupport";
import { sequencePlayback } from "@/features/sequence";
import { timelineStore } from "@/features/timeline";
import { trackSystemFileDialog } from "@/lib/systemFileDialog";
import { nativeContextMenuState } from "./nativeContextMenuState";
import { runSubtitlesWindowShortcut } from "./useSubtitlesWindow";

const clipCount = () => timelineStore.getState().clips.length;

// The actions of the subtitle window on the production stores (ADR 091). `shortcutAction.test.ts`
// covers the plan of each action.
describe("runSubtitlesWindowShortcut", () => {
  beforeEach(() => {
    const loaded = timelineStore
      .getState()
      .loadSequence([{ id: "a1", sourceId: "A" }], [testSource("A")], []);
    expect(loaded.ok).toBe(true);
    // Undo is available on an empty timeline, also with no video in the preview (ADR 072).
    timelineStore.getState().removeClip(0);
    expect(clipCount()).toBe(0);
  });

  afterEach(() => {
    vi.restoreAllMocks();
    timelineStore.getState().reset();
  });

  it("runs the action on the stores of the page", () => {
    runSubtitlesWindowShortcut({ action: "undo", repeat: false });
    expect(clipCount()).toBe(1);
  });

  it("takes the playback from a program play first", () => {
    const end = vi.spyOn(sequencePlayback, "endProgramPlay").mockReturnValue(true);
    runSubtitlesWindowShortcut({ action: "undo", repeat: false });
    expect(end).not.toHaveBeenCalled();
    runSubtitlesWindowShortcut({ action: "togglePlayback", repeat: false });
    expect(end).toHaveBeenCalledOnce();
  });

  it("does nothing while a menu of the page is open", () => {
    const end = vi.spyOn(sequencePlayback, "endProgramPlay");
    const menu = nativeContextMenuState.open();
    runSubtitlesWindowShortcut({ action: "undo", repeat: false });
    runSubtitlesWindowShortcut({ action: "togglePlayback", repeat: false });
    menu.close();
    expect(clipCount()).toBe(0);
    expect(end).not.toHaveBeenCalled();
  });

  it("does nothing while a file dialog of the system is open", async () => {
    await trackSystemFileDialog(() => {
      runSubtitlesWindowShortcut({ action: "undo", repeat: false });
      return Promise.resolve();
    });
    expect(clipCount()).toBe(0);
  });
});
