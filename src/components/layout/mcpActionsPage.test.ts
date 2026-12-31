import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  testImported,
  testSegment,
  testSource,
} from "@/components/speech/speechTestSupport";
import { segmentTrimSession } from "@/components/timeline/segmentTrimSession";
import { mediaStore } from "@/features/media/store";
import { sequencePlayback } from "@/features/sequence/playback";
import { timelineStore } from "@/features/timeline/store";
import { trackSystemFileDialog } from "@/lib/systemFileDialog";
import { isMcpActionBlocked, runMcpAction } from "./mcpActionsPage";
import { nativeContextMenuState } from "./nativeContextMenuState";
import { pointerSeekHold } from "./pointerSeekHold";
import { quitGuard } from "./quitGuardController";

const OWNER = "a".repeat(32);
const BUSY = { ok: false, error: "busy" };
const select = () => runMcpAction({ tool: "select_segment", segmentId: "x" }, OWNER);

// The actions on the production stores. `mcpActions.test.ts` covers the rules of each action.
describe("runMcpAction", () => {
  beforeEach(() => {
    const loaded = timelineStore.getState().loadSequence(
      [
        { id: "a1", sourceId: "A" },
        { id: "b1", sourceId: "B" },
      ],
      [testSource("A"), testSource("B")],
      [testSegment("x", "a1", "1000", "a1", "2000")],
    );
    expect(loaded.ok).toBe(true);
    mediaStore.setState({
      status: "ready",
      sources: { A: testImported("/a.mp4", 10, 1), B: testImported("/b.mp4", 20, 2) },
    });
  });

  afterEach(() => {
    vi.restoreAllMocks();
    sequencePlayback.dropNavigation();
    timelineStore.getState().reset();
    mediaStore.setState({ status: "idle", sources: {} });
  });

  it("acts on the stores of the page", () => {
    expect(select()).toEqual({ ok: true, segmentId: "x" });
    expect(timelineStore.getState().currentSegmentId).toBe("x");

    expect(
      runMcpAction(
        {
          tool: "control_playback",
          control: { action: "seek", clipId: "b1", atMs: 500 },
        },
        OWNER,
      ),
    ).toEqual({ ok: true });
    // The seek attaches the clip first, and waits for its element.
    expect(timelineStore.getState().attachedClipId).toBe("b1");
    expect(sequencePlayback.isSwitching()).toBe(true);
  });

  it("does nothing while the user or another task holds the editor", async () => {
    const menu = nativeContextMenuState.open();
    expect(select()).toEqual(BUSY);
    menu.close();

    await trackSystemFileDialog(() => {
      expect(select()).toEqual(BUSY);
      return Promise.resolve();
    });

    const canOpen = vi.spyOn(quitGuard, "canOpen").mockReturnValue(false);
    expect(select()).toEqual(BUSY);
    canOpen.mockRestore();

    segmentTrimSession.armPress({ segmentId: "x", edge: "in" });
    expect(select()).toEqual(BUSY);
    segmentTrimSession.armPress(null);

    // A released trim that waits for its frame.
    const view = vi
      .spyOn(segmentTrimSession, "getView")
      .mockReturnValue({ phase: "committing" } as never);
    expect(select()).toEqual(BUSY);
    view.mockRestore();

    pointerSeekHold.hold("test");
    expect(select()).toEqual(BUSY);
    pointerSeekHold.release("test");

    mediaStore.setState({ status: "loading" });
    expect(select()).toEqual(BUSY);
    mediaStore.setState({ status: "ready" });

    expect(timelineStore.getState().currentSegmentId).toBeNull();
    expect(isMcpActionBlocked()).toBe(false);
  });
});
