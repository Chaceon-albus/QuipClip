/** The actions of the MCP tools over the stores of the page of the main window. */

import { segmentTrimSession } from "@/components/timeline/segmentTrimSession";
import type { McpActionRunner } from "@/features/mcpProject/action";
import { mediaStore } from "@/features/media/store";
import { sequencePlayback } from "@/features/sequence/playback";
import { timelineStore } from "@/features/timeline/store";
import { isSystemFileDialogOpen } from "@/lib/systemFileDialog";
import { isExportOpenStepWaiting } from "./exportFlowController";
import { createMcpActionRunner } from "./mcpActions";
import { isPageOverlayOpen } from "./nativeContextMenuState";
import { pointerSeekHold } from "./pointerSeekHold";
import { quitGuard } from "./quitGuardController";
import { readShortcutSnapshot, runShortcutCommand } from "./useKeyboardShortcuts";

/**
 * True while the page takes no action of a client:
 *
 * - while a dialog, a menu or a file dialog of the system is open, as for a key press (ADR 021);
 * - while the quit guard runs a quit, the open of a project or Clear Timeline, so no edit comes between
 *   the question about the work to lose and the loss;
 * - while the user holds the edge of a segment, and until a released trim has its frame (ADR 030);
 * - while a pointer holds a gesture that seeks (ADR 074);
 * - while an import loads, which can divide a segment at its end (ADR 052).
 */
export function isMcpActionBlocked(): boolean {
  return (
    isPageOverlayOpen() ||
    isSystemFileDialogOpen() ||
    !quitGuard.canOpen() ||
    segmentTrimSession.getView() !== null ||
    segmentTrimSession.isPressArmed() ||
    pointerSeekHold.isHeld() ||
    mediaStore.getState().status === "loading"
  );
}

/** Does one action of a client on the page (`createMcpActionRunner`). */
export const runMcpAction: McpActionRunner = createMcpActionRunner({
  isBusy: isMcpActionBlocked,
  isExportOpening: isExportOpenStepWaiting,
  readSnapshot: readShortcutSnapshot,
  runCommand: runShortcutCommand,
  timeline: () => timelineStore.getState(),
  playback: sequencePlayback,
});
